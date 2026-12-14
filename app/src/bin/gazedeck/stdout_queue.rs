//! `StdoutQueue`: bounded stdout drain over core's `LineQueue`. `try_send` in, one OS thread out, drops counted and marked in band.

use std::time::Duration;

use gazedeck_core::logging::LineQueue;

/// One JSON object, one line. Blocking: right for one-shot commands (an unread output should block).
/// `record` uses [`StdoutQueue`].
pub(crate) fn emit(value: &serde_json::Value) {
    println!("{value}");
}

/// How long [`StdoutQueue::finish`] waits for the writer: it is blocked only by an unread pipe, and
/// a clean exit beats trailing output nobody reads.
const FINISH_WAIT: Duration = Duration::from_secs(5);

/// Non-blocking stdout for a recording: bounded queue, dedicated OS thread, `try_send` in (the
/// `RtpPump` pattern: overflow drops and is counted, no backpressure on a path that must not stall).
/// An OS thread, not a tokio task: a full pipe would park an executor worker the device tasks share.
/// `CAPACITY` is generous: only a controller that stopped reading fills it, then the drop count is the answer.
/// A gap is one `dropped_events` line with its own count, right before the first line accepted after it.
pub(crate) struct StdoutQueue {
    queue: LineQueue,
    #[cfg(test)]
    capture: Option<capture::Capture>,
}

impl StdoutQueue {
    pub(crate) const CAPACITY: usize = 1024;

    pub(crate) fn spawn() -> Self {
        Self::spawn_with(std::io::stdout())
    }

    /// The writer is detached: a writer blocked at exit dies with the process.
    fn spawn_with(out: impl std::io::Write + Send + 'static) -> Self {
        let queue = LineQueue::spawn("gazedeck-stdout", Self::CAPACITY, out, |n| {
            super::protocol::dropped_events_line(n).to_string()
        });
        Self {
            queue,
            #[cfg(test)]
            capture: None,
        }
    }

    /// Never blocks, never fails: a dropped line is counted and marked once the controller reads again.
    pub(crate) fn send(&self, value: &serde_json::Value) {
        self.queue.enqueue(value.to_string());
    }

    /// Refuse later sends (detached device tasks hold sink clones: no event may follow the final
    /// rows), then give the writer a bounded chance to catch up and mark trailing drops. `&self`:
    /// those clones make ownership unavailable. Polled on the runtime, never a blocking wait: a
    /// blocked worker or a blocking-pool task would outlive the deadline.
    /// A send that passed the `closed` check just before `close` can still land after the flush
    /// target is read: at most one late `device:log` line, possibly unwritten at exit. No recording
    /// data is affected.
    pub(crate) async fn finish(&self) {
        self.queue.close();
        let deadline = tokio::time::Instant::now() + FINISH_WAIT;
        while !self.queue.flush(Duration::ZERO) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

/// A capture writer the test can hold still, and lines read only after the writer caught up.
#[cfg(test)]
mod capture {
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    const GUARD: Duration = Duration::from_secs(10);

    pub(crate) struct Capture {
        out: Arc<Mutex<Vec<u8>>>,
        gate: Arc<(Mutex<bool>, Condvar)>,
        entered: Mutex<Receiver<()>>,
    }

    struct Writer {
        out: Arc<Mutex<Vec<u8>>>,
        gate: Arc<(Mutex<bool>, Condvar)>,
        entered: Sender<()>,
    }

    impl std::io::Write for Writer {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let _ = self.entered.send(());
            let (open, changed) = &*self.gate;
            let mut open = open.lock().unwrap();
            while !*open {
                open = changed.wait(open).unwrap();
            }
            self.out.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl super::StdoutQueue {
        pub(crate) fn capturing() -> Self {
            let out = Arc::new(Mutex::new(Vec::new()));
            let gate = Arc::new((Mutex::new(true), Condvar::new()));
            let (tx, entered) = channel();
            let writer = Writer { out: out.clone(), gate: gate.clone(), entered: tx };
            let mut q = Self::spawn_with(writer);
            q.capture = Some(Capture { out, gate, entered: Mutex::new(entered) });
            q
        }

        fn cap(&self) -> &Capture {
            self.capture.as_ref().expect("a capturing queue")
        }

        /// Lines written since the last call, parsed, after a flush (which also marks trailing drops).
        pub(crate) fn captured(&self) -> Vec<serde_json::Value> {
            assert!(self.queue.flush(GUARD), "the capture writer did not catch up");
            let text = String::from_utf8(std::mem::take(&mut *self.cap().out.lock().unwrap())).unwrap();
            text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
        }

        /// Park the writer inside the write of `first`: exactly `CAPACITY` more lines fit.
        pub(crate) fn hold_writer_on(&self, first: &serde_json::Value) {
            let cap = self.cap();
            cap.entered.lock().unwrap().try_iter().for_each(drop);
            self.set_gate(false);
            self.send(first);
            cap.entered.lock().unwrap().recv_timeout(GUARD).expect("the writer never took the first line");
        }

        /// Open the gate and wait, without flushing (a flush would mark a gap), until `lines` are written.
        pub(crate) fn release_until_written(&self, lines: u64) {
            self.set_gate(true);
            let deadline = Instant::now() + GUARD;
            while self.queue.stats().written < lines {
                assert!(Instant::now() < deadline, "the released writer did not drain");
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        pub(crate) fn set_gate(&self, open: bool) {
            let (lock, changed) = &*self.cap().gate;
            *lock.lock().unwrap() = open;
            changed.notify_all();
        }

        pub(crate) fn dropped(&self) -> u64 {
            self.queue.stats().dropped
        }
    }
}
