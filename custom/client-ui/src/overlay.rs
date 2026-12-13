//! In-stream chrome: desktop windowed top bar, AssistiveTouch edge dock, slide-over sidebar,
//! connecting stage card, and Stats HUD.

use crate::i18n::{tr, Lang};
use crate::launcher::render_in_stream_prefs_controls;
use crate::state::{AppUiState, PlatformKind, SpecialKeyCombo, StreamConnectStage, UiAction};
use crate::theme;
use crate::widgets::{
    icon_text_button, icon_toggle_row, sidebar_action_button, status_badge, ButtonTone,
};
use egui::{
    Align2, Color32, CornerRadius, Frame, Margin, Order, Pos2, Rect, RichText, ScrollArea, Sense,
    Stroke, Vec2,
};
use pf_custom_client_core::{StatsHudMode, StreamPrefs};
use std::time::Instant;

pub const DESKTOP_TOP_BAR_HEIGHT: f32 = 34.0;
const SIDEBAR_WIDTH: f32 = 288.0;
const DOCK_AUTO_DIM_SECS: f32 = 3.0;
const DOCK_IDLE_ALPHA: f32 = 0.26;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DockEdge {
    Left,
    #[default]
    Right,
}

/// Live telemetry shown in the sidebar header badge and optional performance Stats HUD.
#[derive(Clone, Debug, Default)]
pub struct StreamHudTelemetry {
    pub host_name: String,
    pub route_label: String,
    pub rtt_ms: u32,
    pub bitrate_mbps: f32,
    pub fps: u32,
    pub drs_scale_pct: u8,
    pub loss_pct: f32,
    pub fec_pct: u8,
    pub decode_ms: f32,
    pub codec: String,
}

/// Mutable state for the in-stream AssistiveTouch dock, desktop top bar, and slide-over sidebar.
pub struct StreamOverlayState {
    pub sidebar_open: bool,
    pub dock_edge: DockEdge,
    /// Normalized vertical center (`0.08..=0.92`) along the anchored edge.
    pub dock_y_ratio: f32,
    pub last_dock_interaction: Instant,
    pub live_prefs: StreamPrefs,
    pub mic_error: Option<MicError>,
    pub clipboard_error: bool,
    pub telemetry: StreamHudTelemetry,
    /// Whether the connected host advertised `FEATURE_STREAM_POLICY`.
    pub host_supports_stream_policy: bool,
    /// Desktop fullscreen state mirrored from `pf-presenter`.
    pub is_fullscreen: bool,
    /// Non-empty during the black-screen bring-up phase before the first decoded frame.
    pub connecting_stage: Option<StreamConnectStage>,
    pub stage_started_at: Option<Instant>,
    /// Last rendered sidebar panel rect in logical dp (for mouse-vs-touch hit testing).
    pub last_sidebar_rect: Option<Rect>,
    /// Last rendered dock pill rect in logical dp.
    pub last_dock_rect: Option<Rect>,
}

impl Default for StreamOverlayState {
    fn default() -> Self {
        Self {
            sidebar_open: false,
            dock_edge: DockEdge::Right,
            dock_y_ratio: 0.25,
            last_dock_interaction: Instant::now(),
            live_prefs: StreamPrefs::default(),
            mic_error: None,
            clipboard_error: false,
            telemetry: StreamHudTelemetry {
                drs_scale_pct: 100,
                ..Default::default()
            },
            host_supports_stream_policy: true,
            is_fullscreen: false,
            connecting_stage: None,
            stage_started_at: None,
            last_sidebar_rect: None,
            last_dock_rect: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicError {
    Start,
    Permission,
    Host,
}

impl MicError {
    pub fn from_code(code: u8) -> Self {
        match code {
            2 => Self::Permission,
            3 => Self::Host,
            _ => Self::Start,
        }
    }

    fn message(self, lang: Lang) -> &'static str {
        use pf_l10n::client as m;
        lang.message(match self {
            Self::Start => m::enhanced_mic_start_failed,
            Self::Permission => m::enhanced_mic_permission,
            Self::Host => m::enhanced_mic_host,
        })
    }
}

impl StreamOverlayState {
    pub fn mic_failed(&mut self, error: MicError) {
        self.live_prefs.microphone_enabled = false;
        self.mic_error = Some(error);
    }

    pub fn begin_stream(&mut self, prefs: StreamPrefs) {
        self.live_prefs = prefs;
        self.telemetry = StreamHudTelemetry { drs_scale_pct: 100, ..Default::default() };
        self.mic_error = None;
        self.clipboard_error = false;
    }

    /// Drawing and hit testing share the same bounds, even before the first overlay frame.
    pub fn dock_rect(&self, screen: Vec2, insets: crate::state::SafeInsets) -> Rect {
        let size = Vec2::new(26.0, 48.0);
        let min_y = 32.0 + insets.top;
        let max_y = (screen.y - size.y - 32.0 - insets.bottom).max(min_y);
        let y = (screen.y * self.dock_y_ratio - size.y / 2.0).clamp(min_y, max_y);
        let x = match self.dock_edge {
            DockEdge::Left => 0.0,
            DockEdge::Right => (screen.x - size.x).max(0.0),
        };
        Rect::from_min_size(Pos2::new(x, y), size)
    }

    pub fn toggle_sidebar(&mut self) -> bool {
        self.sidebar_open = !self.sidebar_open;
        self.last_dock_interaction = Instant::now();
        self.sidebar_open
    }

    pub fn set_connecting_stage(&mut self, stage: Option<StreamConnectStage>) {
        if stage.is_some() && self.connecting_stage.is_none() {
            self.stage_started_at = Some(Instant::now());
        } else if stage.is_none() {
            self.stage_started_at = None;
        }
        self.connecting_stage = stage;
    }

    /// Top inset (dp) reserved above the video surface for the desktop windowed toolbar.
    pub fn desktop_top_bar_height(&self, platform: PlatformKind) -> f32 {
        if platform == PlatformKind::Desktop && !self.is_fullscreen {
            DESKTOP_TOP_BAR_HEIGHT
        } else {
            0.0
        }
    }
}

pub fn render_stream_overlay(
    ctx: &egui::Context,
    state: &mut AppUiState,
    actions: &mut Vec<UiAction>,
) {
    let top_bar_h = state.overlay.desktop_top_bar_height(state.platform);
    if top_bar_h > 0.0 {
        render_desktop_window_bar(ctx, state, actions);
    }

    render_stats_hud(ctx, state, top_bar_h);

    if state.overlay.connecting_stage.is_some() {
        render_connecting_stage_card(ctx, state, top_bar_h, actions);
    }

    if state.overlay.sidebar_open {
        state.overlay.last_dock_rect = None;
        render_slide_over_sidebar(ctx, state, top_bar_h, actions);
    } else {
        state.overlay.last_sidebar_rect = None;
        // Desktop windowed mode places the Menu button outside the stream in the top bar;
        // fullscreen desktop and mobile platforms use the edge-docked pill.
        if state.platform.is_mobile() || state.overlay.is_fullscreen {
            render_assistive_dock(ctx, state, actions);
        } else {
            state.overlay.last_dock_rect = None;
        }
    }
}

fn render_desktop_window_bar(
    ctx: &egui::Context,
    state: &mut AppUiState,
    actions: &mut Vec<UiAction>,
) {
    let lang = state.active_lang;
    let t = state.overlay.telemetry.clone();
    egui::TopBottomPanel::top("ptfenhanced_desktop_stream_bar")
        .exact_height(DESKTOP_TOP_BAR_HEIGHT)
        .frame(
            Frame::new()
                .fill(theme::SURFACE_LOW)
                .stroke(Stroke::new(1.0, theme::OUTLINE))
                .inner_margin(Margin::symmetric(10, 4)),
        )
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                let host = if t.host_name.is_empty() {
                    "PTFEnhanced"
                } else {
                    t.host_name.as_str()
                };
                ui.label(
                    RichText::new(format!("🖥  {host}"))
                        .size(13.0)
                        .strong()
                        .color(theme::TEXT_PRIMARY),
                );
                if !t.route_label.is_empty() {
                    let route_icon = if state.connection.path().is_some_and(|p| p.address.is_easytier()) {
                        "◈"
                    } else {
                        "⚡"
                    };
                    status_badge(
                        ui,
                        route_icon,
                        &t.route_label,
                        theme::PRIMARY_CONTAINER,
                        theme::ON_PRIMARY_CONTAINER,
                    );
                }
                if state.overlay.connecting_stage.is_none() && (t.fps > 0 || t.rtt_ms > 0) {
                    inline_metric_chip(ui, tr(lang, "RTT", "延迟"), &format!("{} ms", t.rtt_ms));
                    inline_metric_chip(ui, "FPS", &format!("{}", t.fps));
                    inline_metric_chip(
                        ui,
                        tr(lang, "Rate", "码率"),
                        &format!("{:.1} Mbps", t.bitrate_mbps),
                    );
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let menu_tone = if state.overlay.sidebar_open {
                        ButtonTone::ActiveSegment
                    } else {
                        ButtonTone::Secondary
                    };
                    if icon_text_button(ui, "☰", tr(lang, "Menu", "菜单"), menu_tone).clicked() {
                        let open = state.overlay.toggle_sidebar();
                        actions.push(UiAction::SidebarToggled(open));
                    }

                    if icon_text_button(
                        ui,
                        "⛶",
                        tr(lang, "Fullscreen", "全屏"),
                        ButtonTone::Secondary,
                    )
                    .clicked()
                    {
                        actions.push(UiAction::SetFullscreen(true));
                    }

                    let view_only = state.overlay.live_prefs.view_only;
                    let vo_tone = if view_only {
                        ButtonTone::ActiveSegment
                    } else {
                        ButtonTone::Secondary
                    };
                    let vo_label = if view_only {
                        tr(lang, "View-Only", "仅观看")
                    } else {
                        tr(lang, "Interactive", "可操控")
                    };
                    if icon_text_button(ui, "👁", vo_label, vo_tone).clicked() {
                        let next = !view_only;
                        state.overlay.live_prefs.view_only = next;
                        actions.push(UiAction::SetViewOnly(next));
                    }
                });
            });
        });
}

fn render_connecting_stage_card(
    ctx: &egui::Context,
    state: &mut AppUiState,
    top_bar_h: f32,
    actions: &mut Vec<UiAction>,
) {
    let Some(stage) = state.overlay.connecting_stage else {
        return;
    };
    let lang = state.active_lang;
    ctx.request_repaint_after(std::time::Duration::from_millis(120));

    let elapsed_secs = state
        .overlay
        .stage_started_at
        .map_or(0.0, |t| t.elapsed().as_secs_f32());
    let host_name = if state.overlay.telemetry.host_name.is_empty() {
        tr(lang, "Remote Host", "远程主机").to_string()
    } else {
        state.overlay.telemetry.host_name.clone()
    };
    let route = state.overlay.telemetry.route_label.clone();

    egui::Area::new("ptfenhanced_stream_stage_card".into())
        .order(Order::Foreground)
        .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, top_bar_h * 0.5))
        .show(ctx, |ui| {
            let max_w = (ctx.screen_rect().width() - 48.0).clamp(240.0, 380.0);
            Frame::new()
                .fill(Color32::from_rgba_unmultiplied(0x13, 0x16, 0x1C, 0xEC))
                .stroke(Stroke::new(1.0, theme::OUTLINE_STRONG))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(18))
                .show(ui, |ui| {
                    ui.set_width(max_w);
                    ui.set_max_width(max_w);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(&host_name)
                                    .size(16.0)
                                    .strong()
                                    .color(theme::TEXT_PRIMARY),
                            );
                            if !route.is_empty() {
                                ui.label(
                                    RichText::new(&route)
                                        .size(12.0)
                                        .color(theme::TEXT_MUTED),
                                );
                            }
                        });
                    });
                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        status_badge(
                            ui,
                            "●",
                            &format!("[{}/4]", stage.step_index()),
                            theme::PRIMARY_CONTAINER,
                            theme::ON_PRIMARY_CONTAINER,
                        );
                        ui.label(
                            RichText::new(stage.label(lang))
                                .size(13.5)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        );
                    });
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(match lang {
                            crate::i18n::Lang::En => format!("Elapsed: {:.1}s", elapsed_secs),
                            crate::i18n::Lang::ZhCn => format!("已耗时：{:.1} 秒", elapsed_secs),
                        })
                        .monospace()
                        .size(11.5)
                        .color(theme::TEXT_MUTED),
                    );
                    if elapsed_secs >= 8.0 {
                        if let Some(path) = state.connection.path() {
                            let hint = path.advice(lang, Some(stage), &state.overlay.telemetry);
                            ui.add(egui::Label::new(RichText::new(hint).size(12.5).color(theme::WARNING_FG)).wrap());
                        }
                    }
                    ui.add_space(12.0);
                    if icon_text_button(
                        ui,
                        "✕",
                        tr(lang, "Cancel", "取消连接"),
                        ButtonTone::Danger,
                    )
                    .clicked()
                    {
                        actions.push(UiAction::DisconnectStream);
                    }
                });
        });
}

fn render_stats_hud(ctx: &egui::Context, state: &AppUiState, top_bar_h: f32) {
    let lang = state.active_lang;
    let overlay = &state.overlay;
    let mode = overlay.live_prefs.stats_hud;
    let show_view_only_pill = overlay.live_prefs.view_only && top_bar_h == 0.0;
    if mode == StatsHudMode::Off && !show_view_only_pill {
        return;
    }
    let t = &overlay.telemetry;
    let insets = state.safe_insets;
    egui::Area::new("ptfenhanced_stats_hud".into())
        .order(Order::Foreground)
        .fixed_pos(Pos2::new(14.0 + insets.left, 14.0 + insets.top + top_bar_h))
        .interactable(false)
        .show(ctx, |ui| {
            Frame::new()
                .fill(Color32::from_rgba_premultiplied(0x0D, 0x10, 0x15, 0xD8))
                .stroke(Stroke::new(1.0, theme::OUTLINE_STRONG))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if show_view_only_pill {
                            status_badge(
                                ui,
                                "👁",
                                tr(lang, "View-Only Mode", "仅观看模式"),
                                theme::WARNING_BG,
                                theme::WARNING_FG,
                            );
                        }
                        if mode != StatsHudMode::Off && !t.route_label.is_empty() {
                            let route_icon = if t.route_label.contains("EasyTier") {
                                "◈"
                            } else {
                                "⚡"
                            };
                            status_badge(
                                ui,
                                route_icon,
                                &t.route_label,
                                theme::PRIMARY_CONTAINER,
                                theme::ON_PRIMARY_CONTAINER,
                            );
                        }
                    });
                    if mode != StatsHudMode::Off {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            hud_metric_cell(ui, tr(lang, "RTT", "延迟"), &format!("{} ms", t.rtt_ms));
                            hud_metric_cell(ui, "FPS", &format!("{}", t.fps));
                            hud_metric_cell(
                                ui,
                                tr(lang, "Bitrate", "码率"),
                                &format!("{:.1} Mbps", t.bitrate_mbps),
                            );
                            if overlay.host_supports_stream_policy {
                                hud_metric_cell(
                                    ui,
                                    tr(lang, "Scale", "缩放"),
                                    &format!("{}%", t.drs_scale_pct.max(50)),
                                );
                            }
                        });
                        if mode == StatsHudMode::Detailed {
                            let codec_label = if t.codec.is_empty() { "—" } else { &t.codec };
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 12.0;
                                hud_metric_cell(ui, tr(lang, "Codec", "编码"), codec_label);
                                hud_metric_cell(
                                    ui,
                                    tr(lang, "Decode", "解码"),
                                    &format!("{:.1} ms", t.decode_ms),
                                );
                                hud_metric_cell(
                                    ui,
                                    tr(lang, "Loss", "丢包"),
                                    &format!("{:.2}%", t.loss_pct),
                                );
                                hud_metric_cell(ui, "FEC", &format!("{}%", t.fec_pct));
                            });
                        }
                    }
                });
        });
}

fn render_assistive_dock(
    ctx: &egui::Context,
    state: &mut AppUiState,
    actions: &mut Vec<UiAction>,
) {
    let screen = ctx.screen_rect();
    let dock = state.overlay.dock_rect(screen.size(), state.safe_insets);
    let tab_size = dock.size();

    let idle_secs = state.overlay.last_dock_interaction.elapsed().as_secs_f32();
    let alpha = if idle_secs >= DOCK_AUTO_DIM_SECS {
        DOCK_IDLE_ALPHA
    } else {
        0.90
    };
    if idle_secs < DOCK_AUTO_DIM_SECS {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }

    egui::Area::new("ptfenhanced_assistive_dock".into())
        .order(Order::Foreground)
        .fixed_pos(dock.min)
        .default_size(tab_size)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(tab_size, Sense::click_and_drag());
            state.overlay.last_dock_rect = Some(rect);
            let effective_alpha = if resp.hovered() || resp.dragged() {
                state.overlay.last_dock_interaction = Instant::now();
                0.96
            } else {
                alpha
            };

            if resp.dragged() {
                if let Some(pos) = ctx.pointer_interact_pos() {
                    state.overlay.dock_y_ratio =
                        (pos.y / screen.height().max(1.0)).clamp(0.08, 0.92);
                    state.overlay.dock_edge = if pos.x < screen.center().x {
                        DockEdge::Left
                    } else {
                        DockEdge::Right
                    };
                    state.overlay.last_dock_interaction = Instant::now();
                }
            }

            if resp.clicked() {
                let open = state.overlay.toggle_sidebar();
                actions.push(UiAction::SidebarToggled(open));
                ctx.request_repaint();
            }

            let fill = Color32::from_rgba_unmultiplied(
                0x14,
                0x18,
                0x20,
                (effective_alpha * 235.0) as u8,
            );
            let stroke = Color32::from_rgba_unmultiplied(
                0x3B,
                0x82,
                0xF6,
                (effective_alpha * 220.0) as u8,
            );
            let fg = Color32::from_rgba_unmultiplied(
                0xF1,
                0xF5,
                0xF9,
                (effective_alpha * 255.0) as u8,
            );

            // Half-in / half-out edge pill: flat against the screen edge, rounded on the inner face.
            let (rounding, icon, icon_offset_x) = match state.overlay.dock_edge {
                DockEdge::Left => (
                    CornerRadius {
                        nw: 0,
                        sw: 0,
                        ne: 20,
                        se: 20,
                    },
                    "☰",
                    -1.5,
                ),
                DockEdge::Right => (
                    CornerRadius {
                        nw: 20,
                        sw: 20,
                        ne: 0,
                        se: 0,
                    },
                    "☰",
                    1.5,
                ),
            };

            ui.painter().rect(
                rect,
                rounding,
                fill,
                Stroke::new(1.25, stroke),
                egui::StrokeKind::Inside,
            );
            ui.painter().text(
                Pos2::new(rect.center().x + icon_offset_x, rect.center().y),
                egui::Align2::CENTER_CENTER,
                icon,
                egui::FontId::proportional(14.0),
                fg,
            );
        });
}

fn render_slide_over_sidebar(
    ctx: &egui::Context,
    state: &mut AppUiState,
    top_bar_h: f32,
    actions: &mut Vec<UiAction>,
) {
    let lang = state.active_lang;
    let insets = state.safe_insets;
    let (side, margin) = match state.overlay.dock_edge {
        DockEdge::Left => (
            egui::panel::Side::Left,
            Margin {
                left: (14.0 + insets.left).round().clamp(0.0, 120.0) as i8,
                right: 14,
                top: (14.0 + insets.top).round().clamp(0.0, 120.0) as i8,
                bottom: (14.0 + insets.bottom).round().clamp(0.0, 120.0) as i8,
            },
        ),
        DockEdge::Right => (
            egui::panel::Side::Right,
            Margin {
                left: 14,
                right: (14.0 + insets.right).round().clamp(0.0, 120.0) as i8,
                top: (14.0 + insets.top).round().clamp(0.0, 120.0) as i8,
                bottom: (14.0 + insets.bottom).round().clamp(0.0, 120.0) as i8,
            },
        ),
    };
    let screen = ctx.screen_rect();
    let sidebar_w = SIDEBAR_WIDTH.min((screen.width() * 0.85).max(240.0));

    let side_resp = egui::SidePanel::new(side, "ptfenhanced_stream_sidebar")
        .exact_width(sidebar_w)
        .resizable(false)
        .frame(
            Frame::new()
                .fill(theme::SIDEBAR_BG)
                .stroke(Stroke::new(1.0, theme::OUTLINE_STRONG))
                .inner_margin(margin),
        )
        .show(ctx, |ui| {
            let t = state.overlay.telemetry.clone();
            ui.horizontal(|ui| {
                let route_icon = if t.route_label.contains("EasyTier") {
                    "◈"
                } else {
                    "⚡"
                };
                let badge_max_w = (ui.available_width() - 152.0).max(60.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(badge_max_w, 26.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_max_width(badge_max_w);
                        status_badge(
                            ui,
                            route_icon,
                            if t.route_label.is_empty() {
                                tr(lang, "Direct", "直连")
                            } else {
                                &t.route_label
                            },
                            theme::SUCCESS_BG,
                            theme::SUCCESS_FG,
                        );
                    },
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_text_button(ui, "✕", tr(lang, "Hide", "收起"), ButtonTone::Secondary)
                        .clicked()
                    {
                        let open = state.overlay.toggle_sidebar();
                        actions.push(UiAction::SidebarToggled(open));
                        ctx.request_repaint();
                    }
                    if icon_text_button(
                        ui,
                        "⏻",
                        tr(lang, "Disconnect", "断开"),
                        ButtonTone::Danger,
                    )
                    .clicked()
                    {
                        actions.push(UiAction::DisconnectStream);
                    }
                });
            });
            ui.add_space(6.0);
            let cols: usize = if state.overlay.host_supports_stream_policy {
                4
            } else {
                3
            };
            let gap = 6.0;
            let avail_w = ui.available_width();
            let tile_w = ((avail_w - gap * (cols as f32 - 1.0)) / cols as f32).max(52.0);
            let rate_txt = if t.bitrate_mbps >= 100.0 {
                format!("{:.0}M", t.bitrate_mbps)
            } else {
                format!("{:.1}M", t.bitrate_mbps)
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                sidebar_metric_tile(
                    ui,
                    tile_w,
                    tr(lang, "RTT", "延迟"),
                    &format!("{}ms", t.rtt_ms),
                );
                sidebar_metric_tile(ui, tile_w, tr(lang, "Rate", "码率"), &rate_txt);
                sidebar_metric_tile(ui, tile_w, "FPS", &format!("{}", t.fps));
                if state.overlay.host_supports_stream_policy {
                    sidebar_metric_tile(
                        ui,
                        tile_w,
                        tr(lang, "Scale", "缩放"),
                        &format!("{}%", t.drs_scale_pct.max(50)),
                    );
                }
            });
            ui.add_space(4.0);
            ui.separator();

            ScrollArea::vertical().drag_to_scroll(true).show(ui, |ui| {
                // View-Only mode toggle (pure client-side, instant toggle mid-stream)
                if icon_toggle_row(
                    ui,
                    lang,
                    "👁",
                    tr(lang, "View-Only Mode", "仅观看模式"),
                    &mut state.overlay.live_prefs.view_only,
                ) {
                    actions.push(UiAction::SetViewOnly(state.overlay.live_prefs.view_only));
                }
                if state.overlay.live_prefs.view_only {
                    ui.label(
                        RichText::new(tr(
                            lang,
                            "Local mouse, keyboard, touch & clipboard input are muted.",
                            "已静默本地鼠标、键盘、触控与剪贴板输入。",
                        ))
                        .size(11.5)
                        .color(theme::WARNING_FG),
                    );
                }
                ui.add_space(6.0);
                ui.separator();

                if state.can_switch_display() {
                    let label = lang.message(pf_l10n::client::enhanced_display_switch);
                    if sidebar_action_button(ui, "🖵", label, ButtonTone::Secondary).clicked() {
                        state.switch_display();
                        actions.push(UiAction::DisconnectStream);
                    }
                    let hint = lang.message(pf_l10n::client::enhanced_display_reconnect);
                    ui.label(RichText::new(hint).size(11.5).color(theme::TEXT_MUTED));
                    ui.separator();
                }

                crate::network::sidebar(ui, state);

                // Network & Quality
                ui.label(
                    RichText::new(tr(lang, "📶  Network & Quality", "📶  网络与画质"))
                        .size(14.0)
                        .strong()
                        .color(theme::ON_PRIMARY_CONTAINER),
                );
                ui.add_space(4.0);
                let prev_mouse = state.overlay.live_prefs.mouse_mode;
                let prev_touch = state.overlay.live_prefs.touch_mode;
                let supports_policy = state.overlay.host_supports_stream_policy;
                if render_in_stream_prefs_controls(
                    ui,
                    lang,
                    &mut state.overlay.live_prefs,
                    supports_policy,
                    state.platform.is_mobile(),
                ) {
                    if supports_policy {
                        actions.push(UiAction::UpdateLiveStreamPrefs(
                            state.overlay.live_prefs.clone(),
                        ));
                    }
                    if state.overlay.live_prefs.mouse_mode != prev_mouse {
                        actions.push(UiAction::SetMouseMode(state.overlay.live_prefs.mouse_mode));
                    }
                    if state.overlay.live_prefs.touch_mode != prev_touch {
                        actions.push(UiAction::SetTouchMode(state.overlay.live_prefs.touch_mode));
                    }
                }

                ui.add_space(8.0);
                ui.separator();

                // Input (mobile soft keyboard, special keys, and Android Accessibility status)
                if state.platform.is_mobile() {
                    ui.label(
                        RichText::new(tr(
                            lang,
                            "⌨  Mobile & Keyboard Input",
                            "⌨  触控与键盘输入",
                        ))
                        .size(14.0)
                        .strong()
                        .color(theme::ON_PRIMARY_CONTAINER),
                    );
                    ui.add_space(4.0);
                    if sidebar_action_button(
                        ui,
                        "⌨",
                        tr(lang, "Soft Keyboard", "软键盘"),
                        ButtonTone::Secondary,
                    )
                    .clicked()
                    {
                        actions.push(UiAction::ToggleSoftKeyboard);
                    }
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for (combo, icon, label) in [
                            (SpecialKeyCombo::Esc, "⎋", "Esc"),
                            (SpecialKeyCombo::Win, "⊞", "Win"),
                            (SpecialKeyCombo::AltTab, "⇄", "Alt+Tab"),
                            (SpecialKeyCombo::CtrlAltDel, "🛡", "Ctrl+Alt+Del"),
                        ] {
                            if icon_text_button(ui, icon, label, ButtonTone::Secondary).clicked() {
                                actions.push(UiAction::SendSpecialKey(combo));
                            }
                        }
                    });
                    if state.platform == PlatformKind::Android {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            if state.android_accessibility_active {
                                status_badge(
                                    ui,
                                    "✓",
                                    tr(
                                        lang,
                                        "Hardware Keyboard Capture: Active",
                                        "外接键盘捕获：已启用",
                                    ),
                                    theme::SUCCESS_BG,
                                    theme::SUCCESS_FG,
                                );
                            } else {
                                status_badge(
                                    ui,
                                    "⚠",
                                    tr(
                                        lang,
                                        "Hardware Keyboard Capture: Off",
                                        "外接键盘捕获：未启用",
                                    ),
                                    theme::WARNING_BG,
                                    theme::WARNING_FG,
                                );
                                if icon_text_button(
                                    ui,
                                    "⚙",
                                    tr(lang, "Enable", "去开启"),
                                    ButtonTone::Primary,
                                )
                                .clicked()
                                {
                                    actions.push(UiAction::OpenAndroidAccessibilitySettings);
                                }
                            }
                        });
                    }
                    ui.add_space(8.0);
                    ui.separator();
                }

                // Office & Media
                ui.label(
                    RichText::new(tr(lang, "🎙  Office & Media", "🎙  办公与媒体"))
                        .size(14.0)
                        .strong()
                        .color(theme::ON_PRIMARY_CONTAINER),
                );
                ui.add_space(4.0);
                if icon_toggle_row(
                    ui,
                    lang,
                    "📋",
                    tr(lang, "Clipboard Sync", "剪贴板同步"),
                    &mut state.overlay.live_prefs.clipboard_sync,
                ) {
                    state.overlay.clipboard_error = false;
                    actions.push(UiAction::SetClipboardSync(
                        state.overlay.live_prefs.clipboard_sync,
                    ));
                }
                if state.overlay.clipboard_error {
                    ui.colored_label(
                        theme::WARNING_FG,
                        lang.message(pf_l10n::client::enhanced_clipboard_failed),
                    );
                }
                if icon_toggle_row(
                    ui,
                    lang,
                    "🎤",
                    tr(lang, "Microphone", "麦克风"),
                    &mut state.overlay.live_prefs.microphone_enabled,
                ) {
                    state.overlay.mic_error = None;
                    actions.push(UiAction::SetMicrophone(
                        state.overlay.live_prefs.microphone_enabled,
                    ));
                }
                if let Some(error) = state.overlay.mic_error {
                    ui.colored_label(theme::WARNING_FG, error.message(lang));
                }

                ui.add_space(8.0);
                ui.separator();

                // Diagnostics — Performance Stats HUD
                ui.label(
                    RichText::new(tr(lang, "📈  Performance Stats HUD", "📈  性能监控浮窗"))
                        .size(14.0)
                        .strong()
                        .color(theme::ON_PRIMARY_CONTAINER),
                );
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for (mode, icon, label) in [
                        (StatsHudMode::Off, "⊘", tr(lang, "Off", "关闭")),
                        (StatsHudMode::Compact, "▤", tr(lang, "Compact", "精简")),
                        (StatsHudMode::Detailed, "📊", tr(lang, "Detailed", "详细")),
                    ] {
                        let tone = if state.overlay.live_prefs.stats_hud == mode {
                            ButtonTone::ActiveSegment
                        } else {
                            ButtonTone::Secondary
                        };
                        if icon_text_button(ui, icon, label, tone).clicked() {
                            state.overlay.live_prefs.stats_hud = mode;
                            actions.push(UiAction::SetStatsHud(mode));
                        }
                    }
                });

                if state.platform == PlatformKind::Desktop {
                    ui.add_space(10.0);
                    ui.separator();

                    // Desktop-only window & mouse-capture controls (Disconnect lives at top-right).
                    ui.label(
                        RichText::new(tr(lang, "🖥  Window & Input", "🖥  窗口与控制"))
                            .size(14.0)
                            .strong()
                            .color(theme::ON_PRIMARY_CONTAINER),
                    );
                    ui.add_space(4.0);
                    let fs_label = if state.overlay.is_fullscreen {
                        tr(lang, "Exit Fullscreen (Windowed)", "退出全屏（窗口模式）")
                    } else {
                        tr(lang, "Enter Fullscreen", "进入全屏")
                    };
                    if sidebar_action_button(ui, "⛶", fs_label, ButtonTone::Secondary).clicked() {
                        actions.push(UiAction::ToggleFullscreen);
                    }
                    ui.add_space(6.0);
                    if sidebar_action_button(
                        ui,
                        "✋",
                        tr(lang, "Release Mouse", "释放鼠标捕获"),
                        ButtonTone::Secondary,
                    )
                    .clicked()
                    {
                        actions.push(UiAction::ReleaseMouse);
                    }
                }
            });
        });

    let sidebar_rect = side_resp.response.rect;
    state.overlay.last_sidebar_rect = Some(sidebar_rect);

    // Click/tap outside the sidebar panel closes it (does not overlap the sidebar or desktop top bar).
    let backdrop_rect = match state.overlay.dock_edge {
        DockEdge::Left => Rect::from_min_max(
            Pos2::new(sidebar_rect.right(), screen.top() + top_bar_h),
            screen.max,
        ),
        DockEdge::Right => Rect::from_min_max(
            Pos2::new(screen.left(), screen.top() + top_bar_h),
            Pos2::new(sidebar_rect.left(), screen.bottom()),
        ),
    };
    if backdrop_rect.width() > 4.0 && backdrop_rect.height() > 4.0 {
        egui::Area::new("ptfenhanced_sidebar_backdrop".into())
            .order(Order::Background)
            .fixed_pos(backdrop_rect.min)
            .movable(false)
            .show(ctx, |ui| {
                let (_, resp) = ui.allocate_exact_size(backdrop_rect.size(), Sense::click());
                if resp.clicked() {
                    state.overlay.sidebar_open = false;
                    state.overlay.last_dock_interaction = Instant::now();
                    actions.push(UiAction::SidebarToggled(false));
                    ctx.request_repaint();
                }
            });
    }
}

fn inline_metric_chip(ui: &mut egui::Ui, label: &str, value: &str) {
    Frame::new()
        .fill(theme::SURFACE_HIGH)
        .stroke(Stroke::new(1.0, theme::OUTLINE))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.label(RichText::new(label).size(10.5).color(theme::TEXT_MUTED));
                ui.label(
                    RichText::new(value)
                        .monospace()
                        .size(11.5)
                        .color(theme::TEXT_PRIMARY),
                );
            });
        });
}

fn hud_metric_cell(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.label(RichText::new(label).size(9.5).color(theme::TEXT_MUTED));
        ui.label(
            RichText::new(value)
                .monospace()
                .size(12.0)
                .strong()
                .color(theme::TEXT_PRIMARY),
        );
    });
}

/// Fixed-height, non-wrapping telemetry tile so live value width changes never shift sidebar layout.
fn sidebar_metric_tile(ui: &mut egui::Ui, width: f32, label: &str, value: &str) {
    let inner_w = (width - 10.0).max(36.0);
    Frame::new()
        .fill(theme::SURFACE_LOW)
        .stroke(Stroke::new(1.0, theme::OUTLINE))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(5, 5))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            ui.set_height(30.0);
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add(
                    egui::Label::new(RichText::new(label).size(10.0).color(theme::TEXT_MUTED))
                        .truncate(),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(value)
                            .monospace()
                            .size(12.0)
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    )
                    .truncate(),
                );
            });
        });
}
