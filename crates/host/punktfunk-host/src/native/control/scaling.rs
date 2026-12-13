//! Keep the client's unscaled view across encoder rebuilds.
//! A session opts into scaling with its first valid stream policy.

use crate::encode::Codec;
use crate::native::geometry::Intent;
use punktfunk_core::abr::drs::{BandwidthMode, DrsController, DrsMode, DrsSample, DrsScale};
use punktfunk_core::quic::StreamPolicy;
use punktfunk_core::video_fit::Reframe;

pub(super) struct Scaling {
    pub(super) native: Intent,
    controller: Option<DrsController>,
}

impl Scaling {
    pub(super) fn new(native: Intent) -> Self {
        Self {
            native,
            controller: None,
        }
    }

    /// A monitor or a shared display may supply a larger capture than the client's view.
    fn ceiling(&self) -> (u32, u32, u32) {
        let mode = self.native.mode();
        let source = (mode.width, mode.height);
        let (w, h) = self
            .native
            .framing()
            .map_or(source, |(fit, view)| Reframe::plan(fit, source, view).out);
        (w, h, mode.refresh_hz)
    }

    pub(super) fn set_native(&mut self, native: Intent) {
        self.native = native;
        let (w, h, hz) = self.ceiling();
        if let Some(ctrl) = &mut self.controller {
            ctrl.set_native_mode(w, h, hz);
        }
    }

    /// An encoder's acknowledgement can correct the display mode. Its scaled
    /// view must never become the new baseline.
    pub(super) fn delivered(&mut self, held: Intent) {
        if self.controller.is_none() {
            self.native = held;
        } else if self.native.mode() != held.mode() {
            self.set_native(self.native.delivered_at(held.mode()));
        }
    }

    pub(super) fn apply(&mut self, policy: StreamPolicy) -> bool {
        let (w, h, hz) = self.ceiling();
        let ctrl = self
            .controller
            .get_or_insert_with(|| DrsController::new(w, h, hz));
        let scale = DrsScale::from_percent(policy.scale_pct).map_or(DrsMode::Auto, DrsMode::Manual);
        let bandwidth = policy
            .fixed_kbps()
            .map_or(BandwidthMode::Auto, BandwidthMode::Fixed);
        ctrl.apply_policy(
            scale,
            bandwidth,
            (policy.max_fps > 0).then_some(policy.max_fps),
        )
    }

    pub(super) fn on_window(&mut self, sample: DrsSample) -> bool {
        self.controller
            .as_mut()
            .and_then(|c| c.on_abr_window(sample))
            .is_some()
    }

    pub(super) fn target(&self, codec: Codec) -> (Intent, u32) {
        let Some(ctrl) = &self.controller else {
            return (self.native, 0);
        };
        let state = ctrl.current();
        let cap = if state.fps_cap < self.native.mode().refresh_hz {
            state.fps_cap
        } else {
            0
        };
        let next = if state.scale == DrsScale::Full {
            self.native
        } else {
            self.native.scaled(state.encode_size, codec)
        };
        (next, cap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::geometry::Tenure;
    use crate::native::handshake::tests::mode;

    const CODEC: Codec = Codec::H265;

    fn sample(loss_ppm: u32) -> DrsSample {
        DrsSample {
            target_kbps: 24_000,
            loss_ppm,
            rtt_ms: 12,
            congested: false,
        }
    }

    fn view() -> Intent {
        Intent::at_hello(
            mode(3840, 2160, 60),
            Some((1920, 1080)),
            &Tenure::of(None, false),
            CODEC,
        )
    }

    #[test]
    fn a_session_without_a_stream_policy_keeps_its_view() {
        let mut scale = Scaling::new(view());
        for loss in [25_000; 12].into_iter().chain([0; 18]) {
            assert!(!scale.on_window(sample(loss)));
            assert_eq!(scale.target(CODEC), (view(), 0));
        }
    }

    #[test]
    fn automatic_scales_only_the_view_and_recovers_to_it() {
        let mut scale = Scaling::new(view());
        scale.apply(StreamPolicy::default());
        for (loss, windows, size) in [(25_000, 4, (1440, 810)), (0, 6, (1920, 1080))] {
            for i in 1..=windows {
                assert_eq!(scale.on_window(sample(loss)), i == windows);
            }
            let (target, cap) = scale.target(CODEC);
            assert_eq!(cap, 0);
            assert_eq!(target.view(), Some(size));
            assert_eq!(target.mode(), view().mode());
            scale.delivered(target);
        }
        assert_eq!(scale.native, view());
        assert_eq!(scale.target(CODEC).0, view());
    }

    #[test]
    fn a_refresh_change_preserves_the_requested_view_while_scaled() {
        let mut scale = Scaling::new(view());
        scale.apply(StreamPolicy {
            scale_pct: 50,
            max_fps: 60,
            ..Default::default()
        });
        let half = scale.target(CODEC).0;
        scale.delivered(half);
        let asked = scale.native.ask(mode(3840, 2160, 120), None, CODEC);
        scale.set_native(asked);
        let (next, cap) = scale.target(CODEC);
        assert_eq!((next.view(), cap), (Some((960, 540)), 60));
        scale.delivered(next);
        scale.apply(StreamPolicy {
            scale_pct: 100,
            ..Default::default()
        });
        assert_eq!(scale.target(CODEC), (asked, 0));
        assert_eq!(asked.view(), Some((1920, 1080)));
    }

    #[test]
    fn a_mirror_keeps_its_fit_through_manual_and_automatic_steps() {
        let desktop = mode(3840, 2160, 60);
        let native = Intent::at_hello(desktop, None, &Tenure::of(None, true), CODEC);
        let mut scale = Scaling::new(native);
        for (pct, size) in [(50, (1920, 1080)), (100, (3840, 2160)), (0, (2880, 1620))] {
            scale.apply(StreamPolicy {
                scale_pct: pct,
                ..Default::default()
            });
            if pct == 0 {
                for _ in 0..4 {
                    scale.on_window(sample(25_000));
                }
            }
            let next = scale.target(CODEC).0;
            assert_eq!(next.mode(), desktop);
            assert_eq!(next.framing().unwrap().1, size);
            if pct == 100 {
                assert_eq!(next, native);
            }
            scale.delivered(next);
        }
    }
}
