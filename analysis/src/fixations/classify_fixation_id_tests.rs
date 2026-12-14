//! `fixations.csv` `fixation_id` and `surface`: ids number Fixation rows per participant across stimuli; the surface is the row's.

use super::*;
use crate::fixations::csv::{render_fixation_samples_csv, render_gazeplotter_csv};
use gazedeck_core::validation::Fixation;

type Expected = (EyeMovementType, Option<u32>, Option<&'static str>);

fn ids_of(rows: &[EventRow]) -> Vec<(EyeMovementType, Option<u32>, Option<&str>)> {
    rows.iter().map(|r| (r.kind, r.fixation_id, r.surface.as_deref())).collect()
}

/// Two surfaces, one device: tracking lost, a fixation on Left, a sweep on Left, a fixation on Right that a validation episode slices.
fn two_stimulus_rows() -> Vec<EventRow> {
    let mut trace = Trace::at(T0);
    for _ in 0..40 {
        let mut g = gaze(trace.t, 0, None, trace.t);
        g.valid = Some(false);
        g.raw_x_norm = f64::NAN;
        g.raw_y_norm = f64::NAN;
        trace.gazes.push(g);
        trace.t += DT;
    }
    trace.fixate(0, (100.0, 100.0), 200, 600.0);
    trace.sweep(0, (150.0, 100.0), 6, 600.0);
    let right_start = trace.t;
    trace.fixate(1, (150.0, 100.0), 200, 600.0);
    let j = journal(&[(right_start + 0.3, start("ep1", 1)), (right_start + 0.7, complete("ep1"))]);
    let device = RecordedDevice::synthetic("Neon", trace.gazes.clone(), trace.poses.clone())
        .with_surface_sizes(&[("Left", 300.0, 200.0), ("Right", 300.0, 200.0)])
        .with_device_id(1);
    classify_session(&session_of(vec![device], j), &OfflineFixationConfig::default()).rows().to_vec()
}

#[test]
fn fixations_csv_carries_fixation_id_and_surface() {
    use EyeMovementType::{Fixation as F, NotClassified as N, TrackingLoss as T};
    let rows = two_stimulus_rows();
    // Each fixation on Right ends one sample before its stimulus: a one-sample NotClassified row.
    let expected: [Expected; 7] = [
        (T, None, None),
        (F, Some(1), Some("Left")),
        (N, None, Some("Left")),
        (F, Some(2), Some("Right")),
        (N, None, Some("Right")),
        (F, Some(3), Some("Right")),
        (N, None, Some("Right")),
    ];
    assert_eq!(ids_of(&rows), expected, "{}", render_gazeplotter_csv(&rows));
    let stimuli: Vec<&str> = rows.iter().map(|r| r.stimulus.as_str()).collect();
    assert_eq!(
        stimuli,
        ["Session", "Session (Left)", "Session (Left)", "Session (Right)", "Session (Right)", "Validation 1 (Right)", "Validation 1 (Right)"]
    );
    let csv = render_gazeplotter_csv(&rows);
    let lines: Vec<&str> = csv.lines().collect();
    assert!(lines[1].ends_with(",TrackingLoss,,,,,"), "loss row: empty id and surface: {}", lines[1]);
    assert!(lines[2].ends_with(",1,Left"), "{}", lines[2]);
    assert!(lines[6].ends_with(",3,Right"), "{}", lines[6]);
    assert!(lines[7].ends_with(",NotClassified,,150.0,99.3,,Right"), "{}", lines[7]);
}

/// An I2MC fixation whose run starts on a surface-lost sample is a SurfaceLoss row: no id, the counter not advanced; numbering continues from earlier stimuli.
#[test]
fn a_fixation_starting_surface_lost_is_a_surface_loss_row_without_id() {
    let n = 30;
    let mut gazes: Vec<GazeRow> = (0..n).map(|i| gaze(T0 + i as f64 * DT, 0, Some((100.0, 100.0)), T0)).collect();
    gazes[10].x_mm = None;
    gazes[10].y_mm = None;
    let samples: Vec<GazeSampleMm> = (0..n)
        .map(|i| GazeSampleMm {
            device_ts: DeviceTime(T0 + i as f64 * DT),
            x_mm: 100.0,
            y_mm: 100.0,
            distance_mm: 600.0,
            r_obj_to_cam: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            t_obj_to_cam: [0.0, 0.0, 600.0],
            lost: i == 10,
            surface: 0,
        })
        .collect();
    let fixation = |a: usize, b: usize| Fixation {
        start_idx: a,
        end_idx: b,
        start_ts: T0 + a as f64 * DT,
        end_ts: T0 + b as f64 * DT,
        duration_ms: (b - a) as f64 * DT * 1000.0,
        pos_x_mm: 100.0,
        pos_y_mm: 100.0,
        distance_mm: 600.0,
    };
    let classified = Classified {
        fixations: vec![fixation(0, 9), fixation(10, 19), fixation(20, 29)],
        fixation_surface: vec![Some(0); 3],
        surfaces: Vec::new(),
        samples: samples.clone(),
    };
    let names = vec!["S0".to_string()];
    let built = build_rows(
        RowContext {
            participant: "Neon",
            stimulus_name: "Session",
            surface_names: &names,
            sizes: &[SurfaceSize::new(300.0, 200.0)],
            device_origin_ts: T0,
            rate: gazedeck_core::validation::gaze_rate::GazeRate::of_samples(&samples),
            fixations_before: 4,
        },
        &gazes,
        &classified,
    );
    let expected: [Expected; 3] = [
        (EyeMovementType::Fixation, Some(5), Some("S0")),
        (EyeMovementType::SurfaceLoss, None, None),
        (EyeMovementType::Fixation, Some(6), Some("S0")),
    ];
    assert_eq!(ids_of(&built.rows), expected);
    assert_eq!(built.fixation_inside.len(), 2, "one verdict per Fixation row");
    let file = render_fixation_samples_csv(&built.rows);
    let ids: Vec<String> = crate::fixations::csv::records(&file).into_iter().skip(1).map(|r| r[1].clone()).collect();
    assert_eq!(ids, [["5"; 10], ["6"; 10]].concat());
}
