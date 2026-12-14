//! gazeMapper batch: a folder listed twice once, a recording counted once, one step per recording; devices without exportable gaze refused alone.

use super::export::{ExportDeviceResult, ExportRunSummary};
use super::test_recording::write_exportable;
use super::MapperRunSummary;
use crate::AppEvent;

#[tokio::test]
async fn mapper_batch_exports_a_folder_listed_twice_once() {
    let root = std::env::temp_dir().join(format!("gazedeck-mapper-batch-{}", uuid::Uuid::new_v4()));
    let (a, b) = (root.join("a"), root.join("b"));
    write_exportable(&a);
    std::fs::create_dir_all(&b).unwrap();
    let (sink, seen) = crate::tests::recording_sink();
    let g = crate::GazeDeck::for_tests_with(crate::orchestrator::Orchestrator::for_tests(), sink);

    let summary = g.export_recordings_for_gazemapper(vec![a.clone(), a.join("."), b.clone()], None).await.expect("batch runs");

    let steps: Vec<_> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            AppEvent::MapperExport(s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(steps.iter().map(|s| (s.done, s.total)).collect::<Vec<_>>(), [(1, 2), (2, 2)]);
    assert_eq!(steps[0].session, a.display().to_string());
    assert!(steps[0].error.is_none() && steps[0].devices.iter().all(|d| d.error.is_none()), "{steps:?}");
    assert!(steps[1].error.is_some() && steps[1].devices.is_empty(), "{steps:?}");

    assert_eq!((summary.total, summary.complete, summary.partial), (2, 1, 0), "{summary:?}");
    assert_eq!(summary.failed.len(), 1, "{summary:?}");
    assert_eq!(summary.failed[0].path, b.display().to_string());
    assert_eq!(summary.failed[0].device, None);
    let names: Vec<String> = steps[0].devices.iter().map(|d| d.eye_tracker_name.clone()).collect();
    assert!(!names.is_empty());
    assert_eq!(summary.trackers, names);
    assert!(a.join(super::DEFAULT_EXPORT_DIR).is_dir());
    std::fs::remove_dir_all(&root).ok();
}

fn device(name: &str, warnings: usize, error: Option<&str>) -> ExportDeviceResult {
    ExportDeviceResult {
        device: name.into(),
        eye_tracker_name: format!("GazeDeck {name}"),
        dir: error.is_none().then(|| format!("export/{name}")),
        frames: 0,
        gaze_rows: 0,
        episodes: 0,
        planes: 0,
        warnings: (0..warnings).map(|i| format!("{name} w{i}")).collect(),
        error: error.map(String::from),
    }
}

fn run(devices: Vec<ExportDeviceResult>) -> Result<ExportRunSummary, String> {
    Ok(ExportRunSummary { session: String::new(), dir: String::new(), devices })
}

#[test]
fn mapper_summary_counts_a_recording_once_when_several_devices_fail() {
    let mut s = MapperRunSummary { total: 2, ..MapperRunSummary::default() };
    s.add("r1", &run(vec![device("Neon", 1, Some("no video")), device("G3", 2, Some("no gaze"))]));
    s.add("r2", &run(vec![device("Clean", 1, None)]));
    assert_eq!((s.total, s.complete, s.partial), (2, 1, 0), "{s:?}");
    let failed: Vec<(&str, Option<&str>)> = s.failed.iter().map(|f| (f.path.as_str(), f.device.as_deref())).collect();
    assert_eq!(failed, [("r1", Some("Neon")), ("r1", Some("G3"))]);
    let warnings: Vec<(&str, &str, &str)> = s.warnings.iter().map(|w| (w.path.as_str(), w.device.as_str(), w.warning.as_str())).collect();
    assert_eq!(warnings, [("r1", "Neon", "Neon w0"), ("r1", "G3", "G3 w0"), ("r1", "G3", "G3 w1"), ("r2", "Clean", "Clean w0")], "warnings of failed devices listed too");
    assert_eq!(s.trackers, ["GazeDeck Clean"]);
}

/// Complete, partial, all failed, refused: only the first two counted, each apart; the refused one in `failed` without a device.
#[test]
fn partial_recording_is_counted_apart_from_complete() {
    let mut s = MapperRunSummary { total: 4, ..MapperRunSummary::default() };
    s.add("whole", &run(vec![device("Neon", 0, None), device("G3", 0, None)]));
    s.add("half", &run(vec![device("Neon", 0, None), device("G3", 0, Some("no gaze"))]));
    s.add("none", &run(vec![device("Neon", 0, Some("no video"))]));
    s.add("refused", &Err("manifest unreadable".into()));
    assert_eq!((s.total, s.complete, s.partial), (4, 1, 1), "{s:?}");
    assert!(s.failed.iter().any(|f| f.path == "refused" && f.device.is_none()), "{s:?}");
}

/// A deck on a fresh config folder holding profile `A`; the folder goes with it.
struct Study {
    config: std::path::PathBuf,
    deck: crate::GazeDeck,
    profile: crate::config::StudyProfile,
}

impl Study {
    fn new() -> Self {
        let config = std::env::temp_dir().join(format!("gazedeck-mapper-gaze-{}", uuid::Uuid::new_v4()));
        let profile = crate::profile_transfer::tests::study("A", "A");
        crate::profile_store_at(&config).save(&profile).unwrap();
        Self { deck: crate::GazeDeck::for_tests_at(config.clone()), config, profile }
    }

    /// A closed [`write_exportable`] recording of profile `A` (device `Cam 1`, folder `cam-1`), last written an hour ago.
    fn recording(&self, name: &str) -> std::path::PathBuf {
        use super::test_recording::{device_integrity, edit_manifest, footer};
        let dir = self.deck.sessions_dir().join(name);
        write_exportable(&dir);
        edit_manifest(&dir, |m| {
            m["profile"] = serde_json::json!({ "id": self.profile.id, "name": self.profile.name, "validation_enabled": true });
            m["label"] = name.into();
        });
        std::fs::write(dir.join(gazedeck_core::recording_format::FOOTER_FILE), footer(&[device_integrity(true, 0, 0)], true).to_string()).unwrap();
        super::auto_analysis_tests::age(&dir);
        dir
    }
}

impl Drop for Study {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.config);
    }
}

fn gazes_of(dir: &std::path::Path, device: &str) -> std::path::PathBuf {
    dir.join("devices").join(device).join(gazedeck_core::recording_format::GAZES_FILE)
}

/// Data rows of the device's exported gazeData.tsv; `None`: no such file.
fn gaze_data_rows(dir: &std::path::Path, device: &str) -> Option<usize> {
    let tsv = dir.join(super::DEFAULT_EXPORT_DIR).join(device).join("gazeData.tsv");
    std::fs::read_to_string(tsv).ok().map(|t| t.lines().count().saturating_sub(1))
}

/// A failed fixations row still holds gaze: gazeMapper gets it, as the forecast (no left-out line) says.
#[tokio::test]
async fn gazemapper_exports_a_recording_whose_fixations_failed() {
    let study = Study::new();
    let dir = study.recording("P01");
    super::auto_analysis::PANIC_ON.lock().push(dir.clone());
    study.deck.start_auto_analysis("A");
    let settled = tokio::time::timeout(std::time::Duration::from_secs(60), study.deck.analysis_settled()).await;
    super::auto_analysis::PANIC_ON.lock().retain(|p| p != &dir);
    settled.expect("the run settles");
    let run = study.deck.analysis_run();
    assert!(run.failures.iter().any(|f| f.path == dir.display().to_string()), "row reads failed: {run:?}");

    let s = study.deck.export_recordings_for_gazemapper(vec![dir.clone()], None).await.expect("batch runs");
    assert_eq!((s.total, s.complete, s.partial), (1, 1, 0), "{s:?}");
    assert!(s.failed.is_empty(), "{s:?}");
    assert!(gaze_data_rows(&dir, "cam-1").is_some_and(|n| n > 0), "gazeData.tsv holds its gaze");
}

/// A crash before the first gaze sample: the export refuses the device with the row's own opening, also when no video index was left.
#[tokio::test]
async fn gazemapper_refuses_a_device_with_no_gaze() {
    let study = Study::new();
    for (name, no_index) in [("P01", false), ("P02", true)] {
        let dir = study.recording(name);
        super::test_recording::write_zst(&gazes_of(&dir, "cam-1"), &[]);
        std::fs::remove_file(dir.join(gazedeck_core::recording_format::FOOTER_FILE)).unwrap();
        if no_index {
            std::fs::remove_file(dir.join("devices").join("cam-1").join(gazedeck_core::recording_format::VIDEO_INDEX_FILE)).unwrap();
        }
        super::auto_analysis_tests::age(&dir);
        let analysed = study.deck.compute_session_fixations(dir.clone()).await.unwrap_err();
        assert!(analysed.starts_with("No gaze was recorded"), "{name}: {analysed}");

        let s = study.deck.export_recordings_for_gazemapper(vec![dir.clone()], None).await.expect("batch runs");
        assert_eq!((s.total, s.complete, s.partial), (1, 0, 0), "{name}: {s:?}");
        assert_eq!(s.failed.len(), 1, "{name}: {s:?}");
        assert_eq!(s.failed[0].path, dir.display().to_string());
        assert_eq!(s.failed[0].device.as_deref(), Some("Cam 1"), "{name}: {s:?}");
        assert!(s.failed[0].error.starts_with("No gaze was recorded"), "{name}: {}", s.failed[0].error);
        assert_eq!(gaze_data_rows(&dir, "cam-1"), None, "{name}: no gazeData.tsv");
    }
}

/// Refusal is per device: the wearer with gaze is exported and counts the recording, the one without fails alone.
#[tokio::test]
async fn gazemapper_exports_the_device_with_gaze_beside_one_without() {
    let study = Study::new();
    let dir = study.recording("P01");
    super::study_export_tests::write_lossy_pair(&dir);
    super::test_recording::write_zst(&gazes_of(&dir, "cam-2"), &[]);

    let s = study.deck.export_recordings_for_gazemapper(vec![dir.clone()], None).await.expect("batch runs");
    assert_eq!((s.total, s.complete, s.partial), (1, 0, 1), "{s:?}");
    assert_eq!(s.failed.len(), 1, "{s:?}");
    assert_eq!((s.failed[0].path.as_str(), s.failed[0].device.as_deref()), (dir.display().to_string().as_str(), Some("g3")));
    assert!(s.failed[0].error.starts_with("No gaze was recorded"), "{}", s.failed[0].error);
    assert!(gaze_data_rows(&dir, "cam-1").is_some_and(|n| n > 0), "the wearer with gaze is exported");
    assert_eq!(gaze_data_rows(&dir, "cam-2"), None);
}

/// Gaze only after the scene video ends: a header-only gazeData.tsv would count as exported; refused instead.
#[tokio::test]
async fn gazemapper_refuses_a_device_whose_gaze_misses_the_video() {
    let study = Study::new();
    let dir = study.recording("P01");
    let late: Vec<serde_json::Value> = (0..5)
        .map(|k| {
            let d = 1100.0 + f64::from(k) * 0.1;
            serde_json::json!({
                "seq": k, "wall_ts": d - 900.0, "device_ts": d, "x_px": 1.0, "y_px": 1.0, "raw_x_norm": 0.5,
                "raw_y_norm": 0.25, "valid": true, "dropped_by_freshness": false,
            })
        })
        .collect();
    super::test_recording::write_zst(&gazes_of(&dir, "cam-1"), &late);

    let s = study.deck.export_recordings_for_gazemapper(vec![dir.clone()], None).await.expect("batch runs");
    assert_eq!((s.total, s.complete, s.partial), (1, 0, 0), "{s:?}");
    assert_eq!(s.failed.len(), 1, "{s:?}");
    assert_eq!((s.failed[0].path.as_str(), s.failed[0].device.as_deref()), (dir.display().to_string().as_str(), Some("Cam 1")));
    assert!(s.failed[0].error.starts_with("No gaze falls within the scene video"), "{}", s.failed[0].error);
    assert_eq!(gaze_data_rows(&dir, "cam-1"), None);
}
