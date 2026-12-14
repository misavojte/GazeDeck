//! The tracker seam: everything the engine and a vendor agree on, the only way a tracker enters GazeDeck.
//! In: a `Tracker` implementation and its `TrackerSpec`. Out: `DeviceStreams` (anchored, undistorted gaze samples, scene registrations), `DeviceTelemetry` and link state. Records: telemetry the footer drains; nothing on the packet path. Protocols, wire formats and calibration loading stay behind the trait.
//!
//! One word, one meaning:
//! - **tracker**: a model of hardware (`Tracker`, `TrackerSpec`, `TrackerPacket`, `TrackerStream`, the `trackers/` folder). A *device* is a connected instance (`DeviceBlueprint`, `DeviceTelemetry`, `DeviceStreams`, `DeviceLink`).
//! - **media**: one RTP/SDP media stream inside an RTSP session (`media_id`, `MediaClockView`); `a=control:trackID=1` is wire format and stays there.
//! - **kind**: which of a tracker's two signals a packet carries, `PacketKind::Gaze` or `PacketKind::Scene`.
//! - **stage**: a step in the engine's processing: `GazeStage`, `SceneStage`, `RegistrationStage`.
//!
//! Module reach is asserted in `tests/layering.rs` and `tests/vendor_isolation.rs`. `trackID=` in RTSP URLs and `TrackingLoss` in `analysis/` are the only surviving "track".

use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, watch};

pub use crate::rtsp::RtpAccounting;
use crate::logging::DeviceLogFn;
use crate::decode::{GrayFrame, RawNal};
use crate::error::NetworkError;
use crate::vision::RegistrationSetup;
use crate::vision::SceneRegistration;

pub mod battery;
pub mod blueprint;
pub mod gaze_sample;
pub mod eye_state;
#[cfg(test)]
pub(crate) mod conformance;
pub mod discovery;
pub mod housekeeping;
pub mod packet;
pub mod clock_probe;
pub mod gaze_queue;
pub mod tracker_spec;
pub mod gaze_stage;
pub(crate) mod scene_stage;
pub(crate) mod rtp_pump;
pub(crate) mod supervisor;
pub(crate) mod sync_watchdog;
pub mod stream_loop;
pub mod tracker;

pub use stream_loop::{ActivationConfig, AuxContext};
pub use battery::{Battery, BatteryBand};
pub use blueprint::DeviceBlueprint;
pub use crate::recording_format::DeviceType;
pub use gaze_sample::GazeSample;
pub use eye_state::EyeState;
pub use gaze_queue::{gaze_queue_with_capacity, GazeReceiver, GazeSender};
pub use housekeeping::{SessionClock, MediaClockView};
pub use packet::{PacketKind, TrackerPacket};
pub use clock_probe::{spawn_clock_probe, ClockProbe, ProbeCadence};
pub use tracker_spec::{gaze_stream_names, Backoff, StreamSpec, TrackerSpec};
pub use gaze_stage::RawGaze;
pub use tracker::{Tracker, TrackerStream};

// Host-side stamps and the raw record of a two-way clock exchange live in `timebase` (the evidence writer and offline analysis share them; `analysis` may not reach `device`); re-exported so a probe finds them beside `ClockProbe`.
pub use crate::clock::{ProbeExchange, ProbeExchangeRecord, ProbeReply};

use futures_util::future::BoxFuture;


mod driver;
mod streams;
mod driver_finished;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod finished_tests;

use crate::telemetry::{DeviceTelemetry, GazeRefusal, TimeEchoSample};
#[cfg(test)]
use crate::telemetry::{DeviceLink, MAX_CLOCK_PAIRS, SILENT_AFTER_SECS};
#[cfg(test)]
use crate::clock::rtp_clock::{ClockPair, ClockWindow, MediaObservation};
pub use driver::{DeviceDriver, DriverError};
pub use streams::{DeviceStreams};
pub use driver_finished::{DriverFinished, FinishedGuard};
