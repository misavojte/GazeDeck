//! GazePlotter study bundle `notes.csv`: consumer notes joined per participant on the fixations time base; folder-name and duplicate-path warnings.

use std::collections::HashMap;
use std::path::Path;

use gazedeck_analysis::fixations::OfflineFixationConfig;
use gazedeck_analysis::{FIXATIONS_CSV, FIXATION_SAMPLES_CSV};
use serde_json::Value;

use super::fixations_tests::temp_dir;
use super::study_export_tests::{analysed_as, analysed_at, analysed_with, export, in_other_format, read_recs, write_lossy_pair};
use super::test_csv::{col, records};
use super::*;

/// Consumer note row as the recorder writes it (flat `Enveloped<ConsumerRow>`).
pub(super) fn consumer_note(seq: u64, wall_ts: f64, raw: &Value) -> String {
    serde_json::json!({"seq": seq, "wall_ts": wall_ts, "kind": "note", "peer": "127.0.0.1:5000", "device_id": null, "device_ts": null, "recv_ms_k": null, "done_ms_k": null, "rtt_ms": null, "raw": raw}).to_string()
}

/// `lines` verbatim as the session's consumer file: a cut-short tail stays as given.
pub(super) fn write_consumer(dir: &Path, lines: &[String]) {
    use std::io::Write as _;
    let mut enc = zstd::stream::write::Encoder::new(std::fs::File::create(dir.join(gazedeck_core::recording_format::CONSUMER_FILE)).unwrap(), 3).unwrap();
    for l in lines {
        writeln!(enc, "{l}").unwrap();
    }
    enc.finish().unwrap();
}

/// Two notes per recording, raw naming it (`{"rec": name, "n": k}`); the second can be cut mid-write.
fn with_notes(dir: &Path, name: &str, cut_after_first: bool) {
    let mut lines = vec![consumer_note(0, 0.5, &serde_json::json!({"rec": name, "n": 1}))];
    lines.push(if cut_after_first { "{\"seq\":1,\"wall_ts\":1.0,\"kind\":\"no".into() } else { consumer_note(1, 1.0, &serde_json::json!({"rec": name, "n": 2})) });
    write_consumer(dir, &lines);
}

/// (rec, n, participant) per bundle notes.csv row, after checking its header and that `recording` names the folder the note's `rec` does.
fn bundle_notes(dir: &Path) -> Vec<(String, u64, String)> {
    bundle_note_rows(dir).into_iter().map(|n| (n.rec, n.n, n.participant)).collect()
}

struct BundleNote {
    rec: String,
    n: u64,
    participant: String,
    time_s: String,
    timestamp: String,
}

fn bundle_note_rows(dir: &Path) -> Vec<BundleNote> {
    use gazedeck_analysis::export::{NOTES_BUNDLE_HEADER, NOTES_CSV_FILE};
    let text = std::fs::read_to_string(dir.join(NOTES_CSV_FILE)).unwrap();
    assert_eq!(text.lines().next(), Some(NOTES_BUNDLE_HEADER));
    let recs = records(&text);
    recs[1..]
        .iter()
        .map(|r| {
            let raw: Value = serde_json::from_str(&r[col(&recs, "raw")]).unwrap();
            let rec = raw["rec"].as_str().unwrap().to_string();
            assert_eq!(r[col(&recs, "recording")], rec, "{r:?}");
            BundleNote {
                rec,
                n: raw["n"].as_u64().unwrap(),
                participant: r[col(&recs, "participant")].clone(),
                time_s: r[col(&recs, "time_s")].clone(),
                timestamp: r[col(&recs, "timestamp")].clone(),
            }
        })
        .collect()
}

/// Notes at `walls` (`{"rec": name, "n": k}`, k from 1) as the session's consumer file.
fn notes_at(dir: &Path, name: &str, walls: &[f64]) {
    let lines: Vec<String> = walls.iter().zip(1u64..).map(|(w, k)| consumer_note(k - 1, *w, &serde_json::json!({"rec": name, "n": k}))).collect();
    write_consumer(dir, &lines);
}

/// `time_origin_device_ts` of `participant` in `folder`'s `gazeplotter.json` entry.
fn bundle_origin(dir: &Path, folder: &str, participant: &str) -> f64 {
    let json: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    let entry = json["recordings"].as_array().unwrap().iter().find(|r| r["folder"] == folder).unwrap();
    entry["participants"].as_array().unwrap().iter().find(|p| p["name"] == participant).unwrap()["time_origin_device_ts"].as_f64().unwrap()
}

/// Device time of the first sample of `recording`'s own fixation `id` (shortest round trip: exact) and that fixation's own fixations.csv `timestamp`.
fn fixation_start(recording: &Path, id: &str) -> (f64, String) {
    let samples = read_recs(recording, FIXATION_SAMPLES_CSV);
    let (sid, ts) = (col(&samples, "fixation_id"), col(&samples, "device_ts"));
    let start = samples[1..].iter().find(|r| r[sid] == id).unwrap()[ts].parse().unwrap();
    let fixations = read_recs(recording, FIXATIONS_CSV);
    let (fid, stamp, stimulus) = (col(&fixations, "fixation_id"), col(&fixations, "timestamp"), col(&fixations, "stimulus"));
    let row = fixations[1..].iter().find(|r| r[fid] == id && r[stimulus].starts_with("Session")).unwrap();
    (start, row[stamp].clone())
}

/// Two recordings of one participant, b 100 s after a: each note's timestamp is its own recording's fixations.csv time base, so a note at a fixation's first sample prints that fixation's timestamp; rows join on participant + recording + timestamp.
#[test]
fn study_bundle_notes_share_fixations_time_base() {
    let root = temp_dir("study-bundle-notes-time-base");
    let a = analysed_at(&root, "a", "P01", 1000.0);
    let b = analysed_at(&root, "b", "P01", 1100.0);
    let mut starts = HashMap::new();
    for (dir, name, start) in [(&a, "a", 1000.0), (&b, "b", 1100.0)] {
        let (at, stamp) = fixation_start(dir, "2");
        starts.insert(name, stamp);
        notes_at(dir, name, &[start + 0.5, start + 1.0, at]);
    }
    let (summary, dir) = export(&[a.clone(), b.clone()], &root);
    assert_eq!(summary.recordings, 2, "{:?}", summary.left_out);
    let (origin_a, origin_b) = (bundle_origin(&dir, "a", "P01"), bundle_origin(&dir, "b", "P01"));
    assert!(origin_a != origin_b && origin_a != 0.0 && origin_b != 0.0, "{origin_a} {origin_b}");

    let notes = bundle_note_rows(&dir);
    assert_eq!(notes.iter().map(|n| (n.rec.as_str(), n.n)).collect::<Vec<_>>(), [("a", 1), ("a", 2), ("a", 3), ("b", 1), ("b", 2), ("b", 3)]);
    for note in &notes {
        assert_eq!(note.participant, "P01");
        assert!(!note.time_s.is_empty(), "placed: {}", note.rec);
        let origin = bundle_origin(&dir, &note.rec, &note.participant);
        let time_s: f64 = note.time_s.parse().unwrap();
        assert_eq!(note.timestamp, format!("{:.1}", (time_s - origin) * 1000.0), "{} {}", note.rec, note.n);
        if note.n == 3 {
            assert_eq!(note.timestamp, starts[note.rec.as_str()], "note at fixation 2's first sample of {}", note.rec);
        }
    }

    // The fixation a note falls in, found from the two CSVs alone.
    let fixations = read_recs(&dir, FIXATIONS_CSV);
    let (p, rec, ts, dur, kind, stimulus) = (col(&fixations, "participant"), col(&fixations, "recording"), col(&fixations, "timestamp"), col(&fixations, "duration"), col(&fixations, "eyemovementtype"), col(&fixations, "stimulus"));
    for note in notes.iter().filter(|n| n.n == 3) {
        let at: f64 = note.timestamp.parse().unwrap();
        let hits: Vec<&Vec<String>> = fixations[1..]
            .iter()
            .filter(|r| r[p] == note.participant && r[rec] == note.rec && r[kind] == "Fixation" && r[stimulus].starts_with("Session"))
            .filter(|r| r[ts].parse::<f64>().unwrap() <= at && at < r[ts].parse::<f64>().unwrap() + r[dur].parse::<f64>().unwrap())
            .collect();
        assert_eq!(hits.len(), 1, "{} {hits:?}", note.rec);
        assert_eq!(hits[0][ts], note.timestamp);
    }
    // README join, summed in tenths: every placed note falls in exactly one row of its family.
    let tenths = |t: &str| -> i64 { t.replace('.', "").parse().unwrap() };
    for note in &notes {
        let at = tenths(&note.timestamp);
        let hits = fixations[1..]
            .iter()
            .filter(|r| r[p] == note.participant && r[rec] == note.rec && r[stimulus].starts_with("Session"))
            .filter(|r| tenths(&r[ts]) <= at && at < tenths(&r[ts]) + tenths(&r[dur]))
            .count();
        assert_eq!(hits, 1, "{} note {} at {}", note.rec, note.n, note.timestamp);
    }
    std::fs::remove_dir_all(&root).ok();
}

/// A note before the recording's first gaze row keeps its negative timestamp, never clamped to 0.
#[test]
fn study_bundle_note_before_first_gaze_row_keeps_negative_timestamp() {
    let root = temp_dir("study-bundle-notes-negative");
    let a = analysed_at(&root, "a", "P01", 1000.0);
    notes_at(&a, "a", &[999.5, 1000.5]);
    let (_, dir) = export(&[a], &root);
    let origin = bundle_origin(&dir, "a", "P01");
    let notes = bundle_note_rows(&dir);
    assert_eq!(notes.len(), 2);
    let time_s: f64 = notes[0].time_s.parse().unwrap();
    assert!(time_s < origin, "{time_s} before {origin}");
    assert_eq!(notes[0].timestamp, format!("{:.1}", (time_s - origin) * 1000.0));
    assert_eq!(notes[0].timestamp, "-500.0");
    assert_eq!(notes[1].timestamp, "500.0");
    std::fs::remove_dir_all(&root).ok();
}

/// Closed two-wearer recording whose second device recorded no gaze row: the recording is joined, its second wearer has no time origin, so that wearer's notes keep `recording` and `time_s` with an empty `timestamp`; the first wearer's notes use its own origin, never another wearer's.
#[test]
fn study_bundle_notes_of_a_wearer_without_gaze_rows_have_no_timestamp() {
    let root = temp_dir("study-bundle-notes-no-gaze-wearer");
    let a = analysed_with(&root, "a", |d| {
        write_lossy_pair(d);
        super::test_recording::write_zst(&d.join("devices").join("cam-2").join(gazedeck_core::recording_format::GAZES_FILE), &[]);
        notes_at(d, "a", &[100.1, 100.2]);
    });
    let (summary, dir) = export(&[a], &root);
    assert_eq!(summary.recordings, 1, "{:?}", summary.left_out);
    let json: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    let participants = json["recordings"][0]["participants"].as_array().unwrap();
    assert_eq!(participants.len(), 2, "{json}");
    let (first, second) = (participants[0]["name"].as_str().unwrap(), participants[1]["name"].as_str().unwrap());
    // Distinct names: a pairing by name could not pass by accident.
    assert_ne!(first, second);
    assert!(participants[0]["time_origin_device_ts"].is_number(), "{json}");
    assert!(participants[1]["time_origin_device_ts"].is_null(), "{json}");
    let origin = bundle_origin(&dir, "a", first);
    let recs = read_recs(&dir, FIXATIONS_CSV);
    let p = recs[0].iter().position(|h| h == "participant").unwrap();
    let in_fixations: std::collections::HashSet<&str> = recs[1..].iter().map(|r| r[p].as_str()).collect();
    assert!(in_fixations.contains(first) && !in_fixations.contains(second), "{in_fixations:?}");

    let notes = bundle_note_rows(&dir);
    assert_eq!(notes.iter().map(|n| (n.participant.as_str(), n.n)).collect::<Vec<_>>(), [(first, 1), (first, 2), (second, 1), (second, 2)]);
    for note in &notes {
        assert!(!note.time_s.is_empty(), "placed: {} {}", note.participant, note.n);
        if note.participant == first {
            let time_s: f64 = note.time_s.parse().unwrap();
            assert_eq!(note.timestamp, format!("{:.1}", (time_s - origin) * 1000.0), "{}", note.n);
        }
    }
    assert_eq!(notes.iter().filter(|n| n.participant == second && n.timestamp.is_empty()).count(), 2, "g3 notes: no origin");
    assert_eq!(notes.iter().filter(|n| n.participant == first && n.timestamp.parse::<f64>().is_ok()).count(), 2, "neon notes: numeric");
    std::fs::remove_dir_all(&root).ok();
}

/// One recording's consumer file corrupt mid-file: one warning naming it, none of its notes joined; the other recording's notes joined under its folder.
#[test]
fn study_bundle_warns_on_unreadable_consumer_notes() {
    let root = temp_dir("study-bundle-notes-unreadable");
    let a = analysed_as(&root, "a", "P01");
    let b = analysed_as(&root, "b", "P02");
    let note = |n: u64| consumer_note(n, 0.5, &serde_json::json!({"rec": "a", "n": n}));
    write_consumer(&a, &[note(1), "{not json".into(), note(2)]);
    with_notes(&b, "b", false);
    let (summary, dir) = export(&[a, b], &root);
    assert_eq!(summary.recordings, 2, "{:?}", summary.left_out);
    let warnings = bundle_warnings(&dir);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let prefix = format!("a: The consumer notes file {} could not be read (", gazedeck_core::recording_format::CONSUMER_FILE);
    assert!(warnings[0].starts_with(&prefix) && warnings[0].ends_with("), so none of its notes are exported."), "{}", warnings[0]);
    assert_eq!(bundle_notes(&dir).iter().map(|(r, n, _)| (r.as_str(), *n)).collect::<Vec<_>>(), [("b", 1), ("b", 2)]);
    std::fs::remove_dir_all(&root).ok();
}

/// Two recordings in folders of one name under different parents: the bundle says the recording column cannot tell them apart, naming both as parent/folder.
#[test]
fn study_bundle_warns_when_two_recordings_share_a_folder_name() {
    let root = temp_dir("study-bundle-folder-twins");
    let one = analysed_as(&root.join("day1"), "P01", "P01");
    let two = analysed_as(&root.join("day2"), "P01", "P01");
    let (summary, dir) = export(&[one, two], &root);
    assert_eq!(summary.recordings, 2, "{:?}", summary.left_out);
    let warnings = bundle_warnings(&dir);
    let twin: Vec<&String> = warnings.iter().filter(|w| w.contains("cannot tell them apart")).collect();
    assert_eq!(twin.len(), 1, "{warnings:?}");
    assert!(twin[0].contains("day1/P01") && twin[0].contains("day2/P01") && twin[0].contains("recording column"), "{}", twin[0]);

    let other = analysed_as(&root.join("day2"), "P02", "P01");
    let (_, dir) = export(&[root.join("day1").join("P01"), other], &root);
    assert!(!bundle_warnings(&dir).iter().any(|w| w.contains("cannot tell them apart")), "distinct folders: no warning");
    std::fs::remove_dir_all(&root).ok();
}

/// One folder listed twice (same path, or spelled with a trailing `.`) is joined once; a left-out folder listed twice is one left_out entry.
#[test]
fn study_bundle_joins_a_recording_listed_twice_once() {
    let root = temp_dir("study-bundle-listed-twice");
    let a = analysed_as(&root, "a", "P01");
    let (_, once) = export(std::slice::from_ref(&a), &root);
    let (summary, twice) = export(&[a.clone(), a.join("."), a.clone()], &root);
    assert_eq!(summary.recordings, 1);
    assert!(summary.left_out.is_empty(), "{:?}", summary.left_out);
    let read = |d: &Path| std::fs::read_to_string(d.join(FIXATIONS_CSV)).unwrap();
    assert_eq!(read(&twice), read(&once));
    assert!(!bundle_warnings(&twice).iter().any(|w| w.contains("share the folder name")), "{:?}", bundle_warnings(&twice));

    let b = analysed_as(&root, "b", "P02");
    let stale = b.canonicalize().unwrap();
    let mut other = OfflineFixationConfig::default();
    other.i2mc.merge_gap_ms += 7.0;
    let config = OfflineFixationConfig::default();
    let summary = export_study_for_gazeplotter(&[a, b.clone(), b.join(".")], &[], Some("s"), &root.join("exports"), &|d| {
        Some(if d.canonicalize().ok().as_ref() == Some(&stale) { other.clone() } else { config.clone() })
    }, &|_| {})
    .unwrap();
    assert_eq!(summary.recordings, 1);
    assert_eq!(summary.left_out.len(), 1, "{:?}", summary.left_out);
    assert!(summary.left_out[0].reason.contains("outdated"), "{:?}", summary.left_out);
    std::fs::remove_dir_all(&root).ok();
}

/// The summary carries `gazeplotter.json` `warnings` as is, action sentences first (shared participant, twin folders, then notes); every unique path given is joined or left out, so a client's total equals what it sent.
#[test]
fn study_bundle_summary_warnings_match_the_manifest() {
    let root = temp_dir("study-bundle-summary-warnings");
    let one = analysed_as(&root.join("day1"), "P01", "P01");
    let two = analysed_as(&root.join("day2"), "P01", "P02");
    let retake = analysed_as(&root, "retake", "P01");
    with_notes(&two, "P01", true);
    let empty = root.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let paths = [one.clone(), two.clone(), retake, empty];
    let (summary, dir) = export(&paths, &root);
    assert_eq!(summary.recordings + summary.left_out.len(), paths.len(), "{:?}", summary.left_out);
    assert_eq!(summary.warnings, bundle_warnings(&dir));
    let at = |needle: &str| summary.warnings.iter().position(|w| w.contains(needle)).unwrap_or_else(|| panic!("{needle}: {:?}", summary.warnings));
    assert!(at("share a participant") < at("share the folder name") && at("share the folder name") < at("consumer notes"), "{:?}", summary.warnings);

    let (clean, dir) = export(std::slice::from_ref(&one), &root);
    assert_eq!((clean.warnings.clone(), bundle_warnings(&dir)), (Vec::<String>::new(), Vec::new()));
    std::fs::remove_dir_all(&root).ok();
}

fn bundle_warnings(dir: &Path) -> Vec<String> {
    let json: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    json["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).collect()
}

/// Notes of included recordings only, each under its participant as in the bundle fixations.csv; no notes anywhere: header only; a recording whose gaze does not open is left out, notes or none.
#[test]
fn study_bundle_joins_consumer_notes_per_participant() {
    let root = temp_dir("study-bundle-notes");
    let a = analysed_as(&root, "a", "P01");
    let b = analysed_as(&root, "b", "P02");
    let c = analysed_as(&root, "c", "P03");
    for (dir, name) in [(&a, "a"), (&b, "b"), (&c, "c")] {
        with_notes(dir, name, false);
    }
    in_other_format(&b, Some("3.16"));
    let (summary, dir) = export(&[a, b, c], &root);
    assert_eq!(summary.recordings, 2);
    let notes = bundle_notes(&dir);
    assert_eq!(notes.iter().map(|(r, n, _)| (r.as_str(), *n)).collect::<Vec<_>>(), [("a", 1), ("a", 2), ("c", 1), ("c", 2)]);
    let fixations = read_recs(&dir, FIXATIONS_CSV);
    let p = col(&fixations, "participant");
    for (rec, _, participant) in &notes {
        assert_eq!(participant, if rec == "a" { "P01" } else { "P03" });
        assert!(fixations[1..].iter().any(|r| &r[p] == participant), "{participant} in bundle fixations.csv");
    }
    assert!(bundle_warnings(&dir).is_empty(), "{:?}", bundle_warnings(&dir));

    let d = analysed_as(&root, "d", "P04");
    let e = analysed_as(&root, "e", "P05");
    // A corrupt row with rows after it: the session read fails.
    super::test_recording::write_zst(&e.join("devices").join("neon").join(gazedeck_core::recording_format::GAZES_FILE), &[Value::from("bad"), Value::from("bad")]);
    assert!(gazedeck_analysis::recorded_session::RecordedSession::open(&e).is_err(), "gaze data cannot be opened");
    let (summary, dir) = export(&[d, e], &root);
    assert_eq!(summary.recordings, 1, "{:?}", summary.left_out);
    assert!(summary.left_out[0].reason.starts_with("its gaze rows cannot be read: devices") && summary.left_out[0].reason.contains(gazedeck_core::recording_format::GAZES_FILE), "{:?}", summary.left_out);
    assert!(bundle_notes(&dir).is_empty());
    assert!(bundle_warnings(&dir).is_empty(), "{:?}", bundle_warnings(&dir));
    std::fs::remove_dir_all(&root).ok();
}

/// A consumer file cut after its first note: that note joined, one warning naming the folder and file, the recording still in the bundle; the others warn nothing.
#[test]
fn study_bundle_warns_on_cut_short_consumer_notes() {
    let root = temp_dir("study-bundle-notes-cut");
    let a = analysed_as(&root, "a", "P01");
    let b = analysed_as(&root, "b", "P02");
    let c = analysed_as(&root, "c", "P03");
    for (dir, name) in [(&a, "a"), (&b, "b"), (&c, "c")] {
        with_notes(dir, name, name == "b");
    }
    let (summary, dir) = export(&[a, b, c], &root);
    assert_eq!(summary.recordings, 3, "{:?}", summary.left_out);
    let notes = bundle_notes(&dir);
    assert_eq!(notes.iter().map(|(r, n, _)| (r.as_str(), *n)).collect::<Vec<_>>(), [("a", 1), ("a", 2), ("b", 1), ("c", 1), ("c", 2)]);
    let warnings = bundle_warnings(&dir);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].starts_with("b: ") && warnings[0].contains(gazedeck_core::recording_format::CONSUMER_FILE), "{}", warnings[0]);
    let fixations = read_recs(&dir, FIXATIONS_CSV);
    let p = col(&fixations, "participant");
    assert!(fixations[1..].iter().any(|r| r[p] == "P02"));
    let json: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    assert!(json["recordings"].as_array().unwrap().iter().any(|r| r["folder"] == "b"));
    std::fs::remove_dir_all(&root).ok();
}
