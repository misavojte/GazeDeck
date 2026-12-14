//! The Pupil Labs Neon: `NEON_SPEC` and `NeonDriver`. One RTSP session per sensor (gaze, scene video) from `/api/status` URLs plus the Companion's HTTP API; the IMU sensor is not opened. Out: `TrackerPacket`s with gaze payloads and scene NALs, and the Time Echo clock probe.
//!
//! Gaze (`com.pupillabs.gaze1`, ~200 Hz): bytes 0-3 x (f32 BE, scene-camera pixels), 4-7 y, byte 8 valid (u8, 0 or 255). Payload is 9/17/25/65/89/105 bytes by firmware; all but 17 are `!ffB`-prefixed (binocular gaze + valid) and we read the first 9. 17 bytes is `!ffBff` (left eye + valid + right eye, no binocular point): dropped rather than misread as combined gaze (`neon_payloads::parse_gaze_payload`). Eyelid apertures (89 B and longer) are read and recorded.
//!
//! Video (`H264`, ~30 Hz): NALs depacketized from RTP via `H264Reassembler`, decoded with `openh264`; the Y plane is the gray frame.
pub mod http_api;
pub mod discovery;
pub mod payloads;
pub mod time_echo;

use std::sync::Arc;

use crate::device::stream_loop::{AuxContext, ActivationConfig};
use crate::device::tracker_spec::{Backoff, StreamSpec, TrackerSpec};
use crate::device::housekeeping::{SessionClock, MediaClockView};
use crate::device::{DriverError, PacketKind, Tracker, TrackerPacket, TrackerStream};
use crate::telemetry::GazeRefusal;
use crate::logging::{DeviceLogFn, emit_device_log, emit_link_log};
use crate::rtsp::{RtspSession, SyncedRtpPacket};
use crate::error::NetworkError;
use crate::trackers::neon::http_api::{PupilApiClient, SensorInfo};
use crate::trackers::neon::payloads::{eye_state_advice, parse_gaze_payload};
use crate::device::{DeviceBlueprint, DeviceType};

mod driver;
#[cfg(test)]
mod tests;

pub use driver::{NeonDriver, NeonSession, NeonSetup, SensorUrls};

/// Reconnect policy for both Neon streams (phone on the same Wi-Fi: fast retries on transient drops); after three consecutive failures the sensor URLs are re-resolved from `/api/status`.
const NEON_BACKOFF: Backoff = Backoff {
    initial_ms: 250,
    max_ms: 5_000,
    refresh_after: Some(3),
};

/// Stream names are constants: the spec, `SensorUrls::for_stream` and log lines address a stream by name, and a typo is a stream that silently never starts.
const STREAM_GAZE: &str = "gaze";
const STREAM_VIDEO: &str = "video";

/// Facts, not behaviour. One RTSP session per sensor, so each kind gets its own stream: a scene-video reconnect leaves gaze streaming.
pub static NEON_SPEC: TrackerSpec = TrackerSpec {
    device_type: DeviceType::Neon,
    label_prefix: "Pupil Neon",
    video_format: ("h264", "h264-annex-b"),
    clock_remedy: "set the phone's clock (or give it a network time source) and reconnect.",
    // The Neon never emitted a periodic sample dump and a device-log line is operator-facing: shared code must not grant it to a second tracker.
    gaze_diag_every: None,
    // 9/17/25/65/89/105 B: the length is the variant; 65+ means "Compute eye state" was on, 89 and 105 carry eyelids (`payloads.rs`).
    gaze_variant_by_len: true,
    discovery: discovery::SPEC,
    streams: &[
        StreamSpec {
            name: STREAM_GAZE,
            kinds: &[PacketKind::Gaze],
            backoff: NEON_BACKOFF,
            silence_secs: 15,
        },
        StreamSpec {
            name: STREAM_VIDEO,
            kinds: &[PacketKind::Scene],
            backoff: NEON_BACKOFF,
            silence_secs: 15,
        },
    ],
};
