//! The Tobii Pro Glasses 3: `TOBII_SPEC` and `TobiiDriver`. In: the G3's combined `/live/all` RTSP session (`rtsp://<host>:8554/live/all`, gaze + scene video; the IMU media is not opened) and its REST API. Out: `TrackerPacket`s with gaze JSON and scene NALs; a two-way clock probe over `system.time`.
//!
//! Differences from the Neon driver:
//!
//! - One RTSP session carries both media, set up on GazeDeck's own client (`crate::rtsp`) with one aggregate PLAY; from PLAY on the packet path is the Neon's (`rtsp::connect`, `TobiiSession`).
//! - Gaze arrives as JSON (`{"gaze2d":[x,y], ...}`), not binary.
//! - Scene and gaze share the 90 kHz RTP clock; each `RtpClock` runs at the SDP `a=rtpmap:` rate, 90 kHz when none.
//! - Calibration comes from a recording on the unit's card (`http_api` fetches, `recording_g3` reads); a unit without one runs on datasheet values, never refused.
//! - A gaze-to-scene offset exists, per recording: one clock rules out drift, not a stamping delay. Hessels et al. 2025 measured a median -70 ms across G3 recordings (range -110 to -20 ms, gaze late). Nothing here corrects it: the nodding step of a validation episode measures it per session, and the projection stage adds a usable measurement to every gaze stamp.

use std::sync::Arc;

pub mod time_query;
pub mod http_api;
pub mod discovery;
pub mod payloads;
pub mod recording_g3;
pub mod rtsp;

use crate::camera::{CalibrationMiss, CalibrationSource};
use crate::device::housekeeping::{SessionClock, MediaClockView};
use crate::device::stream_loop::{ActivationConfig, AuxContext};
use crate::device::tracker_spec::{Backoff, StreamSpec, TrackerSpec};
use crate::device::{DriverError, PacketKind, Tracker, TrackerPacket, TrackerStream};
use crate::logging::{DeviceLogFn, emit_device_log};
use crate::camera::CalibrationData;
use crate::trackers::tobii::http_api::{
    same_head_unit, tobii_g3_default_calibration, TobiiApiClient, DEFAULT_RTSP_LIVE_PATH, DEFAULT_RTSP_PORT,
};
use crate::trackers::tobii::payloads::parse_gaze_payload;
use crate::trackers::tobii::rtsp::G3Media;
use crate::rtsp::{RtspSession, SyncedRtpPacket};
use crate::device::{DeviceBlueprint, DeviceType};

mod driver;
mod reconnect_order;
#[cfg(test)]
mod tests;

pub use driver::{TobiiDriver, TobiiSession};
pub use reconnect_order::ReconnectOrder;

/// Reconnect policy: slower first retry than the Neon's, giving the unit time to act on the TEARDOWN before the next DESCRIBE (no G3 to measure a shorter one). No URL refresh: the address comes from mDNS, the path is fixed.
const TOBII_BACKOFF: Backoff = Backoff {
    initial_ms: 500,
    max_ms: 5_000,
    refresh_after: None,
};

/// Facts, not behaviour. One stream carries both kinds, so its overflow flag cannot be attributed to a kind (`StreamSpec::gap_flag_is_unambiguous`).
pub static TOBII_SPEC: TrackerSpec = TrackerSpec {
    device_type: DeviceType::TobiiG3,
    label_prefix: "Tobii G3",
    video_format: ("h264", "h264-annex-b"),
    clock_remedy: "set the glasses' clock and reconnect.",
    gaze_diag_every: Some(1_000),
    // JSON: the length varies with the digits, not the content.
    gaze_variant_by_len: false,
    discovery: discovery::SPEC,
    streams: &[StreamSpec {
        name: "tobii",
        kinds: &[PacketKind::Gaze, PacketKind::Scene],
        backoff: TOBII_BACKOFF,
        silence_secs: 15,
    }],
};
