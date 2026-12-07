//! Cross-platform Simplified Chinese (zh-Hans) CJK and vector symbol fallback font loading for egui.
//!
//! Font collections like `NotoSansCJK-Regular.ttc` and `PingFang.ttc` place non-SC variants
//! (e.g. Japanese at index 0 in Noto CJK) before Simplified Chinese. We inspect the OpenType
//! TTC `name` table to pick the exact Simplified Chinese (`SC` / `Hans`) face index rather
//! than blindly loading index 0.

use egui::{FontData, FontDefinitions, FontFamily};
use std::path::Path;

/// Candidate system CJK font paths per platform, prioritizing Simplified Chinese (`zh-Hans`).
const SYSTEM_CJK_CANDIDATES: &[&str] = &[
    // Windows 10 / 11 (Simplified Chinese system fonts first; JP/KR only as last resort)
    r"C:\Windows\Fonts\msyh.ttc",
    r"C:\Windows\Fonts\msyh.ttf",
    r"C:\Windows\Fonts\Deng.ttf",
    r"C:\Windows\Fonts\simhei.ttf",
    r"C:\Windows\Fonts\simsun.ttc",
    // Android 10+ (explicit SC fonts and Noto CJK TTC whose SC face index is selected via `name` table)
    "/system/fonts/NotoSansSC-Regular.otf",
    "/system/fonts/SourceHanSansCN-Regular.otf",
    "/system/fonts/HarmonyOS_Sans_SC.ttf",
    "/system/fonts/HarmonyOS_Sans_SC_Regular.ttf",
    "/system/fonts/MiSans-Regular.ttf",
    "/system/fonts/MiSansVF.ttf",
    "/system/fonts/NotoSansCJK-Regular.ttc",
    "/system/fonts/NotoSerifCJK-Regular.ttc",
    "/system/fonts/DroidSansFallback.ttf",
    // Linux (explicit SC fonts, then Noto CJK TTC with SC face index resolution, then WQY)
    "/usr/share/fonts/opentype/noto/NotoSansSC-Regular.otf",
    "/usr/share/fonts/truetype/noto/NotoSansSC-Regular.ttf",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
    "/usr/share/fonts/opentype/unifont/unifont.otf",
    // macOS / iOS simulator (`PingFang.ttc` SC Regular face resolved via `name` table)
    "/System/Library/Fonts/PingFang.ttc",
    "/System/Library/Fonts/Hiragino Sans GB.ttc",
    // Windows fallback if Chinese language pack fonts are absent
    r"C:\Windows\Fonts\YuGothR.ttc",
    r"C:\Windows\Fonts\malgun.ttf",
];

/// Vector outline symbol fonts (avoiding bitmap emoji fonts) for sharp UI icons on all platforms.
const SYSTEM_SYMBOL_CANDIDATES: &[&str] = &[
    // Windows
    r"C:\Windows\Fonts\seguisym.ttf",
    // Android 10+
    "/system/fonts/NotoSansSymbols-Regular-Subsetted.ttf",
    "/system/fonts/NotoSansSymbols-Regular-Subsetted2.ttf",
    "/system/fonts/NotoSansSymbols-Regular.ttf",
    // Linux
    "/usr/share/fonts/truetype/noto/NotoSansSymbols2-Regular.ttf",
    "/usr/share/fonts/truetype/noto/NotoSansSymbols-Regular.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    // macOS
    "/System/Library/Fonts/Apple Symbols.ttf",
];

/// Install default fonts plus Simplified Chinese CJK and vector symbol fallbacks.
pub fn install_fonts(ctx: &egui::Context, bundled_cjk_bytes: Option<Vec<u8>>) -> bool {
    let mut defs = FontDefinitions::default();
    let cjk = bundled_cjk_bytes
        .and_then(|bytes| {
            let idx = select_sc_face_index(&bytes);
            if has_supported_outline_table(&bytes, idx) {
                Some((bytes, idx))
            } else {
                tracing::warn!(
                    face_index = idx,
                    "bundled CJK font lacks glyf/CFF1 outlines — trying system fallbacks"
                );
                None
            }
        })
        .or_else(|| load_first_cjk_font(SYSTEM_CJK_CANDIDATES));

    let loaded = if let Some((bytes, face_index)) = cjk {
        push_fallback(&mut defs, "cjk_fallback", bytes, face_index);
        true
    } else {
        tracing::warn!("no system CJK fallback font found; CJK glyphs may render as fallback boxes");
        false
    };

    // Load up to two vector symbol fonts (Android splits NotoSansSymbols into two subsets).
    let mut sym_idx = 0usize;
    for path in SYSTEM_SYMBOL_CANDIDATES {
        let p = Path::new(path);
        if p.is_file() {
            if let Ok(bytes) = std::fs::read(p) {
                tracing::info!(font = path, bytes = bytes.len(), "loaded symbol fallback font");
                push_fallback(&mut defs, &format!("sym_fallback_{sym_idx}"), bytes, 0);
                sym_idx += 1;
                if sym_idx >= 2 {
                    break;
                }
            }
        }
    }

    ctx.set_fonts(defs);
    loaded
}

fn push_fallback(defs: &mut FontDefinitions, name: &str, bytes: Vec<u8>, index: u32) {
    let mut data = FontData::from_owned(bytes);
    data.index = index;
    defs.font_data.insert(name.to_owned(), data.into());
    defs.families
        .entry(FontFamily::Proportional)
        .or_default()
        .push(name.to_owned());
    defs.families
        .entry(FontFamily::Monospace)
        .or_default()
        .push(name.to_owned());
}

fn load_first_cjk_font(candidates: &[&str]) -> Option<(Vec<u8>, u32)> {
    for path in candidates {
        let p = Path::new(path);
        if p.is_file() {
            if let Ok(bytes) = std::fs::read(p) {
                let face_index = select_sc_face_index(&bytes);
                if !has_supported_outline_table(&bytes, face_index) {
                    tracing::debug!(
                        font = path,
                        face_index,
                        "skipping CJK font without glyf/CFF1 outlines"
                    );
                    continue;
                }
                tracing::info!(
                    font = path,
                    bytes = bytes.len(),
                    face_index,
                    "loaded Simplified Chinese CJK fallback font"
                );
                return Some((bytes, face_index));
            }
        }
    }
    None
}

/// True when the selected SFNT/TTC face contains a `glyf` or `CFF ` table that `ab_glyph` can
/// rasterize (modern Apple `PingFang.ttc` builds can be CFF2-only).
fn has_supported_outline_table(bytes: &[u8], face_index: u32) -> bool {
    let face_off = if bytes.get(0..4) == Some(b"ttcf") {
        let Some(off) = read_u32_be(bytes, 12 + (face_index as usize) * 4) else {
            return false;
        };
        off as usize
    } else {
        0
    };
    let Some(num_tables) = read_u16_be(bytes, face_off + 4) else {
        return false;
    };
    for t in 0..(num_tables as usize).min(128) {
        let rec = face_off + 12 + t * 16;
        if let Some(tag) = bytes.get(rec..rec + 4) {
            if tag == b"glyf" || tag == b"CFF " {
                return true;
            }
        }
    }
    false
}

fn read_u16_be(bytes: &[u8], off: usize) -> Option<u16> {
    let slice = bytes.get(off..off + 2)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

fn read_u32_be(bytes: &[u8], off: usize) -> Option<u32> {
    let slice = bytes.get(off..off + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Inspect an OpenType TTC (`ttcf`) collection's `name` tables and return the face index that
/// best matches Simplified Chinese (`zh-Hans` / `SC`) Regular proportional text.
///
/// Returns `0` for standalone `.ttf`/`.otf` fonts or unparseable headers.
pub fn select_sc_face_index(bytes: &[u8]) -> u32 {
    if bytes.len() < 12 || &bytes[0..4] != b"ttcf" {
        return 0;
    }
    let Some(num_fonts) = read_u32_be(bytes, 8) else {
        return 0;
    };
    let count = (num_fonts as usize).min(64);
    let mut best_idx = 0u32;
    let mut best_score = i32::MIN;

    for idx in 0..count {
        let Some(face_off) = read_u32_be(bytes, 12 + idx * 4) else {
            break;
        };
        let names = read_face_names(bytes, face_off as usize);
        let score = score_sc_face(&names);
        if score > best_score {
            best_score = score;
            best_idx = idx as u32;
        }
    }
    best_idx
}

fn read_face_names(bytes: &[u8], face_off: usize) -> Vec<String> {
    let Some(num_tables) = read_u16_be(bytes, face_off + 4) else {
        return Vec::new();
    };
    let mut name_table_off = None;
    let mut name_table_len = 0usize;
    for t in 0..(num_tables as usize).min(128) {
        let rec = face_off + 12 + t * 16;
        if bytes.get(rec..rec + 4) == Some(b"name") {
            let Some(off) = read_u32_be(bytes, rec + 8) else {
                return Vec::new();
            };
            let Some(len) = read_u32_be(bytes, rec + 12) else {
                return Vec::new();
            };
            name_table_off = Some(off as usize);
            name_table_len = len as usize;
            break;
        }
    }
    let Some(name_off) = name_table_off else {
        return Vec::new();
    };
    let Some(table) = bytes.get(name_off..name_off.saturating_add(name_table_len)) else {
        return Vec::new();
    };
    let Some(count) = read_u16_be(table, 2) else {
        return Vec::new();
    };
    let Some(str_off) = read_u16_be(table, 4) else {
        return Vec::new();
    };
    let str_base = str_off as usize;

    let mut out = Vec::new();
    for i in 0..(count as usize).min(512) {
        let rec = 6 + i * 12;
        let (Some(platform), Some(name_id), Some(len), Some(off)) = (
            read_u16_be(table, rec),
            read_u16_be(table, rec + 6),
            read_u16_be(table, rec + 8),
            read_u16_be(table, rec + 10),
        ) else {
            break;
        };
        // Family (1), Subfamily (2), Full Name (4), PostScript (6), Typographic Family (16).
        if !matches!(name_id, 1 | 2 | 4 | 6 | 16) {
            continue;
        }
        let start = str_base + off as usize;
        let end = start + len as usize;
        let Some(raw) = table.get(start..end) else {
            continue;
        };
        let decoded = match platform {
            0 | 3 => decode_utf16_be(raw),
            1 => Some(String::from_utf8_lossy(raw).into_owned()),
            _ => None,
        };
        if let Some(s) = decoded {
            let trimmed = s.trim();
            if !trimmed.is_empty() && !out.iter().any(|prev| prev == trimmed) {
                out.push(trimmed.to_string());
            }
        }
    }
    out
}

fn decode_utf16_be(raw: &[u8]) -> Option<String> {
    if raw.is_empty() || raw.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = raw
        .chunks_exact(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .collect();
    Some(String::from_utf16_lossy(&units))
}

fn has_word_token(haystack: &str, token: &str) -> bool {
    haystack
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| w == token)
}

fn score_sc_face(names: &[String]) -> i32 {
    if names.is_empty() {
        return 0;
    }
    let joined_lower = names.join(" ").to_ascii_lowercase();
    let mut score = 0i32;

    // Strong Simplified Chinese regional signals.
    if has_word_token(&joined_lower, "sc")
        || joined_lower.contains("cjksc")
        || joined_lower.contains("hans")
        || joined_lower.contains("sans cn")
        || joined_lower.contains("sanscn")
        || joined_lower.contains("yahei")
        || joined_lower.contains("dengxian")
        || joined_lower.contains("simhei")
        || joined_lower.contains("simsun")
        || joined_lower.contains("hiragino sans gb")
        || joined_lower.contains("wqy")
        || names.iter().any(|n| n.contains("微软雅黑") || n.contains("苹方-简"))
    {
        score += 100;
    }

    // Penalize Japanese, Korean, Traditional Chinese, and Hong Kong regional variants.
    if has_word_token(&joined_lower, "jp")
        || joined_lower.contains("cjkjp")
        || has_word_token(&joined_lower, "kr")
        || joined_lower.contains("cjkkr")
        || has_word_token(&joined_lower, "tc")
        || joined_lower.contains("cjktc")
        || has_word_token(&joined_lower, "hk")
        || joined_lower.contains("cjkhk")
        || joined_lower.contains("hant")
    {
        score -= 80;
    }

    // Prefer proportional UI face over monospace face inside mixed collections (e.g. Noto CJK).
    if has_word_token(&joined_lower, "mono") || joined_lower.contains("monocjk") {
        score -= 20;
    }

    // Prefer Regular weight over Bold / Light / Medium / Thin / Black / Semibold / Italic.
    if has_word_token(&joined_lower, "regular") || has_word_token(&joined_lower, "normal") {
        score += 15;
    }
    for heavy in [
        "bold",
        "semibold",
        "medium",
        "light",
        "ultralight",
        "thin",
        "black",
        "heavy",
        "italic",
        "oblique",
    ] {
        if joined_lower.contains(heavy) {
            score -= 10;
        }
    }

    score
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_synthetic_ttc(face_names: &[&str]) -> Vec<u8> {
        let num_fonts = face_names.len();
        let header_len = 12 + num_fonts * 4;
        let mut out = Vec::new();
        out.extend_from_slice(b"ttcf");
        out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        out.extend_from_slice(&(num_fonts as u32).to_be_bytes());
        let offsets_pos = out.len();
        out.resize(header_len, 0);

        let mut face_offsets = Vec::with_capacity(num_fonts);
        for &name in face_names {
            let face_off = out.len() as u32;
            face_offsets.push(face_off);
            let name_table_off = face_off + 12 + 16;

            // SFNT header (1 table: `name`)
            out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
            out.extend_from_slice(&1u16.to_be_bytes());
            out.extend_from_slice(&[0u8; 6]);

            // Table record for `name`
            let utf16: Vec<u8> = name
                .encode_utf16()
                .flat_map(|u| u.to_be_bytes())
                .collect();
            let name_table_len = (6 + 12 + utf16.len()) as u32;
            out.extend_from_slice(b"name");
            out.extend_from_slice(&0u32.to_be_bytes());
            out.extend_from_slice(&name_table_off.to_be_bytes());
            out.extend_from_slice(&name_table_len.to_be_bytes());

            // `name` table (format 0, 1 record: platform 3, name_id 4 Full Name)
            out.extend_from_slice(&0u16.to_be_bytes());
            out.extend_from_slice(&1u16.to_be_bytes());
            out.extend_from_slice(&(6u16 + 12).to_be_bytes());
            out.extend_from_slice(&3u16.to_be_bytes()); // Windows platform
            out.extend_from_slice(&1u16.to_be_bytes()); // Unicode BMP
            out.extend_from_slice(&0x0409u16.to_be_bytes());
            out.extend_from_slice(&4u16.to_be_bytes()); // Full Name
            out.extend_from_slice(&(utf16.len() as u16).to_be_bytes());
            out.extend_from_slice(&0u16.to_be_bytes());
            out.extend_from_slice(&utf16);
        }

        for (i, off) in face_offsets.into_iter().enumerate() {
            out[offsets_pos + i * 4..offsets_pos + (i + 1) * 4]
                .copy_from_slice(&off.to_be_bytes());
        }
        out
    }

    #[test]
    fn picks_simplified_chinese_regular_from_noto_and_pingfang_ttcs() {
        let noto = build_synthetic_ttc(&[
            "Noto Sans CJK JP Regular",
            "Noto Sans CJK KR Regular",
            "Noto Sans CJK SC Regular",
            "Noto Sans CJK TC Regular",
            "Noto Sans CJK HK Regular",
            "Noto Sans Mono CJK SC Regular",
        ]);
        assert_eq!(select_sc_face_index(&noto), 2);

        let pingfang = build_synthetic_ttc(&[
            "PingFang HK Regular",
            "PingFang SC Semibold",
            "PingFang TC Regular",
            "PingFang SC Regular",
        ]);
        assert_eq!(select_sc_face_index(&pingfang), 3);

        // Non-TTC single font defaults to index 0.
        assert_eq!(select_sc_face_index(b"\x00\x01\x00\x00single-ttf"), 0);
    }

    #[test]
    fn picks_sc_index_2_on_installed_system_noto_cjk_ttc() {
        let path = Path::new("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc");
        if let Ok(bytes) = std::fs::read(path) {
            assert_eq!(select_sc_face_index(&bytes), 2);
        }
    }
}
