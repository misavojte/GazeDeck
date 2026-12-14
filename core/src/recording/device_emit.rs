//! `DeviceWriter::emit_*`: per-sample half on live tasks; hands rows to the writer thread by
//! `try_send`, never I/O.

use super::*;

impl DeviceWriter {
    /// Once per device per session (see [`DeviceWriter::overflow_reported`]).
    pub(super) fn report_overflow_once<T: std::fmt::Debug>(&self, kind: &str, e: &T) {
        if !self.overflow_reported.swap(true, Ordering::Relaxed) {
            log::warn!(
                "recording: {kind} dropped; the writer channel is full, so the disk is not \
                 keeping up with the stream. Further drops are counted, not logged; the \
                 total is `integrity.channel_overflow_drops` in footer.json. ({e:?})"
            );
            // Onset is operator-actionable (free the disk): also the device toast (channel 2),
            // one-shot on this device's log handle.
            crate::logging::emit_device_log(
                &self.log,
                self.device_id,
                "WARN",
                &format!(
                    "{}: the disk is not keeping up, recorded rows will have gaps. Free disk space or stop the session.",
                    self.label
                ),
            );
        }
    }

    /// `emit_pose` with the live flow's receipt `wall_ts`. See
    /// [`Recording::emit_pose_at`](super::Recording::emit_pose_at).
    pub(super) fn emit_pose_at(&self, row: PoseRow, wall_ts: f64) {
        let seq = self.pose_seq.fetch_add(1, Ordering::Relaxed);
        // Latency accumulator for footer `pose_latency_ms`: a synthetic or re-fed frame without a
        // timing chain adds nothing, not a zero.
        if let Some(c) = self.surface_frames.get(usize::from(row.surface)) {
            c.fetch_add(1, Ordering::Relaxed);
            if row.rvec.is_some() {
                self.surface_solved[usize::from(row.surface)].fetch_add(1, Ordering::Relaxed);
            }
        }
        // Once per frame: every surface row shares the timing chain.
        if let (Some(total), 0) = (row.latency_ms, row.surface) {
            self.pose_latencies.lock().push(PoseLatencySample {
                total,
                queue: row.queue_ms.unwrap_or(0.0),
                decode: row.decode_ms.unwrap_or(0.0),
                mailbox: row.mailbox_ms.unwrap_or(0.0),
                detect: row.processing_ms.unwrap_or(0.0),
                handoff: row.handoff_ms.unwrap_or(0.0),
            });
        }
        if let Some(buf) = self.validation_capture.lock().as_mut().filter(|_| row.surface == self.validation_surface) {
            if !buf.truncated {
                if buf.poses.len() < MAX_CAPTURE_POSE_ROWS {
                    buf.poses.push(row.clone());
                } else {
                    buf.truncated = true;
                }
            }
        }
        if let Err(e) = self.sender.try_send(DeviceEvent::Pose(seq, wall_ts, row)) {
            self.dropped_count.fetch_add(1, Ordering::Relaxed);
            self.report_overflow_once("Pose", &e);
        }
    }

    pub(super) fn emit_gaze(&self, row: GazeRow) {
        self.emit_gaze_at(row, wall_now(), None);
    }

    /// `emit_gaze` with `wall_ts` stamped once by the gaze task at emission, before the broadcast
    /// fan-out, so no consumer gets a packet before its recorded emission time (stamping here put
    /// two mutex acquisitions between socket write and stamp).
    pub(super) fn emit_gaze_at(&self, row: GazeRow, wall_ts: f64, on_validation: Option<GazeRow>) {
        // NOTE: `row.source_seq` is the engine's per-device gaze counter (`GazeStage::seq`),
        // assigned before the gaze queue, and must survive to disk; the envelope `seq` is
        // recording-local. A gap proves GazeDeck dropped samples (`integrity.gaze_queue_drops` or
        // `pump_shed_packets`); device-side loss is a `device_ts` gap with contiguous `source_seq`.
        // Never overwrite it.
        let seq = self.gaze_seq.fetch_add(1, Ordering::Relaxed);

        // Q3 exclusive classification + Q1 accumulation (see field docs).
        match row.valid {
            Some(false) => { self.n_gaze_invalid.fetch_add(1, Ordering::Relaxed); }
            None => { self.n_gaze_validity_unknown.fetch_add(1, Ordering::Relaxed); }
            Some(true) => {}
        }
        if row.valid != Some(false) {
            if row.dropped_by_freshness {
                self.n_dropped_freshness.fetch_add(1, Ordering::Relaxed);
            } else if row.used_pose_device_ts.is_none() {
                self.n_registration_failed.fetch_add(1, Ordering::Relaxed);
            }
        }
        if let Some(lat) = row.latency_ms {
            self.q1_latencies_ms.lock().push(lat);
        }
        if row.interpolated_to_device_ts.is_some() {
            self.n_interpolated_anchor.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(c) = row.surface.and_then(|s| self.surface_gazes.get(usize::from(s))) {
            c.fetch_add(1, Ordering::Relaxed);
        }

        if let Some(buf) = self.validation_capture.lock().as_mut() {
            if !buf.truncated {
                if buf.gazes.len() < MAX_CAPTURE_GAZE_ROWS {
                    // The episode scores the validation surface only. A sample ranked onto another
                    // surface is captured as projected onto the validation surface
                    // (`on_validation`): past an edge it still looks at a nearby target, and
                    // dropping it would bias accuracy low. Only if that surface could not answer is
                    // it captured unprojected (its registration loss).
                    let captured = match on_validation {
                        Some(v) => v,
                        None if row.surface.is_some_and(|s| s != self.validation_surface) => {
                            let mut c = row.clone();
                            c.surface = None;
                            c.x_mm = None;
                            c.y_mm = None;
                            c.x_norm = None;
                            c.y_norm = None;
                            c.used_pose_device_ts = None;
                            c.interpolated_to_device_ts = None;
                            c.carried_deg = None;
                            c
                        }
                        None => row.clone(),
                    };
                    buf.gazes.push(captured);
                } else {
                    buf.truncated = true;
                }
            }
        }
        if let Err(e) = self.sender.try_send(DeviceEvent::Gaze(seq, wall_ts, row)) {
            self.dropped_count.fetch_add(1, Ordering::Relaxed);
            self.report_overflow_once("Gaze", &e);
        }
    }

    pub(super) fn emit_video(&self, nal: bytes::Bytes, unix_ts: Option<DeviceTime>, gap_before_upstream: bool) {
        // Carry the splice marker in-band on the first surviving NAL, so the index says which
        // access unit the recording resumes at. `gap_before_upstream` folds in any first-hop splice
        // (full `raw_tx`, network loss, pump shed, reconnect).
        let gap_before =
            self.video_gap_pending.swap(false, Ordering::Relaxed) || gap_before_upstream;
        if let Err(e) = self.sender.try_send(DeviceEvent::Video(nal, unix_ts, gap_before)) {
            self.dropped_count.fetch_add(1, Ordering::Relaxed);
            self.video_gap_pending.store(true, Ordering::Relaxed);
            self.report_overflow_once("Video", &e);
        }
    }
}
