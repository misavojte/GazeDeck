//! `SyncWatchdog`: Sender-Report staleness, ticked between packets (RTCP "sync", not std::sync).

use super::supervisor::*;
use std::collections::HashSet;
use crate::logging::{DeviceLogFn, emit_device_log};

/// WARN through the device log the first time RTCP Sender Reports on a media go quiet longer than [`SYNC_STALE_WARN_SECS`]: the RTP-to-Unix mapping extrapolates from the last SR, so timestamps drift at the sender's crystal rate.
///
/// Driven from the packet loop (`due()`), not its own timer, which would race the socket.
pub(crate) struct SyncWatchdog {
    pub(super) last_check: std::time::Instant,
    pub(super) warned_media: HashSet<usize>,
}

impl SyncWatchdog {
    pub fn new() -> Self {
        Self {
            // First check one full period out: the first moments have no SR yet.
            last_check: std::time::Instant::now(),
            warned_media: HashSet::new(),
        }
    }

    /// True (and re-armed) at most once per [`WATCHDOG_TICK_MS`].
    pub fn due(&mut self) -> bool {
        if self.last_check.elapsed().as_millis() as u64 >= WATCHDOG_TICK_MS {
            self.last_check = std::time::Instant::now();
            true
        } else {
            false
        }
    }

    /// Check one media's SR age. `key` de-duplicates warnings (once per stale episode, re-armed on recovery); `age` `None` is startup, never warned.
    pub fn check_media(
        &mut self,
        key: usize,
        name: &str,
        age: Option<f64>,
        dev_id: u32,
        log: &DeviceLogFn,
    ) {
        match age {
            Some(age) if age > SYNC_STALE_WARN_SECS => {
                if self.warned_media.insert(key) {
                    emit_device_log(
                        log,
                        dev_id,
                        "WARN",
                        &format!(
                            "{name}: RTCP Sender Report stale ({age:.1}s since last) -- \
                             timestamps extrapolating from an aging anchor"
                        ),
                    );
                }
            }
            Some(_) => {
                // Fresh again: re-arm so a future stale episode warns anew.
                self.warned_media.remove(&key);
            }
            None => {}
        }
    }
}
