//! Per-device flow while streaming: gaze and scene registrations in, each sample's frame out to broadcaster, recording and live state. `spawn` is the only entry point.

pub mod metrics;

use std::collections::BTreeMap;
use crate::clock::DeviceTime;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::surface::{SurfaceMm, SurfaceNorm};
use crate::device::gaze_queue::GAZE_CAPACITY;
use crate::device::GazeReceiver;
use crate::current::Current;
use crate::recording::Recording;
use crate::projection::{ProjectionStage, PoseUpdate, Projection, Refusal};
use crate::egress::broadcaster::{BroadcastPacket, Outbound};
use crate::device::GazeSample;
use crate::surface::SurfaceSet;
use crate::vision::{DetectedTag, SceneRegistration};
use metrics::MetricsEvent;

mod device_state;
mod second_bins;
mod sinks;
mod handle;
mod inputs;
mod projection_task;
mod recording_rows;
#[cfg(test)]
mod tests;

use second_bins::*;
use projection_task::*;
#[cfg(test)]
pub(crate) use projection_task::frame;
use recording_rows::*;
pub use device_state::{DeviceLiveState, PoseReject, SurfaceLiveState};
pub use handle::LiveHandle;
pub use inputs::LiveInputs;
pub use second_bins::{
    bin_key, telemetry_bins, GazeBin, GazeBinOut, LatencyAcc, PoseBin, PoseBinOut, PoseSegments,
    ProbeStatusOut, SecondBins, SurfacePoseCounts, BIN_RING_LEN, LIVE_PROBE_MAX_AGE_S,
};
pub use sinks::LiveSinks;

mod spawn;

pub use spawn::{spawn};
