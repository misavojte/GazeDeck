//! Side-channel [`MetricsEvent`]s on a dedicated `mpsc` (`metrics_tx: None` in production, zero cost); Tier-1 runs join `F1Ingress` to `F2GazeEgress` on `(device_id, seq)`.
//! `Instant` is for latency only, never cross-stream alignment.

use std::time::Instant;

/// Sensor stream behind an [`MetricsEvent::F1Ingress`]. No `Imu`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Gaze,
    Video,
}

#[derive(Debug, Clone)]
pub enum MetricsEvent {
    /// Sample / frame arrived at F1 (synthetic driver tap). Not emitted for real devices.
    F1Ingress {
        device_id: u32,
        stream: Stream,
        seq: u64,
        t: Instant,
    },
    /// Gaze sample left F2 (`ProjectionStage::project_gaze` returned). `ok = false`:
    /// no projection emitted; the seq is still recorded so analysis can flag drops.
    F2GazeEgress {
        device_id: u32,
        seq: u64,
        t: Instant,
        x_mm: f64,
        y_mm: f64,
        ok: bool,
    },
    /// A scene frame finished `AprilTag` + `PnP` and updated the projection stage.
    F2PoseEgress {
        device_id: u32,
        seq: u64,
        t: Instant,
        /// `PnP` produced a pose for this frame.
        pose_valid: bool,
        /// The pose became the projection anchor. `pose_valid && !pose_accepted`:
        /// the residual gate ([`crate::projection::MAX_REPROJ_ERROR_PX`]) rejected it.
        pose_accepted: bool,
        reproj_err_px: Option<f64>,
        n_tags: usize,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    #[tokio::test]
    async fn round_trip_through_channel() {
        let (tx, mut rx) = mpsc::channel(16);
        let t0 = Instant::now();
        tx.send(MetricsEvent::F1Ingress {
            device_id: 1,
            stream: Stream::Gaze,
            seq: 42,
            t: t0,
        })
        .await
        .unwrap();
        let got = rx.recv().await.unwrap();
        match got {
            MetricsEvent::F1Ingress { device_id, stream, seq, t } => {
                assert_eq!(device_id, 1);
                assert_eq!(stream, Stream::Gaze);
                assert_eq!(seq, 42);
                assert_eq!(t, t0);
            }
            _ => panic!("wrong variant"),
        }
    }
}
