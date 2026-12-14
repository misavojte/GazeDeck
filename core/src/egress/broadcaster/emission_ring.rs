//! `EmissionRing`, `EchoWindow`, `PacketPool`: what was sent and when, so an echo can be matched to its emission.

use super::*;

/// Emissions a consumer's echo can still be matched to: the newest [`EMISSION_RING_LEN`] `(device_id, device_ts bits, emitted_wall_s)`. Written per packet by the fan-out task, read per echo, under a short lock.
pub(super) struct EmissionRing {
    pub(super) slots: Vec<(u32, u64, f64)>,
    pub(super) next: usize,
}

/// ~5 s of 200 Hz gaze. An echo older than that matches nothing and counts
/// as unmatched, which is the truthful outcome for a consumer that slow.
pub(super) const EMISSION_RING_LEN: usize = 1024;

impl EmissionRing {
    pub(super) fn new() -> Self {
        Self { slots: Vec::with_capacity(EMISSION_RING_LEN), next: 0 }
    }

    #[inline]
    pub(super) fn push(&mut self, device_id: u32, ts_bits: u64, wall_s: f64) {
        if self.slots.len() < EMISSION_RING_LEN {
            self.slots.push((device_id, ts_bits, wall_s));
        } else {
            self.slots[self.next] = (device_id, ts_bits, wall_s);
            self.next = (self.next + 1) % EMISSION_RING_LEN;
        }
    }

    /// Emission stamp of `(device_id, device_ts)`, newest first (an echo is almost always for one of the last few).
    pub(super) fn find(&self, device_id: u32, ts_bits: u64) -> Option<f64> {
        let n = self.slots.len();
        if n == 0 {
            return None;
        }
        let start = if n < EMISSION_RING_LEN { n } else { self.next };
        (0..n)
            .map(|k| self.slots[(start + n - 1 - k) % n])
            .find(|&(d, t, _)| d == device_id && t == ts_bits)
            .map(|(_, _, w)| w)
    }
}

/// Sum, count and max of the echo round trips in the current second; swapped into the published atomics by the fan-out ticker.
#[derive(Default)]
pub(super) struct EchoWindow {
    pub(super) sum_us: f64,
    pub(super) n: u64,
    pub(super) max_us: u64,
}

/// A connection counts as echoing while its last echo is younger than this.
pub(super) const ECHOING_WINDOW: std::time::Duration = std::time::Duration::from_secs(5);

/// Bump-allocator pool for gaze frames: each `build_packet` writes one frame into the current chunk and carves it off with `BytesMut::split_to` (refcount bump, no allocation); a full chunk is replaced, the old storage living until the slowest subscriber drops its last `Bytes`. 200 allocator hits/s become well under one.
pub(super) struct PacketPool {
    pub(super) chunk: BytesMut,
}

impl PacketPool {
    pub(super) fn new() -> Self {
        Self { chunk: BytesMut::with_capacity(POOL_CHUNK_BYTES) }
    }

    /// Write one `gazedeck-gaze/1` frame: header, then the profile's surface records in order, every field f64 LE in `wire_fields!` order. Zero allocations in steady state.
    #[inline]
    pub(super) fn build_packet(&mut self, s: &BroadcastPacket) -> Bytes {
        let len = s.frame_bytes();
        if self.chunk.capacity() < len {
            // Drop our handle to the exhausted chunk; subscribers' pieces keep its storage alive.
            self.chunk = BytesMut::with_capacity(POOL_CHUNK_BYTES);
        }
        s.header.write_le(&mut self.chunk);
        for r in &s.records[..usize::from(s.surfaces).min(s.records.len())] {
            r.write_le(&mut self.chunk);
        }
        self.chunk.split_to(len).freeze()
    }
}
