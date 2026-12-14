//! Degeneracy tier: partial marker visibility, the regime a reprojection gate polices.
//!
//! The characterization tier renders only fully visible 4/8/16 markers; all 87 480
//! samples have `reproj_err_px <= 1.9` and gaze error <= 0.14 deg, so it says
//! nothing about a rejection threshold. This tier renders one tag, two tags, and
//! three near-collinear tags at oblique angles.
//!
//! Each row pairs `reproj_err_px` with the error it should predict, against truth:
//! - `tvec_err_mm`: recovered vs declared surface translation.
//! - `rot_err_deg`: geodesic angle between recovered and declared rotation.
//! - `gaze_err_deg`: visual angle between declared and recovered gaze point, both
//!   mapped through the ground-truth pose (as in the characterization tier).
//!
//! `ProjectionStage` is driven directly, not via `live::spawn`: the gaze path is
//! `update_spatial_truth` + `project_gaze`, and the sync form runs the grid in
//! one process.
//!
//! ```bash
//! cargo test --release --test surface_truth -- --ignored degeneracy_probe --nocapture
//! ```
//!
//! Writes `degeneracy.jsonl` to `TIER1_OUT` (default `<workspace>/target/tier1`).

use nalgebra::{Matrix3, Vector3};
use gazedeck_core::clock::DeviceTime;
use std::io::Write as _;
use std::path::PathBuf;

use gazedeck_core::projection::ProjectionStage;
use gazedeck_core::camera::CalibrationData;
use gazedeck_core::device::{DeviceBlueprint, DeviceType, GazeSample};
use gazedeck_core::surface::Surface;
use gazedeck_core::vision::RegistrationStage;

use crate::render;
use crate::scene::Scene;

const DEV_ID: u32 = 7;
const FRAMES_PER_CELL: usize = 5;

/// Marker subsets as tag IDs of the 8-tag A4 layout (`Scene::head_on_with_tags(.., 8)`):
/// 0-3 are corners TL/TR/BR/BL, 4 is the top-edge midpoint. The surface given to
/// `RegistrationStage` always declares all eight; these are occlusion subsets.
const SUBSETS: &[(&str, &[u32])] = &[
    ("1_tag", &[0]),
    ("2_adjacent", &[0, 1]),
    ("2_diagonal", &[0, 2]),
    // Three collinear tags along the top edge: the DLT's classic degenerate case.
    ("3_collinear", &[0, 4, 1]),
    ("3_spread", &[0, 1, 2]),
    ("4_corners", &[0, 1, 2, 3]),
    // Fully visible benign control. It is in the labelled grid because a gate's
    // false-reject cost is paid on this population; far distances shrink tags where
    // good poses still carry large residuals.
    ("8_full", &[0, 1, 2, 3, 4, 5, 6, 7]),
];

/// Camera axis: the gate is in scene-camera pixels, so it must transfer across
/// real cameras. `harness` is the synthetic pinhole (fx 800, 1280x960);
/// `neon_reference` is the Pupil Labs fleet reference (`pupil_api.rs:396`: fx 892.17,
/// fy 891.47, cx 829.79, cy 607.0, 1600x1200). Distortion is zero on both: the
/// undistort round-trip is the sweep tier's subject and would confound the focal comparison.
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
        distortion_model: gazedeck_core::camera::DistortionModel::BrownConrady,
        scene_camera_width_px: w,
        scene_camera_height_px: h,
        rolling_shutter_readout_s: 0.0,
        source: gazedeck_core::camera::CalibrationSource::SpecDefault,
    }
}

const YAW_DEG: [f64; 4] = [0.0, 15.0, 30.0, 45.0];
const PITCH_DEG: [f64; 3] = [0.0, 15.0, 30.0];
const ROLL_DEG: [f64; 2] = [0.0, 15.0];
/// Neon's usable desktop-to-wall range. At 1600 mm tags shrink and residuals on
/// correct poses grow; a threshold calibrated only at 800 mm never measured that false-reject cost.
const DISTANCE_MM: [f64; 5] = [400.0, 600.0, 800.0, 1200.0, 1600.0];
const NOISE_SIGMA: [f32; 3] = [1.0, 5.0, 20.0];
const GAZE_UV: [(f64, f64); 2] = [(0.5, 0.5), (0.25, 0.75)];

struct Row {
    camera: &'static str,
    subset: &'static str,
    yaw_deg: f64,
    pitch_deg: f64,
    roll_deg: f64,
    distance_mm: f64,
    noise_sigma: f32,
    gaze_u: f64,
    gaze_v: f64,
    frame: usize,
    n_tags_detected: usize,
    reg_ok: bool,
    reproj_err_px: Option<f64>,
    tvec_err_mm: Option<f64>,
    rot_err_deg: Option<f64>,
    gaze_err_deg: Option<f64>,
}

impl Row {
    fn to_json(&self) -> String {
        let opt = |v: Option<f64>| match v {
            Some(x) if x.is_finite() => format!("{x:.6}"),
            _ => "null".to_string(),
        };
        format!(
            "{{\"camera\":\"{}\",\"subset\":\"{}\",\"yaw_deg\":{},\"pitch_deg\":{},\"roll_deg\":{},\
             \"distance_mm\":{},\"noise_sigma\":{},\"gaze_u\":{},\"gaze_v\":{},\
             \"frame\":{},\"n_tags_detected\":{},\"reg_ok\":{},\"reproj_err_px\":{},\
             \"tvec_err_mm\":{},\"rot_err_deg\":{},\"gaze_err_deg\":{}}}",
            self.camera,
            self.subset,
            self.yaw_deg,
            self.pitch_deg,
            self.roll_deg,
            self.distance_mm,
            self.noise_sigma,
            self.gaze_u,
            self.gaze_v,
            self.frame,
            self.n_tags_detected,
            self.reg_ok,
            opt(self.reproj_err_px),
            opt(self.tvec_err_mm),
            opt(self.rot_err_deg),
            opt(self.gaze_err_deg),
        )
    }
}

// -- geometry helpers (independent of the code under test) --

fn rot_x(a: f64) -> Matrix3<f64> {
    let (s, c) = (a.sin(), a.cos());
    Matrix3::new(1.0, 0.0, 0.0, 0.0, c, -s, 0.0, s, c)
}

fn rot_y(a: f64) -> Matrix3<f64> {
    let (s, c) = (a.sin(), a.cos());
    Matrix3::new(c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c)
}

fn rot_z(a: f64) -> Matrix3<f64> {
    let (s, c) = (a.sin(), a.cos());
    Matrix3::new(c, -s, 0.0, s, c, 0.0, 0.0, 0.0, 1.0)
}

/// `R = R_y(yaw) · R_x(pitch) · R_z(roll)`, the characterization tier order.
fn rot_from_ypr(yaw_deg: f64, pitch_deg: f64, roll_deg: f64) -> Matrix3<f64> {
    rot_y(yaw_deg.to_radians()) * rot_x(pitch_deg.to_radians()) * rot_z(roll_deg.to_radians())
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

fn rodrigues_to_rot(rvec: &Vector3<f64>) -> Matrix3<f64> {
    let theta = rvec.norm();
    if theta < 1e-12 {
        return Matrix3::identity();
    }
    let k = rvec / theta;
    let kx = Matrix3::new(0.0, -k[2], k[1], k[2], 0.0, -k[0], -k[1], k[0], 0.0);
    Matrix3::identity() + theta.sin() * kx + (1.0 - theta.cos()) * (kx * kx)
}

/// Geodesic angle between two rotations, in degrees.
fn rot_err_deg(a: &Matrix3<f64>, b: &Matrix3<f64>) -> f64 {
    let d = a.transpose() * b;
    (((d.trace() - 1.0) / 2.0).clamp(-1.0, 1.0)).acos().to_degrees()
}

/// Visual angle between declared and recovered surface point, both through the ground-truth pose.
fn gaze_err_deg(
    r_gt: &Matrix3<f64>,
    t_gt: &Vector3<f64>,
    truth_mm: (f64, f64),
    recovered_mm: (f64, f64),
) -> f64 {
    let a = r_gt * Vector3::new(truth_mm.0, truth_mm.1, 0.0) + t_gt;
    let b = r_gt * Vector3::new(recovered_mm.0, recovered_mm.1, 0.0) + t_gt;
    let cos = (a.dot(&b) / (a.norm() * b.norm())).clamp(-1.0, 1.0);
    cos.acos().to_degrees()
}

fn frame_seed(base: u64, frame: usize) -> u64 {
    base.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(frame as u64 + 1)
}

fn blueprint(calib: &CalibrationData) -> DeviceBlueprint {
    DeviceBlueprint {
        device_type: DeviceType::Neon,
        device_id_numeric: DEV_ID,
        device_id_hardware: "synthetic".into(),
        name: "degeneracy".into(),
        label: "degeneracy".into(),
        address: "127.0.0.1".into(),
        port: 0,
        calibration: calib.clone(),
        configured_gaze_hz: None,
        calibration_miss: None,
        camera_unit_id: None,
        attached_unit_id: None,
    }
}

/// A scene drawing only `visible` tags at the caller's pose. The `RegistrationStage`
/// keeps the full 8-tag layout.
fn subset_scene(base: &Scene, visible: &[u32]) -> Scene {
    let mut surface: Surface = base.surface.clone();
    surface.tag_layouts.retain(|id, _| visible.contains(id));
    Scene {
        intrinsics: base.intrinsics.clone(),
        surface,
        rvec: base.rvec,
        tvec: base.tvec,
        gaze_uv: base.gaze_uv,
        noise_sigma: base.noise_sigma,
        rng_seed: base.rng_seed,
    }
}

// -- the probe --

pub fn out_dir() -> PathBuf {
    std::env::var("TIER1_OUT").map_or_else(
        |_| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("target")
                .join("tier1")
        },
        PathBuf::from,
    )
}

/// One grid point. A flat list: the grid has eight axes, too deep to nest.
struct CellSpec {
    camera: usize,
    subset: usize,
    distance_mm: f64,
    gaze_uv: (f64, f64),
    yaw: f64,
    pitch: f64,
    roll: f64,
    sigma: f32,
}

fn grid(n_cameras: usize) -> Vec<CellSpec> {
    let mut out = Vec::new();
    for camera in 0..n_cameras {
        for subset in 0..SUBSETS.len() {
            for &distance_mm in &DISTANCE_MM {
                for &gaze_uv in &GAZE_UV {
                    for &yaw in &YAW_DEG {
                        for &pitch in &PITCH_DEG {
                            for &roll in &ROLL_DEG {
                                for &sigma in &NOISE_SIGMA {
                                    out.push(CellSpec {
                                        camera,
                                        subset,
                                        distance_mm,
                                        gaze_uv,
                                        yaw,
                                        pitch,
                                        roll,
                                        sigma,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

#[test]
#[ignore = "grid probe; run on demand"]
fn degeneracy_probe() {
    let cameras = cameras();
    let mut rows: Vec<Row> = Vec::new();

    for (cell_idx, spec) in grid(cameras.len()).into_iter().enumerate() {
        let (camera_name, calib) = &cameras[spec.camera];
        let (subset_name, visible) = SUBSETS[spec.subset];

        let mut base = Scene::head_on_with_tags(spec.distance_mm, spec.gaze_uv, 8);
        base.intrinsics = calib.clone();
        let r_gt = rot_from_ypr(spec.yaw, spec.pitch, spec.roll);
        base.rvec = rot_to_rodrigues(&r_gt);

        let render_scene = subset_scene(&base, visible);
        let rendered = render::scene(&render_scene);

        let mut worker = RegistrationStage::new(&base.intrinsics, base.surface.clone(), gazedeck_core::vision::DetectionConfig::default());
        let truth_mm = base.gaze_surface_mm();
        let mut frame_buf = vec![0u8; rendered.image.len()];

        for frame in 0..FRAMES_PER_CELL {
            frame_buf.copy_from_slice(&rendered.image);
            render::apply_noise(&mut frame_buf, spec.sigma, frame_seed(cell_idx as u64, frame));

            let pkt = worker.process_frame(
                &frame_buf,
                rendered.width as u32,
                rendered.height as u32,
                DeviceTime(1.0),
                DEV_ID,
                Some(frame as u64),
            ).remove(0);

            let reg_ok = pkt.rvec.is_some() && pkt.tvec.is_some();
            let reproj = pkt.reprojection_error_px;
            let n_tags = pkt.detected_tags.len();
            let (tvec_err, rot_err) = match (pkt.rvec, pkt.tvec) {
                (Some(rv), Some(tv)) => (
                    Some((tv - base.tvec).norm()),
                    Some(rot_err_deg(&r_gt, &rodrigues_to_rot(&rv))),
                ),
                _ => (None, None),
            };

            // Fresh engine per frame: each pose must stand without a prior anchor. Both the
            // residual gate and the count rule are disabled: this tier characterises the
            // solver output the gate threshold is set from, and the count rule would
            // silence the single-tag regime this tier exists for.
            let mut projection = ProjectionStage::new(&blueprint(&base.intrinsics))
                .expect("valid calibration")
                .with_max_reproj_error_px(f64::INFINITY)
                .with_min_pose_tags(0);
            projection.update_spatial_truth(&pkt);
            let gaze = GazeSample {
                lens_refused: false,
                device_id_numeric: DEV_ID,
                timestamp: DeviceTime(1.020),
                x: rendered.gaze_pixel.0,
                y: rendered.gaze_pixel.1,
                valid: Some(true),
                source_seq: Some(frame as u64),
                raw_x_norm: 0.5,
                raw_y_norm: 0.5,
                eye: gazedeck_core::device::EyeState::default(),
                host_ingress: Some(std::time::Instant::now()),
            };
            let gaze_err = projection
                .project_gaze(&gaze)
                .ok()
                .map(|p| gaze_err_deg(&r_gt, &base.tvec, truth_mm, (p.x_mm, p.y_mm)));

            rows.push(Row {
                camera: camera_name,
                subset: subset_name,
                yaw_deg: spec.yaw,
                pitch_deg: spec.pitch,
                roll_deg: spec.roll,
                distance_mm: spec.distance_mm,
                noise_sigma: spec.sigma,
                gaze_u: spec.gaze_uv.0,
                gaze_v: spec.gaze_uv.1,
                frame,
                n_tags_detected: n_tags,
                reg_ok,
                reproj_err_px: reproj,
                tvec_err_mm: tvec_err,
                rot_err_deg: rot_err,
                gaze_err_deg: gaze_err,
            });
        }
    }

    let dir = out_dir();
    std::fs::create_dir_all(&dir).expect("create out dir");
    let path = dir.join("degeneracy.jsonl");
    let mut f = std::fs::File::create(&path).expect("create jsonl");
    for r in &rows {
        writeln!(f, "{}", r.to_json()).expect("write row");
    }
    println!("wrote {} rows to {}", rows.len(), path.display());

    // Headline: registration rate and the two distributions per camera x subset. The
    // camera split tests the unit argument: a pixel gate holds only if residuals are
    // set by corner precision, not focal length.
    for (camera_name, _) in &cameras {
        println!("\n── {camera_name} ──");
        for &(name, _) in SUBSETS {
            let sub: Vec<&Row> = rows
                .iter()
                .filter(|r| r.subset == name && r.camera == *camera_name)
                .collect();
            let reg: Vec<&&Row> = sub.iter().filter(|r| r.reg_ok).collect();
            let mut reproj: Vec<f64> = reg.iter().filter_map(|r| r.reproj_err_px).collect();
            let mut gaze: Vec<f64> = reg.iter().filter_map(|r| r.gaze_err_deg).collect();
            reproj.sort_by(f64::total_cmp);
            gaze.sort_by(f64::total_cmp);
            let p = |v: &[f64], q: f64| -> f64 {
                if v.is_empty() {
                    f64::NAN
                } else {
                    v[((q * v.len() as f64) as usize).min(v.len() - 1)]
                }
            };
            println!(
                "{name:<12} n={:<5} reg={:<5} reproj p50 {:>7.3} p95 {:>7.3} max {:>8.3} | \
                 gaze_deg p50 {:>7.3} p95 {:>8.3} max {:>9.3}",
                sub.len(),
                reg.len(),
                p(&reproj, 0.5),
                p(&reproj, 0.95),
                reproj.last().copied().unwrap_or(f64::NAN),
                p(&gaze, 0.5),
                p(&gaze, 0.95),
                gaze.last().copied().unwrap_or(f64::NAN),
            );
        }
    }

    // Shipping gate operating point: cost (fine poses rejected) vs gain (poses worse
    // than the tracker's 0.5 deg noise floor caught). Only >= 2 tags; the single-tag
    // case is out of a residual gate's reach (`projection::MAX_REPROJ_ERROR_PX`).
    const GOOD_DEG: f64 = 0.5;
    println!(
        "\n── shipping policy: ≥{} tags AND residual ≤ {:.1} px ──",
        gazedeck_core::projection::MIN_POSE_TAGS,
        gazedeck_core::projection::MAX_REPROJ_ERROR_PX
    );
    for (camera_name, calib) in &cameras {
        let multi: Vec<&Row> = rows
            .iter()
            .filter(|r| {
                r.camera == *camera_name
                    && r.n_tags_detected >= gazedeck_core::projection::MIN_POSE_TAGS
                    && r.reg_ok
                    && r.gaze_err_deg.is_some()
            })
            .collect();
        let (mut fine, mut bad) = (0usize, 0usize);
        let (mut false_rejects, mut caught) = (0usize, 0usize);
        let mut worst_surviving: f64 = 0.0;
        let mut worst_ungated: f64 = 0.0;
        for r in &multi {
            let err = r.gaze_err_deg.unwrap_or(f64::INFINITY);
            let rejected = !r
                .reproj_err_px
                .is_some_and(|e| e <= gazedeck_core::projection::MAX_REPROJ_ERROR_PX);
            if err <= GOOD_DEG {
                fine += 1;
                false_rejects += usize::from(rejected);
            } else {
                bad += 1;
                caught += usize::from(rejected);
            }
            worst_ungated = worst_ungated.max(err);
            if !rejected {
                worst_surviving = worst_surviving.max(err);
            }
        }
        // Gate in visual angle on this camera: atan(px / fx).
        let fx = calib.camera_matrix[(0, 0)];
        // Single-tag removal, separate: those poses skip the residual gate, so folding
        // them in would credit the threshold with the count rule's work.
        let single: Vec<&Row> = rows
            .iter()
            .filter(|r| r.camera == *camera_name && r.n_tags_detected == 1 && r.reg_ok)
            .collect();
        let single_bad = single
            .iter()
            .filter(|r| r.gaze_err_deg.is_some_and(|e| e > GOOD_DEG))
            .count();
        println!(
            "{camera_name:<15} single-tag refused by count rule: {}/{} of them bad ({:.1}%)",
            single_bad,
            single.len(),
            100.0 * single_bad as f64 / single.len() as f64,
        );
        println!(
            "{camera_name:<15} fx={fx:7.2} ({:.0}×{:.0}) = {:.3}° | n={} \
             false rejects {}/{} ({:.2}%), caught {}/{} ({:.2}%), \
             worst surviving {:.3}° (ungated {:.3}°)",
            f64::from(calib.scene_camera_width_px),
            f64::from(calib.scene_camera_height_px),
            (gazedeck_core::projection::MAX_REPROJ_ERROR_PX / fx).atan().to_degrees(),
            multi.len(),
            false_rejects,
            fine,
            100.0 * false_rejects as f64 / fine as f64,
            caught,
            bad,
            100.0 * caught as f64 / bad as f64,
            worst_surviving,
            worst_ungated,
        );
    }
}
