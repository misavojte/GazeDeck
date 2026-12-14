//! `run`: every analysis of one recording directory, and its `RunSummary`.

use std::path::{Path, PathBuf};

use crate::{fixations, provenance, recorded_session, AnalysisError};

/// Fixation-event CSV in the session root, GazePlotter "Segmented Duration" (Format 3).
pub const FIXATIONS_CSV: &str = "fixations.csv";
/// Each `Fixation` row's samples on its surface (the N of the inside rule), keyed `participant` + `fixation_id`.
pub const FIXATION_SAMPLES_CSV: &str = "fixation_samples.csv";
/// Classification report written alongside [`FIXATIONS_CSV`].
pub const FIXATIONS_REPORT: &str = "fixations.report.json";

pub struct RunSummary {
    pub csv_path: PathBuf,
    pub samples_csv_path: PathBuf,
    pub report_path: PathBuf,
    pub n_rows: usize,
    pub n_fixations: usize,
    /// Of them, how many are inside their surface; `None` when an extent is unknown.
    pub n_fixations_inside: Option<usize>,
    pub stimuli: Vec<String>,
    /// Rules revision of the outputs set aside as `*.rev<N>.*` ([`provenance::aside_name`]): earlier outputs set aside by this run, or by an earlier run killed after its renames and before its report; `None`: none set aside.
    pub set_aside_revision: Option<u32>,
}

/// A missing file is fine; any other failure names the path.
pub(crate) fn remove_if_present(path: &Path) -> Result<(), AnalysisError> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(AnalysisError::Io { path: path.to_path_buf(), source: e }),
        _ => Ok(()),
    }
}

/// Classify fixations per device per stimulus and write [`FIXATIONS_CSV`], [`FIXATION_SAMPLES_CSV`] + [`FIXATIONS_REPORT`] into `dir`.
pub fn run(dir: &Path, config: &fixations::OfflineFixationConfig) -> Result<RunSummary, AnalysisError> {
    let report_path = dir.join(FIXATIONS_REPORT);
    let schema = fixations::report::REPORT_SCHEMA_VERSION;
    // A newer build's report is never replaced: checked before the classify (a refusal costs one read) and again before the delete (one synced in meanwhile).
    provenance::refuse_newer(&report_path, schema)?;
    let recorded = recorded_session::RecordedSession::open_for_analysis(dir)?;
    let classified = fixations::classify_session(&recorded, config);
    let report = fixations::report::Report::build(&recorded, config, &classified);

    let csv_path = dir.join(FIXATIONS_CSV);
    let samples_csv_path = dir.join(FIXATION_SAMPLES_CSV);
    // Report last: a run killed between the files reads as missing or old, never as current next to a partial csv. Same rules: old report removed first. Other rules: old csv, samples renamed aside (only its build regenerates them); old report renamed aside after both writes (lower revision) or with them (higher: reads current at the main name).
    let set_aside_revision =
        provenance::set_aside_or_remove(&report_path, &[&csv_path, &samples_csv_path], schema, provenance::FIXATIONS_REVISION)?;
    fixations::csv::write_gazeplotter_csv(&csv_path, classified.rows())?;
    fixations::csv::write_fixation_samples_csv(&samples_csv_path, classified.rows())?;
    if let Some(revision) = set_aside_revision {
        provenance::set_aside_report(&report_path, revision)?;
    }

    report.write(&report_path)?;

    Ok(RunSummary {
        n_rows: classified.rows().len(),
        n_fixations: classified.n_fixations(),
        n_fixations_inside: classified.n_fixations_inside(),
        stimuli: fixations::stimulus_names(classified.results()),
        set_aside_revision,
        csv_path,
        samples_csv_path,
        report_path,
    })
}
