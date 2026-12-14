//! `ReconnectOrder`: one per G3, so a reconnect starts after the unit's previous RTSP session is closed.

use std::sync::Arc;

/// How long a connect waits for the previous session to close (microseconds after the pump's abort, after the backoff's 500 ms): only a held session reaches this bound, past it the connect goes ahead, so a leak delays a reconnect and never stops it.
const RECONNECT_ORDER_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Per-device reconnect order: the live session holds the one permit and the next connect waits for it, so a reconnect starts only after the previous TEARDOWN was written (`TobiiSession`'s drop). One per device, so G3s never wait on each other; the TEARDOWN's reply is never awaited. Best effort after a leak: a connect that went ahead holds no permit.
#[derive(Clone)]
pub struct ReconnectOrder(Arc<tokio::sync::Semaphore>);

impl ReconnectOrder {
    pub(super) fn new() -> Self {
        Self(Arc::new(tokio::sync::Semaphore::new(1)))
    }

    /// Wait for the previous session to be gone, then hold the turn for the next; `None` after [`RECONNECT_ORDER_WAIT`] (logged, the connect goes ahead without a turn).
    pub(super) async fn wait_turn(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        match tokio::time::timeout(RECONNECT_ORDER_WAIT, self.0.clone().acquire_owned()).await {
            Ok(Ok(turn)) => Some(turn),
            _ => {
                log::warn!(
                    "[tobii] the previous RTSP session of this unit is still alive after {} s; \
                     connecting without waiting for its TEARDOWN",
                    RECONNECT_ORDER_WAIT.as_secs()
                );
                None
            }
        }
    }
}
