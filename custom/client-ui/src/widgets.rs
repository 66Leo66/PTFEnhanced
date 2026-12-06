//! Reusable PTFEnhanced egui widgets: icon+text buttons, status badges, segmented selectors, cards.
//!
//! Mandatory UX invariant: every interactive button pairs an icon glyph with a readable text label.

use crate::theme;
use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke, Ui};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonTone {
    Secondary,
    Primary,
    Danger,
    ActiveSegment,
}

/// Crisp button that ALWAYS renders both an icon glyph and an explicit text label.
pub fn icon_text_button(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    tone: ButtonTone,
) -> egui::Response {
    let (fill, stroke, text_color) = match tone {
        ButtonTone::Primary => (theme::PRIMARY, theme::ELECTRIC_BLUE, Color32::WHITE),
        ButtonTone::Danger => (theme::DANGER_BG, theme::DANGER, theme::DANGER_FG),
        ButtonTone::ActiveSegment => (
            theme::PRIMARY_CONTAINER,
            theme::ELECTRIC_BLUE,
            theme::ON_PRIMARY_CONTAINER,
        ),
        ButtonTone::Secondary => (theme::SURFACE_HIGH, theme::OUTLINE, theme::TEXT_PRIMARY),
    };
    let text = RichText::new(format!("{icon}  {label}"))
        .color(text_color)
        .strong();
    let btn = egui::Button::new(text)
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke))
        .corner_radius(CornerRadius::same(6));
    ui.add(btn)
}

/// Full-width icon+text action button for the in-stream slide-over sidebar.
pub fn sidebar_action_button(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    tone: ButtonTone,
) -> egui::Response {
    let (fill, stroke, text_color) = match tone {
        ButtonTone::Primary => (theme::PRIMARY, theme::ELECTRIC_BLUE, Color32::WHITE),
        ButtonTone::Danger => (theme::DANGER_BG, theme::DANGER, theme::DANGER_FG),
        ButtonTone::ActiveSegment => (
            theme::PRIMARY_CONTAINER,
            theme::ELECTRIC_BLUE,
            theme::ON_PRIMARY_CONTAINER,
        ),
        ButtonTone::Secondary => (theme::SURFACE_HIGH, theme::OUTLINE, theme::TEXT_PRIMARY),
    };
    let text = RichText::new(format!("{icon}  {label}"))
        .color(text_color)
        .size(13.0)
        .strong();
    let btn = egui::Button::new(text)
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke))
        .corner_radius(CornerRadius::same(6))
        .min_size(egui::vec2(ui.available_width(), 32.0));
    ui.add(btn)
}

/// Equal-width bottom navigation item with centered icon + label for compact portrait screens.
pub fn bottom_nav_button(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    active: bool,
    width: f32,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 52.0), egui::Sense::click());
    let (fill, stroke, text_color) = if active {
        (
            theme::PRIMARY_CONTAINER,
            theme::ELECTRIC_BLUE,
            theme::ON_PRIMARY_CONTAINER,
        )
    } else if resp.hovered() {
        (theme::SURFACE_HIGH, theme::OUTLINE, theme::TEXT_PRIMARY)
    } else {
        (theme::SURFACE_LOW, Color32::TRANSPARENT, theme::TEXT_MUTED)
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(8),
        fill,
        Stroke::new(1.0, stroke),
        egui::StrokeKind::Inside,
    );
    let cx = rect.center().x;
    ui.painter().text(
        egui::pos2(cx, rect.top() + 17.0),
        egui::Align2::CENTER_CENTER,
        icon,
        egui::FontId::proportional(16.0),
        text_color,
    );
    ui.painter().text(
        egui::pos2(cx, rect.bottom() - 13.0),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(11.5),
        text_color,
    );
    resp
}

/// Status badge pill with semantic tint (single-line, never squished vertically).
pub fn status_badge(ui: &mut Ui, icon: &str, text: &str, bg: Color32, fg: Color32) {
    Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0, fg.linear_multiply(0.35)))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(format!("{icon} {text}"))
                        .color(fg)
                        .size(11.5)
                        .strong(),
                )
                .wrap_mode(egui::TextWrapMode::Extend),
            );
        });
}

/// Flat card container with 1px `#2A2F3A` border and 8px radius.
pub fn card_frame() -> Frame {
    Frame::new()
        .fill(theme::SURFACE_CARD)
        .stroke(Stroke::new(1.0, theme::OUTLINE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(14))
}

/// Monospace endpoint / telemetry pill.
pub fn mono_pill(ui: &mut Ui, icon: &str, text: &str) {
    Frame::new()
        .fill(theme::SURFACE_LOW)
        .stroke(Stroke::new(1.0, theme::OUTLINE))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(format!("{icon} {text}"))
                        .monospace()
                        .size(12.0)
                        .color(theme::TEXT_MUTED),
                )
                .wrap_mode(egui::TextWrapMode::Extend),
            );
        });
}

/// Labeled toggle row with icon, text label, and ON/OFF pill button.
pub fn icon_toggle_row(ui: &mut Ui, icon: &str, label: &str, value: &mut bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{icon}  {label}")).size(13.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (badge_icon, badge_text, tone) = if *value {
                ("●", "On", ButtonTone::ActiveSegment)
            } else {
                ("○", "Off", ButtonTone::Secondary)
            };
            if icon_text_button(ui, badge_icon, badge_text, tone).clicked() {
                *value = !*value;
                changed = true;
            }
        });
    });
    changed
}
