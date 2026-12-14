use super::*;
use crate::clock::DeviceTime;
use crate::validation::{NodBoundary, TargetScore};

/// An artefact as the writer writes it (a live episode on nine targets, nodding step marked): `verdict`, `conditions`, the windows, `nod_boundary` and `accuracy_threshold_deg` as written.
const WRITTEN: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/validation_artefact.json"));

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gazedeck-artefact-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn names(dir: &Path) -> Vec<String> {
    let mut n: Vec<String> =
        std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    n.sort();
    n
}

fn target(label: &str) -> TargetScore {
    TargetScore {
        label: label.into(),
        acc_x_deg: 0.3, acc_y_deg: -0.1, acc_deg: 0.32,
        rms_x_deg: 0.05, rms_y_deg: 0.05, rms_deg: 0.07,
        std_x_deg: 0.04, std_y_deg: 0.04, std_deg: 0.06,
        data_loss_pct: 2.0, matched_fixation: true, match_distance_mm: 4.5,
        fixation_duration_ms: 1200.0, offset_x_mm: 3.0, offset_y_mm: -1.0,
    }
}

fn artefact(episode_id: &str, completed_at: &str) -> ValidationArtefact {
    let device = DeviceScore {
        device_id: 2, device_label: "Tobii G3 1".into(), targets: vec![target("T1"), target("T2")],
        overall_data_loss_pct: 1.5, loss_missing_pct: 0.0, loss_tracker_pct: 0.5, loss_freshness_pct: 0.5, loss_registration_pct: 0.5,
        loss_of_received_pct: 1.5, n_samples: 1000, n_expected_samples: 1000, gaze_rate_hz: Some(50.0), classifier_rate_hz: 50.0, n_fixations: 2, n_eligible_fixations: 2, dist_lim_mm: 25.0, classifier_distance_mm: 600.0,
        layout_max_distance_mm: 1000.0, classifier_distance_measured: true, layout_min_angle_deg: Some(6.9),
        layout_needed_angle_deg: Some(4.76), accuracy_threshold_deg: Some(1.5),
        median_acc_deg: 0.32, median_n: 2, global_shift_applied: true, capture_truncated: false, lag: None,
        nod_boundary: NodBoundary::Marked,
        points_window: Some([DeviceTime(400.0), DeviceTime(410.0)]),
        nod_window: Some([DeviceTime(410.0), DeviceTime(420.0)]),
    };
    ValidationArtefact {
        episode_id: episode_id.into(),
        device_id: 2,
        completed_at: completed_at.into(),
        target_count: 2,
        config: ValidationConfig::default(),
        device,
        verdict: Some(EpisodeVerdict::AllMatched),
        conditions: vec![],
    }
}

fn value(a: &ValidationArtefact) -> serde_json::Value {
    serde_json::to_value(a).unwrap()
}

#[test]
fn a_written_artefact_reads_back_whole() {
    let dir = scratch("roundtrip");
    let a = artefact("ab12cd34", "2026-11-08T01:00:00+01:00");
    let path = a.write(&dir).expect("written");
    assert_eq!(path, dir.join(VALIDATION_DIR).join("ab12cd34.json"));
    // What is on disk, as a JSON value: serde_json reads a float to within one ulp of what it wrote, so the comparison is with the file, not the struct.
    let on_disk: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(on_disk["episode_id"], "ab12cd34");
    assert_eq!(on_disk["device"]["targets"], value(&a)["device"]["targets"]);
    let read = ValidationArtefact::read(&dir, "ab12cd34").expect("reads");
    assert_eq!(value(&read), on_disk);
    let scan = ValidationArtefact::read_all(&dir);
    assert!(scan.unreadable.is_empty(), "{:?}", scan.unreadable);
    assert_eq!(scan.artefacts.len(), 1);
    assert_eq!(scan.artefacts[0].0, "ab12cd34.json");
    assert_eq!(value(&scan.artefacts[0].1), on_disk);
    assert!(matches!(ValidationArtefact::read(&dir, "other"), Err(ArtefactReadError::Missing)));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_fixture_artefact_reads_and_rewrites_identically() {
    let literal: serde_json::Value = serde_json::from_str(WRITTEN).unwrap();
    let id = literal["episode_id"].as_str().unwrap().to_string();
    let dir = scratch("literal");
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    std::fs::write(ValidationArtefact::path(&dir, &id), WRITTEN).unwrap();

    let read = ValidationArtefact::read(&dir, &id).expect("the fixture artefact reads");
    let scan = ValidationArtefact::read_all(&dir);
    assert!(scan.unreadable.is_empty(), "{:?}", scan.unreadable);
    assert_eq!(scan.artefacts.len(), 1);
    for a in [&read, &scan.artefacts[0].1] {
        assert_eq!(a.episode_id, id);
        assert_eq!((a.device_id, a.target_count), (7, 9));
        assert_eq!(a.verdict, Some(EpisodeVerdict::AllMatched));
        assert_eq!(a.conditions, []);
        assert_eq!(a.device.nod_boundary, NodBoundary::Marked);
        assert_eq!(a.device.points_window, Some([DeviceTime(1000.0), DeviceTime(1_008.994_999_999_991_8)]));
        assert_eq!(a.device.nod_window, None);
        assert_eq!(a.device.accuracy_threshold_deg, Some(1.5));
        assert_eq!(a.device.targets.len(), 9);
        assert_eq!(value(a), literal, "read loses or changes nothing");
    }

    let out = scratch("literal-rewrite");
    let path = read.write(&out).expect("rewritten");
    let rewritten: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(rewritten, literal, "the writer writes the fixture as is");
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(out);
}

#[test]
fn a_rewrite_replaces_the_artefact_and_leaves_no_temp_file() {
    let dir = scratch("rewrite");
    artefact("e1", "2026-11-08T01:00:00+01:00").write(&dir).unwrap();
    artefact("e1", "2026-11-08T02:00:00+01:00").write(&dir).unwrap();
    assert_eq!(ValidationArtefact::read(&dir, "e1").unwrap().completed_at, "2026-11-08T02:00:00+01:00");
    assert_eq!(names(&dir.join(VALIDATION_DIR)), ["e1.json"]);

    // The target is a directory: the write fails, names it, and leaves no temp file.
    std::fs::create_dir_all(ValidationArtefact::path(&dir, "e2").join("inside")).unwrap();
    let err = artefact("e2", "2026-11-08T03:00:00+01:00").write(&dir).unwrap_err();
    assert!(err.to_string().contains("e2.json"), "{err}");
    assert_eq!(names(&dir.join(VALIDATION_DIR)), ["e1.json", "e2.json"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// Values this build does not know (a verdict or condition word): the artefact still reads.
#[test]
fn unknown_verdict_words_still_read() {
    let mut future = value(&artefact("future", "2026-04-01T00:00:00+00:00"));
    future["verdict"] = serde_json::json!("future_kind");
    future["conditions"] = serde_json::json!(["future_kind", "some_unmatched"]);

    let dir = scratch("unknown");
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    std::fs::write(ValidationArtefact::path(&dir, "future"), future.to_string()).unwrap();
    let scan = ValidationArtefact::read_all(&dir);
    assert!(scan.unreadable.is_empty(), "{:?}", scan.unreadable);
    let f = ValidationArtefact::read(&dir, "future").unwrap();
    assert_eq!(f.verdict, None, "an unknown verdict is no verdict given");
    assert_eq!(f.conditions, [EpisodeVerdict::SomeUnmatched], "an unknown condition is skipped");
    assert_eq!(f.verdict(), EpisodeVerdict::AllMatched, "re-judged by today's rule");
    let _ = std::fs::remove_dir_all(dir);
}

/// Across a DST change text order and instant order differ: episodes come back by instant.
#[test]
fn read_all_orders_by_instant_across_dst() {
    let dir = scratch("dst");
    // 02:30+02:00 = 00:30Z, earlier than 02:10+01:00 = 01:10Z, though its text sorts later.
    artefact("summer", "2026-10-25T02:30:00+02:00").write(&dir).unwrap();
    artefact("winter", "2026-10-25T02:10:00+01:00").write(&dir).unwrap();
    let scan = ValidationArtefact::read_all(&dir);
    let ids: Vec<&str> = scan.artefacts.iter().map(|(_, a)| a.episode_id.as_str()).collect();
    assert_eq!(ids, ["summer", "winter"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// Every `*.json` that is not an artefact is counted with its reason; temp files, hidden and
/// AppleDouble files and other extensions are not looked at.
#[test]
fn read_all_counts_what_it_cannot_read() {
    let dir = scratch("unreadable");
    artefact("good", "2026-11-08T01:00:00+01:00").write(&dir).unwrap();
    let v = dir.join(VALIDATION_DIR);
    std::fs::write(v.join("garbage.json"), b"\x00\x01 not json").unwrap();
    std::fs::write(v.join("other.json"), br#"{"some": "json"}"#).unwrap();
    std::fs::write(v.join("._good.json"), b"\x00\x05\x16\x07 AppleDouble").unwrap();
    std::fs::write(v.join(".good.json.5d4c.tmp"), b"half").unwrap();
    std::fs::write(v.join("notes.txt"), b"x").unwrap();
    let scan = ValidationArtefact::read_all(&dir);
    assert_eq!(scan.artefacts.len(), 1);
    let files: Vec<&str> = scan.unreadable.iter().map(|u| u.file.as_str()).collect();
    assert_eq!(files, ["garbage.json", "other.json"]);
    assert!(scan.unreadable.iter().all(|u| !u.reason.is_empty()));
    assert!(matches!(ValidationArtefact::read(&dir, "garbage"), Err(ArtefactReadError::Unreadable(_))));
    let _ = std::fs::remove_dir_all(dir);
}

/// Missing and torn artefacts give no verdict; a readable one gives its own.
#[test]
fn verdict_of_is_none_for_missing_and_torn_and_the_verdict_otherwise() {
    let dir = scratch("verdict-of");
    let a = artefact("good", "2026-11-08T01:00:00+01:00");
    a.write(&dir).unwrap();
    std::fs::write(dir.join(VALIDATION_DIR).join("torn.json"), b"{\"episode_id\": ").unwrap();
    assert_eq!(ValidationArtefact::verdict_of(&ValidationArtefact::read(&dir, "good")), Some(a.verdict()));
    assert_eq!(ValidationArtefact::verdict_of(&ValidationArtefact::read(&dir, "torn")), None);
    assert_eq!(ValidationArtefact::verdict_of(&ValidationArtefact::read(&dir, "missing")), None);
    let _ = std::fs::remove_dir_all(dir);
}

/// No folder is the ordinary case and counts nothing; a `validation` that cannot be listed is
/// one unreadable entry, not "no episodes".
#[test]
fn a_validation_folder_that_cannot_be_listed_is_counted() {
    let dir = scratch("folder");
    let empty = ValidationArtefact::read_all(&dir);
    assert!(empty.artefacts.is_empty() && empty.unreadable.is_empty());
    std::fs::write(dir.join(VALIDATION_DIR), b"in the way").unwrap();
    let scan = ValidationArtefact::read_all(&dir);
    assert!(scan.artefacts.is_empty());
    assert_eq!(scan.unreadable.len(), 1, "{:?}", scan.unreadable);
    assert_eq!(scan.unreadable[0].file, "validation/");
    let _ = std::fs::remove_dir_all(dir);
}
