//! Cross-platform CJK and vector symbol fallback font loading for egui.
//!
//! Ensures CJK text and UI icon glyphs render crisply without tofu boxes on Windows and Android.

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
    // Android 10+ (AOSP, Pixel, Xiaomi/HyperOS, Huawei/Honor, OPPO/Vivo/OnePlus, Samsung)
    "/system/fonts/NotoSansCJK-Regular.ttc",
    "/system/fonts/MiSansVF.ttf",
    "/system/fonts/HarmonyOS_Sans_SC.ttf",
    "/system/fonts/SourceHanSansCN-Regular.otf",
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

/// Install default fonts plus CJK and vector symbol fallbacks.
pub fn install_fonts(ctx: &egui::Context, bundled_cjk_bytes: Option<Vec<u8>>) -> bool {
    let mut defs = FontDefinitions::default();
    let cjk_bytes = bundled_cjk_bytes.or_else(|| load_first_font(SYSTEM_CJK_CANDIDATES, "CJK"));

    let loaded = if let Some(bytes) = cjk_bytes {
        push_fallback(&mut defs, "cjk_fallback", bytes);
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
                push_fallback(&mut defs, &format!("sym_fallback_{sym_idx}"), bytes);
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

fn push_fallback(defs: &mut FontDefinitions, name: &str, bytes: Vec<u8>) {
    defs.font_data
        .insert(name.to_owned(), FontData::from_owned(bytes).into());
    defs.families
        .entry(FontFamily::Proportional)
        .or_default()
        .push(name.to_owned());
    defs.families
        .entry(FontFamily::Monospace)
        .or_default()
        .push(name.to_owned());
}

fn load_first_font(candidates: &[&str], kind: &str) -> Option<Vec<u8>> {
    for path in candidates {
        let p = Path::new(path);
        if p.is_file() {
            if let Ok(bytes) = std::fs::read(p) {
                tracing::info!(font = path, bytes = bytes.len(), kind, "loaded fallback font");
                return Some(bytes);
            }
        }
    }
    None
}
