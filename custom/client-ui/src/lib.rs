//! Shared cross-platform `egui` UI (`custom/client-ui`) for Windows portable and Android clients.
//!
//! Renders both the pre-connect launcher (Hosts, Host Detail & Multi-Address List, Connecting &
//! Master-Password Pairing modals, EasyTier TOML Manager, Settings) and the in-stream
//! AssistiveTouch edge dock + slide-over icon+text sidebar.

pub mod fonts;
pub mod launcher;
pub mod modals;
pub mod overlay;
pub mod state;
pub mod theme;
pub mod widgets;

pub use overlay::{DockEdge, StreamHudTelemetry, StreamOverlayState};
pub use state::{
    ActiveTab, AppUiState, ConnectingModalState, PairingMethod, PairingModalState, PlatformKind,
    SafeInsets, SettingsFormDraft, SpecialKeyCombo, UiAction,
};
pub use theme::{apply_mobile_metrics, apply_ptfenhanced_theme};

/// Render the active UI layer (launcher or in-stream overlay) and collect all raised [`UiAction`]s.
pub fn render_ui(
    ctx: &egui::Context,
    state: &mut AppUiState,
    data: &pf_custom_client_core::ClientConfigData,
    et_status: &dyn Fn(&str) -> pf_custom_client_core::EasyTierStatus,
) -> Vec<UiAction> {
    let mut actions = Vec::new();
    if state.in_stream {
        overlay::render_stream_overlay(ctx, state, &mut actions);
    } else {
        launcher::render_launcher(ctx, state, data, et_status, &mut actions);
        modals::render_modals(ctx, state, data, &mut actions);
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use pf_custom_client_core::{
        ClientConfigData, CredentialTtlChoice, EasyTierNetworkProfile, EasyTierStatus,
        HostAddress, HostEntry, StreamPrefs, DEFAULT_PUNKTFUNK_PORT,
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

    #[test]
    fn headless_egui_renders_every_launcher_screen_and_in_stream_sidebar_cleanly() {
        let ctx = egui::Context::default();
        theme::apply_ptfenhanced_theme(&ctx);
        fonts::install_fonts(&ctx, None);

        let data = sample_data();
        let mut state = AppUiState::new(PlatformKind::Desktop);
        let status_fn = |_: &str| EasyTierStatus::Warm { remaining_secs: 180 };

        // 1. Hosts launcher home
        let _ = ctx.run(egui::RawInput::default(), |c| {
            let _ = render_ui(c, &mut state, &data, &status_fn);
        });

        // 2. Host detail multi-address view
        state.selected_host_id = Some("h1".into());
        let _ = ctx.run(egui::RawInput::default(), |c| {
            let _ = render_ui(c, &mut state, &data, &status_fn);
        });

        // 3. EasyTier TOML manager
        state.selected_host_id = None;
        state.active_tab = ActiveTab::EasyTierNetworks;
        state.select_easytier_profile(&data.easytier_profiles[0]);
        let _ = ctx.run(egui::RawInput::default(), |c| {
            let _ = render_ui(c, &mut state, &data, &status_fn);
        });

        // 4. Settings (including Android 13+ Accessibility onboarding)
        state.platform = PlatformKind::Android;
        state.active_tab = ActiveTab::Settings;
        let _ = ctx.run(egui::RawInput::default(), |c| {
            let _ = render_ui(c, &mut state, &data, &status_fn);
        });

        // 5. In-stream AssistiveTouch dock + expanded Slide-Over Sidebar
        state.in_stream = true;
        state.overlay.sidebar_open = true;
        state.overlay.telemetry = StreamHudTelemetry {
            host_name: "工作站-RTX4090".into(),
            route_label: "EasyTier · OfficeMesh".into(),
            rtt_ms: 18,
            bitrate_mbps: 24.5,
            fps: 60,
            drs_scale_pct: 75,
            loss_pct: 0.4,
            fec_pct: 12,
            decode_ms: 2.1,
            codec: "HEVC".into(),
        };
        let out = ctx.run(egui::RawInput::default(), |c| {
            let _ = render_ui(c, &mut state, &data, &status_fn);
        });
        assert!(!out.shapes.is_empty());
    }

    #[test]
    fn phone_portrait_and_tablet_layouts_with_modals_render_cleanly() {
        let ctx = egui::Context::default();
        theme::apply_ptfenhanced_theme(&ctx);
        theme::apply_mobile_metrics(&ctx);
        fonts::install_fonts(&ctx, None);

        let data = sample_data();
        let status_fn = |_: &str| EasyTierStatus::Active;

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
                    let _ = render_ui(c, &mut state, &data, &status_fn);
                });
                assert!(!out.shapes.is_empty());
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
        let status_fn = |_: &str| EasyTierStatus::Active;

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
            // Run two passes so egui settles layout sizes.
            let _ = ctx.run(raw.clone(), |c| {
                let _ = render_ui(c, state, &data, &status_fn);
            });
            let out = ctx.run(raw, |c| {
                let _ = render_ui(c, state, &data, &status_fn);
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

        // 1. Hosts home with multi-address card + huge error banner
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

        // 2. Connecting modal with failed step + trying step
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
                    failed_reason: Some("timed out after 2500ms connecting to 10.16.129.116:9777".into()),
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

        // 3. Pairing modal (Master Password + error) and Add Host modal
        state.connecting_modal = None;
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
            submitting: false,
            error_message: Some("Incorrect password or host unreachable over 10.126.126.123:9777".into()),
        });
        check_no_overflow(&ctx, &mut state, "pairing_modal");

        state.pairing_modal = None;
        state.add_host_modal = Some(state::AddHostDraft {
            first_is_easytier: true,
            first_et_net_id: "et1".into(),
            ..Default::default()
        });
        check_no_overflow(&ctx, &mut state, "add_host_modal");

        // 4. EasyTier tab (with TOML error) & Settings tab
        state.add_host_modal = None;
        state.active_tab = ActiveTab::EasyTierNetworks;
        state.et_name_draft = "MyMesh".into();
        state.et_toml_draft = "invalid = [toml".into();
        check_no_overflow(&ctx, &mut state, "easytier_tab_with_error");

        state.active_tab = ActiveTab::Settings;
        check_no_overflow(&ctx, &mut state, "settings_tab");

        // 5. Large IME bottom inset (soft keyboard open) must never panic/overflow i8 margins
        state.active_tab = ActiveTab::Hosts;
        state.safe_insets.bottom = 310.0;
        state.selected_host_id = Some("h1".into());
        check_no_overflow(&ctx, &mut state, "ime_open_host_detail");
    }

    #[test]
    fn standard_host_sidebar_renders_without_stream_policy_controls() {
        let ctx = egui::Context::default();
        theme::apply_ptfenhanced_theme(&ctx);
        fonts::install_fonts(&ctx, None);

        let data = sample_data();
        let status_fn = |_: &str| EasyTierStatus::Idle;
        let mut state = AppUiState::new(PlatformKind::Android);
        state.in_stream = true;
        state.overlay.sidebar_open = true;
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
            fec_pct: 0,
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
            let actions = render_ui(c, &mut state, &data, &status_fn);
            assert!(actions.is_empty());
        });
        assert!(!out.shapes.is_empty());
    }
}
