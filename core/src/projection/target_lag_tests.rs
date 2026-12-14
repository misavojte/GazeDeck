use super::*;
use crate::projection::LagGaze;
use nalgebra::{Rotation3, Unit};

const FX: f64 = 890.0;
const CX: f64 = 800.0;
const CY: f64 = 600.0;
const TARGET: (f64, f64) = (170.0, 95.0);

fn k_inv() -> Matrix3<f64> {
    Matrix3::new(FX, 0.0, CX, 0.0, FX, CY, 0.0, 0.0, 1.0).try_inverse().unwrap()
}

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    }
}

#[derive(Clone, Copy)]
struct Nod {
    lag_s: f64,
    seconds: f64,
    yaw_deg: f64,
    pitch_deg: f64,
    gain: f64,
    noise_px: f64,
    away: &'static [(f64, f64)],
    neck: bool,
}

const NOD: Nod = Nod { lag_s: 0.034, seconds: 6.0, yaw_deg: 15.0, pitch_deg: 10.0, gain: 0.95, noise_px: 3.0, away: &[], neck: false };

/// Camera-to-world rotation at true time `t`: "no" for half the step, then "yes", at 0.5 Hz.
fn head(n: &Nod, t: f64) -> Rotation3<f64> {
    let w = std::f64::consts::TAU * 0.5;
    let (yaw, pitch) = if t < n.seconds / 2.0 { (n.yaw_deg * (w * t).sin(), 0.0) } else { (0.0, n.pitch_deg * (w * t).sin()) };
    Rotation3::from_axis_angle(&Vector3::y_axis(), yaw.to_radians()) * Rotation3::from_axis_angle(&Vector3::x_axis(), -pitch.to_radians())
}

/// Poses at 30 Hz stamped `lag_s` late, 200 Hz gaze holding the target with
/// a slerped VOR of gain `gain` about the rest direction, a 1° calibration
/// offset, uniform pixel noise, and look-aways to points 10–25° off.
fn episode(n: &Nod) -> (Vec<LagGaze>, Vec<SurfacePose>) {
    let target = Vector3::new(TARGET.0, TARGET.1, 0.0);
    let c0 = Vector3::new(TARGET.0, TARGET.1, -600.0);
    let neck = Vector3::new(0.0, -80.0, 100.0);
    let centre = |r: &Rotation3<f64>| if n.neck { (c0 - neck) + r * neck } else { c0 };
    let mut poses = Vec::new();
    let mut t = -0.3;
    while t < n.seconds + 0.3 {
        let r = head(n, t);
        let r_cs = r.inverse();
        let tv = -(r_cs * centre(&r));
        poses.push(SurfacePose::new(r_cs.scaled_axis(), tv, DeviceTime(1000.0 + t + n.lag_s)));
        t += 1.0 / 30.0;
    }
    let mut rng = Lcg(11);
    let rest = (target - c0).normalize();
    let bias = Rotation3::from_euler_angles(1f64.to_radians(), -0.7f64.to_radians(), 0.0);
    let mut gazes = Vec::new();
    let away = Rotation3::from_euler_angles(0.18, -0.30, 0.0);
    let mut t = 0.0;
    while t < n.seconds {
        let looking_away = n.away.iter().any(|&(a, b)| (a..b).contains(&t));
        let r = head(n, t);
        let need = (r.inverse() * (target - centre(&r))).normalize();
        let axis = rest.cross(&need);
        let d = if axis.norm() > 1e-12 {
            Rotation3::from_axis_angle(&Unit::new_normalize(axis), rest.dot(&need).clamp(-1.0, 1.0).acos() * n.gain) * rest
        } else {
            rest
        };
        let d = if looking_away { away * bias * d } else { bias * d };
        gazes.push(LagGaze {
            ts: DeviceTime(1000.0 + t),
            x_px: FX * d.x / d.z + CX + n.noise_px * 2.0 * rng.next(),
            y_px: FX * d.y / d.z + CY + n.noise_px * 2.0 * rng.next(),
        });
        t += 1.0 / 200.0;
    }
    (gazes, poses)
}

fn run(n: &Nod) -> TargetLagEstimate {
    let (g, p) = episode(n);
    TargetLag::default().estimate(&g, &p, &k_inv(), TARGET).expect("an estimate")
}

#[test]
fn six_seconds_of_nodding_recover_the_lag() {
    for lag in [-0.110, -0.020, 0.0, 0.034, 0.090] {
        let e = run(&Nod { lag_s: lag, ..NOD });
        assert!((e.lag_s - lag).abs() < 0.001, "{lag}: {e:?}");
        assert!(e.ci_low_s <= lag && lag <= e.ci_high_s, "{lag}: {e:?}");
        assert!(e.ci_high_s - e.ci_low_s < 0.010, "{lag}: {e:?}");
        assert!(!TargetLag::default().at_grid_edge(&e), "{lag}: {e:?}");
    }
}

/// 2 s of poses removed at the step's middle (stamps 1003.5..1005.5 on the 6 s `NOD`, 6 s is enough). Every sample kept at either pass has poses gap-free over its candidate extent `window ± coarse_step_s`, refine grid included.
#[test]
fn a_two_second_pose_gap_leaves_the_target_lag_unbiased() {
    let (g, mut p) = episode(&NOD);
    p.retain(|q| !(1003.5..1005.5).contains(&q.device_ts().secs()));
    let e = TargetLag::default().estimate(&g, &p, &k_inv(), TARGET).expect("an estimate");
    assert!((e.lag_s - 0.034).abs() < 0.001, "{e:?}");
    assert!(e.ci_low_s <= 0.034 && 0.034 <= e.ci_high_s, "{e:?}");
    assert!(e.ci_high_s - e.ci_low_s < 0.010, "{e:?}");
    assert!(!TargetLag::default().at_grid_edge(&e), "{e:?}");
    let tl = TargetLag::default();
    let c = *tl.config();
    let ts: Vec<f64> = p.iter().map(|q| q.device_ts().secs()).collect();
    let r = c.range_s;
    let passes = [(-r, r), (e.lag_s - c.local_s, e.lag_s + c.local_s)];
    for w in passes {
        let kept: Vec<&LagGaze> = tl.bracketed_gazes(&g, &ts, w).collect();
        assert!(!kept.is_empty());
        for t in kept.iter().map(|s| s.ts.secs()) {
            let (from, to) = (t + w.0 - c.coarse_step_s, t + w.1 + c.coarse_step_s);
            let a = ts.iter().rposition(|&q| q <= from).expect("pose before");
            let b = ts.iter().position(|&q| q >= to).expect("pose after");
            assert!(ts[a..=b].windows(2).all(|q| q[1] - q[0] <= c.max_pose_gap_s), "{t} {w:?}");
        }
    }
}

/// Tags every 100 ms, over `max_pose_gap_s`: no sample is bracketed, so no estimate (an off-by-one would extrapolate past the last pose).
#[test]
fn sparse_poses_give_no_target_lag() {
    let (g, p) = episode(&NOD);
    let p: Vec<SurfacePose> = p.into_iter().step_by(3).collect();
    assert!(TargetLag::default().estimate(&g, &p, &k_inv(), TARGET).is_none());
}

#[test]
fn the_gain_is_fitted_not_read_as_lag() {
    for gain in [0.85, 1.0, 1.08] {
        let e = run(&Nod { gain, ..NOD });
        assert!((e.lag_s - NOD.lag_s).abs() < 0.0015, "{gain}: {e:?}");
        assert!(e.gain.iter().all(|g| (g - gain).abs() < 0.05), "{gain}: {e:?}");
    }
}

/// Looking away is dropped, not fitted.
#[test]
fn look_aways_are_trimmed() {
    let e = run(&Nod { away: &[(0.8, 1.6), (3.4, 4.6)], ..NOD });
    assert!((e.lag_s - NOD.lag_s).abs() < 0.002, "{e:?}");
    assert!(e.held < e.samples * 75 / 100, "the look-aways were fitted: {e:?}");
    assert!(TargetLag::default().held_target(&e), "{e:?}");
}

/// Neck rotation translates the camera; the target direction comes from the pose, so it is modelled.
#[test]
fn neck_rotation_is_not_read_as_lag() {
    let e = run(&Nod { neck: true, ..NOD });
    assert!((e.lag_s - NOD.lag_s).abs() < 0.001, "{e:?}");
}

/// Shifting every gaze stamp by `x` moves the answer by exactly `-x`: the
/// held set does not depend on where the poses happen to fall.
#[test]
fn a_stamp_shift_moves_the_answer_by_the_shift() {
    let (g, p) = episode(&NOD);
    let base = TargetLag::default().estimate(&g, &p, &k_inv(), TARGET).unwrap();
    for x in [-0.040, 0.025] {
        let moved: Vec<LagGaze> = g.iter().map(|s| LagGaze { ts: DeviceTime(s.ts.secs() + x), ..*s }).collect();
        let e = TargetLag::default().estimate(&moved, &p, &k_inv(), TARGET).unwrap();
        assert!((e.lag_s - (base.lag_s - x)).abs() < 2e-4, "{x}: {e:?} vs {base:?}");
    }
}

/// Gaze still in the head while the head turns fits with a gain near 0:
/// the eyes were not on the target, whatever the residual says.
#[test]
fn a_gaze_that_does_not_hold_the_target_is_refused() {
    let still = episode(&Nod { yaw_deg: 0.0, pitch_deg: 0.0, ..NOD }).0;
    let e = TargetLag::default().estimate(&still, &episode(&NOD).1, &k_inv(), TARGET);
    assert!(e.is_none_or(|e| !TargetLag::default().held_target(&e)), "{e:?}");
    let ok = run(&NOD);
    assert!(TargetLag::default().held_target(&ok), "{ok:?}");
}

#[test]
fn a_still_head_shows_in_the_head_turn() {
    let e = run(&Nod { yaw_deg: 0.3, pitch_deg: 0.3, ..NOD });
    assert!(e.head_deg < 20.0, "{e:?}");
    assert!(run(&NOD).head_deg > 100.0);
}

#[test]
fn a_lag_past_the_grid_reads_as_the_edge() {
    let e = run(&Nod { lag_s: 0.200, ..NOD });
    assert!(TargetLag::default().at_grid_edge(&e), "{e:?}");
}

#[test]
fn student_t_matches_the_table() {
    for (dof, t) in [(5, 2.571), (9, 2.262), (19, 2.093), (30, 2.042), (40, 2.021), (60, 2.000), (120, 1.980)] {
        assert!((student_t975(dof) - t).abs() < 0.003, "{dof}");
    }
}

/// A "no" alone, or a "yes" alone: the still axis's gain is fixed at 1, not
/// fitted to noise, and the lag comes from the moving one.
#[test]
fn one_axis_of_nodding_is_enough() {
    for (yaw, pitch) in [(15.0, 0.0), (0.0, 10.0)] {
        let e = run(&Nod { yaw_deg: yaw, pitch_deg: pitch, seconds: 4.0, ..NOD });
        assert!((e.lag_s - NOD.lag_s).abs() < 0.001, "{yaw}/{pitch}: {e:?}");
        assert_eq!(e.gain.iter().filter(|g| g.is_nan()).count(), 1, "{e:?}");
        assert!(TargetLag::default().held_target(&e), "{e:?}");
    }
}
