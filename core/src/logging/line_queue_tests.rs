//! `LineQueue` against a writer the test can hold still, never the process stderr instance (its
//! writer is the real stderr, which under `cargo test` always accepts).

use std::io::Write;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::line_queue::LineQueue;
use super::stderr_queue::{marker, STDERR_CAPACITY};

const GUARD: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Gate {
    open: Mutex<bool>,
    changed: Condvar,
}

impl Gate {
    fn set(&self, open: bool) {
        *self.open.lock().unwrap() = open;
        self.changed.notify_all();
    }
}

/// Blocks while its gate is closed, announces each write it enters, keeps (or, `failing`, refuses)
/// what it is given.
struct GatedWriter {
    gate: Arc<Gate>,
    entered: Sender<()>,
    out: Arc<Mutex<Vec<u8>>>,
    failing: bool,
}

impl Write for GatedWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = self.entered.send(());
        let mut open = self.gate.open.lock().unwrap();
        while !*open {
            open = self.gate.changed.wait(open).unwrap();
        }
        drop(open);
        if self.failing {
            return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "closed"));
        }
        self.out.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Rig {
    queue: Arc<LineQueue>,
    gate: Arc<Gate>,
    entered: Receiver<()>,
    out: Arc<Mutex<Vec<u8>>>,
}

fn rig(open: bool, failing: bool) -> Rig {
    let gate = Arc::new(Gate::default());
    gate.set(open);
    let (tx, entered) = channel();
    let out = Arc::new(Mutex::new(Vec::new()));
    let writer = GatedWriter { gate: gate.clone(), entered: tx, out: out.clone(), failing };
    Rig { queue: Arc::new(LineQueue::spawn("test", STDERR_CAPACITY, writer, marker)), gate, entered, out }
}

impl Rig {
    fn lines(&self) -> Vec<String> {
        String::from_utf8(self.out.lock().unwrap().clone()).unwrap().lines().map(str::to_string).collect()
    }

    /// Close the gate and park the writer inside the write of `first`: the channel is empty and
    /// exactly `STDERR_CAPACITY` more lines fit.
    fn hold_writer_on(&self, first: &str) {
        self.entered.try_iter().for_each(drop);
        self.gate.set(false);
        self.queue.enqueue(first.to_string());
        self.entered.recv_timeout(GUARD).expect("the writer never took the first line");
    }

    fn release_until_written(&self, lines: u64) {
        self.gate.set(true);
        let deadline = Instant::now() + GUARD;
        while self.queue.stats().written < lines {
            assert!(Instant::now() < deadline, "the released writer did not drain");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// 10 000 offers return while the writer is blocked; at most CAPACITY + 1 are accepted and every
/// other is counted, exactly.
#[test]
fn a_blocked_writer_cannot_block_a_caller() {
    let r = rig(false, false);
    let (done_tx, done_rx) = channel();
    let q = r.queue.clone();
    std::thread::spawn(move || {
        for i in 0..10_000 {
            q.enqueue(format!("line {i}"));
        }
        let _ = done_tx.send(());
    });
    done_rx.recv_timeout(GUARD).expect("offering 10 000 lines blocked behind the writer");
    let stats = r.queue.stats();
    assert_eq!(stats.written, 0, "the writer is still blocked");
    assert_eq!(stats.offered, 10_000);
    let accepted = stats.offered - stats.dropped;
    assert!(accepted <= STDERR_CAPACITY as u64 + 1, "{accepted} accepted");
    assert!(accepted >= STDERR_CAPACITY as u64, "{accepted} accepted");

    r.gate.set(true);
    assert!(r.queue.flush(GUARD));
    let written: Vec<String> = r.lines().into_iter().filter(|l| l.starts_with("line ")).collect();
    assert_eq!(written.len() as u64, accepted);
    assert_eq!(accepted + r.queue.stats().dropped, 10_000);
}

/// Each gap is marked once, before the first line accepted after it, with its own count; a run
/// without drops has no marker.
#[test]
fn a_gap_is_reported_on_the_first_line_after_it() {
    let r = rig(true, false);
    let cap = STDERR_CAPACITY;
    let (k1, k2) = (7, 13);
    let mut expected = Vec::new();

    r.hold_writer_on("a0");
    expected.push("a0".to_string());
    for i in 1..=cap {
        r.queue.enqueue(format!("a{i}"));
        expected.push(format!("a{i}"));
    }
    for i in 0..k1 {
        r.queue.enqueue(format!("lost-a{i}"));
    }
    r.release_until_written(cap as u64 + 1);
    r.queue.enqueue("b0".into());
    expected.push(marker(k1));
    expected.push("b0".into());
    r.release_until_written(cap as u64 + 2);

    // Gap 2, after a release and a refill: its own count, not a running total.
    r.hold_writer_on("c0");
    expected.push("c0".to_string());
    for i in 1..=cap {
        r.queue.enqueue(format!("c{i}"));
        expected.push(format!("c{i}"));
    }
    for i in 0..k2 {
        r.queue.enqueue(format!("lost-c{i}"));
    }
    r.release_until_written(2 * cap as u64 + 3);
    r.queue.enqueue("d0".into());
    expected.push(marker(k2));
    expected.push("d0".into());
    r.release_until_written(2 * cap as u64 + 4);

    assert_eq!(r.lines(), expected);

    let clean = rig(true, false);
    let lines: Vec<String> = (0..100).map(|i| format!("clean {i}")).collect();
    for l in &lines {
        clean.queue.enqueue(l.clone());
    }
    assert!(clean.queue.flush(GUARD));
    assert_eq!(clean.lines(), lines);
}

/// A flush returns once every accepted line is written, and at its deadline when the writer is
/// blocked.
#[test]
fn flush_waits_for_written_lines_and_is_bounded_when_blocked() {
    let r = rig(true, false);
    for i in 0..500 {
        r.queue.enqueue(format!("line {i}"));
    }
    assert!(r.queue.flush(GUARD), "a free writer caught up");
    assert_eq!(r.lines().len(), 500, "flush returned before every line was written");

    r.hold_writer_on("stuck");
    let (tx, rx) = channel();
    let q = r.queue.clone();
    std::thread::spawn(move || {
        let _ = tx.send(q.flush(Duration::from_millis(50)));
    });
    let caught_up = rx.recv_timeout(GUARD).expect("flush did not return at its deadline");
    assert!(!caught_up, "a blocked writer is reported as not caught up");
    r.gate.set(true);
}

/// A writer whose every write fails (closed stderr) keeps draining, counts each line as written,
/// never drops at a caller's pace.
#[test]
fn a_failing_writer_keeps_draining() {
    let r = rig(true, true);
    let (tx, rx) = channel();
    let q = r.queue.clone();
    std::thread::spawn(move || {
        let mut all_flushed = true;
        for i in 0..10_000 {
            q.enqueue(format!("line {i}"));
            all_flushed &= q.flush(GUARD);
        }
        let _ = tx.send(all_flushed);
    });
    let all_flushed = rx.recv_timeout(GUARD).expect("a failing writer stalled the queue");
    assert!(all_flushed, "a flush hit its deadline");
    let stats = r.queue.stats();
    assert_eq!(stats.offered - stats.dropped, 10_000, "accepted");
    assert_eq!(stats.dropped, 0);
    assert_eq!(stats.written, 10_000);
    assert!(r.lines().is_empty());
}

/// Drops no later line will carry are marked by the flush; a flush with nothing dropped writes
/// nothing.
#[test]
fn flush_marks_trailing_drops() {
    let r = rig(true, false);
    let k = 5;
    r.hold_writer_on("first");
    for i in 0..STDERR_CAPACITY {
        r.queue.enqueue(format!("queued {i}"));
    }
    for i in 0..k {
        r.queue.enqueue(format!("lost {i}"));
    }
    r.gate.set(true);
    assert!(r.queue.flush(GUARD));
    let lines = r.lines();
    assert_eq!(lines.len(), STDERR_CAPACITY + 2);
    assert_eq!(lines.last(), Some(&marker(k)));
    assert_eq!(lines.iter().filter(|l| l.contains("stderr lines dropped")).count(), 1);

    assert!(r.queue.flush(GUARD));
    assert_eq!(r.lines(), lines, "a second flush with nothing dropped wrote a line");
}

/// Run `finish` on a thread, failing if it is still running after `GUARD`: the caller must never
/// block behind the writer.
fn finish_within_guard(r: &Rig, text: &str, timeout: Duration) -> bool {
    let (tx, rx) = channel();
    let (q, text) = (r.queue.clone(), text.to_string());
    std::thread::spawn(move || {
        let _ = tx.send(q.finish(&text, timeout));
    });
    rx.recv_timeout(GUARD).expect("finish did not return at its deadline")
}

/// The final text behind a blocked writer returns at the deadline, reports not caught up, and is
/// written once the writer is free.
#[test]
fn finish_returns_at_the_deadline_behind_a_blocked_writer() {
    let r = rig(true, false);
    r.hold_writer_on("stuck");
    let start = Instant::now();
    let caught_up = finish_within_guard(&r, "final text\n", Duration::from_millis(50));
    assert!(!caught_up, "a blocked writer is reported as not caught up");
    let bound = Duration::from_millis(50) + Duration::from_secs(2);
    assert!(start.elapsed() < bound, "finish took {:?}", start.elapsed());
    r.release_until_written(2);
    assert_eq!(r.lines(), ["stuck", "final text"]);
}

/// Queued lines come first, the text is written once, inner newlines kept, exactly one trailing
/// newline.
#[test]
fn finish_writes_the_text_after_queued_lines() {
    let r = rig(true, false);
    r.queue.enqueue("before 0".into());
    r.queue.enqueue("before 1".into());
    assert!(r.queue.finish("unknown command: x\n\nUSAGE\n    one\n", GUARD), "a free writer caught up");
    let out = String::from_utf8(r.out.lock().unwrap().clone()).unwrap();
    assert_eq!(out, "before 0\nbefore 1\nunknown command: x\n\nUSAGE\n    one\n");

    let bare = rig(true, false);
    assert!(bare.queue.finish("error: no such folder", GUARD));
    assert_eq!(String::from_utf8(bare.out.lock().unwrap().clone()).unwrap(), "error: no such folder\n");
    assert_eq!(bare.queue.stats().offered, 1, "the text is one queue item");
}

/// A full queue refuses the text: `finish` returns at its deadline, the text is counted once, a
/// later flush marks it with the lines dropped before it, and it is never written.
#[test]
fn finish_on_a_full_queue_marks_the_dropped_text() {
    let r = rig(true, false);
    let k = 3;
    r.hold_writer_on("a0");
    for i in 1..=STDERR_CAPACITY {
        r.queue.enqueue(format!("a{i}"));
    }
    for i in 0..k {
        r.queue.enqueue(format!("lost {i}"));
    }
    let before = r.queue.stats();
    let caught_up = finish_within_guard(&r, "the final text\n", Duration::from_millis(50));
    assert!(!caught_up, "a full queue behind a held writer is not caught up");
    let after = r.queue.stats();
    assert_eq!(after.offered, before.offered + 1, "offered");
    assert_eq!(after.dropped, before.dropped + 1, "dropped");

    r.release_until_written(STDERR_CAPACITY as u64 + 1);
    assert!(r.queue.flush(GUARD), "a released writer caught up");
    let lines = r.lines();
    assert_eq!(lines.last(), Some(&marker(k + 1)), "the marker counts the text with the other drops");
    assert!(!lines.iter().any(|l| l.contains("the final text")), "a refused text was written");
}

#[test]
fn finish_with_empty_text_only_flushes() {
    let r = rig(true, false);
    r.queue.enqueue("queued".into());
    assert!(r.queue.finish("", GUARD));
    assert_eq!(r.queue.stats().offered, 1, "an empty text was offered");
    assert_eq!(r.lines(), ["queued"]);
}

/// With no writer thread the text is dropped and counted, and `finish` never reports a caught-up
/// writer.
#[test]
fn finish_without_a_writer_reports_not_caught_up() {
    let q = LineQueue::without_writer();
    assert!(!q.finish("error: the operator's only clue\n", GUARD));
    let stats = q.stats();
    assert_eq!((stats.offered, stats.dropped, stats.written), (1, 1, 0));
}
