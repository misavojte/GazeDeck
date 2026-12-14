//! `LineQueue`: a bounded line drain: `try_send` in, one OS thread out, drops counted and marked in
//! band at their place. The process's stderr and the CLI's `record` stdout are each one.

use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// The lines dropped just before it (its marker, 0 for none), then the line. A marker-only item
/// (`None`) is [`LineQueue::flush`] reporting drops no later line will carry.
type Item = (u64, Option<String>);

/// Lines offered since spawn, refused (full queue or closed), finished by the writer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LineStats {
    pub offered: u64,
    pub dropped: u64,
    pub written: u64,
}

impl LineStats {
    /// Offered and not written (refused, or queued behind a blocked writer): after a flush, what a
    /// reader never saw.
    pub fn not_written(&self) -> u64 {
        self.offered.saturating_sub(self.written)
    }
}

/// Two producers racing on one gap can put its marker one line late (the loser's line carries
/// it); counts stay exact. The writer needs no panic report: it only concatenates strings, calls
/// a marker fn that formats, and ignores write errors, so nothing in it panics.
pub struct LineQueue {
    tx: Option<SyncSender<Item>>,
    /// Dropped since the last item that carried a marker. The gap is tagged producer-side on the
    /// next accepted item (the writer's view would put it before the oldest queued line, accepted
    /// before the gap).
    pending: AtomicU64,
    offered: AtomicU64,
    dropped: AtomicU64,
    /// Items accepted, lines and marker-only alike; a flush waits for `progress.done` to reach it.
    sent: AtomicU64,
    /// Set by [`LineQueue::close`]: later lines are refused, so none lands after a reader's last row.
    closed: AtomicBool,
    progress: Arc<Progress>,
}

/// What the writer has finished, and the condvar a flush waits on. Only the writer and a flush take
/// the mutex, never a producer.
#[derive(Default)]
struct Progress {
    done: AtomicU64,
    /// Lines finished (a failed write counts: the line left the queue).
    written: AtomicU64,
    lock: Mutex<()>,
    advanced: Condvar,
}

impl LineQueue {
    /// Writer thread `name` drains up to `capacity` queued items into `out`; `marker(n)` is the
    /// line reporting `n` dropped. A failed thread spawn leaves a queue that drops every line.
    pub fn spawn(name: &str, capacity: usize, out: impl Write + Send + 'static, marker: fn(u64) -> String) -> Self {
        let (tx, rx) = sync_channel::<Item>(capacity);
        let progress = Arc::new(Progress::default());
        let w = progress.clone();
        let mut out = out;
        let spawned = std::thread::Builder::new().name(name.into()).spawn(move || {
            for (gap, line) in rx {
                let mut text = String::new();
                if gap > 0 {
                    text.push_str(&marker(gap));
                    text.push('\n');
                }
                if let Some(l) = &line {
                    text.push_str(l);
                    text.push('\n');
                }
                // One write per item, errors ignored: a closed stream must not stop the drain, or
                // every later caller would see a full queue.
                let _ = out.write_all(text.as_bytes());
                let _ = out.flush();
                if line.is_some() {
                    w.written.fetch_add(1, Ordering::Release);
                }
                w.done.fetch_add(1, Ordering::Release);
                drop(w.lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
                w.advanced.notify_all();
            }
        });
        Self {
            tx: spawned.ok().map(|_| tx),
            pending: AtomicU64::new(0),
            offered: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            sent: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            progress,
        }
    }

    /// One line (no trailing newline). No I/O, no wait on the writer: a full queue drops it, counts
    /// it, and the next line accepted carries the gap's marker. After [`LineQueue::close`] the line
    /// is counted dropped and never joins a gap: no marker may follow the closer's last row.
    pub fn enqueue(&self, line: String) {
        self.offered.fetch_add(1, Ordering::Relaxed);
        // Before the swap: a refused line taking the gap would lose its marker.
        if self.closed.load(Ordering::Acquire) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let gap = self.pending.swap(0, Ordering::AcqRel);
        let sent = self.tx.as_ref().is_some_and(|tx| tx.try_send((gap, Some(line))).is_ok());
        if sent {
            self.sent.fetch_add(1, Ordering::AcqRel);
        } else {
            self.pending.fetch_add(gap + 1, Ordering::AcqRel);
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Refuse every later line. A flush still marks drops pending at the close.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    /// Wait until every item accepted before the call is written, at most `timeout`; drops no line
    /// will carry get a marker item first. `false` means the writer is blocked (for stderr: nothing
    /// may take std's stderr lock after it).
    pub fn flush(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let Some(tx) = &self.tx else { return true };
        loop {
            let gap = self.pending.swap(0, Ordering::AcqRel);
            if gap == 0 {
                break;
            }
            match tx.try_send((gap, None)) {
                Ok(()) => {
                    self.sent.fetch_add(1, Ordering::AcqRel);
                    break;
                }
                Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                    self.pending.fetch_add(gap, Ordering::AcqRel);
                    if Instant::now() >= deadline {
                        return false;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
        let target = self.sent.load(Ordering::Acquire);
        let p = &self.progress;
        let mut guard = p.lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        while p.done.load(Ordering::Acquire) < target {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            guard = p.advanced.wait_timeout(guard, deadline - now).unwrap_or_else(std::sync::PoisonError::into_inner).0;
        }
        true
    }

    /// Queue `text`, the last output, as one item (inner newlines kept, trailing ones trimmed: the
    /// writer ends it with exactly one), then flush once, bounded by `timeout`; empty `text` only
    /// flushes. `false` when the writer is blocked or absent (the text is counted as dropped, no
    /// direct-write fallback): it is then lost to a reader that is not reading. A text a full queue
    /// refused gets its marker only from a later flush, which an exiting process never makes: the
    /// count is in [`LineQueue::stats`] only.
    pub(crate) fn finish(&self, text: &str, timeout: Duration) -> bool {
        if text.is_empty() {
            return self.flush(timeout);
        }
        self.enqueue(text.trim_end_matches('\n').to_string());
        self.tx.is_some() && self.flush(timeout)
    }

    #[cfg(test)]
    pub(crate) fn without_writer() -> Self {
        Self {
            tx: None,
            pending: AtomicU64::new(0),
            offered: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            sent: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            progress: Arc::new(Progress::default()),
        }
    }

    pub fn stats(&self) -> LineStats {
        // `written` first: read after `offered`, a line finished in between would make
        // `not_written` undercount.
        let written = self.progress.written.load(Ordering::Acquire);
        LineStats {
            offered: self.offered.load(Ordering::Relaxed).max(written),
            dropped: self.dropped.load(Ordering::Relaxed),
            written,
        }
    }
}
