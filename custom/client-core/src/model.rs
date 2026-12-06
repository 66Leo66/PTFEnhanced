//! Core data structures for hosts, ordered multi-addresses, EasyTier profiles, and stream prefs.

pub use punktfunk_core::abr::drs::{BandwidthMode, DrsMode, DrsScale};
use punktfunk_core::quic::{
    StreamPolicy, BANDWIDTH_MODE_AUTO, BANDWIDTH_MODE_FIXED, EASYTIER_DEFAULT_WIRE_MTU,
    EASYTIER_MAX_WIRE_MTU, EASYTIER_MIN_WIRE_MTU,
};
use serde::{Deserialize, Serialize};

/// Punktfunk native `punktfunk/2` UDP port (`pf_host_config::listen::NATIVE_PORT`).
pub const DEFAULT_PUNKTFUNK_PORT: u16 = 9777;

/// Named global EasyTier network profile (`ETNet`) configured via raw TOML.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EasyTierNetworkProfile {
    pub id: String,
    pub name: String,
    pub raw_toml: String,
}

/// One ordered connection endpoint belonging to a [`HostEntry`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostAddress {
    Direct {
        id: String,
        label: Option<String>,
        host: String,
        #[serde(default = "default_port")]
        port: u16,
    },
    EasyTier {
        id: String,
        label: Option<String>,
        et_net_id: String,
        et_ip: String,
        #[serde(default = "default_port")]
        port: u16,
    },
}

fn default_port() -> u16 {
    DEFAULT_PUNKTFUNK_PORT
}

impl HostAddress {
    pub fn id(&self) -> &str {
        match self {
            Self::Direct { id, .. } | Self::EasyTier { id, .. } => id,
        }
    }

    pub fn label(&self) -> Option<&str> {
        match self {
            Self::Direct { label, .. } | Self::EasyTier { label, .. } => label.as_deref(),
        }
    }

    pub fn port(&self) -> u16 {
        match self {
            Self::Direct { port, .. } | Self::EasyTier { port, .. } => *port,
        }
    }

    pub fn is_easytier(&self) -> bool {
        matches!(self, Self::EasyTier { .. })
    }

    /// Short display summary like `"Direct 192.168.1.50:9777"` or `"EasyTier 10.126.126.2:9777"`.
    pub fn endpoint_display(&self) -> String {
        match self {
            Self::Direct { host, port, .. } => format!("{host}:{port}"),
            Self::EasyTier { et_ip, port, .. } => format!("{et_ip}:{port}"),
        }
    }
}

/// Target streaming framerate preference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetFps {
    Fps30,
    #[default]
    Fps60,
    Fps90,
    Fps120,
    Native,
}

impl TargetFps {
    pub const ALL: [Self; 5] = [
        Self::Fps30,
        Self::Fps60,
        Self::Fps90,
        Self::Fps120,
        Self::Native,
    ];

    pub const fn wire_max_fps(self) -> u32 {
        match self {
            Self::Fps30 => 30,
            Self::Fps60 => 60,
            Self::Fps90 => 90,
            Self::Fps120 => 120,
            Self::Native => 0,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fps30 => "30",
            Self::Fps60 => "60",
            Self::Fps90 => "90",
            Self::Fps120 => "120",
            Self::Native => "Native",
        }
    }
}

/// Pointer capture behavior during streaming.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseMode {
    #[default]
    Desktop,
    GameCapture,
}

/// Live performance stats overlay tier.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatsHudMode {
    #[default]
    Off,
    Compact,
    Detailed,
}

/// Credential lifetime requested during master-password pairing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialTtlChoice {
    Hours24,
    #[default]
    Days7,
    Days30,
    NoExpire,
}

impl CredentialTtlChoice {
    pub const ALL: [Self; 4] = [Self::Hours24, Self::Days7, Self::Days30, Self::NoExpire];

    pub const fn ttl_secs(self) -> Option<u64> {
        match self {
            Self::Hours24 => Some(24 * 3600),
            Self::Days7 => Some(7 * 24 * 3600),
            Self::Days30 => Some(30 * 24 * 3600),
            Self::NoExpire => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hours24 => "24 Hours",
            Self::Days7 => "7 Days",
            Self::Days30 => "30 Days",
            Self::NoExpire => "No Expire",
        }
    }
}

/// Pre-connect and live streaming controls for a host session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamPrefs {
    #[serde(default)]
    pub bandwidth_mode: BandwidthMode,
    /// Fixed target rate remembered when toggling between Auto and Fixed (kbps).
    #[serde(default = "default_fixed_kbps")]
    pub fixed_bitrate_kbps: u32,
    #[serde(default)]
    pub target_fps: TargetFps,
    #[serde(default)]
    pub quality_scale: DrsMode,
    /// Optional HEVC 4:4:4 chroma toggle for crisp office text.
    #[serde(default)]
    pub hevc_444: bool,
    #[serde(default)]
    pub mouse_mode: MouseMode,
    #[serde(default = "default_true")]
    pub clipboard_sync: bool,
    #[serde(default)]
    pub microphone_enabled: bool,
    #[serde(default)]
    pub stats_hud: StatsHudMode,
}

fn default_fixed_kbps() -> u32 {
    20_000
}

fn default_true() -> bool {
    true
}

impl Default for StreamPrefs {
    fn default() -> Self {
        Self {
            bandwidth_mode: BandwidthMode::Auto,
            fixed_bitrate_kbps: default_fixed_kbps(),
            target_fps: TargetFps::Fps60,
            quality_scale: DrsMode::Auto,
            hevc_444: false,
            mouse_mode: MouseMode::Desktop,
            clipboard_sync: true,
            microphone_enabled: false,
            stats_hud: StatsHudMode::Off,
        }
    }
}

impl StreamPrefs {
    /// Convert into the `punktfunk/2` live [`StreamPolicy`] wire frame.
    pub fn to_wire_policy(&self) -> StreamPolicy {
        let (bandwidth_mode, target_kbps) = match self.bandwidth_mode {
            BandwidthMode::Auto => (BANDWIDTH_MODE_AUTO, 0),
            BandwidthMode::Fixed(kbps) => (BANDWIDTH_MODE_FIXED, kbps.max(1_000)),
        };
        let scale_pct = match self.quality_scale {
            DrsMode::Auto => 0,
            DrsMode::Manual(scale) => scale.percent(),
        };
        StreamPolicy {
            max_fps: self.target_fps.wire_max_fps(),
            scale_pct,
            bandwidth_mode,
            target_kbps,
        }
    }

    pub fn is_auto_bandwidth(&self) -> bool {
        matches!(self.bandwidth_mode, BandwidthMode::Auto)
    }

    pub fn initial_bitrate_kbps(&self) -> u32 {
        match self.bandwidth_mode {
            BandwidthMode::Auto => 0,
            BandwidthMode::Fixed(kbps) => kbps.max(1_000),
        }
    }
}

/// Configured remote desktop / gaming host with one shared trust credential across all addresses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostEntry {
    pub id: String,
    pub name: String,
    /// Shared pinned host ECDSA SHA-256 hex fingerprint across every address in `addresses`.
    #[serde(default)]
    pub pinned_fingerprint: Option<String>,
    /// Unix timestamp in seconds when credential expires (`None` = no-expire).
    #[serde(default)]
    pub credential_expires_at: Option<i64>,
    /// Last TTL selection, pre-selected when renewing an expired credential.
    #[serde(default)]
    pub last_ttl_choice: CredentialTtlChoice,
    /// Ordered connection addresses tried sequentially on primary `Connect`.
    #[serde(default)]
    pub addresses: Vec<HostAddress>,
    #[serde(default)]
    pub default_stream_prefs: StreamPrefs,
}

impl HostEntry {
    /// Decode `pinned_fingerprint` hex into 32 raw bytes when present and valid.
    pub fn pinned_bytes(&self) -> Option<[u8; 32]> {
        let hex_str = self.pinned_fingerprint.as_deref()?;
        punktfunk_core::fp::parse_hex32(hex_str)
    }

    pub fn is_paired(&self) -> bool {
        self.pinned_bytes().is_some()
    }

    pub fn is_expired_at(&self, now_unix: i64) -> bool {
        self.is_paired()
            && self
                .credential_expires_at
                .is_some_and(|exp| now_unix >= exp)
    }

    pub fn move_address_up(&mut self, index: usize) -> bool {
        if index > 0 && index < self.addresses.len() {
            self.addresses.swap(index - 1, index);
            true
        } else {
            false
        }
    }

    pub fn move_address_down(&mut self, index: usize) -> bool {
        if index + 1 < self.addresses.len() {
            self.addresses.swap(index, index + 1);
            true
        } else {
            false
        }
    }

    pub fn reorder_address(&mut self, from: usize, to: usize) -> bool {
        if from >= self.addresses.len() || to >= self.addresses.len() || from == to {
            return false;
        }
        let item = self.addresses.remove(from);
        self.addresses.insert(to, item);
        true
    }
}

/// Global client application settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default = "default_direct_timeout_ms")]
    pub direct_timeout_ms: u64,
    #[serde(default = "default_easytier_cold_timeout_ms")]
    pub easytier_cold_timeout_ms: u64,
    #[serde(default = "default_easytier_warm_timeout_ms")]
    pub easytier_warm_timeout_ms: u64,
    /// Warm keepalive duration after stream disconnect (seconds, default 240s = 4 min).
    #[serde(default = "default_easytier_keepalive_secs")]
    pub easytier_keepalive_secs: u64,
    /// Conservative wire MTU cap for EasyTier tunnels (`1200..=1280`, default `1240`).
    #[serde(default = "default_easytier_mtu")]
    pub easytier_wire_mtu: u16,
    #[serde(default = "default_sidebar_hotkey")]
    pub sidebar_hotkey: String,
    #[serde(default = "default_device_name")]
    pub device_name: String,
}

fn default_direct_timeout_ms() -> u64 {
    2_500
}
fn default_easytier_cold_timeout_ms() -> u64 {
    9_000
}
fn default_easytier_warm_timeout_ms() -> u64 {
    3_000
}
fn default_easytier_keepalive_secs() -> u64 {
    240
}
fn default_easytier_mtu() -> u16 {
    EASYTIER_DEFAULT_WIRE_MTU
}
fn default_sidebar_hotkey() -> String {
    "Ctrl+Alt+Shift+O".to_string()
}
pub fn system_default_device_name() -> String {
    if let Ok(name) = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")) {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Ok(raw) = std::fs::read_to_string("/etc/hostname") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "PTFEnhanced-Client".to_string()
}

fn default_device_name() -> String {
    system_default_device_name()
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            direct_timeout_ms: default_direct_timeout_ms(),
            easytier_cold_timeout_ms: default_easytier_cold_timeout_ms(),
            easytier_warm_timeout_ms: default_easytier_warm_timeout_ms(),
            easytier_keepalive_secs: default_easytier_keepalive_secs(),
            easytier_wire_mtu: default_easytier_mtu(),
            sidebar_hotkey: default_sidebar_hotkey(),
            device_name: default_device_name(),
        }
    }
}

impl AppSettings {
    pub fn clamped_easytier_mtu(&self) -> u16 {
        self.easytier_wire_mtu
            .clamp(EASYTIER_MIN_WIRE_MTU, EASYTIER_MAX_WIRE_MTU)
    }
}

/// Root persisted client configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientConfigData {
    #[serde(default)]
    pub hosts: Vec<HostEntry>,
    #[serde(default)]
    pub easytier_profiles: Vec<EasyTierNetworkProfile>,
    #[serde(default)]
    pub settings: AppSettings,
}

/// Generate a compact random hex identifier for new hosts, addresses, or profiles.
pub fn new_id(prefix: &str) -> String {
    let mut buf = [0u8; 6];
    rand::Rng::fill_bytes(&mut rand::rng(), &mut buf);
    format!("{prefix}-{}", hex::encode(buf))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_address_reordering_preserves_order_and_shared_credential() {
        let mut host = HostEntry {
            id: "h1".into(),
            name: "Workstation".into(),
            pinned_fingerprint: Some("ab".repeat(32)),
            credential_expires_at: None,
            last_ttl_choice: CredentialTtlChoice::Days7,
            addresses: vec![
                HostAddress::Direct {
                    id: "a1".into(),
                    label: Some("LAN".into()),
                    host: "192.168.1.50".into(),
                    port: DEFAULT_PUNKTFUNK_PORT,
                },
                HostAddress::EasyTier {
                    id: "a2".into(),
                    label: Some("OfficeMesh".into()),
                    et_net_id: "et1".into(),
                    et_ip: "10.126.126.2".into(),
                    port: DEFAULT_PUNKTFUNK_PORT,
                },
                HostAddress::Direct {
                    id: "a3".into(),
                    label: Some("Public".into()),
                    host: "desk.example.com".into(),
                    port: DEFAULT_PUNKTFUNK_PORT,
                },
            ],
            default_stream_prefs: StreamPrefs::default(),
        };

        assert!(host.move_address_down(0));
        assert_eq!(host.addresses[0].id(), "a2");
        assert_eq!(host.addresses[1].id(), "a1");

        assert!(host.reorder_address(2, 0));
        assert_eq!(host.addresses[0].id(), "a3");
        assert!(host.is_paired());
    }
}
