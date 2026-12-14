//! Reconnect/backoff supervision and the RTCP-staleness watchdog shared by every driver's stream tasks.


use futures_util::future::BoxFuture;
use tokio::sync::broadcast;

use crate::device::{DeviceTelemetry, DriverError};
use crate::logging::{DeviceLogFn, emit_link_log};


use super::rtp_pump::*;

#[path = "supervisor_tests.rs"]
#[cfg(test)]
mod tests;

/// SR-staleness threshold for the RTCP watchdog: WARN when no Sender Report has landed on a media for this long.
///
/// Measured (Neon, one session, 2 min 33 s, from the reports' NTP fields in `footer.json` `clock_sync`): mean SR interval 3.0007 s gaze, 3.0131 s video; worst SR age 2.638 s gaze, 2.805 s video. True cadence is 3 s, so 12 s is four missed reports. Kept: one device, one network, no recorded stale episode; a sample with no negatives does not justify tightening. To move it to ~9 s: the same figure from a second device on a congested network plus a recorded episode where the mapping extrapolated unannounced.
pub(crate) const SYNC_STALE_WARN_SECS: f64 = 12.0;
pub(crate) const WATCHDOG_TICK_MS: u64 = 2_000;

pub(crate) struct SupervisorConfig {
    pub dev_id: u32,
    /// Stream name used in log lines ("gaze", "video", "tobii").
    pub name: &'static str,
    pub initial_delay_ms: u64,
    pub max_delay_ms: u64,
    /// After this many consecutive failures call `refresh` to re-resolve connection state (e.g. re-query `/api/status` if the phone reassigned ports). `None` disables.
    pub refresh_after: Option<u32>,
}

/// Drive one stream with reconnect and exponential backoff. `attempt` runs one connect-and-stream attempt against state `S`: `Ok` ends supervision, a transient `Err` schedules a retry, a fatal one ([`DriverError::is_transient`] `== false`) ends it at once. Stop is cancellation: the in-flight attempt future is dropped, closing its sockets. `refresh` re-resolves the state after `refresh_after` consecutive failures and resets the counter.
///
/// Closures return `BoxFuture`s (one Box per attempt, reconnects are rare): lending async closures are not yet provably `Send` across `tokio::spawn`.
///
/// Every [`crate::device::StreamLink`] transition except `Up` is recorded here on `clock`; `Up` is the driver's, from inside `attempt`.
pub(crate) async fn supervise<'env, S: Clone>(
    cfg: SupervisorConfig,
    mut state: S,
    stop: &mut broadcast::Receiver<()>,
    log: &DeviceLogFn,
    clock: &DeviceTelemetry,
    mut attempt: impl FnMut(S) -> BoxFuture<'env, Result<(), DriverError>>,
    mut refresh: impl FnMut() -> BoxFuture<'env, Option<S>>,
) {
    let mut delay_ms = cfg.initial_delay_ms;
    let mut fails: u32 = 0;
    let mut last_error: Option<String> = None;
    loop {
        let attempt_started = std::time::Instant::now();
        clock.link_connecting(cfg.name, fails + 1, last_error.clone());
        tokio::select! {
            _ = stop.recv() => return,
            res = attempt(state.clone()) => match res {
                Ok(()) => return,
                Err(e) if !e.is_transient() => {
                    clock.link_failed(cfg.name, e.to_string());
                    emit_link_log(
                        log,
                        cfg.dev_id,
                        "ERROR",
                        &format!("{} stream failed: {e}; not retrying (fatal)", cfg.name),
                    );
                    return;
                }
                Err(e) => {
                    // An attempt that streamed healthily before dropping is a fresh failure: reset the backoff so a blip after hours of streaming retries in ~initial_delay, not the accumulated max_delay.
                    if attempt_started.elapsed()
                        >= std::time::Duration::from_secs(STABILITY_RESET_SECS)
                    {
                        delay_ms = cfg.initial_delay_ms;
                        fails = 0;
                    }
                    fails += 1;
                    let reason = e.to_string();
                    let was_up = clock.is_stream_up(cfg.name);
                    clock.link_down(cfg.name, fails, reason.clone());
                    last_error = Some(reason);
                    // A first attempt ending before the stream delivered anything (handshake blip, UDP probe window on a blocked host) is start-up, not news: footer and link state carry it, a WARN would be false. WARN when the stream had been delivering, keeps failing, or panicked (always told).
                    let level = if was_up || fails > 1 || matches!(e, DriverError::Panicked { .. }) {
                        "WARN"
                    } else {
                        "DEBUG"
                    };
                    emit_link_log(
                        log,
                        cfg.dev_id,
                        level,
                        &format!("{} stream ended: {e} (attempt {fails})", cfg.name),
                    );
                }
            }
        }
        if let Some(threshold) = cfg.refresh_after {
            if fails >= threshold {
                // Stop-race the refresh: its HTTP probe is the call most likely to hang to its timeout; dropping it on stop is safe (no session state).
                tokio::select! {
                    _ = stop.recv() => return,
                    maybe_state = refresh() => {
                        if let Some(new_state) = maybe_state {
                            state = new_state;
                        }
                    }
                }
                fails = 0;
            }
        }
        tokio::select! {
            _ = stop.recv() => return,
            () = tokio::time::sleep(std::time::Duration::from_millis(delay_ms)) => {}
        }
        delay_ms = (delay_ms * 2).min(cfg.max_delay_ms);
    }
}
