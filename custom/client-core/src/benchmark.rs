//! Measure the selected, authenticated route without launching a desktop.

use crate::route::{Launch, Route};
use crate::ClientStore;
use punktfunk_core::client::health::{self, SpeedError};
pub use punktfunk_core::client::health::{recommended_kbps, SpeedReport};
use punktfunk_core::client::{ConnectParams, NativeClient};
use punktfunk_core::config::Mode;
use punktfunk_core::quic::{CODEC_AV1, CODEC_H264, CODEC_HEVC};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Pair,
    Connect,
    Start,
    Declined,
    Timeout,
    NoData,
}

#[derive(Clone, Copy, Debug)]
pub struct Reading {
    pub speed: SpeedReport,
    pub rtt_us: u32,
    pub wire_mtu_cap: Option<u16>,
    pub direct_peer: Option<bool>,
}

type Result = std::result::Result<Reading, Failure>;

#[derive(Default)]
struct State {
    cancel: Arc<AtomicBool>,
    client: Mutex<Weak<NativeClient>>,
    live_kbps: AtomicU32,
}

pub struct Measurement {
    state: Arc<State>,
    result: mpsc::Receiver<Result>,
}

impl Drop for Measurement {
    fn drop(&mut self) {
        self.state.cancel.store(true, Ordering::SeqCst);
        if let Some(client) = self.state.client.lock().unwrap().upgrade() {
            client.close();
        }
    }
}

fn params(
    launch: &Launch,
    identity: (String, String),
    name: String,
    cancel: Arc<AtomicBool>,
) -> std::result::Result<ConnectParams, Failure> {
    let pin = punktfunk_core::fp::parse_hex32(&launch.fp_hex).ok_or(Failure::Pair)?;
    Ok(ConnectParams {
        pin: Some(pin),
        identity: Some(identity),
        name: Some(name),
        video_codecs: CODEC_H264 | CODEC_HEVC | CODEC_AV1,
        probe_only: true,
        max_wire_mtu: launch.wire_mtu_cap,
        fail_fast_unpaired: true,
        cancel: Some(cancel.clone()),
        on_pending: Some(Arc::new(move || cancel.store(true, Ordering::SeqCst))),
        ..ConnectParams::new(
            &launch.dial_host,
            launch.dial_port,
            Mode::exact(1280, 720, 60_000),
            Duration::from_secs(15),
        )
    })
}

impl Measurement {
    pub fn start(route: Box<Route>, store: &ClientStore) -> std::result::Result<Self, Failure> {
        let state = Arc::new(State::default());
        let args = params(
            &route.launch,
            store.identity_owned(),
            store.data().settings.device_name.clone(),
            state.cancel.clone(),
        )?;
        let progress = state.clone();
        let (tx, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("ptfenhanced-speed".into())
            .spawn(move || {
                let result = measure(args, &route, &progress);
                drop(route);
                let _ = tx.send(result);
            })
            .map_err(|_| Failure::Start)?;
        Ok(Self { state, result })
    }

    pub fn live_kbps(&self) -> u32 {
        self.state.live_kbps.load(Ordering::Relaxed)
    }

    pub fn poll(&self) -> Option<Result> {
        match self.result.try_recv() {
            Ok(report) => Some(report),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(Failure::Start)),
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }
}

fn measure(args: ConnectParams, route: &Route, state: &State) -> Result {
    let client = Arc::new(NativeClient::connect(args).map_err(|_| Failure::Connect)?);
    *state.client.lock().unwrap() = Arc::downgrade(&client);
    if state.cancel.load(Ordering::SeqCst) {
        return Err(Failure::Start);
    }
    let speed = health::speed_test(&client, |kbps| {
        state.live_kbps.store(kbps, Ordering::Relaxed);
    })
    .map_err(|err| match err {
        SpeedError::Request(_) => Failure::Start,
        SpeedError::Declined => Failure::Declined,
        SpeedError::Timeout => Failure::Timeout,
    })?;
    if speed.ceiling_kbps == 0 {
        return Err(Failure::NoData);
    }
    Ok(Reading {
        speed,
        rtt_us: client.rtt_us(),
        wire_mtu_cap: route.launch.wire_mtu_cap,
        direct_peer: route.forward.as_ref().and_then(|f| f.direct_peer()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HostAddress;

    #[test]
    fn the_benchmark_keeps_the_pin_forward_and_mtu_without_a_desktop() {
        let mut launch = Launch {
            host_name: "Desk".into(),
            dial_host: "127.0.0.1".into(),
            dial_port: 45678,
            address: HostAddress::EasyTier {
                id: "et".into(),
                label: None,
                et_net_id: "mesh".into(),
                et_ip: "10.1.2.3".into(),
                port: 9777,
            },
            route_label: "Mesh".into(),
            fp_hex: "ef".repeat(32),
            prefs: Default::default(),
            wire_mtu_cap: Some(1240),
            direct_lan: false,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let args = params(
            &launch,
            ("cert".into(), "key".into()),
            "Phone".into(),
            cancel.clone(),
        )
        .unwrap();
        assert_eq!(args.host, "127.0.0.1");
        assert_eq!(args.port, 45678);
        assert_eq!(args.pin, Some([0xef; 32]));
        assert!(args.probe_only && args.fail_fast_unpaired);
        assert!(args.screen_wish.is_none() && args.launch.is_none());
        assert_eq!(args.max_wire_mtu, Some(1240));
        assert_eq!(args.bitrate_kbps, 0);
        (args.on_pending.unwrap())();
        assert!(cancel.load(Ordering::SeqCst));
        launch.fp_hex.clear();
        assert!(matches!(
            params(
                &launch,
                Default::default(),
                String::new(),
                Default::default()
            ),
            Err(Failure::Pair)
        ));
    }
}
