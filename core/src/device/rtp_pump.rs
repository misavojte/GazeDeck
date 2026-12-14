//! `RtpPump`: the dedicated socket reader: overflow drops the newest packet and flags the gap in-band; silence errors out so the supervisor reconnects.

use super::sync_watchdog::SyncWatchdog;
use tokio::sync::mpsc;
use crate::device::{DeviceTelemetry, DriverError};

/// Decouples the RTSP socket reader from slow per-packet consumers (decode + AprilTag/PnP is ms per frame): a dedicated task only reads and hands packets over a bounded channel, so RTCP SRs are parsed on time and the kernel buffer never fills (a datagram dropped there is a lost reference frame the sender never lost).
///
/// Overload: a full channel drops the newest packet and flags the loss in-band on the first packet that enqueues afterwards (the splice point after the backlog drains); the consumer resets its depacketizer and re-syncs at the next keyframe. An out-of-band counter would misattribute the gap by up to the channel depth. Magnitude: `DeviceTelemetry::pump_shed_packets` (`integrity.pump_shed_packets`), shed branch only.
///
/// Generic over [`PumpSource`]: static dispatch, no heap allocation, no vtable hop.
pub(crate) struct RtpPump<P> {
    pub(super) rx: mpsc::Receiver<Result<(P, bool), DriverError>>,
    pub(super) reader: tokio::task::JoinHandle<()>,
    /// Set by the reader on its first completed `Ok` read, anchored or not: the wire-level fact "the socket has produced something", which the channel cannot carry (a discard never enqueues).
    pub(super) wire_seen: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// An attempt that streamed at least this long before erroring was a stable connection that blipped: its retry restarts from `initial_delay_ms`. Above the largest keyframe-gate/GOP recovery window so a flapping stream still escalates.
pub(super) const STABILITY_RESET_SECS: u64 = 30;

pub(crate) trait PumpSource: Send + 'static {
    type Packet: Send + 'static;
    /// One read from the socket; only cancelled by task abort (never `select!`-raced, see [`SyncWatchdog`]). `Ok(None)`: a packet arrived but was discarded before timestamping (no clock anchor): the stream is alive, nothing to forward.
    ///
    /// Load-bearing: a source looping until it had something would starve [`PumpSource::check_sync`] in exactly the case it diagnoses.
    fn next(
        &mut self,
    ) -> impl std::future::Future<Output = Result<Option<Self::Packet>, DriverError>> + Send;
    /// SR-staleness checks between packets, throttled by the pump to once per [`WATCHDOG_TICK_MS`].
    fn check_sync(&self, watchdog: &mut SyncWatchdog);
}

/// Channel capacity: ~2 s of scene video or ~2.5 s of 200 Hz gaze; a genuinely slow consumer sheds load instead of building seconds of latency.
pub(super) const PUMP_CAPACITY: usize = 512;

/// Told to the operator once per stream attempt at the first shed packet (channel 2); magnitude is `integrity.pump_shed_packets`.
pub(super) const PUMP_SHED_ADVICE: &str =
    "Network packets were shed: this tracker's stream loop fell a full reader queue behind \
     the socket, so newly arrived packets were dropped. Shed video is flagged in the video index \
     (gap_before) and shed gaze on a gaze-only stream leaves a source_seq gap. The total is \
     recorded in the session footer (integrity.pump_shed_packets) and the recording is marked \
     incomplete. This is host load: close what else is running.";

impl<P: Send + 'static> RtpPump<P> {
    /// Spawn the reader task around `source`.
    ///
    /// `silence_secs` is the stream's deadline from [`StreamSpec::silence_secs`](crate::device::StreamSpec::silence_secs): nothing read for that long is a wedged stream, an error is surfaced and the supervisor reconnects.
    ///
    /// `first_read_secs` is a shorter deadline for the first read only (`None`: the silence deadline applies). A server told to send while the socket receives nothing is a blocked return path (host firewall): the attempt ends within seconds with the reason. Measured on the socket, met by a discarded packet as much as a forwarded one: the Neon's first SR lands 3.4-4.9 s after PLAY, so a deadline on anchored packets would fire on every attempt.
    pub fn spawn<S>(
        source: S,
        silence_secs: u64,
        first_read_secs: Option<u64>,
        stream: &'static str,
        telemetry: std::sync::Arc<DeviceTelemetry>,
    ) -> Self
    where
        S: PumpSource<Packet = P>,
    {
        Self::spawn_with(source, SyncWatchdog::new(), silence_secs, first_read_secs, stream, telemetry)
    }

    /// [`Self::spawn`] with the watchdog supplied, so a test can start with one already due.
    pub(super) fn spawn_with<S>(
        mut source: S,
        mut watchdog: SyncWatchdog,
        silence_secs: u64,
        first_read_secs: Option<u64>,
        stream: &'static str,
        telemetry: std::sync::Arc<DeviceTelemetry>,
    ) -> Self
    where
        S: PumpSource<Packet = P>,
    {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (tx, rx) = mpsc::channel::<Result<(P, bool), DriverError>>(PUMP_CAPACITY);
        let wire_seen = std::sync::Arc::new(AtomicBool::new(false));
        let wire_seen_writer = wire_seen.clone();
        // A panic here is the likeliest in the engine (vendor `next` and housekeeping per packet): it would end the task as `StreamEnded`, like a clean shutdown. Reporting costs one sender clone per connection.
        let panic_tx = tx.clone();
        let reader = tokio::spawn(async move {
            use futures_util::FutureExt;
            let body = std::panic::AssertUnwindSafe(async move {
            // Set on a shed packet; attached to (and cleared by) the next packet that enqueues, so the flag lands at the splice point.
            let mut pending_gap = false;
            // Persistent silence timer, reset not rebuilt after every read (`Sleep::reset` moves one timer-wheel entry; `timeout` per iteration reallocated at up to ~1500 reads/s on video).
            // The window is `first_read_secs` until the first read completes, `silence_secs` after; one local flag, not an atomic load per packet.
            let mut window_secs = first_read_secs.unwrap_or(silence_secs);
            let mut seen = false;
            let sleep = tokio::time::sleep(std::time::Duration::from_secs(window_secs));
            tokio::pin!(sleep);
            loop {
                // The silence deadline races the socket read, not the consumer's `recv`. Safe: a datagram is received whole or not at all, and expiry abandons the session. An `Ok(None)` discard resets the deadline (measured on the wire), so a live-but-clockless stream is not reported silent and reconnected endlessly; `check_sync` tells the operator to set the device clock.
                tokio::select! {
                    biased;
                    read = source.next() => {
                        match read {
                            Ok(maybe_pkt) => {
                                // The first completed read, forwarded or discarded, proves the socket receives; the window becomes the silence deadline.
                                if !seen {
                                    seen = true;
                                    window_secs = silence_secs;
                                    wire_seen_writer.store(true, Ordering::Release);
                                }
                                sleep.as_mut().reset(
                                    tokio::time::Instant::now()
                                        + std::time::Duration::from_secs(window_secs),
                                );
                                // Before the forward, unconditionally: a discarded packet still proves the socket is alive, and an all-discards stream is where housekeeping matters most (gating on a forwarded packet made the implausible-clock warning unreachable).
                                if watchdog.due() {
                                    source.check_sync(&mut watchdog);
                                }
                                let Some(pkt) = maybe_pkt else { continue };
                                match tx.try_send(Ok((pkt, pending_gap))) {
                                    Ok(()) => pending_gap = false,
                                    Err(mpsc::error::TrySendError::Full(_)) => {
                                        pending_gap = true;
                                        telemetry.note_pump_shed();
                                    }
                                    // Consumer gone: attempt ended, stop reading.
                                    Err(mpsc::error::TrySendError::Closed(_)) => return,
                                }
                            }
                            Err(e) => {
                                // Terminal for this attempt: deliver the error even if the channel is momentarily full, then exit.
                                let _ = tx.send(Err(e)).await;
                                return;
                            }
                        }
                    }
                    () = &mut sleep => {
                        // No read completed for the whole window: the wire is silent (dead link, frozen peer, or a blocked return path before the first read). Abandon the session; the consumer tells cases apart by `wire_seen`.
                        let _ = tx
                            .send(Err(DriverError::Network(
                                crate::error::NetworkError::StreamSilent {
                                    seconds: window_secs,
                                },
                            )))
                            .await;
                        return;
                    }
                }
            }
            });
            if let Err(payload) = body.catch_unwind().await {
                let detail = payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&'static str>().map(|s| (*s).to_string()))
                    .unwrap_or_else(|| "panicked with a non-string payload".to_string());
                let _ = panic_tx.send(Err(DriverError::Panicked { stream, detail })).await;
            }
        });
        Self { rx, reader, wire_seen }
    }

    /// Whether the reader completed at least one `Ok` read: tells "nothing ever arrived" (firewalled return path) from "alive, then ended".
    pub fn wire_seen(&self) -> bool {
        self.wire_seen.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Next packet plus a discontinuity flag: `true` means a packet was shed immediately before this one. Silence detection lives reader-side ([`Self::spawn_with`]), so this is a plain cancel-safe receive; a live-but-clockless stream leaves it pending.
    pub async fn recv(&mut self) -> Result<(P, bool), DriverError> {
        match self.rx.recv().await {
            Some(Ok(item)) => Ok(item),
            Some(Err(e)) => Err(e),
            // Reader exited without an error in flight (aborted mid-stop).
            None => Err(DriverError::Network(
                crate::error::NetworkError::StreamEnded,
            )),
        }
    }

    /// Non-blocking drain of anything queued, so a consumer can jump to a keyframe instead of processing stale packets; `None` when empty.
    pub fn try_recv(&mut self) -> Option<Result<(P, bool), DriverError>> {
        match self.rx.try_recv() {
            Ok(Ok(item)) => Some(Ok(item)),
            Ok(Err(e)) => Some(Err(e)),
            // Empty now, or reader gone: either way the next `recv()` handles the terminal state.
            Err(_) => None,
        }
    }
}

impl<P> Drop for RtpPump<P> {
    fn drop(&mut self) {
        // The reader may be parked in a socket read with no traffic; abort so a stopped device never leaks the task or socket.
        self.reader.abort();
    }
}
