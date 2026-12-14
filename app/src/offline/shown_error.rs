//! `shown_error`: an analysis failure as the operator reads it beside its recording.

use std::path::Path;

use gazedeck_analysis::export::ExportFailure;
use gazedeck_analysis::AnalysisError;
use gazedeck_core::recording_format::{ManifestFileError, MANIFEST_FILE};

/// What a path equal to the recording folder itself reads as.
const THE_FOLDER: &str = "the recording folder";

/// `e` with its file named relative to `dir`: the client shows it beside the recording, which already names the folder, and exports and bundles are shared. A path outside `dir` (an `--out` target, the operator's own folder) stays as is.
pub(super) fn shown_error(dir: &Path, e: &AnalysisError) -> String {
    let (path, cause) = match e {
        AnalysisError::Io { path, source } | AnalysisError::Manifest(ManifestFileError::Io { path, source }) => (path, source.to_string()),
        AnalysisError::Json { path, source } | AnalysisError::Manifest(ManifestFileError::Json { path, source }) => (path, source.to_string()),
        AnalysisError::NewerReport { path, schema, reader } => (path, format!("written by a newer GazeDeck (report schema {schema}, this build reads {reader}); update GazeDeck to read or re-analyse it")),
        AnalysisError::Manifest(ManifestFileError::NotFound { .. }) => return format!("{MANIFEST_FILE}: not found"),
        // No path in these: their own sentence.
        AnalysisError::Manifest(ManifestFileError::Format(_)) | AnalysisError::NoDevices | AnalysisError::NoGaze => return e.to_string(),
    };
    format!("{}: {cause}", relative(dir, path))
}

/// A device export's failure, as [`shown_error`]; a refusal holds no path and reads as a sentence.
pub(super) fn shown_export_failure(dir: &Path, e: &ExportFailure) -> String {
    match e {
        ExportFailure::Recording(e) => shown_error(dir, e),
        ExportFailure::Io { path, source } => format!("{}: {source}", relative(dir, path)),
        ExportFailure::Refused(s) => sentence(s),
    }
}

fn relative(dir: &Path, path: &Path) -> String {
    match path.strip_prefix(dir) {
        Ok(rest) if rest.as_os_str().is_empty() => THE_FOLDER.into(),
        Ok(rest) => rest.display().to_string(),
        Err(_) => path.display().to_string(),
    }
}

/// Capital first letter, full stop. Never on path text: `devices/` is the file's own name.
fn sentence(s: &str) -> String {
    let mut c = s.trim_end_matches('.').chars();
    c.next().map(|f| f.to_uppercase().chain(c).chain(std::iter::once('.')).collect()).unwrap_or_default()
}
