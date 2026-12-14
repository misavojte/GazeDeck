//! `DeviceDone`: resolves when a device task is gone and its driver has dropped every session.

use tokio::sync::watch;

/// Held by a device task for its whole life. Never sends: its drop is the signal, so every exit path (stop, early return, panic, dropped runtime) reports itself.
pub struct DoneSignal(#[allow(dead_code)] watch::Sender<()>);

/// The waiting side. Cloneable; waiting on a clone consumes nothing, so an activation and a shutdown can wait on the same predecessor.
#[derive(Clone)]
pub struct DeviceDone(watch::Receiver<()>);

impl DeviceDone {
    #[must_use]
    pub fn pair() -> (DoneSignal, Self) {
        let (tx, rx) = watch::channel(());
        (DoneSignal(tx), Self(rx))
    }

    /// Waits until the signal is dropped. Unbounded: the caller carries the bound. Safe to call again.
    pub async fn wait(&mut self) {
        // Nothing is ever sent, so `changed` returns `Err` exactly when the signal is gone.
        while self.0.changed().await.is_ok() {}
    }

    #[must_use]
    pub fn is_done(&self) -> bool {
        self.0.has_changed().is_err()
    }
}

/// How long an activation waits for the previous incarnation of the same device to unwind. Derived from where a stopping task can be parked: `DeviceTask::run` polls its stop signal continuously in its select loop, so the delay is in the awaits before it: `start_driver` (one HTTP probe bounded by the client's timeout: 5 s Neon `/api/status`, 3 s G3 `/rest/system`), `PreviewServer::start` (loopback bind), and `handle.join()` (two tasks selecting on the same stop). 5 s is the bound, 10 s is that doubled for a scheduler stall; the per-sensor 15 s silence timeouts live in driver tasks cancelled by the driver's own stop and do not enter.
/// Bounded on purpose: an unbounded wait would turn one wedged socket into a permanently dead activate button, worse than the duplicate-row risk it guards. On expiry the activation proceeds and says so.
/// Also waits for the driver's `finished` (every RTSP session dropped, TEARDOWN written); a stopped stream drops its session within milliseconds, so the bound is unchanged.
pub(crate) const TEARDOWN_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// How long `GazeDeck::shutdown` waits, after the recording is closed, for every stopped device to finish before the process exits under it. One deadline for all devices. A task parked in `start_driver` (up to 5 s) has opened no RTSP session, so giving up loses no TEARDOWN. Short because the footer is on disk and a closing window must not hang: Windows allows a console about 5 s after a close event.
pub(crate) const SHUTDOWN_TEARDOWN_WAIT: std::time::Duration = std::time::Duration::from_secs(1);
