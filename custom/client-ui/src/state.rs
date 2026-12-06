//! Shared UI state and typed actions emitted by `custom/client-ui` to platform shells.

use crate::overlay::StreamOverlayState;
use pf_custom_client_core::{
    AppSettings, AuthErrorKind, ConnectProgress, CredentialTtlChoice, EasyTierNetworkProfile,
    HostAddress, HostEntry, MouseMode, StatsHudMode, StreamPrefs, DEFAULT_PUNKTFUNK_PORT,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlatformKind {
    Desktop,
    Android,
}

/// System bar, display cutout, and IME safe-area insets in logical points (dp).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SafeInsets {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveTab {
    Hosts,
    EasyTierNetworks,
    Settings,
}

/// One-tap desktop key combos exposed in the Android in-stream sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecialKeyCombo {
    Esc,
    Win,
    AltTab,
    CtrlAltDel,
}

/// Live failover modal state while connecting to a host.
#[derive(Clone, Debug)]
pub struct ConnectingModalState {
    pub host_id: String,
    pub host_name: String,
    pub mode_label: String,
    pub steps: Vec<ConnectProgress>,
}

/// Master-password pairing / renewal modal opened when a reachable host returns
/// `Unpaired` or `CredentialExpired`.
#[derive(Clone, Debug)]
pub struct PairingModalState {
    pub host_id: String,
    pub host_name: String,
    pub address: HostAddress,
    pub reason: AuthErrorKind,
    pub verified_fingerprint: Option<String>,
    pub password_input: String,
    pub reveal_password: bool,
    pub ttl_choice: CredentialTtlChoice,
    pub submitting: bool,
    pub error_message: Option<String>,
}

/// Inline form state for adding or editing a [`HostAddress`].
#[derive(Clone, Debug)]
pub struct AddressDraft {
    pub editing_id: Option<String>,
    pub is_easytier: bool,
    pub label: String,
    pub host_or_ip: String,
    pub et_net_id: String,
    pub port_text: String,
}

impl Default for AddressDraft {
    fn default() -> Self {
        Self {
            editing_id: None,
            is_easytier: false,
            label: String::new(),
            host_or_ip: String::new(),
            et_net_id: String::new(),
            port_text: DEFAULT_PUNKTFUNK_PORT.to_string(),
        }
    }
}

/// Modal draft for creating a new host entry.
#[derive(Clone, Debug)]
pub struct AddHostDraft {
    pub name: String,
    pub first_is_easytier: bool,
    pub first_host_or_ip: String,
    pub first_et_net_id: String,
    pub first_port_text: String,
    pub first_label: String,
}

impl Default for AddHostDraft {
    fn default() -> Self {
        Self {
            name: String::new(),
            first_is_easytier: false,
            first_host_or_ip: String::new(),
            first_et_net_id: String::new(),
            first_port_text: DEFAULT_PUNKTFUNK_PORT.to_string(),
            first_label: "Home LAN".to_string(),
        }
    }
}

/// Actions emitted by `custom/client-ui` and executed by `client-win` or `client-android`.
#[derive(Clone, Debug)]
pub enum UiAction {
    // Launcher & Host management
    AddHost(HostEntry),
    SaveHost(HostEntry),
    DeleteHost(String),
    ForgetHostCredential(String),
    ConnectAuto(String),
    ConnectSpecific {
        host_id: String,
        address_id: String,
    },
    CancelConnect,
    SubmitMasterPair {
        host_id: String,
        address: HostAddress,
        password: String,
        ttl_choice: CredentialTtlChoice,
    },

    // EasyTier TOML profiles
    SaveEasyTierProfile(EasyTierNetworkProfile),
    DeleteEasyTierProfile(String),
    PickTomlFile,

    // Settings & Android onboarding
    SaveSettings(AppSettings),
    OpenAndroidAppInfo,
    OpenAndroidAccessibilitySettings,

    // Live mid-stream sidebar controls
    SidebarToggled(bool),
    UpdateLiveStreamPrefs(StreamPrefs),
    SetMouseMode(MouseMode),
    SetClipboardSync(bool),
    SetMicrophone(bool),
    SetStatsHud(StatsHudMode),
    ToggleSoftKeyboard,
    SendSpecialKey(SpecialKeyCombo),
    ReleaseMouse,
    DisconnectStream,
}

/// Complete mutable UI state shared across Windows portable and Android clients.
pub struct AppUiState {
    pub platform: PlatformKind,
    pub in_stream: bool,
    pub active_tab: ActiveTab,
    pub selected_host_id: Option<String>,
    pub host_name_draft: String,
    pub address_draft: Option<AddressDraft>,
    pub add_host_modal: Option<AddHostDraft>,
    pub connecting_modal: Option<ConnectingModalState>,
    pub pairing_modal: Option<PairingModalState>,
    pub banner_error: Option<String>,

    // EasyTier TOML editor state
    pub selected_et_id: Option<String>,
    pub et_name_draft: String,
    pub et_toml_draft: String,

    // Settings draft
    pub settings_draft: Option<AppSettings>,

    // Android hardware keyboard AccessibilityService live status
    pub android_accessibility_active: bool,

    // System bar, cutout, and IME insets in logical points (dp)
    pub safe_insets: SafeInsets,

    // In-stream AssistiveTouch dock + slide-over sidebar + HUD
    pub overlay: StreamOverlayState,
}

impl AppUiState {
    pub fn new(platform: PlatformKind) -> Self {
        Self {
            platform,
            in_stream: false,
            active_tab: ActiveTab::Hosts,
            selected_host_id: None,
            host_name_draft: String::new(),
            address_draft: None,
            add_host_modal: None,
            connecting_modal: None,
            pairing_modal: None,
            banner_error: None,
            selected_et_id: None,
            et_name_draft: String::new(),
            et_toml_draft: String::new(),
            settings_draft: None,
            android_accessibility_active: false,
            safe_insets: SafeInsets::default(),
            overlay: StreamOverlayState::default(),
        }
    }

    pub fn select_easytier_profile(&mut self, profile: &EasyTierNetworkProfile) {
        self.selected_et_id = Some(profile.id.clone());
        self.et_name_draft = profile.name.clone();
        self.et_toml_draft = profile.raw_toml.clone();
    }

    pub fn apply_imported_toml(&mut self, filename_stem: &str, toml_text: String) {
        if self.et_name_draft.trim().is_empty() {
            self.et_name_draft = filename_stem.to_string();
        }
        self.et_toml_draft = toml_text;
    }

    /// True whenever the in-stream sidebar is expanded and pointer capture should be released.
    pub fn wants_pointer_release(&self) -> bool {
        self.in_stream && self.overlay.sidebar_open
    }
}
