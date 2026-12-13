//! The session controls stay above four independently scrolling pages.

use crate::launcher::{render_live_video, render_mouse_mode_controls, render_touch_mode_controls};
use crate::widgets::{
    icon_text_button, icon_toggle_row, sidebar_action_button, status_badge, ButtonTone,
};
use crate::{theme, AppUiState, DockEdge, Lang, PlatformKind, UiAction};
use egui::{
    pos2, vec2, Align2, Color32, FontId, Frame, Margin, Pos2, Rect, RichText, ScrollArea, Sense,
    Stroke, Ui, WidgetInfo, WidgetType,
};
use pf_custom_client_core::StatsHudMode;
use pf_l10n::{client as m, common};

#[cfg(test)]
mod tests;

const WIDTH: f32 = 304.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SidebarTab {
    #[default]
    Quick,
    Input,
    Video,
    Stats,
}

impl SidebarTab {
    const ALL: [Self; 4] = [Self::Quick, Self::Input, Self::Video, Self::Stats];

    fn label(self, lang: Lang) -> &'static str {
        lang.message(match self {
            Self::Quick => m::enhanced_sidebar_quick,
            Self::Input => m::ring_group_input,
            Self::Video => m::enhanced_sidebar_video,
            Self::Stats => m::ring_stats_short,
        })
    }

    fn icon(self, ui: &Ui, center: Pos2, color: Color32) {
        let painter = ui.painter();
        let stroke = Stroke::new(1.5, color);
        let line = |a, b| painter.line_segment([center + a, center + b], stroke);
        match self {
            Self::Quick => {
                for x in [-4.0, 4.0] {
                    for y in [-4.0, 4.0] {
                        let rect = Rect::from_center_size(center + vec2(x, y), vec2(6.0, 6.0));
                        painter.rect_filled(rect, 1.5, color);
                    }
                }
            }
            Self::Input => {
                let rect = Rect::from_center_size(center, vec2(19.0, 13.0));
                painter.rect_stroke(rect, 2, stroke, egui::StrokeKind::Inside);
                for x in [-6.0, -2.0, 2.0, 6.0] {
                    painter.circle_filled(center + vec2(x, -2.0), 1.0, color);
                }
                line(vec2(-4.0, 2.5), vec2(4.0, 2.5));
            }
            Self::Video => {
                let rect = Rect::from_center_size(center - vec2(0.0, 1.5), vec2(18.0, 12.0));
                painter.rect_stroke(rect, 2, stroke, egui::StrokeKind::Inside);
                line(vec2(0.0, 4.0), vec2(0.0, 7.0));
                line(vec2(-5.0, 7.0), vec2(5.0, 7.0));
            }
            Self::Stats => {
                for (x, h) in [(-6.0, 6.0), (0.0, 14.0), (6.0, 10.0)] {
                    let rect = Rect::from_min_size(center + vec2(x - 2.0, 7.0 - h), vec2(4.0, h));
                    painter.rect_filled(rect, 1, color);
                }
            }
        }
    }
}

fn tabs(ui: &mut Ui, lang: Lang, selected: &mut SidebarTab, compact: bool) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let width = (ui.available_width() - 12.0) / 4.0;
        for tab in SidebarTab::ALL {
            let label = tab.label(lang);
            let height = if compact { 34.0 } else { 48.0 };
            let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
            if response.clicked() {
                *selected = tab;
            }
            let active = *selected == tab;
            response.widget_info(|| {
                WidgetInfo::selected(WidgetType::SelectableLabel, true, active, label)
            });
            let (fill, text) = if active {
                (theme::PRIMARY_CONTAINER, theme::ON_PRIMARY_CONTAINER)
            } else if response.hovered() || response.has_focus() {
                (theme::SURFACE_HIGHEST, theme::TEXT_PRIMARY)
            } else {
                (theme::SURFACE_LOW, theme::TEXT_MUTED)
            };
            ui.painter().rect_filled(rect, 6, fill);
            let cx = rect.center().x;
            if !compact {
                tab.icon(ui, pos2(cx, rect.top() + 14.0), text);
            }
            let y = if compact {
                rect.center().y
            } else {
                rect.bottom() - 14.0
            };
            ui.painter().text(
                pos2(cx, y),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(12.5),
                text,
            );
            if active {
                ui.painter().hline(
                    rect.x_range().shrink(6.0),
                    rect.bottom() - 1.0,
                    Stroke::new(2.0, theme::ELECTRIC_BLUE),
                );
            }
        }
    });
}

fn metrics(ui: &mut Ui, state: &AppUiState) {
    let lang = state.active_lang;
    let t = &state.overlay.telemetry;
    let rate = if t.bitrate_mbps >= 100.0 {
        format!("{:.0}M", t.bitrate_mbps)
    } else {
        format!("{:.1}M", t.bitrate_mbps)
    };
    let cols = if state.overlay.host_supports_stream_policy {
        4
    } else {
        3
    };
    let values = [
        (
            lang.message(m::enhanced_sidebar_rtt),
            format!("{} ms", t.rtt_ms),
        ),
        (lang.message(m::enhanced_sidebar_rate), rate),
        ("FPS", t.fps.to_string()),
        (
            lang.message(m::enhanced_sidebar_scale),
            format!("{}%", t.drs_scale_pct),
        ),
    ];
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let width = ui.available_width() / cols as f32;
        for (name, value) in &values[..cols] {
            let (rect, _) = ui.allocate_exact_size(vec2(width, 32.0), Sense::hover());
            let center = rect.center();
            let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
            painter.text(
                center - vec2(0.0, 8.0),
                Align2::CENTER_CENTER,
                name,
                FontId::proportional(10.5),
                theme::TEXT_MUTED,
            );
            painter.text(
                center + vec2(0.0, 7.0),
                Align2::CENTER_CENTER,
                value,
                FontId::monospace(12.0),
                theme::TEXT_PRIMARY,
            );
        }
    });
}

fn header(ui: &mut Ui, state: &mut AppUiState, actions: &mut Vec<UiAction>) {
    let lang = state.active_lang;
    let height = ui.available_height();
    ui.horizontal(|ui| {
        if icon_text_button(
            ui,
            "✕",
            lang.message(m::enhanced_sidebar_hide),
            ButtonTone::Secondary,
        )
        .clicked()
        {
            actions.push(UiAction::SidebarToggled(state.overlay.toggle_sidebar()));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icon_text_button(
                ui,
                "⏻",
                lang.message(common::common_disconnect),
                ButtonTone::Danger,
            )
            .clicked()
            {
                actions.push(UiAction::DisconnectStream);
            }
        });
    });
    if height >= 315.0 {
        metrics(ui, state);
    }
    tabs(ui, lang, &mut state.overlay.sidebar_tab, height < 240.0);
}

fn quick(ui: &mut Ui, state: &mut AppUiState, actions: &mut Vec<UiAction>) {
    let lang = state.active_lang;
    let overlay = &mut state.overlay;
    let prefs = &mut overlay.live_prefs;
    if icon_toggle_row(
        ui,
        lang,
        "👁",
        lang.message(m::enhanced_sidebar_only),
        &mut prefs.view_only,
    ) {
        actions.push(UiAction::SetViewOnly(prefs.view_only));
    }
    if prefs.view_only {
        ui.add(
            egui::Label::new(
                RichText::new(lang.message(m::enhanced_sidebar_only_hint))
                    .size(12.0)
                    .color(theme::WARNING_FG),
            )
            .wrap(),
        );
    }
    ui.add_enabled_ui(!prefs.view_only, |ui| {
        keyboards(ui, lang, state.platform, &mut overlay.keyboard, actions);
    });
    if !state.platform.is_mobile() {
        let label = if overlay.is_fullscreen {
            m::enhanced_sidebar_window
        } else {
            m::ring_fullscreen
        };
        if sidebar_action_button(ui, "⛶", lang.message(label), ButtonTone::Secondary).clicked() {
            actions.push(UiAction::ToggleFullscreen);
        }
        if sidebar_action_button(
            ui,
            "✋",
            lang.message(m::enhanced_sidebar_mouse),
            ButtonTone::Secondary,
        )
        .clicked()
        {
            actions.push(UiAction::ReleaseMouse);
        }
    }

    overlay.playback.render(ui, lang);
    ui.add_enabled_ui(!prefs.view_only, |ui| {
        if icon_toggle_row(
            ui,
            lang,
            "🎤",
            lang.message(m::ring_mic),
            &mut prefs.microphone_enabled,
        ) {
            overlay.mic_error = None;
            actions.push(UiAction::SetMicrophone(prefs.microphone_enabled));
        }
        if let Some(error) = overlay.mic_error {
            ui.colored_label(theme::WARNING_FG, error.message(lang));
        }
        if icon_toggle_row(
            ui,
            lang,
            "📋",
            lang.message(m::ring_clipboard),
            &mut prefs.clipboard_sync,
        ) {
            overlay.clipboard_error = false;
            actions.push(UiAction::SetClipboardSync(prefs.clipboard_sync));
        }
        if overlay.clipboard_error {
            ui.colored_label(
                theme::WARNING_FG,
                lang.message(m::enhanced_clipboard_failed),
            );
        }
    });
}

fn keyboards(
    ui: &mut Ui,
    lang: Lang,
    platform: PlatformKind,
    keyboard: &mut crate::keyboard::Keyboard,
    actions: &mut Vec<UiAction>,
) {
    if platform.is_mobile() {
        let btn = sidebar_action_button(
            ui,
            "⌨",
            lang.message(m::enhanced_sidebar_system_keys),
            ButtonTone::Secondary,
        );
        if btn.clicked() {
            actions.push(UiAction::ToggleSoftKeyboard);
        }
    }
    if sidebar_action_button(
        ui,
        "⌨",
        lang.message(m::enhanced_pc_keys),
        ButtonTone::Secondary,
    )
    .clicked()
    {
        keyboard.open();
        if platform.is_mobile() {
            actions.push(UiAction::HideSoftKeyboard);
        }
        ui.ctx().request_repaint();
    }
}

fn input(ui: &mut Ui, state: &mut AppUiState, actions: &mut Vec<UiAction>) {
    let lang = state.active_lang;
    let prefs = &mut state.overlay.live_prefs;
    ui.add_enabled_ui(!prefs.view_only, |ui| {
        keyboards(
            ui,
            lang,
            state.platform,
            &mut state.overlay.keyboard,
            actions,
        );
        ui.strong(lang.message(m::player_shortcuts));
        ui.horizontal_wrapped(|ui| {
            for (vks, icon, label) in [
                (&[0x1B][..], "⎋", "Esc"),
                (&[0x5B], "⊞", "Win"),
                (&[0x12, 0x09], "⇄", "Alt+Tab"),
                (&[0x11, 0x12, 0x2E], "🛡", "Ctrl+Alt+Del"),
            ] {
                if icon_text_button(ui, icon, label, ButtonTone::Secondary).clicked() {
                    actions.push(UiAction::SendChord(vks.to_vec()));
                }
            }
        });
    });
    ui.separator();
    if state.platform.is_mobile() && render_touch_mode_controls(ui, lang, prefs) {
        actions.push(UiAction::SetTouchMode(prefs.touch_mode));
    }
    if render_mouse_mode_controls(ui, lang, prefs) {
        actions.push(UiAction::SetMouseMode(prefs.mouse_mode));
    }
    if state.platform == PlatformKind::Android {
        ui.separator();
        if state.android_accessibility_active {
            status_badge(
                ui,
                "✓",
                lang.message(m::enhanced_sidebar_active),
                theme::SUCCESS_BG,
                theme::SUCCESS_FG,
            );
        } else {
            status_badge(
                ui,
                "⚠",
                lang.message(m::enhanced_sidebar_inactive),
                theme::WARNING_BG,
                theme::WARNING_FG,
            );
            if sidebar_action_button(
                ui,
                "⚙",
                lang.message(m::enhanced_sidebar_access),
                ButtonTone::Secondary,
            )
            .clicked()
            {
                actions.push(UiAction::OpenAndroidAccessibilitySettings);
            }
        }
    }
}

fn video(ui: &mut Ui, state: &mut AppUiState, actions: &mut Vec<UiAction>) {
    let lang = state.active_lang;
    if state.can_switch_display() {
        if sidebar_action_button(
            ui,
            "🖵",
            lang.message(m::enhanced_display_switch),
            ButtonTone::Secondary,
        )
        .clicked()
        {
            state.switch_display();
            actions.push(UiAction::DisconnectStream);
            return;
        }
        let hint = lang.message(m::enhanced_display_reconnect);
        ui.add(egui::Label::new(RichText::new(hint).size(12.0).color(theme::TEXT_MUTED)).wrap());
        ui.separator();
    }
    let prefs = &mut state.overlay.live_prefs;
    if render_live_video(ui, lang, prefs, state.overlay.host_supports_stream_policy) {
        actions.push(UiAction::UpdateLiveStreamPrefs(prefs.clone()));
    }
}

fn stats(ui: &mut Ui, state: &mut AppUiState, actions: &mut Vec<UiAction>) {
    let lang = state.active_lang;
    let telemetry = &state.overlay.telemetry;
    if !telemetry.host_name.is_empty() {
        ui.add(egui::Label::new(RichText::new(&telemetry.host_name).strong()).wrap());
    }
    if !telemetry.route_label.is_empty() {
        ui.add(
            egui::Label::new(
                RichText::new(&telemetry.route_label)
                    .size(12.5)
                    .color(theme::TEXT_MUTED),
            )
            .wrap(),
        );
    }
    ui.strong(lang.message(m::player_stats_verbosity));
    ui.horizontal_wrapped(|ui| {
        for (mode, icon, label) in [
            (
                StatsHudMode::Off,
                "⊘",
                m::player_stats_verbosity_off as fn() -> &'static str,
            ),
            (
                StatsHudMode::Compact,
                "▤",
                m::player_stats_verbosity_compact,
            ),
            (
                StatsHudMode::Detailed,
                "📊",
                m::player_stats_verbosity_detailed,
            ),
        ] {
            let tone = if state.overlay.live_prefs.stats_hud == mode {
                ButtonTone::ActiveSegment
            } else {
                ButtonTone::Secondary
            };
            if icon_text_button(ui, icon, lang.message(label), tone).clicked() {
                state.overlay.live_prefs.stats_hud = mode;
                actions.push(UiAction::SetStatsHud(mode));
            }
        }
    });
    ui.separator();
    state.recaps.sidebar(ui, lang, actions);
    ui.separator();
    crate::network::sidebar(ui, state);
}

// Mobile bridges release the pointer even on cancellation. Ignore that release for all controls.
pub(crate) fn cancel_touch(ui: &mut Ui) {
    if ui.input(|i| {
        i.events.iter().any(|e| {
            matches!(
                e,
                egui::Event::Touch {
                    phase: egui::TouchPhase::Cancel,
                    ..
                }
            )
        })
    }) {
        ui.disable();
        ui.ctx().request_repaint();
    }
}

pub(crate) fn render(ctx: &egui::Context, state: &mut AppUiState, actions: &mut Vec<UiAction>) {
    let screen = ctx.screen_rect();
    let insets = state.safe_insets;
    let left = state.overlay.dock_edge == DockEdge::Left;
    let side = if left {
        egui::panel::Side::Left
    } else {
        egui::panel::Side::Right
    };
    let inset = if left { insets.left } else { insets.right }.clamp(0.0, 110.0);
    let sidebar_w = (WIDTH + inset).min(screen.width() * 0.88);
    let margin = Margin {
        left: 12 + if left { inset.round() as i8 } else { 0 },
        right: 12 + if left { 0 } else { inset.round() as i8 },
        top: (10.0 + insets.top).round().clamp(0.0, 120.0) as i8,
        bottom: (10.0 + insets.bottom).round().clamp(0.0, 120.0) as i8,
    };
    let side_resp = egui::SidePanel::new(side, "ptfenhanced_stream_sidebar")
        .exact_width(sidebar_w)
        .resizable(false)
        .frame(Frame::new().fill(theme::SIDEBAR_BG).inner_margin(margin))
        .show(ctx, |ui| {
            cancel_touch(ui);
            ui.spacing_mut().item_spacing.y = 6.0;
            if state.platform.is_mobile() {
                ui.spacing_mut().interact_size.y = 36.0;
            }
            ui.spacing_mut().slider_width = ui
                .spacing()
                .slider_width
                .min((ui.available_width() - 90.0).max(48.0));
            let compact = ui.available_height() < 315.0;
            header(ui, state, actions);
            let tab = state.overlay.sidebar_tab;
            ScrollArea::vertical()
                .id_salt(tab)
                .drag_to_scroll(true)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if compact && tab == SidebarTab::Stats {
                        metrics(ui, state);
                    }
                    match tab {
                        SidebarTab::Quick => quick(ui, state, actions),
                        SidebarTab::Input => input(ui, state, actions),
                        SidebarTab::Video => video(ui, state, actions),
                        SidebarTab::Stats => stats(ui, state, actions),
                    }
                });
        });

    state.overlay.last_sidebar_rect = Some(side_resp.response.rect);
    backdrop(ctx, state, actions);
}

// Use the space left by this frame's panels. A floating area can still own its previous bounds.
pub(crate) fn backdrop(ctx: &egui::Context, state: &mut AppUiState, actions: &mut Vec<UiAction>) {
    egui::CentralPanel::default()
        .frame(Frame::NONE)
        .show(ctx, |ui| {
            cancel_touch(ui);
            let resp = ui.interact(ui.max_rect(), ui.id().with("dismiss"), Sense::click());
            if resp.clicked() && state.overlay.sidebar_open {
                actions.push(UiAction::SidebarToggled(state.overlay.toggle_sidebar()));
                ctx.request_repaint();
            }
        });
}
