//! `AnalysisError`: why a recording could not be read or analysed.

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum AnalysisError {
    #[error("{path}: {source}")]
    Io { path: PathBuf, #[source] source: std::io::Error },

    #[error("{path}: {source}")]
    Json { path: PathBuf, #[source] source: serde_json::Error },

    /// A report whose `schema_version` is above this build's: neither read nor replaced.
    #[error("{path}: written by a newer GazeDeck (report schema {schema}, this build reads {reader}); update GazeDeck to read or re-analyse it")]
    NewerReport { path: PathBuf, schema: u32, reader: u32 },

    /// `manifest.json` missing, unreadable, torn, or of a format this build does not read: the format gate's own sentence.
    #[error(transparent)]
    Manifest(#[from] gazedeck_core::recording_format::ManifestFileError),

    #[error("session manifest lists no devices")]
    NoDevices,

    /// Not closed and no device has a gaze row: a crash seconds in.
    #[error("No gaze was recorded: the recording stopped before its first gaze sample and did not close, so there is nothing to analyse.")]
    NoGaze,
}

impl From<gazedeck_core::recording_format::RowStreamError> for AnalysisError {
    fn from(e: gazedeck_core::recording_format::RowStreamError) -> Self {
        use gazedeck_core::recording_format::RowStreamError as E;
        match e {
            E::Io { path, source } => Self::Io { path, source },
            E::Json { path, source } => Self::Json { path, source },
        }
    }
}

impl From<AnalysisError> for String {
    fn from(e: AnalysisError) -> Self {
        e.to_string()
    }
}
