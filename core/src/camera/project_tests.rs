use crate::camera::pixel::{RawPx, UndistortedPx};
// `vision::pnp` is the one upward dependency, confined to tests: the strongest check on a forward
// model is that the inverse recovers its input. Production `camera/` must not reach into `vision/`.
use super::*;
use crate::camera::lens::undistort_point;
use crate::vision::pnp::solve_pnp_planar_fit;

/// 1600x1200 with an off-centre principal point, as a real lens has.
fn k() -> Matrix3<f64> {
    Matrix3::new(1000.0, 0.0, 829.8, 0.0, 1000.0, 611.2, 0.0, 0.0, 1.0)
}

/// Eight-coefficient rational set with a non-trivial denominator, the Neon's shape (k4 largest).
const D: [f64; 8] = [-0.118, 0.061, 0.0004, -0.0006, 0.011, 0.152, -0.021, 0.004];

const DIMS: (u32, u32) = (1600, 1200);

const RVEC: [f64; 3] = [0.05, -0.08, 0.02];
const TVEC: [f64; 3] = [-200.0, -150.0, 800.0];

const OBJ: [(f32, f32); 4] = [(40.0, 40.0), (360.0, 40.0), (360.0, 260.0), (40.0, 260.0)];

/// The load-bearing test: detector, `PnP`, projection must close. Synthesise the distorted corners
/// of a known pose, undistort as `video_worker` does, solve, project the same mm points forward:
/// landing on the synthesised pixels makes the overlay a statement about the pose.
#[test]
fn projection_round_trips_through_the_solver() {
    let kmat = k();
    let model = DistortionModel::BrownConrady;
    let truth = SurfaceProjector::new(&RVEC, &TVEC, &kmat, &D, &model, DIMS);

    let mut distorted = Vec::new();
    for &(x, y) in &OBJ {
        let p = truth
            .project(f64::from(x), f64::from(y), 0.0)
            .expect("the test plate is in frame");
        assert!(
            p.u > 0.0 && p.u < 1600.0 && p.v > 0.0 && p.v < 1200.0,
            "fixture must stay on the image: ({}, {})",
            p.u,
            p.v
        );
        distorted.push((p.u as f32, p.v as f32));
    }

    let undistorted: Vec<UndistortedPx> = distorted
        .iter()
        .map(|&(u, v)| undistort_point(RawPx::from_f32(u, v), &kmat, &D, &model))
        .collect();

    let fit = solve_pnp_planar_fit(&OBJ, &undistorted, &kmat).expect("solvable");
    let solved = SurfaceProjector::new(
        &[fit.rvec[0], fit.rvec[1], fit.rvec[2]],
        &[fit.tvec[0], fit.tvec[1], fit.tvec[2]],
        &kmat,
        &D,
        &model,
        DIMS,
    );

    for (i, &(x, y)) in OBJ.iter().enumerate() {
        let p = solved.project(f64::from(x), f64::from(y), 0.0).expect("in front");
        let (du, dv) = (p.u - f64::from(distorted[i].0), p.v - f64::from(distorted[i].1));
        let err = (du * du + dv * dv).sqrt();
        assert!(
            err < 0.5,
            "corner {i} came back {err:.4} px away; the forward model and \
             the solver disagree"
        );
    }
}

#[test]
fn half_width_scales_with_depth() {
    let kmat = k();
    let model = DistortionModel::BrownConrady;
    let near = SurfaceProjector::new(&[0.0; 3], &[0.0, 0.0, 400.0], &kmat, &D, &model, DIMS);
    let far = SurfaceProjector::new(&[0.0; 3], &[0.0, 0.0, 800.0], &kmat, &D, &model, DIMS);
    let a = near.project(0.0, 0.0, 20.0).unwrap();
    let b = far.project(0.0, 0.0, 20.0).unwrap();
    assert!((a.depth_mm - 400.0).abs() < 1e-9);
    assert!((b.depth_mm - 800.0).abs() < 1e-9);
    assert!((a.half_px / b.half_px - 2.0).abs() < 1e-9, "half_px must go as 1/z");
}

#[test]
fn a_point_behind_the_camera_is_refused() {
    let kmat = k();
    let model = DistortionModel::BrownConrady;
    let p = SurfaceProjector::new(&[0.0; 3], &[0.0, 0.0, -600.0], &kmat, &D, &model, DIMS);
    assert!(p.project(0.0, 0.0, 1.0).is_none());
}

/// The fold guard, not the image bounds, keeps nonsense off the overlay: far outside the calibrated
/// radius the rational model is non-monotonic.
#[test]
fn a_point_far_outside_the_calibrated_field_is_refused() {
    let kmat = k();
    let model = DistortionModel::BrownConrady;
    let proj =
        SurfaceProjector::new(&[0.0; 3], &[0.0, 0.0, 500.0], &kmat, &D, &model, DIMS);

    assert!(proj.project(0.0, 0.0, 0.0).is_some(), "the centre must project");
    assert!(
        proj.project(400.0, 300.0, 0.0).is_some(),
        "a point inside the frame must project"
    );

    assert!(
        proj.project(100_000.0, 0.0, 0.0).is_none(),
        "a point far outside the calibrated field must be refused"
    );
}

/// A five-coefficient polynomial turns over inside the corner bound: the Tobii G3 guide's example
/// unit peaks at radius 1.34 and a point at 1.6 would land ~136 px inside the frame edge. The guard
/// stops at the turn; the Neon-shaped rational set never turns and keeps the corner bound to the
/// bit.
#[test]
fn the_guard_stops_where_a_polynomial_lens_turns_over() {
    let kmat = Matrix3::new(917.21, 0.0, 961.65, 0.0, 916.74, 514.30, 0.0, 0.0, 1.0);
    let d = [-0.0511, 0.0758, -0.000331, 0.0000081, -0.0480];
    let model = DistortionModel::BrownConrady;
    let proj =
        SurfaceProjector::new(&[0.0; 3], &[0.0, 0.0, 1000.0], &kmat, &d, &model, (1920, 1080));
    assert!((proj.max_r2.sqrt() - 1.3403).abs() < 1e-3, "turn at {}", proj.max_r2.sqrt());

    let ghost = distort_point(1.6, 0.0, &kmat, &d, &model);
    assert!(ghost.x < 1920.0, "the unguarded model folds r = 1.6 into the frame: {ghost:?}");
    assert!(proj.project(1600.0, 0.0, 0.0).is_none(), "past the turn is refused");

    let p = proj.project(1200.0, 0.0, 0.0).expect("inside the turn");
    assert!(p.u > 1920.0, "r = 1.2 is off the right edge, where it belongs: {}", p.u);
    let back = undistort_point(RawPx::new(p.u, p.v), &kmat, &d, &model);
    assert!((back.x - (961.65 + 1.2 * 917.21)).abs() < 0.1, "{back:?}");

    let kn = k();
    let neon = SurfaceProjector::new(&RVEC, &TVEC, &kn, &D, &model, DIMS);
    let corner_r2 = [(0.0, 0.0), (1600.0, 0.0), (0.0, 1200.0), (1600.0, 1200.0)]
        .into_iter()
        .map(|(u, v): (f64, f64)| {
            let (x, y) = ((u - kn[(0, 2)]) / kn[(0, 0)], (v - kn[(1, 2)]) / kn[(1, 1)]);
            x * x + y * y
        })
        .fold(0.0, f64::max);
    assert_eq!(neon.max_r2, corner_r2 * CLIP_RADIUS_FACTOR * CLIP_RADIUS_FACTOR);
}

#[test]
fn the_outline_is_closed_and_in_frame_pixels() {
    let kmat = k();
    let model = DistortionModel::BrownConrady;
    let proj = SurfaceProjector::new(&RVEC, &TVEC, &kmat, &D, &model, DIMS);
    let mut out = Vec::new();
    project_outline_into(&proj, 400.0, 300.0, &mut out);

    assert_eq!(out.len(), 4 * OUTLINE_SEGMENTS, "four edges, closed by the consumer");
    assert!(out.iter().all(Option::is_some), "the fixture plate is wholly in frame");
    for p in out.iter().flatten() {
        assert!(
            (0.0..=1600.0).contains(&p[0]) && (0.0..=1200.0).contains(&p[1]),
            "an in-frame outline must land inside the frame: {p:?}"
        );
    }
    // First vertex is the origin; a new edge starts every OUTLINE_SEGMENTS, so quarter marks are
    // the mm corners.
    let origin = proj.project_px(0.0, 0.0).unwrap();
    assert_eq!(out[0].unwrap(), origin);
    assert_eq!(out[OUTLINE_SEGMENTS].unwrap(), proj.project_px(400.0, 0.0).unwrap());
}

/// Subdivision must buy something: an edge midpoint must not sit on the chord.
#[test]
fn subdivision_captures_the_lens_bow() {
    let kmat = k();
    let model = DistortionModel::BrownConrady;
    let proj = SurfaceProjector::new(
        &[0.0; 3],
        &[-600.0, -400.0, 700.0],
        &kmat,
        &D,
        &model,
        DIMS,
    );
    let a = proj.project(0.0, 0.0, 0.0).unwrap();
    let b = proj.project(1200.0, 0.0, 0.0).unwrap();
    let mid = proj.project(600.0, 0.0, 0.0).unwrap();
    let chord_v = f64::midpoint(a.v, b.v);
    assert!(
        (mid.v - chord_v).abs() > 1.0,
        "the edge bows by {:.3} px; too little to justify subdividing",
        (mid.v - chord_v).abs()
    );
}
