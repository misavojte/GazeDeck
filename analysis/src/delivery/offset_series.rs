//! `OffsetSeries` / `OffsetWindow` / `Percentiles`: the device-host offset over the session, two-way probe first, Sender-Report lower bound as history.

use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Percentiles {
    pub n: usize,
    pub min: f64,
    /// Arithmetic mean: the pose decomposition is a stacked bar and only means stack (segment p50s do not sum to the total's p50). `None` only for a report without it: absent, never 0, so no reader draws zeros.
    #[serde(default)]
    pub mean: Option<f64>,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

impl Percentiles {
    #[must_use]
    pub fn from_unsorted(mut v: Vec<f64>) -> Option<Self> {
        v.retain(|x| x.is_finite());
        if v.is_empty() {
            return None;
        }
        v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let rank = |p: f64| -> f64 {
            #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let r = ((p * v.len() as f64).ceil() as usize).clamp(1, v.len());
            v[r - 1]
        };
        #[allow(clippy::cast_precision_loss)]
        let mean = v.iter().sum::<f64>() / v.len() as f64;
        Some(Self {
            n: v.len(),
            min: v[0],
            mean: Some(mean),
            p50: rank(0.50),
            p95: rank(0.95),
            p99: rank(0.99),
            max: v[v.len() - 1],
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OffsetWindow {
    pub host_s_start: f64,
    pub host_s_end: f64,
    pub n: usize,
    /// Estimated offset, seconds: `other clock - host clock`.
    pub offset_s: f64,
    /// Sender Reports: `max - min` of the one-way delays in the window (the jitter the minimum cut through). Time Echo: the batch's smallest round trip, half of which bounds the error. Consumer-host: `min f + min r`.
    pub spread_s: f64,
}

pub(super) struct FooterProbe {
    pub(super) method: Option<String>,
    pub(super) batches: Vec<TimeEchoBatch>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct TimeEchoBatch {
    pub(super) host_s: f64,
    pub(super) offset_ms_min_rtt: f64,
    pub(super) rtt_ms_min: f64,
    pub(super) n: usize,
}

/// Piecewise-linear offset series: constant inside a window, interpolated between window centres, flat beyond the ends.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct OffsetSeries {
    pub estimator: String,
    pub window_s: f64,
    pub windows: Vec<OffsetWindow>,
}

impl OffsetSeries {
    /// Device-host from `(host_arrival_s, host_arrival_s - device_s)` points.
    pub(super) fn min_delay(points: &[(f64, f64)], window_s: f64, estimator: &str) -> Self {
        let mut windows = Vec::new();
        for (start, end, chunk) in window_chunks(points, window_s) {
            let min_d = chunk.iter().map(|&(_, d)| d).fold(f64::INFINITY, f64::min);
            let max_d = chunk.iter().map(|&(_, d)| d).fold(f64::NEG_INFINITY, f64::max);
            windows.push(OffsetWindow {
                host_s_start: start,
                host_s_end: end,
                n: chunk.len(),
                offset_s: -min_d,
                spread_s: max_d - min_d,
            });
        }
        Self { estimator: estimator.to_string(), window_s, windows }
    }

    /// Consumer-host from forward legs `(arr_H, f)` and return legs `(arr_H, r)` of the same echoes.
    pub(super) fn two_way(forward: &[(f64, f64)], back: &[(f64, f64)], window_s: f64) -> Self {
        let mut windows = Vec::new();
        let fw = window_chunks(forward, window_s);
        let bk = window_chunks(back, window_s);
        for ((start, end, f), (_, _, r)) in fw.into_iter().zip(bk) {
            let min_f = f.iter().map(|&(_, v)| v).fold(f64::INFINITY, f64::min);
            let min_r = r.iter().map(|&(_, v)| v).fold(f64::INFINITY, f64::min);
            windows.push(OffsetWindow {
                host_s_start: start,
                host_s_end: end,
                n: f.len(),
                offset_s: (min_f - min_r) / 2.0,
                spread_s: min_f + min_r,
            });
        }
        Self {
            estimator: "two-way minimum delay: (min forward − min return)/2, symmetric floors".into(),
            window_s,
            windows,
        }
    }

    /// Device-host from raw probe exchanges: the smallest-round-trip exchange per [`PROBE_WINDOW_S`] window, after the live summary's guard (`ClockProbeRow::offset`). `None` when none survives. `spread_s` is that round trip; half of it bounds the error.
    pub(crate) fn from_probe_rows(rows: &[ClockProbeRow], window_s: f64) -> Option<Self> {
        // (host time, rtt_ms, offset_s) sorted by host time; host time is the exchange midpoint, the instant the estimate refers to.
        let mut points: Vec<(f64, f64, f64)> = rows
            .iter()
            .filter_map(|r| {
                r.offset().map(|(rtt_ms, off_ms)| ((r.host_send_s + r.host_recv_s) / 2.0, rtt_ms, off_ms / 1000.0))
            })
            .filter(|p| p.0.is_finite() && p.2.is_finite())
            .collect();
        if points.is_empty() {
            return None;
        }
        points.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let windows = window_by(&points, |p| p.0, window_s)
            .into_iter()
            .map(|(start, end, chunk)| {
                let best = chunk
                    .iter()
                    .fold(chunk[0], |best, p| if p.1 < best.1 { *p } else { best });
                OffsetWindow {
                    host_s_start: start,
                    host_s_end: end,
                    n: chunk.len(),
                    offset_s: best.2,
                    spread_s: best.1 / 1000.0,
                }
            })
            .collect();
        Some(Self { estimator: PROBE_RAW_ESTIMATOR.into(), window_s, windows })
    }

    /// Device-host from the footer batch summaries, the fallback when the raw sidecar holds no exchange: one zero-width window per batch at completion time (crystal drift under 1 ms between batches, 9 ppm measured).
    pub(super) fn from_time_echo(batches: &[TimeEchoBatch]) -> Self {
        let mut sorted: Vec<&TimeEchoBatch> = batches.iter().collect();
        sorted.sort_by(|a, b| a.host_s.partial_cmp(&b.host_s).unwrap_or(std::cmp::Ordering::Equal));
        Self {
            estimator: PROBE_BATCH_ESTIMATOR.into(),
            window_s: 0.0,
            windows: sorted
                .into_iter()
                .map(|b| OffsetWindow {
                    host_s_start: b.host_s,
                    host_s_end: b.host_s,
                    n: b.n,
                    offset_s: b.offset_ms_min_rtt / 1000.0,
                    spread_s: b.rtt_ms_min / 1000.0,
                })
                .collect(),
        }
    }

    #[must_use]
    pub fn at(&self, host_s: f64) -> Option<f64> {
        let w = &self.windows;
        if w.is_empty() {
            return None;
        }
        let centre = |x: &OffsetWindow| (x.host_s_start + x.host_s_end) / 2.0;
        if host_s <= centre(&w[0]) {
            return Some(w[0].offset_s);
        }
        if host_s >= centre(&w[w.len() - 1]) {
            return Some(w[w.len() - 1].offset_s);
        }
        let i = w.partition_point(|x| centre(x) <= host_s);
        let (a, b) = (&w[i - 1], &w[i]);
        let span = centre(b) - centre(a);
        if span <= 0.0 {
            return Some(a.offset_s);
        }
        let t = (host_s - centre(a)) / span;
        Some(a.offset_s + t * (b.offset_s - a.offset_s))
    }

    #[must_use]
    pub fn largest_step_s(&self) -> Option<f64> {
        self.windows
            .windows(2)
            .map(|p| (p[1].offset_s - p[0].offset_s).abs())
            .fold(None, |acc: Option<f64>, x| Some(acc.map_or(x, |a| a.max(x))))
    }
}

/// Split sorted items into fixed windows from the first item's key; empty windows are skipped.
pub(super) fn window_by<T>(items: &[T], key: impl Fn(&T) -> f64, window_s: f64) -> Vec<(f64, f64, &[T])> {
    let mut out = Vec::new();
    let Some(first) = items.first() else { return out };
    let mut start = key(first);
    let mut from = 0usize;
    for (i, item) in items.iter().enumerate() {
        let t = key(item);
        while t >= start + window_s {
            if from < i {
                out.push((start, start + window_s, &items[from..i]));
            }
            from = i;
            start += window_s;
        }
    }
    if from < items.len() {
        out.push((start, start + window_s, &items[from..]));
    }
    out
}
