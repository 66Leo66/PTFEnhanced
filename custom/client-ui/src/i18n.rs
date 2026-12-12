//! Lightweight English / Simplified Chinese localization for `custom/client-ui`.

use pf_custom_client_core::{CredentialTtlChoice, TargetFps, UiLanguage};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    En,
    ZhCn,
}

impl Lang {
    pub fn message<R>(self, text: impl FnOnce() -> R) -> R {
        let tag = match self {
            Self::En => "en",
            Self::ZhCn => "zh-Hans",
        };
        pf_l10n::with_language(tag, text)
    }

    /// Resolve the active UI language from user preference and optional OS locale hint.
    pub fn resolve(pref: UiLanguage, system_locale_hint: Option<&str>) -> Self {
        match pref {
            UiLanguage::En => Self::En,
            UiLanguage::ZhCn => Self::ZhCn,
            UiLanguage::Auto => {
                if let Some(tag) = system_locale_hint.filter(|s| !s.trim().is_empty()) {
                    return Self::from_locale_tag(tag);
                }
                if let Some(tag) = detect_env_locale() {
                    return Self::from_locale_tag(&tag);
                }
                Self::En
            }
        }
    }

    pub fn from_locale_tag(tag: &str) -> Self {
        let lower = tag.trim().to_ascii_lowercase();
        if lower.starts_with("zh") {
            Self::ZhCn
        } else {
            Self::En
        }
    }
}

fn detect_env_locale() -> Option<String> {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() && trimmed != "C" && trimmed != "POSIX" {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Select the localized static label for `lang`.
#[inline]
pub const fn tr(lang: Lang, en: &'static str, zh: &'static str) -> &'static str {
    match lang {
        Lang::En => en,
        Lang::ZhCn => zh,
    }
}

pub const fn ui_language_label(lang: Lang, choice: UiLanguage) -> &'static str {
    match choice {
        UiLanguage::Auto => tr(lang, "Auto (System)", "跟随系统"),
        UiLanguage::En => "English",
        UiLanguage::ZhCn => "简体中文",
    }
}

pub const fn ttl_label(lang: Lang, ttl: CredentialTtlChoice) -> &'static str {
    match ttl {
        CredentialTtlChoice::Hours24 => tr(lang, "24 Hours", "24 小时"),
        CredentialTtlChoice::Days7 => tr(lang, "7 Days", "7 天"),
        CredentialTtlChoice::Days30 => tr(lang, "30 Days", "30 天"),
        CredentialTtlChoice::NoExpire => tr(lang, "No Expire", "永不过期"),
    }
}

pub const fn fps_label(lang: Lang, fps: TargetFps) -> &'static str {
    match fps {
        TargetFps::Native => tr(lang, "Native", "原生"),
        TargetFps::Fps30 => "30",
        TargetFps::Fps60 => "60",
        TargetFps::Fps90 => "90",
        TargetFps::Fps120 => "120",
    }
}

pub fn format_expires_days(lang: Lang, days: i64) -> String {
    match lang {
        Lang::En => format!("Expires in {days}d"),
        Lang::ZhCn => format!("{days} 天后过期"),
    }
}

pub fn format_expires_hours(lang: Lang, hours: i64) -> String {
    match lang {
        Lang::En => format!("Expires in {hours}h"),
        Lang::ZhCn => format!("{hours} 小时后过期"),
    }
}

pub fn format_warm_secs(lang: Lang, secs: u64, compact: bool) -> String {
    match (lang, compact) {
        (Lang::En, true) => format!("ET {secs}s"),
        (Lang::En, false) => format!("Warm {secs}s"),
        (Lang::ZhCn, true) => format!("ET {secs}秒"),
        (Lang::ZhCn, false) => format!("保活 {secs}秒"),
    }
}

pub fn format_address_summary(lang: Lang, count: usize, types_joined: &str) -> String {
    match lang {
        Lang::En => format!("{count} address(es): {types_joined}"),
        Lang::ZhCn => format!("{count} 个地址：{types_joined}"),
    }
}

pub fn format_more_count(lang: Lang, extra: usize) -> String {
    match lang {
        Lang::En => format!("{extra} more"),
        Lang::ZhCn => format!("其余 {extra} 个"),
    }
}
