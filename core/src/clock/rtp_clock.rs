//! The clock model: RTP timestamps to the device's NTP-aligned Unix seconds. Host wall and host monotonic never enter cross-stream alignment (durations, UI staleness, `host_wall_ts` only).
//! Invariants:
//! 1. a packet with no anchor is dropped, never stamped with a guess;
//! 2. a Sender Report with an implausible NTP field is refused before it gets here, on every tracker, through one decode (`NTP = 0` reads as 1900 and the floor refuses it; the range stays half-open at the era-0 rollover);
//! 3. the mapping anchors on the *oldest* retained report, so a new one never shifts timestamps already issued; the rate is a least-squares fit through that anchor over the rolling window;
//! 4. staleness is observable per media stream: the mapping extrapolates from the last report at the sender's crystal-drift rate.

use std::cell::RefCell;
use super::DeviceTime;
use std::collections::VecDeque;
use std::time::Instant;


/// RTCP Sender Report (NTP, `RTP_ts`) samples kept per media. The oldest is the conversion anchor so new SRs do NOT retroactively change stamped times; the origin-to-newest span measures the empirical rate, absorbing crystal drift and SDP-nominal error.
const CLOCK_SYNC_HISTORY: usize = 8;

/// Per-media clock sync state: `unix_s = ntp_origin + (rtp_ts - rtp_origin) / empirical_rate` from the SRs of one media. Below 2 SRs it uses the SDP-nominal rate anchored at the latest SR. `None` until the first SR, so callers MUST drop packets whose `rtp_to_unix` is `None`.
#[derive(Debug)]
pub struct RtpClock {
    /// (`ntp_unix_seconds`, `rtp_ts`) pairs, oldest at front.
    samples: VecDeque<(f64, u32)>,
    /// SDP-advertised clock rate (Hz). Used until two SRs.
    nominal_rate: f64,
    /// Instant of the last `push_sr`: the watchdog for a silent media.
    last_update: Option<Instant>,
    /// First SR that disagreed with the window, held until a second confirms a clock step.
    pending_step: Option<(f64, u32)>,
    /// Reports admitted over this media's lifetime. Monotone: eviction and steps discard
    /// samples, not the count. Read through [`RtpClock::window`].
    sr_accepted: u64,
    /// Confirmed sender-clock steps, and device times of first and last. Recorded because after
    /// a step every timestamp sits on a different mapping: a fact about the data.
    steps_confirmed: u32,
    first_step_ntp: Option<f64>,
    last_step_ntp: Option<f64>,
    /// [`ClockPair`]s since the last [`RtpClock::take_clock_pairs`]. `RefCell` because driver housekeeping holds only `&self`; the pump task is sole owner. Bounded by [`MAX_PENDING_CLOCK_PAIRS`]: if undrained, the newest are dropped.
    pending_pairs: RefCell<Vec<ClockPair>>,
}

/// What one media's RTP->Unix mapping is built from. Recorded per session because SR cadence sets the **lever arm** of the mapping's error: `rtp_to_unix` is a line pinned at the oldest retained report, so a packet's error is `dt*eps` from the far end of a window `CLOCK_SYNC_HISTORY` deep; whether that exceeds `max_pose_age` turns on the report interval, so it is measured. The interval is in **device** seconds from the NTP fields; [`RtpClock::sync_age_seconds`] answers the host-side question of whether reports still arrive.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ClockWindow {
    /// Reports admitted over the media's lifetime, across evictions and steps.
    pub sr_accepted: u64,
    /// Reports currently retained, at most `CLOCK_SYNC_HISTORY`.
    pub retained: usize,
    /// Mean device-clock interval between retained reports, `(ntp_newest - ntp_oldest) / (retained - 1)`; `None` below two. Current epoch, admitted reports only (duplicates, a held step candidate and gate refusals excluded). A mean over at most 7 intervals of a jittery quantity: good for a 3x-uncertainty question, not tighter.
    pub mean_sr_interval_s: Option<f64>,
    /// Confirmed sender-clock steps. Non-zero means the device-time axis is piecewise.
    pub steps_confirmed: u32,
    /// Device time of the first and last step: the bracket outside which the mapping was
    /// continuous. With more than two steps only the outer bracket survives.
    pub first_step_ntp: Option<f64>,
    pub last_step_ntp: Option<f64>,
}

/// One Sender Report from both clocks: the device's at generation (`device_s`, the SR NTP field) and the host's at arrival (`host_s`, [`super::host_wall_s`]). Recorded so the offset can be bounded offline: `host_s - device_s = one_way_delay - offset`, and the window minimum pins the offset to the smallest transit delay. That is only a lower bound: on a Neon gaze link transit measured 17 ms at start and 70 ms four minutes in, a standing queue read as clock. So `analysis::delivery` rests `A` on Time Echo where the footer has it and uses these pairs as fallback and queueing history. Recorded for every report that passed the NTP gate (admitted, duplicate or held step candidate): the one refused at a step is the one the estimator must see. Never enters `rtp_to_unix`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockPair {
    pub device_s: f64,
    pub host_s: f64,
}

/// Cap on undrained [`ClockPair`]s per media. Drivers drain every 2 s watchdog tick; this is
/// over an hour at 1 Hz, so it only bites on a `RtpClock` nobody services.
const MAX_PENDING_CLOCK_PAIRS: usize = 4096;

/// Fixed part of the step-detection tolerance, seconds: SR scheduling jitter.
const STEP_SLACK_BASE_S: f64 = 0.5;

/// Interval-proportional part of the step-detection tolerance.
const STEP_SLACK_FRACTION: f64 = 0.10;



/// Largest RTP-from-anchor difference [`RtpClock::rtp_to_unix`] will map. Half the `i32` range,
/// refused *before* a wrap aliases a timestamp ~13 h into the past. Reachable only in a
/// multi-hour RTCP outage on 90 kHz video; 200 Hz gaze cannot approach it in a session.
const MAX_RTP_ANCHOR_DIFF_TICKS: u32 = 1 << 30;

impl RtpClock {
    #[must_use] 
    pub fn new(nominal_rate: f64) -> Self {
        Self {
            samples: VecDeque::new(),
            nominal_rate,
            last_update: None,
            pending_step: None,
            sr_accepted: 0,
            steps_confirmed: 0,
            first_step_ntp: None,
            last_step_ntp: None,
            pending_pairs: RefCell::new(Vec::new()),
        }
    }

    /// Drain the [`ClockPair`]s since the last call. Watchdog cadence, never per packet.
    pub fn take_clock_pairs(&self) -> Vec<ClockPair> {
        self.pending_pairs.take()
    }

    /// Feed one RTCP Sender Report. A report disagreeing with the window's slope by more than the tolerance may be a sender clock step (NTP correction on the phone): a line through a discontinuity would corrupt every later timestamp. Two rules:
    /// 1. **Judge against `measured_rate()`, not the SDP nominal**: against a nominal ~17% off with 15 s between reports every healthy report would look like a step and wipe the window.
    /// 2. **Require two consecutive disagreements**: one jittery report must not destroy eight good samples. A real step persists; the cost is one extra SR interval on the pre-step mapping (the conservative side).
    ///
    /// On a confirmed step the window re-anchors on the *first* report of the new epoch, so the oldest-sample-is-anchor invariant holds.
    pub fn push_sr(&mut self, ntp_unix: f64, rtp_ts: u32) {
        // A report arrived: the media is alive whether or not the sample is accepted (the watchdog measures silence, not agreement).
        self.last_update = Some(Instant::now());

        // Both clocks, once, before any admission decision: the offset estimator wants every plausible report.
        {
            let pairs = self.pending_pairs.get_mut();
            if pairs.len() < MAX_PENDING_CLOCK_PAIRS {
                pairs.push(ClockPair {
                    device_s: ntp_unix,
                    host_s: super::host_wall_s(),
                });
            }
        }

        // A duplicate or reordered SR (RTP does not advance) adds a zero or negative span and drags the slope: drop it. A report whose RTP advances but NTP does not is a backwards sender-clock step, not a reorder: it must reach the step machinery below (`actual = ntp - last_ntp` goes negative, a second corroborating report confirms it).
        if let Some(&(_last_ntp, last_rtp)) = self.samples.back() {
            if (rtp_ts.wrapping_sub(last_rtp) as i32) <= 0 {
                return;
            }
        }

        // The guard runs only once the window has its own slope: with one sample `measured_rate()` is the SDP nominal and a badly wrong nominal would reject the second sample forever. The first two go in unguarded; if they straddle a step, the following reports re-anchor.
        if self.samples.len() >= 2 {
            let &(last_ntp, last_rtp) = self.samples.back().expect("len >= 2");
            let rate = self.measured_rate();
            let rtp_diff = f64::from(rtp_ts.wrapping_sub(last_rtp) as i32);
            let expected = rtp_diff / rate;
            let actual = ntp_unix - last_ntp;
            let slack = STEP_SLACK_BASE_S + expected.abs() * STEP_SLACK_FRACTION;

            if (actual - expected).abs() > slack {
                match self.pending_step.take() {
                    Some((pending_ntp, pending_rtp)) => {
                        // Confirmed. Re-anchor on the new epoch's first report, unless its two reports disagree with each other (noise on noise): then only the newest is trustworthy. Judged against the nominal rate, the new epoch having no measured one.
                        let span =
                            f64::from(rtp_ts.wrapping_sub(pending_rtp) as i32) / self.nominal_rate;
                        let drift = (ntp_unix - pending_ntp) - span;
                        let epoch_slack =
                            STEP_SLACK_BASE_S + span.abs() * STEP_SLACK_FRACTION;
                        self.samples.clear();
                        if drift.abs() <= epoch_slack {
                            // Counted here, not on arrival: a held candidate is admitted only once corroborated.
                            self.samples.push_back((pending_ntp, pending_rtp));
                            self.sr_accepted += 1;
                        }
                        self.steps_confirmed += 1;
                        self.first_step_ntp.get_or_insert(pending_ntp);
                        self.last_step_ntp = Some(pending_ntp);
                        log::warn!(
                            "[clock_sync] sender clock step confirmed; re-anchoring \
                             (ntp {ntp_unix:.3}, rtp {rtp_ts})"
                        );
                    }
                    None => {
                        // First disagreement: hold it and wait for corroboration.
                        self.pending_step = Some((ntp_unix, rtp_ts));
                        return;
                    }
                }
            } else {
                // The window is healthy, so any held report was an outlier.
                self.pending_step = None;
            }
        }

        self.samples.push_back((ntp_unix, rtp_ts));
        self.sr_accepted += 1;
        while self.samples.len() > CLOCK_SYNC_HISTORY {
            self.samples.pop_front();
        }
    }

    /// Snapshot what the mapping is built from (see [`ClockWindow`]); watchdog cadence (0.5 Hz), never per packet.
    #[must_use]
    pub fn window(&self) -> ClockWindow {
        let retained = self.samples.len();
        let mean_sr_interval_s = match (self.samples.front(), self.samples.back()) {
            (Some(&(oldest, _)), Some(&(newest, _))) if retained >= 2 => {
                Some((newest - oldest) / (retained - 1) as f64)
            }
            _ => None,
        };
        ClockWindow {
            sr_accepted: self.sr_accepted,
            retained,
            mean_sr_interval_s,
            steps_confirmed: self.steps_confirmed,
            first_step_ntp: self.first_step_ntp,
            last_step_ntp: self.last_step_ntp,
        }
    }

    /// Map an RTP timestamp to Unix seconds; `None` before the first SR. Anchors on the *oldest*
    /// retained SR and divides by [`RtpClock::measured_rate`] (the SDP nominal until two SRs).
    #[must_use]
    pub fn rtp_to_unix(&self, rtp_ts: u32) -> Option<DeviceTime> {
        let &(ntp_anchor, rtp_anchor) = self.samples.front()?;
        let ticks = rtp_ts.wrapping_sub(rtp_anchor) as i32;
        // Beyond ~2^30 ticks the signed 32-bit difference nears aliasing: a wrap past 2^31 would stamp the packet ~13.25 h in the past (90 kHz video) with no refusal. Refuse: the packet is dropped as unanchored (invariant 2) and the SR-staleness watchdog tells the operator. ~3.3 h at 90 kHz, ~62 days at 200 Hz gaze.
        if ticks.unsigned_abs() > MAX_RTP_ANCHOR_DIFF_TICKS {
            return None;
        }
        let diff = f64::from(ticks);
        Some(DeviceTime(ntp_anchor + diff / self.measured_rate()))
    }

    /// Seconds since the last SR, or `None` if never received.
    #[must_use] 
    pub fn sync_age_seconds(&self) -> Option<f64> {
        self.last_update.map(|i| i.elapsed().as_secs_f64())
    }

    #[must_use] 
    pub fn is_synced(&self) -> bool {
        !self.samples.is_empty()
    }

    /// Empirical clock rate from the SR window by **least squares over every retained report**; the SDP nominal until two SRs. The fit passes through the anchor (oldest retained report) so a new SR does not move the timestamp at the anchor: minimising `sum (dntp_i - drtp_i*s)^2` over seconds-per-tick `s` gives the closed form below. (Endpoints-only left the estimate at the mercy of two samples; WebRTC regresses over its whole window.)
    #[must_use]
    pub fn measured_rate(&self) -> f64 {
        if self.samples.len() < 2 {
            return self.nominal_rate;
        }
        let &(ntp_anchor, rtp_anchor) = self.samples.front().expect("len >= 2");

        let mut sum_rr = 0.0; // Σ Δrtp²
        let mut sum_rn = 0.0; // Σ Δrtp·Δntp
        for &(ntp, rtp) in self.samples.iter().skip(1) {
            let d_rtp = f64::from(rtp.wrapping_sub(rtp_anchor) as i32);
            let d_ntp = ntp - ntp_anchor;
            sum_rr += d_rtp * d_rtp;
            sum_rn += d_rtp * d_ntp;
        }

        // `sum_rn` is seconds·ticks and `sum_rr` ticks², so the ratio is seconds per tick; invert for
        // Hz. Guard the degenerate window (identical reports, or an untrustworthy span).
        if sum_rr > 0.0 && sum_rn > 1e-12 {
            let rate = sum_rr / sum_rn;
            if rate.is_finite() && rate > 0.0 {
                return rate;
            }
        }
        self.nominal_rate
    }
}

// ── RTCP Sender Report NTP admission ──
// RFC 3550 §6.4.1 permits a sender with no wallclock to emit NTP zero or an uptime-based value and says nothing about the receiver. GazeDeck publishes the absolute value, so it needs its own admission test; no RTP stack surveyed has one (WebRTC: `value_ != 0`; GStreamer, FFmpeg, live555 validate nothing). Floors in clock-discipline software are derived from an event (systemd: build-time `TIME_EPOCH`; gpsd: GPS epoch); both constants below follow that.

/// Seconds between the NTP epoch (1900-01-01) and the Unix epoch (1970-01-01).
const NTP_UNIX_EPOCH_DELTA_S: f64 = 2_208_988_800.0;

/// Oldest Unix timestamp an RTCP Sender Report may plausibly carry: **2020-06-02T00:00:00Z, the launch of the Tobii Pro Glasses 3**, the oldest device GazeDeck can ingest. The floor must be strictly above every never-set clock value (1900-01-01 `NTP = 0`, 1970-01-01 dead Android RTC, 1980-01-06 GPS week zero) and strictly below the earliest genuine recording.
/// **Maintenance is directional: the floor moves *down* if a device older than 2020-06 is ever ingested, never up.** Too early only weakens detection; too late refuses genuine sessions.
/// It also subsumes RFC 3550 §6.4.1's discriminator: until 2036 every msw with the high bit clear maps to Unix < -61 505 152 (1968), far below this floor.
const MIN_PLAUSIBLE_SR_UNIX_S: f64 = 1_591_056_000.0;

/// Exclusive ceiling on a plausible SR Unix timestamp: **2036-02-07T06:28:16Z = 2^32 - 2 208 988 800, NTP era-0 exhaustion.** A property of [`ntp_to_unix`], not a policy: `msw - 2208988800` is defined only in era 0 and silently returns a 1900-ish date at the rollover. Effectively unreachable (only the final `f64` ulp rounds onto the bound), so all of era 0 is admitted.
const MAX_PLAUSIBLE_SR_UNIX_S: f64 = 2_085_978_496.0;

/// Device Unix seconds a genuine timestamp can carry: `[floor, ceiling)` above. One definition for the Sender Report gate.
pub(crate) const PLAUSIBLE_DEVICE_UNIX_S: std::ops::Range<f64> = MIN_PLAUSIBLE_SR_UNIX_S..MAX_PLAUSIBLE_SR_UNIX_S;

/// Convert an RTCP Sender Report's 64-bit NTP field to Unix seconds. Era-0 only (see [`MAX_PLAUSIBLE_SR_UNIX_S`]).
pub(crate) fn ntp_to_unix(ntp_msw: u32, ntp_lsw: u32) -> f64 {
    (f64::from(ntp_msw) - NTP_UNIX_EPOCH_DELTA_S) + (f64::from(ntp_lsw) / 4_294_967_296.0)
}

/// Admission test for a Sender Report's NTP field. `None` means do not feed [`RtpClock`].
pub(crate) fn sr_ntp_to_unix(ntp_msw: u32, ntp_lsw: u32) -> Option<f64> {
    sr_unix_is_plausible(ntp_to_unix(ntp_msw, ntp_lsw))
}

/// The admission test over an already-decoded Unix value, reached only via [`sr_ntp_to_unix`].
fn sr_unix_is_plausible(ntp_unix: f64) -> Option<f64> {
    PLAUSIBLE_DEVICE_UNIX_S.contains(&ntp_unix)
        .then_some(ntp_unix)
}

/// Per-media record of Sender Reports refused by [`sr_ntp_to_unix`], held *outside* [`RtpClock`]: `push_sr` refreshes `last_update` before its own tests and runs the two-strike `pending_step` machinery, which would give a permanently fresh-looking watchdog or, after one corroboration, 1900-01-01 as the anchor.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct SrRejects {
    /// Reports refused since the last plausible one.
    pub(crate) count: u32,
    /// Unix seconds from the first refusal of this episode: tells 1900-01-01 (`NTP = 0`) from
    /// 1970-01-01 (dead RTC).
    pub(crate) first_ntp_unix: f64,
    /// One-shot latch for the WARN, re-armed when a plausible report lands: edge-triggered per episode, never per report (measured cadence 3 s per media on Neon, ~40 reports a minute over two media, which would bury the discontinuity and `dsRefLost` events).
    pub(crate) warned: bool,
}

/// Everything a driver records about one media's clock, in one lookup: the only consistent view (an SR between two lookups would pair a fresh window with a stale refusal count).
#[derive(Debug, Clone, Copy, Default)]
pub struct MediaObservation {
    pub window: ClockWindow,
    /// Reports refused by the gate since the last plausible one.
    pub sr_rejected: u32,
    /// Unix seconds from the first refusal of the current episode: tells `NTP = 0` from a dead RTC
    /// in the footer. `None` when nothing refused.
    pub first_rejected_ntp: Option<f64>,
    /// Host-monotonic seconds since the last report; `None` before the first. A duration.
    pub sr_age_s: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;


    // -- SR NTP plausibility ---------------------------------------------------

    /// Records the negatives the gate exists for. `RtpClock`'s monotonicity guard already refuses
    /// a mid-session `NTP = 0`, so the hole is bootstrap-only: the first SR becomes the anchor.
    #[test]
    fn sr_ntp_gate_refuses_every_never_set_clock() {
        // RFC 3550 §6.4.1: a sender with no wallclock MAY send zero.
        assert_eq!(sr_ntp_to_unix(0, 0), None);
        assert_eq!(sr_ntp_to_unix(0, 0x8000_0000), None);
        // Uptime-relative NTP (one hour), also RFC-permitted.
        assert_eq!(sr_ntp_to_unix(3_600, 0), None);
        // A dead Android RTC reading 1970-01-01: likelier than zero, and missed by WebRTC's `value_ != 0`.
        assert_eq!(sr_ntp_to_unix(2_208_988_800, 0), None);
        // GPS week zero, 1980-01-06.
        assert_eq!(sr_ntp_to_unix(2_524_953_600, 0), None);
        // One second below the floor.
        let just_under = 2_208_988_800u32 + 1_591_056_000u32 - 1;
        assert_eq!(sr_ntp_to_unix(just_under, 0), None);
    }

    #[test]
    fn sr_ntp_gate_admits_the_floor_and_a_real_recording_date() {
        // The floor itself: 2020-06-02T00:00:00Z, the Tobii Pro Glasses 3 launch.
        let floor_msw = 2_208_988_800u32 + 1_591_056_000u32;
        let at_floor = sr_ntp_to_unix(floor_msw, 0).expect("the floor is inclusive");
        assert!((at_floor - MIN_PLAUSIBLE_SR_UNIX_S).abs() < 1e-6);

        // A plausible 2026 session.
        let msw = 2_208_988_800u32 + 1_772_000_000u32;
        let t = sr_ntp_to_unix(msw, 0x8000_0000).expect("a 2026 date must be admitted");
        assert!((t - 1_772_000_000.5).abs() < 1e-6);

        // The ceiling is a property of the era-0 conversion, not a date policy. The last whole second
        // of era 0 (2036-02-07T06:28:15Z, msw = u32::MAX) is admitted; only the final ulp (`f64`
        // rounding, ~2.4e-7 s) is rejected.
        assert!(sr_ntp_to_unix(u32::MAX, 0).is_some());
        assert!(ntp_to_unix(u32::MAX, u32::MAX) >= MAX_PLAUSIBLE_SR_UNIX_S);
        assert_eq!(sr_ntp_to_unix(u32::MAX, u32::MAX), None);
    }

    /// Both trackers decode the SR through [`ntp_to_unix`], which subtracts the epoch in `f64`, so `NTP = 0` lands in 1900 and the *floor* refuses it. `retina` subtracted in `u64` and wrapped onto the 2036 rollover; this pins that nothing below 1970 wraps into the future.
    #[test]
    fn ntp_zero_decodes_to_1900_and_the_floor_refuses_it() {
        let zero = ntp_to_unix(0, 0);
        assert_eq!(zero, -NTP_UNIX_EPOCH_DELTA_S, "NTP=0 is 1900-01-01, not a wrapped 2036");
        assert!(zero < MIN_PLAUSIBLE_SR_UNIX_S);
        assert_eq!(sr_ntp_to_unix(0, 0), None);

        // 1900-01-01 + 1 s, 1950, and one second before the Unix epoch: all decode below zero.
        for ntp_secs in [1u32, 1_577_836_800, 2_208_988_799] {
            let v = ntp_to_unix(ntp_secs, 0);
            assert!(v < 0.0, "{ntp_secs} decoded to {v}");
            assert_eq!(sr_ntp_to_unix(ntp_secs, 0), None);
        }

        // A dead RTC at exactly 1970-01-01: zero, under the floor.
        assert_eq!(sr_ntp_to_unix(2_208_988_800, 0), None);

        // A genuine 2026 report survives both bounds.
        assert_eq!(sr_ntp_to_unix(2_208_988_800 + 1_772_000_000, 0), Some(1_772_000_000.0));
    }

    /// The constants the decode rests on (cross-checked against `retina::UNIX_EPOCH`): 70 years of
    /// seconds, and the ceiling `2^32 − offset`. A hand edit would move every SR.
    #[test]
    fn the_ntp_epoch_offset_and_the_era_bound_are_the_rfc_values() {
        // 1900-01-01 to 1970-01-01: 70 years, 17 leap.
        assert_eq!(NTP_UNIX_EPOCH_DELTA_S, (70.0 * 365.0 + 17.0) * 86_400.0);
        assert_eq!(NTP_UNIX_EPOCH_DELTA_S, 2_208_988_800.0);
        assert_eq!(MAX_PLAUSIBLE_SR_UNIX_S, 4_294_967_296.0 - NTP_UNIX_EPOCH_DELTA_S);
    }

    // -- Clock window statistics ----------------------------------------------

    /// The SR cadence scales the RTP→Unix error term, so it is recorded. The mean uses the
    /// reports' NTP fields (device seconds), never host arrival times, so exact values can be pinned.
    #[test]
    fn clock_window_reports_the_measured_sender_report_cadence() {
        let mut sync = RtpClock::new(90_000.0);
        let empty = sync.window();
        assert_eq!(empty.sr_accepted, 0);
        assert_eq!(empty.retained, 0);
        assert_eq!(empty.mean_sr_interval_s, None, "no reports, no cadence");

        sync.push_sr(1_772_000_000.0, 0);
        assert_eq!(sync.window().mean_sr_interval_s, None, "one report is not an interval");
        assert_eq!(sync.window().sr_accepted, 1);

        // Four reports at 5 s: the mean is the interval itself.
        for i in 1..4u32 {
            sync.push_sr(1_772_000_000.0 + f64::from(i) * 5.0, i * 5 * 90_000);
        }
        let w = sync.window();
        assert_eq!(w.retained, 4);
        assert_eq!(w.sr_accepted, 4);
        assert!((w.mean_sr_interval_s.unwrap() - 5.0).abs() < 1e-9);
    }

    /// The count is a lifetime total, the mean is over the *retained* window: past
    /// `CLOCK_SYNC_HISTORY` they diverge, and the lever arm needs `retained`.
    #[test]
    fn clock_window_count_outlives_eviction_while_the_mean_follows_the_window() {
        let mut sync = RtpClock::new(90_000.0);
        // 12 reports at 5 s: four more than the window holds.
        for i in 0..12u32 {
            sync.push_sr(1_772_000_000.0 + f64::from(i) * 5.0, i * 5 * 90_000);
        }
        let w = sync.window();
        assert_eq!(w.sr_accepted, 12, "the lifetime count survives eviction");
        assert_eq!(w.retained, CLOCK_SYNC_HISTORY);
        assert!((w.mean_sr_interval_s.unwrap() - 5.0).abs() < 1e-9);
        // The lever arm the error term uses: seven intervals, not eleven.
        let lever_arm = w.mean_sr_interval_s.unwrap() * (w.retained - 1) as f64;
        assert!((lever_arm - 35.0).abs() < 1e-9);
    }

    /// A confirmed step admits the *held* report as the new epoch's anchor, so it must be counted in `sr_accepted`.
    #[test]
    fn clock_window_counts_the_anchor_a_confirmed_step_installs() {
        let mut sync = RtpClock::new(90_000.0);
        for i in 0..3u32 {
            sync.push_sr(1_772_000_000.0 + f64::from(i) * 5.0, i * 5 * 90_000);
        }
        assert_eq!(sync.window().sr_accepted, 3);

        // Two corroborating reports 100 s ahead of the window's slope: a step.
        sync.push_sr(1_772_000_100.0, 15 * 90_000);
        sync.push_sr(1_772_000_105.0, 20 * 90_000);
        let w = sync.window();
        assert_eq!(w.retained, 2, "re-anchored on the first report of the new epoch");
        assert_eq!(
            w.sr_accepted, 5,
            "both post-step reports were admitted, so both must be counted"
        );
    }

    /// Only *admitted* reports are in the window, so the mean measures anchor spacing, not the
    /// sender's emission rate. A duplicate adds nothing; a held step candidate is not there yet.
    #[test]
    fn clock_window_counts_admitted_reports_only() {
        let mut sync = RtpClock::new(90_000.0);
        for i in 0..3u32 {
            sync.push_sr(1_772_000_000.0 + f64::from(i) * 5.0, i * 5 * 90_000);
        }
        // Replay the newest report: refused as non-advancing.
        sync.push_sr(1_772_000_010.0, 10 * 90_000);
        assert_eq!(sync.window().sr_accepted, 3);

        // A lone disagreeing report is held pending, not admitted.
        sync.push_sr(1_772_000_100.0, 15 * 90_000);
        assert_eq!(sync.window().sr_accepted, 3, "a held step candidate is not a sample");
    }

    /// Every plausible report leaves a (device, host) pair for the offset estimator, admitted,
    /// duplicate and held alike: a report refused at a clock step is the one it most needs.
    #[test]
    fn clock_pairs_are_recorded_for_every_plausible_report_and_drained_once() {
        let mut sync = RtpClock::new(90_000.0);
        for i in 0..3u32 {
            sync.push_sr(1_772_000_000.0 + f64::from(i) * 5.0, i * 5 * 90_000);
        }
        sync.push_sr(1_772_000_010.0, 10 * 90_000); // duplicate: not admitted
        sync.push_sr(1_772_000_100.0, 15 * 90_000); // step candidate: held
        assert_eq!(sync.window().sr_accepted, 3);

        let pairs = sync.take_clock_pairs();
        assert_eq!(pairs.len(), 5, "admitted, duplicate and held reports all pair");
        let device: Vec<f64> = pairs.iter().map(|p| p.device_s).collect();
        assert_eq!(
            device,
            vec![1_772_000_000.0, 1_772_000_005.0, 1_772_000_010.0, 1_772_000_010.0, 1_772_000_100.0]
        );
        assert!(pairs.windows(2).all(|w| w[0].host_s <= w[1].host_s), "host arrivals are monotone");
        assert!(pairs.iter().all(|p| p.host_s > 1.6e9), "host stamp is Unix seconds, not a duration");
        assert!(sync.take_clock_pairs().is_empty(), "a drain is a drain");
    }

    // -- RtpClock ------------------------------------------------------------

    #[test]
    fn clock_sync_returns_none_before_any_sr() {
        let sync = RtpClock::new(90_000.0);
        assert_eq!(sync.rtp_to_unix(12_345), None);
        assert!(!sync.is_synced());
        assert_eq!(sync.sync_age_seconds(), None);
    }

    #[test]
    fn clock_sync_single_sr_uses_nominal_rate() {
        let mut sync = RtpClock::new(90_000.0);
        sync.push_sr(1_700_000_000.0, 1_000_000);
        // Exactly at the anchor: unix == ntp.
        assert!((sync.rtp_to_unix(1_000_000).unwrap() - DeviceTime(1_700_000_000.0)).abs() < 1e-9);
        // 900_000 RTP ticks ahead at 90 kHz = 10 seconds.
        let t = sync.rtp_to_unix(1_900_000).unwrap();
        assert!((t - DeviceTime(1_700_000_010.0)).abs() < 1e-9);
    }

    #[test]
    fn clock_sync_two_srs_measure_empirical_rate() {
        // A sender whose true RTP rate is 89 991 Hz while SDP says 90 000: after two SRs the clock
        // should converge on the real rate.
        let nominal = 90_000.0;
        let real = 89_991.0;
        let mut sync = RtpClock::new(nominal);
        sync.push_sr(1_700_000_000.0, 0);
        sync.push_sr(1_700_000_005.0, (5.0 * real) as u32);
        // `measured_rate` should be within a fraction of a Hz of `real`.
        assert!(
            (sync.measured_rate() - real).abs() < 1.0,
            "measured_rate = {}, real = {}",
            sync.measured_rate(),
            real
        );
        // A sample at the second SR converts back to the right wall-clock.
        let t = sync.rtp_to_unix((5.0 * real) as u32).unwrap();
        assert!((t - DeviceTime(1_700_000_005.0)).abs() < 1e-3);
    }

    #[test]
    fn clock_sync_oldest_sample_is_conversion_anchor() {
        // With the oldest SR as anchor, stamped timestamps do NOT shift when newer SRs arrive:
        // the origin RTP ts always maps back to the first SR's NTP time.
        let mut sync = RtpClock::new(90_000.0);
        sync.push_sr(1_700_000_000.0, 500_000);
        sync.push_sr(1_700_000_001.0, 500_000 + 90_000);
        sync.push_sr(1_700_000_002.0, 500_000 + 180_000);
        let t = sync.rtp_to_unix(500_000).unwrap();
        assert!((t - DeviceTime(1_700_000_000.0)).abs() < 1e-6);
    }

    #[test]
    fn clock_sync_detects_ntp_step_and_resets() {
        // First two SRs consistent; then NTP jumps 10 s with no matching RTP jump (a phone-side step).
        // A second post-step report must confirm it before re-anchoring.
        let mut sync = RtpClock::new(90_000.0);
        sync.push_sr(1_700_000_000.0, 0);
        sync.push_sr(1_700_000_001.0, 90_000);

        // First post-step report: held pending, mapping unchanged.
        sync.push_sr(1_700_000_011.0, 90_001);
        let pre = sync.rtp_to_unix(90_000).unwrap();
        assert!(
            (pre - DeviceTime(1_700_000_001.0)).abs() < 1e-6,
            "an unconfirmed step must not move the mapping, got {pre}"
        );

        // Second post-step report, consistent: confirmed, re-anchored on the *first* report of the new epoch.
        sync.push_sr(1_700_000_012.0, 90_001 + 90_000);
        assert!(sync.is_synced());
        let t = sync.rtp_to_unix(90_001).unwrap();
        assert!(
            (t - DeviceTime(1_700_000_011.0)).abs() < 1e-6,
            "expected re-anchor on the first post-step report, got {t}"
        );
    }

    #[test]
    fn clock_sync_detects_backwards_ntp_step() {
        // A *backwards* NTP step with RTP advancing must reach the step machinery, not the duplicate guard.
        let mut sync = RtpClock::new(90_000.0);
        sync.push_sr(1_700_000_010.0, 0);
        sync.push_sr(1_700_000_011.0, 90_000);

        // First post-step report: NTP jumps 8 s *back*, RTP advances. Held; mapping unchanged.
        sync.push_sr(1_700_000_003.0, 180_000);
        let pre = sync.rtp_to_unix(90_000).unwrap();
        assert!(
            (pre - DeviceTime(1_700_000_011.0)).abs() < 1e-6,
            "an unconfirmed backwards step must not move the mapping, got {pre}"
        );

        // Second post-step report, consistent: confirmed, re-anchored on the first.
        sync.push_sr(1_700_000_004.0, 270_000);
        assert!(sync.is_synced());
        let t = sync.rtp_to_unix(180_000).unwrap();
        assert!(
            (t - DeviceTime(1_700_000_003.0)).abs() < 1e-6,
            "expected re-anchor on the first backwards-step report, got {t}"
        );
    }

    #[test]
    fn clock_sync_refuses_rtp_beyond_the_alias_bound() {
        // A difference past half the i32 range would alias on the next wrap (~13 h in the past).
        // rtp_to_unix must refuse it (packet dropped as unanchored).
        let mut sync = RtpClock::new(90_000.0);
        sync.push_sr(1_700_000_000.0, 0);
        // Just inside the bound maps; just past it refuses.
        assert!(sync.rtp_to_unix(MAX_RTP_ANCHOR_DIFF_TICKS - 1).is_some());
        assert!(sync.rtp_to_unix(MAX_RTP_ANCHOR_DIFF_TICKS + 1).is_none());
        // At 2^31 the signed difference is i32::MIN, the wrap edge: refused.
        assert!(sync.rtp_to_unix(1u32 << 31).is_none());
        // A small negative offset (RTP just behind the anchor) still maps.
        assert!(sync.rtp_to_unix(u32::MAX).is_some());
    }

    #[test]
    fn clock_sync_ignores_a_single_jittery_sr() {
        // One bad report must not wipe the window or re-anchor on itself: it is dropped once the next
        // report agrees with the established slope.
        let mut sync = RtpClock::new(90_000.0);
        for i in 0..4u32 {
            sync.push_sr(1_700_000_000.0 + f64::from(i), i * 90_000);
        }
        // Outlier: NTP 5 s ahead of where the RTP timestamp says it should be.
        sync.push_sr(1_700_000_009.0, 4 * 90_000);
        // Next report resumes the true timeline.
        sync.push_sr(1_700_000_005.0, 5 * 90_000);

        let t = sync.rtp_to_unix(0).unwrap();
        assert!(
            (t - DeviceTime(1_700_000_000.0)).abs() < 1e-6,
            "the original anchor must survive one outlier, got {t}"
        );
        assert!(
            (sync.measured_rate() - 90_000.0).abs() < 1.0,
            "measured rate corrupted by an outlier: {}",
            sync.measured_rate()
        );
    }

    #[test]
    fn clock_sync_step_guard_uses_the_measured_rate_not_the_sdp_nominal() {
        // The window absorbs an inaccurate SDP rate, so its keep-or-wipe guard must not judge by that
        // nominal. True rate 105 kHz vs SDP 90 kHz (17% off), reports every 15 s: a nominal-based test
        // calls every healthy report a step, wipes the window, and pins `measured_rate` to the nominal.
        let mut sync = RtpClock::new(90_000.0);
        let true_rate = 105_000.0;
        for i in 0..6u32 {
            let secs = f64::from(i) * 15.0;
            sync.push_sr(
                1_700_000_000.0 + secs,
                (secs * true_rate) as u32,
            );
        }

        assert!(
            (sync.measured_rate() - true_rate).abs() < 1.0,
            "window should have converged on the true rate, got {}",
            sync.measured_rate()
        );
        // ...and the anchor is still the first report: nothing was wiped.
        let t = sync.rtp_to_unix(0).unwrap();
        assert!((t - DeviceTime(1_700_000_000.0)).abs() < 1e-6, "anchor moved: {t}");
    }

    #[test]
    fn clock_sync_two_mutually_inconsistent_reports_keep_only_the_newest() {
        // Noise on noise: two consecutive disagreements that also disagree with each other. The step
        // is adopted but the first is not trusted as an anchor.
        let mut sync = RtpClock::new(90_000.0);
        sync.push_sr(1_700_000_000.0, 0);
        sync.push_sr(1_700_000_001.0, 90_000);
        sync.push_sr(1_700_000_050.0, 90_001); // garbage 1
        sync.push_sr(1_700_000_200.0, 90_002); // garbage 2, inconsistent with garbage 1

        let t = sync.rtp_to_unix(90_002).unwrap();
        assert!(
            (t - DeviceTime(1_700_000_200.0)).abs() < 1e-6,
            "expected the newest report as the sole anchor, got {t}"
        );
    }

    /// The rate comes from the whole window, not its endpoints. The newest report carries 20 ms of
    /// NTP jitter, inside the step tolerance so accepted, while the six between are clean.
    /// Differencing endpoints hands the estimate to that sample; least squares averages it down.
    #[test]
    fn clock_sync_rate_is_fitted_over_the_window_not_its_endpoints() {
        let mut sync = RtpClock::new(90_000.0);
        for i in 0..7u32 {
            sync.push_sr(1_700_000_000.0 + f64::from(i), i * 90_000);
        }
        sync.push_sr(1_700_000_007.0 + 0.020, 7 * 90_000);

        let endpoint_estimate = f64::from(7 * 90_000) / 7.020; // ≈ 89 743.6 Hz
        let fitted = sync.measured_rate();
        assert!(
            (fitted - 90_000.0).abs() * 2.0 < (endpoint_estimate - 90_000.0).abs(),
            "fit {fitted} should be at least twice as close to 90 000 Hz as the \
             endpoint estimate {endpoint_estimate}"
        );

        // Reduced, not eliminated: a fit pinned through the anchor weights each report by drtp^2, so the noisy newest keeps the most leverage; removing that means fitting the intercept, which moves the anchor and breaks the no-shift invariant. ~90 Hz residual on 90 kHz (1 ms per second of extrapolation) against ~256 Hz before.
        assert!(
            (fitted - 90_000.0).abs() < 150.0,
            "fitted rate {fitted} unexpectedly far from 90 000 Hz"
        );
    }

    #[test]
    fn clock_sync_ignores_duplicate_and_reordered_reports() {
        let mut sync = RtpClock::new(90_000.0);
        sync.push_sr(1_700_000_000.0, 0);
        sync.push_sr(1_700_000_001.0, 90_000);
        let rate_before = sync.measured_rate();

        sync.push_sr(1_700_000_001.0, 90_000); // exact duplicate
        sync.push_sr(1_700_000_000.5, 45_000); // reordered, older
        assert!(
            (sync.measured_rate() - rate_before).abs() < 1e-9,
            "a duplicate or reordered report must not move the fit"
        );
        let t = sync.rtp_to_unix(0).unwrap();
        assert!((t - DeviceTime(1_700_000_000.0)).abs() < 1e-9, "anchor moved: {t}");
    }

    #[test]
    fn clock_sync_keeps_bounded_history() {
        let mut sync = RtpClock::new(90_000.0);
        for i in 0..50u32 {
            sync.push_sr(1_700_000_000.0 + f64::from(i), i * 90_000);
        }
        // Internal cap is CLOCK_SYNC_HISTORY; samples are not readable, so confirm rtp_to_unix works and
        // measured_rate is near nominal.
        let t = sync.rtp_to_unix(49 * 90_000).unwrap();
        assert!((t.secs() - (1_700_000_000.0 + 49.0)).abs() < 1e-6);
        assert!((sync.measured_rate() - 90_000.0).abs() < 1e-3);
    }

    // -- Pinned by mutation testing -------------------------------------------

    const B: f64 = 1_772_000_000.0;

    /// Three reports 10 s apart at exactly 90 kHz: a measured rate, so the step guard runs.
    fn ten_second_window() -> RtpClock {
        let mut sync = RtpClock::new(90_000.0);
        for i in 0..3u32 {
            sync.push_sr(B + f64::from(i) * 10.0, i * 900_000);
        }
        sync
    }

    /// The step tolerance grows with the span: 0.5 s plus 10 %, so 1.5 s over 10 s. Other tests
    /// space reports 1 to 5 s apart, where the proportional term never decides.
    #[test]
    fn the_step_tolerance_grows_with_the_report_spacing() {
        let mut sync = ten_second_window();
        sync.push_sr(B + 30.8, 2_700_000); // 0.8 s off over 10 s: jitter
        assert_eq!(sync.window().retained, 4, "0.8 s over 10 s is inside 1.5 s");

        let mut sync = ten_second_window();
        sync.push_sr(B + 32.0, 2_700_000); // 2.0 s off over 10 s: a step candidate
        assert_eq!(sync.window().retained, 3, "2.0 s over 10 s is outside 1.5 s, held");
    }

    /// The two reports confirming a step are judged against each other with the same tolerance
    /// (0.5 s + 10 % of span). Consistent: the first anchors the new epoch. Inconsistent: only the
    /// newest is kept. Each case counts one confirmed step (`footer.json` `clock_sync`).
    #[test]
    fn a_confirmed_step_judges_its_two_reports_by_their_span() {
        let mut sync = ten_second_window();
        sync.push_sr(B + 1000.0, 2_700_000);
        sync.push_sr(B + 1010.8, 3_600_000); // 0.8 s drift over 10 s
        let w = sync.window();
        assert_eq!(w.retained, 2, "consistent pair: the first report anchors");
        assert_eq!(w.steps_confirmed, 1);

        let mut sync = ten_second_window();
        sync.push_sr(B + 1000.0, 2_700_000);
        sync.push_sr(B + 1012.0, 3_600_000); // 2.0 s drift over 10 s
        let w = sync.window();
        assert_eq!(w.retained, 1, "inconsistent pair: only the newest anchors");
        assert_eq!(w.steps_confirmed, 1);
    }

    /// With more than two reports the rate is the fit, not the nominal (other tests send at nominal, where they agree).
    #[test]
    fn a_window_of_several_reports_measures_a_rate_off_the_nominal() {
        let mut sync = RtpClock::new(90_000.0);
        for i in 0..4u32 {
            sync.push_sr(B + f64::from(i), i * 89_910);
        }
        assert!((sync.measured_rate() - 89_910.0).abs() < 1e-6, "{}", sync.measured_rate());
    }

    /// The alias bound refuses beyond 2^30 ticks, not at it.
    #[test]
    fn rtp_exactly_at_the_alias_bound_still_maps() {
        let mut sync = RtpClock::new(90_000.0);
        sync.push_sr(B, 0);
        assert!(sync.rtp_to_unix(MAX_RTP_ANCHOR_DIFF_TICKS).is_some());
        assert!(sync.rtp_to_unix(MAX_RTP_ANCHOR_DIFF_TICKS + 1).is_none());
    }

    /// The offset estimator's buffer holds exactly `MAX_PENDING_CLOCK_PAIRS`.
    #[test]
    fn pending_clock_pairs_stop_at_their_cap() {
        let mut sync = RtpClock::new(90_000.0);
        for _ in 0..=MAX_PENDING_CLOCK_PAIRS {
            sync.push_sr(B, 0);
        }
        assert_eq!(sync.take_clock_pairs().len(), MAX_PENDING_CLOCK_PAIRS);
    }
}
