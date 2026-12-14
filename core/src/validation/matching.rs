//! Hungarian fixation-to-target assignment and per-target accuracy/precision.
//! Metric math mirrors `dcnieho/glassesTools::validation.compute_offsets.compute`; assignment
//! parameters (`minDur` 100 ms, global shift, `max_dist_fac` 0.5) mirror `assign_intervals.distance`.
//! Deliberate deviation: glassesValidator binds targets greedily in declaration order (order-dependent,
//! can cascade); GazeDeck solves the cost matrix globally. On contested episodes the chosen fixations
//! can differ, so numbers are not guaranteed bit-comparable there.

use serde::{Deserialize, Serialize};

use super::gaze_rate::GazeRate;
use super::hungarian;
use super::{nan_median, Fixation, GazeSampleMm, TargetScore};
use crate::surface::ValidationTargetMm;

/// `#[serde(default)]`: an artefact missing a field reads it as its default.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct MatchingConfig {
    /// Fixations shorter than this are excluded (gV `minDur`, 100 ms).
    pub min_match_dur_ms: f64,
    /// Subtract the median of fixation centres and the mean of target centres before match distances
    /// (gV `do_global_shift`). Metrics use raw positions.
    pub do_global_shift: bool,
    /// Minimum eligible fixations for the global shift (GazeDeck addition): with one or two it lands a lone fixation on the target centroid and would "validate" whatever sits there. Also needs >= `MIN_TARGETS_FOR_SHIFT` targets.
    pub min_fixations_for_shift: usize,
    /// Factor on `min_inter_target_distance_mm` capping the match distance (gV `max_dist_fac`, 0.5). gV uses
    /// target 0's nearest neighbour; GazeDeck the global minimum: same on default grids, more conservative otherwise.
    pub max_dist_fac: f64,
    /// Single-target fallback `dist_lim` as a visual angle between fixation and target under the fixation's own pose ([`Fixation::angle_deg_to`]); `dist_lim_mm` states it at the median fixation distance (design distance when none). A lone target has no spacing to derive from, and fixed mm would be a different angle on every surface.
    pub single_target_dist_lim_deg: f64,
}

impl Default for MatchingConfig {
    fn default() -> Self {
        Self {
            min_match_dur_ms: 100.0,
            do_global_shift: true,
            min_fixations_for_shift: 3,
            max_dist_fac: 0.5,
            // 50 mm at the 60 cm design distance (4.76°): 25 % of an A4 short side, generous against the
            // 1–2° accuracy a wearable tracker delivers.
            single_target_dist_lim_deg: super::i2mc::deg_at_design_distance(50.0),
        }
    }
}

/// Match distance in surface mm: >= 2 targets, `max_dist_fac` x the closest pair; one target, `single_target_dist_lim_deg` at `distance_mm` (design distance when not finite and positive). Live progress ticks a point by the same radius the matcher accepts.
#[must_use]
pub fn match_radius_mm(config: &MatchingConfig, targets: &[ValidationTargetMm], distance_mm: f64) -> f64 {
    if let Some(min_d) = super::min_inter_target_distance_mm(targets) {
        return min_d * config.max_dist_fac;
    }
    let d = if distance_mm.is_finite() && distance_mm > 0.0 { distance_mm } else { super::i2mc::GV_DESIGN_DISTANCE_MM };
    super::i2mc::deg_to_surface_mm(config.single_target_dist_lim_deg, d)
}

/// Assignment result plus the diagnostics the artefact records.
#[derive(Clone, Debug)]
pub struct MatchOutcome {
    pub targets: Vec<TargetScore>,
    /// Two or more targets: the mm cutoff in force. One target: head-on mm equivalent of the angular gate, display only (`DeviceScore::dist_lim_mm`).
    pub dist_lim_mm: f64,
    pub n_eligible_fixations: usize,
    pub global_shift_applied: bool,
}

#[must_use]
pub fn score(
    samples: &[GazeSampleMm],
    fixations: &[Fixation],
    targets: &[ValidationTargetMm],
    config: &MatchingConfig,
    rate: &GazeRate,
) -> MatchOutcome {
    let eligible: Vec<&Fixation> = fixations
        .iter()
        .filter(|f| f.duration_ms >= config.min_match_dur_ms)
        .collect();

    // dist_lim: >= 2 targets: gV's formula (half the closest pair, surface mm). One target: `single_target_dist_lim_deg` as an angle under each fixation's own pose (one conversion distance is wrong on a tilted plane); `dist_lim_mm` states it at the median distance for the artefact.
    let single_target = super::min_inter_target_distance_mm(targets).is_none();
    let median_distance = || super::nan_median(&eligible.iter().map(|f| f.distance_mm).collect::<Vec<_>>());
    let dist_lim_mm = match_radius_mm(config, targets, if single_target { median_distance() } else { f64::NAN });

    // Optional global shift, match distances only; guarded against few fixations and few targets (`min_fixations_for_shift`).
    const MIN_TARGETS_FOR_SHIFT: usize = 3;
    let apply_shift = config.do_global_shift
        && eligible.len() >= config.min_fixations_for_shift
        && targets.len() >= MIN_TARGETS_FOR_SHIFT;
    let (fix_shift, tgt_shift) = if apply_shift {
        (
            median_xy(eligible.iter().map(|f| (f.pos_x_mm, f.pos_y_mm))),
            mean_xy(targets.iter().map(|t| (t.x_mm, t.y_mm))),
        )
    } else {
        ((0.0, 0.0), (0.0, 0.0))
    };

    // Cost matrix [targets × eligible fixations]; cells beyond the gate are FORBIDDEN so the solver
    // never makes an assignment we'd reject. Shifted positions for costs only. One target: cost is the
    // gate's own angle, so on a tilt the smaller angle wins, not the fewer foreshortened mm.
    let mut cost = vec![vec![0.0f64; eligible.len()]; targets.len()];
    for (i, target) in targets.iter().enumerate() {
        let tx = target.x_mm - tgt_shift.0;
        let ty = target.y_mm - tgt_shift.1;
        for (j, fx) in eligible.iter().enumerate() {
            let fx_x = fx.pos_x_mm - fix_shift.0;
            let fx_y = fx.pos_y_mm - fix_shift.1;
            let d = if single_target {
                fx.angle_deg_to(samples, (target.x_mm, target.y_mm))
            } else {
                ((fx_x - tx).powi(2) + (fx_y - ty).powi(2)).sqrt()
            };
            let lim = if single_target { config.single_target_dist_lim_deg } else { dist_lim_mm };
            // NaN (no position, no pose) is beyond: never matched.
            cost[i][j] = if d <= lim { d } else { hungarian::FORBIDDEN_COST };
        }
    }

    // Globally optimal one-to-one matching: order-independent, no greedy NN cascades (`hungarian.rs`).
    let assignment = hungarian::solve(&cost);

    let mut metrics: Vec<TargetScore> = Vec::with_capacity(targets.len());
    for (i, target) in targets.iter().enumerate() {
        match assignment[i] {
            Some(j) => {
                let fx = eligible[j];
                // Report the raw (unshifted) distance: the shift is an intermediate, not a fact about the recording.
                let dx = fx.pos_x_mm - target.x_mm;
                let dy = fx.pos_y_mm - target.y_mm;
                let raw_d = (dx * dx + dy * dy).sqrt();
                metrics.push(compute_metrics(samples, fx, target, rate, (raw_d, dx, dy)));
            }
            None => {
                metrics.push(unmatched(target));
            }
        }
    }

    MatchOutcome {
        targets: metrics,
        dist_lim_mm,
        n_eligible_fixations: eligible.len(),
        global_shift_applied: apply_shift,
    }
}

fn compute_metrics(
    samples: &[GazeSampleMm],
    fixation: &Fixation,
    target: &ValidationTargetMm,
    rate: &GazeRate,
    (match_distance_mm, offset_x_mm, offset_y_mm): (f64, f64, f64),
) -> TargetScore {
    let window = &samples[fixation.start_idx..=fixation.end_idx];

    // Per-sample 3D angle, faithful to `glassesTools::validation::compute_offsets.compute` (lines 116-123): `vGaze = R·(gaze.x_mm, gaze.y_mm, 0)ᵀ + t`, `vTarget` likewise, `ang = arccos(vGaze·vTarget / (|vGaze|·|vTarget|))`, `direction = atan2(gaze.y_mm − target.y_mm, gaze.x_mm − target.x_mm)`, `(acc_x_deg, acc_y_deg) = ang_deg · (cos, sin)(direction)`. Each sample's own pose recomputes the target's camera-frame position (head motion within a fixation, like gV's per-frame lookup).
    // Deviation: gV's eye modes use the eye origin as vector base; GazeDeck has no eye estimate, so the base is the camera origin (gV's `pose_vidpos_ray`). Error ~b/D (b = eye-to-scene-camera baseline 30–40 mm, D = viewing distance): ≲ 7 % worst case at 600 mm. G3 guide examples put the cyclopean origin at (-0.45, -12.1, -22.7) and (0.2, -6.3, -22.7) mm, so angles are ~23/D too large (3.8 % at 600 mm, 2.3 % at 1 m, 1.4 % at 1.6 m; Neon not derived). Shrinks with distance: 2–5 m setups ≲ 1–2 %.
    let (dx_deg, dy_deg): (Vec<f64>, Vec<f64>) = window
        .iter()
        .map(|s| {
            if s.lost {
                return (f64::NAN, f64::NAN);
            }
            let dx = s.x_mm - target.x_mm;
            let dy = s.y_mm - target.y_mm;
            let ang_deg = s.angle_deg((s.x_mm, s.y_mm), (target.x_mm, target.y_mm));
            let dir_rad = dy.atan2(dx);
            (ang_deg * dir_rad.cos(), ang_deg * dir_rad.sin())
        })
        .unzip();

    let acc_x = nan_median(&dx_deg);
    let acc_y = nan_median(&dy_deg);
    let acc = (acc_x.powi(2) + acc_y.powi(2)).sqrt();

    let rms_x = rms_s2s(window, &dx_deg, rate);
    let rms_y = rms_s2s(window, &dy_deg, rate);
    let rms = (rms_x.powi(2) + rms_y.powi(2)).sqrt();

    let std_x = nan_std(&dx_deg);
    let std_y = nan_std(&dy_deg);
    let std = (std_x.powi(2) + std_y.powi(2)).sqrt();

    // Over the fixation's device-time span on the episode's grid: rows never captured count, not only rows captured lost.
    let span_s = fixation_span_s(window);
    let expected = rate.expected_samples(span_s, window.len());
    let valid = window.iter().filter(|s| !s.lost).count();
    #[allow(clippy::cast_precision_loss)]
    let data_loss_pct = 100.0 * (expected - valid) as f64 / expected as f64;

    TargetScore {
        label: target.label.clone(),
        acc_x_deg: acc_x,
        acc_y_deg: acc_y,
        acc_deg: acc,
        rms_x_deg: rms_x,
        rms_y_deg: rms_y,
        rms_deg: rms,
        std_x_deg: std_x,
        std_y_deg: std_y,
        std_deg: std,
        data_loss_pct,
        matched_fixation: true,
        match_distance_mm,
        fixation_duration_ms: fixation.duration_ms,
        offset_x_mm,
        offset_y_mm,
    }
}

/// First to last row of a fixation's window, seconds.
fn fixation_span_s(window: &[GazeSampleMm]) -> f64 {
    match (window.first(), window.last()) {
        (Some(a), Some(b)) => b.device_ts - a.device_ts,
        _ => 0.0,
    }
}

fn unmatched(target: &ValidationTargetMm) -> TargetScore {
    TargetScore {
        label: target.label.clone(),
        acc_x_deg: f64::NAN,
        acc_y_deg: f64::NAN,
        acc_deg: f64::NAN,
        rms_x_deg: f64::NAN,
        rms_y_deg: f64::NAN,
        rms_deg: f64::NAN,
        std_x_deg: f64::NAN,
        std_y_deg: f64::NAN,
        std_deg: f64::NAN,
        // NaN, not 0.0: loss is defined only over a matched window; an unmatched target must not read 0 % loss.
        data_loss_pct: f64::NAN,
        matched_fixation: false,
        match_distance_mm: f64::NAN,
        fixation_duration_ms: f64::NAN,
        offset_x_mm: f64::NAN,
        offset_y_mm: f64::NAN,
    }
}

fn median_xy<I: Iterator<Item = (f64, f64)>>(it: I) -> (f64, f64) {
    let mut xs: Vec<f64> = Vec::new();
    let mut ys: Vec<f64> = Vec::new();
    for (x, y) in it {
        if x.is_finite() && y.is_finite() {
            xs.push(x);
            ys.push(y);
        }
    }
    (nan_median(&xs), nan_median(&ys))
}

fn mean_xy<I: Iterator<Item = (f64, f64)>>(it: I) -> (f64, f64) {
    let mut sx = 0.0f64;
    let mut sy = 0.0f64;
    let mut n = 0u32;
    for (x, y) in it {
        if x.is_finite() && y.is_finite() {
            sx += x;
            sy += y;
            n += 1;
        }
    }
    if n == 0 {
        (f64::NAN, f64::NAN)
    } else {
        (sx / f64::from(n), sy / f64::from(n))
    }
}

fn nan_std(vals: &[f64]) -> f64 {
    let mut count = 0usize;
    let mut sum = 0.0f64;
    let mut sum_sq = 0.0f64;
    for &v in vals {
        if v.is_finite() {
            count += 1;
            sum += v;
            sum_sq += v * v;
        }
    }
    if count == 0 {
        return f64::NAN;
    }
    #[allow(clippy::cast_precision_loss)]
    let mean = sum / count as f64;
    #[allow(clippy::cast_precision_loss)]
    let var = (sum_sq / count as f64) - mean * mean;
    var.max(0.0).sqrt()
}

/// RMS of sample-to-sample differences (`np.sqrt(np.nanmean(np.diff(x)**2))` on a gap-free file): a pair counts only if both values are finite and the device-time step is not a hole, so no pair spans missing rows. `vals[i]` belongs to `window[i]`; `rate` is the episode's, never re-measured on a short window.
fn rms_s2s(window: &[GazeSampleMm], vals: &[f64], rate: &GazeRate) -> f64 {
    debug_assert_eq!(vals.len(), window.len(), "zip would silently drop pairs");
    let mut acc = 0.0;
    let mut n = 0u32;
    for (w, s) in vals.windows(2).zip(window.windows(2)) {
        if w[0].is_finite() && w[1].is_finite() && !rate.is_hole(s[1].device_ts.secs() - s[0].device_ts.secs()) {
            let d = w[1] - w[0];
            acc += d * d;
            n += 1;
        }
    }
    if n == 0 {
        f64::NAN
    } else {
        (acc / f64::from(n)).sqrt()
    }
}

#[cfg(test)]
mod tests {
    use crate::clock::DeviceTime;
    use super::*;

    fn target(label: &str, x: f64, y: f64) -> ValidationTargetMm {
        ValidationTargetMm {
            x_mm: x,
            y_mm: y,
            label: label.into(),
        }
    }

    /// Synthetic window + fixation at (cx, cy) lasting `n` samples.
    /// Scoring at the samples' own rate, as the episode measures it.
    fn score(samples: &[GazeSampleMm], fixations: &[Fixation], targets: &[ValidationTargetMm], cfg: &MatchingConfig) -> MatchOutcome {
        super::score(samples, fixations, targets, cfg, &GazeRate::of_samples(samples))
    }

    fn synth_fixation(
        cx: f64,
        cy: f64,
        n: usize,
        start_idx: usize,
        start_ts: f64,
    ) -> (Vec<GazeSampleMm>, Fixation) {
        // Identity rotation, t = [0, 0, 600] mm: head-on surface at 600 mm.
        const IDENTITY_R: [f64; 9] = [
            1.0, 0.0, 0.0,
            0.0, 1.0, 0.0,
            0.0, 0.0, 1.0,
        ];
        let dt = 1.0 / 200.0;
        let samples: Vec<GazeSampleMm> = (0..n)
            .map(|i| GazeSampleMm {
                surface: 0,
                device_ts: DeviceTime(start_ts + i as f64 * dt),
                x_mm: cx,
                y_mm: cy,
                distance_mm: 600.0,
                r_obj_to_cam: IDENTITY_R,
                t_obj_to_cam: [0.0, 0.0, 600.0],
                lost: false,
            })
            .collect();
        let fx = Fixation {
            start_idx,
            end_idx: start_idx + n - 1,
            start_ts,
            end_ts: start_ts + (n - 1) as f64 * dt,
            duration_ms: n as f64 * dt * 1000.0,
            pos_x_mm: cx,
            pos_y_mm: cy,
            distance_mm: 600.0,
        };
        (samples, fx)
    }

    fn five_cross_targets() -> Vec<ValidationTargetMm> {
        vec![
            target("C", 148.5, 105.0),
            target("NW", 74.25, 52.5),
            target("NE", 222.75, 52.5),
            target("SW", 74.25, 157.5),
            target("SE", 222.75, 157.5),
        ]
    }

    #[test]
    fn five_cross_perfect_alignment_yields_zero_accuracy() {
        let targets = five_cross_targets();
        let mut all_samples = Vec::new();
        let mut fixations = Vec::new();
        let n_per = 40usize;
        for (i, t) in targets.iter().enumerate() {
            let start_idx = i * n_per;
            let start_ts = i as f64 * 0.5;
            let (s, f) = synth_fixation(t.x_mm, t.y_mm, n_per, start_idx, start_ts);
            all_samples.extend(s);
            fixations.push(f);
        }

        let cfg = MatchingConfig::default();
        let out = score(&all_samples, &fixations, &targets, &cfg);

        assert_eq!(out.targets.len(), 5);
        assert!(out.global_shift_applied);
        assert_eq!(out.n_eligible_fixations, 5);
        for m in &out.targets {
            assert!(m.matched_fixation, "target {} unmatched", m.label);
            assert!(m.acc_deg.abs() < 0.05, "acc_deg = {}", m.acc_deg);
            assert!(m.match_distance_mm.abs() < 1e-9);
        }
    }

    /// `acc_deg` is the length of the vector of per-axis medians of signed offsets, not the
    /// median angular distance: a symmetric cloud centred on the target reads 0 while every
    /// sample sits 5 mm (about 0.48 deg) away. Pins the glossary's accuracy entry.
    #[test]
    fn a_symmetric_cloud_on_the_target_has_zero_accuracy_and_nonzero_spread() {
        let targets = five_cross_targets();
        let mut all_samples = Vec::new();
        let mut fixations = Vec::new();
        let n_per = 40usize;
        let ring = [(5.0, 0.0), (-5.0, 0.0), (0.0, 5.0), (0.0, -5.0)];
        for (i, t) in targets.iter().enumerate() {
            let (mut s, f) = synth_fixation(t.x_mm, t.y_mm, n_per, i * n_per, i as f64 * 0.5);
            for (k, sample) in s.iter_mut().enumerate() {
                let (dx, dy) = ring[k % ring.len()];
                sample.x_mm += dx;
                sample.y_mm += dy;
            }
            all_samples.extend(s);
            fixations.push(f);
        }

        let out = score(&all_samples, &fixations, &targets, &MatchingConfig::default());

        for m in &out.targets {
            assert!(m.matched_fixation, "target {} unmatched", m.label);
            assert!(m.acc_deg.abs() < 1e-9, "acc_deg = {} for {}", m.acc_deg, m.label);
            assert!(m.std_deg > 0.3, "std_deg = {} for {}", m.std_deg, m.label);
        }
    }

    #[test]
    fn global_shift_still_matches_under_systematic_drift() {
        let targets = five_cross_targets();
        let mut all_samples = Vec::new();
        let mut fixations = Vec::new();
        let n_per = 40usize;
        for (i, t) in targets.iter().enumerate() {
            let start_idx = i * n_per;
            let start_ts = i as f64 * 0.5;
            let (s, f) = synth_fixation(t.x_mm + 5.0, t.y_mm, n_per, start_idx, start_ts);
            all_samples.extend(s);
            fixations.push(f);
        }

        let cfg = MatchingConfig::default();
        let out = score(&all_samples, &fixations, &targets, &cfg);

        for m in &out.targets {
            assert!(m.matched_fixation, "target {} unmatched", m.label);
            // Raw residual shows in acc_x_deg (>0); metrics use raw positions.
            assert!(
                m.acc_x_deg > 0.1,
                "acc_x_deg should reflect raw shift, got {}",
                m.acc_x_deg
            );
            // offset_x_mm carries sign and magnitude in mm, independent of acc_*.
            assert!(
                (m.offset_x_mm - 5.0).abs() < 1e-6,
                "offset_x_mm should be the raw +5 mm shift, got {}",
                m.offset_x_mm
            );
            assert!(
                m.offset_y_mm.abs() < 1e-6,
                "offset_y_mm should be ~0 (no Y shift), got {}",
                m.offset_y_mm
            );
        }
    }

    #[test]
    fn four_of_five_fixations_leaves_one_unmatched() {
        let targets = five_cross_targets();
        let mut all_samples = Vec::new();
        let mut fixations = Vec::new();
        let n_per = 40usize;
        for (i, t) in targets.iter().take(4).enumerate() {
            let start_idx = i * n_per;
            let start_ts = i as f64 * 0.5;
            let (s, f) = synth_fixation(t.x_mm, t.y_mm, n_per, start_idx, start_ts);
            all_samples.extend(s);
            fixations.push(f);
        }

        let cfg = MatchingConfig::default();
        let out = score(&all_samples, &fixations, &targets, &cfg);

        let unmatched: Vec<&TargetScore> =
            out.targets.iter().filter(|m| !m.matched_fixation).collect();
        assert_eq!(unmatched.len(), 1, "exactly one unmatched expected");
        assert!(unmatched[0].acc_deg.is_nan());
        assert!(
            unmatched[0].data_loss_pct.is_nan(),
            "unmatched target must report NaN loss, not 0"
        );
        assert!(
            unmatched[0].offset_x_mm.is_nan() && unmatched[0].offset_y_mm.is_nan(),
            "unmatched target must report NaN offsets, not a stale/zero vector"
        );
        assert_eq!(unmatched[0].label, "SE");
    }

    /// Degenerate-shift guard: a lone fixation far from every target must stay unmatched (not
    /// shifted onto the centroid).
    #[test]
    fn single_far_fixation_matches_nothing_despite_global_shift() {
        let targets = five_cross_targets();
        let (samples, fx) = synth_fixation(10.0, 10.0, 40, 0, 0.0);
        let cfg = MatchingConfig::default();
        let out = score(&samples, &[fx], &targets, &cfg);
        assert!(
            !out.global_shift_applied,
            "shift must be suppressed for a single fixation"
        );
        assert!(
            out.targets.iter().all(|m| !m.matched_fixation),
            "no target may match a single stray fixation: {:#?}",
            out.targets
        );
    }

    /// Single-target guard: three far stray fixations must not validate the lone target.
    #[test]
    fn single_target_never_matches_stray_fixation_cloud() {
        let targets = vec![target("C", 148.5, 105.0)];
        let n_per = 40usize;
        let (mut samples, f1) = synth_fixation(20.0, 20.0, n_per, 0, 0.0);
        let (s2, f2) = synth_fixation(30.0, 25.0, n_per, n_per, 0.5);
        let (s3, f3) = synth_fixation(25.0, 35.0, n_per, 2 * n_per, 1.0);
        samples.extend(s2);
        samples.extend(s3);
        let out = score(&samples, &[f1, f2, f3], &targets, &MatchingConfig::default());
        assert!(
            !out.global_shift_applied,
            "shift must be suppressed for a 1-target layout"
        );
        assert!(
            !out.targets[0].matched_fixation,
            "stray cluster must not validate the lone target: {:#?}",
            out.targets
        );
    }

    /// A single fixation genuinely near a target still matches with the shift suppressed.
    #[test]
    fn single_close_fixation_still_matches_its_target() {
        let targets = five_cross_targets();
        let (samples, fx) = synth_fixation(150.0, 106.0, 40, 0, 0.0);
        let cfg = MatchingConfig::default();
        let out = score(&samples, &[fx], &targets, &cfg);
        let c = out.targets.iter().find(|m| m.label == "C").unwrap();
        assert!(c.matched_fixation, "close fixation should match C");
    }

    #[test]
    fn min_dur_filter_excludes_short_fixations() {
        let targets = vec![target("C", 100.0, 100.0)];
        let (samples, _full) = synth_fixation(100.0, 100.0, 40, 0, 0.0);
        // Forge a too-short fixation (< 100 ms).
        let short = Fixation {
            start_idx: 0,
            end_idx: 5,
            start_ts: 0.0,
            end_ts: 5.0 / 200.0,
            duration_ms: 30.0,
            pos_x_mm: 100.0,
            pos_y_mm: 100.0,
            distance_mm: 600.0,
        };
        let out = score(&samples, &[short], &targets, &MatchingConfig::default());
        assert_eq!(out.targets.len(), 1);
        assert_eq!(out.n_eligible_fixations, 0);
        assert!(!out.targets[0].matched_fixation);
    }

    /// Declaration order must not change the assignment (greedy NN would).
    #[test]
    fn assignment_independent_of_target_declaration_order() {
        // Cost structure that punishes greedy order; generous dist_lim (max_dist_fac = 1.0).
        let cfg = MatchingConfig {
            do_global_shift: false,
            max_dist_fac: 1.0,
            ..MatchingConfig::default()
        };
        let n_per = 40usize;

        let f1_pos = (1.0, 0.0);
        let f2_pos = (101.0, 0.0);
        let t_a = (0.0, 0.0);
        let t_b = (100.0, 0.0);

        let (samples_f1, fix_f1) = synth_fixation(f1_pos.0, f1_pos.1, n_per, 0, 0.0);
        let (samples_f2, fix_f2) = synth_fixation(f2_pos.0, f2_pos.1, n_per, n_per, 0.5);
        let mut all_samples = samples_f1;
        all_samples.extend(samples_f2);
        let fixations = vec![fix_f1, fix_f2];

        let order_a = vec![target("T_a", t_a.0, t_a.1), target("T_b", t_b.0, t_b.1)];
        let order_b = vec![target("T_b", t_b.0, t_b.1), target("T_a", t_a.0, t_a.1)];

        let metrics_a = score(&all_samples, &fixations, &order_a, &cfg).targets;
        let metrics_b = score(&all_samples, &fixations, &order_b, &cfg).targets;

        let m_a_t_a = metrics_a.iter().find(|m| m.label == "T_a").unwrap();
        let m_a_t_b = metrics_a.iter().find(|m| m.label == "T_b").unwrap();
        let m_b_t_a = metrics_b.iter().find(|m| m.label == "T_a").unwrap();
        let m_b_t_b = metrics_b.iter().find(|m| m.label == "T_b").unwrap();

        assert_eq!(m_a_t_a.matched_fixation, m_b_t_a.matched_fixation);
        assert_eq!(m_a_t_b.matched_fixation, m_b_t_b.matched_fixation);
        assert!((m_a_t_a.match_distance_mm - m_b_t_a.match_distance_mm).abs() < 1e-9);
        assert!((m_a_t_b.match_distance_mm - m_b_t_b.match_distance_mm).abs() < 1e-9);
    }

    /// A stray fixation closer to a wrong target must not be assigned to it; a target with no fixation stays unmatched.
    #[test]
    fn does_not_steal_a_fixation_for_an_unfixated_target() {
        // Three targets on a line: T1, T2, T3. dist_lim_mm computes
        // to min_inter_target_distance * 0.5 = 5.0 mm.
        let targets = vec![
            target("T1", 0.0, 0.0),
            target("T2", 10.0, 0.0),
            target("T3", 20.0, 0.0),
        ];

        // T3 has no fixation within dist_lim_mm: it must stay unmatched.
        let n_per = 40usize;
        let (samples_a, fix_a) = synth_fixation(0.0, 0.0, n_per, 0, 0.0);
        let (samples_b, fix_b) = synth_fixation(10.0, 0.0, n_per, n_per, 0.5);
        let mut all_samples = samples_a;
        all_samples.extend(samples_b);
        let fixations = vec![fix_a, fix_b];

        let cfg = MatchingConfig {
            do_global_shift: false,
            ..MatchingConfig::default()
        };
        let out = score(&all_samples, &fixations, &targets, &cfg);

        let m_t1 = out.targets.iter().find(|m| m.label == "T1").unwrap();
        let m_t2 = out.targets.iter().find(|m| m.label == "T2").unwrap();
        let m_t3 = out.targets.iter().find(|m| m.label == "T3").unwrap();

        assert!(m_t1.matched_fixation, "T1 should be matched");
        assert!(m_t2.matched_fixation, "T2 should be matched");
        assert!(
            !m_t3.matched_fixation,
            "T3 must be unmatched, got match_distance_mm = {}",
            m_t3.match_distance_mm
        );
        assert!((out.dist_lim_mm - 5.0).abs() < 1e-9);
    }

    /// Pins the gV per-sample 3D angle against hand-computed values. Target (100,100,0), gaze (110,110,0), identity R, t = (0,0,600): cos θ = 382000 / (√384200 · √380000) ≈ 0.999754, θ ≈ 1.270°, direction 45°, `acc_x_deg` = `acc_y_deg` ≈ 0.898°. The flat approximation `atan(√200/600)` ≈ 1.350° is wrong (the off-axis target is foreshortened).
    #[test]
    fn angle_decomposition_matches_glasses_validator_formula() {
        let cfg = MatchingConfig {
            do_global_shift: false,
            ..MatchingConfig::default()
        };
        let targets = vec![target("T", 100.0, 100.0)];
        let dt = 1.0 / 200.0;
        let n = 40usize;
        const IDENTITY_R: [f64; 9] = [
            1.0, 0.0, 0.0,
            0.0, 1.0, 0.0,
            0.0, 0.0, 1.0,
        ];
        let samples: Vec<GazeSampleMm> = (0..n)
            .map(|i| GazeSampleMm {
                surface: 0,
                device_ts: DeviceTime(i as f64 * dt),
                x_mm: 110.0,
                y_mm: 110.0,
                distance_mm: 600.0,
                r_obj_to_cam: IDENTITY_R,
                t_obj_to_cam: [0.0, 0.0, 600.0],
                lost: false,
            })
            .collect();
        let fx = Fixation {
            start_idx: 0,
            end_idx: n - 1,
            start_ts: 0.0,
            end_ts: (n - 1) as f64 * dt,
            duration_ms: n as f64 * dt * 1000.0,
            pos_x_mm: 110.0,
            pos_y_mm: 110.0,
            distance_mm: 600.0,
        };

        let out = score(&samples, &[fx], &targets, &cfg);

        let m = &out.targets[0];
        assert!(m.matched_fixation);

        let v_target = (100.0f64, 100.0f64, 600.0f64);
        let v_gaze = (110.0f64, 110.0f64, 600.0f64);
        let dot = v_gaze.0 * v_target.0 + v_gaze.1 * v_target.1 + v_gaze.2 * v_target.2;
        let n_t =
            (v_target.0.powi(2) + v_target.1.powi(2) + v_target.2.powi(2)).sqrt();
        let n_g =
            (v_gaze.0.powi(2) + v_gaze.1.powi(2) + v_gaze.2.powi(2)).sqrt();
        let expected_mag_deg = (dot / (n_t * n_g)).acos().to_degrees();
        let expected_acc_x = expected_mag_deg * (45.0f64.to_radians()).cos();
        let expected_acc_y = expected_mag_deg * (45.0f64.to_radians()).sin();

        assert!(
            (m.acc_x_deg - expected_acc_x).abs() < 1e-9,
            "acc_x_deg = {} expected {}",
            m.acc_x_deg,
            expected_acc_x
        );
        assert!(
            (m.acc_y_deg - expected_acc_y).abs() < 1e-9,
            "acc_y_deg = {} expected {}",
            m.acc_y_deg,
            expected_acc_y
        );
        // acc_deg is the magnitude angle (not hypot of per-axis atan2s, which over-counts).
        assert!(
            (m.acc_deg - expected_mag_deg).abs() < 1e-9,
            "acc_deg = {} expected {}",
            m.acc_deg,
            expected_mag_deg
        );
        let flat_approx_deg = (200.0f64.sqrt() / 600.0).atan().to_degrees();
        assert!(
            expected_mag_deg < flat_approx_deg,
            "3D angle {expected_mag_deg} should be < flat-surface approx {flat_approx_deg}"
        );
    }

    /// One target, 5-sample fixation 600 mm away with one sample lost: accuracy, both precisions and loss against an independent derivation (offset's unit vector, not `atan2`; std two-pass).
    #[test]
    fn precision_and_loss_metrics_on_a_known_window() {
        const IDENTITY_R: [f64; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        let gaze = [(10.0, 0.0), (12.0, 3.0), (f64::NAN, f64::NAN), (11.0, -2.0), (9.0, 1.0)];
        let samples: Vec<GazeSampleMm> = gaze
            .iter()
            .enumerate()
            .map(|(i, &(x, y))| GazeSampleMm {
                surface: 0,
                device_ts: DeviceTime(i as f64 * 0.05),
                x_mm: x,
                y_mm: y,
                distance_mm: 600.0,
                r_obj_to_cam: IDENTITY_R,
                t_obj_to_cam: [0.0, 0.0, 600.0],
                lost: x.is_nan(),
            })
            .collect();
        let fx = Fixation {
            start_idx: 0,
            end_idx: 4,
            start_ts: 0.0,
            end_ts: 0.2,
            duration_ms: 250.0,
            pos_x_mm: 10.5,
            pos_y_mm: 0.5,
            distance_mm: 600.0,
        };
        let cfg = MatchingConfig { do_global_shift: false, ..MatchingConfig::default() };
        let m = &score(&samples, &[fx], &[target("T", 0.0, 0.0)], &cfg).targets[0];
        assert!(m.matched_fixation);

        let per_axis: Vec<(f64, f64)> = gaze
            .iter()
            .map(|&(x, y)| {
                let r = (x * x + y * y).sqrt();
                let ang = (600.0 / (r * r + 600.0 * 600.0).sqrt()).acos().to_degrees();
                (ang * x / r, ang * y / r)
            })
            .collect();
        let axis = |k: usize| -> Vec<f64> { per_axis.iter().map(|p| if k == 0 { p.0 } else { p.1 }).collect() };
        let rms = |v: &[f64]| {
            let d: Vec<f64> = v.windows(2).filter(|w| !w[0].is_nan() && !w[1].is_nan()).map(|w| w[1] - w[0]).collect();
            (d.iter().map(|d| d * d).sum::<f64>() / d.len() as f64).sqrt()
        };
        let std = |v: &[f64]| {
            let f: Vec<f64> = v.iter().copied().filter(|x| !x.is_nan()).collect();
            let mean = f.iter().sum::<f64>() / f.len() as f64;
            (f.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / f.len() as f64).sqrt()
        };
        let (x, y) = (axis(0), axis(1));
        let close = |a: f64, b: f64, what: &str| assert!((a - b).abs() < 1e-12, "{what}: {a} vs {b}");
        close(m.acc_x_deg, nan_median(&x), "acc_x");
        close(m.acc_y_deg, nan_median(&y), "acc_y");
        close(m.acc_deg, nan_median(&x).hypot(nan_median(&y)), "acc");
        close(m.rms_x_deg, rms(&x), "rms_x");
        close(m.rms_y_deg, rms(&y), "rms_y");
        close(m.rms_deg, rms(&x).hypot(rms(&y)), "rms");
        close(m.std_x_deg, std(&x), "std_x");
        close(m.std_y_deg, std(&y), "std_y");
        close(m.std_deg, std(&x).hypot(std(&y)), "std");
        close(m.data_loss_pct, 20.0, "loss");
        close(m.match_distance_mm, 10.5f64.hypot(0.5), "match distance");
        close(m.offset_x_mm, 10.5, "offset x");
        close(m.offset_y_mm, 0.5, "offset y");
    }

    /// Window missing the row at 15 ms (200 Hz): the pair spanning the hole is dropped, as on the gap-free grid with a NaN row.
    #[test]
    fn precision_skips_pairs_across_a_missing_row_hole() {
        const IDENTITY_R: [f64; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        // Grid slots 0..=6; slot 3 never received.
        let grid_x = [10.0, 11.0, 12.5, f64::NAN, 14.0, 15.5, 16.0];
        let samples: Vec<GazeSampleMm> = grid_x
            .iter()
            .enumerate()
            .filter(|(_, x)| x.is_finite())
            .map(|(k, &x)| GazeSampleMm {
                surface: 0,
                device_ts: DeviceTime(k as f64 * 0.005),
                x_mm: x,
                y_mm: 0.0,
                distance_mm: 600.0,
                r_obj_to_cam: IDENTITY_R,
                t_obj_to_cam: [0.0, 0.0, 600.0],
                lost: false,
            })
            .collect();
        let fx = Fixation {
            start_idx: 0,
            end_idx: 5,
            start_ts: 0.0,
            end_ts: 0.03,
            // Set only to clear the min match duration gate; `score` reads it for eligibility, not the span.
            duration_ms: 250.0,
            pos_x_mm: 13.0,
            pos_y_mm: 0.0,
            distance_mm: 600.0,
        };
        let cfg = MatchingConfig { do_global_shift: false, ..MatchingConfig::default() };
        let rate = GazeRate { hz: Some(200.0), classifier_hz: 200.0 };
        let m = &super::score(&samples, &[fx], &[target("T", 0.0, 0.0)], &cfg, &rate).targets[0];
        assert!(m.matched_fixation);

        let ang = |x: f64| if x.is_nan() { f64::NAN } else { (600.0 / (x * x + 600.0 * 600.0).sqrt()).acos().to_degrees() };
        let grid: Vec<f64> = grid_x.iter().map(|&x| ang(x)).collect();
        let rms = |v: &[f64]| {
            let d: Vec<f64> = v.windows(2).filter(|w| !w[0].is_nan() && !w[1].is_nan()).map(|w| w[1] - w[0]).collect();
            (d.iter().map(|d| d * d).sum::<f64>() / d.len() as f64).sqrt()
        };
        let received: Vec<f64> = grid.iter().copied().filter(|a| a.is_finite()).collect();
        let naive = rms(&received);
        assert!((m.rms_x_deg - rms(&grid)).abs() < 1e-12, "{} vs {}", m.rms_x_deg, rms(&grid));
        assert!((m.rms_x_deg - naive).abs() > 1e-6, "fixture must separate hole-aware from naive pairing");
        assert!((m.rms_deg - rms(&grid)).abs() < 1e-12);
        assert_eq!(m.rms_y_deg, 0.0);
    }

    #[test]
    fn precision_helpers_skip_nan_and_are_nan_with_nothing_to_measure() {
        // Pairs (0,1) and (1,3) and (4,4); the two touching the NaN drop.
        // Contiguous 200 Hz stamps: no hole, only the received-NaN rule acts.
        let rate = GazeRate { hz: Some(200.0), classifier_hz: 200.0 };
        let rows = |n: usize| -> Vec<GazeSampleMm> {
            (0..n)
                .map(|i| GazeSampleMm {
                    surface: 0,
                    device_ts: DeviceTime(i as f64 * 0.005),
                    x_mm: 0.0,
                    y_mm: 0.0,
                    distance_mm: 600.0,
                    r_obj_to_cam: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                    t_obj_to_cam: [0.0, 0.0, 600.0],
                    lost: false,
                })
                .collect()
        };
        let v = [0.0, 1.0, 3.0, f64::NAN, 4.0, 4.0];
        assert!((rms_s2s(&rows(6), &v, &rate) - (5.0f64 / 3.0).sqrt()).abs() < 1e-12);
        assert!(rms_s2s(&rows(1), &[1.0], &rate).is_nan());
        assert!(rms_s2s(&rows(3), &[f64::NAN, 1.0, f64::NAN], &rate).is_nan());
        assert!((nan_std(&[1.0, 2.0, 3.0, 4.0, f64::NAN]) - 1.25f64.sqrt()).abs() < 1e-12);
        assert_eq!(nan_std(&[5.0]), 0.0);
        assert!(nan_std(&[]).is_nan());
        assert!(nan_std(&[f64::NAN]).is_nan());
    }

    /// The shift centres drop a point whole when either coordinate is
    /// not finite, so x and y always describe the same points.
    #[test]
    fn shift_centres_drop_a_point_with_either_coordinate_missing() {
        let pts = [(1.0, 10.0), (f64::NAN, 100.0), (3.0, f64::NAN), (5.0, 20.0)];
        assert_eq!(mean_xy(pts.iter().copied()), (3.0, 15.0));
        assert_eq!(median_xy(pts.iter().copied()), (3.0, 15.0));
        assert!(mean_xy([(f64::NAN, 1.0)].into_iter()).0.is_nan());
    }

    /// One target: the cutoff is the configured angle at the fixations'
    /// median distance, at the design distance when that is not a
    /// positive number.
    #[test]
    fn the_single_target_cutoff_follows_the_fixation_distance() {
        let cfg = MatchingConfig { do_global_shift: false, ..MatchingConfig::default() };
        let lim = |d: f64| {
            let (samples, mut fx) = synth_fixation(0.0, 0.0, 40, 0, 0.0);
            fx.distance_mm = d;
            score(&samples, &[fx], &[target("T", 0.0, 0.0)], &cfg).dist_lim_mm
        };
        let at = |d: f64| super::super::i2mc::deg_to_surface_mm(cfg.single_target_dist_lim_deg, d);
        assert!((lim(1500.0) - at(1500.0)).abs() < 1e-9);
        assert!((lim(0.0) - at(600.0)).abs() < 1e-9);
        assert!((lim(-5.0) - at(600.0)).abs() < 1e-9);
        assert!((lim(f64::NAN) - at(600.0)).abs() < 1e-9);
    }

    /// One target: the gate is an angle under the fixation's own pose. On a table tilted 60° (line of sight 600 mm, perpendicular 300 mm) a fixation 4° off along depth matches, 6° does not; 4.76° as mm at the perpendicular (25 mm) would refuse the 4° one (~84 mm).
    #[test]
    fn the_single_target_gate_is_an_angle_under_the_fixations_pose() {
        use crate::validation::tests::tilted;
        let cfg = MatchingConfig { do_global_shift: false, ..MatchingConfig::default() };
        let aim = (0.0, 0.0);
        let pose = tilted(0.0, aim, 60.0, 600.0, aim);
        let step_for = |deg: f64| {
            let (mut lo, mut hi) = (0.0, 2000.0);
            for _ in 0..200 {
                let mid = 0.5 * (lo + hi);
                if pose.angle_deg(aim, (0.0, mid)) < deg { lo = mid } else { hi = mid }
            }
            lo
        };
        let matched = |deg: f64| {
            let y = step_for(deg);
            let (samples, mut fx) = synth_fixation(0.0, y, 40, 0, 0.0);
            let samples: Vec<GazeSampleMm> = samples
                .iter()
                .map(|s| GazeSampleMm { device_ts: s.device_ts, ..tilted(0.0, (0.0, y), 60.0, 600.0, aim) })
                .collect();
            fx.distance_mm = samples[0].distance_mm;
            let out = score(&samples, &[fx], &[target("T", aim.0, aim.1)], &cfg);
            (out.targets[0].matched_fixation, y, out.dist_lim_mm)
        };
        let (four, y4, lim) = matched(4.0);
        assert!(four, "4° matches");
        assert!(!matched(6.0).0, "6° does not");
        // Positive control: a fixed mm gate at the perpendicular distance.
        assert!((lim - super::super::i2mc::deg_to_surface_mm(cfg.single_target_dist_lim_deg, 300.0)).abs() < 1e-9);
        assert!(y4 > lim, "fixture: the 4° fixation ({y4:.1} mm) lies beyond the old {lim:.1} mm radius");
    }

    /// One target on a plane tilted 60°: fixation A 3.0° off along depth (more surface mm, foreshortened), B 3.5° off across (fewer mm), both inside the 4.76° gate. The angle cost picks A; a mm cost picked B.
    #[test]
    fn a_tilted_single_target_matches_the_smaller_angle() {
        use crate::validation::tests::tilted;
        let cfg = MatchingConfig { do_global_shift: false, ..MatchingConfig::default() };
        let aim = (0.0, 0.0);
        let pose = tilted(0.0, aim, 60.0, 600.0, aim);
        let mm_for = |deg: f64, dir: (f64, f64)| {
            let (mut lo, mut hi) = (0.0, 2000.0);
            for _ in 0..200 {
                let mid = 0.5 * (lo + hi);
                if pose.angle_deg(aim, (dir.0 * mid, dir.1 * mid)) < deg { lo = mid } else { hi = mid }
            }
            (dir.0 * lo, dir.1 * lo)
        };
        let a = mm_for(3.0, (0.0, 1.0));
        let b = mm_for(3.5, (1.0, 0.0));
        assert!(a.1.hypot(a.0) > b.0.hypot(b.1), "fixture: A has more surface mm ({a:?} vs {b:?})");
        let n = 40;
        let mut samples = Vec::new();
        let mut fixations = Vec::new();
        for (k, at) in [b, a].into_iter().enumerate() {
            let t0 = k as f64 * 0.5;
            let (s, mut fx) = synth_fixation(at.0, at.1, n, k * n, t0);
            samples.extend(s.iter().map(|s| GazeSampleMm { device_ts: s.device_ts, ..tilted(0.0, at, 60.0, 600.0, aim) }));
            fx.distance_mm = samples[k * n].distance_mm;
            fixations.push(fx);
        }
        let m = &score(&samples, &fixations, &[target("T", aim.0, aim.1)], &cfg).targets[0];
        assert!(m.matched_fixation);
        assert!((m.match_distance_mm - a.0.hypot(a.1)).abs() < 1e-6, "A matched: {} mm", m.match_distance_mm);
        assert!((m.acc_deg - 3.0).abs() < 0.05, "A's accuracy: {}", m.acc_deg);
    }

    /// A 200 Hz fixation of 41 rows spanning 250 ms: 10 grid rows never captured count as loss, 10 of 51.
    #[test]
    fn target_loss_counts_holes_inside_the_fixation() {
        let (full, _) = synth_fixation(10.0, 0.0, 51, 0, 0.0);
        let samples: Vec<GazeSampleMm> = full.into_iter().enumerate().filter(|(i, _)| !(10..20).contains(i)).map(|(_, s)| s).collect();
        assert_eq!(samples.len(), 41);
        let fx = Fixation {
            start_idx: 0,
            end_idx: 40,
            start_ts: 0.0,
            end_ts: 0.25,
            duration_ms: 255.0,
            pos_x_mm: 10.0,
            pos_y_mm: 0.0,
            distance_mm: 600.0,
        };
        let cfg = MatchingConfig { do_global_shift: false, ..MatchingConfig::default() };
        let rate = GazeRate { hz: Some(200.0), classifier_hz: 200.0 };
        let m = &super::score(&samples, std::slice::from_ref(&fx), &[target("T", 0.0, 0.0)], &cfg, &rate).targets[0];
        assert!((m.data_loss_pct - 100.0 * 10.0 / 51.0).abs() < 1e-9, "{}", m.data_loss_pct);
        // A rate above the rows' never makes loss negative: expected never drops below the rows.
        let slow = GazeRate { hz: Some(50.0), classifier_hz: 50.0 };
        let m = &super::score(&samples, &[fx], &[target("T", 0.0, 0.0)], &cfg, &slow).targets[0];
        assert!(m.data_loss_pct >= 0.0 && m.data_loss_pct.abs() < 1e-9, "{}", m.data_loss_pct);
    }

    /// One target, a fixation 1° off it whose samples carry no usable
    /// pose (zeroed R, or every sample lost): the angular gate is NaN and
    /// the fixation matches nothing. The same fixation under a pose matches.
    #[test]
    fn a_single_target_fixation_without_a_pose_matches_nothing() {
        use crate::validation::tests::tilted;
        let cfg = MatchingConfig { do_global_shift: false, ..MatchingConfig::default() };
        let aim = (0.0, 0.0);
        let y = super::super::i2mc::deg_to_surface_mm(1.0, 600.0);
        let matched = |edit: &dyn Fn(GazeSampleMm) -> GazeSampleMm| {
            let (samples, mut fx) = synth_fixation(0.0, y, 40, 0, 0.0);
            let samples: Vec<GazeSampleMm> = samples
                .iter()
                .map(|s| edit(GazeSampleMm { device_ts: s.device_ts, ..tilted(0.0, (0.0, y), 0.0, 600.0, aim) }))
                .collect();
            fx.distance_mm = 600.0;
            score(&samples, &[fx], &[target("T", aim.0, aim.1)], &cfg).targets[0].matched_fixation
        };
        assert!(matched(&|s| s), "with a pose: matched");
        assert!(!matched(&|s| GazeSampleMm { r_obj_to_cam: [0.0; 9], ..s }), "zeroed R: not matched");
        assert!(!matched(&|s| GazeSampleMm { lost: true, ..s }), "every sample lost: not matched");
    }

    /// A fixation made only of bridged samples has no position. It is
    /// matched to nothing, and scoring returns (a NaN cost would never
    /// let the assignment finish).
    #[test]
    fn a_fixation_without_a_position_matches_nothing() {
        let targets = five_cross_targets();
        let (samples, mut fx) = synth_fixation(148.5, 105.0, 40, 0, 0.0);
        fx.pos_x_mm = f64::NAN;
        fx.pos_y_mm = f64::NAN;
        for shift in [false, true] {
            let cfg = MatchingConfig { do_global_shift: shift, min_fixations_for_shift: 1, ..MatchingConfig::default() };
            let out = score(&samples, &[fx.clone()], &targets, &cfg);
            assert!(out.targets.iter().all(|t| !t.matched_fixation), "shift {shift}");
        }
    }

    #[test]
    fn nan_median_basic() {
        assert!((nan_median(&[1.0, 3.0, 2.0]) - 2.0).abs() < 1e-12);
        assert!((nan_median(&[1.0, 2.0]) - 1.5).abs() < 1e-12);
        assert!(nan_median(&[]).is_nan());
        assert!((nan_median(&[f64::NAN, 5.0]) - 5.0).abs() < 1e-12);
    }
}
