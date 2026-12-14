//! `RecordingQuality`: one word for how far a finished recording can be trusted, and every sentence
//! that set it. The rule is the app's (`offline::recording_quality`); core holds the type so the
//! gazeMapper report (`ExportReport::quality`) carries it as the listing gives it.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum QualityWord {
    Usable,
    Check,
    Problem,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct RecordingQuality {
    /// Worst device word when `devices` is non-empty.
    pub word: QualityWord,
    /// Sentences that set `word`, problem-level first, then informational ones that never set it; never empty.
    pub reasons: Vec<String>,
    /// One per recorded device, in manifest order; empty when no device is known (manifest unreadable, no footer devices).
    pub devices: Vec<DeviceQuality>,
}

impl RecordingQuality {
    /// The entry of device `device_id`; `None` when it has none.
    pub fn device(&self, device_id: u32) -> Option<&DeviceQuality> {
        self.devices.iter().find(|d| d.device_id == device_id)
    }
}

/// One wearer's verdict: the recording's reasons that name no device plus its own, so a partner's fault never sets it.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct DeviceQuality {
    pub device_id: u32,
    /// `listing::manifest_device_name`; scoped reasons start with it.
    pub device: String,
    pub word: QualityWord,
    /// Same order rule as [`RecordingQuality::reasons`]; never empty.
    pub reasons: Vec<String>,
}
