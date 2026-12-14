//! `DeviceWriter`: the per-device writer thread and its capture buffers.

use super::*;

pub(super) enum DeviceEvent {
    Pose(u64, f64, PoseRow),
    Gaze(u64, f64, GazeRow),
    /// `None` timestamp = SDP-primed parameter set (no presentation time).
    Video(bytes::Bytes, Option<DeviceTime>, bool),
    Stop,
}

/// Access unit under construction. NALs group by `device_ts`: one frame's NALs share an RTP
/// timestamp, so mapped values are bit-identical. (An RTCP SR between two NALs can split a frame
/// into two rows with near-identical PTS: harmless, visible offline.)
pub(super) struct AccessUnit {
    pub(super) device_ts: Option<DeviceTime>,
    pub(super) offset: u64,
    pub(super) len: u64,
    pub(super) keyframe: bool,
    pub(super) gap_before: bool,
}

/// H.264 `nal_unit_type` 5: coded slice of an IDR picture.
pub(super) const NAL_TYPE_IDR: u8 = 5;

#[derive(Debug, Default)]
pub(super) struct WriterOutcome {
    /// Streams whose zstd frame could not be completed: read as truncated.
    pub(super) truncated: Vec<String>,
}

pub(super) struct DeviceWriter {
    pub(super) label: String,
    /// Id and operator-log sink, so overflow onset reaches the `device:log` toast (channel 2).
    pub(super) device_id: u32,
    pub(super) log: crate::logging::DeviceLogFn,
    pub(super) dir: PathBuf,
    pub(super) sender: SyncSender<DeviceEvent>,
    /// Rows or NALs that failed to serialise or reach the disk (`WriteFailures`). Read live and
    /// after the join, so a panicked writer still reports what it counted.
    pub(super) write_failures: Arc<AtomicU64>,
    pub(super) thread_handle: Mutex<Option<JoinHandle<WriterOutcome>>>,
    pub(super) pose_seq: AtomicU64,
    pub(super) gaze_seq: AtomicU64,
    pub(super) dropped_count: AtomicU64,
    /// `DeviceTelemetry::gaze_queue_drops` at session open. Telemetry lives per activation (many
    /// sessions): the footer reports the difference.
    pub(super) gaze_queue_drops_at_start: u64,
    pub(super) pump_shed_packets_at_start: u64,
    pub(super) registration_handoff_drops_at_start: u64,
    pub(super) raw_nal_drops_at_start: u64,
    /// Projected samples the broadcaster's fan-in refused this session.
    pub(super) broadcast_fanin_drops: AtomicU64,
    /// One-shot latch, edge-triggered: a drop means a disk that cannot keep up, and a line per drop
    /// at 200 Hz would write to that disk. Magnitude: `dropped_count`, footer
    /// `integrity.channel_overflow_drops`.
    pub(super) overflow_reported: AtomicBool,
    /// A NAL was dropped by overflow and the splice is not yet reported: cleared onto the next NAL
    /// that lands (its index `gap_before`).
    pub(super) video_gap_pending: AtomicBool,
    /// Q1 accumulator: platform-pipeline latency (F1 ingress to emission) of every sample with a
    /// `latency_ms` stamp, refusals included as in `analysis::delivery`'s offline Q1. Drained into
    /// footer percentiles at stop.
    /// Reserved and page-faulted to [`Q1_RESERVE_SAMPLES`]: the push runs inline on the gaze task,
    /// so doubling would put a realloc memcpy on the 200 Hz path (~20 over an hour, last copy 2.9
    /// MB, ~200 us stall vs p50 7.5 us); pre-faulting removes ~1400 first-touch faults at ~1.5 us.
    pub(super) q1_latencies_ms: Mutex<Vec<f64>>,
    /// Pose twin of `q1_latencies_ms`: one entry per frame with a timing chain, drained into footer
    /// `pose_latency_ms`. Pre-faulted likewise.
    pub(super) pose_latencies: Mutex<Vec<PoseLatencySample>>,
    /// Q3 counters, exclusive per row at emit: valid == Some(false) is c1; else
    /// dropped_by_freshness is c3 (lead side of the gate: a pose existed only ahead of the sample);
    /// else no used_pose is c2 (nothing registered or within `max_pose_age`: `NoAnchor`/`Stale`,
    /// rare `OffPlane`); else emitted. `valid == None` (no vendor flag) counts as tracker-valid for
    /// c2/c3, tallied separately.
    pub(super) n_gaze_invalid: AtomicU64,
    pub(super) n_gaze_validity_unknown: AtomicU64,
    pub(super) n_registration_failed: AtomicU64,
    pub(super) n_dropped_freshness: AtomicU64,
    /// Rows whose anchor was interpolated between two bracketing poses: provenance, not a Q3
    /// channel. Counted here so it tallies rows actually written.
    pub(super) n_interpolated_anchor: AtomicU64,
    /// Per surface index: pose rows written, rows with a solved pose, gaze rows projected onto it
    /// (footer `anchor.surfaces`).
    pub(super) surface_frames: [AtomicU64; crate::surface::MAX_SURFACES],
    pub(super) surface_solved: [AtomicU64; crate::surface::MAX_SURFACES],
    pub(super) surface_gazes: [AtomicU64; crate::surface::MAX_SURFACES],
    /// Per-device validation targets at session start (surface mm), so `validation_complete` need
    /// not re-parse `manifest.json`.
    pub(super) validation_targets_mm: Vec<ValidationTargetMm>,
    /// Surface those targets are on. A sample on another surface is captured as lost (validation
    /// scores one plane).
    pub(super) validation_surface: u8,
    /// Accuracy criterion every episode is judged at
    /// (`DeviceRegistration::validation_accuracy_threshold_deg`).
    pub(super) validation_accuracy_threshold_deg: f64,
    /// Scene camera matrix (row-major), for the episode's lag score.
    pub(super) camera_matrix: Option<[f64; 9]>,
    pub(super) validation_surface_mm: Option<(f64, f64)>,
    /// Driver's per-media clock state, read once at [`Recording::stop`].
    pub(super) telemetry: std::sync::Arc<crate::telemetry::DeviceTelemetry>,
    /// In-memory gaze + pose capture for the active validation episode: `Some(_)` only between
    /// `begin_validation_capture` and `end_`/`discard_validation_capture`.
    /// Both streams, because the validator needs the per-sample pose (`r_obj_to_cam`,
    /// `t_obj_to_cam`, `distance_mm`) for 3D `angle_between` (copying it onto gaze rows would be
    /// 6-7x duplication), joined by `GazeRow.used_pose_device_ts -> PoseRow.device_ts`. ~12 k gaze
    /// and ~1.8 k pose rows per 60 s episode. On-disk streams stay authoritative; the zstd encoder
    /// does not flush mid-session.
    pub(super) validation_capture: Mutex<Option<ValidationCaptureBuffers>>,
}

/// Q1 samples reserved per device: 200 Hz (fastest tracker) for one hour, 5.8 MB. One constant, not
/// per tracker; a longer session pays one realloc per doubling.
pub(super) const Q1_RESERVE_SAMPLES: usize = 200 * 3600;

/// A `Vec<f64>` with `cap` reserved and pages resident: `with_capacity` reserves address space
/// only, and the faults (~1400 at ~1.5 us) would land on the gaze task. Fill is `NAN`, not `0.0`
/// (`vec![0.0; n]` becomes lazily-zeroed `alloc_zeroed`). `black_box` pins the stores `clear` makes
/// dead.
pub(super) fn prefaulted(cap: usize) -> Vec<f64> {
    let mut v = vec![f64::NAN; cap];
    std::hint::black_box(v.as_ptr());
    v.clear();
    v
}

/// Hard caps on the in-memory validation capture (~10 min at 200 Hz gaze / 30 Hz pose; ~100
/// MB/h/device if forgotten). Either cap closes both streams and flags the episode truncated:
/// capping one alone would let gaze rows FK-miss their poses and score the tail as fabricated
/// registration loss on sub-200 Hz devices (G3, pose cap fills first).
pub(super) const MAX_CAPTURE_GAZE_ROWS: usize = 120_000;
pub(super) const MAX_CAPTURE_POSE_ROWS: usize = 18_000;

pub(super) struct ValidationCaptureBuffers {
    pub(super) gazes: Vec<GazeRow>,
    pub(super) poses: Vec<PoseRow>,
    pub(super) truncated: bool,
    /// `gazes.len()` when the nodding step was marked: the first row the lag scores. Set once.
    pub(super) nod_start: Option<usize>,
}

impl DeviceWriter {
    pub(super) fn new<R: Write + SyncToDisk + Send + 'static, V: VideoSink + Send + 'static>(
        session_dir: &Path,
        device_id: u32,
        label: &str,
        validation_targets_mm: Vec<ValidationTargetMm>,
        validation_surface: u8,
        validation_accuracy_threshold_deg: f64,
        camera_matrix: Option<[f64; 9]>,
        validation_surface_mm: Option<(f64, f64)>,
        clock: std::sync::Arc<crate::telemetry::DeviceTelemetry>,
        log: crate::logging::DeviceLogFn,
        open_sinks: impl FnOnce(&Path) -> std::io::Result<DeviceSinks<R, V>>,
    ) -> Result<Self, std::io::Error> {
        let label_slug = device_label_slug(label);
        let dir = session_dir.join("devices").join(&label_slug);
        std::fs::create_dir_all(&dir)?;
        let sinks = open_sinks(&dir)?;
        // Without the index's first offset no NAL could be indexed (gaze and poses with no video
        // behind one toast): refuse the start before the thread runs.
        let video_offset = sinks.video.len().map_err(|e| {
            std::io::Error::new(
                e.kind(),
                format!(
                    "Recording not started: the size of {} of device \"{label}\" cannot be read, so its video could not be indexed ({e}).",
                    sinks.video_name
                ),
            )
        })?;
        let write_failures = Arc::new(AtomicU64::new(0));
        let failures = WriteFailures::new(write_failures.clone(), Some((device_id, log.clone())), label, &dir, "integrity.io_failures");
        let (tx, rx) = mpsc::sync_channel(2048);
        let thread_handle = spawn_writer(rx, sinks, video_offset, failures)?;

        clock.clear_gaze_payload_bytes();
        Ok(Self {
            label: label.to_string(),
            device_id,
            log,
            dir,
            sender: tx,
            write_failures,
            thread_handle: Mutex::new(Some(thread_handle)),
            pose_seq: AtomicU64::new(0),
            gaze_seq: AtomicU64::new(0),
            dropped_count: AtomicU64::new(0),
            gaze_queue_drops_at_start: clock.gaze_queue_drops(),
            pump_shed_packets_at_start: clock.pump_shed_packets(),
            registration_handoff_drops_at_start: clock.registration_handoff_drops(),
            raw_nal_drops_at_start: clock.raw_nal_drops(),
            broadcast_fanin_drops: AtomicU64::new(0),
            overflow_reported: AtomicBool::new(false),
            video_gap_pending: AtomicBool::new(false),
            q1_latencies_ms: Mutex::new(prefaulted(Q1_RESERVE_SAMPLES)),
            pose_latencies: Mutex::new(prefaulted_poses(POSE_RESERVE_SAMPLES)),
            n_gaze_invalid: AtomicU64::new(0),
            n_gaze_validity_unknown: AtomicU64::new(0),
            n_registration_failed: AtomicU64::new(0),
            n_dropped_freshness: AtomicU64::new(0),
            n_interpolated_anchor: AtomicU64::new(0),
            surface_frames: std::array::from_fn(|_| AtomicU64::new(0)),
            surface_solved: std::array::from_fn(|_| AtomicU64::new(0)),
            surface_gazes: std::array::from_fn(|_| AtomicU64::new(0)),
            validation_targets_mm,
            validation_surface,
            validation_accuracy_threshold_deg,
            camera_matrix,
            validation_surface_mm,
            telemetry: clock,
            validation_capture: Mutex::new(None),
        })
    }

    pub(super) fn begin_validation_capture(&self) {
        // Reserved to the caps, not the nominal 60 s: the push is inline on the gaze task, and
        // doubling would reallocate ~13 times in the window that becomes the accuracy claim (last
        // copy ~11 MB). Cost ~52 MB gazes (432 B row) + ~4.9 MB poses (272 B row), zero reallocation.
        let buffers = ValidationCaptureBuffers {
            gazes: Vec::with_capacity(MAX_CAPTURE_GAZE_ROWS),
            poses: Vec::with_capacity(MAX_CAPTURE_POSE_ROWS),
            truncated: false,
            nod_start: None,
        };
        *self.validation_capture.lock() = Some(buffers);
    }

    /// Drain the capture with device label + target snapshot, or `None` if none was active.
    pub(super) fn end_validation_capture(&self) -> Option<CapturedEpisode> {
        let buf = self.validation_capture.lock().take()?;
        Some(CapturedEpisode {
            device_label: self.label.clone(),
            targets_mm: self.validation_targets_mm.clone(),
            gazes: buf.gazes,
            poses: buf.poses,
            truncated: buf.truncated,
            accuracy_threshold_deg: self.validation_accuracy_threshold_deg,
            camera_matrix: self.camera_matrix,
            surface_mm: self.validation_surface_mm,
            nod_start: buf.nod_start,
        })
    }

    /// Clone what the capture took since the cursors ([`super::CaptureTail`]). Gaze rows before the
    /// nodding mark are never returned.
    pub(super) fn validation_capture_tail(&self, gaze_from: usize, pose_from: usize) -> Option<super::CaptureTail> {
        let guard = self.validation_capture.lock();
        let buf = guard.as_ref()?;
        let g0 = buf.nod_start.map_or(buf.gazes.len(), |n| gaze_from.max(n)).min(buf.gazes.len());
        let p0 = pose_from.min(buf.poses.len());
        let tail = super::CaptureTail {
            gazes: buf.gazes[g0..].to_vec(),
            poses: buf.poses[p0..].to_vec(),
            gaze_next: buf.gazes.len(),
            pose_next: buf.poses.len(),
            nod_start: buf.nod_start,
            camera_matrix: self.camera_matrix,
            surface_mm: self.validation_surface_mm,
            targets_mm: Vec::new(),
        };
        drop(guard);
        Some(super::CaptureTail { targets_mm: self.validation_targets_mm.clone(), ..tail })
    }

    /// Split the capture: rows from now on are the nodding step's. First mark stands. `false` when
    /// no capture is armed.
    pub(super) fn mark_validation_nod(&self) -> bool {
        let mut guard = self.validation_capture.lock();
        let Some(buf) = guard.as_mut() else { return false };
        let at = buf.gazes.len();
        buf.nod_start.get_or_insert(at);
        true
    }

    pub(super) fn discard_validation_capture(&self) {
        *self.validation_capture.lock() = None;
    }

    pub(super) fn write_failures(&self) -> u64 {
        self.write_failures.load(Ordering::Relaxed)
    }

    pub(super) fn row_counts(&self) -> (u64, u64) {
        (
            self.pose_seq.load(Ordering::Relaxed),
            self.gaze_seq.load(Ordering::Relaxed),
        )
    }

    /// Stop the writer thread and collect what only it observed. A panic is an outcome: an unknown
    /// suffix of this device's streams is missing.
    pub(super) fn stop(&self) -> (WriterOutcome, bool) {
        let _ = self.sender.send(DeviceEvent::Stop);
        let Some(handle) = self.thread_handle.lock().take() else {
            return (WriterOutcome::default(), false);
        };
        match handle.join() {
            Ok(outcome) => (outcome, false),
            Err(e) => {
                log::error!("recording: writer thread panicked: {e:?}");
                (WriterOutcome::default(), true)
            }
        }
    }
}

/// The four sinks a writer fills: `R` the three zstd row streams, `V` raw video. A test injects
/// sinks that fail.
pub(super) struct DeviceSinks<R, V> {
    pub(super) poses: R,
    pub(super) gazes: R,
    pub(super) index: R,
    pub(super) video: V,
    /// File name the video sink was opened with (`video.{ext}`), named in `truncated_streams`.
    pub(super) video_name: String,
}

impl DeviceSinks<std::io::BufWriter<std::fs::File>, std::fs::File> {
    pub(super) fn open(dir: &Path, video_ext: &str) -> std::io::Result<Self> {
        let video_name = format!("video.{video_ext}");
        let open = |name: &str| open_stream_file(&dir.join(name));
        Ok(Self {
            poses: std::io::BufWriter::with_capacity(128 * 1024, open(POSES_FILE)?),
            gazes: std::io::BufWriter::with_capacity(128 * 1024, open(GAZES_FILE)?),
            index: std::io::BufWriter::with_capacity(32 * 1024, open(VIDEO_INDEX_FILE)?),
            video: open(&video_name)?,
            video_name,
        })
    }
}

pub(super) trait VideoSink: Write + SyncToDisk {
    /// Bytes already in the sink (offset of the next write). Queried at start and after a failed
    /// write only: a partial write moves the end unseen.
    fn len(&self) -> std::io::Result<u64>;
}

impl VideoSink for std::fs::File {
    fn len(&self) -> std::io::Result<u64> {
        self.metadata().map(|m| m.len())
    }
}

/// Every failed write goes through `failures`; the video sink holds `video_offset` bytes.
fn spawn_writer<R: Write + SyncToDisk + Send + 'static, V: VideoSink + Send + 'static>(
    rx: mpsc::Receiver<DeviceEvent>,
    sinks: DeviceSinks<R, V>,
    video_offset: u64,
    mut failures: WriteFailures,
) -> std::io::Result<JoinHandle<WriterOutcome>> {
    let DeviceSinks { poses, gazes, index, mut video, video_name } = sinks;
    let mut poses_encoder = ZstdEncoder::new(poses, 3)?;
    let mut gazes_encoder = ZstdEncoder::new(gazes, 3)?;
    let mut index_encoder = ZstdEncoder::new(index, 3)?;
    Ok(thread::spawn(move || {
        let (mut poses_held, mut gazes_held, mut index_held) = (Vec::new(), Vec::new(), Vec::new());
        // `video_offset` is where the next NAL lands: a running count is exact while writes succeed
        // (append-only), so no per-NAL `seek`/`metadata`. After a failed write the sink's length is
        // the truth; `None` while unreadable, then no NAL is written (no index row may name a
        // guessed offset).
        let mut video_offset = Some(video_offset);
        let mut au_seq: u64 = 0;
        let mut pending_au: Option<AccessUnit> = None;
        // A failed video write leaves a hole: mark it in-band on the next NAL that lands, like
        // overflow `gap_before` (`io_failures` says a splice happened, this says where).
        let mut write_gap_pending = false;
        let mut scratch: Vec<u8> = Vec::with_capacity(1024);
        let mut index_au = |au: &AccessUnit, au_seq: &mut u64, scratch: &mut Vec<u8>, failures: &mut WriteFailures| {
            if let Err(e) = write_index_row(au, au_seq, scratch, &mut index_encoder, &mut index_held) {
                failures.note("video index", &e);
            }
        };
        for event in rx {
            match event {
                DeviceEvent::Pose(seq, wall_ts, row) => {
                    let env = Enveloped { seq, wall_ts, row: &row };
                    if let Err(e) = write_row(&env, &mut scratch, &mut poses_encoder, &mut poses_held) {
                        failures.note("poses", &e);
                    }
                }
                DeviceEvent::Gaze(seq, wall_ts, row) => {
                    let env = Enveloped { seq, wall_ts, row: &row };
                    if let Err(e) = write_row(&env, &mut scratch, &mut gazes_encoder, &mut gazes_held) {
                        failures.note("gazes", &e);
                    }
                }
                DeviceEvent::Video(nal, unix_ts, gap_before) => {
                    let start = match video_offset.map_or_else(|| video.len(), Ok) {
                        Ok(start) => start,
                        Err(e) => {
                            // Where this NAL would land is unknown: drop it, counted, splice at the
                            // next.
                            failures.note("video", &e);
                            write_gap_pending = true;
                            continue;
                        }
                    };
                    if let Err(e) = video.write_all(&nal) {
                        // Part of the NAL may have landed: take the offset from the sink's length;
                        // those bytes stay in the raw file unindexed (index readers skip them,
                        // whole-stream parsers do not). The unit is not charged; latch the splice
                        // for the next NAL.
                        failures.note("video", &e);
                        write_gap_pending = true;
                        video_offset = video.len().ok();
                        continue;
                    }
                    // Take the latch whatever the upstream flag: `||` would leave it set and splice
                    // the next unit too.
                    let gap_before = std::mem::take(&mut write_gap_pending) | gap_before;
                    let n = nal.len() as u64;
                    video_offset = Some(start + n);
                    let is_idr = nal.get(4).is_some_and(|b| b & 0x1F == NAL_TYPE_IDR);

                    // A splice ends the current access unit.
                    if gap_before {
                        if let Some(au) = pending_au.take() {
                            index_au(&au, &mut au_seq, &mut scratch, &mut failures);
                        }
                    }
                    match &mut pending_au {
                        // Same frame: equal timestamps, or an untimed parameter set this frame will
                        // claim (an untimed NAL after a timed one starts a new unit).
                        Some(au) if au.device_ts.is_none() || au.device_ts == unix_ts => {
                            au.device_ts = au.device_ts.or(unix_ts);
                            au.len += n;
                            au.keyframe |= is_idr;
                        }
                        // Timestamp moved on: the previous frame is complete.
                        _ => {
                            if let Some(au) = pending_au.take() {
                                index_au(&au, &mut au_seq, &mut scratch, &mut failures);
                            }
                            pending_au = Some(AccessUnit {
                                device_ts: unix_ts,
                                offset: start,
                                len: n,
                                keyframe: is_idr,
                                // Nothing precedes the file's first unit: a flag there is dropped,
                                // not a splice.
                                gap_before: gap_before && au_seq > 0,
                            });
                        }
                    }
                }
                DeviceEvent::Stop => break,
            }
        }
        if let Some(au) = pending_au.take() {
            index_au(&au, &mut au_seq, &mut scratch, &mut failures);
        }
        // A failed finish, flush or sync means a cut-short stream. The sink is flushed here, not on drop
        // (a drop discards a failed flush, and the last rows would vanish with `truncated_streams`
        // empty).
        let mut truncated = Vec::new();
        for (name, res) in [
            (POSES_FILE, finish_rows(poses_encoder, &mut poses_held)),
            (GAZES_FILE, finish_rows(gazes_encoder, &mut gazes_held)),
            (VIDEO_INDEX_FILE, finish_rows(index_encoder, &mut index_held)),
        ] {
            if let Err(e) = res {
                log::warn!("recording: {name} close failed (finish, flush or sync): {e}");
                truncated.push(name.to_string());
            }
        }
        if let Err(e) = video.sync_to_disk() {
            log::warn!("recording: {video_name} sync failed: {e}");
            truncated.push(video_name);
        }
        WriterOutcome { truncated }
    }))
}
