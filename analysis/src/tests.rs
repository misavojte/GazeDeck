//! Integration test: a real evidence-session directory (hand-written gz files as `Enveloped` rows) read back through [`super::recorded_session::RecordedSession::open`] and [`super::fixations::classify_session`], checked bit-for-bit against calling the classifier directly on the same rows.
//!
//! Hand-written files instead of `Recording`: the writer stamps `wall_ts` from the host wall clock (ms) and stimulus slicing is half-open on it, so a tight `emit_gaze` loop can share a millisecond with `ValidationComplete` and clip samples non-deterministically. Direct files are deterministic and still exercise the real read path.

use std::fs::File;
use gazedeck_core::clock::DeviceTime;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::Serialize;
use uuid::Uuid;
use gazedeck_core::recording_format::{GazeRow, JournalEvent, PoseRow};
use gazedeck_core::validation::capture_to_samples;
use gazedeck_core::validation::i2mc::classify as i2mc_classify;

use super::fixations::{classify_session, EventRow, EyeMovementType, OfflineFixationConfig};
use super::recorded_session::RecordedSession;


pub(super) fn write_zst_jsonl<T: Serialize>(path: &Path, rows: &[(u64, f64, T)]) {
    let file = File::create(path).unwrap();
    let mut enc = zstd::stream::write::Encoder::new(file, 3).unwrap();
    for (seq, wall_ts, row) in rows {
        let env = gazedeck_core::recording_format::Enveloped { seq: *seq, wall_ts: *wall_ts, row };
        writeln!(enc, "{}", serde_json::to_string(&env).unwrap()).unwrap();
    }
    enc.finish().unwrap();
}

pub(super) fn jitter(i: usize, scale: f64) -> (f64, f64) {
    let a = ((i as f64 * 12.9898).sin() * 43758.5453).fract();
    let b = ((i as f64 * 78.233).sin() * 12345.6789).fract();
    ((a - 0.5) * scale, (b - 0.5) * scale)
}

/// One probe exchange at host time `host` (2 ms round trip) reading `offset` s of device minus host.
pub(super) fn probe_row(host: f64, offset: f64) -> gazedeck_core::recording_format::ClockProbeRow {
    gazedeck_core::recording_format::ClockProbeRow { host_send_s: host - 0.001, host_recv_s: host + 0.001, device_s: host + offset, rtt_ms: 2.0 }
}

pub(super) fn gaze_row(device_ts: f64, x_mm: f64, y_mm: f64) -> GazeRow {
    GazeRow {
        surface: None,
        surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(device_ts),
        x_px: 0.0,
        y_px: 0.0,
        valid: Some(true),
        source_seq: None,
        raw_x_norm: 0.5,
        raw_y_norm: 0.5,
        eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: Some(DeviceTime(0.0)),
        interpolated_to_device_ts: None,
        x_norm: Some(0.5),
        y_norm: Some(0.5),
        x_mm: Some(x_mm),
        y_mm: Some(y_mm),
        dropped_by_freshness: false, refusal: None,
        carried_deg: None,
        latency_ms: Some(2.0),
    }
}

pub(super) fn pose_row(device_ts: f64) -> PoseRow {
    PoseRow {
        surface: 0,
        device_ts: DeviceTime(device_ts),
        rvec: Some([0.0, 0.0, 0.0]),
        tvec: Some([0.0, 0.0, 600.0]),
        distance_mm: 600.0,
        detected_tag_ids: vec![0, 1, 2, 3],
        reproj_err_px: Some(0.1),
        processing_ms: Some(1.0),
        latency_ms: None, queue_ms: None, decode_ms: None, mailbox_ms: None, handoff_ms: None,
        tracked: None,
        forward_blur: None, fit_tag_count: None, pose_tag_count: Some(4), image_motion_px: None,
    }
}

/// Three planted fixations separated by 20 ms saccades, 200 Hz, 600 mm, as `i2mc.rs`'s classifier test trace.
pub(super) fn three_fixation_trace() -> Vec<GazeRow> {
    let mut gazes = Vec::new();
    let mut t = 0.0;
    let dt = 1.0 / 200.0;
    let mut i = 0usize;
    for _ in 0..200 {
        let (jx, jy) = jitter(i, 4.0);
        gazes.push(gaze_row(t, 10.0 + jx, 10.0 + jy));
        t += dt;
        i += 1;
    }
    for k in 1..=4 {
        let alpha = f64::from(k) / 5.0;
        gazes.push(gaze_row(t, 10.0 + alpha * 40.0, 10.0 + alpha * 40.0));
        t += dt;
        i += 1;
    }
    for _ in 0..200 {
        let (jx, jy) = jitter(i, 4.0);
        gazes.push(gaze_row(t, 50.0 + jx, 50.0 + jy));
        t += dt;
        i += 1;
    }
    for k in 1..=4 {
        let alpha = f64::from(k) / 5.0;
        gazes.push(gaze_row(t, 50.0 + alpha * 50.0, 50.0 - alpha * 40.0));
        t += dt;
        i += 1;
    }
    for _ in 0..200 {
        let (jx, jy) = jitter(i, 4.0);
        gazes.push(gaze_row(t, 100.0 + jx, 10.0 + jy));
        t += dt;
        i += 1;
    }
    gazes
}

/// Write a session directory by hand: `manifest.json`, one device's `gazes.jsonl.gz` / `poses.jsonl.gz`, and `journal.jsonl.gz` with a `ValidationStart`/`ValidationComplete` pair bracketing the trace. `wall_ts` equals `device_ts`.
pub(super) fn write_session(dir: &Path, gazes: &[GazeRow], poses: &[PoseRow]) {
    let device_dir = dir.join("devices").join("pupil-neon-1");
    std::fs::create_dir_all(&device_dir).unwrap();

    let gaze_rows: Vec<(u64, f64, GazeRow)> =
        gazes.iter().enumerate().map(|(i, g)| (i as u64, g.device_ts.secs(), g.clone())).collect();
    write_zst_jsonl(&device_dir.join(gazedeck_core::recording_format::GAZES_FILE), &gaze_rows);

    let pose_rows: Vec<(u64, f64, PoseRow)> =
        poses.iter().enumerate().map(|(i, p)| (i as u64, p.device_ts.secs(), p.clone())).collect();
    write_zst_jsonl(&device_dir.join(gazedeck_core::recording_format::POSES_FILE), &pose_rows);

    let start_wall = gazes.first().map_or(0.0, |g| g.device_ts.secs()) - 1.0;
    let end_wall = gazes.last().map_or(0.0, |g| g.device_ts.secs()) + 1.0;
    let journal_rows: Vec<(u64, f64, JournalEvent)> = vec![
        (0, start_wall, JournalEvent::ValidationStart { episode_id: "ep-1".into(), device_id: 7 }),
        (1, end_wall, JournalEvent::ValidationComplete { episode_id: "ep-1".into() }),
    ];
    write_zst_jsonl(&dir.join(gazedeck_core::recording_format::JOURNAL_FILE), &journal_rows);

    let manifest = serde_json::json!({
        "session_id": "parity-test-session",
        "schema_version": gazedeck_core::recording_format::FORMAT_VERSION,
        "label": "parity",
        "started_at": "2026-09-04T00:00:00+00:00",
        "devices": [
            { "device_id": 7, "label": "Pupil Neon 1", "directory": "pupil-neon-1" }
        ],
    });
    std::fs::write(dir.join("manifest.json"), serde_json::to_string_pretty(&manifest).unwrap()).unwrap();
}

pub(super) fn temp_dir() -> PathBuf {
    std::env::temp_dir().join(format!("gazedeck-analysis-parity-{}", Uuid::new_v4()))
}

#[test]
fn live_offline_parity_on_a_real_session_directory() {
    let dir = temp_dir();
    std::fs::create_dir_all(&dir).unwrap();

    let gazes = three_fixation_trace();
    let poses = vec![pose_row(0.0)];
    write_session(&dir, &gazes, &poses);

    let session = RecordedSession::open(&dir).expect("open session");
    let config = OfflineFixationConfig::default();
    let classified = classify_session(&session, &config);

    // Reference: the same rows classified directly through the live-path join.
    let (samples, _loss) = capture_to_samples(gazes, poses);
    let direct = i2mc_classify(&samples, &config.i2mc, &gazedeck_core::validation::gaze_rate::GazeRate::of_samples(&samples));

    let result = classified
        .results()
        .iter()
        .find(|r| r.stimulus == "Validation 1")
        .expect("Validation 1 result present");
    assert_eq!(result.n_fixations, direct.len());
    assert_eq!(result.n_samples, samples.len());

    let fixation_rows: Vec<&EventRow> = classified
        .rows()
        .iter()
        .filter(|r| r.stimulus == "Validation 1" && r.kind == EyeMovementType::Fixation)
        .collect();
    assert_eq!(fixation_rows.len(), direct.len());
    for (row, fx) in fixation_rows.iter().zip(direct.iter()) {
        assert!((row.x_mm.unwrap() - fx.pos_x_mm).abs() < 1e-9, "x mismatch: {:?} vs {}", row.x_mm, fx.pos_x_mm);
        assert!((row.y_mm.unwrap() - fx.pos_y_mm).abs() < 1e-9, "y mismatch: {:?} vs {}", row.y_mm, fx.pos_y_mm);
    }

    let summary = super::run(&dir, &config).expect("run");
    assert!(summary.csv_path.exists());
    assert!(summary.report_path.exists());
    assert!(summary.stimuli.contains(&"Session".to_string()));
    assert!(summary.stimuli.contains(&"Validation 1".to_string()));

    std::fs::remove_dir_all(&dir).ok();
}

/// A validation episode is a slice of `Session` classified again; the recording's total counts its fixations once (run summary and report alike). Here the episode brackets the whole trace, so summing every result would double it.
#[test]
fn a_validation_episode_is_not_counted_twice_in_the_total() {
    let dir = temp_dir();
    std::fs::create_dir_all(&dir).unwrap();
    write_session(&dir, &three_fixation_trace(), &[pose_row(0.0)]);

    let config = OfflineFixationConfig::default();
    let summary = super::run(&dir, &config).expect("run");
    let report = super::fixations::report::Report::read(&dir).unwrap().expect("report written");
    let count = |name: &str| report.results.iter().find(|r| r.stimulus == name).expect(name).n_fixations;
    let session = count("Session");
    let validation = count("Validation 1");
    assert!(validation > 0, "the episode holds fixations, so the test can catch a double count");
    let every_result: usize = report.results.iter().map(|r| r.n_fixations).sum();

    assert_eq!(summary.n_fixations, session, "the total is the Session result's");
    assert!(summary.n_fixations < every_result, "the episode's fixations are not added again");
    assert_eq!(super::fixations::whole_session_fixations(&report.results), session, "the written report reads the same total");

    std::fs::remove_dir_all(&dir).ok();
}

/// One surface, every row type: three fixations, saccades, a tracker-invalid stretch, a stream gap past `max_interp_gap_ms`, a stretch with no surface coordinates, rows lost to the classifier that keep live coordinates, from a realistic Unix device time.
pub(super) fn every_row_type_trace() -> Vec<GazeRow> {
    let t0 = 1_790_000_000.0;
    let mut gazes: Vec<GazeRow> = three_fixation_trace()
        .into_iter()
        .map(|mut g| {
            g.device_ts = DeviceTime(t0 + g.device_ts.secs());
            g
        })
        .collect();
    for g in &mut gazes[..40] {
        g.valid = Some(false);
        g.x_mm = None;
        g.y_mm = None;
    }
    let n = gazes.len();
    for g in &mut gazes[n - 40..] {
        g.x_mm = None;
        g.y_mm = None;
        g.x_norm = None;
        g.y_norm = None;
    }
    // Live coordinates kept, pose not on disk (capture path): lost to the classifier. Two inside the first saccade, one mid-fixation.
    for i in [201, 202, 300] {
        gazes[i].used_pose_device_ts = Some(DeviceTime(-1.0));
    }
    for g in &mut gazes[451..] {
        g.device_ts = DeviceTime(g.device_ts.secs() + 0.3);
    }
    gazes
}

#[test]
fn open_rejects_a_directory_with_no_manifest() {
    let dir = temp_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let result = RecordedSession::open(&dir);
    assert!(matches!(result, Err(super::AnalysisError::Manifest(gazedeck_core::recording_format::ManifestFileError::NotFound { .. }))));
    let gate = gazedeck_core::recording_format::ManifestFileError::NotFound { dir: dir.clone() };
    assert_eq!(result.err().unwrap().to_string(), gate.to_string());
    std::fs::remove_dir_all(&dir).ok();
}

/// The export's one read: the raw manifest is the gate's, and a refusal reads as the gate's.
#[test]
fn open_with_manifest_returns_the_gated_manifest() {
    use gazedeck_core::recording_format::{ManifestFile, MANIFEST_FILE};
    let dir = temp_dir();
    std::fs::create_dir_all(&dir).unwrap();
    write_session(&dir, &three_fixation_trace(), &[pose_row(0.0)]);
    let (session, file) = RecordedSession::open_with_manifest(&dir).expect("open session");
    assert_eq!(file.value, ManifestFile::read(&dir).unwrap().value);
    assert_eq!(file.value["session_id"], session.manifest().session_id.as_str());

    let path = dir.join(MANIFEST_FILE);
    let mut m: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    m["schema_version"] = "4.0".into();
    std::fs::write(&path, m.to_string()).unwrap();
    let refused = RecordedSession::open_with_manifest(&dir).err().expect("format 4.0 refused");
    assert!(matches!(refused, super::AnalysisError::Manifest(gazedeck_core::recording_format::ManifestFileError::Format(_))));
    assert_eq!(refused.to_string(), ManifestFile::read(&dir).unwrap_err().to_string());
    std::fs::remove_dir_all(&dir).ok();
}

