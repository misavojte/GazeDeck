//! `PoseRing`: the last `POSE_RING_LEN` accepted poses, searched by device time.

use super::*;

/// Ascending accepted poses. Array, not `VecDeque`: push is 30 Hz, the 200 Hz read wants a contiguous slice.
pub(super) struct PoseRing {
    pub(super) buf: [SurfacePose; POSE_RING_LEN],
    pub(super) len: usize,
}

impl PoseRing {
    pub(super) const fn new() -> Self {
        Self { buf: [SurfacePose::ZERO; POSE_RING_LEN], len: 0 }
    }

    /// Caller guarantees `pose.device_ts` exceeds every retained entry's.
    pub(super) fn push(&mut self, pose: SurfacePose) {
        if self.len == POSE_RING_LEN {
            self.buf.rotate_left(1);
            self.buf[POSE_RING_LEN - 1] = pose;
        } else {
            self.buf[self.len] = pose;
            self.len += 1;
        }
    }

    pub(super) fn as_slice(&self) -> &[SurfacePose] {
        &self.buf[..self.len]
    }

    pub(super) fn newest(&self) -> Option<&SurfacePose> {
        self.as_slice().last()
    }

    /// Newest pose at or before `ts`, oldest strictly after it; either may be absent.
    pub(super) fn bracket(&self, ts: DeviceTime) -> (Option<&SurfacePose>, Option<&SurfacePose>) {
        let mut before = None;
        for p in self.as_slice() {
            if p.device_ts <= ts {
                before = Some(p);
            } else {
                return (before, Some(p));
            }
        }
        (before, None)
    }
}
