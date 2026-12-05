//! Android shared `egui` + `client-core` host controller & JNI bridge.
//!
//! Renders `custom/client-ui` into a caller-provided RGBA8 pixel buffer ONLY when dirty
//! (zero CPU/GPU cost while hidden during streaming!), manages `ClientStore` + strict `no-tun`
//! `EasyTierManager` + sequential failover, and emits JSON actions to the thin Kotlin Activity.

use egui::{ClippedPrimitive, ImageData, TextureId, TexturesDelta};
use pf_custom_client_core::{
    ClientStore, EasyTierManager, FailoverOrchestrator, MouseMode, StatsHudMode,
};
use pf_custom_client_ui::{
    apply_ptfenhanced_theme, fonts, render_ui, AppUiState, PlatformKind, SpecialKeyCombo,
    StreamHudTelemetry, UiAction,
};
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
#[cfg(target_os = "android")]
use std::sync::{Mutex, OnceLock};
use std::sync::Arc;
use std::time::Duration;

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
    pending_events: Vec<egui::Event>,
    textures: HashMap<TextureId, Tex>,
    pub dirty: bool,
}

impl AndroidCustomRuntime {
    pub fn open(config_dir: PathBuf) -> anyhow::Result<Self> {
        let store = ClientStore::open(config_dir)?;
        let keepalive = Duration::from_secs(store.data().settings.easytier_keepalive_secs);
        let easytier = Arc::new(EasyTierManager::embedded(keepalive));
        let orchestrator = Arc::new(FailoverOrchestrator::new(easytier.clone()));
        let egui_ctx = egui::Context::default();
        apply_ptfenhanced_theme(&egui_ctx);
        fonts::install_fonts(&egui_ctx, None);

        Ok(Self {
            store,
            easytier,
            orchestrator,
            egui_ctx,
            ui_state: AppUiState::new(PlatformKind::Android),
            pending_events: Vec::new(),
            textures: HashMap::new(),
            dirty: true,
        })
    }

    pub fn push_touch(&mut self, action: i32, x_dp: f32, y_dp: f32) {
        let pos = egui::Pos2::new(x_dp, y_dp);
        match action {
            // ACTION_DOWN
            0 => {
                self.pending_events.push(egui::Event::PointerMoved(pos));
                self.pending_events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            // ACTION_UP / ACTION_CANCEL
            1 | 3 => {
                self.pending_events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                });
                self.pending_events.push(egui::Event::PointerGone);
            }
            // ACTION_MOVE
            2 => {
                self.pending_events.push(egui::Event::PointerMoved(pos));
            }
            _ => {}
        }
        self.dirty = true;
    }

    pub fn push_text(&mut self, text: String) {
        if !text.is_empty() {
            self.pending_events.push(egui::Event::Text(text));
            self.dirty = true;
        }
    }

    pub fn import_toml(&mut self, stem: &str, content: String) {
        self.ui_state.apply_imported_toml(stem, content);
        self.dirty = true;
    }

    pub fn set_accessibility_active(&mut self, active: bool) {
        if self.ui_state.android_accessibility_active != active {
            self.ui_state.android_accessibility_active = active;
            self.dirty = true;
        }
    }

    pub fn set_in_stream(&mut self, in_stream: bool, host_name: &str, route_label: &str) {
        self.ui_state.in_stream = in_stream;
        self.ui_state.overlay.sidebar_open = false;
        self.ui_state.overlay.telemetry.host_name = host_name.to_string();
        self.ui_state.overlay.telemetry.route_label = route_label.to_string();
        self.dirty = true;
    }

    pub fn update_telemetry(&mut self, t: StreamHudTelemetry) {
        self.ui_state.overlay.telemetry = t;
        self.dirty = true;
    }

    pub fn toggle_sidebar(&mut self) -> bool {
        let open = self.ui_state.overlay.toggle_sidebar();
        self.dirty = true;
        open
    }

    /// Render one frame into `out_rgba` (`width * height * 4` premultiplied RGBA8) and return
    /// JSON actions for the Kotlin Activity.
    pub fn render_frame(
        &mut self,
        width: u32,
        height: u32,
        density: f32,
        out_rgba: &mut [u8],
    ) -> Vec<AndroidUiBridgeAction> {
        self.easytier.reap_expired();
        let scale = density.clamp(0.75, 4.0);
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width as f32 / scale, height as f32 / scale),
            )),
            events: std::mem::take(&mut self.pending_events),
            ..Default::default()
        };

        let mut raised = Vec::new();
        let snapshot = self.store.data().clone();
        let et_ref = self.easytier.clone();
        let out = self.egui_ctx.run(raw_input, |c| {
            raised = render_ui(c, &mut self.ui_state, &snapshot, &|id| et_ref.status(id));
        });

        self.apply_textures(&out.textures_delta);
        let prims = self.egui_ctx.tessellate(out.shapes, scale);
        rasterize_into(width, height, scale, &prims, &self.textures, out_rgba);
        self.dirty = false;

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

    fn apply_textures(&mut self, delta: &TexturesDelta) {
        for (id, img) in &delta.set {
            let (w, h, rgba): (usize, usize, Vec<u8>) = match &img.image {
                ImageData::Color(c) => (
                    c.size[0],
                    c.size[1],
                    c.pixels.iter().flat_map(|p| p.to_array()).collect(),
                ),
                ImageData::Font(f) => (
                    f.size[0],
                    f.size[1],
                    f.srgba_pixels(None).flat_map(|c| c.to_array()).collect(),
                ),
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
                    continue;
                }
            }
            self.textures.insert(*id, Tex { w, h, rgba });
        }
        for id in &delta.free {
            self.textures.remove(id);
        }
    }
}

fn rasterize_into(
    width: u32,
    height: u32,
    ppp: f32,
    prims: &[ClippedPrimitive],
    textures: &HashMap<TextureId, Tex>,
    out: &mut [u8],
) {
    let need = (width as usize) * (height as usize) * 4;
    if out.len() < need {
        return;
    }
    out[..need].fill(0);
    let w_i = width as i32;
    let h_i = height as i32;

    for prim in prims {
        let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive else {
            continue;
        };
        let cx0 = ((prim.clip_rect.min.x * ppp).floor() as i32).clamp(0, w_i);
        let cy0 = ((prim.clip_rect.min.y * ppp).floor() as i32).clamp(0, h_i);
        let cx1 = ((prim.clip_rect.max.x * ppp).ceil() as i32).clamp(0, w_i);
        let cy1 = ((prim.clip_rect.max.y * ppp).ceil() as i32).clamp(0, h_i);
        if cx1 <= cx0 || cy1 <= cy0 {
            continue;
        }
        let tex = textures.get(&mesh.texture_id);
        for tri in mesh.indices.chunks_exact(3) {
            let v0 = mesh.vertices[tri[0] as usize];
            let v1 = mesh.vertices[tri[1] as usize];
            let v2 = mesh.vertices[tri[2] as usize];
            let (x0, y0) = (v0.pos.x * ppp, v0.pos.y * ppp);
            let (x1, y1) = (v1.pos.x * ppp, v1.pos.y * ppp);
            let (x2, y2) = (v2.pos.x * ppp, v2.pos.y * ppp);
            let bx0 = (x0.min(x1).min(x2).floor() as i32).max(cx0);
            let by0 = (y0.min(y1).min(y2).floor() as i32).max(cy0);
            let bx1 = (x0.max(x1).max(x2).ceil() as i32).min(cx1);
            let by1 = (y0.max(y1).max(y2).ceil() as i32).min(cy1);
            if bx1 <= bx0 || by1 <= by0 {
                continue;
            }
            let area = (x2 - x0) * (y1 - y0) - (y2 - y0) * (x1 - x0);
            if area.abs() < 1e-6 {
                continue;
            }
            let inv = 1.0 / area;
            let c0 = v0.color.to_array();
            let c1 = v1.color.to_array();
            let c2 = v2.color.to_array();
            for py in by0..by1 {
                let sy = py as f32 + 0.5;
                let row = (py as usize) * (width as usize) * 4;
                for px in bx0..bx1 {
                    let sx = px as f32 + 0.5;
                    let w0 = ((sx - x1) * (y2 - y1) - (sy - y1) * (x2 - x1)) * inv;
                    let w1 = ((sx - x2) * (y0 - y2) - (sy - y2) * (x0 - x2)) * inv;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                        continue;
                    }
                    let mut sr = w0 * c0[0] as f32 + w1 * c1[0] as f32 + w2 * c2[0] as f32;
                    let mut sg = w0 * c0[1] as f32 + w1 * c1[1] as f32 + w2 * c2[1] as f32;
                    let mut sb = w0 * c0[2] as f32 + w1 * c1[2] as f32 + w2 * c2[2] as f32;
                    let mut sa = w0 * c0[3] as f32 + w1 * c1[3] as f32 + w2 * c2[3] as f32;
                    if let Some(t) = tex {
                        if t.w > 0 && t.h > 0 {
                            let u = w0 * v0.uv.x + w1 * v1.uv.x + w2 * v2.uv.x;
                            let v = w0 * v0.uv.y + w1 * v1.uv.y + w2 * v2.uv.y;
                            let tx = ((u * t.w as f32).floor() as usize).min(t.w - 1);
                            let ty = ((v * t.h as f32).floor() as usize).min(t.h - 1);
                            let ti = (ty * t.w + tx) * 4;
                            sr = sr * t.rgba[ti] as f32 / 255.0;
                            sg = sg * t.rgba[ti + 1] as f32 / 255.0;
                            sb = sb * t.rgba[ti + 2] as f32 / 255.0;
                            sa = sa * t.rgba[ti + 3] as f32 / 255.0;
                        }
                    }
                    let a = sa.clamp(0.0, 255.0) as u32;
                    if a == 0 {
                        continue;
                    }
                    let o = row + (px as usize) * 4;
                    let inv_a = 255 - a;
                    out[o] = ((sr.clamp(0.0, 255.0) as u32) + (out[o] as u32 * inv_a) / 255)
                        .min(255) as u8;
                    out[o + 1] = ((sg.clamp(0.0, 255.0) as u32)
                        + (out[o + 1] as u32 * inv_a) / 255)
                        .min(255) as u8;
                    out[o + 2] = ((sb.clamp(0.0, 255.0) as u32)
                        + (out[o + 2] as u32 * inv_a) / 255)
                        .min(255) as u8;
                    out[o + 3] = (a + (out[o + 3] as u32 * inv_a) / 255).min(255) as u8;
                }
            }
        }
    }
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
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeTouch(
        _env: EnvUnowned,
        _this: JObject,
        action: jint,
        x_dp: jfloat,
        y_dp: jfloat,
    ) {
        with_runtime(|rt| rt.push_touch(action, x_dp, y_dp));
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
    pub extern "system" fn Java_io_unom_punktfunk_custom_CustomUiBridge_nativeRenderFrame<'local>(
        mut env: EnvUnowned<'local>,
        _this: JObject<'local>,
        width: jint,
        height: jint,
        density: jfloat,
        rgba_out: JByteArray<'local>,
    ) -> JString<'local> {
        env.with_env(|env| -> jni::errors::Result<JString<'local>> {
            let w = width.max(1) as u32;
            let h = height.max(1) as u32;
            let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
            let actions = with_runtime(|rt| rt.render_frame(w, h, density, &mut buf))
                .unwrap_or_default();
            let signed: Vec<i8> = buf.into_iter().map(|b| b as i8).collect();
            let _ = env.set_byte_array_region(&rgba_out, 0, &signed);
            let json = serde_json::to_string(&actions).unwrap_or_else(|_| "[]".into());
            env.new_string(json)
        })
        .resolve::<jni::errors::LogErrorAndDefault>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_runtime_renders_egui_and_imports_toml_cleanly() {
        let dir = std::env::temp_dir().join(format!(
            "pf-android-ui-test-{}",
            pf_custom_client_core::model::new_id("a")
        ));
        let mut rt = AndroidCustomRuntime::open(dir.clone()).unwrap();
        rt.set_accessibility_active(true);
        rt.import_toml("OfficeMesh", "[network_identity]\nnetwork_name=\"office\"\n".into());
        let mut rgba = vec![0u8; 400 * 240 * 4];
        let actions = rt.render_frame(400, 240, 1.5, &mut rgba);
        assert!(actions.is_empty());
        assert!(rgba.iter().any(|&b| b > 0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
