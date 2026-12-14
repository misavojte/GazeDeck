//! `GazeSample`: one undistorted, device-stamped gaze sample, the engine's vendor-neutral output of the gaze stage.

use serde::{Deserialize, Serialize};

use crate::clock::DeviceTime;
use crate::device::EyeState;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GazeSample {
    pub device_id_numeric: u32,
    pub timestamp: DeviceTime,
    /// Undistorted pixel coordinates (scene camera space), by construction in `GazeStage`: `ProjectionStage::project_gaze` applies `K⁻¹` directly, so distorted pixels give silently wrong projections.
    pub x: f64,
    pub y: f64,
    /// The lens model refused this pixel: `x`/`y` are the raw one (projection still uses it), eye angles on the wire are NaN.
    #[serde(default)]
    pub lens_refused: bool,
    pub valid: Option<bool>,
    /// The engine's per-device gaze counter (`GazeStage::seq`), assigned to every accepted sample before it enters the gaze queue; not the RTP sequence. A gap proves GazeDeck dropped samples: queue eviction (`integrity.gaze_queue_drops`) or socket-reader shed on a gaze-only stream (`integrity.pump_shed_packets`).
    /// An eviction leaves one missing number per sample; a shed run one however many packets it lost (its span is the `timestamp` gap). Device-side loss shows only as a `timestamp` gap with contiguous sequence numbers. Exception: on a stream shared with video (G3) a shed packet names no media, so a shed gaze sample leaves no gap and only a non-zero `pump_shed_packets` says one may have.
    pub source_seq: Option<u64>,
    /// Raw normalised gaze from device (0-1 range, for UI overlay).
    pub raw_x_norm: f64,
    pub raw_y_norm: f64,
    /// Eyelid aperture and pupil diameter per eye (`RawGaze`); recorded to `gazes`, nothing live reads it.
    pub eye: EyeState,
    /// Host-monotonic instant at payload parse, the Q1 latency anchor: `latency_ms = host_ingress.elapsed()` at emission. A duration, never crossed with device timestamps. `None` only in tests that skip latency.
    #[serde(skip)]
    pub host_ingress: Option<std::time::Instant>,
}
