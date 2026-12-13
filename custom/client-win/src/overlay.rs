//! `PtfEnhancedOverlay`: implements `pf_presenter::overlay::Overlay` using `custom/client-ui` + `custom/client-core`.

use crate::input::{KeyChord, write_clipboard};
use crate::inputs::Inputs;
use crate::raster::EguiRasterizer;
use crate::vk_overlay::EguiVkSurface;
use anyhow::Result;
use pf_client_core::settings::StatsVerbosity;
use pf_custom_client_core::{
    route::Launch, AuthErrorKind, ClientStore, ConnectTarget, EasyTierManager, FailoverOrchestrator,
    MouseMode, StatsHudMode,
};
use pf_custom_client_ui::{
    apply_ptfenhanced_theme, fonts, render_ui, AppUiState, PairingCompletion,
    PairingMethod, PairingModalState, PlatformKind, StreamConnectStage, UiAction,
};
use pf_presenter::overlay::{
    CustomStreamCommand, FrameCtx, Overlay, OverlayAction, OverlayFrame, PointerButton,
    PointerInput, RingInput, SessionPhase, SharedDevice,
};
use punktfunk_core::hud::StatsSnapshot;
use std::collections::VecDeque;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(windows)]
fn detect_os_locale() -> Option<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // SAFETY: Win32 GetUserDefaultUILanguage takes no pointers and returns a LANGID.
    let lang_id = unsafe { GetUserDefaultUILanguage() };
    let primary = lang_id & 0x03FF;
    if primary == 0x04 {
        Some("zh-CN".to_string())
    } else {
        Some("en-US".to_string())
    }
}

#[cfg(not(windows))]
fn detect_os_locale() -> Option<String> {
    None
}

enum BgEvent {
    PairFinished(PairingCompletion),
    RecapExported(Option<bool>),
    EasyTierDone(Option<String>),
    TomlPicked {
        stem: String,
        content: String,
    },
}

/// Shared launch mailbox between `PtfEnhancedOverlay` and `main.rs`'s `run_browse` callback.
pub type LaunchMailbox = Arc<Mutex<Option<Launch>>>;

pub struct PtfEnhancedOverlay {
    store: ClientStore,
    easytier: Arc<EasyTierManager>,
    orchestrator: Arc<FailoverOrchestrator>,
    egui_ctx: egui::Context,
    ui_state: AppUiState,
    rasterizer: EguiRasterizer,
    vk_surface: Option<EguiVkSurface>,
    pending_events: Vec<egui::Event>,
    modifiers: egui::Modifiers,
    sidebar_hotkey: KeyChord,
    held_hotkey: Option<sdl3::keyboard::Keycode>,
    clipboard: Option<sdl3::clipboard::ClipboardUtil>,
    inputs: Option<Inputs>,
    start_time: Instant,
    last_scale: f32,
    pending_actions: VecDeque<OverlayAction>,
    pending_custom: VecDeque<CustomStreamCommand>,
    launch_mailbox: LaunchMailbox,
    bg_tx: mpsc::Sender<BgEvent>,
    bg_rx: mpsc::Receiver<BgEvent>,
    cached_frame: Option<OverlayFrame>,
    last_width: u32,
    last_height: u32,
    needs_redraw: bool,
    next_repaint_at: Option<Instant>,
}

impl PtfEnhancedOverlay {
    pub fn new(
        store: ClientStore,
        easytier: Arc<EasyTierManager>,
        launch_mailbox: LaunchMailbox,
    ) -> Self {
        let egui_ctx = egui::Context::default();
        apply_ptfenhanced_theme(&egui_ctx);
        fonts::install_fonts(&egui_ctx, None);

        let orchestrator = Arc::new(FailoverOrchestrator::new(easytier.clone()));
        let (bg_tx, bg_rx) = mpsc::channel();
        let mut ui_state = AppUiState::new(PlatformKind::Desktop);
        ui_state.load_recaps(&store);
        ui_state.system_locale = detect_os_locale();
        Self {
            sidebar_hotkey: KeyChord::load(&store.data().settings.sidebar_hotkey),
            held_hotkey: None,
            clipboard: None,
            inputs: None,
            store,
            easytier,
            orchestrator,
            egui_ctx,
            ui_state,
            rasterizer: EguiRasterizer::new(),
            vk_surface: None,
            pending_events: Vec::new(),
            modifiers: egui::Modifiers::default(),
            start_time: Instant::now(),
            last_scale: 1.0,
            pending_actions: VecDeque::new(),
            pending_custom: VecDeque::new(),
            launch_mailbox,
            bg_tx,
            bg_rx,
            cached_frame: None,
            last_width: 0,
            last_height: 0,
            needs_redraw: true,
            next_repaint_at: None,
        }
    }

    fn queue_launch(&mut self, spec: Launch) {
        self.needs_redraw = true;
        self.pending_custom
            .push_back(CustomStreamCommand::SetViewOnly(spec.prefs.view_only));
        let launch = OverlayAction::Launch {
            addr: spec.dial_host.clone(),
            port: spec.dial_port,
            fp_hex: spec.fp_hex.clone(),
            launch: None,
            title: spec.host_name.clone(),
            preset: None,
            profile: None,
        };
        *self.launch_mailbox.lock().unwrap() = Some(spec);
        self.pending_actions.push_back(launch);
    }

    fn drain_bg_events(&mut self) {
        self.needs_redraw |= self.ui_state.checking_route();
        if let Some(spec) = self.ui_state.poll_connection(&self.store, &self.orchestrator) {
            self.queue_launch(spec);
        }
        while let Ok(ev) = self.bg_rx.try_recv() {
            self.needs_redraw = true;
            match ev {
                BgEvent::RecapExported(result) => self.ui_state.finish_recap_export(result),
                BgEvent::PairFinished(done) => {
                    self.ui_state.resume_pairing(done, &mut self.store, &self.orchestrator);
                }
                BgEvent::EasyTierDone(err) => {
                    if let Some(msg) = err {
                        self.ui_state.banner_error = Some(msg);
                    }
                }
                BgEvent::TomlPicked { stem, content } => {
                    self.ui_state.apply_imported_toml(&stem, content);
                }
            }
        }
    }

    fn start_connect(
        &mut self,
        host_id: String,
        target: ConnectTarget,
        view_only_override: Option<bool>,
    ) {
        self.ui_state.start_connect(
            &self.store,
            &self.orchestrator,
            host_id,
            target,
            view_only_override,
        );
    }

    fn execute_actions(&mut self, actions: Vec<UiAction>) {
        for action in actions {
            self.needs_redraw = true;
            match action {
                UiAction::AddHost(host) | UiAction::SaveHost(host) => {
                    if let Err(e) = self.store.upsert_host(host) {
                        self.ui_state.banner_error =
                            Some(pf_custom_client_core::format_concise_error(&e));
                    }
                }
                UiAction::DeleteHost(id) => {
                    let _ = self.store.remove_host(&id);
                }
                UiAction::ForgetHostCredential(id) => {
                    if let Some(h) = self.store.host_mut(&id) {
                        h.pinned_fingerprint = None;
                        h.credential_expires_at = None;
                        let _ = self.store.save();
                    }
                }
                UiAction::ConnectAuto {
                    host_id,
                    view_only_override,
                } => {
                    self.start_connect(host_id, ConnectTarget::AutoFailover, view_only_override);
                }
                UiAction::ConnectSpecific {
                    host_id,
                    address_id,
                    view_only_override,
                } => {
                    self.start_connect(
                        host_id,
                        ConnectTarget::SpecificAddress(address_id),
                        view_only_override,
                    );
                }
                UiAction::OpenPairModal {
                    host_id,
                    address,
                    prefer_pin,
                } => {
                    let Some(host) = self.store.host(&host_id).cloned() else {
                        continue;
                    };
                    self.ui_state.pairing_modal = Some(PairingModalState {
                        host_id: host.id,
                        host_name: host.name,
                        address,
                        reason: AuthErrorKind::Unpaired,
                        method: if prefer_pin {
                            PairingMethod::HostPin
                        } else {
                            PairingMethod::MasterPassword
                        },
                        verified_fingerprint: host.pinned_fingerprint,
                        password_input: String::new(),
                        pin_input: String::new(),
                        reveal_password: false,
                        ttl_choice: host.last_ttl_choice,
                        view_only_override: None,
                        resume_prefs: None,
                        pending: None,
                        error_message: None,
                    });
                }
                UiAction::TestAddress(id) => {
                    self.ui_state.test_address(&self.store, &self.orchestrator, id);
                }
                UiAction::RefreshDisplays => {
                    self.ui_state.refresh_displays(&self.store, &self.orchestrator);
                }
                UiAction::CancelConnect => {
                    self.ui_state.cancel_connect();
                    self.pending_actions.push_back(OverlayAction::CancelConnect);
                }
                UiAction::SubmitMasterPair {
                    attempt,
                    host_id,
                    address,
                    password,
                    ttl_choice,
                } => {
                    let Some(mut host) = self.store.host(&host_id).cloned() else {
                        continue;
                    };
                    let profiles = self.store.data().easytier_profiles.clone();
                    let identity = self.store.identity_owned();
                    let device_name = self.store.data().settings.device_name.clone();
                    let orch = self.orchestrator.clone();
                    let tx = self.bg_tx.clone();
                    std::thread::Builder::new()
                        .name("ptfenhanced-pair".into())
                        .spawn(move || {
                            let result = orch
                                .pair_with_master_password(
                                    &mut host,
                                    &address,
                                    &profiles,
                                    (&identity.0, &identity.1),
                                    &password,
                                    &device_name,
                                    ttl_choice,
                                    Duration::from_secs(10),
                                )
                                .map_err(|e| pf_custom_client_core::format_concise_error(&e));
                            let _ = tx.send(BgEvent::PairFinished(PairingCompletion {
                                attempt,
                                ttl: ttl_choice,
                                result,
                            }));
                        })
                        .ok();
                }
                UiAction::SubmitPinPair {
                    attempt,
                    host_id,
                    address,
                    pin,
                } => {
                    let Some(mut host) = self.store.host(&host_id).cloned() else {
                        continue;
                    };
                    let prev_ttl = host.last_ttl_choice;
                    let profiles = self.store.data().easytier_profiles.clone();
                    let identity = self.store.identity_owned();
                    let device_name = self.store.data().settings.device_name.clone();
                    let orch = self.orchestrator.clone();
                    let tx = self.bg_tx.clone();
                    std::thread::Builder::new()
                        .name("ptfenhanced-pin-pair".into())
                        .spawn(move || {
                            let result = orch
                                .pair_with_pin(
                                    &mut host,
                                    &address,
                                    &profiles,
                                    (&identity.0, &identity.1),
                                    &pin,
                                    &device_name,
                                    Duration::from_secs(15),
                                )
                                .map_err(|e| pf_custom_client_core::format_concise_error(&e));
                            let _ = tx.send(BgEvent::PairFinished(PairingCompletion {
                                attempt,
                                ttl: prev_ttl,
                                result,
                            }));
                        })
                        .ok();
                }
                UiAction::SaveEasyTierProfile(profile) => {
                    let was_manual_warm = matches!(
                        self.easytier.status(&profile.id),
                        pf_custom_client_core::EasyTierStatus::ManualWarm
                    );
                    self.easytier.stop_profile(&profile.id);
                    let saved = profile.clone();
                    if let Err(e) = self.store.upsert_easytier_profile(profile) {
                        self.ui_state.banner_error =
                            Some(pf_custom_client_core::format_concise_error(&e));
                    } else if was_manual_warm {
                        let et = self.easytier.clone();
                        let tx = self.bg_tx.clone();
                        std::thread::Builder::new()
                            .name("ptfenhanced-et-rewarm".into())
                            .spawn(move || {
                                let res = et.warmup(&saved);
                                let _ = tx.send(BgEvent::EasyTierDone(
                                    res.err()
                                        .map(|e| pf_custom_client_core::format_concise_error(&e)),
                                ));
                            })
                            .ok();
                    }
                }
                UiAction::DeleteEasyTierProfile(id) => {
                    self.easytier.stop_profile(&id);
                    let _ = self.store.remove_easytier_profile(&id);
                }
                UiAction::WarmupEasyTier(id) => {
                    if let Some(profile) = self.store.easytier_profile(&id).cloned() {
                        let et = self.easytier.clone();
                        let tx = self.bg_tx.clone();
                        std::thread::Builder::new()
                            .name("ptfenhanced-et-warmup".into())
                            .spawn(move || {
                                let res = et.warmup(&profile);
                                let _ = tx.send(BgEvent::EasyTierDone(
                                    res.err()
                                        .map(|e| pf_custom_client_core::format_concise_error(&e)),
                                ));
                            })
                            .ok();
                    }
                }
                UiAction::TeardownEasyTier(id) => {
                    self.easytier.teardown(&id);
                }
                UiAction::TriggerEasyTierP2p {
                    profile_id,
                    target_ip,
                } => {
                    let et = self.easytier.clone();
                    let tx = self.bg_tx.clone();
                    let parsed_ip = target_ip
                        .as_deref()
                        .and_then(|s| s.trim().parse::<std::net::Ipv4Addr>().ok());
                    std::thread::Builder::new()
                        .name("ptfenhanced-et-p2p".into())
                        .spawn(move || {
                            let res = et.trigger_p2p(&profile_id, parsed_ip);
                            let _ = tx.send(BgEvent::EasyTierDone(
                                res.err()
                                    .map(|e| pf_custom_client_core::format_concise_error(&e)),
                            ));
                        })
                        .ok();
                }
                UiAction::PickTomlFile => {
                    let tx = self.bg_tx.clone();
                    std::thread::Builder::new()
                        .name("ptfenhanced-toml-picker".into())
                        .spawn(move || {
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("EasyTier TOML", &["toml"])
                                .pick_file()
                            {
                                if let Ok(content) = std::fs::read_to_string(&path) {
                                    let stem = path
                                        .file_stem()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("EasyTierNet")
                                        .to_string();
                                    let _ = tx.send(BgEvent::TomlPicked { stem, content });
                                }
                            }
                        })
                        .ok();
                }
                UiAction::RecordSessions(enabled) => {
                    self.ui_state.record_sessions(&mut self.store, enabled);
                    self.needs_redraw = true;
                }
                UiAction::ExportRecap(source) => {
                    let tx = self.bg_tx.clone();
                    let worker = std::thread::Builder::new().name("recap-picker".into()).spawn(move || {
                        let picker = rfd::FileDialog::new()
                            .add_filter("CSV", &["csv"])
                            .set_file_name("PTFEnhanced.csv");
                        let result = picker.save_file().map(|dest| {
                            dest != source && std::fs::copy(&source, dest).is_ok()
                        });
                        let _ = tx.send(BgEvent::RecapExported(result));
                    });
                    if worker.is_err() {
                        self.ui_state.finish_recap_export(Some(false));
                        self.needs_redraw = true;
                    }
                }
                UiAction::SaveSettings(settings) => {
                    self.easytier
                        .set_keepalive(Duration::from_secs(settings.easytier_keepalive_secs));
                    self.sidebar_hotkey = KeyChord::load(&settings.sidebar_hotkey);
                    self.store.data_mut().settings = settings;
                    let _ = self.store.save();
                }
                UiAction::UpdateLiveStreamPrefs(prefs) => {
                    self.pending_custom
                        .push_back(CustomStreamCommand::SetStreamPolicy(prefs.to_wire_policy()));
                }
                UiAction::SetMouseMode(mode) => {
                    self.pending_custom.push_back(
                        CustomStreamCommand::SetMouseCapture(mode == MouseMode::GameCapture),
                    );
                }
                UiAction::SetTouchMode(_) => {}
                UiAction::SetViewOnly(on) => {
                    self.ui_state.overlay.live_prefs.view_only = on;
                    self.pending_custom
                        .push_back(CustomStreamCommand::SetViewOnly(on));
                }
                UiAction::ToggleFullscreen => {
                    self.pending_custom
                        .push_back(CustomStreamCommand::ToggleFullscreen);
                }
                UiAction::SetFullscreen(on) => {
                    self.pending_custom
                        .push_back(CustomStreamCommand::SetFullscreen(on));
                }
                UiAction::SetClipboardSync(on) => {
                    self.ui_state.overlay.live_prefs.clipboard_sync = on;
                }
                UiAction::SetMicrophone(on) => {
                    self.ui_state.overlay.live_prefs.microphone_enabled = on;
                }
                UiAction::SetStatsHud(mode) => {
                    let tier = match mode {
                        StatsHudMode::Off => StatsVerbosity::Off,
                        StatsHudMode::Compact => StatsVerbosity::Compact,
                        StatsHudMode::Detailed => StatsVerbosity::Detailed,
                    };
                    self.pending_custom
                        .push_back(CustomStreamCommand::SetStatsTier(tier));
                }
                UiAction::ReleaseMouse => {
                    self.ui_state.overlay.sidebar_open = false;
                    self.pending_custom
                        .push_back(CustomStreamCommand::ReleaseMouse);
                }
                UiAction::DisconnectStream => {
                    self.inputs = None;
                    self.ui_state.overlay.sidebar_open = false;
                    self.ui_state.overlay.set_connecting_stage(None);
                    self.pending_custom
                        .push_back(CustomStreamCommand::Disconnect);
                }
                UiAction::SidebarToggled(_)
                | UiAction::CheckAppUpdate
                | UiAction::InstallAppUpdate
                | UiAction::OpenAppReleaseNotes(_)
                | UiAction::OpenAndroidAppInfo
                | UiAction::OpenAndroidAccessibilitySettings
                | UiAction::SetAndroidKeyboardAccess(_)
                | UiAction::ToggleSoftKeyboard
                | UiAction::HideSoftKeyboard => {}
                UiAction::SendChord(vks) => {
                    if self.ui_state.in_stream && !self.ui_state.overlay.live_prefs.view_only {
                        if let Some(inputs) = &self.inputs {
                            inputs.chord(&vks);
                        }
                    }
                }
            }
        }
    }
}

impl Overlay for PtfEnhancedOverlay {
    fn init(&mut self, shared: &SharedDevice) -> Result<()> {
        self.vk_surface = Some(EguiVkSurface::new(shared)?);
        self.clipboard = Some(sdl3::init()?.video()?.clipboard());
        self.needs_redraw = true;
        Ok(())
    }

    fn handle_event(&mut self, event: &sdl3::event::Event) -> bool {
        use sdl3::event::Event;
        use sdl3::keyboard::Mod;

        let active = !self.ui_state.in_stream || self.ui_state.overlay.sidebar_open;
        match event {
            Event::TextInput { text, .. } if active => {
                self.pending_events.push(egui::Event::Text(text.clone()));
                self.needs_redraw = true;
                true
            }
            Event::KeyDown {
                keycode: Some(code),
                keymod,
                repeat,
                ..
            } => {
                let ctrl = keymod.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD);
                let alt = keymod.intersects(Mod::LALTMOD | Mod::RALTMOD);
                let shift = keymod.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD);
                self.modifiers = egui::Modifiers {
                    alt,
                    ctrl,
                    shift,
                    mac_cmd: false,
                    command: ctrl,
                };
                if *repeat && self.held_hotkey == Some(*code) {
                    return true;
                }
                let chord = KeyChord::from_event(*code, *keymod);
                if self.ui_state.in_stream && chord == self.sidebar_hotkey {
                    if !repeat {
                        self.held_hotkey = Some(*code);
                        self.ui_state.overlay.toggle_sidebar();
                        self.needs_redraw = true;
                    }
                    return true;
                }
                if !active {
                    return false;
                }
                if self.text_input_active() {
                    if let Some(event) = self.clipboard.as_ref().and_then(|c| chord.edit(c)) {
                        self.pending_events.push(event);
                        self.needs_redraw = true;
                        return true;
                    }
                }
                if let Some(key) = sdl_key_to_egui(*code) {
                    self.pending_events.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: *repeat,
                        modifiers: self.modifiers,
                    });
                    self.needs_redraw = true;
                }
                true
            }
            Event::KeyUp {
                keycode: Some(code),
                keymod,
                ..
            } => {
                let ctrl = keymod.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD);
                let alt = keymod.intersects(Mod::LALTMOD | Mod::RALTMOD);
                let shift = keymod.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD);
                self.modifiers = egui::Modifiers {
                    alt,
                    ctrl,
                    shift,
                    mac_cmd: false,
                    command: ctrl,
                };
                if self.held_hotkey == Some(*code) {
                    self.held_hotkey = None;
                    return true;
                }
                if !active {
                    return false;
                }
                if let Some(key) = sdl_key_to_egui(*code) {
                    self.pending_events.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: false,
                        repeat: false,
                        modifiers: self.modifiers,
                    });
                    self.needs_redraw = true;
                }
                true
            }
            _ => false,
        }
    }

    fn handle_pointer(&mut self, input: PointerInput) -> bool {
        let scale = self.last_scale.max(0.5);
        let to_pos = |x: f32, y: f32| egui::Pos2::new(x / scale, y / scale);
        let top_bar_h = if self.ui_state.in_stream {
            self.ui_state
                .overlay
                .desktop_top_bar_height(PlatformKind::Desktop)
        } else {
            0.0
        };
        let in_chrome = |pos: egui::Pos2| {
            !self.ui_state.in_stream
                || self.ui_state.overlay.sidebar_open
                || self.ui_state.overlay.connecting_stage.is_some()
                || (top_bar_h > 0.0 && pos.y <= top_bar_h)
                || self
                    .ui_state
                    .overlay
                    .last_dock_rect
                    .is_some_and(|r| r.expand(4.0).contains(pos))
                || self.egui_ctx.is_pointer_over_area()
        };
        match input {
            PointerInput::Move { x, y } => {
                let pos = to_pos(x, y);
                self.pending_events.push(egui::Event::PointerMoved(pos));
                self.needs_redraw = true;
                in_chrome(pos)
            }
            PointerInput::Down {
                x, y, button, ..
            } => {
                let pos = to_pos(x, y);
                let wants = in_chrome(pos);
                if wants {
                    self.pending_events.push(egui::Event::PointerButton {
                        pos,
                        button: match button {
                            PointerButton::Primary => egui::PointerButton::Primary,
                            PointerButton::Secondary => egui::PointerButton::Secondary,
                        },
                        pressed: true,
                        modifiers: self.modifiers,
                    });
                    self.needs_redraw = true;
                }
                wants
            }
            PointerInput::Up { x, y, button } => {
                let pos = to_pos(x, y);
                let wants = in_chrome(pos) || self.egui_ctx.is_using_pointer();
                if wants {
                    self.pending_events.push(egui::Event::PointerButton {
                        pos,
                        button: match button {
                            PointerButton::Primary => egui::PointerButton::Primary,
                            PointerButton::Secondary => egui::PointerButton::Secondary,
                        },
                        pressed: false,
                        modifiers: self.modifiers,
                    });
                    self.needs_redraw = true;
                }
                wants
            }
            PointerInput::Wheel { dy, .. } => {
                let wants = !self.ui_state.in_stream || self.ui_state.overlay.sidebar_open;
                if wants {
                    self.pending_events.push(egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Line,
                        delta: egui::vec2(0.0, dy),
                        modifiers: self.modifiers,
                    });
                    self.needs_redraw = true;
                }
                wants
            }
            PointerInput::Cancel => {
                self.pending_events.push(egui::Event::PointerGone);
                false
            }
        }
    }

    fn take_action(&mut self) -> Option<OverlayAction> {
        self.pending_actions.pop_front()
    }

    fn session_phase(&mut self, phase: SessionPhase) {
        self.needs_redraw = true;
        match phase {
            SessionPhase::Connecting => {
                self.ui_state.in_stream = true;
                self.ui_state
                    .overlay
                    .set_connecting_stage(Some(StreamConnectStage::NegotiatingDisplay));
            }
            SessionPhase::Streaming => {
                self.ui_state.in_stream = true;
                self.ui_state.overlay.sidebar_open = false;
                // The frame queue can reach the presenter before the connection event.
                if self.ui_state.overlay.connecting_stage.is_some() {
                    self.ui_state
                        .overlay
                        .set_connecting_stage(Some(StreamConnectStage::WaitingFirstFrame));
                }
            }
            SessionPhase::Ended(outcome) => {
                self.ui_state.in_stream = false;
                self.held_hotkey = None;
                self.inputs = None;
                self.ui_state.overlay.sidebar_open = false;
                self.ui_state.banner_error = outcome.console_banner(None)
                    .map(|reason| self.ui_state.stream_failure(&reason));
                self.ui_state.overlay.set_connecting_stage(None);
                self.ui_state.route_ended(&self.store, &self.orchestrator);
            }
            SessionPhase::LaunchRefused(message) => {
                self.ui_state.banner_error = Some(message.to_owned());
            }
            SessionPhase::Reconnecting(reason) => {
                self.ui_state.note_stream_interruption();
                self.inputs = None;
                self.held_hotkey = None;
                let overlay = &mut self.ui_state.overlay;
                overlay.sidebar_open = false;
                overlay.set_connecting_stage(Some(StreamConnectStage::EstablishingSession));
                overlay.connecting_notice = Some(reason.to_owned());
            }
            SessionPhase::AwaitingApproval => {}
        }
    }

    fn text_input_active(&self) -> bool {
        (!self.ui_state.in_stream || self.ui_state.overlay.sidebar_open)
            && self.egui_ctx.wants_keyboard_input()
    }

    fn ring_input(&mut self, input: RingInput) {
        if matches!(input, RingInput::Toggle { .. }) && self.ui_state.in_stream {
            self.ui_state.overlay.toggle_sidebar();
            self.needs_redraw = true;
        }
    }

    fn ring_open(&self) -> bool {
        self.ui_state.wants_pointer_release()
    }

    fn take_custom_command(&mut self) -> Option<CustomStreamCommand> {
        if let Some(inputs) = &mut self.inputs {
            self.needs_redraw |= inputs.update(&mut self.ui_state.overlay);
        }
        self.pending_custom.pop_front()
    }

    fn update_live_telemetry(&mut self, snap: &StatsSnapshot) {
        self.ui_state.observe_hud(snap, snap.picture.map(|(width, _)| width));
        self.needs_redraw = true;
    }

    fn first_frame_presented(&mut self) {
        self.ui_state.overlay.set_connecting_stage(None);
        self.needs_redraw = true;
    }

    fn session_connected(
        &mut self,
        client: &Arc<punktfunk_core::client::NativeClient>,
        echo_cancel: bool,
    ) {
        self.ui_state.overlay.host_supports_stream_policy = client.supports_stream_policy();
        self.inputs = Some(Inputs::new(client.clone(), echo_cancel));
        self.needs_redraw = true;
    }

    fn set_fullscreen(&mut self, fullscreen: bool) {
        self.ui_state.overlay.is_fullscreen = fullscreen;
        self.needs_redraw = true;
    }

    fn video_top_inset_dp(&self) -> f32 {
        if self.ui_state.in_stream {
            self.ui_state
                .overlay
                .desktop_top_bar_height(PlatformKind::Desktop)
        } else {
            0.0
        }
    }

    fn frame(&mut self, ctx: &FrameCtx) -> Result<Option<OverlayFrame>> {
        self.easytier.reap_expired();
        self.drain_bg_events();

        if ctx.width == 0 || ctx.height == 0 {
            return Ok(None);
        }
        let scale = ctx.scale.clamp(0.5, 4.0);
        self.last_scale = scale;

        let due_repaint = self
            .next_repaint_at
            .is_some_and(|at| Instant::now() >= at);
        let resized = ctx.width != self.last_width || ctx.height != self.last_height;
        if !self.needs_redraw && !due_repaint && !resized && self.pending_events.is_empty() {
            if let Some(ref cached) = self.cached_frame {
                return Ok(Some(OverlayFrame {
                    image: cached.image,
                    view: cached.view,
                    format: cached.format,
                    width: cached.width,
                    height: cached.height,
                    rects: cached.rects.clone(),
                }));
            }
        }

        let mut raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(ctx.width as f32 / scale, ctx.height as f32 / scale),
            )),
            time: Some(self.start_time.elapsed().as_secs_f64()),
            max_texture_side: Some(4096),
            events: std::mem::take(&mut self.pending_events),
            modifiers: self.modifiers,
            ..Default::default()
        };
        raw_input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(scale);

        let mut raised = Vec::new();
        let data_snapshot = self.store.data().clone();
        let easytier_ref = self.easytier.clone();
        let out = self.egui_ctx.run(raw_input, |c| {
            raised = render_ui(
                c,
                &mut self.ui_state,
                &data_snapshot,
                &|id| easytier_ref.status(id),
                &|id| easytier_ref.telemetry(id),
            );
        });

        if let Some(clipboard) = &self.clipboard {
            write_clipboard(clipboard, &out.platform_output);
        }
        self.execute_actions(raised);
        self.rasterizer.apply_textures(&out.textures_delta);
        let primitives = self.egui_ctx.tessellate(out.shapes, out.pixels_per_point);
        let (pixels, rects) = self
            .rasterizer
            .rasterize(ctx.width, ctx.height, out.pixels_per_point, &primitives);

        self.last_width = ctx.width;
        self.last_height = ctx.height;
        let min_delay = out
            .viewport_output
            .values()
            .map(|v| v.repaint_delay)
            .min()
            .unwrap_or(Duration::MAX);
        self.needs_redraw = min_delay <= Duration::from_millis(50);
        self.next_repaint_at = if min_delay < Duration::from_secs(60) && !self.needs_redraw {
            Some(Instant::now() + min_delay)
        } else {
            None
        };

        if rects.is_empty() {
            self.cached_frame = None;
            return Ok(None);
        }

        let Some(vk_surf) = self.vk_surface.as_mut() else {
            return Ok(None);
        };
        let frame = vk_surf.upload(ctx.width, ctx.height, pixels, rects)?;
        self.cached_frame = Some(OverlayFrame {
            image: frame.image,
            view: frame.view,
            format: frame.format,
            width: frame.width,
            height: frame.height,
            rects: frame.rects.clone(),
        });
        Ok(Some(frame))
    }
}

fn sdl_key_to_egui(code: sdl3::keyboard::Keycode) -> Option<egui::Key> {
    use egui::Key as K;
    use sdl3::keyboard::Keycode as S;
    Some(match code {
        S::Return | S::KpEnter => K::Enter,
        S::Backspace => K::Backspace,
        S::Delete => K::Delete,
        S::Tab => K::Tab,
        S::Escape => K::Escape,
        S::Left => K::ArrowLeft,
        S::Right => K::ArrowRight,
        S::Up => K::ArrowUp,
        S::Down => K::ArrowDown,
        S::Home => K::Home,
        S::End => K::End,
        S::PageUp => K::PageUp,
        S::PageDown => K::PageDown,
        S::Space => K::Space,
        S::A => K::A,
        S::C => K::C,
        S::V => K::V,
        S::X => K::X,
        S::Z => K::Z,
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
