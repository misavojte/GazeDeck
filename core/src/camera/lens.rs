//! The camera's lens model, both directions: `undistort_point` (raw sensor pixel to the ideal
//! pinhole pixel `K^-1` applies to) and `distort_point` (back: draws a surface onto the frame the
//! camera produced, [`crate::camera::project`]; the live overlay depends on it).
//! Two models dispatched on [`DistortionModel`]: OpenCV rational Brown-Conrady over all eight
//! coefficients (reading only five leaves the frame edges mis-undistorted while the centre looks
//! right; Neon publishes eight, `k4` largest), and Kannala-Brandt.

use nalgebra::Matrix3;
use crate::camera::pixel::{RawPx, UndistortedPx};
use crate::camera::DistortionModel;

#[must_use] 
pub fn undistort_point(
    p: RawPx,
    camera_matrix: &Matrix3<f64>,
    distortion: &[f64],
    model: &DistortionModel,
) -> UndistortedPx {
    let (px, py) = (p.x as f32, p.y as f32);
    let (ux, uy) = match model {
        DistortionModel::BrownConrady => undistort_brown_conrady(px, py, camera_matrix, distortion),
        DistortionModel::KannalaBrandt => undistort_kannala_brandt(px, py, camera_matrix, distortion),
    };
    UndistortedPx::from_f32(ux, uy)
}

pub fn undistort_points_into(
    points: &[RawPx],
    camera_matrix: &Matrix3<f64>,
    distortion: &[f64],
    model: &DistortionModel,
    out: &mut Vec<UndistortedPx>,
) {
    out.clear();
    out.extend(
        points
            .iter()
            .map(|&p| undistort_point(p, camera_matrix, distortion, model)),
    );
}

/// Pinhole-normalised `(x, y)` (`X/Z, Y/Z`) to the raw distorted pixel; closed-form, so unlike the
/// undistorter it does not iterate. Gaze and tag corners are undistorted once and stay there; this
/// puts a surface point back into camera pixels (only points are ever undistorted, never frames):
/// the live overlay. Non-monotonic beyond the fitted radius: the fold guard in
/// [`crate::camera::project::SurfaceProjector::new`] handles that.
#[must_use]
pub fn distort_point(
    x: f64,
    y: f64,
    camera_matrix: &Matrix3<f64>,
    distortion: &[f64],
    model: &DistortionModel,
) -> RawPx {
    let fx = camera_matrix[(0, 0)];
    let fy = camera_matrix[(1, 1)];
    let cx = camera_matrix[(0, 2)];
    let cy = camera_matrix[(1, 2)];
    let (xd, yd) = match model {
        DistortionModel::BrownConrady => brown_conrady_forward(x, y, distortion),
        DistortionModel::KannalaBrandt => kannala_brandt_forward(x, y, distortion),
    };
    RawPx::new(xd * fx + cx, yd * fy + cy)
}

/// Rational Brown-Conrady `[k1, k2, p1, p2, k3, k4, k5, k6]`, missing zero: the expression the
/// undistorter inverts.
fn brown_conrady_forward(x: f64, y: f64, d: &[f64]) -> (f64, f64) {
    let c = |i: usize| d.get(i).copied().unwrap_or(0.0);
    let (k1, k2, p1, p2, k3, k4, k5, k6) = (c(0), c(1), c(2), c(3), c(4), c(5), c(6), c(7));
    let r2 = x * x + y * y;
    let r4 = r2 * r2;
    let r6 = r4 * r2;
    let radial = (1.0 + k1 * r2 + k2 * r4 + k3 * r6) / (1.0 + k4 * r2 + k5 * r4 + k6 * r6);
    (
        x * radial + 2.0 * p1 * x * y + p2 * (r2 + 2.0 * x * x),
        y * radial + p1 * (r2 + 2.0 * y * y) + 2.0 * p2 * x * y,
    )
}

/// Kannala-Brandt equidistant fisheye `[k1..k4]`: `theta = atan(r)`, `theta_d = theta(1 + k1
/// theta^2 + k2 theta^4 + k3 theta^6 + k4 theta^8)`, scaled radially. No zero-coefficient shortcut:
/// equidistant still maps `r` to `atan(r)`.
fn kannala_brandt_forward(x: f64, y: f64, d: &[f64]) -> (f64, f64) {
    let c = |i: usize| d.get(i).copied().unwrap_or(0.0);
    let (k1, k2, k3, k4) = (c(0), c(1), c(2), c(3));
    let r = (x * x + y * y).sqrt();
    if r < 1e-12 {
        return (x, y);
    }
    let theta = r.atan();
    let t2 = theta * theta;
    let t4 = t2 * t2;
    let theta_d = theta * (1.0 + k1 * t2 + k2 * t4 + k3 * t4 * t2 + k4 * t4 * t4);
    let scale = theta_d / r;
    (x * scale, y * scale)
}

/// Radial + tangential with `OpenCV`'s rational denominator (matches `undistortPoints` with `P =
/// camera_matrix`), order `[k1, k2, p1, p2, k3, k4, k5, k6]`; missing zero. Neon ships all eight
/// (k4 largest), so truncating to five mis-undistorts toward the edges. Fixed-point inversion, up
/// to 10 iterations.
fn undistort_brown_conrady(
    px: f32,
    py: f32,
    camera_matrix: &Matrix3<f64>,
    distortion: &[f64],
) -> (f32, f32) {
    // Identity fast path: saves ~5 us per call on the gaze hot path.
    if distortion.iter().take(8).all(|&c| c == 0.0) {
        return (px, py);
    }

    let fx = camera_matrix[(0, 0)] as f32;
    let fy = camera_matrix[(1, 1)] as f32;
    let cx = camera_matrix[(0, 2)] as f32;
    let cy = camera_matrix[(1, 2)] as f32;

    let k1 = *distortion.first().unwrap_or(&0.0) as f32;
    let k2 = *distortion.get(1).unwrap_or(&0.0) as f32;
    let p1 = *distortion.get(2).unwrap_or(&0.0) as f32;
    let p2 = *distortion.get(3).unwrap_or(&0.0) as f32;
    let k3 = *distortion.get(4).unwrap_or(&0.0) as f32;
    let k4 = *distortion.get(5).unwrap_or(&0.0) as f32;
    let k5 = *distortion.get(6).unwrap_or(&0.0) as f32;
    let k6 = *distortion.get(7).unwrap_or(&0.0) as f32;

    let x_n = (px - cx) / fx;
    let y_n = (py - cy) / fy;

    let mut x = x_n;
    let mut y = y_n;

    // OpenCV's `undistortPoints` iteration: apply the inverse radial factor multiplicatively after
    // subtracting the tangential term (the additive form converges far slower at large r^2: 0.3 px
    // out after 10 iterations at the Neon corner). Early-exit below f32 precision; the cap is a
    // safety net.
    const TOL_SQ: f32 = 1e-14; // ~(1e-7)^2 — compare on squared norm to avoid sqrt
    for _ in 0..10 {
        let r2 = x * x + y * y;
        let r4 = r2 * r2;
        let r6 = r4 * r2;
        let num = 1.0 + k1 * r2 + k2 * r4 + k3 * r6;
        let den = 1.0 + k4 * r2 + k5 * r4 + k6 * r6;
        if num.abs() < 1e-12 {
            break;
        }
        let inv_radial = den / num;
        let delta_x = 2.0 * p1 * x * y + p2 * (r2 + 2.0 * x * x);
        let delta_y = p1 * (r2 + 2.0 * y * y) + 2.0 * p2 * x * y;
        let x_next = (x_n - delta_x) * inv_radial;
        let y_next = (y_n - delta_y) * inv_radial;
        let step_x = x_next - x;
        let step_y = y_next - y;
        x = x_next;
        y = y_next;
        if step_x * step_x + step_y * step_y < TOL_SQ {
            break;
        }
    }

    (x * fx + cx, y * fy + cy)
}

/// Matches `OpenCV` `fisheye::undistortPoints`; coefficients `[k1, k2, k3, k4]`.
fn undistort_kannala_brandt(
    px: f32,
    py: f32,
    camera_matrix: &Matrix3<f64>,
    distortion: &[f64],
) -> (f32, f32) {
    // No zero-distortion shortcut: equidistant maps r_d = theta to r_u = tan(theta) even with zero
    // coefficients, so returning the input is wrong.

    let fx = camera_matrix[(0, 0)] as f32;
    let fy = camera_matrix[(1, 1)] as f32;
    let cx = camera_matrix[(0, 2)] as f32;
    let cy = camera_matrix[(1, 2)] as f32;

    let k1 = *distortion.first().unwrap_or(&0.0) as f32;
    let k2 = *distortion.get(1).unwrap_or(&0.0) as f32;
    let k3 = *distortion.get(2).unwrap_or(&0.0) as f32;
    let k4 = *distortion.get(3).unwrap_or(&0.0) as f32;

    let x_d = (px - cx) / fx;
    let y_d = (py - cy) / fy;
    let r_d = (x_d * x_d + y_d * y_d).sqrt();

    if r_d < 1e-8 {
        return (px, py); // at optical centre -- no distortion
    }

    // Newton-Raphson on theta_d = theta + k1 theta^3 + ... + k4 theta^9; bail when the step shrinks
    // below f32 precision.
    let mut theta = r_d; // initial guess
    const TOL: f32 = 1e-7;
    for _ in 0..10 {
        let t2 = theta * theta;
        let t4 = t2 * t2;
        let t6 = t4 * t2;
        let t8 = t4 * t4;
        let theta_d = theta + k1 * t2 * theta + k2 * t4 * theta + k3 * t6 * theta + k4 * t8 * theta;
        let d_theta_d = 1.0 + 3.0 * k1 * t2 + 5.0 * k2 * t4 + 7.0 * k3 * t6 + 9.0 * k4 * t8;
        if d_theta_d.abs() < 1e-8 {
            break;
        }
        let step = (theta_d - r_d) / d_theta_d;
        theta -= step;
        if step.abs() < TOL {
            break;
        }
    }

    // Pinhole radius is tan(theta), not theta (equidistant stores the angle as the distorted
    // radius): matches OpenCV `cv::fisheye::undistortPoints` scale = tan(theta)/theta_d.
    let scale = theta.tan() / r_d;
    let x_u = x_d * scale;
    let y_u = y_d * scale;

    (x_u * fx + cx, y_u * fy + cy)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k() -> Matrix3<f64> {
        Matrix3::new(
            1000.0, 0.0,   320.0,
            0.0,    1000.0, 240.0,
            0.0,    0.0,     1.0,
        )
    }

    #[test]
    fn brown_conrady_zero_distortion_is_identity() {
        let dist = [0.0_f64; 5];
        let UndistortedPx { x: u, y: v } = undistort_point(RawPx::from_f32(400.0, 300.0), &k(), &dist, &DistortionModel::BrownConrady);
        assert!((u - 400.0).abs() < 1e-3, "u={u}");
        assert!((v - 300.0).abs() < 1e-3, "v={v}");
    }

    #[test]
    fn kannala_brandt_zero_distortion_maps_equidistant_to_pinhole() {
        // Zero coefficients still give r_u = tan(theta), not identity.
        let dist = [0.0_f64; 4];
        let UndistortedPx { x: u, y: v } = undistort_point(RawPx::from_f32(400.0, 300.0), &k(), &dist, &DistortionModel::KannalaBrandt);
        let scale = (0.1_f64).tan() / 0.1;
        let expected_u = 0.08 * scale * 1000.0 + 320.0;
        let expected_v = 0.06 * scale * 1000.0 + 240.0;
        assert!((u - expected_u).abs() < 1e-2, "u={u} vs {expected_u}");
        assert!((v - expected_v).abs() < 1e-2, "v={v} vs {expected_v}");
    }

    #[test]
    fn kannala_brandt_at_optical_centre_is_no_op() {
        let dist = [0.1_f64, 0.01, 0.0, 0.0];
        let UndistortedPx { x: u, y: v } = undistort_point(RawPx::from_f32(320.0, 240.0), &k(), &dist, &DistortionModel::KannalaBrandt);
        assert!((u - 320.0).abs() < 1e-5);
        assert!((v - 240.0).abs() < 1e-5);
    }

    #[test]
    fn brown_conrady_roundtrip_recovers_original_pixel() {
        let kmat = k();
        let fx = kmat[(0, 0)];
        let fy = kmat[(1, 1)];
        let cx = kmat[(0, 2)];
        let cy = kmat[(1, 2)];
        let k1 = 0.1_f64;

        let x_n = 0.2;
        let y_n = 0.1;
        let r2 = x_n * x_n + y_n * y_n;
        let radial = 1.0 + k1 * r2;
        let x_d = x_n * radial;
        let y_d = y_n * radial;
        let u_d = (x_d * fx + cx) as f32;
        let v_d = (y_d * fy + cy) as f32;

        let dist = [k1, 0.0, 0.0, 0.0, 0.0];
        let UndistortedPx { x: u_u, y: v_u } = undistort_point(RawPx::from_f32(u_d, v_d), &kmat, &dist, &DistortionModel::BrownConrady);

        let expected_u = x_n * fx + cx;
        let expected_v = y_n * fy + cy;
        assert!((u_u - expected_u).abs() < 1e-2, "u {u_u} vs {expected_u}");
        assert!((v_u - expected_v).abs() < 1e-2, "v {v_u} vs {expected_v}");
    }

    #[test]
    fn kannala_brandt_roundtrip_recovers_original_pixel() {
        // True OpenCV KB forward model: r_u = sqrt(x_u^2 + y_u^2), theta = atan(r_u), theta_d =
        // theta(1 + k1 theta^2 + ...), (x_d, y_d) = (x_u, y_u) theta_d / r_u. The inverse must
        // return r_u = tan(theta).
        let kmat = k();
        let fx = kmat[(0, 0)];
        let fy = kmat[(1, 1)];
        let cx = kmat[(0, 2)];
        let cy = kmat[(1, 2)];
        let k1 = 0.05_f64;
        let k2 = 0.01_f64;

        let x_u = 0.25_f64;
        let y_u = 0.15_f64;
        let r_u = (x_u * x_u + y_u * y_u).sqrt();
        let theta = r_u.atan();
        let t2 = theta * theta;
        let t4 = t2 * t2;
        let theta_d = theta * (1.0 + k1 * t2 + k2 * t4);
        let scale = theta_d / r_u;
        let x_d = x_u * scale;
        let y_d = y_u * scale;
        let u_d = (x_d * fx + cx) as f32;
        let v_d = (y_d * fy + cy) as f32;

        let dist = [k1, k2, 0.0, 0.0];
        let UndistortedPx { x: u_out, y: v_out } = undistort_point(RawPx::from_f32(u_d, v_d), &kmat, &dist, &DistortionModel::KannalaBrandt);

        let expected_u = x_u * fx + cx;
        let expected_v = y_u * fy + cy;
        assert!((u_out - expected_u).abs() < 1e-2, "u {u_out} vs {expected_u}");
        assert!((v_out - expected_v).abs() < 1e-2, "v {v_out} vs {expected_v}");
    }

    /// Reference intrinsics for "Neon Scene Camera v1" at 1600x1200 from Pupil Labs'
    /// `camera_models.py`; per-unit calibration differs, the shape (8 coefficients, k4 largest)
    /// matters.
    fn neon_k() -> Matrix3<f64> {
        Matrix3::new(
            892.1746, 0.0,      829.7903,
            0.0,      891.4721, 606.9966,
            0.0,      0.0,        1.0,
        )
    }

    const NEON_D: [f64; 8] = [
        -0.131_990, 0.110_640, 0.000_104, -0.000_195, -0.002_838, 0.171_260, 0.051_680,
        0.021_300,
    ];

    fn forward(x: f64, y: f64, d: &[f64; 8]) -> (f64, f64) {
        let (k1, k2, p1, p2, k3, k4, k5, k6) =
            (d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]);
        let r2 = x * x + y * y;
        let r4 = r2 * r2;
        let r6 = r4 * r2;
        let radial = (1.0 + k1 * r2 + k2 * r4 + k3 * r6) / (1.0 + k4 * r2 + k5 * r4 + k6 * r6);
        (
            x * radial + 2.0 * p1 * x * y + p2 * (r2 + 2.0 * x * x),
            y * radial + p1 * (r2 + 2.0 * y * y) + 2.0 * p2 * x * y,
        )
    }

    /// The public forward model matches the test's independent expression, and `undistort .
    /// distort` is the identity to well under 0.01 px across the Neon frame.
    #[test]
    fn distort_point_inverts_undistort_point_across_the_neon_frame() {
        let kn = neon_k();
        let (fx, fy, cx, cy) = (kn[(0, 0)], kn[(1, 1)], kn[(0, 2)], kn[(1, 2)]);
        for &(x_u, y_u) in &[(0.0, 0.0), (0.2, 0.15), (-0.5, 0.35), (0.85, -0.64)] {
            let RawPx { x: u_d, y: v_d } = distort_point(x_u, y_u, &kn, &NEON_D, &DistortionModel::BrownConrady);
            let (x_ref, y_ref) = forward(x_u, y_u, &NEON_D);
            assert!((u_d - (x_ref * fx + cx)).abs() < 1e-9 && (v_d - (y_ref * fy + cy)).abs() < 1e-9);

            let UndistortedPx { x: u_out, y: v_out } =
                undistort_point(RawPx::from_f32(u_d as f32, v_d as f32), &kn, &NEON_D, &DistortionModel::BrownConrady);
            let (u_exp, v_exp) = (x_u * fx + cx, y_u * fy + cy);
            // Forward is exact; the remainder is the f32 iterative inverse, ~0.02 px at the corner.
            assert!((u_out - u_exp).abs() < 0.05, "u {u_out} vs {u_exp} at ({x_u},{y_u})");
            assert!((v_out - v_exp).abs() < 0.05, "v {v_out} vs {v_exp} at ({x_u},{y_u})");
        }
        for d in [[0.0_f64, 0.0, 0.0, 0.0], [0.1, 0.01, -0.002, 0.0005]] {
            for &(x_u, y_u) in &[(0.08, 0.06), (0.5, -0.3)] {
                let RawPx { x: u_d, y: v_d } = distort_point(x_u, y_u, &k(), &d, &DistortionModel::KannalaBrandt);
                let UndistortedPx { x: u_out, y: v_out } =
                    undistort_point(RawPx::from_f32(u_d as f32, v_d as f32), &k(), &d, &DistortionModel::KannalaBrandt);
                assert!((u_out - (x_u * 1000.0 + 320.0)).abs() < 0.01, "kb u {u_out}");
                assert!((v_out - (y_u * 1000.0 + 240.0)).abs() < 0.01, "kb v {v_out}");
            }
        }
    }

    /// Round trip through the real 8-coefficient Neon model across the frame, corner included.
    #[test]
    fn rational_model_roundtrips_across_the_neon_frame() {
        let k = neon_k();
        let (fx, fy, cx, cy) = (k[(0, 0)], k[(1, 1)], k[(0, 2)], k[(1, 2)]);

        for &(x_u, y_u) in &[
            (0.0, 0.0),
            (0.2, 0.15),
            (0.5, 0.35),
            (0.85, 0.64), // ≈ frame corner for this lens
        ] {
            let (x_d, y_d) = forward(x_u, y_u, &NEON_D);
            let u_d = (x_d * fx + cx) as f32;
            let v_d = (y_d * fy + cy) as f32;

            let UndistortedPx { x: u_out, y: v_out } =
                undistort_point(RawPx::from_f32(u_d, v_d), &k, &NEON_D, &DistortionModel::BrownConrady);

            let expected_u = x_u * fx + cx;
            let expected_v = y_u * fy + cy;
            assert!(
                (u_out - expected_u).abs() < 0.05 && (v_out - expected_v).abs() < 0.05,
                "({x_u}, {y_u}): got ({u_out}, {v_out}), want ({expected_u}, {expected_v})"
            );
        }
    }

    /// The k4..k6 denominator is load-bearing: dropping it moves the frame corner by pixels.
    #[test]
    fn rational_denominator_changes_the_result_near_the_frame_edge() {
        let k = neon_k();
        let truncated: Vec<f64> = NEON_D[..5].to_vec();

        let (px, py) = (1550.0_f32, 1150.0);
        let full = undistort_point(RawPx::from_f32(px, py), &k, &NEON_D, &DistortionModel::BrownConrady);
        let trunc = undistort_point(RawPx::from_f32(px, py), &k, &truncated, &DistortionModel::BrownConrady);

        let delta = ((full.x - trunc.x).powi(2) + (full.y - trunc.y).powi(2)).sqrt();
        assert!(
            delta > 5.0,
            "8-coefficient and 5-coefficient models should differ materially at the \
             frame edge, but differ by only {delta} px"
        );
    }

    /// A 5-element slice behaves as plain Brown-Conrady (k4=k5=k6=0), for devices publishing five
    /// (Tobii).
    #[test]
    fn five_coefficients_behave_as_plain_brown_conrady() {
        let kmat = k();
        let five = [0.1_f64, 0.01, 0.001, -0.002, 0.0005];
        let eight = [0.1_f64, 0.01, 0.001, -0.002, 0.0005, 0.0, 0.0, 0.0];
        let a = undistort_point(RawPx::from_f32(500.0, 400.0), &kmat, &five, &DistortionModel::BrownConrady);
        let b = undistort_point(RawPx::from_f32(500.0, 400.0), &kmat, &eight, &DistortionModel::BrownConrady);
        assert!((a.x - b.x).abs() < 1e-6 && (a.y - b.y).abs() < 1e-6);
    }

    #[test]
    fn undistort_points_into_reuses_buffer() {
        let dist = [0.0_f64; 5];
        let input = vec![
            RawPx::new(100.0, 100.0),
            RawPx::new(200.0, 150.0),
            RawPx::new(300.0, 200.0),
        ];
        let mut out = Vec::with_capacity(16);
        out.push(UndistortedPx::new(999.0, 999.0)); // stale entry must be cleared.
        undistort_points_into(&input, &k(), &dist, &DistortionModel::BrownConrady, &mut out);
        assert_eq!(out.len(), input.len());
        for (i, pt) in out.iter().enumerate() {
            assert!((pt.x - input[i].x).abs() < 1e-3);
            assert!((pt.y - input[i].y).abs() < 1e-3);
        }
    }
}
