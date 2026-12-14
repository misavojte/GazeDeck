//! Recording writers shared by the library's offline tests, the DTO sample catalogue and the CLI's tests (`#[path]`-included there).

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use gazedeck_app::config::StudyProfile;
use gazedeck_core::clock::DeviceTime;
use gazedeck_core::device::DeviceType;
use gazedeck_core::recording::JOURNAL_FILE;
use gazedeck_core::recording_format::{GazeRow, JournalEvent, PoseRow};

// A recording the export can write: H.264 parameter sets and slices (the bytes core's export
// tests use), 60 frames at 30 Hz from device 1000 s, a few gaze rows, a clock probe.
const SPS: [u8; 14] = [0x67, 0x42, 0x80, 0x1f, 0xda, 0x01, 0x90, 0x09, 0x7a, 0x01, 0xb4, 0x28, 0x4d, 0x40];
const PPS: [u8; 4] = [0x68, 0xce, 0x06, 0xf2];
const IDR: [u8; 3] = [0x65, 0x88, 0x10];
const P: [u8; 3] = [0x41, 0xe0, 0x10];

pub(crate) fn write_zst(path: &Path, rows: &[serde_json::Value]) {
    let mut enc = zstd::stream::write::Encoder::new(std::fs::File::create(path).unwrap(), 3).unwrap();
    for r in rows {
        writeln!(enc, "{r}").unwrap();
    }
    enc.finish().unwrap();
}

/// Write into `dir` a complete recording of device 1 (`cam-1`) in this build's format, without
/// journal or validation artefacts: video and index, an empty pose stream, five gaze rows, a
/// clock probe, a manifest with calibration and one surface.
pub(crate) fn write_exportable(dir: &Path) {
    use gazedeck_core::recording_format::{CLOCK_PROBE_FILE, GAZES_FILE, MANIFEST_FILE, POSES_FILE, VIDEO_INDEX_FILE};
    let dev = dir.join("devices").join("cam-1");
    std::fs::create_dir_all(&dev).unwrap();
    let (mut video, mut index) = (Vec::new(), Vec::new());
    for i in 0..60u32 {
        let offset = video.len();
        let nals: &[&[u8]] = if i == 0 { &[&SPS, &PPS, &IDR] } else { &[&P] };
        for nal in nals {
            video.extend_from_slice(&[0, 0, 0, 1]);
            video.extend_from_slice(nal);
        }
        index.push(serde_json::json!({
            "seq": i, "device_ts": 1000.0 + f64::from(i) / 30.0, "offset": offset,
            "len": video.len() - offset, "keyframe": i == 0, "gap_before": false,
        }));
    }
    std::fs::write(dev.join("video.h264"), video).unwrap();
    write_zst(&dev.join(VIDEO_INDEX_FILE), &index);
    write_zst(&dev.join(POSES_FILE), &[]);
    let probe: Vec<serde_json::Value> = (0..10)
        .map(|k| {
            let send = 99.0 + f64::from(k) * 0.5;
            serde_json::json!({"host_send_s": send, "host_recv_s": send + 0.002, "device_s": send + 900.001, "rtt_ms": 2.0})
        })
        .collect();
    write_zst(&dev.join(CLOCK_PROBE_FILE), &probe);
    let gazes: Vec<serde_json::Value> = (0..5)
        .map(|k| {
            let d = 1000.0 + f64::from(k) * 0.1;
            serde_json::json!({
                "seq": k, "wall_ts": d - 900.0, "device_ts": d, "x_px": 1.0, "y_px": 1.0, "raw_x_norm": 0.5,
                "raw_y_norm": 0.25, "valid": true, "dropped_by_freshness": false,
            })
        })
        .collect();
    write_zst(&dev.join(GAZES_FILE), &gazes);
    let manifest = serde_json::json!({
        "session_id": "a27", "schema_version": gazedeck_core::recording_format::FORMAT_VERSION, "profile": {"name": "Study", "validation_enabled": true},
        "devices": [{
            "device_id": 1, "label": "Cam 1", "directory": "cam-1", "device_type": "test_tracker", "hardware_id": "abc",
            "streams": [{"file": "video.h264", "format": "h264-annex-b", "kind": "video"}],
            "calibration": {
                "camera_matrix_row_major": [886.5, 0.0, 805.0, 0.0, 887.0, 603.5, 0.0, 0.0, 1.0],
                "distortion_coefficients": [-0.1, 0.1, 0.0, 0.0, 0.0, 0.2, 0.05, 0.025],
                "distortion_model": "BrownConrady",
                "scene_camera_width_px": 1600, "scene_camera_height_px": 1200,
                "rolling_shutter_readout_s": 0.025, "source": "device"
            },
            "surfaces": [{
                "id": 0, "name": "Screen", "width_mm": 345.0, "height_mm": 188.4, "tag_ids": [0, 1],
                "tag_layouts": [
                    {"id": 0, "corners_mm": [[10.0, 10.0], [40.0, 10.0], [40.0, 40.0], [10.0, 40.0]]},
                    {"id": 1, "corners_mm": [[300.0, 10.0], [330.0, 10.0], [330.0, 40.0], [300.0, 40.0]]}
                ]
            }],
            "validation_targets_norm": [{ "x_norm": 0.5, "y_norm": 0.5, "label": "T1" }],
        }]
    });
    std::fs::write(dir.join(MANIFEST_FILE), manifest.to_string()).unwrap();
}

/// A port `profile_check` accepts (create and import refuse 0); test builds bind it ephemerally
/// (`broadcast::bind_port`). Below every OS's ephemeral range, so no test's free port is it.
pub(crate) const TEST_BCAST_PORT: u16 = 30_001;

/// A profile that loads (two tags, validation targets) and passes the new-profile check.
pub(crate) fn plain_profile(name: &str) -> StudyProfile {
    let square = |x: f32, y: f32| {
        vec![
            nalgebra::Point2::new(x, y),
            nalgebra::Point2::new(x + 20.0, y),
            nalgebra::Point2::new(x + 20.0, y + 20.0),
            nalgebra::Point2::new(x, y + 20.0),
        ]
    };
    let surface = gazedeck_core::surface::Surface {
        tag_layouts: std::collections::HashMap::from([(0, square(0.0, 0.0)), (1, square(200.0, 150.0))]),
        ..gazedeck_core::surface::Surface::default()
    };
    StudyProfile {
        name: name.into(),
        surfaces: gazedeck_core::surface::SurfaceSet::single(surface),
        bcast_port: TEST_BCAST_PORT,
        is_locked: true,
        ..StudyProfile::default()
    }
}

/// Record a session of `p` with `devices` Neon devices into `sessions` through core's own writer; returns its folder.
pub(crate) fn record(sessions: &Path, p: &StudyProfile, devices: u32) -> PathBuf {
    record_trackers(sessions, p, &vec![DeviceType::Neon; devices as usize])
}

/// Record a session of `p` with one device per tracker (device ids 10, 11, ..) into `sessions` through core's own writer; returns its folder.
/// Registrations mirror `GazeDeck::open_recording` (session/mod.rs) by hand; the manifest `pipeline` block is pinned equal to its by `session::tests::the_manifest_records_the_gates_the_live_stage_runs`.
pub(crate) fn record_trackers(sessions: &Path, p: &StudyProfile, trackers: &[DeviceType]) -> PathBuf {
    use gazedeck_core::recording::{DeviceRegistration, Recording, SessionPipelineMeta, SurfaceSnapshot};
    let (vindex, vsurf) = p.surfaces.validation_surface().expect("a validation surface");
    let regs = (0u32..)
        .zip(trackers)
        .map(|(i, &tracker)| DeviceRegistration {
            device_id: 10 + i,
            label: format!("{tracker:?} {i}"),
            device_type: tracker,
            hardware_id: format!("hw-{i}"),
            video_ext: "h264".into(),
            video_format: "h264-annex-b".into(),
            calibration: gazedeck_core::camera::CalibrationData::identity(),
            configured_gaze_hz: None,
            surfaces: p.surfaces.as_slice().iter().map(SurfaceSnapshot::of).collect(),
            validation_surface: vindex,
            validation_targets_norm: vsurf.validation_targets.clone(),
            validation_targets_mm: vsurf.validation_targets_mm(),
            validation_accuracy_threshold_deg: vsurf.accuracy_threshold_deg(),
            clock: Default::default(),
            log: std::sync::Arc::new(|_: u32, _: &str, _: &str, _| {}),
        })
        .collect();
    let meta = SessionPipelineMeta {
        live: Some(gazedeck_core::recording_format::LiveConfig {
            detection: p.detection_config.clone(),
            projection: gazedeck_core::projection::ProjectionConfig::for_live(&p.detection_config),
            decode: gazedeck_core::decode::DecodeConfig::default(),
        }),
        max_pose_age_ms: Some(p.detection_config.max_pose_age_ms),
        profile: gazedeck_core::recording_format::ManifestProfile {
            id: Some(p.id.clone()),
            name: Some(p.name.clone()),
            validation_enabled: p.validation_enabled,
        },
    };
    let rec = Recording::new_in_meta(sessions.to_path_buf(), Some("p".into()), regs, meta).unwrap();
    rec.stop().unwrap();
    rec.session_dir.clone()
}

/// Change the recorded manifest of `dir` in place.
pub(crate) fn edit_manifest(dir: &Path, f: impl FnOnce(&mut Value)) {
    let path = dir.join("manifest.json");
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    f(&mut v);
    std::fs::write(path, v.to_string()).unwrap();
}

/// A current-format device `integrity` block.
pub(crate) fn device_integrity(complete: bool, io_failures: u64, overflow: u64) -> Value {
    json!({
        "complete": complete, "io_failures": io_failures, "truncated_streams": [], "writer_panicked": false,
        "channel_overflow_drops": overflow, "gaze_queue_drops": 0, "pump_shed_packets": 0, "raw_nal_drops": 0,
        "registration_handoff_drops": 0, "broadcast_fanin_drops": 0,
    })
}

/// A footer `q3_data_loss` block: 1000 samples, none lost.
pub(crate) fn clean_loss() -> Value {
    loss_block(1000, 0, 0, 0)
}

/// A footer `time_echo` block: one batch of ten, its warm-up raw too.
pub(crate) fn probe_answered() -> Value {
    json!({
        "sign": "device_minus_host_ms", "method": "time_echo_ms", "failures": 0, "exchanges_recorded": 11,
        "samples": [{"host_s": 1.7e9, "offset_ms_min_rtt": 1.0, "offset_ms_median": 1.1, "rtt_ms_min": 4.0, "n": 10}],
    })
}

/// A footer `q3_data_loss` block with these counts.
pub(crate) fn loss_block(samples: u64, c1: u64, c2: u64, c3: u64) -> Value {
    json!({
        "samples": samples, "c1_tracker_invalid": c1, "c2_registration_failed": c2, "c3_dropped_by_freshness": c3,
        "validity_unknown": 0,
    })
}

/// A current-format footer: one device per `integrity` block, the journal flag as given.
pub(crate) fn footer(devices: &[Value], journal_complete: bool) -> Value {
    json!({
        "event": "session_stopped",
        "totals": {
            "journal_complete": journal_complete, "journal_io_failures": u64::from(!journal_complete),
            "journal_truncated": false, "consumer_complete": true,
        },
        "devices": devices.iter().enumerate().map(|(i, integ)| json!({
            "device_id": i + 1, "label": format!("Neon {}", i + 1), "integrity": integ, "q3_data_loss": clean_loss(),
        })).collect::<Vec<_>>(),
    })
}
/// How an episode scores.
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    /// Every target matched in time, within threshold: `all_matched`, usable.
    Pass,
    /// No target matched: `none_matched`.
    Fail,
    /// Points step 0.5 s for three targets: `points_step_short`.
    Rushed,
    /// Every target matched, no accuracy and no threshold recorded: `all_matched`, not usable.
    Old,
    /// The closest pair under the needed angle: `beyond_layout_reach`.
    BeyondReach,
}

pub(crate) fn artefact(id: &str, device_id: u32, completed_at: &str, kind: Kind) -> String {
    let matched = !matches!(kind, Kind::Fail);
    let acc = if matches!(kind, Kind::Old) || !matched { serde_json::Value::Null } else { serde_json::json!(0.7) };
    let target = |label: &str| {
        serde_json::json!({
            "label": label, "acc_x_deg": acc, "acc_y_deg": acc, "acc_deg": acc, "rms_x_deg": acc, "rms_y_deg": acc,
            "rms_deg": acc, "std_x_deg": acc, "std_y_deg": acc, "std_deg": acc, "data_loss_pct": 1.0,
            "matched_fixation": matched, "match_distance_mm": 5.0, "fixation_duration_ms": 800.0,
            "offset_x_mm": 1.0, "offset_y_mm": 1.0,
        })
    };
    let points = if matches!(kind, Kind::Rushed) { [100.0, 100.5] } else { [100.0, 110.0] };
    let mut device = serde_json::json!({
        "device_id": device_id, "device_label": "Neon", "targets": [target("T1"), target("T2"), target("T3")],
        "overall_data_loss_pct": 0.0, "loss_tracker_pct": 0.0, "loss_freshness_pct": 0.0, "loss_registration_pct": 0.0,
        "loss_missing_pct": 0.0, "loss_of_received_pct": 0.0, "n_expected_samples": 1000, "gaze_rate_hz": 200.0,
        "classifier_rate_hz": 200.0, "n_samples": 1000, "n_fixations": 3, "n_eligible_fixations": 3, "dist_lim_mm": 25.0,
        "classifier_distance_mm": 600.0, "layout_max_distance_mm": 1000.0, "classifier_distance_measured": true,
        "global_shift_applied": false, "capture_truncated": false, "lag": null,
        "nod_boundary": "marked", "points_window": points, "nod_window": null,
    });
    let d = device.as_object_mut().unwrap();
    if !matches!(kind, Kind::Old) {
        d.insert("accuracy_threshold_deg".into(), serde_json::json!(1.5));
    }
    if matches!(kind, Kind::BeyondReach) {
        d.insert("layout_min_angle_deg".into(), serde_json::json!(1.0));
        d.insert("layout_needed_angle_deg".into(), serde_json::json!(2.0));
    }
    serde_json::json!({
        "episode_id": id, "device_id": device_id, "completed_at": completed_at, "target_count": 3,
        "config": gazedeck_core::validation::ValidationConfig::default(), "device": device,
    })
    .to_string()
}


/// A journal: `in_force` `(device, lag_ms, episode)` as the recording's first rows (`SceneLagInForce`, as the writer puts them), then each
/// episode started on its device and completed, in this order; `lags` name the episodes whose nod put a lag on the live gaze.
pub(crate) fn journal(dir: &Path, in_force: &[(u32, f64, Option<&str>)], episodes: &[(&str, u32)], lags: &[&str]) {
    let mut rows: Vec<Value> = in_force
        .iter()
        .map(|(device, lag_ms, episode)| serde_json::json!({ "type": "SceneLagInForce", "device_id": device, "lag_ms": lag_ms, "episode_id": episode }))
        .collect();
    for (id, device) in episodes {
        rows.push(serde_json::json!({ "type": "ValidationStart", "episode_id": id, "device_id": device }));
        rows.push(serde_json::json!({ "type": "ValidationComplete", "episode_id": id }));
        if lags.contains(id) {
            rows.push(serde_json::json!({
                "type": "SceneLagApplied", "device_id": device, "episode_id": id,
                "lag_ms": 20.0, "ci_low_ms": 15.0, "ci_high_ms": 25.0,
            }));
        }
    }
    for (seq, r) in rows.iter_mut().enumerate() {
        let o = r.as_object_mut().unwrap();
        o.insert("seq".into(), serde_json::json!(seq));
        o.insert("wall_ts".into(), serde_json::json!(1000.0 + seq as f64));
    }
    write_zst(&dir.join(JOURNAL_FILE), &rows);
}

/// Append interval of [`growing_folder`].
pub(crate) const APPEND: Duration = Duration::from_millis(100);

/// A folder as a recording in progress writes it: a stream under `devices/<label>/` (video's depth) appended every [`APPEND`]
/// until a footer; appends skip while the returned flag is set.
pub(crate) fn growing_folder(sessions: &Path, name: &str) -> (PathBuf, Arc<AtomicBool>) {
    let dir = sessions.join(name);
    let stream = dir.join("devices").join("neon");
    std::fs::create_dir_all(&stream).unwrap();
    let file = stream.join("gazes.part");
    std::fs::write(&file, b"x").unwrap();
    let pause = Arc::new(AtomicBool::new(false));
    let (footer, paused) = (dir.join(gazedeck_core::recording_format::FOOTER_FILE), pause.clone());
    // Appends only, never creates: a removed folder ends the thread instead of coming back under `remove_dir_all`.
    std::thread::spawn(move || {
        while !footer.exists() {
            std::thread::sleep(APPEND);
            if paused.load(Ordering::Relaxed) {
                continue;
            }
            let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(&file) else { return };
            if f.write_all(b"x").is_err() {
                return;
            }
        }
    });
    (dir, pause)
}

pub(crate) fn write_zst_jsonl<T: serde::Serialize>(path: &Path, rows: &[(f64, T)]) {
    let mut enc = zstd::stream::write::Encoder::new(std::fs::File::create(path).unwrap(), 3).unwrap();
    for (seq, (wall_ts, row)) in rows.iter().enumerate() {
        let mut v = serde_json::to_value(row).unwrap();
        v["seq"] = serde_json::json!(seq);
        v["wall_ts"] = serde_json::json!(wall_ts);
        writeln!(enc, "{v}").unwrap();
    }
    enc.finish().unwrap();
}

fn gaze_row(device_ts: f64, x_mm: f64, y_mm: f64) -> GazeRow {
    GazeRow {
        surface: None, surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(device_ts),
        x_px: 0.0, y_px: 0.0, valid: Some(true), source_seq: None,
        raw_x_norm: 0.5, raw_y_norm: 0.5, eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: Some(DeviceTime(0.0)), interpolated_to_device_ts: None,
        x_norm: Some(0.5), y_norm: Some(0.5), x_mm: Some(x_mm), y_mm: Some(y_mm),
        dropped_by_freshness: false, refusal: None, carried_deg: None, latency_ms: Some(2.0),
    }
}

fn pose_row(device_ts: f64) -> PoseRow {
    PoseRow {
        surface: 0, device_ts: DeviceTime(device_ts),
        rvec: Some([0.0, 0.0, 0.0]), tvec: Some([0.0, 0.0, 600.0]), distance_mm: 600.0,
        detected_tag_ids: vec![0, 1, 2, 3], reproj_err_px: Some(0.1), processing_ms: Some(1.0),
        latency_ms: None, queue_ms: None, decode_ms: None, mailbox_ms: None, handoff_ms: None,
        tracked: None, forward_blur: None, fit_tag_count: None, pose_tag_count: Some(4),
        image_motion_px: None,
    }
}

/// Four 1 s fixations at 200 Hz, 40 mm apart, 20 ms saccades between. The
/// journal brackets the last two in a completed validation episode.
pub(crate) fn write_recording(dir: &Path) {
    write_recording_with(dir, None);
}

/// As [`write_recording`], with a manifest surface of `size` (mm) when given.
pub(crate) fn write_recording_with(dir: &Path, size: Option<(f64, f64)>) {
    write_recording_at(dir, size, 0.0);
}

/// As [`write_recording_with`], every device and wall time `start` s later: a recording whose time origin is not 0.
pub(crate) fn write_recording_at(dir: &Path, size: Option<(f64, f64)>, start: f64) {
    let device_dir = dir.join("devices").join("neon");
    std::fs::create_dir_all(&device_dir).unwrap();
    let mut gazes = Vec::new();
    let mut t = start;
    let row = |t: f64, x: f64, y: f64| GazeRow { used_pose_device_ts: Some(DeviceTime(start)), ..gaze_row(t, x, y) };
    for k in 0..4 {
        let (x, y) = (10.0 + 40.0 * f64::from(k), 10.0);
        for i in 0..200 {
            let j = ((f64::from(i) * 12.9898).sin() * 43758.5453).fract() - 0.5;
            gazes.push((t, row(t, x + j, y - j)));
            t += 0.005;
        }
        for s in 1..=4 {
            gazes.push((t, row(t, x + 8.0 * f64::from(s), y)));
            t += 0.005;
        }
    }
    let episode_start = gazes[2 * 204].0 - 0.001;
    let end = t + 1.0;
    write_zst_jsonl(&device_dir.join(gazedeck_core::recording_format::GAZES_FILE), &gazes);
    write_zst_jsonl(&device_dir.join(gazedeck_core::recording_format::POSES_FILE), &[(start, pose_row(start))]);
    write_zst_jsonl(
        &dir.join(gazedeck_core::recording_format::JOURNAL_FILE),
        &[
            (episode_start, JournalEvent::ValidationStart { episode_id: "ep-1".into(), device_id: 7 }),
            (end, JournalEvent::ValidationComplete { episode_id: "ep-1".into() }),
        ],
    );
    let mut manifest = serde_json::json!({
        "session_id": "m17", "schema_version": gazedeck_core::recording_format::FORMAT_VERSION, "label": "m17", "started_at": "2026-11-06T00:00:00+00:00",
        "devices": [{ "device_id": 7, "label": "Neon", "directory": "neon" }],
    });
    if let Some((w, h)) = size {
        manifest["devices"][0]["surfaces"] = serde_json::json!([{ "name": "Wall", "width_mm": w, "height_mm": h }]);
    }
    std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
}
