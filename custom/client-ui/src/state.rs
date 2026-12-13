//! Shared UI state and typed actions emitted by `custom/client-ui` to platform shells.

use crate::i18n::{tr, Lang};
use crate::overlay::StreamOverlayState;
use pf_custom_client_core::{
    AppSettings, AuthErrorKind, ConnectProgress, ConnectTarget, CredentialTtlChoice,
    EasyTierNetworkProfile, HostAddress, HostEntry, MouseMode, PairResultInfo, StatsHudMode,
    StreamPrefs, TouchMode, UiLanguage, DEFAULT_PUNKTFUNK_PORT,
};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlatformKind {
    Desktop,
    Android,
    Ios,
}

impl PlatformKind {
    /// True on touch-first mobile/tablet platforms (Android and iOS/iPadOS).
    pub const fn is_mobile(self) -> bool {
        matches!(self, Self::Android | Self::Ios)
    }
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

/// Bring-up stage displayed during the black-screen phase before the first decoded video frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamConnectStage {
    EstablishingSession = 1,
    NegotiatingDisplay = 2,
    StartingDecoder = 3,
    WaitingFirstFrame = 4,
}

impl StreamConnectStage {
    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::EstablishingSession),
            2 => Some(Self::NegotiatingDisplay),
            3 => Some(Self::StartingDecoder),
            4 => Some(Self::WaitingFirstFrame),
            _ => None,
        }
    }

    pub const fn step_index(self) -> u8 {
        self as u8
    }

    pub const fn label(self, lang: Lang) -> &'static str {
        match self {
            Self::EstablishingSession => tr(
                lang,
                "Establishing QUIC session...",
                "正在建立 QUIC 会话...",
            ),
            Self::NegotiatingDisplay => tr(
                lang,
                "Negotiating display & video codec...",
                "正在协商显示器与视频编码...",
            ),
            Self::StartingDecoder => tr(
                lang,
                "Initializing hardware video decoder...",
                "正在初始化硬件视频解码器...",
            ),
            Self::WaitingFirstFrame => tr(
                lang,
                "Waiting for first video frame...",
                "正在等待首帧画面...",
            ),
        }
    }
}

/// Live failover modal state while connecting to a host.
#[derive(Clone, Debug)]
pub struct ConnectingModalState {
    pub host_id: String,
    pub host_name: String,
    pub mode_label: String,
    pub steps: Vec<ConnectProgress>,
}

/// Authentication mechanism selected inside the pairing modal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PairingMethod {
    #[default]
    MasterPassword,
    HostPin,
}

/// A retry on the same host and address is a different submission.
#[derive(Clone, Debug)]
pub struct PairingAttempt(Arc<()>);

pub struct PairingCompletion {
    pub attempt: PairingAttempt,
    pub ttl: CredentialTtlChoice,
    pub result: Result<PairResultInfo, String>,
}

/// The View-Only override belongs to this connection, including any renewal.
#[derive(Clone, Debug)]
pub struct PairingModalState {
    pub host_id: String,
    pub host_name: String,
    pub address: HostAddress,
    pub view_only_override: Option<bool>,
    pub reason: AuthErrorKind,
    pub method: PairingMethod,
    pub verified_fingerprint: Option<String>,
    pub password_input: String,
    pub pin_input: String,
    pub reveal_password: bool,
    pub ttl_choice: CredentialTtlChoice,
    pub resume_prefs: Option<StreamPrefs>,
    pub pending: Option<PairingAttempt>,
    pub error_message: Option<String>,
}

impl PairingModalState {
    pub(crate) fn submit(&mut self) -> UiAction {
        let attempt = PairingAttempt(Arc::new(()));
        self.pending = Some(attempt.clone());
        self.error_message = None;
        let host_id = self.host_id.clone();
        let address = self.address.clone();
        match self.method {
            PairingMethod::MasterPassword => UiAction::SubmitMasterPair {
                attempt,
                host_id,
                address,
                password: self.password_input.clone(),
                ttl_choice: self.ttl_choice,
            },
            PairingMethod::HostPin => UiAction::SubmitPinPair {
                attempt,
                host_id,
                address,
                pin: self.pin_input.trim().to_string(),
            },
        }
    }
}

/// Text-editable numeric draft for Client Settings (avoids clunky touch sliders).
#[derive(Clone, Debug)]
pub struct SettingsFormDraft {
    pub device_name: String,
    pub sidebar_hotkey: String,
    pub direct_timeout_ms: String,
    pub easytier_cold_timeout_ms: String,
    pub easytier_warm_timeout_ms: String,
    pub easytier_keepalive_secs: String,
    pub easytier_wire_mtu: String,
    pub language: UiLanguage,
}

impl SettingsFormDraft {
    pub fn from_settings(s: &AppSettings) -> Self {
        Self {
            device_name: s.device_name.clone(),
            sidebar_hotkey: s.sidebar_hotkey.clone(),
            direct_timeout_ms: s.direct_timeout_ms.to_string(),
            easytier_cold_timeout_ms: s.easytier_cold_timeout_ms.to_string(),
            easytier_warm_timeout_ms: s.easytier_warm_timeout_ms.to_string(),
            easytier_keepalive_secs: s.easytier_keepalive_secs.to_string(),
            easytier_wire_mtu: s.easytier_wire_mtu.to_string(),
            language: s.language,
        }
    }

    pub fn to_settings(&self, base: &AppSettings) -> AppSettings {
        AppSettings {
            device_name: if self.device_name.trim().is_empty() {
                base.device_name.clone()
            } else {
                self.device_name.trim().to_string()
            },
            sidebar_hotkey: if self.sidebar_hotkey.trim().is_empty() {
                base.sidebar_hotkey.clone()
            } else {
                self.sidebar_hotkey.trim().to_string()
            },
            direct_timeout_ms: self
                .direct_timeout_ms
                .trim()
                .parse::<u64>()
                .unwrap_or(base.direct_timeout_ms)
                .clamp(500, 10_000),
            easytier_cold_timeout_ms: self
                .easytier_cold_timeout_ms
                .trim()
                .parse::<u64>()
                .unwrap_or(base.easytier_cold_timeout_ms)
                .clamp(4_000, 15_000),
            easytier_warm_timeout_ms: self
                .easytier_warm_timeout_ms
                .trim()
                .parse::<u64>()
                .unwrap_or(base.easytier_warm_timeout_ms)
                .clamp(1_000, 8_000),
            easytier_keepalive_secs: self
                .easytier_keepalive_secs
                .trim()
                .parse::<u64>()
                .unwrap_or(base.easytier_keepalive_secs)
                .clamp(60, 600),
            easytier_wire_mtu: self
                .easytier_wire_mtu
                .trim()
                .parse::<u16>()
                .unwrap_or(base.easytier_wire_mtu)
                .clamp(1200, 1280),
            language: self.language,
            record_sessions: base.record_sessions,
        }
    }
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
    ConnectAuto {
        host_id: String,
        view_only_override: Option<bool>,
    },
    ConnectSpecific {
        host_id: String,
        address_id: String,
        view_only_override: Option<bool>,
    },
    OpenPairModal {
        host_id: String,
        address: HostAddress,
        prefer_pin: bool,
    },
    CancelConnect,
    RefreshDisplays,
    TestAddress(String),
    SubmitMasterPair {
        attempt: PairingAttempt,
        host_id: String,
        address: HostAddress,
        password: String,
        ttl_choice: CredentialTtlChoice,
    },
    SubmitPinPair {
        attempt: PairingAttempt,
        host_id: String,
        address: HostAddress,
        pin: String,
    },

    // EasyTier TOML profiles & lifecycle
    SaveEasyTierProfile(EasyTierNetworkProfile),
    DeleteEasyTierProfile(String),
    WarmupEasyTier(String),
    TeardownEasyTier(String),
    TriggerEasyTierP2p {
        profile_id: String,
        target_ip: Option<String>,
    },
    PickTomlFile,

    // Settings, app updates & Android onboarding
    SaveSettings(AppSettings),
    RecordSessions(bool),
    ExportRecap(std::path::PathBuf),
    CheckAppUpdate,
    InstallAppUpdate,
    OpenAppReleaseNotes(String),
    OpenAndroidAppInfo,
    OpenAndroidAccessibilitySettings,
    SetAndroidKeyboardAccess(bool),

    // Live mid-stream controls
    SidebarToggled(bool),
    UpdateLiveStreamPrefs(StreamPrefs),
    SetMouseMode(MouseMode),
    SetTouchMode(TouchMode),
    SetViewOnly(bool),
    SetClipboardSync(bool),
    SetMicrophone(bool),
    SetStatsHud(StatsHudMode),
    ToggleFullscreen,
    SetFullscreen(bool),
    ToggleSoftKeyboard,
    HideSoftKeyboard,
    SendChord(Vec<u8>),
    ReleaseMouse,
    DisconnectStream,
}

/// Lifecycle phase of the in-app GitHub Releases updater (Android Settings).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AppUpdatePhase {
    #[default]
    Idle = 0,
    Checking = 1,
    UpToDate = 2,
    Available = 3,
    Downloading = 4,
    Verifying = 5,
    ReadyToInstall = 6,
    PermissionNeeded = 7,
    Error = 8,
}

impl AppUpdatePhase {
    pub fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Checking,
            2 => Self::UpToDate,
            3 => Self::Available,
            4 => Self::Downloading,
            5 => Self::Verifying,
            6 => Self::ReadyToInstall,
            7 => Self::PermissionNeeded,
            8 => Self::Error,
            _ => Self::Idle,
        }
    }
}

/// Live in-app update status rendered in the Settings tab.
#[derive(Clone, Debug, Default)]
pub struct AppUpdateState {
    pub current_version: String,
    pub phase: AppUpdatePhase,
    pub latest_version: Option<String>,
    pub notes_url: Option<String>,
    pub download_pct: u8,
    pub detail: Option<String>,
}

/// Complete mutable UI state shared across Windows portable and Android clients.
pub struct AppUiState {
    pub platform: PlatformKind,
    pub in_stream: bool,
    pub active_tab: ActiveTab,
    pub active_lang: Lang,
    pub system_locale: Option<String>,
    pub selected_host_id: Option<String>,
    pub host_name_draft: String,
    pub address_draft: Option<AddressDraft>,
    pub add_host_modal: Option<AddHostDraft>,
    pub connecting_modal: Option<ConnectingModalState>,
    pub pairing_modal: Option<PairingModalState>,
    pub banner_error: Option<String>,

    // Custom virtual display resolution draft for Host Detail
    pub custom_res_w: String,
    pub custom_res_h: String,
    pub(crate) benchmark: Option<crate::benchmark::Benchmark>,
    pub(crate) monitors: crate::connection::MonitorList,
    pub(crate) connection: crate::connection::Connections,
    pub(crate) recaps: crate::recap::Recaps,

    // EasyTier TOML editor state
    pub selected_et_id: Option<String>,
    pub et_name_draft: String,
    pub et_toml_draft: String,
    pub scroll_to_et_editor: bool,
    pub et_saved_notice: Option<String>,

    // Settings draft
    pub settings_draft: Option<SettingsFormDraft>,

    // In-app update check / APK download state (Android Settings)
    pub app_update: AppUpdateState,

    // Android hardware keyboard AccessibilityService live status
    pub android_accessibility_active: bool,
    pub android_keyboard_recovery: bool,
    pub android_keyboard_status: i32,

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
            active_lang: Lang::En,
            system_locale: None,
            selected_host_id: None,
            host_name_draft: String::new(),
            address_draft: None,
            add_host_modal: None,
            connecting_modal: None,
            pairing_modal: None,
            banner_error: None,
            custom_res_w: "1920".to_string(),
            custom_res_h: "1080".to_string(),
            benchmark: None,
            monitors: Default::default(),
            connection: Default::default(),
            recaps: Default::default(),
            selected_et_id: None,
            et_name_draft: String::new(),
            et_toml_draft: String::new(),
            scroll_to_et_editor: false,
            et_saved_notice: None,
            settings_draft: None,
            app_update: AppUpdateState::default(),
            android_accessibility_active: false,
            android_keyboard_recovery: false,
            android_keyboard_status: 0,
            safe_insets: SafeInsets::default(),
            overlay: StreamOverlayState::default(),
        }
    }

    /// A cancelled or replaced dialog owns no completion, even for the same endpoint.
    pub(crate) fn finish_pairing(
        &mut self,
        done: PairingCompletion,
        hosts: &mut [HostEntry],
    ) -> Option<crate::connection::Attempt> {
        let modal = self.pairing_modal.as_mut()?;
        if !Arc::ptr_eq(&modal.pending.as_ref()?.0, &done.attempt.0) {
            return None;
        }
        let info = match done.result {
            Ok(info) => info,
            Err(message) => {
                modal.pending = None;
                modal.error_message = Some(message);
                return None;
            }
        };
        let modal = self.pairing_modal.take()?;
        let host = hosts.iter_mut().find(|host| host.id == modal.host_id)?;
        host.pinned_fingerprint = Some(info.host_fingerprint_hex);
        host.credential_expires_at = info.expires_unix;
        host.last_ttl_choice = done.ttl;
        Some(crate::connection::Attempt::new(
            modal.host_id,
            ConnectTarget::SpecificAddress(modal.address.id().to_owned()),
            modal.view_only_override,
            modal.resume_prefs.unwrap_or_else(|| host.default_stream_prefs.clone()),
        ))
    }

    pub fn select_host(&mut self, host: &HostEntry) {
        self.selected_host_id = Some(host.id.clone());
        self.host_name_draft = host.name.clone();
        self.address_draft = None;
        if let pf_custom_client_core::ResolutionPref::Custom { width, height } =
            host.default_stream_prefs.resolution
        {
            self.custom_res_w = width.to_string();
            self.custom_res_h = height.to_string();
        }
        self.benchmark = None;
        self.monitors = Default::default();
    }

    pub fn select_easytier_profile(&mut self, profile: &EasyTierNetworkProfile) {
        self.selected_et_id = Some(profile.id.clone());
        self.et_name_draft = profile.name.clone();
        self.et_toml_draft = profile.raw_toml.clone();
        self.et_saved_notice = None;
    }

    pub fn apply_imported_toml(&mut self, filename_stem: &str, toml_text: String) {
        if self.et_name_draft.trim().is_empty() {
            self.et_name_draft = filename_stem.to_string();
        }
        self.et_toml_draft = toml_text;
    }

    /// Dismiss the innermost view before leaving the launcher.
    pub fn handle_back(&mut self) -> bool {
        if self.in_stream {
            self.overlay.toggle_sidebar();
            return true;
        }
        if self.add_host_modal.is_some() {
            self.add_host_modal = None;
            return true;
        }
        if self.pairing_modal.is_some() {
            self.pairing_modal = None;
            return true;
        }
        if self.connecting_modal.is_some() {
            self.cancel_connect();
            return true;
        }
        if self.testing_address() {
            self.benchmark = None;
            return true;
        }
        if self.address_draft.is_some() {
            self.address_draft = None;
            return true;
        }
        if self.active_tab == ActiveTab::Hosts && self.recaps.show {
            self.recaps.close();
            return true;
        }
        if self.selected_host_id.is_some() {
            self.selected_host_id = None;
            return true;
        }
        if self.active_tab != ActiveTab::Hosts {
            self.active_tab = ActiveTab::Hosts;
            return true;
        }
        false
    }

    /// True whenever pointer capture should be released (desktop sidebar, view-only, or connecting).
    pub fn wants_pointer_release(&self) -> bool {
        if !self.in_stream {
            return false;
        }
        if self.overlay.live_prefs.view_only || self.overlay.connecting_stage.is_some() {
            return true;
        }
        // On Android, opening the sidebar must not interfere with physical mouse capture.
        self.platform == PlatformKind::Desktop && self.overlay.sidebar_open
    }
}
