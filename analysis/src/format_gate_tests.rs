//! `RecordedSession::open` checks `schema_version` first; both reports state the format they were read from.

use std::path::{Path, PathBuf};

use super::delivery::{DeliveryReport, DELIVERY_CSV, DELIVERY_REPORT};
use super::fixations::report::Report;
use super::recorded_session::RecordedSession;
use super::tests::{pose_row, temp_dir, three_fixation_trace, write_session};
use super::{AnalysisError, FIXATIONS_CSV, FIXATIONS_REPORT, FIXATION_SAMPLES_CSV};
use gazedeck_core::recording_format::{FormatRefusal, FormatVersion, ManifestFile, ManifestFileError, FORMAT_VERSION, MANIFEST_FILE};

/// A complete recording stating `version` (`None`: no `schema_version` key).
fn recording(version: Option<&str>) -> PathBuf {
    let dir = temp_dir();
    std::fs::create_dir_all(&dir).unwrap();
    write_session(&dir, &three_fixation_trace(), &[pose_row(0.0)]);
    set_version(&dir, version);
    dir
}

fn set_version(dir: &Path, version: Option<&str>) {
    let path = dir.join(MANIFEST_FILE);
    let mut manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let o = manifest.as_object_mut().unwrap();
    match version {
        Some(v) => o.insert("schema_version".into(), v.into()),
        None => o.remove("schema_version"),
    };
    std::fs::write(&path, manifest.to_string()).unwrap();
}

fn refusal(dir: &Path) -> (FormatRefusal, String) {
    match RecordedSession::open(dir) {
        Err(e @ AnalysisError::Manifest(ManifestFileError::Format(_))) => {
            let AnalysisError::Manifest(ManifestFileError::Format(source)) = &e else { unreachable!() };
            (source.clone(), e.to_string())
        }
        Err(e) => panic!("refused, but not for its format: {e}"),
        Ok(_) => panic!("opened"),
    }
}

fn report_json(dir: &Path, file: &str) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join(file)).unwrap()).unwrap()
}

/// Another format is refused by the gate before the typed parse (a serde error would mean the gate ran late).
#[test]
fn open_refuses_a_newer_major_before_parsing() {
    let dir = temp_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let next = FormatVersion::next_major();
    let manifest = serde_json::json!({ "schema_version": next.to_string(), "session_id": 42, "devices": format!("renamed in {next}"), "pipeline": [1, 2] });
    std::fs::write(dir.join(MANIFEST_FILE), manifest.to_string()).unwrap();
    let (source, text) = refusal(&dir);
    assert_eq!(source, FormatRefusal::NotCurrent(next));
    assert!(text.contains(&next.to_string()), "{text}");
    assert!(text.contains(&FormatVersion::CURRENT.to_string()), "{text}");
    assert!(text.ends_with('.'), "{text}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A same-keys format (meaning-only major): the bench replay opens it, analysis still refuses it (its rows mean another rule).
#[test]
fn open_refuses_a_same_keys_format_that_replay_reads() {
    for v in gazedeck_core::recording_format::SAME_ROW_KEYS_AS_CURRENT {
        let dir = recording(Some(v));
        let same = FormatVersion::parse(v).unwrap();
        let (source, text) = refusal(&dir);
        assert_eq!(source, FormatRefusal::NotCurrent(same));
        assert!(text.contains(v) && text.contains(FORMAT_VERSION), "{text}");
        match RecordedSession::open_for_replay(&dir) {
            Ok((_, _, version)) => assert_eq!(version, same),
            Err(AnalysisError::Manifest(ManifestFileError::Format(f))) => panic!("replay refused the format: {f}"),
            Err(e) => panic!("replay failed past the gate: {e}"),
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}

/// Older or newer minor, format 3, no `schema_version`, non-`major.minor` text: each refused with its own sentence.
#[test]
fn open_refuses_any_format_but_the_current() {
    let older = FormatVersion { major: FormatVersion::CURRENT.major - 1, ..FormatVersion::CURRENT }.to_string();
    let newer = FormatVersion { minor: FormatVersion::CURRENT.minor + 1, ..FormatVersion::CURRENT }.to_string();
    let dir = recording(Some(FORMAT_VERSION));
    for version in [older.as_str(), newer.as_str(), "7.1", "4.12", "3.16"] {
        set_version(&dir, Some(version));
        let (source, text) = refusal(&dir);
        assert_eq!(source, FormatRefusal::NotCurrent(FormatVersion::parse(version).unwrap()));
        assert!(text.contains(version) && text.contains(FORMAT_VERSION), "{text}");
    }

    set_version(&dir, None);
    let (source, text) = refusal(&dir);
    assert_eq!(source, FormatRefusal::Missing);
    assert!(text.contains("no schema_version"), "{text}");

    // "+5.9": `u32::from_str` takes a sign, so only the digit check refuses it.
    for bad in ["abc", "5", "5.x", "+5.9"] {
        set_version(&dir, Some(bad));
        let (source, text) = refusal(&dir);
        assert_eq!(source, FormatRefusal::Unparseable(bad.into()));
        assert!(text.contains(&format!("\"{bad}\"")) && text.contains("not a format version"), "{text}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

fn unlabelled(dir: &Path) {
    let path = dir.join(MANIFEST_FILE);
    let mut manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let o = manifest.as_object_mut().unwrap();
    o.remove("label");
    o.insert("session_id".into(), "a1b2c3d4-old-session".into());
    std::fs::write(&path, manifest.to_string()).unwrap();
}

/// The current format opens, both analyses run, both reports state it; without a label the participant is the session id's first 8 characters.
#[test]
fn the_current_format_reads_and_both_reports_state_it() {
    let dir = recording(Some(FORMAT_VERSION));
    unlabelled(&dir);
    RecordedSession::open(&dir).unwrap();
    super::run(&dir, &super::fixations::OfflineFixationConfig::default()).unwrap();
    super::delivery::run(&dir).unwrap();
    let csv = std::fs::read_to_string(dir.join(FIXATIONS_CSV)).unwrap();
    let recs = super::fixations::csv::records(&csv);
    let participants: Vec<&str> = recs.iter().skip(1).map(|r| r[1].as_str()).collect();
    assert!(!participants.is_empty());
    assert!(participants.iter().all(|p| *p == "a1b2c3d4"), "{participants:?}");
    assert_eq!(report_json(&dir, FIXATIONS_REPORT)["source"][0]["participant"], "a1b2c3d4");
    for file in [FIXATIONS_REPORT, DELIVERY_REPORT] {
        let report = report_json(&dir, file);
        assert_eq!(report["recording_format"], serde_json::json!(FORMAT_VERSION), "{file}");
        assert!(report.get("recording_format_newer").is_none(), "{file}");
    }
    let fixations = Report::read(&dir).unwrap().unwrap();
    let delivery: DeliveryReport = serde_json::from_value(report_json(&dir, DELIVERY_REPORT)).unwrap();
    assert!(fixations.rules_match() && delivery.rules_match());
    std::fs::remove_dir_all(&dir).ok();
}

/// A malformed `devices[].validation_targets_norm` does not fail the manifest: both analyses run; the field reads `None`.
#[test]
fn recorded_session_opens_with_malformed_validation_targets() {
    let dir = recording(Some(FORMAT_VERSION));
    let path = dir.join(MANIFEST_FILE);
    let mut manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    for device in manifest["devices"].as_array_mut().unwrap() {
        device["validation_targets_norm"] = serde_json::json!([{ "x": "0.5", "y": 0.5 }, [1, 2, 3]]);
    }
    std::fs::write(&path, manifest.to_string()).unwrap();
    let session = RecordedSession::open(&dir).expect("a malformed target list does not fail the manifest");
    assert!(session.manifest().devices.iter().all(|d| d.validation_targets_norm.is_none()));
    super::run(&dir, &super::fixations::OfflineFixationConfig::default()).unwrap();
    super::delivery::run(&dir).unwrap();
    std::fs::remove_dir_all(&dir).ok();
}

/// `files` of `dir` after `report`'s `schema_version` is set to 99, then a run refused naming a newer GazeDeck and every file byte-identical.
fn assert_newer_report_kept(report: &str, files: &[&str], run: impl Fn(&Path) -> Result<(), AnalysisError>) {
    let dir = recording(Some(FORMAT_VERSION));
    run(&dir).unwrap();
    let mut json = report_json(&dir, report);
    json["schema_version"] = 99.into();
    std::fs::write(dir.join(report), json.to_string()).unwrap();
    let bytes = || files.iter().map(|f| std::fs::read(dir.join(f)).unwrap()).collect::<Vec<_>>();
    let before = bytes();
    let err = run(&dir).expect_err("a newer report is not replaced");
    assert!(matches!(err, AnalysisError::NewerReport { schema: 99, .. }), "{err}");
    assert!(err.to_string().contains("written by a newer GazeDeck"), "{err}");
    assert!(before == bytes(), "{report}: every file byte-identical");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_newer_schema_fixations_report_is_not_overwritten() {
    assert_newer_report_kept(FIXATIONS_REPORT, &[FIXATIONS_REPORT, FIXATIONS_CSV, FIXATION_SAMPLES_CSV], |dir| {
        super::run(dir, &super::fixations::OfflineFixationConfig::default()).map(drop)
    });
}

#[test]
fn a_newer_schema_delivery_report_is_not_overwritten() {
    assert_newer_report_kept(DELIVERY_REPORT, &[DELIVERY_REPORT, DELIVERY_CSV], |dir| super::delivery::run(dir).map(drop));
}

const TRIO: [&str; 3] = [FIXATIONS_CSV, FIXATION_SAMPLES_CSV, FIXATIONS_REPORT];

fn run_with(dir: &Path, config: &super::fixations::OfflineFixationConfig) -> super::RunSummary {
    super::run(dir, config).unwrap()
}

fn other_settings() -> super::fixations::OfflineFixationConfig {
    let mut config = super::fixations::OfflineFixationConfig::default();
    config.i2mc.merge_gap_ms += 10.0;
    config
}

fn bytes_of(dir: &Path, files: &[PathBuf]) -> Vec<Vec<u8>> {
    files.iter().map(|f| std::fs::read(dir.join(f)).unwrap_or_else(|e| panic!("{}: {e}", f.display()))).collect()
}

fn main_trio() -> Vec<PathBuf> {
    TRIO.iter().map(PathBuf::from).collect()
}

fn aside_trio(revision: u32) -> Vec<PathBuf> {
    TRIO.iter().map(|f| super::provenance::aside_name(Path::new(f), revision)).collect()
}

/// The report's `analysis_revision` set to `revision`; the trio's bytes after.
fn set_revision(dir: &Path, revision: u32) -> Vec<Vec<u8>> {
    let mut json = report_json(dir, FIXATIONS_REPORT);
    json["analysis_revision"] = revision.into();
    std::fs::write(dir.join(FIXATIONS_REPORT), json.to_string()).unwrap();
    bytes_of(dir, &main_trio())
}

fn report_revision(dir: &Path) -> u64 {
    report_json(dir, FIXATIONS_REPORT)["analysis_revision"].as_u64().unwrap()
}

fn rev_files(dir: &Path) -> Vec<String> {
    let names = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned());
    names.filter(|n| n.contains(".rev")).collect()
}

/// A rules revision other than this build's, lower or higher, keeps the earlier trio at `*.rev<N>.*`, bytes unchanged.
#[test]
fn a_rules_change_sets_the_earlier_outputs_aside() {
    let default = super::fixations::OfflineFixationConfig::default();
    let dir = recording(Some(FORMAT_VERSION));
    run_with(&dir, &default);
    let earlier = set_revision(&dir, 0);
    assert_eq!(run_with(&dir, &default).set_aside_revision, Some(0));
    assert!(bytes_of(&dir, &aside_trio(0)) == earlier, "rev0 trio holds the earlier bytes");
    assert_eq!(report_revision(&dir), u64::from(super::provenance::FIXATIONS_REVISION));
    // A newer build's revision at this schema, rerun under other settings: kept, never overwritten by the older build.
    let newer = set_revision(&dir, 99);
    assert_eq!(run_with(&dir, &other_settings()).set_aside_revision, Some(99));
    assert!(bytes_of(&dir, &aside_trio(99)) == newer, "rev99 trio holds the earlier bytes");
    assert_eq!(report_revision(&dir), u64::from(super::provenance::FIXATIONS_REVISION));
    std::fs::remove_dir_all(&dir).ok();
}

/// Same rules, other settings: regenerable, overwritten in place.
#[test]
fn a_settings_rerun_overwrites_in_place() {
    let dir = recording(Some(FORMAT_VERSION));
    run_with(&dir, &super::fixations::OfflineFixationConfig::default());
    assert_eq!(run_with(&dir, &other_settings()).set_aside_revision, None);
    assert_eq!(rev_files(&dir), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).ok();
}

/// A set-aside cut short completes on the next run; a report another process moved first is no failure.
#[test]
fn an_interrupted_set_aside_completes_on_rerun() {
    let default = super::fixations::OfflineFixationConfig::default();
    // Killed after the csv rename.
    let dir = recording(Some(FORMAT_VERSION));
    run_with(&dir, &default);
    let earlier = set_revision(&dir, 0);
    std::fs::rename(dir.join(FIXATIONS_CSV), dir.join(&aside_trio(0)[0])).unwrap();
    assert_eq!(run_with(&dir, &default).set_aside_revision, Some(0));
    assert!(bytes_of(&dir, &aside_trio(0)) == earlier, "all three rev0 files, earlier bytes");
    std::fs::remove_dir_all(&dir).ok();
    // A rename failing midway (samples target blocked): the report stays, the rerun completes.
    let dir = recording(Some(FORMAT_VERSION));
    run_with(&dir, &default);
    let earlier = set_revision(&dir, 0);
    let block = dir.join(&aside_trio(0)[1]);
    std::fs::create_dir_all(block.join("x")).unwrap();
    assert!(super::run(&dir, &default).is_err(), "a blocked rename stops the run");
    std::fs::remove_dir_all(&block).unwrap();
    assert_eq!(run_with(&dir, &default).set_aside_revision, Some(0));
    assert!(bytes_of(&dir, &aside_trio(0)) == earlier, "all three rev0 files, earlier bytes");
    // Report gone at rename time: another writer set it aside first.
    let report = dir.join(FIXATIONS_REPORT);
    std::fs::remove_file(&report).unwrap();
    super::provenance::set_aside_report(&report, 30).expect("an absent report is no failure");
    assert!(!dir.join(&aside_trio(30)[2]).exists());
    std::fs::remove_dir_all(&dir).ok();
}

/// Killed or failed after the output renames, before the report write: the next run still names the set-aside.
#[test]
fn a_set_aside_cut_short_after_the_renames_is_reported_on_rerun() {
    let default = super::fixations::OfflineFixationConfig::default();
    let dir = recording(Some(FORMAT_VERSION));
    run_with(&dir, &default);
    let earlier = set_revision(&dir, 0);
    let report = dir.join(FIXATIONS_REPORT);
    let csv = dir.join(FIXATIONS_CSV);
    let samples = dir.join(FIXATION_SAMPLES_CSV);
    let schema = super::fixations::report::REPORT_SCHEMA_VERSION;
    // Lower revision: the old report stays at its main name through the writes, read as old rules.
    assert_eq!(super::provenance::set_aside_or_remove(&report, &[&csv, &samples], schema, super::provenance::FIXATIONS_REVISION).unwrap(), Some(0));
    assert_eq!(report_revision(&dir), 0);
    assert!(std::fs::read(&report).unwrap() == earlier[2], "report at its main name, earlier bytes");
    assert!(!dir.join(&aside_trio(0)[2]).exists(), "report not yet set aside");
    // Killed during the new csv write.
    std::fs::write(&csv, b"partial").unwrap();
    assert_eq!(run_with(&dir, &default).set_aside_revision, Some(0));
    assert!(bytes_of(&dir, &aside_trio(0)) == earlier, "rev0 trio holds the earlier bytes");
    assert_eq!(report_revision(&dir), u64::from(super::provenance::FIXATIONS_REVISION));
    assert_ne!(std::fs::read(&csv).unwrap(), b"partial");
    // Higher revision, stopped after the new writes: its report was renamed first (at the main name it reads current), named on rerun.
    let newer = set_revision(&dir, 99);
    for (from, to) in main_trio().iter().zip(aside_trio(99)) {
        std::fs::rename(dir.join(from), dir.join(to)).unwrap();
    }
    std::fs::write(&csv, b"partial").unwrap();
    std::fs::write(&samples, b"partial").unwrap();
    assert_eq!(run_with(&dir, &default).set_aside_revision, Some(99));
    assert!(bytes_of(&dir, &aside_trio(99)) == newer, "rev99 trio holds the earlier bytes");
    assert_eq!(report_revision(&dir), u64::from(super::provenance::FIXATIONS_REVISION));
    std::fs::remove_dir_all(&dir).ok();
}

/// Same rules, report removed then the run stopped (csv locked, disk full, app closed): an older set-aside beside it is finished, never named again.
#[test]
fn a_failed_same_rules_rerun_names_no_set_aside() {
    let default = super::fixations::OfflineFixationConfig::default();
    let dir = recording(Some(FORMAT_VERSION));
    run_with(&dir, &default);
    let earlier = set_revision(&dir, 0);
    assert_eq!(run_with(&dir, &default).set_aside_revision, Some(0));
    let before = rev_files(&dir);
    // csv + samples on disk. Same state as an other-rules run whose report write failed after its report rename: accepted, unreported.
    std::fs::remove_file(dir.join(FIXATIONS_REPORT)).unwrap();
    assert_eq!(run_with(&dir, &default).set_aside_revision, None);
    assert_eq!(rev_files(&dir), before);
    assert!(bytes_of(&dir, &aside_trio(0)) == earlier, "rev0 trio unchanged");
    // Only the main csv left.
    std::fs::remove_file(dir.join(FIXATIONS_REPORT)).unwrap();
    std::fs::remove_file(dir.join(FIXATION_SAMPLES_CSV)).unwrap();
    assert_eq!(run_with(&dir, &default).set_aside_revision, None);
    assert_eq!(rev_files(&dir), before);
    assert!(bytes_of(&dir, &aside_trio(0)) == earlier, "rev0 trio unchanged");
    std::fs::remove_dir_all(&dir).ok();
}

/// No rev files, or a completed set-aside then a same-rules rerun: nothing reported, nothing renamed.
#[test]
fn a_completed_set_aside_is_not_reported_again() {
    let default = super::fixations::OfflineFixationConfig::default();
    let dir = recording(Some(FORMAT_VERSION));
    assert_eq!(run_with(&dir, &default).set_aside_revision, None);
    set_revision(&dir, 0);
    assert_eq!(run_with(&dir, &default).set_aside_revision, Some(0));
    let before = rev_files(&dir);
    assert_eq!(run_with(&dir, &other_settings()).set_aside_revision, None);
    assert_eq!(rev_files(&dir), before);
    std::fs::remove_dir_all(&dir).ok();
}

/// A rename failing (Windows: csv open in Excel; here a directory at the target) deletes nothing and writes nothing; the next run completes the set-aside.
#[test]
fn a_failed_set_aside_rename_deletes_nothing() {
    let default = super::fixations::OfflineFixationConfig::default();
    let dir = recording(Some(FORMAT_VERSION));
    run_with(&dir, &default);
    let earlier = set_revision(&dir, 0);
    let block = dir.join(&aside_trio(0)[0]);
    std::fs::create_dir_all(block.join("x")).unwrap();
    let err = super::run(&dir, &default).map(drop).expect_err("a blocked rename stops the run");
    assert!(matches!(err, AnalysisError::Io { .. }), "{err}");
    assert!(bytes_of(&dir, &main_trio()) == earlier, "every file at its main name, earlier bytes");
    assert_eq!(report_revision(&dir), 0);
    std::fs::remove_dir_all(&block).unwrap();
    assert_eq!(run_with(&dir, &default).set_aside_revision, Some(0));
    assert!(bytes_of(&dir, &aside_trio(0)) == earlier, "rev0 trio holds the earlier bytes");
    std::fs::remove_dir_all(&dir).ok();
}

/// An existing `*.rev<N>.*` is never replaced: the first set-aside is the one a write-up used.
#[test]
fn an_existing_set_aside_file_is_never_replaced() {
    let default = super::fixations::OfflineFixationConfig::default();
    let dir = recording(Some(FORMAT_VERSION));
    run_with(&dir, &default);
    set_revision(&dir, 0);
    let kept = dir.join(&aside_trio(0)[0]);
    std::fs::write(&kept, b"sentinel").unwrap();
    assert_eq!(run_with(&dir, &default).set_aside_revision, Some(0));
    assert_eq!(std::fs::read(&kept).unwrap(), b"sentinel");
    assert_eq!(report_revision(&dir), u64::from(super::provenance::FIXATIONS_REVISION));
    assert!(dir.join(FIXATIONS_CSV).is_file());
    std::fs::remove_dir_all(&dir).ok();
}

/// A torn `manifest.json`: re-analysis and the export's open refuse with the gate's own sentence, byte for byte.
#[test]
fn torn_manifest_error_matches_the_gate() {
    let dir = recording(Some(FORMAT_VERSION));
    std::fs::write(dir.join(MANIFEST_FILE), "{\"schema_version\": ").unwrap();
    let gate = ManifestFile::read(&dir).unwrap_err();
    assert!(matches!(gate, ManifestFileError::Json { .. }), "{gate}");
    let opened = RecordedSession::open_with_manifest(&dir).err().expect("torn manifest refused");
    assert_eq!(opened.to_string(), gate.to_string());
    let rerun = super::run(&dir, &super::fixations::OfflineFixationConfig::default()).map(drop).expect_err("re-analysis refused");
    assert_eq!(rerun.to_string(), gate.to_string());
    std::fs::remove_dir_all(&dir).ok();
}
