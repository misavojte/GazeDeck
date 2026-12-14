//! `ManifestFile`: `manifest.json` read once, its format checked before any reader parses a field.
//! The one gate `RecordedSession::open`, the export and the app's manifest readers share.
//! `read_for_replay`: replay tools only, never a user-facing reader; `core/tests/layering.rs` enforces.

use std::path::{Path, PathBuf};

use super::files::MANIFEST_FILE;
use super::format_version::{FormatRefusal, FormatVersion};

#[derive(Clone, Debug)]
pub struct ManifestFile {
    pub value: serde_json::Value,
}

#[derive(Debug, thiserror::Error)]
pub enum ManifestFileError {
    #[error("{dir}: no {MANIFEST_FILE}, so not a session directory")]
    NotFound { dir: PathBuf },
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("{0}")]
    Format(#[from] FormatRefusal),
}

impl ManifestFile {
    /// Read `<dir>/manifest.json` and run [`FormatVersion::check_manifest`] on the raw JSON, so another
    /// format is refused with its sentence, not a parse error about a renamed field.
    ///
    /// # Errors
    ///
    /// No manifest, an unreadable or unparseable one, or a format this build does not read.
    pub fn read(dir: &Path) -> Result<Self, ManifestFileError> {
        let value = Self::read_raw(dir)?;
        FormatVersion::check_manifest(&value)?;
        Ok(Self { value })
    }

    /// [`Self::read`] through [`FormatVersion::check_manifest_for_replay`]: a same-keys older format
    /// also reads. Bench replay only (re-runs current rules); every user-facing reader uses `read`.
    ///
    /// # Errors
    ///
    /// As [`Self::read`], with the replay gate.
    pub fn read_for_replay(dir: &Path) -> Result<(Self, FormatVersion), ManifestFileError> {
        let value = Self::read_raw(dir)?;
        let version = FormatVersion::check_manifest_for_replay(&value)?;
        Ok((Self { value }, version))
    }

    fn read_raw(dir: &Path) -> Result<serde_json::Value, ManifestFileError> {
        let path = dir.join(MANIFEST_FILE);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(ManifestFileError::NotFound { dir: dir.to_path_buf() })
            }
            Err(e) => return Err(ManifestFileError::Io { path, source: e }),
        };
        serde_json::from_slice(&bytes).map_err(|e| ManifestFileError::Json { path, source: e })
    }
}
