//! How late scene stamps run against gaze stamps, estimated from the data: [`SceneLag`].
//!
//! Both trackers use one device clock but a frame stamp need not mark exposure: G3 -20 to -110 ms per recording, up to 60 ms more by its end (Hessels et al. 2025, *Cognition* 263:106174); Neon live moved ~30 ms between sessions. A lag `L` costs `|ω|·L` whenever the head turns, so it is measured per session.
//!
//! Signal: natural VOR. Between saccades the eye holds a world point while the head turns, so shifting gaze stamps by `δ` and anchoring between the bracketing poses, the gaze holds stillest at the true lag. Needs the surface in view and head motion. Runs over a buffer of recent samples, not per sample.

use nalgebra::{Matrix3, Vector3};

use crate::clock::DeviceTime;

use super::{config::poses_gap_free, SurfacePose};

/// Thresholds; defaults are the measured ones.
#[derive(Clone, Copy, Debug)]
pub struct SceneLagConfig {
    /// Candidate lags span `±range_s` (150 ms). A true lag past it reads as the grid edge, which [`SceneLag::at_grid_edge`] refuses.
    ///
    /// ±250 ms measured, not shipped: each window needs gap-free poses for `range_s` + 50 ms either side, so up to 21 % fewer windows scored, one session's interval 8.4 to 14.6 ms (Good to Fair). Every corpus lag lies within ±40 ms.
    pub range_s: f64,
    pub step_s: f64,
    /// Eye-in-head speed above this is a saccade (natural head turns stay below ~100 °/s; VOR moves the eye at head speed).
    pub saccade_deg_s: f64,
    /// Dropped before a saccade: its onset.
    pub saccade_pad_s: f64,
    /// Dropped after a saccade: VOR recovers over tens of ms (Laurutis & Robinson 1986). Seconds, so G3 (50 Hz) and Neon (200 Hz) drop the same span.
    pub post_saccade_s: f64,
    /// Fixation chunk cap: a slow drift of the fixated point cannot pose as timing error.
    pub window_max_s: f64,
    pub window_min_s: f64,
    /// A window counts only if the head turned at least this much.
    pub min_head_deg: f64,
    /// Largest pose gap a window may be interpolated across, at every candidate lag: see `poses_gap_free`.
    pub max_pose_gap_s: f64,
    /// Per-window cost cap, degrees RMS: a pursuit or mis-cut saccade cannot outvote the rest.
    pub cost_cap_deg: f64,
    pub min_windows: usize,
    pub bootstrap: usize,
    /// Bootstrap block length: neighbouring windows share poses and one head trajectory.
    pub block_s: f64,
    /// Slack around the surface, fraction of its size.
    pub surface_margin: f64,
    /// A window whose gaze spreads more than this at the fitted lag and gain is pursuit.
    pub max_still_deg: f64,
    /// VOR gain grid, fitted jointly with the lag: gain error slips the surface point with head turn since fixation, a lag with head speed. Without it gain 0.95 read as +5 ms, 0.85 as +17 ms (simulated). min = max = 1 fits the lag alone.
    pub gain_min: f64,
    pub gain_max: f64,
    pub gain_step: f64,
}

impl Default for SceneLagConfig {
    fn default() -> Self {
        Self {
            range_s: 0.150,
            step_s: 0.002,
            saccade_deg_s: 150.0,
            saccade_pad_s: 0.015,
            post_saccade_s: 0.060,
            window_max_s: 0.6,
            window_min_s: 0.2,
            min_head_deg: 0.5,
            max_pose_gap_s: 0.070,
            cost_cap_deg: 2.0,
            min_windows: 10,
            bootstrap: 200,
            block_s: 4.0,
            surface_margin: 0.1,
            max_still_deg: 1.0,
            gain_min: 0.80,
            gain_max: 1.10,
            gain_step: 0.025,
        }
    }
}

/// One gaze sample: device stamp and undistorted scene pixel.
#[derive(Clone, Copy, Debug)]
pub struct LagGaze {
    pub ts: DeviceTime,
    pub x_px: f64,
    pub y_px: f64,
}

#[derive(Clone, Debug)]
pub struct LagWindow {
    pub t0: DeviceTime,
    pub t1: DeviceTime,
    pub samples: usize,
    /// Shifted along the lag axis by a floor-measured stamp step after scoring: votes for the lag after the step, with its uncertainty on top.
    pub shifted: bool,
    pub head_deg: f64,
    /// Trend of head angular speed, deg/s². Imperfect VOR gain biases a window by `-(1-g)·cov(θ, θ')/var(θ')`, sign following this, so the two groups disagree by twice that: [`SceneLagEstimate::gain_term_s`].
    pub head_accel: f64,
    /// RMS angle from the window's mean surface point, degrees, per (gain, lag): row-major over [`SceneLag::gains`] then [`SceneLag::grid`].
    pub curve: Vec<f64>,
}

/// Add `lag_s` to gaze stamps before anchoring them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneLagEstimate {
    pub lag_s: f64,
    /// 95 % block-bootstrap interval.
    pub ci_low_s: f64,
    pub ci_high_s: f64,
    pub windows: usize,
    pub vor_gain: f64,
    /// Windows dropped as pursuit or mis-cut saccade at the fitted lag and gain; `windows` counts those kept.
    pub rejected: usize,
    /// Half the gap between the speeding-up and slowing-down estimates: the VOR-gain bias the pooled estimate may carry. Diagnostic, not a correction (averaging costs more precision than bias). `None` when a group is too small.
    pub gain_term_s: Option<f64>,
}

/// Estimator for one surface; stateless apart from thresholds. Only gaze that lands on the surface and stays put on it is evidence: a fixated point off the plane moves on it under head translation at every lag, and gaze moving across the surface is pursuit.
#[derive(Clone, Copy, Debug)]
pub struct SceneLag {
    cfg: SceneLagConfig,
    surface_mm: (f64, f64),
}

impl SceneLag {
    #[must_use]
    pub fn new(cfg: SceneLagConfig, surface_mm: (f64, f64)) -> Self {
        Self { cfg, surface_mm }
    }

    #[must_use]
    pub fn surface_mm(&self) -> (f64, f64) {
        self.surface_mm
    }

    #[must_use]
    pub fn config(&self) -> &SceneLagConfig {
        &self.cfg
    }

    #[must_use]
    pub fn gains(&self) -> Vec<f64> {
        let step = self.cfg.gain_step.max(1e-6);
        let n = ((self.cfg.gain_max - self.cfg.gain_min) / step).round().max(0.0) as usize;
        (0..=n).map(|i| self.cfg.gain_min + i as f64 * step).collect()
    }

    #[must_use]
    pub fn grid(&self) -> Vec<f64> {
        let n = (self.cfg.range_s / self.cfg.step_s).round() as i64;
        (-n..=n).map(|i| i as f64 * self.cfg.step_s).collect()
    }

    /// Every informative window in `gazes` (sorted by stamp) with its cost curve; `anchors` are one surface's accepted poses sorted by stamp. A window with any sample unbracketed at any candidate lag is dropped: a hold would bias the curve toward lags that land on a pose.
    #[must_use]
    pub fn windows(&self, gazes: &[LagGaze], anchors: &[SurfacePose], k_inv: &Matrix3<f64>) -> Vec<LagWindow> {
        let anchor_ts: Vec<f64> = anchors.iter().map(|a| a.device_ts().secs()).collect();
        let grid = self.grid();
        let gains = self.gains();
        let Some(k) = k_inv.try_inverse() else { return Vec::new() };
        self.fixations(gazes, k_inv)
            .into_iter()
            .filter_map(|(lo, hi)| {
                let (t0, t1) = (gazes[lo].ts.secs(), gazes[hi - 1].ts.secs());
                let margin = self.cfg.range_s + 0.05;
                if !poses_gap_free(&anchor_ts, t0 - margin, t1 + margin, self.cfg.max_pose_gap_s) {
                    return None;
                }
                let (head, head_accel) = self.head_rotation_deg(anchors, &anchor_ts, t0, t1)?;
                if head < self.cfg.min_head_deg {
                    return None;
                }
                if !self.on_surface(&gazes[lo..hi], anchors, &anchor_ts, k_inv) {
                    return None;
                }
                let rays = self.corrected_rays(&gazes[lo..hi], &gains, &k, k_inv);
                // Scaled by the gain: undoing a gain divides the gaze noise too; unscaled it pulled the fit toward high gains (+15.6 ms at 4 px noise).
                let curve = rays
                    .iter()
                    .zip(&gains)
                    .flat_map(|(px, &gain)| grid.iter().map(move |&d| (px, gain, d)))
                    .map(|(px, gain, d)| {
                        self.cost_deg(&gazes[lo..hi], px, d, anchors, &anchor_ts, k_inv)
                            .map(|c| (c * gain).min(self.cfg.cost_cap_deg))
                    })
                    .collect::<Option<Vec<f64>>>()?;
                Some(LagWindow { t0: gazes[lo].ts, t1: gazes[hi - 1].ts, samples: hi - lo, shifted: false, head_deg: head, head_accel, curve })
            })
            .collect()
    }

    /// Pool `windows` into one estimate, `None` below `min_windows`. The interval is `±range_s` until the windows span `MIN_BLOCKS` bootstrap blocks.
    #[must_use]
    pub fn combine(&self, windows: &[&LagWindow]) -> Option<SceneLagEstimate> {
        self.combine_at(windows, None)
    }

    /// [`Self::combine`] with the gain held at the grid value nearest `gain`: lag belongs to the device, gain to the wearer. On 30 s the two trade off (a false 28 ms move with the gain at the grid edge), so a short span is judged at the long-horizon gain.
    #[must_use]
    pub fn combine_at(&self, windows: &[&LagWindow], gain: Option<f64>) -> Option<SceneLagEstimate> {
        if windows.len() < self.cfg.min_windows {
            return None;
        }
        let grid = self.grid();
        let row = gain.map(|g| {
            let gains = self.gains();
            gains.iter().enumerate().min_by(|a, b| (a.1 - g).abs().total_cmp(&(b.1 - g).abs())).map_or(0, |(i, _)| i)
        });
        let kept = self.reject_moving(windows, &grid, row);
        if kept.len() < self.cfg.min_windows {
            return None;
        }
        let (lag_s, vor_gain, gain_term_s) = self.point(&kept, &grid, row);
        let (ci_low_s, ci_high_s) = self.bootstrap(&kept, &grid, row);
        Some(SceneLagEstimate {
            lag_s,
            ci_low_s,
            ci_high_s,
            windows: kept.len(),
            vor_gain,
            rejected: windows.len() - kept.len(),
            gain_term_s,
        })
    }

    /// Windows [`Self::combine_at`] would keep at `gain`: fixations, pursuit dropped. Change-point tests run on these.
    #[must_use]
    pub fn still<'a>(&self, windows: &[&'a LagWindow], gain: f64) -> Vec<&'a LagWindow> {
        let gains = self.gains();
        let row = gains.iter().enumerate().min_by(|a, b| (a.1 - gain).abs().total_cmp(&(b.1 - gain).abs())).map(|(i, _)| i);
        self.reject_moving(windows, &self.grid(), row)
    }

    /// Fixations: windows whose gaze stays put on the surface at the fit. Pursuit left in was absorbed by the gain term (+15 ms at 30 % pursuit, simulated). Moving = spread above `max_still_deg`, or above median + 3 robust deviations (1.4826 · MAD) of the kept windows; fit, classify, refit to a fixed point.
    fn reject_moving<'a>(&self, windows: &[&'a LagWindow], grid: &[f64], row: Option<usize>) -> Vec<&'a LagWindow> {
        let nd = grid.len();
        let mut kept: Vec<&LagWindow> = windows.to_vec();
        for _ in 0..8 {
            if kept.len() < 3 {
                break;
            }
            let mut sum = vec![0.0; self.gains().len() * nd];
            for w in &kept {
                sum.iter_mut().zip(&w.curve).for_each(|(s, x)| *s += x);
            }
            let best = best_index(&sum, nd, row);
            let mut res: Vec<f64> = kept.iter().map(|w| w.curve[best]).collect();
            res.sort_by(f64::total_cmp);
            let med = res[res.len() / 2];
            let mut dev: Vec<f64> = res.iter().map(|r| (r - med).abs()).collect();
            dev.sort_by(f64::total_cmp);
            let limit = (med + 3.0 * 1.4826 * dev[dev.len() / 2]).min(self.cfg.max_still_deg);
            let next: Vec<&LagWindow> = windows.iter().copied().filter(|w| w.curve[best] <= limit).collect();
            if next.len() == kept.len() {
                return next;
            }
            kept = next;
        }
        kept
    }

    /// Pooled joint (gain, lag) minimum, and the speeding-up vs slowing-down lag gap at that gain.
    fn point(&self, windows: &[&LagWindow], grid: &[f64], row: Option<usize>) -> (f64, f64, Option<f64>) {
        let gains = self.gains();
        let nd = grid.len();
        let pool = |keep: &dyn Fn(&LagWindow) -> bool| {
            let mut sum = vec![0.0; gains.len() * nd];
            let mut n = 0usize;
            for w in windows.iter().filter(|w| keep(w)) {
                sum.iter_mut().zip(&w.curve).for_each(|(s, x)| *s += x);
                n += 1;
            }
            (sum, n)
        };
        let (all, _) = pool(&|_| true);
        let gi = best_index(&all, nd, row) / nd;
        let row = |v: &[f64]| argmin_refined(&v[gi * nd..(gi + 1) * nd], grid);
        let need = (self.cfg.min_windows / 4).max(3);
        let (up, n_up) = pool(&|w| w.head_accel > 0.0);
        let (down, n_down) = pool(&|w| w.head_accel <= 0.0);
        let gap = (n_up >= need && n_down >= need).then(|| 0.5 * (row(&down) - row(&up)).abs());
        (row(&all), gains[gi], gap)
    }

    /// Head rotation over `[t0, t1]` from poses alone, degrees: chunks of `window_max_s`, each counted when its turn reaches `min_head_deg`; a chunk with a pose gap over `max_pose_gap_s` counts nothing. Says whether the head moved when gaze gave no window.
    #[must_use]
    pub fn head_turn_deg(&self, anchors: &[SurfacePose], t0: f64, t1: f64) -> f64 {
        let ts: Vec<f64> = anchors.iter().map(|a| a.device_ts().secs()).collect();
        let mut total = 0.0;
        let mut c0 = t0;
        while c0 < t1 {
            let c1 = (c0 + self.cfg.window_max_s).min(t1);
            let (a, b) = (ts.partition_point(|&p| p < c0), ts.partition_point(|&p| p <= c1));
            if b >= a + 2 && ts[a..b].windows(2).all(|w| w[1] - w[0] <= self.cfg.max_pose_gap_s) {
                let turn = max_turn_deg(&anchors[a..b].iter().collect::<Vec<_>>());
                if turn >= self.cfg.min_head_deg {
                    total += turn;
                }
            }
            c0 = c1;
        }
        total
    }

    /// Whether `e` may be the grid edge rather than the lag: point estimate or either interval bound within `EDGE_STEPS` steps of `±range_s`. A true lag past the grid piles the minimum and bootstrap on the edge, giving a narrow interval that would pass the width rule with the wrong value. With too few blocks the interval is exactly `±range_s` and only the point estimate is checked.
    #[must_use]
    pub fn at_grid_edge(&self, e: &SceneLagEstimate) -> bool {
        let limit = self.cfg.range_s - EDGE_STEPS * self.cfg.step_s;
        let near = |v: f64| v.abs() >= limit - 1e-9;
        let no_interval = e.ci_low_s <= -self.cfg.range_s && e.ci_high_s >= self.cfg.range_s;
        near(e.lag_s) || (!no_interval && (near(e.ci_low_s) || near(e.ci_high_s)))
    }

    #[must_use]
    pub fn estimate(&self, gazes: &[LagGaze], anchors: &[SurfacePose], k_inv: &Matrix3<f64>) -> Option<SceneLagEstimate> {
        let w = self.windows(gazes, anchors, k_inv);
        self.combine(&w.iter().collect::<Vec<_>>())
    }

    /// Fixation chunks as index ranges `[lo, hi)`, cut on eye-in-head speed (lag independent: every candidate sees the same chunks).
    fn fixations(&self, g: &[LagGaze], k_inv: &Matrix3<f64>) -> Vec<(usize, usize)> {
        let n = g.len();
        let rays: Vec<Vector3<f64>> = g.iter().map(|s| (k_inv * Vector3::new(s.x_px, s.y_px, 1.0)).normalize()).collect();
        let mut blocked = vec![false; n];
        for i in 1..n.saturating_sub(1) {
            let dt = g[i + 1].ts - g[i - 1].ts;
            let fast = dt <= 0.0 || dt > 0.05 || angle_deg(&rays[i - 1], &rays[i + 1]) / dt > self.cfg.saccade_deg_s;
            if fast {
                let t = g[i].ts.secs();
                let lo = g.partition_point(|s| s.ts.secs() < t - self.cfg.saccade_pad_s);
                let hi = g.partition_point(|s| s.ts.secs() <= t + self.cfg.post_saccade_s).max(i + 1).min(n);
                for b in &mut blocked[lo..hi] {
                    *b = true;
                }
            }
        }
        let mut out = Vec::new();
        let mut i = 0;
        while i < n {
            if blocked[i] {
                i += 1;
                continue;
            }
            let mut j = i;
            while j + 1 < n
                && !blocked[j + 1]
                && g[j + 1].ts - g[j].ts < 0.05
                && g[j + 1].ts - g[i].ts <= self.cfg.window_max_s
            {
                j += 1;
            }
            if g[j].ts - g[i].ts >= self.cfg.window_min_s {
                out.push((i, j + 1));
            }
            i = j + 1;
        }
        out
    }

    /// Every sample of the window lands on the surface at zero lag; poses gap-free over it (`windows` checked).
    fn on_surface(&self, g: &[LagGaze], anchors: &[SurfacePose], ts: &[f64], k_inv: &Matrix3<f64>) -> bool {
        let (w, h) = self.surface_mm;
        let (mx, my) = (w * self.cfg.surface_margin, h * self.cfg.surface_margin);
        g.iter().all(|s| {
            let t = s.ts.secs();
            let k = ts.partition_point(|&p| p <= t);
            if k == 0 || k >= ts.len() {
                return false;
            }
            let pose = anchors[k - 1].interpolate(&anchors[k], s.ts);
            pose.project_depth(k_inv, s.x_px, s.y_px)
                .is_some_and(|(x, y, _)| x >= -mx && x <= w + mx && y >= -my && y <= h + my)
        })
    }

    /// Head rotation in `[t0, t1]`, degrees, and trend of head angular speed, deg/s²; `None` below two poses inside. Caller checked gaps (`windows`).
    fn head_rotation_deg(&self, anchors: &[SurfacePose], ts: &[f64], t0: f64, t1: f64) -> Option<(f64, f64)> {
        let a = ts.partition_point(|&p| p < t0);
        let b = ts.partition_point(|&p| p <= t1);
        if b <= a + 1 {
            return None;
        }
        let inside: Vec<&SurfacePose> = anchors[a..b].iter().collect();
        inside.first()?;
        let max = max_turn_deg(&inside);
        let speed: Vec<(f64, f64)> = inside
            .windows(2)
            .map(|p| {
                let (ta, tb) = (p[0].device_ts().secs(), p[1].device_ts().secs());
                (0.5 * (ta + tb), rot_angle_deg(&rot(p[0]), &rot(p[1])) / (tb - ta).max(1e-6))
            })
            .collect();
        let n = (speed.len() as f64).max(1.0);
        let mt = speed.iter().map(|p| p.0).sum::<f64>() / n;
        let ms = speed.iter().map(|p| p.1).sum::<f64>() / n;
        let var: f64 = speed.iter().map(|p| (p.0 - mt).powi(2)).sum();
        let accel = if var > 0.0 { speed.iter().map(|p| (p.0 - mt) * (p.1 - ms)).sum::<f64>() / var } else { 0.0 };
        (inside.len() >= 2).then_some((max, accel))
    }

    /// Per candidate gain, the window's gaze pixels with that gain undone: the rotation from the first gaze direction scaled by `1/g`, what a perfect VOR would have held.
    fn corrected_rays(&self, g: &[LagGaze], gains: &[f64], k: &Matrix3<f64>, k_inv: &Matrix3<f64>) -> Vec<Vec<(f64, f64)>> {
        let ray = |s: &LagGaze| (k_inv * Vector3::new(s.x_px, s.y_px, 1.0)).normalize();
        let r0 = ray(&g[0]);
        gains
            .iter()
            .map(|&gain| {
                g.iter()
                    .map(|s| {
                        let r = ray(s);
                        let axis = r0.cross(&r);
                        let n = axis.norm();
                        let v = if n < 1e-12 || (gain - 1.0).abs() < 1e-9 {
                            r
                        } else {
                            let angle = r0.dot(&r).clamp(-1.0, 1.0).acos() / gain;
                            nalgebra::Rotation3::from_axis_angle(&nalgebra::Unit::new_normalize(axis), angle) * r0
                        };
                        let p = k * v;
                        (p.x / p.z, p.y / p.z)
                    })
                    .collect()
            })
            .collect()
    }

    /// RMS angle of the surface points from their mean, from the camera, stamps shifted by `d`, `px` gain-undone; `None` when a sample is not bracketed (poses gap-free over the span: `windows` checked).
    fn cost_deg(
        &self,
        g: &[LagGaze],
        px: &[(f64, f64)],
        d: f64,
        anchors: &[SurfacePose],
        ts: &[f64],
        k_inv: &Matrix3<f64>,
    ) -> Option<f64> {
        let mut pts: Vec<(Vector3<f64>, Vector3<f64>)> = Vec::with_capacity(g.len());
        for (s, &(u, v)) in g.iter().zip(px) {
            let t = s.ts.secs() + d;
            let k = ts.partition_point(|&p| p <= t);
            if k == 0 || k >= ts.len() || ts[k] - ts[k - 1] <= 1e-9 {
                return None;
            }
            let pose = anchors[k - 1].interpolate(&anchors[k], DeviceTime(t));
            let (x, y, _) = pose.project_depth(k_inv, u, v)?;
            let r = Matrix3::from_row_slice(&pose.r_row_major());
            let cam = -(r.transpose() * Vector3::from_row_slice(&pose.t_array()));
            pts.push((Vector3::new(x, y, 0.0), cam));
        }
        let n = pts.len() as f64;
        let mean = pts.iter().fold(Vector3::zeros(), |acc, (p, _)| acc + p) / n;
        let ms = pts.iter().map(|(p, c)| angle_deg(&(p - c).normalize(), &(mean - c).normalize()).powi(2)).sum::<f64>() / n;
        Some(ms.sqrt().min(self.cfg.cost_cap_deg))
    }

    /// Resample `block_s` blocks with replacement and re-run the balanced estimate. Deterministic, so runs compare.
    fn bootstrap(&self, windows: &[&LagWindow], grid: &[f64], row: Option<usize>) -> (f64, f64) {
        let mut blocks: Vec<Vec<&LagWindow>> = Vec::new();
        let mut key = i64::MIN;
        for &w in windows {
            let k = (w.t0.secs() / self.cfg.block_s.max(1e-3)).floor() as i64;
            if k != key || blocks.is_empty() {
                blocks.push(Vec::new());
                key = k;
            }
            if let Some(last) = blocks.last_mut() {
                last.push(w);
            }
        }
        if blocks.len() < MIN_BLOCKS {
            return (-self.cfg.range_s, self.cfg.range_s);
        }
        let b = self.cfg.bootstrap.max(1);
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut ests = Vec::with_capacity(b);
        let mut sample: Vec<&LagWindow> = Vec::with_capacity(windows.len() * 2);
        for _ in 0..b {
            sample.clear();
            while sample.len() < windows.len() {
                state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                sample.extend(&blocks[(state >> 33) as usize % blocks.len()]);
            }
            ests.push(self.point(&sample, grid, row).0);
        }
        ests.sort_by(f64::total_cmp);
        (ests[b * 25 / 1000], ests[(b * 975 / 1000).min(b - 1)])
    }
}

/// Index of the minimum of a row-major (gain, lag) table, over every gain or
/// only row `row`.
fn best_index(v: &[f64], nd: usize, row: Option<usize>) -> usize {
    let (lo, hi) = row.map_or((0, v.len()), |r| (r * nd, (r + 1) * nd));
    v[lo..hi].iter().enumerate().min_by(|a, b| a.1.total_cmp(b.1)).map_or(lo, |(i, _)| lo + i)
}

pub const MIN_BLOCKS: usize = 5;

/// Grid steps from `±range_s` inside which a value is taken as the edge ([`SceneLag::at_grid_edge`]).
pub const EDGE_STEPS: f64 = 2.0;

fn rot(p: &SurfacePose) -> Matrix3<f64> {
    Matrix3::from_row_slice(&p.r_row_major())
}

fn rot_angle_deg(a: &Matrix3<f64>, b: &Matrix3<f64>) -> f64 {
    (((a.transpose() * b).trace() - 1.0) / 2.0).clamp(-1.0, 1.0).acos().to_degrees()
}

fn max_turn_deg(poses: &[&SurfacePose]) -> f64 {
    let r0 = rot(poses[0]);
    poses[1..].iter().map(|p| rot_angle_deg(&r0, &rot(p))).fold(0.0_f64, f64::max)
}

fn angle_deg(a: &Vector3<f64>, b: &Vector3<f64>) -> f64 {
    a.dot(b).clamp(-1.0, 1.0).acos().to_degrees()
}

/// Grid argmin, refined by a parabola through its neighbours.
pub(super) fn argmin_refined(v: &[f64], grid: &[f64]) -> f64 {
    let k = v.iter().enumerate().min_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |(k, _)| k);
    if k == 0 || k + 1 >= v.len() {
        return grid[k];
    }
    let (a, b, c) = (v[k - 1], v[k], v[k + 1]);
    let den = a - 2.0 * b + c;
    if den <= 0.0 {
        return grid[k];
    }
    grid[k] + 0.5 * (a - c) / den * (grid[1] - grid[0])
}

#[cfg(test)]
#[path = "scene_lag_tests.rs"]
pub(super) mod tests;
