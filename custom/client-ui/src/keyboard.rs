//! Modifiers stay local until a tap forms a complete chord.

mod layout;

use crate::widgets::{icon_text_button, ButtonTone};
use crate::{theme, AppUiState, Lang, UiAction};
use egui::{vec2, Align2, FontId, Frame, Pos2, Rect, Sense, Stroke, Ui, WidgetInfo, WidgetType};
use layout::{modifier, Key, ROWS, UNITS};
use pf_l10n::{client as m, common};

#[derive(Default)]
pub(crate) struct Keyboard {
    visible: bool,
    modifiers: Vec<u8>,
}

impl Keyboard {
    pub fn open(&mut self) {
        self.visible = true;
        self.modifiers.clear();
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn close(&mut self) {
        self.visible = false;
        self.modifiers.clear();
    }

    fn tap(&mut self, vk: u8, actions: &mut Vec<UiAction>) {
        if modifier(vk) {
            if let Some(i) = self.modifiers.iter().position(|&key| key == vk) {
                self.modifiers.remove(i);
            } else {
                self.modifiers.push(vk);
            }
        } else {
            self.modifiers.push(vk);
            self.send(actions);
        }
    }

    fn send(&mut self, actions: &mut Vec<UiAction>) {
        if !self.modifiers.is_empty() {
            actions.push(UiAction::SendChord(std::mem::take(&mut self.modifiers)));
        }
    }

    fn toolbar(&mut self, ui: &mut Ui, lang: Lang, actions: &mut Vec<UiAction>) -> bool {
        let mut hide = false;
        ui.horizontal(|ui| {
            let room = ui.available_width();
            ui.spacing_mut().button_padding = vec2(6.0, 5.0);
            ui.spacing_mut().interact_size.y = 32.0;
            ui.spacing_mut().item_spacing.x = 5.0;
            if icon_text_button(
                ui,
                "←",
                lang.message(common::common_back),
                ButtonTone::Secondary,
            )
            .clicked()
            {
                self.close();
                ui.ctx().request_repaint();
            }
            ui.add_enabled_ui(!self.modifiers.is_empty(), |ui| {
                if icon_text_button(
                    ui,
                    "↺",
                    lang.message(m::enhanced_pc_keys_clear),
                    ButtonTone::Secondary,
                )
                .clicked()
                {
                    self.modifiers.clear();
                }
                if icon_text_button(
                    ui,
                    "↗",
                    lang.message(common::common_send),
                    ButtonTone::Primary,
                )
                .clicked()
                {
                    self.send(actions);
                }
            });
            if room >= 550.0 && self.modifiers.is_empty() {
                ui.label(
                    egui::RichText::new(lang.message(m::enhanced_pc_keys_hint))
                        .size(12.5)
                        .color(theme::ON_PRIMARY_CONTAINER),
                );
            } else if room >= 340.0 && !self.modifiers.is_empty() {
                let chord = self
                    .modifiers
                    .iter()
                    .filter_map(|&vk| {
                        ROWS.iter()
                            .copied()
                            .flatten()
                            .find(|key| key.vk == vk)
                            .map(|key| key.label)
                    })
                    .collect::<Vec<_>>()
                    .join("+");
                ui.add_sized(
                    vec2((room - 275.0).min(210.0), 28.0),
                    egui::Label::new(
                        egui::RichText::new(chord)
                            .strong()
                            .color(theme::ON_PRIMARY_CONTAINER),
                    )
                    .truncate(),
                )
                .on_hover_text(lang.message(m::enhanced_pc_keys_selected));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                hide = icon_text_button(
                    ui,
                    "✕",
                    lang.message(m::enhanced_sidebar_hide),
                    ButtonTone::Secondary,
                )
                .clicked();
                if room >= 650.0 {
                    ui.label(
                        egui::RichText::new(lang.message(m::enhanced_pc_keys_layout))
                            .size(12.0)
                            .color(theme::TEXT_MUTED),
                    );
                }
            });
        });
        hide
    }

    fn key(&self, ui: &Ui, key: Key, rect: Rect, shift: bool) -> bool {
        let response = ui.interact(rect, ui.id().with(key.vk), Sense::click());
        let active = self.modifiers.contains(&key.vk);
        let label = if shift { key.shift } else { key.label };
        response.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, active, label));
        if ui.is_rect_visible(rect) {
            let fill = if active || response.is_pointer_button_down_on() {
                theme::PRIMARY
            } else if response.hovered() || response.has_focus() {
                theme::OUTLINE_STRONG
            } else if modifier(key.vk) || key.width > 1.0 {
                theme::SURFACE_HIGHEST
            } else {
                theme::SURFACE_HIGH
            };
            let edge = if active {
                theme::ON_PRIMARY_CONTAINER
            } else {
                theme::OUTLINE_STRONG
            };
            ui.painter().rect(
                rect,
                5,
                fill,
                Stroke::new(1.0, edge),
                egui::StrokeKind::Inside,
            );
            let mut font = FontId::proportional((rect.height() * 0.44).clamp(11.0, 16.0));
            let width = ui
                .painter()
                .layout_no_wrap(label.into(), font.clone(), theme::TEXT_PRIMARY)
                .size()
                .x;
            font.size *= ((rect.width() - 3.0) / width.max(1.0)).min(1.0);
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                label,
                font,
                theme::TEXT_PRIMARY,
            );
            if matches!(key.vk, b'F' | b'J') {
                ui.painter().hline(
                    rect.center().x - 3.0..=rect.center().x + 3.0,
                    rect.bottom() - 3.0,
                    Stroke::new(1.0, theme::TEXT_MUTED),
                );
            }
        }
        response.clicked()
    }

    fn keys(&mut self, ui: &mut Ui, pitch: egui::Vec2, actions: &mut Vec<UiAction>) {
        let shift = self.modifiers.iter().any(|vk| matches!(*vk, 0xA0 | 0xA1));
        let (rect, _) =
            ui.allocate_exact_size(vec2(UNITS * pitch.x, 6.2 * pitch.y), Sense::hover());
        let canceled = ui.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Touch {
                        phase: egui::TouchPhase::Cancel,
                        ..
                    }
                )
            })
        });
        for (row, keys) in ROWS.iter().enumerate() {
            let y = rect.top() + (row as f32 + if row == 0 { 0.0 } else { 0.2 }) * pitch.y;
            let mut x = rect.left();
            for &key in *keys {
                let area = Rect::from_min_size(Pos2::new(x, y), vec2(key.width * pitch.x, pitch.y));
                x = area.right();
                if key.vk != 0 && self.key(ui, key, area.shrink(1.5), shift) && !canceled {
                    self.tap(key.vk, actions);
                    ui.ctx().request_repaint();
                }
            }
        }
    }
}

pub(crate) fn render(
    ctx: &egui::Context,
    state: &mut AppUiState,
    top_bar_h: f32,
    actions: &mut Vec<UiAction>,
) {
    let screen = ctx.screen_rect();
    let insets = state.safe_insets;
    let width = (screen.width() - insets.left - insets.right - 12.0).max(1.0);
    let height = (screen.height() - top_bar_h - insets.top - insets.bottom).max(1.0);
    // Keep the narrowest key tappable in split-screen. A smaller window scrolls sideways.
    let key_w = (width / UNITS).clamp(32.0, 64.0);
    let key_h = ((height * 0.78 - 48.0) / 6.2).clamp(24.0, key_w.min(48.0));
    let left = (insets.left + 6.0 + (width - key_w * UNITS).max(0.0) / 2.0).round();
    let panel_h = key_h * 6.2 + 48.0 + insets.bottom;
    let lang = state.active_lang;
    let keyboard = &mut state.overlay.keyboard;
    let panel = egui::TopBottomPanel::bottom("pc_keyboard")
        .resizable(false)
        .exact_height(panel_h)
        .frame(Frame::new().fill(theme::SIDEBAR_BG))
        .show(ctx, |ui| {
            let origin = Pos2::new(left, ui.max_rect().top() + 5.0);
            let bounds = Rect::from_min_size(
                origin,
                vec2(width.min(key_w * UNITS), panel_h - insets.bottom - 5.0),
            );
            ui.scope_builder(egui::UiBuilder::new().max_rect(bounds), |ui| {
                ui.spacing_mut().item_spacing.y = 5.0;
                let hide = keyboard.toolbar(ui, lang, actions);
                egui::ScrollArea::horizontal()
                    .id_salt("key_rows")
                    .auto_shrink([false, false])
                    .show(ui, |ui| keyboard.keys(ui, vec2(key_w, key_h), actions));
                hide
            })
            .inner
        });
    state.overlay.last_sidebar_rect = Some(panel.response.rect);
    if panel.inner {
        actions.push(UiAction::SidebarToggled(state.overlay.toggle_sidebar()));
    }
    crate::sidebar::backdrop(ctx, state, actions);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_six_rows_cover_a_tenkeyless_board_without_duplicate_codes() {
        let mut codes = std::collections::HashSet::new();
        for row in ROWS {
            assert_eq!(row.iter().map(|k| k.width).sum::<f32>(), UNITS);
            for key in row.iter().filter(|k| k.vk != 0) {
                assert!(
                    codes.insert(key.vk),
                    "duplicate key {key:?}",
                    key = key.label
                );
            }
        }
        assert_eq!(codes.len(), 87);
        assert_eq!(codes.iter().filter(|k| modifier(**k)).count(), 8);
    }

    #[test]
    fn a_modifier_toggles_locally_until_use_or_dismissal() {
        let mut board = Keyboard::default();
        let mut actions = vec![];
        board.open();
        board.tap(0x5B, &mut actions);
        board.tap(0x5B, &mut actions);
        board.send(&mut actions);
        assert!(actions.is_empty());
        board.tap(0xA3, &mut actions);
        board.tap(0xA1, &mut actions);
        board.tap(0x23, &mut actions);
        board.tap(0x25, &mut actions);
        board.tap(0x5B, &mut actions);
        board.send(&mut actions);
        board.tap(0xA4, &mut actions);
        board.close();
        board.open();
        board.tap(0x09, &mut actions);
        let chords: Vec<_> = actions
            .into_iter()
            .map(|a| match a {
                UiAction::SendChord(keys) => keys,
                _ => panic!("expected a chord"),
            })
            .collect();
        assert_eq!(
            chords,
            [vec![0xA3, 0xA1, 0x23], vec![0x25], vec![0x5B], vec![0x09]]
        );
    }
}
