//! Validation episodes being scored right now: [`ScoringInFlight`]. `validation_complete` takes its episode out of the session, then scores on the blocking pool; a stop in that gap must not close the recording under it (artefact, lag and journal row belong to the recording). `stop_recording` waits on [`ScoringInFlight::idle`] after taking the recording out, so no new complete can start.

use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug, Default)]
pub struct ScoringInFlight {
    count: AtomicUsize,
    done: tokio::sync::Notify,
}

impl ScoringInFlight {
    /// Counts one complete until the guard drops. Called under the orchestrator lock in the section that found the recording, so a later stop sees the count.
    pub(crate) fn enter<'a>(&'a self, episode_id: &'a str) -> ScoringGuard<'a> {
        self.count.fetch_add(1, Ordering::SeqCst);
        ScoringGuard { flight: self, episode_id }
    }

    pub(crate) async fn idle(&self) {
        loop {
            let done = self.done.notified();
            tokio::pin!(done);
            // Registered before the check, so a guard dropped in between still wakes this wait.
            done.as_mut().enable();
            if self.count.load(Ordering::SeqCst) == 0 {
                return;
            }
            done.await;
        }
    }
}

/// One complete in flight; dropping it (also on error or a dropped future) ends the count.
pub(crate) struct ScoringGuard<'a> {
    flight: &'a ScoringInFlight,
    episode_id: &'a str,
}

impl ScoringGuard<'_> {
    /// The episode being scored: what its lag is journalled under.
    pub(crate) fn episode_id(&self) -> &str {
        self.episode_id
    }
}

impl Drop for ScoringGuard<'_> {
    fn drop(&mut self) {
        self.flight.count.fetch_sub(1, Ordering::SeqCst);
        self.flight.done.notify_waiters();
    }
}
