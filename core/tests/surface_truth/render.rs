//! Synthetic scene renderer.
//!
//! Textbook projection: surface mm → camera (Rodrigues + translation) → normalised → Brown-Conrady forward distortion → pixels.
//! Shares no code with `projection/`, `pnp.rs` or `lens.rs` (the code under test), so bugs cannot hide on both sides of an assertion. Same conventions as `OpenCV`, independent implementation.
//!
//! Rasterisation is reverse-mapped: each pixel in a tag's projected bounding box is inverse-projected to the surface plane and the tag's 8×8 grid is sampled. Handles any pose and distortion without a polygon rasteriser.
//!
//! `noise_sigma` > 0 adds seeded zero-mean Gaussian gray noise (see [`apply_noise`]). Smoke/sweep cells pass `0.0`. The characterization tier renders each cell once noise-free and calls [`apply_noise`] per frame with a per-(cell, frame) seed.

use nalgebra::{Matrix3, Vector3};

use crate::scene::Scene;
use crate::tag_patterns::TagGrid;

pub struct RenderedScene {
    /// Width-major grayscale buffer, `width × height` bytes. Stride = width.
    pub image: Vec<u8>,
    pub width: usize,
    pub height: usize,
    /// Pixel where the true gaze lands in the scene image; asserted against `scene.gaze_uv` after the round-trip.
    pub gaze_pixel: (f64, f64),
}

/// Render a scene with arbitrary pose and Brown-Conrady distortion.
///
/// Panics if the gaze point projects behind the camera (degenerate cell).
pub fn scene(scene: &Scene) -> RenderedScene {
    let k = &scene.intrinsics.camera_matrix;
    let fx = k[(0, 0)];
    let fy = k[(1, 1)];
    let cx = k[(0, 2)];
    let cy = k[(1, 2)];
    let w = scene.intrinsics.scene_camera_width_px as usize;
    let h = scene.intrinsics.scene_camera_height_px as usize;
    let dist = scene.intrinsics.distortion_coefficients.as_slice();

    let r = rodrigues_to_rot(&scene.rvec);
    let r_t = r.transpose();
    let r_t_tvec = r_t * scene.tvec;

    let mut image = vec![255u8; w * h]; // white background.

    for (&tag_id, corners) in &scene.surface.tag_layouts {
        let grid = TagGrid::obtain(tag_id);
        // GazeDeck corner order: [TL, TR, BR, BL].
        let tl = corners[0];
        let br = corners[2];
        let tag_x = f64::from(tl.x);
        let tag_y = f64::from(tl.y);
        let tag_w = f64::from(br.x - tl.x);
        let tag_h = f64::from(br.y - tl.y);

        // Axis-aligned bbox of the projected corners, padded 1 px for distortion curvature.
        let surface_corners = [
            (tag_x, tag_y),
            (tag_x + tag_w, tag_y),
            (tag_x + tag_w, tag_y + tag_h),
            (tag_x, tag_y + tag_h),
        ];
        let mut px_lo = f64::INFINITY;
        let mut px_hi = f64::NEG_INFINITY;
        let mut py_lo = f64::INFINITY;
        let mut py_hi = f64::NEG_INFINITY;
        let mut any_visible = false;
        for &(sx, sy) in &surface_corners {
            if let Some((u, v)) =
                project_surface_to_pixel(sx, sy, &r, &scene.tvec, fx, fy, cx, cy, dist)
            {
                any_visible = true;
                px_lo = px_lo.min(u);
                px_hi = px_hi.max(u);
                py_lo = py_lo.min(v);
                py_hi = py_hi.max(v);
            }
        }
        if !any_visible {
            continue;
        }
        let px_lo = (px_lo.floor() - 1.0).max(0.0) as usize;
        let py_lo = (py_lo.floor() - 1.0).max(0.0) as usize;
        let px_hi = ((px_hi.ceil() as usize).saturating_add(2)).min(w);
        let py_hi = ((py_hi.ceil() as usize).saturating_add(2)).min(h);

        for py in py_lo..py_hi {
            for px in px_lo..px_hi {
                let (x_n, y_n) = pixel_to_normalised(
                    px as f64 + 0.5,
                    py as f64 + 0.5,
                    fx,
                    fy,
                    cx,
                    cy,
                    dist,
                );
                // Ray-plane intersection at Z_surf = 0: p_cam = λ·(x_n, y_n, 1), p_surf = Rᵀ(p_cam − t),
                // so λ·(Rᵀ n)_z = (Rᵀ t)_z.
                let n = Vector3::new(x_n, y_n, 1.0);
                let r_t_n = r_t * n;
                if r_t_n[2].abs() < 1e-12 {
                    continue;
                }
                let lambda = r_t_tvec[2] / r_t_n[2];
                if lambda <= 0.0 {
                    continue; // behind camera
                }
                let p_cam = n * lambda;
                let p_surf = r_t * (p_cam - scene.tvec);
                let (sx, sy) = (p_surf[0], p_surf[1]);
                let tx = (sx - tag_x) * 8.0 / tag_w;
                let ty = (sy - tag_y) * 8.0 / tag_h;
                if !(0.0..8.0).contains(&tx) || !(0.0..8.0).contains(&ty) {
                    continue;
                }
                let bit = grid.bits[ty as usize][tx as usize];
                image[py * w + px] = if bit { 255 } else { 0 };
            }
        }
    }

    let (gx_mm, gy_mm) = scene.gaze_surface_mm();
    let gaze_pixel =
        project_surface_to_pixel(gx_mm, gy_mm, &r, &scene.tvec, fx, fy, cx, cy, dist)
            .expect("gaze surface point projects behind the camera; degenerate scene");

    if scene.noise_sigma > 0.0 {
        apply_noise(&mut image, scene.noise_sigma, scene.rng_seed);
    }

    RenderedScene {
        image,
        width: w,
        height: h,
        gaze_pixel,
    }
}

/// Image pixel of a surface point (mm, surface frame) under the rasteriser's forward model: the declared truth, distortion included.
/// Lets a probe measure the `AprilTag` corner localisation cost (detected minus this). `None` behind the camera.
pub fn project_truth_pixel(scene: &Scene, x_mm: f64, y_mm: f64) -> Option<(f64, f64)> {
    let k = &scene.intrinsics.camera_matrix;
    project_surface_to_pixel(
        x_mm,
        y_mm,
        &rodrigues_to_rot(&scene.rvec),
        &scene.tvec,
        k[(0, 0)],
        k[(1, 1)],
        k[(0, 2)],
        k[(1, 2)],
        scene.intrinsics.distortion_coefficients.as_slice(),
    )
}

/// Add zero-mean Gaussian gray noise (std `sigma`, clamped 0–255). Deterministic per `(sigma, seed)`.
///
/// Inverse-CDF: a `SplitMix64` stream gives 16-bit indices into a 65 536-entry probit table (Acklam, |rel err| < 1.15 × 10⁻⁹). Quantisation (2⁻¹⁶) and truncation at |z| ≈ 4.17 (`P ≈ 3 × 10⁻⁵`) are far below detection resolution. One draw and one lookup per pixel keeps the 87 480-frame sweep tractable (Box-Muller is ~5× slower).
pub fn apply_noise(image: &mut [u8], sigma: f32, seed: u64) {
    if sigma <= 0.0 {
        return;
    }
    let table = probit_table();
    let mut rng = SplitMix64(seed);
    // 4 pixels per 64-bit draw (4 × 16-bit table indices).
    for chunk in image.chunks_mut(4) {
        let bits = rng.next_u64();
        for (k, px) in chunk.iter_mut().enumerate() {
            let idx = ((bits >> (16 * k)) & 0xFFFF) as usize;
            let noisy = f32::from(*px) + table[idx] * sigma;
            *px = noisy.round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// 65 536-entry standard-normal quantile table, built once per process.
fn probit_table() -> &'static [f32; 65536] {
    use std::sync::OnceLock;
    static TABLE: OnceLock<Box<[f32; 65536]>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = vec![0.0f32; 65536].into_boxed_slice();
        for (i, v) in t.iter_mut().enumerate() {
            *v = inverse_normal_cdf((i as f64 + 0.5) / 65536.0) as f32;
        }
        t.try_into().expect("length is 65536 by construction")
    })
}

/// Φ⁻¹, Acklam's rational approximation (|rel err| < 1.15 × 10⁻⁹ over (0, 1)).
fn inverse_normal_cdf(p: f64) -> f64 {
    const A: [f64; 6] = [
        -3.969_683_028_665_376e1,
        2.209_460_984_245_205e2,
        -2.759_285_104_469_687e2,
        1.383_577_518_672_69e2,
        -3.066_479_806_614_716e1,
        2.506_628_277_459_239,
    ];
    const B: [f64; 5] = [
        -5.447_609_879_822_406e1,
        1.615_858_368_580_409e2,
        -1.556_989_798_598_866e2,
        6.680_131_188_771_972e1,
        -1.328_068_155_288_572e1,
    ];
    const C: [f64; 6] = [
        -7.784_894_002_430_293e-3,
        -3.223_964_580_411_365e-1,
        -2.400_758_277_161_838,
        -2.549_732_539_343_734,
        4.374_664_141_464_968,
        2.938_163_982_698_783,
    ];
    const D: [f64; 4] = [
        7.784_695_709_041_462e-3,
        3.224_671_290_700_398e-1,
        2.445_134_137_142_996,
        3.754_408_661_907_416,
    ];
    const P_LOW: f64 = 0.02425;

    if p < P_LOW {
        let q = (-2.0 * p.ln()).sqrt();
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else if p <= 1.0 - P_LOW {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        let q = (-2.0 * (1.0 - p).ln()).sqrt();
        -(((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    }
}

/// SplitMix64 PRNG (Steele, Lea & Flood 2014). Avoids a `rand` dependency; far better quality than pixel noise needs.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// Rodrigues vector → 3×3 rotation matrix (textbook formula).
fn rodrigues_to_rot(rvec: &Vector3<f64>) -> Matrix3<f64> {
    let theta = rvec.norm();
    if theta < 1e-12 {
        return Matrix3::identity();
    }
    let k = rvec / theta;
    let s = theta.sin();
    let c = theta.cos();
    let kx = Matrix3::new(
        0.0, -k.z,  k.y,
        k.z,  0.0, -k.x,
       -k.y,  k.x,  0.0,
    );
    Matrix3::identity() + kx * s + (kx * kx) * (1.0 - c)
}

/// Brown-Conrady forward distortion on normalised coords, with `OpenCV`'s rational denominator.
/// Coefficients [k1, k2, p1, p2, k3, k4, k5, k6]: the full Neon model, inverted by `lens.rs`. k4..k6 matter: on the Neon lens k4 is the largest.
fn forward_distort(x_n: f64, y_n: f64, dist: &[f64]) -> (f64, f64) {
    if dist.iter().take(8).all(|&c| c == 0.0) {
        return (x_n, y_n);
    }
    let k1 = dist.first().copied().unwrap_or(0.0);
    let k2 = dist.get(1).copied().unwrap_or(0.0);
    let p1 = dist.get(2).copied().unwrap_or(0.0);
    let p2 = dist.get(3).copied().unwrap_or(0.0);
    let k3 = dist.get(4).copied().unwrap_or(0.0);
    let k4 = dist.get(5).copied().unwrap_or(0.0);
    let k5 = dist.get(6).copied().unwrap_or(0.0);
    let k6 = dist.get(7).copied().unwrap_or(0.0);
    let r2 = x_n * x_n + y_n * y_n;
    let r4 = r2 * r2;
    let r6 = r4 * r2;
    let radial = (1.0 + k1 * r2 + k2 * r4 + k3 * r6) / (1.0 + k4 * r2 + k5 * r4 + k6 * r6);
    let x_d = x_n * radial + 2.0 * p1 * x_n * y_n + p2 * (r2 + 2.0 * x_n * x_n);
    let y_d = y_n * radial + p1 * (r2 + 2.0 * y_n * y_n) + 2.0 * p2 * x_n * y_n;
    (x_d, y_d)
}

/// Forward projection: surface point (`X_mm`, `Y_mm`, 0) → pixel for pose (R, t), intrinsics and distortion. `None` behind the camera.
// The parameter list mirrors the projection equation term-for-term.
#[allow(clippy::too_many_arguments)]
fn project_surface_to_pixel(
    x_mm: f64,
    y_mm: f64,
    r: &Matrix3<f64>,
    t: &Vector3<f64>,
    fx: f64,
    fy: f64,
    cx: f64,
    cy: f64,
    dist: &[f64],
) -> Option<(f64, f64)> {
    let p_obj = Vector3::new(x_mm, y_mm, 0.0);
    let p_cam = r * p_obj + t;
    if p_cam.z <= 1e-9 {
        return None;
    }
    let x_n = p_cam.x / p_cam.z;
    let y_n = p_cam.y / p_cam.z;
    let (x_d, y_d) = forward_distort(x_n, y_n, dist);
    Some((fx * x_d + cx, fy * y_d + cy))
}

/// Inverse: pixel → undistorted normalised coords, by subtracting the forward model's residual until it vanishes.
///
/// Deliberately a different algorithm from `camera::lens` (OpenCV's multiplicative iteration), so a shared inversion bug cannot cancel between render and recovery.
///
/// Linear convergence, so the cap is generous: on a barrel-distorted Neon lens (r² ≈ 1 at the corner) it needs far more than the dozen iterations that suffice near the axis.
fn pixel_to_normalised(
    px: f64,
    py: f64,
    fx: f64,
    fy: f64,
    cx: f64,
    cy: f64,
    dist: &[f64],
) -> (f64, f64) {
    let x0 = (px - cx) / fx;
    let y0 = (py - cy) / fy;
    if dist.iter().take(8).all(|&c| c == 0.0) {
        return (x0, y0);
    }
    let mut x = x0;
    let mut y = y0;
    for _ in 0..200 {
        let (xd, yd) = forward_distort(x, y, dist);
        let dx = xd - x0;
        let dy = yd - y0;
        x -= dx;
        y -= dy;
        if dx * dx + dy * dy < 1e-24 {
            break;
        }
    }
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Scene;

    #[test]
    fn head_on_centre_pixel_matches_textbook_formula() {
        // Centre (148.5, 105) mm at 500 mm, fx=fy=800, cx=640, cy=480 → (877.6, 648.0).
        let s = Scene::head_on(500.0, (0.5, 0.5));
        let r = rodrigues_to_rot(&s.rvec);
        let (u, v) = project_surface_to_pixel(
            148.5, 105.0, &r, &s.tvec, 800.0, 800.0, 640.0, 480.0, &[],
        )
        .unwrap();
        assert!((u - 877.6).abs() < 1e-9, "u={u}");
        assert!((v - 648.0).abs() < 1e-9, "v={v}");
    }

    #[test]
    fn pixel_to_normalised_inverts_forward_distort() {
        // Distort a nontrivial point, round-trip through pixels, recover it.
        let dist = [-0.1_f64, 0.02, 0.0, 0.0, 0.0];
        let x_n = 0.25;
        let y_n = 0.15;
        let (x_d, y_d) = forward_distort(x_n, y_n, &dist);
        let (fx, fy, cx, cy) = (800.0, 800.0, 640.0, 480.0);
        let px = fx * x_d + cx;
        let py = fy * y_d + cy;
        let (xr, yr) = pixel_to_normalised(px, py, fx, fy, cx, cy, &dist);
        assert!((xr - x_n).abs() < 1e-9, "x recovered {xr}, expected {x_n}");
        assert!((yr - y_n).abs() < 1e-9, "y recovered {yr}, expected {y_n}");
    }

    /// The inverse map must hold on the real Neon lens out to the corner (r² ≈ 1), else rendered tag pixels land wrong and renderer errors read as geometry errors.
    #[test]
    fn pixel_to_normalised_inverts_the_neon_rational_model_at_the_frame_corner() {
        let dist = crate::scene::NEON_DISTORTION;
        let (fx, fy, cx, cy) = (800.0, 800.0, 640.0, 480.0);
        for &(x_n, y_n) in &[(0.0, 0.0), (0.3, 0.2), (0.6, 0.45), (0.8, 0.6)] {
            let (x_d, y_d) = forward_distort(x_n, y_n, &dist);
            let (xr, yr) =
                pixel_to_normalised(fx * x_d + cx, fy * y_d + cy, fx, fy, cx, cy, &dist);
            assert!(
                (xr - x_n).abs() < 1e-9 && (yr - y_n).abs() < 1e-9,
                "({x_n}, {y_n}) recovered as ({xr}, {yr})"
            );
        }
    }

    #[test]
    fn rodrigues_identity_is_identity_matrix() {
        let r = rodrigues_to_rot(&Vector3::zeros());
        assert!((r - Matrix3::identity()).norm() < 1e-12);
    }

    #[test]
    fn rodrigues_90deg_y_rotates_basis_correctly() {
        // 90° about +Y: x̂ → −ẑ,  ẑ → +x̂,  ŷ → ŷ.
        let r = rodrigues_to_rot(&Vector3::new(0.0, std::f64::consts::FRAC_PI_2, 0.0));
        let x_hat = r * Vector3::new(1.0, 0.0, 0.0);
        let z_hat = r * Vector3::new(0.0, 0.0, 1.0);
        assert!((x_hat - Vector3::new(0.0, 0.0, -1.0)).norm() < 1e-12);
        assert!((z_hat - Vector3::new(1.0, 0.0, 0.0)).norm() < 1e-12);
    }

    #[test]
    fn rendered_image_has_correct_dimensions() {
        let s = Scene::head_on(500.0, (0.5, 0.5));
        let r = scene(&s);
        assert_eq!(r.width, 1280);
        assert_eq!(r.height, 960);
        assert_eq!(r.image.len(), 1280 * 960);
    }

    /// Tags must write black pixels; pure white means every tag was skipped.
    #[test]
    fn rendered_image_contains_black_pixels_from_tags() {
        let s = Scene::head_on(500.0, (0.5, 0.5));
        let r = scene(&s);
        let n_black = r.image.iter().filter(|&&v| v == 0).count();
        assert!(
            n_black > 100,
            "expected the four rasterised tags to contribute >100 black pixels, \
             got {n_black}"
        );
    }

    /// `apply_noise` is deterministic per seed and actually perturbs pixels.
    #[test]
    fn apply_noise_is_seed_deterministic() {
        let base = vec![128u8; 4096];
        let mut a = base.clone();
        let mut b = base.clone();
        let mut c = base.clone();
        apply_noise(&mut a, 5.0, 42);
        apply_noise(&mut b, 5.0, 42);
        apply_noise(&mut c, 5.0, 43);
        assert_eq!(a, b, "same seed must reproduce the same noise");
        assert_ne!(a, c, "different seeds must produce different noise");
        assert_ne!(a, base, "sigma > 0 must actually perturb the image");
    }

    /// Zero sigma is a strict no-op.
    #[test]
    fn apply_noise_zero_sigma_is_noop() {
        let base = vec![37u8; 1024];
        let mut img = base.clone();
        apply_noise(&mut img, 0.0, 7);
        assert_eq!(img, base);
    }

    /// Mid-gray noise has ≈ zero mean and ≈ sigma std. Wide tolerances: guards gross scaling/probit errors only.
    #[test]
    fn apply_noise_matches_declared_sigma() {
        let n = 256 * 256;
        let mut img = vec![128u8; n];
        apply_noise(&mut img, 5.0, 0xDEADBEEF);
        let mean: f64 =
            img.iter().map(|&v| f64::from(v) - 128.0).sum::<f64>() / n as f64;
        let var: f64 = img
            .iter()
            .map(|&v| (f64::from(v) - 128.0 - mean).powi(2))
            .sum::<f64>()
            / n as f64;
        let std = var.sqrt();
        assert!(mean.abs() < 0.5, "noise mean {mean:.3} not ≈ 0");
        assert!((std - 5.0).abs() < 0.5, "noise std {std:.3} not ≈ 5");
    }

    /// `noise_sigma` / `rng_seed` are wired: noisy render differs from clean, is reproducible per seed, and leaves the gaze pixel untouched.
    #[test]
    fn scene_noise_fields_are_wired_and_deterministic() {
        let clean = scene(&Scene::head_on(500.0, (0.5, 0.5)));

        let mut s = Scene::head_on(500.0, (0.5, 0.5));
        s.noise_sigma = 5.0;
        s.rng_seed = 99;
        let noisy_a = scene(&s);
        let noisy_b = scene(&s);

        assert_ne!(noisy_a.image, clean.image);
        assert_eq!(noisy_a.image, noisy_b.image);
        assert_eq!(noisy_a.gaze_pixel, clean.gaze_pixel);
    }

    /// Gaze at the surface centre lands at the surface-centre pixel, bottom-right of the optical axis given `Scene::head_on` (origin is on the axis).
    #[test]
    fn centre_gaze_pixel_is_inside_image_and_on_expected_side() {
        let s = Scene::head_on(500.0, (0.5, 0.5));
        let r = scene(&s);
        let (gx, gy) = r.gaze_pixel;
        assert!(gx >= 0.0 && gx < r.width as f64);
        assert!(gy >= 0.0 && gy < r.height as f64);
        let cx = s.intrinsics.camera_matrix[(0, 2)];
        let cy = s.intrinsics.camera_matrix[(1, 2)];
        assert!(gx > cx);
        assert!(gy > cy);
    }
}
