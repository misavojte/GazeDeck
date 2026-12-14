//! `ExportFailure`: why a device could not be exported.

use std::path::{Path, PathBuf};

use crate::AnalysisError;

#[derive(Debug, thiserror::Error)]
pub enum ExportFailure {
    #[error(transparent)]
    Recording(#[from] AnalysisError),

    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Readable, but not writable without loss for glassesTools (B-frames, no keyframe, non-H.264).
    #[error("{0}")]
    Refused(String),
}

impl From<ExportFailure> for String {
    fn from(e: ExportFailure) -> Self {
        e.to_string()
    }
}

pub(crate) fn io_error(path: &Path, source: std::io::Error) -> ExportFailure {
    ExportFailure::Io { path: path.to_path_buf(), source }
}
