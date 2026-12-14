//! The latest-wins detection worker driving `vision::RegistrationStage` on the newest frame only.

use crate::clock::DeviceTime;
use std::sync::Arc;
use tokio::sync::{mpsc, watch};
use crate::telemetry::DeviceTelemetry;
use crate::logging::{DeviceLogFn, emit_device_log};
use crate::decode::GrayFrame;
use crate::vision::SceneRegistration;
use crate::vision::{FrameTiming, RegistrationStage};

/// One decoded frame queued for AprilTag/PnP; cloning is a refcount bump (pixels shared with the preview channel).
#[derive(Clone)]
pub(super) struct DetectionJob {
    pub(super) frame: Arc<GrayFrame>,
    /// Device-clock Unix seconds.
    pub(super) unix_ts: DeviceTime,
    /// Decode-side frame counter; gaps in emitted `source_seq` are frames the detector skipped to stay current.
    pub(super) seq: u64,
    /// Host-monotonic ingress of the access unit's last RTP packet: zero of host-side pose latency (`vision::FrameTiming`).
    pub(super) host_ingress: std::time::Instant,
    /// When the decoder call returned; mailbox wait is measured from here, so no gap goes unaccounted.
    pub(super) decoded_at: std::time::Instant,
    /// `host_ingress` to the decoder call beginning, ms.
    pub(super) queue_ms: f64,
    /// Inside the decoder call(s), ms.
    pub(super) decode_ms: f64,
}

/// Detection worker: always processes the newest decoded frame; frames published meanwhile are superseded (`source_seq` gaps). Exits when the `watch` sender drops.
pub(super) fn spawn_detection_worker(
    mut detect_rx: watch::Receiver<Option<DetectionJob>>,
    mut video_worker: RegistrationStage,
    video_tx: mpsc::Sender<Vec<SceneRegistration>>,
    dev_id: u32,
    multi_thread_runtime: bool,
    log: DeviceLogFn,
    telemetry: Arc<DeviceTelemetry>,
) {
    tokio::spawn(async move {
        // One-shot latch: a deterministic panic would otherwise toast every frame at 30 Hz. Every occurrence is still counted.
        let mut reported_panic = false;
        while detect_rx.changed().await.is_ok() {
            // Before the borrow: this instant ends the mailbox wait and starts detection's segment, so no overlap or gap.
            let picked_up_at = std::time::Instant::now();
            let Some(job) = detect_rx.borrow_and_update().clone() else {
                continue;
            };
            let timing = FrameTiming {
                host_ingress: job.host_ingress,
                queue_ms: job.queue_ms,
                decode_ms: job.decode_ms,
                mailbox_ms: picked_up_at.saturating_duration_since(job.decoded_at).as_secs_f64()
                    * 1000.0,
                picked_up_at,
                // Closed by `process_frame_timed`.
                finished_at: picked_up_at,
            };
            let mut run = || {
                video_worker.process_frame_timed(
                    &job.frame.data,
                    job.frame.width,
                    job.frame.height,
                    job.unix_ts,
                    dev_id,
                    Some(job.seq),
                    Some(timing),
                )
            };
            // AprilTag + PnP is tens of ms of CPU: keep the runtime worker responsive.
            // No supervisor (end of a latest-wins mailbox): a panic here once ended pose production while gaze kept flowing. Survive in place; the next frame is usually fine.
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if multi_thread_runtime {
                    tokio::task::block_in_place(run)
                } else {
                    run()
                }
            }));
            let vp = match outcome {
                Ok(vp) => vp,
                Err(payload) => {
                    telemetry.note_panic();
                    if !reported_panic {
                        reported_panic = true;
                        let detail = payload
                            .downcast_ref::<String>()
                            .cloned()
                            .or_else(|| {
                                payload.downcast_ref::<&'static str>().map(|s| (*s).to_string())
                            })
                            .unwrap_or_else(|| "non-string payload".to_string());
                        emit_device_log(&log, dev_id, "ERROR", &format!(
                            "Surface registration panicked ({detail}). Poses for the affected \
                             frames are lost; detection continues. Further occurrences are \
                             counted in the session footer rather than repeated here."
                        ));
                    }
                    continue;
                }
            };
            // A resolution mismatch is operator-actionable and affects every pose: toast, once per frame-size change.
            if let Some(m) = video_worker.take_calibration_mismatch() {
                let (w, h) = m.stream;
                let (cw, ch) = m.calibrated_for;
                if m.is_uncorrectable() {
                    emit_device_log(&log, dev_id, "ERROR", &format!(
                        "Scene stream is {w}×{h} but the camera calibration is defined for \
                         {cw}×{ch}, and the aspect ratio differs ({:.3} vs {:.3}). No per-axis \
                         scale can correct that, so every surface pose this session records is \
                         unreliable; verify the device's calibration and stream configuration.",
                        m.scale_x, m.scale_y,
                    ));
                } else {
                    emit_device_log(&log, dev_id, "WARN", &format!(
                        "Scene stream is {w}×{h} but the camera calibration is defined for \
                         {cw}×{ch}; scaling intrinsics by {:.4} to match.",
                        m.scale_x,
                    ));
                }
            }
            // A full live loop drops this newest registration (no pose row or live anchor; the frame stays in the recorded video). Counted (`integrity.registration_handoff_drops`); a closed channel is shutdown, not a drop.
            if let Err(mpsc::error::TrySendError::Full(_)) = video_tx.try_send(vp) {
                telemetry.note_registration_handoff_drop();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::CalibrationData;
    use crate::decode::PooledBuffer;
    use crate::surface::Surface;

    fn job(seq: u64) -> DetectionJob {
        let now = std::time::Instant::now();
        DetectionJob {
            frame: Arc::new(GrayFrame { data: PooledBuffer::standalone(vec![128; 64 * 64]), width: 64, height: 64 }),
            unix_ts: DeviceTime(1_700_000_000.0 + seq as f64 / 30.0),
            seq,
            host_ingress: now,
            decoded_at: now,
            queue_ms: 0.0,
            decode_ms: 0.0,
        }
    }

    /// A live loop not draining must not lose registrations uncounted: the worker drops the newest and says so in the footer.
    #[tokio::test]
    async fn a_full_live_loop_counts_the_dropped_registration() {
        let (video_tx, mut video_rx) = mpsc::channel(1);
        let (detect_tx, detect_rx) = watch::channel(None);
        let telemetry = Arc::new(DeviceTelemetry::default());
        let stage = crate::decode::live_registration_stage(
            &CalibrationData::identity(),
            Surface::default().into(),
            crate::vision::DetectionConfig::default(),
        );
        spawn_detection_worker(detect_rx, stage, video_tx, 1, false, Arc::new(|_, _, _, _| {}), telemetry.clone());

        let wait = || tokio::time::sleep(std::time::Duration::from_millis(1));
        detect_tx.send(Some(job(0))).unwrap();
        for _ in 0..5000 {
            if video_rx.len() == 1 {
                break;
            }
            wait().await;
        }
        assert_eq!(video_rx.len(), 1, "the first registration fills the channel");
        detect_tx.send(Some(job(1))).unwrap();
        for _ in 0..5000 {
            if telemetry.registration_handoff_drops() == 1 {
                break;
            }
            wait().await;
        }
        assert_eq!(telemetry.registration_handoff_drops(), 1, "the second is dropped and counted");
        let kept = video_rx.try_recv().expect("the first is kept");
        assert!(!kept.is_empty() && kept.iter().all(|r| r.source_seq == Some(0)));
        assert!(video_rx.try_recv().is_err(), "nothing else was queued");
    }
}
