//! The validation artefact: `validation/{episode_id}.json`, one per completed episode. The one type the live writer, the session listing and the export share.

use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};
use crate::recording::{write_atomically, VALIDATION_DIR};
use super::{DeviceScore, EpisodeVerdict, ValidationConfig};

/// On-disk shape of `validation/{episode_id}.json`. Defaulting `Deserialize` on `ValidationConfig`/`DeviceScore` lets any 5.x artefact read (new fields default to NaN, false or 0). Keys are pinned beside `FORMAT_VERSION` (`recording_format/version.rs`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationArtefact {
    pub episode_id: String,
    pub device_id: u32,
    /// RFC 3339, operator's local time: a UI/journal timestamp, never crossed with device clocks.
    pub completed_at: String,
    pub target_count: u32,
    pub config: ValidationConfig,
    pub device: DeviceScore,
    /// The verdict the operator was given. `None` when absent or one this build does not know. What the episode is worth today is [`ValidationArtefact::verdict`].
    #[serde(default, deserialize_with = "known_verdict")]
    pub verdict: Option<EpisodeVerdict>,
    /// Conditions failed when scored, worst first; `verdict` is the first. An untrusted one hides the per-target ones (`EpisodeVerdict::conditions`); older artefacts may list both. For other readers: this build re-judges on read ([`ValidationArtefact::conditions`]).
    #[serde(default, deserialize_with = "known_conditions")]
    pub conditions: Vec<EpisodeVerdict>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtefactReadError {
    /// No `validation/{episode_id}.json`: never written (failed write, or an older build).
    Missing,
    /// The file is there and cannot be read or is not an artefact: the I/O or parse error.
    Unreadable(String),
}

impl std::fmt::Display for ArtefactReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => f.write_str("not written"),
            Self::Unreadable(reason) => f.write_str(reason),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadableArtefact {
    /// File name inside `validation/`, or `validation/` itself when the folder cannot be listed.
    pub file: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default)]
pub struct ArtefactScan {
    pub artefacts: Vec<(String, ValidationArtefact)>,
    pub unreadable: Vec<UnreadableArtefact>,
}

impl ValidationArtefact {
    /// The artefact from its JSON text, derived fields recomputed ([`DeviceScore::rederive`]).
    ///
    /// # Errors
    ///
    /// When the text is not an artefact.
    pub fn parse(text: &str) -> Result<Self, serde_json::Error> {
        let mut artefact: Self = serde_json::from_str(text)?;
        artefact.device.rederive();
        Ok(artefact)
    }

    #[must_use]
    pub fn path(session_dir: &Path, episode_id: &str) -> PathBuf {
        session_dir.join(VALIDATION_DIR).join(format!("{episode_id}.json"))
    }

    /// Write the artefact whole (temp file then rename) and return its path.
    ///
    /// # Errors
    ///
    /// When `validation/` cannot be created or the file written; the error names the path.
    pub fn write(&self, session_dir: &Path) -> std::io::Result<PathBuf> {
        let path = Self::path(session_dir, &self.episode_id);
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        write_atomically(&path, json.as_bytes())?;
        Ok(path)
    }

    /// # Errors
    ///
    /// [`ArtefactReadError::Missing`] when no file is there, else [`ArtefactReadError::Unreadable`] with the I/O or parse error.
    pub fn read(session_dir: &Path, episode_id: &str) -> Result<Self, ArtefactReadError> {
        let text = std::fs::read_to_string(Self::path(session_dir, episode_id)).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                ArtefactReadError::Missing
            } else {
                ArtefactReadError::Unreadable(e.to_string())
            }
        })?;
        Self::parse(&text).map_err(|e| ArtefactReadError::Unreadable(e.to_string()))
    }

    /// Every `*.json` in `validation/`. A missing folder is an empty scan; an unlistable folder or unreadable entry is one unreadable entry, never silence. Names starting with `.` are skipped (writer temp files, macOS `._` files on FAT/exFAT).
    #[must_use]
    pub fn read_all(session_dir: &Path) -> ArtefactScan {
        let mut scan = ArtefactScan::default();
        let folder = || format!("{VALIDATION_DIR}/");
        let entries = match std::fs::read_dir(session_dir.join(VALIDATION_DIR)) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return scan,
            Err(e) => {
                scan.unreadable.push(UnreadableArtefact { file: folder(), reason: e.to_string() });
                return scan;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    scan.unreadable.push(UnreadableArtefact { file: folder(), reason: e.to_string() });
                    continue;
                }
            };
            let file = entry.file_name().to_string_lossy().into_owned();
            if file.starts_with('.') || entry.path().extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let read = std::fs::read_to_string(entry.path())
                .map_err(|e| e.to_string())
                .and_then(|text| Self::parse(&text).map_err(|e| e.to_string()));
            match read {
                Ok(artefact) => scan.artefacts.push((file, artefact)),
                Err(reason) => scan.unreadable.push(UnreadableArtefact { file, reason }),
            }
        }
        // As instants: `completed_at` carries the local offset, so across a DST change text order can differ. An unparseable stamp sorts first by its text; the name breaks ties.
        let instant = |a: &Self| chrono::DateTime::parse_from_rfc3339(&a.completed_at).ok();
        scan.artefacts.sort_by(|(fa, a), (fb, b)| {
            instant(a)
                .cmp(&instant(b))
                .then_with(|| a.completed_at.cmp(&b.completed_at))
                .then_with(|| fa.cmp(fb))
        });
        scan.unreadable.sort_by(|a, b| a.file.cmp(&b.file));
        scan
    }

    /// What the episode is worth by this build's rule, at the threshold the recording judged it at (none: accuracy not judged).
    #[must_use]
    pub fn verdict(&self) -> EpisodeVerdict {
        EpisodeVerdict::of(&self.device)
    }

    /// An episode's verdict from its artefact read: missing or torn leaves it unknown. Fixations and export share this rule.
    #[must_use]
    pub fn verdict_of(read: &Result<Self, ArtefactReadError>) -> Option<EpisodeVerdict> {
        read.as_ref().ok().map(Self::verdict)
    }

    /// Every condition by this build's rule, worst first.
    #[must_use]
    pub fn conditions(&self) -> Vec<EpisodeVerdict> {
        EpisodeVerdict::conditions(&self.device)
    }

    /// One sentence per [`ValidationArtefact::conditions`], same order.
    #[must_use]
    pub fn notes(&self) -> Vec<String> {
        EpisodeVerdict::notes(&self.device)
    }
}

/// A verdict this build does not know reads as none, so a newer artefact still lists, re-judged, and feeds the export; failing the parse would drop the episode.
fn known_verdict<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<EpisodeVerdict>, D::Error> {
    let raw = Option::<serde_json::Value>::deserialize(d)?;
    Ok(raw.and_then(|v| serde_json::from_value(v).ok()))
}

/// The written conditions this build knows; the rest are skipped, as [`known_verdict`].
fn known_conditions<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<EpisodeVerdict>, D::Error> {
    let raw = Option::<Vec<serde_json::Value>>::deserialize(d)?.unwrap_or_default();
    Ok(raw.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

#[cfg(test)]
#[path = "artefact_tests.rs"]
mod tests;
