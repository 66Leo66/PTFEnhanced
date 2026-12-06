//! PTFEnhanced utilitarian dark-mode design tokens and egui style setup.

use egui::{Color32, CornerRadius, Stroke, Style, Visuals};

pub const SURFACE: Color32 = Color32::from_rgb(0x0F, 0x11, 0x15);
pub const SURFACE_LOW: Color32 = Color32::from_rgb(0x14, 0x17, 0x1D);
pub const SURFACE_CARD: Color32 = Color32::from_rgb(0x18, 0x1B, 0x22);
pub const SURFACE_HIGH: Color32 = Color32::from_rgb(0x1F, 0x24, 0x2E);
pub const SURFACE_HIGHEST: Color32 = Color32::from_rgb(0x26, 0x2C, 0x38);

pub const OUTLINE: Color32 = Color32::from_rgb(0x2A, 0x2F, 0x3A);
pub const OUTLINE_STRONG: Color32 = Color32::from_rgb(0x3E, 0x46, 0x56);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xF1, 0xF5, 0xF9);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x94, 0xA3, 0xB8);

pub const ELECTRIC_BLUE: Color32 = Color32::from_rgb(0x3B, 0x82, 0xF6);
pub const PRIMARY: Color32 = Color32::from_rgb(0x25, 0x63, 0xEB);
pub const PRIMARY_CONTAINER: Color32 = Color32::from_rgb(0x16, 0x25, 0x44);
pub const ON_PRIMARY_CONTAINER: Color32 = Color32::from_rgb(0x93, 0xC5, 0xFD);

pub const EMERALD: Color32 = Color32::from_rgb(0x10, 0xB9, 0x81);
pub const SUCCESS_BG: Color32 = Color32::from_rgb(0x0B, 0x29, 0x22);
pub const SUCCESS_FG: Color32 = Color32::from_rgb(0x34, 0xD3, 0x99);

pub const AMBER: Color32 = Color32::from_rgb(0xF5, 0x9E, 0x0B);
pub const WARNING_BG: Color32 = Color32::from_rgb(0x2B, 0x1E, 0x08);
pub const WARNING_FG: Color32 = Color32::from_rgb(0xFB, 0xBF, 0x24);

pub const DANGER: Color32 = Color32::from_rgb(0xEF, 0x44, 0x44);
pub const DANGER_BG: Color32 = Color32::from_rgb(0x2E, 0x12, 0x15);
pub const DANGER_FG: Color32 = Color32::from_rgb(0xFC, 0xA5, 0xA5);

/// Sidebar translucent dark panel fill (~94% opacity over video swapchain).
pub const SIDEBAR_BG: Color32 = Color32::from_rgba_premultiplied(0x12, 0x15, 0x1B, 0xEE);

/// Apply the flat, crisp PTFEnhanced dark theme to an `egui::Context`.
pub fn apply_ptfenhanced_theme(ctx: &egui::Context) {
    let mut style = Style::default();
    let mut v = Visuals::dark();
    v.panel_fill = SURFACE;
    v.window_fill = SURFACE_CARD;
    v.extreme_bg_color = SURFACE_LOW;
    v.faint_bg_color = SURFACE_LOW;
    v.code_bg_color = SURFACE_LOW;
    v.window_stroke = Stroke::new(1.0, OUTLINE_STRONG);
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(6);
    v.override_text_color = Some(TEXT_PRIMARY);
    v.selection.bg_fill = PRIMARY_CONTAINER;
    v.selection.stroke = Stroke::new(1.0, ELECTRIC_BLUE);

    v.widgets.noninteractive.bg_fill = SURFACE_CARD;
    v.widgets.noninteractive.weak_bg_fill = SURFACE_LOW;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, OUTLINE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    v.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    v.widgets.inactive.bg_fill = SURFACE_HIGH;
    v.widgets.inactive.weak_bg_fill = SURFACE_HIGH;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, OUTLINE);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    v.widgets.inactive.corner_radius = CornerRadius::same(6);

    v.widgets.hovered.bg_fill = SURFACE_HIGHEST;
    v.widgets.hovered.weak_bg_fill = SURFACE_HIGHEST;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, ELECTRIC_BLUE);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    v.widgets.hovered.corner_radius = CornerRadius::same(6);

    v.widgets.active.bg_fill = PRIMARY;
    v.widgets.active.weak_bg_fill = PRIMARY;
    v.widgets.active.bg_stroke = Stroke::new(1.0, ELECTRIC_BLUE);
    v.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    v.widgets.active.corner_radius = CornerRadius::same(6);

    style.visuals = v;
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(10.0, 6.0);
    style.spacing.window_margin = egui::Margin::same(16);
    ctx.set_style(style);
}

/// Tune spacing, hit targets, and floating scrollbars for touch screens (phones and tablets).
pub fn apply_mobile_metrics(ctx: &egui::Context) {
    ctx.style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 8.0);
        style.spacing.interact_size = egui::vec2(40.0, 24.0);
        style.spacing.slider_width = 160.0;
        style.spacing.scroll = egui::style::ScrollStyle::floating();
        style.interaction.selectable_labels = false;
    });
}
