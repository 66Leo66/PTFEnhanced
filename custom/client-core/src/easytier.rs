//! Strict `no-tun` EasyTier TOML sanitizer and on-demand warm-keepalive runtime manager.
//!
//! Enforces `flags.no_tun = true`, clears TUN IPv4/DHCP settings, isolates/disables conflicting
//! local RPC portals, and dynamically injects a localhost UDP `[[port_forward]]` rule so
//! `punktfunk-core` dials `127.0.0.1:<ephemeral_port>` with zero TUN drivers or `VpnService`.

use crate::model::EasyTierNetworkProfile;
use anyhow::{anyhow, Context, Result};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Live lifecycle status of one `ETNet` profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EasyTierStatus {
    Idle,
    Starting,
    Active,
    /// Post-stream warm keepalive (`remaining_secs` left before shutdown).
    Warm { remaining_secs: u64 },
    /// Manually warmed up by the user; stays running until torn down.
    ManualWarm,
}

/// Live snapshot of one EasyTier peer visible in the mesh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EasyTierPeerInfo {
    pub peer_id: u32,
    pub hostname: String,
    pub mesh_ipv4: Option<String>,
    pub is_p2p: bool,
    pub is_public_server: bool,
    pub cost: i32,
    pub tunnel_proto: String,
    pub latency_ms: Option<f32>,
    pub loss_rate: Option<f32>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub nat_type: String,
    pub kcp_input: bool,
    pub quic_input: bool,
    pub version: String,
}

/// Live telemetry snapshot of one running EasyTier `no_tun` instance.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EasyTierNetworkTelemetry {
    pub local_hostname: String,
    pub local_ipv4: Option<String>,
    pub local_nat_type: String,
    pub total_rx_bytes: u64,
    pub total_tx_bytes: u64,
    pub rx_bytes_per_sec: u64,
    pub tx_bytes_per_sec: u64,
    pub kcp_source_started: bool,
    pub kcp_dest_started: bool,
    pub kcp_active_sessions: usize,
    pub quic_source_started: bool,
    pub quic_dest_started: bool,
    pub quic_active_sessions: usize,
    pub kcp_tunnel_established: bool,
    pub quic_tunnel_established: bool,
    pub active_port_forwards: usize,
    pub peers: Vec<EasyTierPeerInfo>,
    pub latest_error: Option<String>,
}

/// Format a byte count into a compact human-readable string (B / KiB / MiB / GiB).
pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

/// Format a byte-per-second throughput rate into a compact string.
pub fn format_rate(bytes_per_sec: u64) -> String {
    format!("{}/s", format_bytes(bytes_per_sec))
}

/// Result of in-memory TOML sanitization prior to launching an EasyTier `no_tun` instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SanitizedEasyTierConfig {
    pub profile_id: String,
    pub profile_name: String,
    pub local_bind: Option<SocketAddr>,
    pub remote_target: Option<String>,
    pub sanitized_toml: String,
    pub extracted_virtual_ip: Option<String>,
}

/// Bounded timing and stability thresholds for pre-stream EasyTier P2P warmup.
#[derive(Clone, Debug)]
pub struct P2pStabilizeConfig {
    /// Absolute wall-clock ceiling for P2P trigger + settling before dialing anyway.
    pub max_wait: Duration,
    /// Maximum wait for the target IP to appear in OSPF routes after cold start.
    pub route_wait_budget: Duration,
    /// Maximum wait for a relayed peer to transition to direct P2P.
    pub p2p_wait_budget: Duration,
    /// Maximum wait after entering P2P for RTT/loss spikes to settle.
    pub post_p2p_settle_budget: Duration,
    pub poll_interval: Duration,
    pub trigger_interval: Duration,
    /// Minimum spacing between two consecutive healthy RTT samples.
    pub min_sample_gap: Duration,
    pub required_stable_samples: u8,
    pub max_healthy_loss_rate: f32,
}

impl Default for P2pStabilizeConfig {
    fn default() -> Self {
        Self {
            max_wait: Duration::from_millis(6_000),
            route_wait_budget: Duration::from_millis(2_500),
            p2p_wait_budget: Duration::from_millis(4_000),
            post_p2p_settle_budget: Duration::from_millis(2_600),
            poll_interval: Duration::from_millis(250),
            trigger_interval: Duration::from_millis(1_100),
            min_sample_gap: Duration::from_millis(350),
            required_stable_samples: 2,
            max_healthy_loss_rate: 0.05,
        }
    }
}

/// Outcome of [`EasyTierManager::stabilize_target_peer`].
#[derive(Clone, Debug, PartialEq)]
pub enum P2pStabilizeOutcome {
    TelemetryUnavailable,
    AlreadyStableP2p { proto: String, rtt_ms: f32 },
    StabilizedP2p { proto: String, rtt_ms: f32 },
    P2pTimedOutSettling { proto: String, rtt_ms: Option<f32> },
    RelayFallback,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum StabilityDecision {
    WaitRoute,
    WaitP2p {
        relay_rtt_ms: Option<f32>,
    },
    StabilizingP2p {
        proto: String,
        rtt_ms: Option<f32>,
        loss_rate: Option<f32>,
        stable_streak: u8,
    },
    AlreadyStableP2p {
        proto: String,
        rtt_ms: f32,
    },
    StableP2p {
        proto: String,
        rtt_ms: f32,
    },
    ProceedRouteTimeout,
    ProceedRelayUnlikely,
    ProceedRelayTimeout,
    ProceedP2pTimeout {
        proto: String,
        rtt_ms: Option<f32>,
    },
}

fn nat_is_hard_symmetric(nat: &str) -> bool {
    matches!(nat, "Symmetric" | "SymUdpFirewall")
}

/// Pure deterministic tracker that gates session start across a relay→P2P transition until
/// EasyTier reports consecutive low-loss, bounded-jitter RTT samples on the direct tunnel.
#[derive(Default)]
pub(crate) struct LinkStabilityTracker {
    saw_initial_peer: bool,
    p2p_entered_at: Option<Instant>,
    prev_healthy: Option<(Instant, f32)>,
    stable_streak: u8,
}

impl LinkStabilityTracker {
    pub(crate) fn observe(
        &mut self,
        now: Instant,
        started: Instant,
        local_nat: &str,
        peer: Option<&EasyTierPeerInfo>,
        cfg: &P2pStabilizeConfig,
    ) -> StabilityDecision {
        let Some(p) = peer else {
            if now.saturating_duration_since(started) >= cfg.route_wait_budget {
                return StabilityDecision::ProceedRouteTimeout;
            }
            return StabilityDecision::WaitRoute;
        };

        if !p.is_p2p {
            self.saw_initial_peer = true;
            self.p2p_entered_at = None;
            self.prev_healthy = None;
            self.stable_streak = 0;
            if nat_is_hard_symmetric(local_nat) && nat_is_hard_symmetric(&p.nat_type) {
                return StabilityDecision::ProceedRelayUnlikely;
            }
            if now.saturating_duration_since(started) >= cfg.p2p_wait_budget {
                return StabilityDecision::ProceedRelayTimeout;
            }
            return StabilityDecision::WaitP2p {
                relay_rtt_ms: p.latency_ms,
            };
        }

        // Fast path: already warm, direct P2P with measured RTT and negligible loss.
        if !self.saw_initial_peer
            && let Some(rtt_ms) = p.latency_ms.filter(|&r| r > 0.0)
            && p.loss_rate.unwrap_or(0.0) <= 0.02
        {
            self.saw_initial_peer = true;
            return StabilityDecision::AlreadyStableP2p {
                proto: p.tunnel_proto.clone(),
                rtt_ms,
            };
        }
        self.saw_initial_peer = true;

        let p2p_since = *self.p2p_entered_at.get_or_insert(now);
        let loss = p.loss_rate.unwrap_or(0.0);
        if let Some(rtt_ms) = p.latency_ms.filter(|&r| r > 0.0)
            && loss <= cfg.max_healthy_loss_rate
        {
            match self.prev_healthy {
                None => {
                    self.prev_healthy = Some((now, rtt_ms));
                    self.stable_streak = 1;
                }
                Some((prev_at, prev_rtt)) => {
                    if now.saturating_duration_since(prev_at) >= cfg.min_sample_gap {
                        let allowed_delta = (prev_rtt * 0.40).max(25.0);
                        if (rtt_ms - prev_rtt).abs() <= allowed_delta {
                            self.stable_streak = self.stable_streak.saturating_add(1);
                        } else {
                            // Large RTT jump right after relay→P2P switch: re-anchor baseline.
                            self.stable_streak = 1;
                        }
                        self.prev_healthy = Some((now, rtt_ms));
                    }
                }
            }
            if self.stable_streak >= cfg.required_stable_samples {
                return StabilityDecision::StableP2p {
                    proto: p.tunnel_proto.clone(),
                    rtt_ms,
                };
            }
        } else {
            self.prev_healthy = None;
            self.stable_streak = 0;
        }

        if now.saturating_duration_since(p2p_since) >= cfg.post_p2p_settle_budget
            || now.saturating_duration_since(started) >= cfg.max_wait
        {
            return StabilityDecision::ProceedP2pTimeout {
                proto: p.tunnel_proto.clone(),
                rtt_ms: p.latency_ms,
            };
        }

        StabilityDecision::StabilizingP2p {
            proto: p.tunnel_proto.clone(),
            rtt_ms: p.latency_ms,
            loss_rate: p.loss_rate,
            stable_streak: self.stable_streak,
        }
    }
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

fn sanitize_easytier_toml_inner(
    profile: &EasyTierNetworkProfile,
    forward: Option<(&str, u16, u16)>,
) -> Result<SanitizedEasyTierConfig> {
    let mut table: toml::Table = toml::from_str(&profile.raw_toml)
        .with_context(|| format!("parse EasyTier TOML for '{}'", profile.name))?;

    let extracted_virtual_ip = table
        .get("ipv4")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    if !table.contains_key("instance_name") {
        table.insert(
            "instance_name".to_string(),
            toml::Value::String(profile.name.clone()),
        );
    }

    if extracted_virtual_ip.is_none() {
        table.remove("ipv4");
    }
    let dhcp_enabled = match table.get("dhcp") {
        Some(toml::Value::Boolean(b)) => *b,
        Some(toml::Value::String(s)) => !s.trim().is_empty(),
        _ => false,
    };
    if extracted_virtual_ip.is_none() && !dhcp_enabled {
        table.insert("dhcp".to_string(), toml::Value::Boolean(true));
    }

    table.remove("rpc_portal");
    table.remove("vpn_portal_config");

    if let Some(listeners) = table.get_mut("listeners").and_then(|v| v.as_array_mut()) {
        listeners.retain(|item| {
            let Some(uri) = item.as_str() else {
                return false;
            };
            let scheme = uri.split("://").next().unwrap_or("").to_ascii_lowercase();
            matches!(scheme.as_str(), "tcp" | "udp" | "ws" | "wss" | "quic" | "ring")
        });
    }

    let flags = table
        .entry("flags".to_string())
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let flags_tbl = flags
        .as_table_mut()
        .ok_or_else(|| anyhow!("EasyTier TOML 'flags' must be a table"))?;
    flags_tbl.remove("disable_rpc_portal");
    flags_tbl.remove("disableRpcPortal");
    flags_tbl.insert("no_tun".to_string(), toml::Value::Boolean(true));
    flags_tbl.insert("use_smoltcp".to_string(), toml::Value::Boolean(true));
    flags_tbl.insert("accept_dns".to_string(), toml::Value::Boolean(false));
    flags_tbl.insert("disable_upnp".to_string(), toml::Value::Boolean(true));
    // Advertise `need_p2p` so remote hosts running `lazy_p2p = true` punch eagerly too.
    let p2p_disabled = flags_tbl
        .get("disable_p2p")
        .and_then(toml::Value::as_bool)
        .unwrap_or(false);
    if !p2p_disabled && !flags_tbl.contains_key("need_p2p") {
        flags_tbl.insert("need_p2p".to_string(), toml::Value::Boolean(true));
    }

    let (local_bind, remote_target) = if let Some((et_ip, remote_port, local_port)) = forward {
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
        (Some(local_bind), Some(remote_target))
    } else {
        (None, None)
    };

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

/// Parse user-supplied EasyTier TOML, enforce strict `no-tun` invariants, and append one UDP forward.
pub fn sanitize_easytier_toml(
    profile: &EasyTierNetworkProfile,
    et_ip: &str,
    remote_port: u16,
    local_port: u16,
) -> Result<SanitizedEasyTierConfig> {
    sanitize_easytier_toml_inner(profile, Some((et_ip, remote_port, local_port)))
}

/// Parse user-supplied EasyTier TOML and enforce strict `no-tun` invariants for manual warmup.
pub fn sanitize_easytier_toml_for_warmup(
    profile: &EasyTierNetworkProfile,
) -> Result<SanitizedEasyTierConfig> {
    sanitize_easytier_toml_inner(profile, None)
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
    fn telemetry(&self) -> Option<EasyTierNetworkTelemetry> {
        None
    }
    /// Collect an immediate fresh telemetry snapshot (bypassing the 1 s background tick).
    fn refresh_telemetry(&self) -> Option<EasyTierNetworkTelemetry> {
        self.telemetry()
    }
    /// Explicitly wake EasyTier's lazy P2P / hole-punching connectors for `target_ip` (or all peers).
    fn trigger_p2p(&self, _target_ip: Option<Ipv4Addr>) -> Result<usize> {
        Ok(0)
    }
    /// Hot-apply localhost UDP port-forward rules without restarting the mesh.
    fn update_udp_forwards(&self, _forwards: &[(SocketAddr, SocketAddr)]) -> Result<()> {
        Err(anyhow!("runtime port-forward hot update unsupported"))
    }
}

/// Pluggable backend that runs a sanitized `no_tun` EasyTier TOML instance in-process.
pub trait EasyTierBackend: Send + Sync {
    fn start(&self, config: &SanitizedEasyTierConfig) -> Result<Box<dyn RunningInstance>>;
}

/// Default in-process EasyTier runtime backend (`easytier-embed` feature).
#[derive(Default)]
pub struct EmbeddedEasyTierBackend;

#[cfg(feature = "easytier-embed")]
enum InstanceCommand {
    UpdateForwards {
        forwards: Vec<(SocketAddr, SocketAddr)>,
        reply: std::sync::mpsc::SyncSender<Result<()>>,
    },
    TriggerP2p {
        target_ip: Option<Ipv4Addr>,
        reply: std::sync::mpsc::SyncSender<Result<usize>>,
    },
    RefreshTelemetry {
        reply: std::sync::mpsc::SyncSender<EasyTierNetworkTelemetry>,
    },
    Stop,
}

#[cfg(feature = "easytier-embed")]
struct RealEasyTierInstance {
    cmd_tx: tokio::sync::mpsc::UnboundedSender<InstanceCommand>,
    ready: Arc<AtomicBool>,
    telemetry: Arc<Mutex<EasyTierNetworkTelemetry>>,
}

#[cfg(feature = "easytier-embed")]
impl RunningInstance for RealEasyTierInstance {
    fn stop(&self) {
        self.ready.store(false, Ordering::SeqCst);
        let _ = self.cmd_tx.send(InstanceCommand::Stop);
    }

    fn peer_ready(&self) -> bool {
        self.ready.load(Ordering::Relaxed)
    }

    fn telemetry(&self) -> Option<EasyTierNetworkTelemetry> {
        Some(self.telemetry.lock().unwrap().clone())
    }

    fn refresh_telemetry(&self) -> Option<EasyTierNetworkTelemetry> {
        let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
        if self
            .cmd_tx
            .send(InstanceCommand::RefreshTelemetry { reply: reply_tx })
            .is_err()
        {
            return self.telemetry();
        }
        reply_rx
            .recv_timeout(Duration::from_millis(800))
            .ok()
            .or_else(|| self.telemetry())
    }

    fn trigger_p2p(&self, target_ip: Option<Ipv4Addr>) -> Result<usize> {
        let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
        self.cmd_tx
            .send(InstanceCommand::TriggerP2p {
                target_ip,
                reply: reply_tx,
            })
            .map_err(|_| anyhow!("easytier worker stopped"))?;
        reply_rx
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| anyhow!("timed out triggering easytier P2P"))?
    }

    fn update_udp_forwards(&self, forwards: &[(SocketAddr, SocketAddr)]) -> Result<()> {
        let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
        self.cmd_tx
            .send(InstanceCommand::UpdateForwards {
                forwards: forwards.to_vec(),
                reply: reply_tx,
            })
            .map_err(|_| anyhow!("easytier worker stopped"))?;
        reply_rx
            .recv_timeout(Duration::from_secs(4))
            .map_err(|_| anyhow!("timed out updating easytier port forwards"))?
    }
}

#[cfg(feature = "easytier-embed")]
impl Drop for RealEasyTierInstance {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(feature = "easytier-embed")]
fn nat_type_label(raw: i32) -> &'static str {
    match raw {
        1 => "OpenInternet",
        2 => "NoPAT",
        3 => "FullCone",
        4 => "Restricted",
        5 => "PortRestricted",
        6 => "Symmetric",
        7 => "SymUdpFirewall",
        8 => "SymEasyInc",
        9 => "SymEasyDec",
        _ => "Unknown",
    }
}

#[cfg(feature = "easytier-embed")]
async fn collect_easytier_telemetry(
    instance: &easytier::instance::factory::NativeCoreInstance,
    active_port_forwards: usize,
    prev_bytes: &mut Option<(u64, u64, Instant)>,
) -> EasyTierNetworkTelemetry {
    use easytier_core::gateway::proxy::wrapped_transport::{
        WrappedTransportKind, WrappedTransportRole,
    };
    use std::collections::{BTreeSet, HashMap as StdHashMap};
    use std::net::Ipv4Addr;

    let node = instance.node_snapshot().await;
    let peer_snaps = instance.peer_snapshots().await;
    let routes = instance.route_snapshots().await;

    let local_peer_id = node.peer_id;
    let local_ipv4 = node.ipv4_addr.map(|inet| inet.address().to_string());
    let local_nat_type = nat_type_label(node.stun_info.udp_nat_type).to_string();

    let kcp_source_started = instance
        .wrapped_transport_is_started(WrappedTransportKind::Kcp, WrappedTransportRole::Source);
    let kcp_dest_started = instance
        .wrapped_transport_is_started(WrappedTransportKind::Kcp, WrappedTransportRole::Destination);
    let kcp_active_sessions = instance
        .wrapped_tcp_proxy_entry_snapshots(WrappedTransportKind::Kcp, WrappedTransportRole::Source)
        .len()
        + instance
            .wrapped_tcp_proxy_entry_snapshots(
                WrappedTransportKind::Kcp,
                WrappedTransportRole::Destination,
            )
            .len();

    let quic_source_started = instance
        .wrapped_transport_is_started(WrappedTransportKind::Quic, WrappedTransportRole::Source);
    let quic_dest_started = instance
        .wrapped_transport_is_started(WrappedTransportKind::Quic, WrappedTransportRole::Destination);
    let quic_active_sessions = instance
        .wrapped_tcp_proxy_entry_snapshots(WrappedTransportKind::Quic, WrappedTransportRole::Source)
        .len()
        + instance
            .wrapped_tcp_proxy_entry_snapshots(
                WrappedTransportKind::Quic,
                WrappedTransportRole::Destination,
            )
            .len();

    let mut peer_map: StdHashMap<u32, &_> = StdHashMap::new();
    let mut total_rx_bytes = 0u64;
    let mut total_tx_bytes = 0u64;
    let mut kcp_tunnel_established = false;
    let mut quic_tunnel_established = false;

    for snap in &peer_snaps {
        peer_map.insert(snap.peer_id, snap);
        for conn in &snap.conns {
            if let Some(stats) = conn.stats.as_ref() {
                total_rx_bytes = total_rx_bytes.saturating_add(stats.rx_bytes);
                total_tx_bytes = total_tx_bytes.saturating_add(stats.tx_bytes);
            }
            if !conn.is_closed {
                if let Some(tunnel) = conn.tunnel.as_ref() {
                    let proto = tunnel.tunnel_type.to_ascii_lowercase();
                    if proto.contains("quic") {
                        quic_tunnel_established = true;
                    }
                    if proto.contains("kcp") {
                        kcp_tunnel_established = true;
                    }
                }
            }
        }
    }

    let mut route_map: StdHashMap<u32, &_> = StdHashMap::new();
    let mut all_ids: BTreeSet<u32> = BTreeSet::new();
    for route in &routes {
        if route.peer_id != local_peer_id {
            route_map.insert(route.peer_id, route);
            all_ids.insert(route.peer_id);
        }
    }
    for snap in &peer_snaps {
        if snap.peer_id != local_peer_id {
            all_ids.insert(snap.peer_id);
        }
    }

    let mut peers = Vec::with_capacity(all_ids.len());
    for pid in all_ids {
        let route = route_map.get(&pid).copied();
        let snap = peer_map.get(&pid).copied();

        let mesh_ipv4 = route
            .and_then(|r| r.ipv4_addr.as_ref())
            .and_then(|inet| inet.address.as_ref())
            .map(|a| Ipv4Addr::from(a.addr).to_string());

        let mut rx_bytes = 0u64;
        let mut tx_bytes = 0u64;
        let mut min_latency_us: Option<u64> = None;
        let mut max_loss: Option<f32> = None;
        let mut protos: BTreeSet<String> = BTreeSet::new();
        let mut has_active_direct = false;
        let mut fallback_remote_label: Option<String> = None;

        if let Some(snap) = snap {
            for conn in &snap.conns {
                if let Some(stats) = conn.stats.as_ref() {
                    rx_bytes = rx_bytes.saturating_add(stats.rx_bytes);
                    tx_bytes = tx_bytes.saturating_add(stats.tx_bytes);
                    if !conn.is_closed && stats.latency_us > 0 {
                        min_latency_us = Some(
                            min_latency_us.map_or(stats.latency_us, |cur| cur.min(stats.latency_us)),
                        );
                    }
                }
                if !conn.is_closed {
                    has_active_direct = true;
                    max_loss = Some(max_loss.map_or(conn.loss_rate, |cur| cur.max(conn.loss_rate)));
                    if let Some(tunnel) = conn.tunnel.as_ref() {
                        if !tunnel.tunnel_type.is_empty() {
                            protos.insert(tunnel.tunnel_type.to_ascii_uppercase());
                        }
                        if fallback_remote_label.is_none() {
                            if let Some(remote) = tunnel.remote_addr.as_ref() {
                                if !remote.url.is_empty() {
                                    fallback_remote_label = Some(remote.url.clone());
                                }
                            }
                        }
                    }
                }
            }
        }

        let is_public_server = route
            .and_then(|r| r.feature_flag.as_ref())
            .is_some_and(|f| f.is_public_server)
            || (route.is_none() && mesh_ipv4.is_none());

        let cost = route.map_or(if has_active_direct { 1 } else { 0 }, |r| r.cost);
        let is_p2p = has_active_direct && !is_public_server && cost <= 1;

        let tunnel_proto = if !protos.is_empty() {
            protos.into_iter().collect::<Vec<_>>().join("+")
        } else if cost > 1 {
            "RELAY".to_string()
        } else {
            "-".to_string()
        };

        let latency_ms = min_latency_us
            .map(|us| us as f32 / 1000.0)
            .or_else(|| route.filter(|r| r.path_latency > 0).map(|r| r.path_latency as f32));

        let hostname = route
            .map(|r| r.hostname.trim().to_string())
            .filter(|h| !h.is_empty())
            .or(fallback_remote_label)
            .unwrap_or_else(|| format!("peer-{pid}"));

        let nat_type = route
            .and_then(|r| r.stun_info.as_ref())
            .map(|s| nat_type_label(s.udp_nat_type).to_string())
            .unwrap_or_else(|| "Unknown".to_string());

        let (kcp_input, quic_input) = route
            .and_then(|r| r.feature_flag.as_ref())
            .map_or((false, false), |f| (f.kcp_input, f.quic_input));

        let version = route.map(|r| r.version.clone()).unwrap_or_default();

        peers.push(EasyTierPeerInfo {
            peer_id: pid,
            hostname,
            mesh_ipv4,
            is_p2p,
            is_public_server,
            cost,
            tunnel_proto,
            latency_ms,
            loss_rate: max_loss,
            rx_bytes,
            tx_bytes,
            nat_type,
            kcp_input,
            quic_input,
            version,
        });
    }

    // Show mesh peers first (sorted by name/IP), followed by public relay servers.
    peers.sort_by(|a, b| {
        a.is_public_server
            .cmp(&b.is_public_server)
            .then_with(|| a.hostname.cmp(&b.hostname))
            .then_with(|| a.mesh_ipv4.cmp(&b.mesh_ipv4))
    });

    let now = Instant::now();
    let (rx_bytes_per_sec, tx_bytes_per_sec) = if let Some((prev_rx, prev_tx, prev_at)) = *prev_bytes
    {
        let dt = now.saturating_duration_since(prev_at).as_secs_f64();
        if dt > 0.05 {
            let rx_rate = (total_rx_bytes.saturating_sub(prev_rx) as f64 / dt) as u64;
            let tx_rate = (total_tx_bytes.saturating_sub(prev_tx) as f64 / dt) as u64;
            (rx_rate, tx_rate)
        } else {
            (0, 0)
        }
    } else {
        (0, 0)
    };
    *prev_bytes = Some((total_rx_bytes, total_tx_bytes, now));

    EasyTierNetworkTelemetry {
        local_hostname: node.hostname,
        local_ipv4,
        local_nat_type,
        total_rx_bytes,
        total_tx_bytes,
        rx_bytes_per_sec,
        tx_bytes_per_sec,
        kcp_source_started,
        kcp_dest_started,
        kcp_active_sessions,
        quic_source_started,
        quic_dest_started,
        quic_active_sessions,
        kcp_tunnel_established,
        quic_tunnel_established,
        active_port_forwards,
        peers,
        latest_error: instance.latest_error(),
    }
}

/// Format an `anyhow::Error` concisely without duplicating nested error text or giant serde field lists.
pub fn format_concise_error(err: &anyhow::Error) -> String {
    let mut parts: Vec<String> = Vec::new();
    for cause in err.chain() {
        let mut msg = cause.to_string().trim().to_string();
        if msg.is_empty() {
            continue;
        }
        if let Some(idx) = msg.find(", expected one of `") {
            msg.truncate(idx);
        }
        let msg = msg.trim().to_string();
        if parts.iter().any(|p| p.contains(&msg)) {
            continue;
        }
        parts.push(msg);
    }
    if parts.is_empty() {
        return err.to_string();
    }
    let joined = parts.join(": ");
    if joined.len() > 420 {
        let mut cut = 420;
        while cut > 0 && !joined.is_char_boundary(cut) {
            cut -= 1;
        }
        format!("{}…", joined[..cut].trim_end())
    } else {
        joined
    }
}

#[cfg(feature = "easytier-embed")]
async fn trigger_p2p_on_instance(
    instance: &easytier::instance::factory::NativeCoreInstance,
    target_ip: Option<Ipv4Addr>,
) -> usize {
    use std::collections::BTreeSet;

    let pm = instance.peer_manager();
    let local_peer_id = pm.my_peer_id();
    let mut peer_ids: BTreeSet<u32> = BTreeSet::new();

    if let Some(ip) = target_ip {
        let (dst_peers, _) = pm.get_msg_dst_peer_ipv4(&ip).await;
        for pid in dst_peers {
            if pid != local_peer_id {
                peer_ids.insert(pid);
            }
        }
        if peer_ids.is_empty() {
            for route in instance.route_snapshots().await {
                if route.peer_id == local_peer_id {
                    continue;
                }
                let route_ip = route
                    .ipv4_addr
                    .as_ref()
                    .and_then(|inet| inet.address.as_ref())
                    .map(|a| Ipv4Addr::from(a.addr));
                if route_ip == Some(ip) {
                    peer_ids.insert(route.peer_id);
                }
            }
        }
    } else {
        for route in instance.route_snapshots().await {
            if route.peer_id == local_peer_id {
                continue;
            }
            let is_public = route
                .feature_flag
                .as_ref()
                .is_some_and(|f| f.is_public_server);
            if !is_public && !pm.has_directly_connected_conn(route.peer_id) {
                peer_ids.insert(route.peer_id);
            }
        }
    }

    let mut triggered = 0usize;
    for pid in peer_ids {
        if !pm.has_directly_connected_conn(pid) {
            pm.mark_recent_traffic(pid);
            triggered += 1;
        }
    }
    // Wake direct/hole-punch connectors immediately even when `lazy_p2p = false`.
    if triggered > 0 || target_ip.is_none() {
        pm.p2p_demand_notify().notify();
    }
    triggered
}

impl EasyTierBackend for EmbeddedEasyTierBackend {
    fn start(&self, config: &SanitizedEasyTierConfig) -> Result<Box<dyn RunningInstance>> {
        #[cfg(feature = "easytier-embed")]
        {
            use easytier::common::config::TomlConfig;
            use easytier::instance::factory::create_native_instance;
            use easytier_core::config::gateway::PortForwardConfig;
            use easytier_core::config::runtime::CoreInstanceRuntimeConfig;
            use easytier_core::instance::CoreInstanceConfig;

            let base_toml = config.sanitized_toml.clone();
            let toml_cfg = TomlConfig::new_from_str(&base_toml)
                .context("load sanitized EasyTier no-tun config")?;
            let instance = create_native_instance(toml_cfg)
                .context("construct EasyTier no-tun instance")?;
            let initial_forwards = usize::from(config.local_bind.is_some());
            let ready = Arc::new(AtomicBool::new(false));
            let ready_bg = ready.clone();
            let telemetry = Arc::new(Mutex::new(EasyTierNetworkTelemetry {
                active_port_forwards: initial_forwards,
                ..Default::default()
            }));
            let telemetry_bg = telemetry.clone();
            let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel::<InstanceCommand>();
            let (start_tx, start_rx) = std::sync::mpsc::sync_channel::<Result<()>>(1);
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
                            let _ = start_tx.send(Err(anyhow!("init easytier runtime: {e}")));
                            return;
                        }
                    };
                    rt.block_on(async move {
                        if let Err(e) = instance.start().await {
                            tracing::error!(error = %e, "easytier no-tun instance did not start");
                            let _ = start_tx.send(Err(anyhow!("start easytier instance: {e}")));
                            return;
                        }
                        let mut active_forwards = initial_forwards;
                        let mut prev_bytes = None;
                        let snap = collect_easytier_telemetry(
                            &instance,
                            active_forwards,
                            &mut prev_bytes,
                        )
                        .await;
                        *telemetry_bg.lock().unwrap() = snap;

                        ready_bg.store(true, Ordering::SeqCst);
                        let _ = start_tx.send(Ok(()));

                        let mut tick = tokio::time::interval(Duration::from_secs(1));
                        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                        loop {
                            tokio::select! {
                                maybe_cmd = cmd_rx.recv() => {
                                    match maybe_cmd {
                                        Some(InstanceCommand::UpdateForwards { forwards, reply }) => {
                                            let res = async {
                                                let parsed = TomlConfig::new_from_str(&base_toml)
                                                    .context("reload base easytier TOML")?;
                                                let mut normalized = CoreInstanceConfig::from_toml(&parsed)
                                                    .context("normalize easytier runtime config")?;
                                                normalized.connectivity.runtime.gateway.port_forwards =
                                                    forwards
                                                        .iter()
                                                        .map(|(bind_addr, dst_addr)| PortForwardConfig {
                                                            bind_addr: *bind_addr,
                                                            dst_addr: *dst_addr,
                                                            proto: "udp".to_string(),
                                                        })
                                                        .collect();
                                                let runtime_cfg = CoreInstanceRuntimeConfig {
                                                    services: normalized.connectivity.runtime,
                                                    peer: Arc::new(normalized.peer.snapshot),
                                                };
                                                instance
                                                    .update_runtime_config(runtime_cfg)
                                                    .await
                                                    .context("apply easytier port forwards")?;
                                                active_forwards = forwards.len();
                                                Ok(())
                                            }
                                            .await;
                                            let _ = reply.send(res);
                                        }
                                        Some(InstanceCommand::TriggerP2p { target_ip, reply }) => {
                                            let n = trigger_p2p_on_instance(&instance, target_ip).await;
                                            let _ = reply.send(Ok(n));
                                        }
                                        Some(InstanceCommand::RefreshTelemetry { reply }) => {
                                            let snap = collect_easytier_telemetry(
                                                &instance,
                                                active_forwards,
                                                &mut prev_bytes,
                                            )
                                            .await;
                                            *telemetry_bg.lock().unwrap() = snap.clone();
                                            let _ = reply.send(snap);
                                        }
                                        Some(InstanceCommand::Stop) | None => break,
                                    }
                                }
                                _ = tick.tick() => {
                                    let snap = collect_easytier_telemetry(
                                        &instance,
                                        active_forwards,
                                        &mut prev_bytes,
                                    )
                                    .await;
                                    *telemetry_bg.lock().unwrap() = snap;
                                }
                            }
                        }

                        ready_bg.store(false, Ordering::SeqCst);
                        instance.stop().await;
                    });
                })
                .context("spawn easytier no-tun worker")?;
            match start_rx.recv_timeout(Duration::from_secs(6)) {
                Ok(Ok(())) => Ok(Box::new(RealEasyTierInstance {
                    cmd_tx,
                    ready,
                    telemetry,
                })),
                Ok(Err(e)) => Err(e),
                Err(_) => {
                    let _ = cmd_tx.send(InstanceCommand::Stop);
                    Err(anyhow!("timed out starting EasyTier no-tun instance"))
                }
            }
        }
        #[cfg(not(feature = "easytier-embed"))]
        {
            tracing::warn!(
                profile = %config.profile_name,
                local_bind = ?config.local_bind,
                remote = ?config.remote_target,
                "built without `easytier-embed` feature"
            );
            Err(anyhow!(
                "EasyTier runtime not compiled in (enable feature `easytier-embed`)"
            ))
        }
    }
}

struct ManagedSlot {
    instance: Box<dyn RunningInstance>,
    raw_toml: String,
    active_sessions: usize,
    manual_warm: bool,
    idle_since: Option<Instant>,
    forwards: HashMap<(String, u16), SocketAddr>,
}

/// Manages on-demand startup, manual warmup/teardown, telemetry, and warm keepalive for `ETNet`s.
pub struct EasyTierManager {
    backend: Arc<dyn EasyTierBackend>,
    keepalive: Arc<Mutex<Duration>>,
    slots: Arc<Mutex<HashMap<String, ManagedSlot>>>,
    expiry: OnceLock<mpsc::SyncSender<()>>,
}

impl EasyTierManager {
    pub fn new(backend: Arc<dyn EasyTierBackend>, keepalive: Duration) -> Self {
        Self {
            backend,
            keepalive: Arc::new(Mutex::new(keepalive)),
            slots: Arc::new(Mutex::new(HashMap::new())),
            expiry: OnceLock::new(),
        }
    }

    pub fn embedded(keepalive: Duration) -> Self {
        Self::new(Arc::new(EmbeddedEasyTierBackend), keepalive)
    }

    pub fn set_keepalive(&self, duration: Duration) {
        *self.keepalive.lock().unwrap() = duration;
        if let Some(timer) = self.expiry.get() {
            let _ = timer.try_send(());
        }
    }

    /// Inspect current lifecycle status for an `ETNet`.
    pub fn status(&self, et_net_id: &str) -> EasyTierStatus {
        self.reap_expired_at(Instant::now());
        let keepalive = *self.keepalive.lock().unwrap();
        let slots = self.slots.lock().unwrap();
        let Some(slot) = slots.get(et_net_id) else {
            return EasyTierStatus::Idle;
        };
        if slot.active_sessions > 0 {
            EasyTierStatus::Active
        } else if slot.manual_warm {
            EasyTierStatus::ManualWarm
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

    /// Latest live network and peer telemetry for a running `ETNet`, if available.
    pub fn telemetry(&self, et_net_id: &str) -> Option<EasyTierNetworkTelemetry> {
        self.reap_expired_at(Instant::now());
        let slots = self.slots.lock().unwrap();
        slots.get(et_net_id).and_then(|s| s.instance.telemetry())
    }

    /// Returns `true` if the `ETNet` instance is already running and peer-ready (warm).
    pub fn is_warm(&self, et_net_id: &str) -> bool {
        self.reap_expired_at(Instant::now());
        let slots = self.slots.lock().unwrap();
        slots
            .get(et_net_id)
            .is_some_and(|s| s.instance.peer_ready())
    }

    /// Manually start (or pin as warm) an `ETNet` so P2P peers establish before streaming.
    pub fn warmup(&self, profile: &EasyTierNetworkProfile) -> Result<()> {
        self.reap_expired_at(Instant::now());
        {
            let mut slots = self.slots.lock().unwrap();
            if let Some(slot) = slots.get_mut(&profile.id) {
                if slot.raw_toml == profile.raw_toml {
                    slot.manual_warm = true;
                    slot.idle_since = None;
                    return Ok(());
                }
                slot.instance.stop();
                slots.remove(&profile.id);
            }
        }

        let sanitized = sanitize_easytier_toml_for_warmup(profile)?;
        let instance = self.backend.start(&sanitized)?;
        let _ = instance.trigger_p2p(None);
        let mut slots = self.slots.lock().unwrap();
        slots.insert(
            profile.id.clone(),
            ManagedSlot {
                instance,
                raw_toml: profile.raw_toml.clone(),
                active_sessions: 0,
                manual_warm: true,
                idle_since: None,
                forwards: HashMap::new(),
            },
        );
        Ok(())
    }

    /// Explicitly trigger EasyTier lazy P2P / hole-punching for `target_ip` (or all mesh peers).
    pub fn trigger_p2p(&self, et_net_id: &str, target_ip: Option<Ipv4Addr>) -> Result<usize> {
        self.reap_expired_at(Instant::now());
        let slots = self.slots.lock().unwrap();
        let slot = slots
            .get(et_net_id)
            .ok_or_else(|| anyhow!("EasyTier profile '{et_net_id}' is not running"))?;
        slot.instance.trigger_p2p(target_ip)
    }

    /// Trigger lazy P2P for `target_ip` and wait within bounded limits for a relay→P2P switch
    /// and initial ping/loss spike to settle before opening the video stream.
    pub fn stabilize_target_peer<F>(
        &self,
        et_net_id: &str,
        target_ip: &str,
        cfg: &P2pStabilizeConfig,
        cancel: &AtomicBool,
        mut on_status: F,
    ) -> P2pStabilizeOutcome
    where
        F: FnMut(String),
    {
        let Ok(ipv4) = target_ip.trim().parse::<Ipv4Addr>() else {
            return P2pStabilizeOutcome::TelemetryUnavailable;
        };

        let started = Instant::now();
        let mut last_trigger: Option<Instant> = None;
        let mut tracker = LinkStabilityTracker::default();

        loop {
            if cancel.load(Ordering::SeqCst) {
                return P2pStabilizeOutcome::Cancelled;
            }

            let now = Instant::now();
            let snapshot = {
                let slots = self.slots.lock().unwrap();
                let Some(slot) = slots.get(et_net_id) else {
                    return P2pStabilizeOutcome::TelemetryUnavailable;
                };
                if last_trigger.is_none_or(|t| now.saturating_duration_since(t) >= cfg.trigger_interval)
                {
                    let _ = slot.instance.trigger_p2p(Some(ipv4));
                    last_trigger = Some(now);
                }
                slot.instance.refresh_telemetry()
            };

            let Some(tel) = snapshot else {
                return P2pStabilizeOutcome::TelemetryUnavailable;
            };

            let peer = tel
                .peers
                .iter()
                .find(|p| p.mesh_ipv4.as_deref() == Some(target_ip.trim()));

            match tracker.observe(now, started, &tel.local_nat_type, peer, cfg) {
                StabilityDecision::AlreadyStableP2p { proto, rtt_ms } => {
                    return P2pStabilizeOutcome::AlreadyStableP2p { proto, rtt_ms };
                }
                StabilityDecision::StableP2p { proto, rtt_ms } => {
                    on_status(format!(
                        "EasyTier P2P direct link stable ({proto}, {rtt_ms:.0} ms)"
                    ));
                    return P2pStabilizeOutcome::StabilizedP2p { proto, rtt_ms };
                }
                StabilityDecision::ProceedRelayUnlikely => {
                    on_status(format!(
                        "Symmetric NAT on both ends; proceeding over relay for {target_ip}..."
                    ));
                    return P2pStabilizeOutcome::RelayFallback;
                }
                StabilityDecision::ProceedRouteTimeout | StabilityDecision::ProceedRelayTimeout => {
                    return P2pStabilizeOutcome::RelayFallback;
                }
                StabilityDecision::ProceedP2pTimeout { proto, rtt_ms } => {
                    return P2pStabilizeOutcome::P2pTimedOutSettling { proto, rtt_ms };
                }
                StabilityDecision::WaitRoute => {
                    on_status(format!("Waiting for EasyTier route to {target_ip}..."));
                }
                StabilityDecision::WaitP2p { relay_rtt_ms } => {
                    let rtt_txt = relay_rtt_ms
                        .map(|r| format!(", relay {r:.0} ms"))
                        .unwrap_or_default();
                    on_status(format!(
                        "Triggering EasyTier P2P direct tunnel to {target_ip}{rtt_txt}..."
                    ));
                }
                StabilityDecision::StabilizingP2p {
                    proto,
                    rtt_ms,
                    loss_rate,
                    stable_streak,
                } => {
                    let rtt_txt = rtt_ms
                        .map(|r| format!("{r:.0} ms"))
                        .unwrap_or_else(|| "measuring RTT".into());
                    let loss_txt = loss_rate
                        .map(|l| format!(", loss {:.0}%", (l * 100.0).clamp(0.0, 100.0)))
                        .unwrap_or_default();
                    on_status(format!(
                        "EasyTier P2P ({proto}) settling ({rtt_txt}{loss_txt}, {stable_streak}/{})...",
                        cfg.required_stable_samples
                    ));
                }
            }

            if now.saturating_duration_since(started) >= cfg.max_wait {
                return P2pStabilizeOutcome::RelayFallback;
            }
            std::thread::sleep(cfg.poll_interval);
        }
    }

    /// Stop and tear down an `ETNet` instance immediately.
    pub fn teardown(&self, et_net_id: &str) {
        self.stop_profile(et_net_id);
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
        let mut preserve_manual_warm = false;

        {
            let mut slots = self.slots.lock().unwrap();
            if let Some(slot) = slots.get_mut(&profile.id) {
                preserve_manual_warm = slot.manual_warm;
                if slot.raw_toml == profile.raw_toml {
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
                    // Try hot-adding the UDP forward so a manually warmed mesh keeps its P2P tunnels.
                    if let Ok(dst_addr) = format!("{et_ip}:{remote_port}").parse::<SocketAddr>() {
                        if let Ok(local_port) = allocate_ephemeral_udp_port() {
                            if let Ok(local_bind) =
                                format!("127.0.0.1:{local_port}").parse::<SocketAddr>()
                            {
                                let mut all_forwards: Vec<(SocketAddr, SocketAddr)> = slot
                                    .forwards
                                    .iter()
                                    .filter_map(|((ip, p), bind)| {
                                        format!("{ip}:{p}")
                                            .parse::<SocketAddr>()
                                            .ok()
                                            .map(|dst| (*bind, dst))
                                    })
                                    .collect();
                                all_forwards.push((local_bind, dst_addr));
                                if slot.instance.update_udp_forwards(&all_forwards).is_ok() {
                                    slot.forwards.insert(key, local_bind);
                                    slot.active_sessions += 1;
                                    slot.idle_since = None;
                                    return Ok(PortForwardLease {
                                        et_net_id: profile.id.clone(),
                                        local_addr: local_bind,
                                        remote_et_ip: et_ip.to_string(),
                                        remote_port,
                                        was_warm: slot.instance.peer_ready(),
                                    });
                                }
                            }
                        }
                    }
                }
                // Fall back to restarting when TOML changed or hot forward update is unavailable.
                slot.instance.stop();
                slots.remove(&profile.id);
            }
        }

        let local_port = allocate_ephemeral_udp_port()?;
        let sanitized = sanitize_easytier_toml(profile, et_ip, remote_port, local_port)?;
        let local_bind = sanitized
            .local_bind
            .ok_or_else(|| anyhow!("missing localhost bind in sanitized EasyTier config"))?;
        let instance = self.backend.start(&sanitized)?;
        let mut forwards = HashMap::new();
        forwards.insert(key, local_bind);

        let mut slots = self.slots.lock().unwrap();
        slots.insert(
            profile.id.clone(),
            ManagedSlot {
                instance,
                raw_toml: profile.raw_toml.clone(),
                active_sessions: 1,
                manual_warm: preserve_manual_warm,
                idle_since: None,
                forwards,
            },
        );
        Ok(PortForwardLease {
            et_net_id: profile.id.clone(),
            local_addr: local_bind,
            remote_et_ip: et_ip.to_string(),
            remote_port,
            was_warm: false,
        })
    }

    /// Stop and evict one profile's instance (e.g. after editing or deleting its TOML).
    pub fn stop_profile(&self, et_net_id: &str) {
        let mut slots = self.slots.lock().unwrap();
        if let Some(slot) = slots.remove(et_net_id) {
            slot.instance.stop();
        }
    }

    /// The mobile launchers stop drawing when idle. One timer wakes at the next
    /// expiry or when a release or keepalive change moves it.
    pub fn release_session(&self, et_net_id: &str) {
        if !self.release_session_at(et_net_id, Instant::now()) {
            return;
        }
        let timer = self.expiry.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel(1);
            let slots = self.slots.clone();
            let keepalive = self.keepalive.clone();
            std::thread::spawn(move || {
                while rx.recv().is_ok() {
                    while let (_, Some(delay)) = Self::expire(&slots, &keepalive, Instant::now()) {
                        if rx.recv_timeout(delay) == Err(mpsc::RecvTimeoutError::Disconnected) {
                            return;
                        }
                    }
                }
            });
            tx
        });
        // A queued wake already covers every slot.
        let _ = timer.try_send(());
    }

    fn release_session_at(&self, et_net_id: &str, now: Instant) -> bool {
        let mut slots = self.slots.lock().unwrap();
        let Some(slot) = slots.get_mut(et_net_id) else {
            return false;
        };
        if slot.active_sessions == 0 {
            return false;
        }
        slot.active_sessions -= 1;
        if slot.active_sessions == 0 && !slot.manual_warm {
            slot.idle_since = Some(now);
            return true;
        }
        false
    }

    pub fn reap_expired(&self) -> usize {
        self.reap_expired_at(Instant::now())
    }

    fn reap_expired_at(&self, now: Instant) -> usize {
        Self::expire(&self.slots, &self.keepalive, now).0
    }

    /// Recheck ownership under the slot lock. A reconnect can claim an idle
    /// network while the timer sleeps.
    fn expire(
        slots: &Mutex<HashMap<String, ManagedSlot>>,
        keepalive: &Mutex<Duration>,
        now: Instant,
    ) -> (usize, Option<Duration>) {
        let keepalive = *keepalive.lock().unwrap();
        let mut slots = slots.lock().unwrap();
        let before = slots.len();
        let mut next: Option<Duration> = None;
        slots.retain(|id, slot| {
            let Some(since) = slot.idle_since else {
                return true;
            };
            if slot.active_sessions != 0 || slot.manual_warm {
                return true;
            }
            let remaining = keepalive.saturating_sub(now.saturating_duration_since(since));
            if remaining.is_zero() {
                slot.instance.stop();
                tracing::info!(et_net_id = %id, "easytier warm keepalive expired");
                return false;
            }
            next = Some(next.map_or(remaining, |delay| delay.min(remaining)));
            true
        });
        (before - slots.len(), next)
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
        allow_hot_update: bool,
        hot_updates: Arc<AtomicUsize>,
    }

    impl RunningInstance for MockInstance {
        fn stop(&self) {
            self.stopped.store(true, Ordering::SeqCst);
        }

        fn update_udp_forwards(&self, _forwards: &[(SocketAddr, SocketAddr)]) -> Result<()> {
            if self.allow_hot_update {
                self.hot_updates.fetch_add(1, Ordering::SeqCst);
                Ok(())
            } else {
                Err(anyhow!("unsupported"))
            }
        }
    }

    struct MockBackend {
        starts: AtomicUsize,
        hot_updates: Arc<AtomicUsize>,
        allow_hot_update: bool,
        last_toml: Mutex<String>,
        stopped_flags: Mutex<Vec<Arc<AtomicBool>>>,
    }

    impl MockBackend {
        fn new() -> Self {
            Self {
                starts: AtomicUsize::new(0),
                hot_updates: Arc::new(AtomicUsize::new(0)),
                allow_hot_update: false,
                last_toml: Mutex::new(String::new()),
                stopped_flags: Mutex::new(Vec::new()),
            }
        }

        fn with_hot_update() -> Self {
            Self {
                allow_hot_update: true,
                ..Self::new()
            }
        }
    }

    impl EasyTierBackend for MockBackend {
        fn start(&self, config: &SanitizedEasyTierConfig) -> Result<Box<dyn RunningInstance>> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            *self.last_toml.lock().unwrap() = config.sanitized_toml.clone();
            let stopped = Arc::new(AtomicBool::new(false));
            self.stopped_flags.lock().unwrap().push(stopped.clone());
            Ok(Box::new(MockInstance {
                stopped,
                allow_hot_update: self.allow_hot_update,
                hot_updates: self.hot_updates.clone(),
            }))
        }
    }

    #[test]
    fn sanitizer_forces_no_tun_preserves_virtual_ip_strips_invalid_flags_and_injects_udp_forward() {
        let profile = EasyTierNetworkProfile {
            id: "et-office".into(),
            name: "OfficeMesh".into(),
            raw_toml: r#"
ipv4 = "10.126.126.5"
dhcp = false
rpc_portal = "127.0.0.1:15888"
listeners = ["udp://0.0.0.0:11010", "wg://0.0.0.0:11011"]

[network_identity]
network_name = "office-mesh"
network_secret = "top-secret"

[[peer]]
uri = "tcp://relay.example.com:11010"

[flags]
no_tun = false
disable_rpc_portal = true
enable_kcp_proxy = true
"#
            .into(),
        };

        let out = sanitize_easytier_toml(&profile, "10.126.126.2", 9777, 41234).unwrap();
        assert_eq!(out.extracted_virtual_ip.as_deref(), Some("10.126.126.5"));
        let parsed: toml::Table = toml::from_str(&out.sanitized_toml).unwrap();
        assert_eq!(parsed["ipv4"].as_str(), Some("10.126.126.5"));
        assert_eq!(parsed["dhcp"].as_bool(), Some(false));
        assert!(!parsed.contains_key("rpc_portal"));
        assert_eq!(parsed["flags"]["no_tun"].as_bool(), Some(true));
        assert_eq!(parsed["flags"]["use_smoltcp"].as_bool(), Some(true));
        assert_eq!(parsed["flags"]["accept_dns"].as_bool(), Some(false));
        assert_eq!(parsed["flags"]["disable_upnp"].as_bool(), Some(true));
        assert!(!parsed["flags"]
            .as_table()
            .unwrap()
            .contains_key("disable_rpc_portal"));
        assert_eq!(parsed["flags"]["enable_kcp_proxy"].as_bool(), Some(true));
        let listeners = parsed["listeners"].as_array().unwrap();
        assert_eq!(listeners.len(), 1);
        assert_eq!(listeners[0].as_str(), Some("udp://0.0.0.0:11010"));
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
    fn sanitizer_enables_dhcp_when_no_virtual_ip_specified() {
        let profile = EasyTierNetworkProfile {
            id: "et-minimal".into(),
            name: "Minimal".into(),
            raw_toml: r#"
[network_identity]
network_name = "my-mesh"
network_secret = "secret"
"#
            .into(),
        };
        let out = sanitize_easytier_toml(&profile, "10.126.126.123", 9777, 41235).unwrap();
        let parsed: toml::Table = toml::from_str(&out.sanitized_toml).unwrap();
        assert!(!parsed.contains_key("ipv4"));
        assert_eq!(parsed["dhcp"].as_bool(), Some(true));
        assert_eq!(parsed["flags"]["no_tun"].as_bool(), Some(true));
    }

    #[test]
    fn warmup_sanitizer_omits_port_forwards() {
        let profile = EasyTierNetworkProfile {
            id: "et-warm".into(),
            name: "Warm".into(),
            raw_toml: "[network_identity]\nnetwork_name = \"warm-mesh\"\n".into(),
        };
        let out = sanitize_easytier_toml_for_warmup(&profile).unwrap();
        assert!(out.local_bind.is_none());
        assert!(out.remote_target.is_none());
        let parsed: toml::Table = toml::from_str(&out.sanitized_toml).unwrap();
        assert!(!parsed.contains_key("port_forward"));
        assert_eq!(parsed["flags"]["no_tun"].as_bool(), Some(true));
    }

    #[test]
    fn concise_error_deduplicates_nested_messages_and_strips_expected_list() {
        let inner = anyhow!(
            "TOML parse error at line 12: unknown field `foo`, expected one of `a`, `b`, `c`"
        );
        let outer = inner.context(
            "parse config TOML: TOML parse error at line 12: unknown field `foo`, expected one of `a`, `b`, `c`",
        );
        let summary = format_concise_error(&outer);
        assert!(!summary.contains("expected one of"));
        assert_eq!(
            summary.matches("unknown field `foo`").count(),
            1,
            "duplicate cause should be collapsed: {summary}"
        );
    }

    #[cfg(feature = "easytier-embed")]
    #[test]
    fn embedded_easytier_warmup_telemetry_and_hot_forward_work() {
        let profile = EasyTierNetworkProfile {
            id: "et-real".into(),
            name: "RealTest".into(),
            raw_toml: r#"
ipv4 = "10.126.126.9"
listeners = []
rpc_portal = "127.0.0.1:15888"

[network_identity]
network_name = "ptfenhanced-test"
network_secret = "secret123"

[flags]
no_tun = false
disable_rpc_portal = true
"#
            .into(),
        };
        let cfg = sanitize_easytier_toml_for_warmup(&profile).unwrap();
        let inst = EmbeddedEasyTierBackend.start(&cfg).unwrap();
        assert!(inst.peer_ready());
        let tel = inst.telemetry().expect("telemetry snapshot present");
        assert_eq!(tel.local_ipv4.as_deref(), Some("10.126.126.9"));
        let port = allocate_ephemeral_udp_port().unwrap();
        let bind: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        let dst: SocketAddr = "10.126.126.123:9777".parse().unwrap();
        inst.update_udp_forwards(&[(bind, dst)]).unwrap();
        inst.stop();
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

        let lease2 = mgr.acquire_forward(&profile, "10.126.126.2", 9777).unwrap();
        assert!(lease2.was_warm);
        assert_eq!(lease2.local_addr, lease1.local_addr);
        assert_eq!(backend.starts.load(Ordering::SeqCst), 1);

        mgr.release_session_at("et-1", t0);
        let updated = EasyTierNetworkProfile {
            raw_toml: "[network_identity]\nnetwork_name = \"office-v2\"\n".into(),
            ..profile
        };
        let lease3 = mgr.acquire_forward(&updated, "10.126.126.2", 9777).unwrap();
        assert!(!lease3.was_warm);
        assert_eq!(backend.starts.load(Ordering::SeqCst), 2);

        mgr.release_session_at("et-1", t0);
        assert_eq!(mgr.reap_expired_at(t0 + Duration::from_secs(60)), 0);
        assert_eq!(mgr.reap_expired_at(t0 + Duration::from_secs(181)), 1);
        assert_eq!(mgr.status("et-1"), EasyTierStatus::Idle);
        assert!(backend.stopped_flags.lock().unwrap()[1].load(Ordering::SeqCst));
    }

    #[test]
    fn idle_networks_expire_without_polling_the_launcher() {
        let backend = Arc::new(MockBackend::new());
        let mgr = EasyTierManager::new(backend.clone(), Duration::from_secs(240));
        let profile = |id: &str| EasyTierNetworkProfile {
            id: id.into(),
            name: id.into(),
            raw_toml: "[network_identity]\nnetwork_name = \"office\"\n".into(),
        };
        for id in ["reused", "idle"] {
            mgr.acquire_forward(&profile(id), "10.126.126.2", 9777)
                .unwrap();
            mgr.release_session(id);
        }
        mgr.acquire_forward(&profile("reused"), "10.126.126.2", 9777)
            .unwrap();
        mgr.warmup(&profile("manual")).unwrap();
        let stopped = backend.stopped_flags.lock().unwrap().clone();
        mgr.set_keepalive(Duration::from_millis(25));
        let deadline = Instant::now() + Duration::from_secs(3);
        while !stopped[1].load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(stopped[1].load(Ordering::SeqCst));
        assert!(!stopped[0].load(Ordering::SeqCst));
        assert!(!stopped[2].load(Ordering::SeqCst));
        assert_eq!(mgr.status("reused"), EasyTierStatus::Active);
        assert_eq!(mgr.status("manual"), EasyTierStatus::ManualWarm);
    }

    #[test]
    fn manual_warmup_survives_reap_and_hot_adds_forward_without_restart() {
        let backend = Arc::new(MockBackend::with_hot_update());
        let mgr = EasyTierManager::new(backend.clone(), Duration::from_secs(60));
        let profile = EasyTierNetworkProfile {
            id: "et-1".into(),
            name: "OfficeMesh".into(),
            raw_toml: "[network_identity]\nnetwork_name = \"office\"\n".into(),
        };

        mgr.warmup(&profile).unwrap();
        assert_eq!(mgr.status("et-1"), EasyTierStatus::ManualWarm);
        assert_eq!(backend.starts.load(Ordering::SeqCst), 1);

        // Acquiring a stream forward hot-updates the warmed instance without restarting it.
        let lease = mgr.acquire_forward(&profile, "10.126.126.2", 9777).unwrap();
        assert!(lease.was_warm);
        assert_eq!(backend.starts.load(Ordering::SeqCst), 1);
        assert_eq!(backend.hot_updates.load(Ordering::SeqCst), 1);
        assert_eq!(mgr.status("et-1"), EasyTierStatus::Active);

        // Releasing the stream returns to ManualWarm and does not auto-reap.
        let t0 = Instant::now();
        mgr.release_session_at("et-1", t0);
        assert_eq!(mgr.status("et-1"), EasyTierStatus::ManualWarm);
        assert_eq!(mgr.reap_expired_at(t0 + Duration::from_secs(3600)), 0);
        assert_eq!(mgr.status("et-1"), EasyTierStatus::ManualWarm);

        // Explicit teardown stops the instance immediately.
        mgr.teardown("et-1");
        assert_eq!(mgr.status("et-1"), EasyTierStatus::Idle);
        assert!(backend.stopped_flags.lock().unwrap()[0].load(Ordering::SeqCst));
    }

    #[test]
    fn sanitizer_sets_need_p2p_by_default_and_respects_explicit_overrides() {
        let base = EasyTierNetworkProfile {
            id: "et-p2p".into(),
            name: "Mesh".into(),
            raw_toml: "[network_identity]\nnetwork_name = \"m\"\n[flags]\nlazy_p2p = true\n"
                .into(),
        };
        let out = sanitize_easytier_toml_for_warmup(&base).unwrap();
        let parsed: toml::Table = toml::from_str(&out.sanitized_toml).unwrap();
        assert_eq!(parsed["flags"]["need_p2p"].as_bool(), Some(true));
        assert_eq!(parsed["flags"]["lazy_p2p"].as_bool(), Some(true));

        let disabled = EasyTierNetworkProfile {
            raw_toml: "[network_identity]\nnetwork_name = \"m\"\n[flags]\ndisable_p2p = true\n"
                .into(),
            ..base.clone()
        };
        let out_dis = sanitize_easytier_toml_for_warmup(&disabled).unwrap();
        let parsed_dis: toml::Table = toml::from_str(&out_dis.sanitized_toml).unwrap();
        assert!(!parsed_dis["flags"]
            .as_table()
            .unwrap()
            .contains_key("need_p2p"));

        let explicit_false = EasyTierNetworkProfile {
            raw_toml: "[network_identity]\nnetwork_name = \"m\"\n[flags]\nneed_p2p = false\n"
                .into(),
            ..base
        };
        let out_false = sanitize_easytier_toml_for_warmup(&explicit_false).unwrap();
        let parsed_false: toml::Table = toml::from_str(&out_false.sanitized_toml).unwrap();
        assert_eq!(parsed_false["flags"]["need_p2p"].as_bool(), Some(false));
    }

    #[test]
    fn stability_tracker_fast_paths_warm_p2p_and_gates_relay_to_p2p_spike() {
        let cfg = P2pStabilizeConfig::default();
        let t0 = Instant::now();

        // Already-warm stable P2P exits immediately on first observation.
        let mut warm = LinkStabilityTracker::default();
        let warm_peer = EasyTierPeerInfo {
            mesh_ipv4: Some("10.126.126.2".into()),
            is_p2p: true,
            cost: 1,
            tunnel_proto: "UDP".into(),
            latency_ms: Some(18.0),
            loss_rate: Some(0.0),
            nat_type: "FullCone".into(),
            ..Default::default()
        };
        assert_eq!(
            warm.observe(t0, t0, "FullCone", Some(&warm_peer), &cfg),
            StabilityDecision::AlreadyStableP2p {
                proto: "UDP".into(),
                rtt_ms: 18.0
            }
        );

        // Symmetric + Symmetric NAT skips P2P wait immediately.
        let mut sym = LinkStabilityTracker::default();
        let sym_peer = EasyTierPeerInfo {
            mesh_ipv4: Some("10.126.126.2".into()),
            is_p2p: false,
            cost: 2,
            tunnel_proto: "RELAY".into(),
            latency_ms: Some(55.0),
            nat_type: "Symmetric".into(),
            ..Default::default()
        };
        assert_eq!(
            sym.observe(t0, t0, "Symmetric", Some(&sym_peer), &cfg),
            StabilityDecision::ProceedRelayUnlikely
        );

        // Relay → fresh P2P (no RTT yet) → RTT spike (220ms) → loss spike (15%) → 2 stable samples.
        let mut tr = LinkStabilityTracker::default();
        let relay = EasyTierPeerInfo {
            mesh_ipv4: Some("10.126.126.2".into()),
            is_p2p: false,
            cost: 2,
            tunnel_proto: "RELAY".into(),
            latency_ms: Some(60.0),
            nat_type: "PortRestricted".into(),
            ..Default::default()
        };
        assert!(matches!(
            tr.observe(t0, t0, "FullCone", Some(&relay), &cfg),
            StabilityDecision::WaitP2p { .. }
        ));

        let fresh_p2p = EasyTierPeerInfo {
            is_p2p: true,
            cost: 1,
            tunnel_proto: "UDP".into(),
            latency_ms: None,
            loss_rate: Some(0.0),
            ..relay.clone()
        };
        assert!(matches!(
            tr.observe(
                t0 + Duration::from_millis(500),
                t0,
                "FullCone",
                Some(&fresh_p2p),
                &cfg
            ),
            StabilityDecision::StabilizingP2p {
                stable_streak: 0,
                ..
            }
        ));

        let spike_p2p = EasyTierPeerInfo {
            latency_ms: Some(220.0),
            loss_rate: Some(0.0),
            ..fresh_p2p.clone()
        };
        assert!(matches!(
            tr.observe(
                t0 + Duration::from_millis(900),
                t0,
                "FullCone",
                Some(&spike_p2p),
                &cfg
            ),
            StabilityDecision::StabilizingP2p {
                stable_streak: 1,
                ..
            }
        ));

        // High loss resets streak.
        let lossy_p2p = EasyTierPeerInfo {
            latency_ms: Some(22.0),
            loss_rate: Some(0.15),
            ..fresh_p2p.clone()
        };
        assert!(matches!(
            tr.observe(
                t0 + Duration::from_millis(1_300),
                t0,
                "FullCone",
                Some(&lossy_p2p),
                &cfg
            ),
            StabilityDecision::StabilizingP2p {
                stable_streak: 0,
                ..
            }
        ));

        // First healthy settled sample.
        let good1 = EasyTierPeerInfo {
            latency_ms: Some(22.0),
            loss_rate: Some(0.0),
            ..fresh_p2p.clone()
        };
        assert!(matches!(
            tr.observe(
                t0 + Duration::from_millis(1_700),
                t0,
                "FullCone",
                Some(&good1),
                &cfg
            ),
            StabilityDecision::StabilizingP2p {
                stable_streak: 1,
                ..
            }
        ));

        // Second healthy settled sample (>=350ms later, bounded delta) completes stabilization.
        let good2 = EasyTierPeerInfo {
            latency_ms: Some(24.0),
            loss_rate: Some(0.01),
            ..fresh_p2p
        };
        assert_eq!(
            tr.observe(
                t0 + Duration::from_millis(2_100),
                t0,
                "FullCone",
                Some(&good2),
                &cfg
            ),
            StabilityDecision::StableP2p {
                proto: "UDP".into(),
                rtt_ms: 24.0
            }
        );
    }

    #[test]
    fn stabilize_target_peer_triggers_p2p_and_waits_for_settled_direct_link() {
        struct ScriptedInstance {
            triggers: Arc<AtomicUsize>,
            polls: AtomicUsize,
        }
        impl RunningInstance for ScriptedInstance {
            fn stop(&self) {}
            fn trigger_p2p(&self, target_ip: Option<Ipv4Addr>) -> Result<usize> {
                if target_ip == Some(Ipv4Addr::new(10, 126, 126, 2)) {
                    self.triggers.fetch_add(1, Ordering::SeqCst);
                }
                Ok(1)
            }
            fn telemetry(&self) -> Option<EasyTierNetworkTelemetry> {
                let n = self.polls.fetch_add(1, Ordering::SeqCst);
                let peer = match n {
                    0 => EasyTierPeerInfo {
                        mesh_ipv4: Some("10.126.126.2".into()),
                        is_p2p: false,
                        cost: 2,
                        tunnel_proto: "RELAY".into(),
                        latency_ms: Some(50.0),
                        nat_type: "FullCone".into(),
                        ..Default::default()
                    },
                    1 => EasyTierPeerInfo {
                        mesh_ipv4: Some("10.126.126.2".into()),
                        is_p2p: true,
                        cost: 1,
                        tunnel_proto: "UDP".into(),
                        latency_ms: Some(19.0),
                        loss_rate: Some(0.0),
                        nat_type: "FullCone".into(),
                        ..Default::default()
                    },
                    _ => EasyTierPeerInfo {
                        mesh_ipv4: Some("10.126.126.2".into()),
                        is_p2p: true,
                        cost: 1,
                        tunnel_proto: "UDP".into(),
                        latency_ms: Some(20.0),
                        loss_rate: Some(0.0),
                        nat_type: "FullCone".into(),
                        ..Default::default()
                    },
                };
                Some(EasyTierNetworkTelemetry {
                    local_nat_type: "FullCone".into(),
                    peers: vec![peer],
                    ..Default::default()
                })
            }
        }

        struct ScriptedBackend {
            triggers: Arc<AtomicUsize>,
        }
        impl EasyTierBackend for ScriptedBackend {
            fn start(&self, _cfg: &SanitizedEasyTierConfig) -> Result<Box<dyn RunningInstance>> {
                Ok(Box::new(ScriptedInstance {
                    triggers: self.triggers.clone(),
                    polls: AtomicUsize::new(0),
                }))
            }
        }

        let triggers = Arc::new(AtomicUsize::new(0));
        let mgr = EasyTierManager::new(
            Arc::new(ScriptedBackend {
                triggers: triggers.clone(),
            }),
            Duration::from_secs(60),
        );
        let profile = EasyTierNetworkProfile {
            id: "et-s".into(),
            name: "Scripted".into(),
            raw_toml: "[network_identity]\nnetwork_name = \"s\"\n".into(),
        };
        let _lease = mgr.acquire_forward(&profile, "10.126.126.2", 9777).unwrap();
        let cfg = P2pStabilizeConfig {
            poll_interval: Duration::from_millis(15),
            min_sample_gap: Duration::from_millis(10),
            trigger_interval: Duration::from_millis(50),
            ..P2pStabilizeConfig::default()
        };
        let cancel = AtomicBool::new(false);
        let mut statuses = Vec::new();
        let outcome = mgr.stabilize_target_peer("et-s", "10.126.126.2", &cfg, &cancel, |s| {
            statuses.push(s);
        });
        assert!(triggers.load(Ordering::SeqCst) >= 1);
        assert_eq!(
            outcome,
            P2pStabilizeOutcome::StabilizedP2p {
                proto: "UDP".into(),
                rtt_ms: 20.0
            }
        );
        assert!(!statuses.is_empty());
    }
}
