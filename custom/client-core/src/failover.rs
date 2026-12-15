//! Sequential multi-address failover engine and master-password pairing coordinator.
//!
//! Enforces strict user-configured address order (`0..N`) on primary `Connect`, direct bypass on
//! per-address `Connect`, immediate stop-on-auth-error (`Unpaired` / `CredentialExpired`) so the
//! client opens the master-password dialog on the reachable address, EasyTier MTU capping, and
//! PyroWave exclusion over EasyTier / Auto-bandwidth paths.

use crate::easytier::{EasyTierManager, PortForwardLease};
use crate::model::{
    AppSettings, CredentialTtlChoice, EasyTierNetworkProfile, HostAddress, HostEntry, StreamPrefs,
};
use anyhow::{anyhow, Result};
use punktfunk_core::client::NativeClient;
use punktfunk_core::config::Mode;
use punktfunk_core::error::PunktfunkError;
use punktfunk_core::quic::MasterPairOutcome;
use punktfunk_core::reject::RejectReason;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Whether to run sequential failover across all addresses or target one explicit address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectTarget {
    AutoFailover,
    SpecificAddress(String),
}

/// Auth rejection reason that stops failover immediately because the host IS reachable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthErrorKind {
    Unpaired,
    CredentialExpired,
}

/// Live non-blocking connection progress emitted for each address attempt.
#[derive(Clone, Debug)]
pub struct ConnectProgress {
    pub attempt_index: usize,
    pub total_attempts: usize,
    pub address_id: String,
    pub summary: String,
    pub detail: String,
    pub failed_reason: Option<String>,
    pub elapsed_ms: u64,
}

/// Low-level outcome of attempting to dial one resolved `(host, port)` endpoint.
pub enum DialAttemptResult<C> {
    Connected(C),
    AuthRequired {
        kind: AuthErrorKind,
        prefer_pin: bool,
        message: String,
    },
    Unreachable(String),
    Cancelled,
}

/// Pluggable dialer abstraction so failover semantics are exhaustively unit-tested without sockets.
pub trait HostDialer {
    type Connection;

    #[allow(clippy::too_many_arguments)]
    fn dial(
        &self,
        dial_host: &str,
        dial_port: u16,
        address: &HostAddress,
        host_entry: &HostEntry,
        prefs: &StreamPrefs,
        settings: &AppSettings,
        mode: Mode,
        available_codecs: u8,
        identity: (&str, &str),
        timeout: Duration,
        cancel: Arc<AtomicBool>,
    ) -> DialAttemptResult<Self::Connection>;
}

/// Outcome of running [`FailoverOrchestrator::connect`].
pub enum ConnectOutcome<C> {
    Connected {
        connection: C,
        address: HostAddress,
        easytier_lease: Option<PortForwardLease>,
    },
    NeedsAuth {
        address: HostAddress,
        kind: AuthErrorKind,
        prefer_pin: bool,
        message: String,
        easytier_lease: Option<PortForwardLease>,
    },
    AllFailed {
        attempts: Vec<(String, String)>,
    },
    Cancelled,
}

/// Result of pairing a host over one reachable address via master password or host PIN.
#[derive(Clone, Debug)]
pub struct PairResultInfo {
    pub host_fingerprint_hex: String,
    pub expires_unix: Option<i64>,
}

/// Result of an `access_only` route probe: verified host fingerprint with no display allocated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbedHost {
    pub host_fingerprint: [u8; 32],
    /// The authenticated access probe's actual remote IP.
    pub peer: std::net::IpAddr,
    /// The probed route is a direct private/LAN path, not EasyTier, WAN, CGNAT or a tunnel.
    pub direct_lan: bool,
}

/// Production [`HostDialer`] backed by `NativeClient::probe_access` so failover verifies
/// reachability and auth without creating a throwaway host virtual display.
#[derive(Default)]
pub struct LiveNativeDialer;

impl HostDialer for LiveNativeDialer {
    type Connection = ProbedHost;

    fn dial(
        &self,
        dial_host: &str,
        dial_port: u16,
        address: &HostAddress,
        host_entry: &HostEntry,
        _prefs: &StreamPrefs,
        settings: &AppSettings,
        _mode: Mode,
        _available_codecs: u8,
        identity: (&str, &str),
        timeout: Duration,
        cancel: Arc<AtomicBool>,
    ) -> DialAttemptResult<ProbedHost> {
        // Official hosts ignore `fail_fast_unpaired` and reply with `MSG_PENDING`.
        // Cancel immediately on `MSG_PENDING` so the UI opens Host PIN pairing right away.
        let saw_pending = Arc::new(AtomicBool::new(false));
        let dial_cancel = Arc::new(AtomicBool::new(cancel.load(Ordering::SeqCst)));
        let saw_pending_cb = saw_pending.clone();
        let dial_cancel_cb = dial_cancel.clone();
        let on_pending: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            saw_pending_cb.store(true, Ordering::SeqCst);
            dial_cancel_cb.store(true, Ordering::SeqCst);
        });
        let user_cancel = cancel.clone();
        let mirror_cancel = dial_cancel.clone();
        let mirror_stop = Arc::new(AtomicBool::new(false));
        let mirror_stop_bg = mirror_stop.clone();
        let _mirror = std::thread::spawn(move || {
            while !mirror_stop_bg.load(Ordering::Relaxed) {
                if user_cancel.load(Ordering::SeqCst) {
                    mirror_cancel.store(true, Ordering::SeqCst);
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        });

        let max_wire_mtu = address
            .is_easytier()
            .then(|| settings.clamped_easytier_mtu());
        let res = NativeClient::probe_access_route(
            dial_host,
            dial_port,
            identity,
            host_entry.pinned_bytes(),
            &settings.device_name,
            timeout,
            max_wire_mtu,
            true,
            Some(on_pending),
            Some(dial_cancel),
        );
        mirror_stop.store(true, Ordering::Relaxed);

        if saw_pending.load(Ordering::SeqCst) {
            return DialAttemptResult::AuthRequired {
                kind: AuthErrorKind::Unpaired,
                prefer_pin: true,
                message: "Host requires pairing (enter Host PIN from web console, or Master Password on PTFEnhanced host).".into(),
            };
        }

        match res {
            Ok((host_fingerprint, peer)) => {
                let direct_lan = crate::direct_lan::classify_route(address, peer);
                DialAttemptResult::Connected(ProbedHost {
                    host_fingerprint,
                    peer,
                    direct_lan,
                })
            }
            Err(PunktfunkError::Rejected(RejectReason::AccessExpired, msg)) => {
                DialAttemptResult::AuthRequired {
                    kind: AuthErrorKind::CredentialExpired,
                    prefer_pin: false,
                    message: msg,
                }
            }
            Err(PunktfunkError::Rejected(RejectReason::PairAgain, message)) => {
                DialAttemptResult::AuthRequired {
                    kind: AuthErrorKind::Unpaired,
                    prefer_pin: true,
                    message,
                }
            }
            Err(PunktfunkError::Rejected(RejectReason::Unpaired, msg))
            | Err(PunktfunkError::Rejected(RejectReason::Denied, msg)) => {
                DialAttemptResult::AuthRequired {
                    kind: AuthErrorKind::Unpaired,
                    prefer_pin: false,
                    message: msg,
                }
            }
            Err(_) if cancel.load(Ordering::SeqCst) => DialAttemptResult::Cancelled,
            Err(e) => DialAttemptResult::Unreachable(e.to_string()),
        }
    }
}

/// Coordinates EasyTier `no_tun` port-forward leases, sequential address failover, and pairing.
pub struct FailoverOrchestrator {
    easytier: Arc<EasyTierManager>,
}

impl FailoverOrchestrator {
    pub fn new(easytier: Arc<EasyTierManager>) -> Self {
        Self { easytier }
    }

    pub fn easytier(&self) -> &Arc<EasyTierManager> {
        &self.easytier
    }

    /// Connect to `host` using either sequential failover (`0..N`) or a single explicit address.
    #[allow(clippy::too_many_arguments)]
    pub fn connect<D, F>(
        &self,
        dialer: &D,
        host: &HostEntry,
        target: ConnectTarget,
        profiles: &[EasyTierNetworkProfile],
        prefs: &StreamPrefs,
        settings: &AppSettings,
        mode: Mode,
        available_codecs: u8,
        identity: (&str, &str),
        cancel: Arc<AtomicBool>,
        mut on_progress: F,
    ) -> ConnectOutcome<D::Connection>
    where
        D: HostDialer,
        F: FnMut(ConnectProgress),
    {
        let candidates: Vec<HostAddress> = match target {
            ConnectTarget::AutoFailover => host.addresses.clone(),
            ConnectTarget::SpecificAddress(ref id) => host
                .addresses
                .iter()
                .filter(|a| a.id() == id)
                .cloned()
                .collect(),
        };
        if candidates.is_empty() {
            return ConnectOutcome::AllFailed {
                attempts: vec![("none".into(), "No matching host address configured".into())],
            };
        }

        let total = candidates.len();
        let mut attempts = Vec::with_capacity(total);

        for (idx, addr) in candidates.into_iter().enumerate() {
            if cancel.load(Ordering::SeqCst) {
                return ConnectOutcome::Cancelled;
            }
            let started = Instant::now();
            let (dial_host, dial_port, timeout, lease, summary) = match &addr {
                HostAddress::Direct {
                    host: h, port, ..
                } => (
                    h.clone(),
                    *port,
                    Duration::from_millis(settings.direct_timeout_ms),
                    None,
                    format!("Direct {h}:{port}"),
                ),
                HostAddress::EasyTier {
                    et_net_id,
                    et_ip,
                    port,
                    ..
                } => {
                    let Some(profile) = profiles.iter().find(|p| p.id == *et_net_id) else {
                        let reason = format!("Missing EasyTier profile '{et_net_id}'");
                        attempts.push((format!("EasyTier {et_ip}:{port}"), reason.clone()));
                        on_progress(ConnectProgress {
                            attempt_index: idx + 1,
                            total_attempts: total,
                            address_id: addr.id().to_string(),
                            summary: format!("EasyTier {et_ip}:{port}"),
                            detail: reason.clone(),
                            failed_reason: Some(reason),
                            elapsed_ms: started.elapsed().as_millis() as u64,
                        });
                        continue;
                    };
                    let warm = self.easytier.is_warm(&profile.id);
                    let summary = format!("EasyTier ({}) {et_ip}:{port}", profile.name);
                    on_progress(ConnectProgress {
                        attempt_index: idx + 1,
                        total_attempts: total,
                        address_id: addr.id().to_string(),
                        summary: summary.clone(),
                        detail: if warm {
                            format!("Trying [{}/{}] {} (warm)...", idx + 1, total, summary)
                        } else {
                            format!(
                                "Starting EasyTier ({}) & trying [{}/{}] {et_ip}...",
                                profile.name,
                                idx + 1,
                                total
                            )
                        },
                        failed_reason: None,
                        elapsed_ms: 0,
                    });
                    match self.easytier.acquire_forward(profile, et_ip, *port) {
                        Ok(lease) => {
                            let stab = self.easytier.stabilize_target_peer(
                                &profile.id,
                                et_ip,
                                &crate::easytier::P2pStabilizeConfig::default(),
                                &cancel,
                                |msg| {
                                    on_progress(ConnectProgress {
                                        attempt_index: idx + 1,
                                        total_attempts: total,
                                        address_id: addr.id().to_string(),
                                        summary: summary.clone(),
                                        detail: msg,
                                        failed_reason: None,
                                        elapsed_ms: started.elapsed().as_millis() as u64,
                                    });
                                },
                            );
                            if matches!(stab, crate::easytier::P2pStabilizeOutcome::Cancelled)
                                || cancel.load(Ordering::SeqCst)
                            {
                                self.easytier.release_session(&lease.et_net_id);
                                return ConnectOutcome::Cancelled;
                            }
                            let to_ms = if lease.was_warm {
                                settings.easytier_warm_timeout_ms
                            } else {
                                settings.easytier_cold_timeout_ms
                            };
                            (
                                lease.local_addr.ip().to_string(),
                                lease.local_addr.port(),
                                Duration::from_millis(to_ms),
                                Some(lease),
                                summary,
                            )
                        }
                        Err(e) => {
                            let reason = crate::easytier::format_concise_error(&e);
                            attempts.push((summary.clone(), reason.clone()));
                            on_progress(ConnectProgress {
                                attempt_index: idx + 1,
                                total_attempts: total,
                                address_id: addr.id().to_string(),
                                summary,
                                detail: reason.clone(),
                                failed_reason: Some(reason),
                                elapsed_ms: started.elapsed().as_millis() as u64,
                            });
                            continue;
                        }
                    }
                }
            };

            on_progress(ConnectProgress {
                attempt_index: idx + 1,
                total_attempts: total,
                address_id: addr.id().to_string(),
                summary: summary.clone(),
                detail: format!("Trying [{}/{}] {}...", idx + 1, total, summary),
                failed_reason: None,
                elapsed_ms: started.elapsed().as_millis() as u64,
            });

            match dialer.dial(
                &dial_host,
                dial_port,
                &addr,
                host,
                prefs,
                settings,
                mode,
                available_codecs,
                identity,
                timeout,
                cancel.clone(),
            ) {
                DialAttemptResult::Connected(connection) => {
                    return ConnectOutcome::Connected {
                        connection,
                        address: addr,
                        easytier_lease: lease,
                    };
                }
                DialAttemptResult::AuthRequired {
                    kind,
                    prefer_pin,
                    message,
                } => {
                    // Host IS reachable — stop failover immediately and prompt for pairing.
                    return ConnectOutcome::NeedsAuth {
                        address: addr,
                        kind,
                        prefer_pin,
                        message,
                        easytier_lease: lease,
                    };
                }
                DialAttemptResult::Cancelled => {
                    if let Some(l) = lease {
                        self.easytier.release_session(&l.et_net_id);
                    }
                    return ConnectOutcome::Cancelled;
                }
                DialAttemptResult::Unreachable(reason) => {
                    if let Some(l) = lease {
                        self.easytier.release_session(&l.et_net_id);
                    }
                    attempts.push((summary.clone(), reason.clone()));
                    on_progress(ConnectProgress {
                        attempt_index: idx + 1,
                        total_attempts: total,
                        address_id: addr.id().to_string(),
                        summary,
                        detail: reason.clone(),
                        failed_reason: Some(reason),
                        elapsed_ms: started.elapsed().as_millis() as u64,
                    });
                }
            }
        }

        ConnectOutcome::AllFailed { attempts }
    }

    /// Pair or renew trust over a specific reachable address (Direct or EasyTier) using the
    /// host's master password, updating the shared `HostEntry` fingerprint and expiry.
    #[allow(clippy::too_many_arguments)]
    pub fn pair_with_master_password(
        &self,
        host: &mut HostEntry,
        address: &HostAddress,
        profiles: &[EasyTierNetworkProfile],
        identity: (&str, &str),
        password: &str,
        device_name: &str,
        ttl_choice: CredentialTtlChoice,
        timeout: Duration,
    ) -> Result<PairResultInfo> {
        let (dial_host, dial_port, lease) = self.resolve_pair_endpoint(address, profiles)?;

        let outcome: Result<MasterPairOutcome, PunktfunkError> =
            NativeClient::pair_with_master_password(
                &dial_host,
                dial_port,
                host.pinned_bytes(),
                identity,
                password,
                device_name,
                ttl_choice.ttl_secs(),
                timeout,
            );
        if let Some(l) = lease {
            self.easytier.release_session(&l.et_net_id);
        }

        let ok = outcome.map_err(|e| anyhow!("{e}"))?;
        let fp_hex = hex::encode(ok.host_fingerprint);
        host.pinned_fingerprint = Some(fp_hex.clone());
        host.credential_expires_at = ok.expires_unix;
        host.last_ttl_choice = ttl_choice;

        Ok(PairResultInfo {
            host_fingerprint_hex: fp_hex,
            expires_unix: ok.expires_unix,
        })
    }

    /// Pair over a specific reachable address (Direct or EasyTier) using the standard Punktfunk
    /// Web Console PIN ceremony (works on both Official Punktfunk and PTFEnhanced hosts).
    #[allow(clippy::too_many_arguments)]
    pub fn pair_with_pin(
        &self,
        host: &mut HostEntry,
        address: &HostAddress,
        profiles: &[EasyTierNetworkProfile],
        identity: (&str, &str),
        pin: &str,
        device_name: &str,
        timeout: Duration,
    ) -> Result<PairResultInfo> {
        let (dial_host, dial_port, lease) = self.resolve_pair_endpoint(address, profiles)?;

        let outcome =
            NativeClient::pair(&dial_host, dial_port, identity, None, pin, device_name, timeout);
        if let Some(l) = lease {
            self.easytier.release_session(&l.et_net_id);
        }

        let host_fp = outcome.map_err(|e| anyhow!("{e}"))?;
        let fp_hex = hex::encode(host_fp.host);
        host.pinned_fingerprint = Some(fp_hex.clone());
        host.credential_expires_at = None;

        Ok(PairResultInfo {
            host_fingerprint_hex: fp_hex,
            expires_unix: None,
        })
    }

    fn resolve_pair_endpoint(
        &self,
        address: &HostAddress,
        profiles: &[EasyTierNetworkProfile],
    ) -> Result<(String, u16, Option<PortForwardLease>)> {
        match address {
            HostAddress::Direct {
                host: h, port, ..
            } => Ok((h.clone(), *port, None)),
            HostAddress::EasyTier {
                et_net_id,
                et_ip,
                port,
                ..
            } => {
                let profile = profiles
                    .iter()
                    .find(|p| p.id == *et_net_id)
                    .ok_or_else(|| anyhow!("EasyTier profile '{et_net_id}' not found"))?;
                let lease = self.easytier.acquire_forward(profile, et_ip, *port)?;
                Ok((
                    lease.local_addr.ip().to_string(),
                    lease.local_addr.port(),
                    Some(lease),
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::easytier::{EasyTierBackend, RunningInstance, SanitizedEasyTierConfig};
    use crate::model::DEFAULT_PUNKTFUNK_PORT;
    use std::sync::Mutex;

    struct DummyInstance;
    impl RunningInstance for DummyInstance {
        fn stop(&self) {}
    }

    struct DummyEtBackend;
    impl EasyTierBackend for DummyEtBackend {
        fn start(&self, _cfg: &SanitizedEasyTierConfig) -> Result<Box<dyn RunningInstance>> {
            Ok(Box::new(DummyInstance))
        }
    }

    struct ScriptedDialer {
        seen: Mutex<Vec<(String, Duration)>>,
        behavior: Box<dyn Fn(&HostAddress) -> DialAttemptResult<String> + Send + Sync>,
    }

    impl HostDialer for ScriptedDialer {
        type Connection = String;

        fn dial(
            &self,
            dial_host: &str,
            dial_port: u16,
            address: &HostAddress,
            _host_entry: &HostEntry,
            _prefs: &StreamPrefs,
            _settings: &AppSettings,
            _mode: Mode,
            _available_codecs: u8,
            _identity: (&str, &str),
            timeout: Duration,
            _cancel: Arc<AtomicBool>,
        ) -> DialAttemptResult<String> {
            self.seen
                .lock()
                .unwrap()
                .push((format!("{}:{dial_host}:{dial_port}", address.id()), timeout));
            (self.behavior)(address)
        }
    }

    fn sample_host() -> (HostEntry, Vec<EasyTierNetworkProfile>) {
        let host = HostEntry {
            id: "h1".into(),
            name: "Desk".into(),
            pinned_fingerprint: None,
            credential_expires_at: None,
            last_ttl_choice: CredentialTtlChoice::Hours24,
            addresses: vec![
                HostAddress::Direct {
                    id: "direct-1".into(),
                    label: Some("Home LAN".into()),
                    host: "192.168.1.50".into(),
                    port: DEFAULT_PUNKTFUNK_PORT,
                },
                HostAddress::EasyTier {
                    id: "et-1".into(),
                    label: Some("OfficeMesh".into()),
                    et_net_id: "net-office".into(),
                    et_ip: "10.126.126.2".into(),
                    port: DEFAULT_PUNKTFUNK_PORT,
                },
            ],
            default_stream_prefs: StreamPrefs::default(),
        };
        let profiles = vec![EasyTierNetworkProfile {
            id: "net-office".into(),
            name: "OfficeMesh".into(),
            raw_toml: "[network_identity]\nnetwork_name = \"office\"\n".into(),
        }];
        (host, profiles)
    }

    #[test]
    fn failover_tries_direct_then_easytier_in_strict_order() {
        let mgr = Arc::new(EasyTierManager::new(
            Arc::new(DummyEtBackend),
            Duration::from_secs(180),
        ));
        let orch = FailoverOrchestrator::new(mgr);
        let (host, profiles) = sample_host();
        let settings = AppSettings::default();
        let dialer = ScriptedDialer {
            seen: Mutex::new(Vec::new()),
            behavior: Box::new(|addr| match addr {
                HostAddress::Direct { .. } => DialAttemptResult::Unreachable("timeout".into()),
                HostAddress::EasyTier { .. } => DialAttemptResult::Connected("ok-et".into()),
            }),
        };

        let outcome = orch.connect(
            &dialer,
            &host,
            ConnectTarget::AutoFailover,
            &profiles,
            &host.default_stream_prefs,
            &settings,
            Mode::exact(1920, 1080, 60_000),
            0x07,
            ("", ""),
            Arc::new(AtomicBool::new(false)),
            |_| {},
        );

        match outcome {
            ConnectOutcome::Connected {
                connection,
                address,
                easytier_lease,
            } => {
                assert_eq!(connection, "ok-et");
                assert_eq!(address.id(), "et-1");
                assert!(easytier_lease.is_some());
            }
            _ => panic!("expected Connected via EasyTier"),
        }
        let seen = dialer.seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[0].0.starts_with("direct-1:192.168.1.50:9777"));
        assert_eq!(seen[0].1, Duration::from_millis(2_500));
        assert!(seen[1].0.starts_with("et-1:127.0.0.1:"));
        assert_eq!(seen[1].1, Duration::from_millis(9_000));
    }

    #[test]
    fn auth_error_stops_failover_immediately_on_reachable_address() {
        let mgr = Arc::new(EasyTierManager::new(
            Arc::new(DummyEtBackend),
            Duration::from_secs(180),
        ));
        let orch = FailoverOrchestrator::new(mgr);
        let (host, profiles) = sample_host();
        let settings = AppSettings::default();
        let dialer = ScriptedDialer {
            seen: Mutex::new(Vec::new()),
            behavior: Box::new(|_| DialAttemptResult::AuthRequired {
                kind: AuthErrorKind::CredentialExpired,
                prefer_pin: false,
                message: "expired".into(),
            }),
        };

        let outcome = orch.connect(
            &dialer,
            &host,
            ConnectTarget::AutoFailover,
            &profiles,
            &host.default_stream_prefs,
            &settings,
            Mode::exact(1920, 1080, 60_000),
            0x07,
            ("", ""),
            Arc::new(AtomicBool::new(false)),
            |_| {},
        );

        match outcome {
            ConnectOutcome::NeedsAuth { address, kind, .. } => {
                assert_eq!(address.id(), "direct-1");
                assert_eq!(kind, AuthErrorKind::CredentialExpired);
            }
            _ => panic!("expected NeedsAuth stopping failover"),
        }
        assert_eq!(dialer.seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn per_address_connect_bypasses_failover() {
        let mgr = Arc::new(EasyTierManager::new(
            Arc::new(DummyEtBackend),
            Duration::from_secs(180),
        ));
        let orch = FailoverOrchestrator::new(mgr);
        let (host, profiles) = sample_host();
        let settings = AppSettings::default();
        let dialer = ScriptedDialer {
            seen: Mutex::new(Vec::new()),
            behavior: Box::new(|_| DialAttemptResult::Connected("specific".into())),
        };

        let outcome = orch.connect(
            &dialer,
            &host,
            ConnectTarget::SpecificAddress("et-1".into()),
            &profiles,
            &host.default_stream_prefs,
            &settings,
            Mode::exact(1920, 1080, 60_000),
            0x07,
            ("", ""),
            Arc::new(AtomicBool::new(false)),
            |_| {},
        );

        assert!(matches!(outcome, ConnectOutcome::Connected { .. }));
        let seen = dialer.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].0.starts_with("et-1:127.0.0.1:"));
    }
}
