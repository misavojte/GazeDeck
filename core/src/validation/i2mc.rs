//! I2MC fixation classifier (Identification by 2-Means Clustering).
//!
//! Ported from Hessels, Niehorster, Kemner & Hooge (2017), *Behavior Research Methods* 49 (5): 1802–1823, following `dcnieho/I2MC_Python::src/I2MC/I2MC.py` with the plane-space parameterisation of `glassesTools::fixation_classification.from_plane_gaze`. The reference fixes its spatial thresholds in poster mm; GazeDeck holds them as visual angles under each sample's own pose (`I2mcConfig`).
//!
//! Reference-faithful:
//! - Transition weighting: per window, 2-means labels at full rate and per downsample factor; a label switch weighs `1/n_switches` (amplitude-invariant: inter-cluster distance scaled with saccade amplitude and merged fixations around small saccades, the 5-cross layout failed). Accumulated over windows, divided by the per-sample test count.
//! - Windows step by `steptime`, never across missing data; cutoff `mean + cutoffstd·std(ddof=1)` over the episode's finite weights, once.
//! - Short missing runs are Steffen-interpolated only when flanked by `edgeSampInterp` valid samples AND the median across the gap moves less than `maxdisp` (a blink during a gaze shift is never bridged).
//! - Candidate refinement: MAD boundary walking, backward merge on median positions, all-lost candidates dropped, edges shrunk onto real samples, end extended one sample period, `minFixDur` last.
//!
//! Deviations:
//! - No Chebyshev downsample filter (plain decimation = `downsampFilter=False`, as glassesTools picks for 30–90 Hz).
//! - Deterministic 2-means (principal-axis extreme init, batch Lloyd) replaces random k-means++: episodes score bit for bit.
//! - Hard segmentation at row-timestamp gaps over `max_interp_gap_ms`: live capture loses rows on a disconnect, and sample-count windows would cluster and interpolate across the hole. Weights and candidates are per segment; the cutoff stays episode-wide (offline: stimulus-wide over every surface run, [`classify_runs`]).
//! - A missing run starting exactly `edgeSampInterp` samples in is interpolated (the reference's `miss_start[p] < edge_samples+1` is a MATLAB 1-based test carried into 0-based Python; `i2mc_reference_tests.rs` pins the case).
//! - The MAD walk is bounded to its candidate and floors the threshold at `f64::EPSILON`.
//! - `maxMergeDist` and `maxdisp` are visual angles, not mm: glassesTools' 20 / 50 mm are tuned for the poster at 60 cm (1.91° / 4.76°); a fixed mm figure tightens fivefold on a wall at 3 m. Each gate is the angle between two surface points under the pose of a real sample beside the comparison ([`GazeSampleMm::angle_deg`]); no distance converts degrees to mm (tilt, leaning). Other stages are invariant to uniform scale, not tilt: on a tilted plane 2-means and the MAD walk weigh depth mm like across mm. The port matches the reference under a flat gate (`i2mc_reference_tests.rs`).

use std::ops::Range;

use super::gaze_rate::GazeRate;
use super::time_grid::{same_segment, TimeGrid};
use super::{nan_median, Fixation, GazeSampleMm};

/// Tunable I2MC parameters. Defaults follow `glassesTools::fixation_classification.from_plane_gaze` overrides (`maxdisp` 50 mm, `windowtimeInterp` 0.25 s, `maxMergeDist` 20 mm, `maxMergeTime` 81 ms, `minFixDur` 50 ms), else `I2MC_Python` (`windowtime` 0.2 s, `steptime` 0.02 s, `cutoffstd` 2.0, `onoffsetThresh` 3.0, `edgeSampInterp` 2); keep in sync for parity with glassesValidator. The two mm figures are stored as the angles they subtend at [`GV_DESIGN_DISTANCE_MM`] and compared under each sample's pose.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, specta::Type)]
pub struct I2mcConfig {
    /// Sliding-window length, ms (`windowtime`).
    pub window_ms: f64,
    /// Window step, ms (`steptime`).
    pub step_ms: f64,
    /// Per-window downsample factors; empty = automatic from the snapped frequency, as `from_plane_gaze`: 200 Hz → [2, 5, 10], 120 → [2, 3, 5], 50/60 → [2, 5], 90/30 → [2, 3]. Full-rate clustering always runs too.
    pub downsample_factors: Vec<usize>,
    /// Std multiplier for the fixation/saccade cutoff (`cutoffstd`).
    pub threshold_n_std: f64,
    /// Candidates closer than this in time AND than `merge_dist_deg` in median position merge (`maxMergeTime`).
    pub merge_gap_ms: f64,
    /// `maxMergeDist` as a visual angle: 1.91° (glassesTools' 20 mm at 60 cm); the larger angle between the candidates' median positions under the poses either side of the boundary.
    pub merge_dist_deg: f64,
    /// Fixations shorter than this are dropped last (`minFixDur`).
    pub min_dur_ms: f64,
    /// Longest missing run eligible for interpolation (`windowtimeInterp`), and the row-timestamp gap beyond which the trace is hard-split (GazeDeck addition, module docs).
    pub max_interp_gap_ms: f64,
    /// Valid samples required each side of a missing run (`edgeSampInterp`).
    pub interp_edge_samples: usize,
    /// Interpolation displacement gate (`maxdisp`) as a visual angle: 4.76° (50 mm at 60 cm). A run is NOT interpolated if the medians of the `interp_edge_samples` each side differ by more (larger angle under the poses either side). An interpolation criterion, not a fixation-rejection filter.
    pub max_disp_deg: f64,
    /// MAD multiplier for boundary walking (`onoffsetThresh`).
    pub onoffset_thresh: f64,
}

impl Default for I2mcConfig {
    fn default() -> Self {
        Self {
            window_ms: 200.0,
            step_ms: 20.0,
            downsample_factors: Vec::new(),
            threshold_n_std: 2.0,
            merge_gap_ms: 81.0,
            merge_dist_deg: deg_at_design_distance(GV_MERGE_DIST_MM),
            min_dur_ms: 50.0,
            max_interp_gap_ms: 250.0,
            interp_edge_samples: 2,
            max_disp_deg: deg_at_design_distance(GV_MAX_DISP_MM),
            onoffset_thresh: 3.0,
        }
    }
}

pub use crate::surface::{deg_to_surface_mm, GV_DESIGN_DISTANCE_MM};
pub(crate) use crate::surface::deg_at_design_distance;
use crate::surface::{GV_MAX_DISP_MM, GV_MERGE_DIST_MM};

/// Viewing distance an episode states: median `distance_mm` over projected samples, else [`GV_DESIGN_DISTANCE_MM`]. The classifier does not use it; the reach check and displays do.
#[must_use]
pub fn episode_distance_mm(samples: &[GazeSampleMm]) -> f64 {
    measured_distance_mm(samples).unwrap_or(GV_DESIGN_DISTANCE_MM)
}

/// Measured half of [`episode_distance_mm`]: `None` when none is finite and positive. Reports state this, never the fallback, as a measurement.
#[must_use]
pub fn measured_distance_mm<'a>(samples: impl IntoIterator<Item = &'a GazeSampleMm>) -> Option<f64> {
    let d: Vec<f64> = samples.into_iter().filter(|s| !s.lost).map(|s| s.distance_mm).collect();
    let m = nan_median(&d);
    (m.is_finite() && m > 0.0).then_some(m)
}

/// Classify a gaze trace into fixations. Input from `capture_to_samples`: sorted by `device_ts`, lost samples carry NaN mm; fixations index inclusive into the slice. `rate`: the stream's, measured once by the caller (a short run's own steps are noise); holes are refilled on its interval ([`TimeGrid`]), windows sized at its snap. The one classifier for live validation and offline fixations.
#[must_use]
pub fn classify(samples: &[GazeSampleMm], config: &I2mcConfig, rate: &GazeRate) -> Vec<Fixation> {
    classify_runs(samples, std::slice::from_ref(&(0..samples.len())), config, rate)
}

/// [`classify`] over `samples` cut into `runs` (disjoint ranges in order, one plane each): each run keeps its own time grid, hard segments, weights and candidates; the saccade cutoff is one over every run's weights, as the reference's per trial (a glance run holding one fixation has only noise weights; its own cutoff splits it). Fixations index `samples`, in run order.
#[must_use]
pub fn classify_runs(samples: &[GazeSampleMm], runs: &[Range<usize>], config: &I2mcConfig, rate: &GazeRate) -> Vec<Fixation> {
    classify_with(samples, runs, config, rate, Gate::Pose)
}

/// How the spatial gates measure two surface points' separation.
#[derive(Clone, Copy, Debug)]
enum Gate {
    /// Visual angle ([`GazeSampleMm::angle_deg`]) under the pose of the nearest usable sample on each side, the larger: a head move during a blink must not make a merge or bridge depend on the side, and the larger errs toward keeping looks apart. One side unusable: the other decides. Neither: NaN, gate not met.
    Pose,
    /// `atan(mm / distance)`: at a fixed distance the reference's poster-mm comparison; only reference tests use it (bit-for-bit comparison with I2MC_Python).
    #[cfg(test)]
    Flat(f64),
}

impl Gate {
    /// Separation of `a` and `b` (surface mm), degrees; `before`/`after` index `samples`, nearest first, angle under the first usable pose of each.
    fn deg(
        self,
        samples: &[GazeSampleMm],
        before: impl IntoIterator<Item = usize>,
        after: impl IntoIterator<Item = usize>,
        a: (f64, f64),
        b: (f64, f64),
    ) -> f64 {
        match self {
            Gate::Pose => {
                let first = |side: &mut dyn Iterator<Item = usize>| {
                    side.filter_map(|k| samples.get(k)).map(|s| s.angle_deg(a, b)).find(|d| d.is_finite())
                };
                match (first(&mut before.into_iter()), first(&mut after.into_iter())) {
                    (Some(x), Some(y)) => x.max(y),
                    (Some(x), None) | (None, Some(x)) => x,
                    (None, None) => f64::NAN,
                }
            }
            #[cfg(test)]
            Gate::Flat(distance_mm) => ((b.0 - a.0).hypot(b.1 - a.1) / distance_mm).atan().to_degrees(),
        }
    }
}

fn classify_with(rows: &[GazeSampleMm], runs: &[Range<usize>], config: &I2mcConfig, rate: &GazeRate, gate: Gate) -> Vec<Fixation> {
    let grids: Vec<TimeGrid> = runs.iter().map(|r| TimeGrid::fill(&rows[r.clone()], rate, config.max_interp_gap_ms)).collect();
    let weighted: Vec<Vec<SegData>> = grids.iter().map(|g| weigh(g.samples(), config, rate.classifier_hz, gate)).collect();
    let Some(cutoff) = weight_cutoff(weighted.iter().flatten().flat_map(|sd| &sd.weights), config.threshold_n_std) else {
        return Vec::new();
    };
    let mut fixations = Vec::new();
    for ((run, grid), segs) in runs.iter().zip(&grids).zip(&weighted) {
        let mut found = Vec::new();
        for sd in segs {
            extract_fixations(grid.samples(), sd, cutoff, config, gate, &mut found);
        }
        grid.map_back(&mut found);
        for f in &mut found {
            f.start_idx += run.start;
            f.end_idx += run.start;
        }
        fixations.extend(found);
    }
    fixations
}

/// One hard segment's interpolated positions and transition weights.
struct SegData {
    lo: usize,
    hi: usize,
    xs: Vec<f64>,
    ys: Vec<f64>,
    weights: Vec<f64>,
}

/// Weights per hard segment of one grid (row-timestamp gaps, module docs): a window never straddles a hole.
fn weigh(samples: &[GazeSampleMm], config: &I2mcConfig, freq: f64, gate: Gate) -> Vec<SegData> {
    let (window_n, step_n, interp_gap_n) = sample_counts(config, freq);
    let factors = effective_factors(&config.downsample_factors, freq, window_n);
    let mut seg_datas: Vec<SegData> = Vec::new();
    for (lo, hi) in hard_segments(samples, config.max_interp_gap_ms) {
        let seg = &samples[lo..=hi];
        let mut xs: Vec<f64> = seg.iter().map(|s| if s.lost { f64::NAN } else { s.x_mm }).collect();
        let mut ys: Vec<f64> = seg.iter().map(|s| if s.lost { f64::NAN } else { s.y_mm }).collect();
        let mut missing: Vec<bool> = seg.iter().map(|s| s.lost).collect();
        if missing.iter().all(|&m| m) {
            continue;
        }
        interpolate_gaps(
            &mut xs,
            &mut ys,
            &mut missing,
            interp_gap_n,
            config.interp_edge_samples,
            DispGate { gate, seg, max_deg: config.max_disp_deg },
        );
        let weights = two_cluster_weighting(&xs, &ys, &missing, window_n, step_n, &factors);
        seg_datas.push(SegData { lo, hi, xs, ys, weights });
    }
    seg_datas
}

/// Reference saccade cutoff (`get_fixations`): `nanmean(w) + n_std · nanstd(w, ddof=1)` over finite weights; `None` with fewer than four.
fn weight_cutoff<'a>(weights: impl Iterator<Item = &'a f64>, n_std: f64) -> Option<f64> {
    let mut count = 0usize;
    let mut sum = 0.0f64;
    let mut sum_sq = 0.0f64;
    for &w in weights.filter(|w| w.is_finite()) {
        count += 1;
        sum += w;
        sum_sq += w * w;
    }
    if count < 4 {
        return None;
    }
    #[allow(clippy::cast_precision_loss)]
    let count_f = count as f64;
    let mean = sum / count_f;
    let var = (sum_sq - count_f * mean * mean) / (count_f - 1.0);
    Some(mean + n_std * var.max(0.0).sqrt())
}

/// Window, step and longest interpolated run in samples at `freq`, with the reference's arithmetic: truncation for window and step, Python `round` (half to even) for the interpolation limit. Half away from zero gave 13 samples where the reference has 12 at 50 Hz, and a 2-sample step vs 1 at 90 Hz (`i2mc_reference_tests.rs`).
fn sample_counts(config: &I2mcConfig, freq: f64) -> (usize, usize, usize) {
    let samples = |ms: f64| (ms / 1000.0) / (1.0 / freq);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let window_n = (samples(config.window_ms) as usize).max(2);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let step_n = (samples(config.step_ms) as usize).max(1);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let interp_gap_n = (samples(config.max_interp_gap_ms).round_ties_even() as usize).max(1);
    (window_n, step_n, interp_gap_n)
}

/// Downsample factors used for weighting: explicit config list, else the glassesTools schedule; factors leaving a window under two points are dropped.
fn effective_factors(configured: &[usize], freq: f64, window_n: usize) -> Vec<usize> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let base: Vec<usize> = if configured.is_empty() {
        match freq as u32 {
            200 => vec![2, 5, 10],
            120 => vec![2, 3, 5],
            50 | 60 => vec![2, 5],
            // 90 Hz, 30 Hz
            _ => vec![2, 3],
        }
    } else {
        configured.to_vec()
    };
    base.into_iter()
        .filter(|&f| f >= 2 && window_n / f >= 2)
        .collect()
}

/// Inclusive (lo, hi) row ranges split where consecutive timestamps differ by more than `max_gap_ms`: lost rows still carry timestamps, a break means rows missing (disconnect, stall).
fn hard_segments(samples: &[GazeSampleMm], max_gap_ms: f64) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    if samples.is_empty() {
        return out;
    }
    let mut seg_start = 0usize;
    for i in 1..samples.len() {
        if !same_segment(samples[i - 1].device_ts.secs(), samples[i].device_ts.secs(), max_gap_ms) {
            out.push((seg_start, i - 1));
            seg_start = i;
        }
    }
    out.push((seg_start, samples.len() - 1));
    out
}

// ── Missing-run bookkeeping ─────────────────────────────────────────

/// Inclusive (start, end) pairs of `true` runs (reference `bool2bounds`).
fn bool_runs(mask: &[bool]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, &m) in mask.iter().enumerate() {
        match (m, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push((s, i - 1));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push((s, mask.len() - 1));
    }
    out
}

// ── Interpolation (find_interp_wins + windowed_interpolate port) ────

/// The displacement gate: measure, segment slice `xs` indexes, and `maxdisp` in degrees.
#[derive(Clone, Copy)]
struct DispGate<'a> {
    gate: Gate,
    seg: &'a [GazeSampleMm],
    max_deg: f64,
}

/// Steffen-interpolate short missing runs in place and clear `missing`. A run qualifies if at most `max_gap_n` long, `edge_n` valid samples clear on both sides, and the median moves less than `disp.max_deg` across each missing sub-run, under the poses of the nearest real samples either side ([`Gate`]).
fn interpolate_gaps(
    xs: &mut [f64],
    ys: &mut [f64],
    missing: &mut [bool],
    max_gap_n: usize,
    edge_n: usize,
    disp: DispGate<'_>,
) {
    let n = xs.len();
    // A run whose right-hand data segment is shorter than `edge_n` merges with the next (neither could pass alone; the data between stays an anchor). A merged run only grows, so a run excluded alone stays excluded; the reference's length and left-edge skips change nothing and are not ported.
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (lo, hi) in bool_runs(missing) {
        match runs.last_mut() {
            Some(last) if lo - last.1 - 1 < edge_n => last.1 = hi,
            _ => runs.push((lo, hi)),
        }
    }

    'runs: for &(lo, hi) in &runs {
        if hi - lo + 1 > max_gap_n {
            continue;
        }
        // Enough data both sides before the data bound; no other run lies within `edge_n` (it would have merged).
        if lo < edge_n || hi + edge_n >= n {
            continue;
        }

        // Displacement gate per missing sub-run in [lo, hi]: single data points inside a merged run anchor the interpolation.
        let sub_mask: Vec<bool> = (lo..=hi).map(|i| xs[i].is_nan()).collect();
        for (slo, shi) in bool_runs(&sub_mask) {
            let a = lo + slo;
            let b = lo + shi;
            let le_x = nan_median(&xs[a - edge_n..a]);
            let le_y = nan_median(&ys[a - edge_n..a]);
            let re_x = nan_median(&xs[b + 1..=b + edge_n]);
            let re_y = nan_median(&ys[b + 1..=b + edge_n]);
            let moved = disp.gate.deg(disp.seg, (0..a).rev(), b + 1..n, (le_x, le_y), (re_x, re_y));
            if !moved.is_finite() || moved > disp.max_deg {
                continue 'runs;
            }
        }

        // Anchors: edge samples plus any observed samples inside the run.
        let mut anchor_i: Vec<f64> = Vec::new();
        let mut anchor_x: Vec<f64> = Vec::new();
        let mut anchor_y: Vec<f64> = Vec::new();
        #[allow(clippy::cast_precision_loss)]
        for i in (lo - edge_n..lo).chain((lo..=hi).filter(|&i| !missing[i])).chain(hi + 1..=hi + edge_n) {
            anchor_i.push(i as f64);
            anchor_x.push(xs[i]);
            anchor_y.push(ys[i]);
        }
        if anchor_i.len() < 3 {
            continue;
        }
        #[allow(clippy::cast_precision_loss)]
        let queries: Vec<f64> = (lo..=hi).filter(|&i| missing[i]).map(|i| i as f64).collect();
        let xi = steffen_interp(&anchor_i, &anchor_x, &queries);
        let yi = steffen_interp(&anchor_i, &anchor_y, &queries);
        let mut q = 0usize;
        for i in lo..=hi {
            if missing[i] {
                xs[i] = xi[q];
                ys[i] = yi[q];
                missing[i] = false;
                q += 1;
            }
        }
    }
}

/// Steffen (1990) monotone cubic interpolation (reference `steffen_interp`). `x` strictly increasing, at least 3 points; `queries` within `[x[0], x[n-1]]`.
fn steffen_interp(x: &[f64], y: &[f64], queries: &[f64]) -> Vec<f64> {
    let n = x.len();
    debug_assert!(n >= 3);
    let mut yp = vec![0.0f64; n];

    let h1 = x[1] - x[0];
    let h2 = x[2] - x[1];
    let s1 = (y[1] - y[0]) / h1;
    let s2 = (y[2] - y[1]) / h2;
    let p1 = s1 * (1.0 + h1 / (h1 + h2)) - s2 * h1 / (h1 + h2);
    yp[0] = if p1 * s1 <= 0.0 {
        0.0
    } else if p1.abs() > 2.0 * s1.abs() {
        2.0 * s1
    } else {
        p1
    };

    for i in 1..n - 1 {
        let hi = x[i + 1] - x[i];
        let him1 = x[i] - x[i - 1];
        let si = (y[i + 1] - y[i]) / hi;
        let sim1 = (y[i] - y[i - 1]) / him1;
        let pi = (sim1 * hi + si * him1) / (him1 + hi);
        yp[i] = if sim1 * si <= 0.0 {
            0.0
        } else if pi.abs() > 2.0 * sim1.abs() || pi.abs() > 2.0 * si.abs() {
            2.0 * sim1.signum() * sim1.abs().min(si.abs())
        } else {
            pi
        };
    }

    let hnm1 = x[n - 1] - x[n - 2];
    let hnm2 = x[n - 2] - x[n - 3];
    let snm1 = (y[n - 1] - y[n - 2]) / hnm1;
    let snm2 = (y[n - 2] - y[n - 3]) / hnm2;
    let pn = snm1 * (1.0 + hnm1 / (hnm1 + hnm2)) - snm2 * hnm1 / (hnm1 + hnm2);
    yp[n - 1] = if pn * snm1 <= 0.0 {
        0.0
    } else if pn.abs() > 2.0 * snm1.abs() {
        2.0 * snm1
    } else {
        pn
    };

    queries
        .iter()
        .map(|&q| {
            let mut klo = 0usize;
            let mut khi = n - 1;
            while khi - klo > 1 {
                let k = (khi + klo) / 2;
                if x[k] > q {
                    khi = k;
                } else {
                    klo = k;
                }
            }
            let h = x[khi] - x[klo];
            let s = (y[khi] - y[klo]) / h;
            let a = (yp[klo] + yp[khi] - 2.0 * s) / h / h;
            let b = (3.0 * s - 2.0 * yp[klo] - yp[khi]) / h;
            let c = yp[klo];
            let d = y[klo];
            let t = q - x[klo];
            d + t * (c + t * (b + t * a))
        })
        .collect()
}

// ── Transition weighting (two_cluster_weighting port) ───────────────

/// Per-sample saccade weights via windowed 2-means transition weighting; NaN at missing samples and where no window covered.
fn two_cluster_weighting(
    xs: &[f64],
    ys: &[f64],
    missing: &[bool],
    window_n: usize,
    step_n: usize,
    factors: &[usize],
) -> Vec<f64> {
    let n = xs.len();
    debug_assert!(window_n >= 2);
    if n < window_n + 1 {
        // Too short for one window: every weight NaN, nothing a candidate (as the reference).
        return vec![f64::NAN; n];
    }
    let mut total = vec![0.0f64; n];
    let mut tests = vec![0u32; n];
    for i in 0..n {
        if missing[i] {
            total[i] = f64::NAN;
        }
    }

    // Missing runs, merged when the data gap between them is under one window.
    let mut runs = bool_runs(missing);
    if !runs.is_empty() {
        let mut k = 0usize;
        while k + 1 < runs.len() {
            if runs[k + 1].0 - runs[k].1 - 1 < window_n {
                runs[k] = (runs[k].0, runs[k + 1].1);
                runs.remove(k + 1);
            } else {
                k += 1;
            }
        }
        // Not enough data before the first / after the last run for a full window: extend the run to the data bound.
        if runs[0].0 < window_n + 1 {
            runs[0] = (0, runs[0].1);
        }
        let last = runs.len() - 1;
        if runs[last].1 > n - 1 - window_n {
            runs[last] = (runs[last].0, n - 1);
        }
    }

    // Per-factor downsample index sets within a window (reference `arange(num_samples, 0, -ds)[::-1] - 1`): every `factor`-th sample from the window's end.
    let idxs_for = |factor: usize| -> Vec<usize> {
        let mut v: Vec<usize> = (1..=window_n)
            .rev()
            .step_by(factor)
            .map(|i| i - 1)
            .collect();
        v.reverse();
        v
    };
    let factor_idxs: Vec<(usize, Vec<usize>)> =
        factors.iter().map(|&f| (f, idxs_for(f))).collect();

    let mut i = if !runs.is_empty() && runs[0].0 == 0 {
        runs[0].1 + 1
    } else {
        0
    };
    let mut eind = i + window_n;
    let mut window_pts: Vec<(f64, f64)> = Vec::with_capacity(window_n);
    let mut down_pts: Vec<(f64, f64)> = Vec::with_capacity(window_n);
    let mut weighted = vec![0.0f64; window_n];

    while eind < n {
        window_pts.clear();
        window_pts.extend((i..eind).map(|k| (xs[k], ys[k])));

        weighted.iter_mut().for_each(|w| *w = 0.0);

        // Full-rate labels: a switch between k and k+1 is attributed to sample k.
        let labels = kmeans2_labels(&window_pts);
        add_switch_weights(&labels, 1, None, &mut weighted);

        for (factor, idxs) in &factor_idxs {
            down_pts.clear();
            down_pts.extend(idxs.iter().map(|&k| window_pts[k]));
            if down_pts.len() < 2 {
                continue;
            }
            let labels = kmeans2_labels(&down_pts);
            add_switch_weights(&labels, *factor, Some(idxs), &mut weighted);
        }

        for (k, w) in weighted.iter().enumerate() {
            total[i + k] += *w;
            tests[i + k] += 1;
        }

        i += step_n;
        eind += step_n;

        // Skip windows containing missing data.
        if let Some(&(on, off)) = runs
            .iter()
            .find(|&&(on, off)| (on >= i && on <= eind) || (off >= i && off <= eind))
        {
            if on == eind - step_n {
                // Missing starts where the previous window ended: continue at the first non-missing sample.
                i = off + 1;
            } else {
                // Stepped over samples: retreat so the last full window before the run is processed.
                i = on.saturating_sub(window_n);
            }
            eind = i + window_n;
        }

        // Tail: retreat so the last samples are processed exactly once.
        if eind > n - 1 && eind - step_n < n - 1 {
            let d = eind - (n - 1);
            eind -= d;
            i = i.saturating_sub(d);
        }
    }

    for k in 0..n {
        if tests[k] == 0 {
            total[k] = f64::NAN;
        } else if !missing[k] {
            total[k] /= f64::from(tests[k]);
        }
    }
    total
}

/// Add `1/n_switches` to each sample where the label switches; a downsampled switch at position k maps to full-rate `idxs[k]` and spreads over `factor` samples (reference factor expansion).
fn add_switch_weights(
    labels: &[u8],
    factor: usize,
    idxs: Option<&[usize]>,
    weighted: &mut [f64],
) {
    let n_switches = labels.windows(2).filter(|w| w[0] != w[1]).count();
    if n_switches == 0 {
        return;
    }
    #[allow(clippy::cast_precision_loss)]
    let w = 1.0 / n_switches as f64;
    for (k, pair) in labels.windows(2).enumerate() {
        if pair[0] == pair[1] {
            continue;
        }
        match idxs {
            None => weighted[k] += w,
            Some(idxs) => {
                let j = idxs[k];
                for o in 0..factor {
                    if j + o < weighted.len() {
                        weighted[j + o] += w;
                    }
                }
            }
        }
    }
}

/// Deterministic 2-means labels for a window of 2-D points: init at the principal-axis extremes, batch Lloyd with empty-cluster repair (the reference's k-means++ is random).
fn kmeans2_labels(pts: &[(f64, f64)]) -> Vec<u8> {
    let n = pts.len();
    debug_assert!(n >= 2);

    // Principal axis of the window covariance.
    #[allow(clippy::cast_precision_loss)]
    let nf = n as f64;
    let (mx, my) = pts
        .iter()
        .fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1));
    let (mx, my) = (mx / nf, my / nf);
    let (mut sxx, mut sxy, mut syy) = (0.0f64, 0.0f64, 0.0f64);
    for p in pts {
        let dx = p.0 - mx;
        let dy = p.1 - my;
        sxx += dx * dx;
        sxy += dx * dy;
        syy += dy * dy;
    }
    let tr = sxx + syy;
    let det = sxx * syy - sxy * sxy;
    let lambda = 0.5 * tr + (0.25 * tr * tr - det).max(0.0).sqrt();
    let (ax, ay) = if sxy.abs() > 1e-12 {
        (lambda - syy, sxy)
    } else if sxx >= syy {
        (1.0, 0.0)
    } else {
        (0.0, 1.0)
    };

    let (mut lo_i, mut hi_i) = (0usize, 0usize);
    let (mut lo_p, mut hi_p) = (f64::INFINITY, f64::NEG_INFINITY);
    for (k, p) in pts.iter().enumerate() {
        let proj = (p.0 - mx) * ax + (p.1 - my) * ay;
        if proj < lo_p {
            lo_p = proj;
            lo_i = k;
        }
        if proj > hi_p {
            hi_p = proj;
            hi_i = k;
        }
    }
    let mut c = [pts[lo_i], pts[hi_i]];

    // Coincident samples (a tracker repeating a frozen point): both extremes equal, Lloyd ties everything to cluster 0, the repair flips one sample back and they ping-pong for all 50 iterations, ending in an arbitrary lone label-1 that fabricates a switch with zero gaze motion. Treat as one cluster: all-zero labels, no switch weight.
    if c[0] == c[1] {
        return vec![0u8; n];
    }

    let mut labels = vec![0u8; n];
    for _ in 0..50 {
        // Assign (ties to cluster 0, as vq's lowest-index rule).
        let mut changed = false;
        for (k, p) in pts.iter().enumerate() {
            let d0 = (p.0 - c[0].0).powi(2) + (p.1 - c[0].1).powi(2);
            let d1 = (p.0 - c[1].0).powi(2) + (p.1 - c[1].1).powi(2);
            let l = u8::from(d1 < d0);
            if labels[k] != l {
                labels[k] = l;
                changed = true;
            }
        }
        // Empty-cluster repair: move the sample farthest from its centroid in.
        let m1 = labels.iter().filter(|&&l| l == 1).count();
        let m0 = n - m1;
        if m0 == 0 || m1 == 0 {
            let empty = u8::from(m1 == 0);
            let full = 1 - empty;
            let mut far_k = 0usize;
            let mut far_d = f64::NEG_INFINITY;
            for (k, p) in pts.iter().enumerate() {
                let cc = c[full as usize];
                let d = (p.0 - cc.0).powi(2) + (p.1 - cc.1).powi(2);
                if d > far_d {
                    far_d = d;
                    far_k = k;
                }
            }
            labels[far_k] = empty;
            changed = true;
        }
        let mut sums = [(0.0f64, 0.0f64, 0u32); 2];
        for (k, p) in pts.iter().enumerate() {
            let s = &mut sums[labels[k] as usize];
            s.0 += p.0;
            s.1 += p.1;
            s.2 += 1;
        }
        for (ci, s) in sums.iter().enumerate() {
            if s.2 > 0 {
                c[ci] = (s.0 / f64::from(s.2), s.1 / f64::from(s.2));
            }
        }
        if !changed {
            break;
        }
    }
    labels
}

// ── Fixation extraction (get_fixations port) ────────────────────────

fn extract_fixations(
    samples: &[GazeSampleMm],
    sd: &SegData,
    cutoff: f64,
    config: &I2mcConfig,
    gate: Gate,
    out: &mut Vec<Fixation>,
) {
    let SegData { lo: seg_lo, hi: seg_hi, ref xs, ref ys, ref weights } = *sd;
    let below: Vec<bool> = weights
        .iter()
        .map(|w| w.is_finite() && *w < cutoff)
        .collect();
    let mut cands = bool_runs(&below);

    // MAD boundary walking (onoffsetThresh). NaN stops the walk (reference: `NaN > thresh` is false); the edge shrink below moves boundaries off lost samples.
    for c in &mut cands {
        let (lo, hi) = *c;
        let x_med = nan_median(&xs[lo..=hi]);
        let y_med = nan_median(&ys[lo..=hi]);
        let dists: Vec<f64> = (lo..=hi)
            .filter(|&k| !xs[k].is_nan())
            .map(|k| ((xs[k] - x_med).powi(2) + (ys[k] - y_med).powi(2)).sqrt())
            .collect();
        let mad = nan_median(&dists);
        if !mad.is_finite() {
            continue;
        }
        let thresh = (mad * config.onoffset_thresh).max(f64::EPSILON);
        let beyond = |k: usize| -> bool {
            let d = ((xs[k] - x_med).powi(2) + (ys[k] - y_med).powi(2)).sqrt();
            d > thresh // NaN → false → walk stops
        };
        let mut new_lo = lo;
        while new_lo < hi && beyond(new_lo) {
            new_lo += 1;
        }
        let mut new_hi = hi;
        while new_hi > new_lo && beyond(new_hi) {
            new_hi -= 1;
        }
        *c = (new_lo, new_hi);
    }

    // Backward merge on median positions (maxMergeTime / maxMergeDist), distance an angle under the poses of the nearest real samples either side ([`Gate`]).
    let seg = &samples[seg_lo..=seg_hi];
    let mut p = cands.len();
    while p > 1 {
        p -= 1;
        let (lo, hi) = cands[p];
        let (plo, phi) = cands[p - 1];
        let gap_ms = (samples[seg_lo + lo].device_ts - samples[seg_lo + phi].device_ts) * 1000.0;
        let xm = nan_median(&xs[lo..=hi]);
        let ym = nan_median(&ys[lo..=hi]);
        let pxm = nan_median(&xs[plo..=phi]);
        let pym = nan_median(&ys[plo..=phi]);
        let dist = gate.deg(seg, (0..=phi).rev(), lo..seg.len(), (pxm, pym), (xm, ym));
        if gap_ms < config.merge_gap_ms && dist < config.merge_dist_deg {
            cands[p - 1] = (plo, hi);
            cands.remove(p);
        }
    }

    for (mut lo, mut hi) in cands {
        // Drop all-lost candidates; shrink edges onto real samples.
        let any_real = (lo..=hi).any(|k| !samples[seg_lo + k].lost);
        if !any_real {
            continue;
        }
        while samples[seg_lo + lo].lost {
            lo += 1;
        }
        while samples[seg_lo + hi].lost {
            hi -= 1;
        }
        if lo > hi {
            continue;
        }

        let g_lo = seg_lo + lo;
        let g_hi = seg_lo + hi;
        let start_ts = samples[g_lo].device_ts.secs();
        let end_ts = samples[g_hi].device_ts.secs();
        // End = the next sample's time (reference end extension), as the fixation's `fixations.csv` row. A segment's last sample has no weight (windows end before it, reference too), so no fixation ends on it: the next sample is in the segment, never across a hard gap, a surface-run end or the end of data.
        debug_assert!(g_hi < seg_hi, "a segment's last sample has no weight");
        let end_adj = samples[(g_hi + 1).min(seg_hi)].device_ts.secs();
        let duration_ms = (end_adj - start_ts) * 1000.0;
        if duration_ms < config.min_dur_ms {
            continue;
        }

        // Position: median over real samples; interpolated values never leak into positions or metrics.
        let real_x: Vec<f64> = (g_lo..=g_hi)
            .filter(|&k| !samples[k].lost)
            .map(|k| samples[k].x_mm)
            .collect();
        let real_y: Vec<f64> = (g_lo..=g_hi)
            .filter(|&k| !samples[k].lost)
            .map(|k| samples[k].y_mm)
            .collect();
        let real_d: Vec<f64> = (g_lo..=g_hi)
            .filter(|&k| !samples[k].lost)
            .map(|k| samples[k].distance_mm)
            .collect();

        out.push(Fixation {
            start_idx: g_lo,
            end_idx: g_hi,
            start_ts,
            end_ts,
            duration_ms,
            pos_x_mm: nan_median(&real_x),
            pos_y_mm: nan_median(&real_y),
            distance_mm: nan_median(&real_d),
        });
    }
}

#[cfg(test)]
#[path = "i2mc_reference_tests.rs"]
mod reference_tests;

#[cfg(test)]
mod tests {
    use crate::clock::DeviceTime;
    use crate::validation::tests::tilted;
    use super::*;

    /// The trace's own rate, as the validation engine measures it.
    fn own(samples: &[GazeSampleMm], cfg: &I2mcConfig) -> Vec<Fixation> {
        classify(samples, cfg, &GazeRate::of_samples(samples))
    }

    /// Identity rotation, row-major flat; `t = [0, 0, d]` head-on.
    const IDENTITY_R: [f64; 9] = [
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
        0.0, 0.0, 1.0,
    ];

    fn sample(t: f64, x: f64, y: f64) -> GazeSampleMm {
        GazeSampleMm {
            surface: 0,
            device_ts: DeviceTime(t),
            x_mm: x,
            y_mm: y,
            distance_mm: 600.0,
            r_obj_to_cam: IDENTITY_R,
            t_obj_to_cam: [0.0, 0.0, 600.0],
            lost: false,
        }
    }

    /// Deterministic ~2 mm-RMS jitter.
    fn jitter(i: usize, scale: f64) -> (f64, f64) {
        let a = ((i as f64 * 12.9898).sin() * 43758.5453).fract();
        let b = ((i as f64 * 78.233).sin() * 12345.6789).fract();
        ((a - 0.5) * scale, (b - 0.5) * scale)
    }

    fn lost(t: f64) -> GazeSampleMm {
        GazeSampleMm {
            surface: 0,
            device_ts: DeviceTime(t),
            x_mm: f64::NAN,
            y_mm: f64::NAN,
            distance_mm: f64::NAN,
            r_obj_to_cam: [0.0; 9],
            t_obj_to_cam: [0.0; 3],
            lost: true,
        }
    }

    /// Eight 300 ms fixations on plane 0 with 4-row saccades of 6-9 deg, and between the fourth and fifth a 300 ms glance at plane 1: one fixation, three 3-row bursts scattered up to 20 mm (1.9 deg) in x at rows 21, 29, 36. Runs: plane 0, the glance, plane 0. `classify_surface_tests.rs` plants the same trace as recorded rows.
    fn glance_trace() -> (Vec<GazeSampleMm>, Vec<Range<usize>>) {
        let hash = |i: usize, scale: f64| {
            let a = ((i as f64 * 12.9898).sin() * 43758.5453).fract();
            let b = ((i as f64 * 78.233).sin() * 12345.6789).fract();
            ((a - 0.5) * scale, (b - 0.5) * scale)
        };
        let on = [(0.0, 0.0), (80.0, 0.0), (80.0, 70.0), (0.0, 70.0), (60.0, 30.0), (0.0, 0.0), (90.0, 40.0), (30.0, 90.0)];
        let mut v: Vec<GazeSampleMm> = Vec::new();
        let at = |n: usize, x: f64, y: f64, surface: u8| GazeSampleMm { surface, ..sample(n as f64 / 200.0, x, y) };
        let mut glance = 0..0;
        for (k, p) in on.iter().enumerate() {
            if k == 4 {
                let start = v.len();
                for r in 0..60 {
                    let (jx, jy) = hash(v.len(), 0.5);
                    let burst = [21usize, 29, 36].iter().any(|&b| (b..b + 3).contains(&r));
                    let sx = if burst { hash(v.len() * 31 + 1017, 40.0).0 } else { 0.0 };
                    v.push(at(v.len(), 200.0 + jx + sx, 50.0 + jy, 1));
                }
                glance = start..v.len();
            } else if k > 0 {
                let q = on[k - 1];
                for m in 1..=4 {
                    let a = f64::from(m) / 5.0;
                    v.push(at(v.len(), q.0 + a * (p.0 - q.0), q.1 + a * (p.1 - q.1), 0));
                }
            }
            for _ in 0..60 {
                let (jx, jy) = hash(v.len(), 0.5);
                v.push(at(v.len(), p.0 + jx, p.1 + jy, 0));
            }
        }
        let runs = vec![0..glance.start, glance.clone(), glance.end..v.len()];
        (v, runs)
    }

    /// The cutoff is one over every run's weights: the glance's fixations are what its own segment gives at that cutoff, one; alone, its lower cutoff splits it. One run is `classify`.
    #[test]
    fn the_stimulus_cutoff_pools_every_run() {
        let (v, runs) = glance_trace();
        let cfg = I2mcConfig::default();
        let rate = GazeRate::of_samples(&v);
        let cutoff = |rs: &[Range<usize>]| {
            let w: Vec<f64> = rs.iter().flat_map(|r| weigh(&v[r.clone()], &cfg, rate.classifier_hz, Gate::Pose)).flat_map(|sd| sd.weights).collect();
            weight_cutoff(w.iter(), cfg.threshold_n_std).unwrap()
        };
        let (pooled, own) = (cutoff(&runs), cutoff(&runs[1..2]));
        assert!(own < pooled, "fixture: glance cutoff {own}, pooled {pooled}");
        let glance = runs[1].clone();
        let mut want = Vec::new();
        for sd in &weigh(&v[glance.clone()], &cfg, rate.classifier_hz, Gate::Pose) {
            extract_fixations(&v[glance.clone()], sd, pooled, &cfg, Gate::Pose, &mut want);
        }
        let want: Vec<(usize, usize)> = want.iter().map(|f| (f.start_idx + glance.start, f.end_idx + glance.start)).collect();
        let got: Vec<(usize, usize)> =
            classify_runs(&v, &runs, &cfg, &rate).iter().filter(|f| glance.contains(&f.start_idx)).map(|f| (f.start_idx, f.end_idx)).collect();
        assert_eq!(got, want);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(classify_runs(&v, &runs[1..2], &cfg, &rate).len() > 1, "its own cutoff splits it");
        let idx = |f: &[Fixation]| f.iter().map(|f| (f.start_idx, f.end_idx, f.duration_ms.to_bits())).collect::<Vec<_>>();
        assert_eq!(idx(&classify_runs(&v, std::slice::from_ref(&(0..v.len())), &cfg, &rate)), idx(&classify(&v, &cfg, &rate)));
    }

    /// Three planted fixations separated by 20 ms saccades, 200 Hz.
    fn three_fixation_trace() -> Vec<GazeSampleMm> {
        let mut samples = Vec::new();
        let mut t = 0.0;
        let dt = 1.0 / 200.0;
        let mut i = 0usize;
        for _ in 0..200 {
            let (jx, jy) = jitter(i, 4.0);
            samples.push(sample(t, 10.0 + jx, 10.0 + jy));
            t += dt;
            i += 1;
        }
        for k in 1..=4 {
            let alpha = f64::from(k) / 5.0;
            samples.push(sample(t, 10.0 + alpha * 40.0, 10.0 + alpha * 40.0));
            t += dt;
            i += 1;
        }
        for _ in 0..200 {
            let (jx, jy) = jitter(i, 4.0);
            samples.push(sample(t, 50.0 + jx, 50.0 + jy));
            t += dt;
            i += 1;
        }
        for k in 1..=4 {
            let alpha = f64::from(k) / 5.0;
            samples.push(sample(t, 50.0 + alpha * 50.0, 50.0 - alpha * 40.0));
            t += dt;
            i += 1;
        }
        for _ in 0..200 {
            let (jx, jy) = jitter(i, 4.0);
            samples.push(sample(t, 100.0 + jx, 10.0 + jy));
            t += dt;
            i += 1;
        }
        samples
    }

    /// 35 % scattered single-sample loss at 200 Hz: mean(1/dt) would read ~146 Hz and snap to 120. The rate stays 200, the window spans 200 ms of device time on the grid, and each fixation starts and ends within one interval of the lossless run's.
    #[test]
    fn snapped_rate_survives_scattered_loss() {
        let full = three_fixation_trace();
        // The trace's own edges stay whole: a hole within `interp_edge_samples` of the end is never bridged, lossless or not.
        let edge = |i: usize| i < 5 || i + 5 >= full.len();
        // Scattered: a hashed draw per row, never two adjacent rows.
        let mut dropped_prev = false;
        let lossy: Vec<GazeSampleMm> = full
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                let draw = ((*i as f64 * 12.9898).sin() * 43758.5453).fract().abs();
                let drop = !edge(*i) && !dropped_prev && draw < 0.54;
                dropped_prev = drop;
                !drop
            })
            .map(|(_, s)| *s)
            .collect();
        let lost_share = 1.0 - lossy.len() as f64 / full.len() as f64;
        assert!((lost_share - 0.35).abs() < 0.01, "fixture: {lost_share}");
        let cfg = I2mcConfig::default();
        let rate = GazeRate::of_samples(&lossy);
        assert_eq!(rate.classifier_hz, 200.0);
        let interval = rate.interval_s();
        let (window_n, _, _) = sample_counts(&cfg, rate.classifier_hz);
        let grid = TimeGrid::fill(&lossy, &rate, cfg.max_interp_gap_ms);
        assert!(grid.samples().windows(2).all(|w| !rate.is_hole(w[1].device_ts - w[0].device_ts)), "grid has no holes");
        assert!((window_n as f64 * interval - 0.2).abs() <= interval, "window {window_n} rows");

        let want = own(&full, &cfg);
        let got = classify(&lossy, &cfg, &rate);
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (g, w) in got.iter().zip(&want) {
            assert!((g.start_ts - w.start_ts).abs() <= interval + 1e-9, "start {} vs {}", g.start_ts, w.start_ts);
            assert!((g.end_ts - w.end_ts).abs() <= interval + 1e-9, "end {} vs {}", g.end_ts, w.end_ts);
            // Indices are into the received rows.
            assert_eq!(lossy[g.start_idx].device_ts.secs(), g.start_ts);
            assert_eq!(lossy[g.end_idx].device_ts.secs(), g.end_ts);
        }
    }

    #[test]
    fn classifier_finds_three_planted_fixations() {
        let samples = three_fixation_trace();
        let fixations = own(&samples, &I2mcConfig::default());
        assert_eq!(
            fixations.len(),
            3,
            "expected 3 fixations, got {}: {:?}",
            fixations.len(),
            fixations
                .iter()
                .map(|f| (f.start_ts, f.end_ts, f.duration_ms, f.pos_x_mm, f.pos_y_mm))
                .collect::<Vec<_>>()
        );
        let targets = [(10.0, 10.0), (50.0, 50.0), (100.0, 10.0)];
        for (fx, (tx, ty)) in fixations.iter().zip(targets.iter()) {
            assert!(
                (fx.pos_x_mm - tx).abs() < 3.0,
                "fix pos_x_mm = {}, target = {}",
                fx.pos_x_mm,
                tx
            );
            assert!(
                (fx.pos_y_mm - ty).abs() < 3.0,
                "fix pos_y_mm = {}, target = {}",
                fx.pos_y_mm,
                ty
            );
            assert!(fx.duration_ms >= 60.0, "fix duration = {}", fx.duration_ms);
        }
    }

    /// Non-uniform saccade amplitudes (5-cross: 91 mm centre→corner, 182 mm corner→corner), the failure regime of amplitude-dependent weighting: every saccade detected, five fixations recovered.
    #[test]
    fn five_cross_default_layout_yields_five_fixations() {
        // A4 5-cross in mm, seeded order C→NW→NE→SW→SE (mixes 91 and 182 mm saccades).
        let targets = [
            (148.5, 105.0),
            (74.25, 52.5),
            (222.75, 52.5),
            (74.25, 157.5),
            (222.75, 157.5),
        ];
        let dt = 1.0 / 200.0;
        let mut t = 0.0;
        let mut i = 0usize;
        let mut samples = Vec::new();
        for (k, tgt) in targets.iter().enumerate() {
            for _ in 0..200 {
                let (jx, jy) = jitter(i, 4.0);
                samples.push(sample(t, tgt.0 + jx, tgt.1 + jy));
                t += dt;
                i += 1;
            }
            if k + 1 < targets.len() {
                let next = targets[k + 1];
                for j in 1..=4 {
                    let alpha = f64::from(j) / 5.0;
                    samples.push(sample(
                        t,
                        tgt.0 + alpha * (next.0 - tgt.0),
                        tgt.1 + alpha * (next.1 - tgt.1),
                    ));
                    t += dt;
                    i += 1;
                }
            }
        }
        let fixations = own(&samples, &I2mcConfig::default());
        assert_eq!(
            fixations.len(),
            5,
            "expected 5 fixations on the default 5-cross, got {}: {:?}",
            fixations.len(),
            fixations
                .iter()
                .map(|f| (f.pos_x_mm, f.pos_y_mm, f.duration_ms))
                .collect::<Vec<_>>()
        );
        for (fx, tgt) in fixations.iter().zip(targets.iter()) {
            assert!(
                (fx.pos_x_mm - tgt.0).abs() < 3.0 && (fx.pos_y_mm - tgt.1).abs() < 3.0,
                "fixation ({}, {}) far from target {:?}",
                fx.pos_x_mm,
                fx.pos_y_mm,
                tgt
            );
        }
    }

    /// A lost run during a gaze shift (blink in a saccade) is not interpolated (displacement gate) and does not fuse the flanking fixations.
    #[test]
    fn lost_gap_with_displacement_does_not_fuse_fixations() {
        let mut samples = Vec::new();
        let dt = 1.0 / 200.0;
        let mut t = 0.0;
        let mut i = 0usize;
        for _ in 0..120 {
            let (jx, jy) = jitter(i, 4.0);
            samples.push(sample(t, 10.0 + jx, 10.0 + jy));
            t += dt;
            i += 1;
        }
        // 100 ms lost across a 70 mm shift (> maxdisp 50).
        for _ in 0..20 {
            samples.push(lost(t));
            t += dt;
        }
        for _ in 0..120 {
            let (jx, jy) = jitter(i, 4.0);
            samples.push(sample(t, 60.0 + jx, 60.0 + jy));
            t += dt;
            i += 1;
        }
        let fixations = own(&samples, &I2mcConfig::default());
        assert!(
            fixations.len() >= 2,
            "expected at least 2 fixations, got {}: {:?}",
            fixations.len(),
            fixations
                .iter()
                .map(|f| (f.start_ts, f.end_ts, f.pos_x_mm, f.pos_y_mm))
                .collect::<Vec<_>>()
        );
        for fx in &fixations {
            let lost_in_window = samples[fx.start_idx..=fx.end_idx]
                .iter()
                .filter(|s| s.lost)
                .count();
            assert!(
                lost_in_window < 10,
                "fixation straddles lost gap: {lost_in_window} lost samples in window"
            );
        }
    }

    /// A short lost run WITHOUT displacement (mid-fixation blink) is interpolated through: the fixation survives as one.
    #[test]
    fn lost_gap_without_displacement_keeps_fixation_whole() {
        let mut samples = Vec::new();
        let dt = 1.0 / 200.0;
        let mut t = 0.0;
        let mut i = 0usize;
        for _ in 0..100 {
            let (jx, jy) = jitter(i, 4.0);
            samples.push(sample(t, 30.0 + jx, 30.0 + jy));
            t += dt;
            i += 1;
        }
        // 200 ms of loss, no position change.
        for _ in 0..40 {
            samples.push(lost(t));
            t += dt;
        }
        for _ in 0..100 {
            let (jx, jy) = jitter(i, 4.0);
            samples.push(sample(t, 30.0 + jx, 30.0 + jy));
            t += dt;
            i += 1;
        }
        let fixations = own(&samples, &I2mcConfig::default());
        assert_eq!(
            fixations.len(),
            1,
            "expected one merged fixation across the interpolated gap, got {}: {:?}",
            fixations.len(),
            fixations
                .iter()
                .map(|f| (f.start_ts, f.end_ts, f.pos_x_mm, f.pos_y_mm))
                .collect::<Vec<_>>()
        );
        assert!((fixations[0].pos_x_mm - 30.0).abs() < 3.0);
    }

    /// Disconnect: rows stop for 2 s. Hard-split: no fixation spans the hole, no gaze fabricated across it.
    #[test]
    fn row_gap_from_disconnect_is_never_bridged() {
        let mut samples = Vec::new();
        let dt = 1.0 / 200.0;
        let mut t = 0.0;
        let mut i = 0usize;
        for _ in 0..150 {
            let (jx, jy) = jitter(i, 4.0);
            samples.push(sample(t, 20.0 + jx, 20.0 + jy));
            t += dt;
            i += 1;
        }
        t += 2.0; // 2 s with NO rows at all
        for _ in 0..150 {
            let (jx, jy) = jitter(i, 4.0);
            samples.push(sample(t, 20.0 + jx, 20.0 + jy));
            t += dt;
            i += 1;
        }
        let fixations = own(&samples, &I2mcConfig::default());
        assert!(
            fixations.len() >= 2,
            "disconnect must split the fixation, got {}: {:?}",
            fixations.len(),
            fixations
                .iter()
                .map(|f| (f.start_ts, f.end_ts))
                .collect::<Vec<_>>()
        );
        for fx in &fixations {
            assert!(
                fx.end_ts - fx.start_ts < 1.5,
                "fixation spans the 2 s row gap: {} → {}",
                fx.start_ts,
                fx.end_ts
            );
            assert!(
                fx.duration_ms < 1500.0,
                "duration {} ms includes the row gap",
                fx.duration_ms
            );
        }
    }

    #[test]
    fn pure_noise_yields_no_fixations() {
        let mut samples = Vec::new();
        let dt = 1.0 / 200.0;
        let mut t = 0.0;
        let mut x = 0.0;
        let mut y = 0.0;
        for i in 0..400 {
            x += if i % 2 == 0 { 25.0 } else { -25.0 };
            y += if (i / 3) % 2 == 0 { 20.0 } else { -20.0 };
            samples.push(sample(t, x, y));
            t += dt;
        }
        let fixations = own(&samples, &I2mcConfig::default());
        assert!(
            fixations.len() <= 1,
            "expected <= 1 fixation on pure noise, got {}",
            fixations.len()
        );
    }

    /// Median distance of non-lost samples; the design distance when not positive.
    #[test]
    fn episode_distance_is_the_median_of_the_samples_not_lost() {
        let at = |d: &[(f64, bool)]| {
            let s: Vec<GazeSampleMm> = d
                .iter()
                .enumerate()
                .map(|(i, &(dist, lost))| GazeSampleMm { distance_mm: dist, lost, ..sample(i as f64 * 0.005, 0.0, 0.0) })
                .collect();
            episode_distance_mm(&s)
        };
        assert_eq!(at(&[(900.0, false), (1000.0, false), (1100.0, false), (5000.0, true), (5000.0, true)]), 1000.0);
        assert_eq!(at(&[(900.0, true)]), GV_DESIGN_DISTANCE_MM);
        assert_eq!(at(&[(0.0, false)]), GV_DESIGN_DISTANCE_MM);
        assert_eq!(at(&[(-700.0, false)]), GV_DESIGN_DISTANCE_MM);
        assert_eq!(at(&[]), GV_DESIGN_DISTANCE_MM);
    }

    #[test]
    fn the_cutoff_needs_four_weights_and_uses_the_sample_deviation() {
        assert_eq!(weight_cutoff([1.0, 2.0, f64::NAN, 3.0].iter(), 2.0), None);
        // Mean 2.5, sample variance 5/3.
        let c = weight_cutoff([1.0, 2.0, 3.0, f64::NAN, 4.0].iter(), 2.0).unwrap();
        assert!((c - (2.5 + 2.0 * (5.0f64 / 3.0).sqrt())).abs() < 1e-12, "{c}");
    }

    #[test]
    fn effective_factors_follow_glassestools_schedule() {
        assert_eq!(effective_factors(&[], 200.0, 40), vec![2, 5, 10]);
        assert_eq!(effective_factors(&[], 120.0, 24), vec![2, 3, 5]);
        assert_eq!(effective_factors(&[], 50.0, 10), vec![2, 5]);
        assert_eq!(effective_factors(&[], 60.0, 12), vec![2, 5]);
        assert_eq!(effective_factors(&[], 90.0, 18), vec![2, 3]);
        assert_eq!(effective_factors(&[], 30.0, 6), vec![2, 3]);
        // Explicit override wins; degenerate factors are dropped.
        assert_eq!(effective_factors(&[2, 25], 200.0, 40), vec![2]);
    }

    /// Works at Tobii G3 rates (50 Hz) with the per-frequency schedule.
    #[test]
    fn classifies_at_50_hz() {
        let dt = 1.0 / 50.0;
        let mut samples = Vec::new();
        let mut t = 0.0;
        let mut i = 0usize;
        for _ in 0..50 {
            let (jx, jy) = jitter(i, 4.0);
            samples.push(sample(t, 10.0 + jx, 10.0 + jy));
            t += dt;
            i += 1;
        }
        // one-sample saccade hop at 50 Hz
        samples.push(sample(t, 35.0, 35.0));
        t += dt;
        for _ in 0..50 {
            let (jx, jy) = jitter(i, 4.0);
            samples.push(sample(t, 60.0 + jx, 60.0 + jy));
            t += dt;
            i += 1;
        }
        let fixations = own(&samples, &I2mcConfig::default());
        assert_eq!(
            fixations.len(),
            2,
            "expected 2 fixations at 50 Hz, got {}: {:?}",
            fixations.len(),
            fixations
                .iter()
                .map(|f| (f.pos_x_mm, f.pos_y_mm, f.duration_ms))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn steffen_matches_linear_on_straight_line() {
        let x = [0.0, 1.0, 2.0, 3.0, 4.0];
        let y = [0.0, 2.0, 4.0, 6.0, 8.0];
        let q = [0.5, 1.5, 2.5];
        let out = steffen_interp(&x, &y, &q);
        for (o, expect) in out.iter().zip([1.0, 3.0, 5.0]) {
            assert!((o - expect).abs() < 1e-9, "got {o}, want {expect}");
        }
    }

    #[test]
    fn steffen_is_monotone_on_step() {
        // Steffen guarantees no overshoot on monotone data.
        let x = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0];
        let y = [0.0, 0.0, 0.0, 10.0, 10.0, 10.0];
        let q: Vec<f64> = (0..=50).map(|i| i as f64 * 0.1).collect();
        let out = steffen_interp(&x, &y, &q);
        for o in &out {
            assert!(
                (-1e-9..=10.0 + 1e-9).contains(o),
                "overshoot: {o}"
            );
        }
    }

    /// One edge sample a side gives two anchors, too few for the cubic, and no merge: the gap stays missing. Two a side fill it.
    #[test]
    fn a_gap_needs_three_anchors() {
        let gap = || ([0.0, 1.0, f64::NAN, 3.0, 4.0], [0.0; 5], [false, false, true, false, false]);
        let open = DispGate { gate: Gate::Flat(600.0), seg: &[], max_deg: 89.0 };
        let (mut xs, mut ys, mut missing) = gap();
        interpolate_gaps(&mut xs, &mut ys, &mut missing, 10, 1, open);
        assert!(missing[2] && xs[2].is_nan());
        let (mut xs, mut ys, mut missing) = gap();
        interpolate_gaps(&mut xs, &mut ys, &mut missing, 10, 2, open);
        assert!(!missing[2] && (xs[2] - 2.0).abs() < 1e-9, "{xs:?}");
    }

    /// Data shorter than one window is never tested: every weight is NaN.
    #[test]
    fn data_shorter_than_a_window_has_no_weights() {
        let xs = [0.0, 0.0, 9.0, 9.0];
        let w = two_cluster_weighting(&xs, &xs, &[false; 4], 4, 1, &[2]);
        assert!(w.iter().all(|w| w.is_nan()), "{w:?}");
        let xs = [0.0, 0.0, 9.0, 9.0, 9.0];
        let w = two_cluster_weighting(&xs, &xs, &[false; 5], 4, 1, &[2]);
        assert!(w[..4].iter().all(|w| w.is_finite()), "{w:?}");
    }

    #[test]
    fn kmeans_labels_split_two_blobs() {
        let mut pts = Vec::new();
        for i in 0..10 {
            let (jx, jy) = jitter(i, 1.0);
            pts.push((0.0 + jx, 0.0 + jy));
        }
        for i in 10..20 {
            let (jx, jy) = jitter(i, 1.0);
            pts.push((50.0 + jx, 50.0 + jy));
        }
        let labels = kmeans2_labels(&pts);
        let first = labels[0];
        assert!(labels[..10].iter().all(|&l| l == first));
        assert!(labels[10..].iter().all(|&l| l != first));
    }

    /// The angular defaults reproduce glassesTools' poster-mm figures
    /// exactly at glassesValidator's 60 cm design distance.
    #[test]
    fn angular_defaults_reproduce_glassestools_mm_at_design_distance() {
        let cfg = I2mcConfig::default();
        let merge = deg_to_surface_mm(cfg.merge_dist_deg, GV_DESIGN_DISTANCE_MM);
        let disp = deg_to_surface_mm(cfg.max_disp_deg, GV_DESIGN_DISTANCE_MM);
        assert!((merge - 20.0).abs() < 1e-9, "merge = {merge}");
        assert!((disp - 50.0).abs() < 1e-9, "disp = {disp}");
        assert!((cfg.merge_dist_deg - 1.909_152).abs() < 1e-5);
        assert!((cfg.max_disp_deg - 4.763_642).abs() < 1e-5);
    }

    /// Same trace in mm from farther is a different classifier: three fixations 56.6 mm apart with 20 ms saccades are three at 60 cm (1.9° = 20 mm) and one at 3 m. Distance comes from each sample's pose only.
    #[test]
    fn spatial_thresholds_scale_with_viewing_distance() {
        let samples = three_fixation_trace();
        let cfg = I2mcConfig::default();
        assert_eq!(own(&samples, &cfg).len(), 3);
        let far: Vec<GazeSampleMm> =
            samples.iter().map(|s| GazeSampleMm { t_obj_to_cam: [0.0, 0.0, 3000.0], ..*s }).collect();
        assert_eq!(own(&far, &cfg).len(), 1);
        assert!((episode_distance_mm(&samples) - 600.0).abs() < 1e-9);
    }

    /// Surface y step subtending `deg` from `aim` under `pose`, by bisection.
    fn y_step_for(pose: &GazeSampleMm, aim: (f64, f64), deg: f64) -> f64 {
        let (mut lo, mut hi) = (0.0, 2000.0);
        for _ in 0..200 {
            let mid = 0.5 * (lo + hi);
            if pose.angle_deg(aim, (aim.0, aim.1 + mid)) < deg {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        0.5 * (lo + hi)
    }

    /// Fixations at `points` (surface mm), 200 samples each with 1 mm jitter, 20 ms saccades, every sample under `pose_at`.
    fn fixations_at(points: &[(f64, f64)], pose_at: impl Fn(f64, (f64, f64)) -> GazeSampleMm) -> Vec<GazeSampleMm> {
        let dt = 1.0 / 200.0;
        let mut out = Vec::new();
        let mut i = 0usize;
        for (k, &p) in points.iter().enumerate() {
            if k > 0 {
                let q = points[k - 1];
                for a in 1..=4 {
                    let f = f64::from(a) / 5.0;
                    out.push(pose_at(i as f64 * dt, (q.0 + f * (p.0 - q.0), q.1 + f * (p.1 - q.1))));
                    i += 1;
                }
            }
            for _ in 0..200 {
                let (jx, jy) = jitter(i, 1.0);
                out.push(pose_at(i as f64 * dt, (p.0 + jx, p.1 + jy)));
                i += 1;
            }
        }
        out
    }

    /// Tilted 60° table (line of sight 600 mm, perpendicular 300 mm): looks 1.5° apart are one fixation, 2.5° two. Converting 1.91° at the perpendicular 300 mm (10 mm) split the 1.5° pair (~31 mm).
    #[test]
    fn a_tilted_surface_merges_at_the_visual_angle() {
        let cfg = I2mcConfig::default();
        let aim = (0.0, 0.0);
        let pose = tilted(0.0, aim, 60.0, 600.0, aim);
        let at = |t: f64, xy: (f64, f64)| tilted(t, xy, 60.0, 600.0, aim);
        for (deg, expected) in [(1.5, 1), (2.5, 2)] {
            let step = y_step_for(&pose, aim, deg);
            let samples = fixations_at(&[aim, (aim.0, aim.1 + step)], at);
            assert_eq!(own(&samples, &cfg).len(), expected, "{deg}° apart ({step:.1} mm)");
        }
        // Positive control: a fixed-mm rule (1.91° as mm at the perpendicular distance) splits the 1.5° pair.
        let step = y_step_for(&pose, aim, 1.5);
        assert!(step > 25.0, "fixture: the 1.5° pair is {step:.1} mm apart");
        let samples = fixations_at(&[aim, (aim.0, aim.1 + step)], at);
        assert_eq!(classify_with(&samples, std::slice::from_ref(&(0..samples.len())), &cfg, &GazeRate::of_samples(&samples), Gate::Flat(episode_distance_mm(&samples))).len(), 2);
    }

    /// Same surface: a lost run across 3° of gaze motion is bridged (gate 4.76°), 6° is not. A fixed-mm gate at 300 mm perpendicular would be 25 mm; 3° along the tilted axis is ~63.
    #[test]
    fn a_tilted_surface_bridges_gaps_at_the_visual_angle() {
        let aim = (0.0, 0.0);
        let pose = tilted(0.0, aim, 60.0, 600.0, aim);
        let max_deg = I2mcConfig::default().max_disp_deg;
        let gap_after = |deg: f64, gate: Gate| {
            let step = y_step_for(&pose, aim, deg);
            let ys: Vec<f64> = (0..12).map(|i| if i < 4 { 0.0 } else if i < 8 { f64::NAN } else { step }).collect();
            let seg: Vec<GazeSampleMm> = ys
                .iter()
                .enumerate()
                .map(|(i, &y)| GazeSampleMm { lost: y.is_nan(), ..tilted(i as f64 * 0.005, (0.0, y), 60.0, 600.0, aim) })
                .collect();
            let mut xs: Vec<f64> = ys.iter().map(|y| if y.is_nan() { f64::NAN } else { 0.0 }).collect();
            let mut ys = ys;
            let mut missing: Vec<bool> = seg.iter().map(|s| s.lost).collect();
            interpolate_gaps(&mut xs, &mut ys, &mut missing, 10, 2, DispGate { gate, seg: &seg, max_deg });
            !missing.iter().any(|&m| m)
        };
        assert!(gap_after(3.0, Gate::Pose), "3° is under the 4.76° gate");
        assert!(!gap_after(6.0, Gate::Pose), "6° is over it");
        // Positive control: the fixed-mm rule at the perpendicular 300 mm.
        assert!(!gap_after(3.0, Gate::Flat(300.0)));
    }

    /// Leaning back mid-stream, 450 then 1000 mm head-on: in each half 1.5° is one fixation, 2.5° two. One median distance (725 mm) made the far 1.5° pair two and the near 2.5° pair one.
    #[test]
    fn a_distance_change_inside_a_stimulus_does_not_move_the_thresholds() {
        let cfg = I2mcConfig::default();
        let half = |d: f64, t0: f64| {
            let pose = tilted(0.0, (0.0, 0.0), 0.0, d, (0.0, 0.0));
            let s15 = y_step_for(&pose, (0.0, 0.0), 1.5);
            let far = y_step_for(&pose, (0.0, 0.0), 10.0);
            let s25 = y_step_for(&pose, (0.0, far), 2.5);
            let points = [(0.0, 0.0), (0.0, s15), (0.0, far), (0.0, far + s25)];
            fixations_at(&points, |t, xy| tilted(t0 + t, xy, 0.0, d, (0.0, 0.0)))
        };
        let near = half(450.0, 0.0);
        let t_far = near.last().unwrap().device_ts.secs() + 0.5;
        let mut samples = near.clone();
        samples.extend(half(1000.0, t_far));
        let per_half = |fx: &[Fixation]| {
            let n = fx.iter().filter(|f| f.end_idx < near.len()).count();
            (n, fx.len() - n)
        };
        assert_eq!(per_half(&own(&samples, &cfg)), (3, 3), "each half: 1.5° pair merged, 2.5° pair split");
        // Positive control: one median distance for the stream.
        let median = episode_distance_mm(&samples);
        assert!((median - 725.0).abs() < 1e-9);
        let one = classify_with(&samples, std::slice::from_ref(&(0..samples.len())), &cfg, &GazeRate::of_samples(&samples), Gate::Flat(median));
        assert_eq!(per_half(&one), (2, 4), "the median distance gets both halves wrong");
    }

    /// A gate no sample can measure is not met: looks 0.5° apart with zeroed poses stay two fixations, a gap between them is not bridged. Lost boundary samples are skipped for the next real one.
    #[test]
    fn a_gate_without_a_pose_neither_merges_nor_bridges() {
        let cfg = I2mcConfig::default();
        let aim = (0.0, 0.0);
        let zeroed = |t: f64, xy: (f64, f64)| GazeSampleMm { r_obj_to_cam: [0.0; 9], ..tilted(t, xy, 0.0, 600.0, aim) };
        let posed = |t: f64, xy: (f64, f64)| tilted(t, xy, 0.0, 600.0, aim);
        let step = y_step_for(&posed(0.0, aim), aim, 0.5);
        assert_eq!(own(&fixations_at(&[aim, (0.0, step)], posed), &cfg).len(), 1, "with a pose: merged");
        assert_eq!(own(&fixations_at(&[aim, (0.0, step)], zeroed), &cfg).len(), 2, "without: not merged");
        assert!(zeroed(0.0, aim).angle_deg(aim, (0.0, step)).is_nan());
        let mut lost_one = posed(0.0, aim);
        lost_one.lost = true;
        assert!(lost_one.angle_deg(aim, (0.0, step)).is_nan());
        let all_lost = [lost_one; 4];
        assert!(Gate::Pose.deg(&all_lost, (0..2).rev(), 2..4, aim, (0.0, step)).is_nan());
        let mut seg = all_lost.to_vec();
        seg.push(posed(0.0, aim));
        let d = Gate::Pose.deg(&seg, (0..2).rev(), 2..5, aim, (0.0, step));
        assert!((d - 0.5).abs() < 1e-6, "skips lost samples to a real one: {d}");
        // Bridging: a 0.5° gap is bridged under a pose, never without one.
        let bridged = |pose: &dyn Fn(f64, (f64, f64)) -> GazeSampleMm| {
            let ys: Vec<f64> = (0..12).map(|i| if i < 4 { 0.0 } else if i < 8 { f64::NAN } else { step }).collect();
            let seg: Vec<GazeSampleMm> = ys
                .iter()
                .enumerate()
                .map(|(i, &y)| GazeSampleMm { lost: y.is_nan(), ..pose(i as f64 * 0.005, (0.0, if y.is_nan() { 0.0 } else { y })) })
                .collect();
            let mut xs: Vec<f64> = ys.iter().map(|y| if y.is_nan() { f64::NAN } else { 0.0 }).collect();
            let mut ys = ys;
            let mut missing: Vec<bool> = seg.iter().map(|s| s.lost).collect();
            let max_deg = cfg.max_disp_deg;
            interpolate_gaps(&mut xs, &mut ys, &mut missing, 10, 2, DispGate { gate: Gate::Pose, seg: &seg, max_deg });
            !missing.iter().any(|&m| m)
        };
        assert!(bridged(&posed), "with a pose: bridged");
        assert!(!bridged(&zeroed), "without: never bridged");
    }

    /// The two sides of a boundary can differ (head moved during the saccade or blink): the larger angle decides, either order. Two looks 1.5° apart from 600 mm are 3° from 300 mm; one look seen from each stay two.
    #[test]
    fn a_gate_measured_from_two_sides_takes_the_larger_angle() {
        let cfg = I2mcConfig::default();
        let aim = (0.0, 0.0);
        let step = y_step_for(&tilted(0.0, aim, 0.0, 600.0, aim), aim, 1.5);
        let near_far = |first: f64, second: f64| {
            let samples = fixations_at(&[aim, (0.0, step)], |t, xy| tilted(t, xy, 0.0, 600.0, aim));
            let split = samples.iter().position(|s| s.y_mm > step / 2.0).unwrap();
            samples
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let d = if i < split { first } else { second };
                    GazeSampleMm { t_obj_to_cam: [0.0, 0.0, d], ..*s }
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(own(&near_far(600.0, 600.0), &cfg).len(), 1, "fixture: 1.5° from both sides merges");
        assert_eq!(own(&near_far(600.0, 300.0), &cfg).len(), 2);
        assert_eq!(own(&near_far(300.0, 600.0), &cfg).len(), 2);
        let seg = near_far(600.0, 300.0);
        let split = seg.iter().position(|s| s.t_obj_to_cam[2] == 300.0).unwrap();
        let d = Gate::Pose.deg(&seg, (0..split).rev(), split..seg.len(), aim, (0.0, step));
        let from_near = seg[split].angle_deg(aim, (0.0, step));
        assert!((d - from_near).abs() < 1e-12 && from_near > 2.9, "the 300 mm side decides: {d}");
    }

    /// An all-lost trace has no distance; the design distance stands in.
    #[test]
    fn episode_distance_falls_back_to_design_distance() {
        let samples: Vec<GazeSampleMm> = (0..8).map(|i| lost(f64::from(i) * 0.005)).collect();
        assert!((episode_distance_mm(&samples) - GV_DESIGN_DISTANCE_MM).abs() < 1e-9);
        assert!(own(&samples, &I2mcConfig::default()).is_empty());
    }
}
