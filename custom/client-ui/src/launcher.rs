//! Launcher screens: Hosts Home, Host Detail & Multi-Address List, EasyTier TOML Manager, Settings.

use crate::state::{
    ActiveTab, AddHostDraft, AddressDraft, AppUiState, PlatformKind, SettingsFormDraft, UiAction,
};
use crate::theme;
use crate::widgets::{
    bottom_nav_button, card_frame, error_box, icon_text_button, icon_toggle_row, mono_pill,
    status_badge, ButtonTone, NavIcon,
};
use egui::{CornerRadius, Frame, Margin, RichText, ScrollArea, Stroke, Ui};
use pf_custom_client_core::easytier::preview_toml_metadata;
use pf_custom_client_core::model::new_id;
use pf_custom_client_core::{
    BandwidthMode, ClientConfigData, DrsMode, DrsScale, EasyTierNetworkProfile, EasyTierStatus,
    HostAddress, HostEntry, MouseMode, StreamPrefs, TargetFps, DEFAULT_PUNKTFUNK_PORT,
};

const BANDWIDTH_PRESETS_MBPS: [u32; 6] = [5, 10, 20, 40, 80, 150];
const COMPACT_WIDTH_BP: f32 = 600.0;

fn clamp_i8(v: f32) -> i8 {
    v.round().clamp(0.0, 120.0) as i8
}

pub fn render_launcher(
    ctx: &egui::Context,
    state: &mut AppUiState,
    data: &ClientConfigData,
    et_status: &dyn Fn(&str) -> EasyTierStatus,
    actions: &mut Vec<UiAction>,
) {
    let screen_w = ctx.screen_rect().width();
    let compact = screen_w < COMPACT_WIDTH_BP;
    let ime_open = state.safe_insets.bottom > 100.0;

    render_top_bar(ctx, state, data, et_status, compact);
    if compact && !ime_open {
        render_bottom_nav(ctx, state);
    }

    let insets = state.safe_insets;
    let pad_x = if compact { 12.0 } else { 18.0 };
    let pad_y = if compact { 12.0 } else { 16.0 };
    let central_margin = Margin {
        left: clamp_i8(pad_x + insets.left),
        right: clamp_i8(pad_x + insets.right),
        top: clamp_i8(pad_y),
        bottom: clamp_i8(if compact {
            pad_y
        } else {
            pad_y + insets.bottom
        }),
    };

    egui::CentralPanel::default()
        .frame(Frame::new().fill(theme::SURFACE).inner_margin(central_margin))
        .show(ctx, |ui| {
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .drag_to_scroll(true)
                .show(ui, |ui| {
                    let avail = ui.available_width();
                    let max_content_w = avail.min(1280.0);
                    let side_pad = ((avail - max_content_w) * 0.5).max(0.0);
                    ui.horizontal_top(|ui| {
                        if side_pad > 0.5 {
                            ui.add_space(side_pad);
                        }
                        ui.allocate_ui_with_layout(
                            egui::vec2(max_content_w, 0.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_width(max_content_w);
                                ui.set_max_width(max_content_w);
                                if let Some(err) = state.banner_error.clone() {
                                    if error_box(
                                        ui,
                                        "launcher_banner_err",
                                        "Connection Error",
                                        &err,
                                        128.0,
                                        true,
                                    ) {
                                        state.banner_error = None;
                                    }
                                    ui.add_space(10.0);
                                }

                                match state.active_tab {
                                    ActiveTab::Hosts => {
                                        if let Some(host_id) = state.selected_host_id.clone() {
                                            if let Some(host) =
                                                data.hosts.iter().find(|h| h.id == host_id)
                                            {
                                                render_host_detail(
                                                    ui,
                                                    state,
                                                    host,
                                                    &data.easytier_profiles,
                                                    actions,
                                                );
                                                if ime_open {
                                                    ui.add_space(insets.bottom);
                                                }
                                                return;
                                            }
                                            state.selected_host_id = None;
                                        }
                                        render_hosts_home(ui, state, data, et_status, actions);
                                    }
                                    ActiveTab::EasyTierNetworks => {
                                        render_easytier_manager(
                                            ui, state, data, et_status, actions,
                                        );
                                    }
                                    ActiveTab::Settings => {
                                        render_settings(ui, state, data, actions);
                                    }
                                }
                                if ime_open {
                                    ui.add_space(insets.bottom);
                                }
                            },
                        );
                    });
                });
        });
}

fn render_top_bar(
    ctx: &egui::Context,
    state: &mut AppUiState,
    data: &ClientConfigData,
    et_status: &dyn Fn(&str) -> EasyTierStatus,
    compact: bool,
) {
    let insets = state.safe_insets;
    let margin = Margin {
        left: clamp_i8((if compact { 12.0 } else { 18.0 }) + insets.left),
        right: clamp_i8((if compact { 12.0 } else { 18.0 }) + insets.right),
        top: clamp_i8(10.0 + insets.top),
        bottom: 10,
    };

    egui::TopBottomPanel::top("ptfenhanced_top_nav")
        .frame(
            Frame::new()
                .fill(theme::SURFACE_LOW)
                .stroke(Stroke::new(1.0, theme::OUTLINE))
                .inner_margin(margin),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("◉  PTFEnhanced")
                        .size(if compact { 16.5 } else { 17.5 })
                        .strong()
                        .color(theme::TEXT_PRIMARY),
                );

                if !compact {
                    ui.add_space(12.0);
                    for (tab, icon, label) in [
                        (ActiveTab::Hosts, "🖥", "Hosts"),
                        (ActiveTab::EasyTierNetworks, "◈", "EasyTier Networks"),
                        (ActiveTab::Settings, "⚙", "Settings"),
                    ] {
                        let tone = if state.active_tab == tab {
                            ButtonTone::ActiveSegment
                        } else {
                            ButtonTone::Secondary
                        };
                        if icon_text_button(ui, icon, label, tone).clicked() {
                            state.active_tab = tab;
                            if tab == ActiveTab::Hosts {
                                state.selected_host_id = None;
                            }
                        }
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let add_label = if compact { "Add" } else { "Add Host" };
                    if icon_text_button(ui, "+", add_label, ButtonTone::Primary).clicked() {
                        let mut draft = AddHostDraft::default();
                        if let Some(first_et) = data.easytier_profiles.first() {
                            draft.first_et_net_id = first_et.id.clone();
                        }
                        state.add_host_modal = Some(draft);
                    }

                    // Show warm/active EasyTier no-tun status indicator if any profile is running.
                    if let Some((name, st)) = data.easytier_profiles.iter().find_map(|p| {
                        let s = et_status(&p.id);
                        (!matches!(s, EasyTierStatus::Idle)).then_some((p.name.as_str(), s))
                    }) {
                        let (txt, bg, fg) = match st {
                            EasyTierStatus::Active => (
                                if compact {
                                    "ET Active".to_string()
                                } else {
                                    format!("EasyTier no-tun · {name} Active")
                                },
                                theme::SUCCESS_BG,
                                theme::SUCCESS_FG,
                            ),
                            EasyTierStatus::Warm { remaining_secs } => (
                                if compact {
                                    format!("ET {remaining_secs}s")
                                } else {
                                    format!("EasyTier no-tun · {name} Warm ({remaining_secs}s)")
                                },
                                theme::WARNING_BG,
                                theme::WARNING_FG,
                            ),
                            EasyTierStatus::Starting => (
                                if compact {
                                    "ET...".to_string()
                                } else {
                                    format!("EasyTier no-tun · {name} Starting")
                                },
                                theme::PRIMARY_CONTAINER,
                                theme::ON_PRIMARY_CONTAINER,
                            ),
                            EasyTierStatus::Idle => unreachable!(),
                        };
                        status_badge(ui, "◈", &txt, bg, fg);
                    }
                });
            });
        });
}

fn render_bottom_nav(ctx: &egui::Context, state: &mut AppUiState) {
    let insets = state.safe_insets;
    let margin = Margin {
        left: clamp_i8(8.0 + insets.left),
        right: clamp_i8(8.0 + insets.right),
        top: 6,
        bottom: clamp_i8(6.0 + insets.bottom),
    };

    egui::TopBottomPanel::bottom("ptfenhanced_bottom_nav")
        .frame(
            Frame::new()
                .fill(theme::SURFACE_LOW)
                .stroke(Stroke::new(1.0, theme::OUTLINE))
                .inner_margin(margin),
        )
        .show(ctx, |ui| {
            let gap = 6.0;
            let item_w = ((ui.available_width() - gap * 2.0) / 3.0).max(72.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (tab, icon, label) in [
                    (ActiveTab::Hosts, NavIcon::Hosts, "Hosts"),
                    (ActiveTab::EasyTierNetworks, NavIcon::EasyTier, "EasyTier"),
                    (ActiveTab::Settings, NavIcon::Settings, "Settings"),
                ] {
                    if bottom_nav_button(ui, icon, label, state.active_tab == tab, item_w).clicked()
                    {
                        state.active_tab = tab;
                        if tab == ActiveTab::Hosts {
                            state.selected_host_id = None;
                        }
                    }
                }
            });
        });
}

fn render_hosts_home(
    ui: &mut Ui,
    state: &mut AppUiState,
    data: &ClientConfigData,
    _et_status: &dyn Fn(&str) -> EasyTierStatus,
    actions: &mut Vec<UiAction>,
) {
    ui.vertical(|ui| {
        ui.label(RichText::new("Configured Hosts").size(20.0).strong());
        ui.add(
            egui::Label::new(
                RichText::new(
                    "Select a host to connect with automatic sequential address failover.",
                )
                .size(13.0)
                .color(theme::TEXT_MUTED),
            )
            .wrap(),
        );
    });
    ui.add_space(12.0);

    if data.hosts.is_empty() {
        card_frame().show(ui, |ui| {
            let w = ui.available_width();
            ui.set_width(w);
            ui.set_max_width(w);
            ui.vertical_centered(|ui| {
                ui.add_space(20.0);
                ui.label(RichText::new("No hosts configured yet").size(16.0).strong());
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "Add a Windows 11 host with Direct LAN and/or EasyTier addresses to begin.",
                        )
                        .color(theme::TEXT_MUTED),
                    )
                    .wrap(),
                );
                ui.add_space(10.0);
                if icon_text_button(ui, "+", "Add First Host", ButtonTone::Primary).clicked() {
                    let mut draft = AddHostDraft::default();
                    if let Some(first_et) = data.easytier_profiles.first() {
                        draft.first_et_net_id = first_et.id.clone();
                    }
                    state.add_host_modal = Some(draft);
                }
                ui.add_space(20.0);
            });
        });
        return;
    }

    let now_unix = now_unix_secs();
    let avail = ui.available_width();
    let cols = if avail >= 1060.0 {
        3
    } else if avail >= 640.0 {
        2
    } else {
        1
    };
    let gap = 12.0;
    let card_w = (avail - gap * (cols as f32 - 1.0)) / cols as f32;

    for chunk in data.hosts.chunks(cols) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for host in chunk {
                ui.allocate_ui_with_layout(
                    egui::vec2(card_w, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(card_w);
                        ui.set_max_width(card_w);
                        render_host_card(
                            ui,
                            state,
                            host,
                            &data.easytier_profiles,
                            now_unix,
                            actions,
                        );
                    },
                );
            }
        });
        ui.add_space(gap);
    }
}

fn render_host_card(
    ui: &mut Ui,
    state: &mut AppUiState,
    host: &HostEntry,
    profiles: &[EasyTierNetworkProfile],
    now_unix: i64,
    actions: &mut Vec<UiAction>,
) {
    card_frame().show(ui, |ui| {
        let inner_w = ui.available_width();
        ui.set_width(inner_w);
        ui.set_max_width(inner_w);
        let narrow = inner_w < 420.0;
        if narrow {
            ui.label(RichText::new(format!("🖥  {}", host.name)).size(16.0).strong());
            let types: Vec<&str> = host
                .addresses
                .iter()
                .map(|a| if a.is_easytier() { "EasyTier" } else { "Direct" })
                .collect();
            let summary = format!("{} address(es): {}", host.addresses.len(), types.join(", "));
            ui.label(RichText::new(summary).size(12.0).color(theme::TEXT_MUTED));
            ui.add_space(4.0);
            render_credential_badge(ui, host, now_unix);
        } else {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(format!("🖥  {}", host.name)).size(16.0).strong());
                    let types: Vec<&str> = host
                        .addresses
                        .iter()
                        .map(|a| if a.is_easytier() { "EasyTier" } else { "Direct" })
                        .collect();
                    let summary =
                        format!("{} address(es): {}", host.addresses.len(), types.join(", "));
                    ui.label(RichText::new(summary).size(12.0).color(theme::TEXT_MUTED));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    render_credential_badge(ui, host, now_unix);
                });
            });
        }

        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            for (idx, addr) in host.addresses.iter().take(3).enumerate() {
                let (icon, text) = match addr {
                    HostAddress::Direct { host, port, .. } => {
                        ("⚡", format!("#{} {host}:{port}", idx + 1))
                    }
                    HostAddress::EasyTier {
                        et_net_id,
                        et_ip,
                        port,
                        ..
                    } => {
                        let net = profiles
                            .iter()
                            .find(|p| p.id == *et_net_id)
                            .map(|p| p.name.as_str())
                            .unwrap_or("ETNet");
                        ("◈", format!("#{} {net} {et_ip}:{port}", idx + 1))
                    }
                };
                mono_pill(ui, icon, &text);
            }
            if host.addresses.len() > 3 {
                mono_pill(ui, "+", &format!("{} more", host.addresses.len() - 3));
            }
        });

        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            if icon_text_button(ui, "▶", "Connect", ButtonTone::Primary).clicked() {
                actions.push(UiAction::ConnectAuto(host.id.clone()));
            }
            if !host.is_paired() {
                if let Some(first_addr) = host.addresses.first() {
                    if icon_text_button(ui, "🔑", "Pair", ButtonTone::Secondary).clicked() {
                        actions.push(UiAction::OpenPairModal {
                            host_id: host.id.clone(),
                            address: first_addr.clone(),
                            prefer_pin: false,
                        });
                    }
                }
            }
            if icon_text_button(ui, "✎", "Edit", ButtonTone::Secondary).clicked() {
                state.selected_host_id = Some(host.id.clone());
                state.host_name_draft = host.name.clone();
                state.address_draft = None;
            }
        });
    });
}

fn render_credential_badge(ui: &mut Ui, host: &HostEntry, now_unix: i64) {
    if !host.is_paired() {
        status_badge(
            ui,
            "○",
            "Unpaired",
            theme::SURFACE_HIGH,
            theme::TEXT_MUTED,
        );
    } else if host.is_expired_at(now_unix) {
        status_badge(ui, "⚠", "Expired", theme::DANGER_BG, theme::DANGER_FG);
    } else if let Some(exp) = host.credential_expires_at {
        let rem = (exp - now_unix).max(0);
        let txt = if rem >= 86_400 {
            format!("Expires in {}d", rem / 86_400)
        } else {
            format!("Expires in {}h", (rem / 3600).max(1))
        };
        status_badge(ui, "⏱", &txt, theme::WARNING_BG, theme::WARNING_FG);
    } else {
        status_badge(
            ui,
            "✓",
            "Paired · No Expire",
            theme::SUCCESS_BG,
            theme::SUCCESS_FG,
        );
    }
}

fn render_host_detail(
    ui: &mut Ui,
    state: &mut AppUiState,
    host: &HostEntry,
    profiles: &[EasyTierNetworkProfile],
    actions: &mut Vec<UiAction>,
) {
    let mut updated = host.clone();
    let mut dirty = false;
    let narrow = ui.available_width() < 560.0;

    // Row 1: Back button + Host Name + Credential status
    ui.horizontal_wrapped(|ui| {
        if icon_text_button(ui, "←", "Back", ButtonTone::Secondary).clicked() {
            state.selected_host_id = None;
            state.address_draft = None;
            return;
        }
        ui.add_space(4.0);
        ui.label(RichText::new(&host.name).size(19.0).strong());
        render_credential_badge(ui, host, now_unix_secs());
    });

    ui.add_space(8.0);
    // Row 2: Host-level actions in clean left-to-right wrapped flow (zero overlap)
    ui.horizontal_wrapped(|ui| {
        if icon_text_button(ui, "▶", "Connect Auto", ButtonTone::Primary).clicked() {
            actions.push(UiAction::ConnectAuto(host.id.clone()));
        }
        if !host.is_paired() {
            if let Some(first_addr) = host.addresses.first() {
                if icon_text_button(ui, "🔑", "Pair Host", ButtonTone::Secondary).clicked() {
                    actions.push(UiAction::OpenPairModal {
                        host_id: host.id.clone(),
                        address: first_addr.clone(),
                        prefer_pin: false,
                    });
                }
            }
        } else if icon_text_button(ui, "✕", "Forget Trust", ButtonTone::Secondary).clicked() {
            actions.push(UiAction::ForgetHostCredential(host.id.clone()));
        }
        if icon_text_button(ui, "🗑", "Delete Host", ButtonTone::Danger).clicked() {
            actions.push(UiAction::DeleteHost(host.id.clone()));
            state.selected_host_id = None;
        }
    });

    ui.add_space(12.0);
    card_frame().show(ui, |ui| {
        let w = ui.available_width();
        ui.set_width(w);
        ui.set_max_width(w);
        ui.label(RichText::new("Host Display Name").strong());
        ui.add_space(4.0);
        if narrow {
            ui.add(
                egui::TextEdit::singleline(&mut state.host_name_draft)
                    .desired_width(f32::INFINITY),
            );
            if state.host_name_draft.trim() != host.name
                && !state.host_name_draft.trim().is_empty()
            {
                ui.add_space(6.0);
                if icon_text_button(ui, "💾", "Save Name", ButtonTone::Primary).clicked() {
                    updated.name = state.host_name_draft.trim().to_string();
                    dirty = true;
                }
            }
        } else {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut state.host_name_draft).desired_width(260.0),
                );
                if state.host_name_draft.trim() != host.name
                    && !state.host_name_draft.trim().is_empty()
                    && icon_text_button(ui, "💾", "Save Name", ButtonTone::Primary).clicked()
                {
                    updated.name = state.host_name_draft.trim().to_string();
                    dirty = true;
                }
            });
        }
    });

    ui.add_space(12.0);
    // Ordered Multi-Address List
    card_frame().show(ui, |ui| {
        let w = ui.available_width();
        ui.set_width(w);
        ui.set_max_width(w);
        ui.label(RichText::new("Connection Priority Order").size(16.0).strong());
        ui.add(
            egui::Label::new(
                RichText::new(
                    "Addresses are tried top-to-bottom during automatic failover. All addresses share one pinned credential.",
                )
                .size(12.0)
                .color(theme::TEXT_MUTED),
            )
            .wrap(),
        );
        ui.add_space(8.0);
        if icon_text_button(ui, "+", "Add Address", ButtonTone::Primary).clicked() {
            let mut draft = AddressDraft::default();
            if let Some(first_et) = profiles.first() {
                draft.et_net_id = first_et.id.clone();
            }
            state.address_draft = Some(draft);
        }

        ui.add_space(10.0);
        let len = updated.addresses.len();
        let mut move_up: Option<usize> = None;
        let mut move_down: Option<usize> = None;
        let mut remove_idx: Option<usize> = None;

        for (idx, addr) in updated.addresses.iter().enumerate() {
            Frame::new()
                .fill(theme::SURFACE_LOW)
                .stroke(Stroke::new(1.0, theme::OUTLINE))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    let aw = ui.available_width();
                    ui.set_width(aw);
                    ui.set_max_width(aw);
                    // Row 1: Priority index + address type badge + endpoint pill + note
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!("#{}", idx + 1))
                                .monospace()
                                .strong()
                                .color(theme::ELECTRIC_BLUE),
                        );
                        match addr {
                            HostAddress::Direct {
                                label, host, port, ..
                            } => {
                                status_badge(
                                    ui,
                                    "⚡",
                                    "Direct",
                                    theme::PRIMARY_CONTAINER,
                                    theme::ON_PRIMARY_CONTAINER,
                                );
                                mono_pill(ui, "●", &format!("{host}:{port}"));
                                if let Some(note) = label.as_deref().filter(|s| !s.is_empty()) {
                                    ui.label(RichText::new(note).color(theme::TEXT_MUTED));
                                }
                            }
                            HostAddress::EasyTier {
                                label,
                                et_net_id,
                                et_ip,
                                port,
                                ..
                            } => {
                                let net_name = profiles
                                    .iter()
                                    .find(|p| p.id == *et_net_id)
                                    .map(|p| p.name.as_str())
                                    .unwrap_or("Unknown ETNet");
                                status_badge(
                                    ui,
                                    "◈",
                                    &format!("EasyTier · {net_name}"),
                                    theme::SUCCESS_BG,
                                    theme::SUCCESS_FG,
                                );
                                mono_pill(ui, "●", &format!("{et_ip}:{port}"));
                                if let Some(note) = label.as_deref().filter(|s| !s.is_empty()) {
                                    ui.label(RichText::new(note).color(theme::TEXT_MUTED));
                                }
                            }
                        }
                    });

                    ui.add_space(8.0);
                    // Row 2: Clean non-overlapping action row
                    ui.horizontal_wrapped(|ui| {
                        if icon_text_button(ui, "▶", "Connect", ButtonTone::Primary).clicked() {
                            actions.push(UiAction::ConnectSpecific {
                                host_id: host.id.clone(),
                                address_id: addr.id().to_string(),
                            });
                        }
                        if !host.is_paired()
                            && icon_text_button(ui, "🔑", "Pair", ButtonTone::Secondary).clicked()
                        {
                            actions.push(UiAction::OpenPairModal {
                                host_id: host.id.clone(),
                                address: addr.clone(),
                                prefer_pin: false,
                            });
                        }
                        if icon_text_button(ui, "✎", "Edit", ButtonTone::Secondary).clicked() {
                            state.address_draft = Some(match addr {
                                HostAddress::Direct {
                                    id,
                                    label,
                                    host,
                                    port,
                                } => AddressDraft {
                                    editing_id: Some(id.clone()),
                                    is_easytier: false,
                                    label: label.clone().unwrap_or_default(),
                                    host_or_ip: host.clone(),
                                    et_net_id: profiles
                                        .first()
                                        .map(|p| p.id.clone())
                                        .unwrap_or_default(),
                                    port_text: port.to_string(),
                                },
                                HostAddress::EasyTier {
                                    id,
                                    label,
                                    et_net_id,
                                    et_ip,
                                    port,
                                } => AddressDraft {
                                    editing_id: Some(id.clone()),
                                    is_easytier: true,
                                    label: label.clone().unwrap_or_default(),
                                    host_or_ip: et_ip.clone(),
                                    et_net_id: et_net_id.clone(),
                                    port_text: port.to_string(),
                                },
                            });
                        }
                        if idx > 0
                            && icon_text_button(ui, "↑", "Up", ButtonTone::Secondary).clicked()
                        {
                            move_up = Some(idx);
                        }
                        if idx + 1 < len
                            && icon_text_button(ui, "↓", "Down", ButtonTone::Secondary).clicked()
                        {
                            move_down = Some(idx);
                        }
                        if icon_text_button(ui, "🗑", "Delete", ButtonTone::Danger).clicked() {
                            remove_idx = Some(idx);
                        }
                    });
                });
            ui.add_space(6.0);
        }

        if let Some(i) = move_up {
            updated.move_address_up(i);
            dirty = true;
        }
        if let Some(i) = move_down {
            updated.move_address_down(i);
            dirty = true;
        }
        if let Some(i) = remove_idx {
            updated.addresses.remove(i);
            dirty = true;
        }

        // Inline Add / Edit Address form
        if let Some(mut draft) = state.address_draft.clone() {
            let mut close_draft = false;
            ui.add_space(6.0);
            Frame::new()
                .fill(theme::SURFACE_HIGH)
                .stroke(Stroke::new(1.0, theme::ELECTRIC_BLUE))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    let fw = ui.available_width();
                    ui.set_width(fw);
                    ui.set_max_width(fw);
                    ui.label(
                        RichText::new(if draft.editing_id.is_some() {
                            "Edit Address"
                        } else {
                            "New Address"
                        })
                        .strong(),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if icon_text_button(
                            ui,
                            "⚡",
                            "Direct",
                            if !draft.is_easytier {
                                ButtonTone::ActiveSegment
                            } else {
                                ButtonTone::Secondary
                            },
                        )
                        .clicked()
                        {
                            draft.is_easytier = false;
                        }
                        if icon_text_button(
                            ui,
                            "◈",
                            "EasyTier (no-tun)",
                            if draft.is_easytier {
                                ButtonTone::ActiveSegment
                            } else {
                                ButtonTone::Secondary
                            },
                        )
                        .clicked()
                        {
                            draft.is_easytier = true;
                        }
                    });

                    if draft.is_easytier {
                        ui.add_space(6.0);
                        ui.label("EasyTier Network:");
                        let selected_name = profiles
                            .iter()
                            .find(|p| p.id == draft.et_net_id)
                            .map(|p| p.name.as_str())
                            .unwrap_or("Select ETNet Profile");
                        egui::ComboBox::from_id_salt("addr_et_net_combo")
                            .width(if narrow { ui.available_width() } else { 240.0 })
                            .selected_text(selected_name)
                            .show_ui(ui, |ui| {
                                for p in profiles {
                                    ui.selectable_value(
                                        &mut draft.et_net_id,
                                        p.id.clone(),
                                        &p.name,
                                    );
                                }
                            });
                    }

                    ui.add_space(6.0);
                    if narrow {
                        ui.label(if draft.is_easytier {
                            "EasyTier IP & Port:"
                        } else {
                            "Host / IP & Port:"
                        });
                        let host_w = (ui.available_width() - 96.0).max(120.0);
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut draft.host_or_ip)
                                    .desired_width(host_w)
                                    .hint_text(if draft.is_easytier {
                                        "10.126.126.2"
                                    } else {
                                        "192.168.1.50"
                                    }),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut draft.port_text)
                                    .desired_width(72.0),
                            );
                        });
                        ui.add_space(4.0);
                        ui.label("Note:");
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.label)
                                .desired_width(f32::INFINITY)
                                .hint_text("Home LAN / Campus"),
                        );
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(if draft.is_easytier {
                                "EasyTier IP:"
                            } else {
                                "Host / IP:"
                            });
                            ui.add(
                                egui::TextEdit::singleline(&mut draft.host_or_ip)
                                    .desired_width(190.0)
                                    .hint_text(if draft.is_easytier {
                                        "10.126.126.2"
                                    } else {
                                        "192.168.1.50"
                                    }),
                            );
                            ui.label("Port:");
                            ui.add(
                                egui::TextEdit::singleline(&mut draft.port_text)
                                    .desired_width(70.0),
                            );
                            ui.label("Note:");
                            ui.add(
                                egui::TextEdit::singleline(&mut draft.label)
                                    .desired_width(140.0)
                                    .hint_text("Home LAN / Campus"),
                            );
                        });
                    }

                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        if icon_text_button(ui, "💾", "Save Address", ButtonTone::Primary).clicked()
                        {
                            let port = draft
                                .port_text
                                .trim()
                                .parse::<u16>()
                                .unwrap_or(DEFAULT_PUNKTFUNK_PORT);
                            let note = (!draft.label.trim().is_empty())
                                .then(|| draft.label.trim().to_string());
                            let addr_id = draft
                                .editing_id
                                .clone()
                                .unwrap_or_else(|| new_id("addr"));
                            if !draft.host_or_ip.trim().is_empty()
                                && (!draft.is_easytier || !draft.et_net_id.is_empty())
                            {
                                let built = if draft.is_easytier {
                                    HostAddress::EasyTier {
                                        id: addr_id.clone(),
                                        label: note,
                                        et_net_id: draft.et_net_id.clone(),
                                        et_ip: draft.host_or_ip.trim().to_string(),
                                        port,
                                    }
                                } else {
                                    HostAddress::Direct {
                                        id: addr_id.clone(),
                                        label: note,
                                        host: draft.host_or_ip.trim().to_string(),
                                        port,
                                    }
                                };
                                if let Some(slot) =
                                    updated.addresses.iter_mut().find(|a| a.id() == addr_id)
                                {
                                    *slot = built;
                                } else {
                                    updated.addresses.push(built);
                                }
                                dirty = true;
                                close_draft = true;
                            }
                        }
                        if icon_text_button(ui, "✕", "Cancel", ButtonTone::Secondary).clicked() {
                            close_draft = true;
                        }
                    });
                });
            state.address_draft = (!close_draft).then_some(draft);
        }
    });

    ui.add_space(12.0);
    // Pre-Connect Stream Defaults
    card_frame().show(ui, |ui| {
        let w = ui.available_width();
        ui.set_width(w);
        ui.set_max_width(w);
        ui.label(RichText::new("⚙  Stream Defaults").size(16.0).strong());
        ui.add(
            egui::Label::new(
                RichText::new(
                    "Applied before connect and hot-switchable mid-stream from the sidebar.",
                )
                .size(12.0)
                .color(theme::TEXT_MUTED),
            )
            .wrap(),
        );
        ui.add_space(8.0);
        if render_stream_prefs_controls(ui, &mut updated.default_stream_prefs) {
            dirty = true;
        }
    });

    if dirty {
        actions.push(UiAction::SaveHost(updated));
    }
}

/// Shared stream quality & input preferences controls reused by Host Detail and Sidebar.
pub fn render_stream_prefs_controls(ui: &mut Ui, prefs: &mut StreamPrefs) -> bool {
    let mut changed = false;

    ui.label(RichText::new("Bandwidth Mode").strong().size(13.0));
    ui.horizontal_wrapped(|ui| {
        let is_auto = matches!(prefs.bandwidth_mode, BandwidthMode::Auto);
        if icon_text_button(
            ui,
            "✦",
            "Auto (Adaptive)",
            if is_auto {
                ButtonTone::ActiveSegment
            } else {
                ButtonTone::Secondary
            },
        )
        .clicked()
            && !is_auto
        {
            prefs.bandwidth_mode = BandwidthMode::Auto;
            changed = true;
        }
        if icon_text_button(
            ui,
            "⚡",
            "Fixed (Manual)",
            if !is_auto {
                ButtonTone::ActiveSegment
            } else {
                ButtonTone::Secondary
            },
        )
        .clicked()
            && is_auto
        {
            prefs.bandwidth_mode = BandwidthMode::Fixed(prefs.fixed_bitrate_kbps.max(5_000));
            changed = true;
        }
    });

    if let BandwidthMode::Fixed(ref mut kbps) = prefs.bandwidth_mode {
        let mut mbps = (*kbps / 1_000).clamp(5, 150);
        ui.horizontal(|ui| {
            if ui
                .add(egui::Slider::new(&mut mbps, 5..=150).suffix(" Mbps"))
                .changed()
            {
                *kbps = mbps * 1_000;
                prefs.fixed_bitrate_kbps = *kbps;
                changed = true;
            }
        });
        ui.horizontal_wrapped(|ui| {
            for preset in BANDWIDTH_PRESETS_MBPS {
                let active = *kbps == preset * 1_000;
                if icon_text_button(
                    ui,
                    "⚡",
                    &format!("{preset}M"),
                    if active {
                        ButtonTone::ActiveSegment
                    } else {
                        ButtonTone::Secondary
                    },
                )
                .clicked()
                {
                    *kbps = preset * 1_000;
                    prefs.fixed_bitrate_kbps = *kbps;
                    changed = true;
                }
            }
        });
    }

    ui.add_space(6.0);
    ui.label(RichText::new("Target Framerate (FPS)").strong().size(13.0));
    ui.horizontal_wrapped(|ui| {
        for fps in TargetFps::ALL {
            let icon = match fps {
                TargetFps::Native => "🖥",
                TargetFps::Fps120 => "⚡",
                _ => "⏱",
            };
            let tone = if prefs.target_fps == fps {
                ButtonTone::ActiveSegment
            } else {
                ButtonTone::Secondary
            };
            if icon_text_button(ui, icon, fps.label(), tone).clicked() && prefs.target_fps != fps {
                prefs.target_fps = fps;
                changed = true;
            }
        }
    });

    ui.add_space(6.0);
    ui.label(RichText::new("Quality Scale (DRS Clarity)").strong().size(13.0));
    ui.horizontal_wrapped(|ui| {
        for (mode, icon, label) in [
            (DrsMode::Auto, "✦", "Auto"),
            (DrsMode::Manual(DrsScale::Full), "▣", "100%"),
            (DrsMode::Manual(DrsScale::ThreeQuarter), "◩", "75%"),
            (DrsMode::Manual(DrsScale::Half), "◫", "50%"),
        ] {
            let tone = if prefs.quality_scale == mode {
                ButtonTone::ActiveSegment
            } else {
                ButtonTone::Secondary
            };
            if icon_text_button(ui, icon, label, tone).clicked() && prefs.quality_scale != mode {
                prefs.quality_scale = mode;
                changed = true;
            }
        }
    });

    ui.add_space(6.0);
    if icon_toggle_row(
        ui,
        "A",
        "HEVC 4:4:4 (Sharp Office Text)",
        &mut prefs.hevc_444,
    ) {
        changed = true;
    }
    ui.add(
        egui::Label::new(
            RichText::new("Codec Policy: Hardware HEVC / AV1 / H.264 (PyroWave never auto-selected on EasyTier or Auto bandwidth).")
                .size(11.5)
                .color(theme::TEXT_MUTED),
        )
        .wrap(),
    );

    ui.add_space(6.0);
    if render_mouse_mode_controls(ui, prefs) {
        changed = true;
    }

    changed
}

/// Live in-stream Network & Quality controls inside the slide-over sidebar.
/// Hides PTFEnhanced-only mid-stream policy controls when connected to a standard host.
pub fn render_in_stream_prefs_controls(
    ui: &mut Ui,
    prefs: &mut StreamPrefs,
    host_supports_stream_policy: bool,
) -> bool {
    let mut changed = false;

    if host_supports_stream_policy {
        ui.label(RichText::new("Bandwidth Mode").strong().size(13.0));
        ui.horizontal_wrapped(|ui| {
            let is_auto = matches!(prefs.bandwidth_mode, BandwidthMode::Auto);
            if icon_text_button(
                ui,
                "✦",
                "Auto (Adaptive)",
                if is_auto {
                    ButtonTone::ActiveSegment
                } else {
                    ButtonTone::Secondary
                },
            )
            .clicked()
                && !is_auto
            {
                prefs.bandwidth_mode = BandwidthMode::Auto;
                changed = true;
            }
            if icon_text_button(
                ui,
                "⚡",
                "Fixed (Manual)",
                if !is_auto {
                    ButtonTone::ActiveSegment
                } else {
                    ButtonTone::Secondary
                },
            )
            .clicked()
                && is_auto
            {
                prefs.bandwidth_mode = BandwidthMode::Fixed(prefs.fixed_bitrate_kbps.max(5_000));
                changed = true;
            }
        });

        if let BandwidthMode::Fixed(ref mut kbps) = prefs.bandwidth_mode {
            let mut mbps = (*kbps / 1_000).clamp(5, 150);
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Slider::new(&mut mbps, 5..=150).suffix(" Mbps"))
                    .changed()
                {
                    *kbps = mbps * 1_000;
                    prefs.fixed_bitrate_kbps = *kbps;
                    changed = true;
                }
            });
            ui.horizontal_wrapped(|ui| {
                for preset in BANDWIDTH_PRESETS_MBPS {
                    let active = *kbps == preset * 1_000;
                    if icon_text_button(
                        ui,
                        "⚡",
                        &format!("{preset}M"),
                        if active {
                            ButtonTone::ActiveSegment
                        } else {
                            ButtonTone::Secondary
                        },
                    )
                    .clicked()
                    {
                        *kbps = preset * 1_000;
                        prefs.fixed_bitrate_kbps = *kbps;
                        changed = true;
                    }
                }
            });
        }

        ui.add_space(6.0);
        ui.label(RichText::new("Target Framerate (FPS)").strong().size(13.0));
        ui.horizontal_wrapped(|ui| {
            for fps in TargetFps::ALL {
                let icon = match fps {
                    TargetFps::Native => "🖥",
                    TargetFps::Fps120 => "⚡",
                    _ => "⏱",
                };
                let tone = if prefs.target_fps == fps {
                    ButtonTone::ActiveSegment
                } else {
                    ButtonTone::Secondary
                };
                if icon_text_button(ui, icon, fps.label(), tone).clicked() && prefs.target_fps != fps
                {
                    prefs.target_fps = fps;
                    changed = true;
                }
            }
        });

        ui.add_space(6.0);
        ui.label(RichText::new("Quality Scale (DRS Clarity)").strong().size(13.0));
        ui.horizontal_wrapped(|ui| {
            for (mode, icon, label) in [
                (DrsMode::Auto, "✦", "Auto"),
                (DrsMode::Manual(DrsScale::Full), "▣", "100%"),
                (DrsMode::Manual(DrsScale::ThreeQuarter), "◩", "75%"),
                (DrsMode::Manual(DrsScale::Half), "◫", "50%"),
            ] {
                let tone = if prefs.quality_scale == mode {
                    ButtonTone::ActiveSegment
                } else {
                    ButtonTone::Secondary
                };
                if icon_text_button(ui, icon, label, tone).clicked() && prefs.quality_scale != mode
                {
                    prefs.quality_scale = mode;
                    changed = true;
                }
            }
        });
    } else {
        ui.add(
            egui::Label::new(
                RichText::new(
                    "Standard Punktfunk host detected — live bitrate, FPS & scale controls require a PTFEnhanced host.",
                )
                .size(12.0)
                .color(theme::TEXT_MUTED),
            )
            .wrap(),
        );
    }

    ui.add_space(6.0);
    if render_mouse_mode_controls(ui, prefs) {
        changed = true;
    }

    changed
}

fn render_mouse_mode_controls(ui: &mut Ui, prefs: &mut StreamPrefs) -> bool {
    let mut changed = false;
    ui.label(RichText::new("Mouse Mode").strong().size(13.0));
    ui.horizontal_wrapped(|ui| {
        for (mode, icon, label) in [
            (MouseMode::Desktop, "🖱", "Desktop"),
            (MouseMode::GameCapture, "🎮", "Game Capture"),
        ] {
            let tone = if prefs.mouse_mode == mode {
                ButtonTone::ActiveSegment
            } else {
                ButtonTone::Secondary
            };
            if icon_text_button(ui, icon, label, tone).clicked() && prefs.mouse_mode != mode {
                prefs.mouse_mode = mode;
                changed = true;
            }
        }
    });
    changed
}

fn render_easytier_manager(
    ui: &mut Ui,
    state: &mut AppUiState,
    data: &ClientConfigData,
    et_status: &dyn Fn(&str) -> EasyTierStatus,
    actions: &mut Vec<UiAction>,
) {
    ui.label(RichText::new("EasyTier Network Profiles").size(20.0).strong());
    ui.add(
        egui::Label::new(
            RichText::new(
                "Import or paste EasyTier TOML profiles. Client enforces no_tun = true automatically.",
            )
            .size(13.0)
            .color(theme::TEXT_MUTED),
        )
        .wrap(),
    );
    ui.add_space(8.0);
    if icon_text_button(ui, "+", "New Profile", ButtonTone::Primary).clicked() {
        state.selected_et_id = Some(new_id("etnet"));
        state.et_name_draft = "OfficeMesh".to_string();
        state.et_toml_draft = concat!(
            "dhcp = true\n",
            "listeners = []\n\n",
            "[network_identity]\n",
            "network_name = \"my-mesh\"\n",
            "network_secret = \"\"\n\n",
            "[[peer]]\n",
            "uri = \"tcp://public.easytier.top:11010\"\n"
        )
        .to_string();
    }

    ui.add_space(12.0);
    let side_by_side = ui.available_width() >= 720.0;
    if side_by_side {
        let total = ui.available_width();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(260.0, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(260.0);
                    ui.set_max_width(260.0);
                    render_et_list(ui, state, data, et_status);
                },
            );
            let right_w = (total - 272.0).max(320.0);
            ui.allocate_ui_with_layout(
                egui::vec2(right_w, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(right_w);
                    ui.set_max_width(right_w);
                    render_et_editor(ui, state, data, actions);
                },
            );
        });
    } else {
        render_et_list(ui, state, data, et_status);
        ui.add_space(12.0);
        render_et_editor(ui, state, data, actions);
    }
}

fn render_et_list(
    ui: &mut Ui,
    state: &mut AppUiState,
    data: &ClientConfigData,
    et_status: &dyn Fn(&str) -> EasyTierStatus,
) {
    card_frame().show(ui, |ui| {
        let w = ui.available_width();
        ui.set_width(w);
        ui.set_max_width(w);
        ui.label(RichText::new("Saved ETNet Profiles").strong());
        ui.add_space(6.0);
        if data.easytier_profiles.is_empty() {
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "No EasyTier profiles yet. Tap 'New Profile' or import a .toml file.",
                    )
                    .color(theme::TEXT_MUTED)
                    .size(12.5),
                )
                .wrap(),
            );
        }
        for profile in &data.easytier_profiles {
            let selected = state.selected_et_id.as_deref() == Some(profile.id.as_str());
            let st = et_status(&profile.id);
            Frame::new()
                .fill(if selected {
                    theme::PRIMARY_CONTAINER
                } else {
                    theme::SURFACE_LOW
                })
                .stroke(Stroke::new(
                    1.0,
                    if selected {
                        theme::ELECTRIC_BLUE
                    } else {
                        theme::OUTLINE
                    },
                ))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    let rw = ui.available_width();
                    ui.set_width(rw);
                    ui.set_max_width(rw);
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(selected, RichText::new(&profile.name).strong())
                            .clicked()
                        {
                            state.select_easytier_profile(profile);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            match st {
                                EasyTierStatus::Active => status_badge(
                                    ui,
                                    "●",
                                    "Active",
                                    theme::SUCCESS_BG,
                                    theme::SUCCESS_FG,
                                ),
                                EasyTierStatus::Warm { remaining_secs } => status_badge(
                                    ui,
                                    "⚡",
                                    &format!("Warm {remaining_secs}s"),
                                    theme::WARNING_BG,
                                    theme::WARNING_FG,
                                ),
                                EasyTierStatus::Starting => status_badge(
                                    ui,
                                    "●",
                                    "Starting",
                                    theme::PRIMARY_CONTAINER,
                                    theme::ON_PRIMARY_CONTAINER,
                                ),
                                EasyTierStatus::Idle => status_badge(
                                    ui,
                                    "○",
                                    "Idle",
                                    theme::SURFACE_HIGH,
                                    theme::TEXT_MUTED,
                                ),
                            }
                        });
                    });
                });
            ui.add_space(6.0);
        }
    });
}

fn render_et_editor(
    ui: &mut Ui,
    state: &mut AppUiState,
    data: &ClientConfigData,
    actions: &mut Vec<UiAction>,
) {
    let narrow = ui.available_width() < 520.0;
    card_frame().show(ui, |ui| {
        let w = ui.available_width();
        ui.set_width(w);
        ui.set_max_width(w);
        ui.label(RichText::new("Profile Name").strong());
        ui.add_space(4.0);
        ui.add(
            egui::TextEdit::singleline(&mut state.et_name_draft)
                .desired_width(if narrow { f32::INFINITY } else { 240.0 })
                .hint_text("OfficeMesh"),
        );
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if icon_text_button(ui, "📂", "Import .toml", ButtonTone::Secondary).clicked() {
                actions.push(UiAction::PickTomlFile);
            }
            if icon_text_button(ui, "💾", "Save Profile", ButtonTone::Primary).clicked()
                && !state.et_name_draft.trim().is_empty()
            {
                let id = state
                    .selected_et_id
                    .clone()
                    .unwrap_or_else(|| new_id("etnet"));
                state.selected_et_id = Some(id.clone());
                actions.push(UiAction::SaveEasyTierProfile(EasyTierNetworkProfile {
                    id,
                    name: state.et_name_draft.trim().to_string(),
                    raw_toml: state.et_toml_draft.clone(),
                }));
            }
            if let Some(id) = state.selected_et_id.clone() {
                if data.easytier_profiles.iter().any(|p| p.id == id)
                    && icon_text_button(ui, "🗑", "Delete", ButtonTone::Danger).clicked()
                {
                    actions.push(UiAction::DeleteEasyTierProfile(id));
                    state.selected_et_id = None;
                    state.et_name_draft.clear();
                    state.et_toml_draft.clear();
                }
            }
        });

        ui.add_space(8.0);
        ui.label(RichText::new("Configuration (TOML)").strong().size(13.0));
        ui.add(
            egui::TextEdit::multiline(&mut state.et_toml_draft)
                .font(egui::TextStyle::Monospace)
                .desired_rows(if narrow { 10 } else { 14 })
                .desired_width(f32::INFINITY),
        );

        ui.add_space(8.0);
        match preview_toml_metadata(&state.et_toml_draft) {
            Ok(net_name) => {
                let msg = match net_name {
                    Some(n) => format!(
                        "ℹ  Valid TOML (network: {n}). Strictly enforced in no-tun mode (flags.no_tun = true, userspace smoltcp UDP port_forward)."
                    ),
                    None => "ℹ  Valid TOML. Strictly enforced in no-tun mode (zero WinTun / VpnService).".to_string(),
                };
                Frame::new()
                    .fill(theme::PRIMARY_CONTAINER)
                    .stroke(Stroke::new(1.0, theme::ELECTRIC_BLUE))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        let iw = ui.available_width();
                        ui.set_width(iw);
                        ui.set_max_width(iw);
                        ui.add(
                            egui::Label::new(
                                RichText::new(msg)
                                    .size(12.0)
                                    .color(theme::ON_PRIMARY_CONTAINER),
                            )
                            .wrap(),
                        );
                    });
            }
            Err(e) => {
                let err_msg = pf_custom_client_core::format_concise_error(&e);
                error_box(ui, "et_toml_err", "TOML Syntax Error", &err_msg, 96.0, false);
            }
        }
    });
}

fn render_numeric_setting(ui: &mut Ui, label: &str, value: &mut String, unit_hint: &str) {
    ui.label(RichText::new(label).size(12.5).color(theme::TEXT_MUTED));
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(value).desired_width(120.0));
        ui.label(
            RichText::new(unit_hint)
                .size(12.0)
                .color(theme::TEXT_MUTED),
        );
    });
    ui.add_space(8.0);
}

fn render_settings(
    ui: &mut Ui,
    state: &mut AppUiState,
    data: &ClientConfigData,
    actions: &mut Vec<UiAction>,
) {
    let draft = state
        .settings_draft
        .get_or_insert_with(|| SettingsFormDraft::from_settings(&data.settings));
    let narrow = ui.available_width() < 540.0;

    ui.label(RichText::new("Client Settings").size(20.0).strong());
    ui.add_space(10.0);

    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(RichText::new("Connection & Failover").size(15.0).strong());
        ui.add_space(8.0);

        if narrow {
            ui.label(RichText::new("Client Device Name").size(12.5).color(theme::TEXT_MUTED));
            ui.add(egui::TextEdit::singleline(&mut draft.device_name).desired_width(f32::INFINITY));
            ui.add_space(8.0);

            if state.platform == PlatformKind::Desktop {
                ui.label(
                    RichText::new("Sidebar Toggle Hotkey")
                        .size(12.5)
                        .color(theme::TEXT_MUTED),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut draft.sidebar_hotkey)
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(8.0);
            }

            render_numeric_setting(
                ui,
                "Direct Address Timeout",
                &mut draft.direct_timeout_ms,
                "ms (500–10000)",
            );
            render_numeric_setting(
                ui,
                "EasyTier Cold-Start Timeout",
                &mut draft.easytier_cold_timeout_ms,
                "ms (4000–15000)",
            );
            render_numeric_setting(
                ui,
                "EasyTier Warm Timeout",
                &mut draft.easytier_warm_timeout_ms,
                "ms (1000–8000)",
            );
            render_numeric_setting(
                ui,
                "EasyTier Warm Keepalive",
                &mut draft.easytier_keepalive_secs,
                "sec (60–600)",
            );
            render_numeric_setting(
                ui,
                "EasyTier Tunnel Wire MTU Cap",
                &mut draft.easytier_wire_mtu,
                "bytes (1200–1280)",
            );
        } else {
            egui::Grid::new("settings_grid")
                .num_columns(2)
                .spacing([16.0, 10.0])
                .show(ui, |ui| {
                    ui.label("Client Device Name:");
                    ui.add(egui::TextEdit::singleline(&mut draft.device_name).desired_width(240.0));
                    ui.end_row();

                    if state.platform == PlatformKind::Desktop {
                        ui.label("Sidebar Toggle Hotkey:");
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.sidebar_hotkey)
                                .desired_width(240.0),
                        );
                        ui.end_row();
                    }

                    ui.label("Direct Address Timeout:");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.direct_timeout_ms)
                                .desired_width(110.0),
                        );
                        ui.label(
                            RichText::new("ms (500–10000)")
                                .size(12.0)
                                .color(theme::TEXT_MUTED),
                        );
                    });
                    ui.end_row();

                    ui.label("EasyTier Cold-Start Timeout:");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.easytier_cold_timeout_ms)
                                .desired_width(110.0),
                        );
                        ui.label(
                            RichText::new("ms (4000–15000)")
                                .size(12.0)
                                .color(theme::TEXT_MUTED),
                        );
                    });
                    ui.end_row();

                    ui.label("EasyTier Warm Timeout:");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.easytier_warm_timeout_ms)
                                .desired_width(110.0),
                        );
                        ui.label(
                            RichText::new("ms (1000–8000)")
                                .size(12.0)
                                .color(theme::TEXT_MUTED),
                        );
                    });
                    ui.end_row();

                    ui.label("EasyTier Warm Keepalive:");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.easytier_keepalive_secs)
                                .desired_width(110.0),
                        );
                        ui.label(
                            RichText::new("sec (60–600)")
                                .size(12.0)
                                .color(theme::TEXT_MUTED),
                        );
                    });
                    ui.end_row();

                    ui.label("EasyTier Tunnel Wire MTU Cap:");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.easytier_wire_mtu)
                                .desired_width(110.0),
                        );
                        ui.label(
                            RichText::new("bytes (1200–1280)")
                                .size(12.0)
                                .color(theme::TEXT_MUTED),
                        );
                    });
                    ui.end_row();
                });
        }

        ui.add_space(6.0);
        if icon_text_button(ui, "💾", "Save Settings", ButtonTone::Primary).clicked() {
            let saved = draft.to_settings(&data.settings);
            *draft = SettingsFormDraft::from_settings(&saved);
            actions.push(UiAction::SaveSettings(saved));
        }
    });

    if state.platform == PlatformKind::Android {
        ui.add_space(12.0);
        card_frame().show(ui, |ui| {
            let w = ui.available_width();
            ui.set_width(w);
            ui.set_max_width(w);
            ui.add(
                egui::Label::new(
                    RichText::new("⌨  Android External Keyboard (AccessibilityService)")
                        .size(15.0)
                        .strong(),
                )
                .wrap(),
            );
            ui.add_space(6.0);
            if state.android_accessibility_active {
                status_badge(ui, "✓", "Active", theme::SUCCESS_BG, theme::SUCCESS_FG);
            } else {
                status_badge(
                    ui,
                    "⚠",
                    "Not Enabled",
                    theme::WARNING_BG,
                    theme::WARNING_FG,
                );
            }
            ui.add_space(6.0);
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Intercepts Alt+Tab, Win/Meta, Esc, and language keys ONLY while streaming is in the foreground.",
                    )
                    .size(12.5)
                    .color(theme::TEXT_MUTED),
                )
                .wrap(),
            );
            ui.add_space(6.0);
            ui.label(RichText::new("Android 13+ Sideload Onboarding Steps:").strong());
            ui.add(egui::Label::new("1. Tap 'Open App Info' below.").wrap());
            ui.add(
                egui::Label::new(
                    "2. Tap the ⋮ menu in the top-right corner → 'Allow restricted settings'.",
                )
                .wrap(),
            );
            ui.add(
                egui::Label::new(
                    "3. Return and tap 'Open Accessibility Settings' → enable Punktfunk Key Capture.",
                )
                .wrap(),
            );
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if icon_text_button(ui, "ℹ", "Open App Info", ButtonTone::Secondary).clicked() {
                    actions.push(UiAction::OpenAndroidAppInfo);
                }
                if icon_text_button(
                    ui,
                    "⌨",
                    "Open Accessibility Settings",
                    ButtonTone::Primary,
                )
                .clicked()
                {
                    actions.push(UiAction::OpenAndroidAccessibilitySettings);
                }
            });
        });
    }
}

fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
