//! `GazeRate`: a gaze stream's realised sampling rate from its device timestamps, and the I2MC schedule it snaps to. The one estimator for loss, the classifier's time grid and offline row typing.

/// Sampling frequencies I2MC has known-good schedules for (`from_plane_gaze`'s `knownFreqs`); the realised rate snaps to the nearest.
const KNOWN_FREQS: [f64; 6] = [30.0, 50.0, 60.0, 90.0, 120.0, 200.0];

/// Snap when no rate is measured (fewer than two rows with a positive step): the reference's default.
const FALLBACK_CLASSIFIER_HZ: f64 = 200.0;

/// A step over this many intervals is a hole (rows missing), not jitter.
const HOLE_FACTOR: f64 = 1.5;

/// Realised rate of one stream, computed once per caller (validation episode, offline device) and passed to everything that needs an interval.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GazeRate {
    /// 1 / mean of positive steps <= 1.5 x lower-quartile positive step: the quartile only gates out holes (bimodal jitter keeps the nominal rate), duplicate or reordered stamps (step <= 0) are not intervals. Not the median: single-sample loss over a third of rows makes most steps two intervals (35 % gives 0.35 N double steps vs 0.30 N single); the quartile holds to 43 %. `None`: no positive step.
    pub hz: Option<f64>,
    /// `hz` snapped to [`KNOWN_FREQS`], else 200: I2MC's window, step and downsample schedule.
    pub classifier_hz: f64,
}

impl GazeRate {
    /// Rate of device timestamps (seconds), any order; non-finite stamps skipped.
    #[must_use]
    pub fn of(ts: impl IntoIterator<Item = f64>) -> Self {
        let mut t: Vec<f64> = ts.into_iter().filter(|x| x.is_finite()).collect();
        t.sort_by(f64::total_cmp);
        let mut steps: Vec<f64> = t.windows(2).map(|w| w[1] - w[0]).filter(|d| *d > 0.0).collect();
        if steps.is_empty() {
            return Self { hz: None, classifier_hz: FALLBACK_CLASSIFIER_HZ };
        }
        steps.sort_by(f64::total_cmp);
        let quartile = steps[(steps.len() - 1) / 4];
        // Relative slack: a step of exactly 1.5 quartiles read back from summed float stamps.
        let gate = HOLE_FACTOR * quartile * (1.0 + 1e-9);
        let (sum, n) = steps.iter().filter(|d| **d <= gate).fold((0.0, 0usize), |(s, n), d| (s + d, n + 1));
        #[allow(clippy::cast_precision_loss)]
        let hz = n as f64 / sum;
        Self { hz: Some(hz), classifier_hz: snap(hz) }
    }

    /// Rate of classifier input rows.
    #[must_use]
    pub fn of_samples(samples: &[super::GazeSampleMm]) -> Self {
        Self::of(samples.iter().map(|s| s.device_ts.secs()))
    }

    /// Nominal interval, seconds; 0 without a rate.
    #[must_use]
    pub fn interval_s(&self) -> f64 {
        self.hz.map_or(0.0, |h| 1.0 / h)
    }

    /// A step of `gap_s` leaves rows missing: over 1.5 intervals. Never without a rate.
    #[must_use]
    pub fn is_hole(&self, gap_s: f64) -> bool {
        self.hz.is_some() && gap_s > HOLE_FACTOR * self.interval_s()
    }

    /// [`Self::expected_samples`] of a stream's stamps, any order: span over finite stamps (max - min), `received` counts every stamp, so the result never drops below the row count.
    #[must_use]
    pub fn expected_over(&self, ts: impl IntoIterator<Item = f64>) -> usize {
        let (mut lo, mut hi, mut n) = (f64::INFINITY, f64::NEG_INFINITY, 0usize);
        for t in ts {
            n += 1;
            if t.is_finite() {
                lo = lo.min(t);
                hi = hi.max(t);
            }
        }
        self.expected_samples(if hi >= lo { hi - lo } else { 0.0 }, n)
    }

    /// Rows the device-time grid holds over `span_s` (first to last received row): `round(span x hz) + 1`, never below `received`; `received` without a rate.
    #[must_use]
    pub fn expected_samples(&self, span_s: f64, received: usize) -> usize {
        match self.hz {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            Some(hz) if received > 0 && span_s.is_finite() && span_s >= 0.0 => received.max((span_s * hz).round() as usize + 1),
            _ => received,
        }
    }
}

/// Nearest known frequency to the rounded rate (`from_plane_gaze`: `round(1000 / dt)`).
fn snap(hz: f64) -> f64 {
    let rec = hz.round();
    let mut best = KNOWN_FREQS[0];
    for &f in &KNOWN_FREQS {
        if (f - rec).abs() < (best - rec).abs() {
            best = f;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamps(steps: impl IntoIterator<Item = f64>) -> Vec<f64> {
        let mut t = vec![1000.0];
        for d in steps {
            t.push(t[t.len() - 1] + d);
        }
        t
    }

    #[test]
    fn bimodal_jitter_keeps_the_nominal_rate() {
        // 51 of every 100 steps 4 ms, 49 steps 6 ms: the quartile is 4 ms, the gate admits the 6 ms steps.
        let steps = (0..1000).map(|i| if i % 100 < 51 { 0.004 } else { 0.006 });
        let r = GazeRate::of(stamps(steps));
        let hz = r.hz.expect("rate");
        assert!((hz - 200.0).abs() <= 1.0, "{hz}");
        assert_eq!(r.classifier_hz, 200.0);
    }

    #[test]
    fn holes_and_duplicates_are_not_intervals() {
        // 1 % duplicate stamps and 5 % single-sample holes at 200 Hz.
        let steps = (0..2000).map(|i| match i % 100 {
            0 => 0.0,
            1..=5 => 0.010,
            _ => 0.005,
        });
        let r = GazeRate::of(stamps(steps));
        assert!((r.hz.expect("rate") - 200.0).abs() < 1e-6);
        assert!((r.interval_s() - 0.005).abs() < 1e-12);
        assert!(r.is_hole(0.010));
        assert!(!r.is_hole(0.007));
    }

    #[test]
    fn known_rates_snap_to_the_reference_schedule() {
        for (dt, want) in [(1.0 / 200.0, 200.0), (1.0 / 95.0, 90.0), (1.0 / 55.0, 50.0), (1.0 / 33.0, 30.0), (1.0 / 100.0, 90.0)] {
            assert_eq!(GazeRate::of(stamps(std::iter::repeat_n(dt, 50))).classifier_hz, want, "{dt}");
        }
    }

    #[test]
    fn fewer_than_two_rows_have_no_rate() {
        for t in [vec![], vec![5.0], vec![5.0, 5.0]] {
            let r = GazeRate::of(t.clone());
            assert_eq!(r.hz, None);
            assert_eq!(r.classifier_hz, 200.0);
            assert_eq!(r.interval_s(), 0.0);
            assert!(!r.is_hole(1.0));
            assert_eq!(r.expected_samples(0.0, t.len()), t.len());
        }
    }

    #[test]
    fn expected_samples_count_the_grid_and_never_drop_below_received() {
        let r = GazeRate { hz: Some(200.0), classifier_hz: 200.0 };
        assert_eq!(r.expected_samples(0.25, 41), 51);
        assert_eq!(r.expected_samples(0.25, 60), 60);
        assert_eq!(r.expected_samples(0.0, 0), 0);
    }

    /// Unsorted stamps with a NaN: span over the finite ones, every stamp counted, never below the row count; no rate: the row count.
    #[test]
    fn expected_over_counts_every_row_and_spans_the_finite_ones() {
        let ts = [0.10, 0.0, f64::NAN, 0.25, 0.05];
        let r = GazeRate { hz: Some(200.0), classifier_hz: 200.0 };
        assert_eq!(r.expected_over(ts), r.expected_samples(0.25, 5));
        assert_eq!(r.expected_over(ts), 51);
        let sparse = GazeRate { hz: Some(2.0), classifier_hz: 30.0 };
        assert!(sparse.expected_over(ts) >= ts.len(), "{}", sparse.expected_over(ts));
        let none = GazeRate { hz: None, classifier_hz: 200.0 };
        assert_eq!(none.expected_over(ts), 5);
        assert_eq!(none.expected_over([f64::NAN, f64::NAN]), 2);
    }
}
