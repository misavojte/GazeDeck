//! Between-packet housekeeping on the pump's reader task, one implementation for every tracker. None may await: a parked reader fills the kernel buffer.
//!
//! 1. RTCP SR-staleness warning;
//! 2. implausible-device-clock report (`SyncWatchdog` reads a `None` SR age as startup, the state a device with no time source is stuck in);
//! 3. per-media clock-window record and clock-pair drain for the footer;
//! 4. session keepalive: a non-blocking write between reads.
//!
//! Callers gate on `SyncWatchdog::due()`: at most once per watchdog tick. A tracker supplies only its media enumeration and one sentence of operator advice.

use std::cell::Cell;
use std::sync::Arc;

use crate::device::{DeviceTelemetry};
use crate::logging::{DeviceLogFn, emit_device_log};
use crate::device::sync_watchdog::SyncWatchdog;
use crate::clock::rtp_clock::{ClockPair, MediaObservation};
use crate::rtsp::RtpAccounting;

/// One media's clock state as last seen. Carries drained clock pairs, not a handle: the drain is destructive (`RtpClock::take_clock_pairs`).
pub struct MediaClockView {
    pub media_id: usize,
    /// Telemetry and log key, "gaze" or "video" (the Neon names a whole RTSP session, the Tobii two media inside one).
    pub name: &'static str,
    pub obs: MediaObservation,
    pub pairs: Vec<ClockPair>,
    /// RTP packet accounting for the footer; `Default` for a session that does not track it.
    pub link: RtpAccounting,
}

/// What `Housekeeper` needs from a session: a supertrait of [`TrackerStream`](crate::device::TrackerStream) since the session holds the clocks; generic, so it monomorphises per tracker.
pub trait SessionClock {
    /// Process-unique connection id: tells one session's clock window from its successor's after a reconnect.
    fn session_epoch(&self) -> u64;

    /// Append one view per media, draining its clock pairs; `out` arrives empty.
    fn drain_media_state(&self, out: &mut Vec<MediaClockView>);

    /// Non-blocking keepalive write; the default no-op is for sessions with nothing to keep alive (conformance fakes).
    fn poll_keepalive(&self) {}
}

pub(crate) struct Housekeeper {
    dev_id: u32,
    /// Vendor remedy for a device with no usable time source: one sentence, the only part of the report that differs.
    clock_remedy: &'static str,
    log: DeviceLogFn,
    telemetry: Arc<DeviceTelemetry>,
    /// One-shot latch for the implausible-clock report. A `Cell` (`PumpSource::check_sync` has only `&self`); per stream, never a `static` (a global latch silences the second device).
    clock_warned: Cell<bool>,
    /// Reused across ticks: a healthy session allocates nothing.
    scratch: std::cell::RefCell<Vec<MediaClockView>>,
}

impl Housekeeper {
    pub(crate) fn new(
        dev_id: u32,
        clock_remedy: &'static str,
        log: DeviceLogFn,
        telemetry: Arc<DeviceTelemetry>,
    ) -> Self {
        Self {
            dev_id,
            clock_remedy,
            log,
            telemetry,
            clock_warned: Cell::new(false),
            scratch: std::cell::RefCell::new(Vec::with_capacity(2)),
        }
    }

    pub(crate) fn service<S: SessionClock>(&self, watchdog: &mut SyncWatchdog, session: &S) {
        let epoch = session.session_epoch();
        let mut media = self.scratch.borrow_mut();
        media.clear();
        session.drain_media_state(&mut media);

        for view in media.drain(..) {
            let MediaClockView { media_id, name, obs, pairs, link } = view;
            watchdog.check_media(media_id, name, obs.sr_age_s, self.dev_id, &self.log);
            self.telemetry.observe(name, media_id, epoch, obs);
            self.telemetry.observe_link(name, media_id, link);
            self.telemetry.record_clock_pairs(name, media_id, pairs);

            // A media whose every SR the NTP plausibility gate refuses never anchors and the watchdog (None age = startup) never warns: without this the gate trades a corrupt recording for an undiagnosable empty one.
            if obs.sr_age_s.is_none() && obs.sr_rejected > 0 && !self.clock_warned.get() {
                self.clock_warned.set(true);
                emit_device_log(
                    &self.log,
                    self.dev_id,
                    "WARN",
                    &format!(
                        "{name}: device clock implausible; {} RTCP Sender Report(s) \
                         refused (first decoded as {:.0} Unix s). No timestamped data \
                         can be produced on this stream; {}",
                        obs.sr_rejected,
                        obs.first_rejected_ntp.unwrap_or(0.0),
                        self.clock_remedy,
                    ),
                );
            }
        }

        // Once per session, not per media: one session, one liveness timer.
        session.poll_keepalive();
    }
}
