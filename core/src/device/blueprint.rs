//! `DeviceBlueprint`: a discovered tracker instance as data.

use serde::{Deserialize, Serialize};

use crate::camera::{CalibrationData, CalibrationMiss};
use crate::recording_format::DeviceType;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceBlueprint {
    pub device_type: DeviceType,
    pub device_id_numeric: u32,
    pub device_id_hardware: String,
    pub name: String,
    /// Auto-generated at discovery ("Pupil Neon 1"); editable before session start, locked once evidence begins. Manifest value and per-device subdirectory name.
    pub label: String,
    pub address: String,
    pub port: u16,
    pub calibration: CalibrationData,
    /// Gaze-frequency mode in Hz read from the device at probe time where the API exposes it (`configured_gaze_hz`). The realised rate comes from evidence timestamps, never this.
    #[serde(default)]
    pub configured_gaze_hz: Option<u32>,
    /// Why `calibration` is the datasheet's (source `spec_default`), when the probe knows (G3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration_miss: Option<CalibrationMiss>,
    /// Unit whose scene camera `calibration` describes; key a kept copy is stored under. G3: head-unit serial, set only when the probe knows the attached head unit and, for a card read, the newest recording was made with it. `None` when unknown and for the Neon (calibration read from the phone).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_unit_id: Option<String>,
    /// Camera unit attached now (G3 `system.head-unit-serial`). Differs from `camera_unit_id` when a card read could not be tied to a head unit; gazedeck-app then prefers this unit's kept copy. `None` when unread and for the Neon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached_unit_id: Option<String>,
}
