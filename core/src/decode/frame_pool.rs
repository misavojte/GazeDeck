//! Reusable frame buffers for the decode path: a luma plane is ~2 MB every 33 ms at 1600x1200. `PooledBuffer` returns its vector on drop; a buffer whose pool is gone (or from `standalone`) frees.

use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use parking_lot::Mutex;

/// A bounded pool of reusable frame buffer vectors; `capacity` is the number retained on release.
///
/// The cap does not bite in steady state (`steady_state_costs_no_cold_acquires`; measured: 7 allocations at warm-up, none over 500 frames). It bites on a transition (client disconnect, reconnect, resolution change) releasing several buffers at once: the next rise pays ~2 MB of cold allocation and page faults per buffer on the decode thread. Sizing the cap to in-flight makes that free.
#[derive(Clone, Debug)]
pub struct FramePool(Arc<PoolInner>);

#[derive(Debug)]
struct PoolInner {
    buffers: Mutex<Vec<Vec<u8>>>,
    /// Exceeded means dropped and re-allocated.
    capacity: usize,
    /// Acquires that found the pool empty and allocated. Non-zero in steady state means `capacity` is below in-flight.
    cold: AtomicU64,
}

impl Default for FramePool {
    fn default() -> Self {
        Self::new(DEFAULT_POOL_BUFFERS)
    }
}

impl FramePool {
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self(Arc::new(PoolInner {
            buffers: Mutex::new(Vec::with_capacity(capacity)),
            capacity,
            cold: AtomicU64::new(0),
        }))
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.buffers.lock().len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.buffers.lock().is_empty()
    }

    /// Acquires that had to allocate; see `PoolInner::cold`.
    #[must_use]
    pub fn cold_acquires(&self) -> u64 {
        self.0.cold.load(Ordering::Relaxed)
    }

    pub fn acquire(&self, required_capacity: usize) -> PooledBuffer {
        let mut data = match self.0.buffers.lock().pop() {
            Some(buf) => buf,
            None => {
                self.0.cold.fetch_add(1, Ordering::Relaxed);
                Vec::new()
            }
        };
        data.clear();
        if data.capacity() < required_capacity {
            data.reserve(required_capacity - data.capacity());
        }
        data.extend_from_slice(&[0u8; 4]);
        PooledBuffer {
            data: Some(data),
            pool: Some(self.clone()),
        }
    }

    fn release(&self, mut buf: Vec<u8>) {
        buf.clear();
        let mut guard = self.0.buffers.lock();
        if guard.len() < self.0.capacity {
            guard.push(buf);
        }
    }
}

/// Buffers a running scene pipeline holds at once, hence the pool's default retention: one being filled, the preview `watch`, `frame_ws`'s `watch`, the detection `watch`, the worker's clone, and a client frame in tungstenite's write buffer. Six, so a transition releasing the whole set retains all of it (11.5 MB per device).
pub const DEFAULT_POOL_BUFFERS: usize = 6;

/// Pixel memory that recycles its backing `Vec<u8>` into `FramePool` on drop.
pub struct PooledBuffer {
    /// `pub(super)` so `decode::gray` can fill it in place.
    pub(super) data: Option<Vec<u8>>,
    pool: Option<FramePool>,
}

impl PooledBuffer {
    #[must_use]
    pub fn standalone(data: Vec<u8>) -> Self {
        let mut full_data = Vec::with_capacity(4 + data.len());
        full_data.extend_from_slice(&[0u8; 4]);
        full_data.extend_from_slice(&data);
        Self {
            data: Some(full_data),
            pool: None,
        }
    }

    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        match &self.data {
            Some(d) if d.len() >= 4 => &d[4..],
            Some(d) => d,
            None => &[],
        }
    }

    /// The full wire buffer `[width:u16 LE][height:u16 LE][pixels..]`, including the 4-byte header `as_slice` skips; the exact bytes `frame_ws` sends.
    #[must_use]
    pub fn wire_bytes(&self) -> &[u8] {
        self.data.as_deref().unwrap_or(&[])
    }
}

impl std::fmt::Debug for PooledBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PooledBuffer")
            .field("len", &self.len())
            .field("capacity", &self.data.as_ref().map_or(0, Vec::capacity))
            .finish()
    }
}

impl Deref for PooledBuffer {
    type Target = [u8];
    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl AsRef<[u8]> for PooledBuffer {
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl Drop for PooledBuffer {
    fn drop(&mut self) {
        if let (Some(buf), Some(pool)) = (self.data.take(), self.pool.take()) {
            pool.release(buf);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steady_state_costs_no_cold_acquires() {
        const FRAME: usize = 4 + 1600 * 1200;
        let pool = FramePool::default();
        let mut live: std::collections::VecDeque<PooledBuffer> = std::collections::VecDeque::new();

        for _ in 0..=DEFAULT_POOL_BUFFERS {
            live.push_back(pool.acquire(FRAME));
            if live.len() > DEFAULT_POOL_BUFFERS {
                live.pop_front();
            }
        }
        let after_warmup = pool.cold_acquires();

        for _ in 0..500 {
            live.push_back(pool.acquire(FRAME));
            if live.len() > DEFAULT_POOL_BUFFERS {
                live.pop_front();
            }
        }
        assert_eq!(
            pool.cold_acquires(),
            after_warmup,
            "a pipeline holding a steady number of frames must allocate only during warm-up",
        );
        println!("COLD warmup={after_warmup} steady_extra=0 over 500 frames");
    }

    #[test]
    fn capacity_is_the_retention_cap() {
        let pool = FramePool::new(6);
        let bufs: Vec<_> = (0..6).map(|_| pool.acquire(1024)).collect();
        drop(bufs);
        assert_eq!(pool.len(), 6, "all six released buffers are retained");

        let small = FramePool::new(2);
        let bufs: Vec<_> = (0..5).map(|_| small.acquire(1024)).collect();
        drop(bufs);
        assert_eq!(small.len(), 2, "and a smaller pool keeps only what it was sized for");
    }
}
