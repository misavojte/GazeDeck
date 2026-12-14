//! What: H.264 scene video to grayscale frames: depacketise, gate on a keyframe, accumulate access units, decode, fan out.
//! In: RTP payloads from a tracker's scene stream.
//! Out: `GrayFrame`s to the registration worker and the preview; `RawNal`s to the recording.
//! Records: the raw NAL stream and the video index, through `recording`.
//!
//! - `pipeline`: depacketize, keyframe gate, access-unit accumulation, decoder selection and fallback, fan-outs.
//! - `backend`s: `openh264` per NAL always, plus one per-access-unit decoder per platform behind `AuDecoder`: `videotoolbox` (macOS), `libav` (run-time loaded; Windows/Linux).
//! - `frame_pool` / `gray`: the decoded luma plane and its buffers.

pub mod frame;
pub mod frame_pool;
pub mod gray;
pub mod stage;
pub mod backend;
mod access_unit;
mod decoder_init_error;
mod registration_worker;


// Compiled on macOS too (never picked there) so `decode_bench` can compare it with VideoToolbox.

pub use frame_pool::{FramePool, PooledBuffer};
pub use gray::{extract_gray_from_yuv, extract_gray_into_pool, gray_rows_into_pool};
pub use access_unit::{annex_b_nal_bodies, DecodeConfig};
pub use backend::{AuDecoder, AuError, AuOutcome, Openh264Decoder, AU_DECODER_NAME};
pub use stage::{live_registration_stage, GrayImage};

pub use decoder_init_error::DecoderInitError;
pub use frame::{GrayFrame, RawNal};

/// Footer vocabulary for `DeviceTelemetry::scene_decoder`.
pub use crate::telemetry::{SCENE_DECODER_OPENH264, SCENE_DECODER_OPENH264_DETAIL};
pub const SCENE_DECODER_VIDEOTOOLBOX: &str = "videotoolbox";
pub const SCENE_DECODER_LIBAVCODEC: &str = "libavcodec";
