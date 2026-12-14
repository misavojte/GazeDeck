//! `DeviceTelemetry`: per-activation counters and clock snapshots the footer drains, with `RtpClockSnapshot` and `GazeRefusal`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use parking_lot::Mutex;

use crate::clock::rtp_clock::{ClockPair, ClockWindow, MediaObservation};
use crate::clock::ProbeExchangeRecord;
use crate::rtsp::RtpAccounting;

use super::clock_telemetry::{ClockPairRecord, ProbeOffsetCell, TimeEchoSample, MAX_CLOCK_PAIRS, MAX_PROBE_EXCHANGES, MAX_TIME_ECHO_SAMPLES};
use super::link::{DeviceLink, StreamLink, SILENT_AFTER_SECS};

/// Name of the bundled per-NAL decoder in the footer's `scene_decoder`; the state every device starts in and falls back to.
pub const SCENE_DECODER_OPENH264: &str = "openh264";
/// `scene_decoder_detail` for openh264: constant per host (crate pinned by `Cargo.lock`; `core/build.rs` refuses an x86 build without assembly).
pub const SCENE_DECODER_OPENH264_DETAIL: &str = "openh264 (bundled openh264-sys2 crate, per NAL)";

/// Distinct gaze payload lengths [`DeviceTelemetry`] keeps: the Neon documents six variants, the rest hold an unknown firmware's.
pub(super) const GAZE_PAYLOAD_LEN_SLOTS: usize = 8;

/// One media's clock state as the driver last saw it, plus two session totals a last-observation snapshot would lose.
#[derive(Debug, Clone, Copy, Default)]
pub struct RtpClockSnapshot {
    /// What the RTP→Unix mapping is built from, as of the last observation.
    pub window: ClockWindow,
    /// Refusals currently outstanding (the upstream counter resets on the next plausible report: zero for a recovered media).
    pub sr_rejected: u32,
    /// Most refusals outstanding at any observation: `sr_rejected` alone erases a bootstrap episode once the phone's clock comes good, the provenance defect a reader most needs to see.
    pub sr_rejected_peak: u32,
    /// Unix seconds decoded from the first refusal: tells `NTP = 0` from a dead RTC after the fact.
    pub first_rejected_ntp: Option<f64>,
    /// Host-monotonic seconds since the last report, at the last observation (a duration). `None` before the first.
    pub last_sr_age_s: Option<f64>,
    /// Largest arrival age ever observed: an RTCP outage of two minutes looks healthy in the instantaneous value.
    pub worst_sr_age_s: Option<f64>,
    /// RTSP reconnects since activation, counted from the session epoch changing (a flapping supervisor whose new session reaches the old report count would slip past a count-backwards test).
    pub restarts: u32,
    /// RTP packets received and lost to sequence gaps on the current session, as of the last observation; on video a lost datagram costs a GOP of poses.
    pub rtp_received: u64,
    pub rtp_lost: u64,
    /// Epoch of the session the fields above describe.
    pub(super) epoch: Option<u64>,
}

/// Per-device provenance the evidence session must record: what each media's clock mapping was built from, and what the driver refused before the pipeline saw it.
///
/// Why: SR cadence scales the error term in `rtp_to_unix` (`error(Δt) ≈ Δt·ε`, Δt from an anchor `CLOCK_SYNC_HISTORY − 1` reports back) and nobody recorded it.
///
/// Created once per activation, so it outlives the RTSP sessions: a reconnect builds a new [`ClockWindow`] and increments [`RtpClockSnapshot::restarts`]. Keyed by `(stream, media)` because the Neon runs one RTSP session per sensor, each numbering media from zero.
///
/// Cost: one uncontended lock per media per watchdog tick (0.5 Hz), behind `SyncWatchdog::due()`; nothing here may move onto a per-packet path.
#[derive(Debug, Default)]
pub struct DeviceTelemetry {
    pub(super) media: Mutex<BTreeMap<(&'static str, usize), RtpClockSnapshot>>,
    /// Gaze samples the parser refused, by reason: relaxed atomics on the refusal branch only. In the footer because `gazes: 0` is otherwise undiagnosable (unsupported firmware, corrupt stream, headset off, dead clock).
    pub(super) gaze_refused_variant: AtomicU64,
    pub(super) gaze_refused_unusable: AtomicU64,
    /// Gaze samples evicted from the gaze queue (oldest each time), overflow branch only: a host-side loss, measured 21 % of a session's samples. Each also shows as a `gazes.source_seq` gap; this is the magnitude, that the position.
    pub(super) gaze_queue_drops: AtomicU64,
    /// Three more host-side drops, each a bounded `try_send`: packets the socket reader shed (`RtpPump`), registrations the detection worker could not hand to the live loop, raw NALs the first recording hop refused. Relaxed, overflow branch only; reported since session start.
    pub(super) pump_shed_packets: AtomicU64,
    pub(super) registration_handoff_drops: AtomicU64,
    pub(super) raw_nal_drops: AtomicU64,
    /// Distinct gaze payload lengths seen, arrival order, `0` = empty slot (footer `gaze_payload_bytes`): which wire variants arrived on a tracker whose length selects it. Fixed slots, no allocation; a length beyond the last slot is not recorded.
    pub(super) gaze_payload_bytes: [AtomicU32; GAZE_PAYLOAD_LEN_SLOTS],
    /// The vendor's payload-length advice was told: latched per device, not per stream attempt, so a gaze reconnect does not repeat it; re-armed when a recording's device writer opens (each start attempt, also one a later device's writer aborts).
    pub(super) gaze_payload_advised: AtomicBool,
    /// Stream attempts that panicked rather than returning; non-zero means a recorded gap has a cause the log alone would not preserve.
    pub(super) stream_panics: AtomicU64,
    /// Every SR's `(device clock, host arrival)` pair, all media, arrival order: raw material for the offline device-host offset ([`ClockPair`]). Bounded at [`MAX_CLOCK_PAIRS`] (overflow evicts the oldest and counts); written to `clock_pairs.jsonl.gz` at stop; pushed at watchdog cadence only.
    pub(super) clock_pairs: Mutex<VecDeque<ClockPairRecord>>,
    pub(super) clock_pairs_dropped: AtomicU64,
    /// Two-way clock-probe batch summaries (via [`probe::spawn_clock_probe`]), one per [`ProbeCadence`] period: the offset offline delivery analysis rests `A` on (the clock-pair estimate is a lower bound it falls back to). Bounded at [`MAX_TIME_ECHO_SAMPLES`]; excess batches count as failures.
    pub(super) time_echo: Mutex<Vec<TimeEchoSample>>,
    pub(super) time_echo_failures: AtomicU64,
    /// Every completed probe exchange, raw, written to `clock_probe.jsonl.gz` at stop so any estimator is an offline re-run. Bounded at [`MAX_PROBE_EXCHANGES`] (overflow evicts the oldest and counts); probe cadence, never a packet path.
    pub(super) probe_exchanges: Mutex<VecDeque<ProbeExchangeRecord>>,
    pub(super) probe_exchanges_dropped: AtomicU64,
    /// The newest batch for the live pipeline's `A` ([`ProbeOffsetCell`]), its own `Arc` so the gaze task holds the cell and nothing else.
    pub(super) probe_offset: Arc<ProbeOffsetCell>,
    /// Connection state per supervised stream, keyed by stream name (`"gaze"`/`"video"` on the Neon, `"tobii"` on the G3: one RTSP session carries both media). Written at connection events; read once a second by the activation ticker.
    pub(super) links: Mutex<BTreeMap<&'static str, StreamLink>>,
    /// Which decoder produces scene frames ([`SCENE_DECODER_OPENH264`], [`SCENE_DECODER_VIDEOTOOLBOX`], [`SCENE_DECODER_LIBAVCODEC`]) and how often this activation fell back to openh264. Output is bit-exact either way but decode latency is not, so a latency figure needs its decoder. `detail` is the decoder's own description. Written at selection, never per frame.
    pub(super) scene_decoder: Mutex<(Option<&'static str>, Option<String>)>,
    pub(super) scene_decoder_fallbacks: AtomicU64,
    /// Access units the per-access-unit decoder was handed, by what closed them: the RTP marker (no added delay) or the next frame's first slice (one frame interval late). A stream that never sets the marker is slower than openh264 per NAL and is retired. One relaxed increment per frame.
    pub(super) scene_au_marker_closes: AtomicU64,
    pub(super) scene_au_late_closes: AtomicU64,
    /// The per-access-unit decoder retired for this activation because the stream reorders or has no marker: device properties, so a reconnect must not rediscover them at the cost of a second of late frames.
    pub(super) scene_au_decoder_disabled: AtomicBool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GazeRefusal {
    /// A firmware variant with no binocular gaze point (Neon 17-byte dual-monocular form). Actionable: update the Companion app; every sample is lost until then.
    UnsupportedVariant,
    /// Runt payload, or coordinates that were not finite.
    Unusable,
}

impl DeviceTelemetry {
    pub fn note_gaze_refusal(&self, reason: GazeRefusal) {
        let counter = match reason {
            GazeRefusal::UnsupportedVariant => &self.gaze_refused_variant,
            GazeRefusal::Unusable => &self.gaze_refused_unusable,
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    /// Note one gaze packet's payload length: per packet on trackers whose length selects the variant, usually one relaxed load and a compare. A new length claims the first empty slot; `0` is the empty mark, never recorded.
    pub fn note_gaze_payload_len(&self, len: usize) {
        let Ok(len) = u32::try_from(len) else { return };
        if len == 0 {
            return;
        }
        for slot in &self.gaze_payload_bytes {
            match slot.load(Ordering::Relaxed) {
                seen if seen == len => return,
                0 => match slot.compare_exchange(0, len, Ordering::Relaxed, Ordering::Relaxed) {
                    Ok(_) => return,
                    Err(raced) if raced == len => return,
                    Err(_) => {}
                },
                _ => {}
            }
        }
    }

    /// Claim the one telling of payload-length advice on this device: `true` once per arming.
    pub(crate) fn claim_gaze_payload_advice(&self) -> bool {
        // Asked per accepted packet while advice applies: a load keeps the told case free of an RMW.
        !self.gaze_payload_advised.load(Ordering::Relaxed) && !self.gaze_payload_advised.swap(true, Ordering::Relaxed)
    }

    /// Distinct gaze payload lengths noted since the last clear, ascending.
    #[must_use]
    pub fn gaze_payload_bytes(&self) -> Vec<u32> {
        let mut seen: Vec<u32> = self
            .gaze_payload_bytes
            .iter()
            .map(|s| s.load(Ordering::Relaxed))
            .filter(|&n| n != 0)
            .collect();
        seen.sort_unstable();
        // A note racing a clear can land one length in two slots.
        seen.dedup();
        seen
    }

    /// Forget the lengths noted and re-arm payload advice, when a recording's device writer opens: telemetry outlives sessions, the footer says what this recording received, and a dismissed advice toast must not leave later participants recorded without a reminder.
    pub fn clear_gaze_payload_bytes(&self) {
        for slot in &self.gaze_payload_bytes {
            slot.store(0, Ordering::Relaxed);
        }
        self.gaze_payload_advised.store(false, Ordering::Relaxed);
    }

    /// Count one gaze sample evicted from the full gaze queue (overflow branch only).
    pub fn note_gaze_queue_drop(&self) {
        self.gaze_queue_drops.fetch_add(1, Ordering::Relaxed);
    }

    /// Gaze samples evicted this activation; the footer reports the difference from session start (an activation can span several sessions).
    #[must_use]
    pub fn gaze_queue_drops(&self) -> u64 {
        self.gaze_queue_drops.load(Ordering::Relaxed)
    }

    /// Count one packet the socket reader shed on a full pump (overflow branch only).
    pub fn note_pump_shed(&self) {
        self.pump_shed_packets.fetch_add(1, Ordering::Relaxed);
    }

    /// Packets shed by every pump of this activation, all media.
    #[must_use]
    pub fn pump_shed_packets(&self) -> u64 {
        self.pump_shed_packets.load(Ordering::Relaxed)
    }

    /// Count one registration dropped on a full detection-to-live channel.
    pub fn note_registration_handoff_drop(&self) {
        self.registration_handoff_drops.fetch_add(1, Ordering::Relaxed);
    }

    #[must_use]
    pub fn registration_handoff_drops(&self) -> u64 {
        self.registration_handoff_drops.load(Ordering::Relaxed)
    }

    /// Count one raw NAL dropped on a full recording fan-out.
    pub fn note_raw_nal_drop(&self) {
        self.raw_nal_drops.fetch_add(1, Ordering::Relaxed);
    }

    #[must_use]
    pub fn raw_nal_drops(&self) -> u64 {
        self.raw_nal_drops.load(Ordering::Relaxed)
    }

    pub fn note_panic(&self) {
        self.stream_panics.fetch_add(1, Ordering::Relaxed);
    }

    #[must_use]
    pub fn stream_panics(&self) -> u64 {
        self.stream_panics.load(Ordering::Relaxed)
    }

    /// `(unsupported-variant, unusable)` refusal totals.
    #[must_use]
    pub fn gaze_refusals(&self) -> (u64, u64) {
        (
            self.gaze_refused_variant.load(Ordering::Relaxed),
            self.gaze_refused_unusable.load(Ordering::Relaxed),
        )
    }

    /// The decode pipeline selected (or switched to) `name`; `detail` is its self-description for the footer.
    pub fn set_scene_decoder(&self, name: &'static str, detail: &str) {
        *self.scene_decoder.lock() = (Some(name), Some(detail.to_owned()));
    }

    /// The per-access-unit decoder handed the stream back to openh264.
    pub fn note_scene_decoder_fallback(&self) {
        self.scene_decoder_fallbacks.fetch_add(1, Ordering::Relaxed);
        *self.scene_decoder.lock() =
            (Some(SCENE_DECODER_OPENH264), Some(SCENE_DECODER_OPENH264_DETAIL.to_owned()));
    }

    /// `(decoder in use, fallbacks to openh264)`; `None` before any video pipeline was built.
    #[must_use]
    pub fn scene_decoder(&self) -> (Option<&'static str>, u64) {
        (
            self.scene_decoder.lock().0,
            self.scene_decoder_fallbacks.load(Ordering::Relaxed),
        )
    }

    #[must_use]
    pub fn scene_decoder_detail(&self) -> Option<String> {
        self.scene_decoder.lock().1.clone()
    }

    /// One access unit reached the per-access-unit decoder; `by_marker`: the RTP marker closed it rather than the next frame's first slice.
    pub fn note_scene_au_close(&self, by_marker: bool) {
        if by_marker {
            self.scene_au_marker_closes.fetch_add(1, Ordering::Relaxed);
        } else {
            self.scene_au_late_closes.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// `(closed by marker, closed by the next frame)`.
    #[must_use]
    pub fn scene_au_closes(&self) -> (u64, u64) {
        (
            self.scene_au_marker_closes.load(Ordering::Relaxed),
            self.scene_au_late_closes.load(Ordering::Relaxed),
        )
    }

    /// Retire the per-access-unit decoder for the rest of this activation.
    pub fn disable_scene_au_decoder(&self) {
        self.scene_au_decoder_disabled.store(true, Ordering::Relaxed);
    }

    #[must_use]
    pub fn scene_au_decoder_disabled(&self) -> bool {
        self.scene_au_decoder_disabled.load(Ordering::Relaxed)
    }

    /// Record one media's current state; `epoch` identifies the RTSP session.
    pub fn observe(&self, stream: &'static str, media_id: usize, epoch: u64, obs: MediaObservation) {
        let mut media = self.media.lock();
        let entry = media.entry((stream, media_id)).or_default();
        if entry.epoch.is_some_and(|prev| prev != epoch) {
            entry.restarts += 1;
        }
        entry.epoch = Some(epoch);
        entry.window = obs.window;
        entry.sr_rejected = obs.sr_rejected;
        entry.sr_rejected_peak = entry.sr_rejected_peak.max(obs.sr_rejected);
        if entry.first_rejected_ntp.is_none() {
            entry.first_rejected_ntp = obs.first_rejected_ntp;
        }
        entry.last_sr_age_s = obs.sr_age_s;
        entry.worst_sr_age_s = match (entry.worst_sr_age_s, obs.sr_age_s) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
    }

    /// Record `media_id`'s RTP packet accounting, watchdog cadence beside [`Self::observe`].
    pub fn observe_link(&self, stream: &'static str, media_id: usize, link: RtpAccounting) {
        let mut media = self.media.lock();
        let entry = media.entry((stream, media_id)).or_default();
        entry.rtp_received = link.rtp_received;
        entry.rtp_lost = link.rtp_lost;
    }

    #[must_use]
    pub fn snapshot(&self) -> Vec<(&'static str, usize, RtpClockSnapshot)> {
        self.media
            .lock()
            .iter()
            .map(|(&(stream, media), &clock)| (stream, media, clock))
            .collect()
    }

    /// Append the pairs a driver drained from one media (watchdog cadence; one lock, none when empty).
    pub fn record_clock_pairs(&self, stream: &'static str, media: usize, pairs: Vec<ClockPair>) {
        if pairs.is_empty() {
            return;
        }
        let mut all = self.clock_pairs.lock();
        for pair in pairs {
            if all.len() >= MAX_CLOCK_PAIRS {
                all.pop_front();
                self.clock_pairs_dropped.fetch_add(1, Ordering::Relaxed);
            }
            all.push_back(ClockPairRecord { stream, media, pair });
        }
    }

    /// Drain every retained clock pair in arrival order, with the eviction count since the last drain. A drain, not a copy: telemetry outlives sessions, so a copy would build session B's offset windows from hours outside B (the inter-session tail stays for B's first window).
    #[must_use]
    pub fn take_clock_pairs(&self) -> (Vec<ClockPairRecord>, u64) {
        let pairs: Vec<ClockPairRecord> = self.clock_pairs.lock().drain(..).collect();
        (pairs, self.clock_pairs_dropped.swap(0, Ordering::Relaxed))
    }

    /// Append one completed probe exchange (probe cadence); bounded like the clock pairs, evictions counted.
    pub fn record_probe_exchange(&self, record: ProbeExchangeRecord) {
        let mut all = self.probe_exchanges.lock();
        if all.len() >= MAX_PROBE_EXCHANGES {
            all.pop_front();
            self.probe_exchanges_dropped.fetch_add(1, Ordering::Relaxed);
        }
        all.push_back(record);
    }

    /// Drain the raw probe exchanges in order, with the evictions since the last drain (a drain for the reason of [`Self::take_clock_pairs`]).
    #[must_use]
    pub fn take_probe_exchanges(&self) -> (Vec<ProbeExchangeRecord>, u64) {
        let rows: Vec<ProbeExchangeRecord> = self.probe_exchanges.lock().drain(..).collect();
        (rows, self.probe_exchanges_dropped.swap(0, Ordering::Relaxed))
    }

    #[must_use]
    pub fn probe_offset(&self) -> Arc<ProbeOffsetCell> {
        self.probe_offset.clone()
    }

    /// Record one probe batch summary (probe cadence) and publish it to the live cell.
    pub fn record_time_echo(&self, sample: TimeEchoSample) {
        self.probe_offset.store(&sample);
        let mut v = self.time_echo.lock();
        if v.len() < MAX_TIME_ECHO_SAMPLES {
            v.push(sample);
        } else {
            self.time_echo_failures.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn note_time_echo_failure(&self) {
        self.time_echo_failures.fetch_add(1, Ordering::Relaxed);
    }

    /// Drain the recorded Time Echo batches in order, with failures since the last drain (a drain for the reason of [`Self::take_clock_pairs`]).
    #[must_use]
    pub fn take_time_echo(&self) -> (Vec<TimeEchoSample>, u64) {
        (
            std::mem::take(&mut *self.time_echo.lock()),
            self.time_echo_failures.swap(0, Ordering::Relaxed),
        )
    }


    pub fn link_connecting(&self, stream: &'static str, attempt: u32, last_error: Option<String>) {
        self.links
            .lock()
            .insert(stream, StreamLink::Connecting { attempt, last_error });
    }

    /// `stream` delivered its first timestamped packet on this attempt: called by the stream loop at that packet, never at PLAY (3-5 s too early on a device sending its first SR on its own schedule, see [`StreamLink::Up`]).
    pub fn link_up(&self, stream: &'static str) {
        self.links.lock().insert(stream, StreamLink::Up);
    }

    /// `true` while `stream` is [`StreamLink::Up`] (delivered on the current attempt): tells the supervisor a mid-session drop from a start-up failure.
    #[must_use]
    pub fn is_stream_up(&self, stream: &'static str) -> bool {
        matches!(self.links.lock().get(stream), Some(StreamLink::Up))
    }

    /// No stream connecting or down, at least one [`StreamLink::Up`]: link state is not about to change, so a side-task's own failure is news. A [`StreamLink::Failed`] stream is settled: it never recovers, and the side task may still serve the streams that are up.
    #[must_use]
    pub fn links_settled(&self) -> bool {
        let links = self.links.lock();
        links.values().any(|l| matches!(l, StreamLink::Up))
            && links.values().all(|l| matches!(l, StreamLink::Up | StreamLink::Failed { .. }))
    }

    /// `stream`'s attempt ended in a transient error; a retry is scheduled.
    pub fn link_down(&self, stream: &'static str, attempt: u32, error: String) {
        self.links
            .lock()
            .insert(stream, StreamLink::Down { attempt, error });
    }

    /// `stream` failed fatally; the supervisor has stopped retrying.
    pub fn link_failed(&self, stream: &'static str, error: String) {
        self.links.lock().insert(stream, StreamLink::Failed { error });
    }

    /// The device-level link, combining stream states with the data path: `gaze_streams` the names of the streams carrying gaze (`device::gaze_stream_names`), `gaze_seen` / `video_seen` whether any arrived in the last 1 s window, `silent_secs` the consecutive empty windows. `gaze_streak` (caller-owned, one call per window) counts consecutive windows with gaze and every gaze-carrying stream of `streams` up; it sets `gaze_flowing`. Both conditions: Wi-Fi death times video out (3 s) long before the gaze stream (15 s), so up alone is false reassurance; a reset gaze socket can still have counts in its window.
    ///
    /// Precedence: fatal failure, then any stream down or reconnecting, then any on its first attempt, then (all up) silence versus data. A reconnect outranks a first connect because it has a cause attached.
    #[must_use]
    pub fn device_link(
        &self,
        gaze_streams: impl IntoIterator<Item = &'static str>,
        gaze_seen: bool,
        video_seen: bool,
        silent_secs: u32,
        gaze_streak: &mut u32,
    ) -> DeviceLink {
        let links = self.links.lock();
        let gaze_up = gaze_streams.into_iter().all(|name| matches!(links.get(name), Some(StreamLink::Up)));
        *gaze_streak = if gaze_seen && gaze_up { gaze_streak.saturating_add(1) } else { 0 };
        let gaze_flowing = *gaze_streak >= super::link::GAZE_FLOWING_AFTER_WINDOWS;
        if links.is_empty() {
            return DeviceLink::Connecting;
        }
        if let Some((name, StreamLink::Failed { error })) =
            links.iter().find(|(_, l)| matches!(l, StreamLink::Failed { .. }))
        {
            return DeviceLink::Failed { stream: (*name).to_string(), error: error.clone(), gaze_flowing };
        }
        let mut first_connect = false;
        // Stream failing longest wins: the GUI shows one reason, and the persistent one is the cause.
        let mut worst: Option<(&str, u32, Option<&String>)> = None;
        for (name, link) in links.iter() {
            let down = match link {
                StreamLink::Down { attempt, error } => Some((*attempt, Some(error))),
                // `last_error` set = a retry after the refresh reset `fails` to 0: still reconnecting.
                StreamLink::Connecting { attempt, last_error }
                    if *attempt > 1 || last_error.is_some() =>
                {
                    Some((*attempt, last_error.as_ref()))
                }
                StreamLink::Connecting { .. } => {
                    first_connect = true;
                    None
                }
                StreamLink::Up | StreamLink::Failed { .. } => None,
            };
            if let Some((attempt, error)) = down {
                if worst.is_none_or(|(_, a, _)| attempt > a) {
                    worst = Some((name, attempt, error));
                }
            }
        }
        if let Some((stream, attempt, error)) = worst {
            return DeviceLink::Reconnecting { stream: stream.to_string(), attempt, error: error.cloned(), gaze_flowing };
        }
        if first_connect {
            return DeviceLink::Connecting;
        }
        if !gaze_seen && !video_seen && silent_secs >= SILENT_AFTER_SECS {
            DeviceLink::Silent { seconds: silent_secs }
        } else {
            DeviceLink::Streaming
        }
    }
}
