//! `ClockModel` (the per-device clock line: skew in ppm, residuals) and `SameClockCheck`, the one-sided same-clock bound.

use super::*;

/// Clock model behind a probe series: OLS of `offset_s` against window centre. Diagnostic only: `A` still interpolates between windows; the fit gives the rate and flags a step or slewing clock.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClockModel {
    pub n: usize,
    /// Host seconds between first and last window centre.
    pub span_s: f64,
    /// Device clock rate relative to the host's, ppm; positive when the device runs fast.
    pub skew_ppm: f64,
    /// RMS distance of the windows from the line, ms.
    pub residual_rms_ms: f64,
    /// Window farthest from the line, ms.
    pub residual_max_ms: f64,
}

impl ClockModel {
    /// `None` below three windows, where a rate is not a measurement.
    #[must_use]
    pub fn fit(series: &OffsetSeries) -> Option<Self> {
        let w = &series.windows;
        if w.len() < 3 {
            return None;
        }
        let centre = |x: &OffsetWindow| (x.host_s_start + x.host_s_end) / 2.0;
        let t0 = centre(&w[0]);
        #[allow(clippy::cast_precision_loss)]
        let n = w.len() as f64;
        let xs: Vec<f64> = w.iter().map(|x| centre(x) - t0).collect();
        let ys: Vec<f64> = w.iter().map(|x| x.offset_s).collect();
        let mx = xs.iter().sum::<f64>() / n;
        let my = ys.iter().sum::<f64>() / n;
        let sxx: f64 = xs.iter().map(|x| (x - mx).powi(2)).sum();
        if sxx <= 0.0 {
            return None;
        }
        let sxy: f64 = xs.iter().zip(&ys).map(|(x, y)| (x - mx) * (y - my)).sum();
        let slope = sxy / sxx;
        let intercept = my - slope * mx;
        let residuals: Vec<f64> = xs.iter().zip(&ys).map(|(x, y)| (y - (intercept + slope * x)) * 1000.0).collect();
        Some(Self {
            n: w.len(),
            span_s: xs[xs.len() - 1] - xs[0],
            skew_ppm: slope * 1e6,
            residual_rms_ms: (residuals.iter().map(|r| r * r).sum::<f64>() / n).sqrt(),
            residual_max_ms: residuals.iter().fold(0.0, |m, r| m.max(r.abs())),
        })
    }
}

/// The one internal check on the clock the data stamps are on.
///
/// The probe reads the device wall clock; Sender Reports claim the same clock. If they were two clocks (`c = stamp clock - probe clock`), one-way data bounds `c` from one side only: under the probe offset every SR transit and every sample's `A` must be non-negative, and each that is not says `c` is at least that far positive (`stamp_clock_behind_probe_at_most_ms`). How far ahead the stamp clock might read no recording can say: that is the latency bench's.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SameClockCheck {
    /// `min(min A, min SR transit)`, ms. Positive: consistent with one clock. Negative: the stamp clock reads at least that far ahead, or the probe is wrong; flagged past [`SAME_CLOCK_TOLERANCE_MS`].
    pub stamp_clock_behind_probe_at_most_ms: f64,
    /// Smallest `A` over the gaze rows, ms.
    pub min_a_ms: f64,
    /// Smallest Sender Report transit under the probe offset, ms; `None` without clock pairs.
    pub min_sender_report_transit_ms: Option<f64>,
}

/// One window: `(start_s, end_s, points)`.
pub(super) type Window = (f64, f64, Vec<(f64, f64)>);

/// Split `(host_s, value)` points, sorted by `host_s`, into fixed windows from the first point; empty windows are skipped.
pub(super) fn window_chunks(points: &[(f64, f64)], window_s: f64) -> Vec<Window> {
    let mut out = Vec::new();
    let Some(&(t0, _)) = points.first() else { return out };
    let mut start = t0;
    let mut chunk: Vec<(f64, f64)> = Vec::new();
    for &(t, v) in points {
        while t >= start + window_s {
            if !chunk.is_empty() {
                out.push((start, start + window_s, std::mem::take(&mut chunk)));
            }
            start += window_s;
        }
        chunk.push((t, v));
    }
    if !chunk.is_empty() {
        out.push((start, start + window_s, chunk));
    }
    out
}
