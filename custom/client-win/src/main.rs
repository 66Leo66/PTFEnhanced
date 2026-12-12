//! Single portable Windows / Desktop Punktfunk client (`custom/client-win`).
//!
//! Zero WinUI 3, zero MSIX, zero WebView2, zero JRE: built directly on SDL3 + Vulkan
//! (`pf-presenter`), hardware decode (Vulkan Video / D3D11VA / software fallback), WASAPI/PipeWire,
//! shared `custom/client-ui` (`egui`), and strict `no-tun` embedded EasyTier (`custom/client-core`).

mod input;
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
use punktfunk_core::abr::drs::filter_codecs_for_policy;
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
                let mut clipboard = true;
                let mut req_mode = native;
                if let Some(ref s) = spec {
                    settings.bitrate_kbps = s.prefs.initial_bitrate_kbps();
                    clipboard = s.prefs.clipboard_sync && !s.prefs.view_only;
                    settings.mic_enabled = s.prefs.microphone_enabled && !s.prefs.view_only;
                    settings.enable_444 = s.prefs.hevc_444;
                    settings.host_screen = s.prefs.display_mode.to_host_screen_wish();
                    settings.mouse_mode = match s.prefs.mouse_mode {
                        MouseMode::Desktop => "desktop".to_string(),
                        MouseMode::GameCapture => "capture".to_string(),
                    };
                    let (req_w, req_h) = s.prefs.resolution.resolve(native.width, native.height);
                    req_mode.width = req_w;
                    req_mode.height = req_h;
                    let (_, pref) = filter_codecs_for_policy(
                        punktfunk_core::quic::CODEC_H264
                            | punktfunk_core::quic::CODEC_HEVC
                            | punktfunk_core::quic::CODEC_AV1,
                        s.address.is_easytier(),
                        s.prefs.is_auto_bandwidth(),
                    );
                    settings.codec = match pref {
                        punktfunk_core::quic::CODEC_AV1 => "av1".to_string(),
                        punktfunk_core::quic::CODEC_H264 => "h264".to_string(),
                        _ => "hevc".to_string(),
                    };
                }

                let mut params = SessionParams::from_plan(
                    &settings,
                    clipboard,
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
                        display_hdr: hdr,
                        hdr_enabled: false,
                        identity: identity.clone(),
                        gamepad: Default::default(),
                        force_software: force_sw,
                        stats_verbosity: StatsVerbosity::Off,
                        hevc_444_hardware: settings.enable_444,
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
