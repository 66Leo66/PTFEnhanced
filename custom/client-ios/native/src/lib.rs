//! Unified i(Pad)OS static library: `punktfunk-ffi` C ABI plus PTFEnhanced `egui` + `client-core`.
//!
//! Exports `punktfunk_*` (via `pub use punktfunk_ffi`), Skia-free `punktfunk_console_*` stubs so
//! `PunktfunkKit` links untouched, and `pf_custom_ios_*` emitting `PFG1` GPU draw lists for the
//! Swift Metal overlay (`EguiMetalView`).

pub use punktfunk_ffi;

mod console_stubs;

use egui::{
    Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, TouchDeviceId, TouchId, TouchPhase, Vec2,
    ViewportId,
};
use pf_custom_client_core::{
    AuthErrorKind, ClientStore, ConnectOutcome, ConnectProgress, ConnectTarget,
    CredentialTtlChoice, EasyTierManager, FailoverOrchestrator, HostAddress, LiveNativeDialer,
    MouseMode, PortForwardLease, ResolutionPref, StatsHudMode, StreamPrefs,
};
use pf_custom_client_ui::pfg1::{
    compute_repaint_delay_ms, encode_packet, TextureMirror, FLAG_IN_STREAM, FLAG_SIDEBAR_OPEN,
    FLAG_WANTS_KEYBOARD, PFG1_MAGIC,
};
use pf_custom_client_ui::{
    apply_mobile_metrics, apply_ptfenhanced_theme, fonts, render_ui, AppUiState,
    ConnectingModalState, DockEdge, PairingMethod, PairingModalState, PlatformKind, SafeInsets,
    SpecialKeyCombo, StreamConnectStage, StreamHudTelemetry, UiAction,
};
use punktfunk_core::config::Mode;
use serde::Serialize;
use std::ffi::{c_char, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Re-export PFG1 magic for tests and FFI sanity checks.
pub const IOS_PACKET_MAGIC: u32 = PFG1_MAGIC;

/// Serializable action bridge from Rust `custom/client-ui` to Swift `StreamSessionCoordinator`.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IosUiBridgeAction {
    LaunchStream {
        host_name: String,
        route_label: String,
        dial_host: String,
        dial_port: u16,
        fp_hex: String,
        cert_pem: String,
        key_pem: String,
        device_name: String,
        bitrate_kbps: u32,
        max_fps: u32,
        scale_pct: u8,
        bandwidth_mode: u8,
        target_kbps: u32,
        hevc_444: bool,
        game_capture: bool,
        touch_mode: &'static str,
        view_only: bool,
        host_screen: String,
        req_width: u32,
        req_height: u32,
        clipboard_sync: bool,
        mic_enabled: bool,
        stats_hud: &'static str,
        wire_mtu_cap: u16,
    },
    PickTomlFile,
    ToggleSoftKeyboard,
    SidebarToggled {
        open: bool,
    },
    SendSpecialKey {
        combo: &'static str,
    },
    UpdateStreamPolicy {
        max_fps: u32,
        scale_pct: u8,
        bandwidth_mode: u8,
        target_kbps: u32,
    },
    SetMouseMode {
        game_capture: bool,
    },
    SetTouchMode {
        touch_mode: &'static str,
    },
    SetViewOnly {
        enabled: bool,
    },
    SetClipboard {
        enabled: bool,
    },
    SetMic {
        enabled: bool,
    },
    SetStatsHud {
        tier: &'static str,
    },
    Disconnect,
}

enum BgEvent {
    ConnectProgress(ConnectProgress),
    ConnectReady {
        host_name: String,
        route_label: String,
        dial_host: String,
        dial_port: u16,
        fp_hex: String,
        prefs: StreamPrefs,
        wire_mtu_cap: u16,
        easytier_lease: Option<PortForwardLease>,
    },
    ConnectNeedsAuth {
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
    PairSucceeded {
        host_id: String,
        address: HostAddress,
        fp_hex: String,
        expires_unix: Option<i64>,
        ttl: CredentialTtlChoice,
    },
    PairFailed(String),
    EasyTierDone(Option<String>),
}

/// Complete iOS custom UI + EasyTier + failover runtime held behind the C ABI singleton.
pub struct IosCustomRuntime {
    store: ClientStore,
    easytier: Arc<EasyTierManager>,
    orchestrator: Arc<FailoverOrchestrator>,
    egui_ctx: egui::Context,
    ui_state: AppUiState,
    start_time: Instant,
    pending_events: Vec<egui::Event>,
    pending_bridge_actions: Vec<IosUiBridgeAction>,
    textures: TextureMirror,
    force_reupload_textures: bool,
    bg_tx: mpsc::Sender<BgEvent>,
    bg_rx: mpsc::Receiver<BgEvent>,
    connect_cancel: Option<Arc<AtomicBool>>,
    active_et_lease: Option<PortForwardLease>,
    last_screen_pt: (f32, f32),
}

impl IosCustomRuntime {
    pub fn open(
        config_dir: PathBuf,
        default_device_name: Option<&str>,
        system_locale: Option<&str>,
        cjk_font_bytes: Option<Vec<u8>>,
    ) -> anyhow::Result<Self> {
        let store = ClientStore::open_with_device_name(config_dir, default_device_name)?;
        let keepalive = Duration::from_secs(store.data().settings.easytier_keepalive_secs);
        let easytier = Arc::new(EasyTierManager::embedded(keepalive));
        let orchestrator = Arc::new(FailoverOrchestrator::new(easytier.clone()));

        let egui_ctx = egui::Context::default();
        apply_ptfenhanced_theme(&egui_ctx);
        apply_mobile_metrics(&egui_ctx);
        fonts::install_fonts(&egui_ctx, cjk_font_bytes);

        let mut ui_state = AppUiState::new(PlatformKind::Ios);
        ui_state.system_locale = system_locale
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let (bg_tx, bg_rx) = mpsc::channel();

        Ok(Self {
            store,
            easytier,
            orchestrator,
            egui_ctx,
            ui_state,
            start_time: Instant::now(),
            pending_events: Vec::new(),
            pending_bridge_actions: Vec::new(),
            textures: TextureMirror::default(),
            force_reupload_textures: true,
            bg_tx,
            bg_rx,
            connect_cancel: None,
            active_et_lease: None,
            last_screen_pt: (1024.0, 768.0),
        })
    }

    pub fn on_surface_created(&mut self) {
        self.force_reupload_textures = true;
    }

    pub fn set_safe_insets(&mut self, top: f32, bottom: f32, left: f32, right: f32) {
        self.ui_state.safe_insets = SafeInsets {
            top: top.max(0.0),
            bottom: bottom.max(0.0),
            left: left.max(0.0),
            right: right.max(0.0),
        };
    }

    pub fn set_stream_stage(&mut self, stage_code: u8) {
        self.ui_state
            .overlay
            .set_connecting_stage(StreamConnectStage::from_code(stage_code));
    }

    pub fn set_host_supports_stream_policy(&mut self, supported: bool) {
        self.ui_state.overlay.host_supports_stream_policy = supported;
    }

    /// True if a touch or physical mouse event at `(x_pt, y_pt)` belongs to `egui` rather than
    /// the underlying video stream.
    pub fn overlay_consumes_pointer(&self, x_pt: f32, y_pt: f32, is_mouse: bool) -> bool {
        if !self.ui_state.in_stream {
            return true;
        }
        if self.ui_state.overlay.connecting_stage.is_some() {
            return true;
        }
        let pos = Pos2::new(x_pt, y_pt);
        if self.ui_state.overlay.sidebar_open {
            if is_mouse {
                return self
                    .ui_state
                    .overlay
                    .last_sidebar_rect
                    .is_some_and(|r| r.contains(pos));
            }
            return true;
        }
        let halo = if is_mouse { 4.0 } else { 12.0 };
        if let Some(rect) = self.ui_state.overlay.last_dock_rect {
            return rect.expand(halo).contains(pos);
        }
        let (sw, sh) = self.last_screen_pt;
        let insets = self.ui_state.safe_insets;
        let pill_w = 78.0;
        let pill_h = 38.0;
        let edge_pad = 10.0;
        let min_y = (32.0 + insets.top).max(16.0);
        let max_y = (sh - pill_h - 32.0 - insets.bottom).max(min_y);
        let py = (sh * self.ui_state.overlay.dock_y_ratio).clamp(min_y, max_y);
        let px = match self.ui_state.overlay.dock_edge {
            DockEdge::Left => edge_pad + insets.left,
            DockEdge::Right => (sw - pill_w - edge_pad - insets.right).max(edge_pad),
        };
        x_pt >= px - halo
            && x_pt <= px + pill_w + halo
            && y_pt >= py - halo
            && y_pt <= py + pill_h + halo
    }

    pub fn push_touch(
        &mut self,
        touch_id: u64,
        phase_code: i32,
        is_primary: bool,
        x_pt: f32,
        y_pt: f32,
    ) {
        let pos = Pos2::new(x_pt, y_pt);
        let id = TouchId(touch_id);
        let device_id = TouchDeviceId(0);
        let phase = match phase_code {
            0 => TouchPhase::Start,
            1 => TouchPhase::Move,
            2 => TouchPhase::End,
            3 => TouchPhase::Cancel,
            _ => return,
        };
        self.pending_events.push(egui::Event::Touch {
            device_id,
            id,
            phase,
            pos,
            force: None,
        });
        if is_primary {
            match phase {
                TouchPhase::Start => {
                    self.pending_events.push(egui::Event::PointerMoved(pos));
                    self.pending_events.push(egui::Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    });
                }
                TouchPhase::Move => {
                    self.pending_events.push(egui::Event::PointerMoved(pos));
                }
                TouchPhase::End | TouchPhase::Cancel => {
                    self.pending_events.push(egui::Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed: false,
                        modifiers: Modifiers::NONE,
                    });
                    self.pending_events.push(egui::Event::PointerGone);
                }
            }
        }
    }

    pub fn push_pointer_move(&mut self, x_pt: f32, y_pt: f32) {
        self.pending_events
            .push(egui::Event::PointerMoved(Pos2::new(x_pt, y_pt)));
    }

    pub fn push_pointer_button(&mut self, button_code: i32, pressed: bool, x_pt: f32, y_pt: f32) {
        let button = match button_code {
            0 => PointerButton::Primary,
            1 => PointerButton::Secondary,
            2 => PointerButton::Middle,
            _ => return,
        };
        let pos = Pos2::new(x_pt, y_pt);
        self.pending_events.push(egui::Event::PointerMoved(pos));
        self.pending_events.push(egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }

    pub fn push_scroll(&mut self, dx_pt: f32, dy_pt: f32) {
        self.pending_events.push(egui::Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: Vec2::new(dx_pt, dy_pt),
            modifiers: Modifiers::NONE,
        });
    }

    pub fn push_text(&mut self, text: String) {
        if !text.is_empty() {
            self.pending_events.push(egui::Event::Text(text));
        }
    }

    pub fn push_key(&mut self, key_code: i32, pressed: bool) {
        let Some(key) = ios_keycode_to_egui(key_code) else {
            return;
        };
        self.pending_events.push(egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
    }

    pub fn import_toml(&mut self, stem: &str, content: String) {
        self.ui_state.apply_imported_toml(stem, content);
    }

    pub fn set_in_stream(&mut self, in_stream: bool, host_name: &str, route_label: &str) {
        self.ui_state.in_stream = in_stream;
        self.ui_state.overlay.sidebar_open = false;
        if !host_name.is_empty() {
            self.ui_state.overlay.telemetry.host_name = host_name.to_string();
        }
        if !route_label.is_empty() {
            self.ui_state.overlay.telemetry.route_label = route_label.to_string();
        }
        if !in_stream {
            self.ui_state.overlay.set_connecting_stage(None);
            if let Some(lease) = self.active_et_lease.take() {
                self.easytier.release_session(&lease.et_net_id);
            }
        }
    }

    pub fn on_stream_ended(&mut self, error_msg: &str) {
        self.set_in_stream(false, "", "");
        if !error_msg.trim().is_empty() {
            self.ui_state.banner_error = Some(error_msg.trim().to_string());
        }
    }

    pub fn update_telemetry(&mut self, t: StreamHudTelemetry) {
        if t.fps > 0 {
            self.ui_state.overlay.set_connecting_stage(None);
        }
        self.ui_state.overlay.telemetry = t;
    }

    pub fn toggle_sidebar(&mut self) -> bool {
        let open = self.ui_state.overlay.toggle_sidebar();
        self.pending_bridge_actions
            .push(IosUiBridgeAction::SidebarToggled { open });
        open
    }

    fn drain_bg_events(&mut self) {
        while let Ok(ev) = self.bg_rx.try_recv() {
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
                BgEvent::ConnectReady {
                    host_name,
                    route_label,
                    dial_host,
                    dial_port,
                    fp_hex,
                    prefs,
                    wire_mtu_cap,
                    easytier_lease,
                } => {
                    self.ui_state.connecting_modal = None;
                    self.ui_state.banner_error = None;
                    self.ui_state.in_stream = true;
                    self.ui_state.overlay.sidebar_open = false;
                    self.ui_state.overlay.live_prefs = prefs.clone();
                    self.ui_state.overlay.telemetry.host_name = host_name.clone();
                    self.ui_state.overlay.telemetry.route_label = route_label.clone();
                    self.ui_state
                        .overlay
                        .set_connecting_stage(Some(StreamConnectStage::EstablishingSession));
                    self.active_et_lease = easytier_lease;

                    let (cert_pem, key_pem) = self.store.identity_owned();
                    let wire_policy = prefs.to_wire_policy();
                    let (req_width, req_height) = match prefs.resolution {
                        ResolutionPref::Native => (0, 0),
                        ResolutionPref::Custom { width, height } => (width, height),
                    };
                    self.pending_bridge_actions
                        .push(IosUiBridgeAction::LaunchStream {
                            host_name,
                            route_label,
                            dial_host,
                            dial_port,
                            fp_hex,
                            cert_pem,
                            key_pem,
                            device_name: self.store.data().settings.device_name.clone(),
                            bitrate_kbps: prefs.initial_bitrate_kbps(),
                            max_fps: wire_policy.max_fps,
                            scale_pct: wire_policy.scale_pct,
                            bandwidth_mode: wire_policy.bandwidth_mode,
                            target_kbps: wire_policy.target_kbps,
                            hevc_444: prefs.hevc_444,
                            game_capture: prefs.mouse_mode == MouseMode::GameCapture,
                            touch_mode: prefs.touch_mode.as_wire_str(),
                            view_only: prefs.view_only,
                            host_screen: prefs.display_mode.to_host_screen_wish(),
                            req_width,
                            req_height,
                            clipboard_sync: prefs.clipboard_sync,
                            mic_enabled: prefs.microphone_enabled,
                            stats_hud: match prefs.stats_hud {
                                StatsHudMode::Off => "off",
                                StatsHudMode::Compact => "compact",
                                StatsHudMode::Detailed => "detailed",
                            },
                            wire_mtu_cap,
                        });
                }
                BgEvent::ConnectNeedsAuth {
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
                        submitting: false,
                        error_message: if message.is_empty() {
                            None
                        } else {
                            Some(message)
                        },
                    });
                }
                BgEvent::ConnectFailed(msg) => {
                    self.ui_state.connecting_modal = None;
                    self.ui_state.banner_error = Some(msg);
                }
                BgEvent::PairSucceeded {
                    host_id,
                    address,
                    fp_hex,
                    expires_unix,
                    ttl,
                } => {
                    self.ui_state.pairing_modal = None;
                    if let Some(h) = self.store.host_mut(&host_id) {
                        h.pinned_fingerprint = Some(fp_hex);
                        h.credential_expires_at = expires_unix;
                        h.last_ttl_choice = ttl;
                        let _ = self.store.save();
                    }
                    self.start_connect(
                        host_id,
                        ConnectTarget::SpecificAddress(address.id().to_string()),
                        None,
                    );
                }
                BgEvent::PairFailed(err) => {
                    if let Some(modal) = self.ui_state.pairing_modal.as_mut() {
                        modal.submitting = false;
                        modal.error_message = Some(err);
                    }
                }
                BgEvent::EasyTierDone(err) => {
                    if let Some(msg) = err {
                        self.ui_state.banner_error = Some(msg);
                    }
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
            (ConnectTarget::AutoFailover, true) => pf_custom_client_ui::i18n::tr(
                lang,
                "Auto Failover · View-Only",
                "自动故障转移 · 仅观看",
            )
            .to_string(),
            (ConnectTarget::AutoFailover, false) => {
                pf_custom_client_ui::i18n::tr(lang, "Sequential Failover", "自动顺序故障转移")
                    .to_string()
            }
            (ConnectTarget::SpecificAddress(_), true) => pf_custom_client_ui::i18n::tr(
                lang,
                "Direct Address · View-Only",
                "指定地址 · 仅观看",
            )
            .to_string(),
            (ConnectTarget::SpecificAddress(_), false) => {
                pf_custom_client_ui::i18n::tr(lang, "Direct Address Connect", "指定地址连接")
                    .to_string()
            }
        };

        let cancel = Arc::new(AtomicBool::new(false));
        self.connect_cancel = Some(cancel.clone());
        self.ui_state.banner_error = None;
        self.ui_state.connecting_modal = Some(ConnectingModalState {
            host_id: host.id.clone(),
            host_name: host.name.clone(),
            mode_label,
            steps: Vec::new(),
        });

        let orch = self.orchestrator.clone();
        let tx = self.bg_tx.clone();
        std::thread::Builder::new()
            .name("ptfenhanced-ios-connect".into())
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
                    punktfunk_core::quic::CODEC_H264 | punktfunk_core::quic::CODEC_HEVC,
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
                        let fp_hex: String = connection
                            .host_fingerprint
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect();
                        let (dial_host, dial_port, route_label, wire_mtu_cap) = match &address {
                            HostAddress::Direct { host, port, .. } => {
                                (host.clone(), *port, format!("Direct · {host}"), 0)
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
                                    settings.clamped_easytier_mtu(),
                                )
                            }
                        };
                        let _ = tx.send(BgEvent::ConnectReady {
                            host_name: host.name,
                            route_label,
                            dial_host,
                            dial_port,
                            fp_hex,
                            prefs,
                            wire_mtu_cap,
                            easytier_lease,
                        });
                    }
                    ConnectOutcome::NeedsAuth {
                        address,
                        kind,
                        prefer_pin,
                        message,
                        easytier_lease,
                    } => {
                        let _ = tx.send(BgEvent::ConnectNeedsAuth {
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

    /// Run one `egui` pass and return a `PFG1` binary draw-list packet for `EguiMetalView`.
    pub fn render_frame(
        &mut self,
        width_px: u32,
        height_px: u32,
        scale: f32,
        max_texture_side: u32,
    ) -> Vec<u8> {
        self.easytier.reap_expired();
        self.drain_bg_events();

        let scale = scale.clamp(1.0, 4.0);
        let max_tex = max_texture_side.clamp(2048, 8192) as usize;
        let screen_w = width_px as f32 / scale;
        let screen_h = height_px as f32 / scale;
        self.last_screen_pt = (screen_w, screen_h);

        let mut raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(screen_w, screen_h),
            )),
            time: Some(self.start_time.elapsed().as_secs_f64()),
            max_texture_side: Some(max_tex),
            events: std::mem::take(&mut self.pending_events),
            ..Default::default()
        };
        raw_input
            .viewports
            .entry(ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(scale);

        let mut raised = Vec::new();
        let et_ref = self.easytier.clone();
        let status_fn = |id: &str| et_ref.status(id);
        let tel_ref = self.easytier.clone();
        let tel_fn = |id: &str| tel_ref.telemetry(id);

        let out = self.egui_ctx.run(raw_input, |ctx| {
            raised = render_ui(
                ctx,
                &mut self.ui_state,
                self.store.data(),
                &status_fn,
                &tel_fn,
            );
        });

        let mut bridge_actions = std::mem::take(&mut self.pending_bridge_actions);
        bridge_actions.extend(self.process_actions(raised));
        let actions_json = serde_json::to_string(&bridge_actions).unwrap_or_else(|_| "[]".into());

        let mut delta_uploads = self.textures.apply(&out.textures_delta);
        if self.force_reupload_textures {
            self.force_reupload_textures = false;
            delta_uploads = self.textures.snapshot_all();
        }

        let mut repaint_delay_ms = compute_repaint_delay_ms(&out);
        let bg_busy = self.ui_state.connecting_modal.is_some()
            || self.ui_state.overlay.connecting_stage.is_some()
            || self
                .ui_state
                .pairing_modal
                .as_ref()
                .is_some_and(|m| m.submitting);
        if bg_busy {
            repaint_delay_ms = if repaint_delay_ms < 0 {
                50
            } else {
                repaint_delay_ms.min(50)
            };
        }

        let prims = self.egui_ctx.tessellate(out.shapes, out.pixels_per_point);

        let mut flags = 0u32;
        if self.egui_ctx.wants_keyboard_input() {
            flags |= FLAG_WANTS_KEYBOARD;
        }
        if self.ui_state.in_stream {
            flags |= FLAG_IN_STREAM;
        }
        if self.ui_state.overlay.sidebar_open {
            flags |= FLAG_SIDEBAR_OPEN;
        }

        encode_packet(
            repaint_delay_ms,
            flags,
            out.pixels_per_point,
            &delta_uploads,
            &out.textures_delta.free,
            &prims,
            actions_json.as_bytes(),
        )
    }

    fn process_actions(&mut self, raised: Vec<UiAction>) -> Vec<IosUiBridgeAction> {
        let mut bridge_actions = Vec::new();
        for act in raised {
            match act {
                UiAction::AddHost(h) | UiAction::SaveHost(h) => {
                    let _ = self.store.upsert_host(h);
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
                UiAction::SaveEasyTierProfile(p) => {
                    let was_manual_warm = matches!(
                        self.easytier.status(&p.id),
                        pf_custom_client_core::EasyTierStatus::ManualWarm
                    );
                    self.easytier.stop_profile(&p.id);
                    let saved = p.clone();
                    if let Err(e) = self.store.upsert_easytier_profile(p) {
                        self.ui_state.banner_error =
                            Some(pf_custom_client_core::format_concise_error(&e));
                    } else if was_manual_warm {
                        let et = self.easytier.clone();
                        let tx = self.bg_tx.clone();
                        std::thread::Builder::new()
                            .name("ptfenhanced-ios-et-rewarm".into())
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
                            .name("ptfenhanced-ios-et-warmup".into())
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
                        .name("ptfenhanced-ios-et-p2p".into())
                        .spawn(move || {
                            let res = et.trigger_p2p(&profile_id, parsed_ip);
                            let _ = tx.send(BgEvent::EasyTierDone(
                                res.err()
                                    .map(|e| pf_custom_client_core::format_concise_error(&e)),
                            ));
                        })
                        .ok();
                }
                UiAction::SaveSettings(s) => {
                    self.easytier
                        .set_keepalive(Duration::from_secs(s.easytier_keepalive_secs));
                    self.store.data_mut().settings = s;
                    let _ = self.store.save();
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
                    if let Some(host) = self.store.host(&host_id).cloned() {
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
                            submitting: false,
                            error_message: None,
                        });
                    }
                }
                UiAction::CancelConnect => {
                    if let Some(flag) = self.connect_cancel.take() {
                        flag.store(true, Ordering::SeqCst);
                    }
                }
                UiAction::SubmitMasterPair {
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
                        .name("ptfenhanced-ios-pair".into())
                        .spawn(move || {
                            match orch.pair_with_master_password(
                                &mut host,
                                &address,
                                &profiles,
                                (&identity.0, &identity.1),
                                &password,
                                &device_name,
                                ttl_choice,
                                Duration::from_secs(12),
                            ) {
                                Ok(info) => {
                                    let _ = tx.send(BgEvent::PairSucceeded {
                                        host_id,
                                        address,
                                        fp_hex: info.host_fingerprint_hex,
                                        expires_unix: info.expires_unix,
                                        ttl: ttl_choice,
                                    });
                                }
                                Err(e) => {
                                    let _ = tx.send(BgEvent::PairFailed(
                                        pf_custom_client_core::format_concise_error(&e),
                                    ));
                                }
                            }
                        })
                        .ok();
                }
                UiAction::SubmitPinPair {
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
                        .name("ptfenhanced-ios-pin-pair".into())
                        .spawn(move || {
                            match orch.pair_with_pin(
                                &mut host,
                                &address,
                                &profiles,
                                (&identity.0, &identity.1),
                                &pin,
                                &device_name,
                                Duration::from_secs(15),
                            ) {
                                Ok(info) => {
                                    let _ = tx.send(BgEvent::PairSucceeded {
                                        host_id,
                                        address,
                                        fp_hex: info.host_fingerprint_hex,
                                        expires_unix: None,
                                        ttl: prev_ttl,
                                    });
                                }
                                Err(e) => {
                                    let _ = tx.send(BgEvent::PairFailed(
                                        pf_custom_client_core::format_concise_error(&e),
                                    ));
                                }
                            }
                        })
                        .ok();
                }
                UiAction::PickTomlFile => bridge_actions.push(IosUiBridgeAction::PickTomlFile),
                UiAction::ToggleSoftKeyboard => {
                    bridge_actions.push(IosUiBridgeAction::ToggleSoftKeyboard);
                }
                UiAction::SidebarToggled(open) => {
                    bridge_actions.push(IosUiBridgeAction::SidebarToggled { open });
                }
                UiAction::SendSpecialKey(combo) => {
                    bridge_actions.push(IosUiBridgeAction::SendSpecialKey {
                        combo: match combo {
                            SpecialKeyCombo::Esc => "esc",
                            SpecialKeyCombo::Win => "win",
                            SpecialKeyCombo::AltTab => "alt_tab",
                            SpecialKeyCombo::CtrlAltDel => "ctrl_alt_del",
                        },
                    });
                }
                UiAction::UpdateLiveStreamPrefs(prefs) => {
                    let p = prefs.to_wire_policy();
                    bridge_actions.push(IosUiBridgeAction::UpdateStreamPolicy {
                        max_fps: p.max_fps,
                        scale_pct: p.scale_pct,
                        bandwidth_mode: p.bandwidth_mode,
                        target_kbps: p.target_kbps,
                    });
                }
                UiAction::SetMouseMode(m) => {
                    bridge_actions.push(IosUiBridgeAction::SetMouseMode {
                        game_capture: m == MouseMode::GameCapture,
                    });
                }
                UiAction::SetTouchMode(tm) => {
                    self.ui_state.overlay.live_prefs.touch_mode = tm;
                    bridge_actions.push(IosUiBridgeAction::SetTouchMode {
                        touch_mode: tm.as_wire_str(),
                    });
                }
                UiAction::SetViewOnly(enabled) => {
                    self.ui_state.overlay.live_prefs.view_only = enabled;
                    bridge_actions.push(IosUiBridgeAction::SetViewOnly { enabled });
                }
                UiAction::SetClipboardSync(enabled) => {
                    bridge_actions.push(IosUiBridgeAction::SetClipboard { enabled });
                }
                UiAction::SetMicrophone(enabled) => {
                    bridge_actions.push(IosUiBridgeAction::SetMic { enabled });
                }
                UiAction::SetStatsHud(mode) => {
                    bridge_actions.push(IosUiBridgeAction::SetStatsHud {
                        tier: match mode {
                            StatsHudMode::Off => "off",
                            StatsHudMode::Compact => "compact",
                            StatsHudMode::Detailed => "detailed",
                        },
                    });
                }
                UiAction::DisconnectStream => {
                    self.set_in_stream(false, "", "");
                    bridge_actions.push(IosUiBridgeAction::Disconnect);
                }
                UiAction::CheckAppUpdate
                | UiAction::InstallAppUpdate
                | UiAction::OpenAppReleaseNotes(_)
                | UiAction::OpenAndroidAppInfo
                | UiAction::OpenAndroidAccessibilitySettings
                | UiAction::ReleaseMouse
                | UiAction::ToggleFullscreen
                | UiAction::SetFullscreen(_) => {}
            }
        }
        bridge_actions
    }
}

fn ios_keycode_to_egui(code: i32) -> Option<Key> {
    Some(match code {
        1 => Key::ArrowUp,
        2 => Key::ArrowDown,
        3 => Key::ArrowLeft,
        4 => Key::ArrowRight,
        5 => Key::Tab,
        6 => Key::Enter,
        7 => Key::Backspace,
        8 => Key::Escape,
        9 => Key::Delete,
        10 => Key::Home,
        11 => Key::End,
        _ => return None,
    })
}

static RUNTIME: OnceLock<Mutex<Option<IosCustomRuntime>>> = OnceLock::new();

fn with_runtime<R>(f: impl FnOnce(&mut IosCustomRuntime) -> R) -> Option<R> {
    let lock = RUNTIME.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_mut().map(f)
}

unsafe fn opt_str<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: caller provides a valid NUL-terminated C string or NULL.
    unsafe { CStr::from_ptr(ptr) }.to_str().ok()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pf_custom_ios_init(
    config_dir: *const c_char,
    device_name: *const c_char,
    locale: *const c_char,
    cjk_font_bytes: *const u8,
    cjk_font_len: usize,
) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: C string arguments are NULL or NUL-terminated UTF-8.
        let Some(dir) = (unsafe { opt_str(config_dir) }) else {
            return false;
        };
        let dev = unsafe { opt_str(device_name) };
        let loc = unsafe { opt_str(locale) };
        let font = if !cjk_font_bytes.is_null() && cjk_font_len > 0 {
            // SAFETY: caller guarantees `cjk_font_bytes` is readable for `cjk_font_len` bytes.
            Some(unsafe { std::slice::from_raw_parts(cjk_font_bytes, cjk_font_len) }.to_vec())
        } else {
            None
        };
        match IosCustomRuntime::open(PathBuf::from(dir), dev, loc, font) {
            Ok(rt) => {
                let lock = RUNTIME.get_or_init(|| Mutex::new(None));
                let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                *guard = Some(rt);
                true
            }
            Err(e) => {
                tracing::error!(error = %e, "initialize iOS custom runtime");
                false
            }
        }
    }))
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub extern "C" fn pf_custom_ios_on_surface_created() {
    let _ = catch_unwind(|| {
        with_runtime(|rt| rt.on_surface_created());
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn pf_custom_ios_set_safe_insets(top: f32, bottom: f32, left: f32, right: f32) {
    let _ = catch_unwind(|| {
        with_runtime(|rt| rt.set_safe_insets(top, bottom, left, right));
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn pf_custom_ios_overlay_consumes_pointer(
    x_pt: f32,
    y_pt: f32,
    is_mouse: bool,
) -> bool {
    catch_unwind(|| {
        with_runtime(|rt| rt.overlay_consumes_pointer(x_pt, y_pt, is_mouse)).unwrap_or(false)
    })
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub extern "C" fn pf_custom_ios_push_touch(
    touch_id: u64,
    phase: i32,
    is_primary: bool,
    x_pt: f32,
    y_pt: f32,
) {
    let _ = catch_unwind(|| {
        with_runtime(|rt| rt.push_touch(touch_id, phase, is_primary, x_pt, y_pt));
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn pf_custom_ios_push_pointer_move(x_pt: f32, y_pt: f32) {
    let _ = catch_unwind(|| {
        with_runtime(|rt| rt.push_pointer_move(x_pt, y_pt));
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn pf_custom_ios_push_pointer_button(
    button: i32,
    pressed: bool,
    x_pt: f32,
    y_pt: f32,
) {
    let _ = catch_unwind(|| {
        with_runtime(|rt| rt.push_pointer_button(button, pressed, x_pt, y_pt));
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn pf_custom_ios_push_scroll(dx_pt: f32, dy_pt: f32) {
    let _ = catch_unwind(|| {
        with_runtime(|rt| rt.push_scroll(dx_pt, dy_pt));
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pf_custom_ios_push_text(utf8: *const c_char) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller provides NULL or NUL-terminated UTF-8.
        if let Some(s) = unsafe { opt_str(utf8) } {
            with_runtime(|rt| rt.push_text(s.to_string()));
        }
    }));
}

#[unsafe(no_mangle)]
pub extern "C" fn pf_custom_ios_push_key(key_code: i32, pressed: bool) {
    let _ = catch_unwind(|| {
        with_runtime(|rt| rt.push_key(key_code, pressed));
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pf_custom_ios_import_toml(stem: *const c_char, content: *const c_char) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller provides NULL or NUL-terminated UTF-8.
        let stem = unsafe { opt_str(stem) }.unwrap_or("imported");
        if let Some(body) = unsafe { opt_str(content) } {
            with_runtime(|rt| rt.import_toml(stem, body.to_string()));
        }
    }));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pf_custom_ios_set_in_stream(
    in_stream: bool,
    host_name: *const c_char,
    route_label: *const c_char,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller provides NULL or NUL-terminated UTF-8.
        let host = unsafe { opt_str(host_name) }.unwrap_or("");
        let route = unsafe { opt_str(route_label) }.unwrap_or("");
        with_runtime(|rt| rt.set_in_stream(in_stream, host, route));
    }));
}

#[unsafe(no_mangle)]
pub extern "C" fn pf_custom_ios_set_stream_stage(stage_code: u8) {
    let _ = catch_unwind(|| {
        with_runtime(|rt| rt.set_stream_stage(stage_code));
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn pf_custom_ios_set_host_supports_stream_policy(supported: bool) {
    let _ = catch_unwind(|| {
        with_runtime(|rt| rt.set_host_supports_stream_policy(supported));
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pf_custom_ios_on_stream_ended(error_msg: *const c_char) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller provides NULL or NUL-terminated UTF-8.
        let msg = unsafe { opt_str(error_msg) }.unwrap_or("");
        with_runtime(|rt| rt.on_stream_ended(msg));
    }));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pf_custom_ios_update_telemetry(
    host_name: *const c_char,
    route_label: *const c_char,
    rtt_ms: u32,
    bitrate_mbps: f32,
    fps: u32,
    drs_scale_pct: u8,
    loss_pct: f32,
    fec_pct: u8,
    decode_ms: f32,
    codec: *const c_char,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: caller provides NULL or NUL-terminated UTF-8.
        let host = unsafe { opt_str(host_name) }.unwrap_or("").to_string();
        let route = unsafe { opt_str(route_label) }.unwrap_or("").to_string();
        let codec = unsafe { opt_str(codec) }.unwrap_or("").to_string();
        with_runtime(|rt| {
            rt.update_telemetry(StreamHudTelemetry {
                host_name: host,
                route_label: route,
                rtt_ms,
                bitrate_mbps,
                fps,
                drs_scale_pct,
                loss_pct,
                fec_pct,
                decode_ms,
                codec,
            });
        });
    }));
}

#[unsafe(no_mangle)]
pub extern "C" fn pf_custom_ios_toggle_sidebar() -> bool {
    catch_unwind(|| with_runtime(|rt| rt.toggle_sidebar()).unwrap_or(false)).unwrap_or(false)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pf_custom_ios_render_frame(
    width_px: u32,
    height_px: u32,
    scale: f32,
    max_texture_side: u32,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
) -> bool {
    if out_ptr.is_null() || out_len.is_null() {
        return false;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let Some(pkt) = with_runtime(|rt| rt.render_frame(width_px, height_px, scale, max_texture_side))
        else {
            return false;
        };
        let mut boxed = pkt.into_boxed_slice();
        let len = boxed.len();
        let ptr = boxed.as_mut_ptr();
        std::mem::forget(boxed);
        // SAFETY: `out_ptr` and `out_len` were null-checked above.
        unsafe {
            *out_ptr = ptr;
            *out_len = len;
        }
        true
    }))
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pf_custom_ios_free_buffer(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `ptr`/`len` came from `Box<[u8]>` in `pf_custom_ios_render_frame`.
        let slice = unsafe { std::slice::from_raw_parts_mut(ptr, len) };
        drop(unsafe { Box::from_raw(slice as *mut [u8]) });
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    fn read_u32(buf: &[u8], off: usize) -> u32 {
        u32::from_le_bytes(buf[off..off + 4].try_into().unwrap())
    }

    /// Walk the `PFG1` frame the way `EguiMetalView.swift` does, returning the actions JSON that
    /// follows the meshes. The trailer is `[u32 len][json]`, so the length sits before the bytes,
    /// not after them.
    fn packet_actions_json(pkt: &[u8]) -> String {
        let mut off = 28; // magic, delay, flags, scale, uploads, frees, meshes
        let uploads = read_u32(pkt, 16) as usize;
        for _ in 0..uploads {
            // texture id, sub/pos flag, pos, w, h, then the pixels.
            let (w, h) = (read_u32(pkt, off + 20), read_u32(pkt, off + 24));
            off += 28 + w as usize * h as usize * 4;
        }
        off += read_u32(pkt, 20) as usize * 8;
        let meshes = read_u32(pkt, 24) as usize;
        for _ in 0..meshes {
            off += 24; // texture id, clip rect
            let verts = read_u32(pkt, off) as usize;
            let indices = read_u32(pkt, off + 4) as usize;
            off += 8 + verts * 20 + indices * 4;
        }
        let len = read_u32(pkt, off) as usize;
        assert_eq!(off + 4 + len, pkt.len(), "PFG1 trailer length");
        String::from_utf8_lossy(&pkt[off + 4..off + 4 + len]).into_owned()
    }

    #[test]
    fn ios_runtime_renders_pfg1_and_handles_stream_overlay_hit_testing() {
        let dir = std::env::temp_dir().join(format!(
            "ptfenhanced-ios-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut rt = IosCustomRuntime::open(dir.clone(), Some("iPad Pro"), Some("zh-Hans-CN"), None)
            .expect("open runtime");

        let pkt1 = rt.render_frame(2048, 1536, 2.0, 4096);
        assert!(pkt1.len() >= 28);
        assert_eq!(read_u32(&pkt1, 0), IOS_PACKET_MAGIC);
        assert!(read_u32(&pkt1, 16) >= 1, "first frame uploads font atlas");
        assert!(read_u32(&pkt1, 24) >= 1, "first frame emits UI meshes");
        assert!(rt.overlay_consumes_pointer(400.0, 400.0, false));

        rt.set_in_stream(true, "RTX4090", "Direct · 10.0.0.5");
        let pkt2 = rt.render_frame(2048, 1536, 2.0, 4096);
        assert_eq!(read_u32(&pkt2, 0), IOS_PACKET_MAGIC);
        assert_ne!(read_u32(&pkt2, 8) & FLAG_IN_STREAM, 0);
        assert!(
            !rt.overlay_consumes_pointer(512.0, 384.0, false),
            "in_stream={} sidebar={} stage={:?} dock={:?} screen={:?}",
            rt.ui_state.in_stream,
            rt.ui_state.overlay.sidebar_open,
            rt.ui_state.overlay.connecting_stage,
            rt.ui_state.overlay.last_dock_rect,
            rt.last_screen_pt
        );
        assert!(!rt.overlay_consumes_pointer(512.0, 384.0, true));

        assert!(rt.toggle_sidebar());
        let pkt3 = rt.render_frame(2048, 1536, 2.0, 4096);
        assert_ne!(read_u32(&pkt3, 8) & FLAG_SIDEBAR_OPEN, 0);
        assert!(rt.overlay_consumes_pointer(512.0, 384.0, false));
        // Emits sidebar_toggled JSON action so Swift yields prefersPointerLocked.
        let json = packet_actions_json(&pkt3);
        assert!(json.contains("sidebar_toggled"), "json={json}");

        let sidebar = rt
            .ui_state
            .overlay
            .last_sidebar_rect
            .expect("sidebar rect recorded");
        let outside_x = if sidebar.min.x > 100.0 { 40.0 } else { 1200.0 };
        assert!(rt.overlay_consumes_pointer(outside_x, 400.0, false));
        assert!(!rt.overlay_consumes_pointer(outside_x, 400.0, true));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn touch_mode_reaches_swift_bridge_on_launch_and_change() {
        let dir = std::env::temp_dir().join(format!(
            "ptfenhanced-ios-touch-mode-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut rt = IosCustomRuntime::open(dir.clone(), Some("iPad Pro"), Some("en-US"), None)
            .expect("open runtime");

        let bridges = rt.process_actions(vec![UiAction::SetTouchMode(
            pf_custom_client_core::TouchMode::DirectPointer,
        )]);
        let json = serde_json::to_string(&bridges).expect("serialize bridge actions");
        assert!(json.contains("\"set_touch_mode\""), "json={json}");
        assert!(json.contains("\"touch_mode\":\"direct_pointer\""), "json={json}");
        assert_eq!(
            rt.ui_state.overlay.live_prefs.touch_mode,
            pf_custom_client_core::TouchMode::DirectPointer
        );

        rt.bg_tx
            .send(BgEvent::ConnectReady {
                host_name: "Desk".into(),
                route_label: "Direct".into(),
                dial_host: "127.0.0.1".into(),
                dial_port: 9777,
                fp_hex: "ab".repeat(32),
                prefs: StreamPrefs {
                    touch_mode: pf_custom_client_core::TouchMode::Trackpad,
                    ..StreamPrefs::default()
                },
                wire_mtu_cap: 0,
                easytier_lease: None,
            })
            .expect("queue connect ready");
        let pkt = rt.render_frame(2048, 1536, 2.0, 4096);
        let json = packet_actions_json(&pkt);
        assert!(json.contains("launch_stream"), "json={json}");
        assert!(json.contains("\"touch_mode\":\"trackpad\""), "json={json}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn c_abi_init_render_and_free_buffer_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "ptfenhanced-ios-cabi-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let c_dir = CString::new(dir.to_string_lossy().as_ref()).unwrap();
        let c_dev = CString::new("iPad Air").unwrap();
        let c_loc = CString::new("en-US").unwrap();

        let ok = unsafe {
            pf_custom_ios_init(
                c_dir.as_ptr(),
                c_dev.as_ptr(),
                c_loc.as_ptr(),
                std::ptr::null(),
                0,
            )
        };
        assert!(ok);
        pf_custom_ios_set_safe_insets(24.0, 20.0, 0.0, 0.0);

        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut len: usize = 0;
        let rendered = unsafe { pf_custom_ios_render_frame(1600, 1200, 2.0, 4096, &mut ptr, &mut len) };
        assert!(rendered);
        assert!(!ptr.is_null());
        assert!(len >= 28);
        let magic = unsafe { u32::from_le_bytes(*(ptr as *const [u8; 4])) };
        assert_eq!(magic, IOS_PACKET_MAGIC);
        unsafe { pf_custom_ios_free_buffer(ptr, len) };

        let _ = std::fs::remove_dir_all(&dir);
    }
}
