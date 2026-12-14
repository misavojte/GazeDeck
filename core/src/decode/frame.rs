//! What the decode subsystem hands onward: a grayscale frame and a raw NAL.

use std::sync::Arc;
use crate::clock::DeviceTime;

use crate::decode::PooledBuffer;

/// A decoded grayscale frame for GPU live view.
pub struct GrayFrame {
    pub data: PooledBuffer,
    pub width: u32,
    pub height: u32,
}

/// Keeps an [`Arc<GrayFrame>`] alive while a `Bytes` borrows its pixels.
struct FrameWire(Arc<GrayFrame>);

impl AsRef<[u8]> for FrameWire {
    fn as_ref(&self) -> &[u8] {
        self.0.data.wire_bytes()
    }
}

impl GrayFrame {
    /// Borrow the wire buffer `[width:u16 LE][height:u16 LE][pixels..]` as refcounted [`Bytes`](bytes::Bytes), no copy. The pooled buffer returns to its [`FramePool`](crate::decode::FramePool) when the last clone drops (copying cost 1.92 MB and an allocation per frame at 1600x1200 @ 30 Hz).
    #[must_use]
    pub fn wire_bytes(self: &Arc<Self>) -> bytes::Bytes {
        bytes::Bytes::from_owner(FrameWire(self.clone()))
    }
}

/// One H.264 NAL unit headed for evidence, Annex B framed (leading `00 00 00 01` included), tagged with its access unit's device-clock timestamp so the recording is remuxable (constant frame rate would drift against `gazes.jsonl.gz`). `unix_ts` is `None` only for parameter sets primed from the SDP `sprop-parameter-sets`.
pub struct RawNal {
    /// Annex B framed, start code included; refcounted view into the reassembler's chunk.
    pub bytes: bytes::Bytes,
    pub unix_ts: Option<DeviceTime>,
    /// The recording splices here: a NAL was dropped upstream (evidence channel full), the stream had a discontinuity before this one, or this is a reconnect's first NAL. In-band, edge-triggered on the first survivor, so `video_index.gap_before` marks the hole.
    pub gap_before: bool,
}
