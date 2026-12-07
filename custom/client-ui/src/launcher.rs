//! Launcher screens: Hosts Home, Host Detail & Multi-Address List, EasyTier TOML Manager + Telemetry, Settings.

use crate::i18n::{
    format_address_summary, format_expires_days, format_expires_hours, format_more_count,
    format_warm_secs, fps_label, tr, ui_language_label, Lang,
};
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
    format_bytes, format_rate, BandwidthMode, ClientConfigData, DisplayModePref, DrsMode, DrsScale,
    EasyTierNetworkProfile, EasyTierNetworkTelemetry, EasyTierStatus, HostAddress, HostEntry,
    MouseMode, ResolutionPref, StreamPrefs, TargetFps, TouchMode, UiLanguage,
    DEFAULT_PUNKTFUNK_PORT,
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
    et_telemetry: &dyn Fn(&str) -> Option<EasyTierNetworkTelemetry>,
    actions: &mut Vec<UiAction>,
) {
    let lang = state.active_lang;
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
                                        lang,
                                        "launcher_banner_err",
                                        tr(lang, "Connection Error", "连接错误"),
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
                                            ui,
                                            state,
                                            data,
                                            et_status,
                                            et_telemetry,
                                            actions,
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
    let lang = state.active_lang;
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
                        (ActiveTab::Hosts, "🖥", tr(lang, "Hosts", "主机")),
                        (
                            ActiveTab::EasyTierNetworks,
                            "◈",
                            tr(lang, "EasyTier Networks", "EasyTier 网络"),
                        ),
                        (ActiveTab::Settings, "⚙", tr(lang, "Settings", "设置")),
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
                    let add_label = if compact {
                        tr(lang, "Add", "添加")
                    } else {
                        tr(lang, "Add Host", "添加主机")
                    };
                    if icon_text_button(ui, "+", add_label, ButtonTone::Primary).clicked() {
                        let mut draft = AddHostDraft::default();
                        draft.first_label = tr(lang, "Home LAN", "家庭局域网").to_string();
                        if let Some(first_et) = data.easytier_profiles.first() {
                            draft.first_et_net_id = first_et.id.clone();
                        }
                        state.add_host_modal = Some(draft);
                    }

                    if let Some((name, st)) = data.easytier_profiles.iter().find_map(|p| {
                        let s = et_status(&p.id);
                        (!matches!(s, EasyTierStatus::Idle)).then_some((p.name.as_str(), s))
                    }) {
                        let (txt, bg, fg) = match st {
                            EasyTierStatus::Active => (
                                if compact {
                                    tr(lang, "ET Active", "ET 运行中").to_string()
                                } else {
                                    match lang {
                                        Lang::En => format!("EasyTier · {name} Active"),
                                        Lang::ZhCn => format!("EasyTier · {name} 运行中"),
                                    }
                                },
                                theme::SUCCESS_BG,
                                theme::SUCCESS_FG,
                            ),
                            EasyTierStatus::ManualWarm => (
                                if compact {
                                    tr(lang, "ET Warm", "ET 已预热").to_string()
                                } else {
                                    match lang {
                                        Lang::En => format!("EasyTier · {name} Warm"),
                                        Lang::ZhCn => format!("EasyTier · {name} 已预热"),
                                    }
                                },
                                theme::SUCCESS_BG,
                                theme::SUCCESS_FG,
                            ),
                            EasyTierStatus::Warm { remaining_secs } => (
                                if compact {
                                    format_warm_secs(lang, remaining_secs, true)
                                } else {
                                    match lang {
                                        Lang::En => {
                                            format!("EasyTier · {name} Warm ({remaining_secs}s)")
                                        }
                                        Lang::ZhCn => {
                                            format!("EasyTier · {name} 保活 ({remaining_secs}秒)")
                                        }
                                    }
                                },
                                theme::WARNING_BG,
                                theme::WARNING_FG,
                            ),
                            EasyTierStatus::Starting => (
                                if compact {
                                    "ET...".to_string()
                                } else {
                                    match lang {
                                        Lang::En => format!("EasyTier · {name} Starting"),
                                        Lang::ZhCn => format!("EasyTier · {name} 启动中"),
                                    }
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
    let lang = state.active_lang;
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
                    (ActiveTab::Hosts, NavIcon::Hosts, tr(lang, "Hosts", "主机")),
                    (
                        ActiveTab::EasyTierNetworks,
                        NavIcon::EasyTier,
                        tr(lang, "EasyTier", "组网"),
                    ),
                    (
                        ActiveTab::Settings,
                        NavIcon::Settings,
                        tr(lang, "Settings", "设置"),
                    ),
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
    let lang = state.active_lang;
    ui.vertical(|ui| {
        ui.label(
            RichText::new(tr(lang, "Configured Hosts", "已配置主机"))
                .size(20.0)
                .strong(),
        );
        ui.add(
            egui::Label::new(
                RichText::new(tr(
                    lang,
                    "Select a host to connect with automatic sequential address failover.",
                    "选择主机连接，支持按顺序自动故障转移（直连 / EasyTier）。",
                ))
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
                ui.label(
                    RichText::new(tr(lang, "No hosts configured yet", "尚未配置主机"))
                        .size(16.0)
                        .strong(),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(tr(
                            lang,
                            "Add a Windows 11 host with Direct LAN and/or EasyTier addresses to begin.",
                            "添加一台包含局域网直连或 EasyTier 地址的 Windows 主机即可开始串流。",
                        ))
                        .color(theme::TEXT_MUTED),
                    )
                    .wrap(),
                );
                ui.add_space(10.0);
                if icon_text_button(
                    ui,
                    "+",
                    tr(lang, "Add First Host", "添加第一台主机"),
                    ButtonTone::Primary,
                )
                .clicked()
                {
                    let mut draft = AddHostDraft::default();
                    draft.first_label = tr(lang, "Home LAN", "家庭局域网").to_string();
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
    let lang = state.active_lang;
    card_frame().show(ui, |ui| {
        let inner_w = ui.available_width();
        ui.set_width(inner_w);
        ui.set_max_width(inner_w);
        let narrow = inner_w < 420.0;
        let types: Vec<&str> = host
            .addresses
            .iter()
            .map(|a| {
                if a.is_easytier() {
                    "EasyTier"
                } else {
                    tr(lang, "Direct", "直连")
                }
            })
            .collect();
        let summary = format_address_summary(lang, host.addresses.len(), &types.join(", "));

        if narrow {
            ui.label(RichText::new(format!("🖥  {}", host.name)).size(16.0).strong());
            ui.label(RichText::new(summary).size(12.0).color(theme::TEXT_MUTED));
            ui.add_space(4.0);
            render_credential_badge(ui, lang, host, now_unix);
        } else {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(format!("🖥  {}", host.name)).size(16.0).strong());
                    ui.label(RichText::new(summary).size(12.0).color(theme::TEXT_MUTED));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    render_credential_badge(ui, lang, host, now_unix);
                });
            });
        }

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let disp_tag = match &host.default_stream_prefs.display_mode {
                DisplayModePref::VirtualExclusive => {
                    let res = host.default_stream_prefs.resolution.label();
                    match lang {
                        Lang::En => format!("Virtual · {res}"),
                        Lang::ZhCn => format!("虚拟屏 · {res}"),
                    }
                }
                DisplayModePref::ExistingMonitor { connector } => match connector.as_deref() {
                    Some(c) if !c.trim().is_empty() => match lang {
                        Lang::En => format!("Monitor · {c}"),
                        Lang::ZhCn => format!("物理屏 · {c}"),
                    },
                    _ => tr(lang, "Existing Monitor", "主机现有屏").to_string(),
                },
            };
            mono_pill(ui, "🖵", &disp_tag);
            if host.default_stream_prefs.view_only {
                status_badge(
                    ui,
                    "👁",
                    tr(lang, "View-Only", "仅观看"),
                    theme::WARNING_BG,
                    theme::WARNING_FG,
                );
            }
        });

        ui.add_space(6.0);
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
                mono_pill(ui, "+", &format_more_count(lang, host.addresses.len() - 3));
            }
        });

        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            if icon_text_button(ui, "▶", tr(lang, "Connect", "连接"), ButtonTone::Primary)
                .clicked()
            {
                actions.push(UiAction::ConnectAuto {
                    host_id: host.id.clone(),
                    view_only_override: None,
                });
            }
            if icon_text_button(
                ui,
                "👁",
                tr(lang, "Peek", "仅观看"),
                ButtonTone::Secondary,
            )
            .clicked()
            {
                actions.push(UiAction::ConnectAuto {
                    host_id: host.id.clone(),
                    view_only_override: Some(true),
                });
            }
            if !host.is_paired() {
                if let Some(first_addr) = host.addresses.first() {
                    if icon_text_button(ui, "🔑", tr(lang, "Pair", "配对"), ButtonTone::Secondary)
                        .clicked()
                    {
                        actions.push(UiAction::OpenPairModal {
                            host_id: host.id.clone(),
                            address: first_addr.clone(),
                            prefer_pin: false,
                        });
                    }
                }
            }
            if icon_text_button(ui, "✎", tr(lang, "Edit", "编辑"), ButtonTone::Secondary).clicked()
            {
                state.select_host(host);
            }
        });
    });
}

fn render_credential_badge(ui: &mut Ui, lang: Lang, host: &HostEntry, now_unix: i64) {
    if !host.is_paired() {
        status_badge(
            ui,
            "○",
            tr(lang, "Unpaired", "未配对"),
            theme::SURFACE_HIGH,
            theme::TEXT_MUTED,
        );
    } else if host.is_expired_at(now_unix) {
        status_badge(
            ui,
            "⚠",
            tr(lang, "Expired", "已过期"),
            theme::DANGER_BG,
            theme::DANGER_FG,
        );
    } else if let Some(exp) = host.credential_expires_at {
        let rem = (exp - now_unix).max(0);
        let txt = if rem >= 86_400 {
            format_expires_days(lang, rem / 86_400)
        } else {
            format_expires_hours(lang, (rem / 3600).max(1))
        };
        status_badge(ui, "⏱", &txt, theme::WARNING_BG, theme::WARNING_FG);
    } else {
        status_badge(
            ui,
            "✓",
            tr(lang, "Paired · No Expire", "已配对 · 永久"),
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
    let lang = state.active_lang;
    let mut updated = host.clone();
    let mut dirty = false;
    let narrow = ui.available_width() < 560.0;

    ui.horizontal_wrapped(|ui| {
        if icon_text_button(ui, "←", tr(lang, "Back", "返回"), ButtonTone::Secondary).clicked() {
            state.selected_host_id = None;
            state.address_draft = None;
            return;
        }
        ui.add_space(4.0);
        ui.label(RichText::new(&host.name).size(19.0).strong());
        render_credential_badge(ui, lang, host, now_unix_secs());
    });

    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        if icon_text_button(
            ui,
            "▶",
            tr(lang, "Connect Auto", "自动连接"),
            ButtonTone::Primary,
        )
        .clicked()
        {
            actions.push(UiAction::ConnectAuto {
                host_id: host.id.clone(),
                view_only_override: None,
            });
        }
        if icon_text_button(
            ui,
            "👁",
            tr(lang, "Peek (View-Only)", "仅观看连接"),
            ButtonTone::Secondary,
        )
        .clicked()
        {
            actions.push(UiAction::ConnectAuto {
                host_id: host.id.clone(),
                view_only_override: Some(true),
            });
        }
        if !host.is_paired() {
            if let Some(first_addr) = host.addresses.first() {
                if icon_text_button(
                    ui,
                    "🔑",
                    tr(lang, "Pair Host", "配对主机"),
                    ButtonTone::Secondary,
                )
                .clicked()
                {
                    actions.push(UiAction::OpenPairModal {
                        host_id: host.id.clone(),
                        address: first_addr.clone(),
                        prefer_pin: false,
                    });
                }
            }
        } else if icon_text_button(
            ui,
            "✕",
            tr(lang, "Forget Trust", "取消信任"),
            ButtonTone::Secondary,
        )
        .clicked()
        {
            actions.push(UiAction::ForgetHostCredential(host.id.clone()));
        }
        if icon_text_button(
            ui,
            "🗑",
            tr(lang, "Delete Host", "删除主机"),
            ButtonTone::Danger,
        )
        .clicked()
        {
            actions.push(UiAction::DeleteHost(host.id.clone()));
            state.selected_host_id = None;
        }
    });

    ui.add_space(12.0);
    card_frame().show(ui, |ui| {
        let w = ui.available_width();
        ui.set_width(w);
        ui.set_max_width(w);
        ui.label(RichText::new(tr(lang, "Host Display Name", "主机显示名称")).strong());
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
                if icon_text_button(
                    ui,
                    "💾",
                    tr(lang, "Save Name", "保存名称"),
                    ButtonTone::Primary,
                )
                .clicked()
                {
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
                    && icon_text_button(
                        ui,
                        "💾",
                        tr(lang, "Save Name", "保存名称"),
                        ButtonTone::Primary,
                    )
                    .clicked()
                {
                    updated.name = state.host_name_draft.trim().to_string();
                    dirty = true;
                }
            });
        }
    });

    ui.add_space(12.0);
    card_frame().show(ui, |ui| {
        let w = ui.available_width();
        ui.set_width(w);
        ui.set_max_width(w);
        ui.label(
            RichText::new(tr(lang, "Connection Priority Order", "连接地址优先级"))
                .size(16.0)
                .strong(),
        );
        ui.add(
            egui::Label::new(
                RichText::new(tr(
                    lang,
                    "Addresses are tried top-to-bottom during automatic failover. All addresses share one pinned credential.",
                    "自动连接时按从上到下的顺序尝试。同一主机的所有地址共享一个锁定凭据。",
                ))
                .size(12.0)
                .color(theme::TEXT_MUTED),
            )
            .wrap(),
        );
        ui.add_space(8.0);
        if icon_text_button(
            ui,
            "+",
            tr(lang, "Add Address", "添加地址"),
            ButtonTone::Primary,
        )
        .clicked()
        {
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
                                    tr(lang, "Direct", "直连"),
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
                                    .unwrap_or(tr(lang, "Unknown ETNet", "未知 EasyTier 网络"));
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
                    ui.horizontal_wrapped(|ui| {
                        if icon_text_button(
                            ui,
                            "▶",
                            tr(lang, "Connect", "连接"),
                            ButtonTone::Primary,
                        )
                        .clicked()
                        {
                            actions.push(UiAction::ConnectSpecific {
                                host_id: host.id.clone(),
                                address_id: addr.id().to_string(),
                                view_only_override: None,
                            });
                        }
                        if icon_text_button(
                            ui,
                            "👁",
                            tr(lang, "Peek", "仅观看"),
                            ButtonTone::Secondary,
                        )
                        .clicked()
                        {
                            actions.push(UiAction::ConnectSpecific {
                                host_id: host.id.clone(),
                                address_id: addr.id().to_string(),
                                view_only_override: Some(true),
                            });
                        }
                        if !host.is_paired()
                            && icon_text_button(
                                ui,
                                "🔑",
                                tr(lang, "Pair", "配对"),
                                ButtonTone::Secondary,
                            )
                            .clicked()
                        {
                            actions.push(UiAction::OpenPairModal {
                                host_id: host.id.clone(),
                                address: addr.clone(),
                                prefer_pin: false,
                            });
                        }
                        if icon_text_button(
                            ui,
                            "✎",
                            tr(lang, "Edit", "编辑"),
                            ButtonTone::Secondary,
                        )
                        .clicked()
                        {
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
                            && icon_text_button(
                                ui,
                                "↑",
                                tr(lang, "Up", "上移"),
                                ButtonTone::Secondary,
                            )
                            .clicked()
                        {
                            move_up = Some(idx);
                        }
                        if idx + 1 < len
                            && icon_text_button(
                                ui,
                                "↓",
                                tr(lang, "Down", "下移"),
                                ButtonTone::Secondary,
                            )
                            .clicked()
                        {
                            move_down = Some(idx);
                        }
                        if icon_text_button(
                            ui,
                            "🗑",
                            tr(lang, "Delete", "删除"),
                            ButtonTone::Danger,
                        )
                        .clicked()
                        {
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
                            tr(lang, "Edit Address", "编辑地址")
                        } else {
                            tr(lang, "New Address", "新增地址")
                        })
                        .strong(),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if icon_text_button(
                            ui,
                            "⚡",
                            tr(lang, "Direct", "直连"),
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
                            tr(lang, "EasyTier (no-tun)", "EasyTier（免 TUN）"),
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
                        ui.label(tr(lang, "EasyTier Network:", "EasyTier 网络："));
                        let selected_name = profiles
                            .iter()
                            .find(|p| p.id == draft.et_net_id)
                            .map(|p| p.name.as_str())
                            .unwrap_or(tr(lang, "Select ETNet Profile", "选择 EasyTier 配置"));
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
                            tr(lang, "EasyTier IP & Port:", "EasyTier 虚拟 IP 与端口：")
                        } else {
                            tr(lang, "Host / IP & Port:", "主机 / IP 与端口：")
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
                        ui.label(tr(lang, "Note:", "备注："));
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.label)
                                .desired_width(f32::INFINITY)
                                .hint_text(tr(lang, "Home LAN / Campus", "家庭局域网 / 校园网")),
                        );
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(if draft.is_easytier {
                                tr(lang, "EasyTier IP:", "EasyTier IP：")
                            } else {
                                tr(lang, "Host / IP:", "主机 / IP：")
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
                            ui.label(tr(lang, "Port:", "端口："));
                            ui.add(
                                egui::TextEdit::singleline(&mut draft.port_text)
                                    .desired_width(70.0),
                            );
                            ui.label(tr(lang, "Note:", "备注："));
                            ui.add(
                                egui::TextEdit::singleline(&mut draft.label)
                                    .desired_width(140.0)
                                    .hint_text(tr(lang, "Home LAN / Campus", "家庭局域网 / 校园网")),
                            );
                        });
                    }

                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        if icon_text_button(
                            ui,
                            "💾",
                            tr(lang, "Save Address", "保存地址"),
                            ButtonTone::Primary,
                        )
                        .clicked()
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
                        if icon_text_button(
                            ui,
                            "✕",
                            tr(lang, "Cancel", "取消"),
                            ButtonTone::Secondary,
                        )
                        .clicked()
                        {
                            close_draft = true;
                        }
                    });
                });
            state.address_draft = (!close_draft).then_some(draft);
        }
    });

    ui.add_space(12.0);
    card_frame().show(ui, |ui| {
        let w = ui.available_width();
        ui.set_width(w);
        ui.set_max_width(w);
        ui.label(
            RichText::new(tr(lang, "⚙  Stream & Display Defaults", "⚙  默认串流与显示设置"))
                .size(16.0)
                .strong(),
        );
        ui.add(
            egui::Label::new(
                RichText::new(tr(
                    lang,
                    "Applied before connect; quality, mouse & view-only are hot-switchable mid-stream.",
                    "连接前生效；画质、鼠标模式与仅观看可在串流中实时切换。",
                ))
                .size(12.0)
                .color(theme::TEXT_MUTED),
            )
            .wrap(),
        );
        ui.add_space(8.0);
        if render_display_and_session_prefs(
            ui,
            lang,
            &mut updated.default_stream_prefs,
            &mut state.custom_res_w,
            &mut state.custom_res_h,
            &mut state.monitor_connector_draft,
        ) {
            dirty = true;
        }
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(6.0);
        if render_stream_prefs_controls(
            ui,
            lang,
            &mut updated.default_stream_prefs,
            state.platform.is_mobile(),
        ) {
            dirty = true;
        }
    });

    if dirty {
        actions.push(UiAction::SaveHost(updated));
    }
}

fn render_display_and_session_prefs(
    ui: &mut Ui,
    lang: Lang,
    prefs: &mut StreamPrefs,
    custom_res_w: &mut String,
    custom_res_h: &mut String,
    monitor_connector_draft: &mut String,
) -> bool {
    let mut changed = false;

    // 1. Display Mode (Virtual Exclusive vs Existing Host Monitor)
    ui.label(
        RichText::new(tr(lang, "Host Display Mode", "主机显示器模式"))
            .strong()
            .size(13.0),
    );
    let is_virtual = matches!(prefs.display_mode, DisplayModePref::VirtualExclusive);
    ui.horizontal_wrapped(|ui| {
        if icon_text_button(
            ui,
            "🖥",
            tr(
                lang,
                "Virtual Display (Disable Physical)",
                "虚拟显示器（关闭物理屏）",
            ),
            if is_virtual {
                ButtonTone::ActiveSegment
            } else {
                ButtonTone::Secondary
            },
        )
        .clicked()
            && !is_virtual
        {
            prefs.display_mode = DisplayModePref::VirtualExclusive;
            changed = true;
        }
        if icon_text_button(
            ui,
            "🖵",
            tr(lang, "Existing Host Monitor", "挂载主机现有显示器"),
            if !is_virtual {
                ButtonTone::ActiveSegment
            } else {
                ButtonTone::Secondary
            },
        )
        .clicked()
            && is_virtual
        {
            let conn = (!monitor_connector_draft.trim().is_empty())
                .then(|| monitor_connector_draft.trim().to_string());
            prefs.display_mode = DisplayModePref::ExistingMonitor { connector: conn };
            changed = true;
        }
    });
    ui.add(
        egui::Label::new(
            RichText::new(if is_virtual {
                tr(
                    lang,
                    "Creates a virtual display at the chosen resolution and turns off host physical monitors during the stream.",
                    "串流时创建指定分辨率的虚拟显示器并关闭主机物理屏，断开后自动恢复。",
                )
            } else {
                tr(
                    lang,
                    "Attaches to an existing host monitor without changing host resolution, DPI scale, or displays. Ideal with View-Only for peeking.",
                    "直接查看主机现有物理屏，不增删显示器也不改动分辨率/缩放。配合仅观看模式可随时无打扰查看任务进度。",
                )
            })
            .size(11.5)
            .color(theme::TEXT_MUTED),
        )
        .wrap(),
    );

    if is_virtual {
        ui.add_space(6.0);
        ui.label(
            RichText::new(tr(lang, "Virtual Display Resolution", "虚拟显示器分辨率"))
                .strong()
                .size(13.0),
        );
        ui.horizontal_wrapped(|ui| {
            let is_native = matches!(prefs.resolution, ResolutionPref::Native);
            if icon_text_button(
                ui,
                "✦",
                tr(lang, "Auto (Client)", "自动（匹配客户端）"),
                if is_native {
                    ButtonTone::ActiveSegment
                } else {
                    ButtonTone::Secondary
                },
            )
            .clicked()
                && !is_native
            {
                prefs.resolution = ResolutionPref::Native;
                changed = true;
            }
            for (w, h, label) in ResolutionPref::PRESETS {
                let active =
                    matches!(prefs.resolution, ResolutionPref::Custom { width, height } if width == w && height == h);
                if icon_text_button(
                    ui,
                    "▣",
                    label,
                    if active {
                        ButtonTone::ActiveSegment
                    } else {
                        ButtonTone::Secondary
                    },
                )
                .clicked()
                    && !active
                {
                    prefs.resolution = ResolutionPref::Custom {
                        width: w,
                        height: h,
                    };
                    *custom_res_w = w.to_string();
                    *custom_res_h = h.to_string();
                    changed = true;
                }
            }
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(tr(lang, "Custom (W × H):", "自定义（宽 × 高）："))
                    .size(12.0)
                    .color(theme::TEXT_MUTED),
            );
            ui.add(egui::TextEdit::singleline(custom_res_w).desired_width(68.0));
            ui.label("×");
            ui.add(egui::TextEdit::singleline(custom_res_h).desired_width(68.0));
            if icon_text_button(
                ui,
                "✓",
                tr(lang, "Apply", "应用"),
                ButtonTone::Secondary,
            )
            .clicked()
            {
                if let (Ok(w), Ok(h)) = (
                    custom_res_w.trim().parse::<u32>(),
                    custom_res_h.trim().parse::<u32>(),
                ) {
                    let w = w.clamp(640, 7680) & !1;
                    let h = h.clamp(360, 4320) & !1;
                    *custom_res_w = w.to_string();
                    *custom_res_h = h.to_string();
                    prefs.resolution = ResolutionPref::Custom {
                        width: w,
                        height: h,
                    };
                    changed = true;
                }
            }
        });
    } else {
        ui.add_space(6.0);
        ui.label(
            RichText::new(tr(
                lang,
                "Target Monitor Name (optional, blank = primary)",
                "指定显示器名称（可选，留空默认主显示器）",
            ))
            .size(12.0)
            .color(theme::TEXT_MUTED),
        );
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(monitor_connector_draft)
                    .desired_width(180.0)
                    .hint_text(tr(lang, "Auto (Primary)", "自动（主显示器）")),
            );
            if icon_text_button(
                ui,
                "✓",
                tr(lang, "Apply", "应用"),
                ButtonTone::Secondary,
            )
            .clicked()
            {
                let conn = (!monitor_connector_draft.trim().is_empty())
                    .then(|| monitor_connector_draft.trim().to_string());
                prefs.display_mode = DisplayModePref::ExistingMonitor { connector: conn };
                changed = true;
            }
        });
    }

    ui.add_space(6.0);
    if icon_toggle_row(
        ui,
        lang,
        "👁",
        tr(lang, "Start in View-Only Mode", "默认以仅观看模式启动"),
        &mut prefs.view_only,
    ) {
        changed = true;
    }

    changed
}

/// Shared stream quality & input preferences controls reused by Host Detail and Sidebar.
pub fn render_stream_prefs_controls(
    ui: &mut Ui,
    lang: Lang,
    prefs: &mut StreamPrefs,
    is_mobile: bool,
) -> bool {
    let mut changed = false;

    ui.label(
        RichText::new(tr(lang, "Bandwidth Mode", "码率模式"))
            .strong()
            .size(13.0),
    );
    ui.horizontal_wrapped(|ui| {
        let is_auto = matches!(prefs.bandwidth_mode, BandwidthMode::Auto);
        if icon_text_button(
            ui,
            "✦",
            tr(lang, "Auto (Adaptive)", "自动（自适应）"),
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
            tr(lang, "Fixed (Manual)", "固定（手动）"),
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
    ui.label(
        RichText::new(tr(lang, "Target Framerate (FPS)", "目标帧率 (FPS)"))
            .strong()
            .size(13.0),
    );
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
            if icon_text_button(ui, icon, fps_label(lang, fps), tone).clicked()
                && prefs.target_fps != fps
            {
                prefs.target_fps = fps;
                changed = true;
            }
        }
    });

    ui.add_space(6.0);
    ui.label(
        RichText::new(tr(lang, "Quality Scale (DRS Clarity)", "动态缩放比例 (DRS)"))
            .strong()
            .size(13.0),
    );
    ui.horizontal_wrapped(|ui| {
        for (mode, icon, label) in [
            (DrsMode::Auto, "✦", tr(lang, "Auto", "自动")),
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
        lang,
        "A",
        tr(
            lang,
            "HEVC 4:4:4 (Sharp Office Text)",
            "HEVC 4:4:4（办公文字锐利）",
        ),
        &mut prefs.hevc_444,
    ) {
        changed = true;
    }
    ui.add(
        egui::Label::new(
            RichText::new(tr(
                lang,
                "Codec Policy: Hardware HEVC / AV1 / H.264 (PyroWave never auto-selected on EasyTier or Auto bandwidth).",
                "编码策略：优先硬件 HEVC / AV1 / H.264（EasyTier 或自动码率下不自动使用 PyroWave）。",
            ))
            .size(11.5)
            .color(theme::TEXT_MUTED),
        )
        .wrap(),
    );

    ui.add_space(6.0);
    if render_mouse_mode_controls(ui, lang, prefs) {
        changed = true;
    }
    if is_mobile {
        ui.add_space(6.0);
        if render_touch_mode_controls(ui, lang, prefs) {
            changed = true;
        }
    }

    changed
}

/// Live in-stream Network & Quality controls inside the slide-over sidebar.
pub fn render_in_stream_prefs_controls(
    ui: &mut Ui,
    lang: Lang,
    prefs: &mut StreamPrefs,
    host_supports_stream_policy: bool,
    is_mobile: bool,
) -> bool {
    let mut changed = false;

    if host_supports_stream_policy {
        ui.label(
            RichText::new(tr(lang, "Bandwidth Mode", "码率模式"))
                .strong()
                .size(13.0),
        );
        ui.horizontal_wrapped(|ui| {
            let is_auto = matches!(prefs.bandwidth_mode, BandwidthMode::Auto);
            if icon_text_button(
                ui,
                "✦",
                tr(lang, "Auto (Adaptive)", "自动（自适应）"),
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
                tr(lang, "Fixed (Manual)", "固定（手动）"),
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
        ui.label(
            RichText::new(tr(lang, "Target Framerate (FPS)", "目标帧率 (FPS)"))
                .strong()
                .size(13.0),
        );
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
                if icon_text_button(ui, icon, fps_label(lang, fps), tone).clicked()
                    && prefs.target_fps != fps
                {
                    prefs.target_fps = fps;
                    changed = true;
                }
            }
        });

        ui.add_space(6.0);
        ui.label(
            RichText::new(tr(lang, "Quality Scale (DRS Clarity)", "动态缩放比例 (DRS)"))
                .strong()
                .size(13.0),
        );
        ui.horizontal_wrapped(|ui| {
            for (mode, icon, label) in [
                (DrsMode::Auto, "✦", tr(lang, "Auto", "自动")),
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
                RichText::new(tr(
                    lang,
                    "Standard Punktfunk host detected — live bitrate, FPS & scale controls require a PTFEnhanced host.",
                    "当前为标准 Punktfunk 主机——实时调整码率、帧率与缩放需要 PTFEnhanced 主机。",
                ))
                .size(12.0)
                .color(theme::TEXT_MUTED),
            )
            .wrap(),
        );
    }

    ui.add_space(6.0);
    if render_mouse_mode_controls(ui, lang, prefs) {
        changed = true;
    }
    if is_mobile {
        ui.add_space(6.0);
        if render_touch_mode_controls(ui, lang, prefs) {
            changed = true;
        }
    }

    changed
}

fn render_mouse_mode_controls(ui: &mut Ui, lang: Lang, prefs: &mut StreamPrefs) -> bool {
    let mut changed = false;
    ui.label(
        RichText::new(tr(lang, "Mouse Mode", "物理鼠标模式"))
            .strong()
            .size(13.0),
    );
    ui.horizontal_wrapped(|ui| {
        for (mode, icon, label) in [
            (MouseMode::Desktop, "🖱", tr(lang, "Desktop", "桌面模式")),
            (
                MouseMode::GameCapture,
                "🎮",
                tr(lang, "Game Capture", "游戏捕获"),
            ),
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

fn render_touch_mode_controls(ui: &mut Ui, lang: Lang, prefs: &mut StreamPrefs) -> bool {
    let mut changed = false;
    ui.label(
        RichText::new(tr(lang, "Touchscreen Mode", "触屏模式"))
            .strong()
            .size(13.0),
    );
    ui.horizontal_wrapped(|ui| {
        for (mode, icon, label) in [
            (
                TouchMode::Touchscreen,
                "👆",
                tr(lang, "Touchscreen", "触屏直通"),
            ),
            (TouchMode::Trackpad, "▭", tr(lang, "Trackpad", "触控板")),
            (
                TouchMode::DirectPointer,
                "⌖",
                tr(lang, "Direct", "直指鼠标"),
            ),
        ] {
            let tone = if prefs.touch_mode == mode {
                ButtonTone::ActiveSegment
            } else {
                ButtonTone::Secondary
            };
            if icon_text_button(ui, icon, label, tone).clicked() && prefs.touch_mode != mode {
                prefs.touch_mode = mode;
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
    et_telemetry: &dyn Fn(&str) -> Option<EasyTierNetworkTelemetry>,
    actions: &mut Vec<UiAction>,
) {
    let lang = state.active_lang;

    // Auto-select the first saved profile when entering the tab with an empty editor so
    // existing profiles are immediately ready to inspect or edit.
    if state.selected_et_id.is_none()
        && state.et_name_draft.is_empty()
        && state.et_toml_draft.is_empty()
        && let Some(first) = data.easytier_profiles.first()
    {
        state.select_easytier_profile(first);
    }

    // Refresh live telemetry every second while any EasyTier instance is running.
    let any_running = data
        .easytier_profiles
        .iter()
        .any(|p| !matches!(et_status(&p.id), EasyTierStatus::Idle));
    if any_running {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));
    }

    ui.label(
        RichText::new(tr(lang, "EasyTier Network Profiles", "EasyTier 网络配置"))
            .size(20.0)
            .strong(),
    );
    ui.add(
        egui::Label::new(
            RichText::new(tr(
                lang,
                "Manage EasyTier TOML profiles, warmup/teardown meshes manually, and inspect live peer & KCP/QUIC status.",
                "管理 EasyTier TOML 配置，支持手动预热/停止组网，并实时查看流量、节点及 KCP/QUIC 状态。",
            ))
            .size(13.0)
            .color(theme::TEXT_MUTED),
        )
        .wrap(),
    );
    ui.add_space(8.0);
    if icon_text_button(
        ui,
        "+",
        tr(lang, "New Profile", "新建配置"),
        ButtonTone::Primary,
    )
    .clicked()
    {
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
        state.et_saved_notice = None;
        state.scroll_to_et_editor = true;
    }

    ui.add_space(12.0);
    let side_by_side = ui.available_width() >= 760.0;
    if side_by_side {
        let total = ui.available_width();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(290.0, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(290.0);
                    ui.set_max_width(290.0);
                    render_et_list(ui, state, data, et_status, actions);
                },
            );
            let right_w = (total - 302.0).max(320.0);
            ui.allocate_ui_with_layout(
                egui::vec2(right_w, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(right_w);
                    ui.set_max_width(right_w);
                    render_et_telemetry_panel(ui, state, data, et_status, et_telemetry, actions);
                    render_et_editor(ui, state, data, et_status, actions);
                },
            );
        });
    } else {
        render_et_list(ui, state, data, et_status, actions);
        ui.add_space(12.0);
        render_et_telemetry_panel(ui, state, data, et_status, et_telemetry, actions);
        render_et_editor(ui, state, data, et_status, actions);
    }
}

fn render_et_status_badge(ui: &mut Ui, lang: Lang, st: EasyTierStatus) {
    match st {
        EasyTierStatus::Active => status_badge(
            ui,
            "●",
            tr(lang, "Active", "串流中"),
            theme::SUCCESS_BG,
            theme::SUCCESS_FG,
        ),
        EasyTierStatus::ManualWarm => status_badge(
            ui,
            "⚡",
            tr(lang, "Warm", "已预热"),
            theme::SUCCESS_BG,
            theme::SUCCESS_FG,
        ),
        EasyTierStatus::Warm { remaining_secs } => status_badge(
            ui,
            "⚡",
            &format_warm_secs(lang, remaining_secs, false),
            theme::WARNING_BG,
            theme::WARNING_FG,
        ),
        EasyTierStatus::Starting => status_badge(
            ui,
            "●",
            tr(lang, "Starting", "启动中"),
            theme::PRIMARY_CONTAINER,
            theme::ON_PRIMARY_CONTAINER,
        ),
        EasyTierStatus::Idle => status_badge(
            ui,
            "○",
            tr(lang, "Idle", "空闲"),
            theme::SURFACE_HIGH,
            theme::TEXT_MUTED,
        ),
    }
}

fn render_et_list(
    ui: &mut Ui,
    state: &mut AppUiState,
    data: &ClientConfigData,
    et_status: &dyn Fn(&str) -> EasyTierStatus,
    actions: &mut Vec<UiAction>,
) {
    let lang = state.active_lang;
    card_frame().show(ui, |ui| {
        let w = ui.available_width();
        ui.set_width(w);
        ui.set_max_width(w);
        ui.label(RichText::new(tr(lang, "Saved ETNet Profiles", "已保存的 EasyTier 网络")).strong());
        ui.add_space(6.0);
        if data.easytier_profiles.is_empty() {
            ui.add(
                egui::Label::new(
                    RichText::new(tr(
                        lang,
                        "No EasyTier profiles yet. Tap 'New Profile' or import a .toml file.",
                        "暂无 EasyTier 配置，请点击「新建配置」或导入 .toml 文件。",
                    ))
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
                            state.scroll_to_et_editor = true;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            render_et_status_badge(ui, lang, st);
                        });
                    });
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        let is_running = !matches!(st, EasyTierStatus::Idle);
                        if icon_text_button(
                            ui,
                            "✎",
                            if selected {
                                tr(lang, "Editing", "编辑中")
                            } else {
                                tr(lang, "Edit", "编辑")
                            },
                            if selected {
                                ButtonTone::ActiveSegment
                            } else {
                                ButtonTone::Secondary
                            },
                        )
                        .clicked()
                        {
                            state.select_easytier_profile(profile);
                            state.scroll_to_et_editor = true;
                        }
                        if !matches!(st, EasyTierStatus::ManualWarm | EasyTierStatus::Active)
                            && icon_text_button(
                                ui,
                                "⚡",
                                tr(lang, "Warmup", "预热"),
                                ButtonTone::Primary,
                            )
                            .clicked()
                        {
                            state.select_easytier_profile(profile);
                            actions.push(UiAction::WarmupEasyTier(profile.id.clone()));
                        }
                        if is_running
                            && icon_text_button(
                                ui,
                                "⏹",
                                tr(lang, "Teardown", "停止"),
                                ButtonTone::Danger,
                            )
                            .clicked()
                        {
                            actions.push(UiAction::TeardownEasyTier(profile.id.clone()));
                        }
                    });
                });
            ui.add_space(6.0);
        }
    });
}

fn render_et_telemetry_panel(
    ui: &mut Ui,
    state: &mut AppUiState,
    data: &ClientConfigData,
    et_status: &dyn Fn(&str) -> EasyTierStatus,
    et_telemetry: &dyn Fn(&str) -> Option<EasyTierNetworkTelemetry>,
    actions: &mut Vec<UiAction>,
) {
    let lang = state.active_lang;
    let target_profile = state
        .selected_et_id
        .as_deref()
        .and_then(|id| data.easytier_profiles.iter().find(|p| p.id == id))
        .or_else(|| {
            data.easytier_profiles
                .iter()
                .find(|p| !matches!(et_status(&p.id), EasyTierStatus::Idle))
        });

    let Some(profile) = target_profile else {
        return;
    };
    let st = et_status(&profile.id);
    if matches!(st, EasyTierStatus::Idle) {
        return;
    }

    card_frame().show(ui, |ui| {
        let w = ui.available_width();
        ui.set_width(w);
        ui.set_max_width(w);

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(match lang {
                    Lang::En => format!("📡  Live Mesh Status · {}", profile.name),
                    Lang::ZhCn => format!("📡  实时组网状态 · {}", profile.name),
                })
                .size(15.0)
                .strong(),
            );
            render_et_status_badge(ui, lang, st);
            if icon_text_button(
                ui,
                "⚡",
                tr(lang, "Trigger P2P", "触发 P2P"),
                ButtonTone::Secondary,
            )
            .clicked()
            {
                actions.push(UiAction::TriggerEasyTierP2p {
                    profile_id: profile.id.clone(),
                    target_ip: None,
                });
            }
            if icon_text_button(
                ui,
                "⏹",
                tr(lang, "Teardown", "停止组网"),
                ButtonTone::Danger,
            )
            .clicked()
            {
                actions.push(UiAction::TeardownEasyTier(profile.id.clone()));
            }
        });

        let Some(tel) = et_telemetry(&profile.id) else {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new(tr(
                        lang,
                        "Collecting EasyTier telemetry...",
                        "正在获取 EasyTier 运行数据...",
                    ))
                    .size(12.5)
                    .color(theme::TEXT_MUTED),
                );
            });
            return;
        };

        ui.add_space(8.0);
        // Node identity + KCP / QUIC badges
        ui.horizontal_wrapped(|ui| {
            let ip_txt = tel
                .local_ipv4
                .as_deref()
                .unwrap_or(tr(lang, "Acquiring IP...", "等待分配 IP..."));
            mono_pill(ui, "🖥", &format!("IP: {ip_txt}"));
            mono_pill(ui, "🌐", &format!("NAT: {}", tel.local_nat_type));

            let (kcp_txt, kcp_bg, kcp_fg) =
                if tel.kcp_tunnel_established || tel.kcp_active_sessions > 0 {
                    (
                        match lang {
                            Lang::En => format!("KCP: Established ({})", tel.kcp_active_sessions),
                            Lang::ZhCn => format!("KCP：已建立 ({})", tel.kcp_active_sessions),
                        },
                        theme::SUCCESS_BG,
                        theme::SUCCESS_FG,
                    )
                } else if tel.kcp_source_started || tel.kcp_dest_started {
                    (
                        tr(lang, "KCP: Ready (Idle)", "KCP：就绪（无会话）").to_string(),
                        theme::PRIMARY_CONTAINER,
                        theme::ON_PRIMARY_CONTAINER,
                    )
                } else {
                    (
                        tr(lang, "KCP: Off", "KCP：未启用").to_string(),
                        theme::SURFACE_HIGH,
                        theme::TEXT_MUTED,
                    )
                };
            status_badge(ui, "◈", &kcp_txt, kcp_bg, kcp_fg);

            let (quic_txt, quic_bg, quic_fg) =
                if tel.quic_tunnel_established || tel.quic_active_sessions > 0 {
                    (
                        match lang {
                            Lang::En => {
                                if tel.quic_active_sessions > 0 {
                                    format!("QUIC: Established ({})", tel.quic_active_sessions)
                                } else {
                                    "QUIC: Established".to_string()
                                }
                            }
                            Lang::ZhCn => {
                                if tel.quic_active_sessions > 0 {
                                    format!("QUIC：已建立 ({})", tel.quic_active_sessions)
                                } else {
                                    "QUIC：已建立".to_string()
                                }
                            }
                        },
                        theme::SUCCESS_BG,
                        theme::SUCCESS_FG,
                    )
                } else if tel.quic_source_started || tel.quic_dest_started {
                    (
                        tr(lang, "QUIC: Ready (Idle)", "QUIC：就绪（无会话）").to_string(),
                        theme::PRIMARY_CONTAINER,
                        theme::ON_PRIMARY_CONTAINER,
                    )
                } else {
                    (
                        tr(lang, "QUIC: Off", "QUIC：未启用").to_string(),
                        theme::SURFACE_HIGH,
                        theme::TEXT_MUTED,
                    )
                };
            status_badge(ui, "⚡", &quic_txt, quic_bg, quic_fg);
        });

        ui.add_space(6.0);
        // Cumulative & live network traffic
        ui.horizontal_wrapped(|ui| {
            mono_pill(
                ui,
                "↓",
                &format!(
                    "{}: {} ({})",
                    tr(lang, "DL", "下行"),
                    format_bytes(tel.total_rx_bytes),
                    format_rate(tel.rx_bytes_per_sec)
                ),
            );
            mono_pill(
                ui,
                "↑",
                &format!(
                    "{}: {} ({})",
                    tr(lang, "UL", "上行"),
                    format_bytes(tel.total_tx_bytes),
                    format_rate(tel.tx_bytes_per_sec)
                ),
            );
            if tel.active_port_forwards > 0 {
                mono_pill(
                    ui,
                    "⇄",
                    &format!(
                        "{}: {}",
                        tr(lang, "UDP Forwards", "UDP 转发"),
                        tel.active_port_forwards
                    ),
                );
            }
        });

        if let Some(ref err) = tel.latest_error {
            if !err.trim().is_empty() {
                ui.add_space(6.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("⚠  {err}"))
                            .size(12.0)
                            .color(theme::WARNING_FG),
                    )
                    .wrap(),
                );
            }
        }

        ui.add_space(8.0);
        ui.label(
            RichText::new(match lang {
                Lang::En => format!("Peers ({})", tel.peers.len()),
                Lang::ZhCn => format!("对端节点 ({})", tel.peers.len()),
            })
            .strong()
            .size(13.0),
        );
        ui.add_space(4.0);

        if tel.peers.is_empty() {
            ui.label(
                RichText::new(tr(
                    lang,
                    "No peers discovered yet. Waiting for tracker / relay handshake...",
                    "尚未发现其他节点，正在等待公共服务器或对端握手...",
                ))
                .size(12.0)
                .color(theme::TEXT_MUTED),
            );
        } else {
            for peer in &tel.peers {
                Frame::new()
                    .fill(theme::SURFACE_LOW)
                    .stroke(Stroke::new(1.0, theme::OUTLINE))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        let pw = ui.available_width();
                        ui.set_width(pw);
                        ui.set_max_width(pw);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&peer.hostname).strong().size(13.0));
                            if let Some(ref ip) = peer.mesh_ipv4 {
                                mono_pill(ui, "●", ip);
                            }
                            if peer.is_public_server {
                                status_badge(
                                    ui,
                                    "☁",
                                    tr(lang, "Public Relay", "公共中转"),
                                    theme::SURFACE_HIGH,
                                    theme::TEXT_MUTED,
                                );
                            } else if peer.is_p2p {
                                status_badge(
                                    ui,
                                    "⚡",
                                    tr(lang, "P2P Direct", "P2P 直连"),
                                    theme::SUCCESS_BG,
                                    theme::SUCCESS_FG,
                                );
                            } else {
                                let hops = peer.cost.max(2);
                                let lbl = match lang {
                                    Lang::En => format!("Relayed ({hops} hops)"),
                                    Lang::ZhCn => format!("中转 ({hops} 跳)"),
                                };
                                status_badge(
                                    ui,
                                    "⇄",
                                    &lbl,
                                    theme::WARNING_BG,
                                    theme::WARNING_FG,
                                );
                                if let Some(ref ip) = peer.mesh_ipv4
                                    && icon_text_button(
                                        ui,
                                        "⚡",
                                        tr(lang, "Punch P2P", "尝试 P2P"),
                                        ButtonTone::Secondary,
                                    )
                                    .clicked()
                                {
                                    actions.push(UiAction::TriggerEasyTierP2p {
                                        profile_id: profile.id.clone(),
                                        target_ip: Some(ip.clone()),
                                    });
                                }
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            mono_pill(
                                ui,
                                "◈",
                                &format!("{}: {}", tr(lang, "Proto", "协议"), peer.tunnel_proto),
                            );
                            if let Some(lat) = peer.latency_ms {
                                let loss_part = peer
                                    .loss_rate
                                    .map(|l| format!(" · {:.1}%", l * 100.0))
                                    .unwrap_or_default();
                                mono_pill(ui, "⏱", &format!("{lat:.1} ms{loss_part}"));
                            }
                            mono_pill(
                                ui,
                                "↓↑",
                                &format!(
                                    "↓{} / ↑{}",
                                    format_bytes(peer.rx_bytes),
                                    format_bytes(peer.tx_bytes)
                                ),
                            );
                            if peer.kcp_input {
                                status_badge(
                                    ui,
                                    "✓",
                                    "KCP",
                                    theme::PRIMARY_CONTAINER,
                                    theme::ON_PRIMARY_CONTAINER,
                                );
                            }
                            if peer.quic_input {
                                status_badge(
                                    ui,
                                    "✓",
                                    "QUIC",
                                    theme::PRIMARY_CONTAINER,
                                    theme::ON_PRIMARY_CONTAINER,
                                );
                            }
                        });
                    });
                ui.add_space(5.0);
            }
        }
    });
    ui.add_space(12.0);
}

fn render_et_editor(
    ui: &mut Ui,
    state: &mut AppUiState,
    data: &ClientConfigData,
    et_status: &dyn Fn(&str) -> EasyTierStatus,
    actions: &mut Vec<UiAction>,
) {
    let lang = state.active_lang;
    let narrow = ui.available_width() < 520.0;
    let existing_saved = state
        .selected_et_id
        .as_deref()
        .and_then(|id| data.easytier_profiles.iter().find(|p| p.id == id));
    let is_dirty = existing_saved.is_some_and(|saved| {
        saved.name != state.et_name_draft.trim() || saved.raw_toml != state.et_toml_draft
    });

    card_frame().show(ui, |ui| {
        if state.scroll_to_et_editor {
            ui.scroll_to_cursor(Some(egui::Align::TOP));
            state.scroll_to_et_editor = false;
        }
        let w = ui.available_width();
        ui.set_width(w);
        ui.set_max_width(w);

        ui.horizontal_wrapped(|ui| {
            let title = if let Some(saved) = existing_saved {
                match lang {
                    Lang::En => format!("✎  Edit Profile · {}", saved.name),
                    Lang::ZhCn => format!("✎  编辑配置 · {}", saved.name),
                }
            } else {
                tr(lang, "+  New EasyTier Profile", "+  新建 EasyTier 配置").to_string()
            };
            ui.label(RichText::new(title).size(15.0).strong());
            if is_dirty {
                status_badge(
                    ui,
                    "●",
                    tr(lang, "Unsaved changes", "有未保存更改"),
                    theme::WARNING_BG,
                    theme::WARNING_FG,
                );
            } else if let Some(notice) = state.et_saved_notice.as_deref() {
                status_badge(ui, "✓", notice, theme::SUCCESS_BG, theme::SUCCESS_FG);
            }
        });
        ui.add_space(8.0);

        ui.label(RichText::new(tr(lang, "Profile Name", "配置名称")).strong());
        ui.add_space(4.0);
        if ui
            .add(
                egui::TextEdit::singleline(&mut state.et_name_draft)
                    .desired_width(if narrow { f32::INFINITY } else { 240.0 })
                    .hint_text("OfficeMesh"),
            )
            .changed()
        {
            state.et_saved_notice = None;
        }
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if icon_text_button(
                ui,
                "📂",
                tr(lang, "Import .toml", "导入 .toml"),
                ButtonTone::Secondary,
            )
            .clicked()
            {
                actions.push(UiAction::PickTomlFile);
            }
            let save_label = if existing_saved.is_some() {
                tr(lang, "Save Changes", "保存修改")
            } else {
                tr(lang, "Save Profile", "保存配置")
            };
            if icon_text_button(ui, "💾", save_label, ButtonTone::Primary).clicked()
                && !state.et_name_draft.trim().is_empty()
            {
                let id = state
                    .selected_et_id
                    .clone()
                    .unwrap_or_else(|| new_id("etnet"));
                state.selected_et_id = Some(id.clone());
                state.et_saved_notice = Some(tr(lang, "Saved", "已保存").to_string());
                actions.push(UiAction::SaveEasyTierProfile(EasyTierNetworkProfile {
                    id,
                    name: state.et_name_draft.trim().to_string(),
                    raw_toml: state.et_toml_draft.clone(),
                }));
            }
            if let Some(saved) = existing_saved
                && is_dirty
                && icon_text_button(
                    ui,
                    "↺",
                    tr(lang, "Revert", "还原"),
                    ButtonTone::Secondary,
                )
                .clicked()
            {
                state.select_easytier_profile(saved);
            }
            if let Some(saved) = existing_saved {
                let id = saved.id.clone();
                let st = et_status(&id);
                if !matches!(st, EasyTierStatus::ManualWarm | EasyTierStatus::Active)
                    && icon_text_button(
                        ui,
                        "⚡",
                        tr(lang, "Warmup", "预热"),
                        ButtonTone::Secondary,
                    )
                    .clicked()
                {
                    actions.push(UiAction::WarmupEasyTier(id.clone()));
                }
                if !matches!(st, EasyTierStatus::Idle)
                    && icon_text_button(
                        ui,
                        "⏹",
                        tr(lang, "Teardown", "停止"),
                        ButtonTone::Danger,
                    )
                    .clicked()
                {
                    actions.push(UiAction::TeardownEasyTier(id.clone()));
                }
                if icon_text_button(ui, "🗑", tr(lang, "Delete", "删除"), ButtonTone::Danger)
                    .clicked()
                {
                    actions.push(UiAction::DeleteEasyTierProfile(id));
                    state.selected_et_id = None;
                    state.et_name_draft.clear();
                    state.et_toml_draft.clear();
                    state.et_saved_notice = None;
                }
            }
        });

        if let Some(saved) = existing_saved
            && is_dirty
            && !matches!(et_status(&saved.id), EasyTierStatus::Idle)
        {
            ui.add_space(6.0);
            ui.add(
                egui::Label::new(
                    RichText::new(tr(
                        lang,
                        "Saving changes will restart this running EasyTier instance with the updated TOML.",
                        "保存修改将使用新的 TOML 重启当前运行中的 EasyTier 实例。",
                    ))
                    .size(12.0)
                    .color(theme::WARNING_FG),
                )
                .wrap(),
            );
        }

        ui.add_space(8.0);
        ui.label(
            RichText::new(tr(lang, "Configuration (TOML)", "配置文件 (TOML)"))
                .strong()
                .size(13.0),
        );
        if ui
            .add(
                egui::TextEdit::multiline(&mut state.et_toml_draft)
                    .font(egui::TextStyle::Monospace)
                    .desired_rows(if narrow { 10 } else { 14 })
                    .desired_width(f32::INFINITY),
            )
            .changed()
        {
            state.et_saved_notice = None;
        }

        ui.add_space(8.0);
        match preview_toml_metadata(&state.et_toml_draft) {
            Ok(net_name) => {
                let msg = match (lang, net_name) {
                    (Lang::En, Some(n)) => format!(
                        "ℹ  Valid TOML (network: {n}). Strictly enforced in no-tun mode (flags.no_tun = true, userspace smoltcp UDP port_forward)."
                    ),
                    (Lang::En, None) => {
                        "ℹ  Valid TOML. Strictly enforced in no-tun mode (zero WinTun / VpnService)."
                            .to_string()
                    }
                    (Lang::ZhCn, Some(n)) => format!(
                        "ℹ  TOML 有效（网络名：{n}）。客户端自动强制免 TUN 模式（flags.no_tun = true，用户态 smoltcp UDP 转发）。"
                    ),
                    (Lang::ZhCn, None) => {
                        "ℹ  TOML 有效。客户端自动强制免 TUN 模式（无需 WinTun 驱动或 Android VPN 权限）。"
                            .to_string()
                    }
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
                error_box(
                    ui,
                    lang,
                    "et_toml_err",
                    tr(lang, "TOML Syntax Error", "TOML 语法错误"),
                    &err_msg,
                    96.0,
                    false,
                );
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
    let lang = state.active_lang;
    let draft = state
        .settings_draft
        .get_or_insert_with(|| SettingsFormDraft::from_settings(&data.settings));
    let narrow = ui.available_width() < 540.0;

    ui.label(
        RichText::new(tr(lang, "Client Settings", "客户端设置"))
            .size(20.0)
            .strong(),
    );
    ui.add_space(10.0);

    // Language card (instant apply on click)
    card_frame().show(ui, |ui| {
        let w = ui.available_width();
        ui.set_width(w);
        ui.set_max_width(w);
        ui.label(
            RichText::new(tr(lang, "🌐  Display Language", "🌐  界面语言"))
                .size(15.0)
                .strong(),
        );
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            for choice in UiLanguage::ALL {
                let tone = if draft.language == choice {
                    ButtonTone::ActiveSegment
                } else {
                    ButtonTone::Secondary
                };
                if icon_text_button(ui, "🌐", ui_language_label(lang, choice), tone).clicked()
                    && draft.language != choice
                {
                    draft.language = choice;
                    let saved = draft.to_settings(&data.settings);
                    *draft = SettingsFormDraft::from_settings(&saved);
                    actions.push(UiAction::SaveSettings(saved));
                }
            }
        });
    });

    if state.platform == PlatformKind::Android {
        ui.add_space(12.0);
        render_android_update_card(ui, lang, &state.app_update, actions);
    }

    ui.add_space(12.0);
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(
            RichText::new(tr(lang, "Connection & Failover", "连接与故障转移"))
                .size(15.0)
                .strong(),
        );
        ui.add_space(8.0);

        if narrow {
            ui.label(
                RichText::new(tr(lang, "Client Device Name", "客户端设备名称"))
                    .size(12.5)
                    .color(theme::TEXT_MUTED),
            );
            ui.add(egui::TextEdit::singleline(&mut draft.device_name).desired_width(f32::INFINITY));
            ui.add_space(8.0);

            if state.platform == PlatformKind::Desktop {
                ui.label(
                    RichText::new(tr(lang, "Sidebar Toggle Hotkey", "侧边栏快捷键"))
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
                tr(lang, "Direct Address Timeout", "直连地址超时"),
                &mut draft.direct_timeout_ms,
                "ms (500–10000)",
            );
            render_numeric_setting(
                ui,
                tr(lang, "EasyTier Cold-Start Timeout", "EasyTier 冷启动超时"),
                &mut draft.easytier_cold_timeout_ms,
                "ms (4000–15000)",
            );
            render_numeric_setting(
                ui,
                tr(lang, "EasyTier Warm Timeout", "EasyTier 预热连接超时"),
                &mut draft.easytier_warm_timeout_ms,
                "ms (1000–8000)",
            );
            render_numeric_setting(
                ui,
                tr(lang, "EasyTier Warm Keepalive", "EasyTier 断开后保活时长"),
                &mut draft.easytier_keepalive_secs,
                tr(lang, "sec (60–600)", "秒 (60–600)"),
            );
            render_numeric_setting(
                ui,
                tr(lang, "EasyTier Tunnel Wire MTU Cap", "EasyTier 隧道 MTU 上限"),
                &mut draft.easytier_wire_mtu,
                tr(lang, "bytes (1200–1280)", "字节 (1200–1280)"),
            );
        } else {
            egui::Grid::new("settings_grid")
                .num_columns(2)
                .spacing([16.0, 10.0])
                .show(ui, |ui| {
                    ui.label(tr(lang, "Client Device Name:", "客户端设备名称："));
                    ui.add(egui::TextEdit::singleline(&mut draft.device_name).desired_width(240.0));
                    ui.end_row();

                    if state.platform == PlatformKind::Desktop {
                        ui.label(tr(lang, "Sidebar Toggle Hotkey:", "侧边栏快捷键："));
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.sidebar_hotkey)
                                .desired_width(240.0),
                        );
                        ui.end_row();
                    }

                    ui.label(tr(lang, "Direct Address Timeout:", "直连地址超时："));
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

                    ui.label(tr(
                        lang,
                        "EasyTier Cold-Start Timeout:",
                        "EasyTier 冷启动超时：",
                    ));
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

                    ui.label(tr(lang, "EasyTier Warm Timeout:", "EasyTier 预热连接超时："));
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

                    ui.label(tr(
                        lang,
                        "EasyTier Warm Keepalive:",
                        "EasyTier 断开后保活时长：",
                    ));
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.easytier_keepalive_secs)
                                .desired_width(110.0),
                        );
                        ui.label(
                            RichText::new(tr(lang, "sec (60–600)", "秒 (60–600)"))
                                .size(12.0)
                                .color(theme::TEXT_MUTED),
                        );
                    });
                    ui.end_row();

                    ui.label(tr(
                        lang,
                        "EasyTier Tunnel Wire MTU Cap:",
                        "EasyTier 隧道 MTU 上限：",
                    ));
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.easytier_wire_mtu)
                                .desired_width(110.0),
                        );
                        ui.label(
                            RichText::new(tr(lang, "bytes (1200–1280)", "字节 (1200–1280)"))
                                .size(12.0)
                                .color(theme::TEXT_MUTED),
                        );
                    });
                    ui.end_row();
                });
        }

        ui.add_space(6.0);
        if icon_text_button(
            ui,
            "💾",
            tr(lang, "Save Settings", "保存设置"),
            ButtonTone::Primary,
        )
        .clicked()
        {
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
                    RichText::new(tr(
                        lang,
                        "⌨  Android External Keyboard (AccessibilityService)",
                        "⌨  Android 外接键盘捕获（无障碍服务）",
                    ))
                    .size(15.0)
                    .strong(),
                )
                .wrap(),
            );
            ui.add_space(6.0);
            if state.android_accessibility_active {
                status_badge(
                    ui,
                    "✓",
                    tr(lang, "Active", "已启用"),
                    theme::SUCCESS_BG,
                    theme::SUCCESS_FG,
                );
            } else {
                status_badge(
                    ui,
                    "⚠",
                    tr(lang, "Not Enabled", "未启用"),
                    theme::WARNING_BG,
                    theme::WARNING_FG,
                );
            }
            ui.add_space(6.0);
            ui.add(
                egui::Label::new(
                    RichText::new(tr(
                        lang,
                        "Intercepts Alt+Tab, Win/Meta, Esc, and language keys ONLY while streaming is in the foreground.",
                        "仅在串流前台运行时拦截 Alt+Tab、Win 键、Esc 与输入法切换键并透传给远程主机。",
                    ))
                    .size(12.5)
                    .color(theme::TEXT_MUTED),
                )
                .wrap(),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(tr(
                    lang,
                    "Android 13+ Sideload Onboarding Steps:",
                    "Android 13+ 侧载启用步骤：",
                ))
                .strong(),
            );
            ui.add(
                egui::Label::new(tr(
                    lang,
                    "1. Tap 'Open App Info' below.",
                    "1. 点击下方「打开应用信息」。",
                ))
                .wrap(),
            );
            ui.add(
                egui::Label::new(tr(
                    lang,
                    "2. Tap the ⋮ menu in the top-right corner -> 'Allow restricted settings'.",
                    "2. 点击右上角 ⋮ 菜单 →「允许受限制的设置」。",
                ))
                .wrap(),
            );
            ui.add(
                egui::Label::new(tr(
                    lang,
                    "3. Return and tap 'Open Accessibility Settings' -> enable Punktfunk Key Capture.",
                    "3. 返回点击「打开无障碍设置」→ 启用 Punktfunk 按键捕获服务。",
                ))
                .wrap(),
            );
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if icon_text_button(
                    ui,
                    "ℹ",
                    tr(lang, "Open App Info", "打开应用信息"),
                    ButtonTone::Secondary,
                )
                .clicked()
                {
                    actions.push(UiAction::OpenAndroidAppInfo);
                }
                if icon_text_button(
                    ui,
                    "⌨",
                    tr(lang, "Open Accessibility Settings", "打开无障碍设置"),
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

fn render_android_update_card(
    ui: &mut Ui,
    lang: Lang,
    upd: &crate::state::AppUpdateState,
    actions: &mut Vec<UiAction>,
) {
    use crate::state::AppUpdatePhase;

    card_frame().show(ui, |ui| {
        let w = ui.available_width();
        ui.set_width(w);
        ui.set_max_width(w);

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(tr(lang, "⬆  App Updates", "⬆  应用更新"))
                    .size(15.0)
                    .strong(),
            );
            if !upd.current_version.is_empty() {
                mono_pill(ui, "v", &upd.current_version);
            }
        });
        ui.add_space(6.0);

        match upd.phase {
            AppUpdatePhase::Idle => {
                ui.add(
                    egui::Label::new(
                        RichText::new(tr(
                            lang,
                            "Check GitHub Releases for newer PTFEnhanced Android APK builds.",
                            "检查 GitHub Releases 获取最新的 PTFEnhanced Android 安装包。",
                        ))
                        .size(12.5)
                        .color(theme::TEXT_MUTED),
                    )
                    .wrap(),
                );
            }
            AppUpdatePhase::Checking => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr(
                        lang,
                        "Checking GitHub Releases...",
                        "正在检查 GitHub Releases...",
                    ));
                });
            }
            AppUpdatePhase::UpToDate => {
                status_badge(
                    ui,
                    "✓",
                    tr(lang, "Up to date", "已是最新版本"),
                    theme::SUCCESS_BG,
                    theme::SUCCESS_FG,
                );
                if let Some(latest) = upd.latest_version.as_deref() {
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(match lang {
                                Lang::En => format!("Latest release: v{latest}"),
                                Lang::ZhCn => format!("最新发行版：v{latest}"),
                            })
                            .size(12.5)
                            .color(theme::TEXT_MUTED),
                        )
                        .wrap(),
                    );
                }
            }
            AppUpdatePhase::Available => {
                let latest = upd.latest_version.as_deref().unwrap_or("");
                status_badge(
                    ui,
                    "⬆",
                    &match lang {
                        Lang::En => format!("Update available: v{latest}"),
                        Lang::ZhCn => format!("发现新版本：v{latest}"),
                    },
                    theme::PRIMARY_CONTAINER,
                    theme::ON_PRIMARY_CONTAINER,
                );
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(tr(
                            lang,
                            "Tap below to download the APK, verify its SHA-256 checksum, and launch the Android installer.",
                            "点击下方按钮即可下载 APK、校验 SHA-256 完整性并拉起系统安装器。",
                        ))
                        .size(12.5)
                        .color(theme::TEXT_MUTED),
                    )
                    .wrap(),
                );
            }
            AppUpdatePhase::Downloading => {
                let pct = upd.download_pct.min(100);
                ui.label(match lang {
                    Lang::En => format!("Downloading APK... {pct}%"),
                    Lang::ZhCn => format!("正在下载安装包... {pct}%"),
                });
                ui.add_space(4.0);
                ui.add(
                    egui::ProgressBar::new(f32::from(pct) / 100.0)
                        .desired_width(ui.available_width())
                        .show_percentage(),
                );
            }
            AppUpdatePhase::Verifying => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr(
                        lang,
                        "Verifying SHA-256 checksum...",
                        "正在校验 SHA-256 完整性...",
                    ));
                });
            }
            AppUpdatePhase::ReadyToInstall => {
                status_badge(
                    ui,
                    "✓",
                    tr(lang, "Installer launched", "已拉起系统安装器"),
                    theme::SUCCESS_BG,
                    theme::SUCCESS_FG,
                );
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(tr(
                            lang,
                            "Follow Android's install prompt to finish updating. You can tap Install again if you dismissed it.",
                            "请按系统安装提示完成更新；如误关闭提示，可再次点击下方安装按钮。",
                        ))
                        .size(12.5)
                        .color(theme::TEXT_MUTED),
                    )
                    .wrap(),
                );
            }
            AppUpdatePhase::PermissionNeeded => {
                status_badge(
                    ui,
                    "⚠",
                    tr(lang, "Install permission required", "需要允许安装未知应用"),
                    theme::WARNING_BG,
                    theme::WARNING_FG,
                );
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(tr(
                            lang,
                            "Enable 'Allow from this source' in Android Settings, then return and tap Download & Install.",
                            "请在系统设置中开启「允许来自此来源的应用」，返回后再点击一键下载并安装。",
                        ))
                        .size(12.5)
                        .color(theme::TEXT_MUTED),
                    )
                    .wrap(),
                );
            }
            AppUpdatePhase::Error => {
                let msg = upd.detail.as_deref().unwrap_or(tr(
                    lang,
                    "Update check or download failed.",
                    "检查更新或下载失败。",
                ));
                error_box(
                    ui,
                    lang,
                    "android_update_err",
                    tr(lang, "Update Error", "更新失败"),
                    msg,
                    90.0,
                    false,
                );
            }
        }

        ui.add_space(8.0);
        let busy = matches!(
            upd.phase,
            AppUpdatePhase::Checking | AppUpdatePhase::Downloading | AppUpdatePhase::Verifying
        );
        ui.horizontal_wrapped(|ui| {
            if matches!(
                upd.phase,
                AppUpdatePhase::Available
                    | AppUpdatePhase::ReadyToInstall
                    | AppUpdatePhase::PermissionNeeded
            ) {
                let label = if upd.phase == AppUpdatePhase::ReadyToInstall {
                    tr(lang, "Install APK", "重新安装 APK")
                } else {
                    tr(lang, "Download & Install", "一键下载并安装")
                };
                if icon_text_button(ui, "⬇", label, ButtonTone::Primary).clicked() {
                    actions.push(UiAction::InstallAppUpdate);
                }
            }

            if !busy
                && icon_text_button(
                    ui,
                    "↻",
                    tr(lang, "Check for Updates", "检查更新"),
                    if upd.phase == AppUpdatePhase::Available {
                        ButtonTone::Secondary
                    } else {
                        ButtonTone::Primary
                    },
                )
                .clicked()
            {
                actions.push(UiAction::CheckAppUpdate);
            }

            if let Some(url) = upd.notes_url.as_deref().filter(|u| !u.is_empty())
                && icon_text_button(
                    ui,
                    "↗",
                    tr(lang, "Release Notes", "更新日志"),
                    ButtonTone::Secondary,
                )
                .clicked()
            {
                actions.push(UiAction::OpenAppReleaseNotes(url.to_string()));
            }
        });
    });
}

fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
