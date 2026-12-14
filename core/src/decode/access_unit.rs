//! Access-unit accumulation: NAL types, the keyframe gate, `AuClose`, the markerless-stream fallback, `annex_b_nal_bodies`.


pub(super) const NAL_IDR: u8 = 5;
pub(super) const NAL_SPS: u8 = 7;
pub(super) const NAL_PPS: u8 = 8;

/// Units closed by the next frame's first slice with no marker seen on the connection, before the stream is judged markerless and the per-AU decoder retired for the activation (one second of frames).
pub(crate) const AU_MARKERLESS_FRAMES: u64 = 30;

/// What closed the access unit.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AuClose {
    /// The RTP marker bit: the frame's last packet; no added delay.
    Marker,
    /// The next frame's first slice: the marker was lost or never set; a frame interval late.
    NextFrame,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FallbackScope {
    Connection,
    /// The rest of the activation: the cause is the stream (reorders, no marker), and a reconnect must not pay discovery again (a second of late frames, then a GOP with no poses).
    Activation,
}

/// Keyframe-gate decision for one NAL: SPS 7, PPS 8 and SEI 6 always pass; while awaiting an IDR, coded slices (1-4) are withheld (no references).
pub(super) fn gate_allows(nal_type: u8, awaiting_idr: bool) -> bool {
    !awaiting_idr || !matches!(nal_type, 1..=4)
}

/// Split an Annex B byte string into NAL bodies (start codes stripped).
#[must_use]
pub fn annex_b_nal_bodies(stream: &[u8]) -> Vec<&[u8]> {
    let mut starts: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i + 3 <= stream.len() {
        if stream[i] == 0 && stream[i + 1] == 0 {
            if stream[i + 2] == 1 {
                starts.push((i, i + 3));
                i += 3;
                continue;
            }
            if i + 4 <= stream.len() && stream[i + 2] == 0 && stream[i + 3] == 1 {
                starts.push((i, i + 4));
                i += 4;
                continue;
            }
        }
        i += 1;
    }
    starts
        .iter()
        .enumerate()
        .map(|(k, &(_, body))| {
            let end = starts.get(k + 1).map_or(stream.len(), |&(s, _)| s);
            &stream[body..end]
        })
        .collect()
}

pub use crate::recording_format::DecodeConfig;

impl Default for DecodeConfig {
    fn default() -> Self {
        Self { au_markerless_frames: AU_MARKERLESS_FRAMES }
    }
}
