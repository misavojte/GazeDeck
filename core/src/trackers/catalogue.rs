//! The one place in the engine that knows which trackers exist: registration, and every call that starts from a [`DeviceType`].
//!
//! Adding a tracker means one [`DeviceType`] variant and one match arm each here. Nothing outside `trackers/` names a vendor; a test enforces it.

use std::sync::Arc;

use crate::device::discovery::{self, DiscoveredDevice};
use crate::device::tracker_spec::TrackerSpec;
use crate::device::{Battery, DeviceBlueprint, DeviceDriver, DeviceStreams, DeviceType, DriverError};
use crate::telemetry::DeviceTelemetry;
use crate::logging::DeviceLogFn;
use crate::vision::RegistrationSetup;

/// Every tracker GazeDeck supports; with the match below, the only place a tracker is registered.
pub const TRACKERS: &[DeviceType] = &[DeviceType::Neon, DeviceType::TobiiG3];

/// Every tracker's facts in registration order (discovery browses one mDNS service type per tracker).
pub fn all_specs() -> impl Iterator<Item = &'static TrackerSpec> {
    TRACKERS.iter().copied().map(spec_for)
}

/// The driver serving a `DeviceType`. The only dynamic dispatch on the device path, cold (once per activation); downstream is instantiated per tracker via [`crate::device::Tracker`].
#[must_use]
pub fn driver_for(device_type: DeviceType) -> &'static dyn DeviceDriver {
    match device_type {
        DeviceType::Neon => &super::neon::NeonDriver,
        DeviceType::TobiiG3 => &super::tobii::TobiiDriver,
    }
}

#[must_use]
pub fn spec_for(device_type: DeviceType) -> &'static TrackerSpec {
    driver_for(device_type).spec()
}

pub async fn start_driver(
    blueprint: &DeviceBlueprint,
    registration: RegistrationSetup,
    log: DeviceLogFn,
    clock: Arc<DeviceTelemetry>,
) -> Result<DeviceStreams, DriverError> {
    driver_for(blueprint.device_type).start(blueprint, registration, log, clock).await
}

pub async fn ping_device(blueprint: &DeviceBlueprint) -> Result<Option<Battery>, DriverError> {
    driver_for(blueprint.device_type).ping(blueprint).await
}

pub async fn probe_device(dev: &DiscoveredDevice, numeric_id: u32, log: DeviceLogFn) -> Result<DeviceBlueprint, DriverError> {
    driver_for(dev.vendor).probe(dev, numeric_id, log).await
}

/// mDNS scan over every registered tracker ([`discovery::discover_devices`]).
pub async fn discover_devices() -> Result<Vec<DiscoveredDevice>, Box<dyn std::error::Error + Send + Sync>> {
    let specs: Vec<&'static TrackerSpec> = all_specs().collect();
    discovery::discover_devices(&specs).await
}

/// Whether a gaze payload of `payload_len` bytes (footer `gaze_payload_bytes`) can carry pupil diameter. G3: always (its JSON keys decide, not the length).
#[must_use]
pub fn payload_carries_pupil(device_type: DeviceType, payload_len: u32) -> bool {
    match device_type {
        DeviceType::Neon => super::neon::payloads::carries_eye_state(payload_len),
        DeviceType::TobiiG3 => true,
    }
}
