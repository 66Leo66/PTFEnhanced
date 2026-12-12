use sdl3::clipboard::ClipboardUtil;
use sdl3::keyboard::{Keycode, Mod};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyChord {
    key: Keycode,
    ctrl: bool,
    alt: bool,
    shift: bool,
    gui: bool,
}

impl KeyChord {
    pub fn load(binding: &str) -> Self {
        Self::parse(binding).unwrap_or_else(|| {
            Self::parse(&pf_custom_client_core::AppSettings::default().sidebar_hotkey)
                .expect("parse default sidebar shortcut")
        })
    }

    fn parse(binding: &str) -> Option<Self> {
        let mut parts = binding.split('+').map(str::trim);
        let key = Keycode::from_name(&parts.next_back()?.to_ascii_lowercase())?;
        let mut shortcut = Self::from_event(key, Mod::NOMOD);
        for name in parts {
            let flag = match name.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => &mut shortcut.ctrl,
                "alt" => &mut shortcut.alt,
                "shift" => &mut shortcut.shift,
                "win" | "super" | "meta" => &mut shortcut.gui,
                _ => return None,
            };
            if *flag {
                return None;
            }
            *flag = true;
        }
        Some(shortcut)
    }

    pub fn from_event(key: Keycode, mods: Mod) -> Self {
        Self {
            key,
            ctrl: mods.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD),
            alt: mods.intersects(Mod::LALTMOD | Mod::RALTMOD),
            shift: mods.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD),
            gui: mods.intersects(Mod::LGUIMOD | Mod::RGUIMOD),
        }
    }

    pub fn edit(self, clipboard: &ClipboardUtil) -> Option<egui::Event> {
        if !self.ctrl || self.alt || self.shift || self.gui {
            return None;
        }
        match self.key {
            Keycode::C => Some(egui::Event::Copy),
            Keycode::X => Some(egui::Event::Cut),
            Keycode::V => clipboard.clipboard_text().map_or_else(
                |e| {
                    tracing::warn!(error = %e, "clipboard read");
                    None
                },
                |text| Some(egui::Event::Paste(text.replace("\r\n", "\n"))),
            ),
            _ => None,
        }
    }
}

pub fn write_clipboard(clipboard: &ClipboardUtil, output: &egui::PlatformOutput) {
    for command in &output.commands {
        if let egui::OutputCommand::CopyText(text) = command {
            // SDL expects a single NUL-terminated string.
            if let Err(e) = clipboard.set_clipboard_text(&text.replace('\0', "")) {
                tracing::warn!(error = %e, "clipboard write");
            }
        }
    }
}
