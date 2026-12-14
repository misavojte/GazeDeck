//! The process's stderr [`LineQueue`], spawned on first use: the only direct writer to stderr.

use std::sync::OnceLock;
use std::time::Duration;

use super::line_queue::{LineQueue, LineStats};

/// Lines held while the writer is blocked. A line is a few hundred bytes, and what fills it is a
/// reader that stopped reading, when the drop count is the answer, not the depth.
pub const STDERR_CAPACITY: usize = 1024;

/// How long an exit waits for queued lines ([`flush_stderr`]); a writer still blocked is behind an
/// unread pipe and dies with the process.
pub const STDERR_FLUSH_WAIT: Duration = Duration::from_secs(1);

pub(crate) fn marker(n: u64) -> String {
    format!("[WARN  gazedeck] {n} stderr lines dropped: stderr was not read")
}

static PROCESS: OnceLock<LineQueue> = OnceLock::new();

fn process() -> &'static LineQueue {
    PROCESS.get_or_init(|| LineQueue::spawn("gazedeck-stderr", STDERR_CAPACITY, std::io::stderr(), marker))
}

/// One line (no trailing newline). Never blocks: a full queue drops it, counts it, and the next
/// line written carries a marker with the count.
pub fn enqueue_stderr_line(line: String) {
    process().enqueue(line);
}

/// Wait at most `timeout` for every line accepted before the call; marks trailing drops first.
/// `true` when the writer caught up (or nothing was ever queued); `false` when blocked: the caller
/// must not write to stderr itself (the writer holds std's stderr lock).
pub fn flush_stderr(timeout: Duration) -> bool {
    PROCESS.get().is_none_or(|q| q.flush(timeout))
}

/// The process's last stderr output (usage or error text, possibly several lines): handed to the
/// writer and flushed once, at most [`STDERR_FLUSH_WAIT`]. Never writes stderr itself, so an unread
/// pipe cannot hold the exit. Empty `text` only flushes (spawns no writer). After `false` the
/// process may exit with the text unwritten. A controller that reads stderr only after exit
/// (Python `p.stdout.read(); p.stderr.read()`) gets a text larger than the pipe cut off after
/// `STDERR_FLUSH_WAIT`, no marker on the stream, the count only in [`stderr_stats`]. See
/// `LineQueue::finish`.
pub fn finish_stderr(text: &str) -> bool {
    if text.is_empty() {
        return flush_stderr(STDERR_FLUSH_WAIT);
    }
    process().finish(text, STDERR_FLUSH_WAIT)
}

/// Behind `stopped.stderr_dropped`: since process start.
pub fn stderr_stats() -> LineStats {
    PROCESS.get().map(LineQueue::stats).unwrap_or_default()
}
