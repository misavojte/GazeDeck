use super::*;
use nalgebra::Rotation3;

pub(in crate::projection) const SURFACE: (f64, f64) = (340.0, 190.0);
const FX: f64 = 890.0;
const CX: f64 = 800.0;
const CY: f64 = 600.0;

pub(in crate::projection) fn k() -> Matrix3<f64> {
    Matrix3::new(FX, 0.0, CX, 0.0, FX, CY, 0.0, 0.0, 1.0)
}

/// Surface-to-camera rotation at true time `t`: plane 600 mm ahead, head yaws and pitches sinusoidally.
fn head(t: f64) -> (Rotation3<f64>, Vector3<f64>) {
    let yaw = 12f64.to_radians() * (2.0 * std::f64::consts::PI * 0.45 * t).sin();
    let pitch = 6f64.to_radians() * (2.0 * std::f64::consts::PI * 0.31 * t + 1.0).sin();
    let r = Rotation3::from_euler_angles(pitch, yaw, 0.0);
    // Plane centre (170, 95) mm sits 600 mm ahead at rest; the camera rotates about its own centre.
    let t_vec = r * Vector3::new(-170.0, -95.0, 600.0);
    (r, t_vec)
}

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    }
}

/// Poses at 30 Hz stamped `lag` late; 200 Hz gaze fixating surface points, deliberately imperfect: VOR gain 0.93, 0.3 °/s drift, 0.25–1.2 s fixations with saccades, ±0.6 px noise, 1.5° calibration bias, 0.08° / 0.5 mm pose jitter, ±4 ms per-frame stamp wobble.
fn synth(lag: f64, seconds: f64) -> (Vec<LagGaze>, Vec<SurfacePose>) {
    synth_with(|_| lag, seconds)
}

pub(in crate::projection) fn synth_with(lag: impl Fn(f64) -> f64, seconds: f64) -> (Vec<LagGaze>, Vec<SurfacePose>) {
    let mut rng = Lcg(7);
    let mut anchors = Vec::new();
    let mut t = 0.0;
    while t < seconds {
        let (r, tv) = head(t);
        let jitter = Rotation3::from_scaled_axis(Vector3::new(rng.next(), rng.next(), rng.next()) * 0.16f64.to_radians());
        let r = jitter * r;
        let tv = tv + Vector3::new(rng.next(), rng.next(), rng.next());
        let wobble = rng.next() * 0.008;
        anchors.push(SurfacePose::new(r.scaled_axis(), tv, DeviceTime(1000.0 + t + lag(t) + wobble)));
        t += 1.0 / 30.0;
    }
    let bias = (1.5f64.to_radians().tan() * FX, 0.0);
    let mut gazes = Vec::new();
    let (mut t, mut fix_end) = (0.0, 0.0);
    let (mut target, mut drift, mut fix_head) = (Vector3::zeros(), Vector3::zeros(), (0.0, 0.0));
    while t < seconds {
        if t >= fix_end {
            t += 0.030;
            target = Vector3::new(40.0 + (rng.next() + 0.5) * 260.0, 30.0 + (rng.next() + 0.5) * 130.0, 0.0);
            let dir = rng.next() * std::f64::consts::TAU;
            drift = Vector3::new(dir.cos(), dir.sin(), 0.0) * (600.0 * 0.3f64.to_radians());
            fix_end = t + 0.25 + (rng.next() + 0.5) * 0.95;
            let (r, _) = head(t);
            let (p, y, _) = r.euler_angles();
            fix_head = (p, y);
        }
        let (r, tv) = head(t);
        let (p, y, _) = r.euler_angles();
        // Gain below one: the fixated point slips with the head.
        let slip = Vector3::new(-(y - fix_head.1), -(p - fix_head.0), 0.0) * (600.0 * 0.07);
        let world = target + drift * (t - (fix_end - 1.2)).max(0.0) + slip;
        let q = r * world + tv;
        gazes.push(LagGaze {
            ts: DeviceTime(1000.0 + t),
            x_px: FX * q.x / q.z + CX + bias.0 + rng.next() * 1.2,
            y_px: FX * q.y / q.z + CY + bias.1 + rng.next() * 1.2,
        });
        t += 1.0 / 200.0;
    }
    (gazes, anchors)
}

/// Coarser grid and fewer resamples keep a debug test fast.
fn fast_cfg() -> SceneLagConfig {
    SceneLagConfig { step_s: 0.004, bootstrap: 60, gain_min: 0.9, gain_max: 1.0, gain_step: 0.05, ..SceneLagConfig::default() }
}

fn estimate(lag: f64) -> SceneLagEstimate {
    let (g, a) = synth(lag, 40.0);
    let k_inv = k().try_inverse().unwrap();
    SceneLag::new(fast_cfg(), SURFACE).estimate(&g, &a, &k_inv).expect("enough windows")
}

#[test]
fn recovers_zero_lag() {
    let e = estimate(0.0);
    assert!(e.lag_s.abs() < 0.005, "{e:?}");
}

#[test]
fn recovers_a_late_scene_stamp() {
    let e = estimate(0.040);
    assert!((e.lag_s - 0.040).abs() < 0.005, "{e:?}");
    assert!(e.ci_low_s <= 0.040 && 0.040 <= e.ci_high_s, "{e:?}");
}

#[test]
fn recovers_an_early_scene_stamp_the_size_of_the_g3s() {
    let e = estimate(-0.070);
    assert!((e.lag_s + 0.070).abs() < 0.005, "{e:?}");
}

/// ±120 ms is inside the 150 ms grid and is not read as the edge.
#[test]
fn recovers_120_ms_either_way() {
    let lag = SceneLag::new(SceneLagConfig { step_s: 0.004, ..SceneLagConfig::default() }, SURFACE);
    for truth in [0.120, -0.120] {
        let e = estimate(truth);
        assert!((e.lag_s - truth).abs() < 0.005, "{truth}: {e:?}");
        assert!(!lag.at_grid_edge(&e), "{truth}: {e:?}");
    }
}

/// A lag past the grid lands on its edge, and says so.
#[test]
fn a_lag_past_the_grid_reads_as_its_edge() {
    let lag = SceneLag::new(SceneLagConfig { step_s: 0.004, ..SceneLagConfig::default() }, SURFACE);
    for truth in [0.200, -0.200, 0.300] {
        let e = estimate(truth);
        assert!(lag.at_grid_edge(&e), "{truth}: {e:?}");
    }
}

/// The edge rule on numbers alone: two steps in; the no-interval sentinel judged on its point estimate only.
#[test]
fn the_edge_is_two_grid_steps_wide() {
    let lag = SceneLag::new(SceneLagConfig::default(), SURFACE);
    let est = |lag_s, lo, hi| SceneLagEstimate {
        lag_s,
        ci_low_s: lo,
        ci_high_s: hi,
        windows: 20,
        vor_gain: 1.0,
        rejected: 0,
        gain_term_s: None,
    };
    assert!(!lag.at_grid_edge(&est(0.030, 0.025, 0.035)));
    assert!(lag.at_grid_edge(&est(0.147, 0.145, 0.148)), "estimate two steps in");
    assert!(lag.at_grid_edge(&est(0.140, 0.135, 0.146)), "upper bound two steps in");
    assert!(lag.at_grid_edge(&est(-0.140, -0.150, -0.135)), "lower bound on the edge");
    assert!(!lag.at_grid_edge(&est(0.140, 0.135, 0.144)), "three steps in is inside");
    assert!(!lag.at_grid_edge(&est(0.030, -0.150, 0.150)), "no interval: the point decides");
    assert!(lag.at_grid_edge(&est(0.149, -0.150, 0.150)));
}

#[test]
fn a_still_head_gives_no_estimate() {
    let (g, _) = synth(0.0, 20.0);
    let still: Vec<SurfacePose> = (0..600)
        .map(|i| {
            let (r, tv) = head(0.0);
            SurfacePose::new(r.scaled_axis(), tv, DeviceTime(1000.0 + i as f64 / 30.0))
        })
        .collect();
    let k_inv = k().try_inverse().unwrap();
    assert!(SceneLag::new(SceneLagConfig::default(), SURFACE).estimate(&g, &still, &k_inv).is_none());
}

/// 2 s of poses removed mid-recording (stamps 1019..1021) from the setup of the gap-free recovery tests: `synth(lag, 40.0)`, `fast_cfg`. 40 s, not 20: `MIN_BLOCKS` 4 s bootstrap blocks need windows in five of them, and a gap in a 20 s run can empty one. Every window kept has its lag span `[t0 - range_s, t1 + range_s]` clear of the gap, so no stamp is scored on the chord.
#[test]
fn a_two_second_pose_gap_leaves_the_scene_lag_unbiased() {
    let (g, mut a) = synth(0.034, 40.0);
    a.retain(|p| !(1019.0..1021.0).contains(&p.device_ts().secs()));
    let k_inv = k().try_inverse().unwrap();
    let lag = SceneLag::new(fast_cfg(), SURFACE);
    let (range, max_gap) = (lag.config().range_s, lag.config().max_pose_gap_s);
    let ts: Vec<f64> = a.iter().map(|p| p.device_ts().secs()).collect();
    let w = lag.windows(&g, &a, &k_inv);
    assert!(!w.is_empty());
    for w in &w {
        let (from, to) = (w.t0.secs() - range, w.t1.secs() + range);
        assert!(!(1019.0..1021.0).contains(&from) && !(1019.0..1021.0).contains(&to) && !(from < 1019.0 && to > 1021.0), "{from} {to}");
        let before = ts.iter().rposition(|&p| p <= from).expect("pose before");
        let after = ts.iter().position(|&p| p >= to).expect("pose after");
        assert!(ts[before..=after].windows(2).all(|p| p[1] - p[0] <= max_gap), "{from} {to}");
    }
    let e = lag.estimate(&g, &a, &k_inv).expect("enough windows");
    assert!((e.lag_s - 0.034).abs() < 0.005, "{e:?}");
    assert!(!lag.at_grid_edge(&e), "{e:?}");
}

/// Tags every 100 ms, over `max_pose_gap_s`: nothing is interpolable, so no window and no estimate.
#[test]
fn sparse_poses_give_no_scene_lag() {
    let (g, a) = synth(0.034, 20.0);
    let a: Vec<SurfacePose> = a.into_iter().step_by(3).collect();
    let k_inv = k().try_inverse().unwrap();
    let lag = SceneLag::new(fast_cfg(), SURFACE);
    assert!(lag.windows(&g, &a, &k_inv).is_empty());
    assert!(lag.estimate(&g, &a, &k_inv).is_none());
}

#[test]
fn a_pose_gap_drops_the_windows_across_it() {
    let (g, mut a) = synth(0.0, 20.0);
    a.retain(|p| !(1005.0..1015.0).contains(&p.device_ts().secs()));
    let k_inv = k().try_inverse().unwrap();
    let w = SceneLag::new(SceneLagConfig::default(), SURFACE).windows(&g, &a, &k_inv);
    assert!(w.iter().all(|w| w.t1.secs() < 1005.0 || w.t0.secs() > 1015.0));
}
