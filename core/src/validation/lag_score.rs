//! The gaze-to-scene lag measured in a validation episode: [`LagScore`].
//!
//! Device stamps for gaze and scene can disagree by tens of ms per session (G3 −20 to −110 ms, Hessels et al. 2025; one Neon session +34 ms). The remedy is a nodding task: fixate one point, shake the head "no", then nod "yes" (gazeMapper, Niehorster et al. 2025). The episode ends with it, holding the middle validation point; [`crate::projection::TargetLag`] scores the lag at which gaze best follows that point's direction in the camera, over the nodding step only (`NodBoundary`). Against a simulator with known truth (`nod_sim`), 10 s of realistic Neon nodding is usable 5 times in 6 with RMSE 2.5 ms, 15 s nearly always with 1.9 ms (`examples/nod_truth.rs`).

use nalgebra::Matrix3;
use serde::{Deserialize, Serialize};

use crate::clock::DeviceTime;
use crate::projection::{
    reproj_ceiling_px, LagGaze, ProjectionConfig, SceneLag, SceneLagConfig, SurfacePose, TargetLag, MIN_POSE_TAGS,
};
use crate::recording::{GazeRow, PoseRow};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum LagStatus {
    Good,
    /// At most `FAIR_CI_MS` wide: usable, a longer nod would tighten it.
    Fair,
    Imprecise,
    /// Estimate or interval at the lag grid edge (`SceneLag::at_grid_edge`): the true lag may lie beyond. Not applied, however narrow.
    OutOfRange,
    /// The head barely moved: the task was not done.
    NoHeadMotion,
    /// Head turned (by the poses) but the eyes did not hold the middle point: looking elsewhere, or no counter-rotation (fitted VOR gain outside `TargetLagConfig`'s range). Nodding more does not help.
    NoStillGaze,
    /// No intrinsics or surface size in the capture, or too few poses.
    Unavailable,
}

pub const GOOD_CI_MS: f64 = 10.0;
pub const FAIR_CI_MS: f64 = 20.0;
/// Head rotation over the nodding step, by the poses, below which the task was not done, degrees (one nod cycle is about 40).
const MIN_HEAD_MOTION_DEG: f64 = 20.0;
/// Turn of the held point's direction over the held samples below which an estimate is not applied, degrees: two and a half "no" cycles of ±10°. Below it, known-lag recordings read up to 16 ms off with intervals that did not say so.
const MIN_HELD_TURN_DEG: f64 = 100.0;


/// The lag measured in one episode. Add `lag_ms` to gaze stamps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct LagScore {
    pub status: LagStatus,
    #[serde(with = "super::score::nan_as_null")]
    #[specta(type = Option<f64>)]
    pub lag_ms: f64,
    #[serde(with = "super::score::nan_as_null")]
    #[specta(type = Option<f64>)]
    pub ci_low_ms: f64,
    #[serde(with = "super::score::nan_as_null")]
    #[specta(type = Option<f64>)]
    pub ci_high_ms: f64,
    #[serde(with = "super::score::nan_as_null")]
    #[specta(type = Option<f64>)]
    pub vor_gain: f64,
    /// Jackknife blocks (1 s) the interval rests on, and gaze samples dropped as not on the point.
    pub windows: u32,
    pub rejected: u32,
    /// Turn of the held point's direction over the held samples, degrees; without an estimate, the head's turn over the step by the poses (`SceneLag::head_turn_deg`).
    pub head_motion_deg: f64,
}

impl LagScore {
    fn unavailable(status: LagStatus, head_motion_deg: f64) -> Self {
        Self {
            status,
            lag_ms: f64::NAN,
            ci_low_ms: f64::NAN,
            ci_high_ms: f64::NAN,
            vor_gain: f64::NAN,
            windows: 0,
            rejected: 0,
            head_motion_deg,
        }
    }

    #[must_use]
    pub fn usable(&self) -> bool {
        matches!(self.status, LagStatus::Good | LagStatus::Fair)
    }
}

/// The episode's [`SceneLag`]: only its head-turn measure is used, to tell a
/// still head from gaze that did not hold the point.
fn head_turn(surface_mm: (f64, f64)) -> SceneLag {
    SceneLag::new(SceneLagConfig::default(), surface_mm)
}

/// The live pose-acceptance rule on a recorded row: a copy of `analysis::reproject::pose_accepted` (`validation` cannot reach `analysis`); tests pin the shared cases.
#[must_use]
pub fn lag_pose_accepted(p: &PoseRow) -> bool {
    if p.rvec.is_none() || p.tvec.is_none() {
        return false;
    }
    if p.forward_blur == Some(true) {
        return true;
    }
    // The live gate's own count; `detected_tag_ids` is the frame's. No count: refused.
    let tags = p.pose_tag_count.and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
    let min_tags = if p.tracked == Some(true) { 1 } else { MIN_POSE_TAGS };
    tags >= min_tags
        && p.reproj_err_px.is_some_and(|e| e <= reproj_ceiling_px(&ProjectionConfig::default(), tags))
}

/// Score the episode's gaze and poses. `camera_matrix` row-major; `surface_mm`
/// the validation surface; `hold_mm` the point held while nodding, surface mm
/// (the target nearest the middle, as the GUI shows it).
#[must_use]
pub fn score_lag(
    gazes: &[GazeRow],
    poses: &[PoseRow],
    camera_matrix: Option<[f64; 9]>,
    surface_mm: Option<(f64, f64)>,
    hold_mm: Option<(f64, f64)>,
) -> LagScore {
    let (Some(m), Some(surface), Some(hold)) = (camera_matrix, surface_mm, hold_mm) else {
        return LagScore::unavailable(LagStatus::Unavailable, 0.0);
    };
    let Some(k_inv) = Matrix3::from_row_slice(&m).try_inverse() else {
        return LagScore::unavailable(LagStatus::Unavailable, 0.0);
    };
    let mut anchors: Vec<SurfacePose> = poses
        .iter()
        .filter(|p| lag_pose_accepted(p))
        .filter_map(|p| {
            let (r, t) = (p.rvec?, p.tvec?);
            Some(SurfacePose::new(r.into(), t.into(), p.device_ts))
        })
        .collect();
    anchors.sort_by(|a, b| a.device_ts().secs().total_cmp(&b.device_ts().secs()));
    anchors.dedup_by(|a, b| a.device_ts() == b.device_ts());
    if anchors.len() < 30 {
        return LagScore::unavailable(LagStatus::Unavailable, 0.0);
    }
    let usable = |g: &&GazeRow| {
        !matches!(g.valid, Some(false)) && g.x_px.is_finite() && g.y_px.is_finite() && !g.raw_x_norm.is_nan()
    };
    // Blinks are not filtered by lid opening: a blink moves gaze by a near constant for 0.2 s, which the trim drops or which does not follow the head; either way the lag is unchanged (`examples/nod_truth.rs`, 1.5° blinks every 1.5 s: −0.25 ms filtered, +0.06 unfiltered).
    let mut samples: Vec<LagGaze> = gazes
        .iter()
        .filter(usable)
        .map(|g| LagGaze { ts: DeviceTime(g.device_ts.secs()), x_px: g.x_px, y_px: g.y_px })
        .collect();
    samples.sort_by(|a, b| a.ts.secs().total_cmp(&b.ts.secs()));
    let (Some(first), Some(last)) = (samples.first(), samples.last()) else {
        return LagScore::unavailable(LagStatus::NoHeadMotion, 0.0);
    };
    let turned = head_turn(surface).head_turn_deg(&anchors, first.ts.secs(), last.ts.secs());
    if turned < MIN_HEAD_MOTION_DEG {
        return LagScore::unavailable(LagStatus::NoHeadMotion, turned);
    }
    let target = TargetLag::default();
    let Some(e) = target.estimate(&samples, &anchors, &k_inv, hold).filter(|e| target.held_target(e)) else {
        return LagScore::unavailable(LagStatus::NoStillGaze, turned);
    };
    let fitted: Vec<f64> = e.gain.iter().copied().filter(|g| !g.is_nan()).collect();
    LagScore {
        status: status(e.head_deg, target.at_grid_edge(&e), (e.ci_high_s - e.ci_low_s) * 1000.0),
        lag_ms: e.lag_s * 1000.0,
        ci_low_ms: e.ci_low_s * 1000.0,
        ci_high_ms: e.ci_high_s * 1000.0,
        vor_gain: fitted.iter().sum::<f64>() / fitted.len() as f64,
        windows: u32::try_from(e.blocks).unwrap_or(u32::MAX),
        rejected: u32::try_from(e.samples - e.held).unwrap_or(u32::MAX),
        head_motion_deg: e.head_deg,
    }
}

/// The verdict on an estimate resting on `held_turn_deg` of the held point's
/// turn, whose 95 % interval is `width_ms` wide.
fn status(held_turn_deg: f64, at_grid_edge: bool, width_ms: f64) -> LagStatus {
    if at_grid_edge {
        LagStatus::OutOfRange
    } else if held_turn_deg < MIN_HELD_TURN_DEG || width_ms > FAIR_CI_MS {
        LagStatus::Imprecise
    } else if width_ms <= GOOD_CI_MS {
        LagStatus::Good
    } else {
        LagStatus::Fair
    }
}

/// Also the generator of `validation::tests`, which scores it through
/// `compute_episode_metrics`.
#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use nalgebra::{Rotation3, Vector3};

    const FX: f64 = 890.0;
    pub(in crate::validation) const SURFACE: (f64, f64) = (340.0, 190.0);
    pub(in crate::validation) const HOLD: Option<(f64, f64)> = Some((SURFACE.0 / 2.0, SURFACE.1 / 2.0));

    pub(in crate::validation) fn camera() -> [f64; 9] {
        [FX, 0.0, 800.0, 0.0, FX, 600.0, 0.0, 0.0, 1.0]
    }

    /// Head yaw and pitch at `t` for an episode that ends in the nodding task:
    /// still while the targets are fixated, then 5 s of +-15 deg "no" and
    /// 5 s of +-10 deg "yes" at 0.5 Hz.
    pub(in crate::validation) fn head(t: f64, nod: bool) -> Rotation3<f64> {
        let w = std::f64::consts::TAU * 0.5;
        let (yaw, pitch) = if !nod || t < 8.0 {
            (0.0, 0.0)
        } else if t < 13.0 {
            (15f64.to_radians() * (w * (t - 8.0)).sin(), 0.0)
        } else {
            (0.0, 10f64.to_radians() * (w * (t - 13.0)).sin())
        };
        Rotation3::from_axis_angle(&Vector3::y_axis(), yaw) * Rotation3::from_axis_angle(&Vector3::x_axis(), -pitch)
    }

    /// Rows of a 20 s episode, poses stamped `lag_s` late, gaze on the centre
    /// target with VOR gain 0.95 and 1 px noise.
    fn episode(lag_s: f64, nod: bool) -> (Vec<GazeRow>, Vec<PoseRow>) {
        episode_with(lag_s, |t| head(t, nod), |t| head(t, nod))
    }

    /// [`episode`] with the head the poses see (`pose_head`) and the head the
    /// gaze counter-rotates (`gaze_head`) given apart. `gaze_head(t) =
    /// pose_head(t + d)` makes those gaze rows measure a lag of `lag_s + d`.
    pub(in crate::validation) fn episode_with(
        lag_s: f64,
        pose_head: impl Fn(f64) -> Rotation3<f64>,
        gaze_head: impl Fn(f64) -> Rotation3<f64>,
    ) -> (Vec<GazeRow>, Vec<PoseRow>) {
        let c = Vector3::new(SURFACE.0 / 2.0, SURFACE.1 / 2.0, -600.0);
        let target = Vector3::new(SURFACE.0 / 2.0, SURFACE.1 / 2.0, 0.0);
        let mut poses = Vec::new();
        let mut t = 0.0;
        while t < 20.0 {
            let r_cs = pose_head(t).inverse();
            let tv = -(r_cs * c);
            let rv = r_cs.scaled_axis();
            poses.push(
                serde_json::from_value::<PoseRow>(serde_json::json!({
                    "device_ts": 1000.0 + t + lag_s, "rvec": [rv.x, rv.y, rv.z], "tvec": [tv.x, tv.y, tv.z],
                    "distance_mm": 600.0, "surface": 0, "detected_tag_ids": [1, 2, 3, 4], "pose_tag_count": 4, "reproj_err_px": 0.5
                }))
                .unwrap(),
            );
            t += 1.0 / 30.0;
        }
        let mut gazes = Vec::new();
        let mut state: u64 = 3;
        let mut noise = || {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((state >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * 2.0
        };
        let still = (target - c).normalize();
        let mut t = 0.0;
        while t < 20.0 {
            let need = gaze_head(t).inverse() * (target - c);
            let axis = still.cross(&need.normalize());
            let angle = still.dot(&need.normalize()).clamp(-1.0, 1.0).acos() * 0.95;
            let d = if axis.norm() > 1e-12 {
                Rotation3::from_axis_angle(&nalgebra::Unit::new_normalize(axis), angle) * still
            } else {
                still
            };
            gazes.push(
                serde_json::from_value::<GazeRow>(serde_json::json!({
                    "device_ts": 1000.0 + t, "x_px": FX * d.x / d.z + 800.0 + noise(), "y_px": FX * d.y / d.z + 600.0 + noise(),
                    "valid": true, "raw_x_norm": 0.5, "raw_y_norm": 0.5, "dropped_by_freshness": false
                }))
                .unwrap(),
            );
            t += 1.0 / 200.0;
        }
        (gazes, poses)
    }

    #[test]
    fn a_nodding_episode_recovers_the_lag() {
        for lag in [0.034, -0.070] {
            let (g, p) = episode(lag, true);
            let s = score_lag(&g, &p, Some(camera()), Some(SURFACE), HOLD);
            assert!(s.usable(), "{lag}: {s:?}");
            assert!((s.lag_ms - lag * 1000.0).abs() < 3.0, "{lag}: {s:?}");
            assert!(s.ci_low_ms <= s.lag_ms && s.lag_ms <= s.ci_high_ms, "{lag}: {s:?}");
            assert!(s.ci_high_ms - s.ci_low_ms < 20.0, "{lag}: {s:?}");
            assert_eq!(s.status, status(s.head_motion_deg, false, s.ci_high_ms - s.ci_low_ms), "{lag}: {s:?}");
            assert!((s.vor_gain - 0.95).abs() < 0.03, "{lag}: {s:?}");
        }
    }

    /// A head that turns under a gaze that stays put in the head (no VOR):
    /// the poses say the head moved, the fit says the eyes did not hold the
    /// point. A still head under the same gaze is no head motion.
    #[test]
    fn a_gaze_that_does_not_hold_the_point_is_not_read_as_a_still_head() {
        for (nod, want) in [(true, LagStatus::NoStillGaze), (false, LagStatus::NoHeadMotion)] {
            let (g, _) = episode(0.034, false);
            let (_, p) = episode(0.034, nod);
            let s = score_lag(&g, &p, Some(camera()), Some(SURFACE), HOLD);
            assert_eq!(s.status, want, "nod {nod}: {s:?}");
            assert_eq!(s.head_motion_deg >= MIN_HEAD_MOTION_DEG, nod, "nod {nod}: {s:?}");
        }
    }

    /// Blinks the tracker left `valid`, the gaze thrown 200 px off while the
    /// lid is closed, leave the score as it was.
    #[test]
    fn blinks_do_not_move_the_lag() {
        let (g, p) = episode(0.034, true);
        let clean = score_lag(&g, &p, Some(camera()), Some(SURFACE), HOLD);
        let mut blinked = g.clone();
        for row in &mut blinked {
            let t = row.device_ts.secs() - 1000.0;
            row.eyelid_aperture_mm = Some([10.0, 10.0]);
            if (9.0..9.15).contains(&t) || (14.0..14.15).contains(&t) {
                row.eyelid_aperture_mm = Some([0.5, 0.4]);
                row.x_px += 200.0;
            }
        }
        let s = score_lag(&blinked, &p, Some(camera()), Some(SURFACE), HOLD);
        assert!(s.usable() && (s.lag_ms - clean.lag_ms).abs() < 0.5, "{s:?} vs {clean:?}");
    }

    /// Without the held point there is nothing to fit to.
    #[test]
    fn no_held_point_is_unavailable() {
        let (g, p) = episode(0.034, true);
        assert_eq!(score_lag(&g, &p, Some(camera()), Some(SURFACE), None).status, LagStatus::Unavailable);
    }

    /// ±120 ms is inside the 150 ms grid: recovered and applied like any
    /// other lag, and not mistaken for the edge.
    #[test]
    fn a_lag_of_120_ms_either_way_is_measured() {
        for lag in [0.120, -0.120] {
            let (g, p) = episode(lag, true);
            let s = score_lag(&g, &p, Some(camera()), Some(SURFACE), HOLD);
            assert!(s.usable(), "{lag}: {s:?}");
            assert!((s.lag_ms - lag * 1000.0).abs() < 3.0, "{lag}: {s:?}");
        }
    }

    /// A true lag past the grid has its minimum on the edge with a narrow
    /// interval there, which the width rule alone would apply.
    #[test]
    fn a_lag_past_the_grid_is_refused_not_applied() {
        for lag in [0.200, -0.200] {
            let (g, p) = episode(lag, true);
            let s = score_lag(&g, &p, Some(camera()), Some(SURFACE), HOLD);
            assert_eq!(s.status, LagStatus::OutOfRange, "{lag}: {s:?}");
            assert!(!s.usable());
        }
    }

    #[test]
    fn no_nodding_says_so_instead_of_guessing() {
        let (g, p) = episode(0.030, false);
        let s = score_lag(&g, &p, Some(camera()), Some(SURFACE), HOLD);
        assert_eq!(s.status, LagStatus::NoHeadMotion, "{s:?}");
        assert!(!s.usable());
    }

    #[test]
    fn a_capture_without_intrinsics_is_unavailable() {
        let (g, p) = episode(0.0, true);
        assert_eq!(score_lag(&g, &p, None, Some(SURFACE), HOLD).status, LagStatus::Unavailable);
    }

    /// Thirty accepted poses at least; the first 30 of the episode are a
    /// still head, so with them the verdict moves on to the motion.
    #[test]
    fn fewer_than_thirty_poses_is_unavailable() {
        let (g, mut p) = episode(0.0, true);
        p.truncate(30);
        assert_eq!(score_lag(&g, &p, Some(camera()), Some(SURFACE), HOLD).status, LagStatus::NoHeadMotion);
        p.truncate(29);
        assert_eq!(score_lag(&g, &p, Some(camera()), Some(SURFACE), HOLD).status, LagStatus::Unavailable);
    }

    /// Gaze the tracker marked invalid, or without a pixel or a raw
    /// position, is not scored: rows with each defect, and a pixel 300 px
    /// off, leave the score as it was.
    #[test]
    fn invalid_gaze_rows_are_not_scored() {
        let (g, p) = episode(0.034, true);
        let clean = score_lag(&g, &p, Some(camera()), Some(SURFACE), HOLD);
        let mut noisy = g.clone();
        for (k, row) in g.iter().enumerate() {
            let mut j = row.clone();
            j.device_ts = DeviceTime(row.device_ts.secs() + 0.0025);
            j.x_px += 300.0;
            match k % 4 {
                0 => j.valid = Some(false),
                1 => j.x_px = f64::NAN,
                2 => j.y_px = f64::NAN,
                _ => j.raw_x_norm = f64::NAN,
            }
            noisy.push(j);
        }
        assert_eq!(score_lag(&noisy, &p, Some(camera()), Some(SURFACE), HOLD), clean);
    }

    #[test]
    fn the_status_follows_the_grid_edge_then_the_held_turn_then_the_width() {
        let m = MIN_HELD_TURN_DEG;
        assert_eq!(status(m - 0.1, true, 1.0), LagStatus::OutOfRange);
        assert_eq!(status(m - 0.1, false, 1.0), LagStatus::Imprecise);
        assert_eq!(status(m, false, GOOD_CI_MS), LagStatus::Good);
        assert_eq!(status(m, false, GOOD_CI_MS + 0.1), LagStatus::Fair);
        assert_eq!(status(m, false, FAIR_CI_MS), LagStatus::Fair);
        assert_eq!(status(m, false, FAIR_CI_MS + 0.1), LagStatus::Imprecise);
    }

    #[test]
    fn usable_only_for_good_and_fair() {
        use LagStatus::*;
        for (status, usable) in [
            (Good, true),
            (Fair, true),
            (Imprecise, false),
            (OutOfRange, false),
            (NoHeadMotion, false),
            (NoStillGaze, false),
            (Unavailable, false),
        ] {
            assert_eq!(LagScore::unavailable(status, 0.0).usable(), usable, "{status:?}");
        }
    }

    fn pose(fields: serde_json::Value) -> PoseRow {
        let mut row = serde_json::json!({
            "device_ts": 1.0, "rvec": [0.0, 0.0, 0.0], "tvec": [0.0, 0.0, 600.0],
            "distance_mm": 600.0, "surface": 0, "detected_tag_ids": [1, 2, 3, 4], "pose_tag_count": 4, "reproj_err_px": 0.1
        });
        for (k, v) in fields.as_object().unwrap() {
            row[k] = v.clone();
        }
        serde_json::from_value(row).unwrap()
    }

    /// The live gate: a solved pose, enough tags (one when the planar lock
    /// tracked it), a residual under the ceiling for that count; a pose
    /// fitted by forward blur has no residual and passed its own gate.
    #[test]
    fn a_pose_is_accepted_by_the_live_rule() {
        use serde_json::json;
        let c = |n| reproj_ceiling_px(&ProjectionConfig::default(), n);
        assert!(lag_pose_accepted(&pose(json!({}))));
        assert!(!lag_pose_accepted(&pose(json!({"rvec": null}))));
        assert!(!lag_pose_accepted(&pose(json!({"tvec": null}))));
        assert!(lag_pose_accepted(&pose(json!({"forward_blur": true, "reproj_err_px": null, "detected_tag_ids": []}))));
        let two = MIN_POSE_TAGS as u64;
        assert!(lag_pose_accepted(&pose(json!({"pose_tag_count": two, "reproj_err_px": c(MIN_POSE_TAGS)}))));
        assert!(!lag_pose_accepted(&pose(json!({"pose_tag_count": two, "reproj_err_px": c(MIN_POSE_TAGS) + 0.01}))));
        assert!(!lag_pose_accepted(&pose(json!({"pose_tag_count": two, "reproj_err_px": null}))));
        assert!(!lag_pose_accepted(&pose(json!({"pose_tag_count": 1}))));
        assert!(lag_pose_accepted(&pose(json!({"pose_tag_count": 1, "tracked": true}))));
        assert!(!lag_pose_accepted(&pose(json!({"pose_tag_count": 1, "tracked": false}))));
        // The live count wins over the frame's detections and a fit's count.
        assert!(!lag_pose_accepted(&pose(json!({"pose_tag_count": 1, "fit_tag_count": 4}))));
        assert!(!lag_pose_accepted(&pose(json!({"pose_tag_count": null}))), "no count: refused");
    }
}
