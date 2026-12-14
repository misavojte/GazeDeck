//! `WriteFailures`: one stream owner's (device or session consumer stream) failed writes in one recording, counted and reported once.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// One per device per recording, plus one for the consumer stream, on the writer thread. Every
/// failed row or NAL is counted in `count` (read live and at stop, footer `integrity.io_failures`
/// or `totals.consumer_io_failures`). The first also goes to the
/// operator (channel 2, ERROR) and stderr; a full disk at 200 Hz would flood both.
pub(super) struct WriteFailures {
    count: Arc<AtomicU64>,
    reported: bool,
    /// `None` only for the consumer stream of a session with no devices: stderr only.
    log: Option<(u32, crate::logging::DeviceLogFn)>,
    total_key: &'static str,
    /// Device label or "Consumer echoes": leads the toast, so the operator knows whose rows are missing.
    owner: String,
    /// In the log line only, with the stream and the error: an unplugged drive or lost network share fails like a full disk, so the toast names no cause.
    dir: String,
}

impl WriteFailures {
    pub(super) fn new(
        count: Arc<AtomicU64>,
        log: Option<(u32, crate::logging::DeviceLogFn)>,
        owner: &str,
        dir: &std::path::Path,
        total_key: &'static str,
    ) -> Self {
        Self { count, reported: false, log, total_key, owner: owner.to_string(), dir: dir.display().to_string() }
    }

    /// Operator line (channel 2, topic `WriteFailures`): whose rows, then what to do.
    pub(super) fn toast(&self) -> String {
        format!(
            "{}: disk write failed, rows are missing from this recording. Stop, free disk space, then start a new recording.",
            self.owner
        )
    }

    pub(super) fn note(&mut self, stream: &str, e: &dyn std::fmt::Display) {
        self.count.fetch_add(1, Ordering::Relaxed);
        if std::mem::replace(&mut self.reported, true) {
            return;
        }
        // Channel 3: the details the toast leaves out.
        log::warn!(
            "recording: {stream} write failed in {}: {e}. Later failures are counted, not logged; \
             the total is `{}` in footer.json.",
            self.dir, self.total_key
        );
        if let Some((device_id, log)) = &self.log {
            log(*device_id, "ERROR", &self.toast(), crate::logging::LogTopic::WriteFailures);
        }
    }
}
