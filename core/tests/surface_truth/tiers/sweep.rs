//! Sweep tier: parametric cells inside the realistic head-pose envelope.
//!
//! Catches geometry-recovery regressions the head-on smoke cell cannot reach. Each cell declares pose + gaze, the renderer makes pixels, the real `RegistrationStage` (`AprilTag` → undistort → `PnP`) plus `live::spawn` recovers the geometry, and recovery must be within the per-cell tolerance.
//!
//! ## Envelope
//!
//! Seated/standing Neon use:
//!
//! - distance: 40–120 cm (most cells 80 cm, Neon's desktop range)
//! - yaw:     ±20°
//! - roll:    ±10°
//! - one stretch cell each at yaw ±45° and roll ±20° for edge-of-usability failures
//!
//! Pitch is not swept (symmetric to yaw under the optics); the characterization tier covers it.
//!
//! ## Tolerances
//!
//! From the noise floors:
//!
//! - Eye-tracker angular noise floor ~0.5° (≈ 7 mm on A4 at 80 cm, 0.024 of A4 width). With `noise_sigma = 0` the residual is the `AprilTag` subpixel corner limit (~0.1–0.5 px) amplified by `PnP` at oblique angles, not eye-tracker noise. Tolerances sit below the eye-tracker floor and above the `AprilTag` floor.
//! - Realistic cells: UV ≤ 0.005 (≈ 1.5 mm on A4 width), `tvec_err` ≤ max(2 mm, 0.6% · distance).
//! - Stretch cells (|yaw| ≥ 40° or |roll| ≥ 15°): UV ≤ 0.008, `tvec_err` ≤ max(3 mm, 1% · distance). `PnP` amplification grows roughly as 1/cos(view-angle).
//!
//! With `pnp`'s bounded refinement every cell clears UV 0.003.
//! **The pose bounds stay loose, and that asymmetry is the finding:** at 0.1% · distance four cells fail on depth alone (worst 7.07 mm at 1200 mm = 0.59%), none on UV. Plane depth is weakly observable, but a depth error slides the plane along the viewing ray, which is nearly where the gaze ray intersects it, so the surface coordinate barely moves. A tighter pose bound would test the renderer's geometry, not usable accuracy.
//!
//! If a cell fails, suspect the renderer first (see smoke.rs). Never modify projection/pnp/undistort to make a cell pass.

use std::sync::Arc;
use gazedeck_core::clock::DeviceTime;

use nalgebra::{Matrix3, Vector3};
use parking_lot::{Mutex, RwLock};
use tokio::sync::mpsc;

use gazedeck_core::projection::ProjectionStage;
use gazedeck_core::live::{self, DeviceLiveState, LiveInputs, LiveSinks};
use gazedeck_core::device::{DeviceBlueprint, DeviceType, GazeSample};
use gazedeck_core::vision::SceneRegistration;
use gazedeck_core::vision::RegistrationStage;

use crate::render;
use crate::scene::Scene;

const DEV_ID: u32 = 7;

/// One sweep cell. `Cell::realistic` or `Cell::stretch` lock the tolerance to the envelope policy above.
struct Cell {
    name: &'static str,
    distance_mm: f64,
    yaw_deg: f64,
    roll_deg: f64,
    gaze_uv: (f64, f64),
    /// Rational Brown-Conrady [k1, k2, p1, p2, k3, k4, k5, k6] applied in rendering (the full Neon model). `lens.rs` inverts it before `PnP`; recovery must still match within tolerance.
    distortion: [f64; 8],
    pose_tol_mm: f64,
    uv_tol: f64,
}

impl Cell {
    fn realistic(
        name: &'static str,
        distance_mm: f64,
        yaw_deg: f64,
        roll_deg: f64,
        gaze_uv: (f64, f64),
    ) -> Self {
        Self {
            name,
            distance_mm,
            yaw_deg,
            roll_deg,
            gaze_uv,
            distortion: [0.0; 8],
            pose_tol_mm: 2.0_f64.max(0.006 * distance_mm),
            uv_tol: 0.005,
        }
    }

    fn stretch(
        name: &'static str,
        distance_mm: f64,
        yaw_deg: f64,
        roll_deg: f64,
        gaze_uv: (f64, f64),
    ) -> Self {
        Self {
            name,
            distance_mm,
            yaw_deg,
            roll_deg,
            gaze_uv,
            distortion: [0.0; 8],
            pose_tol_mm: 3.0_f64.max(0.01 * distance_mm),
            uv_tol: 0.008,
        }
    }

    /// Put a real lens on the cell and relax the UV bound to 0.010.
    ///
    /// Not a concession: it isolates another error source. Pinhole cells clear 0.003 UV; rational-lens cells sit at 0.007–0.009, which is the distortion round-trip, not pose recovery. Forward and inverse are independent implementations on purpose, so bounded disagreement is the contract, not exact agreement.
    fn with_distortion(mut self, dist: [f64; 8]) -> Self {
        self.distortion = dist;
        self.uv_tol = self.uv_tol.max(0.010);
        self
    }

    fn to_scene(&self) -> Scene {
        let mut s = Scene::head_on(self.distance_mm, self.gaze_uv);
        s.rvec = rvec_from_yaw_roll(self.yaw_deg, self.roll_deg);
        // Distortion lives on the intrinsics: 8 slots, as OpenCV and the Neon publish.
        s.intrinsics.distortion_coefficients = self.distortion.to_vec();
        s
    }
}

/// Rodrigues vector from yaw (about +Y) and roll (about +Z) in degrees. R = `R_y(yaw)` · `R_z(roll)`.
fn rvec_from_yaw_roll(yaw_deg: f64, roll_deg: f64) -> Vector3<f64> {
    if yaw_deg == 0.0 && roll_deg == 0.0 {
        return Vector3::zeros();
    }
    let yaw = yaw_deg.to_radians();
    let roll = roll_deg.to_radians();
    let r = rot_y(yaw) * rot_z(roll);
    rot_to_rodrigues(&r)
}

fn rot_y(a: f64) -> Matrix3<f64> {
    let (s, c) = (a.sin(), a.cos());
    Matrix3::new(
         c, 0.0,  s,
        0.0, 1.0, 0.0,
        -s, 0.0,  c,
    )
}

fn rot_z(a: f64) -> Matrix3<f64> {
    let (s, c) = (a.sin(), a.cos());
    Matrix3::new(
         c,  -s, 0.0,
         s,   c, 0.0,
        0.0, 0.0, 1.0,
    )
}

/// Rotation matrix → Rodrigues vector (axis-angle). Separate from `vision::pnp::rot_to_rodrigues` to keep the renderer independent.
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

fn all_cells() -> Vec<Cell> {
    vec![
        // Distance sweep, head-on.
        Cell::realistic("dist_400_head_on",  400.0, 0.0,   0.0,  (0.5, 0.5)),
        Cell::realistic("dist_800_head_on",  800.0, 0.0,   0.0,  (0.5, 0.5)),
        Cell::realistic("dist_1200_head_on", 1200.0, 0.0,  0.0,  (0.5, 0.5)),
        // Yaw sweep at 800 mm.
        Cell::realistic("yaw_+20_dist_800",  800.0,  20.0, 0.0,  (0.5, 0.5)),
        Cell::realistic("yaw_-20_dist_800",  800.0, -20.0, 0.0,  (0.5, 0.5)),
        Cell::realistic("yaw_+10_dist_800",  800.0,  10.0, 0.0,  (0.5, 0.5)),
        // Roll sweep at 800 mm.
        Cell::realistic("roll_+10_dist_800", 800.0,  0.0,  10.0, (0.5, 0.5)),
        Cell::realistic("roll_-10_dist_800", 800.0,  0.0, -10.0, (0.5, 0.5)),
        // Combined moderate yaw + roll.
        Cell::realistic("yaw_+15_roll_+5_dist_800", 800.0, 15.0, 5.0, (0.5, 0.5)),
        // Off-centre gaze, head-on: surface-UV recovery where coordinate sign bugs land.
        Cell::realistic("off_centre_gaze_head_on", 800.0, 0.0, 0.0, (0.25, 0.7)),
        // Off-centre gaze with yaw, combined error path.
        Cell::realistic("off_centre_gaze_yaw_+20", 800.0, 20.0, 0.0, (0.75, 0.4)),
        // Mild barrel distortion (Neon-ish k1) head-on: the iterative undistort must invert the renderer's model.
        Cell::realistic("brown_conrady_k1_-0.05_head_on", 800.0, 0.0, 0.0, (0.5, 0.5))
            .with_distortion([-0.05, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        // The real Neon lens: all eight coefficients. Reading only five moves the frame edge by pixels and skews poses from off-centre tags.
        Cell::realistic("neon_rational_lens_head_on", 800.0, 0.0, 0.0, (0.5, 0.5))
            .with_distortion(crate::scene::NEON_DISTORTION),
        Cell::realistic("neon_rational_lens_yaw_+20", 800.0, 20.0, 0.0, (0.5, 0.5))
            .with_distortion(crate::scene::NEON_DISTORTION),
        // Off-centre gaze on the real lens: tag corners sit where the rational term is largest, the regime the truncated model got wrong.
        Cell::realistic("neon_rational_lens_off_centre_gaze", 800.0, 0.0, 0.0, (0.2, 0.75))
            .with_distortion(crate::scene::NEON_DISTORTION),
        // Stretch envelope: edge-of-usability geometry.
        Cell::stretch("stretch_yaw_+45_dist_1000", 1000.0, 45.0, 0.0, (0.5, 0.5)),
        Cell::stretch("stretch_roll_+20_dist_800", 800.0,   0.0, 20.0, (0.5, 0.5)),
    ]
}

#[tokio::test]
async fn envelope_cells_recover_within_tolerance() {
    let cells = all_cells();
    let mut failures: Vec<String> = Vec::new();

    for cell in &cells {
        let scene = cell.to_scene();
        let rendered = render::scene(&scene);

        // Real vision stack.
        let mut worker = RegistrationStage::new(&scene.intrinsics, scene.surface.clone(), gazedeck_core::vision::DetectionConfig::default());
        let video_pkt = worker.process_frame(
            &rendered.image,
            rendered.width as u32,
            rendered.height as u32,
            DeviceTime(1.0),
            DEV_ID,
            Some(0),
        ).remove(0);

        if video_pkt.detected_tags.is_empty() {
            failures.push(format!(
                "[{}] AprilTag detector found zero tags",
                cell.name
            ));
            continue;
        }
        let (Some(rvec), Some(tvec)) = (video_pkt.rvec, video_pkt.tvec) else {
            failures.push(format!(
                "[{}] PnP returned no pose from {} detection(s)",
                cell.name,
                video_pkt.detected_tags.len()
            ));
            continue;
        };

        // The residual gate must be free inside the realistic envelope: a cell that recovers the declared geometry yet trips the gate would mean live projection silently stops on good geometry. Measured ceiling over 87 480 characterization samples is 1.9 px against a 5 px gate; this asserts the margin.
        let residual = video_pkt.reprojection_error_px;
        match residual {
            Some(e) if e <= gazedeck_core::projection::MAX_REPROJ_ERROR_PX => {}
            other => failures.push(format!(
                "[{}] reprojection residual {:?} would be rejected by the \
                 {} px projection gate on a cell inside the realistic envelope",
                cell.name, other, gazedeck_core::projection::MAX_REPROJ_ERROR_PX
            )),
        }

        let tvec_err = (tvec - scene.tvec).norm();
        if tvec_err > cell.pose_tol_mm {
            failures.push(format!(
                "[{}] pose tvec error {:.3} mm > {:.3} mm tol \
                 (declared {:?}, recovered {:?}, rvec_recovered {:?})",
                cell.name, tvec_err, cell.pose_tol_mm, scene.tvec, tvec, rvec
            ));
            continue;
        }

        let recovered_uv = drive_pipeline(&scene, video_pkt, rendered.gaze_pixel).await;
        let du = (recovered_uv.0 - scene.gaze_uv.0).abs();
        let dv = (recovered_uv.1 - scene.gaze_uv.1).abs();
        if du > cell.uv_tol || dv > cell.uv_tol {
            failures.push(format!(
                "[{}] gaze UV ({:.5}, {:.5}) vs declared ({:.3}, {:.3}); \
                 err ({:.5}, {:.5}) > tol {:.4}",
                cell.name,
                recovered_uv.0,
                recovered_uv.1,
                scene.gaze_uv.0,
                scene.gaze_uv.1,
                du,
                dv,
                cell.uv_tol,
            ));
        }
    }

    assert!(failures.is_empty(), 
        "{}/{} sweep cells failed:\n  - {}",
        failures.len(),
        cells.len(),
        failures.join("\n  - "),
    )
}

/// Spawns `live::spawn`, pushes video + gaze, returns the recovered surface-normalised gaze from the broadcast channel. Duplicated from `tiers::smoke::drive_pipeline` because the tiers will diverge (e.g. batched gaze packets).
async fn drive_pipeline(
    scene: &Scene,
    video_pkt: SceneRegistration,
    gaze_pixel: (f64, f64),
) -> (f64, f64) {
    let blueprint = DeviceBlueprint {
        device_type: DeviceType::Neon,
        device_id_numeric: DEV_ID,
        device_id_hardware: "synthetic".into(),
        name: "synthetic-sweep".into(),
        label: "synthetic-sweep".into(),
        address: "127.0.0.1".into(),
        port: 0,
        calibration: scene.intrinsics.clone(),
        configured_gaze_hz: None,
        calibration_miss: None,
        camera_unit_id: None,
        attached_unit_id: None,
    };
    let projection = Arc::new(RwLock::new(ProjectionStage::new(&blueprint).expect("valid calibration")));
    let live_state = Arc::new(Mutex::new(DeviceLiveState::default()));

    let (g_tx, g_rx) = gazedeck_core::device::gaze_queue_with_capacity(8);
    let (v_tx, v_rx) = mpsc::channel::<Vec<SceneRegistration>>(8);
    let (bcast_tx, mut bcast_rx) =
        mpsc::channel::<gazedeck_core::egress::broadcaster::Outbound>(8);

    let mut handle = live::spawn(
        DEV_ID,
        blueprint.label.clone(),
        scene.surface.clone().into(),
        LiveInputs {
            gaze_rx: g_rx,
            video_rx: v_rx,
            device_stop: None,
        },
        projection,
        LiveSinks {
            broadcast: gazedeck_core::current::current(Some(bcast_tx)),
            metrics_tx: None,
            evidence: gazedeck_core::current::current(None),
            live_state,
            bins: gazedeck_core::live::telemetry_bins(),
            probe_offset: Default::default(),
        },
    );

    v_tx.send(vec![video_pkt]).await.expect("send video");
    tokio::task::yield_now().await;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;

    let gaze = GazeSample {
        lens_refused: false,
        device_id_numeric: DEV_ID,
        // Within `projection::MAX_POSE_AGE_SECONDS` (1.0) of the video timestamp, so the staleness gate passes.
        timestamp: DeviceTime(1.020),
        x: gaze_pixel.0,
        y: gaze_pixel.1,
        valid: Some(true),
        source_seq: Some(0),
        raw_x_norm: 0.5,
        raw_y_norm: 0.5,
        eye: gazedeck_core::device::EyeState::default(),
        host_ingress: Some(std::time::Instant::now()),
    };
    g_tx.push(gaze);

    let broadcast = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        bcast_rx.recv(),
    )
    .await
    .expect("pipeline did not broadcast within 500 ms");
    let gazedeck_core::egress::broadcaster::Outbound::Frame(sample) = broadcast.expect("broadcast channel closed") else {
        panic!("a frame, not a hello")
    };
    assert_eq!(sample.device_id(), DEV_ID);
    assert_eq!(sample.records[0].status, 1.0, "projected");
    let (x_norm, y_norm) = (sample.records[0].x_norm, sample.records[0].y_norm);

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;

    (x_norm, y_norm)
}

#[cfg(test)]
mod local_tests {
    use super::*;

    #[test]
    fn rvec_from_yaw_only_lies_on_y_axis() {
        let r = rvec_from_yaw_roll(15.0, 0.0);
        assert!(r.x.abs() < 1e-12);
        assert!(r.z.abs() < 1e-12);
        assert!((r.y - 15.0_f64.to_radians()).abs() < 1e-12);
    }

    #[test]
    fn rvec_from_roll_only_lies_on_z_axis() {
        let r = rvec_from_yaw_roll(0.0, -10.0);
        assert!(r.x.abs() < 1e-12);
        assert!(r.y.abs() < 1e-12);
        assert!((r.z - (-10.0_f64).to_radians()).abs() < 1e-12);
    }

    #[test]
    fn cell_realistic_pose_tol_scales_with_distance() {
        let near = Cell::realistic("n", 500.0, 0.0, 0.0, (0.5, 0.5));
        let far  = Cell::realistic("f", 1200.0, 0.0, 0.0, (0.5, 0.5));
        assert!(near.pose_tol_mm < far.pose_tol_mm);
        assert!((near.pose_tol_mm - 3.0).abs() < 1e-9, "{}", near.pose_tol_mm);
        assert!((far.pose_tol_mm - 7.2).abs() < 1e-9, "{}", far.pose_tol_mm);
    }
}
