//! Stream playback for the fork's single active connection.
//! Only the current level and a peak cross the audio thread boundary.

use std::sync::atomic::{AtomicU32, AtomicU8, Ordering::Relaxed};

const METER: u8 = 0x80;
pub static OUTPUT: Output = Output::new();

pub struct Output {
    level: AtomicU8,
    peak: AtomicU32,
}

pub struct Gain<'a> {
    output: &'a Output,
    previous: f32,
}

/// The Android UI passes this byte unchanged to the decoder library.
pub fn command(percent: u8, meter: bool) -> u8 {
    percent.min(100) | if meter { METER } else { 0 }
}

fn amplitude(level: u8) -> f32 {
    (level & !METER).min(100) as f32 / 100.0
}

impl Output {
    const fn new() -> Self {
        Self {
            level: AtomicU8::new(100),
            peak: AtomicU32::new(0),
        }
    }

    pub fn gain(&self) -> Gain<'_> {
        Gain {
            output: self,
            previous: amplitude(self.level.load(Relaxed)),
        }
    }

    /// Return the loudest sample since the last visible meter frame.
    pub fn sync(&self, level: u8) -> f32 {
        let old = self.level.swap(level, Relaxed);
        let peak = self.peak.swap(0, Relaxed);
        if old & level & METER == 0 {
            return 0.0;
        }
        f32::from_bits(peak)
    }
}

impl Gain<'_> {
    /// Apply one gain per interleaved frame. Muting takes effect immediately.
    pub fn apply(&mut self, samples: &mut [f32], channels: usize) {
        if samples.is_empty() || channels == 0 {
            return;
        }
        let level = self.output.level.load(Relaxed);
        let target = amplitude(level);
        let previous = std::mem::replace(&mut self.previous, target);
        if target == 0.0 {
            samples.fill(0.0);
            return;
        }
        if previous != target {
            // Ramp within one packet so every channel follows the same envelope.
            let frames = samples.len().div_ceil(channels);
            for (i, frame) in samples.chunks_mut(channels).enumerate() {
                let gain = previous + (target - previous) * ((i + 1) as f32 / frames as f32);
                for sample in frame {
                    *sample *= gain;
                }
            }
        } else if target != 1.0 {
            for sample in &mut *samples {
                *sample *= target;
            }
        }
        if level & METER != 0 {
            let peak = samples.iter().fold(0f32, |p, s| p.max(s.abs())).min(1.0);
            // Positive IEEE floats sort in the same order as their unsigned bits.
            self.output.peak.fetch_max(peak.to_bits(), Relaxed);
        }
    }
}

// Only the decoder .so owns the output. The UI .so forwards the command through Kotlin.
#[cfg(all(target_os = "android", feature = "decoder"))]
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_unom_punktfunk_kit_NativeBridge_nativeSyncPlayback(
    _env: *mut std::ffi::c_void,
    _this: *mut std::ffi::c_void,
    level: i32,
) -> f32 {
    OUTPUT.sync(level as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_bit_exact_and_the_meter_only_reads_visible_blocks() {
        let output = Output::new();
        let mut gain = output.gain();
        let mut frame = [-1.1, -0.0, 0.124, 0.7];
        let original = frame.map(f32::to_bits);
        gain.apply(&mut frame, 2);
        assert_eq!(original, frame.map(f32::to_bits));
        let visible = command(110, true);
        assert_eq!(output.sync(visible), 0.0);
        gain.apply(&mut frame, 2);
        assert_eq!(output.sync(visible), 1.0);
        assert_eq!(output.sync(visible), 0.0);
        gain.apply(&mut frame, 2);
        assert_eq!(output.sync(command(100, false)), 0.0);
        assert_eq!(output.sync(visible), 0.0);
    }

    #[test]
    fn the_meter_holds_the_loudest_channel_after_volume() {
        let output = Output::new();
        let level = command(50, true);
        output.sync(level);
        let mut gain = output.gain();
        let mut surround = [0.5; 8];
        surround[6] = -0.75;
        gain.apply(&mut surround, 8);
        assert_eq!(surround[6], -0.375);
        assert_eq!(surround[7], 0.25);
        gain.apply(&mut [0.25; 48], 6);
        assert_eq!(output.sync(level), 0.375);
        assert_eq!(output.sync(level), 0.0);
    }

    #[test]
    fn changes_ramp_in_lockstep_and_mute_survives_decoder_restart() {
        let output = Output::new();
        let mut gain = output.gain();
        output.sync(command(50, true));
        let mut frame = [1.0; 4];
        gain.apply(&mut frame, 2);
        assert_eq!(frame, [0.75, 0.75, 0.5, 0.5]);
        output.sync(command(0, false));
        gain.apply(&mut frame, 2);
        assert_eq!(frame, [0.0; 4]);
        let mut next = output.gain();
        frame.fill(1.0);
        next.apply(&mut frame, 2);
        assert_eq!(frame, [0.0; 4]);
        output.sync(command(70, true));
        frame.fill(1.0);
        next.apply(&mut [], 2);
        next.apply(&mut frame, 2);
        assert_eq!(frame, [0.35, 0.35, 0.7, 0.7]);
    }
}
