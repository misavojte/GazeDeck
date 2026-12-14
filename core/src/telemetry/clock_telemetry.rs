//! `ClockPairRecord`, `TimeEchoSample`, `ProbeReading`, `ProbeOffsetCell`: the clock provenance a device accumulates.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde::Serialize;

use crate::clock::rtp_clock::ClockPair;

/// One [`ClockPair`] with the media it came from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockPairRecord {
    pub stream: &'static str,
    pub media: usize,
    pub pair: ClockPair,
}

/// Cap on retained clock pairs per device: ~9 h for two media at one report/s (65 536 × 32 B ≈ 2 MB).
pub const MAX_CLOCK_PAIRS: usize = 65_536;

/// Cap on retained probe batch summaries per device: one per 5 s ([`ProbeCadence::DEFAULT`]) is ~22 h.
pub const MAX_TIME_ECHO_SAMPLES: usize = 16_384;

/// Cap on raw probe exchanges per device: ~9 h at the default cadence (65 536 × 32 B ≈ 2 MB); overflow evicts the oldest and counts (`integrity.clock_probe_dropped`).
pub const MAX_PROBE_EXCHANGES: usize = 65_536;

/// One batch from a tracker's two-way clock probe as device − host. Aggregation is the engine's, the protocol a vendor's. Footer block `time_echo`; `analysis::delivery` rests `A` on it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimeEchoSample {
    /// Host wall clock at batch completion, Unix s.
    pub host_s: f64,
    /// Device − host, ms, from the smallest-RTT exchange.
    pub offset_ms_min_rtt: f64,
    /// Median over the batch: robust to slow exchanges, biased by persistent asymmetric queueing.
    pub offset_ms_median: f64,
    /// Smallest round trip, ms; half bounds the `offset_ms_min_rtt` error under symmetric delay.
    pub rtt_ms_min: f64,
    pub n: u32,
    /// Footer `time_echo.method`: device stamp quantised to ms (Neon Time Echo) or read to µs (G3 REST); a reader of `A` needs it.
    pub method: &'static str,
}

impl TimeEchoSample {
    /// Aggregate `(rtt_ms, device − host ms)` exchanges: smallest RTT is the estimate (NTP, Paxson), median a robustness check; `None` when none completed.
    #[must_use]
    pub fn from_exchanges(method: &'static str, results: &[(f64, f64)]) -> Option<Self> {
        if results.is_empty() {
            return None;
        }
        let (rtt_ms_min, offset_ms_min_rtt) = results
            .iter()
            .copied()
            .fold((f64::INFINITY, 0.0), |best, (rtt, off)| if rtt < best.0 { (rtt, off) } else { best });
        let mut offsets: Vec<f64> = results.iter().map(|&(_, off)| off).collect();
        offsets.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let n = offsets.len();
        let offset_ms_median =
            if n % 2 == 1 { offsets[n / 2] } else { (offsets[n / 2 - 1] + offsets[n / 2]) / 2.0 };
        #[allow(clippy::cast_possible_truncation)]
        let n = n as u32;
        Some(Self {
            host_s: crate::clock::host_wall_s(),
            offset_ms_min_rtt,
            offset_ms_median,
            rtt_ms_min,
            n,
            method,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ProbeReading {
    /// Device − host, seconds.
    pub offset_s: f64,
    /// Host wall clock at batch completion, Unix s; age is `host_wall_s() − host_s`.
    pub host_s: f64,
    /// Smallest round trip, ms.
    pub rtt_ms: f64,
}

/// Newest probe reading, shared by the probe task (store per batch) and the gaze task (load per burst): three relaxed atomics, no lock on the per-sample path. Same estimate as offline analysis.
///
/// Words are stored separately, so a racing reader may pair one batch's offset with the next's stamp: harmless (seconds apart, ns drift), cheaper than a lock at 200 Hz.
#[derive(Debug, Default)]
pub struct ProbeOffsetCell {
    pub(super) offset_bits: AtomicU64,
    pub(super) host_s_bits: AtomicU64,
    pub(super) rtt_ms_bits: AtomicU64,
    pub(super) set: AtomicBool,
}

impl ProbeOffsetCell {
    pub fn store(&self, sample: &TimeEchoSample) {
        self.offset_bits.store((sample.offset_ms_min_rtt / 1000.0).to_bits(), Ordering::Relaxed);
        self.host_s_bits.store(sample.host_s.to_bits(), Ordering::Relaxed);
        self.rtt_ms_bits.store(sample.rtt_ms_min.to_bits(), Ordering::Relaxed);
        self.set.store(true, Ordering::Release);
    }

    /// The newest batch; `None` until the first one lands.
    #[must_use]
    pub fn load(&self) -> Option<ProbeReading> {
        if !self.set.load(Ordering::Acquire) {
            return None;
        }
        Some(ProbeReading {
            offset_s: f64::from_bits(self.offset_bits.load(Ordering::Relaxed)),
            host_s: f64::from_bits(self.host_s_bits.load(Ordering::Relaxed)),
            rtt_ms: f64::from_bits(self.rtt_ms_bits.load(Ordering::Relaxed)),
        })
    }
}
