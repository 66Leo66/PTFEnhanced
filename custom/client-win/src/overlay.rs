//! `PtfEnhancedOverlay`: implements `pf_presenter::overlay::Overlay` using `custom/client-ui` + `custom/client-core`.

use crate::input::{KeyChord, write_clipboard};
use crate::inputs::Inputs;
use crate::raster::EguiRasterizer;
use crate::vk_overlay::EguiVkSurface;
use anyhow::Result;
use pf_client_core::settings::StatsVerbosity;
use pf_custom_client_core::{
    AuthErrorKind, ClientStore, ConnectOutcome, ConnectProgress, ConnectTarget, EasyTierManager,
    FailoverOrchestrator, HostAddress, LiveNativeDialer, MouseMode, PortForwardLease,
    StatsHudMode, StreamPrefs,
};
use pf_custom_client_ui::{
    apply_ptfenhanced_theme, fonts, render_ui, AppUiState, ConnectingModalState, PairingCompletion,
    PairingMethod, PairingModalState, PlatformKind, StreamConnectStage, UiAction,
};
use pf_presenter::overlay::{
    CustomStreamCommand, FrameCtx, Overlay, OverlayAction, OverlayFrame, PointerButton,
    PointerInput, RingInput, SessionPhase, SharedDevice,
};
use punktfunk_core::config::Mode;
use punktfunk_core::hud::StatsSnapshot;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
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

/// Resolved stream launch specification handed from `PtfEnhancedOverlay` to `run_browse`'s callback.
#[derive(Clone, Debug)]
pub struct PendingLaunchSpec {
    pub host_name: String,
    pub dial_host: String,
    pub dial_port: u16,
    pub address: HostAddress,
    pub route_label: String,
    pub fp_hex: String,
    pub prefs: StreamPrefs,
    pub wire_mtu_cap: Option<u16>,
    pub easytier_lease: Option<PortForwardLease>,
}

enum BgEvent {
    ConnectProgress(ConnectProgress),
    ConnectReady(PendingLaunchSpec),
    ConnectNeedsAuth {
        view_only_override: Option<bool>,
        host_id: String,
        host_name: String,
        address: HostAddress,
        kind: AuthErrorKind,
        prefer_pin: bool,
        message: String,
        pinned_fp: Option<String>,
        easytier_lease: Option<PortForwardLease>,
    },
    ConnectFailed(String),
    PairFinished(PairingCompletion),
    EasyTierDone(Option<String>),
    TomlPicked {
        stem: String,
        content: String,
    },
}

/// Shared launch mailbox between `PtfEnhancedOverlay` and `main.rs`'s `run_browse` callback.
pub type LaunchMailbox = Arc<Mutex<Option<PendingLaunchSpec>>>;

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
    active_et_lease: Option<PortForwardLease>,
    connect_cancel: Option<Arc<AtomicBool>>,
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
            active_et_lease: None,
            connect_cancel: None,
            bg_tx,
            bg_rx,
            cached_frame: None,
            last_width: 0,
            last_height: 0,
            needs_redraw: true,
            next_repaint_at: None,
        }
    }

    fn drain_bg_events(&mut self) {
        while let Ok(ev) = self.bg_rx.try_recv() {
            self.needs_redraw = true;
            match ev {
                BgEvent::ConnectProgress(p) => {
                    if let Some(modal) = self.ui_state.connecting_modal.as_mut() {
                        if let Some(existing) =
                            modal.steps.iter_mut().find(|s| s.address_id == p.address_id)
                        {
                            *existing = p;
                        } else {
                            modal.steps.push(p);
                        }
                    }
                }
                BgEvent::ConnectReady(spec) => {
                    self.ui_state.connecting_modal = None;
                    self.ui_state.in_stream = true;
                    self.ui_state.overlay.begin_stream(spec.prefs.clone());
                    self.ui_state.overlay.telemetry.host_name = spec.host_name.clone();
                    self.ui_state.overlay.telemetry.route_label = spec.route_label.clone();
                    self.ui_state
                        .overlay
                        .set_connecting_stage(Some(StreamConnectStage::EstablishingSession));
                    self.active_et_lease = spec.easytier_lease.clone();
                    self.pending_custom
                        .push_back(CustomStreamCommand::SetViewOnly(spec.prefs.view_only));
                    let launch = OverlayAction::Launch {
                        addr: spec.dial_host.clone(),
                        port: spec.dial_port,
                        fp_hex: spec.fp_hex.clone(),
                        launch: None,
                        title: spec.host_name.clone(),
                        preset: None,
                        request_access: false,
                        profile: None,
                    };
                    *self.launch_mailbox.lock().unwrap() = Some(spec);
                    self.pending_actions.push_back(launch);
                }
                BgEvent::ConnectNeedsAuth {
                    view_only_override,
                    host_id,
                    host_name,
                    address,
                    kind,
                    prefer_pin,
                    message,
                    pinned_fp,
                    easytier_lease,
                } => {
                    self.ui_state.connecting_modal = None;
                    if let Some(lease) = easytier_lease {
                        self.easytier.release_session(&lease.et_net_id);
                    }
                    let prev_ttl = self
                        .store
                        .host(&host_id)
                        .map(|h| h.last_ttl_choice)
                        .unwrap_or_default();
                    self.ui_state.pairing_modal = Some(PairingModalState {
                        host_id,
                        host_name,
                        address,
                        reason: kind,
                        method: if prefer_pin {
                            PairingMethod::HostPin
                        } else {
                            PairingMethod::MasterPassword
                        },
                        verified_fingerprint: pinned_fp,
                        password_input: String::new(),
                        pin_input: String::new(),
                        reveal_password: false,
                        ttl_choice: prev_ttl,
                        view_only_override,
                        pending: None,
                        error_message: (!message.is_empty()).then_some(message),
                    });
                }
                BgEvent::ConnectFailed(msg) => {
                    self.ui_state.connecting_modal = None;
                    self.ui_state.banner_error = Some(msg);
                }
                BgEvent::PairFinished(done) => {
                    if let Some((host_id, target, view_only_override)) = self
                        .ui_state
                        .finish_pairing(done, &mut self.store.data_mut().hosts)
                    {
                        let _ = self.store.save();
                        self.start_connect(host_id, target, view_only_override);
                    }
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
        let Some(host) = self.store.host(&host_id).cloned() else {
            return;
        };
        let profiles = self.store.data().easytier_profiles.clone();
        let settings = self.store.data().settings.clone();
        let identity = self.store.identity_owned();
        let mut prefs = host.default_stream_prefs.clone();
        if let Some(vo) = view_only_override {
            prefs.view_only = vo;
        }
        let lang = self.ui_state.active_lang;
        let mode_label = match (&target, prefs.view_only) {
            (ConnectTarget::AutoFailover, true) => {
                pf_custom_client_ui::i18n::tr(lang, "Auto Failover · View-Only", "自动故障转移 · 仅观看")
                    .to_string()
            }
            (ConnectTarget::AutoFailover, false) => {
                pf_custom_client_ui::i18n::tr(lang, "Sequential Failover", "自动顺序故障转移")
                    .to_string()
            }
            (ConnectTarget::SpecificAddress(_), true) => {
                pf_custom_client_ui::i18n::tr(lang, "Direct Address · View-Only", "指定地址 · 仅观看")
                    .to_string()
            }
            (ConnectTarget::SpecificAddress(_), false) => {
                pf_custom_client_ui::i18n::tr(lang, "Direct Address Connect", "指定地址连接")
                    .to_string()
            }
        };

        let cancel = Arc::new(AtomicBool::new(false));
        self.connect_cancel = Some(cancel.clone());
        self.ui_state.connecting_modal = Some(ConnectingModalState {
            host_id: host.id.clone(),
            host_name: host.name.clone(),
            mode_label,
            steps: Vec::new(),
        });

        let orch = self.orchestrator.clone();
        let tx = self.bg_tx.clone();
        std::thread::Builder::new()
            .name("ptfenhanced-connect".into())
            .spawn(move || {
                let dialer = LiveNativeDialer;
                let tx_prog = tx.clone();
                let outcome = orch.connect(
                    &dialer,
                    &host,
                    target,
                    &profiles,
                    &prefs,
                    &settings,
                    Mode::exact(1920, 1080, 60_000),
                    punktfunk_core::quic::CODEC_H264
                        | punktfunk_core::quic::CODEC_HEVC
                        | punktfunk_core::quic::CODEC_AV1,
                    (&identity.0, &identity.1),
                    cancel,
                    move |p| {
                        let _ = tx_prog.send(BgEvent::ConnectProgress(p));
                    },
                );
                match outcome {
                    ConnectOutcome::Connected {
                        connection,
                        address,
                        easytier_lease,
                    } => {
                        let fp_hex = hex::encode(connection.host_fingerprint);
                        let (dial_host, dial_port, route_label, wire_mtu_cap) = match &address {
                            HostAddress::Direct { host, port, .. } => {
                                (host.clone(), *port, format!("Direct · {host}"), None)
                            }
                            HostAddress::EasyTier { et_net_id, .. } => {
                                let lease = easytier_lease.as_ref().expect("easytier lease");
                                let net_name = profiles
                                    .iter()
                                    .find(|p| p.id == *et_net_id)
                                    .map(|p| p.name.as_str())
                                    .unwrap_or("EasyTier");
                                (
                                    lease.local_addr.ip().to_string(),
                                    lease.local_addr.port(),
                                    format!("EasyTier · {net_name}"),
                                    Some(settings.clamped_easytier_mtu()),
                                )
                            }
                        };
                        let _ = tx.send(BgEvent::ConnectReady(PendingLaunchSpec {
                            host_name: host.name,
                            dial_host,
                            dial_port,
                            address,
                            route_label,
                            fp_hex,
                            prefs,
                            wire_mtu_cap,
                            easytier_lease,
                        }));
                    }
                    ConnectOutcome::NeedsAuth {
                        address,
                        kind,
                        prefer_pin,
                        message,
                        easytier_lease,
                    } => {
                        let _ = tx.send(BgEvent::ConnectNeedsAuth {
                            view_only_override,
                            host_id: host.id,
                            host_name: host.name,
                            address,
                            kind,
                            prefer_pin,
                            message,
                            pinned_fp: host.pinned_fingerprint,
                            easytier_lease,
                        });
                    }
                    ConnectOutcome::AllFailed { attempts } => {
                        let summary = attempts
                            .into_iter()
                            .map(|(a, r)| format!("• {a}: {r}"))
                            .collect::<Vec<_>>()
                            .join("\n");
                        let _ = tx.send(BgEvent::ConnectFailed(summary));
                    }
                    ConnectOutcome::Cancelled => {}
                }
            })
            .ok();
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
                        pending: None,
                        error_message: None,
                    });
                }
                UiAction::CancelConnect => {
                    if let Some(flag) = self.connect_cancel.take() {
                        flag.store(true, Ordering::SeqCst);
                    }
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
                | UiAction::ToggleSoftKeyboard
                | UiAction::SendSpecialKey(_) => {}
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
                self.ui_state
                    .overlay
                    .set_connecting_stage(Some(StreamConnectStage::WaitingFirstFrame));
            }
            SessionPhase::Ended(_) | SessionPhase::Failed(_) => {
                self.ui_state.in_stream = false;
                self.held_hotkey = None;
                self.inputs = None;
                self.ui_state.overlay.sidebar_open = false;
                self.ui_state.overlay.set_connecting_stage(None);
                if let Some(lease) = self.active_et_lease.take() {
                    self.easytier.release_session(&lease.et_net_id);
                }
                if let SessionPhase::Failed(msg) = phase {
                    self.ui_state.banner_error = Some(msg.to_string());
                }
            }
            SessionPhase::Reconnecting(_) => self.inputs = None,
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
        let t = &mut self.ui_state.overlay.telemetry;
        t.rtt_ms = snap.rtt_us.unwrap_or(0) / 1000;
        t.bitrate_mbps = snap.mbps() as f32;
        t.fps = snap
            .presented_fps()
            .unwrap_or_else(|| snap.received_fps())
            .round() as u32;
        t.loss_pct = snap.lost_pct() as f32;
        let total = snap.received.saturating_add(snap.lost);
        t.fec_pct = if total > 0 {
            ((snap.fec as f32 * 100.0) / total as f32)
                .round()
                .clamp(0.0, 100.0) as u8
        } else {
            0
        };
        t.decode_ms = snap.decode.p50_us as f32 / 1000.0;
        t.codec = snap.codec.clone();
        if let Some((pw, _)) = snap.picture {
            if snap.width > 0 {
                let pct = ((u64::from(pw) * 100) / u64::from(snap.width)).clamp(50, 100) as u8;
                t.drs_scale_pct = pct;
            }
        }
        if snap.presented.unwrap_or(0) > 0 || snap.received > 0 || t.fps > 0 {
            self.ui_state.overlay.set_connecting_stage(None);
        }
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
