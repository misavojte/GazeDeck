//! How late scene stamps run against gaze stamps, measured on a target the wearer holds while the head turns: [`TargetLag`].
//!
//! The nodding task fixes the target (the middle validation point); its direction in the scene camera is known from the surface pose at every instant, so every sample of the step is fitted to it at once (as gazeMapper's manual sync, Niehorster et al. 2025). [`super::SceneLag`] scores short fixation windows and needs far more nodding for the same interval.
//!
//! Per camera axis, `θ_g` gaze angle, `θ_T` target angle under the pose at the gaze stamp plus `δ`:
//!
//! `θ_g(t) = a_r + b·t + g·θ_T(t + δ)`
//!
//! `a_r` offset of run `r` (one fixation of the point: with gain under 1 each fixation holds it at its own offset; one offset for all read as -0.6 ms on replayed heads), `b` slow drift, `g` VOR gain. Lag = `δ` of least squares. Samples off the fit by more than `trim_deg` (look away, saccade, eye at its eccentric limit) are dropped and the fit repeated to a stable set. Interval: the wider of a delete-one-block jackknife (where the information sits) and a Newey-West sandwich (noise correlation).
//!
//! Runs once over a finished step, not per sample.

use nalgebra::{Matrix2, Matrix3, Vector2, Vector3};

use crate::clock::DeviceTime;

use super::{config::poses_gap_free, SurfacePose};

/// Thresholds; defaults are the measured ones.
#[derive(Clone, Copy, Debug)]
pub struct TargetLagConfig {
    /// Candidate lags span `±range_s`, as [`super::SceneLagConfig::range_s`].
    pub range_s: f64,
    /// Search grid step, then the refinement step.
    pub coarse_step_s: f64,
    pub step_s: f64,
    /// Largest pose gap a sample may be interpolated across, at every candidate lag.
    /// See `poses_gap_free`.
    pub max_pose_gap_s: f64,
    /// A sample further than this from the fit is dropped.
    pub trim_deg: f64,
    /// First cut, around the median offset, before any fit.
    pub first_trim_deg: f64,
    /// Trim is at least this many times the held samples' median distance from the fit.
    pub noise_trim: f64,
    pub max_iters: usize,
    /// Held samples further apart than this belong to two runs (the eyes left the point).
    pub run_gap_s: f64,
    /// Second pass half-window around the first answer, seconds; 0 for one pass. Bracketing over ±150 ms threw away gaze around every two dropped frames: 20 % drops, 5 of 60 steps good on one pass, 13 on two (`examples/nod_truth.rs`).
    pub local_s: f64,
    /// Jackknife blocks. 0.5 s covered the truth 87 % of the time on a replayed real head; 1.0 s, 93 to 98 %.
    pub block_s: f64,
    /// Newey-West bandwidth: how long the gaze noise stays correlated.
    pub bandwidth_s: f64,
    pub min_samples: usize,
    /// VOR gains a held target can show, on an axis whose target spreads at least `gated_swing_deg`. Outside it the eyes were not on the target: gaze still in the head fits any head turn with gain near 0 (one stretch read 0.32 and a lag 29 ms off).
    pub gain_min: f64,
    pub gain_max: f64,
    pub gated_swing_deg: f64,
    /// An axis whose target direction spreads less than this (std over held samples) is fitted with gain 1: a free gain there is undetermined.
    pub min_axis_swing_deg: f64,
}

impl Default for TargetLagConfig {
    fn default() -> Self {
        Self {
            range_s: 0.150,
            coarse_step_s: 0.004,
            step_s: 0.001,
            max_pose_gap_s: 0.070,
            trim_deg: 2.0,
            first_trim_deg: 8.0,
            noise_trim: 2.5,
            max_iters: 8,
            run_gap_s: 0.05,
            block_s: 1.0,
            local_s: 0.04,
            bandwidth_s: 0.5,
            min_samples: 100,
            gain_min: 0.7,
            gain_max: 1.5,
            gated_swing_deg: 3.0,
            min_axis_swing_deg: 1.0,
        }
    }
}

/// Add `lag_s` to gaze stamps before anchoring them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TargetLagEstimate {
    pub lag_s: f64,
    /// 95 % interval.
    pub ci_low_s: f64,
    pub ci_high_s: f64,
    /// VOR gain per camera axis, horizontal then vertical; NaN (fitted at 1) on an axis the target did not move on (`min_axis_swing_deg`).
    pub gain: [f64; 2],
    /// Samples kept by the fit, and given to it.
    pub held: usize,
    pub samples: usize,
    /// Fixations of the point among the held samples.
    pub runs: usize,
    /// Target direction spread per axis over held samples (std), degrees.
    pub swing_deg: [f64; 2],
    /// Path of the target direction in the camera within the runs, degrees: the head turn the estimate rests on.
    pub head_deg: f64,
    pub rms_deg: f64,
    pub blocks: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TargetLag {
    cfg: TargetLagConfig,
}

/// Raw per-axis sums over samples: `n, Σt, Σθ, Σy, Σt², Σtθ, Σθ², Σty, Σθy, Σy²`; `θ` target angle, `y` gaze angle.
#[derive(Clone, Copy, Default)]
struct Raw([[f64; 10]; 2]);

impl Raw {
    fn add(&mut self, t: f64, th: [f64; 2], y: [f64; 2]) {
        for k in 0..2 {
            let (x, v) = (th[k], y[k]);
            let m = &mut self.0[k];
            for (s, a) in m.iter_mut().zip([1.0, t, x, v, t * t, t * x, x * x, t * v, x * v, v * v]) {
                *s += a;
            }
        }
    }

    fn minus(&self, o: &Self) -> Self {
        let mut r = *self;
        for k in 0..2 {
            for j in 0..10 {
                r.0[k][j] -= o.0[k][j];
            }
        }
        r
    }

    /// Moments about this run's own means, per axis: `tt, tθ, θθ, ty, θy, yy`.
    fn centred(&self) -> Centred {
        let mut c = Centred::default();
        for k in 0..2 {
            let [n, st, sx, sy, stt, stx, sxx, sty, sxy, syy] = self.0[k];
            if n < 1.0 {
                continue;
            }
            c.0[k] = [stt - st * st / n, stx - st * sx / n, sxx - sx * sx / n, sty - st * sy / n, sxy - sx * sy / n, syy - sy * sy / n];
        }
        c
    }
}

#[derive(Clone, Copy, Default)]
struct Centred([[f64; 6]; 2]);

impl Centred {
    fn add(&mut self, o: &Self) {
        for k in 0..2 {
            for j in 0..6 {
                self.0[k][j] += o.0[k][j];
            }
        }
    }

    fn sub(&mut self, o: &Self) {
        for k in 0..2 {
            for j in 0..6 {
                self.0[k][j] -= o.0[k][j];
            }
        }
    }

    /// Drift and gain `[b, g]` per axis, and the residual sum of squares over the axes. An axis with `fit_gain` false is fitted at `g = 1` (its target barely moves; a free gain would be an offset again). `None` when an axis is degenerate.
    fn solve(&self, fit_gain: [bool; 2]) -> Option<([[f64; 2]; 2], f64)> {
        let mut coef = [[0.0; 2]; 2];
        let mut rss = 0.0;
        for k in 0..2 {
            let [tt, tx, xx, ty, xy, yy] = self.0[k];
            if fit_gain[k] {
                let b = Matrix2::new(tt, tx, tx, xx).cholesky()?.solve(&Vector2::new(ty, xy));
                coef[k] = [b[0], b[1]];
                rss += yy - b[0] * ty - b[1] * xy;
            } else {
                let (ty2, yy2) = (ty - tx, yy - 2.0 * xy + xx);
                if tt <= 0.0 {
                    return None;
                }
                let b = ty2 / tt;
                coef[k] = [b, 1.0];
                rss += yy2 - b * ty2;
            }
        }
        coef.iter().flatten().all(|v| v.is_finite()).then_some((coef, rss.max(0.0)))
    }
}

/// Runs of the held samples: `run[i]` is sample `i`'s run, `None` when not held. A run breaks where held samples are more than `gap_s` apart (eyes away, back at a new offset). A lone sample over the trim does not break it: split there, real nodding fell into 0.5 s runs whose vertical gain no fit could fix.
fn runs(ts: &[f64], held: &[bool], gap_s: f64) -> (Vec<Option<usize>>, usize) {
    let mut out = vec![None; ts.len()];
    let mut n = 0;
    let mut last: Option<usize> = None;
    for i in 0..ts.len() {
        if !held[i] {
            continue;
        }
        let same = last.is_some_and(|j| ts[i] - ts[j] <= gap_s);
        if !same {
            n += 1;
        }
        out[i] = Some(n - 1);
        last = Some(i);
    }
    (out, n)
}

impl TargetLag {
    #[must_use]
    pub fn new(cfg: TargetLagConfig) -> Self {
        Self { cfg }
    }

    #[must_use]
    pub fn config(&self) -> &TargetLagConfig {
        &self.cfg
    }

    /// Lag at which `gazes` (sorted by stamp) hold `target_mm` (surface mm) best; `anchors` are the target surface's accepted poses sorted by stamp. `None` when fewer than `min_samples` are held or the fit is degenerate.
    #[must_use]
    pub fn estimate(
        &self,
        gazes: &[super::LagGaze],
        anchors: &[SurfacePose],
        k_inv: &Matrix3<f64>,
        target_mm: (f64, f64),
    ) -> Option<TargetLagEstimate> {
        let r = self.cfg.range_s;
        let first = self.fit_within(gazes, anchors, k_inv, target_mm, (-r, r))?;
        if self.cfg.local_s <= 0.0 {
            return Some(first);
        }
        // Again, over only the lags around the first answer: a sample needs poses across `±local_s`, not the whole grid, so gaze around a dropped frame comes back.
        let w = (first.lag_s - self.cfg.local_s, first.lag_s + self.cfg.local_s);
        match self.fit_within(gazes, anchors, k_inv, target_mm, w) {
            Some(e) if (e.lag_s - w.0).min(w.1 - e.lag_s) > 2.0 * self.cfg.coarse_step_s => Some(e),
            _ => Some(first),
        }
    }

    /// Samples with poses gap-free over every lag the fit may score: `window` plus one coarse step, where the refine grid reaches.
    fn bracketed_gazes<'a>(&'a self, gazes: &'a [super::LagGaze], ts: &'a [f64], window: (f64, f64)) -> impl Iterator<Item = &'a super::LagGaze> + 'a {
        let c = &self.cfg;
        gazes.iter().filter(move |g| {
            let t = g.ts.secs();
            poses_gap_free(ts, t + window.0 - c.coarse_step_s, t + window.1 + c.coarse_step_s, c.max_pose_gap_s)
        })
    }

    /// [`Self::estimate`] over the candidate lags `window`, seconds.
    fn fit_within(
        &self,
        gazes: &[super::LagGaze],
        anchors: &[SurfacePose],
        k_inv: &Matrix3<f64>,
        target_mm: (f64, f64),
        window: (f64, f64),
    ) -> Option<TargetLagEstimate> {
        let c = &self.cfg;
        let ts: Vec<f64> = anchors.iter().map(|a| a.device_ts().secs()).collect();
        let target = Vector3::new(target_mm.0, target_mm.1, 0.0);
        // Samples bracketed at every candidate lag: lag-independent, so every candidate is scored on the same samples.
        let pts: Vec<(f64, [f64; 2])> = self
            .bracketed_gazes(gazes, &ts, window)
            .filter_map(|g| {
                let r = k_inv * Vector3::new(g.x_px, g.y_px, 1.0);
                let a = angles(&r);
                (r.z > 0.0 && a.iter().all(|v| v.is_finite())).then_some((g.ts.secs(), a))
            })
            .collect();
        if pts.len() < c.min_samples {
            return None;
        }
        let stamps: Vec<f64> = pts.iter().map(|p| p.0).collect();
        let t_mean = stamps.iter().sum::<f64>() / stamps.len() as f64;
        let target_at = |t: f64| -> [f64; 2] {
            let k = ts.partition_point(|&p| p <= t).clamp(1, ts.len() - 1);
            let pose = anchors[k - 1].interpolate(&anchors[k], DeviceTime(t));
            let r = Matrix3::from_row_slice(&pose.r_row_major());
            angles(&(r * target + Vector3::from_row_slice(&pose.t_array())))
        };
        let thetas = |d: f64| -> Vec<[f64; 2]> { pts.iter().map(|p| target_at(p.0 + d)).collect() };
        let run_sums = |th: &[[f64; 2]], run: &[Option<usize>], n_runs: usize| -> Vec<Raw> {
            let mut r = vec![Raw::default(); n_runs];
            for (i, p) in pts.iter().enumerate() {
                if let Some(k) = run[i] {
                    r[k].add(p.0 - t_mean, th[i], p.1);
                }
            }
            r
        };
        let centred = |raws: &[Raw]| {
            let mut s = Centred::default();
            for r in raws {
                s.add(&r.centred());
            }
            s
        };
        let grid = |step: f64, lo: f64, hi: f64| -> Vec<f64> {
            let n = ((hi - lo) / step).round() as i64;
            (0..=n).map(|i| lo + i as f64 * step).filter(|d| d.abs() <= c.range_s + 1e-9).collect()
        };
        let coarse = grid(c.coarse_step_s, window.0, window.1);
        let coarse_th: Vec<Vec<[f64; 2]>> = coarse.iter().map(|&d| thetas(d)).collect();

        // First cut: around the median offset at the coarse lag whose median distance is least (not zero lag: the start, and the held set, would depend on where the stamps sit).
        let dist = |p: &[f64; 2], t: &[f64; 2], o: [f64; 2]| ((p[0] - t[0] - o[0]).powi(2) + (p[1] - t[1] - o[1]).powi(2)).sqrt();
        let first = |th: &[[f64; 2]]| -> ([f64; 2], f64) {
            let off = [0, 1].map(|k| median(pts.iter().zip(th).map(|(p, t)| p.1[k] - t[k]).collect()));
            (off, median(pts.iter().zip(th).map(|(p, t)| dist(&p.1, t, off)).collect()))
        };
        let th0 = coarse_th.iter().min_by(|a, b| first(a).1.total_cmp(&first(b).1))?;
        let off = first(th0).0;
        let mut held: Vec<bool> = pts.iter().zip(th0).map(|(p, t)| dist(&p.1, t, off).to_degrees() < c.first_trim_deg).collect();
        let fit_gain = [0, 1].map(|k| {
            let v: Vec<f64> = th0.iter().zip(&held).filter(|(_, &h)| h).map(|(t, _)| t[k]).collect();
            let m = v.iter().sum::<f64>() / v.len().max(1) as f64;
            (v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / v.len().max(1) as f64).sqrt().to_degrees() >= c.min_axis_swing_deg
        });

        // Fit on the coarse grid, refine around its minimum, re-trim, until the held set is stable. The trim tightens in stages, each from the last fit: cutting straight to `trim_deg` settled one recording's step in a second solution (vertical gain 1.4, half the head turn) depending on where its stamps sat.
        let mut best = None;
        let stages = [4.0 * c.trim_deg, 2.0 * c.trim_deg, c.trim_deg];
        let schedule = stages.iter().flat_map(|&trim| std::iter::repeat_n(trim, c.max_iters));
        let mut settled: Option<f64> = None;
        for trim in schedule {
            if settled == Some(trim) {
                continue;
            }
            if held.iter().filter(|&&h| h).count() < c.min_samples {
                return None;
            }
            let (run, n_runs) = runs(&stamps, &held, c.run_gap_s);
            let score = |th: &[[f64; 2]]| -> Option<(f64, [[f64; 2]; 2], Vec<Raw>)> {
                let raws = run_sums(th, &run, n_runs);
                let (coef, rss) = centred(&raws).solve(fit_gain)?;
                Some((rss, coef, raws))
            };
            let d_coarse = coarse
                .iter()
                .zip(&coarse_th)
                .filter_map(|(&d, th)| score(th).map(|s| (d, s.0)))
                .min_by(|a, b| a.1.total_cmp(&b.1))?
                .0;
            let (d, th, coef, raws) = grid(c.step_s, d_coarse - c.coarse_step_s, d_coarse + c.coarse_step_s)
                .into_iter()
                .filter_map(|d| {
                    let th = thetas(d);
                    score(&th).map(|(rss, coef, raws)| (d, th, coef, raws, rss))
                })
                .min_by(|a, b| a.4.total_cmp(&b.4))
                .map(|(d, th, coef, raws, _)| (d, th, coef, raws))?;
            // Each run's offset, then every sample's residual against it; a sample outside the runs is judged against the nearest run before it.
            let offsets: Vec<[f64; 2]> = raws
                .iter()
                .map(|r| [0, 1].map(|k| {
                    let m = r.0[k];
                    (m[3] - coef[k][0] * m[1] - coef[k][1] * m[2]) / m[0].max(1.0)
                }))
                .collect();
            let mut last_run = 0;
            let resid: Vec<f64> = (0..pts.len())
                .map(|i| {
                    let r = run[i].unwrap_or(last_run);
                    last_run = r;
                    let o = offsets.get(r).copied().unwrap_or([0.0; 2]);
                    let tc = pts[i].0 - t_mean;
                    let e = [0, 1].map(|k| pts[i].1[k] - (o[k] + coef[k][0] * tc + coef[k][1] * th[i][k]));
                    e[0].hypot(e[1]).to_degrees()
                })
                .collect();
            // Never closer than `noise_trim` times the held samples' median distance (~3 sigma): a trim inside the noise confirms the current lag (at 1° of noise a fixed 2° trim held one step 25 ms off).
            let scale = median((0..pts.len()).filter(|&i| held[i]).map(|i| resid[i]).collect());
            let cut = trim.max(c.noise_trim * scale);
            let next: Vec<bool> = resid.iter().map(|&e| e < cut).collect();
            let stable = next == held;
            best = Some(d);
            held = next;
            if stable {
                if trim == c.trim_deg {
                    break;
                }
                settled = Some(trim);
            }
        }
        let n_held = held.iter().filter(|&&h| h).count();
        if n_held < c.min_samples {
            return None;
        }
        let center = best?;
        let (run, n_runs) = runs(&stamps, &held, c.run_gap_s);

        // Refine on a local grid, with sums per run and per (run, block) cell for the jackknife.
        let local = grid(c.step_s, (center - 8.0 * c.coarse_step_s).max(window.0), (center + 8.0 * c.coarse_step_s).min(window.1));
        let local_th: Vec<Vec<[f64; 2]>> = local.iter().map(|&d| thetas(d)).collect();
        let t0 = stamps[0];
        let block_of: Vec<usize> = stamps.iter().map(|t| ((t - t0) / c.block_s).floor() as usize).collect();
        let n_blocks = block_of.last().map_or(0, |b| b + 1);
        let mut cell_index: Vec<Vec<usize>> = vec![Vec::new(); n_blocks];
        for i in 0..pts.len() {
            if let Some(r) = run[i] {
                if !cell_index[block_of[i]].contains(&r) {
                    cell_index[block_of[i]].push(r);
                }
            }
        }
        struct AtLag {
            raws: Vec<Raw>,
            total: Centred,
            cells: Vec<Vec<Raw>>,
        }
        let at_lag: Vec<AtLag> = local_th
            .iter()
            .map(|th| {
                let raws = run_sums(th, &run, n_runs);
                let total = centred(&raws);
                let mut cells: Vec<Vec<Raw>> = cell_index.iter().map(|rs| vec![Raw::default(); rs.len()]).collect();
                for i in 0..pts.len() {
                    if let Some(r) = run[i] {
                        let b = block_of[i];
                        let j = cell_index[b].iter().position(|&x| x == r).expect("indexed");
                        cells[b][j].add(pts[i].0 - t_mean, th[i], pts[i].1);
                    }
                }
                AtLag { raws, total, cells }
            })
            .collect();
        let lag_of = |s: &dyn Fn(&AtLag) -> Centred| -> Option<f64> {
            let rss: Vec<Option<f64>> = at_lag.iter().map(|a| s(a).solve(fit_gain).map(|r| r.1)).collect();
            let (i, _) = rss.iter().enumerate().filter_map(|(i, r)| r.map(|r| (i, r))).min_by(|a, b| a.1.total_cmp(&b.1))?;
            Some(parabola(&local, &rss, i))
        };
        let lag = lag_of(&|a| a.total)?;
        let used: Vec<usize> = (0..n_blocks).filter(|&b| !cell_index[b].is_empty()).collect();
        let without = |a: &AtLag, b: usize| -> Centred {
            let mut s = a.total;
            for (j, &r) in cell_index[b].iter().enumerate() {
                s.sub(&a.raws[r].centred());
                s.add(&a.raws[r].minus(&a.cells[b][j]).centred());
            }
            s
        };
        let jack_half = if used.len() >= 3 {
            let th: Vec<f64> = used.iter().filter_map(|&b| lag_of(&|a| without(a, b))).collect();
            if th.len() == used.len() {
                let n = th.len() as f64;
                let m = th.iter().sum::<f64>() / n;
                let se = ((n - 1.0) / n * th.iter().map(|x| (x - m).powi(2)).sum::<f64>()).sqrt();
                student_t975(th.len() - 1) * se
            } else {
                f64::INFINITY
            }
        } else {
            f64::INFINITY
        };

        // Newey-West: the lag's score, the Jacobian residualised on the run offsets, drift and target angle.
        let li = local.iter().position(|&d| (d - lag).abs() <= 0.5 * c.step_s + 1e-12).unwrap_or(local.len() / 2);
        let (coef, rss) = at_lag[li].total.solve(fit_gain)?;
        let (lo_i, hi_i) = (li.saturating_sub(1), (li + 1).min(local.len() - 1));
        let span = local[hi_i] - local[lo_i];
        let mut score = vec![0.0; pts.len()];
        let mut info = 0.0;
        for k in 0..2 {
            let g = coef[k][1];
            let jac: Vec<f64> = (0..pts.len()).map(|i| g * (local_th[hi_i][i][k] - local_th[lo_i][i][k]) / span).collect();
            let mut mean = vec![[0.0_f64; 5]; n_runs];
            for i in 0..pts.len() {
                if let Some(r) = run[i] {
                    let v = [1.0, pts[i].0 - t_mean, local_th[li][i][k], jac[i], pts[i].1[k]];
                    for (m, x) in mean[r].iter_mut().zip(v) {
                        *m += x;
                    }
                }
            }
            for m in &mut mean {
                let n = m[0].max(1.0);
                for x in &mut m[1..] {
                    *x /= n;
                }
            }
            let (mut a, mut rhs) = (Matrix2::zeros(), Vector2::zeros());
            for i in 0..pts.len() {
                if let Some(r) = run[i] {
                    let m = mean[r];
                    let (tc, xc, jc) = (pts[i].0 - t_mean - m[1], local_th[li][i][k] - m[2], jac[i] - m[3]);
                    let x = Vector2::new(tc, if fit_gain[k] { xc } else { 0.0 });
                    a += x * x.transpose();
                    rhs += x * jc;
                }
            }
            if !fit_gain[k] {
                a[(1, 1)] = 1.0;
            }
            let gam = a.cholesky()?.solve(&rhs);
            for i in 0..pts.len() {
                if let Some(r) = run[i] {
                    let m = mean[r];
                    let (tc, xc, jc, yc) = (pts[i].0 - t_mean - m[1], local_th[li][i][k] - m[2], jac[i] - m[3], pts[i].1[k] - m[4]);
                    let xg = if fit_gain[k] { xc } else { 0.0 };
                    let jr = jc - (gam[0] * tc + gam[1] * xg);
                    let resid = yc - (coef[k][0] * tc + coef[k][1] * xc);
                    score[i] += jr * resid;
                    info += jr * jr;
                }
            }
        }
        let dt = median(stamps.windows(2).map(|w| w[1] - w[0]).collect()).max(1e-4);
        let bw = ((c.bandwidth_s / dt).round() as usize).max(1);
        let mut var: f64 = score.iter().map(|s| s * s).sum();
        for l in 1..=bw.min(score.len().saturating_sub(1)) {
            let w = 1.0 - l as f64 / (bw as f64 + 1.0);
            var += 2.0 * w * score[l..].iter().zip(&score[..score.len() - l]).map(|(a, b)| a * b).sum::<f64>();
        }
        let nw_half = 1.96 * var.max(0.0).sqrt() / info;
        let half = jack_half.max(nw_half);

        let swing_deg = [0, 1].map(|k| {
            let v: Vec<f64> = (0..pts.len()).filter(|&i| held[i]).map(|i| local_th[li][i][k]).collect();
            let m = v.iter().sum::<f64>() / v.len() as f64;
            (v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / v.len() as f64).sqrt().to_degrees()
        });
        let head_deg = (1..pts.len())
            .filter(|&i| run[i].is_some() && run[i] == run[i - 1])
            .map(|i| {
                let (a, b) = (local_th[li][i - 1], local_th[li][i]);
                (b[0] - a[0]).hypot(b[1] - a[1])
            })
            .sum::<f64>()
            .to_degrees();
        Some(TargetLagEstimate {
            lag_s: lag,
            ci_low_s: lag - half,
            ci_high_s: lag + half,
            gain: [0, 1].map(|k| if fit_gain[k] { coef[k][1] } else { f64::NAN }),
            held: n_held,
            samples: pts.len(),
            runs: n_runs,
            swing_deg,
            head_deg,
            rms_deg: (rss / n_held as f64).sqrt().to_degrees(),
            blocks: used.len(),
        })
    }

    /// The eyes held the target while it moved: some axis spreads at least `gated_swing_deg` and every such axis has gain in `[gain_min, gain_max]`. A weaker axis's gain is too loose to judge by.
    #[must_use]
    pub fn held_target(&self, e: &TargetLagEstimate) -> bool {
        let gated: Vec<f64> = (0..2).filter(|&k| !e.gain[k].is_nan() && e.swing_deg[k] >= self.cfg.gated_swing_deg).map(|k| e.gain[k]).collect();
        !gated.is_empty() && gated.iter().all(|g| (self.cfg.gain_min..=self.cfg.gain_max).contains(g))
    }

    /// Estimate or interval within `super::scene_lag::EDGE_STEPS` of 2 ms of the grid edge: the true lag may lie beyond.
    #[must_use]
    pub fn at_grid_edge(&self, e: &TargetLagEstimate) -> bool {
        let edge = self.cfg.range_s - super::scene_lag::EDGE_STEPS * 0.002;
        e.lag_s.abs() >= edge || (e.ci_high_s - e.ci_low_s < 2.0 * self.cfg.range_s && (e.ci_low_s <= -edge || e.ci_high_s >= edge))
    }
}

fn angles(v: &Vector3<f64>) -> [f64; 2] {
    [v.x.atan2(v.z), v.y.atan2(v.z)]
}

fn median(mut v: Vec<f64>) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(f64::total_cmp);
    let m = v.len() / 2;
    if v.len() % 2 == 1 { v[m] } else { 0.5 * (v[m - 1] + v[m]) }
}

fn parabola(grid: &[f64], rss: &[Option<f64>], i: usize) -> f64 {
    if i == 0 || i + 1 >= grid.len() {
        return grid[i];
    }
    let (Some(a), Some(b), Some(c)) = (rss[i - 1], rss[i], rss[i + 1]) else { return grid[i] };
    let den = a - 2.0 * b + c;
    if den <= 0.0 {
        return grid[i];
    }
    grid[i] + 0.5 * (a - c) / den * (grid[i + 1] - grid[i])
}

fn student_t975(dof: usize) -> f64 {
    const T: [f64; 31] = [
        f64::INFINITY, 12.706, 4.303, 3.182, 2.776, 2.571, 2.447, 2.365, 2.306, 2.262, 2.228, 2.201, 2.179, 2.160, 2.145,
        2.131, 2.120, 2.110, 2.101, 2.093, 2.086, 2.080, 2.074, 2.069, 2.064, 2.060, 2.056, 2.052, 2.048, 2.045, 2.042,
    ];
    if dof < T.len() {
        return T[dof];
    }
    // Past the table: first two Cornish-Fisher terms, within 0.001 of exact from 30 on.
    let (z, v) = (1.959_964_f64, dof as f64);
    z + (z.powi(3) + z) / (4.0 * v) + (5.0 * z.powi(5) + 16.0 * z.powi(3) + 3.0 * z) / (96.0 * v * v)
}

#[cfg(test)]
#[path = "target_lag_tests.rs"]
mod tests;
