//! The revision guard's goldens (`analysis::golden`): the offline analyses' output on fixed recordings, each stamped with the revision it was blessed at. A rule change that moves any must bump `FIXATIONS_REVISION` or `DELIVERY_REVISION`.
//!
//! Fixations: `fixations.csv` byte for byte and `fixations.report.json` via [`Golden::reduce_report`], for one surface with an extent, a validation episode and operator segments; a re-projected session; a two-surface seam. Delivery: the report's numbers on a session with every segment and the anchor columns planted.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::delivery::tests::synthetic_session::SyntheticSession;
use super::fixations::report::Report;
use super::fixations::OfflineFixationConfig;
use super::golden::Golden;
use super::provenance::{DELIVERY_REVISION, FIXATIONS_REVISION};
use super::tests::{every_row_type_trace, gaze_row, jitter, pose_row, temp_dir, write_zst_jsonl};
use gazedeck_core::clock::DeviceTime;
use gazedeck_core::recording_format::{GazeRow, JournalEvent, PoseRow};

const T0: f64 = 1_790_000_000.0;
const DT: f64 = 1.0 / 200.0;
const D: f64 = 600.0;
/// The identity camera: a pixel is the ray's x/z, y/z.
const IDENTITY_K: [f64; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

/// A session directory: one device (id 7) whose manifest entry adds `device` (surfaces, calibration), rows with `wall_ts` = `device_ts`, the journal.
fn write_dir(dir: &Path, device: &Value, gazes: &[GazeRow], poses: &[PoseRow], journal: &[(f64, JournalEvent)]) {
    let device_dir = dir.join("devices").join("pupil-neon-1");
    std::fs::create_dir_all(&device_dir).unwrap();
    let g: Vec<(u64, f64, GazeRow)> =
        gazes.iter().enumerate().map(|(i, g)| (i as u64, g.device_ts.secs(), g.clone())).collect();
    write_zst_jsonl(&device_dir.join(gazedeck_core::recording_format::GAZES_FILE), &g);
    let p: Vec<(u64, f64, PoseRow)> =
        poses.iter().enumerate().map(|(i, p)| (i as u64, p.device_ts.secs(), p.clone())).collect();
    write_zst_jsonl(&device_dir.join(gazedeck_core::recording_format::POSES_FILE), &p);
    let j: Vec<(u64, f64, JournalEvent)> =
        journal.iter().enumerate().map(|(i, (t, e))| (i as u64, *t, e.clone())).collect();
    write_zst_jsonl(&dir.join(gazedeck_core::recording_format::JOURNAL_FILE), &j);
    let mut entry = json!({ "device_id": 7, "label": "Pupil Neon 1", "directory": "pupil-neon-1" });
    for (k, v) in device.as_object().unwrap() {
        entry[k] = v.clone();
    }
    let manifest = json!({
        "session_id": "golden-session", "schema_version": gazedeck_core::recording_format::FORMAT_VERSION, "label": "golden", "started_at": "2026-11-07T00:00:00+00:00",
        "devices": [entry],
    });
    std::fs::write(dir.join("manifest.json"), serde_json::to_string_pretty(&manifest).unwrap()).unwrap();
}

/// One fixation run's files as written, read back before the directory goes.
struct Analysed {
    csv: String,
    samples: String,
    raw_report: Value,
    report: Report,
    /// Surface name to (width, height) mm, from the manifest.
    extents: HashMap<String, (f64, f64)>,
}

fn analysed(dir: &Path) -> Analysed {
    super::run(dir, &OfflineFixationConfig::default()).expect("run");
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
    let manifest: Value = serde_json::from_str(&read("manifest.json")).unwrap();
    let extents = manifest["devices"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|d| d["surfaces"].as_array().cloned().unwrap_or_default())
        .filter_map(|s| Some((s["name"].as_str()?.to_string(), (s["width_mm"].as_f64()?, s["height_mm"].as_f64()?))))
        .collect();
    let out = Analysed {
        csv: read(super::FIXATIONS_CSV),
        samples: read(super::FIXATION_SAMPLES_CSV),
        raw_report: serde_json::from_str(&read(super::FIXATIONS_REPORT)).unwrap(),
        report: Report::read(dir).unwrap().expect("report written"),
        extents,
    };
    std::fs::remove_dir_all(dir).ok();
    out
}

/// Run the fixation analysis on `dir` with default settings: the CSV, the samples CSV and reduced report, plus the report for the fixture's own asserts.
fn fixations_of(dir: &Path) -> (String, String, String, Report) {
    let a = analysed(dir);
    (a.csv, a.samples, Golden::reduce_report(a.raw_report), a.report)
}

/// Printed rows tile within participant + stimulus family (`Session` with `Session (<surface>)`, each `Validation n`): printed start + printed duration, summed in tenths, is the next printed start.
fn assert_printed_rows_tile(name: &str, csv: &str) {
    use super::fixations::csv::{records, text_tenths};
    let recs = records(csv);
    let col = |h: &str| recs[0].iter().position(|c| c == h).unwrap();
    let (p, s, ts, dur) = (col("participant"), col("stimulus"), col("timestamp"), col("duration"));
    let family = |r: &Vec<String>| r[s].split(" (").next().unwrap().to_string();
    let tenths = |t: &str| text_tenths(t).unwrap_or_else(|| panic!("{name}: not one decimal: {t}"));
    let mut boundaries = 0;
    for pair in recs[1..].windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if a[p] != b[p] || family(a) != family(b) {
            continue;
        }
        boundaries += 1;
        assert_eq!(tenths(&a[ts]) + tenths(&a[dur]), tenths(&b[ts]), "{name}: {a:?} then {b:?}");
    }
    assert!(boundaries > 0, "{name}: no boundary checked");
}

fn check_fixations(name: &str, csv: &str, samples: &str, report: &str) {
    assert_printed_rows_tile(name, csv);
    let samples_name = format!("fixation_samples_{}.csv", name.strip_prefix("fixations_").unwrap_or(name));
    Golden::assert_all(&[
        Golden::check(&format!("{name}.csv"), csv, FIXATIONS_REVISION, "FIXATIONS_REVISION"),
        Golden::check(&samples_name, samples, FIXATIONS_REVISION, "FIXATIONS_REVISION"),
        Golden::check(&format!("{name}.report.json"), report, FIXATIONS_REVISION, "FIXATIONS_REVISION"),
    ]);
}

fn surface(name: &str, w: f64, h: f64) -> Value {
    json!({ "name": name, "width_mm": w, "height_mm": h })
}

/// One surface 90 x 80 mm, every row type (`every_row_type_trace`: fixations at (10,10), (50,50), (100,10), the last outside the extent). a validation episode cutting through the second and third; a closed and an unclosed operator segment.
fn one_surface_dir() -> PathBuf {
    let dir = temp_dir();
    let journal = [
        (T0 + 0.5, JournalEvent::SegmentStart { kind: "trial".into() }),
        (T0 + 1.2, JournalEvent::SegmentEnd { kind: "trial".into() }),
        (T0 + 1.3, JournalEvent::ValidationStart { episode_id: "ep-1".into(), device_id: 7 }),
        (T0 + 2.0, JournalEvent::SegmentStart { kind: "free_use".into() }),
        (T0 + 2.6, JournalEvent::ValidationComplete { episode_id: "ep-1".into() }),
    ];
    write_dir(&dir, &json!({ "surfaces": [surface("Screen", 90.0, 80.0)] }), &every_row_type_trace(), &[pose_row(0.0)], &journal);
    // One target matched, one not: the report's verdict pins the verdict rule to this revision.
    let mut artefact: Value =
        serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/validation_artefact.json"))).unwrap();
    artefact["episode_id"] = json!("ep-1");
    artefact["device"]["targets"][1]["matched_fixation"] = json!(false);
    gazedeck_core::validation::ValidationArtefact::parse(&artefact.to_string()).unwrap().write(&dir).unwrap();
    dir
}

#[test]
fn one_surface_fixations_csv_matches_the_golden_file() {
    let (csv, samples, reduced, report) = fixations_of(&one_surface_dir());

    for kind in ["Fixation", "NotClassified", "TrackingLoss", "SurfaceLoss"] {
        assert!(csv.contains(&format!(",{kind},")), "the golden trace exercises {kind}");
    }
    assert!(csv.lines().any(|l| l.starts_with("Validation 1,")), "a second stimulus");
    let column_5: Vec<String> = super::fixations::csv::records(&csv).into_iter().skip(1).map(|r| r[5].clone()).filter(|c| !c.is_empty()).collect();
    assert!(column_5.is_empty(), "column 5 stays empty: edited in GazePlotter");
    let session = report.results.iter().find(|r| r.stimulus == "Session").unwrap();
    let inside = session.surfaces[0].n_fixations_inside.expect("the extent is known");
    assert!(inside > 0 && inside < session.n_fixations, "inside and outside fixations: {inside} of {}", session.n_fixations);
    assert_eq!(report.operator_segments.len(), 2);
    check_fixations("fixations_one_surface", &csv, &samples, &reduced);
}

/// The surface's origin in the camera at `t`: the head sways and nods, so the tags move in the image throughout.
fn sway(t: f64) -> (f64, f64) {
    let tau = t - T0;
    (-150.0 + 40.0 * (std::f64::consts::TAU * 0.4 * tau).sin(), -100.0 + 15.0 * (std::f64::consts::TAU * 0.3 * tau).cos())
}

/// A gaze row looking at surface point `s` at `t` through the identity camera; live mm is the point itself, live pose the frame before.
fn looking_at(t: f64, s: (f64, f64)) -> GazeRow {
    let (tx, ty) = sway(t);
    GazeRow {
        surface: Some(0),
        x_px: (tx + s.0) / D,
        y_px: (ty + s.1) / D,
        used_pose_device_ts: Some(DeviceTime(T0 + ((t - T0) * 30.0).floor() / 30.0)),
        ..gaze_row(t, s.0, s.1)
    }
}

/// [`reprojected_with`] under a 20 ms scene lag carried from an earlier recording.
fn reprojected_dir() -> PathBuf {
    reprojected_with(&[(T0 - 1.0, JournalEvent::SceneLagInForce { device_id: 7, lag_ms: 20.0, episode_id: Some("ep-0".into()) })])
}

/// Recorded intrinsics and a moving pose stream across the gaze, so `reproject` re-anchors every sample: three fixations on a 300 x 200 mm wall, a 200 ms pose gap inside the second, poses ending 150 ms before the gaze (holds, then no anchor).
fn reprojected_with(journal: &[(f64, JournalEvent)]) -> PathBuf {
    let mut gazes = Vec::new();
    let mut t = T0;
    let mut i = 0usize;
    let targets = [(60.0, 50.0), (150.0, 100.0), (240.0, 150.0)];
    for (k, &(x, y)) in targets.iter().enumerate() {
        for _ in 0..200 {
            let (jx, jy) = jitter(i, 3.0);
            gazes.push(looking_at(t, (x + jx, y + jy)));
            t += DT;
            i += 1;
        }
        if let Some(&(nx, ny)) = targets.get(k + 1) {
            for step in 1..=4 {
                let a = f64::from(step) / 5.0;
                gazes.push(looking_at(t, (x + a * (nx - x), y + a * (ny - y))));
                t += DT;
                i += 1;
            }
        }
    }
    let end = t;
    let gap = (T0 + 1.5, T0 + 1.7);
    let poses: Vec<PoseRow> = (0..)
        .map(|f| T0 - 0.1 + f64::from(f) / 30.0)
        .take_while(|&pt| pt < end - 0.15)
        .filter(|&pt| !(gap.0..gap.1).contains(&pt))
        .map(|pt| {
            let (tx, ty) = sway(pt);
            PoseRow { tvec: Some([tx, ty, D]), ..pose_row(pt) }
        })
        .collect();
    let device = json!({
        "calibration": { "camera_matrix_row_major": IDENTITY_K },
        "surfaces": [surface("Wall", 300.0, 200.0)],
    });
    let dir = temp_dir();
    write_dir(&dir, &device, &gazes, &poses, journal);
    dir
}

#[test]
fn reprojected_fixations_csv_matches_the_golden_file() {
    let (csv, samples, reduced, report) = fixations_of(&reprojected_dir());

    let session = report.results.iter().find(|r| r.stimulus == "Session").unwrap();
    let stats = session.reproject.as_ref().expect("reproject ran");
    assert!(stats.interpolated > 0 && stats.held > 0 && stats.unanchored > 0, "bracket, hold, none: {stats:?}");
    assert_eq!(stats.scene_lag_ms, Some(20.0), "the lag shifts every sample");
    assert!(session.n_fixations >= 3, "the three fixations: {}", session.n_fixations);
    check_fixations("fixations_reprojected", &csv, &samples, &reduced);
}

/// Second recording on one activation: 20 ms carried in, its own nod (31 ms) mid-Session. Every stimulus reads the own nod: Session retroactively, a validation after the nod as measured before it.
#[test]
fn a_session_with_its_own_nod_reanalyses_at_its_own_lag() {
    use super::reproject::SceneLagSource;
    let nod = T0 + 2.0;
    let journal = [
        (T0 - 1.0, JournalEvent::SceneLagInForce { device_id: 7, lag_ms: 20.0, episode_id: Some("earlier".into()) }),
        (nod, JournalEvent::SceneLagApplied { device_id: 7, episode_id: "here".into(), lag_ms: 31.0, ci_low_ms: 29.0, ci_high_ms: 33.0 }),
        (T0 + 2.3, JournalEvent::ValidationStart { episode_id: "after".into(), device_id: 7 }),
        (T0 + 2.9, JournalEvent::ValidationComplete { episode_id: "after".into() }),
    ];
    let (_, _, _, report) = fixations_of(&reprojected_with(&journal));

    let session = report.results.iter().find(|r| r.stimulus == "Session").unwrap();
    let start = session.wall_start.expect("Session wall_start");
    assert!(nod > start + 0.5, "the nod falls inside the Session, after its start: {nod} vs {start}");
    let stats = session.reproject.as_ref().expect("reproject ran");
    assert_eq!(stats.scene_lag_source, Some(SceneLagSource::FirstMeasuredLater));
    assert_eq!(stats.scene_lag_ms, Some(31.0));
    assert_eq!(stats.scene_lag_episode_id.as_deref(), Some("here"));
    assert_eq!(stats.scene_lag_unused_rows, Some(0));

    let after = report.results.iter().find(|r| r.episode_id.as_deref() == Some("after")).expect("the validation stimulus");
    assert!(after.wall_start.unwrap() > nod);
    let stats = after.reproject.as_ref().expect("reproject ran");
    assert_eq!((stats.scene_lag_source, stats.scene_lag_ms), (Some(SceneLagSource::MeasuredBefore), Some(31.0)));
}

/// Two 300 x 200 mm surfaces side by side, 10 mm bezel (camera X -150..150 and 160..460), 600 mm away: a fixation on the left, seam noise (7 samples past the left edge, 2 ranked on the right, repeated), a fixation on the right (`classify_seam_tests.rs`).
fn two_surface_dir() -> PathBuf {
    let left_x = |s: u8| if s == 0 { -150.0 } else { 160.0 };
    let mut xs: Vec<f64> = vec![0.0; 200];
    for _ in 0..40 {
        xs.extend([152.0; 7]);
        xs.extend([157.0; 2]);
    }
    xs.extend([300.0; 200]);
    let frame = |t: f64| T0 + ((t - T0) * 30.0).floor() / 30.0;
    let gazes: Vec<GazeRow> = xs
        .iter()
        .enumerate()
        .map(|(i, &x0)| {
            let x = x0 + jitter(i, 1.2).0;
            let t = T0 + i as f64 * DT;
            let s = u8::from(x >= 155.0);
            GazeRow {
                surface: Some(s),
                x_px: x / D,
                y_px: 0.0,
                used_pose_device_ts: Some(DeviceTime(frame(t))),
                ..gaze_row(t, x - left_x(s), 100.0)
            }
        })
        .collect();
    let frames = (xs.len() as f64 * DT * 30.0).ceil() as usize + 2;
    let poses: Vec<PoseRow> = (0..frames)
        .flat_map(|f| {
            (0..2u8).map(move |s| PoseRow {
                surface: s,
                tvec: Some([if s == 0 { -150.0 } else { 160.0 }, -100.0, D]),
                ..pose_row(T0 + f as f64 / 30.0)
            })
        })
        .collect();
    let device = json!({
        "calibration": { "camera_matrix_row_major": IDENTITY_K },
        "surfaces": [surface("Left", 300.0, 200.0), surface("Right", 300.0, 200.0)],
    });
    let dir = temp_dir();
    write_dir(&dir, &device, &gazes, &poses, &[]);
    dir
}

#[test]
fn two_surface_fixations_csv_matches_the_golden_file() {
    let (csv, samples, reduced, report) = fixations_of(&two_surface_dir());

    let session = report.results.iter().find(|r| r.stimulus == "Session").unwrap();
    assert_eq!(session.surfaces.len(), 2, "both surfaces hold samples");
    assert!(session.surfaces.iter().any(|s| s.n_samples_moved.unwrap_or(0) > 0), "the seam moved samples");
    check_fixations("fixations_two_surface", &csv, &samples, &reduced);
}

/// One surface, three 1 s fixations 200 Hz with 4-row saccades, about 2 % single rows dropped (hashed, never two adjacent) and three holes: 40 ms inside the first fixation, 150 ms over the first saccade, 100 ms at the end of the second fixation. Grid fill, hole typing and fixation spans across holes on a golden (the other fixtures have no hole in (1.5 interval, 250 ms]).
fn scattered_drops_dir() -> PathBuf {
    let (inside, saccade, late) = ((0.5, 0.54), (1.0, 1.15), (1.92, 2.02));
    let in_hole = |tau: f64| [inside, saccade, late].iter().any(|&(a, b)| tau > a + 1e-9 && tau < b - 1e-9);
    let mut gazes = Vec::new();
    let mut i = 0usize;
    let mut dropped_prev = false;
    let mut push = |gazes: &mut Vec<GazeRow>, i: &mut usize, x: f64, y: f64| {
        let tau = *i as f64 * DT;
        let draw = ((*i as f64 * 7.919).sin() * 31337.77).fract().abs();
        let drop = !dropped_prev && draw < 0.02;
        dropped_prev = drop;
        if !drop && !in_hole(tau) {
            gazes.push(gaze_row(T0 + tau, x, y));
        }
        *i += 1;
    };
    let targets = [(10.0, 10.0), (50.0, 50.0), (80.0, 20.0)];
    for (k, &(x, y)) in targets.iter().enumerate() {
        for _ in 0..200 {
            let (jx, jy) = jitter(i, 2.0);
            push(&mut gazes, &mut i, x + jx, y + jy);
        }
        if let Some(&(nx, ny)) = targets.get(k + 1) {
            for step in 1..=4 {
                let a = f64::from(step) / 5.0;
                push(&mut gazes, &mut i, x + a * (nx - x), y + a * (ny - y));
            }
        }
    }
    let dir = temp_dir();
    write_dir(&dir, &json!({ "surfaces": [surface("Screen", 90.0, 80.0)] }), &gazes, &[pose_row(0.0)], &[]);
    dir
}

#[test]
fn scattered_drop_fixations_csv_matches_the_golden_file() {
    let inside = (0.5, 0.54);
    let (csv, samples, reduced, _) = fixations_of(&scattered_drops_dir());

    // (kind, start ms, end ms) per row.
    let rows: Vec<(String, f64, f64)> = super::fixations::csv::records(&csv)
        .into_iter()
        .skip(1)
        .map(|c| {
            let (ts, dur): (f64, f64) = (c[2].parse().unwrap(), c[3].parse().unwrap());
            (c[4].to_string(), ts, ts + dur)
        })
        .collect();
    let of = |kind: &'static str| rows.iter().filter(move |r| r.0 == kind);
    assert!(of("TrackingLoss").count() >= 1, "a hole outside a fixation is TrackingLoss:\n{csv}");
    for (_, a0, a1) in of("TrackingLoss") {
        for (_, f0, f1) in of("Fixation") {
            assert!(a1 <= f0 || a0 >= f1, "TrackingLoss [{a0}, {a1}) overlaps Fixation [{f0}, {f1})");
        }
    }
    let (h0, h1) = (inside.0 * 1000.0, inside.1 * 1000.0);
    assert!(of("Fixation").any(|(_, f0, f1)| *f0 < h0 && *f1 > h1), "the hole inside the first fixation stays fixation time:\n{csv}");
    check_fixations("fixations_scattered_drops", &csv, &samples, &reduced);
}

/// The delivery report's numbers (`Golden::reduce_report`) on the planted session with anchor and no-projection columns on every tenth row.
#[test]
fn delivery_report_matches_the_golden_file() {
    let s = SyntheticSession::write(true);
    let summary = super::delivery::run(&s.base).expect("delivery run");
    let raw: Value = serde_json::from_slice(&std::fs::read(&summary.report_path).unwrap()).unwrap();
    std::fs::remove_dir_all(&s.base).ok();

    let anchor = &raw["devices"][0]["anchor"];
    for k in ["bracket_span_ms", "hold_age_ms", "carry_age_ms", "carried_deg"] {
        assert!(anchor[k].is_object(), "the fixture exercises {k}: {anchor}");
    }
    let split = &anchor["no_projection"];
    for k in ["stale", "lead", "tracker_invalid", "no_anchor"] {
        assert!(split[k]["n"].as_u64().unwrap() > 0, "the fixture exercises {k}: {split}");
    }
    let reduced = Golden::reduce_report(raw);
    Golden::assert_all(&[Golden::check("delivery_report.json", &reduced, DELIVERY_REVISION, "DELIVERY_REVISION")]);
}

/// The four fixation goldens' inputs.
type Fixture = (&'static str, fn() -> PathBuf);
const GOLDEN_FIXTURES: [Fixture; 4] = [
    ("one_surface", one_surface_dir),
    ("reprojected", reprojected_dir),
    ("two_surface", two_surface_dir),
    ("scattered_drops", scattered_drops_dir),
];

/// Inside per `Fixation` row of `fixations_csv`, file order, from the two files alone: N = that id's rows of `samples_csv` (none: N 0, not inside), extent by surface name, closed interval, `2n >= N`; empty surface or unknown extent: `None`.
/// Outer `None`: a sample within 0.0005 mm of an edge, where the file's 3 decimals cannot decide the side.
pub(crate) fn inside_from_fixation_samples(
    fixations_csv: &str,
    samples_csv: &str,
    extent: &dyn Fn(&str) -> Option<(f64, f64)>,
) -> Vec<Option<Option<bool>>> {
    use super::fixations::csv::records;
    const ROUNDING_MM: f64 = 0.0005;
    let col = |h: &[String], name: &str| h.iter().position(|c| c == name).unwrap_or_else(|| panic!("no {name} column"));
    let samples = records(samples_csv);
    let (sh, srows) = samples.split_first().expect("samples header");
    let (sp, sid, sx, sy) = (col(sh, "participant"), col(sh, "fixation_id"), col(sh, "x_mm"), col(sh, "y_mm"));
    let mut by_id: HashMap<(&str, &str), Vec<(f64, f64)>> = HashMap::new();
    for r in srows {
        by_id.entry((&r[sp], &r[sid])).or_default().push((r[sx].parse().unwrap(), r[sy].parse().unwrap()));
    }
    let fixations = records(fixations_csv);
    let (fh, frows) = fixations.split_first().expect("fixations header");
    let (fp, fid, kind, surface) =
        (col(fh, "participant"), col(fh, "fixation_id"), col(fh, "eyemovementtype"), col(fh, "surface"));
    frows
        .iter()
        .filter(|r| r[kind] == "Fixation")
        .map(|r| {
            let Some((w, h)) = (!r[surface].is_empty()).then(|| extent(&r[surface])).flatten() else {
                return Some(None);
            };
            let points = by_id.get(&(r[fp].as_str(), r[fid].as_str())).map_or(&[][..], Vec::as_slice);
            if points.iter().any(|&(x, y)| [x, x - w, y, y - h].iter().any(|d| d.abs() <= ROUNDING_MM)) {
                return None;
            }
            let inside = points.iter().filter(|&&(x, y)| (0.0..=w).contains(&x) && (0.0..=h).contains(&y)).count();
            Some(Some(!points.is_empty() && 2 * inside >= points.len()))
        })
        .collect()
}

/// The samples file reproduces the report's inside verdict for every Fixation row of every golden.
#[test]
fn inside_from_fixation_samples_matches_the_report() {
    for (name, fixture) in GOLDEN_FIXTURES {
        let a = analysed(&fixture());
        let expected: Vec<Option<bool>> = a.report.results.iter().flat_map(|r| r.fixation_inside.iter().copied()).collect();
        let from_file = inside_from_fixation_samples(&a.csv, &a.samples, &|s| a.extents.get(s).copied());
        assert!(from_file.iter().all(Option::is_some), "{name}: a sample within 0.0005 mm of an edge");
        let from_file: Vec<Option<bool>> = from_file.into_iter().flatten().collect();
        assert_eq!(from_file, expected, "{name}");
        assert!(expected.iter().any(|v| v.is_some()), "{name}: a known extent");
    }
}

/// Every samples row lies in the time span of the Fixation row with its participant and id, ascending per id: an id on the wrong row fails here even when every fixation is inside.
fn check_samples_within_rows(name: &str, a: &Analysed) {
    use super::fixations::csv::records;
    let origin: HashMap<&str, f64> =
        a.report.source.iter().filter_map(|s| Some((s.participant.as_str(), s.time_origin_device_ts?))).collect();
    let col = |recs: &[Vec<String>], h: &str| recs[0].iter().position(|c| c == h).unwrap_or_else(|| panic!("{name}: no {h} column"));
    let fixations = records(&a.csv);
    let (fp, fts, fdur, fkind, fid) = (
        col(&fixations, "participant"),
        col(&fixations, "timestamp"),
        col(&fixations, "duration"),
        col(&fixations, "eyemovementtype"),
        col(&fixations, "fixation_id"),
    );
    let mut span: HashMap<(String, String), (f64, f64)> = HashMap::new();
    for r in &fixations[1..] {
        if r[fkind] == "Fixation" {
            let (ts, dur): (f64, f64) = (r[fts].parse().unwrap(), r[fdur].parse().unwrap());
            assert!(span.insert((r[fp].clone(), r[fid].clone()), (ts, ts + dur)).is_none(), "{name}: id {} twice", r[fid]);
        }
    }
    let samples = records(&a.samples);
    assert!(samples.len() > 1, "{name}: samples written");
    let (sp, sid, sts) = (col(&samples, "participant"), col(&samples, "fixation_id"), col(&samples, "device_ts"));
    let mut last: HashMap<(String, String), f64> = HashMap::new();
    for r in &samples[1..] {
        let key = (r[sp].clone(), r[sid].clone());
        let (t0, t1) = span.get(&key).copied().unwrap_or_else(|| panic!("{name}: samples id {key:?} names no Fixation row"));
        let t: f64 = r[sts].parse().unwrap();
        let ms = (t - origin[r[sp].as_str()]) * 1000.0;
        assert!(ms >= t0 - 0.1 && ms <= t1 + 0.1, "{name}: sample at {ms} ms outside its row {key:?} [{t0}, {t1}]");
        if let Some(prev) = last.insert(key.clone(), t) {
            assert!(t > prev, "{name}: {key:?} not ascending");
        }
    }
}

#[test]
fn fixation_samples_lie_within_their_fixation_row() {
    for (name, fixture) in GOLDEN_FIXTURES {
        check_samples_within_rows(name, &analysed(&fixture()));
    }
    // Session and its Validation slice: the same device time under two ids, each sample in its own row.
    let dir = temp_dir();
    let mut gazes = Vec::new();
    for (k, &(x, y)) in [(60.0, 50.0), (150.0, 100.0)].iter().enumerate() {
        for i in 0..200 {
            let n = k * 204 + i;
            let (jx, jy) = jitter(n, 2.0);
            gazes.push(gaze_row(T0 + n as f64 * DT, x + jx, y + jy));
        }
        for step in 1..=4 {
            gazes.push(gaze_row(T0 + (k * 204 + 200 + step) as f64 * DT, 200.0 + 20.0 * step as f64, 150.0));
        }
    }
    let journal = [
        (T0 + 1.2, JournalEvent::ValidationStart { episode_id: "ep-1".into(), device_id: 7 }),
        (T0 + 1.8, JournalEvent::ValidationComplete { episode_id: "ep-1".into() }),
    ];
    write_dir(&dir, &json!({ "surfaces": [surface("Wall", 300.0, 200.0)] }), &gazes, &[pose_row(0.0)], &journal);
    let a = analysed(&dir);
    assert!(a.csv.lines().any(|l| l.starts_with("Validation 1,") && l.contains(",Fixation,")), "a sliced fixation:\n{}", a.csv);
    check_samples_within_rows("two_stimulus", &a);
}

/// The samples file is written before the report: when it fails, the run names its path and no report says the run stands.
#[test]
fn a_failed_samples_write_leaves_no_report() {
    let dir = one_surface_dir();
    super::run(&dir, &OfflineFixationConfig::default()).expect("first run");
    let blocked = dir.join(super::FIXATION_SAMPLES_CSV);
    std::fs::remove_file(&blocked).unwrap();
    std::fs::create_dir(&blocked).unwrap();
    let err = super::run(&dir, &OfflineFixationConfig::default()).err().expect("the samples write fails");
    let report_exists = dir.join(super::FIXATIONS_REPORT).exists();
    let read = Report::read(&dir);
    std::fs::remove_dir_all(&dir).ok();
    assert!(err.to_string().contains(&blocked.display().to_string()), "{err}");
    assert!(!report_exists, "no report beside a failed samples file");
    assert!(matches!(read, Ok(None)), "reads as not analysed");
}

/// One `fixations.csv` row of the `Session` stimulus family (`Session`, or `Session (<surface>)` in a multi-surface study).
struct SessionRow {
    participant: String,
    ms: f64,
    duration: f64,
    kind: String,
    id: String,
}

fn session_family_rows(csv: &str) -> Vec<SessionRow> {
    let recs = super::fixations::csv::records(csv);
    let col = |h: &str| recs[0].iter().position(|c| c == h).unwrap();
    let (stim, p, ts, dur, kind, id) =
        (col("stimulus"), col("participant"), col("timestamp"), col("duration"), col("eyemovementtype"), col("fixation_id"));
    recs[1..]
        .iter()
        .filter(|r| r[stim] == "Session" || r[stim].starts_with("Session ("))
        .map(|r| SessionRow {
            participant: r[p].clone(),
            ms: r[ts].parse().unwrap(),
            duration: r[dur].parse().unwrap(),
            kind: r[kind].clone(),
            id: r[id].clone(),
        })
        .collect()
}

/// GazePlotter's documented range join: rows whose `[timestamp - 1, timestamp + duration - 1)` holds the time.
fn range_join<'a>(rows: &'a [SessionRow], participant: &str, origin: f64, t: f64) -> Vec<&'a SessionRow> {
    let ms = (t - origin) * 1000.0;
    rows.iter().filter(|r| r.participant == participant && r.ms - 1.0 <= ms && ms < r.ms + r.duration - 1.0).collect()
}

/// Every samples row and, per fixation, its first sample falls in exactly the Fixation row carrying its id (`Session` family only).
fn check_samples_range_join(name: &str, a: &Analysed) {
    let rows = session_family_rows(&a.csv);
    let origin = a.report.source[0].time_origin_device_ts.expect("origin");
    let recs = super::fixations::csv::records(&a.samples);
    let col = |h: &str| recs[0].iter().position(|c| c == h).unwrap();
    let (p, id, ts) = (col("participant"), col("fixation_id"), col("device_ts"));
    let mut checked = 0;
    for r in &recs[1..] {
        if !rows.iter().any(|s| s.kind == "Fixation" && s.id == r[id] && s.participant == r[p]) {
            continue; // a Validation n fixation
        }
        let hit = range_join(&rows, &r[p], origin, r[ts].parse().unwrap());
        assert!(hit.len() == 1 && hit[0].kind == "Fixation" && hit[0].id == r[id], "{name}: sample {} of fixation {}", r[ts], r[id]);
        checked += 1;
    }
    assert!(checked > 0, "{name}: samples checked");
}

/// The three exports of one recording join: `fixation_samples.csv` `device_ts` is text-identical to `gaze.csv` `time_s` (exact key join), and the documented range join of `fixations.csv` places every gaze row in exactly one row, with a hole and a recording that ends inside a fixation.
#[test]
fn exported_device_times_join_across_files() {
    use crate::export::SampleCsv;

    const T0J: f64 = 1_790_000_000.123_456_7;
    let time = |n: usize| T0J + n as f64 * DT + 0.0002 * ((n * 7919) % 11) as f64 / 5.0 - 0.0002;
    // Two clusters with a saccade between, a 30 ms hole after it, the last cluster running to the end of the recording (its last sample ends on `start + interval`).
    let mut gazes = Vec::new();
    for n in 0..204 {
        let (jx, jy) = jitter(n, 2.0);
        gazes.push(if n < 200 {
            gaze_row(time(n), 60.0 + jx, 50.0 + jy)
        } else {
            gaze_row(time(n), 200.0 + 20.0 * (n - 199) as f64, 150.0)
        });
    }
    for n in 210..410 {
        let (jx, jy) = jitter(n, 2.0);
        gazes.push(gaze_row(time(n), 150.0 + jx, 100.0 + jy));
    }
    let dir = temp_dir();
    write_dir(&dir, &json!({ "surfaces": [surface("Wall", 300.0, 200.0)] }), &gazes, &[pose_row(0.0)], &[]);
    // gaze.csv from the rows as the export reads them back (serde_json may differ from the in-memory f64 by an ulp), written before the analysis removes the directory.
    let session = crate::recorded_session::RecordedSession::open(&dir).unwrap();
    let enveloped = session.devices()[0].gazes();
    let recorded: Vec<f64> = enveloped.iter().map(|g| g.row.device_ts.secs()).collect();
    assert_eq!(recorded.len(), gazes.len());
    let gaze_dir = temp_dir();
    std::fs::create_dir_all(&gaze_dir).unwrap();
    let clock = crate::wall_to_device::WallToDevice::new(&[], enveloped);
    let rows = crate::export::SampleRows { gazes: enveloped, surfaces: &[], journal: &[], device_id: 7, participant: "golden", clock: &clock };
    SampleCsv::write(&rows, &gaze_dir.join("gaze.csv")).unwrap();
    let gaze_csv = std::fs::read_to_string(gaze_dir.join("gaze.csv")).unwrap();
    std::fs::remove_dir_all(&gaze_dir).ok();
    let a = analysed(&dir);

    // Text of gaze.csv as written, parsed back: bit for bit the recorded times.
    let gaze_text: Vec<&str> = gaze_csv.lines().skip(1).map(|l| l.split(',').next().unwrap()).collect();
    assert_eq!(gaze_text.len(), recorded.len());
    for (text, t) in gaze_text.iter().zip(&recorded) {
        assert_eq!(text.parse::<f64>().unwrap().to_bits(), t.to_bits(), "gaze.csv {text}");
    }
    let key: std::collections::HashSet<&str> = gaze_text.iter().copied().collect();
    let samples = super::fixations::csv::records(&a.samples);
    let (sid, sts) = (
        samples[0].iter().position(|c| c == "fixation_id").unwrap(),
        samples[0].iter().position(|c| c == "device_ts").unwrap(),
    );
    let mut per_fixation: HashMap<&str, usize> = HashMap::new();
    for r in &samples[1..] {
        assert!(key.contains(r[sts].as_str()), "device_ts {} has no gaze.csv time_s of that text", r[sts]);
        assert!(recorded.iter().any(|t| t.to_bits() == r[sts].parse::<f64>().unwrap().to_bits()), "{} is no recorded time", r[sts]);
        *per_fixation.entry(r[sid].as_str()).or_default() += 1;
    }
    assert!(per_fixation.values().any(|&n| n >= 50), "a fixation with samples to join: {per_fixation:?}");
    assert!(a.csv.contains(",TrackingLoss,"), "the hole is a row:\n{}", a.csv);

    // Range join: every gaze row in exactly one Session row, the sample before the hole and the last sample included.
    let rows = session_family_rows(&a.csv);
    let participant = a.report.source[0].participant.clone();
    let origin = a.report.source[0].time_origin_device_ts.expect("origin");
    for (n, text) in gaze_text.iter().enumerate() {
        let hit = range_join(&rows, &participant, origin, text.parse().unwrap());
        assert_eq!(hit.len(), 1, "gaze row {n} ({text}) in {} Session rows:\n{}", hit.len(), a.csv);
    }
    let last = range_join(&rows, &participant, origin, *recorded.last().unwrap());
    let final_start = rows.iter().map(|r| r.ms).fold(f64::MIN, f64::max);
    assert_eq!(last[0].ms, final_start, "the last sample is in the last row");
    check_samples_range_join("exported", &a);
}

/// The documented range join holds on every golden fixture too, the two-surface one included (`Session (<surface>)` rows).
#[test]
fn fixation_samples_join_by_time_on_every_golden_fixture() {
    for (name, fixture) in GOLDEN_FIXTURES {
        check_samples_range_join(name, &analysed(&fixture()));
    }
}
