//! The reporting channels 2 (operator) and 3 (console) and the one stderr queue under them. In:
//! `log` facade records, `orchestrator::log` lines, panic messages, `DeviceLogFn` calls. Out: lines
//! on process stderr from one OS thread, drops marked in band. Channel 1 (the recording) is
//! `recording`'s.
//!
//! # Three channels
//!
//! Not interchangeable: confused, an operator-facing remedy lands in a facade with no logger
//! installed, invisible for the life of the app.
//!
//! 1. **Changes how recorded data is interpreted**: the recording (`footer.json` `integrity` and
//!    `clock_sync`, the journal, an in-band column). A dropped row, a confirmed clock step, a
//!    refused firmware variant: an analyst months later must see it; a console line is no record.
//! 2. **Operator can act now**: [`DeviceLogFn`] to the `device:log` toast ("Update the Companion
//!    app", "set the phone's clock", "detection is shedding frames"). [`LogTopic::Link`] lines
//!    restate link state; the GUI shows them in the device row + live banner, not as a toast.
//!    [`LogTopic::WriteFailures`] lines restate failed disk writes; the GUI shows the pill + Stop line instead.
//! 3. **Everything else** (banners, transport detail, failures that cannot be written into the
//!    artefact they describe, like a failed footer): stderr through [`init_stderr_logger`].
//!
//! Nothing load-bearing may depend on stderr being read: it keeps `cargo test`, the harnesses and
//! `npm run tauri dev` from being silent.
//!
//! # The stderr queue
//!
//! Every stderr line of the process goes through one bounded [`LineQueue`] (`stderr_queue`,
//! [`STDERR_CAPACITY`] lines) drained by one lazily spawned OS thread; a caller does a `try_send`
//! and returns, a full queue drops the line and counts it. Never `stderr().lock()` plus a
//! synchronous write: from the RTP socket reader and stage tasks, a controller that pipes stderr
//! and does not read it stalls the recording after ~4 KiB of warnings. A run of drops is reported
//! in band on the next line written (`[WARN  gazedeck] <n> stderr lines dropped: stderr was not
//! read`, `n` counting that gap only). [`flush_stderr`] waits, bounded, for the lines accepted so
//! far (`GazeDeck::shutdown` calls it); [`finish_stderr`] is the CLI's exit: final usage or error
//! text is queued like any line and flushed once, bounded, so no client writes stderr itself and an
//! unread pipe cannot hold the exit code.
//!
//! # Why stderr and not a file
//!
//! A file sink under category 3 promises durability for messages whose durable home is the
//! recording, and is unsafe: the writer reports channel overflow when the disk cannot keep up, so a
//! file sink adds a write per event to the disk that is already the bottleneck (the overflow report
//! is edge-triggered for the same reason).

mod device_log;
mod line_queue;
#[cfg(test)]
mod line_queue_tests;
mod stderr_logger;
mod stderr_queue;

pub use device_log::{emit_device_log, emit_link_log, DeviceLogFn, LogTopic};
pub use stderr_logger::{init_stderr_logger, LOG_LEVEL_ENV};
#[cfg(test)]
pub(crate) use stderr_logger::capture_log;
pub use line_queue::{LineQueue, LineStats};
pub use stderr_queue::{
    enqueue_stderr_line, finish_stderr, flush_stderr, stderr_stats, STDERR_CAPACITY, STDERR_FLUSH_WAIT,
};
