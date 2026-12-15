//! Direct-LAN classification for the selected probe route.
//!
//! PyroWave's automatic 4:4:4 route is only safe on a direct wired LAN path; EasyTier, WAN,
//! CGNAT, Wi-Fi, Fast Ethernet and tunnel/VPN interfaces fail closed.

use crate::model::HostAddress;
use punktfunk_core::provenance::{classify_with, KnockSource};
use punktfunk_core::transport::LinkFacts;
use std::net::IpAddr;

/// Whether an already-resolved route is a direct wired LAN path.
///
/// `peer` is the authenticated access probe's remote IP; `local` is the OS route egress
/// address toward it; `iface` is the interface holding `local`. Both ends must be LAN
/// addresses, the interface must not be a tunnel or Wi-Fi name, and the link must carry at
/// least 1 Gbps. Windows and non-Android Linux trust only an Ethernet `LinkFacts`.
fn is_direct_lan_with_facts(
    address: &HostAddress,
    peer: IpAddr,
    local: Option<IpAddr>,
    iface: Option<&str>,
    facts: LinkFacts,
) -> bool {
    if !matches!(address, HostAddress::Direct { .. }) {
        return false;
    }
    let Some(local) = local else {
        return false;
    };
    let peer = peer.to_canonical();
    let local = local.to_canonical();
    if peer.is_loopback() || local.is_loopback() || peer.is_unspecified() || local.is_unspecified()
    {
        return false;
    }
    let lan = |ip: IpAddr| classify_with(Some(ip), |_| false) == KnockSource::Lan;
    if !lan(peer) || !lan(local) {
        return false;
    }
    let Some(iface) = iface.map(str::trim).filter(|name| !name.is_empty()) else {
        return false;
    };
    if is_tunnel_iface(iface) || is_wifi_iface(iface) {
        return false;
    }
    if facts.mbps > 0 && facts.mbps < 1_000 {
        return false;
    }
    #[cfg(any(
        target_os = "windows",
        all(target_os = "linux", not(target_os = "android"))
    ))]
    {
        facts.kind == punktfunk_core::transport::IFACE_KIND_ETHERNET
    }
    #[cfg(not(any(
        target_os = "windows",
        all(target_os = "linux", not(target_os = "android"))
    )))]
    {
        facts.kind != punktfunk_core::transport::IFACE_KIND_WIFI
    }
}

/// Classify a probed route, looking up the local egress address, interface and link facts
/// only for a Direct address. EasyTier and other non-Direct routes fail closed.
pub(crate) fn classify_route(address: &HostAddress, peer: IpAddr) -> bool {
    if !matches!(address, HostAddress::Direct { .. }) {
        return false;
    }
    #[cfg(not(target_family = "wasm"))]
    let (local, iface, facts) = {
        let local = punktfunk_core::transport::ifinfo::local_ip_toward(peer);
        let iface = local.and_then(punktfunk_core::transport::ifinfo::iface_for);
        let facts =
            local.map_or_else(LinkFacts::default, punktfunk_core::transport::ifinfo::link_facts);
        (local, iface, facts)
    };
    #[cfg(target_family = "wasm")]
    let (local, iface, facts): (Option<IpAddr>, Option<String>, LinkFacts) =
        (None, None, LinkFacts::default());
    is_direct_lan_with_facts(address, peer, local, iface.as_deref(), facts)
}

/// Wi-Fi interface names, rejected when the OS link facts are unavailable or report `other`.
fn is_wifi_iface(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    const PREFIXES: &[&str] = &["wlan", "wlp", "wlx", "wifi", "ap", "p2p"];
    PREFIXES.iter().any(|p| name.starts_with(p))
}

/// Interface names that carry TUN/TAP, VPN, mesh, bridge or cellular routes rather than a
/// direct LAN. Matched case-insensitively; short names are prefix matches so `wg0` and `zt0`
/// are caught without rejecting names that merely contain those letters.
fn is_tunnel_iface(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    if name == "lo" || name.starts_with("lo:") {
        return true;
    }
    const CONTAINS: &[&str] = &[
        "tailscale",
        "easytier",
        "wireguard",
        "wintun",
        "openvpn",
        "zerotier",
        "netbird",
        "nebula",
        "hamachi",
        "tunnel",
        "vpn",
        "bridge",
        "hyper-v",
        "docker",
        "veth",
        "virbr",
        "vmnet",
        "vboxnet",
    ];
    const PREFIXES: &[&str] = &[
        "utun", "tun", "tap", "wg", "zt", "wt0", "ppp", "ipsec", "vti", "gre", "sit", "ip6tnl",
        "erspan", "rmnet", "ccmni", "pdp", "wwan", "clat", "dummy", "br-",
    ];
    CONTAINS.iter().any(|p| name.contains(p)) || PREFIXES.iter().any(|p| name.starts_with(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use punktfunk_core::transport::{IFACE_KIND_ETHERNET, IFACE_KIND_WIFI};

    fn direct() -> HostAddress {
        HostAddress::Direct {
            id: "direct".into(),
            label: None,
            host: "192.168.1.10".into(),
            port: 9777,
        }
    }

    fn easytier() -> HostAddress {
        HostAddress::EasyTier {
            id: "et".into(),
            label: None,
            et_net_id: "mesh".into(),
            et_ip: "10.1.0.2".into(),
            port: 9777,
        }
    }

    fn ip(value: &str) -> IpAddr {
        value.parse().unwrap()
    }

    fn facts(kind: u8, mbps: u32) -> LinkFacts {
        LinkFacts { kind, mbps }
    }

    fn ethernet(mbps: u32) -> LinkFacts {
        facts(IFACE_KIND_ETHERNET, mbps)
    }

    fn wifi() -> LinkFacts {
        facts(IFACE_KIND_WIFI, 0)
    }

    fn other() -> LinkFacts {
        facts(punktfunk_core::transport::IFACE_KIND_OTHER, 0)
    }

    #[test]
    fn direct_private_lan_on_gigabit_ethernet_is_eligible() {
        for (peer, local, iface, facts) in [
            ("192.168.1.50", "192.168.1.10", "Ethernet", ethernet(1_000)),
            ("10.0.0.5", "10.0.0.10", "eth0", ethernet(2_500)),
            ("172.16.4.5", "172.16.4.10", "en0", ethernet(0)),
            ("fd00::5", "fd00::10", "eth0", ethernet(1_000)),
        ] {
            assert!(
                is_direct_lan_with_facts(&direct(), ip(peer), Some(ip(local)), Some(iface), facts),
                "{peer} via {local} on {iface} at {} Mbps",
                facts.mbps
            );
        }
    }

    #[test]
    fn wifi_and_fast_ethernet_are_rejected() {
        let cases: &[(&str, Option<&str>, LinkFacts)] = &[
            ("192.168.1.50", Some("en0"), wifi()),
            ("192.168.1.50", Some("wlan0"), wifi()),
            ("192.168.1.50", Some("wlan0"), other()),
            ("192.168.1.50", Some("wlp2s0"), other()),
            ("192.168.1.50", Some("wlx001122"), other()),
            ("192.168.1.50", Some("wifi0"), other()),
            ("192.168.1.50", Some("ap0"), other()),
            ("192.168.1.50", Some("p2p-wlan0-0"), other()),
            ("192.168.1.50", Some("eth0"), ethernet(100)),
            ("192.168.1.50", Some("eth0"), ethernet(10)),
        ];
        for &(peer, iface, facts) in cases {
            assert!(
                !is_direct_lan_with_facts(
                    &direct(),
                    ip(peer),
                    Some(ip("192.168.1.10")),
                    iface,
                    facts
                ),
                "{peer} on {iface:?} {facts:?}"
            );
        }
        assert!(!is_direct_lan_with_facts(
            &direct(),
            ip("192.168.1.50"),
            Some(ip("192.168.1.10")),
            Some("eth0"),
            facts(punktfunk_core::transport::IFACE_KIND_UNKNOWN, 0)
        ));
    }

    #[test]
    fn easytier_p2p_wan_cgnat_loopback_and_tunnels_are_rejected() {
        let lan = direct();
        let mesh = easytier();
        let net = ethernet(1_000);
        let cases: &[(&HostAddress, &str, Option<&str>, Option<&str>)] = &[
            (&mesh, "10.1.0.2", Some("10.0.0.10"), Some("eth0")),
            (&mesh, "127.0.0.1", Some("127.0.0.1"), Some("lo")),
            (&lan, "203.0.113.5", Some("10.0.0.10"), Some("eth0")),
            (&lan, "100.64.0.5", Some("100.64.0.10"), Some("eth0")),
            (&lan, "127.0.0.1", Some("127.0.0.1"), Some("lo")),
            (&lan, "192.168.1.50", None, Some("eth0")),
            (&lan, "192.168.1.50", Some("192.168.1.10"), None),
            (&lan, "192.168.1.50", Some("192.168.1.10"), Some(" ")),
            (&lan, "192.168.1.50", Some("203.0.113.10"), Some("eth0")),
            (
                &lan,
                "::ffff:127.0.0.1",
                Some("::ffff:192.168.1.10"),
                Some("eth0"),
            ),
            (&lan, "192.168.1.50", Some("::ffff:127.0.0.1"), Some("eth0")),
            (&lan, "0.0.0.0", Some("192.168.1.10"), Some("eth0")),
            (&lan, "192.168.1.50", Some("10.0.0.10"), Some("EasyTier")),
            (&lan, "10.0.0.5", Some("10.0.0.10"), Some("tailscale0")),
            (&lan, "10.0.0.5", Some("10.0.0.10"), Some("wg0")),
            (&lan, "10.0.0.5", Some("10.0.0.10"), Some("utun3")),
            (
                &lan,
                "10.0.0.5",
                Some("10.0.0.10"),
                Some("WireGuard Tunnel"),
            ),
            (&lan, "10.0.0.5", Some("10.0.0.10"), Some("tap0")),
            (&lan, "10.0.0.5", Some("10.0.0.10"), Some("rmnet_data0")),
            (&lan, "10.0.0.5", Some("10.0.0.10"), Some("pdp_ip0")),
            (&lan, "10.0.0.5", Some("10.0.0.10"), Some("br-1234")),
        ];
        for &(address, peer, local, iface) in cases {
            assert!(
                !is_direct_lan_with_facts(address, ip(peer), local.map(ip), iface, net),
                "{address:?} {peer} {local:?} {iface:?}"
            );
        }
        assert!(!classify_route(&mesh, ip("10.1.0.2")));
    }

    #[test]
    fn non_ethernet_facts_reject_named_tunnels_and_vpns() {
        for iface in ["office", "Mihomo", "et0", "mesh0"] {
            assert!(
                !is_direct_lan_with_facts(
                    &direct(),
                    ip("192.168.1.50"),
                    Some(ip("192.168.1.10")),
                    Some(iface),
                    other()
                ),
                "{iface}"
            );
        }
    }
}
