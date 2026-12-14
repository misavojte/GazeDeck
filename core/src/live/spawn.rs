//! spawn: build one device's live flow (projection stage, projection task, scene loop feeding poses and live state).

use super::*;

/// Spawn the video select loop and the dedicated gaze task. `dev_id` and `surfaces` are captured by value: profiles are locked for a session.
pub fn spawn(
    dev_id: u32,
    _device_label: String,
    surfaces: SurfaceSet,
    inputs: LiveInputs,
    projection: Arc<RwLock<ProjectionStage>>,
    sinks: LiveSinks,
) -> LiveHandle {
    let LiveInputs {
        gaze_rx,
        mut video_rx,
        mut device_stop,
    } = inputs;

    let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
    let gaze_counter = Arc::new(AtomicU64::new(0));
    let video_counter = Arc::new(AtomicU64::new(0));
    let video_skip_counter = Arc::new(AtomicU64::new(0));

    // ── Video select loop ──────────────────────────────────────────────
    let live_state_iv = sinks.live_state.clone();
    let projection_iv = projection.clone();
    let evidence_iv = sinks.evidence.clone();
    let metrics_iv = sinks.metrics_tx.clone();
    let video_counter_iv = video_counter.clone();
    let video_skip_counter_iv = video_skip_counter.clone();
    let bins_iv = sinks.bins.clone();
    // Cloned before `ProjectionTask` takes it: pose and gaze `A` rest on the same probe batch.
    let probe_offset_iv = sinks.probe_offset.clone();
    let join_video = tokio::spawn(async move {
        let mut older = Vec::with_capacity(4);
        let mut pose_scratch: BinScratch<PoseBin> = BinScratch::new();
        // Detector-skip accounting: `source_seq` gaps are frames the latest-wins worker superseded; shown to the operator.
        let mut last_source_seq: Option<u64> = None;
        loop {
            tokio::select! {
                _ = &mut stop_rx => {
                    if let Some(tx) = device_stop.take() {
                        let _ = tx.send(());
                    }
                    break;
                }

                Some(video) = video_rx.recv() => {
                    // One message is one frame: a registration per surface, surface 0 first, sharing the frame's timestamp, detections and timing. Empty is skipped.
                    if video.is_empty() {
                        continue;
                    }
                    // Drain to the latest frame for the operator view and verdict; the stage still installs every drained frame oldest first (each carries its own image-motion step and may bracket a sample). Evidence gets a row per received frame so the detection-rate denominator matches device output.
                    older.clear();
                    let mut latest = video;
                    while let Ok(newer) = video_rx.try_recv() {
                        older.push(std::mem::replace(&mut latest, newer));
                    }

                    // Batch receipt instant and wall twin, taken once here: closes the pose's host-side latency chain (`vision::FrameTiming`) and is every row's `wall_ts`.
                    let received_at = std::time::Instant::now();
                    let received_wall = crate::clock::host_wall_s();
                    // Newest probe batch once per batch, as the gaze task: pose `A` is `(arrival + o) - device_ts`, blank past `LIVE_PROBE_MAX_AGE_S`.
                    let probe_offset_s = probe_offset_iv
                        .load()
                        .filter(|r| received_wall - r.host_s <= LIVE_PROBE_MAX_AGE_S)
                        .map(|r| r.offset_s);

                    // Throughput, skip accounting, bins and recording rows in one pass: computing twice would let them disagree.
                    video_counter_iv.fetch_add(1 + older.len() as u64, Ordering::Relaxed);
                    pose_scratch.clear();
                    // Snapshot the evidence slot once per frame batch.
                    let ev_now = evidence_iv.read().clone();
                    let drained = older
                        .iter()
                        .map(|f| (f, true))
                        .chain(std::iter::once((&latest, false)));
                    for (frame, superseded) in drained {
                        // Frame-level facts are the same on every registration; read off the first.
                        let Some(v) = frame.first() else { continue };
                        let segments = pose_segments(v, received_at);
                        // Capture to host arrival of the access unit's last packet; `received_wall - total/1000` is that arrival on the host wall clock, as the gaze task's `A` and `analysis::delivery`.
                        let a_ms = match (segments, probe_offset_s) {
                            (Some(s), Some(o)) => Some(
                                (received_wall - s.total / 1000.0 + o - v.timestamp.secs()) * 1000.0,
                            ),
                            _ => None,
                        };
                        let bin = pose_scratch.bin(bin_key(v.timestamp));
                        bin.observe(v, frame.len());
                        for other in &frame[1..] {
                            bin.note_residual(other.reprojection_error_px);
                        }
                        bin.note_latency(a_ms, segments);
                        if superseded {
                            bin.superseded += 1;
                        }
                        if let Some(seq) = v.source_seq {
                            if let Some(prev) = last_source_seq {
                                let gap = seq.saturating_sub(prev + 1);
                                video_skip_counter_iv.fetch_add(gap, Ordering::Relaxed);
                                bin.skipped += gap;
                            }
                            last_source_seq = Some(seq);
                        }
                        if let Some(ref ev) = ev_now {
                            for r in frame {
                                ev.emit_pose_at(dev_id, received_wall, pose_row_from(r, segments));
                            }
                        }
                    }

                    // One write-lock scope: the update and the limits it was judged against, so the refusal quotes the gate in force (the ceiling this frame's tag count selected, not the weak-fit constant).
                    // Drained frames go in first, in device-time order: image motion is a per-frame step, so a skipped frame loses its step and its pose never enters the ring. Their verdicts are dropped.
                    let mut updates: Vec<(PoseUpdate, f64)> = Vec::with_capacity(latest.len());
                    older.sort_unstable_by(|a, b| {
                        let ts = |f: &[SceneRegistration]| f.first().map_or(f64::NEG_INFINITY, |r| r.timestamp.0);
                        ts(a).total_cmp(&ts(b))
                    });
                    let min_pose_tags = {
                        let mut engine = projection_iv.write();
                        for r in older.iter().flatten() {
                            let _ = engine.update_spatial_truth(r);
                        }
                        for r in &latest {
                            let u = engine.update_spatial_truth(r);
                            let ceiling =
                                crate::projection::reproj_ceiling_px(&engine.config(), r.pose_tag_count);
                            updates.push((u, ceiling));
                        }
                        engine.min_pose_tags()
                    };

                    // The telemetry bin counts a frame once: accepted when any surface was, else
                    // under the first surface's verdict (with one surface, the frame's own).
                    let judged = updates
                        .iter()
                        .position(|(u, _)| u.accepted())
                        .unwrap_or(0);
                    let bin = pose_scratch.bin(bin_key(latest[judged].timestamp));
                    bin.outcome(&updates[judged].0, latest[judged].tracked, latest[judged].forward_blurred);
                    // And each surface under its own verdict, so the operator sees the surface
                    // that is out of view too. Indexed by the registration's surface, not position.
                    for (r, (u, _)) in latest.iter().zip(&updates) {
                        bin.surface_outcome(usize::from(r.surface), u, r.tracked, r.forward_blurred);
                    }
                    {
                        let mut b = bins_iv.lock();
                        for (key, delta) in &pose_scratch.bins {
                            b.merge_pose(*key, delta);
                        }
                    }

                    let any_pose = latest.iter().any(|r| r.rvec.is_some());
                    let any_accepted = updates.iter().any(|(u, _)| u.accepted());
                    let head_seq = latest[0].source_seq;
                    let head_reproj = latest[0].reprojection_error_px;
                    let n_tags = latest[0].detected_tags.len();
                    let (frame_width, frame_height) = (latest[0].width, latest[0].height);
                    let detected_tags = latest[0].detected_tags.clone();
                    // Built outside the lock; the lock only swaps it in.
                    let surfaces: Arc<[SurfaceLiveState]> = latest
                        .iter_mut()
                        .zip(&updates)
                        .map(|(r, (u, max_reproj_err_px))| SurfaceLiveState {
                            distance_mm: r.distance_mm,
                            // A refused pose is not a registered surface: use the positive `accepted()` predicate, never a negative match over refusal variants (that once read a clock-fault `OutOfOrder` as registered).
                            pose_valid: u.accepted(),
                            pose_reject: pose_reject(u, r.detected_tags.len(), *max_reproj_err_px, min_pose_tags),
                            // Provenance, not quality: an estimate is drawn differently so it never reads as a measurement.
                            pose_forward_blur: r.forward_blurred,
                            pose_tracked: r.tracked,
                            reprojection_error_px: r.reprojection_error_px,
                            // Moved, not cloned: evidence and the projection stage have already read this frame.
                            surface_overlay: r.surface_overlay.take(),
                            rvec: r.rvec.map(|v| [v.x, v.y, v.z]),
                        })
                        .collect();
                    {
                        let mut ls = live_state_iv.lock();
                        ls.detected_tags = detected_tags;
                        ls.frame_width = frame_width;
                        ls.frame_height = frame_height;
                        ls.surfaces = surfaces;
                    }

                    if let Some(ref tx) = metrics_iv {
                        let _ = tx.try_send(MetricsEvent::F2PoseEgress {
                            device_id: dev_id,
                            seq: head_seq.unwrap_or(0),
                            t: std::time::Instant::now(),
                            pose_valid: any_pose,
                            pose_accepted: any_accepted,
                            reproj_err_px: head_reproj,
                            n_tags,
                        });
                    }
                }

                else => {
                    // All channels closed: the driver stopped (or never started); fall through to the stop signal.
                    if let Some(tx) = device_stop.take() {
                        let _ = tx.send(());
                    }
                    break;
                }
            }
        }
    });

    // ── Dedicated gaze task (hot path, runs independently from video) ──────
    let gaze_task = ProjectionTask {
        dev_id,
        gaze_rx,
        // Both read off the surface the session started with, so the wait and the gate it derives from cannot disagree.
        projection: projection.clone(),
        live_state: sinks.live_state.clone(),
        surfaces,
        broadcast: sinks.broadcast,
        evidence: sinks.evidence,
        metrics_tx: sinks.metrics_tx,
        counter: gaze_counter.clone(),
        bins: sinks.bins,
        probe_offset: sinks.probe_offset,
    };
    let join_gaze = tokio::spawn(gaze_task.run());

    LiveHandle {
        stop_tx: Some(stop_tx),
        gaze_counter,
        video_counter,
        video_skip_counter,
        join_video,
        join_gaze,
    }
}

/// Why a frame was refused as `surface`'s anchor, in the words the client
/// shows; `None` when it was accepted.
fn pose_reject(
    u: &PoseUpdate,
    tag_count: usize,
    max_reproj_err_px: f64,
    min_pose_tags: usize,
) -> Option<PoseReject> {
    match *u {
        PoseUpdate::Accepted => None,
        PoseUpdate::NoPose => Some(PoseReject::NoPose { tag_count }),
        PoseUpdate::OutOfOrder => Some(PoseReject::OutOfOrder),
        PoseUpdate::HighResidual { reproj_err_px } => {
            Some(PoseReject::HighResidual { reproj_err_px, max_reproj_err_px })
        }
        PoseUpdate::UnderdeterminedFit { pose_tag_count } => {
            Some(PoseReject::UnderdeterminedFit { pose_tag_count, min_pose_tags })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::CalibrationData;
    use crate::device::{DeviceBlueprint, DeviceType};

    fn frame(ts: f64) -> Vec<SceneRegistration> {
        vec![SceneRegistration {
            surface: 0,
            device_id_numeric: 7,
            timestamp: DeviceTime(ts),
            rvec: Some(nalgebra::Vector3::zeros()),
            tvec: Some(nalgebra::Vector3::new(0.0, 0.0, 1000.0)),
            distance_mm: 1000.0,
            width: 0,
            height: 0,
            detected_tags: Arc::from(Vec::<DetectedTag>::new()),
            source_seq: None,
            processing_duration_ms: None,
            reprojection_error_px: Some(0.1),
            pose_tag_count: 4,
            surface_overlay: None,
            timing: None,
            tracked: false,
            image_motion: Some((0.0, 0.0)),
            forward_blurred: false,
        }]
    }

    fn stage() -> Arc<RwLock<ProjectionStage>> {
        let bp = DeviceBlueprint {
            device_type: DeviceType::Neon,
            device_id_numeric: 7,
            device_id_hardware: "TEST".into(),
            name: "test".into(),
            label: "test".into(),
            address: "127.0.0.1".into(),
            port: 0,
            calibration: CalibrationData::identity(),
            configured_gaze_hz: None,
            calibration_miss: None,
            camera_unit_id: None,
            attached_unit_id: None,
        };
        Arc::new(RwLock::new(ProjectionStage::new(&bp).expect("valid calibration")))
    }

    fn sample(ts: f64) -> GazeSample {
        GazeSample {
            lens_refused: false,
            device_id_numeric: 7,
            timestamp: DeviceTime(ts),
            x: 0.0,
            y: 0.0,
            valid: Some(true),
            source_seq: None,
            raw_x_norm: 0.5,
            raw_y_norm: 0.5,
            eye: crate::device::EyeState::default(),
            host_ingress: None,
        }
    }

    fn start(
        projection: &Arc<RwLock<ProjectionStage>>,
        gaze_rx: crate::device::GazeReceiver,
        video_rx: mpsc::Receiver<Vec<SceneRegistration>>,
        bins: Arc<Mutex<SecondBins>>,
    ) -> LiveHandle {
        spawn(
            7,
            "test".into(),
            crate::surface::Surface::default().into(),
            LiveInputs { gaze_rx, video_rx, device_stop: None },
            projection.clone(),
            LiveSinks {
                broadcast: crate::current::current(None),
                metrics_tx: None,
                evidence: crate::current::current(None),
                live_state: Arc::new(Mutex::new(DeviceLiveState::default())),
                bins,
                probe_offset: Default::default(),
            },
        )
    }

    async fn installed(projection: &Arc<RwLock<ProjectionStage>>, ts: f64) {
        let wait = async {
            while projection.read().anchor_device_ts() != Some(DeviceTime(ts)) {
                tokio::task::yield_now().await;
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), wait).await.expect("the batch is installed");
    }

    /// Two frames queued before the loop wakes drain as one batch; both poses reach the ring, so a sample between them is bracketed.
    #[tokio::test]
    async fn every_drained_frame_reaches_the_stage() {
        let projection = stage();
        let (g_tx, g_rx) = crate::device::gaze_queue_with_capacity(1);
        let (v_tx, v_rx) = mpsc::channel(4);
        v_tx.send(frame(1.000)).await.expect("queued");
        v_tx.send(frame(1.033)).await.expect("queued");
        let mut handle = start(&projection, g_rx, v_rx, telemetry_bins());
        installed(&projection, 1.033).await;
        let p = projection.read().project_gaze(&sample(1.016)).expect("bracketed by both drained frames");
        assert_eq!(p.used_pose_device_ts, DeviceTime(1.000));
        assert_eq!(p.interpolated_to_device_ts, Some(DeviceTime(1.033)));
        handle.stop();
        drop(g_tx);
        drop(v_tx);
        handle.join().await;
    }

    /// The strip's anchor age is taken where the stage anchored the sample:
    /// its stamp plus the scene lag, not the raw stamp.
    #[tokio::test]
    async fn the_strip_pose_age_includes_the_scene_lag() {
        let projection = stage();
        projection.read().set_scene_lag_s(0.020);
        let bins = telemetry_bins();
        let (g_tx, g_rx) = crate::device::gaze_queue_with_capacity(16);
        let (v_tx, v_rx) = mpsc::channel(4);
        let mut handle = start(&projection, g_rx, v_rx, bins.clone());
        v_tx.send(frame(10.980)).await.expect("queued");
        installed(&projection, 10.980).await;
        g_tx.push(sample(10.990));
        g_tx.push(sample(10.995));
        let binned = async {
            loop {
                let (g, _) = bins.lock().recent(8);
                if let Some(b) = g.into_iter().find(|b| b.t == 10 && b.projected == 2) {
                    return b;
                }
                tokio::task::yield_now().await;
            }
        };
        let b10 = tokio::time::timeout(std::time::Duration::from_secs(5), binned).await.expect("both samples binned");
        // Anchored at 11.010 and 11.015 against the 10.980 pose: 30 and
        // 35 ms, where the raw stamps would read 10 and 15.
        assert!(b10.pose_age_ms_mean.is_some_and(|v| (v - 32.5).abs() < 0.01), "{:?}", b10.pose_age_ms_mean);
        assert_eq!(b10.pose_age_ms_max.map(|v| (v * 10.0).round() / 10.0), Some(35.0));
        handle.stop();
        drop(g_tx);
        drop(v_tx);
        handle.join().await;
    }
}
