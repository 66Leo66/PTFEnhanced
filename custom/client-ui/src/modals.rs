//! Modal dialogs: Connecting Progress (Sequential Failover), Pairing (Master Password / Host PIN), Add Host.

use crate::i18n::{tr, ttl_label, Lang};
use crate::state::{AppUiState, PairingMethod, UiAction};
use crate::theme;
use crate::widgets::{error_box, icon_text_button, mono_pill, status_badge, ButtonTone};
use egui::{Align2, Color32, CornerRadius, Frame, Margin, Order, RichText, ScrollArea, Sense, Stroke};
use pf_custom_client_core::model::new_id;
use pf_custom_client_core::{
    AuthErrorKind, ClientConfigData, CredentialTtlChoice, HostAddress, HostEntry, StreamPrefs,
    DEFAULT_PUNKTFUNK_PORT,
};

const MODAL_INNER_MARGIN: i8 = 16;

fn modal_bounds(ctx: &egui::Context, state: &AppUiState, max_w: f32) -> (f32, f32, egui::Vec2) {
    let screen = ctx.screen_rect();
    let insets = state.safe_insets;
    let chrome_x = 32.0 + f32::from(MODAL_INNER_MARGIN) * 2.0;
    let avail_w = (screen.width() - insets.left - insets.right - chrome_x).max(200.0);
    let avail_h = (screen.height() - insets.top - insets.bottom - 116.0).max(160.0);
    let width = avail_w.min(max_w);
    let offset_y = (insets.top - insets.bottom) * 0.5;
    (width, avail_h, egui::vec2(0.0, offset_y))
}

fn render_modal_scrim(ctx: &egui::Context) {
    let screen = ctx.screen_rect();
    egui::Area::new("ptfenhanced_modal_scrim".into())
        .order(Order::Middle)
        .fixed_pos(screen.min)
        .movable(false)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(rect, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(0, 0, 0, 175));
        });
}

fn modal_frame(ctx: &egui::Context) -> Frame {
    Frame::window(&ctx.style())
        .fill(theme::SURFACE_CARD)
        .stroke(Stroke::new(1.0, theme::OUTLINE_STRONG))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(MODAL_INNER_MARGIN))
        .shadow(egui::Shadow {
            offset: [0, 4],
            blur: 10,
            spread: 0,
            color: Color32::from_black_alpha(130),
        })
}

pub fn render_modals(
    ctx: &egui::Context,
    state: &mut AppUiState,
    data: &ClientConfigData,
    actions: &mut Vec<UiAction>,
) {
    let has_modal = state.connecting_modal.is_some()
        || state.pairing_modal.is_some()
        || state.add_host_modal.is_some();
    if !has_modal {
        return;
    }
    render_modal_scrim(ctx);
    render_connecting_modal(ctx, state, actions);
    render_pairing_modal(ctx, state, actions);
    render_add_host_modal(ctx, state, data, actions);
}

fn render_connecting_modal(
    ctx: &egui::Context,
    state: &mut AppUiState,
    actions: &mut Vec<UiAction>,
) {
    let Some(modal) = state.connecting_modal.clone() else {
        return;
    };
    let lang = state.active_lang;
    let (width, max_h, offset) = modal_bounds(ctx, state, 420.0);

    let resp = egui::Window::new(tr(lang, "Connecting to Host", "正在连接主机"))
        .id(egui::Id::new("ptfenhanced_connecting_modal"))
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, offset)
        .default_width(width)
        .min_width(width)
        .max_width(width)
        .frame(modal_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.set_max_width(width);
            ScrollArea::vertical()
                .max_height(max_h)
                .auto_shrink([false, true])
                .drag_to_scroll(true)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.add_space(4.0);
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&modal.host_name).size(16.0).strong());
                            ui.label(
                                RichText::new(&modal.mode_label)
                                    .size(12.5)
                                    .color(theme::TEXT_MUTED),
                            );
                        });
                    });
                    ui.add_space(12.0);

                    for step in &modal.steps {
                        let failed = step.failed_reason.is_some();
                        let (bg, fg, badge_icon, badge_txt) = if failed {
                            (
                                theme::WARNING_BG,
                                theme::WARNING_FG,
                                "⚠",
                                tr(lang, "Failed", "失败"),
                            )
                        } else {
                            (
                                theme::PRIMARY_CONTAINER,
                                theme::ON_PRIMARY_CONTAINER,
                                "●",
                                tr(lang, "Trying...", "尝试中..."),
                            )
                        };
                        Frame::new()
                            .fill(theme::SURFACE_LOW)
                            .stroke(Stroke::new(1.0, theme::OUTLINE))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                let inner_w = ui.available_width();
                                ui.set_width(inner_w);
                                ui.set_max_width(inner_w);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "[{}/{}] {}",
                                            step.attempt_index, step.total_attempts, step.summary
                                        ))
                                        .strong()
                                        .size(13.0),
                                    );
                                });
                                ui.add_space(4.0);
                                status_badge(ui, badge_icon, badge_txt, bg, fg);
                                let detail_text = match step.failed_reason.as_deref() {
                                    Some(err) => Some(err),
                                    None if !step.detail.is_empty()
                                        && !step.detail.starts_with("Trying [") =>
                                    {
                                        Some(step.detail.as_str())
                                    }
                                    None => None,
                                };
                                if let Some(detail_text) = detail_text {
                                    ui.add_space(4.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(detail_text)
                                                .size(12.0)
                                                .color(if failed {
                                                    theme::WARNING_FG
                                                } else {
                                                    theme::TEXT_MUTED
                                                }),
                                        )
                                        .wrap(),
                                    );
                                }
                            });
                        ui.add_space(6.0);
                    }

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if icon_text_button(
                            ui,
                            "✕",
                            tr(lang, "Cancel", "取消"),
                            ButtonTone::Danger,
                        )
                        .clicked()
                        {
                            actions.push(UiAction::CancelConnect);
                            state.connecting_modal = None;
                        }
                    });
                });
        });
    if let Some(ir) = resp {
        ctx.move_to_top(ir.response.layer_id);
    }
}

fn render_pairing_modal(
    ctx: &egui::Context,
    state: &mut AppUiState,
    actions: &mut Vec<UiAction>,
) {
    let Some(mut modal) = state.pairing_modal.clone() else {
        return;
    };
    let lang = state.active_lang;
    let mut close = false;
    let (width, max_h, offset) = modal_bounds(ctx, state, 440.0);

    let title = match lang {
        Lang::En => format!("Pair with {}", modal.host_name),
        Lang::ZhCn => format!("配对主机 {}", modal.host_name),
    };
    let resp = egui::Window::new(title)
        .id(egui::Id::new("ptfenhanced_pairing_modal"))
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, offset)
        .default_width(width)
        .min_width(width)
        .max_width(width)
        .frame(modal_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.set_max_width(width);
            ScrollArea::vertical()
                .max_height(max_h)
                .auto_shrink([false, true])
                .drag_to_scroll(true)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if icon_text_button(
                            ui,
                            "🔑",
                            tr(lang, "Master Password", "主密码配对"),
                            if modal.method == PairingMethod::MasterPassword {
                                ButtonTone::ActiveSegment
                            } else {
                                ButtonTone::Secondary
                            },
                        )
                        .clicked()
                        {
                            modal.method = PairingMethod::MasterPassword;
                            modal.error_message = None;
                        }
                        if icon_text_button(
                            ui,
                            "#",
                            tr(lang, "Host PIN", "主机 PIN 码"),
                            if modal.method == PairingMethod::HostPin {
                                ButtonTone::ActiveSegment
                            } else {
                                ButtonTone::Secondary
                            },
                        )
                        .clicked()
                        {
                            modal.method = PairingMethod::HostPin;
                            modal.error_message = None;
                        }
                    });
                    ui.add_space(8.0);

                    let reason_text = match (modal.method, modal.reason) {
                        (PairingMethod::MasterPassword, AuthErrorKind::Unpaired) => tr(
                            lang,
                            "PTFEnhanced Host: enter the host Master Password to pair directly over QUIC (SPAKE2).",
                            "PTFEnhanced 主机：输入主机主密码即可直接通过 QUIC (SPAKE2) 完成配对。",
                        ),
                        (PairingMethod::MasterPassword, AuthErrorKind::CredentialExpired) => tr(
                            lang,
                            "Your credential has expired. Re-enter the Master Password to renew trust (host & addresses preserved).",
                            "凭据已过期。请重新输入主密码以续期信任（主机与地址列表将保留）。",
                        ),
                        (PairingMethod::HostPin, _) => tr(
                            lang,
                            "Official Punktfunk / Web PIN: open the host web console (Devices -> Pair with PIN) and enter the PIN below.",
                            "官方 Punktfunk / 网页 PIN：在主机控制台（设备 → 使用 PIN 配对）获取 PIN 码并在下方输入。",
                        ),
                    };
                    ui.add(
                        egui::Label::new(
                            RichText::new(reason_text)
                                .size(12.5)
                                .color(theme::TEXT_MUTED),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);

                    mono_pill(
                        ui,
                        if modal.address.is_easytier() {
                            "◈"
                        } else {
                            "⚡"
                        },
                        &format!(
                            "{}: {}",
                            tr(lang, "Address", "地址"),
                            modal.address.endpoint_display()
                        ),
                    );
                    if let Some(ref fp) = modal.verified_fingerprint {
                        ui.add_space(4.0);
                        let short = if fp.len() >= 16 { &fp[..16] } else { fp };
                        status_badge(
                            ui,
                            "✓",
                            &format!("{}: SHA256:{short}...", tr(lang, "Pinned", "已锁定指纹")),
                            theme::SUCCESS_BG,
                            theme::SUCCESS_FG,
                        );
                    }

                    ui.add_space(10.0);
                    match modal.method {
                        PairingMethod::MasterPassword => {
                            ui.label(
                                RichText::new(tr(lang, "Host Master Password", "主机主密码"))
                                    .strong()
                                    .size(13.0),
                            );
                            let pw_w = (ui.available_width() - 92.0).max(120.0);
                            ui.horizontal(|ui| {
                                let edit = egui::TextEdit::singleline(&mut modal.password_input)
                                    .password(!modal.reveal_password)
                                    .desired_width(pw_w)
                                    .hint_text(tr(
                                        lang,
                                        "Enter host master password",
                                        "输入主机主密码",
                                    ));
                                let resp = ui.add(edit);
                                if resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                    && !modal.password_input.is_empty()
                                    && !modal.submitting
                                {
                                    modal.submitting = true;
                                    modal.error_message = None;
                                    actions.push(UiAction::SubmitMasterPair {
                                        host_id: modal.host_id.clone(),
                                        address: modal.address.clone(),
                                        password: modal.password_input.clone(),
                                        ttl_choice: modal.ttl_choice,
                                    });
                                }
                                if icon_text_button(
                                    ui,
                                    "◉",
                                    if modal.reveal_password {
                                        tr(lang, "Hide", "隐藏")
                                    } else {
                                        tr(lang, "Show", "显示")
                                    },
                                    ButtonTone::Secondary,
                                )
                                .clicked()
                                {
                                    modal.reveal_password = !modal.reveal_password;
                                }
                            });

                            ui.add_space(10.0);
                            ui.label(
                                RichText::new(tr(lang, "Credential Validity", "凭据有效期"))
                                    .strong()
                                    .size(13.0),
                            );
                            ui.horizontal_wrapped(|ui| {
                                for ttl in CredentialTtlChoice::ALL {
                                    let icon = match ttl {
                                        CredentialTtlChoice::Hours24 => "⏱",
                                        CredentialTtlChoice::Days7 => "▣",
                                        CredentialTtlChoice::Days30 => "▤",
                                        CredentialTtlChoice::NoExpire => "∞",
                                    };
                                    let tone = if modal.ttl_choice == ttl {
                                        ButtonTone::ActiveSegment
                                    } else {
                                        ButtonTone::Secondary
                                    };
                                    if icon_text_button(ui, icon, ttl_label(lang, ttl), tone)
                                        .clicked()
                                    {
                                        modal.ttl_choice = ttl;
                                    }
                                }
                            });
                        }
                        PairingMethod::HostPin => {
                            ui.label(
                                RichText::new(tr(lang, "Host Pairing PIN", "主机配对 PIN 码"))
                                    .strong()
                                    .size(13.0),
                            );
                            let edit = egui::TextEdit::singleline(&mut modal.pin_input)
                                .desired_width(f32::INFINITY)
                                .hint_text(tr(
                                    lang,
                                    "Enter 4-6 digit PIN from host console",
                                    "输入主机控制台显示的 4-6 位 PIN 码",
                                ));
                            let resp = ui.add(edit);
                            if resp.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                && !modal.pin_input.trim().is_empty()
                                && !modal.submitting
                            {
                                modal.submitting = true;
                                modal.error_message = None;
                                actions.push(UiAction::SubmitPinPair {
                                    host_id: modal.host_id.clone(),
                                    address: modal.address.clone(),
                                    pin: modal.pin_input.trim().to_string(),
                                });
                            }
                        }
                    }

                    if let Some(ref err) = modal.error_message {
                        ui.add_space(8.0);
                        error_box(
                            ui,
                            lang,
                            "pairing_modal_err",
                            tr(lang, "Pairing Failed", "配对失败"),
                            err,
                            96.0,
                            false,
                        );
                    }

                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        let can_submit = match modal.method {
                            PairingMethod::MasterPassword => {
                                !modal.password_input.is_empty() && !modal.submitting
                            }
                            PairingMethod::HostPin => {
                                !modal.pin_input.trim().is_empty() && !modal.submitting
                            }
                        };
                        ui.add_enabled_ui(can_submit, |ui| {
                            if icon_text_button(
                                ui,
                                "🔑",
                                if modal.submitting {
                                    tr(lang, "Pairing...", "正在配对...")
                                } else {
                                    tr(lang, "Pair & Connect", "配对并连接")
                                },
                                ButtonTone::Primary,
                            )
                            .clicked()
                            {
                                modal.submitting = true;
                                modal.error_message = None;
                                match modal.method {
                                    PairingMethod::MasterPassword => {
                                        actions.push(UiAction::SubmitMasterPair {
                                            host_id: modal.host_id.clone(),
                                            address: modal.address.clone(),
                                            password: modal.password_input.clone(),
                                            ttl_choice: modal.ttl_choice,
                                        });
                                    }
                                    PairingMethod::HostPin => {
                                        actions.push(UiAction::SubmitPinPair {
                                            host_id: modal.host_id.clone(),
                                            address: modal.address.clone(),
                                            pin: modal.pin_input.trim().to_string(),
                                        });
                                    }
                                }
                            }
                        });
                        if icon_text_button(
                            ui,
                            "✕",
                            tr(lang, "Cancel", "取消"),
                            ButtonTone::Secondary,
                        )
                        .clicked()
                        {
                            close = true;
                        }
                    });
                });
        });
    if let Some(ir) = resp {
        ctx.move_to_top(ir.response.layer_id);
    }

    state.pairing_modal = (!close).then_some(modal);
}

fn render_add_host_modal(
    ctx: &egui::Context,
    state: &mut AppUiState,
    data: &ClientConfigData,
    actions: &mut Vec<UiAction>,
) {
    let Some(mut draft) = state.add_host_modal.clone() else {
        return;
    };
    let lang = state.active_lang;
    let mut close = false;
    let (width, max_h, offset) = modal_bounds(ctx, state, 420.0);

    let resp = egui::Window::new(tr(lang, "Add Host", "添加主机"))
        .id(egui::Id::new("ptfenhanced_add_host_modal"))
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, offset)
        .default_width(width)
        .min_width(width)
        .max_width(width)
        .frame(modal_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.set_max_width(width);
            ScrollArea::vertical()
                .max_height(max_h)
                .auto_shrink([false, true])
                .drag_to_scroll(true)
                .show(ui, |ui| {
                    ui.label(RichText::new(tr(lang, "Host Name", "主机名称")).strong());
                    ui.add(
                        egui::TextEdit::singleline(&mut draft.name)
                            .desired_width(f32::INFINITY)
                            .hint_text(tr(
                                lang,
                                "Workstation-RTX4090 / Office PC",
                                "工作站-RTX4090 / 办公主机",
                            )),
                    );
                    ui.add_space(8.0);

                    ui.label(
                        RichText::new(tr(lang, "Primary Address Type", "首选地址类型")).strong(),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if icon_text_button(
                            ui,
                            "⚡",
                            tr(lang, "Direct", "直连"),
                            if !draft.first_is_easytier {
                                ButtonTone::ActiveSegment
                            } else {
                                ButtonTone::Secondary
                            },
                        )
                        .clicked()
                        {
                            draft.first_is_easytier = false;
                        }
                        if icon_text_button(
                            ui,
                            "◈",
                            tr(lang, "EasyTier (no-tun)", "EasyTier（免 TUN）"),
                            if draft.first_is_easytier {
                                ButtonTone::ActiveSegment
                            } else {
                                ButtonTone::Secondary
                            },
                        )
                        .clicked()
                        {
                            draft.first_is_easytier = true;
                        }
                    });

                    if draft.first_is_easytier {
                        ui.add_space(6.0);
                        let selected_name = data
                            .easytier_profiles
                            .iter()
                            .find(|p| p.id == draft.first_et_net_id)
                            .map(|p| p.name.as_str())
                            .unwrap_or(tr(lang, "Select EasyTier Profile", "选择 EasyTier 网络"));
                        egui::ComboBox::from_id_salt("new_host_et_net")
                            .width(ui.available_width())
                            .selected_text(selected_name)
                            .show_ui(ui, |ui| {
                                for p in &data.easytier_profiles {
                                    ui.selectable_value(
                                        &mut draft.first_et_net_id,
                                        p.id.clone(),
                                        &p.name,
                                    );
                                }
                            });
                    }

                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(if draft.first_is_easytier {
                            tr(lang, "EasyTier IP & Port", "EasyTier 虚拟 IP 与端口")
                        } else {
                            tr(lang, "Host / IP & Port", "主机 / IP 与端口")
                        })
                        .strong(),
                    );
                    let host_w = (ui.available_width() - 96.0).max(120.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.first_host_or_ip)
                                .desired_width(host_w)
                                .hint_text(if draft.first_is_easytier {
                                    "10.126.126.2"
                                } else {
                                    "192.168.1.50"
                                }),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.first_port_text)
                                .desired_width(72.0)
                                .hint_text("9777"),
                        );
                    });

                    ui.add_space(8.0);
                    ui.label(RichText::new(tr(lang, "Address Note", "地址备注")).strong());
                    ui.add(
                        egui::TextEdit::singleline(&mut draft.first_label)
                            .desired_width(f32::INFINITY)
                            .hint_text(tr(lang, "Home LAN", "家庭局域网")),
                    );

                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        let valid = !draft.name.trim().is_empty()
                            && !draft.first_host_or_ip.trim().is_empty()
                            && (!draft.first_is_easytier || !draft.first_et_net_id.is_empty());
                        ui.add_enabled_ui(valid, |ui| {
                            if icon_text_button(
                                ui,
                                "+",
                                tr(lang, "Create Host", "创建主机"),
                                ButtonTone::Primary,
                            )
                            .clicked()
                            {
                                let port = draft
                                    .first_port_text
                                    .trim()
                                    .parse::<u16>()
                                    .unwrap_or(DEFAULT_PUNKTFUNK_PORT);
                                let label = (!draft.first_label.trim().is_empty())
                                    .then(|| draft.first_label.trim().to_string());
                                let addr = if draft.first_is_easytier {
                                    HostAddress::EasyTier {
                                        id: new_id("addr"),
                                        label,
                                        et_net_id: draft.first_et_net_id.clone(),
                                        et_ip: draft.first_host_or_ip.trim().to_string(),
                                        port,
                                    }
                                } else {
                                    HostAddress::Direct {
                                        id: new_id("addr"),
                                        label,
                                        host: draft.first_host_or_ip.trim().to_string(),
                                        port,
                                    }
                                };
                                actions.push(UiAction::AddHost(HostEntry {
                                    id: new_id("host"),
                                    name: draft.name.trim().to_string(),
                                    pinned_fingerprint: None,
                                    credential_expires_at: None,
                                    last_ttl_choice: CredentialTtlChoice::Days7,
                                    addresses: vec![addr],
                                    default_stream_prefs: StreamPrefs::default(),
                                }));
                                close = true;
                            }
                        });
                        if icon_text_button(
                            ui,
                            "✕",
                            tr(lang, "Cancel", "取消"),
                            ButtonTone::Secondary,
                        )
                        .clicked()
                        {
                            close = true;
                        }
                    });
                });
        });
    if let Some(ir) = resp {
        ctx.move_to_top(ir.response.layer_id);
    }

    state.add_host_modal = (!close).then_some(draft);
}
