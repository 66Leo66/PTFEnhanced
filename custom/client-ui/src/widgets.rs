//! Reusable PTFEnhanced egui widgets: icon+text buttons, status badges, segmented selectors, cards.
//!
//! Mandatory UX invariant: every interactive button pairs an icon glyph with a readable text label.

use crate::theme;
use egui::{Color32, CornerRadius, Frame, Margin, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, Ui};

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

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonTone {
    Secondary,
    Primary,
    Danger,
    ActiveSegment,
}

/// Crisp vector icon type for compact bottom navigation tabs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NavIcon {
    Hosts,
    EasyTier,
    Settings,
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

/// Equal-width bottom navigation item with centered vector icon + label for compact portrait screens.
pub fn bottom_nav_button(
    ui: &mut Ui,
    icon: NavIcon,
    label: &str,
    active: bool,
    width: f32,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 52.0), Sense::click());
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
    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(8),
        fill,
        Stroke::new(1.0, stroke),
        egui::StrokeKind::Inside,
    );
    let cx = rect.center().x;
    paint_nav_icon(painter, icon, Pos2::new(cx, rect.top() + 18.0), text_color);
    painter.text(
        Pos2::new(cx, rect.bottom() - 12.0),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(11.5),
        text_color,
    );
    resp
}

fn paint_nav_icon(painter: &egui::Painter, icon: NavIcon, center: Pos2, color: Color32) {
    let stroke = Stroke::new(1.6, color);
    match icon {
        NavIcon::Hosts => {
            // Monitor screen + stand base.
            let screen = Rect::from_center_size(
                Pos2::new(center.x, center.y - 1.5),
                egui::vec2(16.0, 11.0),
            );
            painter.rect_stroke(
                screen,
                CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Middle,
            );
            painter.line_segment(
                [
                    Pos2::new(center.x, screen.bottom()),
                    Pos2::new(center.x, center.y + 7.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(center.x - 4.5, center.y + 7.0),
                    Pos2::new(center.x + 4.5, center.y + 7.0),
                ],
                stroke,
            );
        }
        NavIcon::EasyTier => {
            // Crisp regular hexagon with center mesh node.
            let r = 7.5_f32;
            let mut pts = Vec::with_capacity(6);
            for i in 0..6 {
                let angle = std::f32::consts::FRAC_PI_6 + (i as f32) * std::f32::consts::FRAC_PI_3;
                pts.push(Pos2::new(
                    center.x + r * angle.cos(),
                    center.y + r * angle.sin(),
                ));
            }
            painter.add(egui::Shape::closed_line(pts, stroke));
            painter.circle_filled(center, 2.2, color);
        }
        NavIcon::Settings => {
            // Gear ring with 6 teeth.
            painter.circle_stroke(center, 4.2, stroke);
            for i in 0..6 {
                let angle = (i as f32) * std::f32::consts::FRAC_PI_3;
                let p0 = Pos2::new(
                    center.x + 4.8 * angle.cos(),
                    center.y + 4.8 * angle.sin(),
                );
                let p1 = Pos2::new(
                    center.x + 7.4 * angle.cos(),
                    center.y + 7.4 * angle.sin(),
                );
                painter.line_segment([p0, p1], Stroke::new(1.8, color));
            }
        }
    }
}

/// Paint a single-line rounded pill whose exact width is allocated upfront so `horizontal_wrapped`
/// wraps cleanly before the edge and single long labels truncate instead of overflowing cards.
fn paint_exact_pill(
    ui: &mut Ui,
    text: String,
    font: egui::FontId,
    bg: Color32,
    border: Color32,
    fg: Color32,
    pad_x: f32,
    pad_y: f32,
) {
    let max_pill_w = ui.max_rect().width().max(48.0);
    let max_text_w = (max_pill_w - pad_x * 2.0).max(24.0);
    let mut job = egui::text::LayoutJob::single_section(
        text,
        egui::TextFormat {
            font_id: font,
            color: fg,
            ..Default::default()
        },
    );
    job.wrap = egui::text::TextWrapping {
        max_width: max_text_w,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = ui.fonts(|f| f.layout_job(job));
    let pill_size = egui::vec2(
        (galley.size().x + pad_x * 2.0).min(max_pill_w),
        galley.size().y + pad_y * 2.0,
    );
    let (rect, _) = ui.allocate_exact_size(pill_size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect(
            rect,
            CornerRadius::same(4),
            bg,
            Stroke::new(1.0, border),
            egui::StrokeKind::Inside,
        );
        let text_pos = Pos2::new(
            rect.left() + pad_x,
            rect.center().y - galley.size().y * 0.5,
        );
        painter.galley(text_pos, galley, fg);
    }
}

/// Status badge pill with semantic tint (single-line, exact-width for clean wrapping).
pub fn status_badge(ui: &mut Ui, icon: &str, text: &str, bg: Color32, fg: Color32) {
    paint_exact_pill(
        ui,
        format!("{icon} {text}"),
        egui::FontId::proportional(11.5),
        bg,
        fg.linear_multiply(0.35),
        fg,
        8.0,
        3.5,
    );
}

/// Flat card container with 1px `#2A2F3A` border and 8px radius.
pub fn card_frame() -> Frame {
    Frame::new()
        .fill(theme::SURFACE_CARD)
        .stroke(Stroke::new(1.0, theme::OUTLINE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(14))
}

/// Monospace endpoint / telemetry pill (exact-width so `horizontal_wrapped` wraps cleanly).
pub fn mono_pill(ui: &mut Ui, icon: &str, text: &str) {
    paint_exact_pill(
        ui,
        format!("{icon} {text}"),
        egui::FontId::monospace(12.0),
        theme::SURFACE_LOW,
        theme::OUTLINE,
        theme::TEXT_MUTED,
        7.0,
        3.5,
    );
}

/// Bounded, vertically scrollable danger banner/box with an optional pinned Dismiss action.
/// Returns `true` when the Dismiss button is clicked.
pub fn error_box(
    ui: &mut Ui,
    lang: crate::i18n::Lang,
    id_salt: &str,
    title: &str,
    message: &str,
    max_body_height: f32,
    dismissible: bool,
) -> bool {
    let mut dismissed = false;
    Frame::new()
        .fill(theme::DANGER_BG)
        .stroke(Stroke::new(1.0, theme::DANGER))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            let w = ui.available_width();
            ui.set_width(w);
            ui.set_max_width(w);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("⚠  {title}"))
                        .size(12.5)
                        .strong()
                        .color(theme::DANGER_FG),
                );
                if dismissible {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let dismiss_label = crate::i18n::tr(lang, "Dismiss", "关闭");
                        if icon_text_button(ui, "✕", dismiss_label, ButtonTone::Secondary).clicked()
                        {
                            dismissed = true;
                        }
                    });
                }
            });
            ui.add_space(4.0);
            ScrollArea::vertical()
                .id_salt(id_salt)
                .max_height(max_body_height)
                .auto_shrink([false, true])
                .drag_to_scroll(true)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(message).size(12.0).color(theme::DANGER_FG),
                        )
                        .wrap(),
                    );
                });
        });
    dismissed
}

/// Labeled toggle row with icon, text label, and ON/OFF pill button.
pub fn icon_toggle_row(
    ui: &mut Ui,
    lang: crate::i18n::Lang,
    icon: &str,
    label: &str,
    value: &mut bool,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{icon}  {label}")).size(13.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (badge_icon, badge_text, tone) = if *value {
                ("●", crate::i18n::tr(lang, "On", "开"), ButtonTone::ActiveSegment)
            } else {
                ("○", crate::i18n::tr(lang, "Off", "关"), ButtonTone::Secondary)
            };
            if icon_text_button(ui, badge_icon, badge_text, tone).clicked() {
                *value = !*value;
                changed = true;
            }
        });
    });
    changed
}
