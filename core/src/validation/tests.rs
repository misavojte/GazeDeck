use super::*;

/// Identity rotation, row-major, for `GazeSampleMm.r_obj_to_cam` without tilt; pair with `t_obj_to_cam = [0, 0, distance_mm]`.
const IDENTITY_R_FLAT: [f64; 9] = [
    1.0, 0.0, 0.0,
    0.0, 1.0, 0.0,
    0.0, 0.0, 1.0,
];

fn target(label: &str, x: f64, y: f64) -> ValidationTargetMm {
    ValidationTargetMm {
        x_mm: x,
        y_mm: y,
        label: label.into(),
    }
}

#[test]
fn min_pairwise_distance_handles_single_target() {
    let ts = vec![target("only", 100.0, 100.0)];
    assert!(min_inter_target_distance_mm(&ts).is_none());
}

#[test]
fn min_pairwise_distance_picks_smallest_pair() {
    let ts = vec![
        target("a", 0.0, 0.0),
        target("b", 100.0, 0.0),
        target("c", 100.0, 30.0),
    ];
    let d = min_inter_target_distance_mm(&ts).unwrap();
    assert!((d - 30.0).abs() < 1e-9, "got {d}");
}

#[test]
fn min_pairwise_distance_of_two_targets_is_their_distance() {
    let ts = vec![target("a", 0.0, 0.0), target("b", 30.0, 40.0)];
    assert_eq!(min_inter_target_distance_mm(&ts), Some(50.0));
    assert!(min_inter_target_distance_mm(&[]).is_none());
}

/// A gaze row resolved against `pose`, every field valid; tests break one.
fn resolved_gaze() -> GazeRow {
    GazeRow {
        surface: None,
        surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(1.0),
        x_px: 0.0,
        y_px: 0.0,
        valid: Some(true),
        source_seq: None,
        raw_x_norm: 0.5,
        raw_y_norm: 0.5,
        eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: Some(DeviceTime(0.95)),
        interpolated_to_device_ts: None,
        x_norm: Some(0.5),
        y_norm: Some(0.5),
        x_mm: Some(50.0),
        y_mm: Some(50.0),
        dropped_by_freshness: false, refusal: None,
        carried_deg: None,
        latency_ms: None,
    }
}

fn pose_at(rvec: [f64; 3], tvec: [f64; 3], distance_mm: f64) -> PoseRow {
    PoseRow {
        surface: 0,
        device_ts: DeviceTime(0.95),
        rvec: Some(rvec),
        tvec: Some(tvec),
        distance_mm,
        detected_tag_ids: vec![],
        reproj_err_px: None,
        processing_ms: None,
        latency_ms: None, queue_ms: None, decode_ms: None, mailbox_ms: None, handoff_ms: None,
        tracked: None,
        forward_blur: None, fit_tag_count: None, pose_tag_count: None, image_motion_px: None,
    }
}

/// Each defect alone loses the sample: to the tracker when it said so, to registration when only the projection is missing.
#[test]
fn each_defect_alone_loses_the_sample_to_its_cause() {
    type Case = (fn(&mut GazeRow), (u64, u64));
    let cases: [Case; 5] = [
        (|g| g.raw_x_norm = f64::NAN, (1, 0)),
        (|g| g.raw_y_norm = f64::NAN, (1, 0)),
        (|g| g.valid = Some(false), (1, 0)),
        (|g| g.x_mm = None, (0, 1)),
        (|g| g.y_mm = None, (0, 1)),
    ];
    for (k, (break_it, (tracker, registration))) in cases.into_iter().enumerate() {
        let mut g = resolved_gaze();
        break_it(&mut g);
        let (samples, loss) = capture_to_samples(vec![g], vec![pose_at([0.0; 3], [0.0, 0.0, 600.0], 600.0)]);
        assert!(samples[0].lost, "case {k}");
        assert_eq!((loss.tracker, loss.registration), (tracker, registration), "case {k}");
    }
    let (samples, _) = capture_to_samples(vec![resolved_gaze()], vec![pose_at([0.0; 3], [0.0, 0.0, 600.0], 600.0)]);
    assert!(!samples[0].lost, "control");
}

/// A sample's viewing distance is the camera's distance to the plane along its normal, not the row's centre distance (equal only when the plane passes through the camera).
#[test]
fn the_viewing_distance_is_the_distance_to_the_plane() {
    let tilt = 0.3f64;
    let (samples, _) = capture_to_samples(vec![resolved_gaze()], vec![pose_at([tilt, 0.0, 0.0], [40.0, 30.0, 600.0], 777.0)]);
    let want = (-30.0 * tilt.sin() + 600.0 * tilt.cos()).abs();
    assert!((samples[0].distance_mm - want).abs() < 1e-9, "{} vs {want}", samples[0].distance_mm);
    let (samples, _) = capture_to_samples(vec![resolved_gaze()], vec![pose_at([0.0; 3], [40.0, 30.0, 0.0], 777.0)]);
    assert_eq!(samples[0].distance_mm, 777.0);
}

#[test]
fn capture_to_samples_flags_unprojected_as_lost() {
    let gazes = vec![
        GazeRow {
            surface: None,
            surface_status: None, surface_mm: None, eye_deg: None, metric: None,
            device_ts: DeviceTime(1.0),
            x_px: 0.0,
            y_px: 0.0,
            valid: Some(true),
            source_seq: None,
            raw_x_norm: 0.5,
            raw_y_norm: 0.5,
            eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
            used_pose_device_ts: Some(DeviceTime(0.95)),
            interpolated_to_device_ts: None,
            x_norm: Some(0.5),
            y_norm: Some(0.5),
            x_mm: Some(50.0),
            y_mm: Some(50.0),
            dropped_by_freshness: false, refusal: None,
            carried_deg: None,
            latency_ms: None,
        },
        GazeRow {
            surface: None,
            surface_status: None, surface_mm: None, eye_deg: None, metric: None,
            device_ts: DeviceTime(1.005),
            x_px: 0.0,
            y_px: 0.0,
            valid: Some(true),
            source_seq: None,
            raw_x_norm: 0.5,
            raw_y_norm: 0.5,
            eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
            used_pose_device_ts: None,
            interpolated_to_device_ts: None,
            x_norm: None,
            y_norm: None,
            x_mm: None,
            y_mm: None,
            dropped_by_freshness: false, refusal: None,
            carried_deg: None,
            latency_ms: None,
        },
    ];
    // FK target for the first gaze; the second has `used_pose_device_ts = None`, so it is lost regardless.
    let poses = vec![PoseRow {
        surface: 0,
        device_ts: DeviceTime(0.95),
        rvec: Some([0.0, 0.0, 0.0]),
        tvec: Some([0.0, 0.0, 600.0]),
        distance_mm: 600.0,
        detected_tag_ids: vec![],
        reproj_err_px: None,
        processing_ms: None,
        latency_ms: None, queue_ms: None, decode_ms: None, mailbox_ms: None, handoff_ms: None,
        tracked: None,
        forward_blur: None, fit_tag_count: None, pose_tag_count: None, image_motion_px: None,
    }];
    for (x, y) in [(f64::NAN, 50.0), (50.0, f64::INFINITY)] {
        let mut bad = gazes[0].clone();
        (bad.x_mm, bad.y_mm) = (Some(x), Some(y));
        let (got, _) = capture_to_samples(vec![bad], poses.clone());
        assert!(got[0].lost, "non-finite mm ({x}, {y}) is lost, never a fixation sample");
    }
    let (samples, loss) = capture_to_samples(gazes, poses);
    assert!(!samples[0].lost);
    assert!(samples[1].lost);
    assert!(samples[1].x_mm.is_nan());
    assert_eq!(loss.registration, 1);
    assert_eq!(loss.tracker, 0);
}

#[test]
fn capture_to_samples_treats_invalid_as_lost() {
    let gazes = vec![GazeRow {
        surface: None,
        surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(1.0),
        x_px: 0.0,
        y_px: 0.0,
        valid: Some(false),
        source_seq: None,
        raw_x_norm: 0.5,
        raw_y_norm: 0.5,
        eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: Some(DeviceTime(0.95)),
        interpolated_to_device_ts: None,
        x_norm: Some(0.5),
        y_norm: Some(0.5),
        x_mm: Some(0.0),
        y_mm: Some(0.0),
        dropped_by_freshness: false, refusal: None,
        carried_deg: None,
        latency_ms: None,
    }];
    // valid == Some(false) trumps any FK presence: the lost predicate fires before FK lookup.
    let (samples, loss) = capture_to_samples(gazes, vec![]);
    assert!(samples[0].lost);
    assert_eq!(loss.tracker, 1);
}

#[test]
fn loss_categories_are_mutually_exclusive() {
    let mk = |valid: Option<bool>, fresh: bool, x_mm: Option<f64>| GazeRow {
        surface: None,
        surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(1.0),
        x_px: 0.0,
        y_px: 0.0,
        valid,
        source_seq: None,
        raw_x_norm: 0.5,
        raw_y_norm: 0.5,
        eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: None,
        interpolated_to_device_ts: None,
        x_norm: None,
        y_norm: None,
        x_mm,
        y_mm: x_mm,
        dropped_by_freshness: fresh, refusal: None,
        carried_deg: None,
        latency_ms: None,
    };
    let gazes = vec![
        mk(Some(false), true, None), // tracker wins over freshness
        mk(Some(true), true, None),  // freshness
        mk(Some(true), false, None), // registration
    ];
    let (samples, loss) = capture_to_samples(gazes, vec![]);
    assert!(samples.iter().all(|s| s.lost));
    assert_eq!((loss.tracker, loss.freshness, loss.registration), (1, 1, 1));
}

/// End to end over a target layout: real `Recording` on disk, capture driven by the Tauri handler's begin/end methods, synthetic fixations visiting every target, full `compute_episode_metrics`.
fn run_e2e(targets_mm: &[ValidationTargetMm], surface_wh: (f64, f64)) -> DeviceScore {
    use crate::recording::{DeviceRegistration, Recording, GazeRow, PoseRow};

    let base = std::env::temp_dir().join(format!(
        "gazedeck-validation-e2e-{}",
        uuid::Uuid::new_v4()
    ));

    let reg = vec![DeviceRegistration {
        device_id: 11,
        label: "Wearer 1".into(),
        device_type: crate::device::DeviceType::Neon,
        hardware_id: "e2e".into(),
        video_ext: "h264".into(),
        video_format: "h264-annex-b".into(),
        calibration: crate::camera::CalibrationData::identity(),
        configured_gaze_hz: None,
        surfaces: vec![crate::recording::SurfaceSnapshot {
            name: "Surface 1".into(),
            width_mm: surface_wh.0,
            height_mm: surface_wh.1,
            tag_ids: vec![], tag_layouts: vec![],
        }],
        validation_surface: 0,
        validation_targets_norm: targets_mm
            .iter()
            .map(|t| crate::surface::ValidationTarget {
                x_norm: t.x_mm / surface_wh.0,
                y_norm: t.y_mm / surface_wh.1,
                label: t.label.clone(),
            })
            .collect(),
        validation_targets_mm: targets_mm.to_vec(),
        validation_accuracy_threshold_deg: crate::surface::DEFAULT_ACCURACY_THRESHOLD_DEG,
        clock: Default::default(),
        log: std::sync::Arc::new(|_: u32, _: &str, _: &str, _| {}),
    }];

    let sess = Recording::new_in(
        base.clone(),
        Some("e2e".into()),
        reg,
    )
    .expect("open evidence session");

    assert!(sess.begin_validation_capture(11), "device 11 carries targets");

    // 200 Hz gaze / 30 Hz pose; each gaze FKs to the most recent pose, as live.
    let dt = 1.0 / 200.0;
    let pose_period = 1.0 / 30.0;
    let mut device_ts = 1_000_000.0_f64;
    let mut last_pose_ts = device_ts;
    let emit_pose_at = |sess: &Recording, ts: f64| {
        sess.emit_pose(11, PoseRow {
            surface: 0,
            device_ts: DeviceTime(ts),
            rvec: Some([0.0, 0.0, 0.0]),
            tvec: Some([0.0, 0.0, 600.0]),
            distance_mm: 600.0,
            detected_tag_ids: vec![],
            reproj_err_px: None,
            processing_ms: None,
            latency_ms: None, queue_ms: None, decode_ms: None, mailbox_ms: None, handoff_ms: None,
            tracked: None,
            forward_blur: None, fit_tag_count: None, pose_tag_count: None, image_motion_px: None,
        });
    };
    emit_pose_at(&sess, device_ts);
    let emit_gaze_at = |sess: &Recording, ts: f64, pose_ts: f64, x: f64, y: f64| {
        sess.emit_gaze(11, GazeRow {
            surface: None,
            surface_status: None, surface_mm: None, eye_deg: None, metric: None,
            device_ts: DeviceTime(ts),
            x_px: 100.0,
            y_px: 100.0,
            valid: Some(true),
            source_seq: None,
            raw_x_norm: 0.5,
            raw_y_norm: 0.5,
            eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
            used_pose_device_ts: Some(DeviceTime(pose_ts)),
            interpolated_to_device_ts: None,
            x_norm: Some(0.5),
            y_norm: Some(0.5),
            x_mm: Some(x),
            y_mm: Some(y),
            dropped_by_freshness: false, refusal: None,
            carried_deg: None,
            latency_ms: None,
        });
    };

    // 1000 ms per target: realistic dwell.
    let n_fix = 200;
    for (k, tgt) in targets_mm.iter().enumerate() {
        for i in 0..n_fix {
            if device_ts - last_pose_ts >= pose_period {
                last_pose_ts = device_ts;
                emit_pose_at(&sess, last_pose_ts);
            }
            let (jx, jy) = (
                (((i + k * 31) as f64 * 12.9898).sin() * 43758.5453).fract() - 0.5,
                (((i + k * 31) as f64 * 78.233).sin() * 12345.6789).fract() - 0.5,
            );
            emit_gaze_at(&sess, device_ts, last_pose_ts, tgt.x_mm + jx, tgt.y_mm + jy);
            device_ts += dt;
        }
        // 20 ms saccade toward the next target.
        if k + 1 < targets_mm.len() {
            let next = &targets_mm[k + 1];
            for j in 1..=4 {
                if device_ts - last_pose_ts >= pose_period {
                    last_pose_ts = device_ts;
                    emit_pose_at(&sess, last_pose_ts);
                }
                let alpha = f64::from(j) / 5.0;
                emit_gaze_at(
                    &sess,
                    device_ts,
                    last_pose_ts,
                    tgt.x_mm + alpha * (next.x_mm - tgt.x_mm),
                    tgt.y_mm + alpha * (next.y_mm - tgt.y_mm),
                );
                device_ts += dt;
            }
        }
    }

    let captured = sess.end_validation_capture(11);
    sess.stop().expect("footer.json is written");

    let episode = captured.expect("device 11's capture present");
    let cfg = ValidationConfig::default();
    let metrics = compute_episode_metrics(11, episode, &cfg);

    std::fs::remove_dir_all(&base).ok();
    metrics
}

fn assert_all_matched_under(metrics: &DeviceScore, n: usize, acc_limit_deg: f64) {
    assert_eq!(
        metrics.targets.len(),
        n,
        "expected {n} target rows, got {}",
        metrics.targets.len()
    );
    let matched = metrics.targets.iter().filter(|t| t.matched_fixation).count();
    assert_eq!(
        matched, n,
        "expected all {n} matched; got {matched}. metrics: {:#?}",
        metrics.targets
    );
    for tm in &metrics.targets {
        assert!(
            tm.acc_deg < acc_limit_deg,
            "target {} accuracy = {} deg",
            tm.label,
            tm.acc_deg
        );
    }
    assert!(metrics.overall_data_loss_pct < 1.0);
    assert!(metrics.n_samples > 0);
    assert!(metrics.n_fixations >= n as u32);
    assert!(!metrics.capture_truncated);
}

#[test]
fn end_to_end_horizontal_row_validates_under_05_deg() {
    let targets_mm = vec![
        ValidationTargetMm { x_mm: 50.0,  y_mm: 105.0, label: "T1".into() },
        ValidationTargetMm { x_mm: 100.0, y_mm: 105.0, label: "T2".into() },
        ValidationTargetMm { x_mm: 150.0, y_mm: 105.0, label: "T3".into() },
        ValidationTargetMm { x_mm: 200.0, y_mm: 105.0, label: "T4".into() },
        ValidationTargetMm { x_mm: 250.0, y_mm: 105.0, label: "T5".into() },
    ];
    let metrics = run_e2e(&targets_mm, (297.0, 210.0));
    assert_all_matched_under(&metrics, 5, 0.5);
}

/// The shipped default layout at design distance: A4 9-grid (`default_target_density` gives 9 for A4 at 600 mm; 84 mm tightest step clears the 50 mm floor), the failure regime of amplitude-dependent weighting.
#[test]
fn end_to_end_default_nine_grid_validates_under_05_deg() {
    let (w, h) = (297.0, 210.0);
    let norm = crate::surface::default_validation_targets_for(w, h);
    assert_eq!(norm.len(), 9, "A4 default at 600 mm should be the 9-grid");
    let targets_mm: Vec<ValidationTargetMm> = norm
        .iter()
        .map(|t| ValidationTargetMm {
            x_mm: t.x_norm * w,
            y_mm: t.y_norm * h,
            label: t.label.clone(),
        })
        .collect();
    let metrics = run_e2e(&targets_mm, (w, h));
    assert_all_matched_under(&metrics, 9, 0.5);
}

#[test]
fn sample_loss_pct_basic() {
    let samples = vec![
        GazeSampleMm {
            surface: 0,
            device_ts: DeviceTime(0.0),
            x_mm: 0.0,
            y_mm: 0.0,
            distance_mm: 600.0,
            r_obj_to_cam: IDENTITY_R_FLAT,
            t_obj_to_cam: [0.0, 0.0, 600.0],
            lost: false,
        },
        GazeSampleMm {
            surface: 0,
            device_ts: DeviceTime(0.0),
            x_mm: f64::NAN,
            y_mm: f64::NAN,
            distance_mm: f64::NAN,
            r_obj_to_cam: [0.0; 9],
            t_obj_to_cam: [0.0; 3],
            lost: true,
        },
        GazeSampleMm {
            surface: 0,
            device_ts: DeviceTime(0.0),
            x_mm: 1.0,
            y_mm: 1.0,
            distance_mm: 600.0,
            r_obj_to_cam: IDENTITY_R_FLAT,
            t_obj_to_cam: [0.0, 0.0, 600.0],
            lost: false,
        },
    ];
    let pct = sample_loss_pct(&samples);
    assert!((pct - 33.333333333).abs() < 1e-6, "got {pct}");
}

/// `TargetScore`/`DeviceScore` must round-trip through JSON with `NaN` fields intact: every unmatched target (`matching::unmatched`) and persisted artefact holds them. Without `nan_as_null`, `Deserialize` rejects the `null` and the Recorded-sessions reader would silently find no episodes.
#[test]
fn target_and_device_metrics_round_trip_nan_fields_through_json() {
    // The shape `matching::unmatched()` produces: every metric NaN, `matched_fixation: false`.
    let mut t = TargetScore {
        label: "T1".into(),
        acc_x_deg: f64::NAN,
        acc_y_deg: f64::NAN,
        acc_deg: f64::NAN,
        rms_x_deg: f64::NAN,
        rms_y_deg: f64::NAN,
        rms_deg: f64::NAN,
        std_x_deg: f64::NAN,
        std_y_deg: f64::NAN,
        std_deg: f64::NAN,
        data_loss_pct: f64::NAN,
        matched_fixation: false,
        match_distance_mm: f64::NAN,
        fixation_duration_ms: f64::NAN,
        offset_x_mm: f64::NAN,
        offset_y_mm: f64::NAN,
    };
    assert!(t.acc_deg.is_nan());
    let json = serde_json::to_string(&t).unwrap();
    assert!(json.contains("null"), "NaN must serialize as JSON null: {json}");
    let back: TargetScore = serde_json::from_str(&json).unwrap();
    assert!(back.acc_deg.is_nan());
    assert!(back.data_loss_pct.is_nan());
    assert_eq!(back.label, "T1");
    assert!(!back.matched_fixation);

    // And the container: one matched, one unmatched target.
    t.matched_fixation = true; // irrelevant to this half of the test
    let device = DeviceScore {
        device_id: 1,
        device_label: "d".into(),
        targets: vec![t],
        overall_data_loss_pct: f64::NAN,
        loss_missing_pct: f64::NAN,
        loss_tracker_pct: 0.0,
        loss_freshness_pct: 0.0,
        loss_registration_pct: 0.0,
        loss_of_received_pct: f64::NAN,
        n_samples: 0,
        n_expected_samples: 0,
        gaze_rate_hz: None,
        classifier_rate_hz: 200.0,
        n_fixations: 0,
        n_eligible_fixations: 0,
        dist_lim_mm: 0.0,
        classifier_distance_mm: 0.0,
        layout_max_distance_mm: 1000.0,
        classifier_distance_measured: false,
        layout_min_angle_deg: None,
        layout_needed_angle_deg: None,
        accuracy_threshold_deg: Some(1.5),
        median_acc_deg: f64::NAN,
        median_n: 0,
        global_shift_applied: false,
        capture_truncated: false,
        lag: None,
        nod_boundary: NodBoundary::Marked,
        points_window: Some([DeviceTime(1.0), DeviceTime(2.0)]),
        nod_window: None,
    };
    let json = serde_json::to_string(&device).unwrap();
    let back: DeviceScore = serde_json::from_str(&json).unwrap();
    assert!(back.overall_data_loss_pct.is_nan());
    assert!(back.loss_missing_pct.is_nan() && back.loss_of_received_pct.is_nan());
    assert_eq!((back.gaze_rate_hz, back.classifier_rate_hz, back.n_expected_samples), (None, 200.0, 0));
    assert_eq!(back.nod_boundary, NodBoundary::Marked);
    assert_eq!(back.points_window, Some([DeviceTime(1.0), DeviceTime(2.0)]));

    // Every field is required: an artefact missing one is refused, not guessed.
    let mut partial: serde_json::Value = serde_json::from_str(&json).unwrap();
    partial.as_object_mut().unwrap().remove("loss_tracker_pct");
    assert!(serde_json::from_value::<DeviceScore>(partial).is_err());
}

/// A 200 Hz points step with 20 % of rows never captured (scattered) and 10 % of captured rows tracker-invalid: missing 20, of received 10, overall 28; the four shares sum to overall.
#[test]
fn episode_loss_counts_samples_never_received() {
    let (mut ep, _) = points_then_nod(2.0, false);
    let n_grid = ep.gazes.len();
    let kept: Vec<GazeRow> = ep.gazes.drain(..).enumerate().filter(|(k, _)| k % 5 != 2).map(|(_, g)| g).collect();
    ep.gazes = kept;
    for (k, g) in ep.gazes.iter_mut().enumerate() {
        if k % 10 == 3 {
            g.valid = Some(false);
        }
    }
    let n = ep.gazes.len();
    let s = compute_episode_metrics(0, ep, &ValidationConfig::default());
    assert_eq!(s.n_samples as usize, n);
    assert!((s.gaze_rate_hz.expect("rate") - 200.0).abs() < 1e-6, "{s:?}");
    assert_eq!(s.classifier_rate_hz, 200.0);
    assert!((s.n_expected_samples as i64 - n_grid as i64).abs() <= 1, "{} vs {n_grid}", s.n_expected_samples);
    assert!((s.loss_missing_pct - 20.0).abs() < 0.5, "{s:?}");
    assert!((s.loss_of_received_pct - 10.0).abs() < 0.5, "{s:?}");
    assert!((s.overall_data_loss_pct - 28.0).abs() < 0.5, "{s:?}");
    let sum = s.loss_missing_pct + s.loss_tracker_pct + s.loss_freshness_pct + s.loss_registration_pct;
    assert!((sum - s.overall_data_loss_pct).abs() < 1e-9, "{s:?}");
}

/// No gaze row: no rate, nothing expected, every share null (not 0 %), I2MC at its 200 Hz fallback. One row: no rate, one expected, no panic.
#[test]
fn episode_without_two_gaze_rows_states_no_rate() {
    let (mut ep, _) = points_then_nod(2.0, false);
    ep.gazes.clear();
    let s = compute_episode_metrics(0, ep, &ValidationConfig::default());
    assert_eq!(s.gaze_rate_hz, None);
    assert_eq!(s.n_expected_samples, 0);
    assert_eq!(s.classifier_rate_hz, 200.0);
    for v in [s.overall_data_loss_pct, s.loss_missing_pct, s.loss_tracker_pct, s.loss_freshness_pct, s.loss_registration_pct] {
        assert!(v.is_nan(), "{s:?}");
    }
    let json = serde_json::to_value(&s).unwrap();
    assert!(json["overall_data_loss_pct"].is_null() && json["loss_missing_pct"].is_null() && json["gaze_rate_hz"].is_null());

    let (mut ep, _) = points_then_nod(2.0, false);
    ep.gazes.truncate(1);
    let s = compute_episode_metrics(0, ep, &ValidationConfig::default());
    assert_eq!(s.gaze_rate_hz, None);
    assert_eq!(s.n_expected_samples, 1);
    assert_eq!(s.n_samples, 1);
}

/// The loss split is a share of the points step's device-time grid (no row missing here, so of every captured row too); the layout reach is that of the closest target pair.
#[test]
fn the_episode_reports_loss_shares_and_layout_reach() {
    let (mut ep, _) = points_then_nod(2.0, false);
    let n = ep.gazes.len();
    for (k, g) in ep.gazes.iter_mut().enumerate() {
        match k % 20 {
            0 => g.valid = Some(false),
            1 | 2 => {
                g.x_mm = None;
                g.dropped_by_freshness = true;
            }
            3..=5 => g.x_mm = None,
            _ => {}
        }
    }
    let s = compute_episode_metrics(0, ep, &ValidationConfig::default());
    assert_eq!(s.n_samples as usize, n);
    let share = |per_20: f64| 100.0 * (per_20 * (n / 20) as f64) / n as f64;
    assert!((s.loss_tracker_pct - share(1.0)).abs() < 1e-9, "{s:?}");
    assert!((s.loss_freshness_pct - share(2.0)).abs() < 1e-9, "{s:?}");
    assert!((s.loss_registration_pct - share(3.0)).abs() < 1e-9, "{s:?}");
    assert!((s.overall_data_loss_pct - share(6.0)).abs() < 1e-9, "{s:?}");
    assert!(s.loss_missing_pct.abs() < 1e-9, "{s:?}");
    assert!((s.loss_of_received_pct - share(6.0)).abs() < 1e-9, "{s:?}");
    assert_eq!(s.n_expected_samples as usize, n);
    assert_eq!(s.layout_max_distance_mm, crate::surface::max_viewing_distance_mm(100.0));
}

/// The score states the threshold it is judged at, the median accuracy of
/// its matched targets and whether its distance was measured.
#[test]
fn the_score_carries_the_median_accuracy_of_matched_targets() {
    let (mut ep, _) = points_then_nod(2.0, false);
    ep.accuracy_threshold_deg = 0.9;
    let s = compute_episode_metrics(0, ep, &ValidationConfig::default());
    assert_eq!(s.accuracy_threshold_deg, Some(0.9));
    let mut accs: Vec<f64> = s.targets.iter().filter(|t| t.matched_fixation).map(|t| t.acc_deg).collect();
    assert_eq!(accs.len(), 3, "{s:?}");
    accs.sort_by(f64::total_cmp);
    assert_eq!(s.median_acc_deg, accs[1]);
    assert_eq!(s.median_n, 3);
    assert!(s.classifier_distance_measured);
    // Reading it back recomputes the median from the targets.
    let mut back: DeviceScore = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    back.median_acc_deg = 42.0;
    back.rederive();
    assert_eq!((back.median_acc_deg, back.median_n), (accs[1], 3));

    // No sample on the plane: the distance is the placeholder, said so.
    let (mut ep, _) = points_then_nod(2.0, false);
    for g in &mut ep.gazes {
        g.x_mm = None;
    }
    let s = compute_episode_metrics(0, ep, &ValidationConfig::default());
    assert!(!s.classifier_distance_measured);
    assert_eq!(s.classifier_distance_mm, crate::validation::i2mc::GV_DESIGN_DISTANCE_MM);
}

const NOD_TARGETS: [(&str, f64, f64); 3] = [("T1", 50.0, 105.0), ("T2", 150.0, 105.0), ("T3", 250.0, 105.0)];

/// A 3-target episode at 200 Hz on a still pose 600 mm away. The points step dwells `dwell_s` per target, the middle one looked at 12 mm low; with `nod`, the nodding step holds the middle target 1 mm off for 10 s. Returns the unmarked capture and the first nodding row's index.
fn points_then_nod(dwell_s: f64, nod: bool) -> (CapturedEpisode, usize) {
    const T0: f64 = 1_000_000.0;
    let pose_ts = |k: usize| T0 + k as f64 / 30.0;
    let mut gazes = Vec::new();
    let mut i = 0usize;
    let mut push = |x: f64, y: f64, gazes: &mut Vec<GazeRow>| {
        let t = i as f64 * 0.005;
        let (jx, jy) = (
            ((i as f64 * 12.9898).sin() * 43758.5453).fract() - 0.5,
            ((i as f64 * 78.233).sin() * 12345.6789).fract() - 0.5,
        );
        gazes.push(GazeRow {
            surface: Some(0), surface_status: None, surface_mm: None, eye_deg: None, metric: None,
            device_ts: DeviceTime(T0 + t),
            x_px: 100.0, y_px: 100.0, valid: Some(true), source_seq: None,
            raw_x_norm: 0.5, raw_y_norm: 0.5, eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
            used_pose_device_ts: Some(DeviceTime(pose_ts((t * 30.0).floor() as usize))),
            interpolated_to_device_ts: None,
            x_norm: None, y_norm: None, x_mm: Some(x + jx), y_mm: Some(y + jy),
            dropped_by_freshness: false, refusal: None, carried_deg: None, latency_ms: None,
        });
        i += 1;
    };
    let per_target = (dwell_s / 0.005).round() as usize;
    for (k, &(_, x, y)) in NOD_TARGETS.iter().enumerate() {
        let y = if k == 1 { y + 12.0 } else { y };
        for _ in 0..per_target {
            push(x, y, &mut gazes);
        }
    }
    let nod_start = gazes.len();
    if nod {
        for _ in 0..2000 {
            push(150.0, 106.0, &mut gazes);
        }
    }
    let last = gazes.last().map_or(T0, |g| g.device_ts.secs());
    let poses = (0..)
        .map(pose_ts)
        .take_while(|&ts| ts <= last)
        .map(|ts| PoseRow {
            surface: 0,
            device_ts: DeviceTime(ts),
            rvec: Some([0.0, 0.0, 0.0]),
            tvec: Some([0.0, 0.0, 600.0]),
            distance_mm: 600.0,
            detected_tag_ids: vec![],
            reproj_err_px: None,
            processing_ms: None,
            latency_ms: None, queue_ms: None, decode_ms: None, mailbox_ms: None, handoff_ms: None,
            tracked: None,
            forward_blur: None, fit_tag_count: None, pose_tag_count: None, image_motion_px: None,
        })
        .collect();
    let episode = CapturedEpisode {
        device_label: "d".into(),
        targets_mm: NOD_TARGETS.iter().map(|&(l, x, y)| target(l, x, y)).collect(),
        gazes,
        poses,
        truncated: false,
        accuracy_threshold_deg: crate::surface::DEFAULT_ACCURACY_THRESHOLD_DEG,
        camera_matrix: None,
        surface_mm: Some((297.0, 210.0)),
        nod_start: None,
    };
    (episode, nod_start)
}

fn spatial(s: &DeviceScore) -> String {
    serde_json::json!({
        "targets": s.targets, "loss": s.overall_data_loss_pct, "n_samples": s.n_samples,
        "n_fixations": s.n_fixations, "eligible": s.n_eligible_fixations,
        "classifier_distance_mm": s.classifier_distance_mm, "dist_lim_mm": s.dist_lim_mm,
        "shift": s.global_shift_applied,
    })
    .to_string()
}

/// The nodding step holds the middle target 10 s, closer than the points step looked at it: scored with the points it wins that match (the control); split at the mark, the episode scores exactly like one that never nodded.
#[test]
fn a_marked_nodding_step_cannot_win_a_target_match() {
    let cfg = ValidationConfig::default();
    let (points_only, _) = points_then_nod(1.0, false);
    let expected = compute_episode_metrics(1, points_only, &cfg);
    let t2 = |s: &DeviceScore| s.targets[1].match_distance_mm;
    assert!(expected.targets.iter().all(|t| t.matched_fixation), "{:#?}", expected.targets);
    assert!((t2(&expected) - 12.0).abs() < 1.0, "the points step's look at T2: {}", t2(&expected));

    // Control: marked after the last row, the nodding fixation is scored
    // with the points and takes T2.
    let (mut unsplit, n) = points_then_nod(1.0, true);
    unsplit.nod_start = Some(unsplit.gazes.len());
    let control = compute_episode_metrics(1, unsplit, &cfg);
    assert!(t2(&control) < 3.0, "the nodding fixation must win T2 when scored: {}", t2(&control));

    let (mut marked, _) = points_then_nod(1.0, true);
    marked.nod_start = Some(n);
    let first_nod = marked.gazes[n].device_ts;
    let last = marked.gazes.last().unwrap().device_ts;
    let score = compute_episode_metrics(1, marked, &cfg);
    assert_eq!(score.nod_boundary, NodBoundary::Marked);
    assert_eq!(spatial(&score), spatial(&expected), "the points step alone scores the targets");
    assert_eq!(score.points_window, expected.points_window);
    assert_eq!(score.nod_window, Some([first_nod, last]));
}

/// Without a mark the split falls 2 s per target after the first sample, where the GUI starts the nodding step.
#[test]
fn an_unmarked_episode_is_split_two_seconds_per_target_after_its_start() {
    let (episode, n) = points_then_nod(2.0, true);
    let start = episode.gazes[0].device_ts.secs();
    let at = start + 2.0 * NOD_TARGETS.len() as f64;
    assert!((episode.gazes[n].device_ts.secs() - at).abs() < 1e-6, "the nodding starts at 2 s per target");
    let score = compute_episode_metrics(1, episode, &ValidationConfig::default());
    assert_eq!(score.nod_boundary, NodBoundary::Inferred);
    let [p0, p1] = score.points_window.expect("points scored");
    let [n0, _] = score.nod_window.expect("nodding scored");
    assert!((p0.secs() - start).abs() < 1e-9);
    assert!(p1.secs() < at && at - p1.secs() < 0.006, "points end at the boundary: {} vs {at}", p1.secs());
    assert!(n0.secs() >= at && n0.secs() - at < 0.006, "nodding starts at the boundary: {} vs {at}", n0.secs());
    let t2 = &score.targets[1];
    assert!(t2.matched_fixation && (t2.match_distance_mm - 12.0).abs() < 1.0, "{t2:?}");
}

/// The lag is scored on the nodding step only. Here the points step turns the head too, with gaze that measures another lag (-70 ms vs the nodding step's +34 ms): alone it gives that lag (the control). The episode's lag must be the nodding rows' score exactly, not the points rows' nor the whole capture's.
#[test]
fn the_lag_is_scored_on_the_nodding_step_only() {
    use super::lag_score::tests::{camera, episode_with, head, HOLD, SURFACE};
    use nalgebra::{Rotation3, Vector3};
    const NOD_FROM_S: f64 = 10.0;
    let (lag_s, points_lag_s) = (0.034, -0.070);
    // "No" at +-10 deg through the points step, then the nodding task.
    let pose_head = |t: f64| {
        if t < NOD_FROM_S {
            Rotation3::from_axis_angle(&Vector3::y_axis(), 10f64.to_radians() * (std::f64::consts::PI * t).sin())
        } else {
            head(t, true)
        }
    };
    let gaze_head = |t: f64| pose_head(if t < NOD_FROM_S { t + points_lag_s - lag_s } else { t });
    let (gazes, poses) = episode_with(lag_s, pose_head, gaze_head);
    let n = gazes.iter().position(|g| g.device_ts.secs() >= 1000.0 + NOD_FROM_S).expect("a nodding step");
    let lag_of = |rows: &[GazeRow]| score_lag(rows, &poses, Some(camera()), Some(SURFACE), HOLD);
    let (nod, points, whole) = (lag_of(&gazes[n..]), lag_of(&gazes[..n]), lag_of(&gazes));
    assert!(nod.usable() && (nod.lag_ms - lag_s * 1000.0).abs() < 3.0, "the nodding step: {nod:?}");
    assert!(
        points.usable() && (points.lag_ms - points_lag_s * 1000.0).abs() < 3.0,
        "control, the points step measures its own lag: {points:?}"
    );
    // Scored whole, the combine drops the points step's windows as outliers (16 rejected vs 1): the value stays near +34 ms and only the window counts tell the two apart.
    assert_ne!(whole, nod, "scored whole, the points step's windows enter the combine");

    let episode = CapturedEpisode {
        device_label: "d".into(),
        targets_mm: vec![target("C", SURFACE.0 / 2.0, SURFACE.1 / 2.0)],
        gazes: gazes.clone(),
        poses: poses.clone(),
        truncated: false,
        accuracy_threshold_deg: crate::surface::DEFAULT_ACCURACY_THRESHOLD_DEG,
        camera_matrix: Some(camera()),
        surface_mm: Some(SURFACE),
        nod_start: Some(n),
    };
    let score = compute_episode_metrics(1, episode, &ValidationConfig::default());
    assert_eq!(score.lag.as_ref(), Some(&nod), "the lag is the nodding step's");
    assert_eq!(score.points_window, Some([gazes[0].device_ts, gazes[n - 1].device_ts]));
    assert_eq!(score.nod_window, Some([gazes[n].device_ts, gazes[gazes.len() - 1].device_ts]));
}

/// An unmarked episode whose head never nods had no nodding step: every sample is scored as points (`not_found`), not only the first 2 s per target. The control nods after the inferred split and stays `inferred`.
#[test]
fn an_unmarked_episode_without_nodding_is_scored_whole() {
    use super::lag_score::tests::{camera, episode_with, head, SURFACE};
    let score = |nod: bool| {
        let (gazes, poses) = episode_with(0.0, |t| head(t, nod), |t| head(t, nod));
        let span = [gazes[0].device_ts, gazes[gazes.len() - 1].device_ts];
        let episode = CapturedEpisode {
            device_label: "d".into(),
            targets_mm: vec![target("C", SURFACE.0 / 2.0, SURFACE.1 / 2.0)],
            gazes,
            poses,
            truncated: false,
            accuracy_threshold_deg: crate::surface::DEFAULT_ACCURACY_THRESHOLD_DEG,
            camera_matrix: Some(camera()),
            surface_mm: Some(SURFACE),
            nod_start: None,
        };
        (compute_episode_metrics(1, episode, &ValidationConfig::default()), span)
    };
    let (still, span) = score(false);
    assert_eq!(still.nod_boundary, NodBoundary::NotFound);
    assert_eq!(still.lag.as_ref().map(|l| l.status), Some(LagStatus::NoHeadMotion));
    assert_eq!(still.points_window, Some(span), "the whole capture is the points step");
    assert_eq!(still.nod_window, None);

    let (nodded, _) = score(true);
    assert_eq!(nodded.nod_boundary, NodBoundary::Inferred, "control: {:?}", nodded.lag);
    assert!(nodded.nod_window.is_some());
}

/// A sample on a surface tilted `tilt_deg` about x, posed so surface point `aim` lies on the camera axis `los_mm` away: perpendicular distance `los_mm · cos(tilt)`; a mm along y subtends about `cos(tilt)` of one across.
pub(super) fn tilted(t: f64, (x, y): (f64, f64), tilt_deg: f64, los_mm: f64, aim: (f64, f64)) -> GazeSampleMm {
    let (sn, cs) = tilt_deg.to_radians().sin_cos();
    let r = [1.0, 0.0, 0.0, 0.0, cs, -sn, 0.0, sn, cs];
    let t_cam = [-aim.0, -cs * aim.1, los_mm - sn * aim.1];
    GazeSampleMm {
        surface: 0,
        device_ts: DeviceTime(t),
        x_mm: x,
        y_mm: y,
        distance_mm: los_mm * cs,
        r_obj_to_cam: r,
        t_obj_to_cam: t_cam,
        lost: false,
    }
}

/// Angle between two surface points under a sample's pose: head-on on the axis `2·atan(d / 2D)`; on a 60° tilt a step along depth subtends what the geometry says, not `step / D`; scaling mm and translation together changes nothing.
#[test]
fn the_surface_angle_follows_the_geometry() {
    let head_on = tilted(0.0, (0.0, 0.0), 0.0, 600.0, (0.0, 0.0));
    let a = head_on.angle_deg((-10.0, 0.0), (10.0, 0.0));
    assert!((a - 2.0 * (10.0f64 / 600.0).atan().to_degrees()).abs() < 1e-12, "{a}");

    // 60° about x, aim on the axis 600 mm away: (0, y) sits at (0, y·cos60, 600 + y·sin60) in the camera frame.
    let tilt = tilted(0.0, (0.0, 0.0), 60.0, 600.0, (0.0, 0.0));
    let y = 50.0;
    let (sn, cs) = 60f64.to_radians().sin_cos();
    let analytic = (y * cs).atan2(600.0 + y * sn).to_degrees();
    let got = tilt.angle_deg((0.0, 0.0), (0.0, y));
    assert!((got - analytic).abs() < 1e-9, "{got} vs {analytic}");
    assert!(got < 0.6 * (y / 600.0).atan().to_degrees(), "depth is foreshortened: {got}");

    // Millimetres are a unit, not a scale: × 1000 on mm and t is the same angle.
    let mut big = tilt;
    big.t_obj_to_cam = tilt.t_obj_to_cam.map(|v| v * 1000.0);
    let scaled = big.angle_deg((0.0, 0.0), (0.0, y * 1000.0));
    assert!((scaled - got).abs() < 1e-12, "{scaled} vs {got}");
}

/// No usable pose, no angle: NaN never passes a gate and never reads as a perfect 0 deg accuracy.
#[test]
fn the_surface_angle_is_nan_without_a_usable_pose() {
    let ok = tilted(0.0, (0.0, 0.0), 0.0, 600.0, (0.0, 0.0));
    let (a, b) = ((0.0, 0.0), (10.0, 0.0));
    assert!(ok.angle_deg(a, b).is_finite());
    assert!(GazeSampleMm { lost: true, ..ok }.angle_deg(a, b).is_nan(), "lost");
    assert!(GazeSampleMm { r_obj_to_cam: [0.0; 9], ..ok }.angle_deg(a, b).is_nan(), "zero R");
    let mut sheared = ok;
    sheared.r_obj_to_cam[0] = 2.0;
    assert!(sheared.angle_deg(a, b).is_nan(), "not a rotation");
    // Unit but not orthogonal columns: (1,0,0) and (s,c,0) at 45°.
    let mut skewed = ok;
    let h = std::f64::consts::FRAC_1_SQRT_2;
    skewed.r_obj_to_cam = [1.0, h, 0.0, 0.0, h, 0.0, 0.0, 0.0, 1.0];
    assert!(skewed.angle_deg(a, b).is_nan(), "unit columns, not orthogonal");
    assert!(GazeSampleMm { t_obj_to_cam: [0.0; 3], ..ok }.angle_deg(a, b).is_nan(), "a point at the camera centre");
    assert!(GazeSampleMm { t_obj_to_cam: [0.0, 0.0, -600.0], ..ok }.angle_deg(a, b).is_nan(), "behind the camera");
    assert!(ok.angle_deg((f64::NAN, 0.0), b).is_nan(), "non-finite input");
    assert!(ok.angle_deg(a, (f64::INFINITY, 0.0)).is_nan(), "infinite input");
}
