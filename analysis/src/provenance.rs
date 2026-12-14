//! Which rules and which build wrote an offline report.
//!
//! `schema_version` is the file's shape; `analysis_revision` is which rules produced its numbers. They move apart: a new key need not move a number, a rule change (inside margin, gate) need not add a key. Staleness reads the revision, never the schema; a report without one is outdated. A schema above this build's is refused, never parsed or replaced ([`read_report`], [`refuse_newer`]).
//!
//! The build's commit (`build_commit`, `BuildCommitSource`) lives in `recording_format::build_commit` because the manifest records it too; re-exported here.

pub use gazedeck_core::recording_format::{build_commit, build_commit_source, commit_for, BuildCommitSource};

use std::path::Path;

use serde::de::DeserializeOwned;

use super::AnalysisError;

/// The fixation rules' revision, in `fixations.report.json`.
///
/// Bump on any change that moves a number or row in `fixations.csv` or `fixations.report.json` for the same recording and settings (classifier, re-projection, stimulus slicing, inside rule). The golden tests (`analysis::golden`) fail on an unbumped change.
pub const FIXATIONS_REVISION: u32 = 1;

/// The export's revision, `analysis_revision` in each device folder's `gazedeck_export.json`.
///
/// Bump on any change to a data file's columns, rows or values for the same recording (`gaze.csv`, `gazeData.tsv`, `frameTimestamps.tsv`, plane files, `coding.tsv`, `notes.csv`, `recording_info.json`, the numbers in `gazedeck_export.json`). Sidecar prose (`not_contained`, steps, warnings, notes, reasons) and the `quality` verdict snapshot are not a rule change. Inputs shared with fixations move export rows too (`reproject::scene_lag_in_force_at`, `ReprojectGates`, `WallToDevice`, the app's nod episodes): check a `FIXATIONS_REVISION` bump there against this. `the_export_data_files_move_with_the_export_revision` fails on an unbumped data change.
pub const EXPORT_REVISION: u32 = 1;

/// The latency rules' revision, in `delivery.report.json`.
///
/// Bump on any change that moves a number there for the same recording (percentiles, offset source, anchor and no-projection splits, which flags fire). A wording change of `definitions` or a flag is not a rule change.
pub const DELIVERY_REVISION: u32 = 1;

/// Whether a report's rules are this build's: its revision is at least `current`; none is outdated. A higher revision (newer build) reads current, never an error.
#[must_use]
pub fn rules_current(revision: Option<u32>, current: u32) -> bool {
    revision.is_some_and(|r| r >= current)
}

/// Whether a report computed without `footer.json` (`unclosed_when_analysed`) now has one: it read a recording still written or cut, now closed. Exists, not readable: the rule `RecordedSession::open` samples by, so a torn footer never reads closed on one side only.
#[must_use]
pub fn closed_since(dir: &Path, unclosed_when_analysed: bool) -> bool {
    unclosed_when_analysed && dir.join(gazedeck_core::recording_format::FOOTER_FILE).exists()
}

/// A report's `schema_version` and rules revision, read before its typed parse.
#[derive(serde::Deserialize)]
struct Header {
    schema_version: u32,
    analysis_revision: Option<u32>,
}

/// [`AnalysisError::NewerReport`] when `bytes`' schema is above `reader_schema`; [`AnalysisError::Json`] when it states none.
fn check_schema(path: &Path, bytes: &[u8], reader_schema: u32) -> Result<(), AnalysisError> {
    let header: Header =
        serde_json::from_slice(bytes).map_err(|e| AnalysisError::Json { path: path.to_path_buf(), source: e })?;
    if header.schema_version > reader_schema {
        return Err(AnalysisError::NewerReport { path: path.to_path_buf(), schema: header.schema_version, reader: reader_schema });
    }
    Ok(())
}

/// The report at `path`, `None` if absent. Schema checked before the typed parse: a newer one (renamed or removed key) is [`AnalysisError::NewerReport`], never a field error. A newer revision at a schema this build reads reads current ([`rules_current`]).
pub(crate) fn read_report<T: DeserializeOwned>(path: &Path, reader_schema: u32) -> Result<Option<T>, AnalysisError> {
    if !path.exists() {
        return Ok(None);
    }
    let bytes = std::fs::read(path).map_err(|e| AnalysisError::Io { path: path.to_path_buf(), source: e })?;
    check_schema(path, &bytes, reader_schema)?;
    serde_json::from_slice(&bytes).map(Some).map_err(|e| AnalysisError::Json { path: path.to_path_buf(), source: e })
}

/// Refuse to replace a report a newer build wrote. Absent, unreadable or corrupt is replaced: recompute repairs it.
pub(crate) fn refuse_newer(path: &Path, reader_schema: u32) -> Result<(), AnalysisError> {
    match std::fs::read(path).map(|bytes| check_schema(path, &bytes, reader_schema)) {
        Ok(Err(e @ AnalysisError::NewerReport { .. })) => Err(e),
        _ => Ok(()),
    }
}

/// Delete the report before its rewrite, refused for a newer build's ([`refuse_newer`] right before the delete: one synced in mid-compute is kept). Window left: this check to the run's final report write, covering both csv writes (long on a big session), not ms; no lock on a synced folder.
pub(crate) fn remove_unless_newer(path: &Path, reader_schema: u32) -> Result<(), AnalysisError> {
    refuse_newer(path, reader_schema)?;
    super::remove_if_present(path)
}

/// Before a rewrite: under other rules (revision differs, lower or higher) `outputs` renamed to [`aside_name`], `Some(revision)`; under this build's rules the report removed, `None` (settings rerun: regenerable). [`refuse_newer`] first. Corrupt report: removed, `None` (recompute repairs it).
/// Lower revision: report kept at the main name until the new outputs are written, then [`set_aside_report`]; a run killed or failed before reads as old rules, and the next run completes the set-aside. Higher revision: report renamed now, as at the main name it reads current beside the new outputs; absent report, the highest `*.rev<N>` report above `current` is named ([`newer_aside`]).
/// Killed or failed between [`set_aside_report`] and the new report write: absent report, lower rev trio complete, `None`: unreported, files kept.
pub(crate) fn set_aside_or_remove(report: &Path, outputs: &[&Path], reader_schema: u32, current_revision: u32) -> Result<Option<u32>, AnalysisError> {
    refuse_newer(report, reader_schema)?;
    let header = std::fs::read(report).ok().and_then(|bytes| serde_json::from_slice::<Header>(&bytes).ok());
    if let Some(header) = header {
        let revision = header.analysis_revision.unwrap_or(0);
        if revision != current_revision {
            for path in outputs {
                skip_absent(move_aside(path, revision), path)?;
            }
            if revision > current_revision {
                set_aside_report(report, revision)?;
            }
            return Ok(Some(revision));
        }
    }
    let pending = if report.exists() { None } else { newer_aside(report, current_revision) };
    super::remove_if_present(report)?;
    Ok(pending)
}

/// Highest `<stem>.rev<N><rest>` beside `report` with N > `current`: inverse of [`aside_name`]. Only this build sets aside a newer revision with the report renamed first; a lower one beside an absent report is a finished set-aside. Max, not mtime: copies reset mtime.
fn newer_aside(report: &Path, current: u32) -> Option<u32> {
    let name = report.file_name()?.to_string_lossy().into_owned();
    let (stem, rest) = split_stem(&name);
    let prefix = format!("{stem}.rev");
    let dir = report.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| {
            let file = e.ok()?.file_name().to_string_lossy().into_owned();
            let digits = file.strip_prefix(&prefix)?.strip_suffix(rest.as_str())?;
            if !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            digits.parse::<u32>().ok()
        })
        .filter(|n| *n > current)
        .max()
}

/// `report` to its [`aside_name`], right before the new report write.
pub(crate) fn set_aside_report(report: &Path, revision: u32) -> Result<(), AnalysisError> {
    // Absent: another process (CLI `analyse` beside the GUI) set it aside first.
    skip_absent(move_aside(report, revision), report)
}

/// `fixations.csv` -> `fixations.rev20.csv`, `fixations.report.json` -> `fixations.rev20.report.json`: revision after the name's first-dot stem.
#[must_use]
pub(crate) fn aside_name(path: &Path, revision: u32) -> std::path::PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (stem, rest) = split_stem(&name);
    path.with_file_name(format!("{stem}.rev{revision}{rest}"))
}

/// First-dot split: `a.report.json` -> (`a`, `.report.json`).
fn split_stem(name: &str) -> (&str, String) {
    name.split_once('.').map_or((name, String::new()), |(s, r)| (s, format!(".{r}")))
}

/// An existing set-aside file is never replaced: the first of a revision is the one a write-up used; a later one of it (same rules, other settings) that build regenerates.
fn move_aside(path: &Path, revision: u32) -> std::io::Result<()> {
    let target = aside_name(path, revision);
    if target.is_file() {
        return std::fs::remove_file(path);
    }
    std::fs::rename(path, target)
}

/// Absent = already moved; any other failure stops the run before a write, nothing lost.
fn skip_absent(result: std::io::Result<()>, path: &Path) -> Result<(), AnalysisError> {
    match result {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(AnalysisError::Io { path: path.to_path_buf(), source: e }),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Rows {
        schema_version: u32,
        analysis_revision: Option<u32>,
        #[allow(dead_code)]
        n_rows: usize,
    }

    /// Schema read before the typed parse: a newer one with renamed keys is the newer refusal; same schema, newer revision reads current; no schema or truncated is a parse error, never the refusal.
    #[test]
    fn a_newer_schema_report_reads_as_newer_not_as_a_parse_error() {
        let dir = std::env::temp_dir().join(format!("gazedeck-read-report-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("report.json");
        let read = |text: &str| {
            std::fs::write(&path, text).unwrap();
            read_report::<Rows>(&path, 7)
        };
        let newer = read(r#"{"schema_version": 99, "row_count": 3}"#).err().expect("refused");
        assert!(matches!(newer, AnalysisError::NewerReport { schema: 99, reader: 7, .. }), "{newer}");
        assert!(newer.to_string().contains("written by a newer GazeDeck"), "{newer}");
        let same = read(r#"{"schema_version": 7, "analysis_revision": 99, "n_rows": 3}"#).unwrap().expect("present");
        assert!(rules_current(same.analysis_revision, 4), "a newer revision reads current");
        assert_eq!(same.schema_version, 7);
        for corrupt in ["{}", r#"{"schema_version": 7, "n_ro"#] {
            assert!(matches!(read(corrupt), Err(AnalysisError::Json { .. })), "{corrupt}");
        }
        std::fs::remove_file(&path).unwrap();
        assert!(read_report::<Rows>(&path, 7).unwrap().is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn aside_name_puts_the_revision_after_the_stem() {
        let dir = Path::new("s");
        let names = ["fixations.csv", "fixation_samples.csv", "fixations.report.json"].map(|f| aside_name(&dir.join(f), 20));
        assert_eq!(names, ["fixations.rev20.csv", "fixation_samples.rev20.csv", "fixations.rev20.report.json"].map(|f| dir.join(f)));
    }

    #[test]
    fn a_missing_revision_is_outdated_and_a_higher_one_is_current() {
        assert!(!rules_current(None, 1));
        assert!(!rules_current(Some(0), 1));
        assert!(rules_current(Some(1), 1));
        assert!(rules_current(Some(2), 1), "a newer build's report reads current");
    }
}
