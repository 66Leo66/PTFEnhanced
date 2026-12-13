//! Pure-Rust premultiplied-alpha RGBA8 rasterizer for `egui::ClippedPrimitive` meshes.
//!
//! Produces exact premultiplied RGBA8 frames + dirty `vk::Rect2D` scissor bounds so
//! `pf-presenter`'s `OverlayPipe` composites only inked regions over the video swapchain with
//! zero external shader/pipeline compatibility issues on restricted Windows 10/11 & LTSC GPUs.

use ash::vk;
use egui::{ClippedPrimitive, ImageData, TextureId, TexturesDelta};
use std::collections::HashMap;

struct Texture {
    width: usize,
    height: usize,
    /// Premultiplied RGBA8 texels (`width * height * 4`).
    pixels: Vec<u8>,
}

/// CPU-side egui texture cache + premultiplied RGBA8 framebuffer rasterizer.
pub struct EguiRasterizer {
    textures: HashMap<TextureId, Texture>,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Default for EguiRasterizer {
    fn default() -> Self {
        Self::new()
    }
}

impl EguiRasterizer {
    pub fn new() -> Self {
        Self {
            textures: HashMap::new(),
            width: 0,
            height: 0,
            pixels: Vec::new(),
        }
    }

    pub fn apply_textures(&mut self, delta: &TexturesDelta) {
        for (id, image_delta) in &delta.set {
            let (src_w, src_h, src_rgba) = image_data_to_premul_rgba(&image_delta.image);
            if let Some([x0, y0]) = image_delta.pos {
                if let Some(tex) = self.textures.get_mut(id) {
                    for row in 0..src_h {
                        let dy = y0 + row;
                        if dy >= tex.height {
                            break;
                        }
                        let dst_start = (dy * tex.width + x0) * 4;
                        let src_start = row * src_w * 4;
                        let copy_w = src_w.min(tex.width.saturating_sub(x0)) * 4;
                        if copy_w > 0 {
                            tex.pixels[dst_start..dst_start + copy_w]
                                .copy_from_slice(&src_rgba[src_start..src_start + copy_w]);
                        }
                    }
                    continue;
                }
            }
            self.textures.insert(
                *id,
                Texture {
                    width: src_w,
                    height: src_h,
                    pixels: src_rgba,
                },
            );
        }
        for id in &delta.free {
            self.textures.remove(id);
        }
    }

    /// Draw clipped meshes into premultiplied RGBA8 pixels and bound the ink for Vulkan.
    /// Only opaque solid fills can replace a pixel without sampling or blending.
    pub fn rasterize(
        &mut self,
        width: u32,
        height: u32,
        pixels_per_point: f32,
        primitives: &[ClippedPrimitive],
    ) -> (&[u8], Vec<vk::Rect2D>) {
        let len = (width as usize).saturating_mul(height as usize).saturating_mul(4);
        if self.width != width || self.height != height || self.pixels.len() != len {
            self.width = width;
            self.height = height;
            self.pixels.resize(len, 0);
        }
        self.pixels.fill(0);

        let mut dirty_rects = Vec::new();
        let w_i32 = width as i32;
        let h_i32 = height as i32;

        for prim in primitives {
            let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive else {
                continue;
            };
            if mesh.indices.is_empty() || mesh.vertices.is_empty() {
                continue;
            }
            let clip_min_x = (prim.clip_rect.min.x * pixels_per_point).floor() as i32;
            let clip_min_y = (prim.clip_rect.min.y * pixels_per_point).floor() as i32;
            let clip_max_x = (prim.clip_rect.max.x * pixels_per_point).ceil() as i32;
            let clip_max_y = (prim.clip_rect.max.y * pixels_per_point).ceil() as i32;

            let cx0 = clip_min_x.clamp(0, w_i32);
            let cy0 = clip_min_y.clamp(0, h_i32);
            let cx1 = clip_max_x.clamp(0, w_i32);
            let cy1 = clip_max_y.clamp(0, h_i32);
            if cx1 <= cx0 || cy1 <= cy0 {
                continue;
            }

            let tex = self.textures.get(&mesh.texture_id);
            let mut mesh_min_x = cx1;
            let mut mesh_min_y = cy1;
            let mut mesh_max_x = cx0;
            let mut mesh_max_y = cy0;

            for tri in mesh.indices.chunks_exact(3) {
                let v0 = mesh.vertices[tri[0] as usize];
                let v1 = mesh.vertices[tri[1] as usize];
                let v2 = mesh.vertices[tri[2] as usize];

                let x0 = v0.pos.x * pixels_per_point;
                let y0 = v0.pos.y * pixels_per_point;
                let x1 = v1.pos.x * pixels_per_point;
                let y1 = v1.pos.y * pixels_per_point;
                let x2 = v2.pos.x * pixels_per_point;
                let y2 = v2.pos.y * pixels_per_point;

                let min_x = x0.min(x1).min(x2).floor() as i32;
                let min_y = y0.min(y1).min(y2).floor() as i32;
                let max_x = x0.max(x1).max(x2).ceil() as i32;
                let max_y = y0.max(y1).max(y2).ceil() as i32;

                let bx0 = min_x.max(cx0);
                let by0 = min_y.max(cy0);
                let bx1 = max_x.min(cx1);
                let by1 = max_y.min(cy1);
                if bx1 <= bx0 || by1 <= by0 {
                    continue;
                }

                let area = edge(x0, y0, x1, y1, x2, y2);
                if area.abs() < 1e-6 {
                    continue;
                }
                let inv_area = 1.0 / area;

                mesh_min_x = mesh_min_x.min(bx0);
                mesh_min_y = mesh_min_y.min(by0);
                mesh_max_x = mesh_max_x.max(bx1);
                mesh_max_y = mesh_max_y.max(by1);

                let c0 = v0.color.to_array();
                let c1 = v1.color.to_array();
                let c2 = v2.color.to_array();
                let solid = mesh.texture_id == TextureId::default()
                    && v0.color.is_opaque()
                    && c0 == c1
                    && c0 == c2
                    && [v0.uv, v1.uv, v2.uv] == [egui::epaint::WHITE_UV; 3];

                for py in by0..by1 {
                    let sy = py as f32 + 0.5;
                    let row_off = (py as usize) * (width as usize) * 4;
                    for px in bx0..bx1 {
                        let sx = px as f32 + 0.5;
                        let w0 = edge(x1, y1, x2, y2, sx, sy) * inv_area;
                        let w1 = edge(x2, y2, x0, y0, sx, sy) * inv_area;
                        let w2 = 1.0 - w0 - w1;
                        if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                            continue;
                        }

                        let off = row_off + (px as usize) * 4;
                        if solid {
                            self.pixels[off..off + 4].copy_from_slice(&c0);
                            continue;
                        }

                        // Vertex colors in egui are premultiplied sRGBA.
                        let mut sr = w0 * c0[0] as f32 + w1 * c1[0] as f32 + w2 * c2[0] as f32;
                        let mut sg = w0 * c0[1] as f32 + w1 * c1[1] as f32 + w2 * c2[1] as f32;
                        let mut sb = w0 * c0[2] as f32 + w1 * c1[2] as f32 + w2 * c2[2] as f32;
                        let mut sa = w0 * c0[3] as f32 + w1 * c1[3] as f32 + w2 * c2[3] as f32;

                        if let Some(t) = tex {
                            let u = w0 * v0.uv.x + w1 * v1.uv.x + w2 * v2.uv.x;
                            let v = w0 * v0.uv.y + w1 * v1.uv.y + w2 * v2.uv.y;
                            let [tr, tg, tb, ta] = sample_bilinear(t, u, v);
                            sr = sr * tr / 255.0;
                            sg = sg * tg / 255.0;
                            sb = sb * tb / 255.0;
                            sa = sa * ta / 255.0;
                        }

                        let a = sa.clamp(0.0, 255.0) as u32;
                        if a == 0 {
                            continue;
                        }
                        let inv_a = 255 - a;
                        let dr = self.pixels[off] as u32;
                        let dg = self.pixels[off + 1] as u32;
                        let db = self.pixels[off + 2] as u32;
                        let da = self.pixels[off + 3] as u32;

                        self.pixels[off] =
                            ((sr.clamp(0.0, 255.0) as u32) + (dr * inv_a) / 255).min(255) as u8;
                        self.pixels[off + 1] =
                            ((sg.clamp(0.0, 255.0) as u32) + (dg * inv_a) / 255).min(255) as u8;
                        self.pixels[off + 2] =
                            ((sb.clamp(0.0, 255.0) as u32) + (db * inv_a) / 255).min(255) as u8;
                        self.pixels[off + 3] = (a + (da * inv_a) / 255).min(255) as u8;
                    }
                }
            }

            if mesh_max_x > mesh_min_x && mesh_max_y > mesh_min_y {
                dirty_rects.push(vk::Rect2D {
                    offset: vk::Offset2D {
                        x: mesh_min_x,
                        y: mesh_min_y,
                    },
                    extent: vk::Extent2D {
                        width: (mesh_max_x - mesh_min_x) as u32,
                        height: (mesh_max_y - mesh_min_y) as u32,
                    },
                });
            }
        }

        (&self.pixels, merge_dirty_rects(dirty_rects))
    }
}

#[inline]
fn edge(ax: f32, ay: f32, bx: f32, by: f32, cx: f32, cy: f32) -> f32 {
    (cx - ax) * (by - ay) - (cy - ay) * (bx - ax)
}

#[inline]
fn sample_bilinear(tex: &Texture, u: f32, v: f32) -> [f32; 4] {
    if tex.width == 0 || tex.height == 0 {
        return [255.0; 4];
    }
    let fx = (u * tex.width as f32 - 0.5).clamp(0.0, (tex.width - 1) as f32);
    let fy = (v * tex.height as f32 - 0.5).clamp(0.0, (tex.height - 1) as f32);
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(tex.width - 1);
    let y1 = (y0 + 1).min(tex.height - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;

    let at = |x: usize, y: usize| -> [f32; 4] {
        let i = (y * tex.width + x) * 4;
        [
            tex.pixels[i] as f32,
            tex.pixels[i + 1] as f32,
            tex.pixels[i + 2] as f32,
            tex.pixels[i + 3] as f32,
        ]
    };
    let c00 = at(x0, y0);
    let c10 = at(x1, y0);
    let c01 = at(x0, y1);
    let c11 = at(x1, y1);

    let mut out = [0.0; 4];
    for ch in 0..4 {
        let top = c00[ch] + (c10[ch] - c00[ch]) * tx;
        let bot = c01[ch] + (c11[ch] - c01[ch]) * tx;
        out[ch] = top + (bot - top) * ty;
    }
    out
}

fn image_data_to_premul_rgba(img: &ImageData) -> (usize, usize, Vec<u8>) {
    match img {
        ImageData::Color(c) => {
            let mut out = Vec::with_capacity(c.pixels.len() * 4);
            for p in &c.pixels {
                out.extend_from_slice(&p.to_array());
            }
            (c.size[0], c.size[1], out)
        }
        ImageData::Font(f) => {
            let mut out = Vec::with_capacity(f.pixels.len() * 4);
            for c in f.srgba_pixels(None) {
                out.extend_from_slice(&c.to_array());
            }
            (f.size[0], f.size[1], out)
        }
    }
}

/// Collapse overlapping rects into a compact list (at most 16 rects for scissor efficiency).
fn merge_dirty_rects(rects: Vec<vk::Rect2D>) -> Vec<vk::Rect2D> {
    if rects.len() <= 8 {
        return rects;
    }
    let mut x0 = i32::MAX;
    let mut y0 = i32::MAX;
    let mut x1 = 0i32;
    let mut y1 = 0i32;
    for r in rects {
        x0 = x0.min(r.offset.x);
        y0 = y0.min(r.offset.y);
        x1 = x1.max(r.offset.x + r.extent.width as i32);
        y1 = y1.max(r.offset.y + r.extent.height as i32);
    }
    if x1 <= x0 || y1 <= y0 {
        Vec::new()
    } else {
        vec![vk::Rect2D {
            offset: vk::Offset2D { x: x0, y: y0 },
            extent: vk::Extent2D {
                width: (x1 - x0) as u32,
                height: (y1 - y0) as u32,
            },
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solid_fills_respect_clipping_textures_and_translucent_pixels() {
        use egui::{epaint::Mesh, pos2, Color32, Rect};

        let mut r = EguiRasterizer::new();
        r.textures.insert(
            TextureId::default(),
            Texture {
                width: 2,
                height: 1,
                pixels: vec![255, 255, 255, 255, 0, 255, 0, 255],
            },
        );
        let band = |x| Rect::from_min_max(pos2(x, 0.0), pos2(x + 4.0, 4.0));
        let surface = Rect::from_min_max(pos2(0.0, 0.0), pos2(12.0, 4.0));
        let mut mesh = Mesh::default();
        mesh.add_colored_rect(surface, Color32::from_rgb(32, 64, 96));
        mesh.add_colored_rect(band(4.0), Color32::from_rgba_premultiplied(128, 0, 0, 128));
        mesh.add_rect_with_uv(band(8.0), [pos2(1.0, 0.0); 2].into(), Color32::WHITE);
        let prim = ClippedPrimitive {
            clip_rect: surface.shrink(1.0),
            primitive: egui::epaint::Primitive::Mesh(mesh),
        };
        let (pixels, _) = r.rasterize(12, 4, 1.0, &[prim]);
        let pixel = |x: usize| &pixels[(12 + x) * 4..(13 + x) * 4];
        assert_eq!(pixel(0), [0; 4]);
        assert_eq!(pixel(1), [32, 64, 96, 255]);
        assert_eq!(pixel(5), [143, 31, 47, 255]);
        assert_eq!(pixel(9), [0, 255, 0, 255]);
        assert_eq!(pixel(11), [0; 4]);
    }

    #[test]
    fn rasterizer_renders_egui_output_with_valid_dirty_rects() {
        let ctx = egui::Context::default();
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320.0, 200.0),
                )),
                ..Default::default()
            },
            |c| {
                egui::CentralPanel::default().show(c, |ui| {
                    ui.label("PTFEnhanced");
                });
            },
        );
        let prims = ctx.tessellate(out.shapes, 1.0);
        let mut r = EguiRasterizer::new();
        r.apply_textures(&out.textures_delta);
        let (pixels, rects) = r.rasterize(320, 200, 1.0, &prims);
        assert_eq!(pixels.len(), 320 * 200 * 4);
        assert!(!rects.is_empty());
        assert!(pixels.iter().any(|&b| b > 0));
    }
}
