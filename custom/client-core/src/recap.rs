//! One observation per drained HUD window. No host or route identifiers enter a report.

mod archive;
#[cfg(test)]
mod tests;

pub use archive::{Archive, Export, KEEP};
pub use punktfunk_core::hud::{RateCut, StatsSnapshot};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// One day at the normal cadence. Longer recordings merge adjacent windows in place.
const LIMIT: usize = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Event {
    Latency = 1,
    Loss = 2,
    Scale = 4,
    LossCut = 8,
    RepairCut = 16,
    DecodeCut = 32,
    EncodeCut = 64,
    DelayCut = 128,
    Interrupted = 256,
    Stall = 512,
}

impl Event {
    pub const ALL: [Self; 10] = [
        Self::Latency,
        Self::Loss,
        Self::Scale,
        Self::LossCut,
        Self::RepairCut,
        Self::DecodeCut,
        Self::EncodeCut,
        Self::DelayCut,
        Self::Interrupted,
        Self::Stall,
    ];

    fn cut(reason: RateCut) -> Self {
        match reason {
            RateCut::Loss => Self::LossCut,
            RateCut::Repairs => Self::RepairCut,
            RateCut::Decoder => Self::DecodeCut,
            RateCut::Encoder => Self::EncodeCut,
            RateCut::Delay => Self::DelayCut,
        }
    }

    fn column(self) -> &'static str {
        match self {
            Self::Latency => "latency_spike",
            Self::Loss => "loss_spike",
            Self::Scale => "scale_drop",
            Self::LossCut => "rate_cut_loss",
            Self::RepairCut => "rate_cut_repairs",
            Self::DecodeCut => "rate_cut_decoder",
            Self::EncodeCut => "rate_cut_encoder",
            Self::DelayCut => "rate_cut_delay",
            Self::Interrupted => "stream_interrupted",
            Self::Stall => "video_stalled",
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Reading {
    pub mbps: f32,
    pub target_kbps: u32,
    pub rtt_ms: f32,
    pub fps: u32,
    pub loss_pct: f32,
    pub fec_repaired: u32,
    pub decode_ms: f32,
    pub scale_pct: u8,
    pub cut: Option<RateCut>,
    pub no_output: bool,
}

impl Reading {
    /// A missing output counter leaves stalls unknown. A missing picture width leaves scale unknown.
    pub fn from_hud(snap: &StatsSnapshot, decoded_width: Option<u32>) -> Option<Self> {
        if snap.window_ms == 0 {
            return None;
        }
        let scale = decoded_width
            .filter(|w| *w > 0 && snap.width > 0)
            .map_or(0, |w| {
                ((u64::from(w) * 100 + u64::from(snap.width) / 2) / u64::from(snap.width))
                    .clamp(50, 100) as u8
            });
        Some(Self {
            mbps: snap.mbps() as f32,
            rtt_ms: snap.rtt_us.unwrap_or(0) as f32 / 1_000.0,
            fps: snap
                .presented_fps()
                .or_else(|| snap.decoded_fps())
                .unwrap_or_else(|| snap.received_fps())
                .round() as u32,
            loss_pct: snap.lost_pct() as f32,
            fec_repaired: snap.fec,
            decode_ms: snap.decode.p50_us as f32 / 1_000.0,
            scale_pct: scale,
            target_kbps: snap.target_kbps,
            cut: snap.rate_cut,
            no_output: snap.received > 0 && snap.presented.or(snap.decoded) == Some(0),
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sample {
    pub elapsed_ms: u32,
    pub kbps: u32,
    pub target_kbps: u32,
    pub rtt_us: u32,
    pub fps: u16,
    pub loss_bp: u16,
    pub fec_repaired: u32,
    pub decode_tenths_ms: u16,
    pub scale_pct: u8,
    flags: u16,
}

impl Sample {
    pub fn events(self) -> impl Iterator<Item = Event> {
        Event::ALL
            .into_iter()
            .filter(move |e| self.flags & *e as u16 != 0)
    }

    fn new(elapsed: Duration, r: Reading) -> Self {
        Self {
            elapsed_ms: elapsed.as_millis().min(u32::MAX as u128) as u32,
            kbps: (r.mbps * 1_000.0).round() as u32,
            target_kbps: r.target_kbps,
            rtt_us: (r.rtt_ms * 1_000.0).round() as u32,
            fps: r.fps.min(u16::MAX as u32) as u16,
            loss_bp: (r.loss_pct.clamp(0.0, 100.0) * 100.0).round() as u16,
            fec_repaired: r.fec_repaired,
            decode_tenths_ms: (r.decode_ms * 10.0).round() as u16,
            scale_pct: r.scale_pct.min(100),
            flags: 0,
        }
    }

    // Preserve the worst latency, loss and scale. Repairs count shards across both windows.
    fn merge(self, other: Self) -> Self {
        Self {
            kbps: self.kbps.midpoint(other.kbps),
            fps: self.fps.midpoint(other.fps),
            rtt_us: self.rtt_us.max(other.rtt_us),
            loss_bp: self.loss_bp.max(other.loss_bp),
            fec_repaired: self.fec_repaired.saturating_add(other.fec_repaired),
            decode_tenths_ms: self.decode_tenths_ms.max(other.decode_tenths_ms),
            scale_pct: match (self.scale_pct, other.scale_pct) {
                (a, 0) | (0, a) => a,
                (a, b) => a.min(b),
            },
            flags: self.flags | other.flags,
            ..other
        }
    }
}

#[derive(Default)]
struct Detector {
    normal_rtt_us: u32,
    lagging: bool,
    losing: bool,
    stalled_windows: u8,
    last: Option<Sample>,
    last_cut: Option<(RateCut, u32)>,
}

impl Detector {
    fn check(&mut self, row: &mut Sample, reading: Reading) {
        if self
            .last
            .is_some_and(|last| row.elapsed_ms.saturating_sub(last.elapsed_ms) > 5_000)
        {
            *self = Self::default();
        }
        // One delayed frame can cross a window boundary. Two windows with arrivals
        // and no output mark a stall once, even when the link keeps delivering.
        if reading.no_output {
            self.stalled_windows = self.stalled_windows.saturating_add(1);
            if self.stalled_windows == 2 {
                row.flags |= Event::Stall as u16;
            }
        } else {
            self.stalled_windows = 0;
        }
        let rtt = row.rtt_us;
        if rtt != 0 {
            if self.normal_rtt_us == 0 {
                self.normal_rtt_us = rtt;
            }
            // Allow normal WAN variation. A spike must exceed both 30 ms and half the baseline.
            let delta = rtt.saturating_sub(self.normal_rtt_us);
            let threshold = (self.normal_rtt_us / 2).max(30_000);
            if !self.lagging && delta >= threshold {
                row.flags |= Event::Latency as u16;
                self.lagging = true;
            } else if delta < threshold / 2 {
                self.lagging = false;
            }
            let old = self.normal_rtt_us as u64;
            self.normal_rtt_us = ((7 * old + u64::from(rtt).min(old * 2)) / 8) as u32;
        }
        // Hysteresis groups sustained loss into a single event.
        if !self.losing && row.loss_bp >= 200 {
            row.flags |= Event::Loss as u16;
            self.losing = true;
        } else if row.loss_bp < 100 {
            self.losing = false;
        }
        if let Some(last) = self.last {
            if row.scale_pct > 0 && last.scale_pct.saturating_sub(row.scale_pct) >= 3 {
                row.flags |= Event::Scale as u16;
            }
            if let Some(cut) = reading.cut {
                if row.target_kbps > 0
                    && row.target_kbps < last.target_kbps
                    && self.last_cut.is_none_or(|(prev, ms)| {
                        prev != cut || row.elapsed_ms.saturating_sub(ms) >= 5_000
                    })
                {
                    row.flags |= Event::cut(cut) as u16;
                    self.last_cut = Some((cut, row.elapsed_ms));
                }
            }
        }
        self.last = Some(*row);
    }
}

#[derive(Default)]
pub struct Report {
    started_ms: u64,
    rows: Vec<Sample>,
    events: Vec<usize>,
    rate_sum: u64,
    observations: u64,
}

impl Report {
    pub fn started_ms(&self) -> u64 {
        self.started_ms
    }
    pub fn samples(&self) -> &[Sample] {
        &self.rows
    }
    pub fn event_rows(&self) -> &[usize] {
        &self.events
    }
    pub fn grouped(&self) -> bool {
        self.observations > self.rows.len() as u64
    }

    pub fn mean_kbps(&self) -> u32 {
        (self.rate_sum / self.observations.max(1)) as u32
    }

    fn push(&mut self, row: Sample) {
        self.rate_sum += u64::from(row.kbps);
        self.observations += 1;
        if self.rows.len() == LIMIT {
            self.events.clear();
            for i in 0..LIMIT / 2 {
                let joined = self.rows[2 * i].merge(self.rows[2 * i + 1]);
                self.rows[i] = joined;
                if joined.flags != 0 {
                    self.events.push(i);
                }
            }
            self.rows.truncate(LIMIT / 2);
        }
        if row.flags != 0 {
            self.events.push(self.rows.len());
        }
        self.rows.push(row);
    }
}

pub struct Recorder {
    started: Instant,
    detector: Detector,
    report: Report,
}

impl Recorder {
    pub fn start() -> Self {
        // A rapid restart can share the wall clock tick used for the previous filename.
        static LAST_START: AtomicU64 = AtomicU64::new(0);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let next = |last: u64| now.max(last.saturating_add(1));
        let last = LAST_START
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |last| {
                Some(next(last))
            })
            .unwrap();
        let started_ms = next(last);
        Self {
            started: Instant::now(),
            detector: Detector::default(),
            report: Report {
                started_ms,
                ..Default::default()
            },
        }
    }

    pub fn observe(&mut self, reading: Reading) {
        self.record(self.started.elapsed(), reading);
    }

    fn record(&mut self, elapsed: Duration, reading: Reading) {
        let mut row = Sample::new(elapsed, reading);
        self.detector.check(&mut row, reading);
        self.report.push(row);
    }

    /// Mark the final measurement before a retry or an unexpected end. Repeated
    /// dial failures share that window until a new picture arrives.
    pub fn interrupted(&mut self) {
        self.detector = Detector::default();
        let len = self.report.rows.len();
        if let Some(row) = self.report.rows.last_mut() {
            if row.flags == 0 {
                self.report.events.push(len - 1);
            }
            row.flags |= Event::Interrupted as u16;
        }
    }

    pub fn report(&self) -> &Report {
        &self.report
    }

    pub fn finish(self) -> Option<Report> {
        (!self.report.rows.is_empty()).then_some(self.report)
    }
}
