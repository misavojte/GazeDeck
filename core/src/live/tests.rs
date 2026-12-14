use super::*;
use crate::device::{gaze_queue_with_capacity, GazeSender};
use crate::camera::CalibrationData;
use crate::device::{DeviceBlueprint, DeviceType};

fn make_blueprint() -> DeviceBlueprint {
    DeviceBlueprint {
        device_type: DeviceType::Neon,
        device_id_numeric: 7,
        device_id_hardware: "TEST".into(),
        name: "test".into(),
        label: "test".into(),
        address: "127.0.0.1".into(),
        port: 0,
        calibration: CalibrationData::identity(),
        configured_gaze_hz: None,
        calibration_miss: None,
        camera_unit_id: None,
        attached_unit_id: None,
    }
}

#[tokio::test]
async fn handle_stop_is_idempotent() {
    let bp = make_blueprint();
    let projection = Arc::new(RwLock::new(ProjectionStage::new(&bp).expect("valid calibration")));
    let live_state = Arc::new(Mutex::new(DeviceLiveState::default()));

    let (g_tx, g_rx) = gaze_queue_with_capacity(1);
    let (v_tx, v_rx) = mpsc::channel(1);

    let mut handle = spawn(
        bp.device_id_numeric,
        bp.label.clone(),
        crate::surface::Surface::default().into(),
        LiveInputs {
            gaze_rx: g_rx,
            video_rx: v_rx,
            device_stop: None,
        },
        projection,
        LiveSinks {
            broadcast: current(None),
            metrics_tx: None,
            evidence: current(None),
            live_state,
            bins: telemetry_bins(),
            probe_offset: Default::default(),
        },
    );

    assert!(!handle.is_stopped());
    handle.stop();
    assert!(handle.is_stopped());
    handle.stop(); // second call is a no-op

    // Production's stop chain: stop_tx, video loop, device_stop, driver drops senders, gaze recv() returns None. Without device_stop drop them here so join_gaze completes.
    drop(g_tx);
    drop(v_tx);
    handle.join().await;
}

// ── Data-loss accounting ──
// Every gaze sample yields exactly one `gazes.jsonl` row, `used_pose_device_ts` keying the pose row used (or `null`), `dropped_by_freshness` separating freshness/lead refusals from no-pose.

use std::path::PathBuf;
use serde_json::Value;
use crate::recording::Recording;
use crate::current::current;
use crate::vision::{DetectedTag, SceneRegistration};
use nalgebra::Vector3;

fn temp_evidence_dir() -> PathBuf {
    std::env::temp_dir().join(format!("gazedeck-pipeline-{}", uuid::Uuid::new_v4()))
}

fn read_jsonl(path: &std::path::Path) -> Vec<Value> {
    use std::io::{BufRead, BufReader};
    let file = std::fs::File::open(path).expect("open file");
    let decoder = zstd::stream::read::Decoder::new(file).expect("open zstd decoder");
    BufReader::new(decoder)
        .lines()
        .map(|l| serde_json::from_str(&l.unwrap()).expect("parse jsonl line"))
        .collect()
}

fn gaze(ts: f64, x: f64, y: f64, src_seq: u64) -> GazeSample {
    GazeSample {
        lens_refused: false,
        device_id_numeric: 7,
        timestamp: DeviceTime(ts),
        x,
        y,
        valid: Some(true),
        source_seq: Some(src_seq),
        raw_x_norm: 0.5,
        raw_y_norm: 0.5,
        eye: crate::device::EyeState::default(),
        host_ingress: Some(std::time::Instant::now()),
    }
}

/// `SceneRegistration` with the head-on identity pose: `tvec = (0, 0, 1000 mm)`, `rvec = 0`; with `CalibrationData::identity()` the optical-axis pixel lands at (0, 0) mm.
fn video_pkt(ts: f64) -> SceneRegistration {
    SceneRegistration {
        surface: 0,
        device_id_numeric: 7,
        timestamp: DeviceTime(ts),
        rvec: Some(Vector3::new(0.0, 0.0, 0.0)),
        tvec: Some(Vector3::new(0.0, 0.0, 1000.0)),
        distance_mm: 1000.0,
        width: 0,
        height: 0,
        detected_tags: std::sync::Arc::from(vec![DetectedTag {
            tag_id: 0,
            corners: [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)],
            center: (0.5, 0.5),
        }]),
        source_seq: Some(0),
        processing_duration_ms: Some(1.0),
        reprojection_error_px: Some(0.1),
        pose_tag_count: 4,
        surface_overlay: None,
        timing: None,
        tracked: false,
        image_motion: None,
        forward_blurred: false,
    }
}

fn failed_video_pkt(ts: f64) -> SceneRegistration {
    SceneRegistration {
        surface: 0,
        device_id_numeric: 7,
        timestamp: DeviceTime(ts),
        rvec: None,
        tvec: None,
        distance_mm: 0.0,
        width: 0,
        height: 0,
        detected_tags: Default::default(),
        source_seq: Some(0),
        processing_duration_ms: Some(1.5),
        reprojection_error_px: None,
        pose_tag_count: 0,
        surface_overlay: None,
        timing: None,
        tracked: false,
        image_motion: None,
        forward_blurred: false,
    }
}

fn spawn_pipeline_with_evidence(
    ev: Arc<Recording>,
) -> (
    LiveHandle,
    GazeSender,
    mpsc::Sender<Vec<SceneRegistration>>,
    PathBuf,
) {
    spawn_pipeline_with_surface(ev, crate::surface::Surface::default())
}

fn spawn_pipeline_with_surface(
    ev: Arc<Recording>,
    surface: crate::surface::Surface,
) -> (
    LiveHandle,
    GazeSender,
    mpsc::Sender<Vec<SceneRegistration>>,
    PathBuf,
) {
    let bp = make_blueprint();
    let projection = Arc::new(RwLock::new(ProjectionStage::new(&bp).expect("valid calibration")));
    let live_state = Arc::new(Mutex::new(DeviceLiveState::default()));

    // The shipping gaze queue, so a burst test claims production capacity.
    let (g_tx, g_rx) = crate::device::gaze_queue::gaze_queue();
    let (v_tx, v_rx) = mpsc::channel(64);
    let session_dir = ev.session_dir.clone();

    let handle = spawn(
        bp.device_id_numeric,
        bp.label.clone(),
        surface.into(),
        LiveInputs {
            gaze_rx: g_rx,
            video_rx: v_rx,
            device_stop: None,
        },
        projection,
        LiveSinks {
            broadcast: current(None),
            metrics_tx: None,
            evidence: current(Some(ev)),
            live_state,
            bins: telemetry_bins(),
            probe_offset: Default::default(),
        },
    );
    (handle, g_tx, v_tx, session_dir)
}

fn test_device_reg() -> Vec<crate::recording::DeviceRegistration> {
    let s = crate::surface::Surface::default();
    vec![crate::recording::DeviceRegistration {
        device_id: 7,
        label: "test".into(),
        device_type: crate::device::DeviceType::Neon,
        hardware_id: "TEST".into(),
        video_ext: "h264".into(),
        video_format: "h264-annex-b".into(),
        calibration: crate::camera::CalibrationData::identity(),
        configured_gaze_hz: None,
        surfaces: vec![crate::recording::SurfaceSnapshot { name: "Surface 1".into(), width_mm: s.width_mm, height_mm: s.height_mm, tag_ids: vec![], tag_layouts: vec![] }],
        validation_surface: 0,
        validation_targets_norm: s.validation_targets.clone(),
        validation_targets_mm: s.validation_targets_mm(),
        validation_accuracy_threshold_deg: crate::surface::DEFAULT_ACCURACY_THRESHOLD_DEG,
        clock: Default::default(),
        log: std::sync::Arc::new(|_: u32, _: &str, _: &str, _| {}),
    }]
}

fn device_evidence_dir(session_dir: &std::path::Path) -> PathBuf {
    session_dir.join("devices").join("test")
}

/// A gaze before any video: no pose, `used_pose_device_ts = null`, `dropped_by_freshness = false`.
#[tokio::test]
async fn gaze_before_any_pose_is_recorded_with_null_fk_not_dropped() {
    let base = temp_evidence_dir();
    let ev = Arc::new(
        Recording::new_in(base.clone(), Some("nopose".into()), test_device_reg())
            .unwrap(),
    );
    let (mut handle, g_tx, v_tx, dir) =
        spawn_pipeline_with_evidence(ev.clone());

    g_tx.push(gaze(100.0, 0.0, 0.0, 1));
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;
    ev.stop().expect("footer.json is written");

    let dev_dir = device_evidence_dir(&dir);
    let gazes = read_jsonl(&dev_dir.join(crate::recording::GAZES_FILE));
    let poses = read_jsonl(&dev_dir.join(crate::recording::POSES_FILE));
    assert_eq!(gazes.len(), 1, "expected exactly one gaze row");
    assert_eq!(poses.len(), 0, "no video frames sent → no pose rows");
    assert!(gazes[0]["used_pose_device_ts"].is_null());
    assert!(gazes[0]["x_norm"].is_null());
    assert!(gazes[0]["x_mm"].is_null());
    assert_eq!(gazes[0]["dropped_by_freshness"], false);

    std::fs::remove_dir_all(&base).ok();
}

/// Video then gaze: the gaze row's `used_pose_device_ts` foreign-keys the pose row's `device_ts`.
#[tokio::test]
async fn projected_gaze_fks_to_the_pose_row_that_anchored_it() {
    let base = temp_evidence_dir();
    let ev = Arc::new(
        Recording::new_in(base.clone(), Some("fk".into()), test_device_reg())
            .unwrap(),
    );
    let (mut handle, g_tx, v_tx, dir) =
        spawn_pipeline_with_evidence(ev.clone());

    v_tx.send(vec![video_pkt(50.0)]).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    g_tx.push(gaze(50.020, 0.01, 0.02, 7));
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;
    ev.stop().expect("footer.json is written");

    let dev_dir = device_evidence_dir(&dir);
    let poses = read_jsonl(&dev_dir.join(crate::recording::POSES_FILE));
    let gazes = read_jsonl(&dev_dir.join(crate::recording::GAZES_FILE));
    assert_eq!(poses.len(), 1);
    assert_eq!(gazes.len(), 1);
    assert_eq!(poses[0]["device_ts"], 50.0);
    assert_eq!(gazes[0]["used_pose_device_ts"], 50.0);
    assert_eq!(gazes[0]["dropped_by_freshness"], false);
    assert!(gazes[0]["x_mm"].as_f64().is_some());
    assert!(gazes[0]["x_norm"].as_f64().is_some());

    std::fs::remove_dir_all(&base).ok();
}

/// A failed `PnP` frame still writes a `poses.jsonl` row with null rvec/tvec, so the detection-rate denominator matches device output.
#[tokio::test]
async fn failed_pnp_video_frame_emits_pose_row_with_null_rvec_tvec() {
    let base = temp_evidence_dir();
    let ev = Arc::new(
        Recording::new_in(base.clone(), Some("failedpnp".into()), test_device_reg())
            .unwrap(),
    );
    let (mut handle, g_tx, v_tx, dir) =
        spawn_pipeline_with_evidence(ev.clone());

    v_tx.send(vec![failed_video_pkt(10.0)]).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    g_tx.push(gaze(10.1, 0.0, 0.0, 3));
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;
    ev.stop().expect("footer.json is written");

    let dev_dir = device_evidence_dir(&dir);
    let poses = read_jsonl(&dev_dir.join(crate::recording::POSES_FILE));
    let gazes = read_jsonl(&dev_dir.join(crate::recording::GAZES_FILE));
    assert_eq!(poses.len(), 1);
    assert!(poses[0]["rvec"].is_null());
    assert!(poses[0]["tvec"].is_null());
    assert_eq!(poses[0]["device_ts"], 10.0);

    assert_eq!(gazes.len(), 1);
    assert!(gazes[0]["used_pose_device_ts"].is_null());
    assert_eq!(gazes[0]["dropped_by_freshness"], false);

    std::fs::remove_dir_all(&base).ok();
}

/// A burst as large as the shipping queue, pushed without yielding, lands whole: one row per sample, no `source_seq` gap, `integrity.gaze_queue_drops` zero, recording `complete`. Pushed shuffled; rows land in device-time order.
#[tokio::test]
async fn a_burst_the_size_of_the_queue_is_recorded_whole_in_device_time_order() {
    let base = temp_evidence_dir();
    let ev = Arc::new(
        Recording::new_in(base.clone(), Some("full-burst".into()), test_device_reg())
            .unwrap(),
    );
    let (mut handle, g_tx, v_tx, dir) =
        spawn_pipeline_with_evidence(ev.clone());
    let n = g_tx.capacity() as u64;
    assert!(n >= 16, "the queue must hold the measured worst burst (max 15–16 per wake)");

    v_tx.send(vec![video_pkt(50.0)]).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    let order: Vec<u64> = (0..n).filter(|i| i % 2 == 1).chain((0..n).filter(|i| i % 2 == 0)).collect();
    for &i in &order {
        g_tx.push(gaze(50.005 + i as f64 * 0.005, 0.0, 0.0, i));
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;
    ev.stop().expect("footer.json is written");

    let dev_dir = device_evidence_dir(&dir);
    let gazes = read_jsonl(&dev_dir.join(crate::recording::GAZES_FILE));
    assert_eq!(gazes.len() as u64, n, "every sample of a queue-sized burst is a row");
    let seqs: Vec<u64> = gazes.iter().map(|g| g["source_seq"].as_u64().unwrap()).collect();
    assert_eq!(seqs, (0..n).collect::<Vec<_>>(), "rows land in device-time order, no gaps");
    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("footer.json")).unwrap(),
    )
    .unwrap();
    let integ = &footer["devices"][0]["integrity"];
    assert_eq!(integ["gaze_queue_drops"], 0);
    assert_eq!(integ["complete"], true);

    std::fs::remove_dir_all(&base).ok();
}

/// Footer's per-stream totals must match the on-disk row counts.
#[tokio::test]
async fn footer_totals_match_on_disk_row_counts() {
    let base = temp_evidence_dir();
    let ev = Arc::new(
        Recording::new_in(base.clone(), Some("footer".into()), test_device_reg())
            .unwrap(),
    );
    let (mut handle, g_tx, v_tx, dir) =
        spawn_pipeline_with_evidence(ev.clone());

    v_tx.send(vec![video_pkt(20.0)]).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    for i in 0..5 {
        g_tx.push(gaze(20.005 + i as f64 * 0.005, 0.0, 0.0, i));
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;
    ev.stop().expect("footer.json is written");

    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("footer.json")).unwrap(),
    )
    .unwrap();
    let dev_dir = device_evidence_dir(&dir);
    let poses = read_jsonl(&dev_dir.join(crate::recording::POSES_FILE));
    let gazes = read_jsonl(&dev_dir.join(crate::recording::GAZES_FILE));
    assert_eq!(footer["totals"]["poses"].as_u64().unwrap(), poses.len() as u64);
    assert_eq!(footer["totals"]["gazes"].as_u64().unwrap(), gazes.len() as u64);

    std::fs::remove_dir_all(&base).ok();
}

/// A whole arrival burst is projected: eight samples behind one pose all foreign-key it, none `dropped_by_freshness`.
#[tokio::test]
async fn every_sample_of_a_gaze_burst_is_projected() {
    let base = temp_evidence_dir();
    let ev = Arc::new(
        Recording::new_in(base.clone(), Some("burst".into()), test_device_reg())
            .unwrap(),
    );
    let (mut handle, g_tx, v_tx, dir) =
        spawn_pipeline_with_evidence(ev.clone());

    v_tx.send(vec![video_pkt(50.0)]).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    // Queue the burst without yielding so the gaze task sees it in one drain, like a Neon burst.
    for i in 0..8u64 {
        g_tx.push(gaze(50.005 + i as f64 * 0.005, 0.0, 0.0, i));
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;
    ev.stop().expect("footer.json is written");

    let dev_dir = device_evidence_dir(&dir);
    let gazes = read_jsonl(&dev_dir.join(crate::recording::GAZES_FILE));
    assert_eq!(gazes.len(), 8, "one row per sample");
    for (i, g) in gazes.iter().enumerate() {
        assert_eq!(g["used_pose_device_ts"], 50.0, "sample {i} must be anchored");
        assert_eq!(g["dropped_by_freshness"], false, "sample {i} must not be a freshness drop");
        assert!(g["x_mm"].as_f64().is_some(), "sample {i} must be projected");
        assert!(g["latency_ms"].as_f64().is_some(), "sample {i} carries Q1 latency");
    }
    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("footer.json")).unwrap(),
    )
    .unwrap();
    let q3 = &footer["devices"][0]["q3_data_loss"];
    assert_eq!(q3["c3_dropped_by_freshness"], 0);
    assert_eq!(q3["c2_registration_failed"], 0);
    assert_eq!(footer["devices"][0]["q1_latency_ms"]["n"], 8);

    std::fs::remove_dir_all(&base).ok();
}

/// A sample refused because the only pose is *stale* is a registration failure (c2), classified by the refusal, never by "any pose ever accepted".
#[tokio::test]
async fn a_sample_refused_for_a_stale_pose_is_a_registration_failure_not_a_freshness_drop() {
    let base = temp_evidence_dir();
    let ev = Arc::new(
        Recording::new_in(base.clone(), Some("stale".into()), test_device_reg())
            .unwrap(),
    );
    let (mut handle, g_tx, v_tx, dir) =
        spawn_pipeline_with_evidence(ev.clone());

    v_tx.send(vec![video_pkt(50.0)]).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    // 200 ms after the only pose, past the 50 ms default gate.
    g_tx.push(gaze(50.2, 0.0, 0.0, 1));
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;
    ev.stop().expect("footer.json is written");

    let dev_dir = device_evidence_dir(&dir);
    let gazes = read_jsonl(&dev_dir.join(crate::recording::GAZES_FILE));
    assert_eq!(gazes.len(), 1);
    assert!(gazes[0]["used_pose_device_ts"].is_null());
    assert_eq!(gazes[0]["dropped_by_freshness"], false, "stale is registration, not the gate");
    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("footer.json")).unwrap(),
    )
    .unwrap();
    let q3 = &footer["devices"][0]["q3_data_loss"];
    assert_eq!(q3["c2_registration_failed"], 1);
    assert_eq!(q3["c3_dropped_by_freshness"], 0);

    std::fs::remove_dir_all(&base).ok();
}

/// The one refusal that *is* the gate's: a pose exists only ahead of the sample by more than `max_pose_lead_seconds`. c3: registration was fine.
#[tokio::test]
async fn a_sample_refused_on_the_lead_side_is_a_freshness_drop() {
    let base = temp_evidence_dir();
    let ev = Arc::new(
        Recording::new_in(base.clone(), Some("lead".into()), test_device_reg())
            .unwrap(),
    );
    let (mut handle, g_tx, v_tx, dir) =
        spawn_pipeline_with_evidence(ev.clone());

    v_tx.send(vec![video_pkt(50.0)]).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    // 100 ms *before* the only pose; the pose ahead is 20x the 5 ms lead budget.
    g_tx.push(gaze(49.9, 0.0, 0.0, 1));
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;
    ev.stop().expect("footer.json is written");

    let dev_dir = device_evidence_dir(&dir);
    let gazes = read_jsonl(&dev_dir.join(crate::recording::GAZES_FILE));
    assert_eq!(gazes.len(), 1);
    assert!(gazes[0]["used_pose_device_ts"].is_null());
    assert_eq!(gazes[0]["dropped_by_freshness"], true);
    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("footer.json")).unwrap(),
    )
    .unwrap();
    let q3 = &footer["devices"][0]["q3_data_loss"];
    assert_eq!(q3["c3_dropped_by_freshness"], 1);
    assert_eq!(q3["c2_registration_failed"], 0);

    std::fs::remove_dir_all(&base).ok();
}

/// A residual-gate refusal tells the operator: live state carries the kind, the measured residual and the limit.
#[tokio::test]
async fn a_pose_refused_on_the_residual_gate_reports_why_in_live_state() {
    let bp = make_blueprint();
    let projection = Arc::new(RwLock::new(ProjectionStage::new(&bp).expect("valid calibration")));
    let live_state = Arc::new(Mutex::new(DeviceLiveState::default()));
    let (g_tx, g_rx) = gaze_queue_with_capacity(8);
    let (v_tx, v_rx) = mpsc::channel(8);
    let mut handle = spawn(
        bp.device_id_numeric,
        bp.label.clone(),
        crate::surface::Surface::default().into(),
        LiveInputs { gaze_rx: g_rx, video_rx: v_rx, device_stop: None },
        projection,
        LiveSinks {
            broadcast: current(None),
            metrics_tx: None,
            evidence: current(None),
            live_state: live_state.clone(),
            bins: telemetry_bins(),
            probe_offset: Default::default(),
        },
    );

    let mut bad = video_pkt(10.0);
    bad.reprojection_error_px = Some(6.9);
    v_tx.send(vec![bad]).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    {
        let ls = live_state.lock();
        assert!(!ls.surfaces[0].pose_valid);
        assert_eq!(
            ls.surfaces[0].pose_reject,
            Some(PoseReject::HighResidual {
                reproj_err_px: Some(6.9),
                // Four tags in the solve: the over-determined ceiling is quoted back.
                max_reproj_err_px: crate::projection::MAX_REPROJ_ERROR_PX_OVERDETERMINED,
            })
        );
    }

    v_tx.send(vec![video_pkt(11.0)]).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    {
        let ls = live_state.lock();
        assert!(ls.surfaces[0].pose_valid);
        assert_eq!(ls.surfaces[0].pose_reject, None, "an accepted pose clears the reason");
    }

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;
}

// ── Broadcast sink lifecycle ──
// Pipelines spawn at activation, before the broadcaster exists, so the sink is a swappable slot, not a spawn-time `Option<Sender>`. These pin that.

/// A sink attached *after* spawn is picked up (attach = `start_recording`), and
/// clearing the slot stops delivery (clear = `stop_recording`).
#[tokio::test]
async fn broadcast_sink_attached_after_spawn_is_picked_up() {
    let bp = make_blueprint();
    let projection = Arc::new(RwLock::new(ProjectionStage::new(&bp).expect("valid calibration")));
    let live_state = Arc::new(Mutex::new(DeviceLiveState::default()));

    let (g_tx, g_rx) = gaze_queue_with_capacity(16);
    let (v_tx, v_rx) = mpsc::channel(16);

    // Spawn with an EMPTY slot, as production does.
    let slot = current(None);
    let mut handle = spawn(
        bp.device_id_numeric,
        bp.label.clone(),
        crate::surface::Surface::default().into(),
        LiveInputs { gaze_rx: g_rx, video_rx: v_rx, device_stop: None },
        projection,
        LiveSinks {
            broadcast: slot.clone(),
            metrics_tx: None,
            evidence: current(None),
            live_state,
            bins: telemetry_bins(),
            probe_offset: Default::default(),
        },
    );

    // Attach afterwards, as `start_recording` does.
    let (b_tx, mut b_rx) = mpsc::channel::<Outbound>(8);
    *slot.write() = Some(b_tx);

    v_tx.send(vec![video_pkt(50.0)]).await.expect("send video");
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    g_tx.push(gaze(50.020, 0.0, 0.0, 1));

    let sample = tokio::time::timeout(std::time::Duration::from_secs(2), b_rx.recv())
        .await
        .expect("a projected sample must reach a sink attached after spawn")
        .expect("broadcast channel open");
    let Outbound::Frame(sample) = sample else { panic!("a frame, not a hello") };
    assert_eq!(sample.device_id(), bp.device_id_numeric);
    assert_eq!(sample.surfaces, 1);
    assert_eq!(sample.records[0].status, 1.0, "a projected sample carries status 1");
    assert!(sample.header.eye_h_deg.is_finite());

    *slot.write() = None;
    g_tx.push(gaze(50.030, 0.0, 0.0, 2));
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        b_rx.try_recv().is_err(),
        "a detached sink must receive nothing further"
    );

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;
}

/// An empty slot stays silent rather than panic or stall the gaze task (the pre-session state).
#[tokio::test]
async fn empty_broadcast_slot_projects_without_a_sink() {
    let bp = make_blueprint();
    let projection = Arc::new(RwLock::new(ProjectionStage::new(&bp).expect("valid calibration")));
    let live_state = Arc::new(Mutex::new(DeviceLiveState::default()));

    let (g_tx, g_rx) = gaze_queue_with_capacity(16);
    let (v_tx, v_rx) = mpsc::channel(16);

    let mut handle = spawn(
        bp.device_id_numeric,
        bp.label.clone(),
        crate::surface::Surface::default().into(),
        LiveInputs { gaze_rx: g_rx, video_rx: v_rx, device_stop: None },
        projection,
        LiveSinks {
            broadcast: current(None),
            metrics_tx: None,
            evidence: current(None),
            live_state: live_state.clone(),
            bins: telemetry_bins(),
            probe_offset: Default::default(),
        },
    );

    v_tx.send(vec![video_pkt(60.0)]).await.expect("send video");
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    g_tx.push(gaze(60.020, 0.0, 0.0, 1));
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    // Projection still happened and still reached the UI state.
    assert!(
        live_state.lock().gaze_norm.is_some(),
        "gaze must still project with no broadcast sink attached"
    );

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;
}

/// A fan-out task not draining the shared fan-in makes the gaze task drop samples it cannot hand over: counted in `integrity.broadcast_fanin_drops`, every one still has its row.
#[tokio::test]
async fn a_full_broadcast_fan_in_counts_each_dropped_sample_into_the_footer() {
    let base = temp_evidence_dir();
    let ev = Arc::new(Recording::new_in(base.clone(), Some("fanin".into()), test_device_reg()).unwrap());
    let bp = make_blueprint();
    let stage = Arc::new(RwLock::new(ProjectionStage::new(&bp).expect("valid calibration")));
    let (g_tx, g_rx) = crate::device::gaze_queue::gaze_queue();
    let (v_tx, v_rx) = mpsc::channel(16);
    // One slot, never read: the fan-out task has stalled.
    let (b_tx, _b_rx) = mpsc::channel::<Outbound>(1);
    let mut handle = spawn(
        bp.device_id_numeric,
        bp.label.clone(),
        crate::surface::Surface::default().into(),
        LiveInputs { gaze_rx: g_rx, video_rx: v_rx, device_stop: None },
        stage,
        LiveSinks {
            broadcast: current(Some(b_tx)),
            metrics_tx: None,
            evidence: current(Some(ev.clone())),
            live_state: Arc::new(Mutex::new(DeviceLiveState::default())),
            bins: telemetry_bins(),
            probe_offset: Default::default(),
        },
    );

    v_tx.send(vec![video_pkt(70.0)]).await.expect("send video");
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    for i in 0..4u64 {
        g_tx.push(gaze(70.005 + i as f64 * 0.005, 0.0, 0.0, i));
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;
    ev.stop().expect("footer.json is written");

    let footer: Value =
        serde_json::from_str(&std::fs::read_to_string(ev.session_dir.join("footer.json")).unwrap()).unwrap();
    let dev = &footer["devices"][0];
    assert_eq!(dev["gazes"], 4, "every sample has its row");
    assert_eq!(dev["integrity"]["broadcast_fanin_drops"], 3, "one slot taken, three dropped");
    assert_eq!(dev["integrity"]["complete"], true, "nothing is missing from the recording");

    std::fs::remove_dir_all(&base).ok();
}

// ── Telemetry bins ──────────────────────────────────────────────────

#[test]
fn telemetry_bins_keep_eight_seconds_and_drop_older_stragglers() {
    let mut b = SecondBins::default();
    for t in 100..=110 {
        b.merge_gaze(t, &GazeBin { seen: 1, projected: 1, ..GazeBin::default() });
    }
    let (g, _) = b.recent(usize::MAX);
    let keys: Vec<i64> = g.iter().map(|x| x.t).collect();
    assert_eq!(keys, (103..=110).collect::<Vec<_>>(), "ring holds the newest eight");

    // A straggler older than the ring is dropped, not resurrected.
    b.merge_gaze(50, &GazeBin { seen: 1, ..GazeBin::default() });
    let (g, _) = b.recent(3);
    assert_eq!(
        g.iter().map(|x| x.t).collect::<Vec<_>>(),
        vec![108, 109, 110],
        "newest three, ascending"
    );

    // A straggler inside the ring merges into its bin.
    b.merge_gaze(104, &GazeBin { seen: 2, refused_stale: 2, ..GazeBin::default() });
    let (g, _) = b.recent(usize::MAX);
    let b104 = g.iter().find(|x| x.t == 104).expect("bin 104 retained");
    assert_eq!((b104.seen, b104.projected, b104.refused_stale), (3, 1, 2));
}

/// Bins are keyed by the sample's device second: a burst across a boundary splits by timestamp, each sample under the fate `project_gaze` gave it.
#[tokio::test]
async fn gaze_bins_are_keyed_by_device_second_and_carry_each_samples_fate() {
    let bp = make_blueprint();
    let projection = Arc::new(RwLock::new(ProjectionStage::new(&bp).expect("valid calibration")));
    let live_state = Arc::new(Mutex::new(DeviceLiveState::default()));
    let bins = telemetry_bins();
    let (g_tx, g_rx) = gaze_queue_with_capacity(16);
    let (v_tx, v_rx) = mpsc::channel(8);
    // A probe batch puts the synthetic device clock (Unix second ~10) `o` from the host's, so the live `A` is computable: `arrival + o - device_ts` is about the seconds this test has run.
    let probe = Arc::new(crate::telemetry::ProbeOffsetCell::default());
    let test_start = crate::clock::host_wall_s();
    probe.store(&crate::telemetry::TimeEchoSample {
        host_s: test_start,
        offset_ms_min_rtt: (11.0 - test_start) * 1000.0,
        offset_ms_median: (11.0 - test_start) * 1000.0,
        rtt_ms_min: 4.5,
        n: 10,
        method: "test",
    });
    let mut handle = spawn(
        bp.device_id_numeric,
        bp.label.clone(),
        crate::surface::Surface::default().into(),
        LiveInputs { gaze_rx: g_rx, video_rx: v_rx, device_stop: None },
        projection,
        LiveSinks {
            broadcast: current(None),
            metrics_tx: None,
            evidence: current(None),
            live_state,
            bins: bins.clone(),
            probe_offset: probe,
        },
    );

    // Nothing registered yet → `no_pose`, in bin 9.
    g_tx.push(gaze(9.500, 0.0, 0.0, 1));
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    v_tx.send(vec![video_pkt(10.980)]).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    // A burst straddling the 11 s boundary: two held in bin 10, one held
    // and one tracker-invalid (never projected) in bin 11, then one stale.
    let mut invalid_sample = gaze(11.005, 0.0, 0.0, 5);
    invalid_sample.valid = Some(false);
    for g in [
        gaze(10.990, 0.0, 0.0, 2),
        gaze(10.995, 0.0, 0.0, 3),
        gaze(11.000, 0.0, 0.0, 4),
        invalid_sample,
        gaze(11.500, 0.0, 0.0, 6),
    ] {
        g_tx.push(g);
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let (g, p) = bins.lock().recent(8);
    let by_t = |t: i64| {
        g.iter().find(|b| b.t == t).cloned().unwrap_or_else(|| panic!("bin {t} missing"))
    };
    let b9 = by_t(9);
    assert_eq!((b9.seen, b9.no_pose), (1, 1));
    let b10 = by_t(10);
    assert_eq!((b10.seen, b10.projected), (2, 2));
    let b11 = by_t(11);
    assert_eq!(
        (b11.seen, b11.projected, b11.tracker_invalid, b11.refused_stale),
        (3, 1, 1, 1),
        "the invalid sample is not projected (5.4)"
    );
    for b in &g {
        assert_eq!(
            b.seen,
            b.projected + b.tracker_invalid + b.refused_stale + b.refused_lead + b.no_pose,
            "fates sum to seen in bin {}",
            b.t
        );
    }
    // Latencies ride the same bins. Bin 10's samples anchor to the 10.980 pose: ages 10 and 15 ms, mean 12.5; bin 11's projected sample sits 20 ms after it, its stale sample has no age. B is measured for every sample; A is seconds since `test_start` plus the planted 1 s lead.
    assert!(b10.pose_age_ms_mean.is_some_and(|v| (v - 12.5).abs() < 0.01), "{:?}", b10.pose_age_ms_mean);
    assert_eq!(b10.pose_age_ms_max.map(|v| (v * 10.0).round() / 10.0), Some(15.0));
    assert_eq!(b11.pose_age_ms_max.map(|v| (v * 10.0).round() / 10.0), Some(20.0));
    assert!(b9.pose_age_ms_mean.is_none(), "nothing projected in bin 9");
    assert!(b10.b_ms_mean.is_some_and(|v| (0.0..1000.0).contains(&v)), "{:?}", b10.b_ms_mean);
    let a = b10.a_ms_mean.expect("a probe batch is fresh, so A is live");
    assert!(a > 0.0 && a < 10_000.0, "A {a} ms");
    // The pose ring saw one accepted frame, with residual, tag count and detection cost.
    assert_eq!(p.len(), 1);
    assert_eq!((p[0].t, p[0].frames, p[0].accepted, p[0].superseded), (10, 1, 1, 0));
    assert_eq!(p[0].residual_max, Some(0.1));
    assert_eq!(p[0].tags_min, Some(1));
    assert_eq!(p[0].proc_ms_max, Some(1.0));
    // One surface: its own entry equals the frame-level verdict.
    assert_eq!(
        p[0].surfaces,
        vec![SurfacePoseCounts { judged: 1, accepted: 1, ..Default::default() }],
        "a one-surface study's entry is the device-level line"
    );

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;
}

/// The pose path's latency decomposition, end to end. A registration with a hand-built [`FrameTiming`] must reach `poses.jsonl` with all five segment columns, which **sum to `latency_ms`** (one chain of instants, not five stopwatches). Also pins `wall_ts` as the live flow's *receipt* instant, not the writer's, which makes the offline transit segment `(wall_ts - latency_ms/1000) + o - device_ts` meaningful.
#[tokio::test]
async fn a_pose_row_carries_the_five_segments_and_they_sum_to_the_total() {
    use std::time::{Duration, Instant};

    let base = temp_evidence_dir();
    let ev = Arc::new(
        Recording::new_in(base.clone(), Some("poselat".into()), test_device_reg())
            .unwrap(),
    );
    let (mut handle, g_tx, v_tx, dir) = spawn_pipeline_with_evidence(ev.clone());

    // A chain as the pipeline builds one: ingress, 4 ms queue + decode, 2 ms mailbox, 7 ms detection, written backwards from `now` so the handoff is real, small and positive.
    let now = Instant::now();
    let host_ingress = now - Duration::from_millis(13);
    let picked_up_at = host_ingress + Duration::from_millis(6);
    let finished_at = picked_up_at + Duration::from_millis(7);
    let before = crate::clock::host_wall_s();

    let mut pkt = video_pkt(200.0);
    pkt.processing_duration_ms =
        Some(finished_at.duration_since(picked_up_at).as_secs_f64() * 1000.0);
    pkt.timing = Some(crate::vision::FrameTiming {
        host_ingress,
        queue_ms: 1.5,
        decode_ms: 2.5,
        mailbox_ms: 2.0,
        picked_up_at,
        finished_at,
    });
    v_tx.send(vec![pkt]).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let after = crate::clock::host_wall_s();

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;
    ev.stop().expect("footer.json is written");

    let dev_dir = device_evidence_dir(&dir);
    let poses = read_jsonl(&dev_dir.join(crate::recording::POSES_FILE));
    assert_eq!(poses.len(), 1);
    let row = &poses[0];

    let f = |k: &str| row[k].as_f64().unwrap_or_else(|| panic!("{k} missing: {row}"));
    let total = f("latency_ms");
    let sum = f("queue_ms") + f("decode_ms") + f("mailbox_ms") + f("processing_ms") + f("handoff_ms");
    assert!(
        (total - sum).abs() < 1e-6,
        "latency_ms {total} must be the sum of its segments {sum}; the chain has a gap"
    );
    // The three upstream segments arrive verbatim; the two the live loop measures are positive and bounded by the total.
    assert!((f("queue_ms") - 1.5).abs() < 1e-9);
    assert!((f("decode_ms") - 2.5).abs() < 1e-9);
    assert!((f("mailbox_ms") - 2.0).abs() < 1e-9);
    assert!((f("processing_ms") - 7.0).abs() < 0.01);
    assert!(f("handoff_ms") >= 0.0 && f("handoff_ms") < total);
    // At least 13 ms: the chain's own span plus the channel.
    assert!(total >= 13.0, "total {total} ms must cover the whole chain");

    // `wall_ts` is the receipt stamp, taken between the two host reads around the send.
    let wall_ts = row["wall_ts"].as_f64().expect("envelope wall_ts");
    assert!(
        wall_ts >= before && wall_ts <= after,
        "wall_ts {wall_ts} must be the live flow's receipt instant, in [{before}, {after}]"
    );

    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("footer.json")).unwrap(),
    )
    .unwrap();
    let block = &footer["devices"][0]["pose_latency_ms"];
    assert_eq!(block["n"], 1);
    assert!((block["total"]["p50_ms"].as_f64().unwrap() - total).abs() < 1e-9);
    assert!((block["detect"]["p50_ms"].as_f64().unwrap() - f("processing_ms")).abs() < 1e-9);

    std::fs::remove_dir_all(&base).ok();
}

/// A shuffled burst is sorted before emission, so on-disk and wire order is device order.
#[tokio::test]
async fn a_shuffled_burst_is_emitted_in_device_time_order() {
    let base = temp_evidence_dir();
    let ev = Arc::new(
        Recording::new_in(base.clone(), Some("order".into()), test_device_reg())
            .unwrap(),
    );
    let (mut handle, g_tx, v_tx, dir) = spawn_pipeline_with_evidence(ev.clone());

    v_tx.send(vec![video_pkt(50.000)]).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    g_tx.push(gaze(50.030, 0.01, 0.0, 1));
    g_tx.push(gaze(50.010, 0.02, 0.0, 2));
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    v_tx.send(vec![video_pkt(50.020)]).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    v_tx.send(vec![video_pkt(50.040)]).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(60)).await;

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;
    ev.stop().expect("footer.json is written");

    let gazes = read_jsonl(&device_evidence_dir(&dir).join(crate::recording::GAZES_FILE));
    assert_eq!(gazes.len(), 2);
    let ts: Vec<f64> = gazes.iter().map(|g| g["device_ts"].as_f64().unwrap()).collect();
    assert!(
        ts[0] < ts[1],
        "rows must be ascending in device time even though {} arrived first: {ts:?}",
        ts[1]
    );

    std::fs::remove_dir_all(&base).ok();
}


/// Each surface's own verdict reaches the pose bin. Two surfaces, only the second registers: the first reads no pose on every judged frame, the second accepted on every one, the frame-level count keeps "accepted when any surface was".
#[tokio::test]
async fn pose_bins_count_each_surface_verdict() {
    use crate::surface::Surface;
    let bp = make_blueprint();
    let stage = ProjectionStage::new(&bp)
        .expect("valid calibration")
        .with_surfaces(vec![Surface::default().size(), Surface::default().size()]);
    let projection = Arc::new(RwLock::new(stage));
    let bins = telemetry_bins();
    let (g_tx, g_rx) = gaze_queue_with_capacity(16);
    let (v_tx, v_rx) = mpsc::channel(8);
    let mut handle = spawn(
        bp.device_id_numeric,
        bp.label.clone(),
        SurfaceSet::new(vec![Surface::default(), Surface::default()]),
        LiveInputs { gaze_rx: g_rx, video_rx: v_rx, device_stop: None },
        projection,
        LiveSinks {
            broadcast: current(None),
            metrics_tx: None,
            evidence: current(None),
            live_state: Arc::new(Mutex::new(DeviceLiveState::default())),
            bins: bins.clone(),
            probe_offset: Default::default(),
        },
    );
    let n = 3_u64;
    for i in 0..n {
        #[allow(clippy::cast_precision_loss)]
        let ts = 10.1 + 0.1 * i as f64;
        let mut seen = video_pkt(ts);
        seen.surface = 1;
        // One frame per send, each awaited, so every frame is judged.
        // Last frame lists surface 1 first: counts follow the registration's surface, not its position.
        let frame = if i + 1 == n { vec![seen, failed_video_pkt(ts)] } else { vec![failed_video_pkt(ts), seen] };
        v_tx.send(frame).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    let (_, p) = bins.lock().recent(8);
    assert_eq!(p.len(), 1);
    let b = &p[0];
    assert_eq!((b.frames, b.superseded, b.accepted), (n, 0, n), "frame-level: accepted when any surface was");
    assert_eq!(b.surfaces.len(), 2, "one entry per study surface");
    let (s0, s1) = (b.surfaces[0], b.surfaces[1]);
    assert_eq!((s0.judged, s0.accepted, s0.rejected_no_pose), (n, 0, n), "surface 0 never registered");
    assert_eq!((s1.judged, s1.accepted, s1.rejected_no_pose), (n, n, 0), "surface 1 registered every frame");

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;
}

/// Per-surface counts merge per surface; a bin of superseded frames emits one zeroed entry per surface; a bin with no surface entries merges with a two-surface bin to the latter, in either order.
#[test]
fn pose_bin_surface_counts_merge_and_serialize() {
    // A frame judged: surface 0 refused for residual, surface 1 accepted on one tag.
    let mut judged = PoseBin::default();
    judged.cover_surfaces(2);
    judged.surface_outcome(0, &PoseUpdate::HighResidual { reproj_err_px: Some(3.7) }, false, false);
    judged.surface_outcome(1, &PoseUpdate::Accepted, true, false);
    // A second frame: surface 0 not found, surface 1 accepted by forward blur.
    let mut judged2 = PoseBin::default();
    judged2.surface_outcome(0, &PoseUpdate::NoPose, false, false);
    judged2.surface_outcome(1, &PoseUpdate::Accepted, false, true);
    // Superseded frames only: observed, never judged.
    let mut superseded = PoseBin::default();
    superseded.observe(&failed_video_pkt(10.5), 2);
    superseded.superseded += 1;
    // An index past the fixed array is ignored, not a panic.
    superseded.surface_outcome(usize::from(u8::MAX), &PoseUpdate::Accepted, false, false);

    let mut bins = SecondBins::default();
    bins.merge_pose(10, &judged);
    bins.merge_pose(10, &judged2);
    bins.merge_pose(11, &superseded);
    let (_, p) = bins.recent(8);
    assert_eq!(p.len(), 2);
    assert_eq!(
        p[0].surfaces,
        vec![
            SurfacePoseCounts { judged: 2, accepted: 0, accepted_tracked: 0, accepted_forward_blur: 0, rejected_no_pose: 1 },
            SurfacePoseCounts { judged: 2, accepted: 2, accepted_tracked: 1, accepted_forward_blur: 1, rejected_no_pose: 0 },
        ],
        "deltas add per surface"
    );
    assert_eq!(p[1].surfaces, vec![SurfacePoseCounts::default(); 2], "a superseded-only bin still names both surfaces");

    // A bin with no surface entries (before the first judged frame), merged either way.
    let empty = PoseBin::default();
    let (mut a, mut b) = (empty, judged);
    a.merge(&judged);
    b.merge(&empty);
    assert_eq!(a.out(10).surfaces, b.out(10).surfaces, "merge order does not matter");
    assert_eq!(a.out(10).surfaces, judged.out(10).surfaces);
    assert_eq!(a.out(10).surfaces.len(), 2);
    assert!(empty.out(10).surfaces.is_empty(), "no frame seen, no surface count known");

    // The wire form carries the five counts under their names.
    let v = serde_json::to_value(&p[0]).unwrap();
    let s = &v["surfaces"][1];
    for (k, want) in [("judged", 2), ("accepted", 2), ("accepted_tracked", 1), ("accepted_forward_blur", 1), ("rejected_no_pose", 0)] {
        assert_eq!(s[k].as_u64(), Some(want), "{k}");
    }
}
