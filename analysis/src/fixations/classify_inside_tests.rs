//! Fixations "on" a surface (the rank's choice) against "inside" it (at least half the samples within the surface extent, no margin).

use super::*;
use gazedeck_core::projection::SurfaceRank;
use gazedeck_core::surface::{SurfaceMm, SurfaceSize};
use gazedeck_core::validation::Fixation;

const WALL: (&str, f64, f64) = ("Wall", 500.0, 300.0);

fn classify_one(device: RecordedDevice) -> SessionFixations {
    classify_session(&session_of(vec![device], Vec::new()), &OfflineFixationConfig::default())
}

/// One fixation 200 mm left of the surface, one at its centre.
fn off_and_centre() -> RecordedDevice {
    let mut trace = Trace::at(T0);
    trace.fixate(0, (-200.0, 150.0), 120, 600.0);
    trace.fixate(0, (250.0, 150.0), 120, 600.0);
    RecordedDevice::synthetic("Neon", trace.gazes.clone(), trace.poses.clone()).with_surface_sizes(&[WALL])
}

fn fixation_rows(classified: &SessionFixations) -> Vec<&EventRow> {
    classified.rows().iter().filter(|r| r.kind == EyeMovementType::Fixation).collect()
}

#[test]
fn a_fixation_off_the_surface_is_counted_but_not_inside() {
    let classified = classify_one(off_and_centre());
    let result = &classified.results()[0];
    let wall = &result.surfaces[0];
    assert_eq!(wall.n_fixations, 2);
    assert_eq!(wall.n_fixations_inside, Some(1));
    let rows = fixation_rows(&classified);
    assert_eq!(rows.len(), 2);
    let centre = rows.iter().find(|r| r.x_mm.unwrap() > 0.0).unwrap();
    let off = rows.iter().find(|r| r.x_mm.unwrap() < 0.0).unwrap();
    assert_eq!(wall.fixation_ms_inside, Some(centre.duration_ms));
    assert!((wall.fixation_ms.unwrap() - (centre.duration_ms + off.duration_ms)).abs() < 1e-9);
    assert!(wall.n_fixations_inside.unwrap() <= wall.n_fixations);
    assert!(wall.fixation_ms_inside.unwrap() <= wall.fixation_ms.unwrap());
    assert_eq!(classified.n_fixations(), 2);
    assert_eq!(classified.n_fixations_inside(), Some(1));
}

/// One fixation over every sample of `xs` (y = 150 mm), samples on `sample_surface`, fixation on `fixation_surface`; returns the row's inside flag from `build_rows`.
fn inside_of(xs: &[f64], sample_surface: u8, fixation_surface: u8, sizes: &[SurfaceSize]) -> Option<bool> {
    inside_on(xs, sample_surface, Some(fixation_surface), sizes)
}

/// [`inside_of`] with the fixation on no surface allowed; also checks the verdict recomputed from the rendered `fixation_samples.csv` alone.
fn inside_on(xs: &[f64], sample_surface: u8, fixation_surface: Option<u8>, sizes: &[SurfaceSize]) -> Option<bool> {
    let n = xs.len();
    let gazes: Vec<GazeRow> =
        xs.iter().enumerate().map(|(i, &x)| gaze(T0 + i as f64 * DT, sample_surface, Some((x, 150.0)), T0)).collect();
    let samples: Vec<GazeSampleMm> = xs
        .iter()
        .enumerate()
        .map(|(i, &x)| GazeSampleMm {
            device_ts: DeviceTime(T0 + i as f64 * DT),
            x_mm: x,
            y_mm: 150.0,
            distance_mm: 600.0,
            r_obj_to_cam: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            t_obj_to_cam: [0.0, 0.0, 600.0],
            lost: false,
            surface: sample_surface,
        })
        .collect();
    let classified = Classified {
        fixations: vec![Fixation {
            start_idx: 0,
            end_idx: n - 1,
            start_ts: T0,
            end_ts: T0 + (n - 1) as f64 * DT,
            duration_ms: (n - 1) as f64 * DT * 1000.0,
            pos_x_mm: xs[0],
            pos_y_mm: 150.0,
            distance_mm: 600.0,
        }],
        fixation_surface: vec![fixation_surface],
        surfaces: Vec::new(),
        samples: samples.clone(),
    };
    let names: Vec<String> = sizes.iter().enumerate().map(|(i, _)| format!("S{i}")).collect();
    let built = build_rows(
        RowContext {
            participant: "Neon",
            stimulus_name: "Session",
            surface_names: &names,
            sizes,
            device_origin_ts: T0,
            rate: gazedeck_core::validation::gaze_rate::GazeRate::of_samples(&samples),
            fixations_before: 0,
        },
        &gazes,
        &classified,
    );
    assert_eq!(built.rows.iter().filter(|r| r.kind == EyeMovementType::Fixation).count(), 1, "one fixation row");
    assert_eq!(built.fixation_inside.len(), 1);
    let extent = |name: &str| names.iter().position(|n| n == name).and_then(|i| sizes.get(i)).filter(|s| s.is_known()).map(|s| (s.width_mm, s.height_mm));
    let from_file = crate::golden_tests::inside_from_fixation_samples(
        &crate::fixations::csv::render_gazeplotter_csv(&built.rows),
        &crate::fixations::csv::render_fixation_samples_csv(&built.rows),
        &extent,
    );
    // `None`: a sample within the rounding of an edge, so the 3-decimal file cannot decide it.
    assert_eq!(from_file.len(), 1, "one Fixation row in the rendered file");
    if let Some(file) = from_file[0] {
        assert_eq!(file, built.fixation_inside[0], "inside recomputed from fixation_samples.csv");
    }
    built.fixation_inside[0]
}

/// `k` of every 10 samples just inside the right edge, the rest just outside.
fn edge_mix(k: usize) -> Vec<f64> {
    (0..100).map(|i| if i % 10 < k { 499.7 } else { 500.3 }).collect()
}

#[test]
fn a_fixation_straddling_the_edge_goes_with_the_majority_of_its_samples() {
    let wall = [SurfaceSize::new(500.0, 300.0)];
    assert_eq!(inside_of(&edge_mix(6), 0, 0, &wall), Some(true), "60 % inside");
    assert_eq!(inside_of(&edge_mix(5), 0, 0, &wall), Some(true), "exactly half counts inside");
    assert_eq!(inside_of(&edge_mix(4), 0, 0, &wall), Some(false), "40 % inside");
    assert_eq!(inside_of(&[500.0; 40], 0, 0, &wall), Some(true), "x = width is on the edge, inside");
}

#[test]
fn a_fixation_with_no_projected_sample_on_its_surface_is_not_inside() {
    let sizes = [SurfaceSize::new(500.0, 300.0), SurfaceSize::new(500.0, 300.0)];
    // Every sample carries millimetres of surface 0; the fixation is on 1.
    assert_eq!(inside_of(&[250.0; 40], 0, 1, &sizes), Some(false));
}

#[test]
fn a_fixation_on_no_surface_has_no_inside_verdict_and_no_samples() {
    let wall = [SurfaceSize::new(500.0, 300.0)];
    assert_eq!(inside_on(&[250.0; 40], 0, None, &wall), None);
}

#[test]
fn inside_is_judged_against_the_fixations_own_surface() {
    let mut trace = Trace::at(T0);
    // (300, 50) is inside A (500 x 300) and outside B (200 x 100).
    trace.fixate(0, (300.0, 50.0), 120, 600.0);
    trace.fixate(1, (300.0, 50.0), 120, 600.0);
    let device = RecordedDevice::synthetic("Neon", trace.gazes.clone(), trace.poses.clone())
        .with_surface_sizes(&[("A", 500.0, 300.0), ("B", 200.0, 100.0)]);
    let classified = classify_one(device);
    let s = &classified.results()[0].surfaces;
    assert_eq!((s[0].n_fixations, s[0].n_fixations_inside), (1, Some(1)));
    assert_eq!((s[1].n_fixations, s[1].n_fixations_inside), (1, Some(0)));
}

/// One extent rule: the rank counts a point inside exactly when `contains` does, NaN, infinite and subnormal coordinates included.
#[test]
fn the_extent_test_agrees_with_the_rank_on_inside() {
    let size = SurfaceSize::new(500.0, 300.0);
    let plane = gazedeck_core::projection::SurfacePose::new(nalgebra::Vector3::zeros(), nalgebra::Vector3::new(0.0, 0.0, 600.0), gazedeck_core::clock::DeviceTime(0.0));
    let inside = SurfaceRank::new(Some(&size), &plane, 250.0, 150.0);
    let around = |w: f64| {
        vec![
            f64::NAN,
            f64::NEG_INFINITY,
            -1.0,
            -1e-9,
            -5e-324,
            0.0,
            1e-9,
            w / 2.0,
            w - 1e-9,
            w,
            w + 1e-9,
            w + 1.0,
            f64::INFINITY,
        ]
    };
    let mut checked = 0;
    for &x in &around(500.0) {
        for &y in &around(300.0) {
            let rank_inside = SurfaceRank::new(Some(&size), &plane, x, y) == inside;
            assert_eq!(size.contains(SurfaceMm::new(x, y)), rank_inside, "({x}, {y})");
            checked += 1;
        }
    }
    assert_eq!(checked, 13 * 13);
}

#[test]
fn an_unknown_extent_leaves_inside_unknown() {
    let mut trace = Trace::at(T0);
    trace.fixate(0, (250.0, 150.0), 120, 600.0);
    trace.fixate(1, (50.0, 50.0), 120, 600.0);
    for bad in [f64::NAN, 0.0, -100.0, f64::INFINITY] {
        let device = RecordedDevice::synthetic("Neon", trace.gazes.clone(), trace.poses.clone())
            .with_surface_sizes(&[WALL, ("Broken", bad, 100.0)]);
        let classified = classify_one(device);
        let result = &classified.results()[0];
        let s = &result.surfaces;
        assert_eq!(s[0].n_fixations_inside, Some(1), "the known surface is counted");
        assert_eq!(s[1].n_fixations, 1);
        assert_eq!((s[1].n_fixations_inside, s[1].fixation_ms_inside), (None, None), "width {bad}: unknown");
        assert!(s[1].fixation_ms.unwrap() > 0.0, "fixation time is still stated");
        assert_eq!(result.n_fixations_inside(), None);
        assert_eq!(classified.n_fixations_inside(), None);
        assert_eq!(result.fixation_inside.iter().filter(|f| f.is_none()).count(), 1);
    }
    // No surface in the manifest at all: no extent anywhere.
    let device = RecordedDevice::synthetic("Neon", trace.gazes.clone(), trace.poses.clone());
    let classified = classify_one(device);
    assert!(classified.results()[0].surfaces.iter().all(|s| s.n_fixations_inside.is_none()));
    assert_eq!(classified.n_fixations_inside(), None);
}

#[test]
fn the_per_fixation_inside_flag_is_parallel_to_the_durations() {
    let classified = classify_one(off_and_centre());
    let result = &classified.results()[0];
    assert_eq!(result.fixation_inside.len(), result.fixation_durations_ms.len());
    let rows = fixation_rows(&classified);
    for ((flag, ms), row) in result.fixation_inside.iter().zip(&result.fixation_durations_ms).zip(&rows) {
        assert_eq!(*ms, row.duration_ms);
        assert_eq!(*flag, Some(row.x_mm.unwrap() > 0.0), "the centre one is inside, the other not");
    }
    let flagged = result.fixation_inside.iter().filter(|f| **f == Some(true)).count();
    assert_eq!(Some(flagged), result.n_fixations_inside());
}

/// Two surfaces with an off-surface glance, a fixation straddling an edge and one whose first sample is tracker-invalid: counts and ms agree with the rows.
#[test]
fn inside_counts_hold_their_invariants() {
    let mut trace = Trace::at(T0);
    trace.fixate(0, (250.0, 150.0), 120, 600.0);
    trace.fixate(0, (-150.0, 150.0), 80, 600.0); // glance off the left monitor
    trace.fixate(0, (500.0, 150.0), 120, 600.0); // on its right edge
    let mut invalid = gaze(trace.t, 1, Some((100.0, 50.0)), trace.t);
    invalid.valid = Some(false);
    trace.gazes.push(invalid);
    trace.t += DT;
    trace.fixate(1, (100.0, 50.0), 120, 900.0);
    trace.fixate(1, (100.0, 400.0), 120, 900.0); // below the right monitor
    trace.fixate(0, (300.0, 100.0), 120, 600.0);
    let device = RecordedDevice::synthetic("Neon", trace.gazes.clone(), trace.poses.clone())
        .with_surface_sizes(&[("Left", 500.0, 300.0), ("Right", 200.0, 100.0)]);
    let classified = classify_one(device);
    let rows = fixation_rows(&classified);
    for result in classified.results() {
        assert_eq!(rows.len(), result.fixation_inside.len(), "one flag per Fixation row");
        let mut ms_sum = 0.0;
        for s in &result.surfaces {
            let (n_in, ms_in, ms) = (s.n_fixations_inside.unwrap(), s.fixation_ms_inside.unwrap(), s.fixation_ms.unwrap());
            assert!(n_in <= s.n_fixations && ms_in <= ms, "{s:?}");
            let counted = rows
                .iter()
                .zip(&result.fixation_inside)
                .filter(|(r, f)| r.stimulus == s.csv_stimulus && **f == Some(true))
                .count();
            assert_eq!(counted, n_in, "{}", s.csv_stimulus);
            ms_sum += ms;
        }
        assert!((ms_sum - result.ms_by_type.fixation).abs() < 1e-6);
        let by_surface: Vec<usize> = result.surfaces.iter().map(|s| s.n_fixations_inside.unwrap()).collect();
        assert!(by_surface[0] >= 2 && by_surface[1] >= 1, "fixture: inside fixations on both, {by_surface:?}");
        assert!(by_surface.iter().sum::<usize>() < rows.len(), "fixture: some fixations are outside");
    }
}

/// One known surface (0, 500 x 300 at 2000 mm) and one hand-edited to 0 x 0 (1, at 600 mm, nearer on every ray). Phase A looks inside the known surface, B 1000 mm past its right edge, C after its poses stop. Returns gaze rows, pose rows and the surface the rank must pick per row.
fn known_and_zero_extent() -> (Vec<GazeRow>, Vec<PoseRow>, Vec<u8>) {
    let place = |s: u8, t: f64| {
        let d = if s == 0 { 2000.0 } else { 600.0 };
        PoseRow { tvec: Some([-250.0, -150.0, d]), ..pose(t, s, d) }
    };
    let (mut gazes, mut poses, mut expected) = (Vec::new(), Vec::new(), Vec::new());
    let mut t = T0;
    for (phase, px, surfaces, pick) in [(0, 0.0, 2u8, 0u8), (1, 0.5, 2, 0), (2, 0.0, 1, 1)] {
        if phase == 2 {
            t += 0.2;
        }
        let start = t;
        while t < start + 0.6 {
            let f = ((t - start) * 30.0).floor() / 30.0 + start;
            if poses.last().is_none_or(|p: &PoseRow| p.device_ts.secs() < f) {
                poses.push(place(1, f));
                if surfaces == 2 {
                    poses.push(place(0, f));
                }
            }
            let (jx, jy) = jitter(gazes.len());
            // The live row said surface 1 with x_norm 0.5: reprojection must not keep that value.
            gazes.push(GazeRow { x_px: px + jx * 1e-4, y_px: jy * 1e-4, ..gaze(t, 1, Some((250.0, 150.0)), f) });
            expected.push(pick);
            t += DT;
        }
    }
    poses.sort_by(|a, b| a.device_ts.secs().total_cmp(&b.device_ts.secs()).then(a.surface.cmp(&b.surface)));
    (gazes, poses, expected)
}

/// An unknown extent ranks after every known point, offline as live: inside the known surface and past its edge the sample stays on it though the 0 x 0 surface is nearer; alone, the 0 x 0 surface takes it with no 0-1 coordinates and an unknown inside count; the live stage agrees.
#[test]
fn reproject_ranks_an_unknown_extent_after_a_known_surface() {
    use crate::reproject::reproject;
    let (gazes, poses, expected) = known_and_zero_extent();
    let sizes = [SurfaceSize::new(500.0, 300.0), SurfaceSize::new(0.0, 0.0)];
    let out = reproject(&gazes, &poses, &nalgebra::Matrix3::identity(), &sizes, &ReprojectGates::default());
    assert_eq!(out.rows.len(), gazes.len());
    let offline: Vec<u8> = out.samples.iter().map(|s| s.surface).collect();
    assert!(out.samples.iter().all(|s| !s.lost));
    assert_eq!(offline, expected, "known inside and known miss stay on the known surface");
    for (row, &s) in out.rows.iter().zip(&expected) {
        if s == 1 {
            assert_eq!((row.x_norm, row.y_norm), (None, None), "0 x 0 has no 0-1 space: {row:?}");
        } else {
            assert!(row.x_norm.is_some_and(f64::is_finite) && row.y_norm.is_some_and(f64::is_finite), "{row:?}");
        }
    }

    // The live stage, same sizes, same poses as they arrive: same choice per sample.
    let blueprint = gazedeck_core::device::DeviceBlueprint {
        device_type: gazedeck_core::device::DeviceType::Neon,
        device_id_numeric: 1,
        device_id_hardware: "test".into(),
        name: "test".into(),
        label: "test".into(),
        address: "0.0.0.0".into(),
        port: 0,
        calibration: gazedeck_core::camera::CalibrationData::identity(),
        configured_gaze_hz: None,
        calibration_miss: None,
        camera_unit_id: None,
        attached_unit_id: None,
    };
    let mut stage = gazedeck_core::projection::ProjectionStage::new(&blueprint).expect("identity").with_surfaces(sizes.to_vec());
    let mut fed = 0;
    let mut live = Vec::new();
    for g in &gazes {
        while poses.get(fed).is_some_and(|p| p.device_ts <= g.device_ts) {
            let p = &poses[fed];
            let [x, y, z] = p.tvec.expect("tvec");
            stage.update_spatial_truth(&gazedeck_core::vision::SceneRegistration {
                device_id_numeric: 1,
                surface: p.surface,
                timestamp: p.device_ts,
                rvec: Some(nalgebra::Vector3::zeros()),
                tvec: Some(nalgebra::Vector3::new(x, y, z)),
                distance_mm: p.distance_mm,
                width: 0,
                height: 0,
                detected_tags: Default::default(),
                source_seq: None,
                processing_duration_ms: None,
                reprojection_error_px: Some(0.1),
                pose_tag_count: 4,
                surface_overlay: None,
                timing: None,
                tracked: false,
                image_motion: None,
                forward_blurred: false,
            });
            fed += 1;
        }
        let sample = gazedeck_core::device::GazeSample {
            device_id_numeric: 1,
            timestamp: g.device_ts,
            x: g.x_px,
            y: g.y_px,
            lens_refused: false,
            valid: Some(true),
            source_seq: None,
            raw_x_norm: 0.5,
            raw_y_norm: 0.5,
            eye: gazedeck_core::device::EyeState::default(),
            host_ingress: None,
        };
        live.push(stage.project_all(&sample).chosen.expect("live projects").surface);
    }
    assert_eq!(live, expected, "live and offline rank alike");

    // Fixations: the known surface's are counted inside or not; the 0 x 0 one's inside count is unknown.
    let device = RecordedDevice::synthetic("Neon", gazes, poses)
        .with_k_inverse(nalgebra::Matrix3::identity())
        .with_surface_sizes(&[WALL, ("Broken", 0.0, 0.0)]);
    let classified = classify_one(device);
    let s = &classified.results()[0].surfaces;
    assert_eq!((s[0].n_fixations, s[0].n_fixations_inside), (2, Some(1)), "phase A inside, phase B past the edge");
    assert_eq!((s[1].n_fixations, s[1].n_fixations_inside), (1, None), "phase C on the 0 x 0 surface");
}
