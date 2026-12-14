//! `ClosedRecording`: the folder a stop closed and what its footer.json says about completeness.

use gazedeck_core::recording::RecordingIntegrity;
use serde::Serialize;

/// What [`crate::GazeDeck::end_session`] returns for the recording it closed: folder and footer.json integrity, so both clients say at Stop, while the participant is there, whether the recording is whole.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ClosedRecording {
    /// Written lossily: a folder whose name is not valid UTF-8 closed fine and must not fail the reply to the GUI.
    #[serde(serialize_with = "lossy_path")]
    #[specta(type = String)]
    pub dir: std::path::PathBuf,
    #[serde(flatten)]
    pub integrity: RecordingIntegrity,
    /// What its `validation/` says, read by the listing's own `offline::validation_summary` so the summary and the Sessions row agree. `None` when it holds nothing or the read failed (WARN; the stop stands).
    pub validation: Option<crate::offline::ValidationSummary>,
    /// The listing's verdict for this folder, read by `offline::listed_recording` so Stop and Analyse say one word. `None` when the read failed (WARN; the stop stands).
    pub quality: Option<crate::offline::RecordingQuality>,
    /// `integrity.problems()`, devices named as the listing names them (stop renames `integrity`): one sentence per incomplete part, empty when complete. Filled by [`Self::new`] only, so it never disagrees with `integrity`.
    problems: Vec<String>,
}

#[cfg(test)]
pub(crate) const SUMMARY_READ: &str = "closed recording's listing entry";

impl ClosedRecording {
    #[must_use]
    pub fn new(
        dir: std::path::PathBuf,
        integrity: RecordingIntegrity,
        validation: Option<crate::offline::ValidationSummary>,
        quality: Option<crate::offline::RecordingQuality>,
    ) -> Self {
        let problems = integrity.problems();
        Self { dir, integrity, validation, quality, problems }
    }

    /// One sentence per incomplete part of the closed recording, empty when complete.
    ///
    /// Private field: no struct literal or `..c` update outside this module sets it, so it never disagrees with `integrity`.
    /// ```compile_fail
    /// fn f(c: gazedeck_app::ClosedRecording) -> gazedeck_app::ClosedRecording {
    ///     gazedeck_app::ClosedRecording { problems: Vec::new(), ..c }
    /// }
    /// ```
    /// Same path through the getter compiles, so the guard above fails only on privacy:
    /// ```no_run
    /// fn f(c: &gazedeck_app::ClosedRecording) -> &[String] {
    ///     c.problems()
    /// }
    /// ```
    #[must_use]
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// The closed folder's validation summary and quality, as the listing reads them, on the blocking pool, after footer.json is written. A read that panics or does not finish is `(None, None)` and one WARN, never a failed stop.
    pub(super) async fn read_listed(
        dir: &std::path::Path,
    ) -> (Option<crate::offline::ValidationSummary>, Option<crate::offline::RecordingQuality>) {
        let folder = dir.to_path_buf();
        let read = crate::blocking::run("listing entry", move || {
            #[cfg(test)]
            crate::blocking::test_hooks::fail_point(SUMMARY_READ);
            // `profiles` None: quality never reads the restore refusal.
            let info = crate::offline::listed_recording(&folder, None, true);
            (info.validation, info.quality)
        });
        match read.await {
            Ok(listed) => listed,
            Err(e) => {
                crate::orchestrator::log(
                    "WARN",
                    format!("The listing entry of {} could not be read at stop: {e}", dir.display()),
                );
                (None, None)
            }
        }
    }
}

fn lossy_path<S: serde::Serializer>(dir: &std::path::Path, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&dir.to_string_lossy())
}
