//! The nodding scorer against known truth.

use super::*;
use crate::validation::{score_lag, LagScore, LagStatus};

fn score(e: &NodEpisode) -> LagScore {
    score_lag(&e.gazes, &e.poses, Some(e.camera_matrix), Some(e.surface_mm), Some(e.hold_mm))
}

/// Lags spread over ±100 ms, one per seed.
fn lag_of(seed: u64) -> f64 {
    -0.1 + 0.2 * ((seed as f64 * 0.618_034) % 1.0)
}

/// A perfect eye: no noise, no parallax, gain 1, always on the point.
const PERFECT: NodSim = NodSim {
    noise_deg: 0.0,
    white_deg: 0.0,
    vor_gain: [1.0, 1.0],
    eye_mm: [0.0; 3],
    look_away: 0.0,
    blink_every_s: 0.0,
    break_off_deg: 90.0,
    pose_rot_deg: 0.0,
    pose_t_mm: 0.0,
    jitter_s: 0.0,
    drop: 0.0,
    blur_from_deg_s: 1e9,
    ..NodSim::REFERENCE
};

/// The truth means what the scorer reads: a perfect eye's gaze, anchored at
/// its stamp plus `lag_s` between the bracketing poses, lands on the held
/// point; at zero lag it does not. Checked through `SurfacePose`, not the
/// scorer, so a sign error in the simulator cannot hide behind one in it.
#[test]
fn the_simulated_lag_is_the_one_that_anchors_gaze_on_the_point() {
    let sim = NodSim { lag_s: 0.040, ..PERFECT }.generate();
    let k_inv = nalgebra::Matrix3::from_row_slice(&sim.camera_matrix).try_inverse().unwrap();
    let poses: Vec<SurfacePose> = sim
        .poses
        .iter()
        .map(|p| SurfacePose::new(Vector3::from(p.rvec.unwrap()), Vector3::from(p.tvec.unwrap()), p.device_ts))
        .collect();
    let miss = |shift: f64| {
        let mut worst = 0.0_f64;
        for g in sim.gazes.iter().step_by(7) {
            let t = g.device_ts.secs() + shift;
            let k = poses.partition_point(|p| p.device_ts().secs() <= t);
            if k == 0 || k >= poses.len() {
                continue;
            }
            let pose = poses[k - 1].interpolate(&poses[k], crate::clock::DeviceTime(t));
            let (x, y) = pose.project(&k_inv, g.x_px, g.y_px).unwrap();
            worst = worst.max((x - sim.hold_mm.0).hypot(y - sim.hold_mm.1));
        }
        worst
    };
    // Interpolating 30 Hz poses across a minimum-jerk swing: well under 1 mm.
    assert!(miss(0.040) < 1.0, "at the true lag: {}", miss(0.040));
    assert!(miss(0.0) > 5.0, "at zero lag: {}", miss(0.0));
}

#[test]
fn a_perfect_eye_gives_the_lag_exactly() {
    for seed in 0..4 {
        let lag = lag_of(seed);
        let s = score(&NodSim { seed, lag_s: lag, ..PERFECT }.generate());
        assert_eq!(s.status, LagStatus::Good, "{seed}: {s:?}");
        assert!((s.lag_ms - lag * 1000.0).abs() < 0.5, "{seed}: {s:?}");
    }
}

/// Realistic nodding, 10 s: parallax, gain 0.95/0.92, correlated gaze noise,
/// look-aways, blinks flagged valid, break-off, blur drops. Usable answers are
/// right within their interval and a few ms. How many steps are usable is
/// the bench's 60-seed rate less a margin: 83 % at 200/30 Hz, 72 % at 50/25 Hz.
#[test]
fn realistic_nodding_recovers_the_lag_within_its_interval() {
    for (name, base, min_usable) in [("200/30 Hz", NodSim::REFERENCE, 7), ("50/25 Hz", NodSim::LOW_RATE, 5)] {
        let (mut usable, mut covered, mut sum_abs) = (0, 0, 0.0);
        let seeds = 10;
        for seed in 0..seeds {
            let lag = lag_of(seed);
            let s = score(&NodSim { seed: seed + 100, lag_s: lag, ..base }.generate());
            if !s.usable() {
                continue;
            }
            let err = s.lag_ms - lag * 1000.0;
            usable += 1;
            sum_abs += err.abs();
            covered += usize::from(s.ci_low_ms <= lag * 1000.0 && lag * 1000.0 <= s.ci_high_ms);
            assert!(err.abs() < 10.0, "{name} {seed}: {err:+.1} ms {s:?}");
            assert!(s.ci_low_ms - 2.0 <= lag * 1000.0 && lag * 1000.0 <= s.ci_high_ms + 2.0, "{name} {seed}: confidently wrong {s:?}");
        }
        assert!(usable >= min_usable, "{name}: {usable}/{seeds} usable");
        assert!(sum_abs / usable as f64 <= 3.5, "{name}: mean |error| {:.2}", sum_abs / usable as f64);
        assert!(covered * 10 >= usable * 8, "{name}: {covered}/{usable} covered");
    }
}

/// Looking away 40 % of the step and every re-fixation's own offset (gain
/// under 1) do not move the answer: the mean error over seeds stays near 0.
#[test]
fn look_aways_do_not_bias_the_lag() {
    let mut errs = Vec::new();
    for seed in 0..10 {
        let lag = lag_of(seed);
        let s = score(&NodSim { seed: seed + 200, lag_s: lag, look_away: 0.4, noise_deg: 0.2, vor_gain: [0.85, 0.85], ..NodSim::REFERENCE }.generate());
        if s.usable() {
            errs.push(s.lag_ms - lag * 1000.0);
        }
    }
    let mean = errs.iter().sum::<f64>() / errs.len() as f64;
    assert!(errs.len() >= 7 && mean.abs() < 1.0, "{} usable, mean {mean:+.2} ms: {errs:?}", errs.len());
}

/// The eye answering the head 8 ms late reads as 8 ms less lag: physiology no
/// VOR method separates from the device.
#[test]
fn a_vor_latency_adds_to_the_lag_one_for_one() {
    let s = score(&NodSim { lag_s: 0.030, vor_latency_s: 0.008, ..PERFECT }.generate());
    assert!((s.lag_ms - 22.0).abs() < 0.5, "{s:?}");
}

#[test]
fn a_still_head_is_no_head_motion() {
    let s = score(&NodSim { amp_deg: (0.0, 0.0), ..NodSim::REFERENCE }.generate());
    assert_eq!(s.status, LagStatus::NoHeadMotion, "{s:?}");
}

/// Eyes that never come back to the point leave nothing held: never an
/// applied lag.
#[test]
fn eyes_off_the_point_are_never_applied() {
    for seed in 0..4 {
        let s = score(&NodSim { seed, look_away: 0.97, ..NodSim::REFERENCE }.generate());
        assert!(!s.usable() || (s.lag_ms - NodSim::REFERENCE.lag_s * 1000.0).abs() < 5.0, "{seed}: {s:?}");
    }
}

/// Swings too small to carry the lag are not applied, whatever the interval.
#[test]
fn tiny_swings_are_not_applied() {
    for seed in 0..4 {
        let s = score(&NodSim { seed, amp_deg: (1.0, 2.0), ..NodSim::REFERENCE }.generate());
        assert!(!s.usable(), "{seed}: {s:?}");
    }
}

/// A stable calibration error: the gaze dot 1.5° to 3° beside the point the
/// eyes hold. Each fixation run has its own offset, so the dot need not land
/// on the point; the lag and the usable share stay as without it.
#[test]
fn a_calibration_offset_does_not_move_the_lag() {
    for offset in [(1.5, -1.5), (3.0, 2.0)] {
        let (mut usable, mut sum) = (0, 0.0);
        for seed in 0..5 {
            let lag = lag_of(seed);
            let s = score(&NodSim { seed: seed + 300, lag_s: lag, calib_offset_deg: offset, ..NodSim::REFERENCE }.generate());
            if s.usable() {
                usable += 1;
                sum += s.lag_ms - lag * 1000.0;
                assert!((s.lag_ms - lag * 1000.0).abs() < 10.0, "{offset:?} {seed}: {s:?}");
            }
        }
        assert!(usable >= 4, "{offset:?}: {usable}/5 usable");
        assert!((sum / f64::from(usable)).abs() < 2.0, "{offset:?}: mean error {:.2}", sum / f64::from(usable));
    }
}
