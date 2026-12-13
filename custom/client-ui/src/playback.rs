//! Local stream controls and a short history of decoded audio peaks.

use crate::widgets::{icon_text_button, ButtonTone};
use crate::{theme, Lang};
use egui::{pos2, vec2, Rect, RichText, Sense, Ui};
use pf_l10n::client as m;
use std::time::Duration;

const INTERVAL: f64 = 0.05;
const BARS: usize = 24;

pub(crate) struct Playback {
    enabled: bool,
    percent: u8,
    visible: bool,
    peak: f32,
    next: f64,
    history: [f32; BARS],
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            enabled: true,
            percent: 100,
            visible: false,
            peak: 0.0,
            next: 0.0,
            history: [0.0; BARS],
        }
    }
}

impl Playback {
    pub(crate) fn begin_frame(&mut self) {
        self.visible = false;
    }

    pub(crate) fn command(&self) -> u8 {
        pf_custom_playback::command(if self.enabled { self.percent } else { 0 }, self.visible)
    }

    pub(crate) fn receive(&mut self, peak: f32) {
        if self.visible {
            self.peak = self.peak.max(peak).min(1.0);
        }
    }

    pub(crate) fn finish_frame(&mut self) {
        if !self.visible {
            self.history.fill(0.0);
            self.peak = 0.0;
            self.next = 0.0;
        }
        #[cfg(not(target_os = "android"))]
        self.receive(pf_custom_playback::OUTPUT.sync(self.command()));
    }

    pub(crate) fn render(&mut self, ui: &mut Ui, lang: Lang) {
        ui.horizontal(|ui| {
            let label = lang.message(m::enhanced_playback);
            ui.label(RichText::new(label).size(13.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (icon, title, tone) = if self.enabled {
                    (
                        "●",
                        lang.message(pf_l10n::common::common_on),
                        ButtonTone::ActiveSegment,
                    )
                } else {
                    (
                        "○",
                        lang.message(pf_l10n::common::common_off),
                        ButtonTone::Secondary,
                    )
                };
                if icon_text_button(ui, icon, title, tone).clicked() {
                    self.enabled = !self.enabled;
                }
                let size = vec2(ui.available_width().max(0.0), 26.0);
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                self.meter(ui, rect);
            });
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().interact_size.y = ui.spacing().interact_size.y.min(30.0);
            ui.spacing_mut().slider_width = (ui.available_width() - 48.0).max(20.0);
            let slider = ui.add(
                egui::Slider::new(&mut self.percent, 0..=100)
                    .trailing_fill(true)
                    .show_value(false),
            );
            // A fast tap can start and end between two drag samples.
            slider
                .interact(Sense::click())
                .on_hover_text(lang.message(m::enhanced_playback_volume));
            ui.monospace(format!("{:>3}%", self.percent));
        });
    }

    fn advance(&mut self, now: f64) {
        if now < self.next {
            return;
        }
        let missed = ((now - self.next) / INTERVAL) as usize;
        let steps = if self.next == 0.0 || missed >= BARS {
            self.history.fill(0.0);
            self.next = now;
            1
        } else {
            missed + 1
        };
        // One peak covers the full interval between repaints, even on slow displays.
        self.history.rotate_left(steps);
        let level = (1.0 + self.peak.log10() * 20.0 / 48.0).clamp(0.0, 1.0);
        self.history[BARS - steps..].fill(level);
        self.peak = 0.0;
        self.next = (self.next + steps as f64 * INTERVAL).max(now);
    }

    fn meter(&mut self, ui: &Ui, rect: Rect) {
        if !ui.is_rect_visible(rect) || rect.width() < BARS as f32 {
            return;
        }
        self.visible = self.enabled && self.percent > 0;
        if self.visible {
            let now = ui.input(|i| i.time);
            self.advance(now);
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(self.next - now));
        }
        let width = rect.width() / BARS as f32;
        for (i, &sample) in self.history.iter().enumerate() {
            let height = if self.visible { sample } else { 0.0 };
            let color = if height > 0.95 {
                theme::WARNING_FG
            } else if height > 0.7 {
                theme::SUCCESS_FG
            } else if height > 0.0 {
                theme::ON_PRIMARY_CONTAINER
            } else {
                theme::OUTLINE_STRONG
            };
            let center = pos2(rect.left() + (i as f32 + 0.5) * width, rect.center().y);
            let bar = vec2(width * 0.65, (height * rect.height()).max(2.0));
            ui.painter()
                .rect_filled(Rect::from_center_size(center, bar), 1.5, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_repaints_keep_a_steady_tone_continuous() {
        let mut state = Playback {
            visible: true,
            ..Default::default()
        };
        state.advance(0.0);
        state.receive(0.5);
        state.advance(0.24);
        let peak = state.history[BARS - 1];
        assert!(peak > 0.8);
        assert_eq!(&state.history[BARS - 4..], &[peak; 4]);
        state.advance(0.26);
        assert_eq!(state.history[BARS - 1], 0.0);
        assert_eq!(state.history[BARS - 2], peak);
        state.advance(5.0);
        assert_eq!(state.history, [0.0; BARS]);
    }

    #[test]
    fn peaks_accumulate_between_ticks_and_age_out_on_silence() {
        let mut state = Playback {
            visible: true,
            ..Default::default()
        };
        state.receive(1.0);
        state.receive(0.05);
        state.advance(0.2);
        state.advance(0.22);
        assert_eq!(state.history[BARS - 1], 1.0);
        state.advance(0.26);
        assert_eq!(state.history[BARS - 2], 1.0);
        assert_eq!(state.history[BARS - 1], 0.0);
        state.advance(2.0);
        assert_eq!(state.history, [0.0; BARS]);
        state.receive(0.5);
        state.begin_frame();
        state.finish_frame();
        assert_eq!(state.peak, 0.0);
        assert_eq!(state.command(), 100);
    }
}
