//! gazeMapper batch tally: one recording counted once however many of its devices fail.

use serde::Serialize;

use super::export::{ExportDeviceResult, ExportRunSummary};

/// The result of one gazeMapper batch over distinct recordings.
#[derive(Debug, Clone, Default, Serialize, specta::Type)]
pub struct MapperRunSummary {
    /// Distinct recordings (a folder listed twice counts once).
    pub total: u32,
    /// Recordings every device of which was written.
    pub complete: u32,
    /// Recordings with some devices written and some failed; each failed one is in `failed`.
    pub partial: u32,
    /// One per failed device, one per refused recording.
    pub failed: Vec<MapperFailure>,
    /// `eye_tracker_name` of every device written, first-seen order, distinct.
    pub trackers: Vec<String>,
    /// One per device warning, failed devices too: each names what gazeMapper gets less of.
    pub warnings: Vec<MapperWarning>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct MapperWarning {
    /// The recording path as given.
    pub path: String,
    pub device: String,
    pub warning: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct MapperFailure {
    /// The recording path as given.
    pub path: String,
    /// `None`: the whole recording was refused.
    pub device: Option<String>,
    pub error: String,
}

/// One recording of a batch done: the `export:gazemapper` event payload.
#[derive(Debug, Clone, Default, Serialize, specta::Type)]
pub struct MapperExportStep {
    pub done: u32,
    pub total: u32,
    /// The recording path as given.
    pub session: String,
    /// Empty when the recording was refused.
    pub devices: Vec<ExportDeviceResult>,
    pub error: Option<String>,
}

impl MapperRunSummary {
    /// Fold one recording's result in; `total` is the caller's.
    pub(crate) fn add(&mut self, path: &str, result: &Result<ExportRunSummary, String>) {
        match result {
            Err(e) => self.failed.push(MapperFailure { path: path.into(), device: None, error: e.clone() }),
            Ok(run) => {
                for d in &run.devices {
                    self.warnings.extend(d.warnings.iter().map(|w| MapperWarning { path: path.into(), device: d.device.clone(), warning: w.clone() }));
                    match &d.error {
                        Some(e) => self.failed.push(MapperFailure { path: path.into(), device: Some(d.device.clone()), error: e.clone() }),
                        None if !self.trackers.contains(&d.eye_tracker_name) => self.trackers.push(d.eye_tracker_name.clone()),
                        None => {}
                    }
                }
            }
        }
        // A device without gaze is refused on its own: its wearer's partner still reaches gazeMapper, the recording in part.
        if let Ok(run) = result {
            let written = run.devices.iter().filter(|d| d.error.is_none()).count();
            if written > 0 && written == run.devices.len() {
                self.complete += 1;
            } else if written > 0 {
                self.partial += 1;
            }
        }
    }
}
