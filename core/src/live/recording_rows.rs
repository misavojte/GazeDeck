//! `gaze_row_projected`, `gaze_row_unprojected`, `pose_row_from`: recording rows from live values.

use super::*;

/// One pose row. `segments` is the host latency the live loop measured (`None` without a timing chain); `queue`, `decode`, `mailbox` come off [`FrameTiming`], so the five segments are one chain summing to `latency_ms`.
pub(super) fn pose_row_from(
    v: &SceneRegistration,
    segments: Option<PoseSegments>,
) -> crate::recording::PoseRow {
    crate::recording::PoseRow {
        surface: v.surface,
        device_ts: v.timestamp,
        rvec: v.rvec.map(|r| [r[0], r[1], r[2]]),
        tvec: v.tvec.map(|t| [t[0], t[1], t[2]]),
        distance_mm: v.distance_mm,
        detected_tag_ids: v.detected_tags.iter().map(|t| t.tag_id).collect(),
        reproj_err_px: v.reprojection_error_px,
        processing_ms: v.processing_duration_ms,
        latency_ms: segments.map(|s| s.total),
        queue_ms: segments.map(|s| s.queue),
        decode_ms: segments.map(|s| s.decode),
        mailbox_ms: segments.map(|s| s.mailbox),
        handoff_ms: segments.map(|s| s.handoff),
        tracked: if v.tracked { Some(true) } else { None },
        forward_blur: if v.forward_blurred { Some(true) } else { None },
        // Only when `detected_tag_ids` cannot stand in: a fitted pose carries no ids, so a reader would refuse it on `MIN_POSE_TAGS`.
        fit_tag_count: if v.forward_blurred { Some(v.pose_tag_count) } else { None },
        // The tag count the live gate judged this surface's pose on; `detected_tag_ids` is the whole frame's.
        pose_tag_count: Some(u32::try_from(v.pose_tag_count).unwrap_or(u32::MAX)),
        image_motion_px: v.image_motion.map(|(dx, dy)| [dx, dy]),
    }
}

/// Host-side segments of one received frame, from its [`FrameTiming`] and the receipt instant; the one assembly point, so row, bin and footer agree. `None` without timing.
#[inline]
pub(super) fn pose_segments(
    v: &SceneRegistration,
    received_at: std::time::Instant,
) -> Option<PoseSegments> {
    let t = v.timing?;
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
    Some(PoseSegments {
        total: ms(received_at.saturating_duration_since(t.host_ingress)),
        queue: t.queue_ms,
        decode: t.decode_ms,
        mailbox: t.mailbox_ms,
        handoff: ms(received_at.saturating_duration_since(t.finished_at)),
    })
}

pub(super) fn gaze_row_projected(
    g: &GazeSample,
    p: &crate::projection::Projection,
    a: &crate::projection::GazeProjection,
    x_norm: f64,
    y_norm: f64,
    latency_ms: Option<f64>,
) -> crate::recording::GazeRow {
    crate::recording::GazeRow {
        surface: Some(p.surface),
        surface_status: Some(surface_status(a)),
        surface_mm: Some(surface_mm(a)),
        device_ts: g.timestamp,
        x_px: g.x,
        y_px: g.y,
        valid: g.valid,
        source_seq: g.source_seq,
        raw_x_norm: g.raw_x_norm,
        raw_y_norm: g.raw_y_norm,
        eyelid_aperture_mm: g.eye.eyelid_aperture_mm,
        pupil_diameter_mm: g.eye.pupil_diameter_mm,
        used_pose_device_ts: Some(p.used_pose_device_ts),
        interpolated_to_device_ts: p.interpolated_to_device_ts,
        x_norm: Some(x_norm),
        y_norm: Some(y_norm),
        x_mm: Some(p.x_mm),
        y_mm: Some(p.y_mm),
        dropped_by_freshness: false,
        refusal: None,
        latency_ms,
        carried_deg: p.carried_deg,
        eye_deg: eye_deg(a),
        metric: Some(p.metric).filter(|m| m.iter().all(|v| v.is_finite())),
    }
}

/// Every surface's wire status, as the frame carried it.
fn surface_status(a: &crate::projection::GazeProjection) -> crate::recording::SurfaceStatuses {
    crate::recording::SurfaceStatuses::new(a.surfaces().iter().map(|r| match r {
        Ok(_) => 1,
        Err(refusal) => refusal.wire_status(),
    }))
}

/// Every surface's plane point, as the frame carried it (normalised there).
fn surface_mm(a: &crate::projection::GazeProjection) -> crate::recording::SurfacePoints {
    crate::recording::SurfacePoints::new(a.surfaces().iter().map(|r| r.as_ref().ok().map(|p| [p.x_mm, p.y_mm])))
}

fn eye_deg(a: &crate::projection::GazeProjection) -> Option<[f64; 2]> {
    Some(a.eye_deg).filter(|e| e.iter().all(|v| v.is_finite()))
}

/// Row for a sample the projection stage refused. `dropped_by_freshness` is set for [`Refusal::Lead`] only (a pose existed but only ahead of the sample, past `max_pose_lead_seconds`). `Stale`, `NoAnchor` and `OffPlane` leave it clear and land in `c2_registration_failed`; `refusal` names which. A tracker-invalid sample has no `refusal`; `valid` says why.
pub(super) fn gaze_row_unprojected(
    g: &GazeSample,
    refusal: Refusal,
    a: &crate::projection::GazeProjection,
    latency_ms: Option<f64>,
) -> crate::recording::GazeRow {
    use crate::recording::GazeRefusalReason as R;
    let dropped_by_freshness = matches!(refusal, Refusal::Lead);
    crate::recording::GazeRow {
        surface: None,
        surface_status: Some(surface_status(a)),
        surface_mm: Some(surface_mm(a)),
        device_ts: g.timestamp,
        x_px: g.x,
        y_px: g.y,
        valid: g.valid,
        source_seq: g.source_seq,
        raw_x_norm: g.raw_x_norm,
        raw_y_norm: g.raw_y_norm,
        eyelid_aperture_mm: g.eye.eyelid_aperture_mm,
        pupil_diameter_mm: g.eye.pupil_diameter_mm,
        used_pose_device_ts: None,
        interpolated_to_device_ts: None,
        x_norm: None,
        y_norm: None,
        x_mm: None,
        y_mm: None,
        dropped_by_freshness,
        refusal: match refusal {
            Refusal::Stale => Some(R::Stale),
            Refusal::Lead => Some(R::Lead),
            Refusal::NoAnchor => Some(R::NoAnchor),
            Refusal::OffPlane => Some(R::OffPlane),
            Refusal::Invalid => None,
        },
        latency_ms,
        carried_deg: None,
        eye_deg: eye_deg(a),
        metric: None,
    }
}

#[cfg(test)]
mod tests {
    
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

        // Production's stop chain: stop_tx, video loop, device_stop, driver drops senders, gaze recv() returns None. Without device_stop drop them here.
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

    /// A `SceneRegistration` with the head-on identity pose: `tvec = (0, 0, 1000 mm)`,
    /// `rvec = 0`; with `CalibrationData::identity()` the optical-axis pixel lands at (0, 0) mm.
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
        assert_eq!(gazes[0]["refusal"], "no_anchor");

        std::fs::remove_dir_all(&base).ok();
    }

    /// Push video then gaze → gaze row's `used_pose_device_ts` foreign-keys
    /// the pose row's `device_ts`.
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
        // The live gate's own count, not `detected_tag_ids`' one entry.
        assert_eq!(poses[0]["pose_tag_count"], 4);
        assert_eq!(gazes[0]["used_pose_device_ts"], 50.0);
        assert_eq!(gazes[0]["dropped_by_freshness"], false);
        assert!(gazes[0].get("refusal").is_none(), "a projected row carries no refusal");
        assert!(gazes[0]["x_mm"].as_f64().is_some());
        assert!(gazes[0]["x_norm"].as_f64().is_some());

        std::fs::remove_dir_all(&base).ok();
    }

    /// A failed `PnP` frame still produces a `poses.jsonl` row with null rvec/tvec, so the
    /// detection-rate denominator matches device output.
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

    /// A whole arrival burst is projected: eight samples behind one pose all foreign-key
    /// it, none `dropped_by_freshness`.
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
        // Queue the burst without yielding so the gaze task sees one drain, like Neon.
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
        assert_eq!(gazes[0]["refusal"], "stale");
        let footer: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("footer.json")).unwrap(),
        )
        .unwrap();
        let q3 = &footer["devices"][0]["q3_data_loss"];
        assert_eq!(q3["c2_registration_failed"], 1);
        assert_eq!(q3["c3_dropped_by_freshness"], 0);

        std::fs::remove_dir_all(&base).ok();
    }

    /// The one refusal that *is* the gate's: a pose exists only ahead of the sample by
    /// more than `max_pose_lead_seconds`. c3: registration was fine.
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
        // 100 ms *before* the only pose; the pose ahead is 20× the 5 ms lead budget.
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
        assert_eq!(gazes[0]["refusal"], "lead");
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

    /// A sink attached *after* spawn must be picked up (attach = `start_recording`),
    /// and clearing the slot must stop delivery (clear = `stop_recording`).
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

    /// An empty slot (the pre-session state) stays silent: no panic, no stall.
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

    // ── Telemetry bins ──────────────────────────────────────────────────

    /// `gazes.surface_mm` holds every surface's mm the wire frame carried, on projected and refused
    /// rows alike: a consumer acting on a non-chosen surface is reproducible from disk. Normalised
    /// with the surface's size it equals the frame's record bit for bit, a 0-size extent's inf/NaN
    /// included; a refused surface and an `Ok` with non-finite mm (status 1, wire NaN) are `null`.
    #[test]
    fn row_keeps_every_surface_mm_the_wire_sent() {
        use crate::surface::{Surface, SurfaceMm, SurfaceSet};
        let surface = |w: f64, h: f64| Surface { width_mm: w, height_mm: h, ..Surface::default() };
        let set = SurfaceSet::new(vec![surface(400.0, 300.0), surface(200.0, 100.0), surface(300.0, 200.0), surface(0.0, 150.0)]);
        let at = |surface: u8, x_mm: f64, y_mm: f64| crate::projection::Projection {
            surface,
            x_mm,
            y_mm,
            metric: [1.0, 0.0, 1.0],
            used_pose_device_ts: DeviceTime(0.99),
            interpolated_to_device_ts: None,
            carried_deg: None,
        };
        let g = gaze(1.0, 0.0, 0.0, 0);
        let bits = |v: f64| v.to_bits();

        // Two surfaces, both projected: A chosen, B the one a consumer may act on.
        let a_chosen = at(0, 100.0, 75.0);
        let mut two = crate::projection::GazeProjection::new([0.0, 0.0], 2);
        two.set(0, Ok(a_chosen));
        two.set(1, Ok(at(1, 50.0, 120.5)));
        // Four: projected, refused, projected to NaN, projected onto a 0-width surface.
        let mut four = crate::projection::GazeProjection::new([0.0, 0.0], 4);
        four.set(0, Ok(a_chosen));
        four.set(1, Err(Refusal::NoAnchor));
        four.set(2, Ok(at(2, f64::NAN, 10.0)));
        four.set(3, Ok(at(3, 20.0, 30.0)));

        let cases = [
            (&two, vec![Some([100.0, 75.0]), Some([50.0, 120.5])], vec![1, 1]),
            (&four, vec![Some([100.0, 75.0]), None, None, Some([20.0, 30.0])], vec![1, -2, 1, 1]),
        ];
        for (a, want_mm, want_status) in cases {
            let wire = super::projection_task::frame(7, &g, a, &set, 0.0);
            for row in [gaze_row_projected(&g, &a_chosen, a, 0.25, 0.25, None), gaze_row_unprojected(&g, Refusal::Stale, a, None)] {
                let mm = row.surface_mm.expect("live rows always write surface_mm");
                let status = row.surface_status.expect("live rows always write surface_status");
                assert_eq!(mm.iter().collect::<Vec<_>>(), want_mm);
                assert_eq!(status.as_slice(), want_status.as_slice());
                assert_eq!(mm.iter().len(), usize::from(wire.surfaces));
                for (i, (point, code)) in mm.iter().zip(status.as_slice()).enumerate() {
                    let rec = wire.records[i];
                    assert_eq!(rec.status, f64::from(*code), "surface {i}: status as the wire carried it");
                    match point {
                        Some([x, y]) => {
                            let n = set.as_slice()[i].normalize_point(SurfaceMm::new(x, y));
                            assert_eq!((bits(n.x), bits(n.y)), (bits(rec.x_norm), bits(rec.y_norm)), "surface {i}");
                        }
                        // Refused: wire x,y NaN. Status 1: a non-finite mm, so the wire sent NaN for it.
                        None if *code == 1 => assert!(rec.x_norm.is_nan() || rec.y_norm.is_nan(), "surface {i}: {rec:?}"),
                        None => assert!(rec.x_norm.is_nan() && rec.y_norm.is_nan(), "surface {i}: {rec:?}"),
                    }
                }
            }
        }
        // The 0-width extent: wire carried a non-finite x, disk reproduces it.
        let wire = super::projection_task::frame(7, &g, &four, &set, 0.0);
        assert!(!wire.records[3].x_norm.is_finite(), "{:?}", wire.records[3]);
    }

    /// The eye column is the sample's, unchanged, on projected and refused rows alike,
    /// and absent when the tracker sent none.
    #[test]
    fn eye_column_is_copied_onto_every_row_and_absent_without_eye_state() {
        let with_eyes = GazeSample {
            eye: crate::device::EyeState { eyelid_aperture_mm: Some([9.75, 0.5]), ..Default::default() },
            ..gaze(1.0, 0.0, 0.0, 0)
        };
        let p = crate::projection::Projection {
            surface: 0,
            x_mm: 1.0,
            y_mm: 2.0,
            metric: [1.0, 0.0, 1.0],
            used_pose_device_ts: DeviceTime(0.99),
            interpolated_to_device_ts: None,
            carried_deg: None,
        };
        let mut a = crate::projection::GazeProjection::new([1.5, -2.0], 2);
        a.set(0, Ok(p));
        a.set(1, Err(Refusal::Lead));
        for row in [
            gaze_row_projected(&with_eyes, &p, &a, 0.5, 0.5, None),
            gaze_row_unprojected(&with_eyes, Refusal::Stale, &a, None),
        ] {
            assert_eq!(row.eyelid_aperture_mm, Some([9.75, 0.5]));
            // What the frame carried, on both.
            assert_eq!(row.eye_deg, Some([1.5, -2.0]));
            assert_eq!(row.surface_status.map(|s| s.as_slice().to_vec()), Some(vec![1, -3]));
        }
        let row = gaze_row_unprojected(&gaze(1.0, 0.0, 0.0, 0), Refusal::NoAnchor, &a, None);
        let json = serde_json::to_value(&row).expect("serialise");
        assert!(json.get("eyelid_aperture_mm").is_none(), "{json}");
    }

    /// A parsed pupil value reaches `gazes.pupil_diameter_mm` on projected rows, unprojected rows, and a G3 `valid=false` tick (one eye reported, `[Some(l), None]`).
    #[test]
    fn pupil_diameter_reaches_the_gazes_row() {
        use crate::device::{PacketKind, TrackerPacket};
        use crate::telemetry::DeviceTelemetry;
        let (tx, mut rx) = crate::device::gaze_queue_with_capacity(8);
        let log: crate::logging::DeviceLogFn = std::sync::Arc::new(|_id, _level, _msg: &str, _| {});
        let mut stage = crate::device::gaze_stage::GazeStage::new(
            7, CalibrationData::identity(), tx, std::sync::Arc::new(DeviceTelemetry::default()), log, |_| None, None,
        );
        let mut through_stage = |payload: &[u8]| -> GazeSample {
            let raw = crate::trackers::tobii::payloads::parse_gaze_payload(payload, 1920, 1080);
            let pkt = TrackerPacket {
                kind: PacketKind::Gaze,
                media_id: 0,
                payload: bytes::Bytes::new(),
                device_ts: DeviceTime(1.0),
                host_ingress: std::time::Instant::now(),
                sequence: 0,
                marker: false,
            };
            stage.handle(&pkt, raw);
            rx.try_recv().expect("a sample was emitted")
        };
        let both = through_stage(br#"{"gaze2d":[0.5,0.5],"eyeleft":{"pupildiameter":3.25},"eyeright":{"pupildiameter":0}}"#);
        let p = crate::projection::Projection {
            surface: 0,
            x_mm: 1.0,
            y_mm: 2.0,
            metric: [1.0, 0.0, 1.0],
            used_pose_device_ts: DeviceTime(0.99),
            interpolated_to_device_ts: None,
            carried_deg: None,
        };
        let mut a = crate::projection::GazeProjection::new([0.0, 0.0], 1);
        a.set(0, Ok(p));
        let projected = gaze_row_projected(&both, &p, &a, 0.5, 0.5, None);
        assert_eq!(projected.pupil_diameter_mm, [Some(3.25), Some(0.0)]);
        let unprojected = gaze_row_unprojected(&both, Refusal::NoAnchor, &a, None);
        assert_eq!(unprojected.pupil_diameter_mm, [Some(3.25), Some(0.0)]);

        let tick = through_stage(br#"{"eyeleft":{"pupildiameter":2.75}}"#);
        assert_eq!(tick.valid, Some(false));
        let row = gaze_row_unprojected(&tick, Refusal::Invalid, &a, None);
        assert_eq!(row.pupil_diameter_mm, [Some(2.75), None]);
        let json = serde_json::to_value(&row).expect("serialise");
        assert_eq!(json["pupil_diameter_mm"], serde_json::json!([2.75, null]), "{json}");
    }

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

    /// Bins are keyed by the sample's device second: a burst across a boundary splits by
    /// timestamp, each sample under the fate `project_gaze` gave it.
    #[tokio::test]
    async fn gaze_bins_are_keyed_by_device_second_and_carry_each_samples_fate() {
        let bp = make_blueprint();
        let projection = Arc::new(RwLock::new(ProjectionStage::new(&bp).expect("valid calibration")));
        let live_state = Arc::new(Mutex::new(DeviceLiveState::default()));
        let bins = telemetry_bins();
        let (g_tx, g_rx) = gaze_queue_with_capacity(16);
        let (v_tx, v_rx) = mpsc::channel(8);
        // A probe batch puts the synthetic device clock (Unix second ~10) `o` from the host's,
        // so the live `A` is computable: `arrival + o − device_ts` ≈ seconds this test has run.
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

        handle.stop();
        drop(g_tx);
        drop(v_tx);
        handle.join().await;
    }
}
