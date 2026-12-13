//! The editor saves a preference. The connection picker chooses only for this stream.

use crate::connection::MonitorList;
use crate::widgets::{icon_text_button, ButtonTone};
use crate::{theme, AppUiState, Lang, UiAction};
use egui::{RichText, Ui};
use pf_custom_client_core::displays::{DisplayError, Displays};
use pf_custom_client_core::DisplayModePref;
use pf_l10n::client as m;

fn tone(selected: bool) -> ButtonTone {
    if selected {
        ButtonTone::ActiveSegment
    } else {
        ButtonTone::Secondary
    }
}

fn notice(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(theme::TEXT_MUTED)).wrap());
}

fn refresh(ui: &mut Ui, lang: Lang, actions: &mut Vec<UiAction>) {
    if icon_text_button(
        ui,
        "↻",
        lang.message(m::enhanced_display_refresh),
        ButtonTone::Secondary,
    )
    .clicked()
    {
        actions.push(UiAction::RefreshDisplays);
    }
}

fn monitors(
    ui: &mut Ui,
    lang: Lang,
    result: &Result<Displays, DisplayError>,
    saved: Option<&str>,
) -> Option<DisplayModePref> {
    let screens = match result {
        Ok(screens) => screens,
        Err(error) => {
            notice(
                ui,
                lang.message(match error {
                    DisplayError::PairFirst => m::enhanced_display_pair,
                    DisplayError::Locked => m::enhanced_display_locked,
                    DisplayError::Unreachable => m::enhanced_display_failed,
                }),
            );
            return None;
        }
    };
    if screens.monitors().is_empty() {
        notice(ui, lang.message(m::enhanced_display_empty));
    }
    let mut choice = None;
    for monitor in screens.monitors() {
        let selected = saved.is_some_and(|s| s.eq_ignore_ascii_case(&monitor.id));
        let enabled = monitor.enabled && monitor.in_use_by.is_none();
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal_wrapped(|ui| {
                let label = if monitor.label.is_empty() {
                    &monitor.id
                } else {
                    &monitor.label
                };
                if icon_text_button(ui, "🖵", label, tone(selected)).clicked() {
                    choice = Some(DisplayModePref::ExistingMonitor {
                        connector: Some(monitor.id.clone()),
                    });
                }
                if monitor.in_use_by.is_some() {
                    notice(ui, lang.message(m::enhanced_display_busy));
                } else if !monitor.enabled {
                    notice(ui, lang.message(m::enhanced_display_off));
                } else if monitor.primary {
                    notice(ui, lang.message(m::enhanced_display_primary));
                }
            });
            let detail = monitor.detail();
            if !detail.is_empty() {
                notice(ui, &detail);
            }
        });
        ui.add_space(4.0);
    }
    choice
}

pub(crate) fn editor(
    ui: &mut Ui,
    lang: Lang,
    list: &MonitorList,
    pref: &mut DisplayModePref,
    actions: &mut Vec<UiAction>,
) -> bool {
    let DisplayModePref::ExistingMonitor { connector } = pref else {
        return false;
    };
    let before = connector.clone();
    if let Some(saved) = connector.as_deref() {
        notice(ui, &lang.message(|| m::enhanced_display_saved(saved)));
    }
    if icon_text_button(
        ui,
        "✦",
        lang.message(m::enhanced_display_auto),
        tone(connector.is_none()),
    )
    .clicked()
    {
        *connector = None;
    }
    match list {
        MonitorList::Idle | MonitorList::Loading(_) => {
            notice(ui, lang.message(m::enhanced_display_reading))
        }
        MonitorList::Done(result) => {
            if let Some(pick) = monitors(ui, lang, result, connector.as_deref()) {
                *pref = pick;
                return true;
            }
            refresh(ui, lang, actions);
        }
    }
    *connector != before
}

pub(crate) fn prompt(ui: &mut Ui, state: &mut AppUiState, actions: &mut Vec<UiAction>) {
    let Some(route) = state.connection.picker.as_ref() else {
        return;
    };
    let lang = state.active_lang;
    let saved = route.launch.prefs.display_mode.is_existing_monitor();
    let title = if saved && route.displays.is_ok() {
        lang.message(m::enhanced_display_stale)
    } else {
        lang.message(m::enhanced_display_prompt)
    };
    ui.label(RichText::new(title).strong());
    ui.add_space(8.0);
    if !matches!(
        route.displays,
        Err(DisplayError::Locked | DisplayError::PairFirst)
    ) {
        if icon_text_button(
            ui,
            "🖥",
            lang.message(m::enhanced_display_virtual),
            ButtonTone::Secondary,
        )
        .clicked()
        {
            state.connection.choice = Some(DisplayModePref::VirtualExclusive);
        }
        notice(ui, lang.message(m::enhanced_display_exclusive));
        ui.separator();
    }
    if let Some(pick) = monitors(ui, lang, &route.displays, None) {
        state.connection.choice = Some(pick);
    }
    if state.connection.choice.is_some() {
        ui.ctx().request_repaint();
    }
    refresh(ui, lang, actions);
}
