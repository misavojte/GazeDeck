//! What: the delivery latency decomposition (`A`/`B`/`C`/`D1`, both clock offsets) for every gaze sample and every consumer of a finished recording.
//! In: the recording's gaze rows, clock sidecars, footer and consumer echoes.
//! Out: `delivery.csv` (one row per echo) and `delivery.report.json`.
//! Records: nothing new; the report names which offset each device's `A` used.
//!
//! Where the time goes between an eye image and the consumer, per gaze sample and WebSocket consumer. Writes [`DELIVERY_CSV`] and [`DELIVERY_REPORT`] into the session root. Generic: nothing here knows a probe square or a flip.
//!
//! # Segments
//!
//! ```text
//!  eye image     packet arrives   GazeDeck emits    consumer      consumer
//!  captured      at GazeDeck          surface xy    receives      done
//!     |              |               |              |              |
//!   device         host            host          consumer      consumer
//!     |<---- A ----->|<---- B ----->|<--- C_fwd -->|<---- D1 ---->|
//!                                                  return leg C_back → GazeDeck
//! ```
//!
//! * `A` (glasses + phone compute + network): `(wall_ts − latency_ms) + o(t)
//!   − device_ts`, per gaze row, where `o = device clock − host clock`.
//! * `B` (GazeDeck, ingress to emission): `latency_ms`, already logged.
//! * `C_rt` (emission → echo arrival, host clock both ends): every echo.
//! * `C_fwd`, `C_back`, `D1`: echoes that carry the consumer's own receive
//!   and done times, after the consumer↔host offset `o_K` is estimated from
//!   those very rows.
//!
//! # Offsets, and why no clock is trusted across a boundary
//!
//! **Device ↔ host.** Where the footer carries two-way clock-probe batches (Neon Time Echo, G3 `system.time`; one `time_echo` block) they are the offset: error bounded by half the smallest round trip (~2 ms on Wi-Fi), one batch a minute, linearly interpolated, held flat beyond. Otherwise (probe never completed) the Sender Reports do: each SR carries device wall clock `N_i`, GazeDeck records host arrival `a_i` (`clock_pairs`), `a_i − N_i = delay_i − o`, `delay_i ≥ 0`, so per window `o ≈ −min(a_i − N_i)` over every media. That is a lower bound, low by the transit delay, which is no LAN floor: on a Neon gaze RTSP link it measured 17 ms at start and 70 ms four minutes in (Time Echo steady at −115 to −117 ms, video media on the same phone flat), a standing queue a one-way estimator cannot tell from a clock. Read as the offset it moved `A` from 101.5 ms to 52.8 ms at the median and had 257 samples arrive before capture. Both series are kept; `offset_source` says which `A` rests on, and beside Time Echo the SR series is the link diagnostic (its disagreement is that media's transit delay over time).
//!
//! **Consumer ↔ host.** Per echoed packet, forward leg `f = recv_K − wall_ts
//! = c_fwd + o_K` and return leg `r = arr_H − done_K = c_back − o_K`. Per
//! window `o_K = (min f − min r)/2` under symmetric *floors* (weaker than
//! symmetric per-sample delay; on loopback both ≈ 0.1 ms). Then
//! `C_fwd = f − o_K`, `C_back = r + o_K`, `D1 = done_K − recv_K`. A
//! same-machine consumer must show `min r ≥ 0` and `|o_K| < 1 ms`; the
//! report says whether it did.
//!
//! # Not here
//!
//! Device-clock total `T` and browser-plus-monitor `D2` need the scene video and a drawn probe square, measured outside this module. `T = A + B + C + D` is an identity, not a check (the video-stamp error enters both sides), so nothing here sums segments to verify anything.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use gazedeck_core::recording_format::{
    ClockPairRow, ClockProbeRow, ConsumerRow, Enveloped, ConsumerRowKind, CLOCK_PAIRS_FILE, CLOCK_PROBE_FILE, CONSUMER_FILE,
};

use super::recorded_session::{read_jsonl_zst, RecordedSession};
use super::AnalysisError;

mod offset_series;
mod clock_model;
mod report;
mod anchor_delivery;
mod csv;
#[cfg(test)]
pub(crate) mod tests;

use offset_series::*;
use clock_model::*;
pub use offset_series::{OffsetSeries, OffsetWindow, Percentiles};
pub use clock_model::{ClockModel, SameClockCheck};
pub use anchor_delivery::{AnchorDelivery, CauseShare, NoProjection};
pub use report::{
    ConsumerDelivery, Definitions, DeliveryReport, DeviceDelivery, EchoRow, PoseDelivery, TimeEchoCheck, DELIVERY_SCHEMA_VERSION,
};
pub use csv::{render_csv};

pub const DELIVERY_CSV: &str = "delivery.csv";
pub const DELIVERY_REPORT: &str = "delivery.report.json";

/// Window for the device-host offset: holds tens of Sender Reports; crystal drift inside stays well under 1 ms.
pub const OFFSET_WINDOW_S: f64 = 120.0;
/// Window for the consumer-host offset: echoes arrive at 200 Hz, so a minute holds thousands.
pub const CONSUMER_WINDOW_S: f64 = 60.0;
/// Same-machine test: a consumer on the host's clock shows an offset under this.
pub const SAME_CLOCK_MAX_ABS_OFFSET_MS: f64 = 1.0;
/// A Sender-Report series whose median disagreement with Time Echo exceeds this (ms) is flagged: transit delay is then no LAN floor.
pub const SR_LAG_FLAG_MS: f64 = 10.0;
/// A jump between adjacent offset windows past this (seconds) is flagged as a clock step (or, on Sender Reports, a queue swing).
pub const OFFSET_STEP_FLAG_S: f64 = 0.05;
/// Window over the raw probe exchanges (`clock_probe.jsonl.gz`): at two exchanges a second it holds ~20, a real minimum, and a crystal drifts under 0.1 ms across it.
pub const PROBE_WINDOW_S: f64 = 10.0;
/// A fitted rate difference past this is flagged: a phone or recording unit under NTP discipline holds tens of ppm at most (9 ppm measured on a Neon); more is a slewing clock, and the linear model then carries real error.
pub const SKEW_FLAG_PPM: f64 = 100.0;
/// A window leaving the fitted line by more than this (ms) is flagged: a clock step, or a probe window whose every exchange queued.
pub const PROBE_RESIDUAL_FLAG_MS: f64 = 3.0;
/// The one-sided same-clock bound may read this far below zero (ms) before it is flagged: the probe's own error, half a round trip on Wi-Fi.
pub const SAME_CLOCK_TOLERANCE_MS: f64 = 2.0;

const SR_ESTIMATOR: &str = "minimum one-way delay over every media's Sender Reports: −min(host_arrival − sr_device_time) per window; a lower bound, low by the reports' transit delay";
const PROBE_RAW_ESTIMATOR: &str = "two-way clock probe, raw exchanges (clock_probe.jsonl.gz): device − host from the exchange with the smallest round trip per 10 s window, exchanges during which the host wall clock moved refused; linear between windows, held flat beyond them";
const PROBE_BATCH_ESTIMATOR: &str = "two-way clock probe, footer batch summaries (time_echo.samples, a session recorded before the raw sidecar): device − host from each batch's smallest-round-trip exchange; linear between batches, held flat beyond them";

/// Which estimate a device's `offset`, and so its `A`, rests on.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum OffsetSource {
    /// Two-way clock-probe batches from the footer (`time_echo`): Neon Time Echo, G3 `system.time`. Error at most half the smallest round trip.
    TwoWayProbe,
    /// One-way Sender Report arrivals: a lower bound, low by transit delay (17–70 ms, non-stationary on a Neon gaze link), so `A` is underestimated equally.
    #[default]
    SenderReports,
    /// Neither recorded: no `offset`, no `A`.
    Unavailable,
}

impl OffsetSource {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TwoWayProbe => "two_way_probe",
            Self::SenderReports => "sender_reports",
            Self::Unavailable => "unavailable",
        }
    }
}

pub struct DeliveryRunSummary {
    pub csv_path: PathBuf,
    pub report_path: PathBuf,
    pub n_devices: usize,
    pub n_consumers: usize,
    pub n_echoes: usize,
}

pub fn run(dir: &Path) -> Result<DeliveryRunSummary, AnalysisError> {
    let report_path = dir.join(DELIVERY_REPORT);
    // As `analysis::run`: a newer build's report is never replaced, checked before the work and again before the delete.
    super::provenance::refuse_newer(&report_path, DELIVERY_SCHEMA_VERSION)?;
    let session = RecordedSession::open_for_analysis(dir)?;
    let report = DeliveryReport::build(&session)?;
    let csv_path = dir.join(DELIVERY_CSV);
    // Old report gone before the csv, new one last: a killed run reads as missing.
    super::provenance::remove_unless_newer(&report_path, DELIVERY_SCHEMA_VERSION)?;
    gazedeck_core::recording_format::write_atomically(&csv_path, render_csv(&report.echo_rows).as_bytes())
        .map_err(|e| AnalysisError::Io { path: csv_path.clone(), source: e })?;
    report.write(&report_path)?;
    Ok(DeliveryRunSummary {
        n_devices: report.devices.len(),
        n_consumers: report.consumers.len(),
        n_echoes: report.echo_rows.len(),
        csv_path,
        report_path,
    })
}
