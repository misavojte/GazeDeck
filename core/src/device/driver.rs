//! `DeviceDriver` (the engine-facing trait every tracker arrives through), `DriverError`, and the entry points `start_driver` / `ping_device` / `probe_device`.

use super::*;

/// Device-driver layer errors; [`DriverError::is_transient`] is the supervisor's retry oracle.
#[derive(Debug, thiserror::Error)]
pub enum DriverError {
    #[error(transparent)]
    Network(#[from] NetworkError),

    /// `/api/status` (or equivalent) could not be queried at stream start.
    #[error("Status query failed: {0}")]
    StatusQuery(NetworkError),

    /// Probe could not reach the device at all.
    #[error("Failed to reach device: {0}")]
    Unreachable(NetworkError),

    /// Probe reached the device but no usable calibration: placeholder intrinsics would record silently wrong projections, so the device is refused.
    #[error("No usable calibration for {name}: {source}")]
    NoCalibration {
        name: String,
        #[source]
        source: NetworkError,
    },

    /// Device status listed no connected DIRECT sensors to stream from.
    #[error("No connected DIRECT sensors found in device status")]
    NoSensors,

    /// H.264 decoder construction failed: a host-environment problem, not a network one.
    #[error(transparent)]
    DecoderInit(#[from] crate::decode::DecoderInitError),

    /// A stream attempt panicked instead of returning. Transient: a recording that resumes with a gap beats one that ends silently, and supervisor backoff bounds a recurring panic. Counted by `DeviceTelemetry::note_panic`.
    #[error("{stream} stream panicked: {detail}")]
    Panicked { stream: &'static str, detail: String },
}

impl DriverError {
    /// Retry oracle: `true` when a reconnect may plausibly succeed, `false` when an identical retry must fail identically (only decoder construction today: it depends on the host environment alone).
    #[must_use]
    pub fn is_transient(&self) -> bool {
        !matches!(self, DriverError::DecoderInit(_))
    }
}

impl From<DriverError> for String {
    fn from(e: DriverError) -> Self {
        e.to_string()
    }
}

/// What every tracker implements: connect, spawn a task per sensor stream, return [`DeviceStreams`]; the pipeline never sees a vendor protocol.
///
/// Object-safe on purpose: dispatch goes through `trackers::driver_for`'s single match, methods return [`BoxFuture`]s (cold path) so it can be `&'static dyn DeviceDriver`.
///
/// `registration` (surfaces, detector config) is captured by value at startup: a session starts and ends with the same surface config.
pub trait DeviceDriver: Send + Sync {
    /// Tracker model facts, so nothing outside `trackers` matches on [`DeviceType`].
    fn spec(&self) -> &'static crate::device::tracker_spec::TrackerSpec;

    /// Connect and start streaming; tasks stop when `stop_tx` in [`DeviceStreams`] fires.
    ///
    /// `clock` is the caller's per-device [`DeviceTelemetry`], passed in so its identity is fixed before any stream exists (a late-published handle can be missed).
    fn start<'a>(
        &self,
        blueprint: &'a DeviceBlueprint,
        registration: RegistrationSetup,
        log: DeviceLogFn,
        clock: Arc<DeviceTelemetry>,
    ) -> BoxFuture<'a, Result<DeviceStreams, DriverError>>;

    /// Probe a discovered device for hardware ID and calibration: a complete `DeviceBlueprint`.
    fn probe<'a>(
        &self,
        dev: &'a crate::device::discovery::DiscoveredDevice,
        numeric_id: u32,
        log: DeviceLogFn,
    ) -> BoxFuture<'a, Result<DeviceBlueprint, DriverError>>;

    /// One bounded round trip to the control API, no calibration fetch, no state change; discovery re-runs it every scan. `Ok(Some)` carries the battery when read in the same trip.
    fn ping<'a>(&self, blueprint: &'a DeviceBlueprint) -> BoxFuture<'a, Result<Option<crate::device::Battery>, DriverError>>;
}
