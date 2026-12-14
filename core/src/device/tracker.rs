//! The interface an eye tracker implements: the only way a vendor enters GazeDeck.
//!
//! [`DeviceDriver`] is the object-safe facade the app holds; `Tracker` is what a vendor writes, and the blanket impl derives one from the other. Dynamic dispatch exists at one boundary (`catalogue::driver_for`, once per activation); below it everything is monomorphised.
//!
//! A tracker writes no loop: it resolves once, opens a session per [`StreamSpec`], and answers `next()`. The engine owns supervision, pump, housekeeping, gaze tail and scene loop.

use std::sync::Arc;

use futures_util::future::BoxFuture;

use crate::device::housekeeping::SessionClock;
use crate::device::stream_loop::{self, AuxContext, ActivationConfig};
use crate::device::tracker_spec::{StreamSpec, TrackerSpec};
use crate::device::{DeviceDriver, DeviceStreams, DeviceTelemetry, DriverError, GazeRefusal, RawGaze, TrackerPacket};
use crate::logging::{DeviceLogFn};
use crate::device::discovery::DiscoveredDevice;
use crate::device::{Battery, DeviceBlueprint};
use crate::vision::RegistrationSetup;

/// One eye-tracker model. Implementing this is the whole of adding a tracker: stream loop, reconnect, keyframe gate, sequence continuity, undistortion, clock housekeeping, channels and evidence plumbing are the engine's.
pub trait Tracker: Send + Sync + 'static {
    /// Vendor facts as data ([`TrackerSpec`]).
    const SPEC: &'static TrackerSpec;

    /// One concrete session type per [`StreamSpec`]: concrete, not `dyn`, as [`TrackerStream::next`] is the per-packet path (no vtable hop per packet).
    type Session: TrackerStream;

    /// What one control-plane round trip at activation yields that streams need and [`ActivationConfig`] lacks (Neon per-sensor URLs and Time Echo port, Tobii reconnect order); handed to [`Tracker::spawn_aux`].
    type Setup: Send + Sync + 'static;

    /// Per-stream reconnect state that changes between attempts (Neon sensor URL, re-resolvable by [`Tracker::refresh`]; Tobii reconnect order). Cloned per attempt: keep it small or refcounted.
    type StreamState: Clone + Send + Sync + 'static;


    /// Identify a discovered device and fetch its calibration.
    fn probe<'a>(
        dev: &'a DiscoveredDevice,
        numeric_id: u32,
        log: DeviceLogFn,
    ) -> BoxFuture<'a, Result<DeviceBlueprint, DriverError>>;

    /// One bounded round trip to the control API, no state change, no calibration fetch: discovery re-runs it every scan, gazedeck-app every 30 s for an active device. `Ok(Some)` carries the battery when the same answer reports it; a failed battery read is `Ok(None)`, never `Err` (reachability is the identity read alone).
    fn ping(blueprint: &DeviceBlueprint) -> BoxFuture<'_, Result<Option<Battery>, DriverError>>;

    /// Resolve the activation's connection state, once, before any stream exists; `Err` fails the activation with nothing spawned.
    fn resolve<'a>(
        cfg: &'a ActivationConfig,
        log: &'a DeviceLogFn,
    ) -> impl std::future::Future<Output = Result<Self::Setup, DriverError>> + Send + 'a;

    /// Initial state for one declared stream, or `None` to not run it (Neon `/api/status` may list no world sensor). The engine warns per omitted stream and refuses the activation ([`DriverError::NoSensors`]) if all are omitted.
    fn stream_state(setup: &Self::Setup, stream: &'static StreamSpec)
    -> Option<Self::StreamState>;

    /// Open one stream: connect and hand back a session, no loop.
    ///
    /// RTP rides UDP (`RTP/AVP;unicast`) on every media: engine policy. A refused transport fails the attempt with its status line; dropped datagrams are caught by [`stream_loop::UDP_FIRST_PACKET_SECS`]. A tracker chooses neither.
    fn open<'a>(
        stream: &'static StreamSpec,
        cfg: &'a ActivationConfig,
        state: &'a Self::StreamState,
        log: &'a DeviceLogFn,
    ) -> impl std::future::Future<Output = Result<Self::Session, DriverError>> + Send + 'a;

    /// Re-resolve one stream's state after [`Backoff::refresh_after`] consecutive failures. Default: keep the state.
    /// [`Backoff::refresh_after`]: crate::device::Backoff::refresh_after
    fn refresh<'a>(
        _cfg: &'a ActivationConfig,
        _stream: &'static StreamSpec,
        _log: &'a DeviceLogFn,
    ) -> impl std::future::Future<Output = Option<Self::StreamState>> + Send + 'a {
        async { None }
    }

    /// Spawn a vendor side-task, once per activation (default none), for work that is neither a data stream nor stream lifecycle: both trackers run their two-way clock probe (Neon Time Echo, G3 `system.time`) via [`crate::device::ClockProbe`] and [`crate::device::spawn_clock_probe`]. Ends when [`AuxContext::stop`] fires.
    fn spawn_aux(_cfg: &Arc<ActivationConfig>, _setup: &Self::Setup, _aux: &AuxContext) {}


    /// Wire payload to [`RawGaze`]. Pure: no I/O, clock or vision. Returning `RawGaze`, not a finished packet, is deliberate: a parser that built the emitted packet could forget to undistort it (it happened).
    fn parse_gaze(payload: &[u8], frame_w: u32, frame_h: u32) -> Result<RawGaze, GazeRefusal>;

    /// What an operator can do about a refusal reason, if anything; the engine owns the emit and the per-device latch.
    fn gaze_advice(_reason: GazeRefusal) -> Option<&'static str> {
        None
    }

    /// What an operator can do about an accepted gaze payload of this length (a wire variant missing data they need), if anything. Consulted only where `SPEC.gaze_variant_by_len`; the engine owns the emit and the per-device latch.
    fn payload_advice(_payload_len: usize) -> Option<&'static str> {
        None
    }
}

/// One open connection to a tracker: three obligations, no loop. Between-read work is [`SessionClock`]'s, hence a supertrait: the session holds the clocks and a second object would be a second place for naming to drift.
pub trait TrackerStream: SessionClock + Send + 'static {
    /// One packet, or `Ok(None)` for a packet dropped as unanchored. Must not loop internally until it has something to return: a source spinning until a packet can be timestamped starves housekeeping on exactly the device it diagnoses (no time source: every SR refused, nothing anchors). Yield `Ok(None)`: proof of life, housekeeping runs.
    ///
    /// Never `select!`-raced: the pump's reader owns this call and the only timeout over it abandons the whole session.
    fn next(
        &mut self,
    ) -> impl std::future::Future<Output = Result<Option<TrackerPacket>, DriverError>> + Send;

    /// Base64 `sprop-parameter-sets` from SDP, appended to `out` so the decoder is primed before the first keyframe. Called once per connect on a stream carrying [`PacketKind::Scene`]; default none.
    ///
    /// [`PacketKind::Scene`]: crate::device::PacketKind::Scene
    fn sprop_parameter_sets(&self, _out: &mut Vec<String>) {}
}

impl<T: Tracker> DeviceDriver for T {
    fn spec(&self) -> &'static TrackerSpec {
        T::SPEC
    }

    fn start<'a>(
        &self,
        blueprint: &'a DeviceBlueprint,
        registration: RegistrationSetup,
        log: DeviceLogFn,
        clock: Arc<DeviceTelemetry>,
    ) -> BoxFuture<'a, Result<DeviceStreams, DriverError>> {
        // The one `start` in the crate: a tracker supplies `resolve`/`open`, the engine everything around them.
        Box::pin(stream_loop::start::<T>(blueprint, registration, log, clock))
    }

    fn probe<'a>(
        &self,
        dev: &'a DiscoveredDevice,
        numeric_id: u32,
        log: DeviceLogFn,
    ) -> BoxFuture<'a, Result<DeviceBlueprint, DriverError>> {
        T::probe(dev, numeric_id, log)
    }

    fn ping<'a>(&self, blueprint: &'a DeviceBlueprint) -> BoxFuture<'a, Result<Option<Battery>, DriverError>> {
        T::ping(blueprint)
    }
}
