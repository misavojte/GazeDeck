//! H.264 NAL unit reassembly from RTP payloads (RFC 6184), independent of the RTSP plumbing.

use bytes::{Bytes, BytesMut};

/// Annex B start code on every emitted NAL, so consumers pass bytes straight to a decoder or disk.
pub const START_CODE: [u8; 4] = [0x00, 0x00, 0x00, 0x01];

/// Reassembly chunk size. NALs are carved off one reused `BytesMut` with `split().freeze()` (refcount split, no copy): 1 MB holds ~25-50 slices at 1600x1200 (keyframe slices 50-200 KB). A chunk is freed only when every `Bytes` carved from it has dropped, so a slow evidence writer pins chunks: 2048 queued NALs pin ~40 chunks.
const CHUNK: usize = 1024 * 1024;

/// Hard ceiling on one in-progress FU-A NAL, start code included: a sender need not terminate a fragmentation unit, so an unbroken run of middle fragments would grow the chunk without bound. Past this the NAL is abandoned and the gate re-arms at the next IDR. 4 MB is ~20x the largest keyframe slice measured.
const MAX_ASSEMBLED_NAL: usize = 4 * 1024 * 1024;

/// Reassembles H.264 NAL units from RTP payloads: single NAL (1-23), STAP-A (24), FU-A (28). Emitted NALs are Annex B `Bytes` views into a reused chunk, nothing copied.
pub struct H264Reassembler {
    /// Bump-allocated output chunk. The NAL being assembled (if any) sits at the front, 0 to `chunk.len()`.
    chunk: BytesMut,
    assembling: bool,
}

impl H264Reassembler {
    #[must_use]
    pub fn new() -> Self {
        Self {
            chunk: BytesMut::with_capacity(CHUNK),
            assembling: false,
        }
    }

    /// Drop any half-assembled fragment. Call on a known discontinuity (loss, reconnect): it can never complete correctly.
    pub fn reset(&mut self) {
        // Abandons in-progress bytes without moving the chunk window: NALs already split off stay valid.
        self.chunk.clear();
        self.assembling = false;
    }

    /// Room for `additional` more bytes without reallocating mid-NAL. When exhausted, take a fresh chunk; `reserve` carries any in-progress fragment across.
    fn reserve(&mut self, additional: usize) {
        if self.chunk.capacity() - self.chunk.len() < additional {
            self.chunk.reserve(additional.max(CHUNK));
        }
    }

    fn begin_nal(&mut self, expected_payload: usize) {
        self.reserve(START_CODE.len() + expected_payload);
        self.chunk.extend_from_slice(&START_CODE);
    }

    fn take_nal(&mut self) -> Bytes {
        self.chunk.split().freeze()
    }

    /// Feed an RTP payload, appending complete NALs to `out` (an out-param: most packets produce nothing, and a fresh `Vec` cost an allocation per packet).
    pub fn feed(&mut self, payload: &[u8], out: &mut Vec<Bytes>) {
        if payload.is_empty() {
            return;
        }

        let nal_type = payload[0] & 0x1F;

        // A complete packet while a FU-A is open means the FU-A's end fragment was lost (RFC 6184 forbids interleaving). Discard the partial so a later orphan fragment cannot splice onto it.
        if nal_type != 28 && self.assembling {
            self.reset();
        }

        match nal_type {
            1..=23 => {
                self.begin_nal(payload.len());
                self.chunk.extend_from_slice(payload);
                out.push(self.take_nal());
            }

            24 => {
                let mut offset = 1; // skip STAP-A header byte
                while offset + 2 <= payload.len() {
                    let size =
                        u16::from_be_bytes([payload[offset], payload[offset + 1]]) as usize;
                    offset += 2;
                    if size > 0 && offset + size <= payload.len() {
                        self.begin_nal(size);
                        self.chunk
                            .extend_from_slice(&payload[offset..offset + size]);
                        out.push(self.take_nal());
                    }
                    offset += size;
                }
            }

            28 if payload.len() >= 2 => {
                let start = (payload[1] & 0x80) != 0;
                let end = (payload[1] & 0x40) != 0;
                let nal_type_inner = payload[1] & 0x1F;

                if start {
                    self.chunk.clear();
                    self.begin_nal(payload.len());
                    let nal_header = (payload[0] & 0xE0) | nal_type_inner;
                    self.chunk.extend_from_slice(&[nal_header]);
                    self.chunk.extend_from_slice(&payload[2..]);
                    self.assembling = true;
                } else if self.assembling {
                    // Refuse to keep growing for a sender that never ends the unit. Same outcome as a lost end fragment: the caller re-syncs at the next IDR.
                    if self.chunk.len() + payload.len() > MAX_ASSEMBLED_NAL {
                        self.reset();
                        return;
                    }
                    self.reserve(payload.len());
                    self.chunk.extend_from_slice(&payload[2..]);
                }

                if end && self.assembling {
                    self.assembling = false;
                    out.push(self.take_nal());
                }
            }

            _ => {}
        }
    }
}

impl Default for H264Reassembler {
    fn default() -> Self {
        Self::new()
    }
}

/// Does this RTP payload begin an IDR NAL? Marks a catch-up point in a backlog: decoding can resume there after dropping older packets (an IDR references nothing).
#[must_use]
pub fn payload_starts_idr(payload: &[u8]) -> bool {
    match payload.first().map(|b| b & 0x1F) {
        Some(5) => true,
        Some(28) => {
            payload.len() >= 2 && (payload[1] & 0x80) != 0 && (payload[1] & 0x1F) == 5
        }
        Some(24) => {
            let mut off = 1;
            while off + 2 <= payload.len() {
                let size = u16::from_be_bytes([payload[off], payload[off + 1]]) as usize;
                off += 2;
                if size > 0 && off < payload.len() && (payload[off] & 0x1F) == 5 {
                    return true;
                }
                off += size;
            }
            false
        }
        _ => false,
    }
}

/// Is this RTP payload a bare SPS (7) or PPS (8)? Parameter sets right before an IDR must survive a catch-up jump.
#[must_use]
pub fn payload_is_parameter_set(payload: &[u8]) -> bool {
    matches!(payload.first().map(|b| b & 0x1F), Some(7 | 8))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(r: &mut H264Reassembler, payload: &[u8]) -> Vec<Bytes> {
        let mut out = Vec::new();
        r.feed(payload, &mut out);
        out
    }

    fn body(nal: &Bytes) -> &[u8] {
        &nal[START_CODE.len()..]
    }

    #[test]
    fn passes_through_single_nal() {
        let mut r = H264Reassembler::new();
        let nal = [0x65, 0xAA, 0xBB]; // type 5 (IDR slice)
        let out = feed(&mut r, &nal);
        assert_eq!(out.len(), 1);
        assert_eq!(body(&out[0]), &nal);
    }

    #[test]
    fn emitted_nals_carry_the_start_code() {
        let mut r = H264Reassembler::new();
        let out = feed(&mut r, &[0x65, 0xAA]);
        assert_eq!(&out[0][..4], &START_CODE);
        assert_eq!(out[0].len(), 4 + 2);
    }

    #[test]
    fn empty_payload_yields_nothing() {
        let mut r = H264Reassembler::new();
        assert!(feed(&mut r, &[]).is_empty());
    }

    #[test]
    fn unknown_nal_type_yields_nothing() {
        let mut r = H264Reassembler::new();
        assert!(feed(&mut r, &[0x1E, 0xAA]).is_empty());
    }

    #[test]
    fn reassembles_fua_fragments() {
        // FU indicator: NRI=3, type=28  -> (3<<5) | 28 = 0x7C
        // FU header (start, inner type 5): (1<<7) | 5 = 0x85
        // FU header (middle): 0x05
        // FU header (end): (1<<6) | 5 = 0x45
        let mut r = H264Reassembler::new();
        assert!(feed(&mut r, &[0x7C, 0x85, 0xAA, 0xBB]).is_empty());
        assert!(feed(&mut r, &[0x7C, 0x05, 0xCC]).is_empty());
        let done = feed(&mut r, &[0x7C, 0x45, 0xDD, 0xEE]);
        assert_eq!(done.len(), 1);
        // Reconstructed header: NRI from indicator (0x60) | inner type 5 = 0x65
        assert_eq!(body(&done[0])[0], 0x65);
        assert_eq!(&body(&done[0])[1..], &[0xAA, 0xBB, 0xCC, 0xDD, 0xEE]);
    }

    #[test]
    fn drops_orphan_continuation() {
        let mut r = H264Reassembler::new();
        assert!(feed(&mut r, &[0x7C, 0x05, 0xCC]).is_empty());
        assert!(feed(&mut r, &[0x7C, 0x45, 0xDD]).is_empty());
    }

    #[test]
    fn interrupted_fua_is_discarded_by_complete_packet() {
        let mut r = H264Reassembler::new();
        // FU-A start, end fragment lost, then a complete single NAL: emitted as-is, partial discarded.
        assert!(feed(&mut r, &[0x7C, 0x85, 0xAA, 0xBB]).is_empty());
        let sps = [0x67, 0x11, 0x22];
        let out = feed(&mut r, &sps);
        assert_eq!(out.len(), 1);
        assert_eq!(body(&out[0]), &sps);
        // An orphan end fragment must now be ignored, not complete the stale buffer.
        assert!(feed(&mut r, &[0x7C, 0x45, 0xDD]).is_empty());
        assert!(feed(&mut r, &[0x7C, 0x85, 0x01]).is_empty());
        let done = feed(&mut r, &[0x7C, 0x45, 0x02]);
        assert_eq!(done.len(), 1);
        assert_eq!(&body(&done[0])[1..], &[0x01, 0x02]);
    }

    #[test]
    fn reset_discards_partial_fragment() {
        let mut r = H264Reassembler::new();
        assert!(feed(&mut r, &[0x7C, 0x85, 0xAA]).is_empty());
        r.reset();
        assert!(feed(&mut r, &[0x7C, 0x45, 0xBB]).is_empty());
    }

    #[test]
    fn payload_starts_idr_variants() {
        assert!(payload_starts_idr(&[0x65, 0x01])); // single NAL type 5
        assert!(!payload_starts_idr(&[0x61, 0x01])); // non-IDR slice
        assert!(payload_starts_idr(&[0x7C, 0x85, 0x01])); // FU-A start, inner 5
        assert!(!payload_starts_idr(&[0x7C, 0x05, 0x01])); // FU-A middle
        assert!(!payload_starts_idr(&[0x7C, 0x81, 0x01])); // FU-A start, inner 1
        let mut stap = vec![0x78];
        stap.extend_from_slice(&2_u16.to_be_bytes());
        stap.extend_from_slice(&[0x67, 0x00]);
        stap.extend_from_slice(&1_u16.to_be_bytes());
        stap.extend_from_slice(&[0x65]);
        assert!(payload_starts_idr(&stap));
        assert!(!payload_starts_idr(&[]));
    }

    #[test]
    fn payload_is_parameter_set_matches_sps_pps_only() {
        assert!(payload_is_parameter_set(&[0x67, 0x00])); // SPS
        assert!(payload_is_parameter_set(&[0x68, 0x00])); // PPS
        assert!(!payload_is_parameter_set(&[0x65, 0x00])); // IDR
        assert!(!payload_is_parameter_set(&[]));
    }

    #[test]
    fn stap_a_skips_zero_size_entries() {
        let mut payload = vec![0x78];
        payload.extend_from_slice(&0_u16.to_be_bytes()); // zero-size entry
        payload.extend_from_slice(&2_u16.to_be_bytes());
        payload.extend_from_slice(&[0x68, 0x03]);

        let mut r = H264Reassembler::new();
        let nals = feed(&mut r, &payload);
        assert_eq!(nals.len(), 1);
        assert_eq!(body(&nals[0]), &[0x68, 0x03]);
    }

    #[test]
    fn stap_a_splits_aggregated_nals() {
        // STAP-A header: NRI=3, type=24 -> 0x78
        let mut payload = vec![0x78];
        payload.extend_from_slice(&3_u16.to_be_bytes());
        payload.extend_from_slice(&[0x65, 0x01, 0x02]);
        payload.extend_from_slice(&2_u16.to_be_bytes());
        payload.extend_from_slice(&[0x68, 0x03]);

        let mut r = H264Reassembler::new();
        let nals = feed(&mut r, &payload);
        assert_eq!(nals.len(), 2);
        assert_eq!(body(&nals[0]), &[0x65, 0x01, 0x02]);
        assert_eq!(body(&nals[1]), &[0x68, 0x03]);
    }

    // ── chunk invariants ────────────────────────────────────────────────

    /// Pin the bump-allocator contract: consecutive NALs land contiguously in one chunk. A per-NAL `Vec` regression passes every content test but reinstates an allocation per NAL.
    #[test]
    fn consecutive_nals_share_one_chunk() {
        let mut r = H264Reassembler::new();
        let a = feed(&mut r, &[0x65, 0x01, 0x02]).remove(0);
        let b = feed(&mut r, &[0x65, 0x03, 0x04]).remove(0);
        assert_eq!(
            b.as_ptr() as usize,
            a.as_ptr() as usize + a.len(),
            "consecutive NALs must be contiguous in one chunk"
        );
    }

    /// A NAL already handed downstream keeps reading correctly after the reassembler moves on, including across a chunk rollover.
    #[test]
    fn emitted_nals_survive_chunk_rollover() {
        let mut r = H264Reassembler::new();
        let early = feed(&mut r, &[0x65, 0xDE, 0xAD]).remove(0);

        let big = vec![0x61u8; 64 * 1024];
        for _ in 0..(CHUNK / big.len()) * 2 + 4 {
            let _ = feed(&mut r, &big);
        }

        assert_eq!(&early[..4], &START_CODE);
        assert_eq!(body(&early), &[0x65, 0xDE, 0xAD]);
    }

    /// An FU-A run that never terminates must not grow memory without limit: past `MAX_ASSEMBLED_NAL` the partial NAL is abandoned.
    #[test]
    fn unterminated_fua_run_is_capped() {
        let mut r = H264Reassembler::new();
        let mut out = Vec::new();

        let mut start = vec![0x7C, 0x85];
        start.extend(std::iter::repeat_n(0xAAu8, 4096));
        let mut middle = vec![0x7C, 0x05];
        middle.extend(std::iter::repeat_n(0xAAu8, 4096));

        r.feed(&start, &mut out);
        for _ in 0..(MAX_ASSEMBLED_NAL / 4096) * 2 {
            r.feed(&middle, &mut out);
        }

        assert!(out.is_empty(), "an unterminated run must complete no NAL");
        assert!(
            r.chunk.len() <= MAX_ASSEMBLED_NAL,
            "in-progress NAL grew past the cap: {} bytes",
            r.chunk.len()
        );
        assert!(!r.assembling, "reassembler must be idle after the cap trips");

        assert!(feed(&mut r, &[0x7C, 0x85, 0x01]).is_empty());
        let done = feed(&mut r, &[0x7C, 0x45, 0x02]);
        assert_eq!(done.len(), 1);
        assert_eq!(&body(&done[0])[1..], &[0x01, 0x02]);
    }

    /// Mid-FU-A fragments complete nothing, so push nothing into the caller's reused buffer.
    #[test]
    fn incomplete_fragments_push_nothing() {
        let mut r = H264Reassembler::new();
        let mut out = Vec::new();
        r.feed(&[0x7C, 0x85, 0xAA], &mut out);
        r.feed(&[0x7C, 0x05, 0xBB], &mut out);
        assert!(out.is_empty());
        r.feed(&[0x7C, 0x45, 0xCC], &mut out);
        assert_eq!(out.len(), 1);
    }
}
