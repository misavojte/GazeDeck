//! `LiveHandle`: the running per-device flow, and how to stop it.

use super::*;

/// Dropping it does NOT stop the flow; call [`LiveHandle::stop`].
pub struct LiveHandle {
    pub(super) stop_tx: Option<oneshot::Sender<()>>,
    /// Gaze count; the throughput ticker reads and resets it once per second.
    pub gaze_counter: Arc<AtomicU64>,
    /// Frames that completed AprilTag/PnP (same contract).
    pub video_counter: Arc<AtomicU64>,
    /// Decoded frames the detection worker skipped (`source_seq` gaps).
    pub video_skip_counter: Arc<AtomicU64>,
    pub(super) join_video: JoinHandle<()>,
    pub(super) join_gaze: JoinHandle<()>,
}

impl LiveHandle {
    /// Signal both worker tasks to stop. Idempotent.
    pub fn stop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }

    /// Await shutdown of both tasks; call [`stop`](Self::stop) first.
    pub async fn join(self) {
        let _ = self.join_video.await;
        let _ = self.join_gaze.await;
    }

    /// Has the stop signal been consumed? Tests only.
    #[must_use] 
    pub fn is_stopped(&self) -> bool {
        self.stop_tx.is_none()
    }
}
