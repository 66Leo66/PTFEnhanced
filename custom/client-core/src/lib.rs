//! Shared cross-platform client core (`custom/client-core`).
//!
//! Owns host profiles, multi-address priority ordering, credential persistence, strict
//! `no-tun` EasyTier TOML sanitization and lifecycle management, and sequential failover
//! with immediate stop-on-auth-error semantics.

pub mod easytier;
pub mod failover;
pub mod model;
pub mod store;

pub use easytier::{
    format_concise_error, sanitize_easytier_toml, EasyTierBackend, EasyTierManager, EasyTierStatus,
    PortForwardLease, SanitizedEasyTierConfig,
};
pub use failover::{
    AuthErrorKind, ConnectOutcome, ConnectProgress, ConnectTarget, DialAttemptResult,
    FailoverOrchestrator, HostDialer, LiveNativeDialer, PairResultInfo, ProbedHost,
};
pub use model::{
    AppSettings, BandwidthMode, ClientConfigData, CredentialTtlChoice, DrsMode, DrsScale,
    EasyTierNetworkProfile, HostAddress, HostEntry, MouseMode, StatsHudMode, StreamPrefs,
    TargetFps, DEFAULT_PUNKTFUNK_PORT,
};
pub use store::ClientStore;
