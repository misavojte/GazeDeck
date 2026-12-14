//! What `gazedeck_core::recording` writes, read back through [`RecordedSession`]: the path GUI and
//! CLI re-analyse and export use. The writer's own tests stop at the files.

use std::path::{Path, PathBuf};

use gazedeck_core::camera::CalibrationData;
use gazedeck_core::clock::DeviceTime;
use gazedeck_core::device::DeviceType;
use gazedeck_core::recording::{DeviceRegistration, GazeRow, JournalEvent, Recording, SessionPipelineMeta, SurfaceSnapshot};
use gazedeck_core::recording_format::{Enveloped, FormatVersion, MANIFEST_FILE};
use gazedeck_core::surface::{ValidationTarget, ValidationTargetMm, DEFAULT_ACCURACY_THRESHOLD_DEG};
use serde_json::Value;

use crate::recorded_session::RecordedSession;
use crate::validation_episode::ValidationEpisode;

fn temp_base() -> PathBuf {
    std::env::temp_dir().join(format!("gazedeck-recorder-read-back-{}", uuid::Uuid::new_v4()))
}

pub(crate) fn reg(device_id: u32, label: &str, device_type: DeviceType, hardware_id: &str, configured_gaze_hz: Option<u32>) -> DeviceRegistration {
    DeviceRegistration {
        device_id,
        label: label.into(),
        device_type,
        hardware_id: hardware_id.into(),
        video_ext: "h264".into(),
        video_format: "h264-annex-b".into(),
        calibration: CalibrationData::identity(),
        configured_gaze_hz,
        surfaces: vec![SurfaceSnapshot { name: "Surface 1".into(), width_mm: 297.0, height_mm: 210.0, tag_ids: vec![], tag_layouts: vec![] }],
        validation_surface: 0,
        validation_targets_norm: vec![
            ValidationTarget { x_norm: 0.5, y_norm: 0.5, label: "T1".into() },
            ValidationTarget { x_norm: 0.25, y_norm: 0.25, label: "T2".into() },
        ],
        validation_targets_mm: vec![
            ValidationTargetMm { x_mm: 148.5, y_mm: 105.0, label: "T1".into() },
            ValidationTargetMm { x_mm: 74.25, y_mm: 52.5, label: "T2".into() },
        ],
        validation_accuracy_threshold_deg: DEFAULT_ACCURACY_THRESHOLD_DEG,
        clock: Default::default(),
        log: std::sync::Arc::new(|_: u32, _: &str, _: &str, _| {}),
    }
}

fn single_device_reg() -> Vec<DeviceRegistration> {
    vec![reg(7, "Pupil Neon 1", DeviceType::Neon, "test-hw", None)]
}

fn two_device_regs() -> Vec<DeviceRegistration> {
    vec![reg(7, "Pupil Neon 1", DeviceType::Neon, "hw-a", None), reg(8, "Tobii G3 1", DeviceType::TobiiG3, "hw-b", Some(100))]
}

fn new_session(base: &Path) -> Recording {
    Recording::new_in(base.to_path_buf(), Some("trial".into()), single_device_reg()).expect("create session")
}

fn dummy_gaze(device_ts: f64) -> GazeRow {
    GazeRow {
        surface: None,
        surface_status: None,
        surface_mm: None,
        eye_deg: None,
        metric: None,
        device_ts: DeviceTime(device_ts),
        x_px: 1.0,
        y_px: 1.0,
        valid: Some(true),
        source_seq: None,
        raw_x_norm: 0.5,
        raw_y_norm: 0.5,
        eyelid_aperture_mm: None,
        pupil_diameter_mm: [None, None],
        used_pose_device_ts: Some(DeviceTime(device_ts - 0.01)),
        interpolated_to_device_ts: None,
        x_norm: Some(0.5),
        y_norm: Some(0.5),
        x_mm: Some(100.0),
        y_mm: Some(100.0),
        dropped_by_freshness: false,
        refusal: None,
        carried_deg: None,
        latency_ms: Some(4.2),
    }
}

/// The manifest the recorder writes is at the version the gate calls current, and the gate opens it.
#[test]
fn the_recorders_own_manifest_opens() {
    let base = temp_base();
    let sess = new_session(&base);
    sess.stop().expect("footer.json is written");
    let written: Value = serde_json::from_str(&std::fs::read_to_string(sess.session_dir.join(MANIFEST_FILE)).unwrap()).unwrap();
    assert_eq!(written["schema_version"], serde_json::json!(FormatVersion::CURRENT.to_string()));
    RecordedSession::open(&sess.session_dir).unwrap_or_else(|e| panic!("the recorder's own manifest is refused: {e}"));
    std::fs::remove_dir_all(&base).ok();
}

/// A recording that has started and not stopped already opens, with every registered device.
#[test]
fn a_started_recording_opens_with_its_devices() {
    let base = temp_base();
    let sess = Recording::new_in_meta(base.clone(), Some("trial".into()), two_device_regs(), SessionPipelineMeta::default()).unwrap();
    let written: Value = serde_json::from_str(&std::fs::read_to_string(sess.session_dir.join(MANIFEST_FILE)).unwrap()).unwrap();
    let opened = RecordedSession::open(&sess.session_dir).unwrap_or_else(|e| panic!("the recorder's own manifest is refused: {e}"));
    assert_eq!(serde_json::json!(opened.manifest().session_id), written["session_id"]);
    assert_eq!(opened.devices().len(), 2);
    sess.stop().expect("footer.json is written");
    std::fs::remove_dir_all(&base).ok();
}

/// `gazes.surface_mm` the recorder writes reads back through `RecordedSession` (the path GUI and
/// CLI re-analyse and export use), `null` entries included.
#[test]
fn recorded_session_reads_back_surface_mm() {
    use gazedeck_core::recording_format::{SurfacePoints, SurfaceStatuses};
    let base = temp_base();
    // Distinct sizes: an index swap between written entry and read-back size shows.
    let sizes = [(400.0, 300.0), (200.0, 100.0), (300.0, 200.0)];
    let mut reg = single_device_reg();
    reg[0].surfaces = sizes
        .iter()
        .enumerate()
        .map(|(i, &(w, h))| SurfaceSnapshot { name: format!("Surface {i}"), width_mm: w, height_mm: h, tag_ids: vec![], tag_layouts: vec![] })
        .collect();
    let sess = Recording::new_in(base.clone(), Some("trial".into()), reg).expect("create session");
    let all = SurfacePoints::new([Some([12.5, -4.0]), Some([50.0, 25.0]), Some([150.0, 300.0])]);
    let gappy = SurfacePoints::new([Some([12.5, -4.0]), None, Some([f64::INFINITY, 1.0])]);
    for (k, mm) in [all, gappy].into_iter().enumerate() {
        sess.emit_gaze(7, GazeRow {
            surface: Some(0),
            surface_status: Some(SurfaceStatuses::new([1, -2, 1])),
            surface_mm: Some(mm),
            ..dummy_gaze(100.0 + k as f64)
        });
    }
    sess.stop().expect("footer.json is written");
    let opened = RecordedSession::open(&sess.session_dir)
        .unwrap_or_else(|e| panic!("the recorder's own session is refused: {e}"));
    let dev = &opened.devices()[0];
    let read_sizes: Vec<(f64, f64)> = dev.surfaces().iter().map(|s| (s.width_mm, s.height_mm)).collect();
    assert_eq!(read_sizes, sizes);
    let gazes = dev.gazes();
    assert_eq!(gazes.len(), 2);
    let norm = |p: [f64; 2], i: usize| [p[0] / read_sizes[i].0, p[1] / read_sizes[i].1];
    let expected = [[0.03125, -4.0 / 300.0], [0.25, 0.25], [0.5, 1.5]];
    let back = gazes[0].row.surface_mm.expect("surface_mm read back");
    assert_eq!(back, all);
    for (i, (p, want)) in back.iter().zip(expected).enumerate() {
        let got = norm(p.expect("finite entry"), i);
        assert!((got[0] - want[0]).abs() < 1e-9 && (got[1] - want[1]).abs() < 1e-9, "surface {i}: {got:?} vs {want:?}");
    }
    assert!((expected[0][1] + 0.013_333).abs() < 1e-6);
    let back = gazes[1].row.surface_mm.expect("surface_mm read back");
    assert_eq!(back, gappy);
    assert_eq!(back.iter().collect::<Vec<_>>(), [Some([12.5, -4.0]), None, None]);
    assert_eq!(gazes[0].row.surface_status.map(|s| s.as_slice().to_vec()), Some(vec![1, -2, 1]));
    std::fs::remove_dir_all(&base).ok();
}

/// One count names participants: the opened session's rule and the manifest's agree, also when a device got no gaze rows.
#[test]
fn an_opened_recording_names_participants_as_its_manifest_does() {
    use RecordedSession;
    let base = temp_base();
    let sess = Recording::new_in(base.clone(), Some("multi".into()), two_device_regs()).expect("create session");
    sess.emit_gaze(7, dummy_gaze(100.0));
    sess.stop().expect("footer.json is written");
    let opened = RecordedSession::open(&sess.session_dir).expect("open");
    let names: Vec<String> = opened.devices().iter().map(|d| d.participant().to_string()).collect();
    assert_eq!(opened.devices().iter().map(|d| d.gazes().len()).collect::<Vec<_>>(), [1, 0]);
    assert_eq!(names, opened.manifest().participants());
    assert_eq!(names, ["multi / Pupil Neon 1", "multi / Tobii G3 1"]);

    let one = new_session(&base);
    one.stop().expect("footer.json is written");
    let opened = RecordedSession::open(&one.session_dir).expect("open");
    let names: Vec<String> = opened.devices().iter().map(|d| d.participant().to_string()).collect();
    assert_eq!(names, opened.manifest().participants());
    assert_eq!(names, ["trial"]);
    std::fs::remove_dir_all(&base).ok();
}

/// A journal whose `ValidationStart` was refused at the disk (the writer's
/// `journal_rows_number_episodes_as_the_file`): the unpaired complete takes no number, so the
/// device's next episode is numbered the same from the writer's rows and from the file.
#[test]
fn an_unpaired_complete_takes_no_number() {
    let start = |id: &str| JournalEvent::ValidationStart { episode_id: id.into(), device_id: 1 };
    let complete = |id: &str| JournalEvent::ValidationComplete { episode_id: id.into() };
    let rows: Vec<Enveloped<JournalEvent>> = [start("a"), complete("a"), complete("b"), start("c"), complete("c")]
        .into_iter()
        .enumerate()
        .map(|(i, row)| Enveloped { seq: i as u64, wall_ts: 100.0 + i as f64, row })
        .collect();
    let numbered: Vec<(String, u32)> = ValidationEpisode::completed(&rows, 1).into_iter().map(|e| (e.episode_id, e.number)).collect();
    assert_eq!(numbered, [("a".to_string(), 1), ("c".to_string(), 2)]);
}

/// The same through the real writer: a `ValidationStart` the disk refused is in neither the
/// writer's rows nor the file, and both number the device's next episode the same.
#[test]
fn a_refused_start_numbers_the_next_episode_the_same_from_rows_and_file() {
    let base = temp_base();
    let sess = new_session(&base);
    let start = |id: &str| JournalEvent::ValidationStart { episode_id: id.into(), device_id: 7 };
    let complete = |id: &str| JournalEvent::ValidationComplete { episode_id: id.into() };
    sess.emit_journal(start("a")).unwrap();
    sess.emit_journal(complete("a")).unwrap();
    sess.refuse_next_journal_emit_for_tests();
    assert!(sess.emit_journal(start("b")).is_err());
    sess.emit_journal(complete("b")).unwrap();
    sess.emit_journal(start("c")).unwrap();
    sess.emit_journal(complete("c")).unwrap();
    let rows = sess.journal_rows();
    // The refused emit makes the recording incomplete; the footer is still written.
    let _ = sess.stop();
    let opened = RecordedSession::open(&sess.session_dir).expect("open");
    let numbered = |rows: &[Enveloped<JournalEvent>]| -> Vec<(String, u32)> {
        ValidationEpisode::completed(rows, 7).into_iter().map(|e| (e.episode_id, e.number)).collect()
    };
    assert_eq!(numbered(&rows), [("a".to_string(), 1), ("c".to_string(), 2)]);
    assert_eq!(numbered(&rows), numbered(opened.journal()));
    std::fs::remove_dir_all(&base).ok();
}
