//! Shared cross-platform client core (`custom/client-core`).
//!
//! Owns host profiles, multi-address priority ordering, credential persistence, strict
//! `no-tun` EasyTier TOML sanitization and lifecycle management, and sequential failover
//! with immediate stop-on-auth-error semantics.

pub mod benchmark;
mod direct_lan;
pub mod displays;
pub mod easytier;
pub mod failover;
pub mod model;
pub mod recap;
pub mod route;
pub mod store;

pub use easytier::{
    format_bytes, format_concise_error, format_rate, sanitize_easytier_toml,
    sanitize_easytier_toml_for_warmup, EasyTierBackend, EasyTierManager, EasyTierNetworkTelemetry,
    EasyTierPeerInfo, EasyTierStatus, P2pStabilizeConfig, P2pStabilizeOutcome, PortForwardLease,
    SanitizedEasyTierConfig,
};
pub use failover::{
    AuthErrorKind, ConnectOutcome, ConnectProgress, ConnectTarget, DialAttemptResult,
    FailoverOrchestrator, HostDialer, LiveNativeDialer, PairResultInfo, ProbedHost,
};
pub use model::{
    AppSettings, BandwidthMode, ClientConfigData, CredentialTtlChoice, DisplayModePref, DrsMode,
    DrsScale, EasyTierNetworkProfile, HostAddress, HostEntry, MouseMode, ResolutionPref,
    StatsHudMode, StreamPrefs, TargetFps, TouchMode, UiLanguage, DEFAULT_PUNKTFUNK_PORT,
};
pub use store::ClientStore;
