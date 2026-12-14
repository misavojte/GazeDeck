//! Offline fixations over a finished recording: `compute_fixations`, its status and the detail the client opens.

use std::path::{Path, PathBuf};
use serde::Serialize;
use gazedeck_analysis::fixations::OfflineFixationConfig;

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct FixationsRunSummary {
    /// CLI `analyse` key `csv`.
    #[serde(rename = "csv")]
    pub csv_path: String,
    /// `fixation_samples.csv` the run wrote: each Fixation row's samples on its surface.
    pub samples_csv: String,
    pub report_path: String,
    pub n_rows: usize,
    pub n_fixations: usize,
    /// Fixations inside their surface (majority of samples within its extent); `None` when an extent is unknown.
    pub n_fixations_inside: Option<usize>,
    pub stimuli: Vec<String>,
    pub is_reference: bool,
    pub analysis_revision: u32,
    pub build_commit: Option<&'static str>,
    /// Rules revision of the outputs set aside as `fixations.rev<N>.csv` etc.: earlier outputs set aside by this run, or by an earlier run killed after its renames and before its report; `None`: nothing set aside (first run, or same rules: overwritten, regenerable).
    pub set_aside_revision: Option<u32>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct FixationsStatus {
    pub generated_at: String,
    pub n_fixations: usize,
    /// As in [`FixationsRunSummary`]; `None` also for a report without it.
    pub n_fixations_inside: Option<usize>,
    pub stimuli: Vec<String>,
    pub is_reference: bool,
    /// Report thresholds match the saved ones; `true` while the saved ones are unknown
    /// (settings.json unreadable), so no "config" cause invites a refused run.
    pub config_matches_current: bool,
    /// This build's rules wrote it (`provenance::rules_current`, revision at least `FIXATIONS_REVISION`).
    pub rules_match_current: bool,
    /// Rules and settings both match: the one answer a client shows.
    pub current: bool,
    /// Display order `rules`, `settings`, `files`; empty when current.
    pub outdated_causes: Vec<super::OutdatedCause>,
    /// `None` in a report without it (provenance is not invented).
    pub analysis_revision: Option<u32>,
    /// `None` when not recorded.
    pub build_commit: Option<String>,
}

/// Write `fixations.csv` (GazePlotter) + `fixations.report.json`.
///
/// # Errors
///
/// Session unreadable, or the task panicked.
pub(crate) async fn compute_fixations(
    path: PathBuf,
    config: OfflineFixationConfig,
) -> Result<FixationsRunSummary, String> {
    let is_reference = config.is_reference();
    let dir = path.clone();
    let summary = tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        assert!(!super::auto_analysis::PANIC_ON.lock().contains(&path), "injected panic");
        gazedeck_analysis::run(&path, &config)
    })
        .await
        .map_err(|e| format!("fixation analysis task panicked: {e}"))?
        .map_err(|e| super::shown_error::shown_error(&dir, &e))?;

    Ok(FixationsRunSummary {
        csv_path: summary.csv_path.display().to_string(),
        samples_csv: summary.samples_csv_path.display().to_string(),
        report_path: summary.report_path.display().to_string(),
        n_rows: summary.n_rows,
        n_fixations: summary.n_fixations,
        n_fixations_inside: summary.n_fixations_inside,
        stimuli: summary.stimuli,
        set_aside_revision: summary.set_aside_revision,
        is_reference,
        analysis_revision: gazedeck_analysis::provenance::FIXATIONS_REVISION,
        build_commit: gazedeck_analysis::provenance::build_commit(),
    })
}

pub(crate) fn read_fixations_status(
    dir: &Path,
    current: Option<&OfflineFixationConfig>,
) -> Result<Option<FixationsStatus>, String> {
    let Some(report) = gazedeck_analysis::fixations::report::Report::read(dir)? else {
        return Ok(None);
    };
    // `config_matches`, not `==`: a reference threshold can lose a ULP through the JSON
    // float parser. `None` = saved thresholds unknown: not judged.
    let config_matches_current = current.is_none_or(|c| report.config_matches(c));
    let rules_match_current = report.rules_match();
    let mut outdated_causes = super::outdated_cause::outdated_causes(rules_match_current, config_matches_current);
    // Judged only under current rules: an older run never wrote the samples file, and its rules cause already says re-run. Missing, a file would keep the recording out of every study bundle while reading current, and auto-analysis would never restore it.
    let outputs = [gazedeck_analysis::FIXATIONS_CSV, gazedeck_analysis::FIXATION_SAMPLES_CSV];
    if rules_match_current && outputs.iter().any(|f| !dir.join(f).is_file()) {
        outdated_causes.push(super::OutdatedCause::Files);
    }
    if gazedeck_analysis::provenance::closed_since(dir, report.recording_unclosed) {
        outdated_causes.push(super::OutdatedCause::Closed);
    }
    Ok(Some(FixationsStatus {
        config_matches_current,
        rules_match_current,
        current: outdated_causes.is_empty(),
        outdated_causes,
        analysis_revision: report.analysis_revision,
        build_commit: report.build_commit,
        // Each device's `Session` only: a `Validation n` result is a slice of it.
        n_fixations: gazedeck_analysis::fixations::whole_session_fixations(&report.results),
        n_fixations_inside: gazedeck_analysis::fixations::whole_session_fixations_inside(&report.results),
        stimuli: gazedeck_analysis::fixations::stimulus_names(&report.results),
        is_reference: report.is_reference,
        generated_at: report.generated_at,
    }))
}
