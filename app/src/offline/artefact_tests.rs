//! The listing and the export say which validation artefacts they cannot use.

use std::path::{Path, PathBuf};
use gazedeck_analysis::recorded_session::JournalRow;
use gazedeck_core::recording_format::{JournalEvent, VALIDATION_DIR};
use gazedeck_core::validation::{NodBoundary, ValidationArtefact};
use super::export::{episodes_with_nod, export_for_gazemapper, nod_starts_in};
use super::validation::{read_validation_episodes, validation_summary};

fn temp(what: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gazedeck-a27-{what}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    dir
}

/// An artefact of `device_id` completed at `completed_at`, its nodding step unmarked and no lag.
pub(super) fn artefact(id: &str, device_id: u32, completed_at: &str) -> serde_json::Value {
    serde_json::json!({
        "episode_id": id, "device_id": device_id, "completed_at": completed_at, "target_count": 1,
        "config": gazedeck_core::validation::ValidationConfig::default(),
        "device": {
            "device_id": device_id, "device_label": "Neon", "targets": [], "overall_data_loss_pct": 0.0,
            "loss_tracker_pct": 0.0, "loss_freshness_pct": 0.0, "loss_registration_pct": 0.0,
            "loss_missing_pct": 0.0, "loss_of_received_pct": 0.0, "n_expected_samples": 10, "gaze_rate_hz": 200.0,
            "classifier_rate_hz": 200.0, "n_samples": 10, "n_fixations": 0, "n_eligible_fixations": 0, "dist_lim_mm": 25.0,
            "classifier_distance_mm": 600.0, "layout_max_distance_mm": 1000.0, "classifier_distance_measured": true,
            "global_shift_applied": false, "capture_truncated": false, "lag": null,
            "nod_boundary": "inferred", "points_window": null, "nod_window": null,
        },
        "verdict": "none_matched", "conditions": ["none_matched"],
    })
}

fn put(dir: &Path, file: &str, bytes: &[u8]) {
    std::fs::write(dir.join(VALIDATION_DIR).join(file), bytes).unwrap();
}

/// Device 1's validation surface, and none for device 9.
fn manifest(dir: &Path) {
    let m = serde_json::json!({ "schema_version": gazedeck_core::recording_format::FORMAT_VERSION, "devices": [{
        "device_id": 1,
        "surfaces": [{ "name": "Sheet", "width_mm": 297.0, "height_mm": 210.0 }],
        "validation_targets_norm": [{ "x_norm": 0.5, "y_norm": 0.5, "label": "T1" }],
    }]});
    std::fs::write(dir.join("manifest.json"), m.to_string()).unwrap();
}

/// What the modal cannot show (not JSON, no artefact, device without a validation surface in the manifest) is counted with its reason, never an episode; temp and `._` files count nothing; count and modal agree.
#[test]
fn unreadable_validation_artefacts_are_counted_in_the_listing() {
    let dir = temp("listing");
    manifest(&dir);
    put(&dir, "b.json", artefact("b", 1, "2026-11-08T10:00:00+01:00").to_string().as_bytes());
    put(&dir, "a.json", artefact("a", 1, "2026-11-08T09:00:00+01:00").to_string().as_bytes());
    put(&dir, "garbage.json", b"\x00 not json");
    put(&dir, "other.json", br#"{"not": "an artefact"}"#);
    put(&dir, "nine.json", artefact("nine", 9, "2026-11-08T08:00:00+01:00").to_string().as_bytes());
    put(&dir, ".a.json.4f1c.tmp", b"half");
    put(&dir, "._a.json", b"\x00\x05\x16\x07 AppleDouble");

    let episodes = read_validation_episodes(&dir);
    let ids: Vec<&str> = episodes.iter().map(|e| e.episode_id.as_str()).collect();
    assert_eq!(ids, ["a", "b"], "the readable ones, oldest first");
    let summary = validation_summary(&dir).expect("listed");
    assert_eq!(summary.episode_count, episodes.len());
    assert_eq!(summary.device_count, 1);
    assert_eq!(summary.unreadable.len(), 3, "{:?}", summary.unreadable);
    let named = |f: &str| summary.unreadable.iter().find(|u| u.line.starts_with(&format!("{f}: "))).map(|u| u.line.clone());
    assert!(named("garbage.json").is_some(), "{:?}", summary.unreadable);
    assert!(named("other.json").is_some(), "{:?}", summary.unreadable);
    assert!(named("nine.json").is_some_and(|u| u.contains("no validation surface for device 9")), "{:?}", summary.unreadable);
    std::fs::remove_dir_all(&dir).ok();
}

/// Only files the modal cannot show: a summary with no episode and the files counted, not `None`.
/// A `validation` the listing cannot open is counted too.
#[test]
fn a_session_with_only_unreadable_artefacts_is_still_listed() {
    let dir = temp("only-unreadable");
    manifest(&dir);
    put(&dir, "garbage.json", b"{");
    let summary = validation_summary(&dir).expect("listed");
    assert_eq!((summary.episode_count, summary.device_count), (0, 0));
    assert_eq!(summary.unreadable.len(), 1);
    assert!(read_validation_episodes(&dir).is_empty());

    std::fs::remove_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    std::fs::write(dir.join(VALIDATION_DIR), b"in the way").unwrap();
    let summary = validation_summary(&dir).expect("a folder that cannot be listed is counted");
    assert_eq!(summary.unreadable.len(), 1, "{:?}", summary.unreadable);
    assert!(summary.unreadable[0].line.starts_with("validation/: "), "{:?}", summary.unreadable);
    std::fs::remove_dir_all(&dir).ok();
}

fn row(seq: u64, wall_ts: f64, event: JournalEvent) -> JournalRow {
    JournalRow { seq, wall_ts, row: event }
}

/// One completed episode per id on device 1, ten seconds apart from wall 100 s; the ids in
/// `marked` have their nodding step marked 2 s in.
fn journal(ids: &[&str], marked: &[&str]) -> Vec<JournalRow> {
    let mut rows = Vec::new();
    for (k, id) in ids.iter().enumerate() {
        let t = 100.0 + 10.0 * k as f64;
        let seq = rows.len() as u64;
        rows.push(row(seq, t, JournalEvent::ValidationStart { episode_id: (*id).into(), device_id: 1 }));
        if marked.contains(id) {
            rows.push(row(seq + 1, t + 2.0, JournalEvent::ValidationNodStart { episode_id: (*id).into() }));
        }
        rows.push(row(rows.len() as u64, t + 5.0, JournalEvent::ValidationComplete { episode_id: (*id).into() }));
    }
    rows
}

/// A missing or unreadable artefact is one warning naming the file and why, and how the episode was coded (journal mark, or no boundary without one). A readable artefact adds none.
#[test]
fn the_export_warns_on_a_missing_or_unreadable_artefact() {
    let dir = temp("export-warn");
    put(&dir, "good.json", artefact("good", 1, "2026-11-08T09:00:00+01:00").to_string().as_bytes());
    put(&dir, "garbage.json", b"\x00 torn");
    put(&dir, "unmarked.json", b"");
    let journal = journal(&["good", "garbage", "gone", "unmarked"], &["good", "garbage", "gone"]);
    let (spans, warnings) = episodes_with_nod(&dir, &journal, 1, &nod_starts_in(&journal));
    let coded: Vec<(&str, NodBoundary, Option<f64>)> =
        spans.iter().map(|s| (s.episode_id.as_str(), s.nod_boundary, s.nod_wall_ts)).collect();
    assert_eq!(
        coded,
        [
            ("good", NodBoundary::Marked, Some(102.0)),
            ("garbage", NodBoundary::Marked, Some(112.0)),
            ("gone", NodBoundary::Marked, Some(122.0)),
            ("unmarked", NodBoundary::Unsplit, None),
        ]
    );
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    assert!(warnings[0].starts_with("validation/garbage.json could not be read ("), "{}", warnings[0]);
    assert!(warnings[0].ends_with("episode garbage is coded on the journal's nod mark."), "{}", warnings[0]);
    assert!(warnings[1].starts_with("validation/gone.json is missing;"), "{}", warnings[1]);
    assert!(warnings[1].contains("journal's nod mark"), "{}", warnings[1]);
    assert!(warnings[2].starts_with("validation/unmarked.json could not be read"), "{}", warnings[2]);
    assert!(warnings[2].contains("coded without a nod boundary"), "{}", warnings[2]);
    assert!(!warnings[2].contains("journal's nod mark"), "no mark to code on: {}", warnings[2]);
    std::fs::remove_dir_all(&dir).ok();

    // `validation` a regular file: Unreadable on Linux (ENOTDIR), Missing on
    // Windows; either way no warning claims the write never happened.
    let blocked = std::env::temp_dir().join(format!("gazedeck-a27-export-blocked-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&blocked).unwrap();
    std::fs::write(blocked.join(VALIDATION_DIR), b"not a folder").unwrap();
    let rows = self::journal(&["first", "second"], &[]);
    let (_, warnings) = episodes_with_nod(&blocked, &rows, 1, &nod_starts_in(&rows));
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    for (w, id) in warnings.iter().zip(["first", "second"]) {
        assert!(w.contains(&format!("validation/{id}.json")), "{w}");
        assert!(!w.contains("not written at completion"), "{w}");
    }
    std::fs::remove_dir_all(&blocked).ok();
}

/// The recording of device 1 (`cam-1`) with three completed episodes, each marked: `good` with a
/// readable artefact, `garbage` with a torn one, `gone` with none.
pub(super) fn exportable_recording() -> PathBuf {
    let dir = temp("export-run");
    super::test_recording::write_exportable(&dir);
    let rows: Vec<serde_json::Value> = journal(&["good", "garbage", "gone"], &["good", "garbage", "gone"])
        .into_iter()
        .map(|r| {
            let mut v = serde_json::to_value(&r.row).unwrap();
            v["seq"] = serde_json::json!(r.seq);
            v["wall_ts"] = serde_json::json!(r.wall_ts);
            v
        })
        .collect();
    super::test_recording::write_zst(&dir.join(gazedeck_core::recording_format::JOURNAL_FILE), &rows);
    let good = ValidationArtefact::parse(&artefact("good", 1, "2026-11-08T09:00:00+01:00").to_string()).unwrap();
    good.write(&dir).unwrap();
    put(&dir, "garbage.json", b"\x00 torn");
    dir
}

/// The run summary both clients receive (the GUI's DTO, the CLI's `export` line) carries one
/// warning per unusable artefact, when the device exports and when it fails.
#[tokio::test]
async fn export_result_carries_artefact_warnings_for_every_client() {
    let dir = exportable_recording();
    let artefact_warnings = |w: &[String]| -> Vec<String> {
        w.iter().filter(|w| w.starts_with("validation/")).cloned().collect()
    };

    let run = export_for_gazemapper(dir.clone(), None).await.expect("the export runs");
    assert_eq!(run.devices.len(), 1);
    let device = &run.devices[0];
    assert_eq!(device.error, None, "the device exports");
    let said = artefact_warnings(&device.warnings);
    assert_eq!(said.len(), 2, "{:?}", device.warnings);
    assert!(said[0].starts_with("validation/garbage.json could not be read"), "{said:?}");
    assert!(said[1].starts_with("validation/gone.json is missing;"), "{said:?}");

    // A file where the device's folder goes: the device fails and keeps the warnings.
    std::fs::remove_dir_all(dir.join(super::DEFAULT_EXPORT_DIR)).unwrap();
    std::fs::create_dir_all(dir.join(super::DEFAULT_EXPORT_DIR)).unwrap();
    std::fs::write(dir.join(super::DEFAULT_EXPORT_DIR).join("cam-1"), b"in the way").unwrap();
    let run = export_for_gazemapper(dir.clone(), None).await.expect("the export runs");
    let device = &run.devices[0];
    assert!(device.error.is_some(), "the device fails");
    assert_eq!(artefact_warnings(&device.warnings), said, "the same two warnings");
    std::fs::remove_dir_all(&dir).ok();
}

/// A recorded episode's trust and usable follow today's rule on the rederived score,
/// whatever the format it was written in. Five matched targets with `acc` each.
fn five_matched(mut v: serde_json::Value, acc: Option<f64>) -> serde_json::Value {
    let t = |k: usize| {
        serde_json::json!({
            "label": format!("T{k}"), "acc_x_deg": acc, "acc_y_deg": acc, "acc_deg": acc,
            "rms_x_deg": 0.1, "rms_y_deg": 0.1, "rms_deg": 0.1, "std_x_deg": 0.1, "std_y_deg": 0.1,
            "std_deg": 0.1, "data_loss_pct": 1.0, "matched_fixation": true, "match_distance_mm": 5.0,
            "fixation_duration_ms": 800.0, "offset_x_mm": 1.0, "offset_y_mm": 1.0,
        })
    };
    v["target_count"] = 5.into();
    v["device"]["targets"] = (0..5).map(t).collect();
    v["device"]["nod_boundary"] = "marked".into();
    v["device"]["points_window"] = serde_json::json!([100.0, 110.0]);
    v["verdict"] = "all_matched".into();
    v["conditions"] = serde_json::json!([]);
    v
}

#[test]
fn episode_summary_carries_todays_trust() {
    use gazedeck_core::validation::EpisodeVerdict;
    let dir = temp("trust");
    manifest(&dir);
    // 5.8: angles recorded, the closest pair under the need, threshold recorded.
    let mut far = five_matched(artefact("far", 1, "2026-11-08T09:00:00+01:00"), Some(0.7));
    for (k, val) in [
        ("classifier_distance_measured", serde_json::json!(true)),
        ("accuracy_threshold_deg", serde_json::json!(1.5)),
        ("median_acc_deg", serde_json::json!(0.7)),
        ("median_n", serde_json::json!(5)),
        ("layout_min_angle_deg", serde_json::json!(2.4)),
        ("layout_needed_angle_deg", serde_json::json!(4.76)),
    ] {
        far["device"][k] = val;
    }
    put(&dir, "far.json", far.to_string().as_bytes());
    // No threshold, no angles.
    let old = five_matched(artefact("old", 1, "2026-11-08T10:00:00+01:00"), Some(0.7));
    put(&dir, "old.json", old.to_string().as_bytes());
    let old_nan = five_matched(artefact("old_nan", 1, "2026-11-08T11:00:00+01:00"), None);
    put(&dir, "old_nan.json", old_nan.to_string().as_bytes());

    let eps = read_validation_episodes(&dir);
    let got: Vec<_> = eps.iter().map(|e| (e.episode_id.as_str(), e.verdict, e.matches_trusted, e.usable)).collect();
    assert_eq!(
        got,
        [
            ("far", EpisodeVerdict::BeyondLayoutReach, false, false),
            ("old", EpisodeVerdict::AllMatched, true, true),
            ("old_nan", EpisodeVerdict::AllMatched, true, false),
        ]
    );
    assert!(validation_summary(&dir).expect("listed").unreadable.is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

/// The export's coded episodes carry the verdict of the same artefact read that sets the nod split; a torn or missing artefact gives none.
#[test]
fn export_spans_carry_the_artefact_verdict() {
    let dir = temp("export-verdict");
    let good = artefact("good", 1, "2026-11-08T09:00:00+01:00").to_string();
    put(&dir, "good.json", good.as_bytes());
    put(&dir, "garbage.json", b"{\"episode_id\": \"garb");
    let journal = journal(&["good", "garbage", "gone"], &[]);
    let (spans, _) = episodes_with_nod(&dir, &journal, 1, &nod_starts_in(&journal));
    let verdicts: Vec<_> = spans.iter().map(|s| (s.episode_id.as_str(), s.verdict)).collect();
    let judged = ValidationArtefact::parse(&good).unwrap().verdict();
    assert_eq!(verdicts, [("good", Some(judged)), ("garbage", None), ("gone", None)]);
    std::fs::remove_dir_all(&dir).ok();
}
