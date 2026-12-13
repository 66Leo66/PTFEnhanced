//! Opt-in recording starts with a stream or the user's tap, never with a UI repaint.

mod review;
#[cfg(test)]
mod tests;

use crate::widgets::{icon_text_button, icon_toggle_row, ButtonTone};
use crate::{theme, AppUiState, Lang, UiAction};
use egui::{Context, RichText, Ui};
use pf_custom_client_core::{
    recap::{Archive, Export, Reading, Recorder, Report, StatsSnapshot},
    ClientStore,
};
use pf_l10n::{client as m, common};
use review::Review;
use std::sync::{
    mpsc::{self, Receiver, TryRecvError},
    Arc,
};
use std::time::Duration;

type Message = fn() -> &'static str;

#[derive(Default)]
pub(crate) struct Recaps {
    archive: Option<Archive>,
    enabled: bool,
    active: Option<Recorder>,
    pub(crate) show: bool,
    ids: Vec<u64>,
    selected: Option<u64>,
    saved: Option<Arc<Report>>,
    unsaved: Option<Arc<Report>>,
    confirm_delete: bool,
    review: Review,
    preparing: Option<Receiver<std::io::Result<Export>>>,
    export: Option<Export>,
    notice: Option<Message>,
    exported: bool,
}

impl AppUiState {
    pub fn load_recaps(&mut self, store: &ClientStore) {
        self.recaps.archive = Some(Archive::new(store.dir()));
        self.recaps.enabled = store.data().settings.record_sessions;
    }

    pub fn record_sessions(&mut self, store: &mut ClientStore, enabled: bool) {
        if self.recaps.enabled == enabled {
            return;
        }
        self.recaps.enabled = enabled;
        self.recaps.notice = None;
        if self.in_stream {
            if enabled {
                self.recaps.begin();
            } else {
                self.recaps.finish();
            }
        }
        store.data_mut().settings.record_sessions = enabled;
        if store.save().is_err() {
            self.recaps.notice = Some(m::enhanced_recap_setting_failed);
        }
    }

    /// The native picker owns a read lease on the temporary CSV until completion.
    pub fn finish_recap_export(&mut self, result: Option<bool>) {
        if self.recaps.export.take().is_none() {
            return;
        }
        self.recaps.exported = result == Some(true);
        if result == Some(false) {
            self.recaps.notice = Some(m::enhanced_recap_export_failed);
        }
    }

    /// Record the window the HUD just drained. The controller's target differs from video goodput.
    pub fn observe_hud(&mut self, snap: &StatsSnapshot, decoded_width: Option<u32>) {
        if !self.in_stream || snap.window_ms == 0 {
            return;
        }
        let scale = decoded_width
            .filter(|w| *w > 0 && snap.width > 0)
            .map_or(0, |w| {
                ((u64::from(w) * 100 + u64::from(snap.width) / 2) / u64::from(snap.width))
                    .clamp(50, 100) as u8
            });
        let total = snap.received.saturating_add(snap.lost);
        let fec_pct = if total > 0 {
            ((snap.fec as f32 * 100.0) / total as f32)
                .round()
                .clamp(0.0, 100.0) as u8
        } else {
            0
        };
        let reading = Reading {
            mbps: snap.mbps() as f32,
            rtt_ms: snap.rtt_us.unwrap_or(0) as f32 / 1_000.0,
            fps: snap
                .presented_fps()
                .or_else(|| snap.decoded_fps())
                .unwrap_or_else(|| snap.received_fps())
                .round() as u32,
            loss_pct: snap.lost_pct() as f32,
            decode_ms: snap.decode.p50_us as f32 / 1_000.0,
            scale_pct: scale,
            target_kbps: snap.target_kbps,
            cut: snap.rate_cut,
        };
        self.observe_window(reading, fec_pct, &snap.codec);
    }

    /// Android delivers the same fields through the numeric JNI sample.
    pub fn observe_window(&mut self, mut reading: Reading, fec_pct: u8, codec: &str) {
        if !self.in_stream {
            return;
        }
        let t = &mut self.overlay.telemetry;
        t.rtt_ms = reading.rtt_ms.round() as u32;
        t.bitrate_mbps = reading.mbps;
        t.fps = reading.fps;
        t.loss_pct = reading.loss_pct;
        t.fec_pct = fec_pct;
        t.decode_ms = reading.decode_ms;
        if !codec.is_empty() {
            codec.clone_into(&mut t.codec);
        }
        if reading.scale_pct > 0 {
            t.drs_scale_pct = reading.scale_pct;
        }
        if self.overlay.connecting_stage.is_some() {
            return;
        }
        if let Some(recorder) = &mut self.recaps.active {
            if !self.overlay.live_prefs.is_auto_bandwidth() {
                reading.cut = None;
            }
            recorder.observe(reading);
        }
    }
}

impl Drop for Recaps {
    fn drop(&mut self) {
        // Closing the window can tear down a runtime without a disconnect callback.
        self.finish();
    }
}

impl Recaps {
    pub(crate) fn begin(&mut self) {
        self.active = self.enabled.then(Recorder::start);
        self.review = Review::default();
        self.exported = false;
    }

    pub(crate) fn finish(&mut self) {
        let Some(report) = self.active.take().and_then(Recorder::finish) else {
            return;
        };
        if self
            .archive
            .as_ref()
            .is_none_or(|archive| archive.save(&report).is_err())
        {
            self.notice = Some(m::enhanced_recap_saved_failed);
            self.unsaved = Some(Arc::new(report));
        }
        self.review = Review::default();
    }

    pub(crate) fn close(&mut self) {
        self.confirm_delete = false;
        self.preparing = None;
        self.show = false;
        self.selected = None;
        self.saved = None;
        self.review = Review::default();
    }

    fn open(&mut self) {
        self.show = true;
        self.exported = false;
        self.ids.clear();
        if let Some(archive) = &self.archive {
            match archive.list() {
                Ok(ids) => self.ids = ids,
                Err(_) => self.notice = Some(m::enhanced_recap_list_failed),
            }
        }
        if let Some(report) = self.unsaved.as_ref() {
            if self.ids.contains(&report.started_ms()) {
                self.unsaved = None;
            } else {
                self.ids.insert(0, report.started_ms());
            }
        }
        if let Some(&id) = self.ids.first() {
            self.select(id);
        }
    }

    fn select(&mut self, id: u64) {
        self.confirm_delete = false;
        self.selected = Some(id);
        self.review = Review::default();
        self.exported = false;
        if let Some(report) = self.unsaved.as_ref().filter(|r| r.started_ms() == id) {
            self.notice = Some(m::enhanced_recap_saved_failed);
            self.saved = Some(report.clone());
            return;
        }
        self.notice = None;
        self.saved = self
            .archive
            .as_ref()
            .and_then(|a| a.load(id).ok())
            .map(Arc::new);
        if self.saved.is_none() {
            self.notice = Some(m::enhanced_recap_load_failed);
        }
    }

    fn delete(&mut self, id: u64) {
        self.confirm_delete = false;
        if self.unsaved.as_ref().is_some_and(|r| r.started_ms() == id) {
            self.unsaved = None;
        } else if let Some(archive) = &self.archive {
            if let Err(error) = archive.delete(id) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    self.notice = Some(m::enhanced_recap_delete_failed);
                    return;
                }
            }
        }
        self.notice = None;
        self.saved = None;
        self.selected = None;
        self.open();
    }

    fn prepare(&mut self) {
        let (Some(archive), Some(report)) = (self.archive.clone(), self.saved.clone()) else {
            return;
        };
        self.notice = None;
        self.exported = false;
        let (tx, rx) = mpsc::sync_channel(1);
        self.preparing = Some(rx);
        let _ = std::thread::Builder::new()
            .name("recap-csv".into())
            .spawn(move || {
                let _ = tx.send(archive.export(&report));
            });
    }

    pub(crate) fn poll_export(&mut self, ctx: &Context, actions: &mut Vec<UiAction>) {
        let Some(rx) = &self.preparing else { return };
        match rx.try_recv() {
            Ok(Ok(export)) => {
                actions.push(UiAction::ExportRecap(export.path().to_owned()));
                self.export = Some(export);
            }
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(60));
                return;
            }
            _ => self.notice = Some(m::enhanced_recap_export_failed),
        }
        self.preparing = None;
        ctx.request_repaint();
    }

    pub(crate) fn entry(&mut self, ui: &mut Ui, lang: Lang) {
        if icon_text_button(
            ui,
            "▤",
            lang.message(m::enhanced_recap_title),
            ButtonTone::Secondary,
        )
        .clicked()
        {
            self.open();
            ui.ctx().request_repaint();
        }
        self.status(ui, lang);
    }

    fn status(&self, ui: &mut Ui, lang: Lang) {
        if let Some(text) = self.notice {
            ui.colored_label(theme::WARNING_FG, lang.message(text));
        } else if self.exported {
            ui.colored_label(theme::SUCCESS_FG, lang.message(m::enhanced_recap_exported));
        }
    }

    fn toggle(&self, ui: &mut Ui, lang: Lang, actions: &mut Vec<UiAction>) {
        let mut enabled = self.enabled;
        if icon_toggle_row(
            ui,
            lang,
            "●",
            lang.message(m::enhanced_recap_record),
            &mut enabled,
        ) {
            actions.push(UiAction::RecordSessions(enabled));
            ui.ctx().request_repaint();
        }
        hint(ui, lang.message(m::enhanced_recap_privacy));
        self.status(ui, lang);
    }

    pub(crate) fn sidebar(&mut self, ui: &mut Ui, lang: Lang, actions: &mut Vec<UiAction>) {
        ui.strong(lang.message(m::enhanced_recap_title));
        self.toggle(ui, lang, actions);
        hint(ui, lang.message(m::enhanced_recap_review));
        if let Some(recording) = self.active.as_ref() {
            self.review.render(ui, lang, recording.report(), true);
        }
    }

    pub(crate) fn launcher(&mut self, ui: &mut Ui, lang: Lang, actions: &mut Vec<UiAction>) {
        ui.horizontal_wrapped(|ui| {
            if icon_text_button(
                ui,
                "←",
                lang.message(common::common_back),
                ButtonTone::Secondary,
            )
            .clicked()
            {
                self.close();
            }
            ui.heading(lang.message(m::enhanced_recap_title));
        });
        self.toggle(ui, lang, actions);
        hint(ui, lang.message(m::enhanced_recap_contents));
        ui.separator();
        if self.ids.is_empty() {
            ui.label(lang.message(m::enhanced_recap_empty));
            return;
        }
        let busy = self.preparing.is_some() || self.export.is_some();
        ui.add_enabled_ui(!busy, |ui| {
            let Some(current) = self.selected else { return };
            let mut id = current;
            egui::ComboBox::from_id_salt("network-recap-session")
                .width(ui.available_width().min(270.0))
                .selected_text(timestamp(id))
                .show_ui(ui, |ui| {
                    for &choice in &self.ids {
                        ui.selectable_value(&mut id, choice, timestamp(choice));
                    }
                });
            if id != current {
                self.select(id);
            }
            if self.confirm_delete {
                ui.strong(lang.message(m::enhanced_recap_delete));
                ui.horizontal_wrapped(|ui| {
                    if icon_text_button(
                        ui,
                        "×",
                        lang.message(common::common_cancel),
                        ButtonTone::Secondary,
                    )
                    .clicked()
                    {
                        self.confirm_delete = false;
                    }
                    if icon_text_button(
                        ui,
                        "−",
                        lang.message(common::common_delete),
                        ButtonTone::Danger,
                    )
                    .clicked()
                    {
                        self.delete(id);
                    }
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    if self.saved.is_some()
                        && icon_text_button(
                            ui,
                            "↓",
                            lang.message(m::enhanced_recap_export),
                            ButtonTone::Primary,
                        )
                        .clicked()
                    {
                        self.prepare();
                    }
                    if icon_text_button(
                        ui,
                        "−",
                        lang.message(common::common_delete),
                        ButtonTone::Danger,
                    )
                    .clicked()
                    {
                        self.confirm_delete = true;
                    }
                });
            }
        });
        if busy {
            hint(ui, lang.message(m::enhanced_recap_exporting));
        }
        if let Some(saved) = &self.saved {
            self.review.render(ui, lang, saved, false);
        }
    }
}

fn timestamp(millis: u64) -> String {
    chrono::DateTime::from_timestamp_millis(millis as i64)
        .map(|date| date.format("%Y-%m-%d  %H:%M:%S UTC").to_string())
        .unwrap_or_default()
}

fn hint(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(theme::TEXT_MUTED)).wrap());
}
