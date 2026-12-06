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
}
