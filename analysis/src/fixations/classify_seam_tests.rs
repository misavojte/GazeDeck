//! A fixation at the seam of two monitors is one fixation, on the surface most of its samples were ranked on.
//!
//! Two 300 x 200 mm surfaces side by side on one wall, 600 mm away, head on, 10 mm bezel between: surface 0 spans camera X -150..150, surface 1 160..460. The identity camera puts a wall point at pixel X/600. Every test re-projects (intrinsics present), so the rank picks each surface.

use super::*;
use crate::reproject::reproject;

const W: f64 = 300.0;
const H: f64 = 200.0;
const D: f64 = 600.0;

fn left_x(surface: u8) -> f64 {
    if surface == 0 { -150.0 } else { 160.0 }
}

/// The rank's choice for camera X on the wall: inside a surface, else the nearer edge (the bezel's middle is 155).
fn ranked(cam_x: f64) -> u8 {
    u8::from(cam_x >= 155.0)
}

/// A gaze trace at camera X `xs[i]` (y mid-surface), `dt` apart, with 30 Hz poses of both surfaces.
fn wall(xs: &[f64], dt: f64) -> (Vec<GazeRow>, Vec<PoseRow>) {
    let frame = |t: f64| T0 + ((t - T0) * 30.0).floor() / 30.0;
    let gazes: Vec<GazeRow> = xs
        .iter()
        .enumerate()
        .map(|(i, &x)| {
            let t = T0 + i as f64 * dt;
            let s = ranked(x);
            GazeRow { x_px: x / D, y_px: 0.0, ..gaze(t, s, Some((x - left_x(s), H / 2.0)), frame(t)) }
        })
        .collect();
    let frames = ((xs.len() as f64 * dt) * 30.0).ceil() as usize + 2;
    let mut poses = Vec::new();
    for f in 0..frames {
        for s in 0..2u8 {
            let mut p = pose(T0 + f as f64 / 30.0, s, D);
            p.tvec = Some([left_x(s), -H / 2.0, D]);
            poses.push(p);
        }
    }
    (gazes, poses)
}

fn device(gazes: &[GazeRow], poses: &[PoseRow]) -> RecordedDevice {
    RecordedDevice::synthetic("Neon", gazes.to_vec(), poses.to_vec())
        .with_k_inverse(nalgebra::Matrix3::identity())
        .with_surface_sizes(&[("Left", W, H), ("Right", W, H)])
}

/// `repeats` x (`a` samples at camera X `xa`, `b` at `xb`), with jitter.
fn alternating(repeats: usize, a: usize, xa: f64, b: usize, xb: f64) -> Vec<f64> {
    let mut xs = Vec::new();
    for _ in 0..repeats {
        for _ in 0..a {
            xs.push(xa + 0.6 * jitter(xs.len()).0);
        }
        for _ in 0..b {
            xs.push(xb + 0.6 * jitter(xs.len()).0);
        }
    }
    xs
}

/// The classifier on the re-projected stimulus with and without the plane lookup: the shipped rule and cut-at-every-change.
fn both_rules(gazes: &[GazeRow], poses: &[PoseRow]) -> (Classified, Classified) {
    let sizes = [SurfaceSize::new(W, H), SurfaceSize::new(W, H)];
    let out = reproject(gazes, poses, &nalgebra::Matrix3::identity(), &sizes, &ReprojectGates::default());
    let mover = |i: usize, s: u8| out.planes.sample_on(s, &out.rows[i]);
    let cfg = I2mcConfig::default();
    {
        let rate = gazedeck_core::validation::gaze_rate::GazeRate::of_samples(&out.samples);
        (classify_per_surface(&out.samples, &cfg, &rate, Some(&mover)), classify_per_surface(&out.samples, &cfg, &rate, None))
    }
}

fn session_result(json: &serde_json::Value) -> &serde_json::Value {
    results_of(json, "syntheti").find(|r| r["stimulus"] == "Session").expect("a Session result")
}

/// Per stimulus: the surfaces' fixations sum to the result's, their samples to its non-lost samples (each once); moved samples count for their surface.
fn assert_counts_add_up(result: &serde_json::Value, non_lost: u64) {
    let surfaces = result["surfaces"].as_array().unwrap();
    let sum = |k: &str| surfaces.iter().map(|s| s[k].as_u64().unwrap()).sum::<u64>();
    assert_eq!(sum("n_fixations"), result["n_fixations"].as_u64().unwrap());
    assert_eq!(sum("n_samples_usable"), non_lost);
    for s in surfaces {
        assert!(s["n_samples_moved"].as_u64().unwrap() <= s["n_samples_usable"].as_u64().unwrap());
    }
}

/// 7 samples 2 mm past surface 0's right edge, then 2 ranked on surface 1 three mm before its left edge, repeated: one fixation and row, on surface 0 (most samples), past its edge so not inside; cut-at-every-change finds none (every run under I2MC's window).
#[test]
fn seam_noise_does_not_split_a_fixation() {
    let (gazes, poses) = wall(&alternating(40, 7, 152.0, 2, 157.0), DT);
    let (v9, v8) = both_rules(&gazes, &poses);
    assert_eq!(v9.fixations.len(), 1);
    assert_eq!(v8.fixations.len(), 0, "pre-v9: 35 ms runs hold no fixation");

    let (rows, json) = files_of(&session_of(vec![device(&gazes, &poses)], Vec::new()));
    let fixations: Vec<&Vec<String>> = rows.iter().filter(|r| r[KIND] == "Fixation").collect();
    assert_eq!(fixations.len(), 1, "one Fixation row");
    assert_eq!(fixations[0][STIMULUS], "Session (Left)");
    let x: f64 = fixations[0][X].parse().unwrap();
    assert!(x > W && x < W + 5.0, "past the edge, not clamped: {x}");

    let result = session_result(&json);
    let left = result["surfaces"].as_array().unwrap().iter().find(|s| s["surface"] == 0).unwrap();
    assert_eq!(left["n_fixations"].as_u64(), Some(1));
    assert_eq!(left["n_fixations_inside"].as_u64(), Some(0));
    assert!(left["n_samples_moved"].as_u64().unwrap() > 0, "surface 1's seam samples moved in");
    assert_counts_add_up(result, result["n_samples"].as_u64().unwrap());
}

/// 300 ms pieces, long enough for cut-at-every-change to find a fixation in each: it splits one look into ten, the shipped rule keeps one.
#[test]
fn seam_noise_between_longer_pieces_is_still_one_fixation() {
    let (gazes, poses) = wall(&alternating(10, 60, 152.0, 2, 157.0), DT);
    let (v9, v8) = both_rules(&gazes, &poses);
    assert_eq!(v9.fixations.len(), 1);
    assert_eq!(v8.fixations.len(), 10, "pre-v9 split it");
}

/// G3 at 50 Hz: one sample on the other surface (20 ms) does not split; three in a row (60 ms, at least min_dur_ms) can hold a fixation and cut, the stated residual.
#[test]
fn at_50_hz_three_samples_on_the_other_surface_cut() {
    let (gazes, poses) = wall(&alternating(12, 7, 152.0, 1, 157.0), 0.02);
    assert_eq!(both_rules(&gazes, &poses).0.fixations.len(), 1, "1-sample pieces");
    let (gazes, poses) = wall(&alternating(12, 7, 152.0, 3, 157.0), 0.02);
    assert_ne!(both_rules(&gazes, &poses).0.fixations.len(), 1, "3-sample pieces cut");
}

/// A fixation starting with 60 ms on surface 0 then mostly ranked on surface 1 is on surface 1, at its coordinates.
#[test]
fn a_seam_fixation_lands_on_its_majority_surface() {
    let mut xs: Vec<f64> = (0..12).map(|i| 152.0 + 0.6 * jitter(i).0).collect();
    xs.extend(alternating(60, 1, 152.0, 3, 157.0));
    let (gazes, poses) = wall(&xs, DT);
    let session = session_of(vec![device(&gazes, &poses)], Vec::new());
    let classified = classify_session(&session, &OfflineFixationConfig::default());
    let fixations: Vec<&EventRow> = classified.rows().iter().filter(|r| r.kind == EyeMovementType::Fixation).collect();
    assert_eq!(fixations.len(), 1);
    assert_eq!(fixations[0].stimulus, "Session (Right)");
    let x = fixations[0].x_mm.unwrap();
    assert!((-8.0..0.0).contains(&x), "surface 1 coordinates, left of its edge: {x}");

    let report = Report::build(&session, &OfflineFixationConfig::default(), &classified);
    let json = serde_json::to_value(&report).unwrap();
    let result = session_result(&json);
    let right = result["surfaces"].as_array().unwrap().iter().find(|s| s["surface"] == 1).unwrap();
    assert_eq!(right["n_fixations"].as_u64(), Some(1));
    assert!(right["n_samples_moved"].as_u64().unwrap() > 0, "surface 0's samples placed on surface 1");
    assert_counts_add_up(result, result["n_samples"].as_u64().unwrap());
}

/// A real glance, 30 ms on surface 1 three hundred mm away: on surface 0's plane it is a saccade away and back, so the fixation ends there instead of being bridged.
#[test]
fn a_short_far_glance_still_ends_the_fixation() {
    let mut xs: Vec<f64> = (0..100).map(|i| 0.6 * jitter(i).0).collect();
    xs.extend((0..6).map(|i| 300.0 + 0.6 * jitter(i).0));
    xs.extend((0..100).map(|i| 0.6 * jitter(i + 7).0));
    let (gazes, poses) = wall(&xs, DT);
    let (v9, _) = both_rules(&gazes, &poses);
    assert_eq!(v9.fixations.len(), 2);
    assert!(v9.fixation_surface.iter().all(|s| *s == Some(0)));
    assert!(v9.fixations[0].end_idx < 100 && v9.fixations[1].start_idx > 105, "the glance is in neither");
}

/// Clean two-surface data, every piece long enough to hold a fixation: the shipped rule equals cut-at-every-change sample for sample, nothing moves.
#[test]
fn clean_multi_surface_data_is_unchanged() {
    let mut xs: Vec<f64> = (0..100).map(|i| 0.6 * jitter(i).0).collect();
    xs.extend((0..100).map(|i| 300.0 + 0.6 * jitter(i).0));
    xs.extend((0..100).map(|i| 0.6 * jitter(i + 3).0));
    let (gazes, poses) = wall(&xs, DT);
    let (v9, v8) = both_rules(&gazes, &poses);
    let key = |c: &Classified| -> Vec<String> {
        c.fixations.iter().zip(&c.fixation_surface).map(|(f, s)| format!("{f:?} {s:?}")).collect()
    };
    assert_eq!(key(&v9), key(&v8));
    assert_eq!(format!("{:?}", v9.samples), format!("{:?}", v8.samples));
    assert!(v9.surfaces.iter().all(|s| s.n_moved == 0));
    assert_eq!(v9.fixations.len(), 3);
}

/// Without re-projection nothing is placed: the seam splits.
#[test]
fn without_reprojection_every_surface_change_cuts() {
    let (gazes, poses) = wall(&alternating(10, 60, 152.0, 2, 157.0), DT);
    let session = session_of(vec![device(&gazes, &poses)], Vec::new());
    let off = OfflineFixationConfig { reproject: false, ..OfflineFixationConfig::default() };
    let classified = classify_session(&session, &off);
    let result = classified.results().iter().find(|r| r.stimulus == "Session").unwrap();
    assert_eq!(result.n_fixations, 10);
    assert!(result.surfaces.iter().all(|s| s.n_samples_moved == Some(0)));
}

