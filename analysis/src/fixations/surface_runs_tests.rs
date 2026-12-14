//! `SurfaceRuns`: which surface changes cut a run.

use gazedeck_core::validation::gaze_rate::GazeRate;
use super::*;
use gazedeck_core::clock::DeviceTime;

const DT: f64 = 0.005;

fn sample(t: f64, surface: u8) -> GazeSampleMm {
    GazeSampleMm {
        device_ts: DeviceTime(1_790_000_000.0 + t),
        x_mm: 100.0,
        y_mm: 100.0,
        distance_mm: 600.0,
        r_obj_to_cam: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        t_obj_to_cam: [0.0, 0.0, 600.0],
        lost: false,
        surface,
    }
}

/// `(surface, count)` stretches at 200 Hz; `None` is a gap of that many ms.
fn stream(parts: &[(Option<u8>, usize)]) -> Vec<GazeSampleMm> {
    let mut t = 0.0;
    let mut out = Vec::new();
    for &(surface, n) in parts {
        match surface {
            Some(s) => {
                for _ in 0..n {
                    out.push(sample(t, s));
                    t += DT;
                }
            }
            None => t += n as f64 / 1000.0,
        }
    }
    out
}

fn surfaces_of(runs: &SurfaceRuns) -> Vec<Option<u8>> {
    runs.runs().iter().map(|(_, s)| *s).collect()
}

fn cfg(min_dur_ms: f64) -> I2mcConfig {
    I2mcConfig { min_dur_ms, ..I2mcConfig::default() }
}

/// I2MC end rule: 11 samples at 5 ms cut at min_dur 50, 9 do not; at 40 the 9 cut. Exactly 10 is not asserted (rounds either side of 50 at Unix-second stamps).
#[test]
fn a_piece_cuts_from_min_dur_ms() {
    for (n, min_dur, cuts) in [(11, 50.0, true), (9, 50.0, false), (9, 40.0, true), (1, 50.0, false)] {
        let samples = stream(&[(Some(0), 100), (Some(1), n), (Some(0), 100)]);
        let mover = coplanar(&samples);
        let runs = SurfaceRuns::split(&samples, &cfg(min_dur), &GazeRate::of_samples(&samples), Some(&mover));
        let expected = if cuts { vec![Some(0), Some(1), Some(0)] } else { vec![Some(0)] };
        assert_eq!(surfaces_of(&runs), expected, "{n} samples at min_dur {min_dur}");
        let moved = runs.samples().iter().filter(|s| s.surface == 1).count();
        assert_eq!(moved, if cuts { n } else { 0 }, "a joined piece is placed on the run's surface");
    }
}

/// A mover answering for the next row (one row filtered out before classifying): panics, never places a sample with that row's ray.
#[test]
#[should_panic(expected = "seam mover paired with another row")]
fn a_mover_paired_with_other_rows_panics() {
    let samples = stream(&[(Some(0), 100), (Some(1), 2), (Some(0), 100)]);
    assert!(samples.windows(2).all(|w| w[0].device_ts.secs() != w[1].device_ts.secs()), "rows told apart by time");
    let shifted = |i: usize, surface: u8| samples.get(i + 1).map(|s| GazeSampleMm { surface, ..*s });
    let _ = SurfaceRuns::split(&samples, &cfg(50.0), &GazeRate::of_samples(&samples), Some(&shifted));
}

/// A gap after a piece is not its duration: 2 samples then 300 ms of nothing (over max_interp_gap_ms 250) hold 10 ms, so no cut.
#[test]
fn a_gap_after_a_short_piece_is_not_its_duration() {
    let samples = stream(&[(Some(0), 100), (Some(1), 2), (None, 300), (Some(0), 100)]);
    let mover = coplanar(&samples);
    let runs = SurfaceRuns::split(&samples, &cfg(50.0), &GazeRate::of_samples(&samples), Some(&mover));
    assert_eq!(surfaces_of(&runs), vec![Some(0)]);
    assert_eq!(runs.runs()[0].0, 0..samples.len());
}

/// A hard gap after a piece adds nothing, as I2MC (a segment's last row ends no fixation): 11 samples hold 50 ms, not 55, so at min_dur 52 the piece joins.
#[test]
fn a_hard_gap_adds_nothing_to_a_piece() {
    let samples = stream(&[(Some(0), 100), (Some(1), 11), (None, 300), (Some(0), 100)]);
    let rate = GazeRate::of_samples(&samples);
    let p = pieces(&samples).into_iter().find(|p| p.surface == 1).expect("piece on 1");
    assert!((piece_ms(&samples, &p, cfg(52.0).max_interp_gap_ms, &rate) - 50.0).abs() < 1e-3);
    let mover = coplanar(&samples);
    let runs = SurfaceRuns::split(&samples, &cfg(52.0), &rate, Some(&mover));
    assert_eq!(surfaces_of(&runs), vec![Some(0)]);
}

/// A hole inside a hard segment adds one interval, as on I2MC's time grid: 3 samples then a 45 ms step hold 15 ms, not 55, so the piece joins.
#[test]
fn a_hole_after_a_short_piece_adds_one_interval() {
    let samples = stream(&[(Some(0), 100), (Some(1), 3), (None, 40), (Some(0), 100)]);
    let mover = coplanar(&samples);
    let runs = SurfaceRuns::split(&samples, &cfg(50.0), &GazeRate::of_samples(&samples), Some(&mover));
    assert_eq!(surfaces_of(&runs), vec![Some(0)]);
}

/// Seam noise (7 samples on 0, 2 on 1, repeated): one run; without a mover every change cuts.
#[test]
fn seam_noise_is_one_run() {
    let mut parts = Vec::new();
    for _ in 0..40 {
        parts.push((Some(0), 7));
        parts.push((Some(1), 2));
    }
    let samples = stream(&parts);
    let mover = coplanar(&samples);
    let runs = SurfaceRuns::split(&samples, &I2mcConfig::default(), &GazeRate::of_samples(&samples), Some(&mover));
    assert_eq!(surfaces_of(&runs), vec![Some(0)]);
    let v8 = SurfaceRuns::split(&samples, &I2mcConfig::default(), &GazeRate::of_samples(&samples), None);
    assert_eq!(v8.runs().len(), 80, "without a mover every change cuts");
}

/// A short piece joins the run that follows; only short pieces are one run on the first one's surface.
#[test]
fn short_pieces_at_the_start_join_the_next_run() {
    let samples = stream(&[(Some(1), 3), (Some(2), 2), (Some(0), 100)]);
    let mover = coplanar(&samples);
    let runs = SurfaceRuns::split(&samples, &I2mcConfig::default(), &GazeRate::of_samples(&samples), Some(&mover));
    assert_eq!(surfaces_of(&runs), vec![Some(0)]);
    assert_eq!(runs.runs()[0].0, 0..samples.len());

    let samples = stream(&[(Some(1), 3), (Some(0), 3), (Some(1), 3)]);
    let mover = coplanar(&samples);
    let runs = SurfaceRuns::split(&samples, &I2mcConfig::default(), &GazeRate::of_samples(&samples), Some(&mover));
    assert_eq!(surfaces_of(&runs), vec![Some(1)]);
}

/// A short piece with a sample not placeable on the run's surface cuts, as without a mover.
#[test]
fn a_short_piece_that_cannot_be_moved_cuts() {
    let samples = stream(&[(Some(0), 100), (Some(1), 3), (Some(0), 100)]);
    let refuses_last = |i: usize, s: u8| (i != 102).then(|| GazeSampleMm { surface: s, ..samples[i] });
    let runs = SurfaceRuns::split(&samples, &I2mcConfig::default(), &GazeRate::of_samples(&samples), Some(&refuses_last));
    let v8 = SurfaceRuns::split(&samples, &I2mcConfig::default(), &GazeRate::of_samples(&samples), None);
    assert_eq!(surfaces_of(&runs), vec![Some(0), Some(1), Some(0)]);
    assert_eq!(runs.runs(), v8.runs());
    assert!(runs.samples().iter().zip(&samples).all(|(a, b)| a.surface == b.surface), "nothing half-moved");
}

/// Lost samples stay lost; with none non-lost the stream is one run on no surface.
#[test]
fn lost_samples_ride_with_the_piece_before_them() {
    let mut samples = stream(&[(Some(0), 50), (Some(1), 4), (Some(0), 50)]);
    for s in &mut samples[20..30] {
        s.lost = true;
    }
    {
        let mover = coplanar(&samples);
        let runs = SurfaceRuns::split(&samples, &I2mcConfig::default(), &GazeRate::of_samples(&samples), Some(&mover));
        assert_eq!(surfaces_of(&runs), vec![Some(0)]);
        assert!(runs.samples()[20..30].iter().all(|s| s.lost));
    }

    for s in &mut samples {
        s.lost = true;
    }
    let mover = coplanar(&samples);
    let runs = SurfaceRuns::split(&samples, &I2mcConfig::default(), &GazeRate::of_samples(&samples), Some(&mover));
    assert_eq!(runs.runs(), &[(0..samples.len(), None)]);
}
