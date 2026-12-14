//! Finished recordings: listing and the offline analyses. Path-taking functions are free
//! (no application needed), so a CI job can call them.
//! Out: listings, run summaries, detail DTOs, the gazeMapper export (outside the recording's own files), the GazePlotter study bundle (under the log folder).
//! Records: `fixations.csv` / `delivery.csv` and reports, via `analysis`.

mod auto_analysis;
pub mod delivery;
pub mod export;
pub mod fixations;
pub mod study_export;
pub mod validation;
mod bound;
mod listed_device;
mod listing;
mod mapper_run;
mod outdated_cause;
mod recording_quality;
mod shared_participants;
mod shown_error;
mod study_selection;
#[cfg(test)]
mod auto_analysis_tests;
#[cfg(test)]
mod set_aside_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod fixations_tests;
#[cfg(test)]
mod shown_error_tests;
#[cfg(test)]
mod delivery_tests;
#[cfg(test)]
mod artefact_tests;
#[cfg(test)]
mod format_gate_tests;
#[cfg(test)]
mod export_tests;
#[cfg(test)]
mod mapper_run_tests;
#[cfg(test)]
mod study_export_tests;
#[cfg(test)]
mod study_export_gaze_tests;
#[cfg(test)]
mod study_export_notes_tests;
#[cfg(test)]
mod listing_integrity_tests;
#[cfg(test)]
mod study_selection_tests;
#[cfg(test)]
mod listed_device_tests;
#[cfg(test)]
mod open_folder_tests;
#[cfg(test)]
mod participant_tests;
#[cfg(test)]
mod validation_summary_tests;
#[cfg(test)]
mod recording_quality_tests;
#[cfg(test)]
pub(crate) mod test_recording;
#[cfg(test)]
pub(crate) mod test_csv;
#[cfg(test)]
mod dto_samples;

pub(crate) use auto_analysis::AutoAnalysis;
pub use auto_analysis::{profile_fixations, AnalysedRecording, AnalysisRun, RunFailure, SetAside};
pub use delivery::*;
pub use export::*;
pub use fixations::*;
pub use listed_device::{LastBattery, ListedDevice};
pub use listing::*;
pub use mapper_run::{MapperExportStep, MapperFailure, MapperRunSummary, MapperWarning};
pub use study_export::*;
pub use outdated_cause::OutdatedCause;
pub use bound::RecordedForStart;
pub use recording_quality::{QualityWord, RecordingQuality};
pub use shared_participants::SharedParticipants;
pub use study_selection::{select_study, study_paths, StudySelection};
pub use validation::*;
