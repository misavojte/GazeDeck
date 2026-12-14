//! What: a connected tracker instance as the application sees it (identity, link, telemetry, live handle, lifecycle) and every operation on one.
//! In: discovery results and client commands.
//! Out: `DeviceStatus` and `DeviceLiveState` for the client; activations for the engine.
//! Records: nothing itself; the recording registers devices at start.

pub mod activation;
pub(crate) mod battery_poll;
pub mod calibration_cache;
pub mod device_done;
pub mod device_labels;
pub mod discovery;
pub mod power_entry;
pub mod registry;
mod rename;
pub(crate) mod reread;
pub(crate) mod task;
pub mod typed_address;
#[cfg(test)]
mod device_labels_tests;
#[cfg(test)]
mod reread_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod battery_tests;
#[cfg(test)]
mod manual_address_tests;
#[cfg(test)]
mod label_edge_tests;

pub use activation::ActivationOutcome;
pub use calibration_cache::CalibrationCache;
pub use device_done::{DeviceDone, DoneSignal};
use gazedeck_core::device::DeviceBlueprint;
pub use device_labels::DeviceLabels;
pub use registry::{Admission, DeviceIdentity, DeviceRegistry, Reachability, EXPIRE_AFTER_FAILED_SCANS};
pub use typed_address::TypedAddress;

use std::sync::Arc;

use crate::orchestrator::DeviceLiveState;
use crate::status::SystemStatus;
use crate::GazeDeck;

impl GazeDeck {

    /// Everything a client's status poll needs: device list, active ones, broadcaster and evidence blocks.
    #[must_use]
    pub fn system_status(&self) -> SystemStatus {
        self.orchestrator().system_status()
    }

    /// One device's live state, the value the 30 Hz [`AppEvent::LiveState`](crate::AppEvent::LiveState) carries, for a client that polls.
    ///
    /// # Errors
    ///
    /// When the device is not active.
    pub fn live_state(&self, device_id: u32) -> Result<DeviceLiveState, String> {
        match self.orchestrator().devices.active.get(&device_id) {
            None => Err("Device not active".into()),
            Some(cluster) => Ok(cluster.live_state.lock().clone()),
        }
    }

    #[must_use]
    pub fn active_device_ids(&self) -> Vec<u32> {
        self.orchestrator().devices.active.keys().copied().collect()
    }

}

/// In-flight validation episode on one device within the current session: at most one per device, any number of devices at once. Cleared on Complete, Cancel, or session stop.
#[derive(Debug, Clone)]
pub struct ActiveValidation {
    pub episode_id: String,
    /// The nodding step was marked (`validation_nod_start`); once per episode.
    pub nod_started: bool,
    /// Non-fatal problems met while the episode ran (a failed `ValidationNodStart` journal write); `validation_complete` reports them first.
    pub warnings: Vec<String>,
    pub nod_progress: crate::session::SharedNodProgress,
}

pub struct Device {
    pub blueprint: DeviceBlueprint,
    pub live_state: Arc<parking_lot::Mutex<DeviceLiveState>>,
    /// Signals this device's task to shut down. Not an `Option`: the cluster is consumed by value on deactivation, so no live cluster lacks a way to be stopped.
    pub stop_tx: tokio::sync::oneshot::Sender<()>,
    /// Resolves when this device's task has finished unwinding (a panic included) and its driver has dropped every session. Kept across a deactivation so the next activation of the same id, and a shutdown, can wait for it.
    pub done_rx: DeviceDone,
    /// Per-media RTCP clock state, written by the driver and read by `start_recording` into the session's device registrations. Created at activation, before the driver, so a later session still records the clock the rows were stamped with. Also this activation's identity: a battery poll commits only while `Arc::ptr_eq` holds with its own `clock`, under the commit lock.
    pub clock: Arc<gazedeck_core::telemetry::DeviceTelemetry>,
    /// Gaze-to-scene lag this device's projection adds to gaze stamps, microseconds; read per sample, set by a validation nodding task (`validation_complete`).
    pub scene_lag_us: Arc<std::sync::atomic::AtomicI64>,
    /// The episode that measured `scene_lag_us`, set with it under the orchestrator lock; `start_recording` journals it beside the lag, which outlives a recording.
    pub scene_lag_episode: Option<String>,
    /// This device's operator-log sink (`device:log` toast), created with `clock`: `start_recording` hands it to the evidence writer so channel-overflow onset reaches the operator in real time.
    pub log: gazedeck_core::logging::DeviceLogFn,
    /// This activation's battery poll; dropping the `Device` aborts it.
    pub(crate) battery_poll: battery_poll::PollGuard,
}
