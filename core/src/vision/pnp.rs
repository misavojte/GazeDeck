/// Planar `PnP`: normalised DLT homography guess, bounded Gauss-Newton refinement of geometric
/// reprojection error, planar two-solution ambiguity resolved by residual.
///
/// Object points lie in Z = 0. Pose is (rvec, tvec), Rodrigues/`OpenCV` convention.
/// Refinement is required: raw DLT left residuals 1-4 orders above the corner noise floor (0.25 px),
/// so it is unfit as an anchor. Iteration count is fixed (`MAX_REFINE_ITERS`) to bound latency.
use nalgebra::{DMatrix, Matrix3, Matrix6, Vector3, Vector6};
use crate::camera::pixel::UndistortedPx;

/// Per-frame cost cap; Gauss-Newton usually converges in 2-4.
const MAX_REFINE_ITERS: u32 = 8;

/// Relative cost improvement below which refinement stops early.
const REFINE_REL_TOL: f64 = 1e-8;

/// A solved planar pose plus its fit quality (callers must not recompute the residual).
#[derive(Clone, Copy, Debug)]
pub struct PlanarPose {
    pub rvec: Vector3<f64>,
    pub tvec: Vector3<f64>,
    /// `|t . normal_cam|`: camera-to-plane distance, independent of the surface origin.
    pub orthogonal_distance_mm: f64,
    /// RMS per-corner Euclidean reprojection error, px: `sqrt(ssr_px2 / n_points)`. The statistic
    /// `projection::MAX_REPROJ_ERROR_PX` gates on (the name says mean, the value is RMS).
    pub mean_reproj_px: f64,
    /// Sum over all 2N coordinates of the squared residual, px².
    pub ssr_px2: f64,
    pub n_points: usize,
    /// Refinement iterations run (0 = initial guess already at tolerance).
    pub refine_iters: u32,
    /// Pose came from the mirrored initialisation (the plane's other orientation fit better).
    pub used_alternate_branch: bool,
}

impl PlanarPose {
    #[must_use]
    pub fn orthogonal_distance_mm(&self) -> f64 {
        self.orthogonal_distance_mm
    }
}

/// A solved 3-DoF planar pose with out-of-plane normal and depth locked to a verified prior.
#[derive(Clone, Copy, Debug)]
pub struct PlanarPose3DoF {
    pub rvec: Vector3<f64>,
    pub tvec: Vector3<f64>,
    pub orthogonal_distance_mm: f64,
    pub rmse_px: f64,
    pub iters: u32,
}

impl PlanarPose3DoF {
    #[must_use]
    pub fn orthogonal_distance_mm(&self) -> f64 {
        self.orthogonal_distance_mm
    }
}

impl From<PlanarPose3DoF> for PlanarPose {
    fn from(p: PlanarPose3DoF) -> Self {
        Self {
            rvec: p.rvec,
            tvec: p.tvec,
            orthogonal_distance_mm: p.orthogonal_distance_mm,
            mean_reproj_px: p.rmse_px,
            ssr_px2: p.rmse_px * p.rmse_px * 4.0,
            n_points: 4,
            refine_iters: p.iters,
            used_alternate_branch: false,
        }
    }
}

/// 3-DoF pose of one planar tag (4 corners) with normal and depth (`t_z`) locked to a verified prior.
/// Solves in-plane translation and yaw about the prior normal; stack only, no allocation.
#[must_use]
pub fn solve_pnp_planar_3dof(
    object_pts: &[(f32, f32)],
    image_pts: &[UndistortedPx],
    camera_matrix: &Matrix3<f64>,
    prior_rvec: &Vector3<f64>,
    prior_tvec: &Vector3<f64>,
) -> Option<PlanarPose3DoF> {
    if object_pts.len() != 4 || image_pts.len() != 4 {
        return None;
    }

    let fx = camera_matrix[(0, 0)];
    let fy = camera_matrix[(1, 1)];
    let cx = camera_matrix[(0, 2)];
    let cy = camera_matrix[(1, 2)];
    if fx.abs() < 1e-10 || fy.abs() < 1e-10 {
        return None;
    }
    let inv_fx = 1.0 / fx;
    let inv_fy = 1.0 / fy;

    let r0 = exp_so3(prior_rvec);
    let t0 = *prior_tvec;
    if t0[2] <= 1e-6 {
        return None;
    }

    let n0 = r0.column(2).into_owned();
    if n0.dot(&t0) <= 0.0 {
        return None;
    }

    let mut u_meas = [(0.0f64, 0.0f64); 4];
    for i in 0..4 {
        u_meas[i] = (
            (image_pts[i].x - cx) * inv_fx,
            (image_pts[i].y - cy) * inv_fy,
        );
    }

    let mut dt_x = 0.0f64;
    let mut dt_y = 0.0f64;
    let mut theta = 0.0f64;
    let mut iters_run = 0u32;

    const MAX_ITERS: u32 = 8;
    for iter in 0..MAX_ITERS {
        iters_run = iter + 1;
        let r_theta = exp_so3(&(n0 * theta)) * r0;
        let t_curr = Vector3::new(t0[0] + dt_x, t0[1] + dt_y, t0[2]);

        let mut h: Matrix3<f64> = Matrix3::zeros();
        let mut g: Vector3<f64> = Vector3::zeros();

        for i in 0..4 {
            let x_obj = Vector3::new(f64::from(object_pts[i].0), f64::from(object_pts[i].1), 0.0);
            let v_i = r_theta * x_obj;
            let p_i = v_i + t_curr;
            let z_c = p_i[2];
            if z_c <= 1e-6 {
                return None;
            }
            let inv_z = 1.0 / z_c;
            let u_hat = p_i[0] * inv_z;
            let v_hat = p_i[1] * inv_z;

            let r_u = u_meas[i].0 - u_hat;
            let r_v = u_meas[i].1 - v_hat;

            let d_i = n0.cross(&v_i);
            let du_dtheta = (d_i[0] - u_hat * d_i[2]) * inv_z;
            let dv_dtheta = (d_i[1] - v_hat * d_i[2]) * inv_z;

            g[0] += inv_z * r_u;
            g[1] += inv_z * r_v;
            g[2] += du_dtheta * r_u + dv_dtheta * r_v;

            h[(0, 0)] += inv_z * inv_z;
            h[(1, 1)] += inv_z * inv_z;
            h[(0, 2)] += inv_z * du_dtheta;
            h[(2, 0)] += inv_z * du_dtheta;
            h[(1, 2)] += inv_z * dv_dtheta;
            h[(2, 1)] += inv_z * dv_dtheta;
            h[(2, 2)] += du_dtheta * du_dtheta + dv_dtheta * dv_dtheta;
        }

        for a in 0..3 {
            h[(a, a)] += 1e-11;
        }

        let chol = h.cholesky()?;
        let step = chol.solve(&g);
        dt_x += step[0];
        dt_y += step[1];
        theta += step[2];

        if step.norm_squared() < 1e-16 {
            break;
        }
    }

    let r_final = exp_so3(&(n0 * theta)) * r0;
    let t_final = Vector3::new(t0[0] + dt_x, t0[1] + dt_y, t0[2]);

    let mut sum_sq_px = 0.0f64;
    for i in 0..4 {
        let x_obj = Vector3::new(f64::from(object_pts[i].0), f64::from(object_pts[i].1), 0.0);
        let p_i = r_final * x_obj + t_final;
        if p_i[2] <= 1e-6 {
            return None;
        }
        let inv_z = 1.0 / p_i[2];
        let proj_x = fx * p_i[0] * inv_z + cx;
        let proj_y = fy * p_i[1] * inv_z + cy;
        let dx = proj_x - image_pts[i].x;
        let dy = proj_y - image_pts[i].y;
        sum_sq_px += dx * dx + dy * dy;
    }
    let rmse_px = (sum_sq_px / 4.0).sqrt();

    let normal_dot_t = r_final.column(2).dot(&t_final);

    Some(PlanarPose3DoF {
        rvec: rot_to_rodrigues(&r_final),
        tvec: t_final,
        orthogonal_distance_mm: normal_dot_t.abs(),
        rmse_px,
        iters: iters_run,
    })
}

/// The 3-DoF lock with depth solved instead of frozen (4 unknowns, normal still locked).
///
/// Measurement only, not on the live path: the control behind [`super::TrackingConfig::run_cap`].
/// Measured: 4-DoF costs a fixed 2.0-4.5 mm of depth noise, the freeze costs 0.57x the prior's
/// staleness; they cross at 4-8 mm. Stack only, no allocation.
#[must_use]
pub fn solve_pnp_planar_4dof(
    object_pts: &[(f32, f32)],
    image_pts: &[UndistortedPx],
    camera_matrix: &Matrix3<f64>,
    prior_rvec: &Vector3<f64>,
    prior_tvec: &Vector3<f64>,
) -> Option<PlanarPose3DoF> {
    if object_pts.len() != 4 || image_pts.len() != 4 {
        return None;
    }
    let fx = camera_matrix[(0, 0)];
    let fy = camera_matrix[(1, 1)];
    let cx = camera_matrix[(0, 2)];
    let cy = camera_matrix[(1, 2)];
    if fx.abs() < 1e-10 || fy.abs() < 1e-10 {
        return None;
    }
    let (inv_fx, inv_fy) = (1.0 / fx, 1.0 / fy);

    let r0 = exp_so3(prior_rvec);
    let t0 = *prior_tvec;
    if t0[2] <= 1e-6 {
        return None;
    }
    let n0 = r0.column(2).into_owned();
    if n0.dot(&t0) <= 0.0 {
        return None;
    }

    let mut u_meas = [(0.0f64, 0.0f64); 4];
    for i in 0..4 {
        u_meas[i] = (
            (image_pts[i].x - cx) * inv_fx,
            (image_pts[i].y - cy) * inv_fy,
        );
    }

    let (mut dt_x, mut dt_y, mut dt_z, mut theta) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let mut iters_run = 0u32;

    const MAX_ITERS: u32 = 8;
    for iter in 0..MAX_ITERS {
        iters_run = iter + 1;
        let r_theta = exp_so3(&(n0 * theta)) * r0;
        let t_curr = Vector3::new(t0[0] + dt_x, t0[1] + dt_y, t0[2] + dt_z);
        if t_curr[2] <= 1e-6 {
            return None;
        }

        let mut h: nalgebra::Matrix4<f64> = nalgebra::Matrix4::zeros();
        let mut g: nalgebra::Vector4<f64> = nalgebra::Vector4::zeros();

        for i in 0..4 {
            let x_obj = Vector3::new(f64::from(object_pts[i].0), f64::from(object_pts[i].1), 0.0);
            let v_i = r_theta * x_obj;
            let p_i = v_i + t_curr;
            let z_c = p_i[2];
            if z_c <= 1e-6 {
                return None;
            }
            let inv_z = 1.0 / z_c;
            let u_hat = p_i[0] * inv_z;
            let v_hat = p_i[1] * inv_z;

            let r_u = u_meas[i].0 - u_hat;
            let r_v = u_meas[i].1 - v_hat;

            // Jacobian columns: dt_x, dt_y, dt_z, theta.
            let d_i = n0.cross(&v_i);
            let j = [
                (inv_z, 0.0),
                (0.0, inv_z),
                (-u_hat * inv_z, -v_hat * inv_z),
                (
                    (d_i[0] - u_hat * d_i[2]) * inv_z,
                    (d_i[1] - v_hat * d_i[2]) * inv_z,
                ),
            ];

            for a in 0..4 {
                g[a] += j[a].0 * r_u + j[a].1 * r_v;
                for b in a..4 {
                    let v = j[a].0 * j[b].0 + j[a].1 * j[b].1;
                    h[(a, b)] += v;
                    if a != b {
                        h[(b, a)] += v;
                    }
                }
            }
        }

        for a in 0..4 {
            h[(a, a)] += 1e-11;
        }
        let chol = h.cholesky()?;
        let step = chol.solve(&g);
        dt_x += step[0];
        dt_y += step[1];
        dt_z += step[2];
        theta += step[3];

        if step.norm_squared() < 1e-16 {
            break;
        }
    }

    let r_final = exp_so3(&(n0 * theta)) * r0;
    let t_final = Vector3::new(t0[0] + dt_x, t0[1] + dt_y, t0[2] + dt_z);
    if t_final[2] <= 1e-6 {
        return None;
    }

    let mut sum_sq_px = 0.0f64;
    for i in 0..4 {
        let x_obj = Vector3::new(f64::from(object_pts[i].0), f64::from(object_pts[i].1), 0.0);
        let p_i = r_final * x_obj + t_final;
        if p_i[2] <= 1e-6 {
            return None;
        }
        let inv_z = 1.0 / p_i[2];
        let dx = fx * p_i[0] * inv_z + cx - image_pts[i].x;
        let dy = fy * p_i[1] * inv_z + cy - image_pts[i].y;
        sum_sq_px += dx * dx + dy * dy;
    }

    Some(PlanarPose3DoF {
        rvec: rot_to_rodrigues(&r_final),
        tvec: t_final,
        orthogonal_distance_mm: r_final.column(2).dot(&t_final).abs(),
        rmse_px: (sum_sq_px / 4.0).sqrt(),
        iters: iters_run,
    })
}

/// 6-DOF pose from `object_pts` (surface mm, Z = 0), undistorted `image_pts` and intrinsics K.
///
/// `image_pts` are [`UndistortedPx`] by type: raw corners give a pose wrong by the lens distortion
/// that still passes every residual gate (same wrong space).
///
/// `None` if fewer than 4 pairs, degenerate, or geometrically invalid.
#[must_use]
pub fn solve_pnp_planar(
    object_pts: &[(f32, f32)],
    image_pts: &[UndistortedPx],
    camera_matrix: &Matrix3<f64>,
) -> Option<(Vector3<f64>, Vector3<f64>)> {
    solve_pnp_planar_fit(object_pts, image_pts, camera_matrix).map(|f| (f.rvec, f.tvec))
}

/// As [`solve_pnp_planar`] plus the fit quality; prefer on the per-frame path (residual is free).
#[must_use]
pub fn solve_pnp_planar_fit(
    object_pts: &[(f32, f32)],
    image_pts: &[UndistortedPx],
    camera_matrix: &Matrix3<f64>,
) -> Option<PlanarPose> {
    let n = object_pts.len();
    if n < 4 || n != image_pts.len() {
        return None;
    }

    let fx = camera_matrix[(0, 0)];
    let fy = camera_matrix[(1, 1)];
    let cx = camera_matrix[(0, 2)];
    let cy = camera_matrix[(1, 2)];
    if fx.abs() < 1e-10 || fy.abs() < 1e-10 {
        return None;
    }
    let inv_fx = 1.0 / fx;
    let inv_fy = 1.0 / fy;

    let h = compute_homography(object_pts, image_pts, cx, cy, inv_fx, inv_fy)?;
    let (rot0, t0) = decompose_homography(&h)?;

    let mut best = refine_pose(object_pts, image_pts, rot0, t0, fx, fy, cx, cy)?;
    let mut used_alternate = false;

    // Refinement stays in its starting basin, so a wrong-side init gives a confidently wrong pose
    // with a small residual no gate catches: try the mirrored orientation too, keep the lower error.
    if let Some(alt_rot) = mirror_about_view_axis(&rot0, &t0) {
        if let Some(alt) = refine_pose(object_pts, image_pts, alt_rot, t0, fx, fy, cx, cy) {
            if alt.ssr_px2 < best.ssr_px2 {
                best = alt;
                used_alternate = true;
            }
        }
    }

    let Refined { rot, t, ssr_px2, iters } = best;

    // Surface in front of the camera and facing it (VPI's two checks); the residual may not show a violation.
    if t[2] <= 0.0 {
        return None;
    }
    let normal_dot_t = rot.column(2).dot(&t);
    if normal_dot_t <= 0.0 {
        return None;
    }

    Some(PlanarPose {
        rvec: rot_to_rodrigues(&rot),
        tvec: t,
        orthogonal_distance_mm: normal_dot_t.abs(),
        mean_reproj_px: mean_reproj_from_ssr(ssr_px2, n),
        ssr_px2,
        n_points: n,
        refine_iters: iters,
        used_alternate_branch: used_alternate,
    })
}

/// Decompose `H = [r1 | r2 | t]` (up to scale). Scale is the geometric mean of the first two column
/// norms: their conditioning differs with surface x/y extents, so one alone gives a multiplicative depth error.
fn decompose_homography(h: &Matrix3<f64>) -> Option<(Matrix3<f64>, Vector3<f64>)> {
    let col0 = h.column(0).into_owned();
    let col1 = h.column(1).into_owned();
    let col2 = h.column(2).into_owned();

    let scale = (col0.norm() * col1.norm()).sqrt();
    if !scale.is_finite() || scale < 1e-10 {
        return None;
    }

    let sign = if col2[2] / scale >= 0.0 { 1.0_f64 } else { -1.0_f64 };

    let r1 = col0 * (sign / scale);
    let r2 = col1 * (sign / scale);
    let t = col2 * (sign / scale);
    let r3 = r1.cross(&r2);

    let mut rot = Matrix3::zeros();
    rot.set_column(0, &r1);
    rot.set_column(1, &r2);
    rot.set_column(2, &r3);

    let svd = rot.svd(true, true);
    let u = svd.u?;
    let vt = svd.v_t?;
    let mut rot_clean = u * vt;
    if rot_clean.determinant() < 0.0 {
        let mut d = Matrix3::identity();
        d[(2, 2)] = -1.0;
        rot_clean = u * d * vt;
    }
    Some((rot_clean, t))
}

/// Plane orientation mirrored about the line of sight (other side of the planar ambiguity), a second
/// refinement start. `None` when the normal lies along the view axis (branches coincide).
fn mirror_about_view_axis(rot: &Matrix3<f64>, t: &Vector3<f64>) -> Option<Matrix3<f64>> {
    let d = t.try_normalize(1e-12)?;
    let n = rot.column(2).into_owned();
    let n_mirror = d * (2.0 * d.dot(&n)) - n;
    let axis = n.cross(&n_mirror);
    let sin_a = axis.norm();
    if sin_a < 1e-9 {
        return None;
    }
    let cos_a = n.dot(&n_mirror).clamp(-1.0, 1.0);
    let angle = sin_a.atan2(cos_a);
    let k = axis / sin_a;
    Some(exp_so3(&(k * angle)) * rot)
}

struct Refined {
    rot: Matrix3<f64>,
    t: Vector3<f64>,
    ssr_px2: f64,
    iters: u32,
}

/// Bounded Gauss-Newton on reprojection error, left perturbation `R <- exp(dw) R`. A step that does
/// not reduce cost stops the loop, so the pose is never worse than the initial guess.
#[allow(clippy::too_many_arguments)]
fn refine_pose(
    object_pts: &[(f32, f32)],
    image_pts: &[UndistortedPx],
    rot_init: Matrix3<f64>,
    t_init: Vector3<f64>,
    fx: f64,
    fy: f64,
    cx: f64,
    cy: f64,
) -> Option<Refined> {
    let mut rot = rot_init;
    let mut t = t_init;
    let mut cost = reprojection_ssr(object_pts, image_pts, &rot, &t, fx, fy, cx, cy)?;

    for iter in 0..MAX_REFINE_ITERS {
        let mut hessian: Matrix6<f64> = Matrix6::zeros();
        let mut gradient: Vector6<f64> = Vector6::zeros();

        for (obj, img) in object_pts.iter().zip(image_pts.iter()) {
            let x_obj = Vector3::new(f64::from(obj.0), f64::from(obj.1), 0.0);
            let rx = rot * x_obj;
            let p = rx + t;
            if p[2].abs() < 1e-9 {
                return None;
            }
            let inv_z = 1.0 / p[2];
            let proj_x = fx * p[0] * inv_z + cx;
            let proj_y = fy * p[1] * inv_z + cy;
            let ex = proj_x - img.x;
            let ey = proj_y - img.y;

            let dpx = [fx * inv_z, 0.0, -fx * p[0] * inv_z * inv_z];
            let dpy = [0.0, fy * inv_z, -fy * p[1] * inv_z * inv_z];

            let (vx, vy, vz) = (rx[0], rx[1], rx[2]);
            let jrow = |dp: [f64; 3]| -> [f64; 6] {
                [
                    // Sign of -[v]x is load-bearing: +[v]x rejects every rotation step, a silent no-op.
                    dp[2] * vy - dp[1] * vz,
                    dp[0] * vz - dp[2] * vx,
                    dp[1] * vx - dp[0] * vy,
                    dp[0],
                    dp[1],
                    dp[2],
                ]
            };
            let jx = jrow(dpx);
            let jy = jrow(dpy);

            for a in 0..6 {
                gradient[a] += jx[a] * ex + jy[a] * ey;
                for b in 0..6 {
                    hessian[(a, b)] += jx[a] * jx[b] + jy[a] * jy[b];
                }
            }
        }

        // Levenberg damping for near-degenerate geometry (few tags, shallow perspective).
        let damping = 1e-9 * hessian.trace().max(1.0);
        for a in 0..6 {
            hessian[(a, a)] += damping;
        }

        let Some(step) = hessian.lu().solve(&(-gradient)) else {
            return Some(Refined { rot, t, ssr_px2: cost, iters: iter });
        };

        let rot_next = exp_so3(&Vector3::new(step[0], step[1], step[2])) * rot;
        let t_next = t + Vector3::new(step[3], step[4], step[5]);
        let Some(cost_next) =
            reprojection_ssr(object_pts, image_pts, &rot_next, &t_next, fx, fy, cx, cy)
        else {
            return Some(Refined { rot, t, ssr_px2: cost, iters: iter });
        };

        if cost_next >= cost {
            return Some(Refined { rot, t, ssr_px2: cost, iters: iter });
        }

        let improvement = (cost - cost_next) / cost.max(f64::MIN_POSITIVE);
        rot = rot_next;
        t = t_next;
        cost = cost_next;

        if improvement < REFINE_REL_TOL {
            return Some(Refined { rot, t, ssr_px2: cost, iters: iter + 1 });
        }
    }

    Some(Refined { rot, t, ssr_px2: cost, iters: MAX_REFINE_ITERS })
}

/// Sum of squared coordinate residuals, px². `None` if a point lands on the camera plane.
#[allow(clippy::too_many_arguments)]
fn reprojection_ssr(
    object_pts: &[(f32, f32)],
    image_pts: &[UndistortedPx],
    rot: &Matrix3<f64>,
    t: &Vector3<f64>,
    fx: f64,
    fy: f64,
    cx: f64,
    cy: f64,
) -> Option<f64> {
    let mut ssr = 0.0;
    for (obj, img) in object_pts.iter().zip(image_pts.iter()) {
        let p = rot * Vector3::new(f64::from(obj.0), f64::from(obj.1), 0.0) + t;
        if p[2].abs() < 1e-9 {
            return None;
        }
        let ex = fx * p[0] / p[2] + cx - img.x;
        let ey = fy * p[1] / p[2] + cy - img.y;
        ssr += ex * ex + ey * ey;
    }
    ssr.is_finite().then_some(ssr)
}

/// RMS per-corner error `sqrt(ssr / n_points)`, from the SSR so the per-frame path makes no second pass.
fn mean_reproj_from_ssr(ssr_px2: f64, n_points: usize) -> f64 {
    if n_points == 0 {
        return f64::NAN;
    }
    (ssr_px2 / n_points as f64).sqrt()
}

fn exp_so3(w: &Vector3<f64>) -> Matrix3<f64> {
    let theta = w.norm();
    if theta < 1e-12 {
        return Matrix3::identity();
    }
    let k = w / theta;
    let kx = Matrix3::new(0.0, -k[2], k[1], k[2], 0.0, -k[0], -k[1], k[0], 0.0);
    Matrix3::identity() + theta.sin() * kx + (1.0 - theta.cos()) * (kx * kx)
}

// -- DLT homography via SVD -------------------------------------------------------

/// DLT homography from surface mm to normalised camera coords, Hartley-normalised on both point sets
/// (unnormalised columns span ~600x and the SVD null vector turns noise-sensitive).
fn compute_homography(
    src: &[(f32, f32)],
    dst: &[UndistortedPx],
    cx: f64,
    cy: f64,
    inv_fx: f64,
    inv_fy: f64,
) -> Option<Matrix3<f64>> {
    let n = src.len();

    // Read on demand: no per-solve `Vec`s (solve runs up to `MAX_POSE_HYPOTHESES` times per frame).
    let src_at = |i: usize| (f64::from(src[i].0), f64::from(src[i].1));
    let dst_at = |i: usize| ((dst[i].x - cx) * inv_fx, (dst[i].y - cy) * inv_fy);

    let c_src = hartley_params(n, src_at)?;
    let c_dst = hartley_params(n, dst_at)?;
    let (t_src, t_dst) = (c_src.matrix(), c_dst.matrix());

    // At least 9 rows, else no null space. Heap, not a fixed stack buffer: that capped at 32 points
    // and gave no pose from 9+ tags.
    let rows = (2 * n).max(9);
    let mut a = DMatrix::zeros(rows, 9);

    for i in 0..n {
        let (x, y) = c_src.apply(src_at(i));
        let (u, v) = c_dst.apply(dst_at(i));

        let (ra, rb) = (2 * i, 2 * i + 1);
        for (col, val) in [-x, -y, -1.0, 0.0, 0.0, 0.0, u * x, u * y, u].into_iter().enumerate() {
            a[(ra, col)] = val;
        }
        for (col, val) in [0.0, 0.0, 0.0, -x, -y, -1.0, v * x, v * y, v].into_iter().enumerate() {
            a[(rb, col)] = val;
        }
    }

    let svd = a.svd(false, true);
    let vt = svd.v_t?;

    let last = vt.nrows() - 1;

    let h_norm = Matrix3::new(
        vt[(last, 0)], vt[(last, 1)], vt[(last, 2)],
        vt[(last, 3)], vt[(last, 4)], vt[(last, 5)],
        vt[(last, 6)], vt[(last, 7)], vt[(last, 8)],
    );

    let h = invert_similarity(&t_dst) * h_norm * t_src;

    if h[(2, 2)].abs() > 1e-10 {
        Some(h / h[(2, 2)])
    } else {
        Some(h)
    }
}

/// Hartley conditioning parameters (centroid, scale), applied inline by [`compute_homography`].
#[derive(Debug, Clone, Copy)]
struct Conditioning {
    mx: f64,
    my: f64,
    s: f64,
}

impl Conditioning {
    #[inline]
    fn apply(self, (x, y): (f64, f64)) -> (f64, f64) {
        (self.s * (x - self.mx), self.s * (y - self.my))
    }

    fn matrix(self) -> Matrix3<f64> {
        Matrix3::new(
            self.s, 0.0, -self.s * self.mx,
            0.0, self.s, -self.s * self.my,
            0.0, 0.0, 1.0,
        )
    }
}

/// Centroid and RMS-√2 scale for `n` points read through `at`. `None` when all points coincide.
fn hartley_params(n: usize, mut at: impl FnMut(usize) -> (f64, f64)) -> Option<Conditioning> {
    let count = n as f64;
    let (mut mx, mut my) = (0.0, 0.0);
    for i in 0..n {
        let (x, y) = at(i);
        mx += x;
        my += y;
    }
    mx /= count;
    my /= count;

    let mut mean_dist = 0.0;
    for i in 0..n {
        let (x, y) = at(i);
        mean_dist += ((x - mx).powi(2) + (y - my).powi(2)).sqrt();
    }
    mean_dist /= count;
    if !mean_dist.is_finite() || mean_dist < 1e-12 {
        return None;
    }

    Some(Conditioning { mx, my, s: std::f64::consts::SQRT_2 / mean_dist })
}

/// Closed-form inverse of [`Conditioning::matrix`].
fn invert_similarity(t: &Matrix3<f64>) -> Matrix3<f64> {
    let s = t[(0, 0)];
    let inv_s = 1.0 / s;
    let mx = -t[(0, 2)] * inv_s;
    let my = -t[(1, 2)] * inv_s;
    Matrix3::new(inv_s, 0.0, mx, 0.0, inv_s, my, 0.0, 0.0, 1.0)
}

// -- Rotation matrix -> Rodrigues vector ------------------------------------------

fn rot_to_rodrigues(r: &Matrix3<f64>) -> Vector3<f64> {
    let cos_angle = ((r.trace() - 1.0) / 2.0).clamp(-1.0, 1.0);
    let angle = cos_angle.acos();
    if angle < 1e-6 {
        return Vector3::zeros();
    }
    let factor = angle / (2.0 * angle.sin());
    Vector3::new(
        (r[(2, 1)] - r[(1, 2)]) * factor,
        (r[(0, 2)] - r[(2, 0)]) * factor,
        (r[(1, 0)] - r[(0, 1)]) * factor,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use nalgebra::UnitQuaternion;

    fn intrinsics() -> Matrix3<f64> {
        Matrix3::new(
            1000.0, 0.0,   500.0,
            0.0,    1000.0, 500.0,
            0.0,    0.0,     1.0,
        )
    }

    fn project(
        obj: (f32, f32),
        rot: &Matrix3<f64>,
        t: &Vector3<f64>,
        k: &Matrix3<f64>,
    ) -> UndistortedPx {
        let x_obj = Vector3::new(f64::from(obj.0), f64::from(obj.1), 0.0);
        let x_cam = rot * x_obj + t;
        let u = k[(0, 0)] * x_cam[0] / x_cam[2] + k[(0, 2)];
        let v = k[(1, 1)] * x_cam[1] / x_cam[2] + k[(1, 2)];
        UndistortedPx::new(u, v)
    }

    #[test]
    fn fewer_than_four_points_returns_none() {
        let obj = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)];
        let img = [
            UndistortedPx::new(0.0, 0.0),
            UndistortedPx::new(1.0, 0.0),
            UndistortedPx::new(1.0, 1.0),
        ];
        assert!(solve_pnp_planar(&obj, &img, &intrinsics()).is_none());
    }

    #[test]
    fn mismatched_point_counts_returns_none() {
        let obj = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
        let img = [
            UndistortedPx::new(0.0, 0.0),
            UndistortedPx::new(1.0, 0.0),
            UndistortedPx::new(1.0, 1.0),
        ];
        assert!(solve_pnp_planar(&obj, &img, &intrinsics()).is_none());
    }

    #[test]
    fn recovers_identity_pose() {
        let k = intrinsics();
        let rot = Matrix3::identity();
        let t_true = Vector3::new(0.0, 0.0, 500.0);

        let obj: Vec<(f32, f32)> = vec![
            (0.0, 0.0),
            (100.0, 0.0),
            (100.0, 50.0),
            (0.0, 50.0),
        ];
        let img: Vec<UndistortedPx> = obj.iter().map(|p| project(*p, &rot, &t_true, &k)).collect();

        let (rvec, tvec) = solve_pnp_planar(&obj, &img, &k).expect("solve");
        assert!(rvec.norm() < 1e-4, "rvec should be ~0, got {rvec:?}");
        assert!((tvec - t_true).norm() < 1e-2, "tvec got {tvec:?}");
    }

    #[test]
    fn recovers_rotated_pose() {
        let k = intrinsics();
        let angle = 15.0_f64.to_radians();
        let axis = nalgebra::Unit::new_unchecked(Vector3::new(0.0, 1.0, 0.0));
        let rot = UnitQuaternion::from_axis_angle(&axis, angle)
            .to_rotation_matrix()
            .into_inner();
        let t_true = Vector3::new(20.0, -10.0, 600.0);

        let obj: Vec<(f32, f32)> = vec![
            (0.0, 0.0),
            (120.0, 0.0),
            (120.0, 80.0),
            (0.0, 80.0),
        ];
        let img: Vec<UndistortedPx> = obj.iter().map(|p| project(*p, &rot, &t_true, &k)).collect();

        let (rvec, tvec) = solve_pnp_planar(&obj, &img, &k).expect("solve");

        let expected = Vector3::new(0.0, angle, 0.0);
        assert!((rvec - expected).norm() < 1e-3, "rvec {rvec:?} vs {expected:?}");
        assert!((tvec - t_true).norm() < 1e-1, "tvec got {tvec:?}");
    }

    #[test]
    fn recovers_pose_from_many_tags() {
        // 64 correspondences: 9 tags overflow any 32-point DLT buffer.
        let k = intrinsics();
        let rot = Matrix3::identity();
        let t_true = Vector3::new(-200.0, -150.0, 800.0);

        let mut obj: Vec<(f32, f32)> = Vec::new();
        for i in 0..16 {
            let x0 = (i % 4) as f32 * 100.0;
            let y0 = (i / 4) as f32 * 100.0;
            obj.extend_from_slice(&[
                (x0, y0),
                (x0 + 40.0, y0),
                (x0 + 40.0, y0 + 40.0),
                (x0, y0 + 40.0),
            ]);
        }
        let img: Vec<UndistortedPx> = obj.iter().map(|p| project(*p, &rot, &t_true, &k)).collect();

        let (rvec, tvec) = solve_pnp_planar(&obj, &img, &k).expect("solve with 64 points");
        assert!(rvec.norm() < 1e-4, "rvec should be ~0, got {rvec:?}");
        assert!((tvec - t_true).norm() < 1e-2, "tvec got {tvec:?}");
    }

    #[test]
    fn picks_positive_z_solution() {
        let k = intrinsics();
        let t_true = Vector3::new(0.0, 0.0, 800.0);
        let rot = Matrix3::identity();

        let obj: Vec<(f32, f32)> = vec![(0.0, 0.0), (50.0, 0.0), (50.0, 50.0), (0.0, 50.0)];
        let img: Vec<UndistortedPx> = obj.iter().map(|p| project(*p, &rot, &t_true, &k)).collect();

        let (_rvec, tvec) = solve_pnp_planar(&obj, &img, &k).expect("solve");
        assert!(tvec[2] > 0.0, "tvec.z must be positive, got {}", tvec[2]);
    }

    #[test]
    fn reprojection_ssr_is_zero_for_perfect_correspondences() {
        let k = intrinsics();
        let rot = Matrix3::identity();
        let t = Vector3::new(0.0, 0.0, 800.0);
        let object: Vec<(f32, f32)> = vec![(0.0, 0.0), (50.0, 0.0), (50.0, 50.0)];
        let image: Vec<UndistortedPx> = object.iter().map(|&p| project(p, &rot, &t, &k)).collect();

        let ssr = reprojection_ssr(
            &object, &image, &rot, &t, k[(0, 0)], k[(1, 1)], k[(0, 2)], k[(1, 2)],
        )
        .expect("finite");
        assert!(ssr < 1e-6, "perfect projection must yield ~0 SSR, got {ssr}");
    }

    #[test]
    fn reprojection_reports_known_pixel_offset() {
        let k = intrinsics();
        let rot = Matrix3::identity();
        let t = Vector3::new(0.0, 0.0, 800.0);
        let object = [(0.0_f32, 0.0)];
        let image = [UndistortedPx::new(503.0, 504.0)];
        let ssr = reprojection_ssr(
            &object, &image, &rot, &t, k[(0, 0)], k[(1, 1)], k[(0, 2)], k[(1, 2)],
        )
        .expect("finite");
        assert!((ssr - 25.0).abs() < 1e-3, "expected 3²+4² = 25 px², got {ssr}");
        let mean = mean_reproj_from_ssr(ssr, 1);
        assert!((mean - 5.0).abs() < 1e-6, "expected 5 px, got {mean}");
    }

    #[test]
    fn orthogonal_distance_is_invariant_to_origin_shift_and_tilt() {
        let k = intrinsics();
        let d_true = 600.0;
        let angle = 30.0_f64.to_radians();
        let rot = Matrix3::new(
            angle.cos(), 0.0, angle.sin(),
            0.0,         1.0, 0.0,
            -angle.sin(), 0.0, angle.cos(),
        );
        let surface_center_cam = Vector3::new(0.0, 0.0, d_true);
        let corner_offset_obj = Vector3::new(150.0, 100.0, 0.0);
        let t_true = surface_center_cam - rot * corner_offset_obj;

        let obj = vec![
            (100.0, 50.0),
            (200.0, 50.0),
            (200.0, 150.0),
            (100.0, 150.0),
        ];
        let img: Vec<UndistortedPx> = obj.iter().map(|p| project(*p, &rot, &t_true, &k)).collect();

        let fit = solve_pnp_planar_fit(&obj, &img, &k).expect("solve");

        let normal_cam = rot.column(2);
        let expected_orthogonal = normal_cam.dot(&t_true).abs();

        let corner_depth = fit.tvec[2].abs();
        assert!(
            (corner_depth - fit.orthogonal_distance_mm).abs() > 50.0,
            "corner depth {corner_depth} should differ markedly from orthogonal distance {}",
            fit.orthogonal_distance_mm
        );
        assert!(
            (fit.orthogonal_distance_mm - expected_orthogonal).abs() < 1.0,
            "orthogonal_distance_mm was {}, expected {}",
            fit.orthogonal_distance_mm,
            expected_orthogonal
        );
    }

    #[test]
    fn reprojection_handles_degenerate_pose() {
        // Division by zero must give None, not a NaN that makes the gate comparison silently false.
        let k = intrinsics();
        let rot = Matrix3::identity();
        let t = Vector3::zeros();
        let object = [(0.0_f32, 0.0)];
        let image = [UndistortedPx::new(0.0, 0.0)];
        assert!(reprojection_ssr(
            &object, &image, &rot, &t, k[(0, 0)], k[(1, 1)], k[(0, 2)], k[(1, 2)]
        )
        .is_none());
    }

    fn rot_yx(yaw_deg: f64, pitch_deg: f64) -> Matrix3<f64> {
        let (sy, cy_) = yaw_deg.to_radians().sin_cos();
        let (sp, cp) = pitch_deg.to_radians().sin_cos();
        let ry = Matrix3::new(cy_, 0.0, sy, 0.0, 1.0, 0.0, -sy, 0.0, cy_);
        let rx = Matrix3::new(1.0, 0.0, 0.0, 0.0, cp, -sp, 0.0, sp, cp);
        ry * rx
    }

    fn a4_corners() -> Vec<(f32, f32)> {
        let mut obj = Vec::new();
        for (x0, y0) in [(10.0_f32, 10.0_f32), (257.0, 10.0), (257.0, 170.0), (10.0, 170.0)] {
            obj.extend_from_slice(&[
                (x0, y0),
                (x0 + 30.0, y0),
                (x0 + 30.0, y0 + 30.0),
                (x0, y0 + 30.0),
            ]);
        }
        obj
    }

    /// On noisy corners the refined residual is near the injected noise, not orders above it.
    #[test]
    fn refinement_drives_residual_to_the_noise_level() {
        let k = intrinsics();
        let rot = rot_yx(25.0, 15.0);
        let t = Vector3::new(-120.0, -80.0, 700.0);
        let obj = a4_corners();

        // ±0.25 px: measured corner noise (tiers/noise_model.rs).
        let img: Vec<UndistortedPx> = obj
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let ideal = project(*p, &rot, &t, &k);
                let jitter = if i % 2 == 0 { 0.25 } else { -0.25 };
                UndistortedPx::new(ideal.x + jitter, ideal.y - jitter)
            })
            .collect();

        let fit = solve_pnp_planar_fit(&obj, &img, &k).expect("solve");
        assert!(
            fit.mean_reproj_px < 1.0,
            "refined residual {} px should sit near the 0.25 px noise it was \
             given, not far above it",
            fit.mean_reproj_px
        );
        assert!(
            (fit.tvec - t).norm() < 5.0,
            "pose should still be recovered: got {:?} vs {:?}",
            fit.tvec,
            t
        );
    }

    /// Refinement must move: a never-stepping refinement (rotation Jacobian sign error) still passes
    /// "not worse than the initial guess".
    #[test]
    fn refinement_recovers_truth_from_a_perturbed_initial_pose() {
        let k = intrinsics();
        let rot_true = rot_yx(20.0, 12.0);
        let t_true = Vector3::new(-90.0, 40.0, 750.0);
        let obj = a4_corners();
        let img: Vec<UndistortedPx> = obj.iter().map(|p| project(*p, &rot_true, &t_true, &k)).collect();

        let rot_bad = exp_so3(&Vector3::new(0.06, -0.08, 0.03)) * rot_true;
        let t_bad = t_true + Vector3::new(15.0, -12.0, 18.0);

        let before = reprojection_ssr(
            &obj, &img, &rot_bad, &t_bad, k[(0, 0)], k[(1, 1)], k[(0, 2)], k[(1, 2)],
        )
        .expect("finite");

        let Refined {
            rot: rot_ref,
            t: t_ref,
            ssr_px2: after,
            iters,
        } = refine_pose(
            &obj, &img, rot_bad, t_bad, k[(0, 0)], k[(1, 1)], k[(0, 2)], k[(1, 2)],
        )
        .expect("refine");

        assert!(iters > 0, "refinement took no steps at all");
        assert!(
            after < before / 1000.0,
            "SSR should collapse: {before} → {after}"
        );
        assert!(
            (t_ref - t_true).norm() < 0.5,
            "translation should return to truth: {t_ref:?} vs {t_true:?}"
        );
        assert!(
            (rot_ref - rot_true).norm() < 1e-3,
            "rotation should return to truth, residual norm {}",
            (rot_ref - rot_true).norm()
        );
    }

    #[test]
    fn refinement_is_bounded() {
        let k = intrinsics();
        let rot = rot_yx(30.0, 20.0);
        let t = Vector3::new(0.0, 0.0, 900.0);
        let obj = a4_corners();
        let img: Vec<UndistortedPx> = obj.iter().map(|p| project(*p, &rot, &t, &k)).collect();

        let fit = solve_pnp_planar_fit(&obj, &img, &k).expect("solve");
        assert!(
            fit.refine_iters <= MAX_REFINE_ITERS,
            "iteration cap is the latency contract: {} > {}",
            fit.refine_iters,
            MAX_REFINE_ITERS
        );
    }

    #[test]
    fn refinement_never_returns_a_worse_fit_than_its_initial_guess() {
        let k = intrinsics();
        let rot = rot_yx(40.0, 25.0);
        let t = Vector3::new(-200.0, 60.0, 1200.0);
        let obj = a4_corners();
        let img: Vec<UndistortedPx> = obj
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let ideal = project(*p, &rot, &t, &k);
                let jitter = (f64::from(i as u32 % 5) - 2.0) * 0.4;
                UndistortedPx::new(ideal.x + jitter, ideal.y + jitter * 0.5)
            })
            .collect();

        let h = compute_homography(&obj, &img, k[(0, 2)], k[(1, 2)], 1.0 / k[(0, 0)], 1.0 / k[(1, 1)])
            .expect("homography");
        let (rot0, t0) = decompose_homography(&h).expect("decompose");
        let initial = reprojection_ssr(
            &obj, &img, &rot0, &t0, k[(0, 0)], k[(1, 1)], k[(0, 2)], k[(1, 2)],
        )
        .expect("finite");

        let fit = solve_pnp_planar_fit(&obj, &img, &k).expect("solve");
        assert!(
            fit.ssr_px2 <= initial + 1e-9,
            "refined SSR {} must not exceed the initial guess's {}",
            fit.ssr_px2,
            initial
        );
    }

    #[test]
    fn surface_facing_away_from_the_camera_is_refused() {
        let k = intrinsics();
        let rot = rot_yx(180.0, 0.0);
        let t = Vector3::new(0.0, 0.0, 800.0);
        let obj = a4_corners();
        let img: Vec<UndistortedPx> = obj.iter().map(|p| project(*p, &rot, &t, &k)).collect();

        assert!(
            solve_pnp_planar_fit(&obj, &img, &k).is_none(),
            "a back-facing surface must be refused"
        );
    }

    #[test]
    fn hartley_normalise_centres_and_scales() {
        let pts = [(100.0, 200.0), (400.0, 200.0), (400.0, 500.0), (100.0, 500.0)];
        let c = hartley_params(pts.len(), |i| pts[i]).expect("normalise");
        let t = c.matrix();
        let out: Vec<(f64, f64)> = pts.iter().map(|&p| c.apply(p)).collect();

        let (mx, my) = out.iter().fold((0.0, 0.0), |(ax, ay), &(x, y)| (ax + x, ay + y));
        assert!(mx.abs() < 1e-9 && my.abs() < 1e-9, "centroid must be at the origin");

        let mean_dist = out.iter().map(|&(x, y)| (x * x + y * y).sqrt()).sum::<f64>()
            / out.len() as f64;
        assert!(
            (mean_dist - std::f64::consts::SQRT_2).abs() < 1e-9,
            "mean distance must be √2, got {mean_dist}"
        );

        let inv = invert_similarity(&t);
        let round_trip = inv * t;
        assert!(
            (round_trip - Matrix3::identity()).norm() < 1e-12,
            "T⁻¹·T must be identity, got {round_trip}"
        );
    }

    #[test]
    fn hartley_normalise_refuses_coincident_points() {
        let pts = [(5.0, 5.0); 8];
        assert!(hartley_params(pts.len(), |i| pts[i]).is_none());
    }

    #[test]
    fn planar_3dof_converges_to_machine_precision_on_ground_truth() {
        let k = intrinsics();
        let r0 = rot_yx(15.0, -10.0);
        let t0 = Vector3::new(20.0, -30.0, 750.0);
        let r0_vec = rot_to_rodrigues(&r0);

        let n0 = r0.column(2).into_owned();

        let true_dt_x = 12.5;
        let true_dt_y = -8.3;
        let true_theta = 0.05;
        let r_true = exp_so3(&(n0 * true_theta)) * r0;
        let t_true = Vector3::new(t0[0] + true_dt_x, t0[1] + true_dt_y, t0[2]);

        let tag_corners = vec![
            (60.0f32, 60.0f32),
            (140.0f32, 60.0f32),
            (140.0f32, 140.0f32),
            (60.0f32, 140.0f32),
        ];
        let img_pts: Vec<UndistortedPx> = tag_corners
            .iter()
            .map(|p| project(*p, &r_true, &t_true, &k))
            .collect();

        let fit = solve_pnp_planar_3dof(&tag_corners, &img_pts, &k, &r0_vec, &t0)
            .expect("3-DoF solve should succeed");

        assert!(
            fit.rmse_px < 1e-4,
            "RMSE should converge to machine precision, got {}",
            fit.rmse_px
        );
        assert!(
            (fit.tvec[0] - t_true[0]).abs() < 1e-3,
            "tx error too large: got {}, expected {}",
            fit.tvec[0],
            t_true[0]
        );
        assert!(
            (fit.tvec[1] - t_true[1]).abs() < 1e-3,
            "ty error too large: got {}, expected {}",
            fit.tvec[1],
            t_true[1]
        );
        assert_eq!(
            fit.tvec[2], t0[2],
            "tz must remain strictly locked to prior depth"
        );

        let r_solved = exp_so3(&fit.rvec);
        let n_solved = r_solved.column(2).into_owned();
        assert!(
            (n_solved - n0).norm() < 1e-9,
            "surface normal must remain locked to prior normal"
        );
    }

    #[test]
    fn planar_3dof_rejects_corrupted_corners_via_rmse_gate() {
        let k = intrinsics();
        let r0 = rot_yx(10.0, 5.0);
        let t0 = Vector3::new(0.0, 0.0, 800.0);
        let r0_vec = rot_to_rodrigues(&r0);

        let tag_corners = vec![
            (10.0f32, 10.0f32),
            (90.0f32, 10.0f32),
            (90.0f32, 90.0f32),
            (10.0f32, 90.0f32),
        ];
        let mut img_pts: Vec<UndistortedPx> = tag_corners
            .iter()
            .map(|p| project(*p, &r0, &t0, &k))
            .collect();

        img_pts[1].x += 4.0;
        img_pts[2].y -= 4.0;

        let fit = solve_pnp_planar_3dof(&tag_corners, &img_pts, &k, &r0_vec, &t0)
            .expect("solve converges even with noise");

        assert!(
            fit.rmse_px > 2.0,
            "distorted corners must spike RMSE above 2.0 px gate, got {:.2} px",
            fit.rmse_px
        );
    }

    #[test]
    fn planar_3dof_guards_invalid_inputs() {
        let k = intrinsics();
        let r0 = rot_yx(0.0, 0.0);
        let t0 = Vector3::new(0.0, 0.0, 800.0);
        let r0_vec = rot_to_rodrigues(&r0);

        let tag3 = vec![(0.0f32, 0.0f32); 3];
        let img3 = vec![UndistortedPx::new(0.0, 0.0); 3];
        assert!(
            solve_pnp_planar_3dof(&tag3, &img3, &k, &r0_vec, &t0).is_none(),
            "fewer than 4 points must return None"
        );

        let tag4 = vec![(0.0f32, 0.0f32); 4];
        let img4 = vec![UndistortedPx::new(0.0, 0.0); 4];
        let t_neg = Vector3::new(0.0, 0.0, -100.0);
        assert!(
            solve_pnp_planar_3dof(&tag4, &img4, &k, &r0_vec, &t_neg).is_none(),
            "negative depth prior must return None"
        );
    }
}
