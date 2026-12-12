//! Downstream Dynamic Resolution Scaling (DRS) and FPS step-down controller.
//!
//! Consumes outputs from Punktfunk's existing 750 ms ABR feedback window (`target_kbps`,
//! `loss_ppm`, `rtt_ms`, congestion) rather than running a parallel estimator. Never alters
//! virtual display topology — outputs only pre-encode scale and encoder FPS pacing caps.

use crate::quic::{CODEC_AV1, CODEC_H264, CODEC_HEVC, CODEC_PYROWAVE};

/// Consecutive congested 750 ms windows before stepping down (4 × 750 ms = 3.0 s).
pub const STEP_DOWN_WINDOWS: u32 = 4;

/// Consecutive clean windows with headroom before stepping back up (6 × 750 ms = 4.5 s).
pub const STEP_UP_WINDOWS: u32 = 6;

/// Consecutive clean windows with zero congestion/loss before stepping back up even when a
/// stationary desktop leaves ABR under-utilized below the headroom threshold (8 × 750 ms = 6.0 s).
pub const IDLE_STEP_UP_WINDOWS: u32 = 8;

/// Elevated packet loss threshold (2.0% = 20_000 ppm) that counts toward sustained congestion.
pub const ELEVATED_LOSS_PPM: u32 = 20_000;

/// Low loss ceiling (0.5% = 5_000 ppm) required during step-up recovery.
pub const CLEAN_LOSS_PPM: u32 = 5_000;

/// Pre-encode GPU downscale tier.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum DrsScale {
    Half = 50,
    ThreeQuarter = 75,
    #[default]
    Full = 100,
}

impl DrsScale {
    pub const fn percent(self) -> u8 {
        self as u8
    }

    pub const fn from_percent(pct: u8) -> Option<Self> {
        match pct {
            100 => Some(Self::Full),
            75 => Some(Self::ThreeQuarter),
            50 => Some(Self::Half),
            _ => None,
        }
    }

    pub const fn step_down(self) -> Option<Self> {
        match self {
            Self::Full => Some(Self::ThreeQuarter),
            Self::ThreeQuarter => Some(Self::Half),
            Self::Half => None,
        }
    }

    pub const fn step_up(self) -> Option<Self> {
        match self {
            Self::Half => Some(Self::ThreeQuarter),
            Self::ThreeQuarter => Some(Self::Full),
            Self::Full => None,
        }
    }

    /// The minimum size never enlarges a smaller negotiated view.
    pub const fn scaled_size(self, native_w: u32, native_h: u32) -> (u32, u32) {
        let pct = self.percent() as u32;
        let w = ((native_w.saturating_mul(pct)) / 100) & !1;
        let h = ((native_h.saturating_mul(pct)) / 100) & !1;
        let w = if w < 320 { 320 } else { w };
        let h = if h < 180 { 180 } else { h };
        (
            if w > native_w { native_w & !1 } else { w },
            if h > native_h { native_h & !1 } else { h },
        )
    }
}

/// User-selected DRS policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum DrsMode {
    #[default]
    Auto,
    Manual(DrsScale),
}

/// Bandwidth control mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum BandwidthMode {
    #[default]
    Auto,
    Fixed(u32),
}

/// Resolution-dependent bitrate floor in kbps below which Auto DRS steps down.
pub const fn bitrate_floor_kbps(native_width: u32, native_height: u32) -> u32 {
    let pixels = (native_width as u64).saturating_mul(native_height as u64);
    if pixels >= 3840 * 2160 {
        12_000
    } else if pixels >= 2560 * 1440 {
        5_000
    } else if pixels >= 1920 * 1080 {
        2_500
    } else {
        1_500
    }
}

/// Ordered FPS fallback rungs for a session whose ceiling is `max_fps`.
fn fps_step_down(current_fps: u32) -> Option<u32> {
    if current_fps > 60 {
        Some(60)
    } else if current_fps > 30 {
        Some(30)
    } else {
        None
    }
}

fn fps_step_up(current_fps: u32, ceiling_fps: u32) -> Option<u32> {
    if current_fps < 60 && ceiling_fps >= 60 {
        Some(60)
    } else if current_fps < ceiling_fps {
        Some(ceiling_fps)
    } else {
        None
    }
}

/// One 750 ms ABR feedback sample fed into [`DrsController`].
#[derive(Clone, Copy, Debug)]
pub struct DrsSample {
    pub target_kbps: u32,
    pub loss_ppm: u32,
    pub rtt_ms: u32,
    pub congested: bool,
}

/// Effective pre-encode resolution and FPS cap emitted by [`DrsController`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrsState {
    pub scale: DrsScale,
    pub encode_size: (u32, u32),
    pub fps_cap: u32,
}

/// Downstream DRS + FPS step-down state machine.
#[derive(Clone, Debug)]
pub struct DrsController {
    native_width: u32,
    native_height: u32,
    native_fps: u32,
    user_max_fps: Option<u32>,
    mode: DrsMode,
    bandwidth_mode: BandwidthMode,
    scale: DrsScale,
    fps_cap: u32,
    bad_windows: u32,
    clean_windows: u32,
    idle_clean_windows: u32,
}

impl DrsController {
    pub fn new(native_width: u32, native_height: u32, native_fps: u32) -> Self {
        let native_fps = native_fps.max(30);
        Self {
            native_width,
            native_height,
            native_fps,
            user_max_fps: None,
            mode: DrsMode::Auto,
            bandwidth_mode: BandwidthMode::Auto,
            scale: DrsScale::Full,
            fps_cap: native_fps,
            bad_windows: 0,
            clean_windows: 0,
            idle_clean_windows: 0,
        }
    }

    pub fn ceiling_fps(&self) -> u32 {
        match self.user_max_fps {
            Some(cap) if cap > 0 => cap.min(self.native_fps).max(15),
            _ => self.native_fps,
        }
    }

    pub fn current(&self) -> DrsState {
        DrsState {
            scale: self.scale,
            encode_size: self.scale.scaled_size(self.native_width, self.native_height),
            fps_cap: self.fps_cap,
        }
    }

    /// Apply live user stream policy updates. Returns `true` when encode size or FPS cap changed.
    pub fn apply_policy(
        &mut self,
        mode: DrsMode,
        bandwidth_mode: BandwidthMode,
        user_max_fps: Option<u32>,
    ) -> bool {
        let prev = self.current();
        let prev_ceiling = self.ceiling_fps();
        self.mode = mode;
        self.bandwidth_mode = bandwidth_mode;
        self.user_max_fps = user_max_fps;
        let ceiling = self.ceiling_fps();

        match mode {
            DrsMode::Manual(scale) => {
                self.scale = scale;
                self.fps_cap = ceiling;
                self.bad_windows = 0;
                self.clean_windows = 0;
                self.idle_clean_windows = 0;
            }
            DrsMode::Auto => {
                // Honour both tightening and lifting of the user's explicit FPS ceiling.
                if self.fps_cap > ceiling
                    || (ceiling > prev_ceiling && self.fps_cap >= prev_ceiling)
                    || matches!(bandwidth_mode, BandwidthMode::Fixed(_))
                {
                    self.fps_cap = ceiling;
                }
                if matches!(bandwidth_mode, BandwidthMode::Fixed(_)) {
                    self.scale = DrsScale::Full;
                    self.bad_windows = 0;
                    self.clean_windows = 0;
                    self.idle_clean_windows = 0;
                }
            }
        }
        self.current() != prev
    }

    /// Rebase on the encoding view the client requested at the new refresh rate.
    pub fn set_native_mode(&mut self, width: u32, height: u32, fps: u32) {
        let prev_ceiling = self.ceiling_fps();
        self.native_width = width;
        self.native_height = height;
        self.native_fps = fps.max(30);
        let next_ceiling = self.ceiling_fps();
        if self.fps_cap >= prev_ceiling || self.fps_cap > next_ceiling {
            self.fps_cap = next_ceiling;
        }
    }

    fn step_up_once(&mut self) {
        let ceiling = self.ceiling_fps();
        if let Some(next_fps) = fps_step_up(self.fps_cap, ceiling) {
            self.fps_cap = next_fps;
        } else if let Some(next_scale) = self.scale.step_up() {
            self.scale = next_scale;
        }
    }

    /// Consume one 750 ms ABR window output. Returns `Some(new_state)` when scale or FPS changes.
    pub fn on_abr_window(&mut self, sample: DrsSample) -> Option<DrsState> {
        // Automatic DRS runs only when both quality scale and bandwidth are in Auto mode.
        if !matches!(self.mode, DrsMode::Auto) || !matches!(self.bandwidth_mode, BandwidthMode::Auto)
        {
            return None;
        }

        let prev = self.current();
        let floor = bitrate_floor_kbps(self.native_width, self.native_height);
        let below_floor = sample.target_kbps > 0 && sample.target_kbps < floor;
        let loss_high = sample.loss_ppm >= ELEVATED_LOSS_PPM;
        let link_clean = !sample.congested && sample.loss_ppm <= CLEAN_LOSS_PPM;
        let pressured = loss_high || sample.congested || (below_floor && !link_clean);

        // Require ~35% headroom above the floor and low loss before fast step-up.
        let headroom_kbps = floor.saturating_mul(135) / 100;
        let healthy = !pressured && link_clean && sample.target_kbps >= headroom_kbps;

        if pressured {
            self.clean_windows = 0;
            self.idle_clean_windows = 0;
            self.bad_windows = self.bad_windows.saturating_add(1);
            if self.bad_windows >= STEP_DOWN_WINDOWS {
                self.bad_windows = 0;
                if let Some(next_scale) = self.scale.step_down() {
                    self.scale = next_scale;
                } else if let Some(next_fps) = fps_step_down(self.fps_cap) {
                    self.fps_cap = next_fps;
                }
            }
        } else if healthy {
            self.bad_windows = 0;
            self.idle_clean_windows = 0;
            self.clean_windows = self.clean_windows.saturating_add(1);
            if self.clean_windows >= STEP_UP_WINDOWS {
                self.clean_windows = 0;
                self.step_up_once();
            }
        } else if link_clean {
            // Link is congestion- and loss-free, but target bitrate is still below headroom
            // (typical when a stationary desktop stops utilizing the link after a scroll burst).
            self.bad_windows = 0;
            self.clean_windows = 0;
            let degraded = self.scale != DrsScale::Full || self.fps_cap < self.ceiling_fps();
            if degraded {
                self.idle_clean_windows = self.idle_clean_windows.saturating_add(1);
                if self.idle_clean_windows >= IDLE_STEP_UP_WINDOWS {
                    self.idle_clean_windows = 0;
                    self.step_up_once();
                }
            } else {
                self.idle_clean_windows = 0;
            }
        } else {
            self.bad_windows = 0;
            self.clean_windows = 0;
            self.idle_clean_windows = 0;
        }

        let next = self.current();
        (next != prev).then_some(next)
    }
}

/// Filter client-advertised codecs according to spec policy.
///
/// Guarantees PyroWave is never auto-selected over EasyTier or Auto-bandwidth connections.
pub fn filter_codecs_for_policy(
    available_codecs: u8,
    over_easytier: bool,
    auto_bandwidth: bool,
) -> (u8, u8) {
    let mut allowed = available_codecs;
    if over_easytier || auto_bandwidth {
        allowed &= !CODEC_PYROWAVE;
    }
    if allowed == 0 {
        allowed = CODEC_HEVC | CODEC_H264;
    }
    let preferred = if allowed & CODEC_HEVC != 0 {
        CODEC_HEVC
    } else if allowed & CODEC_AV1 != 0 {
        CODEC_AV1
    } else {
        CODEC_H264
    };
    (allowed, preferred)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_view_remains_the_ceiling_after_a_resize() {
        let mut ctrl = DrsController::new(256, 144, 60);
        assert_eq!(ctrl.current().encode_size, (256, 144));
        ctrl.set_native_mode(240, 136, 60);
        ctrl.apply_policy(DrsMode::Manual(DrsScale::Half), BandwidthMode::Auto, None);
        assert_eq!(ctrl.current().encode_size, (240, 136));
    }

    #[test]
    fn drs_steps_down_scale_first_then_fps_and_recovers_with_hysteresis() {
        let mut ctrl = DrsController::new(3840, 2160, 120);
        assert_eq!(ctrl.current().scale, DrsScale::Full);
        assert_eq!(ctrl.current().encode_size, (3840, 2160));
        assert_eq!(ctrl.current().fps_cap, 120);

        let bad = DrsSample {
            target_kbps: 6_000,
            loss_ppm: 50_000,
            rtt_ms: 45,
            congested: true,
        };

        // 3 windows (< 3s) do not trigger yet.
        for _ in 0..3 {
            assert!(ctrl.on_abr_window(bad).is_none());
        }
        // 4th window (3.0s) steps scale 100% -> 75%.
        let st = ctrl.on_abr_window(bad).expect("step down to 75%");
        assert_eq!(st.scale, DrsScale::ThreeQuarter);
        assert_eq!(st.encode_size, (2880, 1620));
        assert_eq!(st.fps_cap, 120);

        // Next 4 bad windows step scale 75% -> 50%.
        for _ in 0..3 {
            assert!(ctrl.on_abr_window(bad).is_none());
        }
        let st = ctrl.on_abr_window(bad).expect("step down to 50%");
        assert_eq!(st.scale, DrsScale::Half);
        assert_eq!(st.encode_size, (1920, 1080));
        assert_eq!(st.fps_cap, 120);

        // Sustained congestion at 50% steps FPS 120 -> 60 -> 30.
        for _ in 0..3 {
            assert!(ctrl.on_abr_window(bad).is_none());
        }
        let st = ctrl.on_abr_window(bad).expect("step down to 60 fps");
        assert_eq!(st.scale, DrsScale::Half);
        assert_eq!(st.fps_cap, 60);

        for _ in 0..3 {
            assert!(ctrl.on_abr_window(bad).is_none());
        }
        let st = ctrl.on_abr_window(bad).expect("step down to 30 fps");
        assert_eq!(st.fps_cap, 30);

        // Recovery requires 6 clean windows (4.5s) per step.
        let good = DrsSample {
            target_kbps: 30_000,
            loss_ppm: 0,
            rtt_ms: 12,
            congested: false,
        };
        for _ in 0..5 {
            assert!(ctrl.on_abr_window(good).is_none());
        }
        let st = ctrl.on_abr_window(good).expect("recover to 60 fps");
        assert_eq!(st.fps_cap, 60);
        assert_eq!(st.scale, DrsScale::Half);

        for _ in 0..5 {
            assert!(ctrl.on_abr_window(good).is_none());
        }
        let st = ctrl.on_abr_window(good).expect("recover to 120 fps");
        assert_eq!(st.fps_cap, 120);

        for _ in 0..5 {
            assert!(ctrl.on_abr_window(good).is_none());
        }
        let st = ctrl.on_abr_window(good).expect("recover to 75%");
        assert_eq!(st.scale, DrsScale::ThreeQuarter);

        for _ in 0..5 {
            assert!(ctrl.on_abr_window(good).is_none());
        }
        let st = ctrl.on_abr_window(good).expect("recover to 100%");
        assert_eq!(st.scale, DrsScale::Full);
    }

    #[test]
    fn drs_recovers_on_clean_stationary_desktop() {
        let mut ctrl = DrsController::new(2560, 1440, 120);
        let bad = DrsSample {
            target_kbps: 3_000,
            loss_ppm: 40_000,
            rtt_ms: 50,
            congested: true,
        };
        for _ in 0..3 {
            assert!(ctrl.on_abr_window(bad).is_none());
        }
        let st = ctrl.on_abr_window(bad).expect("step down to 75%");
        assert_eq!(st.scale, DrsScale::ThreeQuarter);

        // Stationary clean link with target_kbps still below headroom recovers after 8 windows.
        let clean_idle = DrsSample {
            target_kbps: 3_500,
            loss_ppm: 0,
            rtt_ms: 15,
            congested: false,
        };
        for _ in 0..7 {
            assert!(ctrl.on_abr_window(clean_idle).is_none());
        }
        let st = ctrl.on_abr_window(clean_idle).expect("recover to 100%");
        assert_eq!(st.scale, DrsScale::Full);
    }

    #[test]
    fn manual_policy_overrides_auto_drs() {
        let mut ctrl = DrsController::new(2560, 1440, 120);
        assert!(ctrl.apply_policy(
            DrsMode::Manual(DrsScale::ThreeQuarter),
            BandwidthMode::Fixed(20_000),
            Some(60),
        ));
        assert_eq!(ctrl.current().scale, DrsScale::ThreeQuarter);
        assert_eq!(ctrl.current().encode_size, (1920, 1080));
        assert_eq!(ctrl.current().fps_cap, 60);

        // ABR windows do not alter manual mode.
        let bad = DrsSample {
            target_kbps: 1_000,
            loss_ppm: 100_000,
            rtt_ms: 100,
            congested: true,
        };
        for _ in 0..10 {
            assert!(ctrl.on_abr_window(bad).is_none());
        }
    }

    #[test]
    fn pyrowave_never_selected_over_easytier_or_auto_bandwidth() {
        let all = CODEC_H264 | CODEC_HEVC | CODEC_AV1 | CODEC_PYROWAVE;
        let (et_allowed, et_pref) = filter_codecs_for_policy(all, true, false);
        assert_eq!(et_allowed & CODEC_PYROWAVE, 0);
        assert_eq!(et_pref, CODEC_HEVC);

        let (auto_allowed, _) = filter_codecs_for_policy(all, false, true);
        assert_eq!(auto_allowed & CODEC_PYROWAVE, 0);

        let (direct_fixed, _) = filter_codecs_for_policy(all, false, false);
        assert_ne!(direct_fixed & CODEC_PYROWAVE, 0);
    }

    #[test]
    fn raising_fps_ceiling_and_native_mode_lifts_auto_fps_cap() {
        let mut ctrl = DrsController::new(1920, 1080, 60);
        ctrl.apply_policy(DrsMode::Auto, BandwidthMode::Auto, Some(60));
        assert_eq!(ctrl.current().fps_cap, 60);

        // Raising user ceiling and switching host display to 120 Hz lifts fps_cap immediately.
        ctrl.set_native_mode(1920, 1080, 120);
        assert_eq!(ctrl.current().fps_cap, 60);
        assert!(ctrl.apply_policy(DrsMode::Auto, BandwidthMode::Auto, Some(120)));
        assert_eq!(ctrl.current().fps_cap, 120);

        // Order reversed (policy first, then Reconfigure mode switch) also lands on 120.
        let mut ctrl2 = DrsController::new(1920, 1080, 60);
        ctrl2.apply_policy(DrsMode::Auto, BandwidthMode::Auto, Some(120));
        ctrl2.set_native_mode(1920, 1080, 120);
        assert_eq!(ctrl2.current().fps_cap, 120);
    }
}
