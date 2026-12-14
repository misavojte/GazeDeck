use crate::surface::ValidationTarget;
use super::*;
use std::fs::File;
use zstd::stream::read::Decoder as ZstdDecoder;
use std::io::{BufRead, BufReader};

pub(super) fn temp_base() -> PathBuf {
    std::env::temp_dir().join(format!("gazedeck-evidence-{}", Uuid::new_v4()))
}

fn fake_targets() -> (Vec<ValidationTarget>, Vec<ValidationTargetMm>) {
    let norm = vec![
        ValidationTarget { x_norm: 0.5, y_norm: 0.5, label: "T1".into() },
        ValidationTarget { x_norm: 0.25, y_norm: 0.25, label: "T2".into() },
    ];
    let mm = vec![
        ValidationTargetMm { x_mm: 148.5, y_mm: 105.0, label: "T1".into() },
        ValidationTargetMm { x_mm: 74.25, y_mm: 52.5, label: "T2".into() },
    ];
    (norm, mm)
}

pub(super) fn single_device_reg() -> Vec<DeviceRegistration> {
    let (norm, mm) = fake_targets();
    vec![DeviceRegistration {
        device_id: 7,
        label: "Pupil Neon 1".into(),
        device_type: crate::device::DeviceType::Neon,
        hardware_id: "test-hw".into(),
        video_ext: "h264".into(),
        video_format: "h264-annex-b".into(),
        calibration: crate::camera::CalibrationData::identity(),
        configured_gaze_hz: None,
        surfaces: vec![crate::recording::SurfaceSnapshot { name: "Surface 1".into(), width_mm: 297.0, height_mm: 210.0, tag_ids: vec![], tag_layouts: vec![] }],
        validation_surface: 0,
        validation_targets_norm: norm,
        validation_targets_mm: mm,
        validation_accuracy_threshold_deg: crate::surface::DEFAULT_ACCURACY_THRESHOLD_DEG,
        clock: Default::default(),
        log: std::sync::Arc::new(|_: u32, _: &str, _: &str, _| {}),
    }]
}

pub(super) fn two_device_regs() -> Vec<DeviceRegistration> {
    let (norm, mm) = fake_targets();
    vec![
        DeviceRegistration {
            device_id: 7,
            label: "Pupil Neon 1".into(),
            device_type: crate::device::DeviceType::Neon,
            hardware_id: "hw-a".into(),
            video_ext: "h264".into(),
            video_format: "h264-annex-b".into(),
            calibration: crate::camera::CalibrationData::identity(),
            configured_gaze_hz: None,
            surfaces: vec![crate::recording::SurfaceSnapshot { name: "Surface 1".into(), width_mm: 297.0, height_mm: 210.0, tag_ids: vec![], tag_layouts: vec![] }],
            validation_surface: 0,
            validation_targets_norm: norm.clone(),
            validation_targets_mm: mm.clone(),
            validation_accuracy_threshold_deg: crate::surface::DEFAULT_ACCURACY_THRESHOLD_DEG,
            clock: Default::default(),
            log: std::sync::Arc::new(|_: u32, _: &str, _: &str, _| {}),
        },
        DeviceRegistration {
            device_id: 8,
            label: "Tobii G3 1".into(),
            device_type: crate::device::DeviceType::TobiiG3,
            hardware_id: "hw-b".into(),
            video_ext: "h264".into(),
            video_format: "h264-annex-b".into(),
            calibration: crate::camera::CalibrationData::identity(),
            configured_gaze_hz: Some(100),
            surfaces: vec![crate::recording::SurfaceSnapshot { name: "Surface 1".into(), width_mm: 297.0, height_mm: 210.0, tag_ids: vec![], tag_layouts: vec![] }],
            validation_surface: 0,
            validation_targets_norm: norm,
            validation_targets_mm: mm,
            validation_accuracy_threshold_deg: crate::surface::DEFAULT_ACCURACY_THRESHOLD_DEG,
            clock: Default::default(),
            log: std::sync::Arc::new(|_: u32, _: &str, _: &str, _| {}),
        },
    ]
}

pub(super) fn new_session(base: &Path) -> Recording {
    Recording::new_in(
        base.to_path_buf(), Some("trial".into()),
        single_device_reg(),
    ).expect("create session")
}

fn read_jsonl(path: &Path) -> Vec<Value> {
    let f = File::open(path).expect("open zst");
    let d = ZstdDecoder::new(f).expect("open zstd decoder");
    let br = BufReader::new(d);
    br.lines()
        .map(|l| serde_json::from_str(&l.unwrap()).expect("parse jsonl line"))
        .collect()
}

pub(super) fn device_dir(sess: &Recording, label: &str) -> PathBuf {
    sess.session_dir.join("devices").join(device_label_slug(label))
}

pub(super) fn dummy_gaze(device_ts: f64) -> GazeRow {
    GazeRow {
        surface: None,
        surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(device_ts),
        x_px: 1.0,
        y_px: 1.0,
        valid: Some(true),
        source_seq: None,
        raw_x_norm: 0.5,
        raw_y_norm: 0.5,
        eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: Some(DeviceTime(device_ts - 0.01)),
        interpolated_to_device_ts: None,
        x_norm: Some(0.5),
        y_norm: Some(0.5),
        x_mm: Some(100.0),
        y_mm: Some(100.0),
        dropped_by_freshness: false, refusal: None,
        carried_deg: None,
        latency_ms: Some(4.2),
    }
}

#[test]
fn capture_buffer_is_inert_until_begin_called() {
    let base = temp_base();
    let sess = new_session(&base);

    for i in 0..5 {
        sess.emit_gaze(7, dummy_gaze(1000.0 + f64::from(i) * 0.005));
    }
    let drained = sess.end_validation_capture(7);
    assert!(
        drained.is_none(),
        "captured rows leaked without begin_validation_capture: {:?}",
        drained.map(|ep| ep.gazes.len())
    );

    sess.stop().expect("footer.json is written");
    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn capture_buffer_collects_gazes_only_between_begin_and_end() {
    let base = temp_base();
    let sess = new_session(&base);

    sess.emit_gaze(7, dummy_gaze(1.0)); // before begin: not captured
    assert!(sess.begin_validation_capture(7), "device 7 holds targets");
    sess.emit_gaze(7, dummy_gaze(2.0));
    sess.emit_gaze(7, dummy_gaze(3.0));
    let captured = sess.end_validation_capture(7);
    sess.emit_gaze(7, dummy_gaze(4.0)); // after end: not captured

    let ep = captured.expect("device 7 captured");
    assert_eq!(ep.gazes.len(), 2);
    assert!((ep.gazes[0].device_ts - DeviceTime(2.0)).abs() < 1e-12);
    assert!((ep.gazes[1].device_ts - DeviceTime(3.0)).abs() < 1e-12);
    assert_eq!(ep.targets_mm.len(), 2, "target snapshot retained on device");

    sess.stop().expect("footer.json is written");
    std::fs::remove_dir_all(&base).ok();
}

/// A second nodding mark does not move the split; a device with no capture has nothing to mark.
#[test]
fn the_nod_mark_splits_the_capture_where_it_was_made() {
    let base = temp_base();
    let sess = new_session(&base);

    assert!(!sess.mark_validation_nod(7), "nothing armed, nothing to mark");
    assert!(sess.begin_validation_capture(7));
    sess.emit_gaze(7, dummy_gaze(1.0));
    sess.emit_gaze(7, dummy_gaze(2.0));
    assert!(sess.mark_validation_nod(7));
    sess.emit_gaze(7, dummy_gaze(3.0));
    assert!(sess.mark_validation_nod(7), "a second mark is accepted and ignored");
    sess.emit_gaze(7, dummy_gaze(4.0));
    let ep = sess.end_validation_capture(7).expect("captured");
    assert_eq!(ep.nod_start, Some(2), "the first mark stands");
    assert_eq!(ep.gazes.len(), 4);

    assert!(sess.begin_validation_capture(7));
    assert_eq!(sess.end_validation_capture(7).expect("captured").nod_start, None, "a new episode starts unmarked");

    sess.stop().expect("footer.json is written");
    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn discard_validation_capture_clears_buffer() {
    let base = temp_base();
    let sess = new_session(&base);

    assert!(sess.begin_validation_capture(7));
    sess.emit_gaze(7, dummy_gaze(1.0));
    sess.emit_gaze(7, dummy_gaze(2.0));
    sess.discard_validation_capture(7);

    let drained = sess.end_validation_capture(7);
    assert!(drained.is_none(), "discard should have cleared buffer");

    sess.stop().expect("footer.json is written");
    std::fs::remove_dir_all(&base).ok();
}

/// An episode is one device's: arming 7 captures nothing from another, an unknown device cannot be
/// armed, the stop-time discard clears every device.
#[test]
fn capture_is_scoped_to_the_armed_device() {
    let base = temp_base();
    let sess = new_session(&base);

    assert!(!sess.begin_validation_capture(99), "unknown device cannot be armed");
    assert!(sess.end_validation_capture(99).is_none());

    assert!(sess.begin_validation_capture(7));
    sess.emit_gaze(7, dummy_gaze(1.0));
    sess.discard_all_validation_captures();
    assert!(sess.end_validation_capture(7).is_none(), "stop-time discard clears the armed device");

    sess.stop().expect("footer.json is written");
    std::fs::remove_dir_all(&base).ok();
}

/// Colliding labels are refused before anything is made on disk.
#[test]
fn colliding_device_labels_leave_no_folder() {
    let base = temp_base();
    let mut regs = single_device_reg();
    let mut second = regs[0].clone();
    second.device_id = 8;
    // Different string, same slug (`pupil-neon-1`).
    second.label = "Pupil neon 1".into();
    regs.push(second);

    let err = Recording::new_in(
        base.clone(), None, regs,
    );
    assert!(err.is_err(), "colliding label slugs must refuse the session");
    assert!(!base.exists(), "no folder is made, not even the base");
    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn new_session_creates_device_subdirectory_with_stream_files() {
    let base = temp_base();
    let sess = new_session(&base);

    let dev_dir = device_dir(&sess, "Pupil Neon 1");
    assert!(dev_dir.join(POSES_FILE).exists());
    assert!(dev_dir.join(GAZES_FILE).exists());
    assert!(dev_dir.join("video.h264").exists());
    assert!(dev_dir.join(VIDEO_INDEX_FILE).exists());
    assert!(sess.session_dir.join("manifest.json").exists());

    std::fs::remove_dir_all(&base).ok();
}

/// Opening a device writer re-arms the device's payload advice and forgets the lengths it noted: the toast and the footer are per recording.
#[test]
fn opening_a_recording_re_arms_payload_advice() {
    let base = temp_base();
    let telemetry = std::sync::Arc::new(crate::telemetry::DeviceTelemetry::default());
    assert!(telemetry.claim_gaze_payload_advice());
    assert!(!telemetry.claim_gaze_payload_advice());
    telemetry.note_gaze_payload_len(9);
    let mut regs = single_device_reg();
    regs[0].clock = telemetry.clone();
    let _sess = Recording::new_in(base.clone(), None, regs).expect("create session");
    assert!(telemetry.gaze_payload_bytes().is_empty());
    assert!(telemetry.claim_gaze_payload_advice(), "re-armed");
    assert!(!telemetry.claim_gaze_payload_advice(), "once");
    std::fs::remove_dir_all(&base).ok();
}

pub(super) fn nal(nal_type: u8, body_len: usize) -> bytes::Bytes {
    let mut v = vec![0x00, 0x00, 0x00, 0x01, 0x60 | nal_type];
    v.extend(std::iter::repeat_n(0xAA, body_len));
    bytes::Bytes::from(v)
}

#[test]
fn video_index_groups_nals_into_access_units_by_timestamp() {
    let base = temp_base();
    let sess = new_session(&base);

    sess.emit_video(7, nal(7, 8), None, false);
    sess.emit_video(7, nal(8, 4), None, false);
    sess.emit_video(7, nal(5, 100), Some(DeviceTime(1000.0)), false);
    sess.emit_video(7, nal(5, 50), Some(DeviceTime(1000.0)), false);
    sess.emit_video(7, nal(1, 40), Some(DeviceTime(1000.033)), false);
    sess.stop().expect("footer.json is written");

    let dev_dir = device_dir(&sess, "Pupil Neon 1");
    let rows = read_jsonl(&dev_dir.join(VIDEO_INDEX_FILE));
    assert_eq!(rows.len(), 2, "one row per access unit, not per NAL: {rows:?}");

    assert_eq!(rows[0]["seq"], 0);
    assert_eq!(rows[0]["device_ts"], 1000.0);
    assert_eq!(rows[0]["offset"], 0);
    assert_eq!(rows[0]["keyframe"], true);
    let au0_len = rows[0]["len"].as_u64().unwrap();
    assert_eq!(au0_len, (5 + 8) + (5 + 4) + (5 + 100) + (5 + 50));

    assert_eq!(rows[1]["seq"], 1);
    assert_eq!(rows[1]["device_ts"], 1000.033);
    assert_eq!(rows[1]["offset"], au0_len, "access units must tile the file");
    assert_eq!(rows[1]["len"], 5 + 40);
    assert_eq!(rows[1]["keyframe"], false);

    let video_len = std::fs::metadata(dev_dir.join("video.h264")).unwrap().len();
    assert_eq!(
        video_len,
        rows[1]["offset"].as_u64().unwrap() + rows[1]["len"].as_u64().unwrap()
    );

    std::fs::remove_dir_all(&base).ok();
}

/// A reconnect splices the index at the unit the new connection resumes at; the same flag on the
/// file's first unit is dropped.
#[test]
fn a_reconnect_splices_the_index_and_the_first_unit_never_is() {
    let base = temp_base();
    let sess = new_session(&base);

    sess.emit_video(7, nal(7, 8), None, true);
    sess.emit_video(7, nal(8, 4), None, false);
    sess.emit_video(7, nal(5, 100), Some(DeviceTime(1000.0)), false);
    sess.emit_video(7, nal(1, 40), Some(DeviceTime(1000.033)), false);
    sess.emit_video(7, nal(7, 8), None, true);
    sess.emit_video(7, nal(8, 4), None, false);
    sess.emit_video(7, nal(5, 100), Some(DeviceTime(1000.5)), false);
    sess.stop().expect("footer.json is written");

    let rows = read_jsonl(&device_dir(&sess, "Pupil Neon 1").join(VIDEO_INDEX_FILE));
    let flags: Vec<(f64, bool, bool)> = rows
        .iter()
        .map(|r| (r["device_ts"].as_f64().unwrap(), r["keyframe"].as_bool().unwrap(), r["gap_before"].as_bool().unwrap()))
        .collect();
    assert_eq!(flags, [(1000.0, true, false), (1000.033, false, false), (1000.5, true, true)]);

    std::fs::remove_dir_all(&base).ok();
}

/// The manifest names the compile-time `build_commit`, never the cwd's `git rev-parse`.
#[test]
fn manifest_names_the_build_not_the_cwd() {
    let base = temp_base();
    let sess = Recording::new_in_meta(
        base.clone(), Some("trial".into()), two_device_regs(), SessionPipelineMeta::default(),
    ).unwrap();
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(sess.session_dir.join("manifest.json")).unwrap()
    ).unwrap();
    let software = &manifest["software"];
    assert!(software.get("git_commit").is_none(), "5.8's cwd commit is gone: {software}");
    assert_eq!(software["build_commit"], serde_json::json!(crate::recording_format::build_commit()));
    assert_eq!(
        software["build_commit"],
        serde_json::json!(crate::recording_format::build_commit()),
        "the manifest and the reports (and CLI `version`) name one build"
    );
    match software["build_commit"].as_str() {
        None => assert!(software["build_commit"].is_null(), "not recorded is null: {software}"),
        Some(commit) => {
            let sha = commit.strip_suffix("-dirty").unwrap_or(commit);
            assert_eq!(sha.len(), 40, "a full sha, never the short form: {commit:?}");
            assert!(sha.bytes().all(|b| b.is_ascii_hexdigit()), "{commit:?}");
        }
    }
    sess.stop().expect("footer.json is written");
    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn software_block_writes_null_without_a_commit() {
    let none = software(None);
    assert!(none["build_commit"].is_null(), "{none}");
    assert_ne!(none["build_commit"], "");
    assert_eq!(none["version"], env!("CARGO_PKG_VERSION"));
    assert!(none.get("git_commit").is_none());
    let some = software(Some("abc-dirty"));
    assert_eq!(some["build_commit"], "abc-dirty");
    assert_eq!(some["version"], env!("CARGO_PKG_VERSION"));
}

#[test]
fn manifest_lists_devices_with_schema_and_target_snapshots() {
    let base = temp_base();
    let sess = Recording::new_in_meta(
        base.clone(), Some("trial".into()),
        two_device_regs(),
        SessionPipelineMeta {
            live: None,
            max_pose_age_ms: Some(50),
            profile: ManifestProfile { id: Some("prof-1".into()), name: Some("Wall A".into()), validation_enabled: true },
        },
    ).unwrap();

    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(sess.session_dir.join("manifest.json")).unwrap()
    ).unwrap();
    assert_eq!(manifest["schema_version"], crate::recording_format::FORMAT_VERSION);
    // The profile block attributes a recording to a study (batch analysis lists by it).
    assert_eq!(manifest["profile"]["id"], "prof-1");
    assert_eq!(manifest["profile"]["name"], "Wall A");
    // The manifest advertises the footer's blocks so a consumer can select sessions without opening
    // each.
    assert_eq!(manifest["footer"]["file"], "footer.json");
    assert_eq!(
        manifest["footer"]["per_device_blocks"],
        serde_json::json!([
            "q1_latency_ms", "q3_data_loss", "clock_sync", "integrity", "time_echo", "anchor",
            "pose_latency_ms",
        ])
    );
    assert!(
        manifest["pipeline"]["pose_latency_segment"].as_str().unwrap().contains("queue + decode"),
        "the pose-latency block's interval is pinned in the manifest beside Q1's"
    );
    assert_eq!(manifest["pipeline"]["max_pose_age_ms"], 50);
    assert!(manifest["pipeline"]["q1_latency_segment"].as_str().unwrap().contains("F1 ingress"));
    assert!(manifest["system"]["os"].as_str().is_some());
    assert!(manifest["system"]["arch"].as_str().is_some());
    let devs = manifest["devices"].as_array().unwrap();
    assert_eq!(devs.len(), 2);
    assert_eq!(devs[0]["label"], "Pupil Neon 1");

    // `configured_gaze_hz` is on every device entry: `null` where the vendor API exposes none.
    assert!(devs[0].as_object().unwrap().contains_key("configured_gaze_hz"));
    assert!(devs[0]["configured_gaze_hz"].is_null());
    assert_eq!(devs[1]["configured_gaze_hz"], 100);

    let calib = &devs[0]["calibration"];
    assert_eq!(
        calib["camera_matrix_row_major"],
        serde_json::json!([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0])
    );
    assert_eq!(calib["distortion_coefficients"].as_array().unwrap().len(), 5);
    assert_eq!(calib["distortion_model"], "BrownConrady");
    assert_eq!(calib["scene_camera_width_px"], 1600);
    assert_eq!(calib["scene_camera_height_px"], 1200);
    assert_eq!(calib["source"], "spec_default");

    // The video stream names where its timing lives, so a consumer finding only `video.h264` does
    // not conclude the frames are untimed.
    let streams = devs[0]["streams"].as_array().unwrap();
    let video = streams.iter().find(|s| s["kind"] == "video").unwrap();
    assert_eq!(video["timing"], VIDEO_INDEX_FILE);
    let index = streams.iter().find(|s| s["kind"] == "video_index").unwrap();
    assert_eq!(index["file"], VIDEO_INDEX_FILE);
    assert_eq!(index["indexes"], "video.h264");
    let pairs = streams.iter().find(|s| s["kind"] == "clock_pairs").unwrap();
    assert_eq!(pairs["file"], CLOCK_PAIRS_FILE);
    let probe = streams.iter().find(|s| s["kind"] == "clock_probe").unwrap();
    assert_eq!(probe["file"], CLOCK_PROBE_FILE);
    let consumer = manifest["session_streams"].as_array().unwrap()
        .iter().find(|s| s["kind"] == "consumer").unwrap();
    assert_eq!(consumer["file"], CONSUMER_FILE);
    assert_eq!(consumer["row_envelope"], serde_json::json!(["seq", "wall_ts"]));
    assert!(manifest["consumer_protocol"].as_str().unwrap().contains("echo: 32 bytes"));

    for dev in devs {
        let norm = dev["validation_targets_norm"].as_array().unwrap();
        let mm = dev["validation_targets_mm"].as_array().unwrap();
        assert_eq!(norm.len(), 2);
        assert_eq!(mm.len(), 2);
        assert_eq!(norm[0]["label"], "T1");
        assert_eq!(mm[0]["label"], "T1");
        assert_eq!(dev["surfaces"][0]["width_mm"], 297.0);
        assert_eq!(dev["surfaces"][0]["height_mm"], 210.0);
        assert_eq!(dev["validation_surface"], 0);
    }

    sess.stop().expect("footer.json is written");
    std::fs::remove_dir_all(&base).ok();
}

/// The episode threshold is in the manifest, so a recording without a completed episode still
/// records it.
#[test]
fn manifest_records_the_validation_threshold_at_5_12() {
    let base = temp_base();
    let mut regs = two_device_regs();
    for r in &mut regs {
        r.validation_accuracy_threshold_deg = 0.8;
    }
    let sess = Recording::new_in(base.clone(), Some("trial".into()), regs).unwrap();
    let manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(sess.session_dir.join("manifest.json")).unwrap()).unwrap();
    for dev in manifest["devices"].as_array().unwrap() {
        assert_eq!(dev["validation_accuracy_threshold_deg"], 0.8);
    }
    sess.stop().expect("footer.json is written");
    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn journal_records_episode_bounds_and_footer_counts_rows() {
    let base = temp_base();
    let sess = new_session(&base);

    sess.emit_journal(JournalEvent::ValidationStart {
        episode_id: "ep-a".into(),
        device_id: 7,
    }).unwrap();
    sess.emit_journal(JournalEvent::ValidationComplete {
        episode_id: "ep-a".into(),
    }).unwrap();
    sess.emit_journal(JournalEvent::ValidationStart {
        episode_id: "ep-b".into(),
        device_id: 7,
    }).unwrap();
    sess.emit_journal(JournalEvent::ValidationCancel {
        episode_id: "ep-b".into(),
        reason: "wearer slipped".into(),
    }).unwrap();

    sess.stop().expect("footer.json is written");

    let journal_path = sess.session_dir.join(JOURNAL_FILE);
    assert!(journal_path.exists());
    let rows = read_jsonl(&journal_path);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0]["type"], "ValidationStart");
    assert_eq!(rows[3]["type"], "ValidationCancel");
    assert_eq!(rows[3]["reason"], "wearer slipped");

    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row["seq"].as_u64().unwrap(), i as u64);
    }

    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(sess.session_dir.join("footer.json")).unwrap()
    ).unwrap();
    assert_eq!(footer["totals"]["journal_rows"], 4);

    std::fs::remove_dir_all(&base).ok();
}

/// Both hot-path accumulators are reserved up front and must not drift back to `Vec::new()`: a
/// doubling `Vec` puts its realloc memcpy on the 200 Hz path (q1: ~20 copies an hour, last 2.9 MB,
/// ~200 us vs p50 7.5 us; validation buffers: ~13 copies during an episode that becomes the
/// accuracy claim). Capacity is the assertion: the cost is a rare tail event, invisible to timing
/// tests.
#[test]
fn the_hot_path_accumulators_are_reserved_not_grown() {
    let base = temp_base();
    let sess = new_session(&base);
    let dev = sess.device_writers.values().next().expect("one device");

    assert!(
        dev.q1_latencies_ms.lock().capacity() >= Q1_RESERVE_SAMPLES,
        "Q1 latencies must be reserved for a full session, not grown by doubling"
    );

    dev.begin_validation_capture();
    {
        let guard = dev.validation_capture.lock();
        let buf = guard.as_ref().expect("capture is active");
        assert!(buf.gazes.is_empty() && buf.poses.is_empty());
        assert!(
            buf.gazes.capacity() >= MAX_CAPTURE_GAZE_ROWS
                && buf.poses.capacity() >= MAX_CAPTURE_POSE_ROWS,
            "validation capture must be reserved to the caps it enforces, so no \
             episode reallocates on the gaze task"
        );
    }
    dev.discard_validation_capture();

    sess.stop().expect("footer.json is written");
    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn emit_pose_routes_to_correct_device() {
    let base = temp_base();
    let sess = new_session(&base);

    sess.emit_pose(7, PoseRow {
        surface: 0,
        device_ts: DeviceTime(100.5),
        rvec: Some([0.0, 0.0, 0.0]),
        tvec: Some([0.0, 0.0, 500.0]),
        distance_mm: 500.0,
        detected_tag_ids: vec![0, 1, 2, 3],
        reproj_err_px: Some(0.2),
        processing_ms: Some(3.7),
        latency_ms: None, queue_ms: None, decode_ms: None, mailbox_ms: None, handoff_ms: None,
        tracked: None,
        forward_blur: None, fit_tag_count: None, pose_tag_count: Some(4), image_motion_px: None,
    });

    sess.stop().expect("footer.json is written");
    let dev_dir = device_dir(&sess, "Pupil Neon 1");
    let rows = read_jsonl(&dev_dir.join(POSES_FILE));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["seq"], 0);
    assert_eq!(rows[0]["device_ts"], 100.5);

    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn two_devices_write_to_separate_subdirectories() {
    let base = temp_base();
    let sess = Recording::new_in(
        base.clone(), Some("multi".into()),
        two_device_regs(),
    ).unwrap();

    sess.emit_gaze(7, GazeRow {
        surface: None,
        surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(100.0),
        x_px: 1.0, y_px: 2.0, valid: Some(true), source_seq: None,
        raw_x_norm: 0.5, raw_y_norm: 0.5,
        eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: None,
        interpolated_to_device_ts: None,
        x_norm: None, y_norm: None, x_mm: None, y_mm: None,
        dropped_by_freshness: false, refusal: None,
        carried_deg: None,
        latency_ms: None,
    });
    sess.emit_gaze(8, GazeRow {
        surface: None,
        surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(100.0),
        x_px: 3.0, y_px: 4.0, valid: Some(true), source_seq: None,
        raw_x_norm: 0.5, raw_y_norm: 0.5,
        eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: None,
        interpolated_to_device_ts: None,
        x_norm: None, y_norm: None, x_mm: None, y_mm: None,
        dropped_by_freshness: false, refusal: None,
        carried_deg: None,
        latency_ms: None,
    });

    sess.stop().expect("footer.json is written");

    let neon_gazes = read_jsonl(&device_dir(&sess, "Pupil Neon 1").join(GAZES_FILE));
    let tobii_gazes = read_jsonl(&device_dir(&sess, "Tobii G3 1").join(GAZES_FILE));
    assert_eq!(neon_gazes.len(), 1);
    assert_eq!(tobii_gazes.len(), 1);
    assert_eq!(neon_gazes[0]["x_px"], 1.0);
    assert_eq!(tobii_gazes[0]["x_px"], 3.0);

    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn footer_reports_per_device_totals() {
    let base = temp_base();
    let sess = Recording::new_in(
        base.clone(), Some("footer".into()),
        two_device_regs(),
    ).unwrap();

    for i in 0..3 {
        sess.emit_gaze(7, GazeRow {
            surface: None,
            surface_status: None, surface_mm: None, eye_deg: None, metric: None,
            device_ts: DeviceTime(100.0 + f64::from(i) * 0.005),
            x_px: 0.0, y_px: 0.0, valid: None, source_seq: None,
            raw_x_norm: 0.0, raw_y_norm: 0.0,
            eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
            used_pose_device_ts: None,
            interpolated_to_device_ts: None,
            x_norm: None, y_norm: None, x_mm: None, y_mm: None,
            dropped_by_freshness: false, refusal: None,
            carried_deg: None,
            latency_ms: None,
        });
    }
    sess.emit_pose(8, PoseRow {
        surface: 0,
        device_ts: DeviceTime(100.0),
        rvec: None, tvec: None, distance_mm: 0.0,
        detected_tag_ids: vec![], reproj_err_px: None, processing_ms: None,
        latency_ms: None, queue_ms: None, decode_ms: None, mailbox_ms: None, handoff_ms: None,
        tracked: None,
        forward_blur: None, fit_tag_count: None, pose_tag_count: None, image_motion_px: None,
    });

    sess.stop().expect("footer.json is written");

    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(sess.session_dir.join("footer.json")).unwrap()
    ).unwrap();
    assert_eq!(footer["event"], "session_stopped");
    assert_eq!(footer["totals"]["poses"], 1);
    assert_eq!(footer["totals"]["gazes"], 3);
    let devs = footer["devices"].as_array().unwrap();
    assert_eq!(devs.len(), 2);

    // Device 7's three rows are `valid: None` and unprojected: q3 counts them as worn_unknown +
    // registration failures; q1 has n = 0.
    let dev7 = devs.iter().find(|d| d["device_id"] == 7).unwrap();
    assert_eq!(dev7["q1_latency_ms"]["n"], 0);
    assert!(dev7["q1_latency_ms"]["p50_ms"].is_null());
    assert_eq!(dev7["q3_data_loss"]["samples"], 3);
    assert_eq!(dev7["q3_data_loss"]["c1_tracker_invalid"], 0);
    assert_eq!(dev7["q3_data_loss"]["c2_registration_failed"], 3);
    assert_eq!(dev7["q3_data_loss"]["validity_unknown"], 3);
    assert!((dev7["q3_data_loss"]["c2_rate"].as_f64().unwrap() - 1.0).abs() < 1e-12);

    std::fs::remove_dir_all(&base).ok();
}

/// Q1 percentiles cover every sample with a latency stamp, registration failures included (as
/// `analysis::delivery`'s offline `b_ms`).
#[test]
fn footer_q1_percentiles_cover_every_sample_with_a_latency_stamp() {
    let base = temp_base();
    let sess = new_session(&base);

    for i in 0..10 {
        sess.emit_gaze(7, dummy_gaze(1000.0 + f64::from(i) * 0.005));
    }
    sess.emit_gaze(7, GazeRow {
        surface: None,
        surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(1000.1),
        x_px: 1.0, y_px: 1.0, valid: Some(true), source_seq: None,
        raw_x_norm: 0.5, raw_y_norm: 0.5,
        eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: None,
        interpolated_to_device_ts: None,
        x_norm: None, y_norm: None, x_mm: None, y_mm: None,
        dropped_by_freshness: false, refusal: None,
        carried_deg: None,
        latency_ms: Some(9.0),
    });
    sess.stop().expect("footer.json is written");

    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(sess.session_dir.join("footer.json")).unwrap()
    ).unwrap();
    let dev = footer["devices"].as_array().unwrap()
        .iter().find(|d| d["device_id"] == 7).unwrap().clone();
    assert_eq!(dev["q1_latency_ms"]["n"], 11);
    assert!((dev["q1_latency_ms"]["p50_ms"].as_f64().unwrap() - 4.2).abs() < 1e-12);
    // p99 of ten 4.2s + one 9.0 is the 9.0: the row is in the sample, not hidden by a loose p50
    // tolerance.
    assert!((dev["q1_latency_ms"]["p99_ms"].as_f64().unwrap() - 9.0).abs() < 1e-12);
    assert_eq!(dev["q3_data_loss"]["c1_tracker_invalid"], 0);
    assert_eq!(dev["q3_data_loss"]["c2_registration_failed"], 1);
    assert_eq!(dev["q3_data_loss"]["c3_dropped_by_freshness"], 0);

    std::fs::remove_dir_all(&base).ok();
}

/// The footer records what the device timestamps were derived from (the RTCP cadence behind
/// `rtp_to_unix`'s error term is otherwise unmeasurable).
#[test]
fn footer_records_the_clock_window_each_track_was_anchored_on() {
    let base = temp_base();
    let (norm, mm) = fake_targets();
    let clock = std::sync::Arc::new(crate::telemetry::DeviceTelemetry::default());
    let sess = Recording::new_in(
        base.clone(), Some("clock".into()),
        vec![DeviceRegistration {
            device_id: 7,
            label: "Pupil Neon 1".into(),
            device_type: crate::device::DeviceType::Neon,
            hardware_id: "test-hw".into(),
            video_ext: "h264".into(),
            video_format: "h264-annex-b".into(),
            calibration: crate::camera::CalibrationData::identity(),
            configured_gaze_hz: None,
            surfaces: vec![crate::recording::SurfaceSnapshot { name: "Surface 1".into(), width_mm: 297.0, height_mm: 210.0, tag_ids: vec![], tag_layouts: vec![] }],
            validation_surface: 0,
            validation_targets_norm: norm,
            validation_targets_mm: mm,
            validation_accuracy_threshold_deg: crate::surface::DEFAULT_ACCURACY_THRESHOLD_DEG,
            clock: clock.clone(),
            log: std::sync::Arc::new(|_: u32, _: &str, _: &str, _| {}),
        }],
    ).expect("create session");

    // One entry per RTSP media; the Neon's two sensors number from zero (each its own RTSP
    // session).
    let obs = |accepted, retained, mean, rejected, age| {
        crate::clock::rtp_clock::MediaObservation {
            window: crate::clock::rtp_clock::ClockWindow {
                sr_accepted: accepted,
                retained,
                mean_sr_interval_s: Some(mean),
                steps_confirmed: 1,
                first_step_ntp: Some(1_772_000_050.0),
                last_step_ntp: Some(1_772_000_050.0),
            },
            sr_rejected: rejected,
            first_rejected_ntp: (rejected > 0).then_some(0.0),
            sr_age_s: Some(age),
        }
    };
    clock.observe("gaze", 0, 1, obs(11, 8, 5.02, 0, 1.4));
    clock.observe("video", 0, 2, obs(9, 8, 4.98, 1, 2.1));
    sess.stop().expect("footer.json is written");

    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(sess.session_dir.join("footer.json")).unwrap()
    ).unwrap();
    let dev = footer["devices"].as_array().unwrap()
        .iter().find(|d| d["device_id"] == 7).unwrap().clone();
    let media = dev["clock_sync"].as_array().unwrap();
    assert_eq!(media.len(), 2);
    assert_eq!(media[0]["stream"], "gaze");
    assert_eq!(media[0]["sr_accepted"], 11);
    assert_eq!(media[0]["sr_retained"], 8);
    assert!((media[0]["mean_sr_interval_s"].as_f64().unwrap() - 5.02).abs() < 1e-12);
    assert_eq!(media[0]["restarts"], 0);
    assert_eq!(media[1]["stream"], "video");
    assert_eq!(media[1]["sr_rejected"], 1);
    // A dead RTC decodes to 0 and NTP=0 to 2 085 978 496: the footer carries the value, not just
    // the count.
    assert_eq!(media[1]["first_rejected_ntp"], 0.0);
    assert_eq!(media[1]["worst_sr_age_s"], 2.1);
    // A confirmed step: the count plus the bracket shows which side of the discontinuity a row sits
    // on.
    assert_eq!(media[0]["steps_confirmed"], 1);
    assert_eq!(media[0]["first_step_ntp"], 1_772_000_050.0);

    std::fs::remove_dir_all(&base).ok();
}

/// Raw Sender-Report pairs reach the bundle as a sidecar, and the footer counts what each media
/// contributed (an unsampled media must not look silent).
#[test]
fn footer_writes_the_clock_pair_sidecar_and_counts_pairs_per_track() {
    use crate::clock::rtp_clock::ClockPair;
    let base = temp_base();
    let clock = std::sync::Arc::new(crate::telemetry::DeviceTelemetry::default());
    let mut reg = single_device_reg();
    reg[0].clock = clock.clone();
    let sess = Recording::new_in(
        base.clone(), Some("pairs".into()), reg,
    ).expect("create session");

    clock.observe("gaze", 0, 1, Default::default());
    clock.record_clock_pairs("gaze", 0, vec![
        ClockPair { device_s: 1_772_000_000.0, host_s: 1_772_000_000.013 },
        ClockPair { device_s: 1_772_000_005.0, host_s: 1_772_000_005.011 },
    ]);
    clock.observe("video", 0, 2, Default::default());
    clock.record_clock_pairs("video", 0, vec![
        ClockPair { device_s: 1_772_000_002.0, host_s: 1_772_000_002.020 },
    ]);
    sess.stop().expect("footer.json is written");

    let rows = read_jsonl(&device_dir(&sess, "Pupil Neon 1").join(CLOCK_PAIRS_FILE));
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["stream"], "gaze");
    assert_eq!(rows[0]["media"], 0);
    assert_eq!(rows[0]["device_s"], 1_772_000_000.0);
    assert!((rows[0]["host_s"].as_f64().unwrap() - 1_772_000_000.013).abs() < 1e-9);
    assert_eq!(rows[2]["stream"], "video");

    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(sess.session_dir.join("footer.json")).unwrap()
    ).unwrap();
    let dev = &footer["devices"][0];
    let media = dev["clock_sync"].as_array().unwrap();
    assert_eq!(media[0]["stream"], "gaze");
    assert_eq!(media[0]["pairs_recorded"], 2);
    assert_eq!(media[1]["pairs_recorded"], 1);
    assert_eq!(dev["integrity"]["clock_pairs_dropped"], 0);
    assert_eq!(dev["integrity"]["clock_pairs_io_failures"], 0);
    assert_eq!(dev["integrity"]["complete"], true);

    std::fs::remove_dir_all(&base).ok();
}

/// Each media's RTP accounting reaches the footer (`rtp_lost` tells radio-caused from
/// registration-caused pose gaps). No `transport` or `udp_fallback` field: UDP only.
#[test]
fn footer_records_each_medias_rtp_accounting() {
    use crate::device::RtpAccounting;
    let base = temp_base();
    let clock = std::sync::Arc::new(crate::telemetry::DeviceTelemetry::default());
    let mut reg = single_device_reg();
    reg[0].clock = clock.clone();
    let sess = Recording::new_in(
        base.clone(), Some("transport".into()), reg,
    ).expect("create session");

    clock.observe("gaze", 0, 1, Default::default());
    clock.observe_link("gaze", 0, RtpAccounting { rtp_received: 3000, rtp_lost: 4 });
    clock.observe("video", 0, 2, Default::default());
    clock.observe_link("video", 0, RtpAccounting { rtp_received: 9000, rtp_lost: 0 });
    sess.stop().expect("footer.json is written");

    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(sess.session_dir.join("footer.json")).unwrap()
    ).unwrap();
    let dev = &footer["devices"][0];
    let media = dev["clock_sync"].as_array().unwrap();
    assert_eq!(media[0]["stream"].as_str(), Some("gaze"));
    assert_eq!(media[0]["rtp_received"], 3000);
    assert_eq!(media[0]["rtp_lost"], 4);
    assert_eq!(media[1]["stream"].as_str(), Some("video"));
    assert_eq!(media[1]["rtp_lost"], 0);
    assert!(media[0].get("transport").is_none(), "3.18 dropped the transport field");
    assert!(dev["integrity"].get("udp_fallback").is_none(), "3.18 dropped the fallback field");

    std::fs::remove_dir_all(&base).ok();
}

/// Consumer rows land in their own session-level stream with the arrival stamp; footer totals count
/// them by kind, junk counted not stored.
#[test]
fn consumer_rows_land_in_their_own_stream_with_arrival_stamps_and_totals() {
    let base = temp_base();
    let sess = new_session(&base);
    let peer: std::sync::Arc<str> = "127.0.0.1:50000".into();
    let blank = ConsumerRow {
        kind: ConsumerRowKind::Pong,
        peer: peer.clone(),
        device_id: None,
        device_ts: None,
        recv_ms_k: None,
        done_ms_k: None,
        rtt_ms: None,
        raw: None,
    };
    let echo = |device_ts: f64, times: Option<(f64, f64)>| ConsumerRow {
        kind: ConsumerRowKind::Echo,
        device_id: Some(7),
        device_ts: Some(device_ts),
        recv_ms_k: times.map(|t| t.0),
        done_ms_k: times.map(|t| t.1),
        ..blank.clone()
    };
    sess.emit_consumer(1_772_000_000.010_1, echo(1_772_000_000.0, None));
    sess.emit_consumer(
        1_772_000_000.015_2,
        echo(1_772_000_000.005, Some((1_772_000_000_012.4, 1_772_000_000_012.9))),
    );
    sess.emit_consumer(1_772_000_000.5, ConsumerRow { rtt_ms: Some(0.31), ..blank.clone() });
    sess.emit_consumer(1_772_000_001.0, ConsumerRow {
        kind: ConsumerRowKind::Note,
        raw: Some(serde_json::json!({"type": "probe-geometry", "square_mm": {"x": 10, "y": 10, "w": 40, "h": 40}})),
        ..blank.clone()
    });
    sess.note_consumer_malformed();
    sess.note_consumer_lagged(40);
    sess.note_consumer_lagged(2);
    sess.stop().expect("footer.json is written");

    let rows = read_jsonl(&sess.session_dir.join(CONSUMER_FILE));
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0]["seq"], 0);
    assert_eq!(rows[0]["kind"], "echo");
    assert!(
        (rows[0]["wall_ts"].as_f64().unwrap() - 1_772_000_000.010_1).abs() < 1e-9,
        "wall_ts is the arrival stamp the caller supplied, not the write time"
    );
    assert_eq!(rows[0]["peer"], "127.0.0.1:50000");
    assert_eq!(rows[0]["device_id"], 7);
    assert_eq!(rows[0]["device_ts"], 1_772_000_000.0);
    assert!(rows[0]["recv_ms_k"].is_null(), "a plain echo carries no consumer clock");
    assert_eq!(rows[1]["recv_ms_k"], 1_772_000_000_012.4);
    assert_eq!(rows[1]["done_ms_k"], 1_772_000_000_012.9);
    assert_eq!(rows[2]["kind"], "pong");
    assert_eq!(rows[2]["rtt_ms"], 0.31);
    assert_eq!(rows[3]["kind"], "note");
    assert_eq!(rows[3]["raw"]["type"], "probe-geometry");

    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(sess.session_dir.join("footer.json")).unwrap()
    ).unwrap();
    let t = &footer["totals"];
    assert_eq!(t["consumer_rows"], 4);
    assert_eq!(t["echo_rows"], 2);
    assert_eq!(t["pong_rows"], 1);
    assert_eq!(t["note_rows"], 1);
    assert_eq!(t["consumer_malformed"], 1);
    assert_eq!(t["consumer_drops"], 0);
    assert_eq!(t["consumer_lagged"], 42, "summed over reports");
    assert_eq!(t["consumer_complete"], true, "a slow consumer leaves the file whole");

    std::fs::remove_dir_all(&base).ok();
}

/// Time Echo batches reach the footer with their sign stated; a device with no such service carries
/// an empty block, not a missing one.
#[test]
fn footer_records_time_echo_batches_as_device_minus_host() {
    use crate::telemetry::TimeEchoSample;
    let base = temp_base();
    let clock = std::sync::Arc::new(crate::telemetry::DeviceTelemetry::default());
    let mut reg = single_device_reg();
    reg[0].clock = clock.clone();
    let sess = Recording::new_in(
        base.clone(), Some("echo".into()), reg,
    ).expect("create session");

    clock.record_time_echo(TimeEchoSample {
        host_s: 1_772_000_060.0,
        offset_ms_min_rtt: 12.4,
        offset_ms_median: 12.9,
        rtt_ms_min: 4.1,
        n: 100,
        method: "test probe, device stamp in whole ms",
    });
    clock.note_time_echo_failure();
    for (i, rtt_ms) in [(0u8, 4.1), (1, 5.3)] {
        let t1 = 1_772_000_059.0 + f64::from(i) * 0.5;
        clock.record_probe_exchange(crate::device::ProbeExchangeRecord {
            host_send_s: t1,
            host_recv_s: t1 + rtt_ms / 1000.0,
            device_s: t1 + rtt_ms / 2000.0 + 0.0124,
            rtt_ms,
        });
    }
    sess.stop().expect("footer.json is written");

    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(sess.session_dir.join("footer.json")).unwrap()
    ).unwrap();
    let dev = &footer["devices"][0];
    let te = &dev["time_echo"];
    assert_eq!(te["sign"], "device_minus_host_ms");
    assert_eq!(te["method"], "test probe, device stamp in whole ms", "3.16: the probe names itself");
    assert_eq!(te["failures"], 1);
    assert_eq!(te["exchanges_recorded"], 2);
    let samples = te["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0]["offset_ms_min_rtt"], 12.4);
    assert_eq!(samples[0]["rtt_ms_min"], 4.1);
    assert_eq!(samples[0]["n"], 100);

    let rows = read_jsonl(&device_dir(&sess, "Pupil Neon 1").join(CLOCK_PROBE_FILE));
    assert_eq!(rows.len(), 2);
    assert!((rows[0]["host_send_s"].as_f64().unwrap() - 1_772_000_059.0).abs() < 1e-9);
    assert!((rows[1]["rtt_ms"].as_f64().unwrap() - 5.3).abs() < 1e-9);
    assert!((rows[1]["device_s"].as_f64().unwrap() - (1_772_000_059.5 + 0.00265 + 0.0124)).abs() < 1e-9);
    assert_eq!(dev["integrity"]["clock_probe_dropped"], 0);
    assert_eq!(dev["integrity"]["clock_probe_io_failures"], 0);

    std::fs::remove_dir_all(&base).ok();
}

/// A clean session must say it is clean: `integrity.complete` is the field an analyst checks first.
#[test]
fn footer_integrity_block_reports_a_clean_session_as_complete() {
    let base = temp_base();
    let sess = new_session(&base);
    sess.emit_gaze(7, dummy_gaze(1000.0));
    sess.stop().expect("footer.json is written");

    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(sess.session_dir.join("footer.json")).unwrap()
    ).unwrap();
    let integ = footer["devices"].as_array().unwrap()[0]["integrity"].clone();
    assert_eq!(integ["complete"], true);
    assert_eq!(integ["channel_overflow_drops"], 0);
    assert_eq!(integ["io_failures"], 0);
    assert_eq!(integ["writer_panicked"], false);
    assert_eq!(integ["truncated_streams"].as_array().unwrap().len(), 0);
    assert_eq!(footer["totals"]["journal_complete"], true);

    std::fs::remove_dir_all(&base).ok();
}

/// Samples the gaze queue evicted had arrived: the footer must not call the recording complete.
/// Counted from session start (telemetry is per activation).
#[test]
fn footer_integrity_block_counts_gaze_queue_drops_since_session_start_and_clears_complete() {
    let base = temp_base();
    let (norm, mm) = fake_targets();
    let telemetry = std::sync::Arc::new(crate::telemetry::DeviceTelemetry::default());
    for _ in 0..5 {
        telemetry.note_gaze_queue_drop();
    }
    let sess = Recording::new_in(
        base.clone(), Some("queue-drops".into()),
        vec![DeviceRegistration {
            device_id: 7,
            label: "Pupil Neon 1".into(),
            device_type: crate::device::DeviceType::Neon,
            hardware_id: "test-hw".into(),
            video_ext: "h264".into(),
            video_format: "h264-annex-b".into(),
            calibration: crate::camera::CalibrationData::identity(),
            configured_gaze_hz: None,
            surfaces: vec![crate::recording::SurfaceSnapshot { name: "Surface 1".into(), width_mm: 297.0, height_mm: 210.0, tag_ids: vec![], tag_layouts: vec![] }],
            validation_surface: 0,
            validation_targets_norm: norm,
            validation_targets_mm: mm,
            validation_accuracy_threshold_deg: crate::surface::DEFAULT_ACCURACY_THRESHOLD_DEG,
            clock: telemetry.clone(),
            log: std::sync::Arc::new(|_: u32, _: &str, _: &str, _| {}),
        }],
    ).expect("create session");

    sess.emit_gaze(7, dummy_gaze(1000.0));
    for _ in 0..3 {
        telemetry.note_gaze_queue_drop();
    }
    sess.stop().expect("footer.json is written");

    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(sess.session_dir.join("footer.json")).unwrap()
    ).unwrap();
    let integ = footer["devices"].as_array().unwrap()[0]["integrity"].clone();
    assert_eq!(integ["gaze_queue_drops"], 3, "this session's drops, not the activation's");
    assert_eq!(integ["complete"], false, "arrived data was lost, so the recording is not complete");
    assert_eq!(integ["channel_overflow_drops"], 0, "and it is not the evidence writer's overflow");

    std::fs::remove_dir_all(&base).ok();
}

/// Each of the four drops reaches the footer, counted since its session opened. Only a pump shed
/// and a raw NAL refused by the first hop (arrived data lost before writing) clear `complete`.
#[test]
fn footer_integrity_block_counts_the_four_drops_since_session_start() {
    let telemetry = std::sync::Arc::new(crate::telemetry::DeviceTelemetry::default());
    telemetry.note_pump_shed();
    telemetry.note_raw_nal_drop();
    telemetry.note_registration_handoff_drop();
    let integrity = |during: &dyn Fn(&Recording)| -> Value {
        let base = temp_base();
        let mut reg = single_device_reg();
        reg[0].clock = telemetry.clone();
        let sess = Recording::new_in(base.clone(), Some("drops".into()), reg).expect("create session");
        sess.emit_gaze(7, dummy_gaze(1000.0));
        during(&sess);
        sess.stop().expect("footer.json is written");
        let footer: Value = serde_json::from_str(
            &std::fs::read_to_string(sess.session_dir.join("footer.json")).unwrap()
        ).unwrap();
        std::fs::remove_dir_all(&base).ok();
        footer["devices"][0]["integrity"].clone()
    };

    let kept = integrity(&|sess| {
        telemetry.note_registration_handoff_drop();
        telemetry.note_registration_handoff_drop();
        for _ in 0..3 {
            sess.note_broadcast_fanin_drop(7);
        }
        sess.note_broadcast_fanin_drop(999); // not in this session: ignored
    });
    assert_eq!(kept["registration_handoff_drops"], 2, "this session's, not the activation's");
    assert_eq!(kept["broadcast_fanin_drops"], 3);
    assert_eq!(kept["pump_shed_packets"], 0);
    assert_eq!(kept["raw_nal_drops"], 0);
    assert_eq!(kept["complete"], true, "every recorded byte and row is in place");

    let shed = integrity(&|_| telemetry.note_pump_shed());
    assert_eq!((shed["pump_shed_packets"].as_u64(), shed["registration_handoff_drops"].as_u64()), (Some(1), Some(0)));
    assert_eq!(shed["complete"], false, "a shed packet had arrived and is not recorded");

    let raw = integrity(&|_| telemetry.note_raw_nal_drop());
    assert_eq!(raw["raw_nal_drops"], 1);
    assert_eq!(raw["complete"], false, "the video file is spliced");
}

/// The manifest carries no `sample_every_n` echo (it read as pose thinning that never happened).
#[test]
fn manifest_carries_no_sampling_or_retention_keys() {
    let base = temp_base();
    let sess = new_session(&base);
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(sess.session_dir.join("manifest.json")).unwrap()
    ).unwrap();
    assert!(manifest.get("sample_every_n").is_none());
    assert!(manifest.get("frame_retention").is_none());
    assert_eq!(manifest["schema_version"], crate::recording_format::FORMAT_VERSION);
    sess.stop().expect("footer.json is written");
    std::fs::remove_dir_all(&base).ok();
}

/// Samples the driver refused never reach the pipeline and leave no row: without this counter an
/// unreadable firmware variant looks like nobody wore the headset.
#[test]
fn footer_integrity_block_counts_driver_side_gaze_refusals() {
    let base = temp_base();
    let (norm, mm) = fake_targets();
    let telemetry = std::sync::Arc::new(crate::telemetry::DeviceTelemetry::default());
    let sess = Recording::new_in(
        base.clone(), Some("refusals".into()),
        vec![DeviceRegistration {
            device_id: 7,
            label: "Pupil Neon 1".into(),
            device_type: crate::device::DeviceType::Neon,
            hardware_id: "test-hw".into(),
            video_ext: "h264".into(),
            video_format: "h264-annex-b".into(),
            calibration: crate::camera::CalibrationData::identity(),
            configured_gaze_hz: None,
            surfaces: vec![crate::recording::SurfaceSnapshot { name: "Surface 1".into(), width_mm: 297.0, height_mm: 210.0, tag_ids: vec![], tag_layouts: vec![] }],
            validation_surface: 0,
            validation_targets_norm: norm,
            validation_targets_mm: mm,
            validation_accuracy_threshold_deg: crate::surface::DEFAULT_ACCURACY_THRESHOLD_DEG,
            clock: telemetry.clone(),
            log: std::sync::Arc::new(|_: u32, _: &str, _: &str, _| {}),
        }],
    ).expect("create session");

    for _ in 0..3 {
        telemetry.note_gaze_refusal(crate::telemetry::GazeRefusal::UnsupportedVariant);
    }
    telemetry.note_gaze_refusal(crate::telemetry::GazeRefusal::Unusable);
    sess.stop().expect("footer.json is written");

    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(sess.session_dir.join("footer.json")).unwrap()
    ).unwrap();
    let integ = footer["devices"].as_array().unwrap()[0]["integrity"].clone();
    assert_eq!(integ["gaze_refused_unsupported_variant"], 3);
    assert_eq!(integ["gaze_refused_unusable"], 1);
    assert_eq!(integ["gaze_queue_drops"], 0);
    assert_eq!(integ["complete"], true, "refusals are the driver's, not a loss of arrived data");
    // The two reasons stay apart: the remedies differ.
    assert_ne!(
        integ["gaze_refused_unsupported_variant"],
        integ["gaze_refused_unusable"]
    );

    std::fs::remove_dir_all(&base).ok();
}

/// The footer names the gaze payload variants this session received (Neon 65, 89 or 105 B); a
/// length seen before the session is not reported; a device that noted nothing (G3) reports `[]`.
#[test]
fn footer_reports_the_gaze_payload_lengths_this_session_received() {
    let base = temp_base();
    let (norm, mm) = fake_targets();
    let neon = std::sync::Arc::new(crate::telemetry::DeviceTelemetry::default());
    let other = std::sync::Arc::new(crate::telemetry::DeviceTelemetry::default());
    let reg = |device_id: u32, label: &str, clock: &std::sync::Arc<crate::telemetry::DeviceTelemetry>| DeviceRegistration {
        device_id,
        label: label.into(),
        device_type: crate::device::DeviceType::Neon,
        hardware_id: format!("hw-{device_id}"),
        video_ext: "h264".into(),
        video_format: "h264-annex-b".into(),
        calibration: crate::camera::CalibrationData::identity(),
        configured_gaze_hz: None,
        surfaces: vec![crate::recording::SurfaceSnapshot { name: "Surface 1".into(), width_mm: 297.0, height_mm: 210.0, tag_ids: vec![], tag_layouts: vec![] }],
        validation_surface: 0,
        validation_targets_norm: norm.clone(),
        validation_targets_mm: mm.clone(),
        validation_accuracy_threshold_deg: crate::surface::DEFAULT_ACCURACY_THRESHOLD_DEG,
        clock: clock.clone(),
        log: std::sync::Arc::new(|_: u32, _: &str, _: &str, _| {}),
    };
    neon.note_gaze_payload_len(65);
    let sess = Recording::new_in(
        base.clone(), Some("payloads".into()),
        vec![reg(7, "dev a", &neon), reg(8, "dev b", &other)],
    ).expect("create session");

    for len in [89usize, 89, 9, 105, 89] {
        neon.note_gaze_payload_len(len);
    }
    sess.stop().expect("footer.json is written");

    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(sess.session_dir.join("footer.json")).unwrap()
    ).unwrap();
    let devices = footer["devices"].as_array().unwrap();
    let by_id = |id: u32| devices.iter().find(|d| d["device_id"] == id).expect("device in footer");
    assert_eq!(by_id(7)["gaze_payload_bytes"], serde_json::json!([9, 89, 105]), "distinct, ascending, this session only");
    assert_eq!(by_id(8)["gaze_payload_bytes"], serde_json::json!([]));

    std::fs::remove_dir_all(&base).ok();
}

/// A session with no RTSP behind it records an empty list, not a plausible default.
#[test]
fn footer_clock_block_is_empty_when_no_track_ever_reported() {
    let base = temp_base();
    let sess = new_session(&base);
    sess.stop().expect("footer.json is written");

    let footer: Value = serde_json::from_str(
        &std::fs::read_to_string(sess.session_dir.join("footer.json")).unwrap()
    ).unwrap();
    let dev = footer["devices"].as_array().unwrap()[0].clone();
    assert_eq!(dev["clock_sync"].as_array().unwrap().len(), 0);

    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn emit_to_unknown_device_is_silently_ignored() {
    let base = temp_base();
    let sess = new_session(&base);
    // Device 999 was never registered: must not panic.
    sess.emit_pose(999, PoseRow {
        surface: 0,
        device_ts: DeviceTime(1.0),
        rvec: None, tvec: None, distance_mm: 0.0,
        detected_tag_ids: vec![], reproj_err_px: None, processing_ms: None,
        latency_ms: None, queue_ms: None, decode_ms: None, mailbox_ms: None, handoff_ms: None,
        tracked: None,
        forward_blur: None, fit_tag_count: None, pose_tag_count: None, image_motion_px: None,
    });
    sess.stop().expect("footer.json is written");
    std::fs::remove_dir_all(&base).ok();
}

/// A sample ranked onto another surface is captured as projected onto the validation surface
/// (dropping it would bias accuracy low); only when that projection is missing is it the validation
/// surface's registration loss. Disk row untouched.
#[test]
fn an_episode_captures_other_surface_samples_on_the_validation_surface() {
    let base = temp_base();
    let sess = new_session(&base); // device 7, validation surface 0
    assert!(sess.begin_validation_capture(7));
    let on_neighbour = |ts: f64| GazeRow { surface: Some(1), x_mm: Some(5.0), ..dummy_gaze(ts) };
    let reprojected = GazeRow { surface: Some(0), x_mm: Some(302.0), ..dummy_gaze(2.0) };
    sess.emit_gaze_with_validation_at(7, 2.0, on_neighbour(2.0), Some(reprojected));
    sess.emit_gaze_with_validation_at(7, 3.0, on_neighbour(3.0), None);
    sess.emit_gaze(7, GazeRow { surface: Some(0), ..dummy_gaze(4.0) });
    let ep = sess.end_validation_capture(7).expect("captured");
    assert_eq!(ep.gazes.len(), 3, "every sample stays in the episode's timeline");
    assert_eq!((ep.gazes[0].surface, ep.gazes[0].x_mm), (Some(0), Some(302.0)));
    assert!(ep.gazes[1].x_mm.is_none() && ep.gazes[1].used_pose_device_ts.is_none());
    assert_eq!(ep.gazes[2].x_mm, Some(100.0));
    sess.stop().expect("footer.json is written");
    std::fs::remove_dir_all(&base).ok();
}

/// A path separator or `..` in a label must not nest the session directory or leave the sessions
/// root; the manifest keeps it verbatim.
#[test]
fn a_session_label_with_path_characters_stays_one_directory_under_the_base() {
    for label in ["S01/02", "S01\\02", "S01\x002", "S01/../../escape", "a:b*c?\"<>|"] {
        let base = temp_base();
        let sess = Recording::new_in(base.clone(), Some(label.into()), single_device_reg()).unwrap();
        assert_eq!(sess.session_dir.parent(), Some(base.as_path()), "{label}: {}", sess.session_dir.display());
        let manifest: Value =
            serde_json::from_str(&std::fs::read_to_string(sess.session_dir.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["label"], label);
        sess.stop().expect("footer.json is written");
        std::fs::remove_dir_all(&base).ok();
    }
}

/// Same for a device label.
#[test]
fn a_device_label_with_path_characters_stays_one_directory_under_the_session() {
    for label in ["Neon/1", "Neon\\1", "..", ".", "a:b*c?"] {
        let base = temp_base();
        let mut regs = single_device_reg();
        regs[0].label = label.into();
        let sess = Recording::new_in(base.clone(), None, regs).unwrap();
        let devices = sess.session_dir.join("devices");
        let entries: Vec<_> = std::fs::read_dir(&devices).unwrap().flatten().map(|e| e.path()).collect();
        assert_eq!(entries.len(), 1, "{label}: {entries:?}");
        assert!(entries[0].join(GAZES_FILE).exists(), "{label}: {entries:?}");
        sess.stop().expect("footer.json is written");
        std::fs::remove_dir_all(&base).ok();
    }
}

fn session_folders(base: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(base).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default()
}

/// The second device's stream cannot be created ('x/y' is no file name) while the first writer
/// runs: the open fails and leaves no folder.
#[test]
fn a_failed_open_leaves_no_folder() {
    let base = temp_base();
    let mut regs = two_device_regs();
    regs[1].video_ext = "x/y".into();

    let err = Recording::new_in(base.clone(), None, regs);

    assert!(err.is_err(), "the second device's video file cannot open");
    assert!(base.is_dir(), "the base dir stays");
    assert!(session_folders(&base).is_empty(), "no session folder: {:?}", session_folders(&base));
    std::fs::remove_dir_all(&base).ok();
}

/// A panic after the first writer started: unwinding joins it, then removes the folder.
#[test]
fn an_open_that_panics_leaves_no_folder() {
    let base = temp_base();
    let open = {
        let base = base.clone();
        std::panic::catch_unwind(move || {
            opening::PANIC_AFTER_FIRST_WRITER.with(|p| p.set(true));
            let r = Recording::new_in(base, None, two_device_regs());
            opening::PANIC_AFTER_FIRST_WRITER.with(|p| p.set(false));
            r
        })
    };
    opening::PANIC_AFTER_FIRST_WRITER.with(|p| p.set(false));

    assert!(open.is_err(), "the seam panics");
    assert!(base.is_dir(), "the base dir stays");
    assert!(session_folders(&base).is_empty(), "no session folder: {:?}", session_folders(&base));
    std::fs::remove_dir_all(&base).ok();
}

/// Rows on every stream, then discard: every writer joined (Windows: removal under an open handle
/// fails), no footer, no folder.
#[test]
fn a_discarded_recording_leaves_no_folder() {
    let base = temp_base();
    let sess = new_session(&base);
    let dir = sess.session_dir.clone();
    sess.emit_pose(7, PoseRow {
        surface: 0,
        device_ts: DeviceTime(100.5),
        rvec: Some([0.0, 0.0, 0.0]),
        tvec: Some([0.0, 0.0, 500.0]),
        distance_mm: 500.0,
        detected_tag_ids: vec![0, 1, 2, 3],
        reproj_err_px: Some(0.2),
        processing_ms: Some(3.7),
        latency_ms: None, queue_ms: None, decode_ms: None, mailbox_ms: None, handoff_ms: None,
        tracked: None,
        forward_blur: None, fit_tag_count: None, pose_tag_count: Some(4), image_motion_px: None,
    });
    sess.emit_gaze(7, dummy_gaze(100.5));
    sess.emit_video(7, nal(5, 100), Some(DeviceTime(100.5)), false);
    sess.emit_journal(JournalEvent::SegmentStart { kind: "trial".into() }).expect("journal row");
    sess.emit_consumer(1_772_000_000.0, ConsumerRow {
        kind: ConsumerRowKind::Pong,
        peer: "127.0.0.1:50000".into(),
        device_id: None,
        device_ts: None,
        recv_ms_k: None,
        done_ms_k: None,
        rtt_ms: Some(0.3),
        raw: None,
    });
    assert!(dir.is_dir());

    sess.discard().expect("the folder is removed");

    assert!(!dir.exists(), "no folder, so no footer either");
    assert!(base.is_dir(), "the base dir stays");
    std::fs::remove_dir_all(&base).ok();
}

/// A folder already at the session's name is not this open's: neither written into nor removed.
#[test]
fn an_existing_session_folder_is_neither_reused_nor_removed() {
    let base = temp_base();
    let dir = base.join("20261106_120000_taken0000");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("marker.txt"), "someone else's").unwrap();

    let open = Recording::open_at(&dir, "0".repeat(36), None, &single_device_reg(), &SessionPipelineMeta::default());

    assert!(open.is_err(), "an existing folder is refused");
    assert_eq!(std::fs::read_to_string(dir.join("marker.txt")).unwrap(), "someone else's");
    let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(entries.len(), 1, "nothing written into it: {entries:?}");
    std::fs::remove_dir_all(&base).ok();
}

/// The manifest's version string is the one the gate calls current (that the reader opens it: `gazedeck-analysis` `recorder_tests`).
#[test]
fn current_format_matches_written() {
    use crate::recording_format::{FormatVersion, FORMAT_VERSION, MANIFEST_FILE};
    assert_eq!(FormatVersion::parse(FORMAT_VERSION), Some(FormatVersion::CURRENT));
    let base = temp_base();
    let sess = new_session(&base);
    sess.stop().expect("footer.json is written");
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(sess.session_dir.join(MANIFEST_FILE)).unwrap()).unwrap();
    assert_eq!(written["schema_version"], serde_json::json!(FormatVersion::CURRENT.to_string()));
    std::fs::remove_dir_all(&base).ok();
}

/// manifest.json is written atomically: no temp file stays beside it (that the reader opens the
/// started session: `gazedeck-analysis` `recorder_tests`).
#[test]
fn a_started_recording_leaves_no_temp_file_beside_the_manifest() {
    let base = temp_base();
    let sess = Recording::new_in_meta(
        base.clone(), Some("trial".into()), two_device_regs(), SessionPipelineMeta::default(),
    ).unwrap();
    let names: Vec<String> = std::fs::read_dir(&sess.session_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.iter().any(|n| n == "manifest.json"), "{names:?}");
    assert!(!names.iter().any(|n| n.starts_with(".manifest.json.") || n.ends_with(".tmp")), "{names:?}");
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(sess.session_dir.join("manifest.json")).unwrap()).unwrap();
    assert!(written["session_id"].is_string(), "{written}");
    sess.stop().expect("footer.json is written");
    std::fs::remove_dir_all(&base).ok();
}
