//! Session-local workers for inputs that can be enabled after the handshake.

use pf_custom_client_ui::{overlay::MicError, StreamOverlayState};
use punktfunk_core::client::NativeClient;
use punktfunk_core::input::{InputEvent, InputKind};
use punktfunk_core::quic::{GRANT_CLIPBOARD, GRANT_MIC, HOST_CAP_CLIPBOARD};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

pub struct Inputs<C = Arc<NativeClient>> {
    client: C,
    echo_cancel: bool,
    clipboard: Worker,
    microphone: Worker,
}

pub trait Peer: Clone + Send + 'static {
    fn permissions(&self) -> (bool, bool);
    fn clipboard(self, stop: Arc<AtomicBool>);
    fn microphone(self, stop: Arc<AtomicBool>, echo_cancel: bool);
}

impl Peer for Arc<NativeClient> {
    fn permissions(&self) -> (bool, bool) {
        let grants = self.access_grants();
        (
            grants & GRANT_CLIPBOARD != 0 && self.host_caps() & HOST_CAP_CLIPBOARD != 0,
            grants & GRANT_MIC != 0,
        )
    }

    fn clipboard(self, stop: Arc<AtomicBool>) {
        pf_client_core::clipboard::run(self, stop)
    }

    fn microphone(self, stop: Arc<AtomicBool>, echo_cancel: bool) {
        let _uplink =
            match pf_client_core::audio::MicStreamer::spawn(self, stop.clone(), echo_cancel) {
                Ok(uplink) => uplink,
                Err(e) => {
                    tracing::warn!(error = %e, "microphone did not start");
                    return;
                }
            };
        while !stop.load(Ordering::SeqCst) {
            thread::park();
        }
    }
}

fn chord_events(vks: &[u8]) -> impl Iterator<Item = InputEvent> + '_ {
    let down = vks.iter().map(|&vk| (InputKind::KeyDown, vk));
    let up = vks.iter().rev().map(|&vk| (InputKind::KeyUp, vk));
    down.chain(up).map(|(kind, vk)| InputEvent {
        kind,
        _pad: [0; 3],
        code: u32::from(vk),
        x: 0,
        y: 0,
        flags: 0,
    })
}

impl Inputs {
    pub fn chord(&self, vks: &[u8]) {
        for event in chord_events(vks) {
            let _ = self.client.send_input(&event);
        }
    }
}

impl<C: Peer> Inputs<C> {
    pub fn new(client: C, echo_cancel: bool) -> Self {
        Self {
            client,
            echo_cancel,
            clipboard: Worker::default(),
            microphone: Worker::default(),
        }
    }

    /// Called each presenter pass, including when the sidebar is closed.
    pub fn update(&mut self, state: &mut StreamOverlayState) -> bool {
        let (allowed, granted) = self.client.permissions();
        let prefs = &state.live_prefs;
        let interactive = !prefs.view_only;
        let clipboard = interactive && prefs.clipboard_sync;
        let mic = interactive && prefs.microphone_enabled;
        let blocked = clipboard && !allowed;
        let mut redraw = state.clipboard_error != blocked && prefs.clipboard_sync;
        if prefs.clipboard_sync {
            state.clipboard_error = blocked;
        }
        if !self
            .clipboard
            .update(clipboard && allowed, "ptfe-clipboard", || {
                let c = self.client.clone();
                move |stop| c.clipboard(stop)
            })
        {
            state.live_prefs.clipboard_sync = false;
            state.clipboard_error = true;
            redraw = true;
        }

        let echo_cancel = self.echo_cancel;
        let started = self.microphone.update(mic && granted, "ptfe-uplink", || {
            let c = self.client.clone();
            move |stop| c.microphone(stop, echo_cancel)
        });
        if mic && (!granted || !started) {
            state.mic_failed(if granted {
                MicError::Start
            } else {
                MicError::Host
            });
            redraw = true;
        }
        redraw
    }
}

#[derive(Default)]
struct Worker(Option<Running>);

struct Running {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Running {
    fn cancel(&self) {
        // The microphone's mute latch is also its stop flag.
        if !self.stop.swap(true, Ordering::SeqCst) {
            self.thread.thread().unpark();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(worker) = &self.0 {
            worker.cancel();
        }
    }
}

impl Worker {
    /// A retiring clipboard worker still owns the host's final disable. Let it exit
    /// before enabling a replacement, without blocking presentation on OS calls.
    fn update<F>(&mut self, wanted: bool, name: &str, make: impl FnOnce() -> F) -> bool
    where
        F: FnOnce(Arc<AtomicBool>) + Send + 'static,
    {
        if let Some(worker) = &self.0 {
            if !wanted {
                worker.cancel();
            }
            if !worker.thread.is_finished() {
                return true;
            }
            let worker = self.0.take().unwrap();
            let _ = worker.thread.join();
            if !worker.stop.load(Ordering::SeqCst) {
                return false;
            }
        }
        if wanted {
            let stop = Arc::new(AtomicBool::new(false));
            let signal = stop.clone();
            let run = make();
            match thread::Builder::new().name(name.into()).spawn(move || {
                if !signal.load(Ordering::SeqCst) {
                    run(signal);
                }
            }) {
                Ok(thread) => self.0 = Some(Running { stop, thread }),
                Err(e) => {
                    tracing::warn!(error = %e, name, "input worker did not start");
                    return false;
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers_surround_the_key_and_release_in_reverse() {
        let events: Vec<_> = chord_events(&[0xA2, 0xA4, 0x2E])
            .map(|ev| (ev.kind, ev.code))
            .collect();
        use InputKind::{KeyDown, KeyUp};
        assert_eq!(
            events,
            [
                (KeyDown, 0xA2),
                (KeyDown, 0xA4),
                (KeyDown, 0x2E),
                (KeyUp, 0x2E),
                (KeyUp, 0xA4),
                (KeyUp, 0xA2),
            ]
        );
    }
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    #[derive(Clone)]
    struct Fake {
        events: mpsc::Sender<(&'static str, bool)>,
        granted: bool,
        mic_available: bool,
    }

    impl Fake {
        fn run(self, name: &'static str, stop: &AtomicBool) {
            self.events.send((name, true)).unwrap();
            while !stop.load(Ordering::SeqCst) {
                thread::park();
            }
            self.events.send((name, false)).unwrap();
        }
    }

    impl Peer for Fake {
        fn permissions(&self) -> (bool, bool) {
            (self.granted, self.granted)
        }

        fn clipboard(self, stop: Arc<AtomicBool>) {
            self.run("clipboard", &stop)
        }

        fn microphone(self, stop: Arc<AtomicBool>, echo_cancel: bool) {
            assert!(echo_cancel);
            if self.mic_available {
                self.run("mic", &stop)
            }
        }
    }

    fn pair() -> (Inputs<Fake>, mpsc::Receiver<(&'static str, bool)>) {
        let (events, rx) = mpsc::channel();
        let peer = Fake {
            events,
            granted: true,
            mic_available: true,
        };
        (Inputs::new(peer, true), rx)
    }

    fn wait_until(mut pass: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !pass() {
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
    }

    #[test]
    fn peek_and_rapid_toggles_keep_one_clipboard_worker() {
        let (mut inputs, rx) = pair();
        let mut state = StreamOverlayState::default();
        state.live_prefs.view_only = true;
        inputs.update(&mut state);
        assert!(inputs.clipboard.0.is_none());
        for _ in 0..4 {
            state.live_prefs.view_only = false;
            wait_until(|| {
                inputs.update(&mut state);
                rx.try_recv()
                    .map(|event| assert_eq!(event, ("clipboard", true)))
                    .is_ok()
            });
            inputs.update(&mut state);
            state.live_prefs.view_only = true;
            inputs.update(&mut state);
            state.live_prefs.view_only = false;
            inputs.update(&mut state);
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(5)).unwrap(),
                ("clipboard", false)
            );
        }
        state.live_prefs.clipboard_sync = false;
        inputs.update(&mut state);
        wait_until(|| {
            inputs.update(&mut state);
            inputs.clipboard.0.is_none()
        });
        state.live_prefs.view_only = true;
        inputs.update(&mut state);
        state.live_prefs.view_only = false;
        inputs.update(&mut state);
        assert!(inputs.clipboard.0.is_none());
    }

    #[test]
    fn microphone_stops_on_revocation_and_resets_on_open_failure() {
        let (mut inputs, rx) = pair();
        let mut state = StreamOverlayState::default();
        state.live_prefs.clipboard_sync = false;
        inputs.update(&mut state);
        assert!(inputs.microphone.0.is_none());
        for granted in [true, false] {
            state.live_prefs.microphone_enabled = true;
            wait_until(|| {
                inputs.update(&mut state);
                rx.try_recv()
                    .map(|event| assert_eq!(event, ("mic", true)))
                    .is_ok()
            });
            inputs.client.granted = granted;
            state.live_prefs.microphone_enabled = !granted;
            inputs.update(&mut state);
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(5)).unwrap(),
                ("mic", false)
            );
            assert!(!state.live_prefs.microphone_enabled);
        }
        assert_eq!(state.mic_error, Some(MicError::Host));
        inputs.client.granted = true;
        inputs.client.mic_available = false;
        state.live_prefs.microphone_enabled = true;
        wait_until(|| inputs.update(&mut state));
        assert_eq!(state.mic_error, Some(MicError::Start));
        assert!(!state.live_prefs.microphone_enabled);
    }
}
