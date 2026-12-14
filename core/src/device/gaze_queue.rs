//! Bounded queue that, when full, evicts the entry with the earliest key (gaze: earliest device timestamp).
//!
//! `tokio::mpsc::try_send` can only refuse the incoming item, keeping stale gaze and dropping the fresh one. Measured: Neon ~10-sample bursts into an 8-slot mpsc destroyed 21 % of a session's samples, each the freshest of its burst (mean 12 ms of arrived gaze discarded at emission, 13x everything else GazeDeck costs).
//!
//! Device time, not arrival order: samples can arrive shuffled, so on overflow the queue scans for the smallest key (at most `capacity` compares) and removes it; an incoming sample older than everything queued is itself dropped. Below capacity a push is a `push_back` and the consumer orders the batch.
//!
//! Cost: producer is one uncontended `parking_lot` lock, a `push_back`, one `Notify`; never awaits, never fails. Consumer: one lock and one `drain` per wake.
//!
//! Single consumer, no backpressure, no `send().await`: anything wanting those is not a live consumer and has `tokio::mpsc`.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use parking_lot::Mutex;
use tokio::sync::Notify;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use crate::device::{DeviceStreams, DriverFinished, FinishedGuard};
use crate::logging::{DeviceLogFn, emit_device_log};
use crate::decode::{GrayFrame, RawNal};
use crate::device::GazeSample;
use crate::vision::SceneRegistration;

struct State<T> {
    buf: VecDeque<T>,
    /// Set when the last [`Sender`] drops; checked after the buffer so entries queued before the close are still delivered.
    closed: bool,
}

struct Shared<T> {
    state: Mutex<State<T>>,
    notify: Notify,
    senders: AtomicUsize,
    capacity: usize,
    /// Eviction order: a plain `fn` pointer (one indirect call per entry, overflow branch only) keeps `Sender`/`Receiver` one-parameter.
    key: fn(&T) -> f64,
}

/// The producing half. Cloneable; the queue closes when the last clone drops.
pub struct Sender<T>(Arc<Shared<T>>);

/// The consuming half. Exactly one.
pub struct Receiver<T>(Arc<Shared<T>>);

/// Open a queue of at most `capacity` entries, evicting the smallest `key` when full.
///
/// # Panics
/// On `capacity == 0`.
#[must_use]
pub fn bounded<T>(capacity: usize, key: fn(&T) -> f64) -> (Sender<T>, Receiver<T>) {
    assert!(capacity > 0, "a zero-capacity queue drops every entry");
    let shared = Arc::new(Shared {
        state: Mutex::new(State { buf: VecDeque::with_capacity(capacity), closed: false }),
        notify: Notify::new(),
        senders: AtomicUsize::new(1),
        capacity,
        key,
    });
    (Sender(Arc::clone(&shared)), Receiver(shared))
}

impl<T> Sender<T> {
    /// Enqueue `value`; never blocks, never fails. Returns the entry dropped to stay within capacity (smallest key among queue and `value`), which `GazeStage` counts into the footer.
    pub fn push(&self, value: T) -> Option<T> {
        let evicted = {
            let mut s = self.0.state.lock();
            if s.buf.len() < self.0.capacity {
                s.buf.push_back(value);
                None
            } else {
                let key = self.0.key;
                let (idx, k_min) = s
                    .buf
                    .iter()
                    .enumerate()
                    .fold((0usize, f64::INFINITY), |best, (i, v)| {
                        let k = key(v);
                        if k < best.1 { (i, k) } else { best }
                    });
                if key(&value) <= k_min {
                    // The newcomer is the stalest: it is the one that goes.
                    Some(value)
                } else {
                    let evicted = s.buf.remove(idx);
                    s.buf.push_back(value);
                    evicted
                }
            }
        };
        // Outside the lock; `notify_one` stores a permit, so a push between the receiver's empty check and its await is not lost.
        self.0.notify.notify_one();
        evicted
    }

    #[must_use]
    pub fn capacity(&self) -> usize {
        self.0.capacity
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        self.0.senders.fetch_add(1, Ordering::Relaxed);
        Self(Arc::clone(&self.0))
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        if self.0.senders.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.0.state.lock().closed = true;
            self.0.notify.notify_one();
        }
    }
}

impl<T> Receiver<T> {
    /// Move everything queued into `out` in arrival order (not device-time order), waiting while empty. Appends; the caller clears and orders. `false` once every sender dropped and the queue is empty.
    pub async fn recv_batch(&mut self, out: &mut Vec<T>) -> bool {
        loop {
            {
                let mut s = self.0.state.lock();
                if !s.buf.is_empty() {
                    out.extend(s.buf.drain(..));
                    return true;
                }
                if s.closed {
                    return false;
                }
            }
            self.0.notify.notified().await;
        }
    }

    /// One entry in arrival order, waiting while empty; `None` once closed and empty. Per-sample form for tests; the pipeline uses [`Receiver::recv_batch`].
    pub async fn recv(&mut self) -> Option<T> {
        loop {
            {
                let mut s = self.0.state.lock();
                if let Some(v) = s.buf.pop_front() {
                    return Some(v);
                }
                if s.closed {
                    return None;
                }
            }
            self.0.notify.notified().await;
        }
    }

    pub fn try_recv(&mut self) -> Option<T> {
        self.0.state.lock().buf.pop_front()
    }
}


/// Gaze: sized to the burst, not the rate, and evicting the oldest.
///
/// The Companion ships gaze in network bursts and the pipeline wakes once per burst. Measured over 288 s: arrivals per wake p50 10, p90 12, max 15; an 8-slot mpsc destroyed 21.1 % of samples, each the freshest of its burst. Simulated: 12 slots lose 32 samples, 16 and 32 none; 64 (4x the worst burst, 320 ms, ~5.5 KB per device) keeps headroom. Overflow evicts the earliest device timestamp ([`queue`]), is counted into `integrity.gaze_queue_drops`, and clears `complete`.
pub(crate) const GAZE_CAPACITY: usize = 64;

/// The gaze channel's two ends, so a signature names the policy, not `mpsc`.
pub type GazeSender = Sender<GazeSample>;
pub type GazeReceiver = Receiver<GazeSample>;

/// Eviction order: device time, wherever the oldest sits in the queue.
fn gaze_device_ts(g: &GazeSample) -> f64 {
    g.timestamp.0
}

/// A gaze queue at the pipeline's capacity. Tests wanting the shipping depth call this, not the number.
#[must_use]
pub(crate) fn gaze_queue() -> (GazeSender, GazeReceiver) {
    gaze_queue_with_capacity(GAZE_CAPACITY)
}

/// Explicit-depth gaze queue with the shipping eviction order, for tests and harnesses; production goes through `open`.
#[must_use]
pub fn gaze_queue_with_capacity(capacity: usize) -> (GazeSender, GazeReceiver) {
    bounded(capacity, gaze_device_ts)
}
/// Video: a frame older than `max_pose_age` is worthless, so a deep queue buys only standing latency (once 2.75 s).
const VIDEO_CAPACITY: usize = 4;
/// Raw NALs to the evidence writer: larger, since the disk writer stalls in bursts and a dropped NAL is a splice in the recording.
const RAW_NAL_CAPACITY: usize = 64;

pub(crate) struct TrackerChannels {
    pub gaze_tx: GazeSender,
    pub video_tx: mpsc::Sender<Vec<SceneRegistration>>,
    pub raw_video_tx: mpsc::Sender<RawNal>,
    /// Latest-wins single slot: the UI only ever wants the newest frame.
    pub preview_tx: watch::Sender<Option<Arc<GrayFrame>>>,
    /// The original guard of [`DeviceStreams::finished`]; every owner of a session holds a clone.
    pub finished: FinishedGuard,
}

/// Open one tracker's channel set: the driver's senders, the application's [`DeviceStreams`] handle and the stop receiver it triggers.
pub(crate) fn open() -> (TrackerChannels, DeviceStreams, oneshot::Receiver<()>) {
    let (gaze_tx, gaze_rx) = gaze_queue();
    let (video_tx, video_rx) = mpsc::channel::<Vec<SceneRegistration>>(VIDEO_CAPACITY);
    let (raw_video_tx, raw_video_rx) = mpsc::channel::<RawNal>(RAW_NAL_CAPACITY);
    let (preview_tx, preview_rx) = watch::channel::<Option<Arc<GrayFrame>>>(None);
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let (finished_guard, finished) = DriverFinished::pair();

    (
        TrackerChannels { gaze_tx, video_tx, raw_video_tx, preview_tx, finished: finished_guard },
        DeviceStreams::new(gaze_rx, video_rx, preview_rx, Some(raw_video_rx), stop_tx, finished),
        stop_rx,
    )
}

/// Fans the application's single stop out to every supervised stream: stop is cancellation (`supervise` drops the attempt), so each stream needs its own receiver to `select!` on, which a `oneshot` cannot give.
pub(crate) struct StopFanout(broadcast::Sender<()>);

impl StopFanout {
    pub(crate) fn new() -> Self {
        // Capacity 1: "stop" is sent once; `Lagged` is treated as stop by every caller.
        Self(broadcast::channel::<()>(1).0)
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<()> {
        self.0.subscribe()
    }

    /// A sender clone, so a vendor side-task can subscribe after the fan-out was consumed by [`StopFanout::run`].
    pub(crate) fn sender(&self) -> broadcast::Sender<()> {
        self.0.clone()
    }

    /// Wait for the application's stop, then release every stream. A dropped `DeviceStreams` resolves it the same way: a torn-down activation must still release its sockets.
    pub(crate) async fn run(
        self,
        stop_rx: oneshot::Receiver<()>,
        log: &DeviceLogFn,
        dev_id: u32,
        what: &str,
    ) {
        let _ = stop_rx.await;
        let _ = self.0.send(());
        emit_device_log(log, dev_id, "INFO", &format!("Stop requested, shutting down {what}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn by_value(v: &u32) -> f64 {
        f64::from(*v)
    }

    /// A full queue evicts the earliest key: survivors are the freshest `capacity` entries.
    #[test]
    fn overflow_evicts_the_earliest_and_hands_it_back() {
        let (tx, mut rx) = bounded::<u32>(4, by_value);
        for i in 0..4 {
            assert_eq!(tx.push(i), None, "no eviction below capacity");
        }
        assert_eq!(tx.push(4), Some(0), "the earliest goes first");
        assert_eq!(tx.push(5), Some(1));

        let mut got = Vec::new();
        assert!(futures_util::future::FutureExt::now_or_never(rx.recv_batch(&mut got)).unwrap());
        assert_eq!(got, [2, 3, 4, 5], "the freshest four");
    }

    /// Arrival order is not device-time order: the earliest entry goes wherever it sits, and a newcomer older than everything queued is the one dropped.
    #[test]
    fn eviction_is_by_key_not_by_position() {
        let (tx, mut rx) = bounded::<u32>(4, by_value);
        for v in [30, 10, 40, 20] {
            tx.push(v);
        }
        assert_eq!(tx.push(50), Some(10), "the minimum, from the middle of the queue");
        assert_eq!(tx.push(5), Some(5), "a newcomer older than the queue is itself dropped");
        assert_eq!(tx.push(25), Some(20));

        let mut got = Vec::new();
        assert!(futures_util::future::FutureExt::now_or_never(rx.recv_batch(&mut got)).unwrap());
        got.sort_unstable();
        assert_eq!(got, [25, 30, 40, 50], "the four freshest by key");
    }

    /// One wake drains the whole burst in one call.
    #[tokio::test]
    async fn a_batch_is_the_whole_queue() {
        let (tx, mut rx) = bounded::<u32>(32, by_value);
        for i in 0..12 {
            tx.push(i);
        }
        let mut got = Vec::new();
        assert!(rx.recv_batch(&mut got).await);
        assert_eq!(got, (0..12).collect::<Vec<_>>());
    }

    /// Entries queued before the last sender drops are still delivered.
    #[tokio::test]
    async fn close_delivers_the_tail_then_reports_end() {
        let (tx, mut rx) = bounded::<u32>(8, by_value);
        let tx2 = tx.clone();
        tx.push(1);
        drop(tx);
        assert_eq!(rx.recv().await, Some(1), "one sender gone is not closed");
        tx2.push(2);
        drop(tx2);
        let mut got = Vec::new();
        assert!(rx.recv_batch(&mut got).await, "the tail is delivered");
        assert_eq!(got, [2]);
        assert!(!rx.recv_batch(&mut got).await, "then the end is reported");
        assert_eq!(rx.recv().await, None);
    }

    /// A push between the receiver's empty check and its park must wake it (`notify_one` stores the permit).
    #[tokio::test]
    async fn a_parked_receiver_is_woken_by_a_push() {
        let (tx, mut rx) = bounded::<u32>(8, by_value);
        let waiter = tokio::spawn(async move {
            let mut got = Vec::new();
            let open = rx.recv_batch(&mut got).await;
            (open, got)
        });
        tokio::task::yield_now().await;
        tx.push(7);
        let (open, got) = tokio::time::timeout(std::time::Duration::from_secs(2), waiter)
            .await
            .expect("woken")
            .unwrap();
        assert!(open);
        assert_eq!(got, [7]);
    }

    #[test]
    #[should_panic(expected = "zero-capacity")]
    fn zero_capacity_is_refused() {
        let _ = bounded::<u32>(0, by_value);
    }
}
