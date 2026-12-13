//! The far node forwards only packets that fit the tunnel. Both routes exercise
//! live rate changes and record two HUD windows from the loopback host.

use easytier_core::gateway::DataPlaneUdpSocket;
use pf_custom_client_core::{EasyTierManager, EasyTierNetworkProfile};
use std::time::Duration;

pub(super) async fn stream(
    relay: bool,
    port: u16,
    profile: EasyTierNetworkProfile,
    manager: std::sync::Arc<EasyTierManager>,
    receiver: DataPlaneUdpSocket,
    ceiling: usize,
) -> anyhow::Result<()> {
    let bridge = tokio::spawn(async move {
        let mut outbound = vec![0u8; 65535];
        let mut inbound = vec![0u8; 65535];
        let mut udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut last = None;
        loop {
            tokio::select! {
                next = receiver.recv_from(&mut outbound) => {
                    let Ok((len, from)) = next else { break };
                    if last != Some(from) {
                        udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
                        udp.connect(("127.0.0.1", port)).await.unwrap();
                        last = Some(from);
                    }
                    if len <= ceiling {
                        udp.send(&outbound[..len]).await.unwrap();
                    }
                }
                Ok(n) = udp.recv(&mut inbound), if last.is_some() => {
                    if n <= ceiling {
                        receiver.send_to(&inbound[..n], last.unwrap()).await.unwrap();
                    }
                }
            }
        }
    });
    let result =
        tokio::task::spawn_blocking(move || verify_client(relay, port, profile, manager)).await;
    bridge.abort();
    let _ = bridge.await;
    result?
}

fn verify_client(
    relay: bool,
    port: u16,
    profile: EasyTierNetworkProfile,
    manager: std::sync::Arc<EasyTierManager>,
) -> anyhow::Result<()> {
    use pf_custom_client_core::{
        benchmark::Measurement,
        recap::{Reading, Recorder},
        route::{Probe, ProbeEvent, Route},
        ClientStore, ConnectTarget, FailoverOrchestrator, HostAddress, HostEntry, StreamPrefs,
    };
    use punktfunk_core::client::{ConnectParams, NativeClient};
    use punktfunk_core::quic::{StreamPolicy, BANDWIDTH_MODE_FIXED};
    use std::time::Instant;
    let pin = NativeClient::probe_identity("127.0.0.1", port, Duration::from_secs(3))
        .expect("identity of local synthetic host");
    let dir = std::env::temp_dir().join(&profile.id);
    let mut store = ClientStore::open(dir.clone())?;
    std::fs::remove_dir_all(dir)?;
    let host = HostEntry {
        id: "synthetic".into(),
        name: "Local".into(),
        pinned_fingerprint: Some(punktfunk_core::fp::hex(&pin)),
        credential_expires_at: None,
        last_ttl_choice: Default::default(),
        addresses: vec![HostAddress::EasyTier {
            id: "test".into(),
            label: None,
            et_net_id: profile.id.clone(),
            et_ip: "10.66.4.1".into(),
            port: 9777,
        }],
        default_stream_prefs: Default::default(),
    };
    store.data_mut().easytier_profiles.push(profile);
    let orch = std::sync::Arc::new(FailoverOrchestrator::new(manager));
    let connect = || -> anyhow::Result<Box<Route>> {
        let probe = Probe::start(
            &store,
            orch.clone(),
            host.clone(),
            ConnectTarget::SpecificAddress("test".into()),
            StreamPrefs::default(),
        )?;
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            match probe.poll() {
                Ok(ProbeEvent::Ready(route)) => return Ok(route),
                Ok(ProbeEvent::Pair { .. }) => anyhow::bail!("unexpected pairing"),
                Ok(ProbeEvent::Failed(reason)) => anyhow::bail!("{reason}"),
                _ => {}
            }
            anyhow::ensure!(Instant::now() < until, "route did not finish");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    {
        let launch = connect()?;
        let path = &launch.launch;
        let args = ConnectParams {
            pin: Some(pin),
            identity: Some(store.identity_owned()),
            max_wire_mtu: path.wire_mtu_cap,
            fail_fast_unpaired: true,
            bitrate_kbps: 5000,
            ..ConnectParams::new(
                &path.dial_host,
                path.dial_port,
                punktfunk_core::Mode::exact(1280, 720, 60_000),
                Duration::from_secs(10),
            )
        };
        let client = NativeClient::connect(args)?;
        let started = Instant::now();
        let mut recorder = Recorder::start();
        assert!(!client.hud_snapshot().auto_rate);
        // Decoders cache this before the first live policy arrives.
        assert!(client.wants_decode_latency());
        let fixed = StreamPolicy {
            bandwidth_mode: BANDWIDTH_MODE_FIXED,
            target_kbps: 4_000,
            ..Default::default()
        };
        for policy in [StreamPolicy::default(), fixed] {
            client.set_stream_policy(policy)?;
            for _ in 0..10 {
                client.next_frame(Duration::from_secs(5))?;
            }
            let window = client.hud_snapshot();
            assert_eq!(window.auto_rate, policy.fixed_kbps().is_none());
            if let Some(rate) = policy.fixed_kbps() {
                assert_eq!(window.target_kbps, rate);
                assert_eq!(window.rate_cut, None);
            }
            recorder.observe(Reading::from_hud(&window, None).expect("nonempty video window"));
        }
        let report = recorder.finish().unwrap();
        assert_eq!(report.samples().len(), 2);
        assert!(report
            .samples()
            .iter()
            .all(|row| row.kbps > 0 && row.fps > 0));
        eprintln!(
            "video relay={relay} shards={} frames=20 elapsed={:?} mean_kbps={}",
            client.shard_payload,
            started.elapsed(),
            report.mean_kbps()
        );
        assert!(
            punktfunk_core::config::sealed_datagram_bytes(client.shard_payload.into()) + 28
                <= usize::from(path.wire_mtu_cap.unwrap())
        );
    }
    let meter = Measurement::start(connect()?, &store).unwrap();
    let until = Instant::now() + Duration::from_secs(40);
    loop {
        if let Some(result) = meter.poll() {
            let r = result.unwrap();
            eprintln!(
                "speed relay={relay} kbps={} rtt_us={} cap={:?} direct={:?} clean={:?}",
                r.speed.ceiling_kbps,
                r.rtt_us,
                r.wire_mtu_cap,
                r.direct_peer,
                r.speed.clean.map(|c| (c.loss_pct, c.jitter_us))
            );
            assert_eq!(r.direct_peer, Some(!relay));
            assert!(r.speed.ceiling_kbps > 0);
            break;
        }
        anyhow::ensure!(Instant::now() < until, "test did not finish");
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}
