//! Android shared `egui` + `client-core` host controller & OpenGL ES 3.0 JNI bridge.
//!
//! Runs sequential failover, embedded `no-tun` EasyTier leases, and Master-Password / Host-PIN
//! pairing in background threads, emits compact little-endian GPU draw lists (`render_gl_frame`)
//! and JSON actions to Kotlin's `EguiGlView` / `PtfEnhancedActivity`, and keeps idle GPU cost at 0%.

use egui::{
    ClippedPrimitive, ImageData, Key, Modifiers, PointerButton, Pos2, TextureId, TexturesDelta,
    TouchDeviceId, TouchId, TouchPhase, ViewportId,
};
use pf_custom_client_core::{
    AuthErrorKind, ClientStore, ConnectOutcome, ConnectProgress, ConnectTarget,
    CredentialTtlChoice, EasyTierManager, FailoverOrchestrator, HostAddress, LiveNativeDialer,
    MouseMode, PortForwardLease, ResolutionPref, StatsHudMode, StreamPrefs,
};
use pf_custom_client_ui::{
    apply_mobile_metrics, apply_ptfenhanced_theme, fonts, render_ui, AppUiState, AppUpdatePhase,
    ConnectingModalState, DockEdge, PairingMethod, PairingModalState, PlatformKind, SafeInsets,
    SpecialKeyCombo, StreamConnectStage, StreamHudTelemetry, UiAction,
};
use punktfunk_core::config::Mode;
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
#[cfg(target_os = "android")]
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Binary GL draw-list magic (`"PFG1"` little-endian).
pub const GL_PACKET_MAGIC: u32 = 0x3147_4650;
pub const FLAG_WANTS_KEYBOARD: u32 = 1 << 0;
pub const FLAG_IN_STREAM: u32 = 1 << 1;
pub const FLAG_SIDEBAR_OPEN: u32 = 1 << 2;

/// Serializable action bridge from Rust `custom/client-ui` to Kotlin `PtfEnhancedActivity`.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AndroidUiBridgeAction {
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
    CheckAppUpdate,
    InstallAppUpdate,
    OpenUrl {
        url: String,
    },
    OpenAppInfo,
    OpenAccessibilitySettings,
    ToggleSoftKeyboard,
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

struct Tex {
    w: usize,
    h: usize,
    rgba: Vec<u8>,
}

/// Complete Android overlay + launcher session state.
pub struct AndroidCustomRuntime {
    pub store: ClientStore,
    pub easytier: Arc<EasyTierManager>,
    pub orchestrator: Arc<FailoverOrchestrator>,
    pub egui_ctx: egui::Context,
    pub ui_state: AppUiState,
    start_time: Instant,
    pending_events: Vec<egui::Event>,
    pending_bridge_actions: Vec<AndroidUiBridgeAction>,
    textures: HashMap<TextureId, Tex>,
    force_reupload_textures: bool,
    bg_tx: mpsc::Sender<BgEvent>,
    bg_rx: mpsc::Receiver<BgEvent>,
    connect_cancel: Option<Arc<AtomicBool>>,
    active_et_lease: Option<PortForwardLease>,
    last_screen_dp: (f32, f32),
}

impl AndroidCustomRuntime {
    pub fn open(config_dir: PathBuf) -> anyhow::Result<Self> {
        Self::open_with_device_name(config_dir, None)
    }

    pub fn open_with_device_name(
        config_dir: PathBuf,
        default_device_name: Option<&str>,
    ) -> anyhow::Result<Self> {
        Self::open_with_locale(config_dir, default_device_name, None)
    }

    pub fn open_with_locale(
        config_dir: PathBuf,
        default_device_name: Option<&str>,
        system_locale: Option<&str>,
    ) -> anyhow::Result<Self> {
        let store = ClientStore::open_with_device_name(config_dir, default_device_name)?;
        let keepalive = Duration::from_secs(store.data().settings.easytier_keepalive_secs);
        let easytier = Arc::new(EasyTierManager::embedded(keepalive));
        let orchestrator = Arc::new(FailoverOrchestrator::new(easytier.clone()));
        let egui_ctx = egui::Context::default();
        apply_ptfenhanced_theme(&egui_ctx);
        apply_mobile_metrics(&egui_ctx);
        fonts::install_fonts(&egui_ctx, None);
        let (bg_tx, bg_rx) = mpsc::channel();
        let mut ui_state = AppUiState::new(PlatformKind::Android);
        ui_state.system_locale = system_locale
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        Ok(Self {
            store,
            easytier,
            orchestrator,
            egui_ctx,
            ui_state,
            start_time: Instant::now(),
            pending_events: Vec::new(),
            pending_bridge_actions: Vec::new(),
            textures: HashMap::new(),
            force_reupload_textures: true,
            bg_tx,
            bg_rx,
            connect_cancel: None,
            active_et_lease: None,
            last_screen_dp: (360.0, 800.0),
        })
    }

    /// Mark all cached textures for full re-upload after Android recreates the GL context.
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

    /// Handle Android system back gesture / button. Returns `true` if consumed in-app.
    pub fn handle_back(&mut self) -> bool {
        if self.ui_state.connecting_modal.is_some() {
            if let Some(flag) = self.connect_cancel.take() {
                flag.store(true, Ordering::SeqCst);
            }
        }
        self.ui_state.handle_back()
    }

    /// Update the pre-first-frame connection stage (`0` clears the overlay).
    pub fn set_stream_stage(&mut self, stage_code: u8) {
        self.ui_state
            .overlay
            .set_connecting_stage(StreamConnectStage::from_code(stage_code));
    }

    pub fn set_app_version(&mut self, version: &str) {
        self.ui_state.app_update.current_version = version.trim().to_string();
    }

    pub fn set_app_update_state(
        &mut self,
        phase_code: u8,
        latest_version: &str,
        notes_url: &str,
        download_pct: u8,
        detail: &str,
    ) {
        let upd = &mut self.ui_state.app_update;
        upd.phase = AppUpdatePhase::from_code(phase_code);
        let lv = latest_version.trim();
        if !lv.is_empty() {
            upd.latest_version = Some(lv.to_string());
        }
        let nu = notes_url.trim();
        if !nu.is_empty() {
            upd.notes_url = Some(nu.to_string());
        }
        upd.download_pct = download_pct.min(100);
        let dt = detail.trim();
        upd.detail = (!dt.is_empty()).then(|| dt.to_string());
    }

    /// True if a touch or physical mouse event at `(x_dp, y_dp)` should be handled by `egui`
    /// rather than forwarded to the remote desktop stream.
    ///
    /// Touch interacts with the floating dock pill and closes an open sidebar on outside taps.
    /// Physical mouse passes underneath the dock pill and passes outside an open sidebar straight
    /// to the session without interfering with or closing the menu.
    pub fn overlay_consumes_pointer(&self, x_dp: f32, y_dp: f32, is_mouse: bool) -> bool {
        if !self.ui_state.in_stream {
            return true;
        }
        if self.ui_state.overlay.connecting_stage.is_some() {
            return true;
        }
        let pos = Pos2::new(x_dp, y_dp);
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
        if is_mouse {
            return false;
        }
        let halo = 12.0;
        if let Some(rect) = self.ui_state.overlay.last_dock_rect {
            return rect.expand(halo).contains(pos);
        }
        let (sw, sh) = self.last_screen_dp;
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
        x_dp >= px - halo
            && x_dp <= px + pill_w + halo
            && y_dp >= py - halo
            && y_dp <= py + pill_h + halo
    }

    pub fn overlay_consumes_touch(&self, x_dp: f32, y_dp: f32) -> bool {
        self.overlay_consumes_pointer(x_dp, y_dp, false)
    }

    /// Forward an Android MotionEvent sample (`action`: Android `ACTION_*` masked value).
    pub fn push_touch(
        &mut self,
        pointer_id: i32,
        action: i32,
        is_primary: bool,
        x_dp: f32,
        y_dp: f32,
    ) {
        let pos = Pos2::new(x_dp, y_dp);
        let id = TouchId(pointer_id as u64);
        let device_id = TouchDeviceId(0);

        let phase = match action {
            0 | 5 => TouchPhase::Start,
            2 => TouchPhase::Move,
            1 | 6 => TouchPhase::End,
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

    pub fn push_text(&mut self, text: String) {
        if !text.is_empty() {
            self.pending_events.push(egui::Event::Text(text));
        }
    }

    pub fn push_key(&mut self, android_key_code: i32, pressed: bool) {
        let Some(key) = android_keycode_to_egui(android_key_code) else {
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

    pub fn set_accessibility_active(&mut self, active: bool) {
        self.ui_state.android_accessibility_active = active;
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
        self.ui_state.overlay.toggle_sidebar()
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
                        .push(AndroidUiBridgeAction::LaunchStream {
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
                        error_message: (!message.is_empty()).then_some(message),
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
            .name("ptfenhanced-android-connect".into())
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

    /// Run one egui pass and encode a compact little-endian GL draw-list packet for `EguiGlView`.
    pub fn render_gl_frame(
        &mut self,
        width: u32,
        height: u32,
        density: f32,
        max_texture_side: u32,
    ) -> Vec<u8> {
        self.easytier.reap_expired();
        self.drain_bg_events();

        let scale = density.clamp(0.75, 5.0);
        let max_tex = max_texture_side.clamp(2048, 8192) as usize;
        let screen_w = width as f32 / scale;
        let screen_h = height as f32 / scale;
        self.last_screen_dp = (screen_w, screen_h);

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
        let snapshot = self.store.data().clone();
        let et_ref = self.easytier.clone();
        let out = self.egui_ctx.run(raw_input, |c| {
            raised = render_ui(
                c,
                &mut self.ui_state,
                &snapshot,
                &|id| et_ref.status(id),
                &|id| et_ref.telemetry(id),
            );
        });

        let mut bridge_actions = std::mem::take(&mut self.pending_bridge_actions);
        bridge_actions.extend(self.process_actions(raised));
        let actions_json = serde_json::to_string(&bridge_actions).unwrap_or_else(|_| "[]".into());

        let mut delta_uploads = self.apply_textures(&out.textures_delta);
        if self.force_reupload_textures {
            self.force_reupload_textures = false;
            delta_uploads.clear();
            for (id, tex) in &self.textures {
                delta_uploads.push(TexUpload {
                    id: *id,
                    pos: None,
                    w: tex.w as u32,
                    h: tex.h as u32,
                    rgba: tex.rgba.clone(),
                });
            }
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

        encode_gl_packet(
            repaint_delay_ms,
            flags,
            out.pixels_per_point,
            &delta_uploads,
            &out.textures_delta.free,
            &prims,
            actions_json.as_bytes(),
        )
    }

    fn process_actions(&mut self, raised: Vec<UiAction>) -> Vec<AndroidUiBridgeAction> {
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
                            .name("ptfenhanced-android-et-rewarm".into())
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
                            .name("ptfenhanced-android-et-warmup".into())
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
                        .name("ptfenhanced-android-et-p2p".into())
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
                        .name("ptfenhanced-android-pair".into())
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
                        .name("ptfenhanced-android-pin-pair".into())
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
                UiAction::PickTomlFile => bridge_actions.push(AndroidUiBridgeAction::PickTomlFile),
                UiAction::CheckAppUpdate => {
                    self.ui_state.app_update.phase = AppUpdatePhase::Checking;
                    self.ui_state.app_update.detail = None;
                    bridge_actions.push(AndroidUiBridgeAction::CheckAppUpdate);
                }
                UiAction::InstallAppUpdate => {
                    bridge_actions.push(AndroidUiBridgeAction::InstallAppUpdate);
                }
                UiAction::OpenAppReleaseNotes(url) => {
                    bridge_actions.push(AndroidUiBridgeAction::OpenUrl { url });
                }
                UiAction::OpenAndroidAppInfo => {
                    bridge_actions.push(AndroidUiBridgeAction::OpenAppInfo)
                }
                UiAction::OpenAndroidAccessibilitySettings => {
                    bridge_actions.push(AndroidUiBridgeAction::OpenAccessibilitySettings)
                }
                UiAction::ToggleSoftKeyboard => {
                    bridge_actions.push(AndroidUiBridgeAction::ToggleSoftKeyboard)
                }
                UiAction::SendSpecialKey(combo) => {
                    bridge_actions.push(AndroidUiBridgeAction::SendSpecialKey {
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
                    bridge_actions.push(AndroidUiBridgeAction::UpdateStreamPolicy {
                        max_fps: p.max_fps,
                        scale_pct: p.scale_pct,
                        bandwidth_mode: p.bandwidth_mode,
                        target_kbps: p.target_kbps,
                    });
                }
                UiAction::SetMouseMode(m) => {
                    bridge_actions.push(AndroidUiBridgeAction::SetMouseMode {
                        game_capture: m == MouseMode::GameCapture,
                    });
                }
                UiAction::SetTouchMode(tm) => {
                    bridge_actions.push(AndroidUiBridgeAction::SetTouchMode {
                        touch_mode: tm.as_wire_str(),
                    });
                }
                UiAction::SetViewOnly(enabled) => {
                    self.ui_state.overlay.live_prefs.view_only = enabled;
                    bridge_actions.push(AndroidUiBridgeAction::SetViewOnly { enabled });
                }
                UiAction::SetClipboardSync(enabled) => {
                    bridge_actions.push(AndroidUiBridgeAction::SetClipboard { enabled });
                }
                UiAction::SetMicrophone(enabled) => {
                    bridge_actions.push(AndroidUiBridgeAction::SetMic { enabled });
                }
                UiAction::SetStatsHud(mode) => {
                    bridge_actions.push(AndroidUiBridgeAction::SetStatsHud {
                        tier: match mode {
                            StatsHudMode::Off => "off",
                            StatsHudMode::Compact => "compact",
                            StatsHudMode::Detailed => "detailed",
                        },
                    });
                }
                UiAction::DisconnectStream => {
                    self.set_in_stream(false, "", "");
                    bridge_actions.push(AndroidUiBridgeAction::Disconnect);
                }
                UiAction::SidebarToggled(_)
                | UiAction::ReleaseMouse
                | UiAction::ToggleFullscreen
                | UiAction::SetFullscreen(_) => {}
            }
        }
        bridge_actions
    }

    fn apply_textures(&mut self, delta: &TexturesDelta) -> Vec<TexUpload> {
        let mut uploads = Vec::with_capacity(delta.set.len());
        for (id, img) in &delta.set {
            let (w, h, rgba): (usize, usize, Vec<u8>) = match &img.image {
                ImageData::Color(c) => {
                    let mut buf = Vec::with_capacity(c.pixels.len() * 4);
                    for p in &c.pixels {
                        buf.extend_from_slice(&p.to_array());
                    }
                    (c.size[0], c.size[1], buf)
                }
                ImageData::Font(f) => {
                    let mut buf = Vec::with_capacity(f.pixels.len() * 4);
                    for p in f.srgba_pixels(None) {
                        buf.extend_from_slice(&p.to_array());
                    }
                    (f.size[0], f.size[1], buf)
                }
            };

            if let Some([x0, y0]) = img.pos {
                if let Some(t) = self.textures.get_mut(id) {
                    for row in 0..h {
                        let dy = y0 + row;
                        if dy >= t.h {
                            break;
                        }
                        let dst = (dy * t.w + x0) * 4;
                        let src = row * w * 4;
                        let len = w.min(t.w.saturating_sub(x0)) * 4;
                        t.rgba[dst..dst + len].copy_from_slice(&rgba[src..src + len]);
                    }
                    uploads.push(TexUpload {
                        id: *id,
                        pos: Some([x0 as u32, y0 as u32]),
                        w: w as u32,
                        h: h as u32,
                        rgba,
                    });
                    continue;
                }
            }

            uploads.push(TexUpload {
                id: *id,
                pos: None,
                w: w as u32,
                h: h as u32,
                rgba: rgba.clone(),
            });
            self.textures.insert(*id, Tex { w, h, rgba });
        }
        for id in &delta.free {
            self.textures.remove(id);
        }
        uploads
    }
}

struct TexUpload {
    id: TextureId,
    pos: Option<[u32; 2]>,
    w: u32,
    h: u32,
    rgba: Vec<u8>,
}

fn encode_tex_id(id: TextureId) -> u64 {
    match id {
        TextureId::Managed(n) => n,
        TextureId::User(n) => n | (1u64 << 63),
    }
}

fn compute_repaint_delay_ms(out: &egui::FullOutput) -> i32 {
    let min_delay = out
        .viewport_output
        .values()
        .map(|v| v.repaint_delay)
        .min()
        .unwrap_or(Duration::MAX);
    if min_delay.is_zero() {
        0
    } else if min_delay < Duration::from_secs(60) {
        (min_delay.as_millis().min(60_000) as i32).max(1)
    } else {
        -1
    }
}

fn encode_gl_packet(
    repaint_delay_ms: i32,
    flags: u32,
    pixels_per_point: f32,
    uploads: &[TexUpload],
    frees: &[TextureId],
    prims: &[ClippedPrimitive],
    actions_json: &[u8],
) -> Vec<u8> {
    let mut mesh_count = 0u32;
    let mut approx_bytes = 64 + actions_json.len() + frees.len() * 8;
    for u in uploads {
        approx_bytes += 28 + u.rgba.len();
    }
    for prim in prims {
        if let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive {
            if !mesh.vertices.is_empty() && !mesh.indices.is_empty() {
                mesh_count += 1;
                approx_bytes += 32 + mesh.vertices.len() * 20 + mesh.indices.len() * 4;
            }
        }
    }

    let mut out = Vec::with_capacity(approx_bytes);
    out.extend_from_slice(&GL_PACKET_MAGIC.to_le_bytes());
    out.extend_from_slice(&repaint_delay_ms.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&pixels_per_point.to_le_bytes());
    out.extend_from_slice(&(uploads.len() as u32).to_le_bytes());
    out.extend_from_slice(&(frees.len() as u32).to_le_bytes());
    out.extend_from_slice(&mesh_count.to_le_bytes());

    for u in uploads {
        out.extend_from_slice(&encode_tex_id(u.id).to_le_bytes());
        match u.pos {
            Some([x, y]) => {
                out.extend_from_slice(&1u32.to_le_bytes());
                out.extend_from_slice(&x.to_le_bytes());
                out.extend_from_slice(&y.to_le_bytes());
            }
            None => {
                out.extend_from_slice(&0u32.to_le_bytes());
                out.extend_from_slice(&0u32.to_le_bytes());
                out.extend_from_slice(&0u32.to_le_bytes());
            }
        }
        out.extend_from_slice(&u.w.to_le_bytes());
        out.extend_from_slice(&u.h.to_le_bytes());
        out.extend_from_slice(&u.rgba);
    }

    for id in frees {
        out.extend_from_slice(&encode_tex_id(*id).to_le_bytes());
    }

    for prim in prims {
        let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive else {
            continue;
        };
        if mesh.vertices.is_empty() || mesh.indices.is_empty() {
            continue;
        }
        out.extend_from_slice(&encode_tex_id(mesh.texture_id).to_le_bytes());
        out.extend_from_slice(&prim.clip_rect.min.x.to_le_bytes());
        out.extend_from_slice(&prim.clip_rect.min.y.to_le_bytes());
        out.extend_from_slice(&prim.clip_rect.max.x.to_le_bytes());
        out.extend_from_slice(&prim.clip_rect.max.y.to_le_bytes());
        out.extend_from_slice(&(mesh.vertices.len() as u32).to_le_bytes());
        out.extend_from_slice(&(mesh.indices.len() as u32).to_le_bytes());
        for v in &mesh.vertices {
            out.extend_from_slice(&v.pos.x.to_le_bytes());
            out.extend_from_slice(&v.pos.y.to_le_bytes());
            out.extend_from_slice(&v.uv.x.to_le_bytes());
            out.extend_from_slice(&v.uv.y.to_le_bytes());
            out.extend_from_slice(&v.color.to_array());
        }
        for &idx in &mesh.indices {
            out.extend_from_slice(&idx.to_le_bytes());
        }
    }

    out.extend_from_slice(&(actions_json.len() as u32).to_le_bytes());
    out.extend_from_slice(actions_json);
    out
}

fn android_keycode_to_egui(code: i32) -> Option<Key> {
    Some(match code {
        19 => Key::ArrowUp,
        20 => Key::ArrowDown,
        21 => Key::ArrowLeft,
        22 => Key::ArrowRight,
        61 => Key::Tab,
        66 | 160 => Key::Enter,
        67 => Key::Backspace,
        111 => Key::Escape,
        112 => Key::Delete,
        122 => Key::Home,
        123 => Key::End,
        _ => return None,
    })
}

#[cfg(target_os = "android")]
static RUNTIME: OnceLock<Mutex<Option<AndroidCustomRuntime>>> = OnceLock::new();

#[cfg(target_os = "android")]
fn with_runtime<R>(f: impl FnOnce(&mut AndroidCustomRuntime) -> R) -> Option<R> {
    let lock = RUNTIME.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_mut().map(f)
}

#[cfg(target_os = "android")]
mod jni_exports {
    use super::*;
    use jni::objects::{JByteArray, JObject, JString};
    use jni::sys::{jboolean, jfloat, jint};
    use jni::EnvUnowned;

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeInit<'local>(
        mut env: EnvUnowned<'local>,
        _this: JObject<'local>,
        config_dir: JString<'local>,
        default_device_name: JString<'local>,
        locale_tag: JString<'local>,
    ) -> jboolean {
        env.with_env(|env| -> jni::errors::Result<jboolean> {
            let dir = config_dir.try_to_string(env).unwrap_or_default();
            let dev_name = default_device_name.try_to_string(env).unwrap_or_default();
            let locale = locale_tag.try_to_string(env).unwrap_or_default();
            let hint = (!dev_name.trim().is_empty()).then_some(dev_name.as_str());
            let loc_hint = (!locale.trim().is_empty()).then_some(locale.as_str());
            match AndroidCustomRuntime::open_with_locale(PathBuf::from(dir), hint, loc_hint) {
                Ok(rt) => {
                    let lock = RUNTIME.get_or_init(|| Mutex::new(None));
                    *lock.lock().unwrap_or_else(|e| e.into_inner()) = Some(rt);
                    Ok(true)
                }
                Err(_) => Ok(false),
            }
        })
        .resolve::<jni::errors::LogErrorAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeOnSurfaceCreated(
        _env: EnvUnowned,
        _this: JObject,
    ) {
        with_runtime(|rt| rt.on_surface_created());
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeSetSafeInsets(
        _env: EnvUnowned,
        _this: JObject,
        top: jfloat,
        bottom: jfloat,
        left: jfloat,
        right: jfloat,
    ) {
        with_runtime(|rt| rt.set_safe_insets(top, bottom, left, right));
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeHandleBack(
        _env: EnvUnowned,
        _this: JObject,
    ) -> jboolean {
        with_runtime(|rt| rt.handle_back()).unwrap_or(false)
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeOverlayConsumesTouch(
        _env: EnvUnowned,
        _this: JObject,
        x_dp: jfloat,
        y_dp: jfloat,
    ) -> jboolean {
        with_runtime(|rt| rt.overlay_consumes_touch(x_dp, y_dp)).unwrap_or(true)
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeOverlayConsumesPointer(
        _env: EnvUnowned,
        _this: JObject,
        x_dp: jfloat,
        y_dp: jfloat,
        is_mouse: jboolean,
    ) -> jboolean {
        with_runtime(|rt| rt.overlay_consumes_pointer(x_dp, y_dp, is_mouse)).unwrap_or(true)
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeSetStreamStage(
        _env: EnvUnowned,
        _this: JObject,
        stage: jint,
    ) {
        with_runtime(|rt| rt.set_stream_stage(stage.clamp(0, 255) as u8));
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeTouch(
        _env: EnvUnowned,
        _this: JObject,
        pointer_id: jint,
        action: jint,
        is_primary: jboolean,
        x_dp: jfloat,
        y_dp: jfloat,
    ) {
        with_runtime(|rt| rt.push_touch(pointer_id, action, is_primary, x_dp, y_dp));
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeTextInput<'local>(
        mut env: EnvUnowned<'local>,
        _this: JObject<'local>,
        text: JString<'local>,
    ) {
        let _ = env.with_env(|env| -> jni::errors::Result<()> {
            let s = text.try_to_string(env).unwrap_or_default();
            with_runtime(|rt| rt.push_text(s));
            Ok(())
        });
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeKeyEvent(
        _env: EnvUnowned,
        _this: JObject,
        key_code: jint,
        pressed: jboolean,
    ) {
        with_runtime(|rt| rt.push_key(key_code, pressed));
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeImportToml<'local>(
        mut env: EnvUnowned<'local>,
        _this: JObject<'local>,
        stem: JString<'local>,
        content: JString<'local>,
    ) {
        let _ = env.with_env(|env| -> jni::errors::Result<()> {
            let s = stem.try_to_string(env).unwrap_or_default();
            let c = content.try_to_string(env).unwrap_or_default();
            with_runtime(|rt| rt.import_toml(&s, c));
            Ok(())
        });
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeSetAccessibilityActive(
        _env: EnvUnowned,
        _this: JObject,
        active: jboolean,
    ) {
        with_runtime(|rt| rt.set_accessibility_active(active));
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeSetAppVersion<
        'local,
    >(
        mut env: EnvUnowned<'local>,
        _this: JObject<'local>,
        version: JString<'local>,
    ) {
        let _ = env.with_env(|env| -> jni::errors::Result<()> {
            let v = version.try_to_string(env).unwrap_or_default();
            with_runtime(|rt| rt.set_app_version(&v));
            Ok(())
        });
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeSetUpdateState<
        'local,
    >(
        mut env: EnvUnowned<'local>,
        _this: JObject<'local>,
        phase_code: jint,
        latest_version: JString<'local>,
        notes_url: JString<'local>,
        download_pct: jint,
        detail: JString<'local>,
    ) {
        let _ = env.with_env(|env| -> jni::errors::Result<()> {
            let latest = latest_version.try_to_string(env).unwrap_or_default();
            let notes = notes_url.try_to_string(env).unwrap_or_default();
            let det = detail.try_to_string(env).unwrap_or_default();
            with_runtime(|rt| {
                rt.set_app_update_state(
                    phase_code.clamp(0, 255) as u8,
                    &latest,
                    &notes,
                    download_pct.clamp(0, 100) as u8,
                    &det,
                );
            });
            Ok(())
        });
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeToggleSidebar(
        _env: EnvUnowned,
        _this: JObject,
    ) -> jboolean {
        with_runtime(|rt| rt.toggle_sidebar()).unwrap_or(false)
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeSetInStream<'local>(
        mut env: EnvUnowned<'local>,
        _this: JObject<'local>,
        in_stream: jboolean,
        host_name: JString<'local>,
        route_label: JString<'local>,
    ) {
        let _ = env.with_env(|env| -> jni::errors::Result<()> {
            let host = host_name.try_to_string(env).unwrap_or_default();
            let route = route_label.try_to_string(env).unwrap_or_default();
            with_runtime(|rt| rt.set_in_stream(in_stream, &host, &route));
            Ok(())
        });
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeStreamEnded<'local>(
        mut env: EnvUnowned<'local>,
        _this: JObject<'local>,
        error_msg: JString<'local>,
    ) {
        let _ = env.with_env(|env| -> jni::errors::Result<()> {
            let msg = error_msg.try_to_string(env).unwrap_or_default();
            with_runtime(|rt| rt.on_stream_ended(&msg));
            Ok(())
        });
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeSetHostCapabilities(
        _env: EnvUnowned,
        _this: JObject,
        supports_stream_policy: jboolean,
    ) {
        with_runtime(|rt| {
            rt.ui_state.overlay.host_supports_stream_policy = supports_stream_policy;
        });
    }

    #[unsafe(no_mangle)]
    #[allow(clippy::too_many_arguments)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeUpdateTelemetry<
        'local,
    >(
        mut env: EnvUnowned<'local>,
        _this: JObject<'local>,
        rtt_ms: jint,
        bitrate_mbps: jfloat,
        fps: jint,
        decode_ms: jfloat,
        loss_pct: jfloat,
        fec_pct: jint,
        drs_scale_pct: jint,
        codec: JString<'local>,
    ) {
        let _ = env.with_env(|env| -> jni::errors::Result<()> {
            let codec_str = codec.try_to_string(env).unwrap_or_default();
            with_runtime(|rt| {
                if fps > 0 {
                    rt.ui_state.overlay.set_connecting_stage(None);
                }
                let t = &mut rt.ui_state.overlay.telemetry;
                t.rtt_ms = rtt_ms.max(0) as u32;
                t.bitrate_mbps = bitrate_mbps.max(0.0);
                t.fps = fps.max(0) as u32;
                t.decode_ms = decode_ms.max(0.0);
                t.loss_pct = loss_pct.max(0.0);
                t.fec_pct = fec_pct.clamp(0, 100) as u8;
                t.drs_scale_pct = drs_scale_pct.clamp(50, 100) as u8;
                if !codec_str.is_empty() {
                    t.codec = codec_str;
                }
            });
            Ok(())
        });
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeRenderGlFrame<
        'local,
    >(
        mut env: EnvUnowned<'local>,
        _this: JObject<'local>,
        width: jint,
        height: jint,
        density: jfloat,
        max_texture_side: jint,
    ) -> JByteArray<'local> {
        env.with_env(|env| -> jni::errors::Result<JByteArray<'local>> {
            let w = width.max(1) as u32;
            let h = height.max(1) as u32;
            let max_tex = max_texture_side.max(2048) as u32;
            let pkt = with_runtime(|rt| rt.render_gl_frame(w, h, density, max_tex))
                .unwrap_or_default();
            env.byte_array_from_slice(&pkt)
        })
        .resolve::<jni::errors::LogErrorAndDefault>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_u32(buf: &[u8], off: usize) -> u32 {
        u32::from_le_bytes(buf[off..off + 4].try_into().unwrap())
    }

    fn read_f32(buf: &[u8], off: usize) -> f32 {
        f32::from_le_bytes(buf[off..off + 4].try_into().unwrap())
    }

    #[test]
    fn gl_packet_uses_native_dpi_device_name_back_nav_and_surface_reupload() {
        let dir = std::env::temp_dir().join(format!(
            "pf-android-gl-test-{}",
            pf_custom_client_core::model::new_id("a")
        ));
        let mut rt =
            AndroidCustomRuntime::open_with_device_name(dir.clone(), Some("Pixel 9 Pro")).unwrap();
        assert_eq!(rt.store.data().settings.device_name, "Pixel 9 Pro");

        rt.set_safe_insets(32.0, 24.0, 0.0, 0.0);
        rt.set_accessibility_active(true);
        rt.import_toml(
            "OfficeMesh",
            "[network_identity]\nnetwork_name=\"office\"\n".into(),
        );

        // Phone portrait: 1080x2400 @ 3.0x density -> 360x800 dp.
        let pkt1 = rt.render_gl_frame(1080, 2400, 3.0, 4096);
        assert_eq!(read_u32(&pkt1, 0), GL_PACKET_MAGIC);
        assert!((read_f32(&pkt1, 12) - 3.0).abs() < 1e-4);
        assert!(read_u32(&pkt1, 16) >= 1, "first frame must upload font atlas");
        assert!(read_u32(&pkt1, 24) >= 1, "first frame must emit UI meshes");

        // Second idle frame must not re-upload textures.
        let pkt2 = rt.render_gl_frame(1080, 2400, 3.0, 4096);
        assert_eq!(read_u32(&pkt2, 16), 0);

        // Back navigation pops modal -> detail -> tab -> root(false).
        rt.ui_state.active_tab = pf_custom_client_ui::ActiveTab::Settings;
        rt.ui_state.selected_host_id = Some("h1".into());
        assert!(rt.handle_back());
        assert!(rt.ui_state.selected_host_id.is_none());
        assert!(rt.handle_back());
        assert_eq!(rt.ui_state.active_tab, pf_custom_client_ui::ActiveTab::Hosts);
        assert!(!rt.handle_back());

        // Surface recreate forces full texture re-upload.
        rt.on_surface_created();
        let pkt3 = rt.render_gl_frame(2560, 1600, 2.0, 4096);
        assert!(read_u32(&pkt3, 16) >= 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mouse_bypasses_open_sidebar_backdrop_while_touch_consumes_it() {
        let dir = std::env::temp_dir().join(format!(
            "pf-android-ptr-test-{}",
            pf_custom_client_core::model::new_id("p")
        ));
        let mut rt =
            AndroidCustomRuntime::open_with_locale(dir.clone(), Some("Tab"), Some("zh-CN"))
                .unwrap();

        rt.set_in_stream(true, "Desk", "Direct");
        rt.set_stream_stage(4);
        assert!(rt.overlay_consumes_pointer(400.0, 400.0, true));
        rt.set_stream_stage(0);

        // With sidebar closed: touch hits the floating dock pill, physical mouse passes underneath.
        let _ = rt.render_gl_frame(2560, 1600, 2.0, 4096);
        let dock = rt
            .ui_state
            .overlay
            .last_dock_rect
            .expect("dock pill rect recorded");
        assert!(rt.overlay_consumes_pointer(dock.center().x, dock.center().y, false));
        assert!(!rt.overlay_consumes_pointer(dock.center().x, dock.center().y, true));

        rt.toggle_sidebar();
        let _ = rt.render_gl_frame(2560, 1600, 2.0, 4096);
        assert_eq!(rt.ui_state.active_lang, pf_custom_client_ui::i18n::Lang::ZhCn);
        let sidebar = rt
            .ui_state
            .overlay
            .last_sidebar_rect
            .expect("sidebar rect recorded");

        // Outside the sidebar: touch is consumed (so tapping closes sidebar), mouse passes through.
        let outside_x = if sidebar.min.x > 100.0 { 40.0 } else { 1200.0 };
        assert!(rt.overlay_consumes_pointer(outside_x, 400.0, false));
        assert!(!rt.overlay_consumes_pointer(outside_x, 400.0, true));

        // Inside the sidebar: both touch and mouse interact with sidebar controls.
        let inside = sidebar.center();
        assert!(rt.overlay_consumes_pointer(inside.x, inside.y, false));
        assert!(rt.overlay_consumes_pointer(inside.x, inside.y, true));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
