//! `PoseLatencySample` and the footer's `pose_latency_ms` block: the pose path's host-side latency
//! per segment.
//! Twin of the gaze `q1_latencies_ms` accumulator in
//! [`DeviceWriter`](super::device_writer::DeviceWriter) (here because
//! `code_layout::mod_rs_is_a_table_of_contents` bars it from `mod.rs`).
//! Host-only: the transit segment needs the probe offset the writer lacks; it is
//! `delivery.report.json` `devices[].pose.a_ms`.

use serde_json::Value;

use super::footer::percentile;
use super::manifest::POSE_LATENCY_SEGMENT;

/// One frame's host-side latency: five additive segments and their total, all ms. `total` is
/// measured end to end, not the sum: the footer's percentiles of the two agreeing checks the chain
/// has no gap (`vision::FrameTiming`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PoseLatencySample {
    pub total: f64,
    pub queue: f64,
    pub decode: f64,
    pub mailbox: f64,
    /// AprilTag + PnP: `poses.processing_ms`.
    pub detect: f64,
    pub handoff: f64,
}

/// Samples reserved per device: 30 Hz for one hour, 5.2 MB. As
/// [`Q1_RESERVE_SAMPLES`](super::device_writer::Q1_RESERVE_SAMPLES): a growing `Vec` would put its
/// realloc memcpy on the path it records.
pub(super) const POSE_RESERVE_SAMPLES: usize = 30 * 3600;

/// `cap` reserved and pages resident, twin of [`prefaulted`](super::device_writer::prefaulted).
/// `NAN` not zero so the fill cannot become `alloc_zeroed` (lazy pages).
pub(super) fn prefaulted_poses(cap: usize) -> Vec<PoseLatencySample> {
    let nan = PoseLatencySample {
        total: f64::NAN,
        queue: f64::NAN,
        decode: f64::NAN,
        mailbox: f64::NAN,
        detect: f64::NAN,
        handoff: f64::NAN,
    };
    let mut v = vec![nan; cap];
    std::hint::black_box(v.as_ptr());
    v.clear();
    v
}

/// Per-device `pose_latency_ms` block: p50/p95/p99 of total and each segment over every frame with
/// a timing chain. Sorts in place, one scratch vector (stop-time cost).
pub(super) fn pose_latency_block(samples: &mut [PoseLatencySample]) -> Value {
    let mut scratch: Vec<f64> = Vec::with_capacity(samples.len());
    let mut stat = |pick: fn(&PoseLatencySample) -> f64| -> Value {
        scratch.clear();
        scratch.extend(samples.iter().map(pick));
        scratch.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        serde_json::json!({
            "p50_ms": percentile(&scratch, 0.50),
            "p95_ms": percentile(&scratch, 0.95),
            "p99_ms": percentile(&scratch, 0.99),
        })
    };
    serde_json::json!({
        "segment": POSE_LATENCY_SEGMENT,
        "n": samples.len(),
        "total": stat(|s| s.total),
        "queue": stat(|s| s.queue),
        "decode": stat(|s| s.decode),
        "mailbox": stat(|s| s.mailbox),
        "detect": stat(|s| s.detect),
        "handoff": stat(|s| s.handoff),
    })
}
