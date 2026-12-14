//! `reread_replaces`: whether a fresh calibration read replaces the listed one, for `GazeDeck::reread_calibration` at activation.

use gazedeck_core::camera::{CalibrationMiss, CalibrationSource};
use gazedeck_core::device::DeviceBlueprint;

/// Whether a re-read's settled blueprint replaces the listed calibration: only for the same unit. A fresh result naming its camera unit always does. One naming none never replaces a listed copy, and replaces listed datasheet values only where they say nothing about the head unit (no camera unit known, or empty card). Datasheet values for a known head unit with a reason stay: one lost GET is no evidence the card changed.
pub(crate) fn reread_replaces(listed: &DeviceBlueprint, fresh: &DeviceBlueprint) -> bool {
    if !same_unit(listed, fresh) {
        return false;
    }
    if fresh.camera_unit_id.is_some() {
        return true;
    }
    match listed.calibration.source {
        CalibrationSource::SpecDefault => {
            listed.camera_unit_id.is_none() || listed.calibration_miss == Some(CalibrationMiss::NothingToRead)
        }
        CalibrationSource::Cache | CalibrationSource::Device => false,
    }
}

/// The same model and hardware id (case-insensitive), not another unit now at that address.
pub(crate) fn same_unit(listed: &DeviceBlueprint, fresh: &DeviceBlueprint) -> bool {
    fresh.device_type == listed.device_type && fresh.device_id_hardware.eq_ignore_ascii_case(&listed.device_id_hardware)
}
