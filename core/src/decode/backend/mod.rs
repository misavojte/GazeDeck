//! What: the per-access-unit decoders behind one alias (VideoToolbox on macOS, libavcodec on Windows/Linux) and openh264, the per-NAL fallback.
//! In: one access unit at a time.
//! Out: `AuOutcome` with a grayscale frame, or `AuError` and a fallback.
//! Records: which decoder ran, into the footer (`scene_decoder*`).
//!
//! `AuDecoder` (this platform's per-access-unit decoder) with `AuOutcome`, `AuError` and `Decoders`, the seam.

#[cfg(target_os = "macos")]
pub mod videotoolbox;
pub mod libav;
mod openh264;

pub use openh264::Openh264Decoder;


use std::fmt;
use crate::decode::PooledBuffer;

/// The platform's per-access-unit decoder: one concrete type per platform, never boxed.
#[cfg(target_os = "macos")]
pub use crate::decode::backend::videotoolbox::VtDecoder as AuDecoder;
#[cfg(not(target_os = "macos"))]
pub use crate::decode::backend::libav::AvDecoder as AuDecoder;

#[cfg(target_os = "macos")]
pub const AU_DECODER_NAME: &str = crate::decode::SCENE_DECODER_VIDEOTOOLBOX;
#[cfg(not(target_os = "macos"))]
pub const AU_DECODER_NAME: &str = crate::decode::SCENE_DECODER_LIBAVCODEC;

/// What one synchronous access-unit decode produced; same vocabulary for every decoder.
#[derive(Debug)]
pub enum AuOutcome {
    Frame(PooledBuffer, u32, u32),
    /// Ran but delivered no picture (none in the unit, or dropped). Stream continues.
    NoFrame,
    /// The call did not deliver the frame it submitted (kept it, or released an earlier one): the stream is reordered and every later picture a frame interval late. The decoder retires itself; the caller moves to openh264.
    Withheld,
}

/// A failed access-unit decode, split by what it says about the future.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuError {
    /// Bad slice data: re-arm the keyframe gate and continue on this decoder.
    Data(i32),
    Session(i32),
    /// The decoder retired itself after a withheld frame or session error and refuses further work.
    Retired,
}

impl fmt::Display for AuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Data(s) => write!(f, "bad data (status {s})"),
            Self::Session(s) => write!(f, "session error (status {s})"),
            Self::Retired => f.write_str("decoder retired"),
        }
    }
}

/// The decoders behind one pipeline. openh264 is always present (fallback target, sole decoder on a host without another). Static dispatch, one `Option` test per NAL.
pub(crate) struct Decoders {
    pub(super) software: ::openh264::decoder::Decoder,
    pub(super) au: Option<AuDecoder>,
    /// The per-access-unit decoder was refused for this pipeline (none available, session-level failure, or a stream that needs reordering). Not retried within a connection; a reconnect builds a fresh pipeline.
    pub(super) au_refused: bool,
}
