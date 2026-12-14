use super::*;
use super::super::sync_watchdog::SyncWatchdog;
use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// A source whose packets never anchor (a phone with no time source): bytes arrive, none can be timestamped.
struct NeverAnchors {
    checks: Arc<AtomicUsize>,
}

impl PumpSource for NeverAnchors {
    type Packet = ();

    async fn next(&mut self) -> Result<Option<()>, DriverError> {
        // A sleep, not `yield_now`: an always-ready future would spin the reader hot; 5 ms is one gaze packet at 200 Hz.
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        Ok(None)
    }

    fn check_sync(&self, _watchdog: &mut SyncWatchdog) {
        self.checks.fetch_add(1, Ordering::Relaxed);
    }
}

/// The pump must run `check_sync` on a stream that yields no forwardable packet at all. Gated on `Ok(pkt)`, implausible-clock warning, SR-staleness watchdog, clock-window record and RTSP keepalive would be dead code on exactly the device they diagnose, and the operator would see a 15 s silence timeout and endless reconnects instead of "set the phone's clock".
///
/// The watchdog is handed in already due and the clock is not paused: `SyncWatchdog` uses `std::time::Instant`, which tokio's test clock does not move.
#[tokio::test]
async fn housekeeping_runs_on_a_stream_that_never_anchors() {
    let checks = Arc::new(AtomicUsize::new(0));
    let watchdog = SyncWatchdog {
        last_check: std::time::Instant::now()
            - std::time::Duration::from_millis(WATCHDOG_TICK_MS * 2),
        warned_media: HashSet::new(),
    };
    let _pump = RtpPump::spawn_with(NeverAnchors { checks: checks.clone() }, watchdog, 15, None, "test", Arc::default());

    for _ in 0..100 {
        if checks.load(Ordering::Relaxed) > 0 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    panic!("check_sync never ran on a stream of unanchored packets");
}

/// A live-but-clockless stream (every packet discarded as unanchored) must not be reported `StreamSilent`: the silence deadline wraps the socket read and a discard resets it. A deadline on the consumer's `recv`, which a discard never touches, would fire at 15 s.
#[tokio::test]
async fn clockless_stream_is_not_reported_silent() {
    let checks = Arc::new(AtomicUsize::new(0));
    let mut pump = RtpPump::spawn(NeverAnchors { checks }, 15, None, "test", Arc::default());
    // Real time, not paused: 200 ms is many 5 ms discard cycles and far below SILENCE_TIMEOUT_SECS.
    let r = tokio::time::timeout(std::time::Duration::from_millis(200), pump.recv()).await;
    assert!(
        r.is_err(),
        "recv must stay pending on a live clockless stream, not error"
    );
}

/// A source that never completes a read: a UDP socket whose inbound datagrams a firewall drops.
struct NothingEver;

impl PumpSource for NothingEver {
    type Packet = ();

    fn next(
        &mut self,
    ) -> impl std::future::Future<Output = Result<Option<()>, DriverError>> + Send {
        std::future::pending()
    }

    fn check_sync(&self, _watchdog: &mut SyncWatchdog) {}
}

/// The first-read deadline is measured on the wire: a discarded packet meets it like a forwarded one, then the window widens to the silence deadline. A deadline on the consumer's `recv` (anchored packets only) fails: the Neon's first SR lands 3.4-4.9 s after PLAY, so unanchored gaze would read as "inbound UDP blocked".
#[tokio::test(start_paused = true)]
async fn an_unanchored_datagram_meets_the_first_read_deadline() {
    let checks = Arc::new(AtomicUsize::new(0));
    let mut pump = RtpPump::spawn(NeverAnchors { checks }, 15, Some(1), "test", Arc::default());
    // Past the 1 s first-read window, short of the 15 s silence one: the reader must still be waiting.
    let r = tokio::time::timeout(std::time::Duration::from_secs(5), pump.recv()).await;
    assert!(r.is_err(), "discards arriving every 5 ms are not silence");
    assert!(pump.wire_seen(), "a discarded packet is a completed read");
}

/// Nothing on the wire trips the first-read deadline, not the silence one,
/// and `wire_seen` stays false so the consumer can name the cause.
#[tokio::test(start_paused = true)]
async fn nothing_on_the_wire_trips_the_first_read_deadline() {
    let mut pump = RtpPump::spawn(NothingEver, 15, Some(1), "test", Arc::default());
    let started = tokio::time::Instant::now();
    let r = pump.recv().await;
    assert!(
        matches!(
            r,
            Err(DriverError::Network(crate::error::NetworkError::StreamSilent { seconds: 1 }))
        ),
        "expected StreamSilent over the 1 s first-read window, got {r:?}"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(15),
        "the first-read window must end the attempt before the silence window would"
    );
    assert!(!pump.wire_seen(), "no read completed");
}

/// `PUMP_CAPACITY` packets fill the queue, ten more are shed, the next waits for the test.
const FLOOD_SHED: usize = 10;

/// Reads as fast as asked until it has overfilled the queue by [`FLOOD_SHED`], then holds one last packet until released.
struct Flood {
    next: usize,
    release: Arc<std::sync::atomic::AtomicBool>,
}

impl PumpSource for Flood {
    type Packet = usize;

    fn next(
        &mut self,
    ) -> impl std::future::Future<Output = Result<Option<usize>, DriverError>> + Send {
        let n = self.next;
        self.next += 1;
        let release = self.release.clone();
        async move {
            let last = PUMP_CAPACITY + FLOOD_SHED;
            if n > last {
                std::future::pending::<()>().await;
            } else if n == last {
                while !release.load(Ordering::Acquire) {
                    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                }
            } else {
                tokio::task::yield_now().await;
            }
            Ok(Some(n))
        }
    }

    fn check_sync(&self, _watchdog: &mut SyncWatchdog) {}
}

/// A full pump drops the newest packet, counts each (`integrity.pump_shed_packets`), and flags the first packet that enqueues after the splice so the consumer resets exactly there.
#[tokio::test]
async fn a_full_pump_counts_every_shed_packet_and_flags_the_survivor() {
    let telemetry = Arc::new(DeviceTelemetry::default());
    let release = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut pump =
        RtpPump::spawn(Flood { next: 0, release: release.clone() }, 15, None, "test", telemetry.clone());
    for _ in 0..5000 {
        if telemetry.pump_shed_packets() as usize >= FLOOD_SHED {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    assert_eq!(telemetry.pump_shed_packets() as usize, FLOOD_SHED, "one count per shed packet");

    for i in 0..PUMP_CAPACITY {
        let (n, gapped) = pump.recv().await.expect("queued packet");
        assert_eq!((n, gapped), (i, false), "the oldest are kept, in order, unflagged");
    }
    release.store(true, Ordering::Release);
    let (n, gapped) = pump.recv().await.expect("the survivor");
    assert_eq!(n, PUMP_CAPACITY + FLOOD_SHED);
    assert!(gapped, "the flag lands on the first packet after the splice");
}
