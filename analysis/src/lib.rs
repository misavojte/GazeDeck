//! What: offline analyses, pure and deterministic over a *finished* recording directory: fixations per stimulus, where the delivery time went, and the gazeMapper export.
//! In: a recording directory (`recording_format` rows, manifest, footer).
//! Out: `fixations.csv` / `delivery.csv` and `*.report.json`; export folders (default `export/` in the recording directory).
//! Records: nothing new into the recording's own files; the reports are the provenance.
//!
//! Fixations re-read a finished session with the row schemas and `capture_to_samples` join of live validation, classify per stimulus with I2MC, and write [`FIXATIONS_CSV`], [`FIXATION_SAMPLES_CSV`] and [`FIXATIONS_REPORT`] into the session root. Areas of interest are edited in GazePlotter: the CSV's `AOI` column stays empty; `fixation_id`, `surface` and the samples file let GazePlotter count each fixation's samples per area.
//!
//! Not here: the live classifier (glassesValidator parity), the validation matcher.

mod analysis_error;
pub mod battery_row;
pub mod delivery;
pub mod export;
pub mod fixations;
pub mod provenance;
pub mod recording_quality;
pub mod recorded_session;
pub mod recorded_setup;
pub mod reproject;
mod run;
pub mod validation_episode;
pub mod wall_to_device;

#[cfg(test)]
mod golden;
#[cfg(test)]
mod golden_tests;
#[cfg(test)]
mod format_gate_tests;
#[cfg(test)]
mod recorder_tests;
#[cfg(test)]
mod tests;

pub use analysis_error::AnalysisError;
pub(crate) use run::remove_if_present;
pub use run::{run, RunSummary, FIXATIONS_CSV, FIXATIONS_REPORT, FIXATION_SAMPLES_CSV};
