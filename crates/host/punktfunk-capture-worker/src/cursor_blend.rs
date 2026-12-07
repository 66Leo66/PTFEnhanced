//! Pure CPU blending for DXGI Desktop Duplication hardware cursors.
//!
//! `AcquireNextFrame` leaves hardware pointers out of the desktop surface. The DDA loop copies
//! only the cursor's clipped bounding box into a tiny staging texture, blends here, and uploads
//! that patch onto the composited frame. Kept platform-neutral so tests run on every OS.

#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

/// DXGI pointer shape type (`DXGI_OUTDUPL_POINTER_SHAPE_TYPE_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PointerKind {
    Monochrome,
    Color,
    MaskedColor,
}

/// Cached cursor bitmap returned by `GetFramePointerShape`.
#[derive(Clone, Debug)]
pub(crate) struct CursorShape {
    pub(crate) kind: PointerKind,
    pub(crate) width: u32,
    /// Actual drawn height in pixels (half of `ShapeInfo.Height` for monochrome cursors).
    pub(crate) height: u32,
    pub(crate) pitch: u32,
    pub(crate) data: Vec<u8>,
}

/// Clipped region of a cursor overlapping a frame of size `(frame_w, frame_h)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ClippedCursor {
    /// Destination origin on the frame.
    pub(crate) dst_x: u32,
    pub(crate) dst_y: u32,
    /// Source origin inside the cursor bitmap.
    pub(crate) src_x: u32,
    pub(crate) src_y: u32,
    /// Overlapping width and height, both strictly positive.
    pub(crate) w: u32,
    pub(crate) h: u32,
}

/// Clip a cursor at top-left `(pos_x, pos_y)` of size `(cur_w, cur_h)` against a frame.
pub(crate) fn clip_cursor(
    pos_x: i32,
    pos_y: i32,
    cur_w: u32,
    cur_h: u32,
    frame_w: u32,
    frame_h: u32,
) -> Option<ClippedCursor> {
    if cur_w == 0 || cur_h == 0 || frame_w == 0 || frame_h == 0 {
        return None;
    }
    let left = pos_x.max(0);
    let top = pos_y.max(0);
    let right = pos_x.saturating_add(cur_w as i32).min(frame_w as i32);
    let bottom = pos_y.saturating_add(cur_h as i32).min(frame_h as i32);
    if right <= left || bottom <= top {
        return None;
    }
    Some(ClippedCursor {
        dst_x: left as u32,
        dst_y: top as u32,
        src_x: (left - pos_x) as u32,
        src_y: (top - pos_y) as u32,
        w: (right - left) as u32,
        h: (bottom - top) as u32,
    })
}

/// Translucent neutral grey used for monochrome/masked invert pixels in straight-alpha GPU blend
/// (matches `pf_driver_proto::cursor::INVERT_RGBA`).
const INVERT_RGBA: [u8; 4] = [0x80, 0x80, 0x80, 0xAA];

/// Convert a DXGI pointer shape into tightly packed straight-alpha RGBA (`width * height * 4`).
/// Run once per cursor shape change so GPU `CursorBlendPass` draws each move with zero CPU stall.
pub(crate) fn shape_to_rgba(shape: &CursorShape) -> Vec<u8> {
    let w = shape.width as usize;
    let h = shape.height as usize;
    let pitch = shape.pitch as usize;
    let mut out = vec![0u8; w.saturating_mul(h).saturating_mul(4)];
    if w == 0 || h == 0 || pitch == 0 {
        return out;
    }
    match shape.kind {
        PointerKind::Monochrome => {
            for y in 0..h {
                let and_row = y * pitch;
                let xor_row = (y + h) * pitch;
                for x in 0..w {
                    let byte_off = x >> 3;
                    let mask = 0x80u8 >> (x & 7);
                    let Some(&and_b) = shape.data.get(and_row + byte_off) else {
                        continue;
                    };
                    let Some(&xor_b) = shape.data.get(xor_row + byte_off) else {
                        continue;
                    };
                    let px = &mut out[(y * w + x) * 4..(y * w + x) * 4 + 4];
                    match ((and_b & mask) != 0, (xor_b & mask) != 0) {
                        (false, false) => px.copy_from_slice(&[0, 0, 0, 0xFF]),
                        (false, true) => px.copy_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]),
                        (true, false) => {}
                        (true, true) => px.copy_from_slice(&INVERT_RGBA),
                    }
                }
            }
        }
        PointerKind::Color => {
            for y in 0..h {
                let src_row = y * pitch;
                for x in 0..w {
                    let Some(s) = shape.data.get(src_row + x * 4..src_row + x * 4 + 4) else {
                        continue;
                    };
                    let px = &mut out[(y * w + x) * 4..(y * w + x) * 4 + 4];
                    px[0] = s[2];
                    px[1] = s[1];
                    px[2] = s[0];
                    px[3] = s[3];
                }
            }
        }
        PointerKind::MaskedColor => {
            for y in 0..h {
                let src_row = y * pitch;
                for x in 0..w {
                    let Some(s) = shape.data.get(src_row + x * 4..src_row + x * 4 + 4) else {
                        continue;
                    };
                    let px = &mut out[(y * w + x) * 4..(y * w + x) * 4 + 4];
                    if s[3] == 0 {
                        px[0] = s[2];
                        px[1] = s[1];
                        px[2] = s[0];
                        px[3] = 0xFF;
                    } else if s[0] != 0 || s[1] != 0 || s[2] != 0 {
                        px.copy_from_slice(&INVERT_RGBA);
                    }
                }
            }
        }
    }
    out
}

/// Blend `shape` onto a tightly clipped BGRA8 patch (`row_pitch` bytes per row).
pub(crate) fn blend_bgra8(
    dst: &mut [u8],
    dst_pitch: usize,
    shape: &CursorShape,
    clip: ClippedCursor,
) {
    let pitch = shape.pitch as usize;
    let h = shape.height as usize;
    for row in 0..clip.h as usize {
        let sy = clip.src_y as usize + row;
        let dst_row = row * dst_pitch;
        if dst_row + (clip.w as usize) * 4 > dst.len() {
            break;
        }
        match shape.kind {
            PointerKind::Monochrome => {
                let and_row = sy * pitch;
                let xor_row = (sy + h) * pitch;
                for col in 0..clip.w as usize {
                    let sx = clip.src_x as usize + col;
                    let byte_off = sx >> 3;
                    let mask = 0x80u8 >> (sx & 7);
                    let Some(&and_b) = shape.data.get(and_row + byte_off) else {
                        continue;
                    };
                    let Some(&xor_b) = shape.data.get(xor_row + byte_off) else {
                        continue;
                    };
                    let px = &mut dst[dst_row + col * 4..dst_row + col * 4 + 4];
                    match ((and_b & mask) != 0, (xor_b & mask) != 0) {
                        (false, false) => px.copy_from_slice(&[0, 0, 0, 255]),
                        (false, true) => px.copy_from_slice(&[255, 255, 255, 255]),
                        (true, false) => {}
                        (true, true) => {
                            px[0] = 255 - px[0];
                            px[1] = 255 - px[1];
                            px[2] = 255 - px[2];
                        }
                    }
                }
            }
            PointerKind::Color => {
                let src_row = sy * pitch;
                for col in 0..clip.w as usize {
                    let sx = clip.src_x as usize + col;
                    let Some(s) = shape.data.get(src_row + sx * 4..src_row + sx * 4 + 4) else {
                        continue;
                    };
                    let a = u16::from(s[3]);
                    if a == 0 {
                        continue;
                    }
                    let px = &mut dst[dst_row + col * 4..dst_row + col * 4 + 4];
                    if a == 255 {
                        px[0] = s[0];
                        px[1] = s[1];
                        px[2] = s[2];
                        px[3] = 255;
                    } else {
                        let inv = 255 - a;
                        px[0] = ((u16::from(s[0]) * a + u16::from(px[0]) * inv + 127) / 255) as u8;
                        px[1] = ((u16::from(s[1]) * a + u16::from(px[1]) * inv + 127) / 255) as u8;
                        px[2] = ((u16::from(s[2]) * a + u16::from(px[2]) * inv + 127) / 255) as u8;
                        px[3] = 255;
                    }
                }
            }
            PointerKind::MaskedColor => {
                let src_row = sy * pitch;
                for col in 0..clip.w as usize {
                    let sx = clip.src_x as usize + col;
                    let Some(s) = shape.data.get(src_row + sx * 4..src_row + sx * 4 + 4) else {
                        continue;
                    };
                    let px = &mut dst[dst_row + col * 4..dst_row + col * 4 + 4];
                    if s[3] == 0 {
                        px[0] = s[0];
                        px[1] = s[1];
                        px[2] = s[2];
                        px[3] = 255;
                    } else {
                        px[0] ^= s[0];
                        px[1] ^= s[1];
                        px[2] ^= s[2];
                    }
                }
            }
        }
    }
}

/// Blend `shape` onto a tightly clipped RGBA16F scRGB patch (`dst_pitch` bytes per row).
pub(crate) fn blend_fp16(
    dst: &mut [u8],
    dst_pitch: usize,
    shape: &CursorShape,
    clip: ClippedCursor,
) {
    let pitch = shape.pitch as usize;
    let h = shape.height as usize;
    for row in 0..clip.h as usize {
        let sy = clip.src_y as usize + row;
        let dst_row = row * dst_pitch;
        if dst_row + (clip.w as usize) * 8 > dst.len() {
            break;
        }
        match shape.kind {
            PointerKind::Monochrome => {
                let and_row = sy * pitch;
                let xor_row = (sy + h) * pitch;
                for col in 0..clip.w as usize {
                    let sx = clip.src_x as usize + col;
                    let byte_off = sx >> 3;
                    let mask = 0x80u8 >> (sx & 7);
                    let Some(&and_b) = shape.data.get(and_row + byte_off) else {
                        continue;
                    };
                    let Some(&xor_b) = shape.data.get(xor_row + byte_off) else {
                        continue;
                    };
                    let px = &mut dst[dst_row + col * 8..dst_row + col * 8 + 8];
                    match ((and_b & mask) != 0, (xor_b & mask) != 0) {
                        (false, false) => write_fp16_rgb(px, 0.0, 0.0, 0.0),
                        (false, true) => write_fp16_rgb(px, 1.0, 1.0, 1.0),
                        (true, false) => {}
                        (true, true) => {
                            let (r, g, b) = read_fp16_rgb(px);
                            write_fp16_rgb(
                                px,
                                (1.0 - r.clamp(0.0, 1.0)).max(0.0),
                                (1.0 - g.clamp(0.0, 1.0)).max(0.0),
                                (1.0 - b.clamp(0.0, 1.0)).max(0.0),
                            );
                        }
                    }
                }
            }
            PointerKind::Color => {
                let src_row = sy * pitch;
                for col in 0..clip.w as usize {
                    let sx = clip.src_x as usize + col;
                    let Some(s) = shape.data.get(src_row + sx * 4..src_row + sx * 4 + 4) else {
                        continue;
                    };
                    if s[3] == 0 {
                        continue;
                    }
                    let px = &mut dst[dst_row + col * 8..dst_row + col * 8 + 8];
                    let sr = srgb_to_linear(s[2]);
                    let sg = srgb_to_linear(s[1]);
                    let sb = srgb_to_linear(s[0]);
                    if s[3] == 255 {
                        write_fp16_rgb(px, sr, sg, sb);
                    } else {
                        let a = f32::from(s[3]) / 255.0;
                        let inv = 1.0 - a;
                        let (dr, dg, db) = read_fp16_rgb(px);
                        write_fp16_rgb(px, sr * a + dr * inv, sg * a + dg * inv, sb * a + db * inv);
                    }
                }
            }
            PointerKind::MaskedColor => {
                let src_row = sy * pitch;
                for col in 0..clip.w as usize {
                    let sx = clip.src_x as usize + col;
                    let Some(s) = shape.data.get(src_row + sx * 4..src_row + sx * 4 + 4) else {
                        continue;
                    };
                    let px = &mut dst[dst_row + col * 8..dst_row + col * 8 + 8];
                    if s[3] == 0 {
                        write_fp16_rgb(
                            px,
                            srgb_to_linear(s[2]),
                            srgb_to_linear(s[1]),
                            srgb_to_linear(s[0]),
                        );
                    } else if s[0] != 0 || s[1] != 0 || s[2] != 0 {
                        let (dr, dg, db) = read_fp16_rgb(px);
                        let nr = linear_to_srgb_u8(dr) ^ s[2];
                        let ng = linear_to_srgb_u8(dg) ^ s[1];
                        let nb = linear_to_srgb_u8(db) ^ s[0];
                        write_fp16_rgb(
                            px,
                            srgb_to_linear(nr),
                            srgb_to_linear(ng),
                            srgb_to_linear(nb),
                        );
                    }
                }
            }
        }
    }
}

fn srgb_to_linear(v: u8) -> f32 {
    let s = f32::from(v) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb_u8(v: f32) -> u8 {
    let c = v.clamp(0.0, 1.0);
    let s = if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0 + 0.5).clamp(0.0, 255.0) as u8
}

fn read_fp16_rgb(px: &[u8]) -> (f32, f32, f32) {
    let r = f16_to_f32(u16::from_le_bytes([px[0], px[1]]));
    let g = f16_to_f32(u16::from_le_bytes([px[2], px[3]]));
    let b = f16_to_f32(u16::from_le_bytes([px[4], px[5]]));
    (r, g, b)
}

fn write_fp16_rgb(px: &mut [u8], r: f32, g: f32, b: f32) {
    px[0..2].copy_from_slice(&f32_to_f16(r).to_le_bytes());
    px[2..4].copy_from_slice(&f32_to_f16(g).to_le_bytes());
    px[4..6].copy_from_slice(&f32_to_f16(b).to_le_bytes());
    px[6..8].copy_from_slice(&0x3C00u16.to_le_bytes()); // 1.0f16
}

/// Convert IEEE 754 binary16 bits to `f32`.
pub(crate) fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exp = u32::from((bits >> 10) & 0x1F);
    let frac = u32::from(bits & 0x03FF);
    let f32_bits = if exp == 0 {
        if frac == 0 {
            sign
        } else {
            let mut e = 127 - 14;
            let mut f = frac;
            while (f & 0x0400) == 0 {
                f <<= 1;
                e -= 1;
            }
            sign | (e << 23) | ((f & 0x03FF) << 13)
        }
    } else if exp == 0x1F {
        sign | 0x7F80_0000 | (frac << 13)
    } else {
        sign | ((exp + 112) << 23) | (frac << 13)
    };
    f32::from_bits(f32_bits)
}

/// Convert `f32` to IEEE 754 binary16 bits (round-to-nearest-even).
pub(crate) fn f32_to_f16(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xFF) as i32;
    let frac = bits & 0x007F_FFFF;
    if exp == 0xFF {
        return sign | 0x7C00 | u16::from(frac != 0);
    }
    let unbiased = exp - 127 + 15;
    if unbiased >= 0x1F {
        return sign | 0x7C00;
    }
    if unbiased <= 0 {
        if unbiased < -10 {
            return sign;
        }
        let m = frac | 0x0080_0000;
        let shift = (14 - unbiased) as u32;
        let half = 1u32 << (shift - 1);
        let rounded = m + half - 1 + ((m >> shift) & 1);
        return sign | (rounded >> shift) as u16;
    }
    let rounded = frac + 0x0FFF + ((frac >> 13) & 1);
    if rounded >= 0x0080_0000 {
        return sign | (((unbiased + 1) as u16) << 10);
    }
    sign | ((unbiased as u16) << 10) | (rounded >> 13) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_handles_partial_and_out_of_bounds_cursors() {
        assert_eq!(clip_cursor(-10, -5, 32, 32, 1920, 1080), Some(ClippedCursor {
            dst_x: 0,
            dst_y: 0,
            src_x: 10,
            src_y: 5,
            w: 22,
            h: 27,
        }));
        assert_eq!(clip_cursor(1900, 1070, 32, 32, 1920, 1080), Some(ClippedCursor {
            dst_x: 1900,
            dst_y: 1070,
            src_x: 0,
            src_y: 0,
            w: 20,
            h: 10,
        }));
        assert_eq!(clip_cursor(1920, 0, 32, 32, 1920, 1080), None);
        assert_eq!(clip_cursor(-32, 0, 32, 32, 1920, 1080), None);
    }

    #[test]
    fn monochrome_cursor_draws_black_white_transparent_and_invert() {
        // 4x1 cursor: pixel 0=(0,0) black, 1=(0,1) white, 2=(1,0) keep, 3=(1,1) invert.
        let shape = CursorShape {
            kind: PointerKind::Monochrome,
            width: 4,
            height: 1,
            pitch: 1,
            data: vec![
                0b0011_0000, // AND
                0b0101_0000, // XOR
            ],
        };
        let mut dst = [
            10, 20, 30, 255, // -> black
            40, 50, 60, 255, // -> white
            70, 80, 90, 255, // -> unchanged
            100, 150, 200, 255, // -> inverted
        ];
        let clip = clip_cursor(0, 0, 4, 1, 4, 1).unwrap();
        blend_bgra8(&mut dst, 16, &shape, clip);
        assert_eq!(&dst[0..4], &[0, 0, 0, 255]);
        assert_eq!(&dst[4..8], &[255, 255, 255, 255]);
        assert_eq!(&dst[8..12], &[70, 80, 90, 255]);
        assert_eq!(&dst[12..16], &[155, 105, 55, 255]);
    }

    #[test]
    fn color_cursor_alpha_blends_bgra8() {
        let shape = CursorShape {
            kind: PointerKind::Color,
            width: 3,
            height: 1,
            pitch: 12,
            data: vec![
                200, 100, 50, 0, // transparent
                200, 100, 50, 255, // opaque
                200, 100, 0, 128, // ~50% alpha
            ],
        };
        let mut dst = [
            10, 20, 30, 255,
            10, 20, 30, 255,
            0, 0, 100, 255,
        ];
        let clip = clip_cursor(0, 0, 3, 1, 3, 1).unwrap();
        blend_bgra8(&mut dst, 12, &shape, clip);
        assert_eq!(&dst[0..4], &[10, 20, 30, 255]);
        assert_eq!(&dst[4..8], &[200, 100, 50, 255]);
        assert!((dst[8] as i32 - 100).abs() <= 1);
        assert!((dst[9] as i32 - 50).abs() <= 1);
        assert!((dst[10] as i32 - 50).abs() <= 1);
        assert_eq!(dst[11], 255);
    }

    #[test]
    fn masked_color_cursor_replaces_and_xors() {
        let shape = CursorShape {
            kind: PointerKind::MaskedColor,
            width: 3,
            height: 1,
            pitch: 12,
            data: vec![
                12, 34, 56, 0x00, // replace
                0, 0, 0, 0xFF, // XOR 0 -> transparent
                255, 255, 255, 0xFF, // XOR 255 -> invert
            ],
        };
        let mut dst = [
            1, 2, 3, 255,
            10, 20, 30, 255,
            100, 150, 200, 255,
        ];
        let clip = clip_cursor(0, 0, 3, 1, 3, 1).unwrap();
        blend_bgra8(&mut dst, 12, &shape, clip);
        assert_eq!(&dst[0..4], &[12, 34, 56, 255]);
        assert_eq!(&dst[4..8], &[10, 20, 30, 255]);
        assert_eq!(&dst[8..12], &[155, 105, 55, 255]);
    }

    #[test]
    fn fp16_roundtrip_and_blend() {
        for &v in &[0.0f32, 0.5, 1.0, 2.5, -0.25, 0.0001] {
            let rt = f16_to_f32(f32_to_f16(v));
            assert!((rt - v).abs() < 0.002, "v={v} rt={rt}");
        }
        let shape = CursorShape {
            kind: PointerKind::Color,
            width: 1,
            height: 1,
            pitch: 4,
            data: vec![0, 0, 255, 255], // opaque red in BGRA
        };
        let mut dst = [0u8; 8];
        let clip = clip_cursor(0, 0, 1, 1, 1, 1).unwrap();
        blend_fp16(&mut dst, 8, &shape, clip);
        let (r, g, b) = read_fp16_rgb(&dst);
        assert!((r - 1.0).abs() < 0.01);
        assert!(g.abs() < 0.01);
        assert!(b.abs() < 0.01);
    }

    #[test]
    fn shape_to_rgba_converts_all_dxgi_pointer_kinds() {
        let color = CursorShape {
            kind: PointerKind::Color,
            width: 2,
            height: 1,
            pitch: 8,
            data: vec![10, 20, 30, 255, 1, 2, 3, 0],
        };
        assert_eq!(shape_to_rgba(&color), vec![30, 20, 10, 255, 3, 2, 1, 0]);

        let mono = CursorShape {
            kind: PointerKind::Monochrome,
            width: 4,
            height: 1,
            pitch: 1,
            data: vec![0b0011_0000, 0b0101_0000],
        };
        assert_eq!(
            shape_to_rgba(&mono),
            vec![
                0, 0, 0, 255,
                255, 255, 255, 255,
                0, 0, 0, 0,
                INVERT_RGBA[0], INVERT_RGBA[1], INVERT_RGBA[2], INVERT_RGBA[3],
            ]
        );

        let masked = CursorShape {
            kind: PointerKind::MaskedColor,
            width: 3,
            height: 1,
            pitch: 12,
            data: vec![12, 34, 56, 0x00, 0, 0, 0, 0xFF, 255, 255, 255, 0xFF],
        };
        assert_eq!(
            shape_to_rgba(&masked),
            vec![
                56, 34, 12, 255,
                0, 0, 0, 0,
                INVERT_RGBA[0], INVERT_RGBA[1], INVERT_RGBA[2], INVERT_RGBA[3],
            ]
        );
    }
}
