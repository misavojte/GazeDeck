//! GazePlotter study bundle `gaze.csv`: every gaze row of every included recording, named by stimulus; recordings whose gaze is not what was analysed are left out.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use gazedeck_analysis::export::{SampleCsv, SampleRows, SAMPLE_CSV_FILE, SAMPLE_CSV_HEADER};
use gazedeck_analysis::fixations::report::Report;
use gazedeck_analysis::fixations::OfflineFixationConfig;
use gazedeck_analysis::recorded_session::RecordedSession;
use gazedeck_analysis::{FIXATIONS_CSV, FIXATION_SAMPLES_CSV};
use gazedeck_core::recording_format::{CLOCK_PROBE_FILE, GAZES_FILE, JOURNAL_FILE, VIDEO_INDEX_FILE};

use super::fixations_tests::temp_dir;
use super::study_export_notes_tests::{consumer_note, write_consumer};
use super::study_export_tests::write_lossy_pair;
use super::test_csv::{col, records};
use super::test_recording::{edit_manifest, write_exportable, write_zst};
use super::*;

fn export(paths: &[PathBuf], root: &Path) -> (StudyExportSummary, PathBuf) {
    let config = OfflineFixationConfig::default();
    let summary = export_study_for_gazeplotter(paths, &[], Some("study"), &root.join("exports"), &|_| Some(config.clone()), &|_| {}).unwrap();
    let dir = PathBuf::from(&summary.dir);
    (summary, dir)
}

fn analyse(dir: &Path) {
    gazedeck_analysis::run(dir, &OfflineFixationConfig::default()).expect("fixations compute");
}

/// A `write_recording_at` recording (fixations, one validation episode) labelled `label`, analysed.
fn analysed_as(root: &Path, name: &str, label: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    super::fixations_tests::write_recording_at(&dir, None, 0.0);
    edit_manifest(&dir, |m| m["label"] = label.into());
    analyse(&dir);
    dir
}

/// The bundle's gaze.csv records after checking its header.
fn bundle_gaze(dir: &Path) -> Vec<Vec<String>> {
    let text = std::fs::read_to_string(dir.join(SAMPLE_CSV_FILE)).unwrap();
    assert_eq!(text.lines().next(), Some(format!("{SAMPLE_CSV_HEADER},recording,stimulus,segment").as_str()));
    records(&text)
}

/// Bundle gaze rows of `folder`, in file order.
fn rows_of<'a>(recs: &'a [Vec<String>], folder: &str) -> Vec<&'a Vec<String>> {
    let c = col(recs, "recording");
    recs[1..].iter().filter(|r| r[c] == folder).collect()
}

/// Every device's gaze file lines, decompressed.
fn gaze_lines(device: &Path) -> Vec<String> {
    let raw = zstd::decode_all(std::fs::File::open(device.join(GAZES_FILE)).unwrap()).unwrap();
    String::from_utf8(raw).unwrap().lines().map(String::from).collect()
}

fn write_gaze_text(device: &Path, text: &str) {
    std::fs::write(device.join(GAZES_FILE), zstd::encode_all(text.as_bytes(), 0).unwrap()).unwrap();
}

fn total_gaze_rows(dir: &Path) -> usize {
    RecordedSession::open(dir).unwrap().devices().iter().map(|d| d.gazes().len()).sum()
}

#[test]
fn study_bundle_gaze_csv_joins_every_sample() {
    let root = temp_dir("study-bundle-gaze");
    let a = analysed_as(&root, "a", "P01");
    let b = analysed_as(&root, "b", "P02");
    let (summary, dir) = export(&[a.clone(), b.clone()], &root);
    let bundle = bundle_gaze(&dir);
    let mut total = 0;
    for rec in [&a, &b] {
        let folder = rec.file_name().unwrap().to_string_lossy().into_owned();
        let session = RecordedSession::open(rec).unwrap();
        let mut own = vec![records(SAMPLE_CSV_HEADER)[0].clone()];
        for d in session.devices() {
            let path = root.join(format!("{folder}-{}.csv", d.device_id()));
            let (participant, clock) = (d.participant().to_string(), d.wall_to_device());
            let rows = SampleRows { gazes: d.gazes(), surfaces: d.surfaces(), journal: session.journal(), device_id: d.device_id(), participant: &participant, clock: &clock };
            SampleCsv::write(&rows, &path).unwrap();
            own.extend(records(&std::fs::read_to_string(&path).unwrap()).into_iter().skip(1));
        }
        let joined = rows_of(&bundle, &folder);
        assert_eq!(joined.len(), own.len() - 1, "every gaze row of {folder}");
        assert!(!joined.is_empty());
        for (j, o) in joined.iter().zip(&own[1..]) {
            assert_eq!(&j[..j.len() - 3], &o[..], "{folder}: per-recording row plus recording, stimulus, segment");
        }
        let fixations = records(&std::fs::read_to_string(rec.join(FIXATIONS_CSV)).unwrap());
        let fp = col(&fixations, "participant");
        let gp = col(&bundle, "participant");
        assert!(joined.iter().all(|r| fixations[1..].iter().any(|f| f[fp] == r[gp])), "participant is the fixations.csv one");
        total += joined.len();
    }
    assert_eq!(bundle.len() - 1, total);
    assert_eq!(summary.gaze_rows, total, "the summary counts gaze.csv data rows");
    std::fs::remove_dir_all(&root).ok();
}

/// Device minus host wall: real stamps, ~1.76e9 s with sub-us digits.
const OFFSET: f64 = 1_763_999_900.123_456_7;

/// A [`write_exportable`] recording re-stamped to real device times: 60 gaze rows every 5 ms from host wall 100.0,
/// a two-way probe at `OFFSET`, and `journal` (`(wall, event)`).
fn real_stamps(dir: &Path, journal: &[(f64, Value)]) {
    write_exportable(dir);
    let dev = dir.join("devices").join("cam-1");
    write_probe(&dev, 99.0, 10, |_| OFFSET);
    write_gazes(&dev, 60, 0.0);
    write_journal_at(dir, journal);
}

/// `n` two-way probe exchanges every 0.5 s from host `from`, device minus host `offset(send)`.
fn write_probe(dev: &Path, from: f64, n: u32, offset: impl Fn(f64) -> f64) {
    let probe: Vec<Value> = (0..n)
        .map(|k| {
            let send = from + f64::from(k) * 0.5;
            json!({"host_send_s": send, "host_recv_s": send + 0.002, "device_s": send + 0.001 + offset(send), "rtt_ms": 2.0})
        })
        .collect();
    write_zst(&dev.join(CLOCK_PROBE_FILE), &probe);
}

/// `n` gaze rows every 5 ms from host wall 100.0, each arriving `late_s` after capture on the `OFFSET` clock.
fn write_gazes(dev: &Path, n: u32, late_s: f64) {
    let gazes: Vec<Value> = (0..n)
        .map(|k| {
            let wall = 100.0 + f64::from(k) * 0.005;
            json!({
                "seq": k, "wall_ts": wall, "device_ts": wall + OFFSET - late_s, "x_px": 1.0, "y_px": 1.0, "raw_x_norm": 0.5,
                "raw_y_norm": 0.25, "valid": true, "dropped_by_freshness": false,
            })
        })
        .collect();
    write_zst(&dev.join(GAZES_FILE), &gazes);
}

/// `journal` (`(wall, event)`) as the session journal, seq in list order.
fn write_journal_at(dir: &Path, journal: &[(f64, Value)]) {
    let rows: Vec<Value> = journal
        .iter()
        .enumerate()
        .map(|(seq, (wall, e))| {
            let mut r = e.clone();
            r["seq"] = seq.into();
            r["wall_ts"] = (*wall).into();
            r
        })
        .collect();
    write_zst(&dir.join(JOURNAL_FILE), &rows);
}

/// Index of the row whose `time_s` is within the reparse slack of `t`.
fn row_at(rows: &[&Vec<String>], time: usize, t: f64) -> usize {
    rows.iter().position(|r| (r[time].parse::<f64>().unwrap() - t).abs() < 1e-6).unwrap_or_else(|| panic!("no row at {t}"))
}

#[test]
fn study_bundle_gaze_rows_name_their_validation_stimulus() {
    let root = temp_dir("study-bundle-gaze-stimulus");
    let dir = root.join("a");
    let start = |ep: &str| json!({"type": "ValidationStart", "episode_id": ep, "device_id": 1});
    let complete = |ep: &str| json!({"type": "ValidationComplete", "episode_id": ep});
    real_stamps(
        &dir,
        &[
            (100.0525, start("ok")),
            (100.0825, complete("ok")),
            (100.1025, start("no")),
            (100.1325, complete("no")),
            (100.1330, json!({"type": "ValidationRejected", "episode_id": "no"})),
            (100.1525, start("void")),
            (100.1725, json!({"type": "ValidationCancel", "episode_id": "void", "reason": "slipped"})),
            (100.2025, start("open")),
        ],
    );
    analyse(&dir);
    let (_, out) = export(std::slice::from_ref(&dir), &root);
    let bundle = bundle_gaze(&out);
    let rows = rows_of(&bundle, "a");
    let (time, stim) = (col(&bundle, "time_s"), col(&bundle, "stimulus"));
    assert_eq!(rows.len(), 60);
    // Bounds as a reader gets them: reparsed from fixations.report.json.
    let report = Report::read(&dir).unwrap().unwrap();
    let named: Vec<&str> = report.results.iter().map(|r| r.stimulus.as_str()).collect();
    assert_eq!(named, ["Session", "Validation 1", "Validation 2 (rejected)"], "cancelled and unterminated episodes are no stimulus");
    let fixations = records(&std::fs::read_to_string(dir.join(FIXATIONS_CSV)).unwrap());
    let fixation_stimuli: Vec<&String> = fixations[1..].iter().map(|r| &r[col(&fixations, "stimulus")]).collect();
    for r in &report.results[1..] {
        let (s, e) = (r.device_start.unwrap(), r.device_end.unwrap());
        assert!(s > 1.7e9 && s.fract() != 0.0, "real stamps: {s}");
        let (first, last) = (row_at(&rows, time, s), row_at(&rows, time, e));
        assert!(last > first);
        assert_eq!(rows[first - 1][stim], "Session", "just before {}", r.stimulus);
        assert_eq!(rows[first][stim], r.stimulus, "first of {}", r.stimulus);
        assert_eq!(rows[last][stim], r.stimulus, "last of {}", r.stimulus);
        assert_eq!(rows[last + 1][stim], "Session", "just after {}", r.stimulus);
        assert_eq!(rows.iter().filter(|g| g[stim] == r.stimulus).count(), r.n_samples);
        assert!(fixation_stimuli.contains(&&r.stimulus), "fixations.csv names {} alike: {fixation_stimuli:?}", r.stimulus);
    }
    let session = rows.len() - report.results[1..].iter().map(|r| r.n_samples).sum::<usize>();
    assert_eq!(rows.iter().filter(|g| g[stim] == "Session").count(), session, "cancelled and open episodes' rows read Session");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn study_bundle_gaze_stimulus_follows_its_own_device() {
    let root = temp_dir("study-bundle-gaze-device");
    let dir = root.join("pair");
    write_exportable(&dir);
    write_lossy_pair(&dir);
    edit_manifest(&dir, |m| m["profile"]["validation_enabled"] = true.into());
    // Only device 2 validates: device times 1000.15 .. 1000.35 hold its rows at 1000.2 and 1000.3.
    write_zst(
        &dir.join(JOURNAL_FILE),
        &[
            json!({"seq": 0, "wall_ts": 100.15, "type": "ValidationStart", "episode_id": "b", "device_id": 2}),
            json!({"seq": 1, "wall_ts": 100.35, "type": "ValidationComplete", "episode_id": "b"}),
        ],
    );
    analyse(&dir);
    let report = Report::read(&dir).unwrap().unwrap();
    let v = report.results.iter().find(|r| r.stimulus == "Validation 1").expect("B's episode");
    let (a, b) = (&report.source[0].participant, &report.source[1].participant);
    assert_eq!(&v.participant, b);
    let (_, out) = export(std::slice::from_ref(&dir), &root);
    let bundle = bundle_gaze(&out);
    let (p, stim, time) = (col(&bundle, "participant"), col(&bundle, "stimulus"), col(&bundle, "time_s"));
    let of = |who: &String| bundle[1..].iter().filter(|r| &r[p] == who).collect::<Vec<_>>();
    assert_eq!(of(a).len(), 5);
    assert!(of(a).iter().all(|r| r[stim] == "Session"), "A completed no validation");
    let inside = |r: &&Vec<String>| {
        let t: f64 = r[time].parse().unwrap();
        t >= v.device_start.unwrap() - 1e-6 && t <= v.device_end.unwrap() + 1e-6
    };
    let bs = of(b);
    assert_eq!(bs.iter().filter(|r| inside(r)).count(), 2);
    assert!(bs.iter().all(|r| r[stim] == if inside(r) { "Validation 1" } else { "Session" }), "{bs:?}");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn study_bundle_leaves_out_a_recording_whose_gaze_cannot_be_read() {
    let root = temp_dir("study-bundle-gaze-unreadable");
    let bad = analysed_as(&root, "a", "P01");
    let good = analysed_as(&root, "b", "P01");
    for (dir, name) in [(&bad, "a"), (&good, "b")] {
        let lines = vec![consumer_note(0, 0.5, &json!({"rec": name, "n": 1})), consumer_note(1, 1.0, &json!({"rec": name, "n": 2}))];
        write_consumer(dir, &lines);
    }
    // A corrupt row followed by valid ones: not a cut-short tail, an unreadable stream.
    let device = bad.join("devices").join("neon");
    let mut lines = gaze_lines(&device);
    lines.insert(1, "{\"seq\": not json".into());
    write_gaze_text(&device, &(lines.join("\n") + "\n"));
    assert!(RecordedSession::open(&bad).is_err());
    let (alone, alone_dir) = export(std::slice::from_ref(&good), &root);
    let (summary, dir) = export(&[bad.clone(), good.clone()], &root);
    assert_eq!(summary.left_out.len(), 1, "{summary:?}");
    assert_eq!(summary.left_out[0].path, bad.display().to_string());
    let reason = &summary.left_out[0].reason;
    assert!(reason.starts_with("its gaze rows cannot be read") && reason.contains(GAZES_FILE), "{reason}");
    assert_eq!((summary.recordings, summary.rows), (1, alone.rows));
    for file in [FIXATIONS_CSV, FIXATION_SAMPLES_CSV, gazedeck_analysis::export::NOTES_CSV_FILE, SAMPLE_CSV_FILE] {
        assert_eq!(std::fs::read_to_string(dir.join(file)).unwrap(), std::fs::read_to_string(alone_dir.join(file)).unwrap(), "{file}: the good recording's alone, same ids");
    }
    let notes = records(&std::fs::read_to_string(dir.join(gazedeck_analysis::export::NOTES_CSV_FILE)).unwrap());
    assert_eq!(notes.len() - 1, 2, "b's notes only");
    let gaze = bundle_gaze(&dir);
    assert!(rows_of(&gaze, "a").is_empty() && !rows_of(&gaze, "b").is_empty());
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    assert_eq!(manifest["recordings"].as_array().unwrap().len(), 1);
    assert_eq!(manifest["recordings"][0]["folder"], "b");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn study_bundle_leaves_out_a_recording_whose_gaze_was_cut_after_analysis() {
    let root = temp_dir("study-bundle-gaze-cut");
    let cut = analysed_as(&root, "cut", "P01");
    let device = cut.join("devices").join("neon");
    let lines = gaze_lines(&device);
    let kept = lines.len() * 3 / 5;
    write_gaze_text(&device, &(lines[..kept].join("\n") + "\n"));
    // Cut short before analysis (crash recovery): a final partial line, analysed as it is.
    let crashed = root.join("crashed");
    std::fs::create_dir_all(&crashed).unwrap();
    super::fixations_tests::write_recording_at(&crashed, None, 0.0);
    edit_manifest(&crashed, |m| m["label"] = "P02".into());
    let device = crashed.join("devices").join("neon");
    let lines = gaze_lines(&device);
    write_gaze_text(&device, &(lines.join("\n") + "\n{\"seq\": 9999, \"wall_"));
    analyse(&crashed);
    let readable = total_gaze_rows(&crashed);
    assert_eq!(readable, lines.len());

    let (summary, dir) = export(&[cut.clone(), crashed.clone()], &root);
    assert_eq!(summary.left_out.len(), 1, "{summary:?}");
    assert_eq!(summary.left_out[0].path, cut.display().to_string());
    let reason = &summary.left_out[0].reason;
    assert!(reason.starts_with("its gaze rows cannot be read") && reason.contains(&format!("{kept} of {}", lines.len())), "{reason}");
    let gaze = bundle_gaze(&dir);
    assert!(rows_of(&gaze, "cut").is_empty());
    assert_eq!(rows_of(&gaze, "crashed").len(), readable, "every readable row of the crash-recovered recording");
    for file in [FIXATIONS_CSV, FIXATION_SAMPLES_CSV] {
        let recs = records(&std::fs::read_to_string(dir.join(file)).unwrap());
        let p = col(&recs, "participant");
        assert!(recs[1..].iter().all(|r| !r[p].contains("P01")), "{file} holds a row of the left-out recording");
    }
    std::fs::remove_dir_all(&root).ok();
}

/// A classifier counting other than one sample per gaze row never makes a whole copy look cut.
#[test]
fn study_bundle_judges_a_cut_by_the_reports_gaze_row_count() {
    let root = temp_dir("study-bundle-gaze-count");
    let a = analysed_as(&root, "a", "P01");
    let path = a.join("fixations.report.json");
    let mut report: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let participant = report["source"][0]["participant"].clone();
    let session = report["results"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["stimulus"] == gazedeck_analysis::fixations::stimuli::SESSION_STIMULUS && r["participant"] == participant)
        .expect("Session result");
    let n = session["n_samples"].as_u64().unwrap();
    session["n_samples"] = (n - 1).into();
    std::fs::write(&path, report.to_string()).unwrap();

    let (summary, dir) = export(std::slice::from_ref(&a), &root);
    assert!(summary.left_out.is_empty(), "{summary:?}");
    assert_eq!(summary.recordings, 1);
    assert_eq!(rows_of(&bundle_gaze(&dir), "a").len(), total_gaze_rows(&a));
    std::fs::remove_dir_all(&root).ok();
}

/// The cut check covers every device, not the first only.
#[test]
fn study_bundle_leaves_out_a_recording_whose_second_device_gaze_was_cut() {
    let root = temp_dir("study-bundle-gaze-cut-second");
    let pair = root.join("pair");
    write_exportable(&pair);
    write_lossy_pair(&pair);
    analyse(&pair);
    let device = pair.join("devices").join("cam-2");
    let lines = gaze_lines(&device);
    write_gaze_text(&device, &(lines[..lines.len() * 3 / 5].join("\n") + "\n"));
    // Its only recording left out: nothing remains to export, and the refusal names why.
    let config = OfflineFixationConfig::default();
    let err = export_study_for_gazeplotter(std::slice::from_ref(&pair), &[], Some("study"), &root.join("exports"), &|_| Some(config.clone()), &|_| {}).unwrap_err();
    let session = RecordedSession::open(&pair).unwrap();
    let second = &session.devices()[1];
    let named = format!("its gaze rows cannot be read: {} ({}) has 3 of 5 rows", second.label(), second.directory());
    assert!(err.contains(&named), "device 2 by label and folder: {err}");
    std::fs::remove_dir_all(&root).ok();
}

#[tokio::test]
async fn study_bundle_holds_gaze_of_a_device_gazemapper_refuses() {
    let root = temp_dir("study-bundle-gaze-no-video");
    let dir = root.join("a");
    write_exportable(&dir);
    analyse(&dir);
    let device = dir.join("devices").join("cam-1");
    std::fs::remove_file(device.join("video.h264")).unwrap();
    std::fs::remove_file(device.join(VIDEO_INDEX_FILE)).unwrap();
    let run = crate::GazeDeck::for_tests().export_session_for_gazemapper(dir.clone(), None).await;
    let refused = match &run {
        Err(_) => true,
        Ok(r) => r.devices.iter().all(|d| d.error.is_some()),
    };
    assert!(refused, "gazeMapper export refuses a device without video: {run:?}");
    let (summary, out) = export(std::slice::from_ref(&dir), &root);
    assert!(summary.left_out.is_empty(), "{summary:?}");
    let gaze = bundle_gaze(&out);
    assert_eq!(rows_of(&gaze, "a").len(), total_gaze_rows(&dir));
    let fixations = records(&std::fs::read_to_string(out.join(FIXATIONS_CSV)).unwrap());
    let own = records(&std::fs::read_to_string(dir.join(FIXATIONS_CSV)).unwrap());
    assert_eq!(fixations.len(), own.len());
    std::fs::remove_dir_all(&root).ok();
}

fn seg(kind: &str, start: bool) -> Value {
    json!({"type": if start { "SegmentStart" } else { "SegmentEnd" }, "kind": kind})
}

/// `segment` of each of `folder`'s bundle rows (`participant`'s only when given), in file order.
fn segments_of(dir: &Path, folder: &str, participant: Option<&str>) -> Vec<String> {
    let bundle = bundle_gaze(dir);
    let (s, p) = (col(&bundle, "segment"), col(&bundle, "participant"));
    rows_of(&bundle, folder).into_iter().filter(|r| participant.is_none_or(|w| r[p] == w)).map(|r| r[s].clone()).collect()
}

#[test]
fn study_bundle_gaze_rows_name_their_segment() {
    let root = temp_dir("study-bundle-gaze-segment");
    let dir = root.join("a");
    // Row k at host wall 100.0 + 5 ms * k; every stamp 2.5 ms from a row.
    real_stamps(
        &dir,
        &[
            (100.0225, seg("block", true)),
            (100.0525, seg("picture_1", true)),
            (100.1025, seg("picture_1", false)),
            (100.1525, seg("block", false)),
            (100.2025, seg("free_use", true)),
        ],
    );
    analyse(&dir);
    let (_, out) = export(std::slice::from_ref(&dir), &root);
    let got = segments_of(&out, "a", None);
    assert_eq!(got.len(), 60);
    for (k, want) in [(4, ""), (5, "block"), (10, "block"), (11, "block|picture_1"), (20, "block|picture_1"), (21, "block"), (30, "block"), (31, ""), (40, ""), (41, "free_use"), (59, "free_use")] {
        assert_eq!(got[k], want, "row {k}");
    }
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(out.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    assert_eq!(manifest["gazedeck_bundle"], 1);
    std::fs::remove_dir_all(&root).ok();
}

/// Device 2 records 150 ms past device 1's last row: an unclosed segment holds its rows to its own end.
#[test]
fn study_bundle_gaze_segment_follows_its_own_device() {
    let root = temp_dir("study-bundle-gaze-segment-device");
    let dir = root.join("pair");
    write_exportable(&dir);
    write_lossy_pair(&dir);
    for (name, n) in [("cam-1", 30), ("cam-2", 60)] {
        let dev = dir.join("devices").join(name);
        write_probe(&dev, 99.0, 10, |_| OFFSET);
        write_gazes(&dev, n, 0.0);
    }
    write_journal_at(&dir, &[(100.0225, seg("free_use", true))]);
    analyse(&dir);
    let report = Report::read(&dir).unwrap().unwrap();
    let (_, out) = export(std::slice::from_ref(&dir), &root);
    let first = segments_of(&out, "pair", Some(&report.source[0].participant));
    let second = segments_of(&out, "pair", Some(&report.source[1].participant));
    assert_eq!((first.len(), second.len()), (30, 60));
    assert_eq!((first[4].as_str(), first[29].as_str()), ("", "free_use"));
    assert_eq!(second[4], "");
    assert!(second[5..].iter().all(|s| s == "free_use"), "device 2 through its own last row: {second:?}");
    std::fs::remove_dir_all(&root).ok();
}

/// Gaze arrives 30 ms after capture, and the probe steps 10 ms near picture_1's start: a span pair there would take arrival for both its bounds, moving the shared stamp 30 ms off picture_2's start.
#[test]
fn study_bundle_gaze_back_to_back_segments_share_their_boundary() {
    let root = temp_dir("study-bundle-gaze-segment-boundary");
    let dir = root.join("a");
    write_exportable(&dir);
    let dev = dir.join("devices").join("cam-1");
    write_probe(&dev, 50.0, 110, |send| if send < 70.0 { OFFSET - 0.010 } else { OFFSET });
    write_gazes(&dev, 60, 0.030);
    write_journal_at(
        &dir,
        &[(70.0, seg("picture_1", true)), (100.1025, seg("picture_1", false)), (100.1025, seg("picture_2", true)), (100.2025, seg("picture_2", false))],
    );
    analyse(&dir);
    let (_, out) = export(std::slice::from_ref(&dir), &root);
    let got = segments_of(&out, "a", None);
    // Row k at device 100.0 + 5 ms * k - 30 ms on the probe clock: picture_2 from k = 27, through k = 46.
    for (k, s) in got.iter().enumerate() {
        let want = match k {
            0..=26 => "picture_1",
            27..=46 => "picture_2",
            _ => "",
        };
        assert_eq!(s, want, "row {k}: {got:?}");
    }
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn study_bundle_gaze_segment_text_is_stable() {
    let root = temp_dir("study-bundle-gaze-segment-stable");
    let dir = root.join("a");
    real_stamps(
        &dir,
        &[
            (100.0225, seg("block", true)),
            (100.0525, seg("block", true)),
            (100.1025, seg("block", false)),
            (100.1525, seg("block", false)),
            (100.2025, seg("zeta", true)),
            (100.2025, seg("alpha", true)),
        ],
    );
    analyse(&dir);
    let (_, out) = export(std::slice::from_ref(&dir), &root);
    let got = segments_of(&out, "a", None);
    assert!(got[5..=30].iter().all(|s| s == "block"), "block inside block reads once: {got:?}");
    assert_eq!(got[31], "");
    assert!(got[41..].iter().all(|s| s == "zeta|alpha"), "tied starts in journal order: {got:?}");
    let (_, again) = export(std::slice::from_ref(&dir), &root);
    assert_ne!(out, again);
    assert_eq!(std::fs::read(out.join(SAMPLE_CSV_FILE)).unwrap(), std::fs::read(again.join(SAMPLE_CSV_FILE)).unwrap());
    std::fs::remove_dir_all(&root).ok();
}

/// Two results overlapping on one participant (multi-surface): the later one names the rows, as the per-row lookup did.
#[test]
fn study_bundle_gaze_stimulus_prefers_the_latest_result() {
    let root = temp_dir("study-bundle-gaze-latest");
    let dir = root.join("a");
    real_stamps(
        &dir,
        &[
            (100.0525, json!({"type": "ValidationStart", "episode_id": "ok", "device_id": 1})),
            (100.0825, json!({"type": "ValidationComplete", "episode_id": "ok"})),
        ],
    );
    analyse(&dir);
    let path = dir.join("fixations.report.json");
    let mut report: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let results = report["results"].as_array_mut().unwrap();
    let mut later = results.iter().find(|r| r["stimulus"] == "Validation 1").expect("the episode's result").clone();
    later["stimulus"] = "Validation 9".into();
    results.push(later);
    std::fs::write(&path, report.to_string()).unwrap();
    let (_, out) = export(std::slice::from_ref(&dir), &root);
    let bundle = bundle_gaze(&out);
    let stim = col(&bundle, "stimulus");
    let rows = rows_of(&bundle, "a");
    let named = |s: &str| rows.iter().filter(|r| r[stim] == s).count();
    assert!(named("Validation 9") > 0);
    assert_eq!(named("Validation 1"), 0, "the earlier overlapping result names no row");
    std::fs::remove_dir_all(&root).ok();
}

/// `n` rows every 5 ms captured from host `from`, on a device `offset` s ahead of host, each arriving `late_s` after capture.
fn write_captured(dev: &Path, from: f64, n: u32, offset: f64, late_s: f64) {
    let gazes: Vec<Value> = (0..n)
        .map(|k| {
            let capture = from + f64::from(k) * 0.005;
            json!({
                "seq": k, "wall_ts": capture + late_s, "device_ts": capture + offset, "x_px": 1.0, "y_px": 1.0, "raw_x_norm": 0.5,
                "raw_y_norm": 0.25, "valid": true, "dropped_by_freshness": false,
            })
        })
        .collect();
    write_zst(&dev.join(GAZES_FILE), &gazes);
}

/// Two wearers on clocks 277.6 ms apart, each probed: bundle `host_s` of one capture instant agrees within 1 ms across them, each from its own device's clock, both `two_way_probe`; a recording without a probe says `gaze_arrival`.
#[test]
fn study_bundle_gaze_carries_host_s() {
    let root = temp_dir("study-bundle-host-s");
    let pair = root.join("pair");
    write_exportable(&pair);
    write_lossy_pair(&pair);
    for (cam, offset, late) in [("cam-1", -0.0727, 0.030), ("cam-2", -0.3503, 0.055)] {
        let dev = pair.join("devices").join(cam);
        write_probe(&dev, 999.4, 10, |_| offset);
        write_captured(&dev, 1000.4, 60, offset, late);
    }
    analyse(&pair);
    let solo = root.join("solo");
    write_exportable(&solo);
    edit_manifest(&solo, |m| m["profile"]["validation_enabled"] = false.into());
    std::fs::remove_file(solo.join("devices").join("cam-1").join(CLOCK_PROBE_FILE)).unwrap();
    analyse(&solo);
    let (summary, out) = export(&[pair.clone(), solo], &root);
    assert_eq!(summary.recordings, 2, "{:?}", summary.left_out);
    let bundle = bundle_gaze(&out);
    assert!(bundle[0].join(",").ends_with(",pupil_diameter_right_mm,host_s,recording,stimulus,segment"), "{:?}", bundle[0]);
    let (p, host, time) = (col(&bundle, "participant"), col(&bundle, "host_s"), col(&bundle, "time_s"));
    let report = Report::read(&pair).unwrap().unwrap();
    let rows = rows_of(&bundle, "pair");
    let of = |who: &str| rows.iter().filter(|r| r[p] == who).map(|r| (r[host].parse::<f64>().unwrap(), r[time].parse::<f64>().unwrap())).collect::<Vec<_>>();
    let (a, b) = (of(&report.source[0].participant), of(&report.source[1].participant));
    assert_eq!((a.len(), b.len()), (60, 60));
    for (k, ((ha, ta), (hb, tb))) in a.iter().zip(&b).enumerate() {
        let capture = 1000.4 + k as f64 * 0.005;
        assert!((ha - hb).abs() < 0.001 && (ha - capture).abs() < 0.001, "row {k}: host_s {ha} vs {hb}, capture {capture}");
        assert!((ta - tb - 0.2776).abs() < 0.001, "row {k}: time_s {ta} vs {tb}");
    }
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(out.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    assert_eq!(manifest["gazedeck_bundle"], 1);
    let clocks = |i: usize| manifest["recordings"][i]["participants"].as_array().unwrap().iter().map(|q| q["host_clock"].clone()).collect::<Vec<_>>();
    assert_eq!(clocks(0), [json!("two_way_probe"), json!("two_way_probe")]);
    assert_eq!(clocks(1), [json!("gaze_arrival")]);
    std::fs::remove_dir_all(&root).ok();
}

/// One wearer's probe steps 50 ms within 20 s of all its gaze rows: its bundle `host_s` cells are empty and its `host_clock` reads `two_way_probe_partial`; the other wearer's stay probe-placed.
#[test]
fn study_bundle_leaves_host_s_empty_near_a_probe_step() {
    let root = temp_dir("study-bundle-host-s-step");
    let pair = root.join("pair");
    write_exportable(&pair);
    write_lossy_pair(&pair);
    for (cam, offset, step) in [("cam-1", -0.0727, 0.050), ("cam-2", -0.3503, 0.0)] {
        let dev = pair.join("devices").join(cam);
        // Windows from 980 s; a step between the first two flags walls below the third's centre (about 1005 s).
        write_probe(&dev, 980.0, 80, |s| if s < 990.0 { offset } else { offset + step });
        write_captured(&dev, 1000.4, 60, offset + step, 0.040);
    }
    analyse(&pair);
    let (summary, out) = export(std::slice::from_ref(&pair), &root);
    assert_eq!(summary.recordings, 1, "{:?}", summary.left_out);
    let bundle = bundle_gaze(&out);
    let (p, host) = (col(&bundle, "participant"), col(&bundle, "host_s"));
    let report = Report::read(&pair).unwrap().unwrap();
    let rows = rows_of(&bundle, "pair");
    let cells = |who: &str| rows.iter().filter(|r| r[p] == who).map(|r| r[host].clone()).collect::<Vec<_>>();
    let (stepped, steady) = (cells(&report.source[0].participant), cells(&report.source[1].participant));
    assert_eq!((stepped.len(), steady.len()), (60, 60));
    assert!(stepped.iter().all(String::is_empty), "{stepped:?}");
    for (k, h) in steady.iter().enumerate() {
        let capture = 1000.4 + k as f64 * 0.005;
        assert!((h.parse::<f64>().unwrap() - capture).abs() < 0.001, "row {k}: {h}");
    }
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(out.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    assert_eq!(manifest["gazedeck_bundle"], 1);
    let clocks: Vec<Value> = manifest["recordings"][0]["participants"].as_array().unwrap().iter().map(|q| q["host_clock"].clone()).collect();
    assert_eq!(clocks, [json!("two_way_probe_partial"), json!("two_way_probe")]);
    std::fs::remove_dir_all(&root).ok();
}

/// Bundle says the gazeMapper export's `host_s` sentences (one builder, `SampleCsv::warnings`), each prefixed `<folder> (<participant>): `, in summary and `gazeplotter.json` alike: a stepping probe, an unreadable probe file; a clean probe says nothing.
#[test]
fn study_bundle_warns_on_host_s_like_gazemapper() {
    let root = temp_dir("study-bundle-host-s-warns");
    let pair = root.join("pair");
    write_exportable(&pair);
    write_lossy_pair(&pair);
    for (cam, offset, step) in [("cam-1", -0.0727, 0.050), ("cam-2", -0.3503, 0.0)] {
        let dev = pair.join("devices").join(cam);
        write_probe(&dev, 980.0, 80, |s| if s < 990.0 { offset } else { offset + step });
        write_captured(&dev, 1000.4, 60, offset + step, 0.040);
    }
    analyse(&pair);
    let broken = root.join("broken");
    write_exportable(&broken);
    analyse(&broken);
    std::fs::write(broken.join("devices").join("cam-1").join(CLOCK_PROBE_FILE), b"not zstd").unwrap();
    let probe_error = RecordedSession::open(&broken).unwrap().devices()[0].clock_probe_error().expect("unreadable probe").to_string();
    let (summary, out) = export(&[pair.clone(), broken.clone()], &root);
    assert_eq!(summary.recordings, 2, "{:?}", summary.left_out);
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(out.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    assert_eq!(manifest["warnings"], json!(summary.warnings));
    let pair_report = Report::read(&pair).unwrap().unwrap();
    let (stepped, steady) = (&pair_report.source[0].participant, &pair_report.source[1].participant);
    let step = format!("pair ({stepped}): The clock probe steps by more than 3 ms during the recording");
    assert_eq!(summary.warnings.iter().filter(|w| w.starts_with(&step)).count(), 1, "{:?}", summary.warnings);
    assert!(!summary.warnings.iter().any(|w| w.starts_with(&format!("pair ({steady}): "))), "clean probe: {:?}", summary.warnings);
    let broken_who = &Report::read(&broken).unwrap().unwrap().source[0].participant;
    let unreadable = format!("broken ({broken_who}): The clock probe file could not be read ({probe_error}).");
    assert!(summary.warnings.contains(&unreadable), "{unreadable} in {:?}", summary.warnings);
    std::fs::remove_dir_all(&root).ok();
}

/// One wearer's probe steps beside every gaze row: its `participants[]` entry counts its empty bundle `host_s` cells, the other's 0; each `gaze_rows` is the wearer's bundle row count.
#[test]
fn bundle_counts_empty_host_s_rows_per_wearer() {
    let root = temp_dir("study-bundle-host-s-count");
    let pair = root.join("pair");
    write_exportable(&pair);
    write_lossy_pair(&pair);
    for (cam, offset, step) in [("cam-1", -0.0727, 0.050), ("cam-2", -0.3503, 0.0)] {
        let dev = pair.join("devices").join(cam);
        write_probe(&dev, 980.0, 80, |s| if s < 990.0 { offset } else { offset + step });
        write_captured(&dev, 1000.4, 60, offset + step, 0.040);
    }
    analyse(&pair);
    let (summary, out) = export(std::slice::from_ref(&pair), &root);
    assert_eq!(summary.recordings, 1, "{:?}", summary.left_out);
    let bundle = bundle_gaze(&out);
    let (p, host) = (col(&bundle, "participant"), col(&bundle, "host_s"));
    let report = Report::read(&pair).unwrap().unwrap();
    let rows = rows_of(&bundle, "pair");
    let cells = |who: &str| rows.iter().filter(|r| r[p] == who).map(|r| r[host].is_empty()).collect::<Vec<_>>();
    let wearers: Vec<Vec<bool>> = report.source.iter().map(|s| cells(&s.participant)).collect();
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(out.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    assert_eq!(manifest["gazedeck_bundle"], 1);
    let entries = manifest["recordings"][0]["participants"].as_array().unwrap();
    let field = |k: &str| entries.iter().map(|q| q[k].as_u64().unwrap()).collect::<Vec<_>>();
    let empty: Vec<u64> = wearers.iter().map(|w| w.iter().filter(|e| **e).count() as u64).collect();
    assert_eq!(field("host_s_empty_rows"), empty);
    assert_eq!(empty, [60, 0]);
    assert_eq!(field("gaze_rows"), wearers.iter().map(|w| w.len() as u64).collect::<Vec<_>>());
    std::fs::remove_dir_all(&root).ok();
}

/// `participants[]` carries probe coverage and why a probe placed nothing: a probe stopping 20 s before the gaze ends (stops-early number as its warning sentence says it), an unreadable probe file, a probe the gaze contradicts (null coverage, reason named).
#[test]
fn study_bundle_names_probe_coverage_per_participant() {
    let root = temp_dir("study-bundle-probe-coverage");
    let late = root.join("late");
    write_exportable(&late);
    let dev = late.join("devices").join("cam-1");
    // Exchanges 90..105 s: windows 90..100, 100..110; gaze 100..130 s.
    write_probe(&dev, 90.0, 31, |_| OFFSET);
    write_gazes(&dev, 6001, 0.0);
    analyse(&late);
    let broken = root.join("broken");
    write_exportable(&broken);
    analyse(&broken);
    std::fs::write(broken.join("devices").join("cam-1").join(CLOCK_PROBE_FILE), b"not zstd").unwrap();
    let probe_error = RecordedSession::open(&broken).unwrap().devices()[0].clock_probe_error().expect("unreadable probe").to_string();
    let contra = root.join("contra");
    write_exportable(&contra);
    let dev = contra.join("devices").join("cam-1");
    // Gaze would arrive 1 s before capture under this probe.
    write_probe(&dev, 99.0, 20, |_| OFFSET - 1.0);
    write_gazes(&dev, 60, 0.0);
    analyse(&contra);
    let (summary, out) = export(&[late.clone(), broken.clone(), contra.clone()], &root);
    assert_eq!(summary.recordings, 3, "{:?}", summary.left_out);
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(out.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    let entry = |folder: &str| {
        let r = manifest["recordings"].as_array().unwrap().iter().find(|r| r["folder"] == folder).unwrap();
        r["participants"][0].clone()
    };
    let l = entry("late");
    let gap = l["probe_stops_early_s"].as_f64().expect("stops early");
    assert!((gap - 20.0).abs() < 0.5, "{l}");
    assert_eq!(l["probe_starts_late_s"], Value::Null);
    assert_eq!(l["clock_probe_error"], Value::Null);
    assert_eq!(l["host_clock"], "two_way_probe");
    let who = l["name"].as_str().unwrap();
    let said = format!("late ({who}): The clock probe stops {gap:.0} s before the gaze ends: gaze.csv host_s after it holds the last offset, uncorrected for clock drift.");
    assert!(summary.warnings.contains(&said), "{said} in {:?}", summary.warnings);
    let b = entry("broken");
    assert_eq!(b["clock_probe_error"], json!(probe_error));
    assert_eq!(b["host_clock"], "gaze_arrival");
    let c = entry("contra");
    assert_eq!(c["host_clock"], "gaze_arrival");
    assert!(c["clock_probe_error"].as_str().is_some_and(|e| e.contains("disagrees with the gaze timestamps")), "{c}");
    assert_eq!((c["probe_starts_late_s"].clone(), c["probe_stops_early_s"].clone()), (Value::Null, Value::Null));
    std::fs::remove_dir_all(&root).ok();
}

/// Bundle `fixation_samples.csv` ends `,recording`, each row its folder; every row joins bundle gaze on (participant, recording, `device_ts` = `time_s`), so two recordings of one participant stay apart. Per-recording samples keep their header.
#[test]
fn study_bundle_fixation_samples_join_gaze_on_recording() {
    let root = temp_dir("study-bundle-samples-join");
    let a = analysed_as(&root, "a", "P01");
    let b = analysed_as(&root, "b", "P01");
    let per_recording = std::fs::read_to_string(a.join(FIXATION_SAMPLES_CSV)).unwrap();
    assert_eq!(per_recording.lines().next(), Some("participant,fixation_id,device_ts,surface,x_mm,y_mm"));
    let (_, dir) = export(&[a, b], &root);
    let text = std::fs::read_to_string(dir.join(FIXATION_SAMPLES_CSV)).unwrap();
    assert_eq!(text.lines().next(), Some("participant,fixation_id,device_ts,surface,x_mm,y_mm,recording"));
    let samples = records(&text);
    let gaze = bundle_gaze(&dir);
    let (gp, gr, gt) = (col(&gaze, "participant"), col(&gaze, "recording"), col(&gaze, "time_s"));
    let keys: std::collections::HashSet<(&str, &str, &str)> = gaze[1..].iter().map(|r| (r[gp].as_str(), r[gr].as_str(), r[gt].as_str())).collect();
    let (sp, sr, st) = (col(&samples, "participant"), col(&samples, "recording"), col(&samples, "device_ts"));
    assert_eq!(sr, samples[0].len() - 1, "recording is the last column");
    let mut folders = std::collections::BTreeSet::new();
    for r in &samples[1..] {
        folders.insert(r[sr].as_str());
        assert!(keys.contains(&(r[sp].as_str(), r[sr].as_str(), r[st].as_str())), "sample {r:?} joins no gaze row");
    }
    assert_eq!(folders.into_iter().collect::<Vec<_>>(), ["a", "b"], "both recordings' samples, each named");
    std::fs::remove_dir_all(&root).ok();
}
