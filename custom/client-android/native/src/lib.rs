//! Android shared `egui` + `client-core` host controller & OpenGL ES 3.0 JNI bridge.
//!
//! Emits compact little-endian GPU draw lists (`render_gl_frame`) and JSON UI actions to Kotlin's
//! `EguiGlView` (`GLSurfaceView` with `RENDERMODE_WHEN_DIRTY`), keeping idle cost at 0% GPU/CPU
//! while rendering at native HiDPI resolution and full display refresh rate during interaction.

use egui::{
    ClippedPrimitive, ImageData, Key, Modifiers, PointerButton, Pos2, TextureId, TexturesDelta,
    TouchDeviceId, TouchId, TouchPhase, ViewportId,
};
use pf_custom_client_core::{
    ClientStore, EasyTierManager, FailoverOrchestrator, MouseMode, StatsHudMode,
};
use pf_custom_client_ui::{
    apply_mobile_metrics, apply_ptfenhanced_theme, fonts, render_ui, AppUiState, PlatformKind,
    SafeInsets, SpecialKeyCombo, StreamHudTelemetry, UiAction,
};
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(target_os = "android")]
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Binary GL draw-list magic (`"PFG1"` little-endian).
pub const GL_PACKET_MAGIC: u32 = 0x3147_4650;
pub const FLAG_WANTS_KEYBOARD: u32 = 1 << 0;
pub const FLAG_IN_STREAM: u32 = 1 << 1;

/// Serializable action bridge from Rust `custom/client-ui` to Kotlin `PtfEnhancedActivity`.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AndroidUiBridgeAction {
    ConnectAuto {
        host_id: String,
    },
    ConnectSpecific {
        host_id: String,
        address_id: String,
    },
    CancelConnect,
    SubmitMasterPair {
        host_id: String,
        address_id: String,
        password: String,
        ttl_secs: u64,
    },
    PickTomlFile,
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
    textures: HashMap<TextureId, Tex>,
    force_reupload_textures: bool,
}

impl AndroidCustomRuntime {
    pub fn open(config_dir: PathBuf) -> anyhow::Result<Self> {
        let store = ClientStore::open(config_dir)?;
        let keepalive = Duration::from_secs(store.data().settings.easytier_keepalive_secs);
        let easytier = Arc::new(EasyTierManager::embedded(keepalive));
        let orchestrator = Arc::new(FailoverOrchestrator::new(easytier.clone()));
        let egui_ctx = egui::Context::default();
        apply_ptfenhanced_theme(&egui_ctx);
        apply_mobile_metrics(&egui_ctx);
        fonts::install_fonts(&egui_ctx, None);

        Ok(Self {
            store,
            easytier,
            orchestrator,
            egui_ctx,
            ui_state: AppUiState::new(PlatformKind::Android),
            start_time: Instant::now(),
            pending_events: Vec::new(),
            textures: HashMap::new(),
            force_reupload_textures: true,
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
            0 | 5 => TouchPhase::Start, // ACTION_DOWN / ACTION_POINTER_DOWN
            2 => TouchPhase::Move,      // ACTION_MOVE
            1 | 6 => TouchPhase::End,   // ACTION_UP / ACTION_POINTER_UP
            3 => TouchPhase::Cancel,    // ACTION_CANCEL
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
        self.ui_state.overlay.telemetry.host_name = host_name.to_string();
        self.ui_state.overlay.telemetry.route_label = route_label.to_string();
    }

    pub fn update_telemetry(&mut self, t: StreamHudTelemetry) {
        self.ui_state.overlay.telemetry = t;
    }

    pub fn toggle_sidebar(&mut self) -> bool {
        self.ui_state.overlay.toggle_sidebar()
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
        let scale = density.clamp(0.75, 5.0);
        let max_tex = max_texture_side.clamp(2048, 8192) as usize;

        let mut raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(width as f32 / scale, height as f32 / scale),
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
            raised = render_ui(c, &mut self.ui_state, &snapshot, &|id| et_ref.status(id));
        });

        let bridge_actions = self.process_actions(raised);
        let actions_json = serde_json::to_string(&bridge_actions).unwrap_or_else(|_| "[]".into());

        // Mirror textures in CPU RAM so GL context recreation can re-upload them without losing glyphs.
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

        let repaint_delay_ms = compute_repaint_delay_ms(&out);
        let prims = self.egui_ctx.tessellate(out.shapes, out.pixels_per_point);

        let mut flags = 0u32;
        if self.egui_ctx.wants_keyboard_input() {
            flags |= FLAG_WANTS_KEYBOARD;
        }
        if self.ui_state.in_stream {
            flags |= FLAG_IN_STREAM;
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
                    let _ = self.store.upsert_easytier_profile(p);
                }
                UiAction::DeleteEasyTierProfile(id) => {
                    let _ = self.store.remove_easytier_profile(&id);
                }
                UiAction::SaveSettings(s) => {
                    self.easytier
                        .set_keepalive(Duration::from_secs(s.easytier_keepalive_secs));
                    self.store.data_mut().settings = s;
                    let _ = self.store.save();
                }
                UiAction::ConnectAuto(host_id) => {
                    bridge_actions.push(AndroidUiBridgeAction::ConnectAuto { host_id });
                }
                UiAction::ConnectSpecific {
                    host_id,
                    address_id,
                } => {
                    bridge_actions.push(AndroidUiBridgeAction::ConnectSpecific {
                        host_id,
                        address_id,
                    });
                }
                UiAction::CancelConnect => {
                    bridge_actions.push(AndroidUiBridgeAction::CancelConnect);
                }
                UiAction::SubmitMasterPair {
                    host_id,
                    address,
                    password,
                    ttl_choice,
                } => {
                    bridge_actions.push(AndroidUiBridgeAction::SubmitMasterPair {
                        host_id,
                        address_id: address.id().to_string(),
                        password,
                        ttl_secs: ttl_choice.ttl_secs().unwrap_or(0),
                    });
                }
                UiAction::PickTomlFile => bridge_actions.push(AndroidUiBridgeAction::PickTomlFile),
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
                    bridge_actions.push(AndroidUiBridgeAction::Disconnect);
                }
                UiAction::SidebarToggled(_) | UiAction::ReleaseMouse => {}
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
    ) -> jboolean {
        env.with_env(|env| -> jni::errors::Result<jboolean> {
            let dir = config_dir.try_to_string(env).unwrap_or_default();
            match AndroidCustomRuntime::open(PathBuf::from(dir)) {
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
    fn gl_packet_uses_native_dpi_uploads_atlas_once_and_reuploads_on_surface_recreate() {
        let dir = std::env::temp_dir().join(format!(
            "pf-android-gl-test-{}",
            pf_custom_client_core::model::new_id("a")
        ));
        let mut rt = AndroidCustomRuntime::open(dir.clone()).unwrap();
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
        let tex_set_1 = read_u32(&pkt1, 16);
        let mesh_count_1 = read_u32(&pkt1, 24);
        assert!(tex_set_1 >= 1, "first frame must upload font atlas");
        assert!(mesh_count_1 >= 1, "first frame must emit UI meshes");

        // Second idle frame on same GL context must NOT re-upload the full atlas.
        let pkt2 = rt.render_gl_frame(1080, 2400, 3.0, 4096);
        assert_eq!(read_u32(&pkt2, 0), GL_PACKET_MAGIC);
        let tex_set_2 = read_u32(&pkt2, 16);
        assert_eq!(tex_set_2, 0, "steady frame should skip texture uploads");
        assert!(pkt2.len() < pkt1.len(), "steady packet must stay compact");

        // Simulating GL context recreation (rotation / resume) forces full texture re-upload.
        rt.on_surface_created();
        let pkt3 = rt.render_gl_frame(2560, 1600, 2.0, 4096);
        assert_eq!(read_u32(&pkt3, 0), GL_PACKET_MAGIC);
        assert!((read_f32(&pkt3, 12) - 2.0).abs() < 1e-4);
        assert!(
            read_u32(&pkt3, 16) >= 1,
            "surface recreate must re-upload live font atlas"
        );

        // Touch & text input events are queued and consumed cleanly.
        rt.push_touch(0, 0, true, 180.0, 400.0);
        rt.push_touch(0, 2, true, 180.0, 320.0);
        rt.push_touch(0, 1, true, 180.0, 320.0);
        rt.push_text("abc".into());
        rt.push_key(67, true);
        rt.push_key(67, false);
        let pkt4 = rt.render_gl_frame(1080, 2400, 3.0, 4096);
        assert_eq!(read_u32(&pkt4, 0), GL_PACKET_MAGIC);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
