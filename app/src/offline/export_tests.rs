//! The pupil sentences of an export.

use std::path::PathBuf;

use gazedeck_analysis::export::REPORT_FILE;
use gazedeck_core::recording_format::{FOOTER_FILE, GAZES_FILE, MANIFEST_FILE, VIDEO_INDEX_FILE};
use serde_json::{json, Value};

use super::study_export_tests::write_lossy_pair;
use super::test_recording::{edit_manifest, write_exportable, write_zst};

/// Export a Neon recording with `footer` (None: no footer.json) and pupil on row 2 when `with_pupil`; returns (sidecar not_contained, device warnings).
async fn export_neon(footer: Option<Value>, with_pupil: bool) -> (Vec<String>, Vec<String>) {
    let dir = std::env::temp_dir().join(format!("gazedeck-p78-{}", uuid::Uuid::new_v4()));
    write_exportable(&dir);
    edit_manifest(&dir, |m| m["devices"][0]["device_type"] = "neon".into());
    if let Some(f) = footer {
        std::fs::write(dir.join(FOOTER_FILE), f.to_string()).unwrap();
    }
    if with_pupil {
        let gazes: Vec<Value> = (0..5)
            .map(|k| {
                let d = 1000.0 + f64::from(k) * 0.1;
                let mut row = json!({
                    "seq": k, "wall_ts": d - 900.0, "device_ts": d, "x_px": 1.0, "y_px": 1.0, "raw_x_norm": 0.5,
                    "raw_y_norm": 0.25, "valid": true, "dropped_by_freshness": false,
                });
                if k == 2 {
                    row["pupil_diameter_mm"] = json!([3.5, null]);
                }
                row
            })
            .collect();
        write_zst(&dir.join("devices").join("cam-1").join(GAZES_FILE), &gazes);
    }
    assert!(dir.join(MANIFEST_FILE).exists());
    let run = crate::GazeDeck::for_tests().export_session_for_gazemapper(dir.clone(), None).await.expect("export runs");
    let device = &run.devices[0];
    assert_eq!(device.error, None);
    let sidecar: Value =
        serde_json::from_str(&std::fs::read_to_string(PathBuf::from(device.dir.clone().unwrap()).join(REPORT_FILE)).unwrap()).unwrap();
    let said = sidecar["not_contained"].as_array().unwrap().iter().filter_map(Value::as_str).map(String::from).collect();
    let warnings = device.warnings.clone();
    std::fs::remove_dir_all(&dir).ok();
    (said, warnings)
}

fn pupil_sentences(texts: &[String]) -> Vec<&String> {
    texts.iter().filter(|s| s.starts_with("No pupil diameter") || s.starts_with("Part of this recording")).collect()
}

/// No footer: did not close. Footer without this device, or this device without the key: footer.json has no gaze_payload_bytes for it. Empty list: no gaze, no advice. Lengths under 65 B: the Compute eye state sentence.
#[tokio::test]
async fn why_no_pupil_tells_a_missing_footer_from_a_missing_device() {
    let not_in_footer = "footer.json has no gaze_payload_bytes for this device";
    let cases: [(Option<Value>, &str); 5] = [
        (Some(json!({"devices": [{"device_id": 1, "gaze_payload_bytes": []}]})), "the Neon sent no gaze (footer gaze_payload_bytes is empty)"),
        (None, "the recording did not close (no footer.json gaze_payload_bytes)"),
        (Some(json!({"devices": [{"device_id": 2, "gaze_payload_bytes": [9]}]})), not_in_footer),
        (Some(json!({"devices": [{"device_id": 1, "label": "Neon A"}]})), not_in_footer),
        (
            Some(json!({"devices": [{"device_id": 1, "gaze_payload_bytes": [9, 25]}]})),
            "No pupil diameter in this recording: the Neon sent gaze payloads of 9, 25 B (footer gaze_payload_bytes), which carry no eye state. Turn on Compute eye state in the Companion app.",
        ),
    ];
    for (footer, expected) in cases {
        let what = format!("{footer:?}");
        let (said, warnings) = export_neon(footer.clone(), false).await;
        for texts in [&said, &warnings] {
            let whys = pupil_sentences(texts);
            assert!(whys.len() == 1 && whys[0].contains(expected), "{what}: {texts:?}");
            if expected.contains("sent no gaze") {
                assert!(!texts.iter().any(|s| s.contains("Compute eye state")), "{what}: {texts:?}");
            }
            if footer.is_some() {
                assert!(!texts.iter().any(|s| s.contains("did not close")), "{what}: {texts:?}");
            }
        }
    }
}

/// The why-sentence is a device export warning too (CLI `export` line, GUI row), word for word.
#[tokio::test]
async fn the_no_pupil_sentence_reaches_the_export_warnings() {
    for footer in [None, Some(json!({"devices": [{"device_id": 1, "gaze_payload_bytes": [9]}]}))] {
        let (said, warnings) = export_neon(footer, false).await;
        let in_sidecar = pupil_sentences(&said);
        assert_eq!(in_sidecar.len(), 1, "{said:?}");
        assert_eq!(pupil_sentences(&warnings), in_sidecar, "{warnings:?}");
    }
    let (said, warnings) = export_neon(Some(json!({"devices": [{"device_id": 1, "gaze_payload_bytes": [105]}]})), true).await;
    assert!(pupil_sentences(&said).is_empty() && pupil_sentences(&warnings).is_empty(), "pupil throughout: nothing to say");
}

/// Payloads with and without eye state, some rows with pupil: part of the recording has none, naming the lengths.
#[tokio::test]
async fn a_neon_recording_with_eye_state_part_of_the_time_says_so() {
    let (said, warnings) = export_neon(Some(json!({"devices": [{"device_id": 1, "gaze_payload_bytes": [9, 65]}]})), true).await;
    let expected = "Part of this recording has no pupil diameter: the Neon sent gaze payloads of 9, 65 B (footer gaze_payload_bytes), so Compute eye state was off for part of it; those rows have empty pupil cells.";
    for texts in [&said, &warnings] {
        let s = pupil_sentences(texts);
        assert!(s.len() == 1 && s[0] == expected, "{texts:?}");
    }
}

/// The device folder's report carries its entry of the listing's quality; an older revision's report in the folder is replaced.
#[tokio::test]
async fn gazemapper_report_carries_listing_quality() {
    let sessions = std::env::temp_dir().join(format!("gazedeck-p114-{}", uuid::Uuid::new_v4()));
    let dir = sessions.join("r");
    write_exportable(&dir);
    edit_manifest(&dir, |m| m["devices"][0]["device_type"] = "neon".into());
    let listed = super::recorded_sessions(&sessions, &[]).unwrap();
    let quality = serde_json::to_value(&listed[0].quality.as_ref().unwrap().devices[0]).unwrap();
    let old = dir.join(super::DEFAULT_EXPORT_DIR).join("cam-1");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join(REPORT_FILE), json!({"schema": 1, "analysis_revision": 0}).to_string()).unwrap();
    let run = crate::GazeDeck::for_tests().export_session_for_gazemapper(dir.clone(), None).await.expect("export runs");
    assert_eq!(run.devices.len(), 1);
    let out = PathBuf::from(run.devices[0].dir.clone().unwrap());
    assert_eq!(out, old);
    let report: Value = serde_json::from_str(&std::fs::read_to_string(out.join(REPORT_FILE)).unwrap()).unwrap();
    assert_eq!(report["analysis_revision"], gazedeck_analysis::provenance::EXPORT_REVISION);
    assert_eq!(report["quality"], quality);
    assert!(quality["reasons"].as_array().is_some_and(|r| !r.is_empty()), "{quality}");
    std::fs::remove_dir_all(&sessions).ok();
}

/// Neon and G3, only the G3 lossy: each folder carries its own device's entry, so the two words differ; none is null.
#[tokio::test]
async fn each_device_folder_carries_its_own_quality() {
    let sessions = std::env::temp_dir().join(format!("gazedeck-pairq-{}", uuid::Uuid::new_v4()));
    let dir = sessions.join("r");
    write_exportable(&dir);
    write_lossy_pair(&dir);
    let listed = super::recorded_sessions(&sessions, &[]).unwrap();
    let entries = listed[0].quality.as_ref().unwrap().devices.clone();
    let run = crate::GazeDeck::for_tests().export_session_for_gazemapper(dir.clone(), None).await.expect("export runs");
    assert_eq!(run.devices.len(), 2, "{:?}", run.devices);
    let mut words = Vec::new();
    for d in &run.devices {
        let out = PathBuf::from(d.dir.clone().unwrap_or_else(|| panic!("{d:?}")));
        let report: Value = serde_json::from_str(&std::fs::read_to_string(out.join(REPORT_FILE)).unwrap()).unwrap();
        let id = report["device"]["device_id"].as_u64().unwrap();
        let own = entries.iter().find(|e| u64::from(e.device_id) == id).unwrap();
        assert_eq!(report["quality"], serde_json::to_value(own).unwrap(), "{id}");
        words.push(report["quality"]["word"].clone());
    }
    assert_eq!(words, [json!("usable"), json!("check")]);
    std::fs::remove_dir_all(&sessions).ok();
}

/// One manifest device_type gives both the gazeMapper tracker words and the quality's c1 clause.
#[tokio::test]
async fn export_tracker_words_and_quality_clause_share_manifest_device_type() {
    use super::test_recording::{device_integrity, footer, loss_block, plain_profile, record_trackers};
    use gazedeck_core::device::DeviceType;
    use gazedeck_core::recording_format::MANIFEST_FILE;
    for (ty, name, clause, other) in [
        (DeviceType::TobiiG3, "GazeDeck Tobii Glasses 3", "G3 marks gaze invalid whenever it reports no gaze", "Neon marks gaze invalid"),
        (DeviceType::Neon, "GazeDeck Neon", "Neon marks gaze invalid only while the glasses are not worn", "G3 marks gaze invalid"),
    ] {
        // The tracker's `device_type` as core's writer stores it, on a recording that carries video and gaze.
        let sessions = std::env::temp_dir().join(format!("gazedeck-m78-{}", uuid::Uuid::new_v4()));
        let written = record_trackers(&sessions, &plain_profile("m78"), &[ty]);
        let stored: Value = serde_json::from_str(&std::fs::read_to_string(written.join(MANIFEST_FILE)).unwrap()).unwrap();
        std::fs::remove_dir_all(&sessions).ok();
        let dir = std::env::temp_dir().join(format!("gazedeck-m67-{}", uuid::Uuid::new_v4()));
        write_exportable(&dir);
        edit_manifest(&dir, |m| m["devices"][0]["device_type"] = stored["devices"][0]["device_type"].clone());
        let mut f = footer(&[device_integrity(true, 0, 0)], true);
        f["devices"][0]["q3_data_loss"] = loss_block(1000, 300, 0, 0);
        std::fs::write(dir.join(FOOTER_FILE), f.to_string()).unwrap();
        let run = crate::GazeDeck::for_tests().export_session_for_gazemapper(dir.clone(), None).await.expect("export runs");
        let device = &run.devices[0];
        let report: Option<Value> =
            device.dir.as_ref().and_then(|d| serde_json::from_str(&std::fs::read_to_string(PathBuf::from(d).join(REPORT_FILE)).ok()?).ok());
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(device.eye_tracker_name, name, "{device:?}");
        let report = report.unwrap_or_else(|| panic!("{ty:?}: no report: {device:?}"));
        assert_eq!(report["device"]["device_type"], ty.wire_name(), "{ty:?}");
        let reasons: Vec<&str> = report["quality"]["reasons"].as_array().map(|r| r.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        assert!(reasons.iter().any(|r| r.contains("30.0% of recorded gaze samples were marked invalid") && r.contains(clause)), "{ty:?}: {reasons:?}");
        assert!(reasons.iter().all(|r| !r.contains(other)), "{ty:?}: {reasons:?}");
    }
}

/// Two wearers, one consumer file (2 notes, an echo, a pong): each device folder's notes.csv lists both notes in arrival order, placed on that device's own clock (cam-2 runs 5 s ahead), participant as its gaze.csv, raw parsing back to the stored JSON.
#[tokio::test]
async fn gazemapper_export_writes_consumer_notes_per_device() {
    use super::test_csv::{col, records};
    use super::study_export_notes_tests::{consumer_note, write_consumer};
    use gazedeck_analysis::export::{NOTES_CSV_FILE, NOTES_CSV_HEADER};
    use gazedeck_analysis::recorded_session::RecordedSession;
    use gazedeck_core::recording_format::CLOCK_PROBE_FILE;

    let dir = std::env::temp_dir().join(format!("gazedeck-p120-{}", uuid::Uuid::new_v4()));
    write_exportable(&dir);
    write_lossy_pair(&dir);
    let cam2 = dir.join("devices").join("cam-2");
    let probe: Vec<Value> = (0..10)
        .map(|k| {
            let send = 99.0 + f64::from(k) * 0.5;
            json!({"host_send_s": send, "host_recv_s": send + 0.002, "device_s": send + 905.001, "rtt_ms": 2.0})
        })
        .collect();
    write_zst(&cam2.join(CLOCK_PROBE_FILE), &probe);
    let gazes: Vec<Value> = (0..5)
        .map(|k| {
            let d = 1000.0 + f64::from(k) * 0.1;
            json!({
                "seq": k, "wall_ts": d - 905.0, "device_ts": d, "x_px": 1.0, "y_px": 1.0, "raw_x_norm": 0.5,
                "raw_y_norm": 0.25, "valid": true, "dropped_by_freshness": false,
            })
        })
        .collect();
    write_zst(&cam2.join(GAZES_FILE), &gazes);
    let stored = [json!({"trial": 12, "event": "onset, a \"quoted\" text"}), json!({"trial": 13, "event": "offset"})];
    let walls = [100.25, 101.5];
    write_consumer(
        &dir,
        &[
            consumer_note(0, walls[0], &stored[0]),
            json!({"seq": 1, "wall_ts": 100.3, "kind": "echo", "peer": "127.0.0.1:5000", "device_id": 1, "device_ts": 1000.1, "recv_ms_k": 5.0, "done_ms_k": 6.0, "rtt_ms": null, "raw": null}).to_string(),
            json!({"seq": 2, "wall_ts": 100.4, "kind": "pong", "peer": "127.0.0.1:5000", "device_id": null, "device_ts": null, "recv_ms_k": null, "done_ms_k": null, "rtt_ms": 3.0, "raw": null}).to_string(),
            consumer_note(3, walls[1], &stored[1]),
        ],
    );

    let run = crate::GazeDeck::for_tests().export_session_for_gazemapper(dir.clone(), None).await.expect("export runs");
    let session = RecordedSession::open(&dir).unwrap();
    assert_eq!(run.devices.len(), 2);
    let mut times: Vec<Vec<f64>> = Vec::new();
    for (result, device) in run.devices.iter().zip(session.devices()) {
        assert_eq!(result.error, None);
        let folder = PathBuf::from(result.dir.clone().unwrap());
        assert!(folder.ends_with(device.directory()), "{folder:?}");
        assert!(!result.warnings.iter().any(|w| w.contains("notes")), "{:?}", result.warnings);
        let text = std::fs::read_to_string(folder.join(NOTES_CSV_FILE)).unwrap();
        assert_eq!(text.lines().next(), Some(NOTES_CSV_HEADER));
        let recs = records(&text);
        assert_eq!(recs.len(), 3, "the 2 notes only: {text}");
        let gaze = records(&std::fs::read_to_string(folder.join("gaze.csv")).unwrap());
        let participant = &gaze[1][col(&gaze, "participant")];
        let clock = device.wall_to_device();
        for ((row, raw), wall) in recs[1..].iter().zip(&stored).zip(walls) {
            assert_eq!(&row[col(&recs, "participant")], participant);
            assert_eq!(row[col(&recs, "time_s")].parse::<f64>().unwrap(), clock.device_at(wall).unwrap(), "{row:?}");
            assert_eq!(row[col(&recs, "clock")], "two_way_probe");
            assert_eq!(row[col(&recs, "wall_ts")].parse::<f64>().unwrap(), wall);
            assert_eq!(row[col(&recs, "peer")], "127.0.0.1:5000");
            assert_eq!(&serde_json::from_str::<Value>(&row[col(&recs, "raw")]).unwrap(), raw);
        }
        times.push(recs[1..].iter().map(|r| r[col(&recs, "time_s")].parse().unwrap()).collect());
    }
    for (one, two) in times[0].iter().zip(&times[1]) {
        assert!((two - one - 5.0).abs() < 1e-3, "each on its own clock: {times:?}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// A device's video index torn mid-stream fails that device only: its row names the file relative to the recording, as written (lowercase `devices`), never the folder.
#[tokio::test]
async fn export_device_error_names_the_file_not_the_folder() {
    let dir = std::env::temp_dir().join(format!("gazedeck-export-torn-index-{}", uuid::Uuid::new_v4()));
    write_exportable(&dir);
    let device = std::fs::read_dir(dir.join("devices")).unwrap().next().unwrap().unwrap().path();
    let index = device.join(VIDEO_INDEX_FILE);
    let rows = zstd::decode_all(&std::fs::read(&index).unwrap()[..]).unwrap();
    let first = String::from_utf8(rows).unwrap().lines().next().unwrap().to_string();
    std::fs::write(&index, zstd::encode_all(format!("{first}\n{{garbage\n{first}\n").as_bytes(), 3).unwrap()).unwrap();
    let summary = super::export::export_for_gazemapper(dir.clone(), None).await.expect("the run itself reads");
    let err = summary.devices.iter().find_map(|d| d.error.clone()).unwrap_or_else(|| panic!("{summary:?}"));
    let want = std::path::Path::new("devices").join(device.file_name().unwrap()).join(VIDEO_INDEX_FILE);
    assert!(err.starts_with(&format!("{}: ", want.display())), "{err}");
    assert!(!err.contains(&dir.display().to_string()), "{err}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A corrupt manifest fails the whole export: the error names it relative to the recording, never the folder.
#[tokio::test]
async fn export_failure_names_the_file_not_the_folder() {
    let dir = std::env::temp_dir().join(format!("gazedeck-export-corrupt-{}", uuid::Uuid::new_v4()));
    write_exportable(&dir);
    std::fs::write(dir.join(MANIFEST_FILE), "{ not json").unwrap();
    let err = super::export::export_for_gazemapper(dir.clone(), None).await.expect_err("unreadable");
    assert!(err.starts_with("manifest.json: "), "{err}");
    assert!(!err.contains(&dir.display().to_string()), "{err}");
    std::fs::remove_dir_all(&dir).ok();
}
