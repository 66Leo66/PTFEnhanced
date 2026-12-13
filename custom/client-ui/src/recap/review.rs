use super::hint;
use crate::widgets::{icon_text_button, ButtonTone};
use crate::{theme, Lang};
use egui::{pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Ui};
use pf_custom_client_core::recap::{Event, Report, Sample};
use pf_l10n::client as m;

const PAGE: usize = 5;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Metric {
    #[default]
    Rate,
    Latency,
    Loss,
}

impl Metric {
    fn label(self, lang: Lang) -> &'static str {
        lang.message(match self {
            Self::Rate => m::enhanced_sidebar_rate,
            Self::Latency => m::enhanced_sidebar_rtt,
            Self::Loss => m::enhanced_recap_frame_loss,
        })
    }

    fn value(self, sample: &Sample) -> u32 {
        match self {
            Self::Rate => sample.kbps,
            Self::Latency => sample.rtt_us,
            Self::Loss => u32::from(sample.loss_bp),
        }
    }

    fn color(self) -> Color32 {
        match self {
            Self::Rate => theme::ON_PRIMARY_CONTAINER,
            Self::Latency => theme::SUCCESS_FG,
            Self::Loss => theme::WARNING_FG,
        }
    }

    fn format(self, value: u32) -> String {
        match self {
            Self::Rate => rate(value),
            Self::Latency if value == 0 => "—".into(),
            Self::Latency => format!("{:.1} ms", value as f64 / 1_000.0),
            Self::Loss => format!("{:.2}%", value as f64 / 100.0),
        }
    }
}

fn rate(kbps: u32) -> String {
    format!("{:.1} Mbps", kbps as f64 / 1_000.0)
}

fn elapsed(ms: u32) -> String {
    let seconds = ms / 1_000;
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3_600,
        seconds / 60 % 60,
        seconds % 60
    )
}

#[derive(Default, Clone, Copy)]
struct Bin {
    peak: u32,
    peak_ms: Option<u32>,
    event_ms: Option<u32>,
}

struct Chart {
    metric: Metric,
    last_ms: u32,
    count: usize,
    bins: Vec<Bin>,
    peak_rtt: u32,
    peak_loss: u32,
}

impl Chart {
    fn build(samples: &[Sample], metric: Metric, width: usize) -> Self {
        let last_ms = samples.last().unwrap().elapsed_ms;
        let mut bins = vec![Bin::default(); width];
        let mut peak_rtt = 0;
        let mut peak_loss = 0;
        for row in samples {
            let bin = &mut bins[column(row.elapsed_ms, last_ms, width)];
            let value = metric.value(row);
            if bin.peak_ms.is_none() || value > bin.peak {
                bin.peak = value;
                bin.peak_ms = Some(row.elapsed_ms);
            }
            if row.events().next().is_some() {
                bin.event_ms = Some(row.elapsed_ms);
            }
            peak_rtt = peak_rtt.max(row.rtt_us);
            peak_loss = peak_loss.max(u32::from(row.loss_bp));
        }
        Self {
            metric,
            last_ms,
            count: samples.len(),
            bins,
            peak_rtt,
            peak_loss,
        }
    }

    // A dense chart can put many readings in one column. Pick its visible peak.
    fn inspect(&self, fraction: f32, marker: bool) -> u32 {
        let fraction = fraction.clamp(0.0, 1.0);
        let index = (fraction * self.bins.len() as f32) as usize;
        let bin = self.bins[index.min(self.bins.len() - 1)];
        if marker {
            if let Some(ms) = bin.event_ms {
                return ms;
            }
        }
        bin.peak_ms
            .unwrap_or_else(|| (fraction * self.last_ms as f32).round() as u32)
    }

    fn paint(&self, ui: &Ui, rect: Rect, selected: u32) {
        let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
        painter.rect_filled(rect, 6, theme::SURFACE_LOW);
        let rect = rect.shrink(6.0);
        let high = self.bins.iter().map(|b| b.peak).max().unwrap_or_default();
        let start = rect.top() + 21.0;
        let end = rect.bottom() - 19.0;
        let label = |p: Pos2, align, text, color| {
            painter.text(p, align, text, FontId::monospace(11.0), color);
        };
        label(
            rect.left_top(),
            Align2::LEFT_TOP,
            self.metric.format(high),
            self.metric.color(),
        );
        label(
            rect.left_bottom(),
            Align2::LEFT_BOTTOM,
            elapsed(0),
            theme::TEXT_MUTED,
        );
        label(
            rect.right_bottom(),
            Align2::RIGHT_BOTTOM,
            elapsed(self.last_ms),
            theme::TEXT_MUTED,
        );
        for t in [0.0, 0.5, 1.0] {
            painter.hline(
                rect.x_range(),
                start + t * (end - start),
                Stroke::new(1.0, theme::OUTLINE),
            );
        }
        let width = rect.width() / self.bins.len() as f32;
        for (i, bin) in self.bins.iter().enumerate() {
            let x = rect.left() + (i as f32 + 0.5) * width;
            if bin.peak > 0 {
                let h = (end - start) * (bin.peak as f32 / high as f32);
                let size = vec2((width * 0.8).max(1.0), h.max(1.5));
                painter.rect_filled(
                    Rect::from_center_size(pos2(x, end - size.y * 0.5), size),
                    1.0,
                    self.metric.color(),
                );
            }
            if bin.event_ms.is_some() {
                painter.circle_filled(pos2(x, start - 4.0), 2.25, theme::AMBER);
            }
        }
        let x =
            rect.left() + (column(selected, self.last_ms, self.bins.len()) as f32 + 0.5) * width;
        painter.vline(x, start..=end, Stroke::new(1.5, theme::TEXT_PRIMARY));
        painter.circle_filled(pos2(x, end), 3.0, theme::TEXT_PRIMARY);
    }
}

#[derive(Default)]
pub(super) struct Review {
    chart: Option<Chart>,
    metric: Metric,
    cursor: Option<u32>,
    offset: usize,
}

impl Review {
    pub(super) fn render(&mut self, ui: &mut Ui, lang: Lang, report: &Report, live: bool) {
        let rows = report.samples();
        let Some(last) = rows.last() else {
            hint(ui, lang.message(m::enhanced_recap_waiting));
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.spacing_mut().button_padding.x = 6.0;
            for (metric, icon) in [
                (Metric::Rate, "▥"),
                (Metric::Latency, "↔"),
                (Metric::Loss, "↓"),
            ] {
                let tone = if self.metric == metric {
                    ButtonTone::ActiveSegment
                } else {
                    ButtonTone::Secondary
                };
                if icon_text_button(ui, icon, metric.label(lang), tone).clicked() {
                    self.metric = metric;
                }
            }
        });
        let width = ui.available_width();
        let bins = ((width / 3.0) as usize).clamp(1, rows.len().min(400));
        if self.chart.as_ref().is_none_or(|chart| {
            chart.count != rows.len()
                || chart.bins.len() != bins
                || chart.metric != self.metric
                || chart.last_ms != last.elapsed_ms
        }) {
            self.chart = Some(Chart::build(rows, self.metric, bins));
        }
        let chart = self.chart.as_ref().unwrap();
        let (rect, response) = ui.allocate_exact_size(
            vec2(width, if live { 110.0 } else { 158.0 }),
            if ui.ctx().input(|i| i.has_touch_screen()) {
                Sense::click()
            } else {
                Sense::click_and_drag()
            },
        );
        if let Some(pos) = response
            .interact_pointer_pos()
            .filter(|_| response.clicked() || response.dragged())
        {
            let fraction = ((pos.x - rect.left() - 6.0) / (width - 12.0).max(1.0)).clamp(0.0, 1.0);
            let time = chart.inspect(fraction, pos.y < rect.top() + 32.0);
            self.cursor = Some(nearest(rows, time).elapsed_ms);
        }
        let sample = self.cursor.map_or(last, |time| nearest(rows, time));
        chart.paint(ui, rect, sample.elapsed_ms);
        hint(ui, lang.message(m::enhanced_recap_jump));
        if report.grouped() {
            hint(ui, lang.message(m::enhanced_recap_grouped));
        }
        ui.horizontal_wrapped(|ui| {
            metric(
                ui,
                lang.message(m::enhanced_recap_avg_rate),
                &rate(report.mean_kbps()),
            );
            metric(
                ui,
                lang.message(m::enhanced_recap_max_rtt),
                &Metric::Latency.format(chart.peak_rtt),
            );
            metric(
                ui,
                lang.message(m::enhanced_recap_max_loss),
                &Metric::Loss.format(chart.peak_loss),
            );
        });
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.strong(elapsed(sample.elapsed_ms));
            if self.cursor.is_some()
                && icon_text_button(
                    ui,
                    "→",
                    lang.message(m::enhanced_recap_live),
                    ButtonTone::Secondary,
                )
                .clicked()
            {
                self.cursor = None;
                ui.ctx().request_repaint();
            }
            if self.cursor.is_some() {
                for event in sample.events() {
                    ui.colored_label(theme::WARNING_FG, event_text(lang, event));
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for metric_id in [Metric::Rate, Metric::Latency, Metric::Loss] {
                metric(
                    ui,
                    metric_id.label(lang),
                    &metric_id.format(metric_id.value(sample)),
                );
            }
            metric(ui, "FPS", &sample.fps.to_string());
            metric(
                ui,
                lang.message(m::enhanced_recap_decoder),
                &format!("{:.1} ms", sample.decode_tenths_ms as f32 / 10.0),
            );
            if sample.scale_pct != 0 {
                metric(
                    ui,
                    lang.message(m::enhanced_sidebar_scale),
                    &format!("{}%", sample.scale_pct),
                );
            }
            if sample.target_kbps != 0 {
                metric(
                    ui,
                    lang.message(m::enhanced_recap_target),
                    &rate(sample.target_kbps),
                );
            }
        });
        self.events(ui, lang, report, rect);
    }

    fn events(&mut self, ui: &mut Ui, lang: Lang, report: &Report, chart: Rect) {
        ui.separator();
        ui.strong(lang.message(m::enhanced_recap_events));
        let indices = report.event_rows();
        if indices.is_empty() {
            hint(ui, lang.message(m::enhanced_recap_calm));
            return;
        }
        self.offset = self.offset.min((indices.len() - 1) / PAGE * PAGE);
        for &index in indices.iter().rev().skip(self.offset).take(PAGE) {
            let row = &report.samples()[index];
            ui.horizontal_wrapped(|ui| {
                let tone = if self.cursor == Some(row.elapsed_ms) {
                    ButtonTone::ActiveSegment
                } else {
                    ButtonTone::Secondary
                };
                if icon_text_button(ui, "●", &elapsed(row.elapsed_ms), tone).clicked() {
                    self.cursor = Some(row.elapsed_ms);
                    ui.scroll_to_rect(chart, Some(egui::Align::Min));
                    ui.ctx().request_repaint();
                }
                for e in row.events() {
                    ui.colored_label(theme::WARNING_FG, event_text(lang, e));
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            if self.offset > 0
                && icon_text_button(
                    ui,
                    "↑",
                    lang.message(m::enhanced_recap_newer),
                    ButtonTone::Secondary,
                )
                .clicked()
            {
                self.offset -= PAGE;
            }
            if self.offset + PAGE < indices.len()
                && icon_text_button(
                    ui,
                    "↓",
                    lang.message(m::enhanced_recap_older),
                    ButtonTone::Secondary,
                )
                .clicked()
            {
                self.offset += PAGE;
            }
        });
    }
}

fn column(elapsed_ms: u32, last_ms: u32, width: usize) -> usize {
    (u64::from(elapsed_ms) * width as u64 / (u64::from(last_ms) + 1)) as usize
}

fn nearest(rows: &[Sample], time: u32) -> &Sample {
    let index = rows.partition_point(|row| row.elapsed_ms < time);
    let before = &rows[index.saturating_sub(1)];
    let after = rows.get(index).unwrap_or(before);
    if before.elapsed_ms.abs_diff(time) < after.elapsed_ms.abs_diff(time) {
        before
    } else {
        after
    }
}

fn metric(ui: &mut Ui, name: &str, reading: &str) {
    // Wrap the whole reading, including its units, to the next line.
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &format!("{name}\n"),
        0.0,
        egui::TextFormat::simple(FontId::proportional(11.5), theme::TEXT_MUTED),
    );
    job.append(
        reading,
        0.0,
        egui::TextFormat::simple(FontId::monospace(12.0), theme::TEXT_PRIMARY),
    );
    ui.add(egui::Label::new(job).extend());
}

fn event_text(lang: Lang, event: Event) -> &'static str {
    lang.message(match event {
        Event::Latency => m::enhanced_recap_latency,
        Event::Loss => m::enhanced_recap_loss,
        Event::Scale => m::enhanced_recap_scale,
        Event::LossCut => m::enhanced_recap_loss_cut,
        Event::RepairCut => m::enhanced_recap_repairs_cut,
        Event::DecodeCut => m::enhanced_recap_decoder_cut,
        Event::EncodeCut => m::enhanced_recap_encoder_cut,
        Event::DelayCut => m::enhanced_recap_delay_cut,
        Event::Interrupted => m::enhanced_recap_interrupted,
        Event::Stall => m::enhanced_recap_stall,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pf_custom_client_core::recap::{Reading, Recorder};

    #[test]
    fn a_compressed_column_opens_its_peak_or_the_highlighted_event() {
        let mut recorder = Recorder::start();
        recorder.observe(Reading {
            loss_pct: 6.0,
            ..Default::default()
        });
        let mut loss = recorder.report().samples()[0];
        loss.elapsed_ms = 700;
        let mut delay = Sample::default();
        delay.elapsed_ms = 980;
        delay.rtt_us = 79_250;
        let mut end = Sample::default();
        end.elapsed_ms = 5_000;
        end.kbps = 65_000;
        let rows = [loss, delay, end];
        let chart = Chart::build(&rows, Metric::Latency, 3);
        assert_eq!(chart.inspect(0.1, false), 980);
        assert_eq!(chart.inspect(0.1, true), 700);
        assert_eq!(chart.inspect(1.0, false), 5_000);
        assert_eq!(chart.peak_rtt, 79_250);
        assert_eq!(chart.peak_loss, 600);
        assert_eq!(nearest(&rows, 0), &loss);
        assert_eq!(nearest(&rows, chart.inspect(0.5, false)), &delay);
        assert_eq!(nearest(&rows, u32::MAX), &end);
        assert_eq!(elapsed(90_601_000), "25:10:01");
    }

    #[test]
    fn readings_keep_units_and_fit_the_phone_sidebar() {
        let ctx = egui::Context::default();
        crate::apply_ptfenhanced_theme(&ctx);
        crate::apply_mobile_metrics(&ctx);
        let mut recorder = Recorder::start();
        recorder.observe(Reading {
            mbps: 183.75,
            target_kbps: 250_000,
            scale_pct: 93,
            rtt_ms: 129.1,
            decode_ms: 10.8,
            fps: 144,
            loss_pct: 3.25,
            ..Default::default()
        });
        let mut view = Review::default();
        for lang in [Lang::En, Lang::ZhCn] {
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(260.0, 950.0))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        view.render(ui, lang, recorder.report(), true);
                    });
                },
            );
            let mut units = 0;
            for shape in out.shapes {
                if let egui::Shape::Text(text) = shape.shape {
                    if text.galley.text().contains('\n') {
                        assert_eq!(text.galley.rows.len(), 2, "{}", text.galley.text());
                        let rect = text.visual_bounding_rect();
                        assert!(rect.right() <= 260.0, "{rect:?}");
                        units += 1;
                    }
                }
            }
            assert_eq!(units, 10);
        }
    }
}
