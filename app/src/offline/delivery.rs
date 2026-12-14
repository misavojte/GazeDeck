//! Delivery latency over a finished recording: `compute_delivery`, its status and the detail the client opens.

use std::path::PathBuf;
use serde::Serialize;

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct DeliveryRunSummary {
    /// CLI `analyse` key `csv`.
    #[serde(rename = "csv")]
    pub csv_path: String,
    pub report_path: String,
    pub n_devices: usize,
    pub n_consumers: usize,
    pub n_echoes: usize,
    pub analysis_revision: u32,
    pub build_commit: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct DeliveryStatus {
    pub generated_at: String,
    pub n_devices: usize,
    pub n_consumers: usize,
    pub n_echoes: usize,
    /// This build's latency rules wrote it (revision at least `DELIVERY_REVISION`).
    pub rules_match_current: bool,
    /// Delivery has no settings: rules, and closing since.
    pub current: bool,
    /// `rules`, `closed` when outdated, else empty.
    pub outdated_causes: Vec<super::OutdatedCause>,
    /// `None` in a report without it.
    pub analysis_revision: Option<u32>,
    /// `None` when not recorded.
    pub build_commit: Option<String>,
}

impl DeliveryStatus {
    pub(crate) fn of(dir: &std::path::Path, r: gazedeck_analysis::delivery::DeliveryReport) -> Self {
        let rules_match_current = r.rules_match();
        let mut outdated_causes = super::outdated_cause::outdated_causes(rules_match_current, true);
        if gazedeck_analysis::provenance::closed_since(dir, r.recording_unclosed) {
            outdated_causes.push(super::OutdatedCause::Closed);
        }
        Self {
            n_devices: r.devices.len(),
            n_consumers: r.consumers.len(),
            n_echoes: r.echo_rows_total,
            rules_match_current,
            current: outdated_causes.is_empty(),
            outdated_causes,
            analysis_revision: r.analysis_revision,
            build_commit: r.build_commit,
            generated_at: r.generated_at,
        }
    }
}

/// Write `delivery.csv` + `delivery.report.json` from the session alone (no settings).
///
/// # Errors
///
/// Session unreadable, or the task panicked.
pub(crate) async fn compute_delivery(path: PathBuf) -> Result<DeliveryRunSummary, String> {
    let dir = path.clone();
    let summary = tokio::task::spawn_blocking(move || gazedeck_analysis::delivery::run(&path))
        .await
        .map_err(|e| format!("delivery analysis task panicked: {e}"))?
        .map_err(|e| super::shown_error::shown_error(&dir, &e))?;

    Ok(DeliveryRunSummary {
        csv_path: summary.csv_path.display().to_string(),
        report_path: summary.report_path.display().to_string(),
        n_devices: summary.n_devices,
        n_consumers: summary.n_consumers,
        n_echoes: summary.n_echoes,
        analysis_revision: gazedeck_analysis::provenance::DELIVERY_REVISION,
        build_commit: gazedeck_analysis::provenance::build_commit(),
    })
}

/// Mirrors `analysis::delivery::Percentiles` (nearest-rank) so the IPC shape does not move
/// with analysis internals.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct PercentilesDto {
    pub n: usize,
    pub min: f64,
    /// Arithmetic mean: the only summary of parts that adds up to the sum's. `None` shows a
    /// dash, never a 0.
    pub mean: Option<f64>,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

impl From<&gazedeck_analysis::delivery::Percentiles> for PercentilesDto {
    fn from(p: &gazedeck_analysis::delivery::Percentiles) -> Self {
        // Exhaustive destructure: a new field fails to compile here.
        let gazedeck_analysis::delivery::Percentiles { n, min, mean, p50, p95, p99, max } = p;
        Self { n: *n, min: *min, mean: *mean, p50: *p50, p95: *p95, p99: *p99, max: *max }
    }
}

/// Mirrors `analysis::delivery::PoseDelivery`.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct PoseDeliveryDetail {
    pub rows: usize,
    pub rows_with_latency: usize,
    /// Capture → host arrival of the frame's last RTP packet.
    pub a_ms: Option<PercentilesDto>,
    pub a_negative_rows: usize,
    pub queue_ms: Option<PercentilesDto>,
    pub decode_ms: Option<PercentilesDto>,
    pub mailbox_ms: Option<PercentilesDto>,
    /// AprilTag + PnP, `poses.processing_ms`.
    pub detect_ms: Option<PercentilesDto>,
    pub handoff_ms: Option<PercentilesDto>,
    /// Host arrival to live-flow receipt: sum of the five segments.
    pub total_ms: Option<PercentilesDto>,
}

impl From<&gazedeck_analysis::delivery::PoseDelivery> for PoseDeliveryDetail {
    fn from(p: &gazedeck_analysis::delivery::PoseDelivery) -> Self {
        let gazedeck_analysis::delivery::PoseDelivery {
            rows,
            rows_with_latency,
            a_ms,
            a_negative_rows,
            queue_ms,
            decode_ms,
            mailbox_ms,
            detect_ms,
            handoff_ms,
            total_ms,
        } = p;
        Self {
            rows: *rows,
            rows_with_latency: *rows_with_latency,
            a_ms: a_ms.as_ref().map(PercentilesDto::from),
            a_negative_rows: *a_negative_rows,
            queue_ms: queue_ms.as_ref().map(PercentilesDto::from),
            decode_ms: decode_ms.as_ref().map(PercentilesDto::from),
            mailbox_ms: mailbox_ms.as_ref().map(PercentilesDto::from),
            detect_ms: detect_ms.as_ref().map(PercentilesDto::from),
            handoff_ms: handoff_ms.as_ref().map(PercentilesDto::from),
            total_ms: total_ms.as_ref().map(PercentilesDto::from),
        }
    }
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct DeviceDeliveryDetail {
    pub label: String,
    /// Glasses + phone compute + network, ms.
    pub a_ms: Option<PercentilesDto>,
    /// What `a_ms` rests on: `two_way_probe` (error ~2 ms), `sender_reports` (one-way:
    /// `A` underestimated by transit delay) or `unavailable`.
    pub offset_source: gazedeck_analysis::delivery::OffsetSource,
    /// GazeDeck ingress to emission, ms (Q1).
    pub b_ms: Option<PercentilesDto>,
    /// Pose path: transit plus the five host segments. `None` when the report carries none.
    pub pose: Option<PoseDeliveryDetail>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ConsumerDeliveryDetail {
    pub peer: String,
    /// Emission → echo arrival, host clock both ends.
    pub c_rt_ms: Option<PercentilesDto>,
    /// One-way legs and consumer processing: only from echoes carrying the consumer's times.
    pub c_fwd_ms: Option<PercentilesDto>,
    pub c_back_ms: Option<PercentilesDto>,
    pub d1_ms: Option<PercentilesDto>,
    pub ping_rtt_ms: Option<PercentilesDto>,
    /// `Some(true)`: consumer clock reads as the host's (`ConsumerDelivery::same_clock`).
    pub same_clock: Option<bool>,
}

/// Percentiles per device and consumer from `delivery.report.json`, without offset series or echo rows.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct DeliveryDetail {
    pub generated_at: String,
    pub devices: Vec<DeviceDeliveryDetail>,
    pub consumers: Vec<ConsumerDeliveryDetail>,
    /// Report caveats (missing input, clock step, consumer off the host clock).
    pub flags: Vec<String>,
    /// Provenance of the delivery report (version, build, revision).
    pub gazedeck_version: String,
    pub build_commit: Option<String>,
    pub analysis_revision: Option<u32>,
    pub rules_match_current: bool,
}
