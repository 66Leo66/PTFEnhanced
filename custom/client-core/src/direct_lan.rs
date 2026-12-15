//! Direct-LAN classification for the selected probe route.
//!
//! PyroWave's automatic 4:4:4 route is only safe on a direct private/LAN path; EasyTier,
//! WAN, CGNAT and tunnel/VPN interfaces fail closed.

use crate::model::HostAddress;
use punktfunk_core::provenance::{classify_with, KnockSource};
use std::net::IpAddr;

/// Whether an already-resolved route is a direct LAN path.
///
/// `peer` is the authenticated access probe's remote IP; `local` is the OS route egress
/// address toward it; `iface` is the interface holding `local`. Both ends must be LAN
/// addresses and the egress interface must exist and not be a tunnel, VPN, mesh or cellular
/// link.
pub(crate) fn is_direct_lan(
    address: &HostAddress,
    peer: IpAddr,
    local: Option<IpAddr>,
    iface: Option<&str>,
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
    !is_tunnel_iface(iface)
}

/// Classify a probed route, looking up the local egress address and interface only for a
/// Direct address. EasyTier and other non-Direct routes fail closed before any lookup.
pub(crate) fn classify_route(address: &HostAddress, peer: IpAddr) -> bool {
    if !matches!(address, HostAddress::Direct { .. }) {
        return false;
    }
    #[cfg(not(target_family = "wasm"))]
    let (local, iface) = {
        let local = punktfunk_core::transport::ifinfo::local_ip_toward(peer);
        let iface = local.and_then(punktfunk_core::transport::ifinfo::iface_for);
        (local, iface)
    };
    #[cfg(target_family = "wasm")]
    let (local, iface): (Option<IpAddr>, Option<String>) = (None, None);
    is_direct_lan(address, peer, local, iface.as_deref())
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

    #[test]
    fn direct_private_lan_on_wifi_or_ethernet_is_eligible() {
        for (peer, local, iface) in [
            ("192.168.1.50", "192.168.1.10", "en0"),
            ("10.0.0.5", "10.0.0.10", "wlan0"),
            ("172.16.4.5", "172.16.4.10", "Ethernet"),
            ("fd00::5", "fd00::10", "eth0"),
        ] {
            assert!(
                is_direct_lan(&direct(), ip(peer), Some(ip(local)), Some(iface)),
                "{peer} via {local} on {iface}"
            );
        }
    }

    #[test]
    fn easytier_p2p_wan_cgnat_loopback_and_tunnels_are_rejected() {
        let lan = direct();
        let mesh = easytier();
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
                !is_direct_lan(address, ip(peer), local.map(ip), iface),
                "{address:?} {peer} {local:?} {iface:?}"
            );
        }
        assert!(!classify_route(&mesh, ip("10.1.0.2")));
    }
}
