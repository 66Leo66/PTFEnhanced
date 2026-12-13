//! Local EasyTier data path. No TUN, discovery servers or external peers.
#![cfg(feature = "easytier-embed")]

#[path = "mesh/synthetic.rs"]
mod synthetic;

use easytier::common::config::TomlConfig;
use easytier::instance::factory::create_native_instance;
use pf_custom_client_core::{EasyTierManager, EasyTierNetworkProfile};
use std::time::Duration;

fn config(network: &str, node: usize, port: u16, neighbor: Option<u16>) -> String {
    let peer = neighbor.map_or_else(String::new, |p| {
        format!("[[peer]]\nuri = 'udp://127.0.0.1:{p}'")
    });
    format!(
        r#"
instance_name = 'mesh-{node}'
ipv4 = '10.66.4.{node}/24'
dhcp = false
listeners = ['udp://127.0.0.1:{port}']
stun_servers = []
stun_servers_v6 = []
tcp_stun_servers = []
[network_identity]
network_name = '{network}'
network_secret = '{network}'
{peer}
[flags]
# The manual loopback connector has no physical interface.
bind_device = false
no_tun = true
use_smoltcp = true
enable_ipv6 = false
disable_upnp = true
disable_p2p = true
disable_tcp_hole_punching = true
disable_udp_hole_punching = true
"#
    )
}

async fn exercise(relay: bool, port: Option<u16>) -> anyhow::Result<()> {
    use pf_custom_client_core::easytier::allocate_ephemeral_udp_port;
    use punktfunk_core::config::{sealed_datagram_bytes, shard_payload_for_wire_mtu};
    use punktfunk_core::quic::EASYTIER_DEFAULT_WIRE_MTU;

    let network = pf_custom_client_core::model::new_id("mesh");
    let server_port = allocate_ephemeral_udp_port()?;
    let cfg = TomlConfig::new_from_str(&config(&network, 1, server_port, None))?;
    let host = create_native_instance(cfg)?;
    host.start().await?;
    let receiver = host
        .data_plane_udp_bind(9777, Duration::from_secs(5))
        .await?;
    let mut middle = None;
    let mut destination = server_port;
    if relay {
        destination = allocate_ephemeral_udp_port()?;
        let cfg = TomlConfig::new_from_str(&config(&network, 2, destination, Some(server_port)))?;
        let node = create_native_instance(cfg)?;
        node.start().await?;
        middle = Some(node);
    }
    let profile = EasyTierNetworkProfile {
        id: network.clone(),
        name: "Client".into(),
        raw_toml: config(
            &network,
            3,
            allocate_ephemeral_udp_port()?,
            Some(destination),
        ),
    };
    let manager = std::sync::Arc::new(EasyTierManager::embedded(Duration::from_secs(45)));
    let lease = manager.acquire_forward(&profile, "10.66.4.1", 9777)?;
    let local = tokio::net::UdpSocket::bind("127.0.0.1:0").await?;
    local.connect(lease.local_addr).await?;
    let mut buf = [0_u8; 1600];
    let started = std::time::Instant::now();
    let settled = manager.stabilize_target_peer(
        &profile.id,
        "10.66.4.1",
        &Default::default(),
        &false.into(),
        |_| {},
    );
    let waited = started.elapsed();
    let from = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            local.send(&[1; 1200]).await.unwrap();
            if let Ok(Ok((1200, from))) =
                tokio::time::timeout(Duration::from_millis(250), receiver.recv_from(&mut buf)).await
            {
                break from;
            }
        }
    })
    .await?;
    let ip = "10.66.4.1".parse()?;
    let size = sealed_datagram_bytes(shard_payload_for_wire_mtu(
        EASYTIER_DEFAULT_WIRE_MTU.into(),
        ip,
    ));
    let body = vec![0x55; size];
    // The return route can converge after the first request.
    let mut delivered = 0;
    for _ in 0..32 {
        receiver.send_to(&body, from).await?;
        if let Ok(Ok(len)) =
            tokio::time::timeout(Duration::from_millis(250), local.recv(&mut buf)).await
        {
            assert_eq!(&buf[..len], body.as_slice());
            delivered += 1;
        }
    }
    let peer = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(peer) = manager
                .telemetry(&profile.id)
                .unwrap()
                .peers
                .into_iter()
                .find(|p| p.mesh_ipv4.as_deref() == Some("10.66.4.1"))
            {
                break peer;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await?;
    eprintln!(
        "relay={relay} packet={size} received={delivered}/32 cost={} settled={settled:?} waited={waited:?}",
        peer.cost
    );
    assert_eq!(peer.is_p2p, !relay);
    assert_eq!(peer.cost, if relay { 2 } else { 1 });
    if let Some(port) = port {
        synthetic::stream(
            relay,
            port,
            profile.clone(),
            manager.clone(),
            receiver,
            size,
        )
        .await?;
    }
    manager.release_session(&profile.id);
    manager.shutdown_all();
    if let Some(middle) = middle {
        middle.stop().await;
    }
    host.stop().await;
    assert!(delivered >= 30);
    Ok(())
}

#[test]
fn local_mesh_carries_video_directly_and_via_relay() {
    both_routes(None);
}

/// In an isolated test network, run punktfunk1-host with a synthetic source,
/// --allow-tofu and --no-mdns. Set PTF_MESH_TEST_PORT to its loopback port.
#[test]
#[ignore = "requires a local synthetic host"]
fn stream_and_test_over_a_size_limited_mesh() {
    let port = std::env::var("PTF_MESH_TEST_PORT")
        .unwrap()
        .parse()
        .unwrap();
    both_routes(Some(port));
}

fn both_routes(port: Option<u16>) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    for relay in [false, true] {
        rt.block_on(exercise(relay, port)).unwrap();
    }
}
