//! Properties of the carry and the seed: the part of `ForwardBlur` that decides whether the fit is safe.

use super::*;
use crate::surface::Surface;

fn identity_pose() -> ([f64; 3], [f64; 3]) {
    ([0.0, 0.0, 0.0], [0.0, 0.0, 500.0])
}

fn surface() -> Surface {
    Surface::default()
}

/// A camera with a plausible focal length (`CalibrationData::identity()` has `fx = 1`, turning a 30 px pan into 30 radians).
fn camera() -> nalgebra::Matrix3<f64> {
    let mut k = nalgebra::Matrix3::identity();
    k[(0, 0)] = 900.0;
    k[(1, 1)] = 900.0;
    k[(0, 2)] = 32.0;
    k[(1, 2)] = 32.0;
    k
}

#[test]
fn there_is_no_seed_before_the_first_accepted_pose() {
    let fb = ForwardBlur::new(ForwardBlurConfig::default(), &surface());
    assert!(fb.seed().is_none(), "nothing to carry from yet");
}

#[test]
fn a_still_camera_seeds_the_anchor_unchanged() {
    let mut fb = ForwardBlur::new(ForwardBlurConfig::default(), &surface());
    let (r, t) = identity_pose();
    fb.note_detected(&r, &t);
    fb.note_motion(0.0, 0.0, 900.0);
    let (sr, st) = fb.seed().expect("anchored");
    assert!(sr.iter().all(|v| v.abs() < 1e-9), "{sr:?}");
    for (a, b) in st.iter().zip(t.iter()) {
        assert!((a - b).abs() < 1e-9);
    }
}

/// Motion accumulates: three equal frames rotate three times as far, sign per `(dx, dy) -> (dy/f, -dx/f)`.
#[test]
fn the_carry_accumulates_measured_motion() {
    let mut fb = ForwardBlur::new(ForwardBlurConfig::default(), &surface());
    let (r, t) = identity_pose();
    fb.note_detected(&r, &t);
    let f = 900.0;
    for _ in 0..3 {
        fb.note_motion(9.0, 0.0, f);
    }
    let (sr, _) = fb.seed().expect("anchored");
    let mag = (sr[0] * sr[0] + sr[1] * sr[1] + sr[2] * sr[2]).sqrt();
    assert!((mag - 3.0 * (9.0f64 / f)).abs() < 1e-4, "swept {mag}");
    // A pan in +x is a rotation about -y.
    assert!(sr[1].abs() > sr[0].abs() && sr[1].abs() > sr[2].abs(), "{sr:?}");
}

/// A new accepted pose re-anchors and clears the accumulation.
#[test]
fn an_accepted_pose_reanchors_the_carry() {
    let mut fb = ForwardBlur::new(ForwardBlurConfig::default(), &surface());
    let (r, t) = identity_pose();
    fb.note_detected(&r, &t);
    fb.note_motion(30.0, 12.0, 900.0);
    let drifted = fb.seed().expect("anchored").0;
    assert!(drifted.iter().any(|v| v.abs() > 1e-6), "should have drifted");
    fb.note_detected(&r, &t);
    let fresh = fb.seed().expect("re-anchored").0;
    assert!(fresh.iter().all(|v| v.abs() < 1e-9), "carry must clear: {fresh:?}");
}

/// A discontinuity drops everything: retained rotations no longer span consecutive frames.
#[test]
fn a_reset_drops_the_seed() {
    let mut fb = ForwardBlur::new(ForwardBlurConfig::default(), &surface());
    let (r, t) = identity_pose();
    fb.note_detected(&r, &t);
    assert!(fb.seed().is_some());
    fb.reset();
    assert!(fb.seed().is_none());
}

/// Non-finite motion and an absurd focal length are ignored, not allowed to poison the carry.
#[test]
fn nonsense_motion_is_ignored() {
    let mut fb = ForwardBlur::new(ForwardBlurConfig::default(), &surface());
    let (r, t) = identity_pose();
    fb.note_detected(&r, &t);
    fb.note_motion(f64::NAN, 0.0, 900.0);
    fb.note_motion(1.0, f64::INFINITY, 900.0);
    fb.note_motion(1.0, 1.0, 0.0);
    let (sr, _) = fb.seed().expect("anchored");
    assert!(sr.iter().all(|v| v.abs() < 1e-12), "carry was poisoned: {sr:?}");
}

/// A frame with no seed is declined and counted, never guessed at.
#[test]
fn recovery_without_a_seed_is_declined_and_counted() {
    let cfg = ForwardBlurConfig::default();
    let mut fb = ForwardBlur::new(cfg, &surface());
    let cal = crate::camera::CalibrationData::identity();
    let gray = vec![128u8; 64 * 64];
    let out = fb.recover(
        &gray,
        64,
        64,
        (20.0, 0.0),
        &surface(),
        &cal.camera_matrix,
        &cal.distortion_coefficients,
        &cal.distortion_model,
    );
    assert!(out.is_none());
    assert_eq!(fb.stats().skipped_no_seed, 1);
    assert_eq!(fb.stats().attempted, 0, "a frame with no seed is not an attempt");
}

/// Below the motion floor the stage stands down.
#[test]
fn a_still_frame_is_not_a_blur_problem() {
    let cfg = ForwardBlurConfig::default();
    let mut fb = ForwardBlur::new(cfg, &surface());
    let (r, t) = identity_pose();
    fb.note_detected(&r, &t);
    let cal = crate::camera::CalibrationData::identity();
    let gray = vec![128u8; 64 * 64];
    let out = fb.recover(
        &gray,
        64,
        64,
        (0.2, 0.1),
        &surface(),
        &cal.camera_matrix,
        &cal.distortion_coefficients,
        &cal.distortion_model,
    );
    assert!(out.is_none());
    assert_eq!(fb.stats().skipped_no_motion, 1);
    assert_eq!(fb.stats().attempted, 0);
}

/// `apply` folds the motion itself, on every frame: without it the carry stays identity and the seed degrades to the zero-order hold (18.98 degrees p50 across a 200-400 ms gap).
#[test]
fn apply_carries_the_frame_motion_on_a_frame_it_declines() {
    let mut fb = ForwardBlur::new(ForwardBlurConfig::default(), &surface());
    let (r, t) = identity_pose();
    fb.note_detected(&r, &t);
    let cal = crate::camera::CalibrationData::identity();
    let gray = vec![128u8; 64 * 64];
    let (mut rv, mut tv) = (None, None);
    let (mut dist, mut reproj, mut tags) = (0.0, None, 0usize);
    let solved = Solved {
        rvec: &mut rv,
        tvec: &mut tv,
        distance_mm: &mut dist,
        reproj_px: &mut reproj,
        tag_count: &mut tags,
        tracked: false,
    };
    // No usable solve and a real pan: the fit declines on this synthetic image, the carry must still move.
    let k = camera();
    assert!(!fb.apply(
        solved,
        &gray,
        64,
        64,
        Some((30.0, 0.0)),
        &surface(),
        &k,
        &cal.distortion_coefficients,
        &cal.distortion_model,
    ));
    let (sr, _) = fb.seed().expect("still anchored");
    let swept = (sr[0] * sr[0] + sr[1] * sr[1] + sr[2] * sr[2]).sqrt();
    assert!(
        (swept - 30.0 / 900.0).abs() < 1e-6,
        "apply must integrate the motion it was handed: swept {swept}"
    );
}

/// A solve the acceptance policy refuses is still a solve: the fallback leaves it alone and does not seed from it (a pose nobody believed).
#[test]
fn a_refused_solve_is_neither_replaced_nor_trusted_as_a_seed() {
    let mut fb = ForwardBlur::new(ForwardBlurConfig::default(), &surface());
    let (r, t) = identity_pose();
    fb.note_detected(&r, &t);
    fb.note_motion(30.0, 0.0, 900.0);
    let carried = fb.seed().expect("anchored").0;

    let cal = crate::camera::CalibrationData::identity();
    let gray = vec![128u8; 64 * 64];
    let (mut rv, mut tv) = (Some(nalgebra::Vector3::new(0.1, 0.0, 0.0)), Some(nalgebra::Vector3::new(0.0, 0.0, 400.0)));
    let (mut dist, mut reproj, mut tags) = (400.0, Some(9.0), 4usize);
    let solved = Solved {
        rvec: &mut rv,
        tvec: &mut tv,
        distance_mm: &mut dist,
        reproj_px: &mut reproj,
        tag_count: &mut tags,
        tracked: false,
    };
    assert!(!fb.apply(
        solved,
        &gray,
        64,
        64,
        None,
        &surface(),
        &camera(),
        &cal.distortion_coefficients,
        &cal.distortion_model,
    ));
    assert_eq!(rv.map(|v| v[0]), Some(0.1), "the detected pose must stand");
    assert_eq!(reproj, Some(9.0), "and so must its residual");
    assert_eq!(fb.stats().attempted, 0, "a frame with a pose is not an attempt");
    let after = fb.seed().expect("still anchored").0;
    for (a, b) in after.iter().zip(carried.iter()) {
        assert!((a - b).abs() < 1e-12, "a refused solve must not re-anchor: {after:?}");
    }
}

/// A surface swap re-resolves the grids and drops the anchor (it describes the replaced plane).
#[test]
fn swapping_the_surface_drops_the_anchor() {
    let mut fb = ForwardBlur::new(ForwardBlurConfig::default(), &surface());
    let (r, t) = identity_pose();
    fb.note_detected(&r, &t);
    assert!(fb.seed().is_some());
    fb.set_surface(&surface());
    assert!(fb.seed().is_none(), "a pose of the old plane is not a seed");
}

#[test]
fn the_rotation_helpers_round_trip() {
    for w in [[0.01, -0.02, 0.005], [0.3, 0.1, -0.2], [0.0, 0.0, 0.0]] {
        let back = log_so3(&exp_so3(&w));
        for (a, b) in back.iter().zip(w.iter()) {
            assert!((a - b).abs() < 1e-9, "{back:?} vs {w:?}");
        }
    }
}
