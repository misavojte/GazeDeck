//! Fixation report readers: status over a written
//! `fixations.report.json`, and the one total every reader gives.

use std::path::{Path, PathBuf};

use gazedeck_analysis::fixations::report::Report;
use gazedeck_analysis::fixations::OfflineFixationConfig;
use gazedeck_core::recording_format::JournalEvent;

use super::*;
use gazedeck_analysis::provenance::{build_commit, FIXATIONS_REVISION};

pub(super) fn temp_dir(what: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gazedeck-fixations-{what}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A minimal report with one result per `(device, stimulus, n_fixations)`.
fn write_report(dir: &Path, results: &[(&str, &str, usize)]) {
    let results: Vec<serde_json::Value> = results
        .iter()
        .map(|(device, stimulus, n)| {
            serde_json::json!({
                "device": device, "participant": device, "stimulus": stimulus,
                "n_samples": 100, "n_fixations": n,
                "ms_by_type": { "fixation": 0.0, "not_classified": 0.0, "tracking_loss": 0.0, "surface_loss": 0.0 },
                "fixation_durations_ms": vec![200.0; *n],
            })
        })
        .collect();
    let report = serde_json::json!({
        "schema_version": gazedeck_analysis::fixations::report::REPORT_SCHEMA_VERSION,
        "generated_at": "2026-10-01T00:00:00+00:00",
        "gazedeck_version": "0.1.0",
        "session_id": "s",
        "config": serde_json::to_value(OfflineFixationConfig::default()).unwrap(),
        "is_reference": true,
        "source": [],
        "journal_rows": 0,
        "operator_segments": [],
        "results": results,
        "eyemovementtype_values": ["Fixation", "NotClassified", "TrackingLoss", "SurfaceLoss"],
    });
    std::fs::write(dir.join(gazedeck_analysis::FIXATIONS_REPORT), report.to_string()).unwrap();
}

/// The report file's `results`, read as plain JSON: an oracle no reader shares code with.
fn raw_results(dir: &Path) -> Vec<serde_json::Value> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join(gazedeck_analysis::FIXATIONS_REPORT)).unwrap()).unwrap();
    v["results"].as_array().unwrap().clone()
}

fn raw_count(r: &serde_json::Value) -> usize {
    usize::try_from(r["n_fixations"].as_u64().unwrap()).unwrap()
}

/// `n_fixations_inside` summed over a result's surfaces; `None` when none is known.
fn raw_inside(r: &serde_json::Value) -> Option<usize> {
    let known: Vec<u64> = r["surfaces"].as_array().unwrap().iter().filter_map(|s| s["n_fixations_inside"].as_u64()).collect();
    (!known.is_empty()).then(|| usize::try_from(known.iter().sum::<u64>()).unwrap())
}

fn analysis_fixations(dir: &Path, config: &OfflineFixationConfig) -> FixationsStatus {
    let config = config.clone();
    let rows = super::listing::analysis_status(vec![dir.to_string_lossy().into_owned()], &move |_| Some(config.clone()));
    rows.into_iter().next().unwrap().fixations.expect("analysis status lists the report")
}

/// `(status, analysis status, raw Session results summed)`.
fn totals(dir: &Path) -> (usize, usize, usize) {
    let config = OfflineFixationConfig::default();
    let status = read_fixations_status(dir, Some(&config)).unwrap().expect("report lists");
    let raw = raw_results(dir).iter().filter(|r| r["stimulus"] == "Session").map(raw_count).sum();
    (status.n_fixations, analysis_fixations(dir, &config).n_fixations, raw)
}

/// Two wearers, each with a validation episode: the total is each device's
/// own Session, summed; neither episode adds to it.
#[test]
fn the_status_total_counts_each_device_session_once() {
    let dir = temp_dir("two-devices");
    write_report(
        &dir,
        &[("Neon A", "Session", 10), ("Neon A", "Validation 1", 3), ("Neon B", "Session", 7), ("Neon B", "Validation 1", 2)],
    );
    assert_eq!(totals(&dir), (17, 17, 17));
    std::fs::remove_dir_all(&dir).ok();
}

/// A device without a Session result counts 0, never its validation
/// slices; a report with none at all totals 0.
#[test]
fn a_report_without_a_session_result_totals_zero() {
    let dir = temp_dir("no-session");
    write_report(&dir, &[("Neon A", "Validation 1", 4)]);
    assert_eq!(totals(&dir), (0, 0, 0));
    write_report(&dir, &[("Neon A", "Session", 5), ("Neon B", "Validation 1", 3)]);
    assert_eq!(totals(&dir), (5, 5, 5));
    std::fs::remove_dir_all(&dir).ok();
}

pub(super) use super::test_recording::{write_recording, write_recording_at, write_recording_with, write_zst_jsonl};

/// On a 100 x 100 mm surface fixations at x = 10, 50, 90 mm are inside, 130 mm is not. Run summary, status chip and analysis status give one inside count, below the total, each device's Session once; the raw report agrees.
#[tokio::test]
async fn the_inside_total_counts_each_session_once_and_matches_across_readers() {
    let dir = temp_dir("inside-total");
    write_recording_with(&dir, Some((100.0, 100.0)));
    let config = OfflineFixationConfig::default();
    let summary = compute_fixations(dir.clone(), config.clone()).await.expect("analysis runs");
    let status = read_fixations_status(&dir, Some(&config)).unwrap().expect("report lists");
    let analysis = analysis_fixations(&dir, &config);
    let raw = raw_results(&dir);
    let session = raw.iter().find(|r| r["stimulus"] == "Session").unwrap();
    let validation = raw.iter().find(|r| r["stimulus"].as_str().unwrap().starts_with("Validation")).unwrap();
    assert_eq!(status.n_fixations, 4, "fixture: four fixations");
    assert_eq!(status.n_fixations_inside, Some(3), "the one at x = 130 mm is outside");
    assert_eq!((summary.n_fixations_inside, analysis.n_fixations_inside), (Some(3), Some(3)));
    assert_eq!(raw_inside(session), Some(3));
    assert_eq!(raw_inside(validation), Some(1), "the episode holds one inside, one outside");
    std::fs::remove_dir_all(&dir).ok();

    // Without a surface size the count is unknown in every reader.
    let dir = temp_dir("inside-unknown");
    write_recording(&dir);
    let summary = compute_fixations(dir.clone(), config.clone()).await.expect("analysis runs");
    let status = read_fixations_status(&dir, Some(&config)).unwrap().expect("report lists");
    let analysis = analysis_fixations(&dir, &config);
    assert!(status.n_fixations > 0);
    assert_eq!((summary.n_fixations_inside, status.n_fixations_inside, analysis.n_fixations_inside), (None, None, None));
    assert!(raw_results(&dir).iter().all(|r| raw_inside(r).is_none()), "the raw report knows no inside count either");
    std::fs::remove_dir_all(&dir).ok();
}

/// Run summary, status chip, analysis status and study bundle give one total, the raw Session count, below the raw sum over every result.
#[tokio::test]
async fn every_reader_gives_one_total() {
    // The manifest label is trimmed, so a CRLF list's trailing CR is gone; a CR inside stays and must be quoted: with a comma and quote, and alone.
    for label in ["Doe, \"J\"\rP01", "P01\rP02"] {
        one_total_for(label).await;
    }
}

async fn one_total_for(label: &str) {
    let dir = temp_dir("one-total");
    write_recording(&dir);
    super::test_recording::edit_manifest(&dir, |m| m["label"] = label.into());
    let config = OfflineFixationConfig::default();
    let summary = compute_fixations(dir.clone(), config.clone()).await.expect("analysis runs");
    let status = read_fixations_status(&dir, Some(&config)).unwrap().expect("report lists");
    let raw = raw_results(&dir);
    let every_result: usize = raw.iter().map(raw_count).sum();
    let session: usize = raw.iter().filter(|r| r["stimulus"] == "Session").map(raw_count).sum();
    let validation = raw.iter().find(|r| r["stimulus"].as_str().unwrap().starts_with("Validation")).expect("a Validation 1 result");
    assert!(raw_count(validation) > 0, "the episode holds fixations");
    assert!(session > 0, "the session holds fixations");
    let bundle = export_study_for_gazeplotter(std::slice::from_ref(&dir), &[], Some("s"), &dir.join("exports"), &|_| Some(config.clone()), &|_| {}).expect("bundle writes");
    assert_eq!((summary.n_fixations, status.n_fixations, analysis_fixations(&dir, &config).n_fixations), (session, session, session));
    let csv = std::fs::read_to_string(std::path::Path::new(&bundle.dir).join(gazedeck_analysis::FIXATIONS_CSV)).unwrap();
    let recs = super::test_csv::records(&csv);
    let at = |name: &str| super::test_csv::col(&recs, name);
    let (stimulus, kind, participant) = (at("stimulus"), at("eyemovementtype"), at("participant"));
    assert!(recs.iter().all(|r| r.len() == recs[0].len()), "{label:?}: a record split: {recs:?}");
    let listed = recs[1..].iter().filter(|r| r[stimulus] == "Session" && r[kind] == "Fixation").count();
    assert_eq!(listed, session, "the bundle lists each Session fixation once");
    assert!(recs[1..].iter().any(|r| r[participant] == label), "{label:?}: {recs:?}");
    assert!(status.n_fixations < every_result, "the episode is not added again");
    std::fs::remove_dir_all(&dir).ok();
}

/// Rewrite the JSON report at `path` through `edit`.
pub(super) fn edit_report(path: &Path, edit: impl FnOnce(&mut serde_json::Value)) {
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    edit(&mut v);
    std::fs::write(path, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
}

/// A computed recording whose report was then edited by `edit`.
async fn computed_then(what: &str, edit: impl FnOnce(&mut serde_json::Value)) -> PathBuf {
    let dir = temp_dir(what);
    write_recording(&dir);
    compute_fixations(dir.clone(), OfflineFixationConfig::default()).await.unwrap();
    edit_report(&dir.join(gazedeck_analysis::FIXATIONS_REPORT), edit);
    dir
}

fn status_of(dir: &Path) -> FixationsStatus {
    read_fixations_status(dir, Some(&OfflineFixationConfig::default())).unwrap().expect("a report lists")
}

/// The same schema and settings under an older rules revision
/// read outdated for the rules alone.
#[tokio::test]
async fn an_older_revision_is_outdated_for_its_rules_not_its_settings() {
    let dir = computed_then("older-revision", |v| v["analysis_revision"] = (FIXATIONS_REVISION - 1).into()).await;
    let status = status_of(&dir);
    assert!(!status.rules_match_current);
    assert!(status.config_matches_current);
    assert!(!status.current);
    assert_eq!(status.outdated_causes, [OutdatedCause::Rules]);
    assert_eq!(status.analysis_revision, Some(FIXATIONS_REVISION - 1));
    std::fs::remove_dir_all(&dir).ok();
}

/// An older report, written without the samples file: outdated for its rules, never unreadable.
#[tokio::test]
async fn an_older_report_without_samples_file_is_outdated_for_its_rules() {
    let dir = computed_then("older-no-samples", |v| {
        v.as_object_mut().unwrap().remove("fixation_samples");
        v["analysis_revision"] = (FIXATIONS_REVISION - 1).into();
    })
    .await;
    std::fs::remove_file(dir.join(gazedeck_analysis::FIXATION_SAMPLES_CSV)).unwrap();
    let status = status_of(&dir);
    assert!(!status.current);
    assert_eq!(status.outdated_causes, [OutdatedCause::Rules]);
    std::fs::remove_dir_all(&dir).ok();
}

/// A current report whose fixations.csv was deleted: outdated by its files.
#[tokio::test]
async fn a_missing_fixations_csv_reads_outdated_by_its_files() {
    let dir = computed_then("no-fixations-csv", |_| {}).await;
    std::fs::remove_file(dir.join(gazedeck_analysis::FIXATIONS_CSV)).unwrap();
    let status = status_of(&dir);
    assert!(!status.current);
    assert_eq!(status.outdated_causes, [OutdatedCause::Files]);
    std::fs::remove_dir_all(&dir).ok();
}

/// A report without a revision: outdated for its rules, with no provenance (null, never this build's commit).
#[tokio::test]
async fn a_report_without_provenance_is_outdated_for_its_rules() {
    let dir = computed_then("no-provenance", |v| {
        let o = v.as_object_mut().unwrap();
        o.remove("analysis_revision");
        o.remove("build_commit");
    })
    .await;
    let status = status_of(&dir);
    assert!(!status.rules_match_current && !status.current);
    assert_eq!(status.outdated_causes, [OutdatedCause::Rules]);
    assert_eq!((status.analysis_revision, status.build_commit), (None, None));
    std::fs::remove_dir_all(&dir).ok();
}

/// A report a newer build wrote reads current, never an error.
#[tokio::test]
async fn a_newer_revision_reads_current() {
    let dir = computed_then("newer-revision", |v| v["analysis_revision"] = (FIXATIONS_REVISION + 1).into()).await;
    let status = status_of(&dir);
    assert!(status.rules_match_current && status.current);
    std::fs::remove_dir_all(&dir).ok();
}

/// Recomputing a rules-outdated recording writes this build's version,
/// revision and commit, and it reads current.
#[tokio::test]
async fn a_fresh_fixation_report_is_current_and_names_this_build() {
    let dir = computed_then("fresh", |v| {
        v["analysis_revision"] = (FIXATIONS_REVISION - 1).into();
        v["gazedeck_version"] = "0.0.0-old".into();
    })
    .await;
    assert!(!status_of(&dir).current, "outdated before the recompute");
    let before = Report::read(&dir).unwrap().unwrap();
    assert_eq!(before.gazedeck_version, "0.0.0-old", "the seed reached disk");
    compute_fixations(dir.clone(), OfflineFixationConfig::default()).await.unwrap();
    let status = status_of(&dir);
    assert!(status.rules_match_current && status.config_matches_current);
    assert!(status.current && status.outdated_causes.is_empty());
    assert_eq!(status.analysis_revision, Some(FIXATIONS_REVISION));
    assert_eq!(status.build_commit.as_deref(), build_commit());
    let report = Report::read(&dir).unwrap().unwrap();
    assert_eq!(report.gazedeck_version, env!("CARGO_PKG_VERSION"));
    assert!(!report.is_stale(
        &gazedeck_analysis::recorded_session::RecordedSession::open(&dir).unwrap(),
        &OfflineFixationConfig::default()));
    std::fs::remove_dir_all(&dir).ok();
}

/// A failed recompute writes nothing: the outdated report stays, byte for
/// byte, and still reads outdated (never current).
#[tokio::test]
async fn a_failed_recompute_leaves_the_outdated_report_outdated() {
    let dir = computed_then("failed-recompute", |v| v["analysis_revision"] = (FIXATIONS_REVISION - 1).into()).await;
    let report_path = dir.join(gazedeck_analysis::FIXATIONS_REPORT);
    let csv_path = dir.join(gazedeck_analysis::FIXATIONS_CSV);
    let (report_before, csv_before) = (std::fs::read(&report_path).unwrap(), std::fs::read(&csv_path).unwrap());
    std::fs::remove_file(dir.join("devices").join("neon").join(gazedeck_core::recording_format::GAZES_FILE)).unwrap();
    assert!(compute_fixations(dir.clone(), OfflineFixationConfig::default()).await.is_err());
    assert_eq!(std::fs::read(&report_path).unwrap(), report_before);
    assert_eq!(std::fs::read(&csv_path).unwrap(), csv_before);
    let status = status_of(&dir);
    assert!(!status.rules_match_current && !status.current);
    std::fs::remove_dir_all(&dir).ok();
}

/// Run summary and listing status name the stimuli in one order: `Session`, then validations by number, a rejected one in its place.
#[tokio::test]
async fn fixations_status_lists_stimuli_in_the_run_summarys_order() {
    let dir = temp_dir("stimulus-order");
    write_recording(&dir);
    // Two episodes on device 7, the second completed first and rejected later; a cancelled
    // one between them consumes no number.
    let start = |ep: &str| JournalEvent::ValidationStart { episode_id: ep.into(), device_id: 7 };
    let complete = |ep: &str| JournalEvent::ValidationComplete { episode_id: ep.into() };
    write_zst_jsonl(
        &dir.join(gazedeck_core::recording_format::JOURNAL_FILE),
        &[
            (0.5, start("late")),
            (1.0, start("early")),
            (1.5, complete("early")),
            (1.6, JournalEvent::ValidationRejected { episode_id: "early".into() }),
            (1.8, start("void")),
            (1.9, JournalEvent::ValidationCancel { episode_id: "void".into(), reason: "slipped".into() }),
            (3.0, complete("late")),
        ],
    );
    let summary = compute_fixations(dir.clone(), OfflineFixationConfig::default()).await.expect("analysis runs");
    assert_eq!(summary.stimuli, ["Session", "Validation 1 (rejected)", "Validation 2"]);
    assert_eq!(status_of(&dir).stimuli, summary.stimuli, "the saved report lists as the run summarised");
    std::fs::remove_dir_all(&dir).ok();
}

/// The client path (`compute_fixations`, both clients' one entry) cuts `Validation 1` on device time by the probe. Stamps are binary fractions so each bound lands on a sample exactly.
#[tokio::test]
async fn fixations_window_clock_through_the_client_path() {
    use crate::offline::test_recording::{write_exportable, write_zst};
    use gazedeck_core::recording_format::{CLOCK_PROBE_FILE, GAZES_FILE, JOURNAL_FILE};
    let dir = temp_dir("window-clock");
    write_exportable(&dir);
    let dev = dir.join("devices").join("cam-1");
    // Device = host + 900 s; round trip 2^-9 s, reply read mid-way.
    let probe: Vec<serde_json::Value> = (0..10)
        .map(|k| {
            let send = 99.0 + f64::from(k) * 0.5;
            serde_json::json!({"host_send_s": send, "host_recv_s": send + 0.001_953_125, "device_s": send + 0.000_976_562_5 + 900.0, "rtt_ms": 1.953_125})
        })
        .collect();
    write_zst(&dev.join(CLOCK_PROBE_FILE), &probe);
    // Device 1000.000 .. 1000.500 every 125 ms, arriving on host wall 100.000 .. 100.500.
    let gazes: Vec<serde_json::Value> = (0..5)
        .map(|k| {
            let d = 1000.0 + f64::from(k) * 0.125;
            serde_json::json!({
                "seq": k, "wall_ts": d - 900.0, "device_ts": d, "x_px": 1.0, "y_px": 1.0, "raw_x_norm": 0.5,
                "raw_y_norm": 0.25, "valid": true, "dropped_by_freshness": false,
            })
        })
        .collect();
    write_zst(&dev.join(GAZES_FILE), &gazes);
    let journal = [
        serde_json::json!({"seq": 0, "wall_ts": 100.125, "type": "ValidationStart", "episode_id": "ep", "device_id": 1}),
        serde_json::json!({"seq": 1, "wall_ts": 100.375, "type": "ValidationComplete", "episode_id": "ep"}),
    ];
    write_zst(&dir.join(JOURNAL_FILE), &journal);

    compute_fixations(dir.clone(), OfflineFixationConfig::default()).await.expect("analysis runs");
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join(gazedeck_analysis::FIXATIONS_REPORT)).unwrap()).unwrap();
    let v = report["results"].as_array().unwrap().iter().find(|r| r["stimulus"] == "Validation 1").expect("Validation 1");
    assert_eq!(v["window_clock"], "two_way_probe");
    assert_eq!(v["n_samples"], 2, "{v}");
    // Mapped window [1000.125, 1000.375): 1000.000 before it out, 1000.125 at its start in, 1000.375 at its end out.
    assert_eq!((v["device_start"].as_f64(), v["device_end"].as_f64()), (Some(1000.125), Some(1000.25)));
    let session = report["results"].as_array().unwrap().iter().find(|r| r["stimulus"] == "Session").unwrap();
    assert_eq!((session["n_samples"].as_u64(), &session["window_clock"]), (Some(5), &serde_json::Value::Null));
    std::fs::remove_dir_all(&dir).ok();
}

/// The summary both clients get names the samples file the run wrote.
#[tokio::test]
async fn run_summary_names_the_written_samples_file() {
    let dir = temp_dir("samples-summary");
    write_recording(&dir);
    let s = compute_fixations(dir.clone(), OfflineFixationConfig::default()).await.expect("analysis runs");
    let text = std::fs::read_to_string(&s.samples_csv);
    std::fs::remove_dir_all(&dir).ok();
    assert_ne!(s.samples_csv, s.csv_path);
    assert_eq!(Path::new(&s.samples_csv).file_name().unwrap(), gazedeck_analysis::FIXATION_SAMPLES_CSV);
    let text = text.expect("the file exists");
    assert_eq!(text.lines().next(), Some("participant,fixation_id,device_ts,surface,x_mm,y_mm"));
    assert!(text.lines().count() > 1, "the fixture's fixations have samples");
}

/// Each `Validation n` result carries its episode artefact's verdict through the client path; a missing or torn artefact gives null and the run still succeeds.
#[tokio::test]
async fn validation_results_carry_the_episode_verdict() {
    let dir = temp_dir("verdict");
    write_recording(&dir);
    let start = |ep: &str| JournalEvent::ValidationStart { episode_id: ep.into(), device_id: 7 };
    let complete = |ep: &str| JournalEvent::ValidationComplete { episode_id: ep.into() };
    write_zst_jsonl(
        &dir.join(gazedeck_core::recording_format::JOURNAL_FILE),
        &[(0.5, start("scored")), (1.0, complete("scored")), (1.2, start("bare")), (1.6, complete("bare")), (1.8, start("torn")), (2.4, complete("torn"))],
    );
    let scored = super::artefact_tests::artefact("scored", 7, "2026-11-08T09:00:00+01:00").to_string();
    gazedeck_core::validation::ValidationArtefact::parse(&scored).unwrap().write(&dir).unwrap();
    std::fs::write(dir.join(gazedeck_core::recording_format::VALIDATION_DIR).join("torn.json"), b"{\"episode_id\": \"to").unwrap();
    compute_fixations(dir.clone(), OfflineFixationConfig::default()).await.expect("a torn artefact never fails the analysis");
    let verdicts: Vec<serde_json::Value> = raw_results(&dir).iter().map(|r| r["verdict"].clone()).collect();
    assert_eq!(verdicts, [serde_json::Value::Null, "none_matched".into(), serde_json::Value::Null, serde_json::Value::Null]);
    std::fs::remove_dir_all(&dir).ok();
}

/// A gaze file corrupt mid-stream (a bad tail reads as a truncated recording): the error names it relative to the recording, never the folder (client rows already name it).
#[tokio::test]
async fn fixations_failure_names_the_file_not_the_folder() {
    let dir = temp_dir("corrupt-gazes");
    write_recording(&dir);
    let gazes = dir.join("devices").join("neon").join(gazedeck_core::recording_format::GAZES_FILE);
    std::fs::write(&gazes, zstd::encode_all(&b"not json\nnot json\n"[..], 3).unwrap()).unwrap();
    let err = compute_fixations(dir.clone(), OfflineFixationConfig::default()).await.expect_err("unreadable");
    assert!(err.contains("devices/neon/gazes.jsonl.zst") || err.contains(r"devices\neon\gazes.jsonl.zst"), "{err}");
    assert!(!err.contains(&dir.display().to_string()), "{err}");
    std::fs::remove_dir_all(&dir).ok();
}
