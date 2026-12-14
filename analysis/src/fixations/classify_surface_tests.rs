//! What `fixations.report.json` says about each surface, device and stimulus matches what was classified and what `fixations.csv` holds.

use std::collections::BTreeSet;

use super::*;
use crate::fixations::csv::write_gazeplotter_csv;
use crate::fixations::report::Report;
use gazedeck_core::clock::DeviceTime;
use gazedeck_core::recording_format::JournalEvent;
use gazedeck_core::validation::i2mc::episode_distance_mm;

#[path = "classify_inside_tests.rs"]
mod inside_tests;
#[path = "classify_seam_tests.rs"]
mod seam_tests;
#[path = "classify_participant_tests.rs"]
mod participant_tests;
#[path = "classify_fixation_id_tests.rs"]
mod fixation_id_tests;
#[path = "classify_window_tests.rs"]
mod window_tests;

const T0: f64 = 1_790_000_000.0;
const DT: f64 = 1.0 / 200.0;

fn gaze(t: f64, surface: u8, xy: Option<(f64, f64)>, pose_ts: f64) -> GazeRow {
    GazeRow {
        surface: Some(surface),
        surface_status: None, surface_mm: None,
        eye_deg: None,
        metric: None,
        device_ts: DeviceTime(t),
        x_px: 0.0,
        y_px: 0.0,
        valid: Some(true),
        source_seq: None,
        raw_x_norm: 0.5,
        raw_y_norm: 0.5,
        eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: Some(DeviceTime(pose_ts)),
        interpolated_to_device_ts: None,
        x_norm: xy.map(|_| 0.5),
        y_norm: xy.map(|_| 0.5),
        x_mm: xy.map(|p| p.0),
        y_mm: xy.map(|p| p.1),
        dropped_by_freshness: false,
        refusal: None,
        carried_deg: None,
        latency_ms: Some(1.0),
    }
}

fn pose(t: f64, surface: u8, distance_mm: f64) -> PoseRow {
    PoseRow {
        surface,
        device_ts: DeviceTime(t),
        rvec: Some([0.0, 0.0, 0.0]),
        tvec: Some([0.0, 0.0, distance_mm]),
        distance_mm,
        detected_tag_ids: vec![0, 1, 2, 3],
        reproj_err_px: Some(0.1),
        processing_ms: Some(1.0),
        latency_ms: None,
        queue_ms: None,
        decode_ms: None,
        mailbox_ms: None,
        handoff_ms: None,
        tracked: None,
        forward_blur: None,
        fit_tag_count: None,
        pose_tag_count: Some(4),
        image_motion_px: None,
    }
}

fn jitter(i: usize) -> (f64, f64) {
    let a = ((i as f64 * 12.9898).sin() * 43758.5453).fract();
    let b = ((i as f64 * 78.233).sin() * 12345.6789).fract();
    (a - 0.5, b - 0.5)
}

struct Trace {
    t: f64,
    i: usize,
    gazes: Vec<GazeRow>,
    poses: Vec<PoseRow>,
}

impl Trace {
    fn at(t: f64) -> Self {
        Self { t, i: 0, gazes: Vec::new(), poses: Vec::new() }
    }

    fn fixate(&mut self, surface: u8, at: (f64, f64), n: usize, distance_mm: f64) -> &mut Self {
        let pose_ts = self.t;
        self.poses.push(pose(pose_ts, surface, distance_mm));
        for _ in 0..n {
            let (jx, jy) = jitter(self.i);
            self.gazes.push(gaze(self.t, surface, Some((at.0 + jx, at.1 + jy)), pose_ts));
            self.t += DT;
            self.i += 1;
        }
        self
    }

    fn more(&mut self, at: (f64, f64), n: usize) -> &mut Self {
        let (surface, pose_ts) = {
            let p = self.poses.last().expect("a segment first");
            (p.surface, p.device_ts.secs())
        };
        for _ in 0..n {
            let (jx, jy) = jitter(self.i);
            self.gazes.push(gaze(self.t, surface, Some((at.0 + jx, at.1 + jy)), pose_ts));
            self.t += DT;
            self.i += 1;
        }
        self
    }

    fn sweep(&mut self, surface: u8, from: (f64, f64), n: usize, distance_mm: f64) -> &mut Self {
        let pose_ts = self.t;
        self.poses.push(pose(pose_ts, surface, distance_mm));
        for k in 0..n {
            let x = from.0 + 30.0 * k as f64;
            self.gazes.push(gaze(self.t, surface, Some((x, from.1)), pose_ts));
            self.t += DT;
            self.i += 1;
        }
        self
    }

    fn unregistered(&mut self, n: usize) -> &mut Self {
        for _ in 0..n {
            self.gazes.push(gaze(self.t, 0, None, self.t));
            self.t += DT;
            self.i += 1;
        }
        self
    }

    fn gap(&mut self, secs: f64) -> &mut Self {
        self.t += secs;
        self
    }
}

fn session_of(devices: Vec<RecordedDevice>, journal: Vec<JournalRow>) -> RecordedSession {
    RecordedSession::synthetic(devices, journal)
}

fn journal(rows: &[(f64, JournalEvent)]) -> Vec<JournalRow> {
    rows.iter().enumerate().map(|(i, (w, e))| JournalRow { seq: i as u64, wall_ts: *w, row: e.clone() }).collect()
}

fn start(ep: &str, device: u32) -> JournalEvent {
    JournalEvent::ValidationStart { episode_id: ep.into(), device_id: device }
}

fn complete(ep: &str) -> JournalEvent {
    JournalEvent::ValidationComplete { episode_id: ep.into() }
}

/// Classify, write both files with the writers `analysis::run` uses, and read them back from disk.
fn files_of(session: &RecordedSession) -> (Vec<Vec<String>>, serde_json::Value) {
    let config = OfflineFixationConfig::default();
    let classified = classify_session(session, &config);
    let report = Report::build(session, &config, &classified);
    let dir = std::env::temp_dir().join(format!("gazedeck-fixations-v5-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    write_gazeplotter_csv(&dir.join("fixations.csv"), classified.rows()).unwrap();
    report.write(&dir.join("fixations.report.json")).unwrap();
    let csv = std::fs::read_to_string(dir.join("fixations.csv")).unwrap();
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("fixations.report.json")).unwrap()).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    let rows = csv::ReaderBuilder::new()
        .from_reader(csv.as_bytes())
        .records()
        .map(|r| {
            let fields: Vec<String> = r.unwrap().iter().map(str::to_string).collect();
            assert_eq!(fields.len(), 10, "ten columns: {fields:?}");
            fields
        })
        .collect();
    (rows, json)
}

const STIMULUS: usize = 0;
const PARTICIPANT: usize = 1;
const TIMESTAMP: usize = 2;
const DURATION: usize = 3;
const KIND: usize = 4;
const X: usize = 6;

/// The report's results for one CSV `participant`: the join key, never a device label.
fn results_of<'a>(
    json: &'a serde_json::Value,
    participant: &'a str,
) -> impl Iterator<Item = &'a serde_json::Value> + 'a {
    json["results"].as_array().unwrap().iter().filter(move |r| r["participant"] == participant)
}

/// The participant of `device` in an unlabelled multi-device synthetic session.
fn of(device: &str) -> String {
    format!("syntheti / {device}")
}

/// Rows on `A` then `B` (surface 0, 1) through one head-on pose each at 600 mm: (device time, surface, mm).
fn two_plane_session(rows: &[(f64, u8, (f64, f64))]) -> (RecordedSession, Vec<GazeRow>, Vec<PoseRow>) {
    let gazes: Vec<GazeRow> = rows.iter().map(|&(t, s, xy)| gaze(t, s, Some(xy), T0)).collect();
    let poses = vec![pose(T0, 0, 600.0), pose(T0, 1, 600.0)];
    let device = RecordedDevice::synthetic("Neon", gazes.clone(), poses.clone()).with_surfaces(&["A", "B"]);
    (session_of(vec![device], Vec::new()), gazes, poses)
}

/// Between fixations on A (eight, 4-row saccades of 6-9 deg), a 300 ms glance at B: one fixation, three 3-row bursts scattered up to 20 mm (1.9 deg) in x at rows 21, 29, 36 of 60. B's own cutoff (1.020, noise only) split it in two: each burst piece's median sits over 1.91 deg from its neighbours, so the merge cannot rejoin, and pieces under `min_dur_ms` drop. The stimulus cutoff (1.356, A's saccades in it) keeps it one row (`i2mc.rs` `the_stimulus_cutoff_pools_every_run`, same trace).
#[test]
fn a_glance_on_another_surface_is_one_fixation() {
    let hash = |i: usize, scale: f64| {
        let a = ((i as f64 * 12.9898).sin() * 43758.5453).fract();
        let b = ((i as f64 * 78.233).sin() * 12345.6789).fract();
        ((a - 0.5) * scale, (b - 0.5) * scale)
    };
    let on = [(0.0, 0.0), (80.0, 0.0), (80.0, 70.0), (0.0, 70.0), (60.0, 30.0), (0.0, 0.0), (90.0, 40.0), (30.0, 90.0)];
    let mut rows: Vec<(f64, u8, (f64, f64))> = Vec::new();
    let t = |n: usize| T0 + n as f64 * DT;
    let mut glance = 0..0;
    for (k, p) in on.iter().enumerate() {
        if k == 4 {
            let start = rows.len();
            for r in 0..60usize {
                let (jx, jy) = hash(rows.len(), 0.5);
                let burst = [21usize, 29, 36].iter().any(|&b| (b..b + 3).contains(&r));
                let sx = if burst { hash(rows.len() * 31 + 1017, 40.0).0 } else { 0.0 };
                rows.push((t(rows.len()), 1, (200.0 + jx + sx, 50.0 + jy)));
            }
            glance = start..rows.len();
        } else if k > 0 {
            let q = on[k - 1];
            for m in 1..=4 {
                let a = f64::from(m) / 5.0;
                rows.push((t(rows.len()), 0, (q.0 + a * (p.0 - q.0), q.1 + a * (p.1 - q.1))));
            }
        }
        for _ in 0..60 {
            let (jx, jy) = hash(rows.len(), 0.5);
            rows.push((t(rows.len()), 0, (p.0 + jx, p.1 + jy)));
        }
    }
    let (session, _, _) = two_plane_session(&rows);
    let classified = classify_session(&session, &OfflineFixationConfig::default());
    let fixations = |on: &str| -> Vec<&EventRow> {
        classified.rows().iter().filter(|r| r.kind == EyeMovementType::Fixation && r.stimulus == format!("Session ({on})")).collect()
    };
    let on_b = fixations("B");
    assert_eq!(on_b.len(), 1, "the glance is one fixation: {on_b:#?}");
    let (start_ms, end_ms) = ((t(glance.start) - T0) * 1000.0, (t(glance.end) - T0) * 1000.0);
    let interval_ms = DT * 1000.0 + 1e-6;
    assert!((on_b[0].timestamp_ms - start_ms).abs() <= interval_ms, "start {} vs {start_ms}", on_b[0].timestamp_ms);
    assert!((on_b[0].timestamp_ms + on_b[0].duration_ms - end_ms).abs() <= interval_ms, "end vs {end_ms}");
    assert_eq!(fixations("A").len(), 8, "one per fixation on A");
}

/// A fixation on A, then 100 ms on B (under one window: no weights), jittered 200 Hz, seam step 5.4 ms. A's last row has no I2MC weight (windows end before a run's last sample), so the fixation ends one row earlier at that row's time, as its `fixations.csv` row: `min_dur_ms` decides on the CSV duration, never on a step across the seam.
#[test]
fn a_fixation_ending_at_a_surface_switch_lasts_as_its_row() {
    let jit = |k: usize| 0.0003 * ((k as f64 * 12.9898).sin() * 43758.5453).fract();
    let mut ts: Vec<f64> = (0..100).map(|k| T0 + k as f64 * DT + jit(k)).collect();
    let seam = ts[99] + 0.0054;
    ts.extend((0..20).map(|k| seam + k as f64 * DT + jit(k + 100)));
    let hash = |k: usize, a: f64| ((k as f64 * a).sin() * 43758.5453).fract();
    let rows: Vec<(f64, u8, (f64, f64))> =
        ts.iter().enumerate().map(|(k, &t)| (t, u8::from(k >= 100), (50.0 + 0.5 * hash(k, 78.233), 50.0 + 0.5 * hash(k, 39.346)))).collect();
    let (session, gazes, poses) = two_plane_session(&rows);
    let config = OfflineFixationConfig::default();
    let classified = classify_session(&session, &config);
    let (samples, _) = capture_to_samples(gazes, poses);
    let rate = gazedeck_core::validation::gaze_rate::GazeRate::of_samples(&samples);
    let fx = gazedeck_core::validation::i2mc::classify_runs(&samples, &[0..100, 100..120], &config.i2mc, &rate);
    assert_eq!(fx.first().map(|f| f.end_idx), Some(98), "the run's last row ends the fixation: {fx:?}");
    assert_eq!(fx[0].duration_ms, (ts[99] - ts[0]) * 1000.0);
    let row = classified.rows().iter().find(|r| r.kind == EyeMovementType::Fixation && r.stimulus == "Session (A)").expect("a fixation on A");
    assert!((row.duration_ms - fx[0].duration_ms).abs() < 1e-9, "row {} ms, I2MC {} ms", row.duration_ms, fx[0].duration_ms);
}

/// Three runs on surface 0 at 550, 650 and 600 mm (median 600), three on surface 1 at 880, 920 and 900 (median 900). The report states each surface's median distance; each same-surface run is classified on its own samples' poses (angles, no distance) under one stimulus cutoff, so the rows are exactly `i2mc::classify_runs` over the runs.
#[test]
fn each_surface_states_its_distance_and_each_run_is_classified_on_its_poses() {
    let mut trace = Trace::at(T0);
    trace.fixate(0, (0.0, 0.0), 60, 550.0).more((19.0, 0.0), 60);
    trace.fixate(1, (50.0, 50.0), 120, 880.0);
    trace.fixate(0, (300.0, 100.0), 120, 650.0);
    trace.fixate(1, (150.0, 50.0), 120, 920.0);
    trace.fixate(0, (400.0, 100.0), 120, 600.0);
    trace.fixate(1, (250.0, 50.0), 120, 900.0);
    let (gazes, poses) = (trace.gazes.clone(), trace.poses.clone());

    let device = RecordedDevice::synthetic("Neon", gazes.clone(), poses.clone()).with_surfaces(&["Left", "Right"]);
    let session = session_of(vec![device], Vec::new());
    let config = OfflineFixationConfig::default();
    let classified = classify_session(&session, &config);
    let result = &classified.results()[0];

    let distances: Vec<Option<f64>> = result.surfaces.iter().map(|s| s.viewing_distance_mm).collect();
    assert_eq!(distances, vec![Some(600.0), Some(900.0)]);
    let (samples, _) = capture_to_samples(gazes.clone(), poses);
    let pooled = episode_distance_mm(&samples);
    assert!((pooled - 600.0).abs() > 1.0 && (pooled - 900.0).abs() > 1.0, "fixture: pooled median {pooled} is no surface's");

    let mut ranges = Vec::new();
    let mut start = 0;
    for i in 1..=samples.len() {
        if i == samples.len() || samples[i].surface != samples[start].surface {
            ranges.push(start..i);
            start = i;
        }
    }
    let expected = gazedeck_core::validation::i2mc::classify_runs(&samples, &ranges, &config.i2mc, &gazedeck_core::validation::gaze_rate::GazeRate::of_samples(&samples));
    assert!(expected.len() >= 6, "fixture: every run holds a fixation");
    // Run A: 19 mm on the axis at 550 mm is 1.98 deg, over the 1.91 deg merge gate, so two fixations; one distance per surface (600 mm) made the gate 20.0 mm and merged them.
    let run_a_end = samples.iter().position(|s| s.surface != 0).unwrap();
    let run_a = gazedeck_core::validation::i2mc::classify(&samples[..run_a_end], &config.i2mc, &gazedeck_core::validation::gaze_rate::GazeRate::of_samples(&samples));
    assert_eq!(run_a.len(), 2, "run A is two fixations under the angular gate");
    let old_gate_mm = gazedeck_core::validation::i2mc::deg_to_surface_mm(config.i2mc.merge_dist_deg, 600.0);
    assert!(19.0 < old_gate_mm, "fixture: the per-surface distance rule merged run A ({old_gate_mm:.2} mm)");

    let fixation_rows: Vec<&EventRow> =
        classified.rows().iter().filter(|r| r.kind == EyeMovementType::Fixation).collect();
    assert_eq!(fixation_rows.len(), expected.len());
    for (row, fx) in fixation_rows.iter().zip(&expected) {
        assert!((row.x_mm.unwrap() - fx.pos_x_mm).abs() < 1e-9);
        assert!((row.y_mm.unwrap() - fx.pos_y_mm).abs() < 1e-9);
    }

    assert_eq!(result.surfaces.iter().map(|s| s.n_fixations).sum::<usize>(), result.n_fixations);
    let projected = samples.iter().filter(|s| !s.lost).count();
    assert_eq!(result.surfaces.iter().map(|s| s.n_samples_usable).sum::<usize>(), projected);
    assert!(projected <= result.n_samples);
}

/// A surface whose poses carry no finite distance is reported with none, not the design distance.
#[test]
fn a_surface_without_finite_distance_reports_no_measured_distance() {
    let mut trace = Trace::at(T0);
    trace.fixate(0, (100.0, 100.0), 120, 640.0);
    trace.fixate(1, (50.0, 50.0), 120, f64::NAN);
    let device = RecordedDevice::synthetic("Neon", trace.gazes.clone(), trace.poses.clone())
        .with_surfaces(&["Left", "Right"]);
    let session = session_of(vec![device], Vec::new());
    let classified = classify_session(&session, &OfflineFixationConfig::default());
    let surfaces = &classified.results()[0].surfaces;
    assert_eq!(surfaces.len(), 2);
    assert_eq!(surfaces[0].viewing_distance_mm, Some(640.0));
    assert_eq!(surfaces[1].viewing_distance_mm, None);
    assert!(surfaces[1].n_samples_usable > 0);
}

fn plain_trace(t0: f64) -> Trace {
    let mut trace = Trace::at(t0);
    trace.fixate(0, (100.0, 100.0), 100, 600.0);
    trace.sweep(0, (110.0, 100.0), 4, 600.0);
    trace.fixate(0, (250.0, 100.0), 100, 600.0);
    trace.gap(0.3);
    trace.fixate(0, (250.0, 200.0), 100, 600.0);
    trace
}

/// `source[].time_origin_device_ts + timestamp / 1000` is the row's start on the device clock, from the written files.
#[test]
fn csv_timestamps_resolve_to_device_time_through_the_report() {
    let a = plain_trace(T0);
    let mut b = plain_trace(T0 + 0.123);
    // B's first file row is not its earliest: moved past its successor.
    b.gazes[0].device_ts = DeviceTime(b.gazes[0].device_ts.secs() + 0.008);
    let b_min = b.gazes.iter().map(|g| g.device_ts.secs()).fold(f64::INFINITY, f64::min);
    assert!(b_min < b.gazes[0].device_ts.secs(), "fixture: B's first row is not its earliest");
    let traces = [(of("Neon A"), &a), (of("Neon B"), &b)];
    let session = session_of(
        vec![
            RecordedDevice::synthetic("Neon A", a.gazes.clone(), a.poses.clone()),
            RecordedDevice::synthetic("Neon B", b.gazes.clone(), b.poses.clone()),
            RecordedDevice::synthetic("Neon C", Vec::new(), Vec::new()),
        ],
        Vec::new(),
    );
    let (rows, json) = files_of(&session);

    let source = json["source"].as_array().unwrap();
    let origin = |participant: &str| -> Option<f64> {
        let hits: Vec<&serde_json::Value> = source.iter().filter(|s| s["participant"] == participant).collect();
        assert_eq!(hits.len(), 1, "participant {participant} names one source");
        hits[0]["time_origin_device_ts"].as_f64()
    };
    assert_eq!(origin(&of("Neon A")), Some(T0));
    assert_eq!(origin(&of("Neon B")), Some(b_min));
    assert_eq!(origin(&of("Neon C")), None, "no gaze rows, no origin");
    assert!(source.iter().find(|s| s["device"] == "Neon C").unwrap()["time_origin_device_ts"].is_null());

    assert!(!rows.is_empty());
    for row in &rows {
        assert_ne!(row[PARTICIPANT], of("Neon C"), "a device with no gaze rows writes no rows");
        let ts: f64 = row[TIMESTAMP].parse().unwrap();
        assert!(ts >= 0.0, "negative timestamp {row:?}");
        let abs = origin(&row[PARTICIPANT]).unwrap() + ts / 1000.0;
        let trace = traces.iter().find(|(l, _)| *l == row[PARTICIPANT]).unwrap().1;
        let resolved = trace.gazes.iter().any(|g| {
            let t = g.device_ts.secs();
            (abs - t).abs() <= 0.05e-3 || (row[KIND] == "TrackingLoss" && (abs - (t + DT)).abs() <= 0.05e-3)
        });
        assert!(resolved, "row {row:?} resolves to no sample (abs {abs})");
    }
    // Rows tile the stimulus from the origin: each starts where the previous ends, so no row is a whole sample late.
    for (label, trace) in &traces {
        let mut mine: Vec<(f64, f64)> = rows
            .iter()
            .filter(|r| r[PARTICIPANT] == *label)
            .map(|r| {
                assert_eq!(r[STIMULUS], "Session", "only Session tiles from origin 0: {r:?}");
                (r[TIMESTAMP].parse().unwrap(), r[DURATION].parse().unwrap())
            })
            .collect();
        mine.sort_by(|p, q| p.0.total_cmp(&q.0));
        assert!(!mine.is_empty(), "{label}: no rows");
        assert_eq!(mine[0].0, 0.0, "{label}: first row starts at the origin");
        for w in mine.windows(2) {
            assert!((w[1].0 - (w[0].0 + w[0].1)).abs() <= 0.15, "{label}: rows do not tile: {w:?}");
        }
        let (lo, hi) = trace.gazes.iter().map(|g| g.device_ts.secs()).fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), t| (a.min(t), b.max(t)));
        let end = (hi - lo + DT) * 1000.0;
        let last = mine.last().unwrap();
        assert!((last.0 + last.1 - end).abs() <= 0.15, "{label}: last row ends at {}, want {end}", last.0 + last.1);
    }
    assert!(rows.iter().any(|r| r[PARTICIPANT] == of("Neon B") && r[KIND] == "TrackingLoss"), "the gap row is covered");
}

/// With the report, a row's (participant, stimulus, X empty or not) names exactly one result and surface; nothing is parsed out of the name.
#[test]
fn every_csv_stimulus_maps_to_a_report_surface() {
    let names = ["Left (map), A", "rejected"];
    let mut two = Trace::at(T0);
    two.fixate(0, (100.0, 100.0), 100, 600.0);
    two.fixate(1, (50.0, 50.0), 100, 600.0);
    let w1 = two.t;
    two.fixate(0, (200.0, 100.0), 100, 600.0);
    two.fixate(1, (150.0, 50.0), 100, 600.0);
    let w2 = two.t;
    two.fixate(0, (300.0, 100.0), 100, 600.0);
    let w3 = two.t;
    two.unregistered(60);
    let w4 = two.t;
    two.fixate(1, (250.0, 50.0), 100, 600.0);
    let one = plain_trace(T0);

    let j = journal(&[
        (T0 + 0.1, start("ep1", 1)),
        (w1 + 0.1, complete("ep1")),
        (w1 + 0.2, start("ep2", 1)),
        (w2 + 0.1, complete("ep2")),
        (w2 + 0.2, JournalEvent::ValidationRejected { episode_id: "ep2".into() }),
        (w3 + 0.02, start("ep3", 1)),
        (w4 - 0.02, complete("ep3")),
    ]);
    let session = session_of(
        vec![
            RecordedDevice::synthetic("Two", two.gazes.clone(), two.poses.clone())
                .with_surfaces(&names)
                .with_device_id(1),
            RecordedDevice::synthetic("One", one.gazes.clone(), one.poses.clone()).with_device_id(2),
        ],
        j,
    );
    let (rows, json) = files_of(&session);

    let (two_p, one_p) = (of("Two"), of("One"));
    let stimuli: Vec<&str> = results_of(&json, &two_p).map(|r| r["stimulus"].as_str().unwrap()).collect();
    assert_eq!(stimuli, ["Session", "Validation 1", "Validation 2 (rejected)", "Validation 3"]);
    let v3 = results_of(&json, &two_p).find(|r| r["stimulus"] == "Validation 3").unwrap();
    assert!(v3["surfaces"].as_array().unwrap().is_empty(), "no projected sample, no surface");

    for device in [&two_p, &one_p] {
        let csv_stimuli: Vec<&str> = results_of(&json, device)
            .flat_map(|r| r["surfaces"].as_array().unwrap())
            .map(|s| s["csv_stimulus"].as_str().unwrap())
            .collect();
        let unique: BTreeSet<&str> = csv_stimuli.iter().copied().collect();
        assert_eq!(unique.len(), csv_stimuli.len(), "{device}: csv_stimulus unique per device {csv_stimuli:?}");
    }
    for r in results_of(&json, &one_p) {
        for s in r["surfaces"].as_array().unwrap() {
            assert_eq!(s["csv_stimulus"], r["stimulus"], "one surface: the bare stimulus name");
        }
    }
    assert!(stimuli.iter().all(|s| results_of(&json, &two_p).any(|r| r["stimulus"] == *s)));

    let mut seen_surface = BTreeSet::new();
    for row in &rows {
        let device = row[PARTICIPANT].as_str();
        if row[X].is_empty() {
            let n = results_of(&json, device).filter(|r| r["stimulus"] == row[STIMULUS].as_str()).count();
            assert_eq!(n, 1, "a row on no surface carries its bare stimulus name: {row:?}");
        } else {
            let hits: Vec<(String, u64)> = results_of(&json, device)
                .flat_map(|r| {
                    r["surfaces"].as_array().unwrap().iter().map(move |s| (r["stimulus"].to_string(), s))
                })
                .filter(|(_, s)| s["csv_stimulus"] == row[STIMULUS].as_str())
                .map(|(stim, s)| (stim, s["surface"].as_u64().unwrap()))
                .collect();
            assert_eq!(hits.len(), 1, "a row on a surface names one result and surface: {row:?}");
            if device == two_p {
                seen_surface.insert(hits[0].1);
                let y: f64 = row[X + 1].parse().unwrap();
                let expected_y = if hits[0].1 == 0 { 100.0 } else { 50.0 };
                assert!((y - expected_y).abs() < 5.0, "row {row:?} carries another surface's label");
            }
        }
    }
    assert_eq!(seen_surface, BTreeSet::from([0, 1]), "both surfaces resolved");
    assert!(rows.iter().any(|r| r[STIMULUS] == "Validation 1 (rejected)" && !r[X].is_empty()), "the 'rejected' surface");
    assert!(rows.iter().any(|r| r[STIMULUS] == "Session" && r[KIND] == "SurfaceLoss"), "a row on no surface");
}

/// A `NotClassified` run that crosses surfaces ends there; every `NotClassified` row's samples with surface coordinates are on one surface (a lost one with live coordinates included). A `Fixation` row's classifier-used samples are on its surface; a lost one inside its span does not move its position.
#[test]
fn no_csv_row_holds_samples_of_two_surfaces() {
    let mut trace = Trace::at(T0);
    trace.fixate(0, (100.0, 100.0), 100, 600.0);
    trace.sweep(0, (130.0, 100.0), 3, 600.0);
    trace.sweep(1, (10.0, 100.0), 3, 600.0);
    trace.fixate(1, (120.0, 100.0), 100, 600.0);
    trace.sweep(1, (150.0, 100.0), 2, 600.0);
    // Without re-projection: a row keeping its live surface-0 mm whose pose is not on disk; the classifier never saw it.
    let orphan_ts = trace.t;
    trace.gazes.push(gaze(orphan_ts, 0, Some((5.0, 200.0)), orphan_ts - 1.0));
    trace.t += DT;
    trace.sweep(0, (10.0, 200.0), 2, 600.0);
    trace.fixate(0, (80.0, 200.0), 100, 600.0);
    let device = RecordedDevice::synthetic("Neon", trace.gazes.clone(), trace.poses.clone())
        .with_surfaces(&["Left", "Right"]);
    let session = session_of(vec![device], Vec::new());
    let classified = classify_session(&session, &OfflineFixationConfig::default());
    let (samples, _) = capture_to_samples(trace.gazes.clone(), trace.poses.clone());

    let mut checked = 0;
    for row in classified.rows() {
        if !matches!(row.kind, EyeMovementType::Fixation | EyeMovementType::NotClassified) {
            continue;
        }
        let start = T0 + row.timestamp_ms / 1000.0;
        let end = start + row.duration_ms / 1000.0;
        let on: BTreeSet<u8> = trace
            .gazes
            .iter()
            .filter(|g| g.x_mm.is_some() && g.device_ts.secs() >= start - 1e-6 && g.device_ts.secs() < end - 1e-6)
            .filter_map(|g| g.surface)
            .collect();
        assert!(on.len() <= 1, "{:?} row at {} ms holds surfaces {on:?}", row.kind, row.timestamp_ms);
        checked += 1;
    }
    assert!(classified.rows().iter().any(|r| r.kind == EyeMovementType::NotClassified), "fixture has sweeps");
    assert!(checked > 3);

    // The orphan keeps its typing (`NotClassified`) and is on its own surface 0, not in the surface-1 sweep before it.
    assert!(samples.iter().any(|s| s.lost && s.device_ts.secs() == orphan_ts), "the orphan is lost to the classifier");
    let orphan_ms = (orphan_ts - T0) * 1000.0;
    let row = classified
        .rows()
        .iter()
        .find(|r| r.timestamp_ms <= orphan_ms + 1e-6 && orphan_ms < r.timestamp_ms + r.duration_ms - 1e-6)
        .expect("a row covers the orphan");
    assert_eq!(row.kind, EyeMovementType::NotClassified);
    assert_eq!(row.stimulus, "Session (Left)");
}

/// A row the classifier saw as lost (live coordinates, no pose on disk) on a surface no classified sample is on: the report still has that surface, with no samples, fixations or distance, so a reader's join finds it.
#[test]
fn a_surface_only_lost_rows_are_on_has_a_report_entry() {
    let mut trace = Trace::at(T0);
    trace.fixate(0, (100.0, 100.0), 100, 600.0);
    let orphan_ts = trace.t;
    trace.gazes.push(gaze(orphan_ts, 1, Some((40.0, 40.0)), orphan_ts - 1.0));
    trace.t += DT;
    trace.fixate(0, (200.0, 100.0), 100, 600.0);
    let device = RecordedDevice::synthetic("Neon", trace.gazes.clone(), trace.poses.clone())
        .with_surfaces(&["Left", "Right"]);
    let (rows, json) = files_of(&session_of(vec![device], Vec::new()));

    let session = results_of(&json, "syntheti").find(|r| r["stimulus"] == "Session").unwrap();
    let surfaces = session["surfaces"].as_array().unwrap();
    let right = surfaces.iter().find(|s| s["surface"] == 1).expect("an entry for surface 1");
    assert_eq!(right["csv_stimulus"], "Session (Right)");
    assert_eq!((right["n_samples_usable"].as_u64(), right["n_fixations"].as_u64()), (Some(0), Some(0)));
    assert!(right["viewing_distance_mm"].is_null());
    assert_eq!(right["n_fixations_inside"].as_u64(), Some(0));
    assert_eq!(right["fixation_ms_inside"].as_f64(), Some(0.0));
    let left = surfaces.iter().find(|s| s["surface"] == 0).unwrap();
    let n = session["n_samples"].as_u64().unwrap();
    assert_eq!(left["n_samples_usable"].as_u64(), Some(n - 1), "every sample but the lost one");
    assert!(rows.iter().any(|r| r[STIMULUS] == "Session (Right)" && !r[X].is_empty()), "the orphan's row");
    for row in rows.iter().filter(|r| !r[X].is_empty()) {
        assert!(surfaces.iter().any(|s| s["csv_stimulus"] == row[STIMULUS].as_str()), "{row:?} joins");
    }
}

/// Lost samples at a stimulus's edges still bound it: `device_start`/`device_end` are the first/last gaze, not the first/last usable.
#[test]
fn a_stimulus_bounds_include_its_lost_samples() {
    let mut trace = Trace::at(T0);
    trace.unregistered(3);
    trace.fixate(0, (100.0, 100.0), 100, 600.0);
    trace.unregistered(3);
    let (samples, _) = capture_to_samples(trace.gazes.clone(), trace.poses.clone());
    let first = samples.first().unwrap();
    let last = samples.last().unwrap();
    assert!(first.lost && last.lost, "fixture: both ends lost");
    let usable: Vec<f64> = samples.iter().filter(|s| !s.lost).map(|s| s.device_ts.secs()).collect();
    assert_ne!(usable[0], first.device_ts.secs());
    assert_ne!(*usable.last().unwrap(), last.device_ts.secs());

    let device = RecordedDevice::synthetic("Neon", trace.gazes.clone(), trace.poses.clone());
    let (_, json) = files_of(&session_of(vec![device], Vec::new()));
    let session = results_of(&json, "syntheti").find(|r| r["stimulus"] == "Session").unwrap();
    // Ties the guard's path (`capture_to_samples`) to the one the report took.
    assert_eq!(session["n_samples"].as_u64(), Some(trace.gazes.len() as u64));
    assert_eq!(session["device_start"].as_f64(), Some(trace.gazes[0].device_ts.secs()));
    assert_eq!(session["device_end"].as_f64(), Some(trace.gazes.last().unwrap().device_ts.secs()));
}

/// Each device's `Validation n` names that device's own episode and bounds; the stimulus list across devices is ordered by number.
#[test]
fn each_device_result_names_its_own_episode() {
    let a = plain_trace(T0);
    let b = plain_trace(T0);
    let w = |s: f64| T0 + s;
    let j = journal(&[
        (w(0.1), start("ep-a1", 1)),
        (w(0.1), start("ep-b1", 2)),
        (w(0.4), complete("ep-a1")),
        (w(0.45), complete("ep-b1")),
        (w(0.6), start("ep-b2", 2)),
        (w(1.0), complete("ep-b2")),
    ]);
    let session = session_of(
        vec![
            RecordedDevice::synthetic("Neon A", a.gazes.clone(), a.poses.clone()).with_device_id(1),
            RecordedDevice::synthetic("Neon B", b.gazes.clone(), b.poses.clone()).with_device_id(2),
        ],
        j,
    );
    let (rows, json) = files_of(&session);

    let episodes = |device: &str| -> Vec<(String, Option<String>)> {
        results_of(&json, &of(device))
            .map(|r| (r["stimulus"].as_str().unwrap().to_string(), r["episode_id"].as_str().map(str::to_string)))
            .collect()
    };
    assert_eq!(
        episodes("Neon A"),
        [("Session".to_string(), None), ("Validation 1".to_string(), Some("ep-a1".to_string()))]
    );
    assert_eq!(
        episodes("Neon B"),
        [
            ("Session".to_string(), None),
            ("Validation 1".to_string(), Some("ep-b1".to_string())),
            ("Validation 2".to_string(), Some("ep-b2".to_string())),
        ]
    );
    let b_p = of("Neon B");
    let b1 = results_of(&json, &b_p).find(|r| r["stimulus"] == "Validation 1").unwrap();
    assert_eq!((b1["wall_start"].as_f64(), b1["wall_end"].as_f64()), (Some(w(0.1)), Some(w(0.45))));
    let in_b1: Vec<f64> = b.gazes.iter().map(|g| g.device_ts.secs()).filter(|t| *t >= w(0.1) && *t < w(0.45)).collect();
    assert_eq!(b1["device_start"].as_f64(), in_b1.first().copied());
    assert_eq!(b1["device_end"].as_f64(), in_b1.last().copied());

    let origin = |participant: &str| {
        json["source"].as_array().unwrap().iter().find(|s| s["participant"] == participant).unwrap()
            ["time_origin_device_ts"]
            .as_f64()
            .unwrap()
    };
    for row in &rows {
        let result = results_of(&json, &row[PARTICIPANT]).find(|r| r["stimulus"] == row[STIMULUS].as_str()).unwrap();
        let abs = origin(&row[PARTICIPANT]) + row[TIMESTAMP].parse::<f64>().unwrap() / 1000.0;
        let (lo, hi) = (result["device_start"].as_f64().unwrap(), result["device_end"].as_f64().unwrap());
        assert!(abs >= lo - 0.05e-3 && abs <= hi + 0.05e-3, "row {row:?} at {abs} outside [{lo}, {hi}]");
    }

    let config = OfflineFixationConfig::default();
    let classified = classify_session(&session, &config);
    assert_eq!(stimulus_names(classified.results()), ["Session", "Validation 1", "Validation 2"]);
}

fn named(device: &str, stimulus: &str, validation_number: Option<u32>) -> StimulusResult {
    StimulusResult {
        device: device.into(),
        participant: device.into(),
        stimulus: stimulus.into(),
        episode_id: None,
        validation_number,
        verdict: None,
        wall_start: None,
        wall_end: None,
        window_clock: None,
        device_start: None,
        device_end: None,
        surfaces: Vec::new(),
        n_samples: 0,
        n_fixations: 0,
        ms_by_type: MsByType::default(),
        reproject: None,
        fixation_durations_ms: Vec::new(),
        fixation_inside: Vec::new(),
    }
}

#[test]
fn stimulus_names_order_by_number_with_rejected_in_place() {
    let results = [
        named("d", "Validation 10", Some(10)),
        named("d", "Session", None),
        named("d", "Validation 2 (rejected)", Some(2)),
        named("d", "Validation 1", Some(1)),
        named("d", "Session", None),
        named("e", "Validation 2", Some(2)),
    ];
    assert_eq!(
        stimulus_names(&results),
        ["Session", "Validation 1", "Validation 2 (rejected)", "Validation 2", "Validation 10"]
    );
}

/// The order is the carried number's, never the name's: a rejected result whose name no longer parses keeps its number's place, a renamed one too, two devices' number-1 names stay in first-seen order, an unnumbered non-session result comes last. Each name once across devices.
#[test]
fn stimulus_names_order_by_the_carried_number_not_the_name() {
    let results = [
        named("B", "free_use", None),
        named("A", "Episode B", Some(3)),
        named("A", "~~ rewritten ~~", Some(2)),
        named("B", "Validation 1 (rejected)", Some(1)),
        named("A", "Validation 1", Some(1)),
        named("C", "Validation 1 (rejected)", Some(1)),
        named("B", "Session", None),
        named("A", "Session", None),
    ];
    assert_eq!(
        stimulus_names(&results),
        ["Session", "Validation 1 (rejected)", "Validation 1", "~~ rewritten ~~", "Episode B", "free_use"]
    );
}

/// A surface's count is its usable (non-lost) samples, named apart from the result's `n_samples` (every sample): summed over surfaces plus the lost ones (tracker-invalid, and valid with no pose to anchor them) it is the total; the written report has no `surfaces[].n_samples`.
#[test]
fn report_names_a_surfaces_usable_samples_apart_from_the_stimulus_total() {
    // Poses for the first second only; gaze for two. Identity camera, pose 600 mm away: x_mm = x_px * 600.
    let poses: Vec<PoseRow> =
        (0..30).map(|f| pose(T0 + f64::from(f) / 30.0, 0, 600.0)).collect();
    let n_invalid = 20;
    let gazes: Vec<GazeRow> = (0..400)
        .map(|i| {
            let t = T0 + i as f64 * DT;
            let (jx, jy) = jitter(i);
            let mut g = gaze(t, 0, Some((60.0 + jx, 30.0 + jy)), T0);
            g.x_px = (60.0 + jx) / 600.0;
            g.y_px = (30.0 + jy) / 600.0;
            if (50..50 + n_invalid).contains(&i) {
                g.valid = Some(false);
                (g.x_mm, g.y_mm, g.x_norm, g.y_norm) = (None, None, None, None);
            }
            g
        })
        .collect();
    let device =
        RecordedDevice::synthetic("Neon", gazes, poses).with_k_inverse(nalgebra::Matrix3::identity());
    let session = session_of(vec![device], Vec::new());
    let config = OfflineFixationConfig::default();
    let classified = classify_session(&session, &config);
    let result = &classified.results()[0];
    let stats = result.reproject.clone().expect("re-projection ran");

    assert_eq!(stats.tracker_invalid, n_invalid, "fixture: tracker-invalid samples");
    assert!(stats.unanchored > 0, "fixture: tracker-valid samples with no pose: {stats:?}");
    let lost = stats.tracker_invalid + stats.unanchored;
    let usable: usize = result.surfaces.iter().map(|s| s.n_samples_usable).sum();
    assert!(usable > 0, "fixture: usable samples");
    assert_eq!(usable + lost, result.n_samples, "usable + lost is every sample of the stimulus");
    assert!(usable < result.n_samples);

    let json = serde_json::to_value(Report::build(&session, &config, &classified)).unwrap();
    for r in json["results"].as_array().unwrap() {
        assert!(r.get("n_samples").is_some(), "the result keeps its total");
        for s in r["surfaces"].as_array().unwrap() {
            assert!(s.get("n_samples").is_none(), "no surfaces[].n_samples: {s}");
            assert!(s.get("n_samples_usable").is_some());
        }
    }
}

/// Each stimulus states the scene lag it was re-anchored at, where it came from, the episode that measured it and the newer measurements left unused. Neon A measures 30 ms (ep-1) then 45 ms (ep-2), both after the `Session` start: `Session` and `Validation 1` apply ep-1's backwards, `Validation 2` (started between the rows) takes it as measured, never its own. Neon B measured nothing: zero, none.
#[test]
fn the_report_states_the_scene_lag_each_stimulus_was_reprojected_at() {
    type Lag = (String, f64, String, Option<String>, u64);
    let a = plain_trace(T0);
    let b = plain_trace(T0);
    let w = |s: f64| T0 + s;
    let lag = |ep: &str, lag_ms: f64| JournalEvent::SceneLagApplied {
        device_id: 1,
        episode_id: ep.into(),
        lag_ms,
        ci_low_ms: lag_ms - 2.0,
        ci_high_ms: lag_ms + 2.0,
    };
    let j = journal(&[
        (w(0.5), start("ep-1", 1)),
        (w(0.8), lag("ep-1", 30.0)),
        (w(0.8), complete("ep-1")),
        (w(1.0), start("ep-2", 1)),
        (w(1.3), lag("ep-2", 45.0)),
        (w(1.3), complete("ep-2")),
    ]);
    let identity = nalgebra::Matrix3::identity();
    let session = session_of(
        vec![
            RecordedDevice::synthetic("Neon A", a.gazes.clone(), a.poses.clone())
                .with_device_id(1)
                .with_k_inverse(identity),
            RecordedDevice::synthetic("Neon B", b.gazes.clone(), b.poses.clone())
                .with_device_id(2)
                .with_k_inverse(identity),
        ],
        j,
    );
    let (_rows, json) = files_of(&session);

    let lags = |device: &str| -> Vec<Lag> {
        results_of(&json, &of(device))
            .map(|r| {
                let rp = &r["reproject"];
                (
                    r["stimulus"].as_str().unwrap().to_string(),
                    rp["scene_lag_ms"].as_f64().expect("scene_lag_ms written"),
                    rp["scene_lag_source"].as_str().expect("scene_lag_source written").to_string(),
                    rp["scene_lag_episode_id"].as_str().map(str::to_string),
                    rp["scene_lag_unused_rows"].as_u64().expect("scene_lag_unused_rows written"),
                )
            })
            .collect()
    };
    let row = |s: &str, ms: f64, src: &str, ep: Option<&str>, unused: u64| -> Lag {
        (s.to_string(), ms, src.to_string(), ep.map(str::to_string), unused)
    };
    assert_eq!(
        lags("Neon A"),
        [
            row("Session", 30.0, "first_measured_later", Some("ep-1"), 1),
            row("Validation 1", 30.0, "first_measured_later", Some("ep-1"), 0),
            row("Validation 2", 30.0, "measured_before", Some("ep-1"), 0),
        ]
    );
    assert_eq!(lags("Neon B"), [row("Session", 0.0, "none", None, 0)], "another device's lag never applies");
    for device in ["Neon A", "Neon B"] {
        assert!(lags(device).iter().all(|l| l.2 != "given"), "the fixation path never writes source given");
    }
    assert_eq!(json["schema_version"], crate::fixations::report::REPORT_SCHEMA_VERSION);
}
