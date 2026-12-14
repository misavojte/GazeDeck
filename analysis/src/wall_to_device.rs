//! `WallToDevice`: host wall time carried onto a device's clock, for the journal's stamps.
//!
//! The offline use of host time in alignment: placing operator events (host stamped by design) on the device's gaze and video, for export (`coding.tsv`, scene lag) and fixations (`Validation n` windows) alike. Clock rule 3: the offset rests on the two-way probe (`clock_probe.jsonl.zst`) via `OffsetSeries::from_probe_rows` (smallest round trip per 10 s window, linear between, flat beyond the ends), error at most half that round trip. Without a trusted probe it falls back to the gaze rows' `(wall_ts, device_ts)` pairs; `wall_ts` is recorded after network and pipeline, so that places events early by the gaze delivery delay: measured p50 75 ms (p5 47, p95 85) in one session, p50 19 ms (p95 77) in another, up to about two frames at 30 Hz.
//!
//! The probe is distrusted where the data contradict it: for the whole device when some gaze row would arrive before it was captured (the one-sided `same_clock` test: a probe reading behind the stamp clock by more than the smallest gaze transit plus max(2 ms, half the bracketing windows' round trip), the probe's own error bound there; blind to a probe reading ahead, and to smaller errors either way), and per span when an offset window next to a bound steps past [`PROBE_RESIDUAL_FLAG_MS`] (linear interpolation would smear the step over up to 10 s).

use serde::{Deserialize, Serialize};

use crate::delivery::{OffsetSeries, PROBE_RESIDUAL_FLAG_MS, PROBE_WINDOW_S, SAME_CLOCK_TOLERANCE_MS, SKEW_FLAG_PPM};
use gazedeck_core::recording_format::Enveloped;
use gazedeck_core::recording_format::{ClockProbeRow, GazeRow};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WallClockSource {
    /// The two-way clock probe.
    TwoWayProbe,
    /// The gaze rows' arrival times: late by the delivery delay.
    GazeArrival,
}

/// The clock that placed every non-empty `host_s` of one device's `gaze.csv`. Probe placement holds to half its round trip inside the probe's span; before its first window and past its last the offset is held flat, so crystal drift goes uncorrected there (about 11 to 22 ms over 40 min).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostClock {
    /// Every row through the probe.
    TwoWayProbe,
    /// The probe, rows near a probe step left empty: gaze arrival would place them late by the delivery delay.
    TwoWayProbePartial,
    /// Every row through gaze arrival: no trusted probe.
    GazeArrival,
}

/// How one device's `gaze.csv` `host_s` was written: a join on `host_s` drops `empty_rows` of `rows`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HostPlacement {
    pub clock: HostClock,
    pub rows: usize,
    /// Every row whose `host_s` cell is empty: near a probe step or across a flagged probe silence, or unplaceable (non-finite `wall_ts`, no arrival pair).
    pub empty_rows: usize,
    /// Of `empty_rows`, those left empty beside a holding probe's flagged pair; alone these make the device partial.
    pub step_rows: usize,
    /// [`WallToDevice::probe_starts_late_s`]: `host_s` before it holds the first offset.
    pub probe_starts_late_s: Option<f64>,
    /// [`WallToDevice::probe_stops_early_s`]: `host_s` after it holds the last offset.
    pub probe_stops_early_s: Option<f64>,
}

impl HostPlacement {
    #[must_use]
    pub fn of(rows: usize, empty_rows: usize, step_rows: usize, clock: &WallToDevice) -> Self {
        let source = match clock.source() {
            WallClockSource::GazeArrival => HostClock::GazeArrival,
            WallClockSource::TwoWayProbe if step_rows > 0 => HostClock::TwoWayProbePartial,
            WallClockSource::TwoWayProbe => HostClock::TwoWayProbe,
        };
        Self { clock: source, rows, empty_rows, step_rows, probe_starts_late_s: clock.probe_starts_late_s(), probe_stops_early_s: clock.probe_stops_early_s() }
    }
}

/// Adjacent probe windows whose offset moves past [`PROBE_RESIDUAL_FLAG_MS`] with a gaze arrival in their zone, by what could explain the move.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ProbeJumps {
    /// Longest silence between such a pair whose move fits drift under [`SKEW_FLAG_PPM`], seconds on the 10 s window grid (true silence up to 20 s longer, so the drift bound is slightly tight and borderline moves read as a step, the safer side): drift and a step cannot be told apart.
    pub silence_s: Option<f64>,
    /// Some pair's move exceeds what drift could do across its silence: a clock step.
    pub step: bool,
}

pub struct WallToDevice {
    /// The probe series, `None` when absent, empty or contradicted by the gaze rows.
    probe: Option<OffsetSeries>,
    probe_contradicted: bool,
    /// `(wall_ts, wall_ts - device_ts)`, sorted by wall time.
    arrival: Vec<(f64, f64)>,
}

impl WallToDevice {
    /// The probe when it holds an exchange passing the live guard and no gaze row arrives before capture under it; the gaze rows always, for fallback.
    #[must_use]
    pub fn new(probe: &[ClockProbeRow], gazes: &[Enveloped<GazeRow>]) -> Self {
        let mut arrival: Vec<(f64, f64)> = gazes
            .iter()
            .map(|g| (g.wall_ts, g.wall_ts - g.row.device_ts.secs()))
            .filter(|(w, o)| w.is_finite() && o.is_finite())
            .collect();
        arrival.sort_by(|a, b| a.0.total_cmp(&b.0));
        let series = OffsetSeries::from_probe_rows(probe, PROBE_WINDOW_S);
        // Arrival minus capture on the host clock: `wall - (device - offset)`, `offset` device minus host.
        let contradicted = series.as_ref().is_some_and(|s| {
            arrival
                .iter()
                // Rows beside a step are left to the step rule: interpolation across it is no reading of either clock.
                .filter(|&&(w, _)| !steps_near(s, w))
                .filter_map(|&(w, a)| s.at(w).map(|o| (a + o, half_round_trip_at(s, w))))
                // Probe offset error is up to half its round trip: only a transit below that is a contradiction.
                .any(|(transit, half_rtt)| transit < -half_rtt.max(SAME_CLOCK_TOLERANCE_MS / 1000.0))
        });
        Self { probe: series.filter(|_| !contradicted), probe_contradicted: contradicted, arrival }
    }

    /// Seconds the trusted probe's last window ends before the last gaze arrival, when the gap exceeds [`PROBE_WINDOW_S`]: `host_s` past it holds the last offset, drift uncorrected.
    #[must_use]
    pub fn probe_stops_early_s(&self) -> Option<f64> {
        let end = self.probe.as_ref()?.windows.last()?.host_s_end;
        Some(self.arrival.last()?.0 - end).filter(|&gap| gap > PROBE_WINDOW_S)
    }

    /// Seconds the trusted probe's first window starts after the first gaze arrival, when the gap exceeds [`PROBE_WINDOW_S`]: `host_s` before it holds the first offset, drift uncorrected.
    #[must_use]
    pub fn probe_starts_late_s(&self) -> Option<f64> {
        let start = self.probe.as_ref()?.windows.first()?.host_s_start;
        Some(start - self.arrival.first()?.0).filter(|&gap| gap > PROBE_WINDOW_S)
    }

    /// Largest half smallest-round-trip over the trusted probe's windows, seconds: its offset error bound.
    #[must_use]
    pub fn probe_error_bound_s(&self) -> Option<f64> {
        self.probe.as_ref()?.windows.iter().map(|w| w.spread_s / 2.0).reduce(f64::max)
    }

    /// The trusted probe's flagged pairs whose `steps_near` zone holds a gaze arrival (the rows they leave empty), split into drift-fitting silences and steps.
    #[must_use]
    pub fn probe_jumps(&self) -> ProbeJumps {
        let mut jumps = ProbeJumps::default();
        let Some(series) = &self.probe else { return jumps };
        let w = &series.windows;
        let centre = |i: usize| (w[i].host_s_start + w[i].host_s_end) / 2.0;
        for k in 0..w.len().saturating_sub(1) {
            let moved = (w[k + 1].offset_s - w[k].offset_s).abs();
            if moved <= PROBE_RESIDUAL_FLAG_MS / 1000.0 {
                continue;
            }
            let lo = if k == 0 { f64::NEG_INFINITY } else { centre(k - 1) };
            let hi = if k + 2 < w.len() { centre(k + 2) } else { f64::INFINITY };
            let first = self.arrival.partition_point(|p| p.0 < lo);
            if self.arrival.get(first).is_none_or(|p| p.0 >= hi) {
                continue;
            }
            let silence = w[k + 1].host_s_start - w[k].host_s_end;
            if moved <= silence * SKEW_FLAG_PPM * 1e-6 {
                jumps.silence_s = Some(jumps.silence_s.map_or(silence, |s: f64| s.max(silence)));
            } else {
                jumps.step = true;
            }
        }
        jumps
    }

    /// The clock the device's stamps are placed by where no step intervenes.
    #[must_use]
    pub fn source(&self) -> WallClockSource {
        if self.probe.is_some() {
            WallClockSource::TwoWayProbe
        } else {
            WallClockSource::GazeArrival
        }
    }

    /// A probe was recorded but some gaze row would arrive before capture under it: two clocks, or a wrong probe.
    #[must_use]
    pub fn probe_contradicted(&self) -> bool {
        self.probe_contradicted
    }

    /// Device time at host wall time `wall`, seconds, by the clock [`Self::source_at`] names; `None` with neither probe nor gaze rows.
    #[must_use]
    pub fn device_at(&self, wall: f64) -> Option<f64> {
        self.device_by(self.source_at(wall), wall)
    }

    /// `[start, end)` on device time with the one clock that placed both bounds: the probe unless it steps near either bound.
    #[must_use]
    pub fn span(&self, start: f64, end: f64) -> Option<(f64, f64, WallClockSource)> {
        let source = if self.source_at(start) == WallClockSource::GazeArrival || self.source_at(end) == WallClockSource::GazeArrival {
            WallClockSource::GazeArrival
        } else {
            WallClockSource::TwoWayProbe
        };
        Some((self.device_by(source, start)?, self.device_by(source, end)?, source))
    }

    /// Device time at `wall` by `source`; the probe stands in for absent gaze rows.
    #[must_use]
    pub fn device_by(&self, source: WallClockSource, wall: f64) -> Option<f64> {
        if !wall.is_finite() {
            return None;
        }
        match (&self.probe, source) {
            // `OffsetSeries` is device minus host.
            (Some(series), WallClockSource::TwoWayProbe) => series.at(wall).map(|offset| wall + offset),
            (Some(series), WallClockSource::GazeArrival) if self.arrival.is_empty() => series.at(wall).map(|offset| wall + offset),
            _ => gaze_arrival_offset(&self.arrival, wall).map(|offset| wall - offset),
        }
    }

    /// The clock that places `wall`: the probe unless absent, contradicted or stepping near `wall`.
    #[must_use]
    pub fn source_at(&self, wall: f64) -> WallClockSource {
        match &self.probe {
            Some(series) if !steps_near(series, wall) || self.arrival.is_empty() => WallClockSource::TwoWayProbe,
            _ => WallClockSource::GazeArrival,
        }
    }
}

/// An offset change past [`PROBE_RESIDUAL_FLAG_MS`] between adjacent windows around `wall`: the bracketing pair and one window either side, so a step inside the window holding `wall` counts too. A step between windows k and k+1 flags walls in `[centre(k-1), centre(k+2))`. Adjacent windows are compared whatever lies between them: drift across a long probe gap reads as a step, since inside the gap the two cannot be told apart.
fn steps_near(series: &OffsetSeries, wall: f64) -> bool {
    let w = &series.windows;
    if w.len() < 2 {
        return false;
    }
    let i = w.partition_point(|x| (x.host_s_start + x.host_s_end) / 2.0 <= wall);
    let lo = i.saturating_sub(2);
    let hi = (i + 1).min(w.len() - 1);
    (lo..hi).any(|k| (w[k + 1].offset_s - w[k].offset_s).abs() > PROBE_RESIDUAL_FLAG_MS / 1000.0)
}

/// Half the larger smallest-round-trip of the windows bracketing `wall` (the end window beyond the ends), as `OffsetSeries::at` brackets: the probe's offset error bound there. Private: Sender-Report series give `spread_s` another meaning.
fn half_round_trip_at(series: &OffsetSeries, wall: f64) -> f64 {
    let w = &series.windows;
    let i = w.partition_point(|x| (x.host_s_start + x.host_s_end) / 2.0 <= wall);
    let a = w.get(i.saturating_sub(1)).map_or(0.0, |x| x.spread_s);
    let b = w.get(i.min(w.len().saturating_sub(1))).map_or(0.0, |x| x.spread_s);
    a.max(b) / 2.0
}

/// Median offset of the rows within a second of `wall` (one row carries its own delivery jitter), else the nearest row's.
fn gaze_arrival_offset(pairs: &[(f64, f64)], wall: f64) -> Option<f64> {
    if pairs.is_empty() {
        return None;
    }
    let lo = pairs.partition_point(|p| p.0 < wall - 1.0);
    let hi = pairs.partition_point(|p| p.0 <= wall + 1.0);
    if hi > lo {
        let mut near: Vec<f64> = pairs[lo..hi].iter().map(|p| p.1).collect();
        near.sort_by(f64::total_cmp);
        return Some(near[near.len() / 2]);
    }
    let i = pairs.partition_point(|p| p.0 < wall).min(pairs.len() - 1);
    let j = i.saturating_sub(1);
    Some(if (pairs[j].0 - wall).abs() < (pairs[i].0 - wall).abs() { pairs[j].1 } else { pairs[i].1 })
}
