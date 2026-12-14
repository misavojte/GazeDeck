//! `RecordingInfo`: `recording_info.json`, exactly glassesTools' `Recording` fields (loaded as `Recording(**kwds)`, so an extra key is a `TypeError`).
//! GazeDeck's own metadata goes in `gazedeck_export.json`.

use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct RecordingInfo {
    /// glassesTools' recording name (device folder name).
    pub name: String,
    /// Device folder, absolute.
    pub source_directory: String,
    /// `floor(t0)`, Unix seconds: glassesTools stores whole seconds.
    pub start_time: i64,
    /// ms, rounded: an `int` in glassesTools 1.23, a `float` in 1.24.
    pub duration_ms: i64,
    /// The name registered in gazeMapper's `import_known_custom_eye_trackers`.
    pub eye_tracker_name: String,
    pub project: String,
    pub participant: String,
    pub glasses_serial: String,
}

impl RecordingInfo {
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "source_directory": { "pathlib.Path": self.source_directory.replace('\\', "/") },
            "start_time": { "__Timestamp__": self.start_time },
            "duration": self.duration_ms,
            "eye_tracker": { "__enum.EyeTracker__": "EyeTracker.Generic" },
            "eye_tracker_name": self.eye_tracker_name,
            "project": self.project,
            "participant": self.participant,
            "firmware_version": "",
            "glasses_serial": self.glasses_serial,
            "recording_unit_serial": "",
            "recording_software_version": "",
            "scene_camera_serial": "",
            "scene_video_file": "worldCamera.mp4",
        })
    }
}
