//! Strict `no-tun` EasyTier TOML sanitizer and on-demand warm-keepalive runtime manager.
//!
//! Enforces `flags.no_tun = true`, clears TUN IPv4/DHCP settings, isolates/disables conflicting
//! local RPC portals, and dynamically injects a localhost UDP `[[port_forward]]` rule so
//! `punktfunk-core` dials `127.0.0.1:<ephemeral_port>` with zero TUN drivers or `VpnService`.

use crate::model::EasyTierNetworkProfile;
use anyhow::{anyhow, Context, Result};
use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Live lifecycle status of one `ETNet` profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EasyTierStatus {
    Idle,
    Starting,
    Active,
    /// Keeping mesh peers connected for rapid reconnects (`remaining_secs` left before shutdown).
    Warm { remaining_secs: u64 },
}

/// Result of in-memory TOML sanitization prior to launching an EasyTier `no_tun` instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SanitizedEasyTierConfig {
    pub profile_id: String,
    pub profile_name: String,
    pub local_bind: SocketAddr,
    pub remote_target: String,
    pub sanitized_toml: String,
    pub extracted_virtual_ip: Option<String>,
}

/// Active localhost UDP port-forward lease pointing at `<et_ip>:<port>` through an `ETNet`.
#[derive(Clone, Debug)]
pub struct PortForwardLease {
    pub et_net_id: String,
    pub local_addr: SocketAddr,
    pub remote_et_ip: String,
    pub remote_port: u16,
    pub was_warm: bool,
}

/// Allocate an available ephemeral UDP port on `127.0.0.1`.
pub fn allocate_ephemeral_udp_port() -> Result<u16> {
    let sock = UdpSocket::bind("127.0.0.1:0").context("bind ephemeral localhost UDP port")?;
    Ok(sock.local_addr()?.port())
}

/// Parse user-supplied EasyTier TOML and enforce all strict `no-tun` invariants in memory.
///
/// Preserves `network_identity`, `peer`, `listeners`, and unrelated `flags`, while forcing:
/// - `flags.no_tun = true`
/// - `ipv4 = ""` and `dhcp = false`
/// - `rpc_portal = "0.0.0.0:0"` and `flags.disable_rpc_portal = true` (prevents multi-instance conflicts)
/// - dynamic `[[port_forward]]` rule: `127.0.0.1:<local_port> -> <et_ip>:<remote_port>` (`proto = "udp"`)
pub fn sanitize_easytier_toml(
    profile: &EasyTierNetworkProfile,
    et_ip: &str,
    remote_port: u16,
    local_port: u16,
) -> Result<SanitizedEasyTierConfig> {
    let mut table: toml::Table = toml::from_str(&profile.raw_toml)
        .with_context(|| format!("parse EasyTier TOML for '{}'", profile.name))?;

    let extracted_virtual_ip = table
        .get("ipv4")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    // Ensure instance_name is present so logs distinguish multiple profiles cleanly.
    if !table.contains_key("instance_name") {
        table.insert(
            "instance_name".to_string(),
            toml::Value::String(profile.name.clone()),
        );
    }

    // Strict no-tun invariants: never configure a host TUN interface or DHCP address.
    table.insert("ipv4".to_string(), toml::Value::String(String::new()));
    table.insert("dhcp".to_string(), toml::Value::Boolean(false));

    // Disable/isolate local RPC portal so concurrent ETNet instances never collide on :15888.
    table.insert(
        "rpc_portal".to_string(),
        toml::Value::String("127.0.0.1:0".to_string()),
    );

    let flags = table
        .entry("flags".to_string())
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let flags_tbl = flags
        .as_table_mut()
        .ok_or_else(|| anyhow!("EasyTier TOML 'flags' must be a table"))?;
    flags_tbl.insert("no_tun".to_string(), toml::Value::Boolean(true));
    flags_tbl.insert("disable_rpc_portal".to_string(), toml::Value::Boolean(true));

    // Dynamically append the UDP port_forward rule for this Punktfunk host target.
    let local_bind: SocketAddr = format!("127.0.0.1:{local_port}")
        .parse()
        .context("format localhost bind addr")?;
    let remote_target = format!("{et_ip}:{remote_port}");

    let mut pf_rule = toml::Table::new();
    pf_rule.insert(
        "bind_addr".to_string(),
        toml::Value::String(local_bind.to_string()),
    );
    pf_rule.insert(
        "dst_addr".to_string(),
        toml::Value::String(remote_target.clone()),
    );
    pf_rule.insert("proto".to_string(), toml::Value::String("udp".to_string()));

    let forwards = table
        .entry("port_forward".to_string())
        .or_insert_with(|| toml::Value::Array(Vec::new()));
    let forwards_arr = forwards
        .as_array_mut()
        .ok_or_else(|| anyhow!("EasyTier TOML 'port_forward' must be an array of tables"))?;
    forwards_arr.push(toml::Value::Table(pf_rule));

    let sanitized_toml =
        toml::to_string_pretty(&table).context("serialize sanitized EasyTier TOML")?;

    Ok(SanitizedEasyTierConfig {
        profile_id: profile.id.clone(),
        profile_name: profile.name.clone(),
        local_bind,
        remote_target,
        sanitized_toml,
        extracted_virtual_ip,
    })
}

/// Extract display preview metadata from a user TOML profile without mutating it.
pub fn preview_toml_metadata(raw_toml: &str) -> Result<Option<String>> {
    let table: toml::Table = toml::from_str(raw_toml).context("parse EasyTier TOML")?;
    let network_name = table
        .get("network_identity")
        .and_then(|v| v.as_table())
        .and_then(|t| t.get("network_name"))
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    Ok(network_name)
}

/// Handle returned by an [`EasyTierBackend`] representing one running `no_tun` instance.
pub trait RunningInstance: Send + Sync {
    fn stop(&self);
    fn peer_ready(&self) -> bool {
        true
    }
}

/// Pluggable backend that runs a sanitized `no_tun` EasyTier TOML instance in-process.
pub trait EasyTierBackend: Send + Sync {
    fn start(&self, config: &SanitizedEasyTierConfig) -> Result<Box<dyn RunningInstance>>;
}

/// Default in-process EasyTier runtime backend.
///
/// When compiled with `--features easytier-embed`, embeds the `easytier` Rust crate strictly
/// without the `tun` feature. When compiled without `easytier-embed` (for fast dev/UI builds),
/// returns an explicit diagnostic error explaining the feature flag while preserving full
/// TOML sanitization and lifecycle testing.
#[derive(Default)]
pub struct EmbeddedEasyTierBackend;

#[cfg(feature = "easytier-embed")]
struct RealEasyTierInstance {
    cancel: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    ready: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(feature = "easytier-embed")]
impl RunningInstance for RealEasyTierInstance {
    fn stop(&self) {
        self.ready.store(false, std::sync::atomic::Ordering::SeqCst);
        if let Some(tx) = self.cancel.lock().unwrap().take() {
            let _ = tx.send(());
        }
    }

    fn peer_ready(&self) -> bool {
        self.ready.load(std::sync::atomic::Ordering::Relaxed)
    }
}

#[cfg(feature = "easytier-embed")]
impl Drop for RealEasyTierInstance {
    fn drop(&mut self) {
        self.stop();
    }
}

impl EasyTierBackend for EmbeddedEasyTierBackend {
    fn start(&self, config: &SanitizedEasyTierConfig) -> Result<Box<dyn RunningInstance>> {
        #[cfg(feature = "easytier-embed")]
        {
            use easytier::common::config::TomlConfig;
            use easytier::instance::factory::create_native_instance;
            let toml_cfg = TomlConfig::new_from_str(&config.sanitized_toml)
                .context("load sanitized EasyTier no-tun config")?;
            let instance = create_native_instance(toml_cfg)
                .context("construct EasyTier no-tun instance")?;
            let ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let ready_bg = ready.clone();
            let (tx, rx) = tokio::sync::oneshot::channel();
            std::thread::Builder::new()
                .name(format!("et-{}", config.profile_name))
                .spawn(move || {
                    let rt = match tokio::runtime::Builder::new_multi_thread()
                        .worker_threads(2)
                        .enable_all()
                        .build()
                    {
                        Ok(rt) => rt,
                        Err(e) => {
                            tracing::error!(error = %e, "easytier tokio runtime init failed");
                            return;
                        }
                    };
                    rt.block_on(async move {
                        if let Err(e) = instance.start().await {
                            tracing::error!(error = %e, "easytier no-tun instance start failed");
                            return;
                        }
                        ready_bg.store(true, std::sync::atomic::Ordering::SeqCst);
                        let _ = rx.await;
                        ready_bg.store(false, std::sync::atomic::Ordering::SeqCst);
                        instance.stop().await;
                    });
                })
                .context("spawn easytier no-tun worker")?;
            Ok(Box::new(RealEasyTierInstance {
                cancel: Mutex::new(Some(tx)),
                ready,
            }))
        }
        #[cfg(not(feature = "easytier-embed"))]
        {
            tracing::warn!(
                profile = %config.profile_name,
                local_bind = %config.local_bind,
                remote = %config.remote_target,
                "built without `easytier-embed` feature; rebuild with `--features easytier-embed` \
                 for live EasyTier mesh transport"
            );
            Err(anyhow!(
                "EasyTier runtime not compiled in (enable feature `easytier-embed`)"
            ))
        }
    }
}

struct ManagedSlot {
    instance: Box<dyn RunningInstance>,
    active_sessions: usize,
    idle_since: Option<Instant>,
    forwards: HashMap<(String, u16), SocketAddr>,
}

/// Manages on-demand startup and configurable warm keepalive for all `ETNet` instances.
pub struct EasyTierManager {
    backend: Arc<dyn EasyTierBackend>,
    keepalive: Mutex<Duration>,
    slots: Mutex<HashMap<String, ManagedSlot>>,
}

impl EasyTierManager {
    pub fn new(backend: Arc<dyn EasyTierBackend>, keepalive: Duration) -> Self {
        Self {
            backend,
            keepalive: Mutex::new(keepalive),
            slots: Mutex::new(HashMap::new()),
        }
    }

    pub fn embedded(keepalive: Duration) -> Self {
        Self::new(Arc::new(EmbeddedEasyTierBackend), keepalive)
    }

    pub fn set_keepalive(&self, duration: Duration) {
        *self.keepalive.lock().unwrap() = duration;
    }

    /// Inspect current status (`Idle`, `Active`, or `Warm { remaining_secs }`) for an `ETNet`.
    pub fn status(&self, et_net_id: &str) -> EasyTierStatus {
        self.reap_expired_at(Instant::now());
        let keepalive = *self.keepalive.lock().unwrap();
        let slots = self.slots.lock().unwrap();
        let Some(slot) = slots.get(et_net_id) else {
            return EasyTierStatus::Idle;
        };
        if slot.active_sessions > 0 {
            EasyTierStatus::Active
        } else if let Some(since) = slot.idle_since {
            let remaining = keepalive
                .saturating_sub(Instant::now().saturating_duration_since(since))
                .as_secs();
            EasyTierStatus::Warm {
                remaining_secs: remaining,
            }
        } else {
            EasyTierStatus::Starting
        }
    }

    /// Returns `true` if the `ETNet` instance is already running and peer-ready (warm).
    pub fn is_warm(&self, et_net_id: &str) -> bool {
        self.reap_expired_at(Instant::now());
        let slots = self.slots.lock().unwrap();
        slots
            .get(et_net_id)
            .is_some_and(|s| s.instance.peer_ready())
    }

    /// Ensure an `ETNet` instance is running with a localhost UDP `port_forward` to `et_ip:port`.
    pub fn acquire_forward(
        &self,
        profile: &EasyTierNetworkProfile,
        et_ip: &str,
        remote_port: u16,
    ) -> Result<PortForwardLease> {
        self.reap_expired_at(Instant::now());
        let key = (et_ip.to_string(), remote_port);
        {
            let mut slots = self.slots.lock().unwrap();
            if let Some(slot) = slots.get_mut(&profile.id) {
                if let Some(&local_addr) = slot.forwards.get(&key) {
                    slot.active_sessions += 1;
                    slot.idle_since = None;
                    return Ok(PortForwardLease {
                        et_net_id: profile.id.clone(),
                        local_addr,
                        remote_et_ip: et_ip.to_string(),
                        remote_port,
                        was_warm: slot.instance.peer_ready(),
                    });
                }
                // Restart instance with the additional port_forward rule when target changes.
                slot.instance.stop();
                slots.remove(&profile.id);
            }
        }

        let local_port = allocate_ephemeral_udp_port()?;
        let sanitized = sanitize_easytier_toml(profile, et_ip, remote_port, local_port)?;
        let instance = self.backend.start(&sanitized)?;
        let mut forwards = HashMap::new();
        forwards.insert(key, sanitized.local_bind);

        let mut slots = self.slots.lock().unwrap();
        slots.insert(
            profile.id.clone(),
            ManagedSlot {
                instance,
                active_sessions: 1,
                idle_since: None,
                forwards,
            },
        );
        Ok(PortForwardLease {
            et_net_id: profile.id.clone(),
            local_addr: sanitized.local_bind,
            remote_et_ip: et_ip.to_string(),
            remote_port,
            was_warm: false,
        })
    }

    /// Release an active stream session; keeps the `ETNet` warm for the configured keepalive window.
    pub fn release_session(&self, et_net_id: &str) {
        self.release_session_at(et_net_id, Instant::now());
    }

    fn release_session_at(&self, et_net_id: &str, now: Instant) {
        let mut slots = self.slots.lock().unwrap();
        if let Some(slot) = slots.get_mut(et_net_id) {
            slot.active_sessions = slot.active_sessions.saturating_sub(1);
            if slot.active_sessions == 0 {
                slot.idle_since = Some(now);
            }
        }
    }

    /// Shut down any warm `ETNet` instances whose keepalive window has elapsed.
    pub fn reap_expired(&self) -> usize {
        self.reap_expired_at(Instant::now())
    }

    fn reap_expired_at(&self, now: Instant) -> usize {
        let keepalive = *self.keepalive.lock().unwrap();
        let mut slots = self.slots.lock().unwrap();
        let expired: Vec<String> = slots
            .iter()
            .filter_map(|(id, slot)| {
                if slot.active_sessions == 0 {
                    if let Some(since) = slot.idle_since {
                        if now.saturating_duration_since(since) >= keepalive {
                            return Some(id.clone());
                        }
                    }
                }
                None
            })
            .collect();
        let count = expired.len();
        for id in expired {
            if let Some(slot) = slots.remove(&id) {
                slot.instance.stop();
                tracing::info!(et_net_id = %id, "easytier warm keepalive expired — stopped instance");
            }
        }
        count
    }

    /// Force-stop all running EasyTier instances (e.g., on app exit).
    pub fn shutdown_all(&self) {
        let mut slots = self.slots.lock().unwrap();
        for (_, slot) in slots.drain() {
            slot.instance.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct MockInstance {
        stopped: Arc<AtomicBool>,
    }

    impl RunningInstance for MockInstance {
        fn stop(&self) {
            self.stopped.store(true, Ordering::SeqCst);
        }
    }

    struct MockBackend {
        starts: AtomicUsize,
        last_toml: Mutex<String>,
        stopped_flags: Mutex<Vec<Arc<AtomicBool>>>,
    }

    impl MockBackend {
        fn new() -> Self {
            Self {
                starts: AtomicUsize::new(0),
                last_toml: Mutex::new(String::new()),
                stopped_flags: Mutex::new(Vec::new()),
            }
        }
    }

    impl EasyTierBackend for MockBackend {
        fn start(&self, config: &SanitizedEasyTierConfig) -> Result<Box<dyn RunningInstance>> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            *self.last_toml.lock().unwrap() = config.sanitized_toml.clone();
            let stopped = Arc::new(AtomicBool::new(false));
            self.stopped_flags.lock().unwrap().push(stopped.clone());
            Ok(Box::new(MockInstance { stopped }))
        }
    }

    #[test]
    fn sanitizer_forces_strict_no_tun_clears_ip_isolates_rpc_and_injects_udp_forward() {
        let profile = EasyTierNetworkProfile {
            id: "et-office".into(),
            name: "OfficeMesh".into(),
            raw_toml: r#"
ipv4 = "10.126.126.5"
dhcp = true
rpc_portal = "127.0.0.1:15888"
listeners = ["udp://0.0.0.0:11010"]

[network_identity]
network_name = "office-mesh"
network_secret = "top-secret"

[[peer]]
uri = "tcp://relay.example.com:11010"

[flags]
no_tun = false
enable_kcp_proxy = true
"#
            .into(),
        };

        let out = sanitize_easytier_toml(&profile, "10.126.126.2", 9777, 41234).unwrap();
        assert_eq!(out.extracted_virtual_ip.as_deref(), Some("10.126.126.5"));
        let parsed: toml::Table = toml::from_str(&out.sanitized_toml).unwrap();
        assert_eq!(parsed["ipv4"].as_str(), Some(""));
        assert_eq!(parsed["dhcp"].as_bool(), Some(false));
        assert_eq!(parsed["flags"]["no_tun"].as_bool(), Some(true));
        assert_eq!(parsed["flags"]["disable_rpc_portal"].as_bool(), Some(true));
        assert_eq!(parsed["flags"]["enable_kcp_proxy"].as_bool(), Some(true));
        assert_eq!(
            parsed["network_identity"]["network_name"].as_str(),
            Some("office-mesh")
        );
        let pfs = parsed["port_forward"].as_array().unwrap();
        assert_eq!(pfs.len(), 1);
        assert_eq!(pfs[0]["bind_addr"].as_str(), Some("127.0.0.1:41234"));
        assert_eq!(pfs[0]["dst_addr"].as_str(), Some("10.126.126.2:9777"));
        assert_eq!(pfs[0]["proto"].as_str(), Some("udp"));
    }

    #[test]
    fn manager_starts_on_demand_reuses_warm_and_reaps_after_keepalive() {
        let backend = Arc::new(MockBackend::new());
        let mgr = EasyTierManager::new(backend.clone(), Duration::from_secs(180));
        let profile = EasyTierNetworkProfile {
            id: "et-1".into(),
            name: "OfficeMesh".into(),
            raw_toml: "[network_identity]\nnetwork_name = \"office\"\n".into(),
        };

        assert_eq!(mgr.status("et-1"), EasyTierStatus::Idle);
        let lease1 = mgr.acquire_forward(&profile, "10.126.126.2", 9777).unwrap();
        assert!(!lease1.was_warm);
        assert_eq!(mgr.status("et-1"), EasyTierStatus::Active);
        assert_eq!(backend.starts.load(Ordering::SeqCst), 1);

        let t0 = Instant::now();
        mgr.release_session_at("et-1", t0);
        assert!(matches!(mgr.status("et-1"), EasyTierStatus::Warm { .. }));

        // Rapid reconnect reuses the warm instance without restarting.
        let lease2 = mgr.acquire_forward(&profile, "10.126.126.2", 9777).unwrap();
        assert!(lease2.was_warm);
        assert_eq!(lease2.local_addr, lease1.local_addr);
        assert_eq!(backend.starts.load(Ordering::SeqCst), 1);

        mgr.release_session_at("et-1", t0);
        assert_eq!(mgr.reap_expired_at(t0 + Duration::from_secs(60)), 0);
        assert_eq!(mgr.reap_expired_at(t0 + Duration::from_secs(181)), 1);
        assert_eq!(mgr.status("et-1"), EasyTierStatus::Idle);
        assert!(backend.stopped_flags.lock().unwrap()[0].load(Ordering::SeqCst));
    }
}
