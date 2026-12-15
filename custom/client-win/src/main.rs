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
use pf_custom_client_core::{route::Launch, ClientStore, EasyTierManager, HostAddress, MouseMode};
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
    /// Auto-routed PyroWave quality in hundredths of a bit per pixel.
    pyrowave_bpp_x100: Option<u16>,
}

/// 90% of a 1 GbE link is the safe ceiling for an automatically routed PyroWave pin.
const PYROWAVE_AUTO_BUDGET_KBPS: u32 = 900_000;
const PYROWAVE_AUTO_BPP_MIN: u16 = 50;
const PYROWAVE_AUTO_BPP_MAX: u16 = 100;

/// Highest hundredths of a bit per pixel in `[50, 100]` whose 4:4:4 rate at `mode` and
/// `bit_depth` fits the 1 GbE budget; `None` when even 0.5 bpp exceeds it.
fn pyrowave_bpp_x100_for(mode: punktfunk_core::Mode, bit_depth: u8) -> Option<u16> {
    if mode.width == 0 || mode.height == 0 || mode.refresh_hz == 0 {
        return None;
    }
    (PYROWAVE_AUTO_BPP_MIN..=PYROWAVE_AUTO_BPP_MAX)
        .rev()
        .find(|&x100| {
            punktfunk_core::pyrowave::kbps_for(&mode, true, bit_depth, f64::from(x100) / 100.0)
                <= PYROWAVE_AUTO_BUDGET_KBPS
        })
}

/// Gate 4:4:4, 10-bit SDR, HDR, and codec preference on real device probes.
/// Short-circuits the HEVC 4:4:4 probe when the toggle is off or software is forced; HDR
/// probes only when enabled and not software, and auto-routed PyroWave budgets 10-bit when
/// HDR or 10-bit SDR is asked for.
fn plan_desktop_video(
    spec: Option<&Launch>,
    settings: &pf_client_core::trust::Settings,
    forced_software: bool,
    pyrowave_capable: bool,
    mode: punktfunk_core::Mode,
    has_display_hdr: bool,
    probe_hevc_444: impl FnOnce() -> bool,
    probe_hdr_presentable: impl FnOnce() -> bool,
) -> DesktopVideoPlan {
    let hevc_444_hardware = settings.enable_444 && !forced_software && probe_hevc_444();
    let hdr_enabled = settings.hdr_enabled
        && !forced_software
        && has_display_hdr
        && probe_hdr_presentable();
    let ten_bit_requested = hdr_enabled || (settings.ten_bit_sdr && !forced_software);
    let direct_lan =
        spec.is_some_and(|s| s.direct_lan && matches!(&s.address, HostAddress::Direct { .. }));
    let automatic_rate =
        spec.is_some_and(|s| s.prefs.is_auto_bandwidth()) && settings.bitrate_kbps == 0;
    let pyrowave_eligible = settings.enable_444
        && !hevc_444_hardware
        && direct_lan
        && spec.and_then(|s| s.wire_mtu_cap).is_none()
        && automatic_rate
        && !forced_software
        && pyrowave_capable;
    let (pyrowave_bpp_x100, pyrowave_ten_bit) = if pyrowave_eligible {
        let ten_bit = ten_bit_requested
            .then(|| pyrowave_bpp_x100_for(mode, 10))
            .flatten();
        match ten_bit {
            Some(bpp) => (Some(bpp), true),
            None => (pyrowave_bpp_x100_for(mode, 8), false),
        }
    } else {
        (None, false)
    };
    if let Some(pyrowave_bpp_x100) = pyrowave_bpp_x100 {
        return DesktopVideoPlan {
            codec: "pyrowave",
            ten_bit_sdr: pyrowave_ten_bit && settings.ten_bit_sdr,
            hevc_444_hardware: false,
            hdr_enabled: pyrowave_ten_bit && hdr_enabled,
            pyrowave_bpp_x100: Some(pyrowave_bpp_x100),
        };
    }
    DesktopVideoPlan {
        codec: if hevc_444_hardware { "hevc" } else { "auto" },
        ten_bit_sdr: settings.ten_bit_sdr,
        hevc_444_hardware,
        hdr_enabled,
        pyrowave_bpp_x100: None,
    }
}

/// Apply the plan to the settings that feed `SessionParams::from_plan`.
fn apply_plan_settings(settings: &mut pf_client_core::trust::Settings, plan: &DesktopVideoPlan) {
    settings.codec = plan.codec.to_string();
    settings.ten_bit_sdr = plan.ten_bit_sdr;
    settings.hdr_enabled = plan.hdr_enabled;
}

/// Apply the plan's parameters; non-PyroWave routes exclude PyroWave so a host pin or
/// `PUNKTFUNK_PREFER_PYROWAVE` cannot select it.
fn apply_plan_params(params: &mut SessionParams, plan: &DesktopVideoPlan) {
    if let Some(bpp) = plan.pyrowave_bpp_x100 {
        params.pyrowave_bpp_x100 = bpp;
    } else {
        params.exclude_codecs |= punktfunk_core::quic::CODEC_PYROWAVE;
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
                #[cfg(windows)]
                let output_hdr = display_hdr.is_some();
                #[cfg(not(windows))]
                let output_hdr = true;
                let forced_software = force_sw.load(std::sync::atomic::Ordering::Relaxed)
                    || pf_client_core::video::decode_pinned_to_software(&settings.decoder);
                let pyrowave_ready = cfg!(not(all(target_os = "windows", target_arch = "aarch64")))
                    && vk.as_ref().is_some_and(|v| v.pyrowave_decode);
                let stream_mode = settings.stream_mode(req_mode);
                let video_plan = plan_desktop_video(
                    spec.as_ref(),
                    &settings,
                    forced_software,
                    pyrowave_ready,
                    stream_mode,
                    output_hdr,
                    || pf_client_core::video::hevc_444_hardware_decodable(vk.as_ref()),
                    || pf_client_core::video::hdr_presentable(vk.as_ref()),
                );
                if settings.enable_444 && !video_plan.hevc_444_hardware {
                    if let Some(bpp_x100) = video_plan.pyrowave_bpp_x100 {
                        let depth = if video_plan.hdr_enabled {
                            "10-bit HDR"
                        } else if video_plan.ten_bit_sdr {
                            "10-bit SDR"
                        } else {
                            "8-bit SDR"
                        };
                        tracing::info!(
                            bpp_x100,
                            depth,
                            "full chroma (4:4:4) requested on direct LAN — routing to PyroWave 4:4:4"
                        );
                    } else {
                        tracing::warn!(
                            "full chroma (4:4:4) requested, but this device has no hardware HEVC \
                             4:4:4 decoder — HEVC sessions use 4:2:0"
                        );
                    }
                }
                apply_plan_settings(&mut settings, &video_plan);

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
                apply_plan_params(&mut params, &video_plan);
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
    use pf_client_core::trust::Settings;
    use pf_custom_client_core::{BandwidthMode, StreamPrefs};
    use punktfunk_core::quic::{
        CODEC_HEVC, CODEC_PYROWAVE, VIDEO_CAP_10BIT, VIDEO_CAP_444, VIDEO_CAP_HDR,
    };
    use std::sync::atomic::AtomicBool;

    fn mode(width: u32, height: u32, refresh_hz: u32) -> punktfunk_core::Mode {
        punktfunk_core::Mode {
            width,
            height,
            refresh_hz,
            refresh_mhz: 0,
        }
    }

    fn launch(hevc_444: bool, direct_lan: bool, fixed_kbps: Option<u32>) -> Launch {
        Launch {
            host_name: "Desk".into(),
            dial_host: "192.168.1.10".into(),
            dial_port: 9777,
            address: HostAddress::Direct {
                id: "direct".into(),
                label: None,
                host: "192.168.1.10".into(),
                port: 9777,
            },
            route_label: "Direct · 192.168.1.10".into(),
            fp_hex: "aa".repeat(32),
            prefs: StreamPrefs {
                bandwidth_mode: fixed_kbps
                    .map(BandwidthMode::Fixed)
                    .unwrap_or(BandwidthMode::Auto),
                hevc_444,
                ..Default::default()
            },
            wire_mtu_cap: None,
            direct_lan,
        }
    }

    fn settings_for(spec: &Launch) -> Settings {
        let mut settings = Settings::default();
        settings.enable_444 = spec.prefs.hevc_444;
        settings.bitrate_kbps = spec.prefs.initial_bitrate_kbps();
        settings
    }

    #[allow(clippy::too_many_arguments)]
    fn run_plan(
        spec: Option<&Launch>,
        settings: &Settings,
        forced_software: bool,
        pyrowave_capable: bool,
        mode: punktfunk_core::Mode,
        has_hdr: bool,
        hw_444: bool,
        hw_hdr: bool,
    ) -> (DesktopVideoPlan, SessionParams) {
        let plan = plan_desktop_video(
            spec,
            settings,
            forced_software,
            pyrowave_capable,
            mode,
            has_hdr,
            || hw_444,
            || hw_hdr,
        );
        let mut settings = settings.clone();
        apply_plan_settings(&mut settings, &plan);
        let display_hdr = has_hdr.then_some(punktfunk_core::quic::HdrMeta {
            display_primaries: [[0; 2]; 3],
            white_point: [0; 2],
            max_display_mastering_luminance: 10_000_000,
            min_display_mastering_luminance: 1,
            max_cll: 1000,
            max_fall: 400,
        });
        let mut params = SessionParams::from_plan(
            &settings,
            false,
            None,
            None,
            None,
            Dial {
                host: spec.map_or_else(|| "127.0.0.1".into(), |s| s.dial_host.clone()),
                port: 9777,
                pin: [0u8; 32],
                launch: None,
                profile: None,
                connect_timeout: Duration::from_secs(5),
            },
            Probes {
                mode,
                vulkan: None,
                display_hdr,
                hdr_enabled: plan.hdr_enabled,
                identity: (String::new(), String::new()),
                gamepad: Default::default(),
                force_software: Arc::new(AtomicBool::new(false)),
                stats_verbosity: StatsVerbosity::Off,
                hevc_444_hardware: plan.hevc_444_hardware,
            },
        );
        apply_plan_params(&mut params, &plan);
        if let Some(s) = spec {
            params.max_wire_mtu = s.wire_mtu_cap;
        }
        (plan, params)
    }

    #[test]
    fn desktop_444_requires_hardware_probe_and_keeps_auto_codec_otherwise() {
        let spec = launch(true, false, None);
        let settings = settings_for(&spec);
        let m = mode(2560, 1440, 60);

        let (_, unsupported) =
            run_plan(Some(&spec), &settings, false, false, m, false, false, false);
        assert_eq!(unsupported.preferred_codec, 0);
        assert_eq!(unsupported.video_caps & VIDEO_CAP_444, 0);
        assert_eq!(unsupported.video_caps & VIDEO_CAP_10BIT, 0);
        assert_ne!(unsupported.exclude_codecs & CODEC_PYROWAVE, 0);

        let (_, supported) = run_plan(Some(&spec), &settings, false, false, m, false, true, false);
        assert_eq!(supported.preferred_codec, CODEC_HEVC);
        assert_ne!(supported.video_caps & VIDEO_CAP_444, 0);
        assert_ne!(supported.exclude_codecs & CODEC_PYROWAVE, 0);
    }

    #[test]
    fn desktop_hdr_and_ten_bit_follow_display_and_present_probes() {
        let spec = launch(false, false, None);
        let settings = settings_for(&spec);
        let m = mode(2560, 1440, 60);

        let (_, sdr) = run_plan(Some(&spec), &settings, false, false, m, false, false, true);
        assert_eq!(sdr.preferred_codec, 0);
        assert_eq!(sdr.video_caps & VIDEO_CAP_HDR, 0);
        assert_eq!(sdr.video_caps & VIDEO_CAP_10BIT, 0);
        assert!(sdr.display_hdr.is_none());

        let mut ten_bit_settings = settings.clone();
        ten_bit_settings.ten_bit_sdr = true;
        let (_, ten_bit_sdr) =
            run_plan(Some(&spec), &ten_bit_settings, false, false, m, false, false, true);
        assert_eq!(ten_bit_sdr.video_caps & VIDEO_CAP_HDR, 0);
        assert_ne!(ten_bit_sdr.video_caps & VIDEO_CAP_10BIT, 0);

        let (_, hdr_blocked) =
            run_plan(Some(&spec), &settings, false, false, m, true, false, false);
        assert_eq!(hdr_blocked.video_caps & VIDEO_CAP_HDR, 0);
        assert_eq!(hdr_blocked.video_caps & VIDEO_CAP_10BIT, 0);
        assert!(hdr_blocked.display_hdr.is_none());

        let (_, hdr_ok) = run_plan(Some(&spec), &settings, false, false, m, true, false, true);
        assert_ne!(hdr_ok.video_caps & VIDEO_CAP_HDR, 0);
        assert_ne!(hdr_ok.video_caps & VIDEO_CAP_10BIT, 0);
        assert!(hdr_ok.display_hdr.is_some());
    }

    #[test]
    fn auto_pyrowave_bpp_ceiling_stays_under_900_mbps() {
        for (m, expected_8, expected_10) in [
            (mode(2560, 1440, 60), Some(100), Some(100)),
            (mode(2560, 1440, 120), Some(100), Some(100)),
            (mode(2560, 1440, 240), Some(62), Some(54)),
            (mode(3840, 2160, 120), Some(55), None),
            (mode(3840, 2160, 240), None, None),
            (mode(0, 1440, 60), None, None),
            (mode(2560, 0, 60), None, None),
            (mode(2560, 1440, 0), None, None),
        ] {
            assert_eq!(pyrowave_bpp_x100_for(m, 8), expected_8, "{m:?}");
            assert_eq!(pyrowave_bpp_x100_for(m, 10), expected_10, "{m:?}");
        }
    }

    #[test]
    fn direct_lan_auto_rate_exercises_pyrowave_params_path() {
        let spec = launch(true, true, None);
        let settings = settings_for(&spec);
        let (plan, params) = run_plan(
            Some(&spec),
            &settings,
            false,
            true,
            mode(2560, 1440, 60),
            true,
            false,
            true,
        );
        assert_eq!(plan.codec, "pyrowave");
        assert_eq!(plan.pyrowave_bpp_x100, Some(100));
        assert!(!plan.ten_bit_sdr);
        assert!(plan.hdr_enabled);
        assert!(!plan.hevc_444_hardware);
        assert_eq!(params.preferred_codec, CODEC_PYROWAVE);
        assert!(params.want_444);
        assert_eq!(params.pyrowave_bpp_x100, 100);
        assert_eq!(params.exclude_codecs & CODEC_PYROWAVE, 0);
        assert_eq!(
            params.video_caps & (VIDEO_CAP_10BIT | VIDEO_CAP_HDR),
            VIDEO_CAP_10BIT | VIDEO_CAP_HDR
        );
        assert!(params.display_hdr.is_some());

        let (plan, params) = run_plan(
            Some(&spec),
            &settings,
            false,
            true,
            mode(2560, 1440, 60),
            false,
            false,
            false,
        );
        assert_eq!(plan.codec, "pyrowave");
        assert_eq!(plan.pyrowave_bpp_x100, Some(100));
        assert!(!plan.hdr_enabled);
        assert_eq!(params.video_caps & (VIDEO_CAP_10BIT | VIDEO_CAP_HDR), 0);
        assert!(params.display_hdr.is_none());
    }

    #[test]
    fn hdr_pyrowave_budgets_ten_bit_and_keeps_fallback_hdr_plan() {
        let spec = launch(true, true, None);
        let settings = settings_for(&spec);

        let (plan, params) = run_plan(
            Some(&spec),
            &settings,
            false,
            true,
            mode(3840, 2160, 120),
            true,
            false,
            true,
        );
        assert_eq!(plan.codec, "pyrowave");
        assert_eq!(plan.pyrowave_bpp_x100, Some(55));
        assert!(!plan.hdr_enabled);
        assert_eq!(params.video_caps & (VIDEO_CAP_10BIT | VIDEO_CAP_HDR), 0);
        assert!(params.display_hdr.is_none());

        let (plan, params) = run_plan(
            Some(&spec),
            &settings,
            false,
            false,
            mode(2560, 1440, 60),
            true,
            false,
            true,
        );
        assert_eq!(plan.codec, "auto");
        assert!(plan.hdr_enabled);
        assert_eq!(
            params.video_caps & (VIDEO_CAP_10BIT | VIDEO_CAP_HDR),
            VIDEO_CAP_10BIT | VIDEO_CAP_HDR
        );
        assert!(params.display_hdr.is_some());
    }

    #[test]
    fn hdr_probe_skips_disabled_and_software_launches() {
        let spec = launch(false, true, None);
        let settings = Settings::default();
        let m = mode(2560, 1440, 60);

        let plan = plan_desktop_video(
            Some(&spec),
            &settings,
            true,
            true,
            m,
            true,
            || panic!("HEVC 4:4:4 probe must skip under software"),
            || panic!("HDR probe must skip under software"),
        );
        assert!(!plan.hdr_enabled);

        let mut hdr_off = settings.clone();
        hdr_off.hdr_enabled = false;
        let plan = plan_desktop_video(
            Some(&spec),
            &hdr_off,
            false,
            true,
            m,
            true,
            || false,
            || panic!("HDR probe must skip when HDR is off"),
        );
        assert!(!plan.hdr_enabled);

        let plan = plan_desktop_video(
            Some(&spec),
            &settings,
            false,
            true,
            m,
            false,
            || false,
            || panic!("HDR probe must skip without an HDR output"),
        );
        assert!(!plan.hdr_enabled);
    }

    #[test]
    fn pyrowave_auto_route_gates_and_hevc_444_preference() {
        let base_spec = launch(true, true, None);
        let base_settings = settings_for(&base_spec);
        let m = mode(2560, 1440, 60);

        // Both hardware HEVC 4:4:4 and Vulkan PyroWave are capable: hardware wins.
        let (plan, hevc) = run_plan(
            Some(&base_spec),
            &base_settings,
            false,
            true,
            m,
            false,
            true,
            false,
        );
        assert_eq!(plan.codec, "hevc");
        assert!(plan.hevc_444_hardware);
        assert_eq!(plan.pyrowave_bpp_x100, None);
        assert_eq!(hevc.preferred_codec, CODEC_HEVC);
        assert_ne!(hevc.video_caps & VIDEO_CAP_444, 0);
        assert_ne!(hevc.exclude_codecs & CODEC_PYROWAVE, 0);

        let no_lan = Launch {
            direct_lan: false,
            ..base_spec.clone()
        };
        let fixed_spec = launch(true, true, Some(42_000));
        let fixed_settings = settings_for(&fixed_spec);
        let capped = Launch {
            wire_mtu_cap: Some(1240),
            ..base_spec.clone()
        };
        let cases = [
            ("wan/easytier", Some(&no_lan), &base_settings, true),
            ("fixed rate", Some(&fixed_spec), &fixed_settings, true),
            ("mtu cap", Some(&capped), &base_settings, true),
            ("unknown launch", None, &base_settings, true),
            ("no pyro GPU", Some(&base_spec), &base_settings, false),
        ];
        for (name, spec, settings, pyrowave_capable) in cases {
            let (plan, params) = run_plan(
                spec,
                settings,
                false,
                pyrowave_capable,
                m,
                false,
                false,
                false,
            );
            assert_ne!(plan.codec, "pyrowave", "{name}");
            assert_ne!(params.preferred_codec, CODEC_PYROWAVE, "{name}");
            assert_ne!(params.exclude_codecs & CODEC_PYROWAVE, 0, "{name}");
            if name == "fixed rate" {
                assert_eq!(params.bitrate_kbps, 42_000);
            }
        }
    }

    #[test]
    fn forced_software_and_too_large_mode_avoid_pyrowave_and_444() {
        let spec = launch(true, true, None);
        let settings = settings_for(&spec);

        let (plan, params) = run_plan(
            Some(&spec),
            &settings,
            true,
            true,
            mode(2560, 1440, 60),
            false,
            true,
            false,
        );
        assert!(!plan.hevc_444_hardware);
        assert_eq!(plan.codec, "auto");
        assert_eq!(params.video_caps & VIDEO_CAP_444, 0);
        assert_ne!(params.preferred_codec, CODEC_PYROWAVE);
        assert_ne!(params.exclude_codecs & CODEC_PYROWAVE, 0);

        let (plan, params) = run_plan(
            Some(&spec),
            &settings,
            false,
            true,
            mode(3840, 2160, 240),
            false,
            false,
            false,
        );
        assert_eq!(plan.codec, "auto");
        assert_eq!(plan.pyrowave_bpp_x100, None);
        assert_ne!(params.preferred_codec, CODEC_PYROWAVE);
        assert_ne!(params.exclude_codecs & CODEC_PYROWAVE, 0);
    }
}
