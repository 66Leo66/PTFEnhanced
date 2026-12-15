//! One connection attempt per launcher, from the access probe through a session-only pick.

use crate::state::{
    AppUiState, ConnectingModalState, PairingMethod, PairingModalState, StreamConnectStage,
};
use pf_custom_client_core::displays::{DisplayError, Displays};
use pf_custom_client_core::route::{Forward, Launch, Probe, ProbeEvent, Route};
use pf_custom_client_core::{
    ClientStore, ConnectTarget, DisplayModePref, FailoverOrchestrator, StreamPrefs,
};
use pf_l10n::client as m;
use std::sync::{mpsc::TryRecvError, Arc};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Attempt {
    pub host_id: String,
    pub target: ConnectTarget,
    pub view_only: Option<bool>,
    pub prefs: StreamPrefs,
}

impl Attempt {
    pub fn new(
        host_id: String,
        target: ConnectTarget,
        view_only: Option<bool>,
        mut prefs: StreamPrefs,
    ) -> Self {
        if let Some(value) = view_only {
            prefs.view_only = value;
        }
        Self {
            host_id,
            target,
            view_only,
            prefs,
        }
    }
}

struct Active {
    host_id: String,
    path: crate::network::Path,
    _forward: Option<Forward>,
}

#[derive(Default)]
pub(crate) struct Connections {
    attempt: Option<Attempt>,
    probe: Option<Probe>,
    pub picker: Option<Box<Route>>,
    pub choice: Option<DisplayModePref>,
    active: Option<Active>,
    switch: bool,
}

impl Connections {
    pub fn path(&self) -> Option<&crate::network::Path> {
        self.active.as_ref().map(|a| &a.path)
    }

    pub fn path_mut(&mut self) -> Option<&mut crate::network::Path> {
        self.active.as_mut().map(|a| &mut a.path)
    }
}

#[derive(Default)]
pub(crate) enum MonitorList {
    #[default]
    Idle,
    Loading(Probe),
    Done(Result<Displays, DisplayError>),
}

impl MonitorList {
    fn update(&mut self) {
        let Self::Loading(probe) = self else { return };
        let result = loop {
            match probe.poll() {
                Ok(ProbeEvent::Progress(_)) => continue,
                Ok(ProbeEvent::Ready(route)) => break route.displays,
                Ok(ProbeEvent::Pair { .. }) => break Err(DisplayError::PairFirst),
                Err(TryRecvError::Empty) => return,
                _ => break Err(DisplayError::Unreachable),
            }
        };
        *self = Self::Done(result);
    }
}

impl AppUiState {
    pub fn refresh_displays(&mut self, store: &ClientStore, orch: &Arc<FailoverOrchestrator>) {
        if self.testing_address() {
            return;
        }
        if self.connection.picker.is_some() {
            if let Some(attempt) = self.connection.attempt.take() {
                self.probe(store, orch, attempt);
            }
            return;
        }
        if self.connecting_modal.is_some() || self.pairing_modal.is_some() || self.in_stream {
            return;
        }
        let Some(host) = self
            .selected_host_id
            .as_deref()
            .and_then(|id| store.host(id))
        else {
            return;
        };
        if !host.is_paired() {
            self.monitors = MonitorList::Done(Err(DisplayError::PairFirst));
            return;
        }
        let mut prefs = host.default_stream_prefs.clone();
        prefs.display_mode = DisplayModePref::AskEachTime;
        self.monitors = match Probe::start(
            store,
            orch.clone(),
            host.clone(),
            ConnectTarget::AutoFailover,
            prefs,
        ) {
            Ok(p) => MonitorList::Loading(p),
            Err(_) => MonitorList::Done(Err(DisplayError::Unreachable)),
        };
    }

    /// A display switch may need new credentials. Resume the session choice
    /// only after the matching pairing submission completes.
    pub fn resume_pairing(
        &mut self,
        done: crate::PairingCompletion,
        store: &mut ClientStore,
        orch: &Arc<FailoverOrchestrator>,
    ) {
        let Some(attempt) = self.finish_pairing(done, &mut store.data_mut().hosts) else {
            return;
        };
        let _ = store.save();
        self.probe(store, orch, attempt);
    }

    pub fn start_connect(
        &mut self,
        store: &ClientStore,
        orch: &Arc<FailoverOrchestrator>,
        host_id: String,
        target: ConnectTarget,
        view_only: Option<bool>,
    ) {
        let Some(host) = store.host(&host_id) else {
            return;
        };
        self.probe(
            store,
            orch,
            Attempt::new(
                host_id,
                target,
                view_only,
                host.default_stream_prefs.clone(),
            ),
        );
    }

    fn probe(&mut self, store: &ClientStore, orch: &Arc<FailoverOrchestrator>, attempt: Attempt) {
        self.cancel_connect();
        self.benchmark = None;
        self.monitors = MonitorList::Idle;
        let Some(host) = store.host(&attempt.host_id) else {
            return;
        };
        let mode_label =
            self.active_lang
                .message(match (&attempt.target, attempt.prefs.view_only) {
                    (ConnectTarget::AutoFailover, true) => m::enhanced_route_peek,
                    (ConnectTarget::AutoFailover, false) => m::enhanced_route_auto,
                    (ConnectTarget::SpecificAddress(_), true) => m::enhanced_route_address_peek,
                    (ConnectTarget::SpecificAddress(_), false) => m::enhanced_route_address,
                });
        let Ok(probe) = Probe::start(
            store,
            orch.clone(),
            host.clone(),
            attempt.target.clone(),
            attempt.prefs.clone(),
        ) else {
            self.banner_error = Some(self.active_lang.message(m::enhanced_route_failed).into());
            return;
        };
        self.banner_error = None;
        self.connecting_modal = Some(ConnectingModalState {
            host_id: host.id.clone(),
            host_name: host.name.clone(),
            mode_label: mode_label.to_owned(),
            steps: Vec::new(),
        });
        self.connection.probe = Some(probe);
        self.connection.attempt = Some(attempt);
    }

    pub fn cancel_connect(&mut self) {
        self.connecting_modal = None;
        self.connection.probe = None;
        self.connection.attempt = None;
        self.connection.picker = None;
        self.connection.choice = None;
    }

    pub fn checking_route(&self) -> bool {
        self.testing_address()
            || self.connection.probe.is_some()
            || matches!(self.monitors, MonitorList::Loading(_))
    }

    /// Only the current receiver can open a pairing dialog, a picker or a stream.
    pub fn poll_connection(
        &mut self,
        store: &ClientStore,
        orch: &FailoverOrchestrator,
    ) -> Option<Launch> {
        if self.selected_host_id.is_none() {
            self.monitors = MonitorList::Idle;
        }
        self.poll_benchmark(store);
        self.monitors.update();
        if let Some(choice) = self.connection.choice.take() {
            return self.launch_choice(choice);
        }
        let modal = self.connecting_modal.as_mut()?;
        let probe = self.connection.probe.as_ref()?;
        let event = loop {
            match probe.poll() {
                Ok(ProbeEvent::Progress(p)) => {
                    if let Some(slot) = modal
                        .steps
                        .iter_mut()
                        .find(|s| s.address_id == p.address_id)
                    {
                        *slot = p;
                    } else {
                        modal.steps.push(p);
                    }
                }
                Ok(result) => break result,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    break ProbeEvent::Failed(
                        self.active_lang.message(m::enhanced_route_failed).into(),
                    )
                }
            }
        };
        self.connection.probe = None;
        let attempt = self.connection.attempt.as_ref()?;
        let Some(host) = store.host(&attempt.host_id) else {
            self.cancel_connect();
            return None;
        };
        match event {
            ProbeEvent::Ready(route) => {
                let display = route.launch.prefs.display_mode.clone();
                self.connection.picker = Some(route);
                return self.launch_choice(display);
            }
            ProbeEvent::Pair {
                address,
                kind,
                prefer_pin,
                message,
            } => {
                self.pairing_modal = Some(PairingModalState {
                    host_id: host.id.clone(),
                    host_name: host.name.clone(),
                    address,
                    reason: kind,
                    method: if prefer_pin {
                        PairingMethod::HostPin
                    } else {
                        PairingMethod::MasterPassword
                    },
                    verified_fingerprint: host.pinned_fingerprint.clone(),
                    password_input: String::new(),
                    pin_input: String::new(),
                    reveal_password: false,
                    ttl_choice: host.last_ttl_choice,
                    view_only_override: attempt.view_only,
                    resume_prefs: Some(attempt.prefs.clone()),
                    pending: None,
                    error_message: (!message.is_empty()).then_some(message),
                });
            }
            ProbeEvent::Failed(reason) => {
                self.banner_error =
                    Some(
                        if let Some(addr) = modal.steps.last().and_then(|step| {
                            host.addresses.iter().find(|a| a.id() == step.address_id)
                        }) {
                            let mtu = addr
                                .is_easytier()
                                .then(|| store.data().settings.clamped_easytier_mtu());
                            let mut path = crate::network::Path::new(addr.clone(), mtu);
                            path.refresh(&|id| orch.easytier().telemetry(id));
                            path.access_failure(self.active_lang, &reason)
                        } else {
                            reason
                        },
                    );
            }
            ProbeEvent::Progress(_) => unreachable!(),
        }
        self.cancel_connect();
        None
    }

    fn launch_choice(&mut self, choice: DisplayModePref) -> Option<Launch> {
        let modal = self.connecting_modal.as_ref()?;
        if !self.connection.picker.as_mut()?.choose(&choice) {
            return None;
        }
        let Route {
            mut launch,
            forward,
            ..
        } = *self.connection.picker.take()?;
        if let pf_custom_client_core::HostAddress::Direct { host, .. } = &launch.address {
            launch.route_label = format!(
                "{} · {host}",
                self.active_lang.message(m::enhanced_path_direct)
            );
        }
        self.connection.active = Some(Active {
            host_id: modal.host_id.clone(),
            path: crate::network::Path::new(launch.address.clone(), launch.wire_mtu_cap),
            _forward: forward,
        });
        self.cancel_connect();
        self.in_stream = true;
        self.overlay.sidebar_open = false;
        self.overlay.begin_stream(launch.prefs.clone());
        self.recaps.begin();
        self.overlay.telemetry.host_name = launch.host_name.clone();
        self.overlay.telemetry.route_label = launch.route_label.clone();
        self.overlay
            .set_connecting_stage(Some(StreamConnectStage::EstablishingSession));
        Some(launch)
    }

    pub(crate) fn can_switch_display(&self) -> bool {
        self.connection.active.is_some() && !self.connection.switch
    }

    pub(crate) fn switch_display(&mut self) {
        self.connection.switch = true;
    }

    /// Close the recording and release the old forward before a display switch reconnects.
    pub fn route_ended(&mut self, store: &ClientStore, orch: &Arc<FailoverOrchestrator>) {
        self.recaps.finish();
        if let Some(attempt) = self.finish_route() {
            self.probe(store, orch, attempt);
        }
    }

    fn finish_route(&mut self) -> Option<Attempt> {
        let switching = std::mem::take(&mut self.connection.switch);
        let active = self.connection.active.take()?;
        if !switching {
            return None;
        }
        let mut prefs = self.overlay.live_prefs.clone();
        prefs.display_mode = DisplayModePref::AskEachTime;
        Some(Attempt::new(
            active.host_id,
            ConnectTarget::SpecificAddress(active.path.address.id().to_string()),
            Some(prefs.view_only),
            prefs,
        ))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::PlatformKind;
    use pf_custom_client_core::{HostAddress, ResolutionPref};

    pub(crate) fn picker(prefs: StreamPrefs) -> Box<Route> {
        let screens = Displays::parse(
            br#"{"targets":[
            {"id":"DP-1","connector":"DP-1","label":"Desk","primary":true,"mode":"3840x2160@60"},
            {"id":"DP-2","connector":"DP-2","label":"Desk","enabled":false,"mode":"1920x1080@60"},
            {"id":"DP-3","connector":"DP-3","label":"Studio Display","in_use_by":"Other"}
        ]}"#,
        )
        .unwrap();
        Box::new(Route {
            launch: Launch {
                host_name: "Desk".into(),
                dial_host: "192.168.1.2".into(),
                dial_port: 9777,
                address: HostAddress::Direct {
                    id: "lan".into(),
                    label: None,
                    host: "192.168.1.2".into(),
                    port: 9777,
                },
                route_label: "LAN".into(),
                fp_hex: "aa".repeat(32),
                prefs,
                wire_mtu_cap: None,
                direct_lan: true,
            },
            forward: None,
            displays: Ok(screens),
        })
    }

    fn waiting(prefs: &StreamPrefs) -> AppUiState {
        let mut app = AppUiState::new(PlatformKind::Android);
        app.connecting_modal = Some(ConnectingModalState {
            host_id: "desk".into(),
            host_name: "Desk".into(),
            mode_label: String::new(),
            steps: vec![],
        });
        app.connection.picker = Some(picker(prefs.clone()));
        app
    }

    fn monitor(id: &str) -> DisplayModePref {
        DisplayModePref::ExistingMonitor {
            connector: Some(id.into()),
        }
    }

    #[test]
    fn an_interrupted_route_names_the_address_stage_and_last_measurement() {
        let mut app = waiting(&StreamPrefs::default());
        app.overlay.telemetry.bitrate_mbps = 60.0;
        app.launch_choice(monitor("DP-1")).unwrap();
        assert_eq!(app.overlay.telemetry.bitrate_mbps, 0.0);
        app.overlay
            .set_connecting_stage(Some(StreamConnectStage::WaitingFirstFrame));
        let message = app.stream_failure("disconnected");
        assert!(message.contains("192.168.1.2:9777"));
        assert!(message.contains(m::enhanced_path_check_video()));
        app.overlay.telemetry.bitrate_mbps = 4.0;
        assert!(app
            .stream_failure("disconnected")
            .contains(m::enhanced_path_check_display()));
        app.finish_route();
        assert_eq!(app.stream_failure("disconnected"), "disconnected");
    }

    #[test]
    fn a_stale_monitor_and_ask_each_time_both_wait_for_a_valid_choice() {
        for saved in [DisplayModePref::AskEachTime, monitor("DP-4")] {
            let prefs = StreamPrefs {
                display_mode: saved.clone(),
                resolution: ResolutionPref::Custom {
                    width: 2560,
                    height: 1440,
                },
                view_only: true,
                ..Default::default()
            };
            let mut app = waiting(&prefs);
            for choice in [saved.clone(), monitor("DP-2"), monitor("DP-3")] {
                assert!(app.launch_choice(choice).is_none());
                assert!(!app.in_stream);
                assert!(app.connecting_modal.is_some());
            }
            let stream = app.launch_choice(monitor("DP-1")).unwrap();
            assert!(app.in_stream && app.can_switch_display());
            assert!(stream.prefs.view_only);
            assert_eq!(stream.prefs.viewport(), ResolutionPref::Native);
            assert_eq!(app.overlay.live_prefs.display_mode, monitor("DP-1"));
            assert_eq!(prefs.display_mode, saved);
            assert!(app.launch_choice(monitor("DP-1")).is_none());

            let mut app = waiting(&prefs);
            let virtual_display = app
                .launch_choice(DisplayModePref::VirtualExclusive)
                .unwrap();
            assert_eq!(virtual_display.prefs.viewport(), prefs.resolution);
            assert_eq!(
                virtual_display.prefs.display_mode.to_host_screen_wish(),
                "only"
            );
        }
    }

    #[test]
    fn a_saved_recording_choice_applies_to_future_streams_until_window_close() {
        use pf_custom_client_core::recap::{Archive, Reading};
        let dir = std::env::temp_dir().join(pf_custom_client_core::model::new_id("recap-launch"));
        let mut store = ClientStore::open(dir.clone()).unwrap();
        store.data_mut().settings.record_sessions = true;
        let archive = Archive::new(&dir);

        for presented in [false, true] {
            let mut app = waiting(&StreamPrefs::default());
            app.load_recaps(&store);
            app.launch_choice(monitor("DP-1")).unwrap();
            if presented {
                app.overlay.set_connecting_stage(None);
            }
            app.observe_window(Reading { mbps: 22.0, ..Default::default() }, "HEVC");
            drop(app);
            let ids = archive.list().unwrap();
            assert_eq!(ids.len(), usize::from(presented));
            if presented {
                let report = archive.load(ids[0]).unwrap();
                assert_eq!(report.samples()[0].kbps, 22_000);
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_switch_resumes_once_on_the_same_address_with_live_controls() {
        let mut app = waiting(&StreamPrefs::default());
        app.launch_choice(monitor("DP-1")).unwrap();
        app.overlay.live_prefs.view_only = true;
        app.overlay.live_prefs.resolution = ResolutionPref::Custom {
            width: 3200,
            height: 1800,
        };
        app.switch_display();
        assert!(!app.can_switch_display());
        let next = app.finish_route().unwrap();
        assert!(app.finish_route().is_none());
        assert_eq!(next.host_id, "desk");
        assert_eq!(next.target, ConnectTarget::SpecificAddress("lan".into()));
        assert_eq!(next.view_only, Some(true));
        assert!(next.prefs.view_only);
        assert_eq!(next.prefs.display_mode, DisplayModePref::AskEachTime);
        assert_eq!(next.prefs.resolution, app.overlay.live_prefs.resolution);
    }

    #[test]
    fn back_cancels_a_pending_choice_and_a_locked_host_cannot_be_overridden() {
        let mut app = waiting(&StreamPrefs::default());
        app.connection.picker.as_mut().unwrap().displays = Err(DisplayError::Locked);
        assert!(app.launch_choice(monitor("DP-1")).is_none());
        assert!(app
            .launch_choice(DisplayModePref::VirtualExclusive)
            .is_none());
        app.connection.choice = Some(monitor("DP-1"));
        assert!(app.handle_back());
        assert!(app.connection.choice.is_none());
        assert!(app.connection.picker.is_none());
        assert!(app.launch_choice(monitor("DP-1")).is_none());
        assert!(!app.in_stream);
    }
}
