use super::hint;
use crate::widgets::{icon_text_button, ButtonTone};
use crate::{theme, Lang};
use egui::{
    emath::GuiRounding, pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Ui,
};
use pf_custom_client_core::recap::{Event, Report, Sample};
use pf_l10n::client as m;

const PAGE: usize = 5;
const PLOT_TOP: f32 = 27.0;
const PLOT_BOTTOM: f32 = 25.0;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Metric {
    #[default]
    Rate,
    Latency,
    Loss,
    Repairs,
}

impl Metric {
    fn label(self, lang: Lang) -> &'static str {
        lang.message(match self {
            Self::Rate => m::enhanced_sidebar_rate,
            Self::Latency => m::enhanced_sidebar_rtt,
            Self::Loss => m::enhanced_recap_frame_loss,
            Self::Repairs => m::enhanced_recap_fec,
        })
    }

    fn value(self, sample: &Sample) -> u32 {
        match self {
            Self::Rate => sample.kbps,
            Self::Latency => sample.rtt_us,
            Self::Loss => u32::from(sample.loss_bp),
            Self::Repairs => sample.fec_repaired,
        }
    }

    fn color(self) -> Color32 {
        match self {
            Self::Rate => theme::ON_PRIMARY_CONTAINER,
            Self::Latency => theme::SUCCESS_FG,
            Self::Loss => theme::WARNING_FG,
            Self::Repairs => theme::ON_PRIMARY_CONTAINER,
        }
    }

    fn format(self, value: u32) -> String {
        match self {
            Self::Rate => rate(value),
            Self::Latency if value == 0 => "—".into(),
            Self::Latency => format!("{:.1} ms", value as f64 / 1_000.0),
            Self::Loss => format!("{:.2}%", value as f64 / 100.0),
            Self::Repairs => value.to_string(),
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
    start_ms: u32,
    end_ms: u32,
    peak: u32,
    peak_ms: Option<u32>,
    low: u32,
    low_ms: u32,
    event_ms: Option<u32>,
}

impl Bin {
    fn center(&self) -> f32 {
        (self.start_ms as f32 + self.end_ms as f32) / 2.0
    }
}

struct Chart {
    metric: Metric,
    last_ms: u32,
    count: usize,
    bins: Vec<Bin>,
    high: u32,
    peak_rtt: u32,
    peak_loss: u32,
}

impl Chart {
    fn build(samples: &[Sample], metric: Metric, width: usize) -> Self {
        let last_ms = samples.last().unwrap().elapsed_ms;
        // Use the actual window boundaries when every measurement fits. Equal
        // time buckets would hide a short window behind its longer neighbour.
        let mut bins = vec![Bin::default(); width];
        let mut start = 0;
        for (i, bin) in bins.iter_mut().enumerate() {
            if width == samples.len() {
                bin.end_ms = samples[i].elapsed_ms;
                if i > 0 && samples[i - 1].events().any(|e| e == Event::Interrupted) {
                    // The first post-retry window covers only the new connection.
                    start = start.max(bin.end_ms.saturating_sub(1_000));
                }
            } else {
                bin.end_ms = (u64::from(last_ms) * (i + 1) as u64 / width as u64) as u32;
            }
            bin.start_ms = start;
            start = bin.end_ms;
        }
        let mut high = 0;
        let mut peak_rtt = 0;
        let mut peak_loss = 0;
        let mut index = 0;
        for row in samples {
            while bins[index].end_ms < row.elapsed_ms {
                index += 1;
            }
            let bin = &mut bins[index];
            let value = metric.value(row);
            if bin.peak_ms.is_none() || value < bin.low {
                bin.low = value;
                bin.low_ms = row.elapsed_ms;
            }
            if bin.peak_ms.is_none() || value > bin.peak {
                high = high.max(value);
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
            high,
            peak_rtt,
            peak_loss,
        }
    }

    fn bin_at(&self, ms: u32) -> &Bin {
        let index = self.bins.partition_point(|bin| bin.end_ms < ms);
        &self.bins[index.min(self.bins.len() - 1)]
    }

    fn shows_range(&self) -> bool {
        self.metric == Metric::Rate && self.count > self.bins.len()
    }

    // A tap above the plot selects an event. Within a rate band, pick the nearer end.
    fn inspect(&self, fraction: f32, level: Option<f32>) -> u32 {
        let ms = (fraction.clamp(0.0, 1.0) * self.last_ms as f32).round() as u32;
        let bin = self.bin_at(ms);
        if ms < bin.start_ms {
            return ms;
        }
        if let Some(level) = level {
            if self.shows_range()
                && bin.low < bin.peak
                && level * (self.high as f32) < bin.low.midpoint(bin.peak) as f32
            {
                return bin.low_ms;
            }
        } else if let Some(ms) = bin.event_ms {
            return ms;
        }
        bin.peak_ms.unwrap_or(ms)
    }

    fn paint(&self, ui: &Ui, rect: Rect, selected: u32) {
        let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
        painter.rect_filled(rect, 6, theme::SURFACE_LOW);
        let start = rect.top() + PLOT_TOP;
        let end = rect.bottom() - PLOT_BOTTOM;
        let rect = rect.shrink(6.0);
        let label = |p: Pos2, align, text, color| {
            painter.text(p, align, text, FontId::monospace(11.0), color);
        };
        label(
            rect.left_top(),
            Align2::LEFT_TOP,
            self.metric.format(self.high),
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
        let pixels_per_ms = rect.width() / self.last_ms.max(1) as f32;
        let center = |bin: &Bin| rect.left() + bin.center() * pixels_per_ms;
        let edge = |ms: u32| {
            (rect.left() + ms as f32 * pixels_per_ms).round_to_pixels(painter.pixels_per_point())
        };
        for bin in &self.bins {
            let x = center(bin);
            if bin.peak > 0 {
                let scale = (end - start) / self.high as f32;
                let h = (bin.peak as f32 * scale).max(1.5);
                let left = edge(bin.start_ms);
                let right = edge(bin.end_ms).max(left + 1.0);
                let mut bar = Rect::from_min_max(pos2(left, end - h), pos2(right, end));
                if self.shows_range() {
                    painter.rect_filled(bar, 0, theme::PRIMARY_CONTAINER);
                    bar.max.y = (end - bin.low as f32 * scale).max(bar.top() + 2.0).min(end);
                } else if bar.width() > 5.0 {
                    bar = bar.shrink2(vec2(bar.width() * 0.1, 0.0));
                }
                painter.rect_filled(bar, 0, self.metric.color());
            }
            if bin.event_ms.is_some() {
                painter.circle_filled(pos2(x, start - 4.0), 2.25, theme::AMBER);
            }
        }
        let x = center(self.bin_at(selected));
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
                (Metric::Repairs, "+"),
            ] {
                let tone = if self.metric == metric {
                    ButtonTone::ActiveSegment
                } else {
                    ButtonTone::Secondary
                };
                if icon_text_button(ui, icon, metric.label(lang), tone).clicked() {
                    self.metric = metric;
                    ui.ctx().request_repaint();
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
            let level = (pos.y >= rect.top() + PLOT_TOP).then(|| {
                (rect.bottom() - PLOT_BOTTOM - pos.y) / (rect.height() - PLOT_TOP - PLOT_BOTTOM)
            });
            let time = chart.inspect(fraction, level);
            self.cursor = Some(nearest(rows, time).elapsed_ms);
        }
        hint(
            ui,
            lang.message(if chart.shows_range() {
                m::enhanced_recap_band
            } else {
                m::enhanced_recap_jump
            }),
        );
        if self.metric == Metric::Repairs {
            hint(ui, lang.message(m::enhanced_recap_fec_hint));
        }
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
        navigate(ui, lang, rows, &mut self.cursor);
        let sample = self.cursor.map_or(last, |time| nearest(rows, time));
        chart.paint(ui, rect, sample.elapsed_ms);
        ui.horizontal_wrapped(|ui| {
            ui.strong(elapsed(sample.elapsed_ms));
            if self.cursor.is_some() {
                for event in sample.events() {
                    ui.colored_label(theme::WARNING_FG, event_text(lang, event));
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for metric_id in [Metric::Rate, Metric::Latency, Metric::Loss, Metric::Repairs] {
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
                ui.ctx().request_repaint();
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
                ui.ctx().request_repaint();
            }
        });
    }
}

// A dense chart can put many windows in one column. Keep every row reachable.
fn navigate(ui: &mut Ui, lang: Lang, rows: &[Sample], cursor: &mut Option<u32>) {
    let Some(time) = *cursor else { return };
    let index = nearest_index(rows, time);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.spacing_mut().button_padding.x = 6.0;
        for (icon, label, target) in [
            (
                "←",
                lang.message(m::enhanced_recap_previous),
                index.checked_sub(1),
            ),
            ("→", lang.message(m::enhanced_recap_next), Some(index + 1)),
        ] {
            let row = target.and_then(|i| rows.get(i));
            ui.add_enabled_ui(row.is_some(), |ui| {
                if icon_text_button(ui, icon, label, ButtonTone::Secondary).clicked() {
                    *cursor = row.map(|r| r.elapsed_ms);
                    ui.ctx().request_repaint();
                }
            });
        }
        if icon_text_button(
            ui,
            "»",
            lang.message(m::enhanced_recap_live),
            ButtonTone::Secondary,
        )
        .clicked()
        {
            *cursor = None;
            ui.ctx().request_repaint();
        }
    });
}

fn nearest(rows: &[Sample], time: u32) -> &Sample {
    &rows[nearest_index(rows, time)]
}

fn nearest_index(rows: &[Sample], time: u32) -> usize {
    let after = rows
        .partition_point(|row| row.elapsed_ms < time)
        .min(rows.len() - 1);
    let before = after.saturating_sub(1);
    if rows[before].elapsed_ms.abs_diff(time) < rows[after].elapsed_ms.abs_diff(time) {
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
    fn a_short_chart_keeps_every_window_despite_cadence_variation() {
        let mut rows = [Sample::default(); 6];
        for (row, ms) in rows.iter_mut().zip([1055, 2098, 3106, 4110, 5178, 6191]) {
            row.elapsed_ms = ms;
            row.kbps = if ms == 3106 { 220 } else { 1150 };
        }
        let chart = Chart::build(&rows, Metric::Rate, rows.len());
        for (row, bin) in rows.iter().zip(&chart.bins) {
            assert_eq!(bin.peak_ms, Some(row.elapsed_ms));
            assert_eq!(bin.peak, row.kbps);
        }
        assert_eq!(chart.inspect(0.42, Some(0.9)), 3106);
    }

    #[test]
    fn stepping_through_a_dense_column_reaches_the_low_rate_and_both_edges() {
        use egui::{Event as Input, Modifiers, PointerButton, RawInput};
        let mut rows = [Sample::default(); 3];
        for (i, row) in rows.iter_mut().enumerate() {
            row.elapsed_ms = (i as u32 + 1) * 1000;
            row.kbps = [8_000, 200, 12_000][i];
        }
        let chart = Chart::build(&rows, Metric::Rate, 1);
        assert_eq!(chart.inspect(0.5, Some(0.1)), 2000);
        assert_eq!(chart.inspect(0.5, Some(0.8)), 3000);
        let ctx = egui::Context::default();
        crate::apply_mobile_metrics(&ctx);
        for lang in [Lang::En, Lang::ZhCn] {
            let mut cursor = Some(chart.inspect(0.5, Some(0.9)));
            let frame = |cursor: &mut Option<u32>, events| {
                ctx.run(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(260.0, 160.0))),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default()
                            .show(ctx, |ui| navigate(ui, lang, &rows, cursor));
                    },
                )
            };
            let previous = lang.message(m::enhanced_recap_previous);
            let next = lang.message(m::enhanced_recap_next);
            for (label, expected) in [
                (next, Some(3000)),
                (previous, Some(2000)),
                (previous, Some(1000)),
                (previous, Some(1000)),
                (next, Some(2000)),
                (lang.message(m::enhanced_recap_live), None),
            ] {
                let output = frame(&mut cursor, vec![]);
                let pos = output
                    .shapes
                    .into_iter()
                    .find_map(|shape| match shape.shape {
                        egui::Shape::Text(t) if t.galley.text().ends_with(label) => {
                            let rect = t.visual_bounding_rect();
                            assert!(shape.clip_rect.contains_rect(rect));
                            Some(rect.center())
                        }
                        _ => None,
                    })
                    .unwrap();
                let press = |pressed| Input::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                let _ = frame(&mut cursor, vec![Input::PointerMoved(pos), press(true)]);
                let _ = frame(&mut cursor, vec![press(false)]);
                assert_eq!(cursor, expected, "{label}");
            }
        }
    }

    #[test]
    fn the_first_window_after_a_retry_leaves_the_outage_blank() {
        let mut recorder = Recorder::start();
        recorder.observe(Reading::default());
        recorder.interrupted();
        let mut first = recorder.report().samples()[0];
        first.elapsed_ms = 1_000;
        let mut resumed = Sample::default();
        resumed.elapsed_ms = 10_000;
        let chart = Chart::build(&[first, resumed], Metric::Rate, 2);
        assert_eq!(chart.bins[0].center(), 500.0);
        assert_eq!(chart.bins[1].center(), 9_500.0);
        assert_eq!(chart.inspect(0.2, Some(0.9)), 2_000);
        assert_eq!(chart.inspect(0.96, Some(0.9)), 10_000);
    }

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
        let mut tail = end;
        tail.elapsed_ms = 4_950;
        tail.rtt_us = 1;
        end.rtt_us = 2;
        let rows = [loss, delay, tail, end];
        let chart = Chart::build(&rows, Metric::Latency, 3);
        assert_eq!(chart.inspect(0.1, Some(0.9)), 980);
        assert_eq!(chart.inspect(0.1, None), 700);
        assert_eq!(chart.inspect(1.0, Some(0.9)), 5_000);
        assert_eq!(chart.peak_rtt, 79_250);
        assert_eq!(chart.peak_loss, 600);
        assert_eq!(nearest(&rows, 0), &loss);
        assert_eq!(nearest(&rows, chart.inspect(0.5, Some(0.9))), &delay);
        assert_eq!(nearest(&rows, u32::MAX), &end);
        assert_eq!(elapsed(90_601_000), "25:10:01");
    }

    #[test]
    fn repairs_keep_the_shard_count_even_when_every_frame_arrives() {
        let mut sample = Sample::default();
        sample.elapsed_ms = 1_000;
        sample.fec_repaired = 145;
        let chart = Chart::build(&[sample], Metric::Repairs, 1);
        assert_eq!(chart.peak_loss, 0);
        assert_eq!(chart.metric.format(chart.bins[0].peak), "145");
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
            fec_repaired: 145,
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
            assert_eq!(units, 11);
        }
    }
}
