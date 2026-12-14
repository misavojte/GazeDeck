//! Noise-model tier: the two quantities a goodness-of-fit gate needs before it is a test
//! rather than a constant.
//!
//! 1. **σ_c, `AprilTag` corner-localisation noise (px).** Detected corner minus
//!    [`render::project_truth_pixel`] of the same corner. Renderer and detector share no
//!    code, so the difference is detector error only. Reported per coordinate (the unit a
//!    χ² over 2N residuals uses), by apparent tag size, obliquity, image noise and
//!    `quad_decimate` (per-surface configurable).
//!
//! 2. **ν_eff, effective residual degrees of freedom.** The DLT fits an 8-DOF homography
//!    over 2N equations, then the SO(3) projection removes 2, so ν is in [2N−8, 2N−6].
//!    Under the null (correct correspondences, iid N(0, σ_c²) noise) E[SSR]/σ_c² = ν;
//!    this tier measures it per N.
//!
//! Only benign geometry (all declared tags visible, realistic envelope): the null must be
//! characterised where it is true.
//!
//! ```bash
//! cargo test --release --test surface_truth -- --ignored noise_model --nocapture
//! ```
//!
//! Writes `corner_noise.jsonl` (one row per detected corner) and `fit_stats.jsonl` (one
//! row per frame) to `TIER1_OUT`.

use std::collections::HashMap;
use gazedeck_core::clock::DeviceTime;
use std::io::Write as _;

use nalgebra::{Matrix3, Vector3};

use gazedeck_core::camera::{CalibrationData, DistortionModel};
use gazedeck_core::vision::DetectionConfig;
use gazedeck_core::vision::RegistrationStage;

use crate::render;
use crate::scene::Scene;

const DEV_ID: u32 = 7;
const FRAMES_PER_CELL: usize = 8;

const TAG_COUNTS: [usize; 3] = [4, 8, 16];
const DISTANCE_MM: [f64; 4] = [400.0, 800.0, 1200.0, 1600.0];
const YAW_DEG: [f64; 3] = [0.0, 20.0, 40.0];
const PITCH_DEG: [f64; 2] = [0.0, 20.0];
const NOISE_SIGMA: [f32; 3] = [1.0, 5.0, 20.0];
/// Shipping default is 2.0 (`DetectionConfig::default`) but it is per-surface, so σ_c is
/// reported against it. Swept past the shipping value on purpose: `[1.0, 2.0]`
/// could only confirm the default.
///
/// Cost (`benches/detection.rs`, Apple M5, 1600x1200, 4 tags + noise): 11.9 / 2.95 / 1.43
/// / 0.90 ms at 1 / 2 / 3 / 4, so decimate 4 is 3.3x cheaper than shipping. A weak Windows
/// laptop measured 37 ms/frame, where it decides whether frames shed.
///
/// Result (neon_reference camera):
///
/// | decimate | sigma_c   | corner observations |
/// |----------|-----------|---------------------|
/// | 1        | 0.2983 px | 121 928             |
/// | 2        | 0.3267 px | 112 928             |
/// | 3        | 0.3326 px |  76 184  (-33%)     |
/// | 4        | 0.3346 px |  53 432  (-53%)     |
///
/// Found corners stay accurate (+2.4% sigma_c from 2 to 4) but fewer are found:
/// decimation erases small tags, and the 0-20 px edge bucket is the majority of
/// observations at shipping config. The 3.3x is bought with tag yield, not precision, and
/// yield feeds `pose_tag_count` and the residual gate. Whether it is takeable depends on
/// a study's apparent tag size.
const QUAD_DECIMATE: [f64; 4] = [1.0, 2.0, 3.0, 4.0];

fn cameras() -> Vec<(&'static str, CalibrationData)> {
    vec![
        ("harness", pinhole(800.0, 800.0, 640.0, 480.0, 1280, 960)),
        (
            "neon_reference",
            pinhole(892.1746, 891.4721, 829.7903, 606.9966, 1600, 1200),
        ),
    ]
}

fn pinhole(fx: f64, fy: f64, cx: f64, cy: f64, w: u32, h: u32) -> CalibrationData {
    CalibrationData {
        camera_matrix: Matrix3::new(fx, 0.0, cx, 0.0, fy, cy, 0.0, 0.0, 1.0),
        distortion_coefficients: vec![0.0; 8],
        distortion_model: DistortionModel::BrownConrady,
        scene_camera_width_px: w,
        scene_camera_height_px: h,
        rolling_shutter_readout_s: 0.0,
        source: gazedeck_core::camera::CalibrationSource::SpecDefault,
    }
}

fn rot_x(a: f64) -> Matrix3<f64> {
    let (s, c) = (a.sin(), a.cos());
    Matrix3::new(1.0, 0.0, 0.0, 0.0, c, -s, 0.0, s, c)
}

fn rot_y(a: f64) -> Matrix3<f64> {
    let (s, c) = (a.sin(), a.cos());
    Matrix3::new(c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c)
}

fn rot_to_rodrigues(r: &Matrix3<f64>) -> Vector3<f64> {
    let cos_angle = ((r.trace() - 1.0) / 2.0).clamp(-1.0, 1.0);
    let angle = cos_angle.acos();
    if angle < 1e-9 {
        return Vector3::zeros();
    }
    let factor = angle / (2.0 * angle.sin());
    Vector3::new(
        (r[(2, 1)] - r[(1, 2)]) * factor,
        (r[(0, 2)] - r[(2, 0)]) * factor,
        (r[(1, 0)] - r[(0, 1)]) * factor,
    )
}

fn frame_seed(base: u64, frame: usize) -> u64 {
    base.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(frame as u64 + 1)
}

/// One detected corner, paired with the truth it should have landed on.
struct CornerRow {
    camera: &'static str,
    n_tags: usize,
    distance_mm: f64,
    yaw_deg: f64,
    pitch_deg: f64,
    noise_sigma: f32,
    quad_decimate: f64,
    /// Mean edge length of the detected quad, px (apparent size).
    tag_px: f64,
    dx: f64,
    dy: f64,
}

/// One frame's fit: the sum of squared coordinate residuals of the pose the
/// platform recovered, and how many correspondences went into it.
struct FitRow {
    camera: &'static str,
    n_tags: usize,
    n_points: usize,
    distance_mm: f64,
    yaw_deg: f64,
    pitch_deg: f64,
    noise_sigma: f32,
    quad_decimate: f64,
    /// Σ over 2N coordinates of (observed − pose-reprojected)², px²: what a gate would test.
    ssr_px2: f64,
    /// Σ of (observed − declared-truth)², px². Expectation σ_c²·2N by construction; a
    /// cross-check on σ_c.
    ssr_truth_px2: f64,
    n_points_truth: usize,
    /// The platform's current statistic: mean per-corner Euclidean distance.
    mean_reproj_px: Option<f64>,
}

/// SSR of detected corners against the corners the recovered pose predicts, plus the
/// correspondence count. Mirrors `registration::compute_reprojection_error` but keeps
/// squares.
///
/// Distortion is zero in this tier, so no undistort step.
fn ssr_against_pose(
    detected: &[gazedeck_core::vision::DetectedTag],
    surface: &gazedeck_core::surface::Surface,
    rvec: &Vector3<f64>,
    tvec: &Vector3<f64>,
    k: &Matrix3<f64>,
) -> (f64, usize) {
    let rot = rodrigues_to_rot(rvec);
    let mut ssr = 0.0;
    let mut n = 0usize;
    for det in detected {
        let Some(layout) = surface.tag_layouts.get(&det.tag_id) else {
            continue;
        };
        if layout.len() != 4 {
            continue;
        }
        for (obs, obj) in det.corners.iter().zip(layout.iter()) {
            let p_cam =
                rot * Vector3::new(f64::from(obj.x), f64::from(obj.y), 0.0) + tvec;
            if p_cam[2].abs() < 1e-9 {
                continue;
            }
            let proj = k * (p_cam / p_cam[2]);
            let dx = proj[0] - f64::from(obs.0);
            let dy = proj[1] - f64::from(obs.1);
            ssr += dx * dx + dy * dy;
            n += 1;
        }
    }
    (ssr, n)
}

fn rodrigues_to_rot(rvec: &Vector3<f64>) -> Matrix3<f64> {
    let theta = rvec.norm();
    if theta < 1e-12 {
        return Matrix3::identity();
    }
    let k = rvec / theta;
    let kx = Matrix3::new(0.0, -k[2], k[1], k[2], 0.0, -k[0], -k[1], k[0], 0.0);
    Matrix3::identity() + theta.sin() * kx + (1.0 - theta.cos()) * (kx * kx)
}

fn mean(v: &[f64]) -> f64 {
    if v.is_empty() {
        f64::NAN
    } else {
        v.iter().sum::<f64>() / v.len() as f64
    }
}

fn std_dev(v: &[f64]) -> f64 {
    if v.len() < 2 {
        return f64::NAN;
    }
    let m = mean(v);
    (v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (v.len() - 1) as f64).sqrt()
}

fn percentile(v: &mut [f64], q: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(f64::total_cmp);
    v[((q * v.len() as f64) as usize).min(v.len() - 1)]
}

/// Excess kurtosis (0 for Gaussian). A χ² gate assumes near-normal residuals; heavy
/// tails make the nominal level not the real false-reject rate.
fn excess_kurtosis(v: &[f64]) -> f64 {
    if v.len() < 4 {
        return f64::NAN;
    }
    let m = mean(v);
    let var = v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / v.len() as f64;
    if var <= 0.0 {
        return f64::NAN;
    }
    let m4 = v.iter().map(|x| (x - m).powi(4)).sum::<f64>() / v.len() as f64;
    m4 / (var * var) - 3.0
}

#[test]
#[ignore = "grid probe; run on demand"]
fn noise_model() {
    let cameras = cameras();
    let mut corners: Vec<CornerRow> = Vec::new();
    let mut fits: Vec<FitRow> = Vec::new();
    let mut cell_idx: u64 = 0;

    for (camera_name, calib) in &cameras {
        for &n_tags in &TAG_COUNTS {
            for &distance_mm in &DISTANCE_MM {
                for &yaw in &YAW_DEG {
                    for &pitch in &PITCH_DEG {
                        for &sigma in &NOISE_SIGMA {
                            for &decimate in &QUAD_DECIMATE {
                                cell_idx += 1;
                                let mut scene =
                                    Scene::head_on_with_tags(distance_mm, (0.5, 0.5), n_tags);
                                scene.intrinsics = calib.clone();
                                scene.rvec = rot_to_rodrigues(
                                    &(rot_y(yaw.to_radians()) * rot_x(pitch.to_radians())),
                                );
                                let detection = DetectionConfig {
                                    quad_decimate: decimate,
                                    ..DetectionConfig::default()
                                };

                                let rendered = render::scene(&scene);

                                // Declared truth per tag corner, [TL, TR, BR, BL].
                                let mut truth: HashMap<u32, Vec<(f64, f64)>> = HashMap::new();
                                for (&id, layout) in &scene.surface.tag_layouts {
                                    let pts: Option<Vec<(f64, f64)>> = layout
                                        .iter()
                                        .map(|p| {
                                            render::project_truth_pixel(
                                                &scene,
                                                f64::from(p.x),
                                                f64::from(p.y),
                                            )
                                        })
                                        .collect();
                                    if let Some(pts) = pts {
                                        truth.insert(id, pts);
                                    }
                                }

                                let mut worker =
                                    RegistrationStage::new(&scene.intrinsics, scene.surface.clone(), detection.clone());
                                let mut frame_buf = vec![0u8; rendered.image.len()];

                                for frame in 0..FRAMES_PER_CELL {
                                    frame_buf.copy_from_slice(&rendered.image);
                                    render::apply_noise(
                                        &mut frame_buf,
                                        sigma,
                                        frame_seed(cell_idx, frame),
                                    );

                                    let pkt = worker.process_frame(
                                        &frame_buf,
                                        rendered.width as u32,
                                        rendered.height as u32,
                                        DeviceTime(1.0),
                                        DEV_ID,
                                        Some(frame as u64),
                                    ).remove(0);

                                    // ── σ_c: detected corner vs declared truth ──
                                    let mut ssr = 0.0;
                                    let mut n_points = 0usize;
                                    for det in pkt.detected_tags.iter() {
                                        let Some(t) = truth.get(&det.tag_id) else {
                                            continue;
                                        };
                                        // `detected_tags` is already in GazeDeck order (apriltag.rs:86).
                                        let c: Vec<(f64, f64)> = det
                                            .corners
                                            .iter()
                                            .map(|&(x, y)| (f64::from(x), f64::from(y)))
                                            .collect();
                                        let edge = {
                                            let d = |a: (f64, f64), b: (f64, f64)| {
                                                ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
                                            };
                                            (d(c[0], c[1])
                                                + d(c[1], c[2])
                                                + d(c[2], c[3])
                                                + d(c[3], c[0]))
                                                / 4.0
                                        };
                                        for (obs, tru) in c.iter().zip(t.iter()) {
                                            let (dx, dy) = (obs.0 - tru.0, obs.1 - tru.1);
                                            corners.push(CornerRow {
                                                camera: camera_name,
                                                n_tags,
                                                distance_mm,
                                                yaw_deg: yaw,
                                                pitch_deg: pitch,
                                                noise_sigma: sigma,
                                                quad_decimate: decimate,
                                                tag_px: edge,
                                                dx,
                                                dy,
                                            });
                                            ssr += dx * dx + dy * dy;
                                            n_points += 1;
                                        }
                                    }

                                    // ν_eff: SSR against the fitted pose, not truth (that is σ_c²·2N by construction and
                                    // says nothing about DOF). This is what the gate sees.
                                    let ssr_fit = match (pkt.rvec, pkt.tvec) {
                                        (Some(rv), Some(tv)) => Some(ssr_against_pose(
                                            &pkt.detected_tags,
                                            &scene.surface,
                                            &rv,
                                            &tv,
                                            &scene.intrinsics.camera_matrix,
                                        )),
                                        _ => None,
                                    };

                                    if let Some((ssr_fit, n_fit)) = ssr_fit {
                                        fits.push(FitRow {
                                            camera: camera_name,
                                            n_tags,
                                            n_points: n_fit,
                                            distance_mm,
                                            yaw_deg: yaw,
                                            pitch_deg: pitch,
                                            noise_sigma: sigma,
                                            quad_decimate: decimate,
                                            ssr_px2: ssr_fit,
                                            ssr_truth_px2: ssr,
                                            n_points_truth: n_points,
                                            mean_reproj_px: pkt.reprojection_error_px,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // ── output ──────────────────────────────────────────────────────────
    let dir = super::degeneracy::out_dir();
    std::fs::create_dir_all(&dir).expect("create out dir");

    let mut f = std::fs::File::create(dir.join("corner_noise.jsonl")).expect("create");
    for c in &corners {
        writeln!(
            f,
            "{{\"camera\":\"{}\",\"n_tags\":{},\"distance_mm\":{},\"yaw_deg\":{},\
             \"pitch_deg\":{},\"noise_sigma\":{},\"quad_decimate\":{},\"tag_px\":{:.4},\
             \"dx\":{:.6},\"dy\":{:.6}}}",
            c.camera,
            c.n_tags,
            c.distance_mm,
            c.yaw_deg,
            c.pitch_deg,
            c.noise_sigma,
            c.quad_decimate,
            c.tag_px,
            c.dx,
            c.dy
        )
        .expect("write");
    }

    let mut f = std::fs::File::create(dir.join("fit_stats.jsonl")).expect("create");
    for r in &fits {
        writeln!(
            f,
            "{{\"camera\":\"{}\",\"n_tags\":{},\"n_points\":{},\"distance_mm\":{},\
             \"yaw_deg\":{},\"pitch_deg\":{},\"noise_sigma\":{},\"quad_decimate\":{},\
             \"ssr_px2\":{:.6},\"mean_reproj_px\":{}}}",
            r.camera,
            r.n_tags,
            r.n_points,
            r.distance_mm,
            r.yaw_deg,
            r.pitch_deg,
            r.noise_sigma,
            r.quad_decimate,
            r.ssr_px2,
            r.mean_reproj_px
                .map_or_else(|| "null".to_string(), |v| format!("{v:.6}"))
        )
        .expect("write");
    }

    println!(
        "wrote {} corner rows, {} fit rows to {}",
        corners.len(),
        fits.len(),
        dir.display()
    );

    // ── headline: σ_c, and whether it is one number or a family ─────────
    let all: Vec<f64> = corners.iter().flat_map(|c| [c.dx, c.dy]).collect();
    println!(
        "\nσ_c overall: n={} mean {:+.4} px, sd {:.4} px, excess kurtosis {:+.2}",
        all.len(),
        mean(&all),
        std_dev(&all),
        excess_kurtosis(&all),
    );

    // Source of the kurtosis: gross detector mis-localisation (real, the gate must tolerate
    // it) or a probe bug pairing a corner with the wrong truth corner (would inflate all four
    // corners of a tag together). Split by whole-tag-off.
    {
        let mut per_corner_outliers = 0usize;
        let mut tags_all_four_off = 0usize;
        let mut tags_total = 0usize;
        let mut i = 0;
        while i + 3 < corners.len() {
            let quad = &corners[i..i + 4];
            let mags: Vec<f64> = quad.iter().map(|c| c.dx.hypot(c.dy)).collect();
            let off = mags.iter().filter(|m| **m > 1.0).count();
            per_corner_outliers += off;
            if off == 4 {
                tags_all_four_off += 1;
            }
            tags_total += 1;
            i += 4;
        }
        let mut mags: Vec<f64> = corners.iter().map(|c| c.dx.hypot(c.dy)).collect();
        println!(
            "\ncorner error magnitude: p50 {:.3} p95 {:.3} p99 {:.3} p99.9 {:.3} max {:.3} px",
            percentile(&mut mags, 0.5),
            percentile(&mut mags, 0.95),
            percentile(&mut mags, 0.99),
            percentile(&mut mags, 0.999),
            mags.last().copied().unwrap_or(f64::NAN),
        );
        println!(
            "  corners > 1 px off: {}/{} ({:.3}%); tags with all four off: {}/{} ({:.3}%)",
            per_corner_outliers,
            corners.len(),
            100.0 * per_corner_outliers as f64 / corners.len() as f64,
            tags_all_four_off,
            tags_total,
            100.0 * tags_all_four_off as f64 / tags_total as f64,
        );
    }

    println!("\nσ_c by quad_decimate × camera:");
    for (camera_name, _) in &cameras {
        for &d in &QUAD_DECIMATE {
            let v: Vec<f64> = corners
                .iter()
                .filter(|c| c.camera == *camera_name && (c.quad_decimate - d).abs() < 1e-9)
                .flat_map(|c| [c.dx, c.dy])
                .collect();
            println!(
                "  {camera_name:<15} decimate {d:.0}: n={:<7} sd {:.4} px  mean {:+.4}",
                v.len(),
                std_dev(&v),
                mean(&v)
            );
        }
    }

    println!("\nσ_c by apparent tag size (shipping decimate 2.0 only):");
    for (lo, hi) in [(0.0, 20.0), (20.0, 40.0), (40.0, 60.0), (60.0, 90.0), (90.0, 1e9)] {
        let v: Vec<f64> = corners
            .iter()
            .filter(|c| {
                (c.quad_decimate - 2.0).abs() < 1e-9 && c.tag_px >= lo && c.tag_px < hi
            })
            .flat_map(|c| [c.dx, c.dy])
            .collect();
        if v.len() < 32 {
            continue;
        }
        println!("  tag edge {lo:>5.0}–{hi:<5.0} px: n={:<7} sd {:.4} px", v.len(), std_dev(&v));
    }

    println!("\nσ_c by image noise σ (shipping decimate 2.0 only):");
    for &s in &NOISE_SIGMA {
        let v: Vec<f64> = corners
            .iter()
            .filter(|c| (c.quad_decimate - 2.0).abs() < 1e-9 && (c.noise_sigma - s).abs() < 1e-6)
            .flat_map(|c| [c.dx, c.dy])
            .collect();
        println!("  image σ {s:>4.0}: n={:<7} sd {:.4} px", v.len(), std_dev(&v));
    }

    // ── headline: ν_eff = E[SSR]/σ_c² per N ─────────────────────────────
    let sigma_ship: f64 = {
        let v: Vec<f64> = corners
            .iter()
            .filter(|c| (c.quad_decimate - 2.0).abs() < 1e-9)
            .flat_map(|c| [c.dx, c.dy])
            .collect();
        std_dev(&v)
    };
    // Robust σ_c: MAD/0.6745. With this kurtosis the sample sd estimates the outliers, not
    // the bulk.
    let sigma_robust: f64 = {
        let mut v: Vec<f64> = corners
            .iter()
            .filter(|c| (c.quad_decimate - 2.0).abs() < 1e-9)
            .flat_map(|c| [c.dx, c.dy])
            .collect();
        let med = percentile(&mut v, 0.5);
        let mut abs_dev: Vec<f64> = v.iter().map(|x| (x - med).abs()).collect();
        percentile(&mut abs_dev, 0.5) / 0.6745
    };
    println!(
        "\nσ_c (shipping config): sample sd {sigma_ship:.4} px, robust (MAD/0.6745) \
         {sigma_robust:.4} px"
    );
    // σ_c consistency: residuals against declared truth have expectation σ_c²·2N with no
    // estimator involved. A ratio near 1 means σ_c is sound, so the ν_eff numbers below speak
    // about the estimator.
    {
        let ratios: Vec<f64> = fits
            .iter()
            .filter(|r| (r.quad_decimate - 2.0).abs() < 1e-9 && r.n_points_truth > 0)
            .map(|r| {
                r.ssr_truth_px2
                    / (sigma_ship * sigma_ship * 2.0 * r.n_points_truth as f64)
            })
            .collect();
        let mut sorted = ratios.clone();
        println!(
            "\nσ_c consistency: E[SSR_truth]/(σ_c²·2N) = {:.3} (median {:.3}, n={}); \
             1.0 = σ_c estimated correctly",
            mean(&ratios),
            percentile(&mut sorted, 0.5),
            ratios.len(),
        );
    }

    println!(
        "\nν_eff, SSR against the fitted pose (σ_c = {sigma_ship:.4} px sample, \
         {sigma_robust:.4} px robust):\n  \
           N  2N-8  2N-6   E[SSR]/σ²   med SSR/σ²   E[SSR]/σ²_rob   med SSR/σ²_rob     n"
    );
    let mut n_values: Vec<usize> = fits
        .iter()
        .filter(|r| (r.quad_decimate - 2.0).abs() < 1e-9)
        .map(|r| r.n_points)
        .collect();
    n_values.sort_unstable();
    n_values.dedup();
    for n in n_values {
        let mut v: Vec<f64> = fits
            .iter()
            .filter(|r| (r.quad_decimate - 2.0).abs() < 1e-9 && r.n_points == n)
            .map(|r| r.ssr_px2 / (sigma_ship * sigma_ship))
            .collect();
        if v.len() < 16 {
            continue;
        }
        let mut v_rob: Vec<f64> = v
            .iter()
            .map(|x| x * (sigma_ship * sigma_ship) / (sigma_robust * sigma_robust))
            .collect();
        let m = mean(&v);
        let m_rob = mean(&v_rob);
        let med = percentile(&mut v, 0.5);
        let med_rob = percentile(&mut v_rob, 0.5);
        println!(
            "  {n:>3}  {:>4}  {:>4}  {m:>10.2}  {med:>11.2}  {m_rob:>14.2}  {med_rob:>14.2}  {:>4}",
            2 * n as i64 - 8,
            2 * n as i64 - 6,
            v.len()
        );
    }
}
