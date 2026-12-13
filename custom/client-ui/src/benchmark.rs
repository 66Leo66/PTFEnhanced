//! A per-address speed test lives only while its original host and route are selected.

use crate::connection::MonitorList;
use crate::widgets::{icon_text_button, ButtonTone};
use crate::{theme, AppUiState, Lang, UiAction};
use egui::{RichText, Ui};
use pf_custom_client_core::benchmark::{recommended_kbps, Failure, Measurement, Reading};
use pf_custom_client_core::route::{Probe, ProbeEvent};
use pf_custom_client_core::{
    ClientStore, ConnectTarget, FailoverOrchestrator, HostAddress, StreamPrefs,
};
use pf_l10n::client as m;
use std::sync::{mpsc::TryRecvError, Arc};

pub(crate) struct Benchmark {
    host_id: String,
    address: HostAddress,
    stage: Stage,
}

enum Stage {
    Checking(Probe),
    Measuring(Measurement),
    Done(Result<Reading, Failure>),
}

impl AppUiState {
    pub fn test_address(
        &mut self,
        store: &ClientStore,
        orch: &Arc<FailoverOrchestrator>,
        address_id: String,
    ) {
        if self.in_stream || self.connecting_modal.is_some() || self.pairing_modal.is_some() {
            return;
        }
        let Some(host) = self
            .selected_host_id
            .as_deref()
            .and_then(|id| store.host(id))
        else {
            return;
        };
        let Some(address) = host.addresses.iter().find(|a| a.id() == address_id) else {
            return;
        };
        self.benchmark = None;
        if matches!(self.monitors, MonitorList::Loading(_)) {
            self.monitors = MonitorList::Idle;
        }
        let stage = if !host.is_paired() {
            Stage::Done(Err(Failure::Pair))
        } else {
            match Probe::start(
                store,
                orch.clone(),
                host.clone(),
                ConnectTarget::SpecificAddress(address_id),
                StreamPrefs::default(),
            ) {
                Ok(probe) => Stage::Checking(probe),
                Err(_) => Stage::Done(Err(Failure::Start)),
            }
        };
        self.benchmark = Some(Benchmark {
            host_id: host.id.clone(),
            address: address.clone(),
            stage,
        });
    }

    pub(crate) fn testing_address(&self) -> bool {
        self.benchmark
            .as_ref()
            .is_some_and(|b| !matches!(b.stage, Stage::Done(_)))
    }

    pub(crate) fn poll_benchmark(&mut self, store: &ClientStore) {
        let Some(b) = self.benchmark.as_mut() else {
            return;
        };
        if self.selected_host_id.as_ref() != Some(&b.host_id)
            || !store
                .host(&b.host_id)
                .is_some_and(|h| h.addresses.contains(&b.address))
            || self.pairing_modal.is_some()
        {
            self.benchmark = None;
            return;
        }
        b.stage = match &b.stage {
            Stage::Checking(probe) => loop {
                match probe.poll() {
                    Ok(ProbeEvent::Progress(_)) => continue,
                    Ok(ProbeEvent::Pair { .. }) => break Stage::Done(Err(Failure::Pair)),
                    Ok(ProbeEvent::Ready(route)) if route.launch.address == b.address => {
                        break match Measurement::start(route, store) {
                            Ok(job) => Stage::Measuring(job),
                            Err(reason) => Stage::Done(Err(reason)),
                        }
                    }
                    Err(TryRecvError::Empty) => return,
                    _ => break Stage::Done(Err(Failure::Connect)),
                }
            },
            Stage::Measuring(job) => match job.poll() {
                Some(result) => Stage::Done(result),
                None => return,
            },
            Stage::Done(_) => return,
        }
    }
}

fn mbps(kbps: u32) -> String {
    format!("{:.1} Mbps", kbps as f64 / 1000.0)
}

fn summary(lang: Lang, reading: &Reading) -> Vec<String> {
    let speed = reading.speed;
    let rate = mbps(speed.ceiling_kbps);
    let mut lines = vec![lang.message(|| match (speed.clean, speed.wall) {
        (None, _) => m::speedtest_measured(rate),
        (_, false) => m::speedtest_link_carries_at_least_body(rate),
        (_, true) => m::speedtest_link_carries_body(rate),
    })];
    if let Some(clean) = speed.clean {
        lines.push(lang.message(|| {
            m::speedtest_clean_round_body(
                mbps(clean.rate_kbps),
                format!("{:.1}", clean.loss_pct),
                format!("{:.1}", clean.jitter_us as f64 / 1000.0),
            )
        }));
    }
    let mut facts = Vec::new();
    if reading.rtt_us > 0 {
        facts.push(format!("RTT {:.1} ms", reading.rtt_us as f64 / 1000.0));
    }
    if let Some(mtu) = reading.wire_mtu_cap {
        facts.push(format!("MTU {mtu}"));
        facts.push(crate::network::path_label(lang, reading.direct_peer).into());
    }
    if !facts.is_empty() {
        lines.push(facts.join(" · "));
    }
    lines.push(
        lang.message(|| m::speedtest_recommended_body(mbps(recommended_kbps(speed.ceiling_kbps)))),
    );
    lines
}

pub(crate) fn button(
    ui: &mut Ui,
    state: &mut AppUiState,
    addr: &HostAddress,
    actions: &mut Vec<UiAction>,
) {
    let lang = state.active_lang;
    if state.testing_address() && state.benchmark.as_ref().is_some_and(|b| b.address == *addr) {
        if icon_text_button(
            ui,
            "✕",
            lang.message(pf_l10n::common::common_cancel),
            ButtonTone::Secondary,
        )
        .clicked()
        {
            state.benchmark = None;
        }
    } else if icon_text_button(
        ui,
        "↕",
        lang.message(m::enhanced_path_test),
        ButtonTone::Secondary,
    )
    .clicked()
    {
        actions.push(UiAction::TestAddress(addr.id().to_string()));
    }
}

pub(crate) fn panel(ui: &mut Ui, state: &AppUiState, addr: &HostAddress) {
    let Some(job) = state.benchmark.as_ref().filter(|b| b.address == *addr) else {
        return;
    };
    let lang = state.active_lang;
    ui.add_space(6.0);
    match &job.stage {
        Stage::Checking(_) => {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(lang.message(m::speedtest_connecting));
            });
        }
        Stage::Measuring(test) => {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(lang.message(m::speedtest_measuring_body));
                if test.live_kbps() > 0 {
                    ui.monospace(mbps(test.live_kbps()));
                }
            });
        }
        Stage::Done(Err(reason)) => {
            let why = lang.message(match reason {
                Failure::Pair => m::enhanced_path_pair,
                Failure::Connect => m::speedtest_start_failed,
                Failure::Start => m::speedtest_not_started_body,
                Failure::Declined => m::speedtest_declined_body,
                Failure::Timeout => m::speedtest_timeout_body,
                Failure::NoData if addr.is_easytier() => m::enhanced_path_empty,
                Failure::NoData => m::speedtest_no_result_body,
            });
            ui.label(RichText::new(why).color(theme::WARNING_FG));
            if matches!(reason, Failure::Connect | Failure::Timeout) {
                ui.label(lang.message(m::enhanced_path_check_host));
            }
        }
        Stage::Done(Ok(reading)) => {
            for (i, line) in summary(lang, reading).into_iter().enumerate() {
                let color = if i == 0 {
                    theme::SUCCESS_FG
                } else {
                    theme::TEXT_MUTED
                };
                ui.add(egui::Label::new(RichText::new(line).size(13.0).color(color)).wrap());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pf_custom_client_core::benchmark::SpeedReport;

    #[test]
    fn a_removed_address_or_back_drops_only_its_test() {
        use crate::PlatformKind;
        use pf_custom_client_core::{EasyTierManager, HostEntry};
        let dir = std::env::temp_dir().join(pf_custom_client_core::model::new_id("benchmark"));
        let mut store = ClientStore::open(dir.clone()).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        let mut app = AppUiState::new(PlatformKind::Android);
        let mut host = HostEntry {
            id: "desk".into(),
            name: "Desk".into(),
            pinned_fingerprint: None,
            credential_expires_at: None,
            last_ttl_choice: Default::default(),
            addresses: vec![HostAddress::EasyTier {
                id: "et".into(),
                label: None,
                et_net_id: "removed".into(),
                et_ip: "10.1.0.3".into(),
                port: 9777,
            }],
            default_stream_prefs: Default::default(),
        };
        let orch = Arc::new(FailoverOrchestrator::new(Arc::new(
            EasyTierManager::embedded(Default::default()),
        )));
        app.select_host(&host);
        store.data_mut().hosts.push(host.clone());
        app.test_address(&store, &orch, "et".into());
        assert!(matches!(
            app.benchmark.as_ref().unwrap().stage,
            Stage::Done(Err(Failure::Pair))
        ));
        host.pinned_fingerprint = Some("ab".repeat(32));
        store.data_mut().hosts[0] = host;
        app.test_address(&store, &orch, "et".into());
        assert!(app.testing_address() && app.handle_back());
        assert!(app.benchmark.is_none());
        assert_eq!(app.selected_host_id.as_deref(), Some("desk"));
        app.test_address(&store, &orch, "et".into());
        store.data_mut().hosts[0].addresses.clear();
        app.poll_benchmark(&store);
        assert!(app.benchmark.is_none());
        assert!(!app.in_stream && app.pairing_modal.is_none());
    }

    #[test]
    fn only_a_clean_round_can_report_loss_and_jitter() {
        let mut reading = Reading {
            speed: SpeedReport {
                ceiling_kbps: 50_000,
                ..Default::default()
            },
            rtt_us: 28000,
            wire_mtu_cap: Some(1240),
            direct_peer: Some(false),
        };
        let body = summary(Lang::En, &reading).join(" ");
        assert!(body.contains("50.0 Mbps") && body.contains("35.0 Mbps"));
        assert!(body.contains("Relayed") && body.contains("28.0 ms") && body.contains("1240"));
        assert!(!body.contains("loss"));
        reading.speed.clean = Some(Default::default());
        assert!(summary(Lang::En, &reading).join(" ").contains("loss"));
        assert!(summary(Lang::ZhCn, &reading).join(" ").contains("中转"));
    }
}
