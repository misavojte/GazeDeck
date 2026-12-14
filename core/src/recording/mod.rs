//! The session directory being written: one writer thread per device and one for consumers,
//! manifest at start, footer at stop. In: gaze and pose rows, raw NALs, consumer frames, telemetry.
//! Out: a `Recording` handle the live flow reads per event. Records everything `recording_format`
//! defines.
//!
//! Per device under `sessions/{ts}_{label}_{uuid}/devices/{device_label_slug}/` (raw NALs from
//! different devices cannot share a file: decoder state is per stream):
//!
//! - `poses.jsonl.zst`: one row per `SceneRegistration` seen, failed `PnP` frames too. PK
//!   `device_ts`.
//! - `gazes.jsonl.zst`: one row per `GazeSample` received, before any freshness drain. FK
//!   `used_pose_device_ts -> poses.device_ts` when projected, else `null`. PK `device_ts`.
//! - `video.{ext}`: raw H.264 Annex B NALs, byte-identical to the device's, never transcoded (a
//!   second encode would put our encoder between the reader and the frames behind the accuracy
//!   claims).
//! - `video_index.jsonl.zst`: one row per access unit (byte range, capture timestamp, keyframe
//!   flag): the stream has no presentation time, so this lets a consumer remux with true PTS
//!   (`analysis::export`, `worldCamera.mp4`). PK `seq`.
//!
//! `manifest.json` (start) and `footer.json` (stop) describe devices, streams and totals.

use std::collections::{BTreeMap, HashMap};
use crate::clock::DeviceTime;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::sync::mpsc::{self, SyncSender};
use std::thread::{self, JoinHandle};

use parking_lot::Mutex;
use chrono::Local;
use zstd::stream::write::Encoder as ZstdEncoder;
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

pub mod journal;

pub use crate::recording_format::*;
pub use journal::{Journal, JournalEvent};

use crate::surface::ValidationTargetMm;

mod jsonl;
mod device_writer;
mod device_emit;
mod consumer_writer;
mod manifest;
mod host_spec;
mod clock_sidecars;
mod footer;
mod pose_latency;
mod capture_tail;
mod opening;
mod write_failures;
mod device_integrity;
mod recording_integrity;
pub use device_integrity::DeviceIntegrity;
pub use recording_integrity::RecordingIntegrity;
use write_failures::WriteFailures;
pub use capture_tail::CaptureTail;
use jsonl::*;
use device_writer::*;
use consumer_writer::*;
use manifest::*;
use clock_sidecars::*;
use footer::*;
use pose_latency::*;
pub use pose_latency::PoseLatencySample;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod write_failure_tests;
#[cfg(test)]
mod video_offset_tests;
#[cfg(test)]
mod recording_integrity_tests;

pub struct Recording {
    pub session_id: String,
    pub label: Option<String>,
    pub session_dir: PathBuf,
    pub started_at: String,
    /// `BTreeMap`, not `HashMap`: `stop()` builds the footer's `devices` array from it, and hashed
    /// order made the bundle differ byte-for-byte between identical runs.
    device_writers: BTreeMap<u32, DeviceWriter>,
    journal: Journal,
    consumer: ConsumerWriter,
    /// Set by the first `stop`: a second must not rewrite the footer from drained counters.
    stopped: AtomicBool,
    /// Host monotonic origin of [`Recording::age`]: a duration only (clock rule 1), never a timestamp.
    age_from: std::time::Instant,
}

/// The one monotonic read of the recording: [`Recording::age`]'s origin.
fn age_origin() -> std::time::Instant {
    std::time::Instant::now()
}

impl Recording {
    /// Host monotonic time since the open, or since [`Recording::restart_age`] (the app's publish).
    pub fn age(&self) -> std::time::Duration {
        self.age_from.elapsed()
    }

    /// Counts [`Recording::age`] from now: the app calls it at publish, so a client's clock reads from the moment rows start.
    pub fn restart_age(&mut self) {
        self.age_from = age_origin();
    }

    /// Default pipeline metadata (tests). Production uses [`Recording::new_in_meta`].
    pub fn new_in(
        base_dir: PathBuf,
        label: Option<String>,
        devices: Vec<DeviceRegistration>,
    ) -> Result<Self, std::io::Error> {
        Self::new_in_meta(base_dir, label, devices, SessionPipelineMeta::default())
    }

    /// Create a session under `base`, pinning the pipeline parameters into `manifest.json`.
    ///
    /// # Errors
    ///
    /// Two device labels map to one directory (refused before any I/O), or a folder, stream file or
    /// the manifest cannot be written. A failure or panic after the folder was made removes it
    /// (`opening::Opening`).
    pub fn new_in_meta(
        base_dir: PathBuf,
        label: Option<String>,
        devices: Vec<DeviceRegistration>,
        pipeline_meta: SessionPipelineMeta,
    ) -> Result<Self, std::io::Error> {
        // Two labels slugging to one directory would append interleaved streams into the same
        // files: refuse before anything is made on disk.
        {
            let mut seen: HashMap<String, &str> = HashMap::new();
            for dev in &devices {
                let slug = device_label_slug(&dev.label);
                if let Some(other) = seen.insert(slug.clone(), &dev.label) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!(
                            "device labels '{other}' and '{}' both map to device folder '{slug}'",
                            dev.label
                        ),
                    ));
                }
            }
        }

        let session_id = Uuid::new_v4().to_string();
        let ts = Local::now().format(crate::recording_format::FOLDER_STAMP_FORMAT);
        let short_id = &session_id[..8];
        let label_slug = label
            .as_deref()
            .map(|l| format!("_{}", session_label_slug(l)))
            .unwrap_or_default();

        let dir_name = format!("{ts}{label_slug}{short_id}");
        Self::open_at(&base_dir.join(&dir_name), session_id, label, &devices, &pipeline_meta)
    }

    /// `session_dir` must not exist. Owned by an [`opening::Opening`] until Ok, so an error or
    /// panic leaves no folder.
    fn open_at(
        session_dir: &Path,
        session_id: String,
        label: Option<String>,
        devices: &[DeviceRegistration],
        pipeline_meta: &SessionPipelineMeta,
    ) -> Result<Self, std::io::Error> {
        let mut opening = opening::Opening::create(session_dir)?;

        for dev in devices {
            let writer = DeviceWriter::new(
                session_dir,
                dev.device_id,
                &dev.label,
                dev.validation_targets_mm.clone(),
                dev.validation_surface,
                dev.validation_accuracy_threshold_deg,
                Some({
                    let m = &dev.calibration.camera_matrix;
                    [m[(0, 0)], m[(0, 1)], m[(0, 2)], m[(1, 0)], m[(1, 1)], m[(1, 2)], m[(2, 0)], m[(2, 1)], m[(2, 2)]]
                }),
                dev.surfaces.get(usize::from(dev.validation_surface)).map(|s| (s.width_mm, s.height_mm)),
                dev.clock.clone(),
                dev.log.clone(),
                |dir: &Path| DeviceSinks::open(dir, &dev.video_ext),
            )?;
            opening.device_writers.insert(dev.device_id, writer);
            #[cfg(test)]
            assert!(
                !opening::PANIC_AFTER_FIRST_WRITER.with(std::cell::Cell::get),
                "test seam: a panic while opening"
            );
        }

        opening.journal = Some(Journal::create(&session_dir.join(JOURNAL_FILE))?);
        opening.consumer = Some(ConsumerWriter::new(
            session_dir,
            devices.first().map(|d| (d.device_id, d.log.clone())),
            |dir| {
                let file = open_stream_file(&dir.join(CONSUMER_FILE))?;
                Ok(std::io::BufWriter::with_capacity(64 * 1024, file))
            },
        )?);

        let started_at = Local::now().to_rfc3339();
        let manifest = build_manifest(
            &session_id,
            label.as_deref(),
            &started_at,
            devices,
            pipeline_meta,
        );
        let manifest_json = serde_json::to_string_pretty(&manifest)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        crate::recording_format::write_atomically(
            &session_dir.join(crate::recording_format::MANIFEST_FILE),
            manifest_json.as_bytes(),
        )?;

        Ok(opening.into_recording(session_id, label, started_at))
    }

    /// A row about a device the manifest does not list has no reader.
    #[must_use]
    pub fn has_device(&self, device_id: u32) -> bool {
        self.device_writers.contains_key(&device_id)
    }

    /// Marks episode bounds for the validation commands; concurrent-safe.
    pub fn emit_journal(&self, event: JournalEvent) -> std::io::Result<()> {
        self.journal.emit(event)
    }

    /// Every journal row the file holds, in file order (`journal.jsonl.zst` is unreadable while open).
    pub fn journal_rows(&self) -> Vec<crate::recording_format::Enveloped<JournalEvent>> {
        self.journal.rows()
    }

    /// Refuse the next journal emit as a write failure, for the app's tests (they cannot fill a disk).
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn refuse_next_journal_emit_for_tests(&self) {
        self.journal.refuse_next_emit();
    }

    /// `true` once the recording stopped: a refused [`Recording::emit_journal`] after this is the
    /// stop, not a write failure.
    pub fn journal_finished(&self) -> bool {
        self.journal.is_finished()
    }

    /// Append one consumer row (echo, pong or note) stamped with the host wall clock of its frame's
    /// arrival (taken before parsing). `try_send`: a full channel drops and counts
    /// (`totals.consumer_drops`).
    pub fn emit_consumer(&self, arrival_wall_s: f64, row: ConsumerRow) {
        self.consumer.emit(arrival_wall_s, row);
    }

    /// Count one gaze sample of `device_id` (refused too) that the broadcaster's full fan-in
    /// refused. The row is still written.
    pub fn note_broadcast_fanin_drop(&self, device_id: u32) {
        if let Some(w) = self.device_writers.get(&device_id) {
            w.broadcast_fanin_drops.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Count `n` gaze packets a consumer connection skipped behind its broadcast queue
    /// (`totals.consumer_lagged`).
    pub fn note_consumer_lagged(&self, n: u64) {
        self.consumer.lagged.fetch_add(n, Ordering::Relaxed);
    }

    pub fn note_consumer_malformed(&self) {
        self.consumer.note_malformed();
    }

    /// Stamps `wall_ts` here: tests and synthetic sessions; live uses [`Recording::emit_pose_at`].
    pub fn emit_pose(&self, device_id: u32, row: PoseRow) {
        self.emit_pose_at(device_id, wall_now(), row);
    }

    /// Caller's receipt stamp as `wall_ts` (host wall seconds, `clock::host_wall_s`), once per
    /// drained batch: `wall_ts - latency_ms/1000` is the access unit's host arrival, making the
    /// offline transit segment computable. Stamping in the writer put a mutex and a channel push
    /// between the two.
    pub fn emit_pose_at(&self, device_id: u32, wall_ts: f64, row: PoseRow) {
        if let Some(w) = self.device_writers.get(&device_id) {
            w.emit_pose_at(row, wall_ts);
        }
    }

    pub fn emit_gaze(&self, device_id: u32, row: GazeRow) {
        if let Some(w) = self.device_writers.get(&device_id) {
            w.emit_gaze(row);
        }
    }

    /// Caller's emission stamp as `wall_ts`: the pipeline uses it for every sample it also
    /// broadcasts, stamped before the fan-out (`DeviceWriter::emit_gaze_at`).
    pub fn emit_gaze_at(&self, device_id: u32, wall_ts: f64, row: GazeRow) {
        self.emit_gaze_with_validation_at(device_id, wall_ts, row, None);
    }

    /// [`Self::emit_gaze_at`] plus the same sample projected onto the validation surface when the
    /// rank put it on another. Only a validation capture reads `on_validation`; the row on disk is
    /// `row`.
    pub fn emit_gaze_with_validation_at(
        &self,
        device_id: u32,
        wall_ts: f64,
        row: GazeRow,
        on_validation: Option<GazeRow>,
    ) {
        if let Some(w) = self.device_writers.get(&device_id) {
            w.emit_gaze_at(row, wall_ts, on_validation);
        }
    }

    /// `ts` is the access unit's device-clock timestamp (`None` for SDP-primed parameter sets).
    /// Bytes go to `video.{ext}` untouched, the timestamp to [`VIDEO_INDEX_FILE`].
    pub fn emit_video(
        &self,
        device_id: u32,
        nal: bytes::Bytes,
        unix_ts: Option<DeviceTime>,
        gap_before: bool,
    ) {
        if let Some(w) = self.device_writers.get(&device_id) {
            w.emit_video(nal, unix_ts, gap_before);
        }
    }

    /// Arm the capture buffer on one device (an episode belongs to one wearer). `validation_start`
    /// calls this before the journal write and discards the capture if that write fails, so no
    /// dangling Start row. `false` (nothing armed) when the device is not in this session or holds
    /// no target snapshot: unscorable, so refused. Re-arming restarts the capture; the command
    /// layer refuses that first.
    pub fn begin_validation_capture(&self, device_id: u32) -> bool {
        match self.device_writers.get(&device_id) {
            Some(w) if !w.validation_targets_mm.is_empty() => {
                w.begin_validation_capture();
                true
            }
            _ => false,
        }
    }

    /// Split one device's capture where its episode starts the nodding step: rows from here score
    /// the lag, those before the targets (`validation::NodBoundary`). First mark stands. `false`
    /// when the device is unknown or no capture is armed.
    pub fn mark_validation_nod(&self, device_id: u32) -> bool {
        self.device_writers.get(&device_id).is_some_and(|w| w.mark_validation_nod())
    }

    /// The nodding step's gaze rows and the poses a device's capture took since the cursors, for
    /// scoring while it runs. `None` when unknown or not armed.
    #[must_use]
    pub fn validation_capture_tail(&self, device_id: u32, gaze_from: usize, pose_from: usize) -> Option<CaptureTail> {
        self.device_writers.get(&device_id)?.validation_capture_tail(gaze_from, pose_from)
    }

    /// `None` when unknown or no capture active.
    pub fn end_validation_capture(&self, device_id: u32) -> Option<CapturedEpisode> {
        self.device_writers.get(&device_id)?.end_validation_capture()
    }

    pub fn discard_validation_capture(&self, device_id: u32) {
        if let Some(w) = self.device_writers.get(&device_id) {
            w.discard_validation_capture();
        }
    }

    /// So a never-closed capture does not survive a session boundary (`stop_recording`).
    pub fn discard_all_validation_captures(&self) {
        for w in self.device_writers.values() {
            w.discard_validation_capture();
        }
    }

    pub fn row_counts(&self) -> HashMap<u32, (u64, u64)> {
        self.device_writers
            .iter()
            .map(|(&id, w)| (id, w.row_counts()))
            .collect()
    }

    pub fn total_row_counts(&self) -> (u64, u64) {
        let mut poses = 0u64;
        let mut gazes = 0u64;
        for w in self.device_writers.values() {
            let (p, g) = w.row_counts();
            poses += p;
            gazes += g;
        }
        (poses, gazes)
    }

    /// Each device writer's live counter plus the journal's refused emits. After stop: the sum of
    /// device `integrity.io_failures`, `totals.journal_io_failures` and `totals.consumer_io_failures`.
    pub fn write_failures(&self) -> u64 {
        self.device_writers.values().map(DeviceWriter::write_failures).sum::<u64>()
            + self.journal.io_failures()
            + self.consumer.write_failures.load(Ordering::Relaxed)
    }

    /// Each device writer's live count of failed writes, by device id. Device rows only: the journal's
    /// and consumer's failures count in `write_failures` alone.
    pub fn device_write_failures(&self) -> impl Iterator<Item = (u32, u64)> + '_ {
        self.device_writers.iter().map(|(&id, w)| (id, w.write_failures()))
    }

    /// Count `n` failed writes on `device_id`'s writer, for the app's status tests (they cannot
    /// fill a disk). Writes nothing.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn count_write_failures_for_tests(&self, device_id: u32, n: u64) {
        if let Some(w) = self.device_writers.get(&device_id) {
            w.write_failures.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Flush all device streams and write `footer.json`. Returns the completeness the footer
    /// states, each value the one written.
    ///
    /// # Errors
    ///
    /// `footer.json` could not be written (full or unplugged disk): the caller must say so rather
    /// than report integrity nobody can check. Also on a second call, which writes nothing.
    pub fn stop(&self) -> Result<RecordingIntegrity, String> {
        if self.stopped.swap(true, Ordering::Relaxed) {
            return Err(format!("recording {} was already stopped", self.session_dir.display()));
        }
        let mut devices: Vec<DeviceIntegrity> = Vec::new();
        let mut per_device: Vec<Value> = Vec::new();
        let mut total_poses = 0u64;
        let mut total_gazes = 0u64;

        for (&dev_id, w) in &self.device_writers {
            let (p, g) = w.row_counts();
            total_poses += p;
            total_gazes += g;

            // Q1: per-session percentiles over every sample with a latency stamp, projected or not
            // (as `analysis::delivery`'s b_ms).
            let q1 = {
                let mut lats = w.q1_latencies_ms.lock();
                lats.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                serde_json::json!({
                    "segment": Q1_SEGMENT,
                    "n": lats.len(),
                    "p50_ms": percentile(&lats, 0.50),
                    "p95_ms": percentile(&lats, 0.95),
                    "p99_ms": percentile(&lats, 0.99),
                })
            };

            // Pose twin: where a pose's milliseconds went, host-side, over every received frame,
            // superseded ones included (excluding them would make handoff read better than it is).
            let pose_latency = {
                let mut samples = w.pose_latencies.lock();
                pose_latency_block(&mut samples)
            };

            // Q3: exclusive per-row counts, nested denominators (c1 over all samples; c2 over
            // tracker-valid; c3 over tracker-valid samples with a registration, c3 being the lead
            // side only).
            let c1 = w.n_gaze_invalid.load(Ordering::Relaxed);
            let c2 = w.n_registration_failed.load(Ordering::Relaxed);
            let c3 = w.n_dropped_freshness.load(Ordering::Relaxed);
            let rate = |num: u64, den: u64| -> Option<f64> {
                (den > 0).then(|| num as f64 / den as f64)
            };
            let q3 = serde_json::json!({
                "samples": g,
                "c1_tracker_invalid": c1,
                "c2_registration_failed": c2,
                "c3_dropped_by_freshness": c3,
                "validity_unknown": w.n_gaze_validity_unknown.load(Ordering::Relaxed),
                "c1_rate": rate(c1, g),
                "c2_rate": rate(c2, g.saturating_sub(c1)),
                "c3_rate": rate(c3, g.saturating_sub(c1).saturating_sub(c2)),
            });

            // Anchor provenance: not a loss channel, but the plane may be interpolated between two
            // measured poses, and a session must say how much. Denominator is projected rows (a
            // rate over all samples would move with freshness losses).
            let projected = g
                .saturating_sub(c1)
                .saturating_sub(c2)
                .saturating_sub(c3);
            let n_interp = w.n_interpolated_anchor.load(Ordering::Relaxed);
            // Per surface. `solved` is a pose out of the solve, before projection's acceptance
            // gates.
            let per_surface: Vec<Value> = (0..crate::surface::MAX_SURFACES)
                .filter_map(|i| {
                    let frames = w.surface_frames[i].load(Ordering::Relaxed);
                    (frames > 0).then(|| {
                        let solved = w.surface_solved[i].load(Ordering::Relaxed);
                        serde_json::json!({
                            "surface": i,
                            "pose_rows": frames,
                            "solved_rows": solved,
                            "solved_rate": rate(solved, frames),
                            "projected_gaze_rows": w.surface_gazes[i].load(Ordering::Relaxed),
                        })
                    })
                })
                .collect();
            let anchor = serde_json::json!({
                "projected_rows": projected,
                "interpolated_rows": n_interp,
                "interpolated_rate": rate(n_interp, projected),
                "surfaces": per_surface,
            });

            // Clock provenance. `rtp_to_unix` is a line pinned at the oldest retained Sender
            // Report, so its error grows with distance from that anchor: the lever arm is
            // `mean_sr_interval_s * (retained-1)` plus the time since the newest report (the window
            // span alone understates it by up to one interval), hence `last_sr_age_s` and
            // `worst_sr_age_s`. Recorded per session: the cadence is a property of the phone's RTCP
            // scheduler (Neon 200 Hz varies by handset). Raw pairs go to `CLOCK_PAIRS_FILE`; the
            // footer carries per-media count and eviction total.
            let (clock_pairs, clock_pairs_dropped) = w.telemetry.take_clock_pairs();
            let mut pairs_per_media: BTreeMap<(&'static str, usize), u64> = BTreeMap::new();
            for r in &clock_pairs {
                *pairs_per_media.entry((r.stream, r.media)).or_default() += 1;
            }
            let clock_pairs_io_failures = match write_clock_pairs(&w.dir, &clock_pairs) {
                Ok(()) => 0u64,
                Err(e) => {
                    log::warn!("recording: {CLOCK_PAIRS_FILE} write failed: {e}");
                    1
                }
            };
            // Raw probe exchanges go to `CLOCK_PROBE_FILE`; the footer's `time_echo` carries the
            // count.
            let (probe_rows, clock_probe_dropped) = w.telemetry.take_probe_exchanges();
            let clock_probe_io_failures = match write_clock_probe(&w.dir, &probe_rows) {
                Ok(()) => 0u64,
                Err(e) => {
                    log::warn!("recording: {CLOCK_PROBE_FILE} write failed: {e}");
                    1
                }
            };
            let clock_sync: Vec<Value> = w
                .telemetry
                .snapshot()
                .into_iter()
                .map(|(stream, media, c)| {
                    serde_json::json!({
                        "stream": stream,
                        "media": media,
                        "pairs_recorded": pairs_per_media.get(&(stream, media)).copied().unwrap_or(0),
                        "sr_accepted": c.window.sr_accepted,
                        "sr_retained": c.window.retained,
                        "mean_sr_interval_s": c.window.mean_sr_interval_s,
                        // Non-zero: this media's device-time axis is piecewise (rows after a step
                        // use a different RTP-to-Unix mapping).
                        "steps_confirmed": c.window.steps_confirmed,
                        "first_step_ntp": c.window.first_step_ntp,
                        "last_step_ntp": c.window.last_step_ntp,
                        "sr_rejected": c.sr_rejected,
                        "sr_rejected_peak": c.sr_rejected_peak,
                        "first_rejected_ntp": c.first_rejected_ntp,
                        "last_sr_age_s": c.last_sr_age_s,
                        "worst_sr_age_s": c.worst_sr_age_s,
                        // `rtp_lost` is what UDP costs (on video, a GOP of poses per lost
                        // fragment): check it before blaming registration for a pose gap.
                        "rtp_received": c.rtp_received,
                        "rtp_lost": c.rtp_lost,
                        "restarts": c.restarts,
                    })
                })
                .collect();

            // Join the writer before building this device's entry: the zstd trailers are written on
            // that thread.
            let (outcome, panicked) = w.stop();
            let (gaze_variant, gaze_unusable) = w.telemetry.gaze_refusals();
            let stream_panics = w.telemetry.stream_panics();
            let gaze_queue_drops =
                w.telemetry.gaze_queue_drops().saturating_sub(w.gaze_queue_drops_at_start);
            let pump_shed_packets =
                w.telemetry.pump_shed_packets().saturating_sub(w.pump_shed_packets_at_start);
            let registration_handoff_drops = w
                .telemetry
                .registration_handoff_drops()
                .saturating_sub(w.registration_handoff_drops_at_start);
            let raw_nal_drops = w.telemetry.raw_nal_drops().saturating_sub(w.raw_nal_drops_at_start);
            let channel_overflow_drops = w.dropped_count.load(Ordering::Relaxed);
            // After the join, from the shared counter: a panicked writer keeps the failures it
            // counted.
            let io_failures = w.write_failures();
            // One formula for footer and returned value: a new drop counter joins the sum, so
            // `complete` and the shown cause cannot disagree.
            let lost_before_writing =
                device_integrity::lost_before_writing(channel_overflow_drops, gaze_queue_drops, pump_shed_packets, raw_nal_drops);
            let complete = io_failures == 0 && outcome.truncated.is_empty() && !panicked && lost_before_writing == 0;
            devices.push(DeviceIntegrity {
                device_id: dev_id,
                label: w.label.clone(),
                complete,
                io_failures,
                truncated_streams: outcome.truncated.clone(),
                writer_panicked: panicked,
                lost_before_writing,
            });

            // Q4: integrity of the recording itself: a recording that cannot state its completeness
            // is not evidence.
            let integrity = serde_json::json!({
                "channel_overflow_drops": channel_overflow_drops,
                "io_failures": io_failures,
                // Clock pairs evicted from the bounded buffer before stop, and whether the sidecar
                // landed. Neither touches `complete`: only offline offset coverage shrinks.
                "clock_pairs_dropped": clock_pairs_dropped,
                "clock_pairs_io_failures": clock_pairs_io_failures,
                "clock_probe_dropped": clock_probe_dropped,
                "clock_probe_io_failures": clock_probe_io_failures,
                "truncated_streams": outcome.truncated,
                "writer_panicked": panicked,
                "gaze_refused_unsupported_variant": gaze_variant,
                "gaze_refused_unusable": gaze_unusable,
                // Gaze samples numbered then evicted from the gaze queue undrained. Host-side loss
                // of arrived samples, so it clears `complete` like `channel_overflow_drops`; every
                // `q3_data_loss` rate is optimistic by this much. Each drop is also a
                // `gazes.source_seq` gap.
                "gaze_queue_drops": gaze_queue_drops,
                // Stream attempts that panicked. Does not clear `complete` (the supervisor
                // reconnects, rows either side are intact); gives the gap a cause.
                "stream_panics": stream_panics,
                // Four drops with no other count, each since this session opened. The two losing
                // arrived data before writing clear `complete`:
                // - packets the socket reader shed, queue full (`RtpPump`). Shed video is a
                //   `gap_before` splice; a shed gaze run on a gaze-only stream (Neon) is a
                //   one-number `source_seq` gap whatever its length; a shared stream (G3
                //   `/live/all`) cannot say which media, so this count alone.
                "pump_shed_packets": pump_shed_packets,
                // - raw NALs the first recording hop refused: bytes missing from `video.{ext}`,
                //   each splice flagged `gap_before`.
                "raw_nal_drops": raw_nal_drops,
                // The other two leave the recorded data whole and do not clear it:
                // - registrations the detection worker could not hand to the live loop: no pose row
                //   or live anchor for that frame (still in `video.{ext}`).
                "registration_handoff_drops": registration_handoff_drops,
                // - samples (refused too) the broadcaster's fan-in refused: rows on disk no
                //   consumer received.
                "broadcast_fanin_drops": w.broadcast_fanin_drops.load(Ordering::Relaxed),
                "complete": complete,
            });

            // Two-way probe batches: the device clock read directly once a minute, as device - host
            // ms (Neon Time Echo, G3 `system.time`). What offline `A` rests on; empty when the
            // probe never completed (analysis then falls back to the Sender-Report lower bound and
            // says so). `method` names protocol and stamp resolution; one probe per device, so the
            // first batch speaks for all.
            let (te_samples, te_failures) = w.telemetry.take_time_echo();
            let time_echo = serde_json::json!({
                "sign": "device_minus_host_ms",
                "method": te_samples.first().map(|s| s.method),
                "failures": te_failures,
                // Rows in `CLOCK_PROBE_FILE`: every exchange behind the summaries, warm-ups
                // included.
                "exchanges_recorded": probe_rows.len(),
                "samples": te_samples.iter().map(|s| serde_json::json!({
                    "host_s": s.host_s,
                    "offset_ms_min_rtt": s.offset_ms_min_rtt,
                    "offset_ms_median": s.offset_ms_median,
                    "rtt_ms_min": s.rtt_ms_min,
                    "n": s.n,
                })).collect::<Vec<Value>>(),
            });

            // Which decoder produced the scene frames and how often the pipeline fell back from the
            // per-access-unit decoder to openh264. Bit-exact either way, decode latency is not, so
            // a pose-latency figure without this is not reproducible. `null` only for a device that
            // never built a video pipeline. The access-unit tally says whether the decoder saw the
            // RTP marker (a unit closed by the next frame was decoded a frame interval late).
            // `scene_decoder_detail` is the decoder's own description (libavcodec: version, load
            // path, chroma skip), none of which the build pins.
            let (scene_decoder, scene_decoder_fallbacks) = w.telemetry.scene_decoder();
            let scene_decoder_detail = w.telemetry.scene_decoder_detail();
            let (scene_au_closed_by_marker, scene_au_closed_by_next_frame) =
                w.telemetry.scene_au_closes();

            per_device.push(serde_json::json!({
                "device_id": dev_id,
                "label": w.label,
                "poses": p,
                "gazes": g,
                "dropped_count": channel_overflow_drops,
                "scene_decoder": scene_decoder,
                "scene_decoder_detail": scene_decoder_detail,
                "scene_decoder_fallbacks": scene_decoder_fallbacks,
                "scene_au_closed_by_marker": scene_au_closed_by_marker,
                "scene_au_closed_by_next_frame": scene_au_closed_by_next_frame,
                // Distinct gaze payload lengths received, ascending, on a tracker whose length is
                // the wire variant; `[]` otherwise. Neon: 65, 89 or 105 says "Compute eye state"
                // was on, 89 or 105 that the eyelid column is populated.
                "gaze_payload_bytes": w.telemetry.gaze_payload_bytes(),
                FOOTER_PER_DEVICE_BLOCKS[0]: q1,
                FOOTER_PER_DEVICE_BLOCKS[1]: q3,
                FOOTER_PER_DEVICE_BLOCKS[2]: clock_sync,
                FOOTER_PER_DEVICE_BLOCKS[3]: integrity,
                FOOTER_PER_DEVICE_BLOCKS[4]: time_echo,
                FOOTER_PER_DEVICE_BLOCKS[5]: anchor,
                FOOTER_PER_DEVICE_BLOCKS[6]: pose_latency,
            }));
        }

        let journal = self.journal.finish();
        let journal_complete = journal.complete();

        // Session-level: integrity sits in the totals beside the journal's. `consumer_malformed` is
        // what arrived and was refused, a fact about the consumer.
        let (consumer_outcome, consumer_panicked) = self.consumer.stop();
        let echo_rows = self.consumer.echo_rows.load(Ordering::Relaxed);
        let pong_rows = self.consumer.pong_rows.load(Ordering::Relaxed);
        let note_rows = self.consumer.note_rows.load(Ordering::Relaxed);
        let consumer_drops = self.consumer.dropped.load(Ordering::Relaxed);
        let consumer_io_failures = self.consumer.write_failures.load(Ordering::Relaxed);
        let consumer_complete = consumer_io_failures == 0
            && !consumer_outcome.truncated
            && !consumer_panicked
            && consumer_drops == 0;

        let footer = serde_json::json!({
            "event": "session_stopped",
            "stopped_at": Local::now().to_rfc3339(),
            "started_at": self.started_at,
            "totals": {
                "poses": total_poses,
                "gazes": total_gazes,
                "journal_rows": journal.rows,
                // Emits refused (absent, `seq` skipped); a failed close sets only `journal_truncated`.
                "journal_io_failures": journal.io_failures,
                "journal_truncated": journal.truncated,
                "journal_complete": journal_complete,
                "consumer_rows": echo_rows + pong_rows + note_rows,
                "echo_rows": echo_rows,
                "pong_rows": pong_rows,
                "note_rows": note_rows,
                "consumer_malformed": self.consumer.malformed.load(Ordering::Relaxed),
                "consumer_drops": consumer_drops,
                "consumer_lagged": self.consumer.lagged.load(Ordering::Relaxed),
                "consumer_io_failures": consumer_io_failures,
                "consumer_complete": consumer_complete,
            },
            "devices": per_device,
        });
        // The one integrity failure the bundle cannot record is failing to write its summary: a
        // directory with no `footer.json` is itself the offline signal, and at stop the caller's
        // error. Temp file and rename: no reader sees a torn footer. Written last, after every stream
        // synced at its close: the footer is the commit record.
        let path = self.session_dir.join(FOOTER_FILE);
        let written = serde_json::to_string_pretty(&footer)
            .map_err(|e| e.to_string())
            .and_then(|json| write_atomically(&path, json.as_bytes()).map_err(|e| e.to_string()));
        if let Err(e) = written {
            log::warn!("recording: footer write failed: {e}");
            return Err(format!(
                "footer.json could not be written to {} ({e}); the recording has no footer, so its completeness is unknown",
                self.session_dir.display()
            ));
        }
        Ok(RecordingIntegrity {
            devices,
            journal_complete,
            journal_io_failures: journal.io_failures,
            journal_truncated: journal.truncated,
            consumer_complete,
        })
    }
}
