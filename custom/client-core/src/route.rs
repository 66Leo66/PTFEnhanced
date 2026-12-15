//! Probe access once per attempt, keeping the chosen route alive through display selection.

use crate::displays::{DisplayError, Displays};
use crate::{
    AuthErrorKind, ClientStore, ConnectOutcome, ConnectProgress, ConnectTarget, DisplayModePref,
    EasyTierManager, FailoverOrchestrator, HostAddress, HostEntry, LiveNativeDialer,
    PortForwardLease, StreamPrefs,
};
use punktfunk_core::config::Mode;
use punktfunk_core::quic::{CODEC_AV1, CODEC_H264, CODEC_HEVC};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

/// The worker, picker and running stream transfer the same lease. Dropping
/// any pending result also releases a forward after cancellation or replacement.
pub struct Forward {
    manager: Arc<EasyTierManager>,
    lease: PortForwardLease,
}

impl Forward {
    pub(crate) fn direct_peer(&self) -> Option<bool> {
        let snapshot = self.manager.telemetry(&self.lease.et_net_id)?;
        snapshot
            .peers
            .iter()
            .find(|p| p.mesh_ipv4.as_deref() == Some(&self.lease.remote_et_ip))
            .map(|p| p.is_p2p)
    }
}

impl Drop for Forward {
    fn drop(&mut self) {
        self.manager.release_session(&self.lease.et_net_id);
    }
}

#[derive(Clone, Debug)]
pub struct Launch {
    pub host_name: String,
    pub dial_host: String,
    pub dial_port: u16,
    pub address: HostAddress,
    pub route_label: String,
    pub fp_hex: String,
    pub prefs: StreamPrefs,
    pub wire_mtu_cap: Option<u16>,
    /// The selected Direct address is a verified private/LAN route. EasyTier, WAN,
    /// CGNAT, tunnels and unknown routes are false.
    pub direct_lan: bool,
}

pub struct Route {
    pub launch: Launch,
    pub forward: Option<Forward>,
    pub displays: Result<Displays, DisplayError>,
}

impl Route {
    /// Validate the choice against the list from this connection attempt.
    pub fn choose(&mut self, choice: &DisplayModePref) -> bool {
        let next = match choice {
            DisplayModePref::VirtualExclusive => {
                if matches!(
                    self.displays,
                    Err(DisplayError::Locked | DisplayError::PairFirst)
                ) {
                    return false;
                }
                DisplayModePref::VirtualExclusive
            }
            _ => {
                let Some(screen) = self.displays.as_ref().ok().and_then(|d| d.resolve(choice))
                else {
                    return false;
                };
                screen
            }
        };
        self.launch.prefs.display_mode = next;
        true
    }
}

pub enum ProbeEvent {
    Progress(ConnectProgress),
    Ready(Box<Route>),
    Pair {
        address: HostAddress,
        kind: AuthErrorKind,
        prefer_pin: bool,
        message: String,
    },
    Failed(String),
}

/// Each attempt owns its receiver. A late reply can only reach that attempt.
pub struct Probe {
    cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<ProbeEvent>,
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

/// A direct-LAN DNS address dials the actual probed peer, so a DNS change cannot move the
/// stream to another network after the probe that qualified it. User-facing address and
/// label fields keep the original host.
fn direct_dial_host(host: &str, direct_lan: bool, peer: std::net::IpAddr) -> String {
    if direct_lan && host.parse::<std::net::IpAddr>().is_err() {
        peer.to_canonical().to_string()
    } else {
        host.to_string()
    }
}

impl Probe {
    pub fn poll(&self) -> Result<ProbeEvent, mpsc::TryRecvError> {
        self.rx.try_recv()
    }

    pub fn start(
        store: &ClientStore,
        orch: Arc<FailoverOrchestrator>,
        host: HostEntry,
        target: ConnectTarget,
        prefs: StreamPrefs,
    ) -> std::io::Result<Self> {
        let profiles = store.data().easytier_profiles.clone();
        let settings = store.data().settings.clone();
        let identity = store.identity_owned();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let probe = Self {
            cancel: cancel.clone(),
            rx,
        };
        std::thread::Builder::new()
            .name("ptfenhanced-connect".into())
            .spawn(move || {
                let identity = (identity.0.as_str(), identity.1.as_str());
                let outcome = orch.connect(
                    &LiveNativeDialer,
                    &host,
                    target,
                    &profiles,
                    &prefs,
                    &settings,
                    Mode::exact(1920, 1080, 60_000),
                    CODEC_H264 | CODEC_HEVC | CODEC_AV1,
                    identity,
                    cancel.clone(),
                    |p| {
                        let _ = tx.send(ProbeEvent::Progress(p));
                    },
                );
                let event = match outcome {
                    ConnectOutcome::Connected {
                        connection,
                        address,
                        easytier_lease,
                    } => {
                        let forward = easytier_lease.map(|lease| Forward {
                            manager: orch.easytier().clone(),
                            lease,
                        });
                        if cancel.load(Ordering::SeqCst) {
                            return;
                        }
                        let pin = connection.host_fingerprint;
                        let direct_lan = connection.direct_lan;
                        let probed_peer = connection.peer;
                        let (dial_host, dial_port, route_label, wire_mtu_cap) = match &address {
                            HostAddress::Direct { host, port, .. } => (
                                direct_dial_host(host, direct_lan, probed_peer),
                                *port,
                                format!("Direct · {host}"),
                                None,
                            ),
                            HostAddress::EasyTier { et_net_id, .. } => {
                                let addr = forward
                                    .as_ref()
                                    .expect("hold EasyTier forward")
                                    .lease
                                    .local_addr;
                                let name = profiles
                                    .iter()
                                    .find(|p| p.id == *et_net_id)
                                    .map_or("EasyTier", |p| p.name.as_str());
                                (
                                    addr.ip().to_string(),
                                    addr.port(),
                                    format!("EasyTier · {name}"),
                                    Some(settings.clamped_easytier_mtu()),
                                )
                            }
                        };
                        let displays = if prefs.display_mode == DisplayModePref::VirtualExclusive {
                            Ok(Displays::default())
                        } else {
                            Displays::fetch(&dial_host, dial_port, identity, pin)
                        };
                        let launch = Launch {
                            host_name: host.name,
                            dial_host,
                            dial_port,
                            address,
                            route_label,
                            fp_hex: punktfunk_core::fp::hex(&pin),
                            prefs,
                            wire_mtu_cap,
                            direct_lan,
                        };
                        ProbeEvent::Ready(Box::new(Route {
                            launch,
                            forward,
                            displays,
                        }))
                    }
                    ConnectOutcome::NeedsAuth {
                        address,
                        kind,
                        prefer_pin,
                        message,
                        easytier_lease,
                    } => {
                        if let Some(lease) = easytier_lease {
                            orch.easytier().release_session(&lease.et_net_id);
                        }
                        ProbeEvent::Pair {
                            address,
                            kind,
                            prefer_pin,
                            message,
                        }
                    }
                    ConnectOutcome::AllFailed { attempts } => ProbeEvent::Failed(
                        attempts
                            .into_iter()
                            .map(|(a, r)| format!("• {a}: {r}"))
                            .collect::<Vec<_>>()
                            .join("\n"),
                    ),
                    ConnectOutcome::Cancelled => return,
                };
                let _ = tx.send(event);
            })?;
        Ok(probe)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::easytier::{
        EasyTierBackend, EasyTierStatus, RunningInstance, SanitizedEasyTierConfig,
    };
    use crate::EasyTierNetworkProfile;
    use std::time::Duration;

    struct Backend;
    impl EasyTierBackend for Backend {
        fn start(&self, _: &SanitizedEasyTierConfig) -> anyhow::Result<Box<dyn RunningInstance>> {
            Ok(Box::new(Backend))
        }
    }
    impl RunningInstance for Backend {
        fn stop(&self) {}
    }

    #[test]
    fn a_cancelled_attempt_releases_an_unread_route() {
        let manager = Arc::new(EasyTierManager::new(
            Arc::new(Backend),
            Duration::from_secs(90),
        ));
        let profile = EasyTierNetworkProfile {
            id: "network".into(),
            name: "Network".into(),
            raw_toml: "ipv4 = '10.1.0.2'".into(),
        };
        let lease = manager.acquire_forward(&profile, "10.1.0.4", 9777).unwrap();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let attempt = Probe {
            cancel: cancel.clone(),
            rx,
        };
        let route = Route {
            launch: Launch {
                host_name: "Desk".into(),
                dial_host: lease.local_addr.ip().to_string(),
                dial_port: lease.local_addr.port(),
                address: HostAddress::EasyTier {
                    id: "route".into(),
                    label: None,
                    et_net_id: profile.id.clone(),
                    et_ip: lease.remote_et_ip.clone(),
                    port: lease.remote_port,
                },
                route_label: profile.name.clone(),
                fp_hex: "ab".repeat(32),
                prefs: StreamPrefs::default(),
                wire_mtu_cap: Some(1200),
                direct_lan: false,
            },
            forward: Some(Forward {
                manager: manager.clone(),
                lease,
            }),
            displays: Ok(Displays::default()),
        };
        tx.send(ProbeEvent::Ready(Box::new(route))).unwrap();
        assert_eq!(manager.status(&profile.id), EasyTierStatus::Active);
        drop(attempt);
        assert!(cancel.load(Ordering::SeqCst));
        assert!(matches!(
            manager.status(&profile.id),
            EasyTierStatus::Warm { .. }
        ));
        assert!(tx.send(ProbeEvent::Failed(String::new())).is_err());
    }

    #[test]
    fn eligible_direct_lan_dns_pins_the_probed_peer() {
        let peer = "192.168.1.50".parse().unwrap();
        assert_eq!(direct_dial_host("desk.local", true, peer), "192.168.1.50");
        assert_eq!(direct_dial_host("desk.local", false, peer), "desk.local");
        assert_eq!(direct_dial_host("192.168.1.5", true, peer), "192.168.1.5");
    }
}
