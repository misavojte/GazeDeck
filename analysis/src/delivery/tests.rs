use gazedeck_core::clock::DeviceTime;
use super::*;
use super::csv::CSV_HEADER;
use synthetic_session::SyntheticSession;

#[path = "synthetic_session_tests.rs"]
pub(crate) mod synthetic_session;
use std::fs::File;
use std::io::Write as _;

use serde::Serialize;

use gazedeck_core::recording_format::GazeRow;

pub(super) fn noise(i: usize, salt: f64, scale: f64) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let x = ((i as f64 * 12.9898 + salt) * 43758.5453).sin().abs().fract();
    x * scale
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len().div_ceil(2) - 1]
}


pub(super) fn write_zst<T: Serialize>(path: &Path, rows: &[T]) {
    let mut enc = zstd::stream::write::Encoder::new(File::create(path).unwrap(), 3).unwrap();
    for r in rows {
        writeln!(enc, "{}", serde_json::to_string(r).unwrap()).unwrap();
    }
    enc.finish().unwrap();
}

pub(super) fn write_enveloped<T: Serialize>(path: &Path, rows: &[(f64, T)]) {
    let mut enc = zstd::stream::write::Encoder::new(File::create(path).unwrap(), 3).unwrap();
    for (i, (wall_ts, row)) in rows.iter().enumerate() {
        let env = Enveloped { seq: i as u64, wall_ts: *wall_ts, row };
        writeln!(enc, "{}", serde_json::to_string(&env).unwrap()).unwrap();
    }
    enc.finish().unwrap();
}

/// The device-host estimator recovers a planted offset to within the delay floor, from below (the bias the report states).
#[test]
fn min_delay_windows_recover_the_planted_offset_from_below() {
    let o = 0.0123; // device − host, seconds
    let floor = 0.001;
    let points: Vec<(f64, f64)> = (0..600)
        .map(|i| {
            #[allow(clippy::cast_precision_loss)]
            let device_s = 1_772_000_000.0 + i as f64;
            let host_s = device_s - o + floor + noise(i, 1.0, 0.004);
            (host_s, host_s - device_s)
        })
        .collect();
    let series = OffsetSeries::min_delay(&points, OFFSET_WINDOW_S, "test");
    assert_eq!(series.windows.len(), 5);
    for w in &series.windows {
        assert!(w.offset_s <= o + 1e-9, "estimate sits below the true offset");
        assert!(o - w.offset_s <= floor + 0.0002, "…by at most the floor plus the smallest jitter: {}", o - w.offset_s);
        assert!(w.spread_s > 0.003, "jitter is reported as spread");
    }
    assert!(series.largest_step_s().unwrap() < 0.0005);
    assert!((series.at(1_772_000_300.0).unwrap() - (o - floor)).abs() < 0.0003);
}

/// The two-way estimator recovers the consumer offset exactly when the two floors are equal, to half their difference otherwise.
#[test]
fn two_way_windows_recover_the_consumer_offset() {
    let o_k = 0.250;
    let (floor_f, floor_b) = (0.0003, 0.0002);
    let mut fwd = Vec::new();
    let mut back = Vec::new();
    for i in 0..6000 {
        #[allow(clippy::cast_precision_loss)]
        let arr = 1_772_000_000.0 + i as f64 * 0.005;
        fwd.push((arr, o_k + floor_f + noise(i, 2.0, 0.0005)));
        back.push((arr, floor_b + noise(i, 3.0, 0.0004) - o_k));
    }
    let series = OffsetSeries::two_way(&fwd, &back, CONSUMER_WINDOW_S);
    assert_eq!(series.windows.len(), 1);
    let w = &series.windows[0];
    let expected_bias = (floor_f - floor_b) / 2.0;
    assert!((w.offset_s - o_k - expected_bias).abs() < 0.00005, "o_K {} vs {}", w.offset_s, o_k);
    assert!((w.spread_s - (floor_f + floor_b)).abs() < 0.0002, "spread is the round trip at its best");
}

/// `b_ms` (Q1, recomputed offline) counts a registration-failed row's latency too, as `recording::DeviceWriter::q1_latencies_ms` does; the recomputation must not filter on `used_pose_device_ts`.
#[test]
fn b_ms_counts_a_registration_failed_rows_latency_too() {
    let base = std::env::temp_dir().join(format!("gazedeck-delivery-b-unprojected-{}", uuid::Uuid::new_v4()));
    let dev_dir = base.join("devices").join("dev1");
    std::fs::create_dir_all(&dev_dir).unwrap();
    std::fs::write(
        base.join("manifest.json"),
        format!(r#"{{"session_id":"s","schema_version":"{v}","devices":[{{"device_id":1,"label":"D","directory":"dev1"}}]}}"#, v = gazedeck_core::recording_format::FORMAT_VERSION),
    )
    .unwrap();

    let projected = GazeRow {
        surface: None,
        surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(1_772_000_000.0),
        x_px: 0.0, y_px: 0.0, valid: Some(true), source_seq: None,
        raw_x_norm: 0.5, raw_y_norm: 0.5,
        eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: Some(DeviceTime(1_772_000_000.0 - 0.01)),
        interpolated_to_device_ts: None,
        x_norm: Some(0.5), y_norm: Some(0.5), x_mm: Some(1.0), y_mm: Some(1.0),
        dropped_by_freshness: false, refusal: None,
        carried_deg: None,
        latency_ms: Some(2.0),
    };
    // Registration failure: no pose, but the pipeline still stamped its F1-to-emission latency.
    let unprojected = GazeRow {
        surface: None,
        surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(1_772_000_000.1),
        x_px: 0.0, y_px: 0.0, valid: Some(true), source_seq: None,
        raw_x_norm: 0.5, raw_y_norm: 0.5,
        eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: None,
        interpolated_to_device_ts: None,
        x_norm: None, y_norm: None, x_mm: None, y_mm: None,
        dropped_by_freshness: false, refusal: None,
        carried_deg: None,
        latency_ms: Some(8.0),
    };
    write_enveloped(
        &dev_dir.join(gazedeck_core::recording_format::GAZES_FILE),
        &[(1_772_000_000.5, projected), (1_772_000_000.6, unprojected)],
    );
    write_enveloped::<gazedeck_core::recording_format::PoseRow>(&dev_dir.join(gazedeck_core::recording_format::POSES_FILE), &[]);

    let summary = run(&base).unwrap();
    let report: DeliveryReport =
        serde_json::from_str(&std::fs::read_to_string(&summary.report_path).unwrap()).unwrap();
    let b = report.devices[0].b_ms.as_ref().unwrap();
    assert_eq!(b.n, 2, "both the projected and the registration-failed row's latency count toward B/Q1");
    assert!((b.max - 8.0).abs() < 1e-9, "the unprojected row's own latency must be in the sample");

    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn percentiles_are_nearest_rank() {
    let p = Percentiles::from_unsorted((1..=100).map(f64::from).collect()).unwrap();
    assert_eq!((p.n, p.min, p.p50, p.p95, p.p99, p.max), (100, 1.0, 50.0, 95.0, 99.0, 100.0));
    assert!(Percentiles::from_unsorted(vec![f64::NAN]).is_none());
}

/// A report without a `mean` key reads it as absent, not 0, so the GUI shows a dash and draws no bar.
#[test]
fn a_report_without_means_reads_them_as_absent() {
    let old: Percentiles =
        serde_json::from_str(r#"{"n":3,"min":1.0,"p50":2.0,"p95":3.0,"p99":3.0,"max":3.0}"#).unwrap();
    assert_eq!(old.mean, None);
    assert_eq!(old.p50, 2.0);
    let new = Percentiles::from_unsorted(vec![1.0, 2.0, 3.0]).unwrap();
    assert_eq!(new.mean, Some(2.0));
    let json = serde_json::to_value(&new).unwrap();
    assert_eq!(json["mean"], serde_json::json!(2.0));
}

/// End to end on a synthetic session with every segment planted (A, B, o, o_K, C_fwd, C_back, D1, a Time Echo batch, pongs, a note): each is recovered within its stated error, the CSV has one row per echo, the report round-trips.
#[test]
fn run_recovers_every_planted_segment_from_a_synthetic_session() {
    let SyntheticSession {
        base, n, o, floor, o_k, floor_f, floor_b, planted_a, planted_b, planted_c_fwd, planted_d1, planted_pose_a,
        planted_pose_total,
    } = SyntheticSession::write(false);

    let summary = run(&base).unwrap();
    assert_eq!((summary.n_devices, summary.n_consumers, summary.n_echoes), (1, 1, n));

    let report: DeliveryReport =
        serde_json::from_str(&std::fs::read_to_string(&summary.report_path).unwrap()).unwrap();
    let d = &report.devices[0];
    assert_eq!(d.clock_pairs, 20);
    assert_eq!(d.offset_source, OffsetSource::TwoWayProbe, "the footer has a batch, so A rests on it");
    // The Sender-Report series is still built, below the truth by the floor (plus the smallest jitter drawn), as the link diagnostic.
    let sr = d.sender_report_offset.as_ref().unwrap();
    let est_sr = sr.windows[0].offset_s;
    assert!(o - est_sr > 0.0 && o - est_sr < floor + 0.0003, "SR est {est_sr} vs {o}");
    // The offset A used is the batch's own reading, o + 0.3 ms, exactly.
    assert_eq!(d.offset.windows.len(), 1);
    assert!((d.offset.windows[0].offset_s - (o + 0.0003)).abs() < 1e-12);
    // So A is high by exactly 0.3 ms: a constant shift moves the median by itself.
    let a = d.a_ms.as_ref().unwrap();
    assert_eq!(a.n, n);
    assert!(
        (a.p50 - (median(planted_a.clone()) + 0.3)).abs() < 5e-3,
        "A p50 {} vs planted {} + 0.3",
        a.p50,
        median(planted_a.clone())
    );
    assert_eq!(d.a_negative_rows, 0);
    assert!((d.b_ms.as_ref().unwrap().p50 - median(planted_b)).abs() < 1e-9, "B is copied, not estimated");

    // The pose path on the same offset: its transit comes back shifted by the batch's +0.3 ms, the host-side total is copied from the rows. The segment means add up to the total's mean exactly, which lets the UI stack them.
    let pose = d.pose.as_ref().expect("delivery schema 3 decomposes the pose path");
    assert_eq!((pose.rows, pose.rows_with_latency), (600, 600));
    let pa = pose.a_ms.as_ref().unwrap();
    assert!(
        (pa.p50 - (median(planted_pose_a.clone()) + 0.3)).abs() < 5e-3,
        "pose A p50 {} vs planted {} + 0.3",
        pa.p50,
        median(planted_pose_a)
    );
    assert_eq!(pose.a_negative_rows, 0);
    let tot = pose.total_ms.as_ref().unwrap();
    assert!((tot.p50 - median(planted_pose_total)).abs() < 1e-9, "the total is copied, not estimated");
    let mean = |p: &Option<Percentiles>| p.as_ref().unwrap().mean.unwrap();
    let seg_mean = mean(&pose.queue_ms)
        + mean(&pose.decode_ms)
        + mean(&pose.mailbox_ms)
        + mean(&pose.detect_ms)
        + mean(&pose.handoff_ms);
    let tot_mean = tot.mean.unwrap();
    assert!(
        (seg_mean - tot_mean).abs() < 1e-9,
        "segment means {seg_mean} must sum to the total's mean {tot_mean}; only means stack",
    );
    // Time Echo sits above the Sender-Report estimate by its own +0.3 ms plus the floor bias.
    let te = d.time_echo.as_ref().unwrap();
    assert_eq!(te.batches, 1);
    let bias_ms = (o - est_sr) * 1000.0;
    assert!((te.disagreement_ms_median.unwrap() - (0.3 + bias_ms)).abs() < 0.01);
    // A ~1 ms disagreement is a floor, not a queue: no Sender-Report flag.
    assert!(!report.flags.iter().any(|f| f.contains("Sender")), "{:?}", report.flags);

    let c = &report.consumers[0];
    assert_eq!((c.echoes, c.echoes_with_times, c.unmatched_echoes), (n, n, 0));
    assert_eq!(c.pongs, 3);
    assert_eq!(c.notes, 1);
    assert_eq!(c.same_clock, Some(false), "a 250 ms consumer offset is not the host's clock");
    let w = &c.o_k.windows[0];
    let expected = o_k + (floor_f - floor_b) / 2.0;
    assert!((w.offset_s - expected).abs() < 0.00005, "o_K {} vs {}", w.offset_s, expected);
    let cf = c.c_fwd_ms.as_ref().unwrap();
    // C_fwd is shifted by the half-floor-difference bias (0.05 ms), no more.
    assert!((cf.p50 - median(planted_c_fwd) + 0.05).abs() < 0.03, "C_fwd p50 {}", cf.p50);
    let d1 = c.d1_ms.as_ref().unwrap();
    // Consumer ms sit near 1.8e12, where an f64 ulp is ~0.25 us: a difference of two stamps is exact to that, not to a nanosecond.
    assert!((d1.p50 - median(planted_d1)).abs() < 2e-3, "D1 needs no offset at all: {}", d1.p50);
    assert_eq!(c.negative_return_legs, 0);
    assert!((c.ping_rtt_ms.as_ref().unwrap().p50 - 0.5).abs() < 1e-9);
    assert!(report.flags.iter().any(|f| f.contains("consumer clock differs")));

    let csv = std::fs::read_to_string(&summary.csv_path).unwrap();
    let recs = crate::fixations::csv::records(&csv);
    assert_eq!(recs.len(), n + 1);
    assert_eq!(recs[0].join(","), CSV_HEADER);
    assert_eq!(recs[1].len(), 12);

    std::fs::remove_dir_all(&base).ok();
}

/// Two batches a minute apart: linear between, flat beyond, sorted by the constructor, the round trip carried as the spread.
#[test]
fn time_echo_series_interpolates_between_batches_and_holds_beyond_them() {
    let b = |t: f64, off_ms: f64| TimeEchoBatch { host_s: t, offset_ms_min_rtt: off_ms, rtt_ms_min: 4.5, n: 100 };
    let s = OffsetSeries::from_time_echo(&[b(1_772_000_060.0, -106.0), b(1_772_000_000.0, -100.0)]);
    assert_eq!(s.windows.len(), 2);
    assert_eq!(s.windows[0].n, 100);
    assert!((s.windows[0].spread_s - 0.0045).abs() < 1e-12, "spread is the batch's round trip");
    assert!((s.at(1_772_000_030.0).unwrap() + 0.103).abs() < 1e-12, "midway is the mean");
    assert!((s.at(1_771_999_990.0).unwrap() + 0.100).abs() < 1e-12, "held flat before the first");
    assert!((s.at(1_772_000_100.0).unwrap() + 0.106).abs() < 1e-12, "held flat after the last");
    let one = OffsetSeries::from_time_echo(&[b(1.0, -100.0)]);
    assert!((one.at(5.0).unwrap() + 0.1).abs() < 1e-12, "one batch is a constant");
}

/// A session whose gaze RTSP link builds a standing queue, as measured on a Neon: gaze-media SRs arrive `queue(t)` late (15 ms rising to 70 ms by 150 s, flat after); video-media SRs a steady ~40 ms late; the two-way probe, on its own connection, reads the true `o` twice a second in the raw sidecar (+-0.1 ms, one exchange with a host clock jump) and once a minute in the footer (+0.2 ms); true `A` is 25-35 ms. `sr_clock_ahead_s` moves the SR and gaze stamp clock ahead of the probe clock (zero for one clock, else the same-clock check's violation). Returns the directory and planted `A`s in ms.
fn write_queued_link_session(o: f64, sr_clock_ahead_s: f64) -> (PathBuf, Vec<f64>) {
    let base = std::env::temp_dir().join(format!("gazedeck-delivery-queue-{}", uuid::Uuid::new_v4()));
    let dev_dir = base.join("devices").join("pupil-neon-1");
    std::fs::create_dir_all(&dev_dir).unwrap();
    std::fs::write(
        base.join("manifest.json"),
        format!(r#"{{"session_id":"queued","schema_version":"{v}","devices":[{{"device_id":3,"label":"Pupil Neon 1","directory":"pupil-neon-1"}}]}}"#, v = gazedeck_core::recording_format::FORMAT_VERSION),
    )
    .unwrap();
    let t0 = 1_772_000_000.0;
    let queue = |t: f64| 0.015 + 0.055 * (t / 150.0).min(1.0);

    let n = 15_000; // 50 Hz × 300 s
    let mut gazes = Vec::with_capacity(n);
    let mut planted_a = Vec::with_capacity(n);
    for i in 0..n {
        #[allow(clippy::cast_precision_loss)]
        let device_ts = t0 + i as f64 * 0.020;
        let a = 0.025 + noise(i, 11.0, 0.010);
        let b_ms = 0.5;
        planted_a.push(a * 1000.0);
        gazes.push((
            device_ts - o + a + b_ms / 1000.0,
            GazeRow {
                surface: None,
                surface_status: None, surface_mm: None, eye_deg: None, metric: None,
                device_ts: DeviceTime(device_ts + sr_clock_ahead_s),
                x_px: 0.0, y_px: 0.0, valid: Some(true), source_seq: None,
                raw_x_norm: 0.5, raw_y_norm: 0.5,
                eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
                used_pose_device_ts: None, interpolated_to_device_ts: None,
                x_norm: Some(0.5), y_norm: Some(0.5), x_mm: Some(1.0), y_mm: Some(1.0),
                dropped_by_freshness: false, refusal: None,
                carried_deg: None,
                latency_ms: Some(b_ms),
            },
        ));
    }
    write_enveloped(&dev_dir.join(gazedeck_core::recording_format::GAZES_FILE), &gazes);
    write_enveloped::<gazedeck_core::recording_format::PoseRow>(&dev_dir.join(gazedeck_core::recording_format::POSES_FILE), &[]);

    // One SR per media every 3 s with a few ms of transit jitter: small, so a window's minimum is the planted delay, not luck of forty draws.
    let mut pairs = Vec::with_capacity(200);
    for i in 0..100usize {
        #[allow(clippy::cast_precision_loss)]
        let t = i as f64 * 3.0;
        let gaze_s = t0 + t;
        let video_s = gaze_s + 1.0;
        pairs.push(serde_json::json!({
            "stream": "gaze", "media": 0, "device_s": gaze_s + sr_clock_ahead_s,
            "host_s": gaze_s - o + queue(t) + noise(i, 12.0, 0.003),
        }));
        pairs.push(serde_json::json!({
            "stream": "video", "media": 1, "device_s": video_s + sr_clock_ahead_s,
            "host_s": video_s - o + 0.040 + noise(i, 13.0, 0.002),
        }));
    }
    write_zst(&dev_dir.join(CLOCK_PAIRS_FILE), &pairs);

    // Raw probe exchanges: two a second, 4-7 ms round trips, device read to +-0.1 ms; exchange 100's host wall clock jumps 5 ms mid-way, which the guard must refuse.
    let rows: Vec<ClockProbeRow> = (0..600usize)
        .map(|k| {
            #[allow(clippy::cast_precision_loss)]
            let host_send_s = t0 + k as f64 * 0.5;
            let rtt_ms = 4.0 + noise(k, 14.0, 3.0);
            let host_recv_s = host_send_s + rtt_ms / 1000.0 + if k == 100 { 0.005 } else { 0.0 };
            let device_s = (host_send_s + host_send_s + rtt_ms / 1000.0) / 2.0 + o + noise(k, 15.0, 0.0002) - 0.0001;
            ClockProbeRow { host_send_s, host_recv_s, device_s, rtt_ms }
        })
        .collect();
    write_zst(&dev_dir.join(CLOCK_PROBE_FILE), &rows);

    // Time Echo: six batches, the first before the first gaze row.
    let samples: Vec<serde_json::Value> = (0..6)
        .map(|k| {
            serde_json::json!({
                "host_s": t0 - 3.0 + 60.0 * f64::from(k),
                "offset_ms_min_rtt": o * 1000.0 + 0.2,
                "offset_ms_median": o * 1000.0 + 0.5,
                "rtt_ms_min": 4.5, "n": 100,
            })
        })
        .collect();
    std::fs::write(
        base.join("footer.json"),
        serde_json::json!({"devices": [{"device_id": 3, "time_echo": {
            "sign": "device_minus_host_ms", "method": "test probe", "failures": 0, "samples": samples}}]})
        .to_string(),
    )
    .unwrap();
    (base, planted_a)
}

/// A standing SR queue, pinned from both sides. With Time Echo, `A` is the planted value (+0.2 ms), nothing is negative, and the SR series (link diagnostic) shows the queue a one-way estimator would read as clock, the video media taking the minimum once the gaze media's delay passes it. Without the footer, the fallback reproduces the old impossible result (`A` tens of ms low, thousands of rows negative) and says so.
#[test]
fn a_standing_queue_on_the_sender_report_path_does_not_move_a_when_time_echo_is_recorded() {
    let o = -0.116; // device − host, the real session's
    let (base, planted_a) = write_queued_link_session(o, 0.0);
    let planted_p50 = median(planted_a.clone());

    run(&base).unwrap();
    let report = DeliveryReport::read(&base).unwrap().unwrap();
    let d = &report.devices[0];
    assert_eq!(d.offset_source, OffsetSource::TwoWayProbe);
    assert!(d.offset.estimator.contains("raw exchanges"), "the sidecar outranks the footer summaries");
    assert_eq!(d.offset.windows.len(), 30, "300 s of exchanges in 10 s windows");
    assert_eq!(d.clock_pairs, 200);
    let a = d.a_ms.as_ref().unwrap();
    assert!((a.p50 - planted_p50).abs() < 0.2, "A p50 {} vs planted {planted_p50}", a.p50);
    assert!(a.min > 20.0, "nothing arrives before it was captured: min {}", a.min);
    assert_eq!(d.a_negative_rows, 0);

    // The rate check: one clock, so no skew and every window on the line.
    let m = d.probe_model.as_ref().expect("30 windows fit a line");
    assert_eq!(m.n, 30);
    assert!(m.skew_ppm.abs() < 1.0, "skew {} ppm", m.skew_ppm);
    assert!(m.residual_max_ms < 0.25, "residual {} ms", m.residual_max_ms);
    assert!((m.span_s - 290.0).abs() < 1e-6);

    // The same-clock check: the tightest non-negativity bound is the gaze media's 15 ms report transit at the start, and it is positive.
    let sc = d.same_clock.as_ref().unwrap();
    assert!(sc.min_a_ms > 20.0);
    let transit = sc.min_sender_report_transit_ms.unwrap();
    assert!((14.0..19.0).contains(&transit), "min SR transit {transit}");
    assert!((sc.stamp_clock_behind_probe_at_most_ms - transit).abs() < 1e-9);
    assert!(!report.flags.iter().any(|f| f.contains("ahead of")), "{:?}", report.flags);

    // The Sender-Report series: window 1 low by the 15 ms the gaze media started at; windows 2-3 low by the video media's 40 ms, the smaller delay once the gaze queue has passed it (minimum over every media).
    let sr = d.sender_report_offset.as_ref().unwrap();
    assert_eq!(sr.windows.len(), 3, "{:?}", sr.windows);
    let low_by = |w: &OffsetWindow| o - w.offset_s;
    assert!((0.015..0.019).contains(&low_by(&sr.windows[0])), "w1 low by {}", low_by(&sr.windows[0]));
    assert!((0.040..0.043).contains(&low_by(&sr.windows[1])), "w2 low by {}", low_by(&sr.windows[1]));
    assert!((0.040..0.043).contains(&low_by(&sr.windows[2])), "w3 low by {}", low_by(&sr.windows[2]));
    assert!(sr.largest_step_s().unwrap() > 0.02, "the queue shows as a step in the one-way series");
    let te = d.time_echo.as_ref().unwrap();
    assert_eq!(te.batches, 6);
    assert_eq!(te.exchanges, 600, "every raw row read, the refused one included");
    assert_eq!(te.method.as_deref(), Some("test probe"), "the probe's provenance rides along");
    let dis = Percentiles::from_unsorted(te.disagreement_ms.clone()).unwrap();
    assert!(dis.min > 14.0 && dis.min < 20.0 && dis.max > 39.0, "disagreement is the transit delay: {dis:?}");
    assert!(
        report.flags.iter().any(|f| f.contains("Sender-Report offset differs from the two-way probe")),
        "{:?}",
        report.flags
    );
    assert!(!report.flags.iter().any(|f| f.contains("negative")), "{:?}", report.flags);

    // Footer lost, sidecar kept: the raw exchanges carry the series alone.
    std::fs::remove_file(base.join("footer.json")).unwrap();
    run(&base).unwrap();
    let report = DeliveryReport::read(&base).unwrap().unwrap();
    let d = &report.devices[0];
    assert_eq!(d.offset_source, OffsetSource::TwoWayProbe);
    let te = d.time_echo.as_ref().unwrap();
    assert_eq!((te.batches, te.exchanges), (0, 600));
    assert!(te.method.is_none(), "no footer, no method string");
    assert!((d.a_ms.as_ref().unwrap().p50 - planted_p50).abs() < 0.2);

    // Neither: the fallback, and its honest description.
    std::fs::remove_file(base.join("devices").join("pupil-neon-1").join(CLOCK_PROBE_FILE)).unwrap();
    run(&base).unwrap();
    let report = DeliveryReport::read(&base).unwrap().unwrap();
    let d = &report.devices[0];
    assert_eq!(d.offset_source, OffsetSource::SenderReports);
    assert!(d.probe_model.is_none() && d.same_clock.is_none(), "both checks need the probe");
    assert_eq!(&d.offset, d.sender_report_offset.as_ref().unwrap(), "the fallback is the pair series itself");
    assert!(d.time_echo.is_none());
    let a = d.a_ms.as_ref().unwrap();
    assert!(a.p50 < planted_p50 - 15.0, "A underestimated: p50 {} vs planted {planted_p50}", a.p50);
    assert!(d.a_negative_rows > 5000, "rows arriving before capture: {}", d.a_negative_rows);
    assert!(a.min < -5.0, "min {}", a.min);
    assert!(report.flags.iter().any(|f| f.contains("lower bound")), "{:?}", report.flags);
    assert!(
        report.flags.iter().any(|f| f.contains("A values are negative") && f.contains("sender_reports")),
        "{:?}",
        report.flags
    );

    std::fs::remove_dir_all(&base).ok();
}

/// A report without an offset source reads as resting on the Sender Reports (the defaults).
#[test]
fn a_report_without_an_offset_source_reads_as_sender_reports() {
    let v1 = r#"{"schema_version":1,"generated_at":"x","gazedeck_version":"0","session_id":"s",
        "definitions":{"a_ms":"","b_ms":"","c_rt_ms":"","c_fwd_ms":"","c_back_ms":"","d1_ms":"",
                       "offset_device":"","offset_consumer":"","not_measured_here":""},
        "devices":[{"device_id":0,"label":"D","gaze_rows":1,"clock_pairs":2,"clock_pairs_source":"gaze",
                    "offset":{"estimator":"e","window_s":120.0,"windows":[]},"time_echo":null,
                    "a_ms":null,"a_rows":0,"b_ms":null}],
        "consumers":[],"gaze_rows_total":1,"echo_rows_total":0,"flags":[]}"#;
    let r: DeliveryReport = serde_json::from_str(v1).unwrap();
    assert_eq!(r.schema_version, 1);
    assert_eq!(r.devices[0].offset_source, OffsetSource::SenderReports);
    assert!(r.devices[0].sender_report_offset.is_none());
    assert_eq!(r.devices[0].a_negative_rows, 0);
    assert!(r.devices[0].probe_model.is_none() && r.devices[0].same_clock.is_none());
}

/// The stamps and the probe read two clocks, the stamps' 30 ms ahead: under the probe offset the Sender Reports appear to arrive before they were generated, and the one-sided bound goes negative by the gap minus the real 15 ms transit. Flagged, with the alternative (a wrong probe) named.
#[test]
fn a_stamp_clock_ahead_of_the_probe_clock_is_caught_from_the_one_side_the_data_can_see() {
    let (base, _) = write_queued_link_session(-0.116, 0.030);
    run(&base).unwrap();
    let report = DeliveryReport::read(&base).unwrap().unwrap();
    let d = &report.devices[0];
    assert_eq!(d.offset_source, OffsetSource::TwoWayProbe);
    let sc = d.same_clock.as_ref().unwrap();
    let transit = sc.min_sender_report_transit_ms.unwrap();
    assert!((-16.0..-11.0).contains(&transit), "15–18 ms transit minus a 30 ms gap: {transit}");
    assert!((sc.stamp_clock_behind_probe_at_most_ms - transit).abs() < 1e-9, "the tighter of the two bounds");
    assert!(
        report.flags.iter().any(|f| f.contains("reads at least") && f.contains("ahead of")),
        "{:?}",
        report.flags
    );
    // A gaze row's A is shifted by the gap too: the negative-A flag fires as well, giving both explanations.
    assert!(d.a_negative_rows > 0);
    std::fs::remove_dir_all(&base).ok();
}

/// Per window the smallest-round-trip exchange is the estimate and its round trip the spread; an exchange whose host wall clock moved is refused before it can be the minimum.
#[test]
fn probe_rows_keep_the_smallest_round_trip_per_window_and_refuse_a_moved_clock() {
    let t0 = 1_772_000_000.0;
    let o = -0.116;
    let mut rows: Vec<ClockProbeRow> = (0..25u32)
        .map(|k| {
            let host_send_s = t0 + f64::from(k);
            // Round trips 10, 9, ..., 2 ms then repeating; the offset read is exact so the window value tells which row won.
            let rtt_ms = 10.0 - f64::from(k % 9);
            let host_recv_s = host_send_s + rtt_ms / 1000.0;
            ClockProbeRow { host_send_s, host_recv_s, device_s: (host_send_s + host_recv_s) / 2.0 + o + f64::from(k) * 1e-6, rtt_ms }
        })
        .collect();
    // Row 3 would win its window with a 1 ms round trip, but its wall
    // clock jumped 4 ms during the exchange.
    rows[3] = ClockProbeRow { rtt_ms: 1.0, host_recv_s: rows[3].host_send_s + 0.005, ..rows[3] };
    let s = OffsetSeries::from_probe_rows(&rows, 10.0).unwrap();
    assert_eq!(s.windows.len(), 3);
    // Windows are keyed on each exchange's midpoint and start at the first admitted one (k = 0, midpoint t0 + 5 ms), so k = 10 (midpoint t0 + 10.0045 s) still falls in the first window; row 3 is refused. 24 of 25 rows survive.
    assert_eq!(s.windows.iter().map(|w| w.n).collect::<Vec<_>>(), vec![10, 10, 4], "row 3 refused");
    // Window 1 (k = 0..=10 less 3): the 2 ms round trip is k = 8. The per-row marker is microseconds, which an f64 near 1.77e9 s resolves to 0.25 us, so the tolerance is one.
    assert!((s.windows[0].spread_s - 0.002).abs() < 1e-12);
    assert!((s.windows[0].offset_s - (o + 8e-6)).abs() < 1e-6, "{}", s.windows[0].offset_s - o);
    // Window 2 (k = 11..=20): k = 17 has the 2 ms round trip.
    assert!((s.windows[1].offset_s - (o + 17e-6)).abs() < 1e-6, "{}", s.windows[1].offset_s - o);
    assert!(s.estimator.contains("raw exchanges"));
    assert!(OffsetSeries::from_probe_rows(&[], 10.0).is_none());
    assert!(OffsetSeries::from_probe_rows(&rows[3..4], 10.0).is_none(), "only a refused row: no series");
}

/// A planted 50 ppm rate difference comes back as 50 ppm, the noise as the residual, and fewer than three windows is not a rate.
#[test]
fn the_clock_model_recovers_a_planted_skew() {
    let t0 = 1_772_000_000.0;
    let windows: Vec<OffsetWindow> = (0..31)
        .map(|i| {
            let t = f64::from(i) * 10.0;
            let wobble = if i % 2 == 0 { 0.00005 } else { -0.00005 };
            OffsetWindow { host_s_start: t0 + t, host_s_end: t0 + t + 10.0, n: 20, offset_s: -0.116 + 50e-6 * t + wobble, spread_s: 0.004 }
        })
        .collect();
    let series = OffsetSeries { estimator: String::new(), window_s: 10.0, windows };
    let m = ClockModel::fit(&series).unwrap();
    assert_eq!(m.n, 31);
    assert!((m.span_s - 300.0).abs() < 1e-9);
    assert!((m.skew_ppm - 50.0).abs() < 0.5, "skew {} ppm", m.skew_ppm);
    assert!((m.residual_max_ms - 0.05).abs() < 0.01, "residual {} ms", m.residual_max_ms);
    assert!(m.residual_rms_ms > 0.04 && m.residual_rms_ms < 0.06);
    let two = OffsetSeries { windows: series.windows[..2].to_vec(), ..series.clone() };
    assert!(ClockModel::fit(&two).is_none());
}

/// The anchor block on the gates' clock: the stamp plus the journal's lag in force (20 ms here), and every row in one no-projection cause (its `refusal`, or unattributed without one).
#[test]
fn the_anchor_block_ages_samples_on_the_shifted_clock_and_splits_the_loss() {
    use crate::recorded_session::JournalRow;
    use gazedeck_core::recording_format::{GazeRefusalReason, JournalEvent};
    let row = |ts: f64| GazeRow {
        surface: None, surface_status: None, surface_mm: None, eye_deg: None, metric: None, device_ts: DeviceTime(ts),
        x_px: 0.0, y_px: 0.0, valid: Some(true), source_seq: None, raw_x_norm: 0.5, raw_y_norm: 0.5,
        eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: None, interpolated_to_device_ts: None,
        x_norm: None, y_norm: None, x_mm: None, y_mm: None,
        dropped_by_freshness: false, refusal: None, latency_ms: None, carried_deg: None,
    };
    let projected = |ts: f64, used: f64| GazeRow {
        used_pose_device_ts: Some(DeviceTime(used)), x_mm: Some(1.0), y_mm: Some(1.0), ..row(ts)
    };
    let gazes: Vec<GazeRow> = vec![
        GazeRow { interpolated_to_device_ts: Some(DeviceTime(10.023)), ..projected(10.000, 9.990) },
        // Held on a pose 10 ms ahead of the stamp: 10 ms behind it once shifted.
        projected(10.000, 10.010),
        GazeRow { carried_deg: Some(5.0), ..projected(10.000, 9.800) },
        GazeRow { refusal: Some(GazeRefusalReason::Stale), ..row(10.1) },
        GazeRow { refusal: Some(GazeRefusalReason::Lead), ..row(10.2) },
        GazeRow { refusal: Some(GazeRefusalReason::NoAnchor), ..row(5.0) },
        row(10.3),
        GazeRow { valid: Some(false), ..row(10.4) },
    ];
    let gazes: Vec<Enveloped<GazeRow>> =
        gazes.into_iter().enumerate().map(|(i, row)| Enveloped { seq: i as u64, wall_ts: 101.0, row }).collect();
    let journal = vec![JournalRow {
        seq: 0,
        wall_ts: 100.0,
        row: JournalEvent::SceneLagInForce { device_id: 1, lag_ms: 20.0, episode_id: Some("e".into()) },
    }];

    let a = AnchorDelivery::build(1, &gazes, &journal);
    assert!((a.bracket_span_ms.as_ref().unwrap().p50 - 33.0).abs() < 1e-6);
    assert!((a.hold_age_ms.as_ref().unwrap().p50 - 10.0).abs() < 1e-6, "{:?}", a.hold_age_ms);
    assert!((a.carry_age_ms.as_ref().unwrap().p50 - 220.0).abs() < 1e-6, "{:?}", a.carry_age_ms);
    assert!((a.carried_deg.as_ref().unwrap().p50 - 5.0).abs() < 1e-12);
    assert_eq!(a.scene_lag_ms, vec![20.0]);
    let n = &a.no_projection;
    assert_eq!(
        (n.projected.n, n.tracker_invalid.n, n.stale.n, n.lead.n, n.no_anchor.n, n.off_plane.n, n.unattributed.n),
        (3, 1, 1, 1, 1, 0, 1)
    );
    assert!((n.projected.share - 3.0 / 8.0).abs() < 1e-12);

    // Another device's lag is not this one's.
    let other = AnchorDelivery::build(2, &gazes, &journal);
    assert!((other.hold_age_ms.as_ref().unwrap().p50 + 10.0).abs() < 1e-6, "no lag: the lead hold reads negative");
}
