//! Shared cross-platform `egui` UI (`custom/client-ui`) for Windows, Android, and i(Pad)OS clients.

mod benchmark;
mod connection;
mod displays;
pub mod fonts;
pub mod i18n;
mod keyboard;
pub mod launcher;
pub mod modals;
mod network;
pub mod overlay;
pub mod pfg1;
mod playback;
mod recap;
mod sidebar;
pub mod state;
pub mod theme;
pub mod widgets;

pub use i18n::Lang;
pub use overlay::{DockEdge, StreamHudTelemetry, StreamOverlayState, DESKTOP_TOP_BAR_HEIGHT};
pub use sidebar::SidebarTab;
pub use state::{
    ActiveTab, AppUiState, AppUpdatePhase, AppUpdateState, ConnectingModalState, PairingCompletion,
    PairingMethod, PairingModalState, PlatformKind, SafeInsets, SettingsFormDraft,
    StreamConnectStage, UiAction,
};
pub use theme::{apply_mobile_metrics, apply_ptfenhanced_theme};

/// Run one launcher or stream pass. A pass without the volume row stops metering.
pub fn render_ui(
    ctx: &egui::Context,
    state: &mut AppUiState,
    data: &pf_custom_client_core::ClientConfigData,
    et_status: &dyn Fn(&str) -> pf_custom_client_core::EasyTierStatus,
    et_telemetry: &dyn Fn(&str) -> Option<pf_custom_client_core::EasyTierNetworkTelemetry>,
) -> Vec<UiAction> {
    state.active_lang = Lang::resolve(data.settings.language, state.system_locale.as_deref());
    if state.checking_route() {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    let mut actions = Vec::new();
    state.overlay.playback.begin_frame();
    if state.in_stream {
        if state.overlay.sidebar_open || state.overlay.connecting_stage.is_some() {
            if let Some(path) = state.connection.path_mut() {
                path.refresh(et_telemetry);
            }
        }
        overlay::render_stream_overlay(ctx, state, &mut actions);
    } else {
        launcher::render_launcher(ctx, state, data, et_status, et_telemetry, &mut actions);
        modals::render_modals(ctx, state, data, &mut actions);
    }
    state.overlay.playback.finish_frame();
    if !ctx.will_discard() {
        state.recaps.poll_export(ctx, &mut actions);
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use pf_custom_client_core::{
        ClientConfigData, CredentialTtlChoice, EasyTierNetworkProfile, EasyTierNetworkTelemetry,
        EasyTierPeerInfo, EasyTierStatus, HostAddress, HostEntry, StreamPrefs, UiLanguage,
        DEFAULT_PUNKTFUNK_PORT,
    };

    fn sample_data() -> ClientConfigData {
        ClientConfigData {
            hosts: vec![HostEntry {
                id: "h1".into(),
                name: "工作站-RTX4090".into(),
                pinned_fingerprint: Some("ab".repeat(32)),
                credential_expires_at: None,
                last_ttl_choice: CredentialTtlChoice::NoExpire,
                addresses: vec![
                    HostAddress::Direct {
                        id: "a1".into(),
                        label: Some("Home LAN".into()),
                        host: "192.168.1.50".into(),
                        port: DEFAULT_PUNKTFUNK_PORT,
                    },
                    HostAddress::EasyTier {
                        id: "a2".into(),
                        label: Some("OfficeMesh".into()),
                        et_net_id: "et1".into(),
                        et_ip: "10.126.126.2".into(),
                        port: DEFAULT_PUNKTFUNK_PORT,
                    },
                ],
                default_stream_prefs: StreamPrefs::default(),
            }],
            easytier_profiles: vec![EasyTierNetworkProfile {
                id: "et1".into(),
                name: "OfficeMesh".into(),
                raw_toml: "[network_identity]\nnetwork_name = \"office\"\n".into(),
            }],
            settings: Default::default(),
        }
    }

    fn pairing(
        state: &mut AppUiState,
        reason: pf_custom_client_core::AuthErrorKind,
        method: PairingMethod,
        view_only_override: Option<bool>,
    ) -> PairingCompletion {
        let host = sample_data().hosts.remove(0);
        let modal = state.pairing_modal.insert(PairingModalState {
            host_id: host.id,
            host_name: host.name,
            address: host.addresses[1].clone(),
            view_only_override,
            reason,
            method,
            verified_fingerprint: host.pinned_fingerprint,
            password_input: "test".into(),
            pin_input: "1234".into(),
            reveal_password: false,
            ttl_choice: CredentialTtlChoice::Days7,
            resume_prefs: None,
            pending: None,
            error_message: None,
        });
        let attempt = match modal.submit() {
            UiAction::SubmitMasterPair { attempt, .. }
            | UiAction::SubmitPinPair { attempt, .. } => attempt,
            _ => panic!("unexpected pairing action"),
        };
        PairingCompletion {
            attempt,
            ttl: modal.ttl_choice,
            result: Ok(pf_custom_client_core::PairResultInfo {
                host_fingerprint_hex: "cd".repeat(32),
                expires_unix: None,
            }),
        }
    }

    #[test]
    fn peek_survives_pairing_and_renewal_for_one_connection() {
        use pf_custom_client_core::{AuthErrorKind, ConnectTarget};
        for reason in [AuthErrorKind::Unpaired, AuthErrorKind::CredentialExpired] {
            for method in [PairingMethod::MasterPassword, PairingMethod::HostPin] {
                let mut state = AppUiState::new(PlatformKind::Desktop);
                let mut data = sample_data();
                for choice in [Some(true), None, Some(false)] {
                    let done = pairing(&mut state, reason, method, choice);
                    let next = state.finish_pairing(done, &mut data.hosts).unwrap();
                    assert_eq!(next.host_id, "h1");
                    assert_eq!(next.target, ConnectTarget::SpecificAddress("a2".into()));
                    assert_eq!(next.view_only, choice);
                    assert_eq!(next.prefs.view_only, choice.unwrap_or(false));
                    assert!(!data.hosts[0].default_stream_prefs.view_only);
                    assert!(state.pairing_modal.is_none());
                }
            }
        }
    }

    #[test]
    fn a_renewed_monitor_switch_preserves_the_session_request_only() {
        use pf_custom_client_core::{AuthErrorKind::CredentialExpired, DisplayModePref, ResolutionPref};
        let mut state = AppUiState::new(PlatformKind::Ios);
        let mut data = sample_data();
        let done = pairing(&mut state, CredentialExpired, PairingMethod::HostPin, Some(true));
        let live = StreamPrefs {
            display_mode: DisplayModePref::AskEachTime,
            resolution: ResolutionPref::Custom { width: 2048, height: 1536 },
            view_only: true,
            ..Default::default()
        };
        state.pairing_modal.as_mut().unwrap().resume_prefs = Some(live.clone());
        let next = state.finish_pairing(done, &mut data.hosts).unwrap();
        assert_eq!(next.prefs, live);
        assert_eq!(data.hosts[0].default_stream_prefs, StreamPrefs::default());
    }

    #[test]
    fn cancelled_pairing_cannot_save_or_replace_a_new_attempt() {
        use pf_custom_client_core::AuthErrorKind::Unpaired;
        for replace in [false, true] {
            for success in [false, true] {
                let mut state = AppUiState::new(PlatformKind::Android);
                let mut data = sample_data();
                let mut late = pairing(&mut state, Unpaired, PairingMethod::HostPin, None);
                if !success {
                    late.result = Err("late response".into());
                }
                assert!(state.handle_back());
                let next = replace
                    .then(|| pairing(&mut state, Unpaired, PairingMethod::HostPin, Some(true)));
                assert!(state.finish_pairing(late, &mut data.hosts).is_none());
                assert_eq!(data.hosts[0].pinned_fingerprint, Some("ab".repeat(32)));
                if let Some(next) = next {
                    let modal = state.pairing_modal.as_ref().unwrap();
                    assert!(modal.pending.is_some() && modal.error_message.is_none());
                    assert_eq!(
                        state.finish_pairing(next, &mut data.hosts).unwrap().view_only,
                        Some(true)
                    );
                    assert_eq!(data.hosts[0].pinned_fingerprint, Some("cd".repeat(32)));
                } else {
                    assert!(state.pairing_modal.is_none());
                }
            }
        }
    }

    fn sample_telemetry() -> EasyTierNetworkTelemetry {
        EasyTierNetworkTelemetry {
            local_hostname: "android-client".into(),
            local_ipv4: Some("10.126.126.9".into()),
            local_nat_type: "FullCone".into(),
            total_rx_bytes: 12_500_000,
            total_tx_bytes: 2_300_000,
            rx_bytes_per_sec: 1_200_000,
            tx_bytes_per_sec: 150_000,
            kcp_source_started: true,
            kcp_dest_started: true,
            kcp_active_sessions: 1,
            quic_source_started: true,
            quic_dest_started: false,
            quic_active_sessions: 0,
            kcp_tunnel_established: false,
            quic_tunnel_established: true,
            active_port_forwards: 1,
            peers: vec![
                EasyTierPeerInfo {
                    peer_id: 101,
                    hostname: "RTX4090-Host".into(),
                    mesh_ipv4: Some("10.126.126.2".into()),
                    is_p2p: true,
                    is_public_server: false,
                    cost: 1,
                    tunnel_proto: "QUIC".into(),
                    latency_ms: Some(14.5),
                    loss_rate: Some(0.0),
                    rx_bytes: 11_000_000,
                    tx_bytes: 2_000_000,
                    nat_type: "FullCone".into(),
                    kcp_input: true,
                    quic_input: true,
                    version: "2.7.1".into(),
                },
                EasyTierPeerInfo {
                    peer_id: 202,
                    hostname: "tcp://public.easytier.top:11010".into(),
                    mesh_ipv4: None,
                    is_p2p: false,
                    is_public_server: true,
                    cost: 1,
                    tunnel_proto: "TCP".into(),
                    latency_ms: Some(32.0),
                    loss_rate: Some(0.0),
                    rx_bytes: 1_500_000,
                    tx_bytes: 300_000,
                    nat_type: "OpenInternet".into(),
                    kcp_input: false,
                    quic_input: false,
                    version: "2.7.1".into(),
                },
            ],
            latest_error: None,
        }
    }

    #[test]
    fn headless_egui_renders_every_launcher_screen_and_in_stream_sidebar_cleanly() {
        let ctx = egui::Context::default();
        theme::apply_ptfenhanced_theme(&ctx);
        fonts::install_fonts(&ctx, None);

        let data = sample_data();
        let mut state = AppUiState::new(PlatformKind::Desktop);
        let status_fn = |_: &str| EasyTierStatus::ManualWarm;
        let tel_fn = |_: &str| Some(sample_telemetry());

        let _ = ctx.run(egui::RawInput::default(), |c| {
            let _ = render_ui(c, &mut state, &data, &status_fn, &tel_fn);
        });

        state.select_host(&data.hosts[0]);
        let _ = ctx.run(egui::RawInput::default(), |c| {
            let _ = render_ui(c, &mut state, &data, &status_fn, &tel_fn);
        });

        state.selected_host_id = None;
        state.active_tab = ActiveTab::EasyTierNetworks;
        state.select_easytier_profile(&data.easytier_profiles[0]);
        let _ = ctx.run(egui::RawInput::default(), |c| {
            let _ = render_ui(c, &mut state, &data, &status_fn, &tel_fn);
        });

        state.platform = PlatformKind::Android;
        state.active_tab = ActiveTab::Settings;
        let _ = ctx.run(egui::RawInput::default(), |c| {
            let _ = render_ui(c, &mut state, &data, &status_fn, &tel_fn);
        });

        state.in_stream = true;
        state.overlay.set_connecting_stage(Some(StreamConnectStage::WaitingFirstFrame));
        state.overlay.sidebar_open = true;
        state.overlay.telemetry = StreamHudTelemetry {
            host_name: "工作站-RTX4090".into(),
            route_label: "EasyTier · OfficeMesh".into(),
            rtt_ms: 18,
            bitrate_mbps: 24.5,
            fps: 60,
            drs_scale_pct: 75,
            loss_pct: 0.4,
            fec_repaired: 12,
            decode_ms: 2.1,
            codec: "HEVC".into(),
        };
        let out = ctx.run(egui::RawInput::default(), |c| {
            let _ = render_ui(c, &mut state, &data, &status_fn, &tel_fn);
        });
        assert!(!out.shapes.is_empty());
        assert!(state.overlay.last_sidebar_rect.is_some());
    }

    #[test]
    fn phone_portrait_and_tablet_layouts_with_modals_and_zh_cn_render_cleanly() {
        let ctx = egui::Context::default();
        theme::apply_ptfenhanced_theme(&ctx);
        theme::apply_mobile_metrics(&ctx);
        fonts::install_fonts(&ctx, None);

        let mut data = sample_data();
        data.settings.language = UiLanguage::ZhCn;
        let status_fn = |_: &str| EasyTierStatus::ManualWarm;
        let tel_fn = |_: &str| Some(sample_telemetry());

        for (w, h, insets) in [
            (
                360.0_f32,
                800.0_f32,
                SafeInsets {
                    top: 36.0,
                    bottom: 24.0,
                    left: 0.0,
                    right: 0.0,
                },
            ),
            (
                768.0_f32,
                1024.0_f32,
                SafeInsets {
                    top: 24.0,
                    bottom: 16.0,
                    left: 0.0,
                    right: 0.0,
                },
            ),
            (
                1280.0_f32,
                800.0_f32,
                SafeInsets {
                    top: 24.0,
                    bottom: 16.0,
                    left: 28.0,
                    right: 0.0,
                },
            ),
        ] {
            let mut state = AppUiState::new(PlatformKind::Android);
            state.safe_insets = insets;
            state.add_host_modal = Some(state::AddHostDraft::default());

            for tab in [
                ActiveTab::Hosts,
                ActiveTab::EasyTierNetworks,
                ActiveTab::Settings,
            ] {
                state.active_tab = tab;
                let mut raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(w, h),
                    )),
                    ..Default::default()
                };
                raw.viewports
                    .entry(egui::ViewportId::ROOT)
                    .or_default()
                    .native_pixels_per_point = Some(3.0);
                let out = ctx.run(raw, |c| {
                    let _ = render_ui(c, &mut state, &data, &status_fn, &tel_fn);
                });
                assert!(!out.shapes.is_empty());
                assert_eq!(state.active_lang, Lang::ZhCn);
            }
        }
    }

    #[test]
    fn portrait_cards_modals_and_error_banner_never_overflow_viewport() {
        let ctx = egui::Context::default();
        theme::apply_ptfenhanced_theme(&ctx);
        theme::apply_mobile_metrics(&ctx);
        fonts::install_fonts(&ctx, None);

        let mut data = sample_data();
        data.hosts[0].name = "Laptop".into();
        data.hosts[0].pinned_fingerprint = None;
        data.hosts[0].addresses = vec![
            HostAddress::Direct {
                id: "d1".into(),
                label: None,
                host: "10.16.129.116".into(),
                port: DEFAULT_PUNKTFUNK_PORT,
            },
            HostAddress::EasyTier {
                id: "e1".into(),
                label: None,
                et_net_id: "et1".into(),
                et_ip: "10.126.126.123".into(),
                port: DEFAULT_PUNKTFUNK_PORT,
            },
        ];
        data.easytier_profiles[0].name = "MyMesh".into();

        let screen_w = 360.0_f32;
        let screen_h = 800.0_f32;
        let status_fn = |_: &str| EasyTierStatus::ManualWarm;
        let tel_fn = |_: &str| Some(sample_telemetry());

        let check_no_overflow = |ctx: &egui::Context, state: &mut AppUiState, label: &str| {
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(screen_w, screen_h),
                )),
                ..Default::default()
            };
            raw.viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .native_pixels_per_point = Some(3.0);
            let _ = ctx.run(raw.clone(), |c| {
                let _ = render_ui(c, state, &data, &status_fn, &tel_fn);
            });
            let out = ctx.run(raw, |c| {
                let _ = render_ui(c, state, &data, &status_fn, &tel_fn);
            });
            let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
            let mut max_raw_x = 0.0_f32;
            for prim in &prims {
                if let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive {
                    for v in &mesh.vertices {
                        if v.pos.x > max_raw_x {
                            max_raw_x = v.pos.x;
                        }
                    }
                }
            }
            assert!(
                max_raw_x <= screen_w + 1.5,
                "{label}: rendered geometry overflowed viewport ({max_raw_x} > {screen_w})"
            );
        };

        let mut state = AppUiState::new(PlatformKind::Android);
        state.safe_insets = SafeInsets {
            top: 36.0,
            bottom: 24.0,
            left: 0.0,
            right: 0.0,
        };
        state.banner_error = Some(
            (0..20)
                .map(|i| format!("• Attempt {i}: failed to reach 10.126.126.123:9777 (timeout)"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        check_no_overflow(&ctx, &mut state, "hosts_home_with_banner");

        state.connecting_modal = Some(ConnectingModalState {
            host_id: "h1".into(),
            host_name: "Laptop".into(),
            mode_label: "Sequential Failover".into(),
            steps: vec![
                pf_custom_client_core::ConnectProgress {
                    attempt_index: 1,
                    total_attempts: 2,
                    address_id: "d1".into(),
                    summary: "Direct 10.16.129.116:9777".into(),
                    detail: "timed out".into(),
                    failed_reason: Some(
                        "timed out after 2500ms connecting to 10.16.129.116:9777".into(),
                    ),
                    elapsed_ms: 2500,
                },
                pf_custom_client_core::ConnectProgress {
                    attempt_index: 2,
                    total_attempts: 2,
                    address_id: "e1".into(),
                    summary: "EasyTier (MyMesh) 10.126.126.123:9777".into(),
                    detail: "Starting EasyTier (MyMesh) & trying [2/2] 10.126.126.123...".into(),
                    failed_reason: None,
                    elapsed_ms: 120,
                },
            ],
        });
        check_no_overflow(&ctx, &mut state, "connecting_modal");

        state.connection.picker = Some(connection::tests::picker(StreamPrefs {
            display_mode: pf_custom_client_core::DisplayModePref::AskEachTime,
            ..Default::default()
        }));
        check_no_overflow(&ctx, &mut state, "display_picker");
        state.cancel_connect();
        state.pairing_modal = Some(PairingModalState {
            host_id: "h1".into(),
            host_name: "Laptop".into(),
            address: data.hosts[0].addresses[1].clone(),
            reason: pf_custom_client_core::AuthErrorKind::Unpaired,
            method: PairingMethod::MasterPassword,
            verified_fingerprint: Some("ab".repeat(32)),
            password_input: "secret".into(),
            pin_input: String::new(),
            reveal_password: false,
            ttl_choice: CredentialTtlChoice::Days7,
            view_only_override: None,
            resume_prefs: None,
            pending: None,
            error_message: Some(
                "Incorrect password or host unreachable over 10.126.126.123:9777".into(),
            ),
        });
        check_no_overflow(&ctx, &mut state, "pairing_modal");

        state.pairing_modal = None;
        state.add_host_modal = Some(state::AddHostDraft {
            first_is_easytier: true,
            first_et_net_id: "et1".into(),
            ..Default::default()
        });
        check_no_overflow(&ctx, &mut state, "add_host_modal");

        state.add_host_modal = None;
        state.active_tab = ActiveTab::EasyTierNetworks;
        state.select_easytier_profile(&data.easytier_profiles[0]);
        state.et_toml_draft = "invalid = [toml".into();
        check_no_overflow(&ctx, &mut state, "easytier_tab_with_telemetry_and_error");

        state.active_tab = ActiveTab::Settings;
        state.app_update = AppUpdateState {
            current_version: "0.48.0-ptfenhanced.4".into(),
            phase: AppUpdatePhase::Available,
            latest_version: Some("0.48.0-ptfenhanced.5".into()),
            notes_url: Some("https://github.com/66Leo66/PTFEnhanced/releases/latest".into()),
            download_pct: 42,
            detail: None,
        };
        check_no_overflow(&ctx, &mut state, "settings_tab_update_available");
        state.app_update.phase = AppUpdatePhase::Downloading;
        check_no_overflow(&ctx, &mut state, "settings_tab_update_downloading");
        state.app_update.phase = AppUpdatePhase::Error;
        state.app_update.detail = Some("Network unreachable while contacting api.github.com".into());
        check_no_overflow(&ctx, &mut state, "settings_tab_update_error");

        state.active_tab = ActiveTab::Hosts;
        state.safe_insets.bottom = 310.0;
        state.select_host(&data.hosts[0]);
        check_no_overflow(&ctx, &mut state, "ime_open_host_detail");
    }

    #[test]
    fn desktop_windowed_renders_top_bar_without_floating_dock_and_fullscreen_shows_dock() {
        let ctx = egui::Context::default();
        theme::apply_ptfenhanced_theme(&ctx);
        fonts::install_fonts(&ctx, None);

        let data = sample_data();
        let status_fn = |_: &str| EasyTierStatus::Idle;
        let tel_fn = |_: &str| None;
        let mut state = AppUiState::new(PlatformKind::Desktop);
        state.in_stream = true;
        state.overlay.is_fullscreen = false;
        state.overlay.sidebar_open = false;

        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 754.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(raw.clone(), |c| {
            let _ = render_ui(c, &mut state, &data, &status_fn, &tel_fn);
        });
        assert_eq!(
            state.overlay.desktop_top_bar_height(PlatformKind::Desktop),
            DESKTOP_TOP_BAR_HEIGHT
        );
        assert!(state.overlay.last_dock_rect.is_none());

        state.overlay.is_fullscreen = true;
        let _ = ctx.run(raw, |c| {
            let _ = render_ui(c, &mut state, &data, &status_fn, &tel_fn);
        });
        assert_eq!(
            state.overlay.desktop_top_bar_height(PlatformKind::Desktop),
            0.0
        );
        let dock = state.overlay.last_dock_rect.unwrap();
        assert_eq!(dock.right(), 1280.0);
        assert!((dock.center().y - 754.0 / 4.0).abs() <= 1.0);
    }

    #[test]
    fn standard_host_sidebar_renders_without_stream_policy_controls() {
        let ctx = egui::Context::default();
        theme::apply_ptfenhanced_theme(&ctx);
        fonts::install_fonts(&ctx, None);

        let data = sample_data();
        let status_fn = |_: &str| EasyTierStatus::Idle;
        let tel_fn = |_: &str| None;
        let mut state = AppUiState::new(PlatformKind::Android);
        state.in_stream = true;
        state.overlay.sidebar_open = true;
        state.overlay.sidebar_tab = SidebarTab::Video;
        state.overlay.host_supports_stream_policy = false;
        state.overlay.live_prefs.stats_hud = pf_custom_client_core::StatsHudMode::Detailed;
        state.overlay.telemetry = StreamHudTelemetry {
            host_name: "OfficialHost".into(),
            route_label: "Direct · 10.0.0.5".into(),
            rtt_ms: 6,
            bitrate_mbps: 18.4,
            fps: 60,
            drs_scale_pct: 100,
            loss_pct: 0.0,
            fec_repaired: 0,
            decode_ms: 1.8,
            codec: "HEVC".into(),
        };

        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(840.0, 390.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(raw, |c| {
            let actions = render_ui(c, &mut state, &data, &status_fn, &tel_fn);
            assert!(actions.is_empty());
        });
        assert!(!out.shapes.is_empty());
    }

    #[test]
    fn ios_platform_renders_launcher_dock_and_sidebar_cleanly() {
        let ctx = egui::Context::default();
        theme::apply_ptfenhanced_theme(&ctx);
        theme::apply_mobile_metrics(&ctx);
        fonts::install_fonts(&ctx, None);

        let data = sample_data();
        let status_fn = |_: &str| EasyTierStatus::ManualWarm;
        let tel_fn = |_: &str| Some(sample_telemetry());
        let mut state = AppUiState::new(PlatformKind::Ios);

        let raw = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1024.0, 768.0),
            )),
            ..Default::default()
        };

        state.active_tab = ActiveTab::Settings;
        let _ = ctx.run(raw(), |c| {
            let _ = render_ui(c, &mut state, &data, &status_fn, &tel_fn);
        });

        state.in_stream = true;
        state.overlay.sidebar_open = false;
        let _ = ctx.run(raw(), |c| {
            let _ = render_ui(c, &mut state, &data, &status_fn, &tel_fn);
        });
        let dock = state.overlay.last_dock_rect.unwrap();
        assert_eq!(dock.right(), 1024.0);
        assert_eq!(dock.center().y, 768.0 / 4.0);

        state.overlay.sidebar_open = true;
        let out = ctx.run(raw(), |c| {
            let _ = render_ui(c, &mut state, &data, &status_fn, &tel_fn);
        });
        assert!(!out.shapes.is_empty());
        assert!(state.overlay.last_sidebar_rect.is_some());
    }
}
