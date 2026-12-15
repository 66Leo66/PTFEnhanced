//! Single portable Windows / Desktop Punktfunk client (`custom/client-win`).
//!
//! Zero WinUI 3, zero MSIX, zero WebView2, zero JRE: built directly on SDL3 + Vulkan
//! (`pf-presenter`), hardware decode (Vulkan Video / D3D11VA / software fallback), WASAPI/PipeWire,
//! shared `custom/client-ui` (`egui`), and strict `no-tun` embedded EasyTier (`custom/client-core`).

mod input;
mod inputs;
mod overlay;
mod raster;
mod vk_overlay;

use crate::overlay::{LaunchMailbox, PtfEnhancedOverlay};
use anyhow::Result;
use pf_client_core::session::{Dial, Probes, SessionParams};
use pf_client_core::settings::StatsVerbosity;
use pf_custom_client_core::{ClientStore, EasyTierManager, MouseMode};
use pf_presenter::overlay::OverlayAction;
use pf_presenter::{ActionOutcome, SessionOpts};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Resolved desktop video settings and hardware probe verdicts for one stream launch.
struct DesktopVideoPlan {
    codec: &'static str,
    ten_bit_sdr: bool,
    hevc_444_hardware: bool,
    hdr_enabled: bool,
}

/// Gate 4:4:4, 10-bit SDR, HDR, and codec preference on real device probes.
/// Short-circuits the HEVC 4:4:4 probe when the toggle is off so idle launches skip decoder creation.
fn plan_desktop_video(
    enable_444: bool,
    has_display_hdr: bool,
    probe_hevc_444: impl FnOnce() -> bool,
    probe_hdr_presentable: impl FnOnce() -> bool,
) -> DesktopVideoPlan {
    let hevc_444_hardware = enable_444 && probe_hevc_444();
    let hdr_enabled = has_display_hdr && probe_hdr_presentable();
    let codec = if hevc_444_hardware { "hevc" } else { "auto" };
    DesktopVideoPlan {
        codec,
        ten_bit_sdr: true,
        hevc_444_hardware,
        hdr_enabled,
    }
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--portable") {
        // SAFETY: invoked at process start on the main thread before spawning worker threads.
        unsafe { std::env::set_var("PUNKTFUNK_PORTABLE", "1") };
    }

    let store = ClientStore::open_default()?;
    let identity = store.identity_owned();
    let keepalive = Duration::from_secs(store.data().settings.easytier_keepalive_secs);
    let easytier = Arc::new(EasyTierManager::embedded(keepalive));
    let launch_mailbox: LaunchMailbox = Arc::new(Mutex::new(None));

    let overlay = PtfEnhancedOverlay::new(store, easytier.clone(), launch_mailbox.clone());

    let opts = SessionOpts {
        window_title: "PTFEnhanced".to_string(),
        fullscreen: args.iter().any(|a| a == "--fullscreen"),
        window_pos: None,
        stats_verbosity: StatsVerbosity::Off,
        touch_mode: pf_client_core::settings::TouchMode::Trackpad,
        mouse_mode: pf_client_core::settings::MouseMode::Desktop,
        invert_scroll: false,
        shortcuts: String::new(),
        inhibit_shortcuts: true,
        present_priority: pf_client_core::settings::PresentPriority::Latency,
        vsync: true,
        allow_vrr: true,
        json_status: false,
        on_connected: None,
        overlay: Some(Box::new(overlay)),
        window_size: Some((1280, 760)),
        match_window: false,
        on_window_size: Box::new(|_, _| {}),
        render_scale: 1.0,
        render_scale_max_dim: 0,
        video_fit: Default::default(),
        until_no_pads: false,
    };

    let mailbox_cb = launch_mailbox.clone();
    let result = pf_presenter::run_browse(opts, move |action, _gp, native, hdr, force_sw, vk| {
        match action {
            OverlayAction::Launch {
                addr,
                port,
                fp_hex,
                launch,
                ..
            } => {
                let spec = mailbox_cb.lock().unwrap().take();
                let pin = punktfunk_core::fp::parse_hex32(&fp_hex).unwrap_or([0u8; 32]);
                let mut settings = pf_client_core::trust::Settings::default();
                // The overlay owns both workers so they can start after Peek.
                settings.mic_enabled = false;
                let mut req_mode = native;
                if let Some(ref s) = spec {
                    settings.bitrate_kbps = s.prefs.initial_bitrate_kbps();
                    settings.enable_444 = s.prefs.hevc_444;
                    settings.host_screen = s.prefs.display_mode.to_host_screen_wish();
                    settings.mouse_mode = match s.prefs.mouse_mode {
                        MouseMode::Desktop => "desktop".to_string(),
                        MouseMode::GameCapture => "capture".to_string(),
                    };
                    let (req_w, req_h) = s.prefs.viewport().resolve(native.width, native.height);
                    req_mode.width = req_w;
                    req_mode.height = req_h;
                }
                #[cfg(windows)]
                let display_hdr = punktfunk_core::client::display_hdr_env_override().or(hdr);
                #[cfg(not(windows))]
                let display_hdr = hdr;
                let video_plan = plan_desktop_video(
                    settings.enable_444,
                    display_hdr.is_some(),
                    || pf_client_core::video::hevc_444_hardware_decodable(vk.as_ref()),
                    || pf_client_core::video::hdr_presentable(vk.as_ref()),
                );
                if settings.enable_444 && !video_plan.hevc_444_hardware {
                    tracing::warn!(
                        "full chroma (4:4:4) requested, but this device has no hardware HEVC \
                         4:4:4 decoder — HEVC sessions use 4:2:0"
                    );
                }
                settings.codec = video_plan.codec.to_string();
                settings.ten_bit_sdr = video_plan.ten_bit_sdr;

                let mut params = SessionParams::from_plan(
                    &settings,
                    false,
                    None,
                    None,
                    None,
                    Dial {
                        host: addr,
                        port,
                        pin,
                        launch,
                        profile: None,
                        connect_timeout: Duration::from_secs(10),
                    },
                    Probes {
                        mode: req_mode,
                        vulkan: vk,
                        display_hdr,
                        hdr_enabled: video_plan.hdr_enabled,
                        identity: identity.clone(),
                        gamepad: Default::default(),
                        force_software: force_sw,
                        stats_verbosity: StatsVerbosity::Off,
                        hevc_444_hardware: video_plan.hevc_444_hardware,
                    },
                );
                if let Some(s) = spec {
                    params.max_wire_mtu = s.wire_mtu_cap;
                    params.fail_fast_unpaired = true;
                    params.initial_stream_policy = Some(s.prefs.to_wire_policy());
                }
                ActionOutcome::Start(Box::new(params))
            }
            OverlayAction::Quit => ActionOutcome::Quit,
            _ => ActionOutcome::Handled,
        }
    });

    easytier.shutdown_all();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use punktfunk_core::quic::{VIDEO_CAP_10BIT, VIDEO_CAP_444, VIDEO_CAP_HDR};
    use std::sync::atomic::AtomicBool;

    fn build_params(enable_444: bool, has_hdr: bool, hw_444: bool, hw_hdr: bool) -> SessionParams {
        let mut settings = pf_client_core::trust::Settings::default();
        settings.enable_444 = enable_444;
        let mut probed_444 = false;
        let plan = plan_desktop_video(
            settings.enable_444,
            has_hdr,
            || {
                probed_444 = true;
                hw_444
            },
            || hw_hdr,
        );
        assert_eq!(probed_444, enable_444);
        settings.codec = plan.codec.to_string();
        settings.ten_bit_sdr = plan.ten_bit_sdr;
        let display_hdr = has_hdr.then_some(punktfunk_core::quic::HdrMeta {
            display_primaries: [[0; 2]; 3],
            white_point: [0; 2],
            max_display_mastering_luminance: 10_000_000,
            min_display_mastering_luminance: 1,
            max_cll: 1000,
            max_fall: 400,
        });
        SessionParams::from_plan(
            &settings,
            false,
            None,
            None,
            None,
            Dial {
                host: "127.0.0.1".into(),
                port: 9777,
                pin: [0u8; 32],
                launch: None,
                profile: None,
                connect_timeout: Duration::from_secs(5),
            },
            Probes {
                mode: punktfunk_core::Mode {
                    width: 1920,
                    height: 1080,
                    refresh_hz: 60,
                    refresh_mhz: 0,
                },
                vulkan: None,
                display_hdr,
                hdr_enabled: plan.hdr_enabled,
                identity: (String::new(), String::new()),
                gamepad: Default::default(),
                force_software: Arc::new(AtomicBool::new(false)),
                stats_verbosity: StatsVerbosity::Off,
                hevc_444_hardware: plan.hevc_444_hardware,
            },
        )
    }

    #[test]
    fn desktop_444_requires_hardware_probe_and_keeps_auto_codec_otherwise() {
        let unsupported = build_params(true, false, false, false);
        assert_eq!(unsupported.preferred_codec, 0);
        assert_eq!(unsupported.video_caps & VIDEO_CAP_444, 0);
        assert_ne!(unsupported.video_caps & VIDEO_CAP_10BIT, 0);

        let supported = build_params(true, false, true, false);
        assert_eq!(supported.preferred_codec, punktfunk_core::quic::CODEC_HEVC);
        assert_ne!(supported.video_caps & VIDEO_CAP_444, 0);
    }

    #[test]
    fn desktop_hdr_and_ten_bit_follow_display_and_present_probes() {
        let sdr = build_params(false, false, false, true);
        assert_eq!(sdr.preferred_codec, 0);
        assert_eq!(sdr.video_caps & VIDEO_CAP_HDR, 0);
        assert_ne!(sdr.video_caps & VIDEO_CAP_10BIT, 0);
        assert!(sdr.display_hdr.is_none());

        let hdr_blocked = build_params(false, true, false, false);
        assert_eq!(hdr_blocked.video_caps & VIDEO_CAP_HDR, 0);
        assert!(hdr_blocked.display_hdr.is_none());

        let hdr_ok = build_params(false, true, false, true);
        assert_ne!(hdr_ok.video_caps & VIDEO_CAP_HDR, 0);
        assert_ne!(hdr_ok.video_caps & VIDEO_CAP_10BIT, 0);
        assert!(hdr_ok.display_hdr.is_some());
    }
}
