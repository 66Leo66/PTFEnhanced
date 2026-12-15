//! Compact binary GPU draw-list format (`PFG1`) shared by Android GLES30 and iOS Metal shells.
//!
//! Serializes `egui` texture deltas, clipped triangle meshes, repaint hints, UI flags, and
//! serialized action payloads into a single little-endian byte buffer per frame.

use egui::{ClippedPrimitive, ImageData, TextureId, TexturesDelta};
use std::collections::HashMap;
use std::time::Duration;

/// Binary draw-list magic (`"PFG1"` little-endian).
pub const PFG1_MAGIC: u32 = 0x3147_4650;
pub const FLAG_WANTS_KEYBOARD: u32 = 1 << 0;
pub const FLAG_IN_STREAM: u32 = 1 << 1;
pub const FLAG_SIDEBAR_OPEN: u32 = 1 << 2;
pub const FLAG_CONNECTING: u32 = 1 << 3;

struct StoredTex {
    w: usize,
    h: usize,
    rgba: Vec<u8>,
}

/// Texture update queued for the platform GPU renderer.
pub struct TexUpload {
    pub id: TextureId,
    pub pos: Option<[u32; 2]>,
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// CPU mirror of active `egui` textures so surface recreations can re-upload every texture.
#[derive(Default)]
pub struct TextureMirror {
    textures: HashMap<TextureId, StoredTex>,
}

impl TextureMirror {
    /// Produce full uploads for every currently live texture (e.g. after GL/Metal context reset).
    pub fn snapshot_all(&self) -> Vec<TexUpload> {
        self.textures
            .iter()
            .map(|(id, t)| TexUpload {
                id: *id,
                pos: None,
                w: t.w as u32,
                h: t.h as u32,
                rgba: t.rgba.clone(),
            })
            .collect()
    }

    /// Apply one frame's `TexturesDelta` and return the incremental uploads to encode.
    pub fn apply(&mut self, delta: &TexturesDelta) -> Vec<TexUpload> {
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
            self.textures.insert(*id, StoredTex { w, h, rgba });
        }
        for id in &delta.free {
            self.textures.remove(id);
        }
        uploads
    }
}

/// Encode an `egui::TextureId` into a stable 64-bit GPU key.
pub fn encode_tex_id(id: TextureId) -> u64 {
    match id {
        TextureId::Managed(n) => n,
        TextureId::User(n) => n | (1u64 << 63),
    }
}

/// Convert `egui::FullOutput` viewport repaint hints into milliseconds (`0` = next vsync, `-1` = idle).
pub fn compute_repaint_delay_ms(out: &egui::FullOutput) -> i32 {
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

/// Pack one frame of textures, clipped meshes, and JSON actions into the `PFG1` binary format.
pub fn encode_packet(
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
    out.extend_from_slice(&PFG1_MAGIC.to_le_bytes());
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
