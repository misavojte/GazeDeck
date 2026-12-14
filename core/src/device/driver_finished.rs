//! `DriverFinished`: resolves once every session an activation opened has been dropped.
//! Stop is cancellation: the supervisor drops the attempt, the pump aborts its reader, and the session drops later on whichever worker runs it (`RtspSession::drop` writes TEARDOWN). Nothing joins that drop, so every session owner holds a [`FinishedGuard`] and the receiver resolves when the last is gone.

use tokio::sync::mpsc;

/// Held by every owner of an activation's sessions (each stream task, each pump source, declared after the session so the session drops first). Never sends: its drop is the signal.
#[derive(Clone)]
pub struct FinishedGuard(#[allow(dead_code)] mpsc::Sender<()>);

/// Resolves when every [`FinishedGuard`] of its pair is dropped: what the application waits on before calling a device torn down. Aux tasks hold no guard: a slow one must not hold shutdown.
pub struct DriverFinished(mpsc::Receiver<()>);

impl DriverFinished {
    /// Only way to make a pair; nothing can resolve the handle except dropping every guard.
    #[must_use]
    pub fn pair() -> (FinishedGuard, Self) {
        let (tx, rx) = mpsc::channel(1);
        (FinishedGuard(tx), Self(rx))
    }

    /// Wait until every guard is gone. Unbounded: the waiters carry the bounds.
    pub async fn wait(mut self) {
        // No guard ever sends, so `recv` returns `None` exactly when the last guard drops.
        while self.0.recv().await.is_some() {}
    }
}
