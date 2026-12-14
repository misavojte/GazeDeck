//! GazePlotter study bundle: joined `fixations.csv`, `gazeplotter.json`, what is left out.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gazedeck_analysis::fixations::OfflineFixationConfig;
use gazedeck_analysis::{FIXATIONS_CSV, FIXATION_SAMPLES_CSV};

use super::fixations_tests::temp_dir;
use super::test_csv::{col, records, render};
use gazedeck_core::recording_format::{FOOTER_FILE, JOURNAL_FILE};
use serde_json::Value;

use super::test_recording::{device_integrity, edit_manifest, footer, loss_block, write_exportable};
use super::*;

/// A recording in this build's format with fixations computed under the default thresholds.
fn analysed(root: &Path, name: &str) -> PathBuf {
    let dir = root.join(name);
    write_exportable(&dir);
    gazedeck_analysis::run(&dir, &OfflineFixationConfig::default()).expect("fixations compute");
    dir
}

fn data_rows(csv: &str) -> usize {
    csv.lines().skip(1).filter(|l| !l.is_empty()).count()
}

#[test]
fn study_bundle_joins_analysed_recordings_and_names_the_rest() {
    let root = temp_dir("study-bundle");
    let a = analysed(&root, "a");
    let b = analysed(&root, "b");
    let bare = root.join("c");
    write_exportable(&bare);
    let exports = root.join("exports");
    let config = OfflineFixationConfig::default();

    let summary = export_study_for_gazeplotter(&[a.clone(), b.clone(), bare.clone()], &[], Some("Study: one/two"), &exports, &|_| Some(config.clone()), &|_| {}).unwrap();

    let dir = PathBuf::from(&summary.dir);
    assert!(dir.starts_with(exports.join(GAZEPLOTTER_EXPORT_DIR)), "{}", summary.dir);
    let name = dir.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("Study_ one_two "), "folder-safe study name: {name}");
    let joined = std::fs::read_to_string(dir.join(FIXATIONS_CSV)).unwrap();
    let a_csv = std::fs::read_to_string(a.join(FIXATIONS_CSV)).unwrap();
    let b_csv = std::fs::read_to_string(b.join(FIXATIONS_CSV)).unwrap();
    assert_eq!(joined.lines().next(), Some(format!("{},recording", a_csv.lines().next().unwrap()).as_str()), "one header, the recordings' own and recording");
    assert_eq!(joined.lines().filter(|l| l.starts_with("stimulus,")).count(), 1, "header once");
    assert_eq!(data_rows(&joined), data_rows(&a_csv) + data_rows(&b_csv));
    assert_eq!(summary.rows, data_rows(&joined));
    assert_eq!(summary.recordings, 2);
    assert_eq!(summary.left_out.len(), 1);
    assert_eq!(summary.left_out[0].path, bare.display().to_string());
    assert!(summary.left_out[0].reason.contains("no fixations"), "{}", summary.left_out[0].reason);

    let manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    assert_eq!(manifest["gazedeck_bundle"], 1);
    assert_eq!(manifest["study"], "Study: one/two");
    assert_eq!(manifest["fixations_revision"], gazedeck_analysis::provenance::FIXATIONS_REVISION);
    assert_eq!(manifest["recordings"].as_array().unwrap().len(), 2);
    assert_eq!(manifest["recordings"][0]["folder"], "a");
    assert!(manifest["recordings"][0]["participants"].as_array().is_some_and(|p| !p.is_empty()));
    assert!(manifest["surfaces"].as_array().is_some_and(|s| s.len() == 1 && s[0]["width_mm"].is_number()), "{}", manifest["surfaces"]);
    assert_eq!(manifest["left_out"][0]["folder"], "c");
    assert_eq!(manifest["excluded"], serde_json::json!([]), "key present when the study excludes nothing");
    std::fs::remove_dir_all(&root).ok();
}

/// Every unique folder sent is in `recordings` or `left_out` with its disk cause: the GUI sends every kept row, so the manifest counts the whole study.
#[test]
fn study_bundle_manifest_names_every_recording_sent() {
    let root = temp_dir("study-bundle-every-sent");
    let current = analysed(&root, "current");
    let outdated = analysed(&root, "outdated");
    // No report: a recording never analysed, or whose analysis failed before writing one.
    let bare = root.join("bare");
    write_exportable(&bare);
    let other = analysed(&root, "other");
    in_other_format(&other, Some("3.16"));
    let stale = outdated.canonicalize().unwrap();
    let config = OfflineFixationConfig::default();
    let mut changed = config.clone();
    changed.i2mc.merge_gap_ms += 7.0;
    let sent = [current, outdated, bare, other];
    let summary = export_study_for_gazeplotter(&sent, &[], Some("s"), &root.join("exports"), &|d| {
        Some(if d.canonicalize().ok().as_ref() == Some(&stale) { changed.clone() } else { config.clone() })
    }, &|_| {})
    .unwrap();

    assert_eq!(summary.recordings, 1, "{:?}", summary.left_out);
    assert_eq!(summary.left_out.len(), 3, "{:?}", summary.left_out);
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(Path::new(&summary.dir).join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    let recordings = manifest["recordings"].as_array().unwrap();
    let left: Vec<(&str, &str)> = manifest["left_out"].as_array().unwrap().iter().map(|l| (l["folder"].as_str().unwrap(), l["reason"].as_str().unwrap())).collect();
    assert_eq!(recordings.len() + left.len(), sent.len());
    assert_eq!(recordings[0]["folder"], "current");
    assert_eq!(left.iter().map(|l| l.0).collect::<Vec<_>>(), ["outdated", "bare", "other"]);
    assert!(left[0].1.contains("its fixations are outdated"), "{}", left[0].1);
    assert_eq!(left[1].1, "it has no fixations yet", "disk cause, the same for GUI and CLI");
    assert!(left[2].1.starts_with("this recording") && left[2].1.contains("reads only format"), "format refusal clause: {}", left[2].1);
    std::fs::remove_dir_all(&root).ok();
}

/// A missing or torn manifest is left out with the listing row's sentence as clause, never by host path.
#[test]
fn bundle_leaves_out_a_recording_without_manifest() {
    let root = temp_dir("bundle-no-manifest");
    let a = analysed(&root, "a");
    let missing = analysed(&root, "missing");
    std::fs::remove_file(missing.join("manifest.json")).unwrap();
    let torn = analysed(&root, "torn");
    std::fs::write(torn.join("manifest.json"), "{ not json").unwrap();
    let summary = bundle(&[a, missing, torn], &root, Some("study")).unwrap();
    assert_eq!(summary.left_out.len(), 2, "{summary:?}");
    let (missing, torn) = (&summary.left_out[0].reason, &summary.left_out[1].reason);
    assert!(missing.starts_with("this recording's manifest.json cannot be read ("), "{missing}");
    assert!(missing.ends_with("so it cannot be analysed or exported"), "{missing}");
    assert!(torn.starts_with("this recording's manifest.json is not valid JSON ("), "{torn}");
    assert!(torn.ends_with("so it cannot be analysed or exported"), "{torn}");
    for left in &summary.left_out {
        assert!(!left.reason.contains(&*root.to_string_lossy()), "host path: {}", left.reason);
    }
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn study_export_left_out_sentence_names_no_compute() {
    let root = temp_dir("study-bundle-outdated");
    let a = analysed(&root, "a");
    let mut other = OfflineFixationConfig::default();
    other.i2mc.merge_gap_ms += 7.0;
    let err = export_study_for_gazeplotter(&[a], &[], Some("s"), &root.join("exports"), &|_| Some(other.clone()), &|_| {}).unwrap_err();
    assert!(err.starts_with("Nothing to export"), "{err}");
    assert!(err.contains("outdated: the classifier settings changed") && !err.contains("compute"), "{err}");
    assert!(!root.join("exports").exists(), "no folder for a refused export");
    std::fs::remove_dir_all(&root).ok();
}

/// A participant label that needs every CSV escape: comma, quote, newline.
const HARD_LABEL: &str = "Doe, \"J\"\nsecond line";

/// A recording of `write_recording` (fixations on a surface) labelled `label`, analysed.
pub(super) fn analysed_as(root: &Path, name: &str, label: &str) -> PathBuf {
    analysed_at(root, name, label, 0.0)
}

/// As [`analysed_as`], its times `start` s later.
pub(super) fn analysed_at(root: &Path, name: &str, label: &str, start: f64) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    super::fixations_tests::write_recording_at(&dir, None, start);
    edit_manifest(&dir, |m| m["label"] = label.into());
    gazedeck_analysis::run(&dir, &OfflineFixationConfig::default()).expect("fixations compute");
    dir
}

pub(super) fn read_recs(dir: &Path, name: &str) -> Vec<Vec<String>> {
    records(&std::fs::read_to_string(dir.join(name)).unwrap())
}

pub(super) fn export(paths: &[PathBuf], root: &Path) -> (StudyExportSummary, PathBuf) {
    let config = OfflineFixationConfig::default();
    let summary = export_study_for_gazeplotter(paths, &[], Some("study"), &root.join("exports"), &|_| Some(config.clone()), &|_| {}).unwrap();
    let dir = PathBuf::from(&summary.dir);
    (summary, dir)
}

/// (participant, id) of every Fixation row, in file order.
fn fixation_keys(recs: &[Vec<String>]) -> Vec<(String, u32)> {
    let (p, id, kind) = (col(recs, "participant"), col(recs, "fixation_id"), col(recs, "eyemovementtype"));
    recs[1..].iter().filter(|r| r[kind] == "Fixation").map(|r| (r[p].clone(), r[id].parse().unwrap())).collect()
}

/// Samples rows per (participant, id): (device_ts, surface, x, y).
fn samples_by_id(recs: &[Vec<String>]) -> HashMap<(String, u32), Vec<Vec<String>>> {
    let mut out: HashMap<(String, u32), Vec<Vec<String>>> = HashMap::new();
    for r in &recs[1..] {
        out.entry((r[0].clone(), r[1].parse().unwrap())).or_default().push(r[2..].to_vec());
    }
    out
}

#[test]
fn study_bundle_fixation_ids_stay_unique_across_recordings_of_one_participant() {
    let root = temp_dir("study-bundle-ids");
    let a = analysed_as(&root, "a", HARD_LABEL);
    let b = analysed_as(&root, "b", HARD_LABEL);
    let c = analysed_as(&root, "c", "Other");
    let (summary, dir) = export(&[a.clone(), b.clone(), c.clone()], &root);
    assert_eq!(summary.recordings, 3);

    let bundle = read_recs(&dir, FIXATIONS_CSV);
    let keys = fixation_keys(&bundle);
    let unique: std::collections::HashSet<_> = keys.iter().collect();
    assert_eq!(unique.len(), keys.len(), "(participant, fixation_id) unique: {keys:?}");
    let n_a = fixation_keys(&read_recs(&a, FIXATIONS_CSV)).len() as u32;
    assert!(n_a > 0, "the fixture has fixations");
    let hard: Vec<u32> = keys.iter().filter(|k| k.0 == HARD_LABEL).map(|k| k.1).collect();
    assert_eq!(hard, (1..=2 * n_a).collect::<Vec<_>>(), "b continues after a");
    let other: Vec<u32> = keys.iter().filter(|k| k.0 == "Other").map(|k| k.1).collect();
    assert_eq!(other, (1..=n_a).collect::<Vec<_>>(), "another participant starts at 1");

    // Every samples id names a Fixation row, every Fixation row has its samples, each id's rows are its recording's.
    let samples = samples_by_id(&read_recs(&dir, FIXATION_SAMPLES_CSV));
    for k in samples.keys() {
        assert!(unique.contains(k), "samples id {k:?} names no Fixation row");
    }
    for (rec, label, offset, folder) in [(&a, HARD_LABEL, 0, "a"), (&b, HARD_LABEL, n_a, "b"), (&c, "Other", 0, "c")] {
        for ((p, id), rows) in samples_by_id(&read_recs(rec, FIXATION_SAMPLES_CSV)) {
            assert_eq!(p, label);
            let joined: Vec<Vec<String>> = rows.iter().map(|r| r.iter().cloned().chain([folder.to_owned()]).collect()).collect();
            assert_eq!(samples.get(&(p.clone(), id + offset)), Some(&joined), "{} id {id}", rec.display());
        }
        for (p, id) in fixation_keys(&read_recs(rec, FIXATIONS_CSV)) {
            assert!(samples.contains_key(&(p, id + offset)), "Fixation row {id} of {} keeps samples", rec.display());
        }
    }

    // Each row names its source recording folder, in join order.
    let rec = col(&bundle, "recording");
    assert_eq!(rec, bundle[0].len() - 1, "recording is the last column");
    let named: Vec<&str> = bundle[1..].iter().map(|r| r[rec].as_str()).collect();
    let expected_named: Vec<&str> = [(&a, "a"), (&b, "b"), (&c, "c")].iter().flat_map(|(r, n)| std::iter::repeat_n(*n, read_recs(r, FIXATIONS_CSV).len() - 1)).collect();
    assert_eq!(named, expected_named);

    // Old eight columns and surface byte-identical: the recordings' records, id and recording columns aside.
    let without_id = |recs: &[Vec<String>]| -> Vec<Vec<String>> {
        let drop: Vec<usize> = ["fixation_id", "recording"].iter().filter_map(|n| recs[0].iter().position(|h| h == n)).collect();
        recs[1..].iter().map(|r| r.iter().enumerate().filter(|(i, _)| !drop.contains(i)).map(|(_, f)| f.clone()).collect()).collect()
    };
    let expected: Vec<Vec<String>> = [&a, &b, &c].iter().flat_map(|r| without_id(&read_recs(r, FIXATIONS_CSV))).collect();
    assert_eq!(without_id(&bundle), expected);
    assert_eq!(summary.rows, expected.len());
    std::fs::remove_dir_all(&root).ok();
}

/// Unreadable samples (not UTF-8) under a current report: the recording is left out whole, and the next recording of the participant is not offset past it.
#[test]
fn study_bundle_leaves_out_a_recording_without_fixation_samples() {
    let root = temp_dir("study-bundle-no-samples");
    let a = analysed_as(&root, "a", HARD_LABEL);
    let b = analysed_as(&root, "b", HARD_LABEL);
    let c = analysed_as(&root, "c", HARD_LABEL);
    std::fs::write(b.join(FIXATION_SAMPLES_CSV), [0xff, 0xfe, 0x00]).unwrap();
    let (summary, dir) = export(&[a.clone(), b.clone(), c.clone()], &root);

    assert_eq!(summary.recordings, 2);
    assert_eq!(summary.left_out.len(), 1);
    assert_eq!(summary.left_out[0].path, b.display().to_string());
    assert!(summary.left_out[0].reason.contains(FIXATION_SAMPLES_CSV), "{}", summary.left_out[0].reason);
    let manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    assert_eq!(manifest["left_out"][0]["folder"], "b");
    let bundle = read_recs(&dir, FIXATIONS_CSV);
    let a_rows = read_recs(&a, FIXATIONS_CSV).len() - 1;
    let c_rows = read_recs(&c, FIXATIONS_CSV).len() - 1;
    assert_eq!(bundle.len() - 1, a_rows + c_rows, "no row of the left-out recording");
    let n_a = fixation_keys(&read_recs(&a, FIXATIONS_CSV)).len() as u32;
    let c_ids: Vec<u32> = fixation_keys(&read_recs(&c, FIXATIONS_CSV)).iter().map(|k| k.1 + n_a).collect();
    let bundle_ids: Vec<u32> = fixation_keys(&bundle).iter().map(|k| k.1).collect();
    assert_eq!(bundle_ids[n_a as usize..], c_ids[..], "c follows a directly");
    let samples = samples_by_id(&read_recs(&dir, FIXATION_SAMPLES_CSV));
    assert_eq!(samples.keys().map(|k| k.1).max(), Some(2 * n_a));
    std::fs::remove_dir_all(&root).ok();
}

/// A recording whose header moves the id columns is left out and named; the others keep their ids.
#[test]
fn study_bundle_finds_id_columns_by_header_name() {
    let root = temp_dir("study-bundle-header");
    let a = analysed_as(&root, "a", "P");
    let b = analysed_as(&root, "b", "P");
    let c = analysed_as(&root, "c", "P");
    let text = std::fs::read_to_string(b.join(FIXATIONS_CSV)).unwrap();
    let swapped: String = records(&text)
        .into_iter()
        .map(|mut r| {
            let n = r.len();
            r.swap(n - 1, n - 2);
            r.join(",") + "\n"
        })
        .collect();
    assert!(swapped.starts_with("stimulus,participant,timestamp,duration,eyemovementtype,AOI,X,Y,surface,fixation_id\n"));
    std::fs::write(b.join(FIXATIONS_CSV), swapped).unwrap();
    let (summary, dir) = export(&[a.clone(), b.clone(), c.clone()], &root);

    assert_eq!(summary.left_out.len(), 1);
    assert_eq!(summary.left_out[0].path, b.display().to_string());
    assert!(summary.left_out[0].reason.contains("columns"), "{}", summary.left_out[0].reason);
    let n_a = fixation_keys(&read_recs(&a, FIXATIONS_CSV)).len() as u32;
    let ids: Vec<u32> = fixation_keys(&read_recs(&dir, FIXATIONS_CSV)).iter().map(|k| k.1).collect();
    assert_eq!(ids, (1..=2 * n_a).collect::<Vec<_>>());
    std::fs::remove_dir_all(&root).ok();
}

/// A samples id below the highest that names no Fixation row: the recording is left out, named.
#[test]
fn study_bundle_leaves_out_samples_naming_no_fixation_row() {
    let root = temp_dir("study-bundle-gap");
    let a = analysed_as(&root, "a", HARD_LABEL);
    let b = analysed_as(&root, "b", "Q");
    let path = a.join(FIXATIONS_CSV);
    let mut recs = read_recs(&a, FIXATIONS_CSV);
    let id = col(&recs, "fixation_id");
    let mut cleared = false;
    for r in recs.iter_mut().skip(1) {
        if !cleared && r[id] == "1" {
            r[id].clear();
            cleared = true;
        }
    }
    assert!(cleared);
    std::fs::write(&path, render(&recs)).unwrap();
    let back = read_recs(&a, FIXATIONS_CSV);
    let p = col(&back, "participant");
    assert!(back.len() > 1 && back[1..].iter().all(|r| r[p] == HARD_LABEL), "labels intact: {back:?}");
    let (summary, _) = export(&[a, b], &root);
    assert_eq!(summary.recordings, 1);
    assert_eq!(summary.left_out.len(), 1);
    assert!(summary.left_out[0].reason.contains("lacks"), "{:?}", summary.left_out);
    std::fs::remove_dir_all(&root).ok();
}

/// An unreadable journal reads check with the listing's sentence in `quality.reasons`; analysed before it broke, the recording is left out naming the journal, no absolute path in the bundle. A path without a file name (`..`) exports the same quality.
#[test]
fn study_bundle_quality_has_no_absolute_path() {
    let root = temp_dir("study-bundle-journal");
    let a = analysed_with(&root, "a", |d| {
        closed(d, true);
        edit_manifest(d, |m| m["profile"]["validation_enabled"] = false.into());
    });
    std::fs::write(a.join(JOURNAL_FILE), zstd::encode_all(&b"not json\nnot json\n"[..], 3).unwrap()).unwrap();
    let listed = listed_quality(&root, "a");
    assert_eq!(listed["word"], "check", "{listed}");
    let sentence = listed["reasons"].as_array().unwrap().iter().filter_map(Value::as_str).find(|r| r.starts_with(super::listed_device::JOURNAL_UNREADABLE));
    assert!(sentence.is_some(), "{listed}");
    let good = analysed_with(&root, "good", |d| {
        closed(d, true);
        edit_manifest(d, |m| m["profile"]["validation_enabled"] = false.into());
    });
    let (summary, dir) = export(&[a.clone(), good.clone()], &root);
    assert_eq!(summary.recordings, 1);
    assert!(summary.left_out[0].reason.starts_with(&format!("its recording cannot be read: {JOURNAL_FILE}: ")), "{summary:?}");
    let text = std::fs::read_to_string(dir.join(GAZEPLOTTER_MANIFEST)).unwrap();
    let bundle: Value = serde_json::from_str(&text).unwrap();
    assert!(bundle["recordings"][0].get("problems").is_none(), "no listing `problems` key: {text}");
    let root_json = Value::String(root.display().to_string()).to_string();
    assert!(!text.contains(root_json.trim_matches('"')), "no absolute path: {text}");

    std::fs::create_dir_all(good.join("sub")).unwrap();
    let (summary, dir) = export(&[good.join("sub").join("..")], &root);
    assert_eq!(summary.recordings, 1);
    let bundle: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    assert_eq!(bundle["recordings"][0]["quality"], listed_quality(&root, "good"));
    std::fs::remove_dir_all(&root).ok();
}

/// A recording of `write_exportable` changed by `edit` (footer, journal, manifest), then analysed.
pub(super) fn analysed_with(root: &Path, name: &str, edit: impl FnOnce(&Path)) -> PathBuf {
    let dir = root.join(name);
    write_exportable(&dir);
    edit(&dir);
    gazedeck_analysis::run(&dir, &OfflineFixationConfig::default()).expect("fixations compute");
    dir
}

/// A closed footer of one device, its integrity `complete` or one write failure, and a journal read to its end.
fn closed(dir: &Path, complete: bool) {
    std::fs::write(dir.join(FOOTER_FILE), footer(&[device_integrity(complete, u64::from(!complete), 0)], true).to_string()).unwrap();
    write_journal(dir);
}

fn write_journal(dir: &Path) {
    let journal = zstd::encode_all(&b"{\"seq\":0,\"wall_ts\":1000.0,\"type\":\"Mark\",\"number\":1}\n"[..], 0).unwrap();
    std::fs::write(dir.join(JOURNAL_FILE), journal).unwrap();
}

/// The listing's quality of folder `name` under `sessions`, as JSON.
fn listed_quality(sessions: &Path, name: &str) -> Value {
    let listed = super::recorded_sessions(sessions, &[]).unwrap();
    let info = listed.iter().find(|s| s.dir_name == name).unwrap();
    serde_json::to_value(info.quality.as_ref().unwrap()).unwrap()
}

/// Each bundle entry carries the listing's quality (word and every reason, in order) and none of the old trio; a problem recording's fixations stay in.
#[test]
fn study_bundle_quality_matches_listing() {
    let root = temp_dir("study-bundle-quality");
    let usable = analysed_with(&root, "usable", |d| {
        closed(d, true);
        edit_manifest(d, |m| m["profile"]["validation_enabled"] = false.into());
    });
    let unvalidated = analysed_with(&root, "unvalidated", |d| closed(d, true));
    let problem = analysed_with(&root, "problem", |d| closed(d, false));
    let expected: Vec<Value> = ["usable", "unvalidated", "problem"].iter().map(|n| listed_quality(&root, n)).collect();
    assert_eq!(expected[0]["word"], "usable", "{}", expected[0]);
    assert_eq!(expected[1]["word"], "check", "{}", expected[1]);
    assert!(expected[1]["reasons"].as_array().unwrap().iter().any(|r| r == super::recording_quality::NOT_VALIDATED), "{}", expected[1]);
    assert_eq!(expected[2]["word"], "problem", "{}", expected[2]);
    let listing = super::recorded_sessions(&root, &[]).unwrap();
    let problem_info = listing.iter().find(|s| s.dir_name == "problem").unwrap();
    assert_eq!(problem_info.problems[0], "Cam 1: 1 disk write failed", "footer 'Neon 1', named as the manifest names it");
    assert_eq!(problem_info.integrity.as_ref().unwrap().devices[0].label, "Cam 1");
    let own = problem_info.quality.as_ref().unwrap().device(1).unwrap();
    assert_eq!(own.reasons[0], "Cam 1: 1 disk write failed", "in that device's entry");
    assert_eq!(expected[2]["reasons"][0], "Cam 1: 1 disk write failed", "integrity sentence first, named as the manifest names the device");

    let (summary, dir) = export(&[usable, unvalidated, problem], &root);
    assert_eq!(summary.recordings, 3);
    assert!(summary.left_out.is_empty(), "{:?}", summary.left_out);
    let bundle: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    assert_eq!(bundle["gazedeck_bundle"], 1);
    let entries = bundle["recordings"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    for (entry, quality) in entries.iter().zip(&expected) {
        assert_eq!(&entry["quality"], quality, "{entry}");
        for gone in ["complete", "problems", "validations"] {
            assert!(entry.get(gone).is_none(), "{gone} in {entry}");
        }
    }
    let fixations = read_recs(&dir, FIXATIONS_CSV);
    let joined = fixations.len() - 1;
    let own: usize = ["usable", "unvalidated", "problem"].iter().map(|n| data_rows(&std::fs::read_to_string(root.join(n).join(FIXATIONS_CSV)).unwrap())).sum();
    assert_eq!(joined, own, "the problem recording's fixations are joined too");
    std::fs::remove_dir_all(&root).ok();
}

/// Neon and G3 in one recording (labels neon, g3), G3 losing 30%: the loss reason starts with the G3 participant's `device`, and each participant carries its own word.
#[test]
fn study_bundle_reason_names_participant_device() {
    let root = temp_dir("study-bundle-paired");
    let a = analysed_with(&root, "a", write_lossy_pair);
    let (_, dir) = export(&[a], &root);
    let bundle: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    let entry = &bundle["recordings"][0];
    assert_eq!(entry["quality"]["word"], "check", "{entry}");
    let participants = entry["participants"].as_array().unwrap();
    assert_eq!(participants.len(), 2, "{entry}");
    let g3 = participants[1]["device"].as_str().unwrap();
    assert_eq!(g3, "g3");
    let reasons: Vec<&str> = entry["quality"]["reasons"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    let loss = reasons.iter().find(|r| r.contains("30.0% of recorded gaze samples were marked invalid")).expect("loss reason");
    assert_eq!(loss.split(": ").next(), Some(g3), "{reasons:?}");
    assert!(!reasons.iter().any(|r| r.starts_with(&format!("{}: ", participants[0]["device"].as_str().unwrap())) && r.contains("marked invalid")));
    // Each participant carries its own device's verdict: the clean wearer is not flagged by its partner's loss.
    assert_eq!(bundle["gazedeck_bundle"], 1);
    assert_eq!(participants[0]["quality"]["device_id"], 1, "{entry}");
    assert_eq!(participants[0]["quality"]["word"], "usable", "{entry}");
    assert_eq!(participants[1]["quality"]["device"], g3, "{entry}");
    assert_eq!(participants[1]["quality"]["word"], "check", "{entry}");
    assert!(participants[1]["quality"]["reasons"].as_array().unwrap().iter().any(|r| r.as_str() == Some(*loss)), "{entry}");
    std::fs::remove_dir_all(&root).ok();
}

fn at() -> chrono::DateTime<chrono::Local> {
    chrono::Local::now()
}

fn base_name(at: chrono::DateTime<chrono::Local>) -> String {
    format!("study {}", at.format("%Y-%m-%d %H%M%S"))
}

fn bundle_files(dir: &Path) -> Vec<Vec<u8>> {
    [FIXATIONS_CSV, FIXATION_SAMPLES_CSV, GAZEPLOTTER_MANIFEST].iter().map(|f| std::fs::read(dir.join(f)).unwrap()).collect()
}

/// Two exports stamped the same second: own folders, the first's files untouched.
#[test]
fn two_exports_in_one_second_get_own_folders() {
    let root = temp_dir("study-bundle-same-second");
    let a = analysed_as(&root, "a", "P1");
    let b = analysed_as(&root, "b", "P2");
    let exports = root.join("exports");
    let config = OfflineFixationConfig::default();
    let when = at();
    let first = super::study_export::export_at(&[a], &[], Some("study"), &exports, when, &|_| Some(config.clone()), &|_| {}).unwrap();
    let before = bundle_files(Path::new(&first.dir));
    let second = super::study_export::export_at(&[b], &[], Some("study"), &exports, when, &|_| Some(config.clone()), &|_| {}).unwrap();
    let parent = exports.join(GAZEPLOTTER_EXPORT_DIR);
    assert_eq!(PathBuf::from(&first.dir), parent.join(base_name(when)));
    assert_eq!(PathBuf::from(&second.dir), parent.join(format!("{} (2)", base_name(when))));
    assert_eq!(bundle_files(Path::new(&first.dir)), before, "first export's files unchanged");
    assert_ne!(bundle_files(Path::new(&second.dir)), before);
    std::fs::remove_dir_all(&root).ok();
}

/// A refused export in another export's second makes no folder and touches none.
#[test]
fn refused_export_keeps_other_exports_folder() {
    let root = temp_dir("study-bundle-refused");
    let a = analysed_as(&root, "a", "P1");
    let none = root.join("none");
    write_exportable(&none);
    let exports = root.join("exports");
    let config = OfflineFixationConfig::default();
    let when = at();
    let first = super::study_export::export_at(&[a], &[], Some("study"), &exports, when, &|_| Some(config.clone()), &|_| {}).unwrap();
    let before = bundle_files(Path::new(&first.dir));
    let err = super::study_export::export_at(&[none], &[], Some("study"), &exports, when, &|_| Some(config.clone()), &|_| {}).unwrap_err();
    assert!(err.starts_with("Nothing to export"), "{err}");
    let parent = exports.join(GAZEPLOTTER_EXPORT_DIR);
    let folders: Vec<_> = std::fs::read_dir(&parent).unwrap().flatten().map(|e| e.path()).collect();
    assert_eq!(folders, [PathBuf::from(&first.dir)]);
    assert_eq!(bundle_files(Path::new(&first.dir)), before);
    assert!(!walk(&parent).iter().any(|p| p.to_string_lossy().ends_with(".partial")));
    std::fs::remove_dir_all(&root).ok();
}

/// Base name and (2)..(1000) taken: an error naming the folder, nothing made. `gazeplotter` a file: an error at once.
#[test]
fn export_stops_when_folder_names_run_out() {
    let root = temp_dir("study-bundle-names-out");
    let a = analysed_as(&root, "a", "P1");
    let exports = root.join("exports");
    let parent = exports.join(GAZEPLOTTER_EXPORT_DIR);
    let config = OfflineFixationConfig::default();
    let when = at();
    std::fs::create_dir_all(parent.join(base_name(when))).unwrap();
    for n in 2..=1000 {
        std::fs::create_dir(parent.join(format!("{} ({n})", base_name(when)))).unwrap();
    }
    let err = super::study_export::export_at(std::slice::from_ref(&a), &[], Some("study"), &exports, when, &|_| Some(config.clone()), &|_| {}).unwrap_err();
    assert!(err.contains(&base_name(when)), "{err}");
    assert_eq!(std::fs::read_dir(&parent).unwrap().count(), 1000);
    assert!(walk(&parent).iter().all(|p| p.is_dir()), "no file written");

    std::fs::remove_dir_all(&exports).unwrap();
    std::fs::create_dir_all(&exports).unwrap();
    std::fs::write(&parent, "a file where the folder goes").unwrap();
    let err = super::study_export::export_at(std::slice::from_ref(&a), &[], Some("study"), &exports, when, &|_| Some(config.clone()), &|_| {}).unwrap_err();
    assert!(err.contains("could not be created") && !err.contains("(2)"), "{err}");
    assert_eq!(walk(&exports), std::slice::from_ref(&parent));

    // Parent exists but refuses new entries: the first create_dir error ends the search.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::remove_file(&parent).unwrap();
        std::fs::create_dir(&parent).unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o555)).unwrap();
        // Root ignores the mode; nothing to pin then.
        if std::fs::create_dir(parent.join("probe")).is_err() {
            let err = super::study_export::export_at(&[a], &[], Some("study"), &exports, when, &|_| Some(config.clone()), &|_| {}).unwrap_err();
            assert!(err.contains(&base_name(when)) && !err.contains("taken"), "{err}");
        }
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::remove_dir_all(&root).ok();
}

/// The manifest write fails after both csv files are renamed into place: an error, and the new folder is gone with them.
#[test]
fn a_failed_study_bundle_leaves_no_partial_samples_file() {
    let root = temp_dir("study-bundle-fail-late");
    let a = analysed_as(&root, "a", "P");
    let b = analysed_as(&root, "b", "P");
    let exports = root.join("exports");
    let config = OfflineFixationConfig::default();
    let calls = std::cell::Cell::new(0);
    // Asked for `b`: `a` has opened the folder, so a directory where the manifest goes fails its write.
    let config_for = |_: &Path| {
        calls.set(calls.get() + 1);
        if calls.get() == 2 {
            let dest = std::fs::read_dir(exports.join(GAZEPLOTTER_EXPORT_DIR)).unwrap().next().unwrap().unwrap().path();
            std::fs::create_dir(dest.join(GAZEPLOTTER_MANIFEST)).unwrap();
        }
        Some(config.clone())
    };
    let err = export_study_for_gazeplotter(&[a, b], &[], Some("study"), &exports, &config_for, &|_| {}).unwrap_err();
    assert_eq!(calls.get(), 2);
    assert!(err.contains(GAZEPLOTTER_MANIFEST), "{err}");
    let left = walk(&exports.join(GAZEPLOTTER_EXPORT_DIR));
    assert!(left.is_empty(), "{left:?}");
    std::fs::remove_dir_all(&root).ok();
}

/// The bundle folder cannot be made: an error, and no samples file anywhere under the exports folder.
#[test]
fn a_study_bundle_whose_folder_cannot_be_made_writes_no_samples_file() {
    let root = temp_dir("study-bundle-fail");
    let a = analysed_as(&root, "a", "P");
    let exports = root.join("exports");
    std::fs::create_dir_all(&exports).unwrap();
    std::fs::write(exports.join(GAZEPLOTTER_EXPORT_DIR), "a file where the folder goes").unwrap();
    let config = OfflineFixationConfig::default();
    let err = export_study_for_gazeplotter(&[a], &[], Some("study"), &exports, &|_| Some(config.clone()), &|_| {}).unwrap_err();
    assert!(err.contains("could not be created"), "{err}");
    let found: Vec<_> = walk(&exports).into_iter().filter(|p| p.to_string_lossy().contains(FIXATION_SAMPLES_CSV)).collect();
    assert!(found.is_empty(), "{found:?}");
    std::fs::remove_dir_all(&root).ok();
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        }
        out.push(p);
    }
    out
}

/// A recording whose fixations report lists another device count than its manifest is left out before any row of it is joined; alone, nothing is exported.
#[test]
fn study_bundle_leaves_out_device_mismatch() {
    let root = temp_dir("study-bundle-device-mismatch");
    let a = analysed_as(&root, "a", "P01");
    let b = analysed_as(&root, "b", "P02");
    edit_manifest(&b, |m| {
        let first = m["devices"][0].clone();
        m["devices"].as_array_mut().unwrap().push(first);
    });
    // Current fixations, then a manifest that no longer parses.
    let c = analysed_as(&root, "c", "P03");
    std::fs::write(c.join("manifest.json"), "{").unwrap();
    let (alone, _) = export(std::slice::from_ref(&a), &root);
    let theirs: Vec<String> = [&b, &c].iter().flat_map(|d| fixation_keys(&read_recs(d, FIXATIONS_CSV))).map(|(p, _)| p).collect();
    assert!(theirs.iter().any(|p| p.contains("P02")) && theirs.iter().any(|p| p.contains("P03")), "{theirs:?}");
    let (summary, dir) = export(&[a.clone(), b.clone(), c.clone()], &root);
    assert_eq!((summary.recordings, summary.rows), (1, alone.rows), "{summary:?}");
    assert_eq!(summary.left_out.len(), 2, "{summary:?}");
    assert!(summary.left_out[0].reason.contains("list different devices; analyse it again"), "{summary:?}");
    assert_eq!(summary.left_out[1].path, c.display().to_string());
    assert!(summary.left_out[1].reason.starts_with("this recording's manifest.json is not valid JSON ("), "{summary:?}");
    for file in [FIXATIONS_CSV, FIXATION_SAMPLES_CSV] {
        let recs = read_recs(&dir, file);
        let header = &recs[0];
        let col = header.iter().position(|h| h == "participant").unwrap();
        assert!(recs[1..].iter().all(|r| !theirs.contains(&r[col])), "{file} holds a row of the left-out recording");
    }
    let made = || std::fs::read_dir(root.join("exports")).unwrap().count();
    let before = made();
    let config = OfflineFixationConfig::default();
    let refused = export_study_for_gazeplotter(std::slice::from_ref(&b), &[], Some("study"), &root.join("exports"), &|_| Some(config.clone()), &|_| {}).unwrap_err();
    assert!(refused.starts_with("Nothing to export"), "{refused}");
    assert_eq!(made(), before, "no bundle folder");
    std::fs::remove_dir_all(&root).ok();
}

/// A manifest device without a numeric id is left out (never joined with null quality); the other recording's participants carry their own device's quality.
#[test]
fn study_bundle_leaves_out_a_recording_whose_device_has_no_id() {
    let root = temp_dir("study-bundle-device-no-id");
    let bare = analysed(&root, "bare");
    edit_manifest(&bare, |m| {
        m["devices"][0].as_object_mut().unwrap().remove("device_id");
    });
    let pair = analysed_with(&root, "pair", write_lossy_pair);
    let summary = bundle(&[bare.clone(), pair.clone()], &root, Some("study")).unwrap();
    assert_eq!(summary.left_out.len(), 1, "{summary:?}");
    assert_eq!(summary.left_out[0].path, bare.display().to_string());
    assert!(summary.left_out[0].reason.starts_with("its recording cannot be read: manifest.json"), "{summary:?}");
    let dir = PathBuf::from(&summary.dir);
    for file in [FIXATIONS_CSV, FIXATION_SAMPLES_CSV, gazedeck_analysis::export::SAMPLE_CSV_FILE] {
        let recs = read_recs(&dir, file);
        if let Some(c) = recs[0].iter().position(|h| h == "recording") {
            assert!(recs[1..].iter().all(|r| r[c] != "bare"), "{file} holds a row of the left-out recording");
        }
    }
    // Both recordings may name the same participants: rows are counted against pair's own files.
    for file in [FIXATIONS_CSV, FIXATION_SAMPLES_CSV] {
        assert_eq!(read_recs(&dir, file).len(), read_recs(&pair, file).len(), "{file}: only pair's rows");
    }
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    let recordings = manifest["recordings"].as_array().unwrap();
    assert_eq!(recordings.len(), 1);
    let participants = recordings[0]["participants"].as_array().unwrap();
    assert_eq!(participants.len(), 2);
    for (i, p) in participants.iter().enumerate() {
        assert!(p["quality"].is_object(), "{p}");
        assert_eq!(p["quality"]["device_id"], i + 1, "{p}");
    }
    std::fs::remove_dir_all(&root).ok();
}

/// Turn a [`write_exportable`] folder into a closed Neon + G3 recording (ids 1, 2, labels neon, g3, validation off) where only the G3 lost 30% of gaze to the tracker.
pub(super) fn write_lossy_pair(d: &Path) {
    let (neon, g3) = (d.join("devices").join("cam-1"), d.join("devices").join("cam-2"));
    std::fs::create_dir_all(&g3).unwrap();
    for f in std::fs::read_dir(&neon).unwrap().flatten() {
        std::fs::copy(f.path(), g3.join(f.file_name())).unwrap();
    }
    edit_manifest(d, |m| {
        m["profile"]["validation_enabled"] = false.into();
        let mut second = m["devices"][0].clone();
        second["device_id"] = 2.into();
        second["directory"] = "cam-2".into();
        second["device_type"] = serde_json::json!(gazedeck_core::device::DeviceType::TobiiG3);
        second["hardware_id"] = "TG03B-1".into();
        m["devices"][0]["label"] = "neon".into();
        m["devices"][0]["device_type"] = "neon".into();
        second["label"] = "g3".into();
        m["devices"].as_array_mut().unwrap().push(second);
    });
    let ok = device_integrity(true, 0, 0);
    let mut f = footer(&[ok.clone(), ok], true);
    f["devices"][1]["q3_data_loss"] = loss_block(1000, 300, 0, 0);
    std::fs::write(d.join(FOOTER_FILE), f.to_string()).unwrap();
    write_journal(d);
}

/// Export under `root/exports` with study name `study`.
fn bundle(paths: &[PathBuf], root: &Path, study: Option<&str>) -> Result<StudyExportSummary, String> {
    let config = OfflineFixationConfig::default();
    export_study_for_gazeplotter(paths, &[], study, &root.join("exports"), &|_| Some(config.clone()), &|_| {})
}

/// Refused, and no bundle folder remains under `exports/gazeplotter`.
fn refused_leaving_nothing(paths: &[PathBuf], root: &Path) -> String {
    let err = bundle(paths, root, Some("study")).unwrap_err();
    let parent = root.join("exports").join(GAZEPLOTTER_EXPORT_DIR);
    assert_eq!(std::fs::read_dir(&parent).map_or(0, Iterator::count), 0, "no bundle folder after: {err}");
    err
}

/// Every device's first surface renamed "Surface 1" and passed to `edit`.
fn surface_1(m: &mut Value, edit: impl Fn(usize, &mut Value)) {
    for (k, d) in m["devices"].as_array_mut().unwrap().iter_mut().enumerate() {
        let s = &mut d["surfaces"][0];
        s["name"] = "Surface 1".into();
        edit(k, s);
    }
}

fn profile(id: Option<&str>, name: &str) -> impl Fn(&Path) {
    let (id, name) = (id.map(String::from), name.to_string());
    move |d: &Path| edit_manifest(d, |m| m["profile"] = serde_json::json!({ "id": id, "name": name, "validation_enabled": true }))
}

#[test]
fn study_bundle_refuses_two_sizes_under_one_surface_name() {
    let root = temp_dir("study-bundle-two-sizes");
    let a = analysed_with(&root, "a", |d| edit_manifest(d, |m| surface_1(m, |_, _| {})));
    let b = analysed_with(&root, "b", |d| edit_manifest(d, |m| surface_1(m, |_, s| s["width_mm"] = 300.0.into())));
    let err = refused_leaving_nothing(&[a, b], &root);
    assert!(err.contains("surface \"Surface 1\" is 345 x 188.4 mm in a but 300 x 188.4 mm in b"), "{err}");
    std::fs::remove_dir_all(&root).ok();
}

/// A two-wearer recording whose second device alone holds another size is refused too.
#[test]
fn study_bundle_compares_every_wearers_surfaces() {
    let root = temp_dir("study-bundle-second-wearer");
    let pair = |d: &Path| {
        write_lossy_pair(d);
        edit_manifest(d, |m| surface_1(m, |_, _| {}));
    };
    let a = analysed_with(&root, "a", pair);
    let b = analysed_with(&root, "b", |d| {
        pair(d);
        edit_manifest(d, |m| surface_1(m, |k, s| if k == 1 { s["height_mm"] = 200.0.into() }));
    });
    let err = refused_leaving_nothing(&[a, b], &root);
    assert!(err.contains("is 345 x 188.4 mm in a but 345 x 200 mm in b"), "{err}");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn study_bundle_refuses_one_surface_name_with_different_tags() {
    let root = temp_dir("study-bundle-two-tag-sets");
    let a = analysed_with(&root, "a", |d| edit_manifest(d, |m| surface_1(m, |_, _| {})));
    let b = analysed_with(&root, "b", |d| edit_manifest(d, |m| surface_1(m, |_, s| s["tag_layouts"][1]["corners_mm"][0][0] = 301.0.into())));
    let err = refused_leaving_nothing(&[a, b], &root);
    assert_eq!(err, "Not one study: surface \"Surface 1\" has different tags in a and b. Export them separately.");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn study_bundle_refuses_two_profiles() {
    let root = temp_dir("study-bundle-two-profiles");
    let a = analysed_with(&root, "a", profile(Some("a"), "Pilot"));
    let b = analysed_with(&root, "b", profile(Some("b"), "Main"));
    let err = refused_leaving_nothing(&[a.clone(), b], &root);
    assert!(err.starts_with("Not one study: a ran profile \"Pilot\" and b ran profile \"Main\""), "{err}");
    assert!(err.ends_with("Export each profile's recordings separately."), "{err}");
    // Left out (no fixations), so never weighed against the included one.
    let c = root.join("c");
    write_exportable(&c);
    profile(Some("b"), "Main")(&c);
    let summary = bundle(&[a, c], &root, None).unwrap();
    assert_eq!((summary.recordings, summary.left_out.len()), (1, 1), "{summary:?}");
    std::fs::remove_dir_all(&root).ok();
}

/// A duplicated profile is another study even with every surface equal; the sentence says what differs.
#[test]
fn study_bundle_refuses_a_duplicated_profile_with_the_same_surfaces() {
    let root = temp_dir("study-bundle-duplicated-profile");
    let a = analysed_with(&root, "a", profile(Some("a"), "Main"));
    let b = analysed_with(&root, "b", profile(Some("b"), "Main"));
    let err = refused_leaving_nothing(&[a, b], &root);
    assert!(err.contains("a ran profile \"Main\" and b ran profile \"Main\" (another profile with the same name): the same surfaces, but another profile."), "{err}");
    assert!(err.contains("duplicated or edited copy is another"), "{err}");
    std::fs::remove_dir_all(&root).ok();
}

/// No profile id: the name is the only label, so two names are two studies.
#[test]
fn study_bundle_without_profile_ids_compares_profile_names() {
    let root = temp_dir("study-bundle-no-profile-ids");
    let a = analysed_with(&root, "a", profile(None, "Pilot"));
    let b = analysed_with(&root, "b", profile(None, "Main"));
    let err = refused_leaving_nothing(&[a.clone(), b], &root);
    assert!(err.starts_with("Not one study: a ran profile \"Pilot\" and b ran profile \"Main\""), "{err}");
    let same = analysed_with(&root, "same", profile(None, "Pilot"));
    assert_eq!(bundle(&[a, same], &root, None).unwrap().recordings, 2);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn study_bundle_is_named_after_its_profile() {
    let root = temp_dir("study-bundle-profile-name");
    let a = analysed(&root, "a");
    let folder_and_study = |s: &StudyExportSummary| {
        let dir = PathBuf::from(&s.dir);
        let json: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
        (dir.file_name().unwrap().to_string_lossy().into_owned(), json["study"].as_str().unwrap().to_string())
    };
    let (folder, study) = folder_and_study(&bundle(std::slice::from_ref(&a), &root, None).unwrap());
    assert!(folder.starts_with("Study "), "{folder}");
    assert_eq!(study, "Study");
    let (folder, study) = folder_and_study(&bundle(std::slice::from_ref(&a), &root, Some("X")).unwrap());
    assert!(folder.starts_with("X "), "{folder}");
    assert_eq!(study, "X");
    edit_manifest(&a, |m| m["profile"]["name"] = Value::Null);
    let (folder, study) = folder_and_study(&bundle(&[a], &root, None).unwrap());
    assert!(folder.starts_with("study "), "no profile name: {folder}");
    assert_eq!(study, "study");
    std::fs::remove_dir_all(&root).ok();
}

/// `write_lossy_pair` with every device's first surface named "Surface 1".
fn pair_with_surface_1(d: &Path) {
    write_lossy_pair(d);
    edit_manifest(d, |m| surface_1(m, |_, _| {}));
}

/// The first included recording's own devices are weighed against each other, in either order.
#[test]
fn study_bundle_refuses_two_sizes_within_its_first_recording() {
    let root = temp_dir("study-bundle-first-recording");
    let a = analysed_with(&root, "a", |d| {
        pair_with_surface_1(d);
        edit_manifest(d, |m| surface_1(m, |k, s| if k == 1 { s["height_mm"] = 200.0.into() }));
    });
    let err = refused_leaving_nothing(std::slice::from_ref(&a), &root);
    assert_eq!(err, "Not one study: surface \"Surface 1\" is 345 x 188.4 mm on one device of a but 345 x 200 mm on another, so areas of interest in mm would land on different content. Export them separately.");
    let b = analysed_with(&root, "b", pair_with_surface_1);
    let err = refused_leaving_nothing(&[a.clone(), b.clone()], &root);
    assert!(err.contains("is 345 x 188.4 mm on one device of a but 345 x 200 mm on another"), "{err}");
    let err = refused_leaving_nothing(&[b, a], &root);
    assert!(err.contains("is 345 x 188.4 mm in b but 345 x 200 mm in a"), "{err}");
    std::fs::remove_dir_all(&root).ok();
}

/// Two folders named `a` under different parents are two recordings, never two devices of one.
#[test]
fn study_bundle_tells_recordings_apart_by_path_not_folder_name() {
    let root = temp_dir("study-bundle-same-folder-name");
    let a = analysed_with(&root.join("x"), "a", |d| edit_manifest(d, |m| surface_1(m, |_, _| {})));
    let other = analysed_with(&root.join("y"), "a", |d| edit_manifest(d, |m| surface_1(m, |_, s| s["height_mm"] = 200.0.into())));
    let err = refused_leaving_nothing(&[a, other], &root);
    assert!(err.contains("is 345 x 188.4 mm in a but 345 x 200 mm in a"), "{err}");
    assert!(!err.contains("on one device of"), "{err}");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn study_bundle_reads_integer_and_decimal_mm_as_one_size() {
    let root = temp_dir("study-bundle-integer-mm");
    let a = analysed_with(&root, "a", |d| edit_manifest(d, |m| surface_1(m, |_, s| s["width_mm"] = 345.into())));
    let b = analysed_with(&root, "b", |d| edit_manifest(d, |m| surface_1(m, |_, s| s["width_mm"] = 345.0.into())));
    assert_eq!(bundle(&[a, b], &root, None).unwrap().recordings, 2);
    std::fs::remove_dir_all(&root).ok();
}

/// Every device's surfaces plus a copy of the first named "Extra".
fn extra_surface(d: &Path) {
    edit_manifest(d, |m| {
        for dev in m["devices"].as_array_mut().unwrap() {
            let mut extra = dev["surfaces"][0].clone();
            extra["name"] = "Extra".into();
            dev["surfaces"].as_array_mut().unwrap().push(extra);
        }
    });
}

/// "The same surfaces" only when the two named recordings hold the same surface names.
#[test]
fn study_bundle_names_shared_surfaces_when_sets_differ() {
    let root = temp_dir("study-bundle-shared-surfaces");
    let a = analysed_with(&root, "a", profile(Some("a"), "Main"));
    let b = analysed_with(&root, "b", |d| {
        profile(Some("b"), "Main")(d);
        extra_surface(d);
    });
    let err = refused_leaving_nothing(&[a.clone(), b], &root);
    assert!(err.contains(": the surfaces both hold are equal, but another profile."), "{err}");
    assert!(!err.contains("the same surfaces"), "{err}");
    // a {S}, a2 {S, Extra} same profile, c {S} another: a and c hold the same names.
    let a2 = analysed_with(&root, "a2", |d| {
        profile(Some("a"), "Main")(d);
        extra_surface(d);
    });
    let c = analysed_with(&root, "c", profile(Some("c"), "Other"));
    let err = refused_leaving_nothing(&[a.clone(), a2.clone(), c], &root);
    assert!(err.contains("a ran profile \"Main\" and c ran profile \"Other\": the same surfaces, but another profile."), "{err}");
    let c2 = analysed_with(&root, "c2", |d| {
        profile(Some("c"), "Other")(d);
        extra_surface(d);
    });
    let err = refused_leaving_nothing(&[a, a2, c2], &root);
    assert!(err.contains("c2 ran profile \"Other\": the surfaces both hold are equal, but another profile."), "{err}");
    std::fs::remove_dir_all(&root).ok();
}

/// A device whose surfaces do not parse leaves its recording out before it can seed the study.
#[test]
fn study_bundle_leaves_out_a_recording_whose_surfaces_cannot_be_read() {
    let root = temp_dir("study-bundle-unreadable-surfaces");
    let a = analysed_with(&root, "a", |d| {
        pair_with_surface_1(d);
        profile(Some("a"), "Main")(d);
    });
    type Breaking = fn(&mut Value);
    let breakings: [(&str, Breaking); 2] = [
        ("string width", |m| m["devices"][1]["surfaces"][0]["width_mm"] = "345".into()),
        ("null surfaces", |m| m["devices"][1]["surfaces"] = Value::Null),
    ];
    for (what, breaking) in breakings {
        let b = analysed_with(&root, &format!("b {what}"), |d| {
            pair_with_surface_1(d);
            profile(Some("b"), "Other")(d);
        });
        edit_manifest(&b, breaking);
        for paths in [[a.clone(), b.clone()], [b.clone(), a.clone()]] {
            let summary = bundle(&paths, &root, None).unwrap_or_else(|e| panic!("{what}: {e}"));
            let dir = PathBuf::from(&summary.dir);
            assert!(dir.file_name().unwrap().to_string_lossy().starts_with("Main "), "{what}: {}", summary.dir);
            let json: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
            assert_eq!(json["recordings"].as_array().unwrap().len(), 1, "{what}");
            assert_eq!(json["left_out"], serde_json::json!([{ "folder": format!("b {what}"), "reason": "its manifest cannot be read" }]), "{what}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
    std::fs::remove_dir_all(&root).ok();
}

/// A recording analysed by an older build, read as another format after its report was written.
pub(super) fn in_other_format(dir: &Path, version: Option<&str>) {
    super::format_gate_tests::set_version(dir, version);
}

/// Any refused format (other version, no key, not a version): left out with the format sentence, never joined.
#[test]
fn study_bundle_leaves_out_a_recording_in_another_format() {
    for version in [Some("3.16"), None, Some("x")] {
        let root = temp_dir("study-bundle-format");
        let a = analysed_as(&root, "a", "P01");
        let b = analysed_as(&root, "b", "P02");
        let c = analysed_as(&root, "c", "P03");
        in_other_format(&b, version);
        let config = OfflineFixationConfig::default();
        assert!(super::fixations::read_fixations_status(&b, Some(&config)).unwrap().unwrap().current, "report current: the format alone leaves it out");
        let (summary, dir) = export(&[a, b.clone(), c], &root);

        assert_eq!(summary.recordings, 2, "{version:?}");
        assert_eq!(summary.left_out.len(), 1, "{version:?}");
        assert_eq!(summary.left_out[0].path, b.display().to_string());
        let reason = &summary.left_out[0].reason;
        assert!(reason.starts_with("this recording"), "the listing's sentence, lowercased: {reason}");
        assert!(!reason.ends_with('.'), "GUI appends the full stop: {reason}");
        assert_eq!(reason.matches("this build").count(), 1, "{reason}");
        assert!(reason.matches("does not read it").count() <= 1, "{reason}");
        match version {
            Some("3.16") => assert!(reason.contains("reads only format") && reason.contains("3.16"), "{reason}"),
            None => assert!(reason.contains("schema_version"), "{reason}"),
            Some(v) => assert!(reason.contains(&format!("\"{v}\"")), "{reason}"),
        }
        for name in [FIXATIONS_CSV, FIXATION_SAMPLES_CSV] {
            let recs = read_recs(&dir, name);
            let p = col(&recs, "participant");
            assert!(recs[1..].iter().all(|r| r[p] != "P02"), "{name} holds no P02 row");
            assert!(recs[1..].iter().any(|r| r[p] == "P01") && recs[1..].iter().any(|r| r[p] == "P03"), "{name}");
        }
        let manifest: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
        assert!(!manifest["recordings"].to_string().contains("P02"), "{}", manifest["recordings"]);
        std::fs::remove_dir_all(&root).ok();
    }
}

/// A recording of the format before the live surface rule changed: left out naming 7.1, so gaze.csv never pools two rules.
#[test]
fn study_bundle_leaves_out_a_recording_of_another_format() {
    let root = temp_dir("study-bundle-format-prev");
    let a = analysed_as(&root, "a", "P01");
    let b = analysed_as(&root, "b", "P02");
    in_other_format(&b, Some("7.1"));
    let (summary, _) = export(&[a, b], &root);
    assert_eq!(summary.recordings, 1);
    assert_eq!(summary.left_out.len(), 1);
    assert!(Path::new(&summary.left_out[0].path).ends_with("b"), "{}", summary.left_out[0].path);
    let reason = &summary.left_out[0].reason;
    assert!(reason.contains("format 7.1 and this build reads only format"), "{reason}");
    std::fs::remove_dir_all(&root).ok();
}

/// Each `recordings[]` entry names the build that delivered its gaze rows, verbatim; null when the manifest has none.
#[test]
fn study_bundle_recordings_carry_their_build_commit() {
    let root = temp_dir("study-bundle-build");
    let a = analysed_as(&root, "a", "P01");
    let b = analysed_as(&root, "b", "P02");
    edit_manifest(&a, |m| m["software"] = serde_json::json!({ "build_commit": "abc1234" }));
    edit_manifest(&b, |m| m["software"] = serde_json::json!({ "build_commit": null }));
    let (summary, dir) = export(&[a, b], &root);
    assert_eq!(summary.recordings, 2, "{:?}", summary.left_out);
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(GAZEPLOTTER_MANIFEST)).unwrap()).unwrap();
    let commits: Vec<(&str, &Value)> = manifest["recordings"].as_array().unwrap().iter().map(|r| (r["folder"].as_str().unwrap(), &r["build_commit"])).collect();
    assert_eq!(commits, [("a", &Value::from("abc1234")), ("b", &Value::Null)]);
    assert!(manifest["recordings"][1].as_object().unwrap().contains_key("build_commit"), "null is written, not dropped");
    std::fs::remove_dir_all(&root).ok();
}

/// Outdated report in a refused format: the format reason, never advice to analyse it again (the build refuses that).
#[test]
fn study_bundle_never_asks_to_analyse_a_recording_in_another_format() {
    let root = temp_dir("study-bundle-format-outdated");
    let a = analysed_as(&root, "a", "P01");
    let b = analysed_as(&root, "b", "P02");
    let path = b.join(gazedeck_analysis::FIXATIONS_REPORT);
    let mut report: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    report["analysis_revision"] = (gazedeck_analysis::provenance::FIXATIONS_REVISION - 1).into();
    std::fs::write(&path, report.to_string()).unwrap();
    in_other_format(&b, Some("3.16"));
    let config = OfflineFixationConfig::default();
    let status = super::fixations::read_fixations_status(&b, Some(&config)).unwrap().unwrap();
    assert!(!status.current);
    assert_eq!(status.outdated_causes, [super::OutdatedCause::Rules], "outdated by rules alone, not by the config");
    let (summary, _) = export(&[a, b.clone()], &root);

    assert_eq!(summary.recordings, 1);
    assert_eq!(summary.left_out.len(), 1);
    let reason = &summary.left_out[0].reason;
    assert!(reason.contains("reads only format") && !reason.contains("does not read it"), "{reason}");
    assert!(!reason.contains("analyse it again") && !reason.contains("outdated"), "{reason}");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn study_bundle_of_only_other_format_recordings_is_refused() {
    let root = temp_dir("study-bundle-format-only");
    let b = analysed_as(&root, "b", "P02");
    in_other_format(&b, Some("3.16"));
    let err = refused_leaving_nothing(&[b], &root);
    assert!(err.contains("reads only format"), "{err}");
    std::fs::remove_dir_all(&root).ok();
}
