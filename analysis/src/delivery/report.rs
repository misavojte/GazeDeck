//! `DeliveryReport` and its parts (`DeviceDelivery`, `ConsumerDelivery`, `EchoRow`, `TimeEchoCheck`, `Definitions`), assembled from the recording.

use super::*;
use crate::provenance::{self, DELIVERY_REVISION};
use gazedeck_core::recording_format::FooterFile;

/// The two-way clock-probe batches a device recorded (footer `time_echo`), beside its Sender-Report series where one exists.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TimeEchoCheck {
    /// The probe's protocol and device-stamp resolution as the footer names it.
    #[serde(default)]
    pub method: Option<String>,
    pub batches: usize,
    /// Raw exchanges read from `clock_probe.jsonl.zst` before the guard; zero when none were written (the series then rests on the batch summaries).
    #[serde(default)]
    pub exchanges: usize,
    /// `time_echo - sender_report` per batch, ms: the SR transit delay beyond the true offset, which a one-way estimator reads as clock. A couple of ms when idle; growth is a standing queue on that media's RTSP connection (17 to 62 ms measured on a Neon gaze link). Empty without clock pairs.
    pub disagreement_ms: Vec<f64>,
    pub disagreement_ms_median: Option<f64>,
}

/// The pose path's latency, decomposed: the video-side twin of `a_ms`/`b_ms`.
///
/// Poses bind delivery, not gaze: measured, a pose reaches projection ~54 ms behind capture against gaze's 15 ms, and `max_pose_age = 50 ms` refused 39 % of in-view samples. The five host-side segments say where those ms are; `a_ms` says how much is before GazeDeck.
///
/// Segment means are additive (`queue + decode + mailbox + detect + handoff = total`: one chain of monotonic instants, `vision::FrameTiming`), so the UI can draw one stacked bar. Percentiles are not additive.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct PoseDelivery {
    pub rows: usize,
    /// Rows carrying `latency_ms`; with none the block is zeros with `total_ms: null`.
    pub rows_with_latency: usize,
    /// Capture to host arrival of the access unit's last RTP packet, ms: `(wall_ts - latency_ms/1000) + o(t) - device_ts`, `o` the same device-host estimate gaze `A` rests on, so the two are comparable. Rests on `poses.wall_ts` being the live receipt stamp.
    pub a_ms: Option<Percentiles>,
    /// Rows whose `A` is negative (as `DeviceDelivery::a_negative_rows`).
    pub a_negative_rows: usize,
    pub queue_ms: Option<Percentiles>,
    pub decode_ms: Option<Percentiles>,
    pub mailbox_ms: Option<Percentiles>,
    /// AprilTag + PnP (`poses.processing_ms`): one segment of the total, not a standalone cost.
    pub detect_ms: Option<Percentiles>,
    pub handoff_ms: Option<Percentiles>,
    pub total_ms: Option<Percentiles>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DeviceDelivery {
    pub device_id: u32,
    pub label: String,
    pub gaze_rows: usize,
    pub clock_pairs: usize,
    /// The device-host series `A` rests on: the two-way probe where the footer has batches, else the Sender-Report series, else empty.
    pub offset: OffsetSeries,
    #[serde(default)]
    pub offset_source: OffsetSource,
    /// The Sender-Report series whenever clock pairs exist, used or not: the fallback, and beside Time Echo the link's queueing history (each window's `offset_s` is low by that media's smallest transit delay).
    #[serde(default)]
    pub sender_report_offset: Option<OffsetSeries>,
    pub time_echo: Option<TimeEchoCheck>,
    /// Rate and residuals of the probe series; `None` on a Sender-Report fallback or below three windows.
    #[serde(default)]
    pub probe_model: Option<ClockModel>,
    /// The one-sided check that stamps and probe read one clock; `None` on a Sender-Report fallback or without gaze rows.
    #[serde(default)]
    pub same_clock: Option<SameClockCheck>,
    /// Glasses + phone compute + network, ms, over every gaze row with a latency stamp. On `offset_source == SenderReports` underestimated by the reports' transit delay (see `a_negative_rows`).
    pub a_ms: Option<Percentiles>,
    pub a_rows: usize,
    /// Rows whose `A` is negative (arrived before captured, impossible): each proves the offset low by at least that much. Zero on the two-way probe in every session so far; 257 of 43 132 on the SR estimate of the same recording.
    #[serde(default)]
    pub a_negative_rows: usize,
    /// GazeDeck ingress to emission, ms (Q1), recomputed from every gaze row with `latency_ms`, projected or not. Matches footer `q1_latency_ms` (`recording::DeviceWriter`'s `q1_latencies_ms`).
    pub b_ms: Option<Percentiles>,
    #[serde(default)]
    pub pose: Option<PoseDelivery>,
    /// Anchor ages on the gates' clock and the no-projection split by cause (`None`: not computed).
    #[serde(default)]
    pub anchor: Option<AnchorDelivery>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConsumerDelivery {
    pub peer: String,
    pub echoes: usize,
    pub echoes_with_times: usize,
    pub unmatched_echoes: usize,
    pub c_rt_ms: Option<Percentiles>,
    pub o_k: OffsetSeries,
    pub c_fwd_ms: Option<Percentiles>,
    pub c_back_ms: Option<Percentiles>,
    pub d1_ms: Option<Percentiles>,
    /// `Some(true)` when every window shows `|o_K| < 1 ms` and no return leg is negative: the consumer runs on the host's clock and `o_K` is noise. `None` without timed echoes.
    pub same_clock: Option<bool>,
    pub negative_return_legs: usize,
    pub pongs: usize,
    pub ping_rtt_ms: Option<Percentiles>,
    pub notes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EchoRow {
    pub peer: String,
    pub device_id: Option<u32>,
    pub device_ts: Option<f64>,
    pub emit_wall_s: Option<f64>,
    pub arrival_wall_s: f64,
    pub c_rt_ms: Option<f64>,
    pub recv_ms_k: Option<f64>,
    pub done_ms_k: Option<f64>,
    pub o_k_ms: Option<f64>,
    pub c_fwd_ms: Option<f64>,
    pub c_back_ms: Option<f64>,
    pub d1_ms: Option<f64>,
}

/// The operational definitions, verbatim in the file so it describes itself.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Definitions {
    pub a_ms: String,
    pub b_ms: String,
    #[serde(default)]
    pub pose_ms: String,
    pub c_rt_ms: String,
    pub c_fwd_ms: String,
    pub c_back_ms: String,
    pub d1_ms: String,
    pub offset_device: String,
    pub offset_consumer: String,
    #[serde(default)]
    pub probe_model: String,
    #[serde(default)]
    pub same_clock: String,
    #[serde(default)]
    pub anchor: String,
    pub not_measured_here: String,
}

impl Default for Definitions {
    fn default() -> Self {
        Self {
            a_ms: "glasses + phone compute + network: (wall_ts − latency_ms/1000) + o(t) − device_ts, per gaze row; o = device − host per offset_device, each device's offset_source naming the estimate it rests on".into(),
            b_ms: "GazeDeck ingress → emission (Q1): latency_ms per gaze row".into(),
            pose_ms: "the pose path, per pose row (recording schema 4.2). pose.a_ms: capture → host \
                      arrival of the access unit's last RTP packet, (wall_ts − latency_ms/1000) + o(t) \
                      − device_ts, the same o gaze A uses. pose.total_ms: that arrival → the live flow \
                      receiving the registration, poses.latency_ms, and the sum of five additive \
                      segments: queue_ms (pump queue, batch drain, depacketise; about a frame interval \
                      on an access unit closed by the next frame rather than by the RTP marker, which \
                      footer scene_au_closed_by_next_frame counts), decode_ms (inside the decoder call; \
                      which decoder is footer scene_decoder), mailbox_ms (latest-wins publication → the \
                      detection worker's pick-up), detect_ms (AprilTag + PnP, poses.processing_ms) and \
                      handoff_ms (registration returned → received, incl. the video channel). Means are \
                      additive, percentiles are not. Every received frame has a row, superseded ones \
                      included; a frame dropped at the decode stage's video_tx try_send has none"
                .into(),
            c_rt_ms: "emission → echo arrival, host wall clock both ends, per matched echo".into(),
            c_fwd_ms: "WebSocket transmission incl. consumer event-loop queueing: (recv_K − wall_ts) − o_K".into(),
            c_back_ms: "echo return leg: (arr_H − done_K) + o_K".into(),
            d1_ms: "consumer processing: done_K − recv_K (consumer clock only)".into(),
            offset_device: "device − host, seconds. The two-way clock probe where the footer has batches (time_echo: Neon Time Echo with ms device stamps, G3 system.time with µs ones; time_echo.method names which): offset from the smallest-round-trip exchange per batch, error at most half that round trip (~2 ms), linear between batches. Otherwise Sender Report arrivals: −min(host_arrival − sr_device_time) per window over every media, a lower bound, low by the reports' transit delay, which measured 17–70 ms and non-stationary on a Neon gaze link (2026-09-15), not a LAN floor. Both series are in the report; offset_source says which one A used".into(),
            offset_consumer: "consumer − host, seconds: (min forward − min return)/2 per window from echoes carrying recv/done; symmetric-floor assumption".into(),
            probe_model: "least-squares line through the probe series' windows: skew_ppm = device rate − host rate (positive: device fast), residual_rms/max_ms = distance of the windows from the line. Diagnostic: A interpolates between windows".into(),
            same_clock: "one-sided: with the probe offset in force, no Sender Report may arrive before it was generated and no gaze sample before it was captured, so min(min A, min SR transit) bounds how far the stamping clock can read behind the probe clock; negative past the tolerance means it reads ahead; two clocks, or a wrong probe. The other side needs a host-driven event in the scene video".into(),
            anchor: "per tracker-valid projected gaze row, on the clock the live gates ran on (device_ts + the scene lag in force for the row, from the journal's SceneLagInForce/SceneLagApplied timeline): bracket_span_ms = interpolated_to_device_ts − used_pose_device_ts; hold_age_ms = shifted ts − used_pose_device_ts on a measured plane (negative: a hold on a pose ahead); carry_age_ms and carried_deg where the plane was carried. no_projection splits every gaze row into projected, tracker_invalid and the refusal causes, from gazes.refusal; unattributed = a refused row without one (a writer fault)".into(),
            not_measured_here: "T (gaze → pixel, device clock) and D2 (browser paint + monitor) need the recorded video and a probe. T = A + B + C + D is an identity, not a check.".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DeliveryReport {
    pub schema_version: u32,
    pub generated_at: String,
    pub gazedeck_version: String,
    /// The latency rules that wrote it ([`DELIVERY_REVISION`]); absent: outdated.
    #[serde(default)]
    pub analysis_revision: Option<u32>,
    /// The build's commit ([`provenance::build_commit`]); null when not recorded.
    #[serde(default)]
    pub build_commit: Option<String>,
    #[serde(default)]
    pub recording_format: Option<String>,
    pub session_id: String,
    pub definitions: Definitions,
    pub devices: Vec<DeviceDelivery>,
    pub consumers: Vec<ConsumerDelivery>,
    pub gaze_rows_total: usize,
    pub echo_rows_total: usize,
    /// Plain-language conditions a reader must know before trusting a number (missing inputs, a consumer off the host's clock, offset jumps that look like a clock step).
    pub flags: Vec<String>,
    /// Not written to the JSON (it is the CSV); kept so `run` can write both from one build.
    #[serde(skip)]
    pub echo_rows: Vec<EchoRow>,
    /// No `footer.json` when analysed: outdated once one appears ([`provenance::closed_since`]).
    #[serde(default)]
    pub recording_unclosed: bool,
}

pub(super) struct Emitted {
    pub(super) wall_ts: f64,
}

/// `delivery.report.json`'s shape. Bump on a key rename, removal or meaning change, not on an added key (an older build reads past it): an older build refuses a newer schema (`provenance::read_report`).
pub const DELIVERY_SCHEMA_VERSION: u32 = 1;

impl DeliveryReport {
    /// Whether this report's rules are this build's ([`provenance::rules_current`] against [`DELIVERY_REVISION`]).
    #[must_use]
    pub fn rules_match(&self) -> bool {
        provenance::rules_current(self.analysis_revision, DELIVERY_REVISION)
    }

    pub fn build(session: &RecordedSession) -> Result<Self, AnalysisError> {
        let dir = session.dir();
        let mut flags = Vec::new();

        // Emission facts keyed by (device_id, device_ts bits): the echo carries the packet's f64 unchanged and serde_json round-trips f64 exactly.
        let mut emitted: HashMap<(u32, u64), Emitted> = HashMap::new();
        let mut devices = Vec::with_capacity(session.devices().len());
        let footer = FooterFile::read(dir);
        let mut gaze_rows_total = 0usize;

        for dev in session.devices() {
            gaze_rows_total += dev.gazes().len();
            for g in dev.gazes() {
                emitted.insert(
                    (dev.device_id(), g.row.device_ts.secs().to_bits()),
                    Emitted { wall_ts: g.wall_ts },
                );
            }

            // Sender-Report series from the clock-pair sidecar, built whenever pairs exist (fallback, and beside Time Echo the link diagnostic). The sidecar is always written, so emptiness (every SR refused) is the signal.
            let pairs_path = dir.join("devices").join(dev.directory()).join(CLOCK_PAIRS_FILE);
            let pairs: Vec<ClockPairRow> = if pairs_path.exists() {
                read_jsonl_zst(&pairs_path)?.0
            } else {
                Vec::new()
            };
            let sender_report_offset = (!pairs.is_empty()).then(|| {
                // Every media's reports: each pair is a lower bound, so the minimum over all is tightest; preferring a media can only lose (on a Neon the smaller-delay media changed over a session: gaze led for two minutes, then video by 25 ms).
                let mut points: Vec<(f64, f64)> =
                    pairs.iter().map(|p| (p.host_s, p.host_s - p.device_s)).collect();
                points.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                OffsetSeries::min_delay(&points, OFFSET_WINDOW_S, SR_ESTIMATOR)
            });

            // The offset A rests on: two-way probe (raw sidecar, else footer batches), else Sender Reports, else nothing.
            let footer_probe = footer_time_echo(footer.as_ref(), dev.device_id());
            let probe_path = dir.join("devices").join(dev.directory()).join(CLOCK_PROBE_FILE);
            let probe_rows: Vec<ClockProbeRow> =
                if probe_path.exists() { read_jsonl_zst(&probe_path)?.0 } else { Vec::new() };
            let probe_offset = OffsetSeries::from_probe_rows(&probe_rows, PROBE_WINDOW_S)
                .or_else(|| footer_probe.as_ref().map(|f| OffsetSeries::from_time_echo(&f.batches)));
            let (offset, offset_source) = match (probe_offset, &sender_report_offset) {
                (Some(p), _) => (p, OffsetSource::TwoWayProbe),
                (None, Some(sr)) => (sr.clone(), OffsetSource::SenderReports),
                (None, None) => (OffsetSeries::default(), OffsetSource::Unavailable),
            };
            match offset_source {
                OffsetSource::TwoWayProbe => {}
                OffsetSource::SenderReports => flags.push(format!(
                    "{}: no two-way clock-probe batches recorded (footer time_echo); the device↔host offset is \
                     a lower bound from Sender Report arrivals, low by the reports' transit delay (17–70 ms and \
                     drifting on a Neon gaze link, 2026-09-15); A is underestimated by that much and may wander \
                     with link queueing",
                    dev.label()
                )),
                OffsetSource::Unavailable => flags.push(format!(
                    "{}: no two-way clock-probe batches and no Sender Report clock pairs recorded; the \
                     device↔host offset and A are unavailable",
                    dev.label()
                )),
            }
            if let Some(step) = offset.largest_step_s() {
                if step > OFFSET_STEP_FLAG_S {
                    flags.push(format!(
                        "{}: device↔host offset ({}) jumps by {:.1} ms between windows; a clock step on one side{}",
                        dev.label(),
                        offset_source.as_str(),
                        step * 1000.0,
                        if offset_source == OffsetSource::SenderReports {
                            ", or a queue swing on the Sender Report path"
                        } else {
                            ""
                        }
                    ));
                }
            }

            let probe_model =
                if offset_source == OffsetSource::TwoWayProbe { ClockModel::fit(&offset) } else { None };
            if let Some(m) = &probe_model {
                if m.skew_ppm.abs() > SKEW_FLAG_PPM {
                    flags.push(format!(
                        "{}: the device clock runs {:.0} ppm {} the host's over {:.0} s; a slewing clock on one \
                         side; the offset between probe windows is interpolated and carries that much drift",
                        dev.label(),
                        m.skew_ppm.abs(),
                        if m.skew_ppm > 0.0 { "faster than" } else { "slower than" },
                        m.span_s
                    ));
                }
                if m.residual_max_ms > PROBE_RESIDUAL_FLAG_MS {
                    flags.push(format!(
                        "{}: a probe window sits {:.1} ms off the fitted clock line (rms {:.2} ms over {} windows); \
                         a clock step on one side, or a window whose every exchange queued",
                        dev.label(), m.residual_max_ms, m.residual_rms_ms, m.n
                    ));
                }
            }

            let time_echo = (offset_source == OffsetSource::TwoWayProbe).then(|| {
                let disagreement_ms: Vec<f64> = sender_report_offset.as_ref().map_or_else(Vec::new, |sr| {
                    offset
                        .windows
                        .iter()
                        .filter_map(|w| {
                            let centre = (w.host_s_start + w.host_s_end) / 2.0;
                            sr.at(centre).map(|o| (w.offset_s - o) * 1000.0)
                        })
                        .collect()
                });
                let dis = Percentiles::from_unsorted(disagreement_ms.clone());
                if let Some(dis) = &dis {
                    if dis.p50.abs() > SR_LAG_FLAG_MS {
                        flags.push(format!(
                            "{}: the Sender-Report offset differs from the two-way probe by {:.0}–{:.0} ms over the \
                             session (median {:.0}; probe − Sender Reports); the reports' transit delay, which read \
                             as clock would have moved A by as much; A rests on the probe and is unaffected",
                            dev.label(), dis.min, dis.max, dis.p50
                        ));
                    }
                }
                TimeEchoCheck {
                    method: footer_probe.as_ref().and_then(|f| f.method.clone()),
                    batches: footer_probe.as_ref().map_or(0, |f| f.batches.len()),
                    exchanges: probe_rows.len(),
                    disagreement_ms,
                    disagreement_ms_median: dis.map(|d| d.p50),
                }
            });

            let mut a = Vec::with_capacity(dev.gazes().len());
            let mut b = Vec::with_capacity(dev.gazes().len());
            let mut a_negative_rows = 0usize;
            for g in dev.gazes() {
                if let Some(lat) = g.row.latency_ms {
                    b.push(lat);
                    let arrival = g.wall_ts - lat / 1000.0;
                    if let Some(o) = offset.at(arrival) {
                        let v = (arrival + o - g.row.device_ts.secs()) * 1000.0;
                        if v < 0.0 {
                            a_negative_rows += 1;
                        }
                        a.push(v);
                    }
                }
            }
            let min_a = a.iter().copied().fold(f64::INFINITY, f64::min);
            if a_negative_rows > 0 {
                flags.push(format!(
                    "{}: {} of {} A values are negative (min {:.1} ms); a sample cannot reach the host before it \
                     was captured, so the device↔host offset ({}) is too low by at least {:.1} ms",
                    dev.label(),
                    a_negative_rows,
                    a.len(),
                    min_a,
                    offset_source.as_str(),
                    -min_a
                ));
            }

            // One side of the same-clock question, from the data (`SameClockCheck`).
            let same_clock = (offset_source == OffsetSource::TwoWayProbe && min_a.is_finite()).then(|| {
                let min_transit = pairs
                    .iter()
                    .filter_map(|p| offset.at(p.host_s).map(|o| (p.host_s - p.device_s + o) * 1000.0))
                    .fold(f64::INFINITY, f64::min);
                let min_sender_report_transit_ms = min_transit.is_finite().then_some(min_transit);
                let bound = min_sender_report_transit_ms.map_or(min_a, |t| t.min(min_a));
                if bound < -SAME_CLOCK_TOLERANCE_MS {
                    flags.push(format!(
                        "{}: the clock behind the data stamps reads at least {:.1} ms ahead of the clock the probe \
                         read; not the same clock, or the probe is wrong; A is off by that much until the latency \
                         bench settles which",
                        dev.label(), -bound
                    ));
                }
                SameClockCheck { stamp_clock_behind_probe_at_most_ms: bound, min_a_ms: min_a, min_sender_report_transit_ms }
            });

            // Pose path on the same offset series: gaze A and pose A must share one estimate, or their difference measures the estimator.
            let pose = {
                let rows = dev.poses();
                let n = rows.len();
                let mut pa = Vec::with_capacity(n);
                let (mut q, mut d, mut m, mut det, mut h, mut tot) = (
                    Vec::with_capacity(n),
                    Vec::with_capacity(n),
                    Vec::with_capacity(n),
                    Vec::with_capacity(n),
                    Vec::with_capacity(n),
                    Vec::with_capacity(n),
                );
                let mut with_latency = 0usize;
                let mut pose_a_negative = 0usize;
                for p in rows {
                    let Some(total) = p.row.latency_ms else { continue };
                    with_latency += 1;
                    tot.push(total);
                    // An absent segment is absent, not zero: a pushed zero would break additivity.
                    if let Some(v) = p.row.queue_ms { q.push(v); }
                    if let Some(v) = p.row.decode_ms { d.push(v); }
                    if let Some(v) = p.row.mailbox_ms { m.push(v); }
                    if let Some(v) = p.row.processing_ms { det.push(v); }
                    if let Some(v) = p.row.handoff_ms { h.push(v); }
                    let arrival = p.wall_ts - total / 1000.0;
                    if let Some(o) = offset.at(arrival) {
                        let v = (arrival + o - p.row.device_ts.secs()) * 1000.0;
                        if v < 0.0 {
                            pose_a_negative += 1;
                        }
                        pa.push(v);
                    }
                }
                if n > 0 && with_latency == 0 {
                    flags.push(format!(
                        "{}: no pose row carries a latency stamp, so the pose path's decomposition and its A are unavailable",
                        dev.label()
                    ));
                }
                if pose_a_negative > 0 {
                    let min_pa = pa.iter().copied().fold(f64::INFINITY, f64::min);
                    flags.push(format!(
                        "{}: {} of {} pose A values are negative (min {:.1} ms); a frame cannot reach the host \
                         before it was captured, so the device↔host offset ({}) is too low by at least {:.1} ms",
                        dev.label(),
                        pose_a_negative,
                        pa.len(),
                        min_pa,
                        offset_source.as_str(),
                        -min_pa
                    ));
                }
                PoseDelivery {
                    rows: n,
                    rows_with_latency: with_latency,
                    a_ms: Percentiles::from_unsorted(pa),
                    a_negative_rows: pose_a_negative,
                    queue_ms: Percentiles::from_unsorted(q),
                    decode_ms: Percentiles::from_unsorted(d),
                    mailbox_ms: Percentiles::from_unsorted(m),
                    detect_ms: Percentiles::from_unsorted(det),
                    handoff_ms: Percentiles::from_unsorted(h),
                    total_ms: Percentiles::from_unsorted(tot),
                }
            };

            devices.push(DeviceDelivery {
                device_id: dev.device_id(),
                label: dev.label().to_string(),
                gaze_rows: dev.gazes().len(),
                clock_pairs: pairs.len(),
                offset,
                offset_source,
                sender_report_offset,
                time_echo,
                probe_model,
                same_clock,
                a_rows: a.len(),
                a_negative_rows,
                a_ms: Percentiles::from_unsorted(a),
                b_ms: Percentiles::from_unsorted(b),
                pose: Some(pose),
                anchor: Some(AnchorDelivery::build(dev.device_id(), dev.gazes(), session.journal())),
            });
        }

        let consumer_path = dir.join(CONSUMER_FILE);
        let rows: Vec<Enveloped<ConsumerRow>> = if consumer_path.exists() {
            read_jsonl_zst(&consumer_path)?.0
        } else {
            Vec::new()
        };
        if !rows.iter().any(|r| r.row.kind == ConsumerRowKind::Echo) {
            flags.push("no consumer echoed any packet; C and D1 are unavailable".to_string());
        }
        let mut by_peer: HashMap<String, Vec<&Enveloped<ConsumerRow>>> = HashMap::new();
        for r in &rows {
            by_peer.entry(r.row.peer.to_string()).or_default().push(r);
        }
        let mut peers: Vec<String> = by_peer.keys().cloned().collect();
        peers.sort();

        let mut consumers = Vec::with_capacity(peers.len());
        let mut echo_rows: Vec<EchoRow> = Vec::new();
        for peer in peers {
            let rows = &by_peer[&peer];
            let mut echoes = 0usize;
            let mut with_times = 0usize;
            let mut unmatched = 0usize;
            let mut c_rt = Vec::new();
            let mut fwd_pts: Vec<(f64, f64)> = Vec::new();
            let mut back_pts: Vec<(f64, f64)> = Vec::new();
            let mut timed: Vec<(usize, f64, f64)> = Vec::new(); // (echo_rows index, f, r)
            let mut pong_rtt = Vec::new();
            let mut notes = 0usize;

            for r in rows {
                match r.row.kind {
                    ConsumerRowKind::Echo => {
                        echoes += 1;
                        let key = match (r.row.device_id, r.row.device_ts) {
                            (Some(id), Some(ts)) => Some((id, ts.to_bits())),
                            _ => None,
                        };
                        let em = key.and_then(|k| emitted.get(&k));
                        if em.is_none() {
                            unmatched += 1;
                        }
                        let c_rt_ms = em.map(|e| (r.wall_ts - e.wall_ts) * 1000.0);
                        if let Some(v) = c_rt_ms {
                            c_rt.push(v);
                        }
                        let mut row = EchoRow {
                            peer: peer.clone(),
                            device_id: r.row.device_id,
                            device_ts: r.row.device_ts,
                            emit_wall_s: em.map(|e| e.wall_ts),
                            arrival_wall_s: r.wall_ts,
                            c_rt_ms,
                            recv_ms_k: r.row.recv_ms_k,
                            done_ms_k: r.row.done_ms_k,
                            o_k_ms: None,
                            c_fwd_ms: None,
                            c_back_ms: None,
                            d1_ms: None,
                        };
                        if let (Some(recv), Some(done), Some(e)) = (r.row.recv_ms_k, r.row.done_ms_k, em) {
                            with_times += 1;
                            let f = recv / 1000.0 - e.wall_ts;
                            let rr = r.wall_ts - done / 1000.0;
                            fwd_pts.push((r.wall_ts, f));
                            back_pts.push((r.wall_ts, rr));
                            row.d1_ms = Some(done - recv);
                            timed.push((echo_rows.len(), f, rr));
                        }
                        echo_rows.push(row);
                    }
                    ConsumerRowKind::Pong => {
                        if let Some(v) = r.row.rtt_ms {
                            pong_rtt.push(v);
                        }
                    }
                    ConsumerRowKind::Note => notes += 1,
                }
            }

            // Points arrive in order (the writer stamps in arrival order); sorted defensively, the estimator needs it.
            fwd_pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            back_pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            let o_k = OffsetSeries::two_way(&fwd_pts, &back_pts, CONSUMER_WINDOW_S);

            let mut c_fwd = Vec::new();
            let mut c_back = Vec::new();
            let mut d1 = Vec::new();
            let mut negative_return_legs = 0usize;
            for (idx, f, rr) in timed {
                let row = &mut echo_rows[idx];
                if let Some(o) = o_k.at(row.arrival_wall_s) {
                    let cf = (f - o) * 1000.0;
                    let cb = (rr + o) * 1000.0;
                    row.o_k_ms = Some(o * 1000.0);
                    row.c_fwd_ms = Some(cf);
                    row.c_back_ms = Some(cb);
                    c_fwd.push(cf);
                    c_back.push(cb);
                    if cb < 0.0 {
                        negative_return_legs += 1;
                    }
                }
                if let Some(v) = row.d1_ms {
                    d1.push(v);
                }
            }
            let same_clock = if o_k.windows.is_empty() {
                None
            } else {
                Some(
                    o_k.windows.iter().all(|w| w.offset_s.abs() * 1000.0 < SAME_CLOCK_MAX_ABS_OFFSET_MS)
                        && negative_return_legs == 0,
                )
            };
            if same_clock == Some(false) {
                flags.push(format!(
                    "{peer}: consumer clock differs from the host's (o_K up to {:.1} ms); C_fwd/C_back rest on the symmetric-floor assumption",
                    o_k.windows.iter().map(|w| w.offset_s.abs() * 1000.0).fold(0.0, f64::max)
                ));
            }
            if unmatched > 0 {
                flags.push(format!("{peer}: {unmatched} echo(es) matched no recorded gaze row"));
            }

            consumers.push(ConsumerDelivery {
                peer,
                echoes,
                echoes_with_times: with_times,
                unmatched_echoes: unmatched,
                c_rt_ms: Percentiles::from_unsorted(c_rt),
                o_k,
                c_fwd_ms: Percentiles::from_unsorted(c_fwd),
                c_back_ms: Percentiles::from_unsorted(c_back),
                d1_ms: Percentiles::from_unsorted(d1),
                same_clock,
                negative_return_legs,
                pongs: pong_rtt.len(),
                ping_rtt_ms: Percentiles::from_unsorted(pong_rtt),
                notes,
            });
        }

        Ok(Self {
            schema_version: DELIVERY_SCHEMA_VERSION,
            generated_at: chrono::Local::now().to_rfc3339(),
            gazedeck_version: env!("CARGO_PKG_VERSION").to_string(),
            analysis_revision: Some(DELIVERY_REVISION),
            build_commit: provenance::build_commit().map(str::to_string),
            recording_format: Some(gazedeck_core::recording_format::FORMAT_VERSION.to_string()),
            session_id: session.manifest().session_id.clone(),
            definitions: Definitions::default(),
            devices,
            consumers,
            gaze_rows_total,
            echo_rows_total: rows.iter().filter(|r| r.row.kind == ConsumerRowKind::Echo).count(),
            flags,
            echo_rows,
            recording_unclosed: !session.closed(),
        })
    }

    pub fn write(&self, path: &Path) -> Result<(), AnalysisError> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| AnalysisError::Json { path: path.to_path_buf(), source: e })?;
        gazedeck_core::recording_format::write_atomically(path, json.as_bytes())
            .map_err(|e| AnalysisError::Io { path: path.to_path_buf(), source: e })
    }

    /// Read [`DELIVERY_REPORT`] from a session directory, if present. `echo_rows` is `#[serde(skip)]` and comes back empty; `echo_rows_total` is the count, the rows are `delivery.csv`.
    pub fn read(dir: &Path) -> Result<Option<Self>, AnalysisError> {
        provenance::read_report(&dir.join(DELIVERY_REPORT), DELIVERY_SCHEMA_VERSION)
    }
}

/// The two-way clock-probe batches for `device_id` from the footer's `time_echo` block; `None` when absent or empty. A batch needs its completion time and min-RTT offset; round trip, count and `method` are provenance.
pub(super) fn footer_time_echo(footer: Option<&FooterFile>, device_id: u32) -> Option<FooterProbe> {
    let echo = footer?.time_echo(device_id)?;
    let batches: Vec<TimeEchoBatch> = echo
        .samples
        .iter()
        .filter_map(|s| {
            Some(TimeEchoBatch {
                host_s: s.host_s?,
                offset_ms_min_rtt: s.offset_ms_min_rtt?,
                rtt_ms_min: s.rtt_ms_min.unwrap_or(0.0),
                #[allow(clippy::cast_possible_truncation)]
                n: s.n.unwrap_or(0) as usize,
            })
        })
        .filter(|b| b.host_s.is_finite() && b.offset_ms_min_rtt.is_finite())
        .collect();
    (!batches.is_empty()).then_some(FooterProbe { method: echo.method, batches })
}
