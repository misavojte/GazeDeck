//! The outputs the vocabulary check reads, and the `lib.rs` glossary it reads them against.
//!
//! `code_layout` includes this file with `#[path = "support/vocabulary_sources.rs"]`.
//!
//! The sources are what GazeDeck writes, read from the blessed goldens (the golden revision
//! guard forces every output change into one), from the validation artefact fixture (kept current
//! by its round-trip test) and from the two CSV headers and the anchor
//! words that have no golden. Exports in another tool's format (`gaze_table`,
//! `plane_gaze_table`, `calibration_xml`, `coding_table`) are left out: their names belong
//! to glassesTools and gazeMapper. `i2mc_reference.json` is a third-party reference, not ours.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::output_vocabulary::{glossary, Entry, Source};

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// The goldens `gazedeck-analysis` writes and checks (`analysis/tests/fixtures`).
fn analysis_fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../analysis/tests/fixtures")
}

/// Analysis golden files named `prefix*suffix`, sorted.
fn fixture_files(prefix: &str, suffix: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(analysis_fixtures_dir())
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    out.retain(|p| {
        let name = p.file_name().unwrap().to_string_lossy();
        name.starts_with(prefix) && name.ends_with(suffix)
    });
    out.sort();
    out
}

fn fixture_name(p: &Path) -> String {
    let owner = if p.starts_with(analysis_fixtures_dir()) { "analysis/" } else { "" };
    format!("{owner}tests/fixtures/{}", p.file_name().unwrap().to_string_lossy())
}

/// The fields of one CSV line; a quoted field may hold commas.
fn csv_fields(line: &str) -> Vec<String> {
    let mut reader = csv::ReaderBuilder::new().has_headers(false).from_reader(line.as_bytes());
    reader.records().next().map(|r| r.unwrap().iter().map(str::to_string).collect()).unwrap_or_default()
}

/// Every object key in `v`, at any depth.
fn json_keys(v: &serde_json::Value, out: &mut BTreeSet<String>) {
    match v {
        serde_json::Value::Object(m) => {
            for (k, x) in m {
                out.insert(k.clone());
                json_keys(x, out);
            }
        }
        serde_json::Value::Array(a) => a.iter().for_each(|x| json_keys(x, out)),
        _ => {}
    }
}

/// A JSON fixture's keys; none when it is missing or unreadable, which the check reports.
fn json_source(path: &Path) -> Source {
    let mut keys = BTreeSet::new();
    if let Some(v) = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()) {
        json_keys(&v, &mut keys);
    }
    Source { name: fixture_name(path), names: keys.into_iter().collect() }
}

/// Every output the vocabulary check reads.
pub fn output_sources() -> Vec<Source> {
    let mut sources = Vec::new();
    let csvs = fixture_files("fixations_", ".csv");
    if csvs.is_empty() {
        sources.push(Source { name: "analysis/tests/fixtures/fixations_*.csv".into(), names: Vec::new() });
    }
    for path in csvs {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let mut lines = text.lines();
        let header = lines.next().map(csv_fields).unwrap_or_default();
        let column = header.iter().position(|h| h == "eyemovementtype");
        let values: BTreeSet<String> =
            lines.filter_map(|l| column.and_then(|c| csv_fields(l).get(c).cloned())).filter(|v| !v.is_empty()).collect();
        sources.push(Source { name: format!("{} header", fixture_name(&path)), names: header });
        sources.push(Source { name: format!("{} eyemovementtype values", fixture_name(&path)), names: values.into_iter().collect() });
    }
    let reports = fixture_files("fixations_", ".report.json");
    if reports.is_empty() {
        sources.push(Source { name: "analysis/tests/fixtures/fixations_*.report.json".into(), names: Vec::new() });
    }
    sources.extend(reports.iter().map(|p| json_source(p)));
    sources.push(json_source(&analysis_fixtures_dir().join("delivery_report.json")));
    // Current writer's artefact; `the_fixture_artefact_reads_and_rewrites_identically` keeps it current.
    sources.push(json_source(&fixtures_dir().join("validation_artefact.json")));
    for (name, header) in [
        ("analysis::export::SAMPLE_CSV_HEADER", gazedeck_analysis::export::SAMPLE_CSV_HEADER),
        ("analysis::export::BATTERY_CSV_HEADER", gazedeck_analysis::export::BATTERY_CSV_HEADER),
    ] {
        sources.push(Source { name: name.into(), names: header.split(',').map(str::to_string).collect() });
    }
    let delivery_csv = gazedeck_analysis::delivery::render_csv(&[]);
    sources.push(Source {
        name: "analysis::delivery::render_csv header".into(),
        names: delivery_csv.lines().next().unwrap_or_default().split(',').filter(|s| !s.is_empty()).map(str::to_string).collect(),
    });
    // `Anchor::word` over every variant, pinned by `anchor_words_fixture_is_every_anchor_word`
    // in `analysis/export/tests/sample_csv.rs` (the type is private to `analysis::export`).
    let anchors = std::fs::read_to_string(fixtures_dir().join("anchor_words.txt")).unwrap_or_default();
    sources.push(Source {
        name: "tests/fixtures/anchor_words.txt (Anchor::word)".into(),
        names: anchors.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect(),
    });
    sources
}

pub fn lib_glossary(lib_rs: &Path) -> Vec<Entry> {
    let lib = std::fs::read_to_string(lib_rs).unwrap();
    let entries = glossary(&lib);
    assert!(entries.len() >= 20, "the lib.rs glossary parsed to {} entries", entries.len());
    entries
}
