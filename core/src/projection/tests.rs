use super::*;
use crate::camera::CalibrationData;
use fixture::wins;
use crate::device::{DeviceBlueprint, DeviceType};

fn identity_blueprint() -> DeviceBlueprint {
    // CalibrationData::identity() makes pixel (x, y) the ray (x, y, 1).
    DeviceBlueprint {
        device_type: DeviceType::Neon,
        device_id_numeric: 1,
        device_id_hardware: "test".into(),
        name: "test".into(),
        label: "test".into(),
        address: "0.0.0.0".into(),
        port: 0,
        calibration: CalibrationData::identity(),
        configured_gaze_hz: None,
        calibration_miss: None,
        camera_unit_id: None,
        attached_unit_id: None,
    }
}

fn head_on_video(ts: f64, distance_mm: f64) -> SceneRegistration {
    SceneRegistration {
        surface: 0,
        device_id_numeric: 1,
        timestamp: DeviceTime(ts),
        rvec: Some(Vector3::new(0.0, 0.0, 0.0)),
        tvec: Some(Vector3::new(0.0, 0.0, distance_mm)),
        distance_mm,
        width: 0,
        height: 0,
        detected_tags: Default::default(),
        source_seq: None,
        processing_duration_ms: None,
        // A well-registered frame under the residual gate; `None` residual would be a degenerate solve.
        reprojection_error_px: Some(0.3),
        // Four tags: past MIN_POSE_TAGS, where the degeneracy tier measured zero bad poses.
        pose_tag_count: 4,
        surface_overlay: None,
        timing: None,
        tracked: false,
        image_motion: None,
        forward_blurred: false,
    }
}

fn gaze(ts: f64, x: f64, y: f64) -> GazeSample {
    GazeSample {
        lens_refused: false,
        device_id_numeric: 1,
        timestamp: DeviceTime(ts),
        x,
        y,
        valid: None,
        source_seq: None,
        raw_x_norm: 0.0,
        raw_y_norm: 0.0,
        eye: crate::device::EyeState::default(),
        host_ingress: None,
    }
}

#[test]
fn new_rejects_singular_camera_matrix() {
    let mut bp = identity_blueprint();
    bp.calibration.camera_matrix = nalgebra::Matrix3::zeros();
    assert!(ProjectionStage::new(&bp).is_err(), "singular K must be refused");

    bp.calibration.camera_matrix = nalgebra::Matrix3::identity() * f64::NAN;
    assert!(ProjectionStage::new(&bp).is_err(), "non-finite K must be refused");
}

#[test]
fn project_gaze_refuses_with_no_anchor_before_any_video() {
    let f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    assert_eq!(f.project_gaze(&gaze(0.0, 0.0, 0.0)), Err(Refusal::NoAnchor));
}

#[test]
fn project_gaze_head_on_recovers_ray_intersection() {
    // Identity calibration, head-on surface 1000 mm ahead: pixel (x, y) lands at (x*1000, y*1000) mm.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&head_on_video(0.005, 1000.0));

    let p = f.project_gaze(&gaze(0.005, 0.01, 0.02)).expect("project");
    assert!((p.x_mm - 10.0).abs() < 1e-6, "x_mm = {}", p.x_mm);
    assert!((p.y_mm - 20.0).abs() < 1e-6, "y_mm = {}", p.y_mm);
    assert!((p.used_pose_device_ts - DeviceTime(0.005)).abs() < 1e-12);
}

#[test]
fn project_gaze_refuses_off_plane_when_ray_parallel_to_surface() {
    // Surface rotated 90 deg about X: the principal-axis ray is parallel to the plane, no intersection.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&SceneRegistration {
        surface: 0,
        rvec: Some(Vector3::new(std::f64::consts::FRAC_PI_2, 0.0, 0.0)),
        ..head_on_video(0.005, 1000.0)
    });
    assert_eq!(f.project_gaze(&gaze(0.005, 0.0, 0.0)), Err(Refusal::OffPlane));
}

#[test]
fn project_gaze_refuses_when_pose_is_older_than_max_age() {
    // Pose at 1.000 s, gaze at 1.060 s: 60 ms age > 50 ms gate.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&head_on_video(1.000, 1000.0));
    assert_eq!(f.project_gaze(&gaze(1.060, 0.01, 0.02)), Err(Refusal::Stale));
}

#[test]
fn project_gaze_accepts_when_pose_age_within_max_age() {
    // 40 ms < 50 ms: still projects.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&head_on_video(1.000, 1000.0));
    assert!(f.project_gaze(&gaze(1.040, 0.01, 0.02)).is_ok());
}

#[test]
fn with_max_pose_age_seconds_overrides_the_default_gate() {
    // Default gate (50 ms) rejects a 100 ms-old pose; raised to 200 ms, the same gaze projects.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration")
        .with_max_pose_age_seconds(0.200);
    f.update_spatial_truth(&head_on_video(1.000, 1000.0));
    assert!(f.project_gaze(&gaze(1.100, 0.01, 0.02)).is_ok());

    // Tightening to 5 ms rejects a 40 ms gaze the default accepts.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration")
        .with_max_pose_age_seconds(0.005);
    f.update_spatial_truth(&head_on_video(1.000, 1000.0));
    assert_eq!(f.project_gaze(&gaze(1.040, 0.01, 0.02)), Err(Refusal::Stale));
}

#[test]
fn project_gaze_accepts_gaze_arriving_within_one_rtp_tick_before_the_pose() {
    // A small negative age is timestamp quantisation (200 Hz gaze RTP clock: up to one 5 ms tick), not staleness or a fault.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&head_on_video(1.000, 1000.0));
    // Gaze 4 ms before the pose: inside MAX_POSE_LEAD_SECONDS.
    assert!(f.project_gaze(&gaze(0.996, 0.01, 0.02)).is_ok());
    assert_eq!(f.refused_lead_count(), 0, "an in-tick lead is not a refusal");
}

// ── pose-lead gate (the negative side) ───────────────────────────────

#[test]
fn project_gaze_refuses_a_pose_leading_the_gaze_past_the_lead_bound() {
    // 6 ms of lead is past one gaze RTP tick and not causal: the clock mappings disagree. Refuse, and say which side.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&head_on_video(1.000, 1000.0));
    assert_eq!(f.project_gaze(&gaze(0.994, 0.01, 0.02)), Err(Refusal::Lead));
    assert_eq!(f.refused_lead_count(), 1);
    assert_eq!(f.refused_stale_count(), 0, "a lead is not staleness");
}

#[test]
fn both_temporal_bounds_are_inclusive_at_their_boundary() {
    // Boundary offsets are powers of two (2^-7 s) with thresholds overridden to match: `1.0 - 0.005` is not exactly 5 ms in binary64. Both sides accept `|dt|` equal to the bound.
    const EXACT: f64 = 0.007_812_5;

    let mut f = ProjectionStage::new(&identity_blueprint())
        .expect("valid calibration")
        .with_max_pose_lead_seconds(EXACT)
        .with_max_pose_age_seconds(EXACT);
    f.update_spatial_truth(&head_on_video(1.000, 1000.0));

    assert!(
        f.project_gaze(&gaze(1.0 - EXACT, 0.01, 0.02)).is_ok(),
        "lead exactly at the bound must project"
    );
    assert!(
        f.project_gaze(&gaze(1.0 + EXACT, 0.01, 0.02)).is_ok(),
        "age exactly at the bound must project"
    );
    assert_eq!(f.refused_lead_count() + f.refused_stale_count(), 0);

    // One representable step past the bound, either way, is refused.
    assert_eq!(f.project_gaze(&gaze(1.0 - EXACT * 1.001, 0.01, 0.02)), Err(Refusal::Lead));
    assert_eq!(f.project_gaze(&gaze(1.0 + EXACT * 1.001, 0.01, 0.02)), Err(Refusal::Stale));
    assert_eq!(f.refused_lead_count(), 1);
    assert_eq!(f.refused_stale_count(), 1);
}

#[test]
fn with_max_pose_lead_seconds_overrides_the_default_lead_bound() {
    // Loosened to 40 ms: a 33 ms lead the default refuses now projects.
    let mut f = ProjectionStage::new(&identity_blueprint())
        .expect("valid calibration")
        .with_max_pose_lead_seconds(0.040);
    f.update_spatial_truth(&head_on_video(1.000, 1000.0));
    assert!(f.project_gaze(&gaze(0.967, 0.01, 0.02)).is_ok());

    // Tightened to zero: any lead is refused, a fresh sample on the other side still projects.
    let mut f = ProjectionStage::new(&identity_blueprint())
        .expect("valid calibration")
        .with_max_pose_lead_seconds(0.0);
    f.update_spatial_truth(&head_on_video(1.000, 1000.0));
    assert_eq!(f.project_gaze(&gaze(0.999, 0.01, 0.02)), Err(Refusal::Lead));
    assert!(f.project_gaze(&gaze(1.001, 0.01, 0.02)).is_ok());
}

#[test]
fn an_infinite_lead_bound_restores_the_one_sided_gate() {
    // Explicit opt-out for an offline caller that wants to observe leads. The stale side is unaffected.
    let mut f = ProjectionStage::new(&identity_blueprint())
        .expect("valid calibration")
        .with_max_pose_lead_seconds(f64::INFINITY);
    f.update_spatial_truth(&head_on_video(1.000, 1000.0));
    assert!(f.project_gaze(&gaze(-5.000, 0.01, 0.02)).is_ok());
    assert_eq!(f.refused_lead_count(), 0);
    assert_eq!(f.project_gaze(&gaze(1.060, 0.01, 0.02)), Err(Refusal::Stale));
    assert_eq!(f.refused_stale_count(), 1);
}

#[test]
fn a_negative_or_nan_lead_bound_collapses_to_refusing_every_lead() {
    // The argument is a magnitude: unclamped, a negative would become a minimum age and NaN would disable the guard. Both must land strict.
    for bogus in [-1.0, f64::NAN] {
        let mut f = ProjectionStage::new(&identity_blueprint())
            .expect("valid calibration")
            .with_max_pose_lead_seconds(bogus);
        f.update_spatial_truth(&head_on_video(1.000, 1000.0));
        assert!(
            f.project_gaze(&gaze(1.001, 0.01, 0.02)).is_ok(),
            "bound {bogus} must not reject a fresh sample"
        );
        assert_eq!(
            f.project_gaze(&gaze(0.999, 0.01, 0.02)),
            Err(Refusal::Lead),
            "bound {bogus} must refuse every lead"
        );
    }
}

#[test]
fn worst_refused_lead_keeps_the_largest_not_the_latest() {
    // Magnitude is the diagnosis: a 2 s lead is a bootstrap mapping fault, 6 ms is jitter. A later small lead must not erase the big one.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    assert_eq!(f.worst_refused_pose_lead_seconds(), None, "nothing refused yet");

    f.update_spatial_truth(&head_on_video(1.000, 1000.0));
    assert_eq!(f.project_gaze(&gaze(-1.000, 0.01, 0.02)), Err(Refusal::Lead));
    assert_eq!(f.project_gaze(&gaze(0.994, 0.01, 0.02)), Err(Refusal::Lead));

    let worst = f.worst_refused_pose_lead_seconds().expect("two leads refused");
    assert!((worst - 2.000).abs() < 1e-6, "worst lead = {worst}");
    assert_eq!(f.refused_lead_count(), 2);
}

#[test]
fn anchor_device_ts_exposes_the_pose_a_refusal_was_measured_against() {
    // The signed age of a refused sample must be recoverable: `project_gaze` names the side, not the magnitude.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    assert_eq!(f.anchor_device_ts(), None, "no anchor before the first pose");

    f.update_spatial_truth(&head_on_video(1.000, 1000.0));
    assert_eq!(f.project_gaze(&gaze(0.900, 0.01, 0.02)), Err(Refusal::Lead));
    let anchor = f.anchor_device_ts().expect("anchor set");
    assert!((anchor - DeviceTime(1.000)).abs() < 1e-12);
    // Signed age for the refused row: -100 ms, a lead, distinguishable from a stale drop.
    let signed_age = 0.900 - anchor.secs();
    assert!((signed_age + 0.100).abs() < 1e-9, "signed age = {signed_age}");
}

#[test]
fn a_frozen_future_anchor_reads_as_lead_refusals_not_as_clean_data() {
    // Composite failure the lead bound exists for: one frame mapped into the future freezes the anchor (later poses OutOfOrder) and makes every gaze age negative, giving a stationary plane with zero recorded rejections.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    assert_eq!(
        f.update_spatial_truth(&head_on_video(10.000, 1000.0)),
        PoseUpdate::Accepted
    );
    assert_eq!(
        f.update_spatial_truth(&head_on_video(1.000, 1000.0)),
        PoseUpdate::OutOfOrder,
        "the future anchor freezes the plane"
    );
    for i in 0..5 {
        let ts = 1.000 + f64::from(i) * 0.005;
        assert_eq!(f.project_gaze(&gaze(ts, 0.01, 0.02)), Err(Refusal::Lead));
    }
    assert_eq!(f.refused_lead_count(), 5, "every sample refused for lead");
    let worst = f.worst_refused_pose_lead_seconds().expect("leads refused");
    assert!((worst - 9.000).abs() < 1e-6, "worst lead = {worst}");
}

#[test]
fn failed_video_pose_does_not_update_anchor() {
    // PnP failure (rvec/tvec = None) leaves the anchor untouched.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&head_on_video(0.005, 1000.0));
    let ts_before = f.anchor_device_ts().expect("pose set");

    f.update_spatial_truth(&SceneRegistration {
        surface: 0,
        timestamp: DeviceTime(0.040),
        rvec: None,
        tvec: None,
        distance_mm: 0.0,
        ..head_on_video(0.040, 0.0)
    });
    assert_eq!(f.anchor_device_ts().expect("pose kept"), ts_before);

    // Projection still uses the earlier anchor.
    let p = f.project_gaze(&gaze(0.045, 0.01, 0.02)).expect("project");
    assert!((p.used_pose_device_ts - DeviceTime(0.005)).abs() < 1e-12);
}

// ── residual gate ────────────────────────────────────────────────────

#[test]
fn pose_above_residual_gate_is_refused_and_leaves_the_anchor() {
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    assert_eq!(
        f.update_spatial_truth(&head_on_video(0.005, 1000.0)),
        PoseUpdate::Accepted
    );

    // A newer frame with a residual past the gate would move the surface 500 mm closer; it must not be adopted. `head_on_video` has four tags, so the over-determined ceiling applies.
    let bad = SceneRegistration {
        surface: 0,
        reprojection_error_px: Some(MAX_REPROJ_ERROR_PX_OVERDETERMINED + 0.1),
        ..head_on_video(0.010, 500.0)
    };
    assert_eq!(
        f.update_spatial_truth(&bad),
        PoseUpdate::HighResidual {
            reproj_err_px: Some(MAX_REPROJ_ERROR_PX_OVERDETERMINED + 0.1)
        }
    );

    let p = f.project_gaze(&gaze(0.012, 0.01, 0.02)).expect("project");
    assert!((p.used_pose_device_ts - DeviceTime(0.005)).abs() < 1e-12, "anchor moved");
    assert!((p.x_mm - 10.0).abs() < 1e-6, "projected off the old anchor");
}

#[test]
fn pose_at_the_residual_gate_is_accepted() {
    // Boundary is inclusive.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    let at_gate = SceneRegistration {
        surface: 0,
        reprojection_error_px: Some(MAX_REPROJ_ERROR_PX_OVERDETERMINED),
        ..head_on_video(0.005, 1000.0)
    };
    assert_eq!(f.update_spatial_truth(&at_gate), PoseUpdate::Accepted);
}

#[test]
fn pose_without_a_computable_residual_is_refused() {
    // `None` alongside a pose means Z ≈ 0: a degenerate solve, not unmeasured.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    let degenerate = SceneRegistration {
        surface: 0,
        reprojection_error_px: None,
        ..head_on_video(0.005, 1000.0)
    };
    assert_eq!(
        f.update_spatial_truth(&degenerate),
        PoseUpdate::HighResidual { reproj_err_px: None }
    );
    assert_eq!(f.project_gaze(&gaze(0.006, 0.01, 0.02)), Err(Refusal::NoAnchor));
}

/// A forward-blur fit has no corners, so no residual; `forward_blurred` separates it from the degenerate solve. It passed the frame's photometric gate instead.
#[test]
fn a_forward_blurred_pose_is_not_a_degenerate_solve() {
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    let fitted = SceneRegistration {
        surface: 0,
        reprojection_error_px: None,
        forward_blurred: true,
        ..head_on_video(0.005, 1000.0)
    };
    assert_eq!(f.update_spatial_truth(&fitted), PoseUpdate::Accepted);
    assert!(f.project_gaze(&gaze(0.006, 0.01, 0.02)).is_ok());
}

/// The bypass is on the residual only: a fit too thin to constrain the plane stays under-determined.
#[test]
fn a_forward_blurred_pose_still_faces_the_count_gate() {
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    let thin = SceneRegistration {
        surface: 0,
        reprojection_error_px: None,
        forward_blurred: true,
        pose_tag_count: 1,
        ..head_on_video(0.005, 1000.0)
    };
    assert_eq!(
        f.update_spatial_truth(&thin),
        PoseUpdate::UnderdeterminedFit { pose_tag_count: 1 }
    );
}

#[test]
fn with_max_reproj_error_px_overrides_the_default_gate() {
    // Loosened: the packet the default refuses is accepted.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration")
        .with_max_reproj_error_px(50.0);
    let noisy = SceneRegistration {
        surface: 0,
        reprojection_error_px: Some(20.0),
        ..head_on_video(0.005, 1000.0)
    };
    assert_eq!(f.update_spatial_truth(&noisy), PoseUpdate::Accepted);

    // Tightened: a residual the default accepts is refused.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration")
        .with_max_reproj_error_px(0.1);
    assert_eq!(
        f.update_spatial_truth(&head_on_video(0.005, 1000.0)),
        PoseUpdate::HighResidual { reproj_err_px: Some(0.3) }
    );
}

#[test]
fn non_positive_gate_disables_the_check() {
    // Explicit opt-out (the degeneracy tier observes the solver before the gate).
    for disabled in [f64::INFINITY, 0.0, -1.0] {
        let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration")
            .with_max_reproj_error_px(disabled);
        let awful = SceneRegistration {
            surface: 0,
            reprojection_error_px: Some(1_000.0),
            ..head_on_video(0.005, 1000.0)
        };
        assert_eq!(
            f.update_spatial_truth(&awful),
            PoseUpdate::Accepted,
            "gate {disabled} should be disabled"
        );
    }
}

// ── correspondence-count rule ────────────────────────────────────────

#[test]
fn single_tag_pose_is_refused_however_good_its_residual_looks() {
    // A 4-point fit is exactly determined, so a small residual is no evidence. This packet would pass the residual gate.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    let one_tag = SceneRegistration {
        surface: 0,
        reprojection_error_px: Some(0.01),
        pose_tag_count: 1,
        ..head_on_video(0.005, 1000.0)
    };
    assert_eq!(
        f.update_spatial_truth(&one_tag),
        PoseUpdate::UnderdeterminedFit { pose_tag_count: 1 }
    );
    assert_eq!(f.project_gaze(&gaze(0.006, 0.01, 0.02)), Err(Refusal::NoAnchor));
}

#[test]
fn count_rule_is_checked_before_the_residual_gate() {
    // Both gates would reject this; the count is the more specific diagnosis and must be reported.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    let bad_both = SceneRegistration {
        surface: 0,
        reprojection_error_px: Some(MAX_REPROJ_ERROR_PX * 10.0),
        pose_tag_count: 1,
        ..head_on_video(0.005, 1000.0)
    };
    assert_eq!(
        f.update_spatial_truth(&bad_both),
        PoseUpdate::UnderdeterminedFit { pose_tag_count: 1 }
    );
}

#[test]
fn two_tags_is_enough_to_be_judged_on_residual() {
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    let two_tags = SceneRegistration {
        surface: 0,
        pose_tag_count: MIN_POSE_TAGS,
        ..head_on_video(0.005, 1000.0)
    };
    assert_eq!(f.update_spatial_truth(&two_tags), PoseUpdate::Accepted);
}

#[test]
fn with_min_pose_tags_zero_disables_the_count_rule() {
    let mut f = ProjectionStage::new(&identity_blueprint())
        .expect("valid calibration")
        .with_min_pose_tags(0);
    let one_tag = SceneRegistration {
        surface: 0,
        pose_tag_count: 1,
        ..head_on_video(0.005, 1000.0)
    };
    assert_eq!(f.update_spatial_truth(&one_tag), PoseUpdate::Accepted);
}

#[test]
fn out_of_order_frame_is_reported_not_silently_dropped() {
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&head_on_video(0.010, 1000.0));
    assert_eq!(
        f.update_spatial_truth(&head_on_video(0.005, 1000.0)),
        PoseUpdate::OutOfOrder
    );
}

// Device-time anchor selection and bracketing.
//
// Identity camera, closed-form values: pixel (x, y) is the ray (x, y, 1); pose `rvec = (0, 0, th)`, `tvec = (0, 0, d)` has normal (0, 0, 1), lambda = d, surface point `R^T (x*d, y*d, 0)`.

/// A video packet with explicit z rotation and distance, so a bracket can differ in rotation, translation, or both.
fn posed_video(ts: f64, theta: f64, distance_mm: f64) -> SceneRegistration {
    SceneRegistration {
        surface: 0,
        rvec: Some(Vector3::new(0.0, 0.0, theta)),
        tvec: Some(Vector3::new(0.0, 0.0, distance_mm)),
        ..head_on_video(ts, distance_mm)
    }
}

/// Gaze arrives in bursts, so a frame captured after a sample is already installed when it is processed. Newest-installed refused it for lead; device-time choice brackets it.
#[test]
fn a_burst_delayed_sample_is_bracketed_instead_of_refused_for_lead() {
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&head_on_video(1.000, 1000.0));
    f.update_spatial_truth(&head_on_video(1.033, 1000.0));

    // 1.010 is 23 ms behind the newest pose, past MAX_POSE_LEAD_SECONDS: a single-anchor rule would refuse it.
    let p = f.project_gaze(&gaze(1.010, 0.01, 0.02)).expect("bracketed");
    assert!((p.used_pose_device_ts - DeviceTime(1.000)).abs() < 1e-12, "earlier endpoint");
    assert_eq!(p.interpolated_to_device_ts, Some(DeviceTime(1.033)), "later endpoint");
    assert_eq!(f.refused_lead_count(), 0, "nothing refused");
    assert_eq!(f.interpolated_count(), 1);
}

/// Translation is linear in the bracket parameter; the sample sits where its own timestamp puts it.
#[test]
fn a_bracketed_anchor_interpolates_translation_at_the_samples_own_time() {
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&posed_video(1.000, 0.0, 1000.0));
    f.update_spatial_truth(&posed_video(1.040, 0.0, 2000.0));

    // Halfway: d = 1500, so x_mm = 0.01 · 1500 = 15.
    let mid = f.project_gaze(&gaze(1.020, 0.01, 0.02)).expect("bracketed");
    assert!((mid.x_mm - 15.0).abs() < 1e-9, "x_mm = {}", mid.x_mm);
    assert!((mid.y_mm - 30.0).abs() < 1e-9, "y_mm = {}", mid.y_mm);

    // A quarter of the way: d = 1250 (the timestamp is used, not a fixed split).
    let q = f.project_gaze(&gaze(1.010, 0.01, 0.02)).expect("bracketed");
    assert!((q.x_mm - 12.5).abs() < 1e-9, "x_mm = {}", q.x_mm);
}

/// Rotation is slerped: a matrix midpoint is not a rotation.
#[test]
fn a_bracketed_anchor_slerps_rotation() {
    use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&posed_video(1.000, 0.0, 1000.0));
    f.update_spatial_truth(&posed_video(1.040, FRAC_PI_2, 1000.0));

    // Halfway between 0 and 90° about z is 45°; gaze on x gives Rᵀ·(x·d, 0, 0) = (cos 45° · 10, −sin 45° · 10).
    let p = f.project_gaze(&gaze(1.020, 0.01, 0.0)).expect("bracketed");
    let expect = FRAC_PI_4.cos() * 10.0;
    assert!((p.x_mm - expect).abs() < 1e-9, "x_mm = {} vs {expect}", p.x_mm);
    assert!((p.y_mm + expect).abs() < 1e-9, "y_mm = {}", p.y_mm);
}

/// A sample picks its own neighbours out of the ring, not whatever landed last.
#[test]
fn anchor_selection_uses_device_time_not_the_newest_pose() {
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    for (i, ts) in [1.000, 1.033, 1.066].iter().enumerate() {
        f.update_spatial_truth(&posed_video(*ts, 0.0, 1000.0 + i as f64 * 1000.0));
    }
    let p = f.project_gaze(&gaze(1.005, 0.01, 0.0)).expect("bracketed");
    assert!((p.used_pose_device_ts - DeviceTime(1.000)).abs() < 1e-12);
    assert_eq!(p.interpolated_to_device_ts, Some(DeviceTime(1.033)));
    assert!(
        (f.anchor_device_ts().expect("anchor") - DeviceTime(1.066)).abs() < 1e-12,
        "the newest pose is still the newest; it just is not this sample's"
    );
}

/// A bracket no wider than `MAX_BRACKET_SPAN_SECONDS` is interpolated whatever the endpoints' ages; the boundary itself is admitted.
#[test]
fn a_bracket_within_the_span_bound_is_interpolated_live() {
    assert_eq!(0.9 - 0.5, MAX_BRACKET_SPAN_SECONDS, "f64-exact boundary");
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&head_on_video(0.5, 1000.0));
    f.update_spatial_truth(&head_on_video(0.9, 1000.0));
    // 200 ms from both ends: only the span admits it.
    let p = f.project_gaze(&gaze(0.7, 0.01, 0.02)).expect("bracketed");
    assert_eq!(p.interpolated_to_device_ts, Some(DeviceTime(0.9)));
    assert_eq!((f.interpolated_count(), f.refused_stale_count()), (1, 0));
}

/// Both ends inclusive: a pose exactly at `from` or `to` counts; a gap equal to the max is fine.
#[test]
fn poses_gap_free_needs_poses_beyond_both_ends_and_no_wide_gap() {
    let ts = [0.0, 0.05, 0.1, 0.2];
    assert!(poses_gap_free(&ts, 0.01, 0.09, 0.07));
    assert!(poses_gap_free(&ts, 0.0, 0.1, 0.07), "exact stamps: from == ts[0], to == ts[2]");
    assert!(poses_gap_free(&ts, 0.05, 0.05, 0.07));
    assert!(!poses_gap_free(&ts, -0.01, 0.09, 0.07), "no pose before");
    assert!(!poses_gap_free(&ts, 0.01, 0.21, 0.07), "no pose after");
    assert!(poses_gap_free(&ts, 0.01, 0.2, 0.1), "to == last stamp, gap == max");
    assert!(!poses_gap_free(&ts, 0.01, 0.2, 0.07), "gap 0.1 > 0.07 inside span");
    assert!(!poses_gap_free(&[], 0.0, 1.0, 0.07));
}

/// A reversed or NaN range has no bracket: false, never a panic or a one-pose true.
#[test]
fn poses_gap_free_reversed_or_nan_range_is_false() {
    let ts = [0.0, 0.05, 0.1, 0.2];
    assert!(!poses_gap_free(&ts, 0.21, 0.04, 0.07), "slice [3..=1] before the guard");
    assert!(!poses_gap_free(&ts, 0.15, 0.05, 0.07), "one-pose slice before the guard");
    assert!(!poses_gap_free(&ts, 0.01, f64::NAN, 0.07), "to NaN");
    assert!(!poses_gap_free(&ts, f64::NAN, 0.09, 0.07), "from NaN");
}

/// Two frames with one device stamp: a point range on them is bracketed.
#[test]
fn poses_gap_free_duplicate_stamps_at_point_range_is_bracketed() {
    assert!(poses_gap_free(&[0.05, 0.05, 0.05], 0.05, 0.05, 0.07));
    assert!(poses_gap_free(&[0.0, 0.05, 0.05, 0.05, 0.1], 0.05, 0.05, 0.07));
}

/// Tags lost for two seconds, no motion carry: the mid-gap sample is refused Stale, not placed on the chord.
#[test]
fn a_sample_deep_in_a_long_gap_is_refused_live() {
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&head_on_video(1.0, 1000.0));
    f.update_spatial_truth(&head_on_video(3.0, 1000.0));
    assert_eq!(f.project_gaze(&gaze(2.0, 0.01, 0.02)), Err(Refusal::Stale));
    assert_eq!((f.refused_stale_count(), f.interpolated_count()), (1, 0));
}

/// Within `max_pose_age` of either end of a long gap the sample is interpolated; distance == age (f64-exact) is admitted on the later endpoint, where no hold could rescue it.
#[test]
fn a_sample_near_a_long_gap_endpoint_is_interpolated_live() {
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&head_on_video(1.0, 1000.0));
    f.update_spatial_truth(&head_on_video(3.0, 1000.0));
    for ts in [1.030, 2.970] {
        let p = f.project_gaze(&gaze(ts, 0.01, 0.02)).expect("near an endpoint");
        assert_eq!(p.interpolated_to_device_ts, Some(DeviceTime(3.0)));
    }
    assert_eq!((f.interpolated_count(), f.refused_stale_count()), (2, 0));
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration").with_max_pose_age_seconds(0.0625);
    f.update_spatial_truth(&head_on_video(1.0, 1000.0));
    f.update_spatial_truth(&head_on_video(2.0, 1000.0));
    assert_eq!(2.0 - 1.9375, 0.0625);
    let p = f.project_gaze(&gaze(1.9375, 0.01, 0.02)).expect("distance == age admitted");
    assert_eq!(p.interpolated_to_device_ts, Some(DeviceTime(2.0)));
}

/// The bracket's age reach never becomes a hold on a later pose: before the first pose by more than the lead, refused.
#[test]
fn a_pose_ahead_beyond_the_lead_is_still_refused() {
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&head_on_video(1.0, 1000.0));
    assert_eq!(f.project_gaze(&gaze(0.990, 0.01, 0.02)), Err(Refusal::Lead));
    assert_eq!(f.refused_lead_count(), 1);
}

/// Surface 0 would win the rank (nearer, inside) were its two-second chord admitted; it is not, so the surface with a measured pose answers.
#[test]
fn a_deep_gap_on_one_surface_yields_to_the_anchored_surface_live() {
    let mut f = wall_and_monitor();
    f.update_spatial_truth(&on_surface(1.0, 600.0, 0));
    f.update_spatial_truth(&on_surface(1.98, 2000.0, 1));
    f.update_spatial_truth(&on_surface(3.0, 600.0, 0));
    let a = f.project_all(&gaze(2.0, 0.01, 0.01));
    let p = a.chosen.expect("surface 1 answers");
    assert_eq!(p.surface, 1);
    assert_eq!(p.interpolated_to_device_ts, None);
    assert_eq!(a.on(0), Some(&Err(Refusal::Stale)));
    assert_eq!(f.interpolated_count(), 0);
}

/// A refusal needs one side present, so the two counters are unambiguous (stale: video missed frames; lead: gaze after its pose).
#[test]
fn a_refusal_names_the_only_side_there_was() {
    // Only a pose behind, 100 ms: past the 50 ms hold budget.
    let mut stale = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    stale.update_spatial_truth(&head_on_video(1.000, 1000.0));
    assert_eq!(stale.project_gaze(&gaze(1.100, 0.01, 0.02)), Err(Refusal::Stale));
    assert_eq!(stale.interpolated_count(), 0);
    assert_eq!(stale.refused_stale_count(), 1);
    assert_eq!(stale.refused_lead_count(), 0);

    // Only a pose ahead, leading by 40 ms: past the 5 ms lead bound, the one bound that applies to a held future plane.
    let mut lead = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    lead.update_spatial_truth(&head_on_video(1.100, 1000.0));
    assert_eq!(lead.project_gaze(&gaze(1.060, 0.01, 0.02)), Err(Refusal::Lead));
    assert_eq!(lead.refused_lead_count(), 1);
    assert_eq!(lead.refused_stale_count(), 0);
    let worst = lead.worst_refused_pose_lead_seconds().expect("a lead refusal");
    assert!((worst - 0.040).abs() < 1e-6, "worst lead = {worst}");
}

/// With only an earlier pose the anchor is held; the row says so, which is how an analyst tells measured from derived planes.
#[test]
fn a_sample_with_no_later_pose_is_held_and_marked_as_not_interpolated() {
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&posed_video(1.000, 0.0, 1000.0));

    let p = f.project_gaze(&gaze(1.020, 0.01, 0.02)).expect("held");
    assert_eq!(p.interpolated_to_device_ts, None);
    assert!((p.used_pose_device_ts - DeviceTime(1.000)).abs() < 1e-12);
    // Zero-order hold: the plane is the pose's own.
    assert!((p.x_mm - 10.0).abs() < 1e-9, "x_mm = {}", p.x_mm);
    assert_eq!(f.interpolated_count(), 0);
}

/// A sample older than everything the finite ring holds is refused, not anchored to the oldest survivor.
#[test]
fn the_ring_evicts_its_oldest_pose() {
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    for i in 0..=POSE_RING_LEN {
        #[allow(clippy::cast_precision_loss)]
        let ts = 1.000 + i as f64 * 0.033;
        f.update_spatial_truth(&head_on_video(ts, 1000.0));
    }
    // 1.000 has been pushed out; the oldest retained pose, 1.033, leads this sample by 33 ms: refused.
    assert_eq!(f.project_gaze(&gaze(1.000, 0.01, 0.02)), Err(Refusal::Lead));
    assert_eq!(f.refused_lead_count(), 1);
}

#[test]
fn surface_pose_orthogonal_distance_ignores_origin_offset() {
    let ts = DeviceTime(1.0);
    // Fronto-parallel: origin at [ -150, -100, 600 ]
    let rvec = Vector3::zeros();
    let tvec = Vector3::new(-150.0, -100.0, 600.0);
    let pose = SurfacePose::new(rvec, tvec, ts);
    assert!((pose.orthogonal_distance_mm() - 600.0).abs() < 1e-9);

    // Pitch 30 deg (about X): normal = [0, -sin(30°), cos(30°)]
    let pitch = 30.0_f64.to_radians();
    let rvec_tilted = Vector3::new(pitch, 0.0, 0.0);
    // Place origin at [0, 0, 600]
    let pose_tilted = SurfacePose::new(rvec_tilted, Vector3::new(0.0, 0.0, 600.0), ts);
    let expected = 600.0 * pitch.cos();
    assert!((pose_tilted.orthogonal_distance_mm() - expected).abs() < 1e-9);
    assert!((pose_tilted.t_array()[2] - 600.0).abs() < 1e-9);
    // Corner depth (600.0) is markedly different from orthogonal distance (519.6)
    assert!((pose_tilted.t_array()[2] - pose_tilted.orthogonal_distance_mm()).abs() > 80.0);
}

#[test]
fn the_residual_ceiling_is_chosen_by_how_over_determined_the_fit_is() {
    // A six-tag frame during head rotation has a 3-4 px residual; refusing it leaves the previous pose standing while the head moves (the yeets). Below OVERDETERMINED_POSE_TAGS the calibrated 2.0 px stays.
    let weak = MAX_REPROJ_ERROR_PX + 1.0;
    assert!(weak < MAX_REPROJ_ERROR_PX_OVERDETERMINED, "the test needs a gap");

    for (tags, accepted) in [
        (MIN_POSE_TAGS, false),
        (OVERDETERMINED_POSE_TAGS - 1, false),
        (OVERDETERMINED_POSE_TAGS, true),
        (OVERDETERMINED_POSE_TAGS + 2, true),
    ] {
        let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
        let blurred = SceneRegistration {
            surface: 0,
            reprojection_error_px: Some(weak),
            pose_tag_count: tags,
            ..head_on_video(0.005, 1000.0)
        };
        assert_eq!(
            f.update_spatial_truth(&blurred).accepted(),
            accepted,
            "{weak} px at {tags} tags"
        );
    }
}

#[test]
fn the_over_determined_ceiling_still_refuses_a_gross_failure() {
    // A gross-failure guard, not an opt-out: still catches layouts that do not match the print (six tags, residual p5 6.5 / p50 13.8 px).
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    let mismatch = SceneRegistration {
        surface: 0,
        reprojection_error_px: Some(13.8),
        pose_tag_count: 6,
        ..head_on_video(0.005, 1000.0)
    };
    assert_eq!(
        f.update_spatial_truth(&mismatch),
        PoseUpdate::HighResidual { reproj_err_px: Some(13.8) }
    );
}

#[test]
fn none_is_one_ceiling_for_every_tag_count() {
    let mut f = ProjectionStage::new(&identity_blueprint())
        .expect("valid calibration")
        .with_max_reproj_error_px_overdetermined(None);
    let blurred = SceneRegistration {
        surface: 0,
        reprojection_error_px: Some(MAX_REPROJ_ERROR_PX + 1.0),
        pose_tag_count: 6,
        ..head_on_video(0.005, 1000.0)
    };
    assert!(!f.update_spatial_truth(&blurred).accepted());
}

#[test]
fn setting_one_ceiling_clears_the_other_so_the_opt_out_is_total() {
    // The degeneracy tier disables the gate with `f64::INFINITY`; a surviving over-determined ceiling would keep refusing at 6 px and blame the solver.
    let f = ProjectionStage::new(&identity_blueprint())
        .expect("valid calibration")
        .with_max_reproj_error_px(f64::INFINITY);
    assert_eq!(f.config().max_reproj_error_px_overdetermined, None);
    assert_eq!(reproj_ceiling_px(&f.config(), 6), f64::INFINITY);

    // `with_config` still restores both, because it sets them in order.
    let two_level = ProjectionConfig::default();
    let f = f.with_config(two_level);
    assert_eq!(f.config(), two_level);
    assert_eq!(reproj_ceiling_px(&f.config(), 6), MAX_REPROJ_ERROR_PX_OVERDETERMINED);
    assert_eq!(reproj_ceiling_px(&f.config(), 2), MAX_REPROJ_ERROR_PX);
}

#[test]
fn single_tag_pose_gates_on_tracked_provenance_and_residual() {
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");

    // Case 1: Untracked single tag -> UnderdeterminedFit
    let untracked_1tag = SceneRegistration {
        surface: 0,
        pose_tag_count: 1,
        tracked: false,
        image_motion: None,
        forward_blurred: false,
        reprojection_error_px: Some(1.0),
        ..head_on_video(0.010, 1000.0)
    };
    assert_eq!(
        f.update_spatial_truth(&untracked_1tag),
        PoseUpdate::UnderdeterminedFit { pose_tag_count: 1 }
    );

    // Case 2: Tracked single tag with good residual -> Accepted
    let tracked_1tag_good = SceneRegistration {
        surface: 0,
        pose_tag_count: 1,
        tracked: true,
        image_motion: None,
        forward_blurred: false,
        reprojection_error_px: Some(1.5),
        ..head_on_video(0.020, 1000.0)
    };
    assert_eq!(
        f.update_spatial_truth(&tracked_1tag_good),
        PoseUpdate::Accepted
    );

    // Case 3: Tracked single tag with excessive residual (> 2.0 px) -> HighResidual
    let tracked_1tag_bad = SceneRegistration {
        surface: 0,
        pose_tag_count: 1,
        tracked: true,
        image_motion: None,
        forward_blurred: false,
        reprojection_error_px: Some(3.5),
        ..head_on_video(0.030, 1000.0)
    };
    assert_eq!(
        f.update_spatial_truth(&tracked_1tag_bad),
        PoseUpdate::HighResidual { reproj_err_px: Some(3.5) }
    );
}

/// `vision::forward_blur` takes `MIN_POSE_TAGS` and the residual ceilings as its own config fields (`vision` sits below `projection`, `tests/layering.rs`) to decide which solve may seed a local fit; drift would start the optimiser from a pose nobody believed.
#[test]
fn the_forward_blur_defaults_are_the_projection_gates() {
    let f = crate::vision::ForwardBlurConfig::default();
    assert_eq!(f.min_pose_tags, MIN_POSE_TAGS, "forward blur's tag floor drifted from the gate");
    assert_eq!(
        f.overdetermined_pose_tags, OVERDETERMINED_POSE_TAGS,
        "forward blur's over-determined threshold drifted from the gate"
    );
    assert!(
        (f.max_reproj_error_px - MAX_REPROJ_ERROR_PX).abs() < f64::EPSILON,
        "forward blur's residual ceiling drifted from the gate"
    );
    assert!(
        (f.max_reproj_error_px_overdetermined - MAX_REPROJ_ERROR_PX_OVERDETERMINED).abs()
            < f64::EPSILON,
        "forward blur's over-determined ceiling drifted from the gate"
    );
    // The mirror reproduces the shared rule at every count.
    for tags in [2usize, 3, 4, 6] {
        let mirrored = if tags >= f.overdetermined_pose_tags {
            f.max_reproj_error_px_overdetermined
        } else {
            f.max_reproj_error_px
        };
        let real = crate::projection::reproj_ceiling_px(&ProjectionConfig::default(), tags);
        assert!((mirrored - real).abs() < f64::EPSILON, "ceiling disagrees at {tags} tags");
    }
}

/// `vision::TrackingConfig` mirrors the rule for the registration stage's anchors (planar lock prior, search region anchor): a pose this gate accepts refreshes both at every count. The 1-tag lock's gate is the strict ceiling.
#[test]
fn the_tracking_anchor_rule_is_the_projection_gate() {
    let t = crate::vision::TrackingConfig::default();
    assert_eq!(t.min_pose_tags, MIN_POSE_TAGS, "the anchor tag floor drifted from the gate");
    assert_eq!(
        crate::vision::TrackingConfig::OVERDETERMINED_POSE_TAGS, OVERDETERMINED_POSE_TAGS,
        "the anchor's over-determined threshold drifted from the gate"
    );
    for tags in [1usize, 2, 3, 4, 6] {
        let real = crate::projection::reproj_ceiling_px(&ProjectionConfig::default(), tags);
        assert!((t.ceiling_px(tags) - real).abs() < f64::EPSILON, "anchor ceiling disagrees at {tags} tags");
    }
}

/// `surface::MIN_TAG_LAYOUTS` (`Surface::validate`'s floor on tags per layout) must equal `MIN_POSE_TAGS` (`surface` sits below `projection`, `tests/layering.rs`): fewer tags never bootstrap a pose.
#[test]
fn the_surface_tag_floor_is_the_projection_gate() {
    assert_eq!(
        crate::surface::MIN_TAG_LAYOUTS, MIN_POSE_TAGS,
        "surface's declared-tag floor drifted from the gate"
    );
}

// Several surfaces.
//
// Identity K, head-on planes: pixel (x, y) lands at (x·D, y·D) mm on a plane D mm ahead. Surface 0 a wall at 2000 mm, surface 1 a monitor at 600 mm in front of it; origins on the optical axis.

fn wall_and_monitor() -> ProjectionStage {
    ProjectionStage::new(&identity_blueprint())
        .expect("valid calibration")
        .with_surfaces(vec![
            crate::surface::SurfaceSize::new(4000.0, 3000.0),
            crate::surface::SurfaceSize::new(500.0, 300.0),
        ])
}

fn on_surface(ts: f64, distance_mm: f64, surface: u8) -> SceneRegistration {
    SceneRegistration { surface, ..head_on_video(ts, distance_mm) }
}

#[test]
fn a_sample_inside_two_surfaces_goes_to_the_nearer_one() {
    let mut f = wall_and_monitor();
    f.update_spatial_truth(&on_surface(0.005, 2000.0, 0));
    f.update_spatial_truth(&on_surface(0.005, 600.0, 1));
    let a = f.project_all(&gaze(0.005, 0.1, 0.1));
    let p = a.chosen.expect("project");
    assert_eq!(p.surface, 1, "the monitor occludes the wall");
    assert!(a.surfaces().iter().all(Result::is_ok), "both surfaces could answer");
    assert!((p.x_mm - 60.0).abs() < 1e-6 && (p.y_mm - 60.0).abs() < 1e-6);
    // The wall's own answer is kept: 200 mm, behind the monitor.
    let wall = a.on(0).unwrap().as_ref().expect("wall projected");
    assert!((wall.x_mm - 200.0).abs() < 1e-6);
}

#[test]
fn a_sample_past_the_monitor_edge_goes_to_the_wall_behind_it() {
    let mut f = wall_and_monitor();
    f.update_spatial_truth(&on_surface(0.005, 2000.0, 0));
    f.update_spatial_truth(&on_surface(0.005, 600.0, 1));
    // Monitor: (600, 60) mm, 100 mm past its 500 mm width. Wall: (2000, 200), inside.
    let p = f.project_gaze(&gaze(0.005, 1.0, 0.1)).expect("project");
    assert_eq!(p.surface, 0);
    assert!((p.x_mm - 2000.0).abs() < 1e-6);
}

#[test]
fn a_surface_without_a_pose_is_not_a_candidate_and_the_row_says_so() {
    let mut f = wall_and_monitor();
    f.update_spatial_truth(&on_surface(0.005, 2000.0, 0));
    let a = f.project_all(&gaze(0.005, 0.1, 0.1));
    assert_eq!(a.chosen.expect("project").surface, 0, "only the wall could answer");
    assert_eq!(a.on(1), Some(&Err(Refusal::NoAnchor)), "the monitor's record says why");
}

/// A monitor in front of the wall goes blind (last pose aged out): its record says stale, the wall still answers, the frame keeps both.
#[test]
fn a_blind_front_surface_says_stale_in_its_own_record() {
    let mut f = wall_and_monitor().with_max_pose_age_seconds(0.050);
    f.update_spatial_truth(&on_surface(0.000, 600.0, 1));
    f.update_spatial_truth(&on_surface(0.200, 2000.0, 0));
    let a = f.project_all(&gaze(0.200, 0.1, 0.1));
    assert_eq!(a.chosen.expect("the wall answers").surface, 0);
    assert_eq!(a.on(1), Some(&Err(Refusal::Stale)));
    assert_eq!(Refusal::Stale.wire_status(), -1);
}

#[test]
fn a_tracker_invalid_sample_is_not_projected_on_any_surface() {
    let mut f = wall_and_monitor();
    f.update_spatial_truth(&on_surface(0.005, 2000.0, 0));
    f.update_spatial_truth(&on_surface(0.005, 600.0, 1));
    let g = GazeSample { valid: Some(false), ..gaze(0.005, 0.0, 0.0) };
    let a = f.project_all(&g);
    assert_eq!(a.chosen, Err(Refusal::Invalid));
    assert!(a.surfaces().iter().all(|r| *r == Err(Refusal::Invalid)));
    assert!(a.eye_deg.iter().all(|v| v.is_nan()));
    assert_eq!((f.refused_stale_count(), f.refused_lead_count()), (0, 0), "not a refusal of a pose");
    assert_eq!(f.project_on_surface(&g, 0), None);
}

// ── The metric and the eye angles ───────────────────────────────────────────

fn metric_of(stage: &ProjectionStage, x: f64, y: f64) -> [f64; 3] {
    stage.project_gaze(&gaze(0.005, x, y)).expect("project").metric
}

fn eigen(m: [f64; 3]) -> (f64, f64) {
    let (a, b, c) = (m[0], m[1], m[2]);
    let mean = 0.5 * (a + c);
    let r = (0.25 * (a - c).powi(2) + b * b).sqrt();
    (mean + r, mean - r)
}

#[test]
fn the_metric_head_on_is_one_over_distance_squared() {
    let d = 600.0;
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&head_on_video(0.005, d));
    let m = metric_of(&f, 0.0, 0.0);
    let want = (180.0 / (std::f64::consts::PI * d)).powi(2);
    assert!((m[0] - want).abs() < want * 1e-9 && (m[2] - want).abs() < want * 1e-9, "{m:?}");
    assert!(m[1].abs() < want * 1e-12);
    // 1 mm at 600 mm is 0.0955°.
    assert!((m[0].sqrt() - 0.095_493).abs() < 1e-5);
}

#[test]
fn a_plane_tilted_60_degrees_shrinks_the_tilted_axis_four_times() {
    let d = 600.0;
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    // Tilted about the surface's y axis: steps along x recede.
    let tilt = std::f64::consts::FRAC_PI_3;
    f.update_spatial_truth(&SceneRegistration {
        rvec: Some(Vector3::new(0.0, tilt, 0.0)),
        ..head_on_video(0.005, d)
    });
    let m = metric_of(&f, 0.0, 0.0);
    let (big, small) = eigen(m);
    assert!((big / small - 4.0).abs() < 1e-9, "{m:?}");
    assert!(m[1].abs() < 1e-12 && m[0] < m[2], "the x axis is the tilted one");
}

#[test]
fn a_surface_rotated_on_the_desk_mixes_the_axes_but_keeps_the_eigenvalues() {
    let d = 600.0;
    let tilt = std::f64::consts::FRAC_PI_3;
    let q = std::f64::consts::FRAC_PI_4;
    let plain = {
        let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
        f.update_spatial_truth(&SceneRegistration { rvec: Some(Vector3::new(0.0, tilt, 0.0)), ..head_on_video(0.005, d) });
        metric_of(&f, 0.0, 0.0)
    };
    // The same tilted plane, its own axes turned 45° within it (R = R_tilt · R_z(45°)).
    let r = nalgebra::Rotation3::from_axis_angle(&Vector3::y_axis(), tilt)
        * nalgebra::Rotation3::from_axis_angle(&Vector3::z_axis(), q);
    let rvec = r.scaled_axis();
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&SceneRegistration { rvec: Some(rvec), ..head_on_video(0.005, d) });
    let turned = metric_of(&f, 0.0, 0.0);
    assert!(turned[1].abs() > 1e-6, "m_xy is non-zero: {turned:?}");
    let (a, b) = (eigen(plain), eigen(turned));
    assert!((a.0 - b.0).abs() < a.0 * 1e-9 && (a.1 - b.1).abs() < a.1 * 1e-9, "{a:?} vs {b:?}");
}

#[test]
fn the_metric_measures_the_angle_a_step_subtends() {
    // Off-axis, tilted: a 1 mm step's angle from the metric matches the angle
    // between the two rays, to first order.
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&SceneRegistration { rvec: Some(Vector3::new(0.2, 0.5, 0.1)), ..head_on_video(0.005, 700.0) });
    let p = f.project_gaze(&gaze(0.005, 0.15, -0.1)).expect("project");
    let ring = &f.poses[0];
    let pose = ring.newest().expect("pose").pose();
    let at = |x: f64, y: f64| (pose.r * Vector3::new(x, y, 0.0) + pose.t).normalize();
    for (dx, dy) in [(1.0, 0.0), (0.0, 1.0), (0.7, -0.7)] {
        let true_deg = at(p.x_mm, p.y_mm).angle(&at(p.x_mm + dx, p.y_mm + dy)).to_degrees();
        let m = p.metric;
        let est = (m[0] * dx * dx + 2.0 * m[1] * dx * dy + m[2] * dy * dy).sqrt();
        assert!((est - true_deg).abs() < true_deg * 1e-3, "({dx}, {dy}): {est} vs {true_deg}");
    }
}

#[test]
fn eye_angles_are_zero_at_the_principal_point_and_atan_through_k_elsewhere() {
    let k = nalgebra::Matrix3::new(800.0, 0.0, 640.0, 0.0, 780.0, 360.0, 0.0, 0.0, 1.0);
    let k_inv = k.try_inverse().unwrap();
    let [h, v] = eye_angles_deg(&k_inv, 640.0, 360.0);
    assert!(h.abs() < 1e-12 && v.abs() < 1e-12);
    let [h, v] = eye_angles_deg(&k_inv, 1440.0, 360.0);
    assert!((h - 45.0).abs() < 1e-9 && v.abs() < 1e-12);
    // Up is positive; image y points down.
    let [h, v] = eye_angles_deg(&k_inv, 640.0, 360.0 - 780.0 * 0.5);
    assert!(h.abs() < 1e-12 && (v - 0.5f64.atan().to_degrees()).abs() < 1e-9);
    // Fick: elevation over the horizontal distance.
    let [h, v] = eye_angles_deg(&k_inv, 640.0 + 800.0, 360.0 - 780.0);
    assert!((h - 45.0).abs() < 1e-9 && (v - (1.0 / 2f64.sqrt()).atan().to_degrees()).abs() < 1e-9);
}

#[test]
fn eye_angles_are_nan_when_the_lens_model_refused() {
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&head_on_video(0.005, 600.0));
    let a = f.project_all(&GazeSample { lens_refused: true, ..gaze(0.005, 0.1, 0.0) });
    assert!(a.eye_deg.iter().all(|v| v.is_nan()));
    assert!(a.chosen.is_ok(), "the raw pixel is still projected");
    let a = f.project_all(&gaze(0.005, 1.0, 0.0));
    assert!((a.eye_deg[0] - 45.0).abs() < 1e-9);
}

#[test]
fn a_miss_is_ranked_by_visual_angle_not_by_surface_extent() {
    // Centred monitor (500 mm at 600 mm) missed 50 mm right = 3.945° vs centred wall (3000 mm at 2000 mm) missed 250 mm right = 4.316°: the monitor is the nearer look, though it misses more in units of its extent (0.10 vs 0.083).
    let at = |x: f64, y: f64, z: f64| SurfacePose::new(Vector3::zeros(), Vector3::new(x, y, z), DeviceTime(0.0));
    let monitor = SurfaceRank::new(Some(&fixture::MONITOR.size), &fixture::MONITOR.surface_pose(), 550.0, 150.0);
    let wall = SurfaceRank::new(Some(&crate::surface::SurfaceSize::new(3000.0, 2000.0)), &at(-1500.0, -1000.0, 2000.0), 3250.0, 1000.0);
    assert!(wins(monitor, wall));
}

/// `f` as an accepted registration of `surface` at 5 ms.
fn registered(f: fixture::Fixture, surface: u8) -> SceneRegistration {
    SceneRegistration { surface, rvec: Some(Vector3::from(f.rvec)), tvec: Some(Vector3::from(f.tvec)), ..head_on_video(0.005, f.tvec[2]) }
}

/// Poster 2 mm in front of a wall at 1000 mm, gaze inside both; each pose's depth off by -7, 0 or +7 mm (worst PnP depth at 1200 mm), both list orders: the poster every time, though depth alone picks the wall when the poster errs far and the wall near.
#[test]
fn a_gaze_on_a_nested_poster_goes_to_the_poster_under_depth_noise() {
    let (px, py) = fixture::NESTED_GAZE_PX;
    for e_poster in [-7.0, 0.0, 7.0] {
        for e_wall in [-7.0, 0.0, 7.0] {
            let (poster, wall) = (fixture::POSTER.shifted_z(e_poster), fixture::WALL.shifted_z(e_wall));
            for (poster_at, wall_at) in [(0_u8, 1_u8), (1, 0)] {
                let mut sizes = vec![poster.size; 2];
                sizes[usize::from(wall_at)] = wall.size;
                let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration").with_surfaces(sizes);
                f.update_spatial_truth(&registered(poster, poster_at));
                f.update_spatial_truth(&registered(wall, wall_at));
                let a = f.project_all(&gaze(0.005, px, py));
                assert!(a.surfaces().iter().all(Result::is_ok), "both planes answer");
                let p = a.chosen.expect("a surface is chosen");
                assert_eq!(p.surface, poster_at, "poster {e_poster:+} mm, wall {e_wall:+} mm, poster listed {poster_at}");
                let own = a.on(poster_at).unwrap().as_ref().expect("poster projected");
                assert_eq!((p.x_mm, p.y_mm), (own.x_mm, own.y_mm), "the poster's own hit");
            }
        }
    }
}

/// Wall pose turned -1, 0, +1 deg (real-frame rot p50 1.03-1.30 deg) about a visible-tag centroid 1500 mm from the hit: rotation x lever arm puts the wall up to 2.48 % head-on, 3.62 % at 45 deg incidence nearer than the poster. Both inside the 5 % band: the poster in every combination and list order (a coverage limit).
#[test]
fn a_nested_poster_survives_wall_rotation_noise() {
    let rot_y = |deg: f64| nalgebra::Rotation3::from_scaled_axis(Vector3::new(0.0, deg.to_radians(), 0.0)).into_inner();
    let k = nalgebra::Matrix3::identity();
    for (incidence, want_max) in [(0.0_f64, 0.0248), (45.0, 0.0362)] {
        let r0 = rot_y(incidence);
        let aim = Vector3::new(0.0, 0.0, 1000.0);
        let n = r0 * Vector3::z();
        let wall_t = aim - r0 * Vector3::new(2000.0, 1500.0, 0.0);
        let poster = SurfacePose::from_pose(Pose::from_parts(r0, aim - n * 2.0 - r0 * Vector3::new(300.0, 450.0, 0.0)), DeviceTime(0.0));
        let centroid = wall_t + r0 * Vector3::new(500.0, 1500.0, 0.0);
        let mut worst: f64 = 0.0;
        for turn in [-1.0, 0.0, 1.0] {
            let q = rot_y(turn);
            let wall = SurfacePose::from_pose(Pose::from_parts(q * r0, centroid + q * (wall_t - centroid)), DeviceTime(0.0));
            let hit = |s: &SurfacePose, size: &crate::surface::SurfaceSize| {
                let (x, y) = s.project(&k, 0.0, 0.0).expect("the ray meets the plane");
                (SurfaceRank::new(Some(size), s, x, y), s.camera_z(x, y))
            };
            let ((rp, dp), (rw, dw)) = (hit(&poster, &fixture::POSTER.size), hit(&wall, &fixture::WALL.size));
            worst = worst.max((dp - dw) / dw);
            assert!(wins(rp, rw), "incidence {incidence} deg, wall turned {turn:+} deg: poster {dp:.1} mm, wall {dw:.1} mm");
        }
        assert!((worst - want_max).abs() < 1e-3, "incidence {incidence} deg: wall nearer by {worst} at most");
    }
}

/// Monitor (500x300 at 600 mm, bottom edge 150 mm below) and a desk document (210x300 on the plane 300 mm below, z 300..600): a gaze 21° down misses the document by 5.57°, the monitor by 6.96°.
#[test]
fn a_gaze_below_a_monitor_goes_to_the_nearer_desk_document() {
    let document = fixture::Fixture::desk_document(0.0);
    let mut f = ProjectionStage::new(&identity_blueprint())
        .expect("valid calibration")
        .with_surfaces(vec![fixture::MONITOR.size, document.size]);
    f.update_spatial_truth(&registered(fixture::MONITOR, 0));
    f.update_spatial_truth(&registered(document, 1));
    for (el_deg, want) in [(21.0_f64, 1), (20.0, 0)] {
        let all = f.project_all(&gaze(0.005, 0.0, el_deg.to_radians().tan()));
        assert!(all.surfaces().iter().all(Result::is_ok), "{el_deg}°: both planes admitted, {:?}", all.surfaces());
        assert_eq!(all.chosen.expect("a surface is chosen").surface, want, "{el_deg}°");
    }
}

#[test]
fn a_sample_every_surface_refuses_is_counted_once() {
    let mut f = wall_and_monitor();
    f.update_spatial_truth(&on_surface(0.005, 2000.0, 0));
    f.update_spatial_truth(&on_surface(0.005, 600.0, 1));
    // One second later, no motion budget: both holds are stale.
    assert_eq!(f.project_gaze(&gaze(1.005, 0.1, 0.1)), Err(Refusal::Stale));
    assert_eq!(f.refused_stale_count(), 1, "one sample, one refusal");
}

#[test]
fn the_validation_surface_answers_a_sample_the_rank_put_elsewhere() {
    let mut f = wall_and_monitor();
    f.update_spatial_truth(&on_surface(0.005, 2000.0, 0));
    f.update_spatial_truth(&on_surface(0.005, 600.0, 1));
    let g = gaze(0.005, 1.0, 0.1);
    assert_eq!(f.project_gaze(&g).expect("project").surface, 0);
    let on_monitor = f.project_on_surface(&g, 1).expect("the monitor has a pose");
    assert_eq!(on_monitor.surface, 1);
    assert!((on_monitor.x_mm - 600.0).abs() < 1e-6, "past its edge, unclamped");
}

#[test]
fn one_surface_is_the_single_plane_answer_off_surface_values_included() {
    let mut one = ProjectionStage::new(&identity_blueprint())
        .expect("valid calibration")
        .with_surfaces(vec![crate::surface::SurfaceSize::new(500.0, 300.0)]);
    let mut plain = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    one.update_spatial_truth(&head_on_video(0.005, 600.0));
    plain.update_spatial_truth(&head_on_video(0.005, 600.0));
    let g = gaze(0.005, 2.0, -1.0);
    assert_eq!(one.project_gaze(&g), plain.project_gaze(&g));
}

/// A measured lag moves the anchor instant: scene stamps 40 ms late put a sample stamped 1.000 on the frame stamped 1.040, whose pose brackets it.
#[test]
fn a_scene_lag_anchors_the_sample_at_its_stamp_plus_the_lag() {
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    f.update_spatial_truth(&head_on_video(1.030, 1000.0));
    f.update_spatial_truth(&head_on_video(1.063, 1000.0));
    // Without the lag the sample sits before both poses: a lead refusal.
    assert_eq!(f.project_gaze(&gaze(1.000, 0.01, 0.02)), Err(Refusal::Lead));
    f.set_scene_lag_s(0.040);
    assert!((f.scene_lag_s() - 0.040).abs() < 1e-9);
    let p = f.project_gaze(&gaze(1.000, 0.01, 0.02)).expect("bracketed at 1.040");
    assert!((p.used_pose_device_ts - DeviceTime(1.030)).abs() < 1e-12);
    assert_eq!(p.interpolated_to_device_ts, Some(DeviceTime(1.063)));
    f.set_scene_lag_s(f64::NAN);
    assert!((f.scene_lag_s() - 0.040).abs() < 1e-9, "a non-finite lag is ignored");
}

// -- The carry branch -----------------------------------------------------------

/// A stage carrying up to 20° of image motion, the profile default.
fn carrying() -> ProjectionStage {
    ProjectionStage::new(&identity_blueprint()).expect("valid calibration").with_motion_budget_deg(Some(20.0))
}

/// A frame that registered nothing but measured image motion `dx` (identity camera, `f` = 1: radians of yaw).
fn motion_only(ts: f64, dx: f64) -> SceneRegistration {
    SceneRegistration {
        rvec: None,
        tvec: None,
        reprojection_error_px: None,
        pose_tag_count: 0,
        image_motion: Some((dx, 0.0)),
        ..head_on_video(ts, 1000.0)
    }
}

/// The anchor's own frame, with its motion step from the frame before.
fn anchor_frame(ts: f64) -> SceneRegistration {
    SceneRegistration { image_motion: Some((0.0, 0.0)), ..head_on_video(ts, 1000.0) }
}

/// Past the age gate, a frame measured after the anchor carries the plane: the sample projects, the path swept on the row.
#[test]
fn a_hold_past_the_age_gate_is_carried_by_the_image_motion() {
    let mut f = carrying();
    f.update_spatial_truth(&anchor_frame(1.000));
    f.update_spatial_truth(&motion_only(1.033, 0.01));
    // 60 ms after the pose, 27 ms after the newest measured frame.
    let p = f.project_gaze(&gaze(1.060, 0.01, 0.02)).expect("carried");
    let deg = p.carried_deg.expect("provenance says carried");
    assert!((deg - 0.01f64.to_degrees()).abs() < 1e-6, "{deg}");
    assert!((p.used_pose_device_ts - DeviceTime(1.000)).abs() < 1e-12, "names the measured anchor");
    assert_eq!(p.interpolated_to_device_ts, None);
    // The plane moved: the same ray lands elsewhere than the plain hold.
    let mut held = ProjectionStage::new(&identity_blueprint())
        .expect("valid calibration")
        .with_max_pose_age_seconds(0.100);
    held.update_spatial_truth(&anchor_frame(1.000));
    let h = held.project_gaze(&gaze(1.060, 0.01, 0.02)).expect("held at 100 ms");
    assert!((p.x_mm - h.x_mm).abs() > 1.0, "carried {} vs held {}", p.x_mm, h.x_mm);
    assert_eq!(f.refused_stale_count(), 0);
}

/// A path longer than the budget is a staleness refusal however young the tail.
#[test]
fn a_carry_past_the_motion_budget_is_refused_stale() {
    let mut f = carrying();
    f.update_spatial_truth(&anchor_frame(1.000));
    f.update_spatial_truth(&motion_only(1.033, 0.5)); // 28.6° in one frame
    assert_eq!(f.project_gaze(&gaze(1.040, 0.01, 0.02)), Err(Refusal::Stale));
    assert_eq!(f.refused_stale_count(), 1);
}

/// One refused frame after the anchor, then a stall (decode waits for the IDR). The integral stops at that frame, so past `max_pose_age` the carry is a hold on a frozen path: refused, not emitted as barely carried. A frame after the stall is a break, not a measurement.
#[test]
fn a_stalled_stream_after_a_refused_frame_is_not_carried_past_the_age() {
    let mut f = carrying();
    f.update_spatial_truth(&anchor_frame(1.000));
    f.update_spatial_truth(&motion_only(1.033, 0.002));
    // Tail 47 ms: inside the gate, carried although the pose is 80 ms old.
    let p = f.project_gaze(&gaze(1.080, 0.01, 0.02)).expect("tail inside the gate");
    assert!(p.carried_deg.is_some());
    // Tail 57 ms, then seconds into the stall: refused.
    assert_eq!(f.project_gaze(&gaze(1.090, 0.01, 0.02)), Err(Refusal::Stale));
    assert_eq!(f.project_gaze(&gaze(2.500, 0.01, 0.02)), Err(Refusal::Stale));
    // A frame after the stall does not close the tail (its step spans the stall: a break): a plain 1.5 s old hold.
    f.update_spatial_truth(&motion_only(2.520, 0.002));
    assert_eq!(f.project_gaze(&gaze(2.530, 0.01, 0.02)), Err(Refusal::Stale));
}

/// Anchor at 1.0, then 30 Hz frames measuring `dx` each and no pose until 3.0: tags lost two seconds, motion still measured.
fn long_gap_with_motion(dx: f64) -> ProjectionStage {
    let mut f = carrying();
    f.update_spatial_truth(&anchor_frame(1.0));
    for i in 1..60 {
        f.update_spatial_truth(&motion_only(1.0 + f64::from(i) / 30.0, dx));
    }
    f.update_spatial_truth(&SceneRegistration { image_motion: Some((dx, 0.0)), ..head_on_video(3.0, 1000.0) });
    f
}

/// A mid-gap sample of an unadmitted bracket goes to the carry, not the chord: carried where the image measured the path. Re-analysis has no carry: `a_sample_deep_in_a_long_gap_is_carried_live_and_lost_offline` (analysis) counts it lost_vs_live.
#[test]
fn a_sample_deep_in_a_long_gap_is_carried_live() {
    let f = long_gap_with_motion(0.001);
    let p = f.project_gaze(&gaze(2.0, 0.01, 0.02)).expect("carried");
    assert!(p.carried_deg.is_some());
    assert_eq!(p.interpolated_to_device_ts, None);
    assert_eq!(f.interpolated_count(), 0);
}

/// Same gap, path past the 20 deg budget: Stale.
#[test]
fn a_sample_deep_in_a_long_gap_past_the_motion_budget_is_refused_live() {
    let f = long_gap_with_motion(0.02);
    assert_eq!(f.project_gaze(&gaze(2.0, 0.01, 0.02)), Err(Refusal::Stale));
    assert_eq!((f.refused_stale_count(), f.interpolated_count()), (1, 0));
}

/// The tail is taken on the scene clock: a positive lag moves the sample later, so a stamp carried at lag 0 is refused once `ts + lag` is more than `max_pose_age` past the newest measured frame.
#[test]
fn the_carry_tail_is_taken_at_the_stamp_plus_the_lag() {
    let run = |lag_s: f64| {
        let mut f = carrying();
        f.set_scene_lag_s(lag_s);
        f.update_spatial_truth(&anchor_frame(1.000));
        f.update_spatial_truth(&motion_only(1.033, 0.002));
        f.project_gaze(&gaze(1.055, 0.01, 0.02))
    };
    // Lag 0: 55 ms after the pose, tail 22 ms. Carried.
    assert!(run(0.0).expect("tail inside the gate").carried_deg.is_some());
    // Lag +30 ms: the instant is 1.085, tail 52 ms. Refused.
    assert_eq!(run(0.030), Err(Refusal::Stale));
    // Lag +10 ms: tail 32 ms, still carried from the same anchor.
    let p = run(0.010).expect("tail inside the gate");
    assert!(p.carried_deg.is_some());
    assert!((p.used_pose_device_ts - DeviceTime(1.000)).abs() < 1e-12);
}

/// The pipeline's constructor takes the profile's gates and the device's lag handle (the one the app writes after a nod).
#[test]
fn for_live_builds_the_stage_the_profile_describes() {
    let detection = crate::vision::DetectionConfig { max_pose_age_ms: 66, motion_budget_deg: 0.0, ..Default::default() };
    let setup = crate::vision::RegistrationSetup { surfaces: crate::surface::Surface::default().into(), detection };
    let handle = Arc::new(AtomicI64::new(0));
    let mut f = ProjectionStage::for_live(&identity_blueprint(), &setup, handle.clone()).expect("valid calibration");
    assert!((f.max_pose_age_seconds() - 0.066).abs() < 1e-12);
    assert_eq!(f.surface_count(), 1);
    // Budget 0 is carry off: a later frame changes nothing, the age gate alone refuses at 70 ms.
    f.update_spatial_truth(&anchor_frame(1.000));
    f.update_spatial_truth(&motion_only(1.033, 0.01));
    assert_eq!(f.project_gaze(&gaze(1.070, 0.01, 0.02)), Err(Refusal::Stale));
    handle.store(40_000, Ordering::Relaxed);
    assert!((f.scene_lag_s() - 0.040).abs() < 1e-9, "the app's handle is the stage's");
}

/// The live stage's gates are exactly the builder's (what the manifest records): a gate set in `for_live` outside it would run unrecorded.
#[test]
fn the_live_stage_runs_the_gates_the_manifest_records() {
    let detection = crate::vision::DetectionConfig { max_pose_age_ms: 120, ..Default::default() };
    let setup = crate::vision::RegistrationSetup {
        surfaces: crate::surface::SurfaceSet::single(crate::surface::Surface::default()),
        detection: detection.clone(),
    };
    let stage = ProjectionStage::for_live(&identity_blueprint(), &setup, Default::default()).expect("valid calibration");
    let want = ProjectionConfig::for_live(&detection);
    assert_eq!(stage.config(), want);
    assert!((want.max_pose_age_s - 0.12).abs() < 1e-12);
    let shipping = ProjectionConfig::default();
    assert_eq!(ProjectionConfig { max_pose_age_s: shipping.max_pose_age_s, ..want }, shipping, "only the profile's gate differs");
}

// ── Pinned by mutation testing ──────────────────────────────────────────────

/// The carry rotates the plane by the measured motion: after yaw `th` (identity K, plane 1000 mm ahead) surface point `(x, y)` is seen at the pixel of the point yawed by `th`, and the ray through it lands back on `(x, y)`. Off the origin on both axes, which lands on itself.
#[test]
fn a_carried_plane_puts_the_ray_on_the_point_the_image_moved_to() {
    let (th, d) = (0.01f64, 1000.0);
    let mut f = carrying();
    f.update_spatial_truth(&anchor_frame(1.000));
    f.update_spatial_truth(&motion_only(1.033, th));
    for (x, y) in [(0.0, 0.0), (200.0, 0.0), (0.0, 150.0), (-120.0, -90.0)] {
        let (cx, cz) = (x * th.cos() + d * th.sin(), -x * th.sin() + d * th.cos());
        let p = f.project_gaze(&gaze(1.060, cx / cz, y / cz)).expect("carried");
        assert!(p.carried_deg.is_some());
        assert!((p.x_mm - x).abs() < 1e-6 && (p.y_mm - y).abs() < 1e-6, "({x}, {y}) -> ({}, {})", p.x_mm, p.y_mm);
    }
}

/// A budget that is not a positive finite number turns the carry off: refused past the age gate, not carried unbounded.
#[test]
fn a_non_finite_or_non_positive_motion_budget_turns_the_carry_off() {
    for budget in [f64::INFINITY, f64::NAN, 0.0, -1.0] {
        let mut f = ProjectionStage::new(&identity_blueprint())
            .expect("valid calibration")
            .with_motion_budget_deg(Some(budget));
        f.update_spatial_truth(&anchor_frame(1.000));
        // No motion at all: any budget that let the carry on would carry it.
        f.update_spatial_truth(&motion_only(1.033, 0.0));
        assert_eq!(f.project_gaze(&gaze(1.060, 0.01, 0.02)), Err(Refusal::Stale), "budget {budget}");
    }
}

/// When no surface answers, the refusal is the first that says more than "no pose yet", from whichever surface.
#[test]
fn a_stale_surface_outranks_one_without_a_pose_in_the_refusal() {
    for stale in [0u8, 1] {
        let mut f = wall_and_monitor().with_max_pose_age_seconds(0.050);
        f.update_spatial_truth(&on_surface(0.000, 2000.0, stale));
        let a = f.project_all(&gaze(0.200, 0.1, 0.1));
        assert_eq!(a.chosen, Err(Refusal::Stale), "stale surface {stale}");
        assert_eq!(a.on(1 - stale), Some(&Err(Refusal::NoAnchor)));
    }
    assert_eq!(wall_and_monitor().surface_count(), 2);
}

#[test]
fn the_tag_count_gate_in_force_is_readable() {
    let f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    assert_eq!(f.min_pose_tags(), MIN_POSE_TAGS);
    assert_eq!(f.with_min_pose_tags(3).min_pose_tags(), 3);
}

/// Inside both: nearer wins; outside both: smaller miss; a tie: first surface listed.
#[test]
fn surface_rank_is_a_strict_order() {
    let size = crate::surface::SurfaceSize::new(500.0, 300.0);
    let at = |d: f64| SurfacePose::new(Vector3::zeros(), Vector3::new(0.0, 0.0, d), DeviceTime(0.0));
    let near = SurfaceRank::new(Some(&size), &at(600.0), 100.0, 100.0);
    let far = SurfaceRank::new(Some(&size), &at(2000.0), 100.0, 100.0);
    assert!(wins(near, far));
    assert_eq!([SurfaceRank::pick(&[Some(near), Some(near)]), SurfaceRank::pick(&[Some(far), Some(far)])], [Some(0); 2], "a tie: first listed");
    let close_miss = SurfaceRank::new(Some(&size), &at(600.0), 510.0, 100.0);
    let wide_miss = SurfaceRank::new(Some(&size), &at(600.0), 600.0, 100.0);
    assert!(wins(close_miss, wide_miss));
    assert_eq!(SurfaceRank::pick(&[Some(close_miss), Some(close_miss)]), Some(0), "a tie: first listed");
}

fn head_on_pose(ts: f64) -> SurfacePose {
    SurfacePose::new(Vector3::zeros(), Vector3::new(0.0, 0.0, 1000.0), DeviceTime(ts))
}

/// `project` is `project_depth` without the depth; benches call it.
#[test]
fn project_is_project_depth_without_the_depth() {
    let k_inv = Matrix3::identity();
    let p = head_on_pose(0.0);
    assert_eq!(p.project(&k_inv, 0.1, -0.2), Some((100.0, -200.0)));
    let (x, y, depth) = p.project_depth(&k_inv, 0.1, -0.2).expect("hits");
    assert_eq!((x, y, depth), (100.0, -200.0, 1000.0));
}

/// A ray that overflows is refused, not answered with an infinite position.
#[test]
fn a_hit_that_overflows_is_refused() {
    let k_inv = Matrix3::identity();
    assert_eq!(head_on_pose(0.0).project(&k_inv, f64::MAX, 0.0), None);
    assert_eq!(head_on_pose(0.0).project(&k_inv, 0.0, f64::MAX), None);
}

/// 30° about y: the plane's normal has an x component, so an infinite x pixel makes the denominator infinite and lam = ±0 (the `lam <= 0` branch); head-on it makes it NaN.
fn tilted_pose() -> SurfacePose {
    SurfacePose::new(Vector3::new(0.0, 30f64.to_radians(), 0.0), Vector3::new(0.0, 0.0, 1000.0), DeviceTime(0.0))
}

/// A non-finite gaze pixel reaches no rank: both refusal branches of `intersect` and a parallel ray return None, so neither caller (live stage, `reproject`) ranks NaN.
#[test]
fn a_non_finite_gaze_pixel_projects_on_no_plane() {
    let k_inv = Matrix3::identity();
    let mut checked = 0;
    for pose in [head_on_pose(0.0), tilted_pose()] {
        assert!(pose.project_metric(&k_inv, 0.1, -0.2).is_some(), "a finite pixel hits {pose:?}");
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            for (x, y) in [(bad, 0.1), (0.1, bad), (bad, bad)] {
                assert_eq!(pose.project_metric(&k_inv, x, y), None, "({x}, {y}) on {pose:?}");
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 2 * 3 * 3);
    // Tilted: the infinite x pixel is refused by lam <= 0, not by a NaN denominator.
    let n = tilted_pose().pose().plane_normal();
    for bad in [f64::INFINITY, f64::NEG_INFINITY] {
        let lam = Vector3::new(0.0, 0.0, 1000.0).dot(&n) / (Vector3::new(bad, 0.1, 1.0).dot(&n));
        assert!(lam == 0.0, "{bad}: lam {lam}");
    }
    // Parallel: the ray (x, 0, 1) lies in the tilted plane's direction when x = -1/tan 30.
    let parallel = -1.0 / 30f64.to_radians().tan();
    assert_eq!(tilted_pose().project_metric(&k_inv, parallel, 0.0), None);
}

/// A corrupt recorded pose row (NaN in t or in any one element of R) projects on no plane.
#[test]
fn a_non_finite_pose_projects_on_no_plane() {
    let k_inv = Matrix3::identity();
    let base = *tilted_pose().pose();
    let mut checked = 0;
    for i in 0..3 {
        let mut pose = base;
        pose.t[i] = f64::NAN;
        assert_eq!(SurfacePose::from_pose(pose, DeviceTime(0.0)).project_metric(&k_inv, 0.1, -0.2), None, "t[{i}]");
        checked += 1;
    }
    for i in 0..9 {
        let mut pose = base;
        pose.r[i] = f64::NAN;
        assert_eq!(SurfacePose::from_pose(pose, DeviceTime(0.0)).project_metric(&k_inv, 0.1, -0.2), None, "r[{i}]");
        checked += 1;
    }
    assert_eq!(checked, 12);
}

/// End to end, live: a valid sample with a NaN pixel and two fresh surfaces gets no surface, no per-surface answer, and one off-plane refusal (no temporal counter moves).
#[test]
fn a_non_finite_gaze_pixel_gets_no_surface_live() {
    let surfaces = crate::surface::SurfaceSet::new(vec![crate::surface::Surface::default(), crate::surface::Surface::default()]);
    let setup = crate::vision::RegistrationSetup { surfaces, detection: crate::vision::DetectionConfig::default() };
    let mut f = ProjectionStage::for_live(&identity_blueprint(), &setup, Arc::new(AtomicI64::new(0))).expect("valid calibration");
    assert_eq!(f.surface_count(), 2);
    f.update_spatial_truth(&on_surface(0.005, 2000.0, 0));
    f.update_spatial_truth(&on_surface(0.005, 600.0, 1));
    assert!(f.project_all(&gaze(0.005, 0.1, 0.1)).chosen.is_ok(), "a finite pixel projects");
    let before = (f.refused_stale_count(), f.refused_lead_count(), f.interpolated_count());
    for (x, y) in [(f64::NAN, 0.1), (0.1, f64::NAN), (f64::INFINITY, 0.1)] {
        let g = GazeSample { valid: Some(true), ..gaze(0.005, x, y) };
        let a = f.project_all(&g);
        assert_eq!(a.chosen, Err(Refusal::OffPlane), "({x}, {y})");
        assert_eq!(a.surfaces().len(), 2);
        assert!(a.surfaces().iter().all(|r| *r == Err(Refusal::OffPlane)), "({x}, {y}): {:?}", a.surfaces());
        assert_eq!(f.project_gaze(&g), Err(Refusal::OffPlane));
    }
    assert_eq!((f.refused_stale_count(), f.refused_lead_count(), f.interpolated_count()), before);
}

/// A NaN span holds the earlier pose instead of putting NaN in every coordinate.
#[test]
fn interpolating_to_a_nan_stamped_pose_returns_the_earlier_one() {
    let a = head_on_pose(1.0);
    let b = head_on_pose(f64::NAN);
    assert_eq!(a.interpolate(&b, DeviceTime(1.5)).device_ts, DeviceTime(1.0));
}

/// A pose with a non-finite stamp is refused at intake: NaN compares false both ways, so it would pass the order check, sit unsorted in the ring, and let every later frame past it too.
#[test]
fn a_pose_with_a_non_finite_stamp_is_refused_at_intake() {
    let mut f = ProjectionStage::new(&identity_blueprint()).expect("valid calibration");
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(f.update_spatial_truth(&head_on_video(bad, 1000.0)), PoseUpdate::OutOfOrder, "{bad}");
    }
    assert_eq!(f.update_spatial_truth(&head_on_video(1.000, 1000.0)), PoseUpdate::Accepted);
    assert_eq!(f.update_spatial_truth(&head_on_video(f64::NAN, 1000.0)), PoseUpdate::OutOfOrder);
    assert_eq!(f.update_spatial_truth(&head_on_video(1.033, 1000.0)), PoseUpdate::Accepted);
    let p = f.project_gaze(&gaze(1.010, 0.01, 0.02)).expect("bracketed");
    assert_eq!(p.interpolated_to_device_ts, Some(DeviceTime(1.033)));
}
