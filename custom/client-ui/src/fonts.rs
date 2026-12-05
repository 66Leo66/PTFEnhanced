//! Cross-platform CJK fallback font loading for egui (Windows, Android, Linux, macOS).
//!
//! Ensures Chinese/Japanese/Korean host names, UI labels, and file paths render crisply without
//! missing-glyph tofu boxes on both portable Windows and sideloaded Android builds.

use egui::{FontData, FontDefinitions, FontFamily};
use std::path::Path;

/// Candidate system CJK font paths per platform, ordered by legibility and availability.
const SYSTEM_CJK_CANDIDATES: &[&str] = &[
    // Windows 10 / 11 (including LTSC)
    r"C:\Windows\Fonts\msyh.ttc",
    r"C:\Windows\Fonts\msyh.ttf",
    r"C:\Windows\Fonts\YuGothR.ttc",
    r"C:\Windows\Fonts\malgun.ttf",
    r"C:\Windows\Fonts\simhei.ttf",
    r"C:\Windows\Fonts\simsun.ttc",
    // Android 10+
    "/system/fonts/NotoSansCJK-Regular.ttc",
    "/system/fonts/NotoSerifCJK-Regular.ttc",
    "/system/fonts/DroidSansFallback.ttf",
    // Linux
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/opentype/unifont/unifont.otf",
    // macOS / iOS simulator
    "/System/Library/Fonts/PingFang.ttc",
    "/System/Library/Fonts/Hiragino Sans GB.ttc",
];

/// Install default fonts plus a CJK fallback font (caller-provided bundled bytes or OS system font).
pub fn install_fonts(ctx: &egui::Context, bundled_cjk_bytes: Option<Vec<u8>>) -> bool {
    let mut defs = FontDefinitions::default();
    let cjk_bytes = bundled_cjk_bytes.or_else(load_system_cjk_font);

    let loaded = if let Some(bytes) = cjk_bytes {
        defs.font_data
            .insert("cjk_fallback".to_owned(), FontData::from_owned(bytes).into());
        defs.families
            .entry(FontFamily::Proportional)
            .or_default()
            .push("cjk_fallback".to_owned());
        defs.families
            .entry(FontFamily::Monospace)
            .or_default()
            .push("cjk_fallback".to_owned());
        true
    } else {
        tracing::warn!("no system CJK fallback font found; CJK glyphs may render as fallback boxes");
        false
    };

    ctx.set_fonts(defs);
    loaded
}

fn load_system_cjk_font() -> Option<Vec<u8>> {
    for path in SYSTEM_CJK_CANDIDATES {
        let p = Path::new(path);
        if p.is_file() {
            if let Ok(bytes) = std::fs::read(p) {
                tracing::info!(font = path, bytes = bytes.len(), "loaded CJK fallback font");
                return Some(bytes);
            }
        }
    }
    None
}
