//! CI smoke gate: one head-on scene, centre gaze.
//!
//! Renders the scene, runs the real `RegistrationStage` (`AprilTag` → undistort → `PnP`), pushes that plus a synthetic gaze packet (at the rendered gaze pixel) through `live::spawn`, and reads the recovered surface gaze from the broadcast sink.
//!
//! Asserts:
//!   - `PnP` found a tag and a non-`None` pose.
//!   - Pose translation matches `scene.tvec` within 2 mm.
//!   - Gaze UV matches `scene.gaze_uv` within 0.01 (≈ 3 mm on A4, above the `AprilTag` subpixel floor).
//!
//! A failure means a coordinate-convention disagreement in the chain. Suspect the renderer; never modify `projection/` or `pnp.rs` to pass.

use std::sync::Arc;
use gazedeck_core::clock::DeviceTime;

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

#[tokio::test]
async fn head_on_centre_gaze_recovers_within_tolerance() {
    let scene = Scene::head_on(500.0, (0.5, 0.5));
    assert_eq!(scene.gaze_uv, (0.5, 0.5));

    // 1. Render.
    let r = render::scene(&scene);

    // 2. Run the real vision stack: detect → undistort → PnP.
    let mut worker = RegistrationStage::new(&scene.intrinsics, scene.surface.clone(), gazedeck_core::vision::DetectionConfig::default());
    let video_pkt = worker.process_frame(
        &r.image,
        r.width as u32,
        r.height as u32,
        DeviceTime(1.0), // arbitrary device-Unix timestamp
        DEV_ID,
        Some(0),
    ).remove(0);

    assert!(
        !video_pkt.detected_tags.is_empty(),
        "AprilTag detector found zero tags in the rendered scene; either \
         the renderer's tag rasterisation is wrong, or the tag IDs in \
         Scene::head_on() are not in the detector's family"
    );
    assert!(
        video_pkt.rvec.is_some() && video_pkt.tvec.is_some(),
        "PnP failed to recover pose from {} detected tag(s)",
        video_pkt.detected_tags.len()
    );

    let recovered_tvec = video_pkt.tvec.unwrap();
    let tvec_err = (recovered_tvec - scene.tvec).norm();
    assert!(
        tvec_err < 2.0,
        "pose translation error {tvec_err:.3} mm exceeds 2 mm tolerance \
         (recovered {recovered_tvec:?}, declared {:?})",
        scene.tvec
    );

    // 3. Drive the headless pipeline with one video + one gaze packet, read
    //    the broadcast sink for the recovered surface-normalised gaze.
    let recovered_uv = drive_pipeline(&scene, video_pkt, r.gaze_pixel).await;

    let du = (recovered_uv.0 - scene.gaze_uv.0).abs();
    let dv = (recovered_uv.1 - scene.gaze_uv.1).abs();
    assert!(
        du < 0.01 && dv < 0.01,
        "recovered gaze UV ({:.5}, {:.5}) differs from declared ({:.3}, {:.3}) \
         by ({du:.5}, {dv:.5}); tolerance is 0.01",
        recovered_uv.0,
        recovered_uv.1,
        scene.gaze_uv.0,
        scene.gaze_uv.1,
    );
}

/// Spawns `live::spawn`, pushes video + gaze, returns the recovered surface-normalised gaze from the broadcast channel.
async fn drive_pipeline(
    scene: &Scene,
    video_pkt: SceneRegistration,
    gaze_pixel: (f64, f64),
) -> (f64, f64) {
    let blueprint = DeviceBlueprint {
        device_type: DeviceType::Neon,
        device_id_numeric: DEV_ID,
        device_id_hardware: "synthetic".into(),
        name: "synthetic-head-on".into(),
        label: "synthetic-head-on".into(),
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

    // Video first so update_spatial_truth runs before the gaze arrives; otherwise project_gaze has no pose.
    v_tx.send(vec![video_pkt]).await.expect("send video");
    // Let the video loop consume the packet first. It drains all available frames per cycle, so one yield suffices.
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

    // Read the broadcast packet the gaze task emits.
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

    // Tear down.
    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;

    (x_norm, y_norm)
}
