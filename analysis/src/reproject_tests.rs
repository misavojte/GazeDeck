use super::*;
use gazedeck_core::projection::fixture::{self, Fixture};

fn k_identity() -> Matrix3<f64> {
    Matrix3::identity()
}

fn pose(ts: f64, distance_mm: f64) -> PoseRow {
    PoseRow {
        surface: 0,
        device_ts: DeviceTime(ts),
        rvec: Some([0.0, 0.0, 0.0]),
        tvec: Some([0.0, 0.0, distance_mm]),
        distance_mm,
        detected_tag_ids: vec![0, 1, 2, 3],
        reproj_err_px: Some(0.3),
        processing_ms: Some(1.0),
        latency_ms: None, queue_ms: None, decode_ms: None, mailbox_ms: None, handoff_ms: None,
        tracked: None,
        forward_blur: None, fit_tag_count: None,
        pose_tag_count: Some(4), image_motion_px: None,
    }
}

/// A gaze row as live would have written it for a refused sample: pixels and `valid` present, no coordinates.
fn refused_gaze(ts: f64, x_px: f64) -> GazeRow {
    GazeRow {
        surface: None,
        surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(ts),
        x_px,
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
        dropped_by_freshness: true,
        refusal: Some(gazedeck_core::recording_format::GazeRefusalReason::Lead),
        carried_deg: None,
        latency_ms: None,
    }
}

/// The measured scene lag moves the anchor instant offline as live: a sample stamped 1.000 with the scene 40 ms late sits between the poses at 1.020 and 1.060, halfway at d = 1500.
#[test]
fn a_scene_lag_anchors_the_sample_at_its_stamp_plus_the_lag() {
    let poses = vec![pose(1.020, 1000.0), pose(1.060, 2000.0)];
    let gazes = vec![refused_gaze(1.000, 0.01)];
    let gates = ReprojectGates { scene_lag: SceneLagEstimate::given(40.0), ..ReprojectGates::default() };
    let out = reproject(&gazes, &poses, &k_identity(), &[], &gates);
    let x = out.rows[0].x_mm.expect("bracketed at 1.040");
    assert!((x - 15.0).abs() < 1e-9, "x_mm = {x}");
    assert_eq!(out.rows[0].interpolated_to_device_ts, Some(DeviceTime(1.060)));
}

fn applied_row(wall_ts: f64, device_id: u32, episode: &str, lag_ms: f64) -> crate::recorded_session::JournalRow {
    crate::recorded_session::JournalRow {
        seq: 0,
        wall_ts,
        row: gazedeck_core::recording_format::JournalEvent::SceneLagApplied {
            device_id,
            episode_id: episode.into(),
            lag_ms,
            ci_low_ms: lag_ms - 2.0,
            ci_high_ms: lag_ms + 2.0,
        },
    }
}

fn in_force_row(wall_ts: f64, device_id: u32, episode: Option<&str>, lag_ms: f64) -> crate::recorded_session::JournalRow {
    crate::recorded_session::JournalRow {
        seq: 0,
        wall_ts,
        row: gazedeck_core::recording_format::JournalEvent::SceneLagInForce {
            device_id,
            lag_ms,
            episode_id: episode.map(str::to_owned),
        },
    }
}

fn estimate(lag_ms: f64, source: SceneLagSource, episode: Option<&str>, unused_rows: usize) -> SceneLagEstimate {
    SceneLagEstimate { lag_ms, source, episode_id: episode.map(str::to_owned), unused_rows }
}

/// The lag in the stats is the one the anchor was chosen at, repeating the journal's number exactly: 33.7 ms anchors a sample stamped 1.000 at 1.0337.
#[test]
fn reproject_states_the_lag_it_applied() {
    let journal = vec![applied_row(10.0, 1, "e", 33.7)];
    // Bracketed by 1.020 (d 1000) and 1.060 (d 2000): at 1.0337, d = 1000 + 1000 * 13.7 / 40 = 1342.5, so x_mm = 0.01 * 1342.5.
    let poses = vec![pose(1.020, 1000.0), pose(1.060, 2000.0)];
    let gazes = vec![refused_gaze(1.000, 0.01)];
    let gates = ReprojectGates { scene_lag: scene_lag_for(&journal, 1, 20.0, 30.0), ..ReprojectGates::default() };
    let out = reproject(&gazes, &poses, &k_identity(), &[], &gates);
    let x = out.rows[0].x_mm.expect("bracketed at 1.0337");
    assert!((x - 13.425).abs() < 1e-9, "anchored at stamp + 33.7 ms: x_mm = {x}");
    assert!(out.stats.scene_lag_ms == Some(33.7), "bit-exact: {:?}", out.stats.scene_lag_ms);
    assert_eq!(out.stats.scene_lag_source, Some(SceneLagSource::MeasuredBefore));
    assert_eq!(out.stats.scene_lag_episode_id.as_deref(), Some("e"));
    assert_eq!(out.stats.scene_lag_unused_rows, Some(0));

    let unshifted = reproject(&gazes, &poses, &k_identity(), &[], &ReprojectGates::default());
    assert_eq!(unshifted.stats.scene_lag_ms, Some(0.0));
    assert_eq!(unshifted.stats.scene_lag_source, Some(SceneLagSource::None));
    assert_eq!(unshifted.stats.scene_lag_episode_id, None);
}

/// Where the lag came from, per device, over measured rows only; newer measurements inside the window are counted, not used.
#[test]
fn scene_lag_estimate_names_where_the_lag_came_from() {
    use SceneLagSource::{FirstMeasuredLater, MeasuredBefore};
    let journal = vec![
        in_force_row(90.0, 1, None, 0.0),
        in_force_row(90.0, 2, None, 0.0),
        applied_row(100.0, 1, "a", 34.0),
        applied_row(300.0, 1, "b", 34.0),
        applied_row(500.0, 1, "c", 30.0),
        applied_row(550.0, 2, "d", f64::NAN),
    ];
    let at = |device_id: u32, start: f64, end: f64| scene_lag_for(&journal, device_id, start, end);

    assert_eq!(at(1, 50.0, 50.0), estimate(34.0, FirstMeasuredLater, Some("a"), 0));
    assert_eq!(
        at(1, 95.0, 95.0),
        estimate(34.0, FirstMeasuredLater, Some("a"), 0),
        "an in-force row with no episode is not a measurement"
    );
    assert_eq!(at(1, 100.0, 100.0), estimate(34.0, MeasuredBefore, Some("a"), 0), "at = before");
    assert_eq!(at(1, 600.0, 600.0), estimate(30.0, MeasuredBefore, Some("c"), 0), "the latest");
    assert_eq!(
        at(1, 50.0, 1000.0),
        estimate(34.0, FirstMeasuredLater, Some("a"), 1),
        "b repeats the applied value; only c is a newer measurement left unused"
    );
    assert_eq!(at(1, 50.0, 500.0), estimate(34.0, FirstMeasuredLater, Some("a"), 0), "window end is open");
    assert_eq!(at(2, 600.0, 600.0), SceneLagEstimate::NONE, "a NaN row is skipped; device 1's rows never count");
    assert_eq!(at(3, 0.0, 1000.0), SceneLagEstimate::NONE);
    assert_eq!(scene_lag_for(&[], 1, 0.0, 1000.0), SceneLagEstimate::NONE, "no journal: none");
}

/// A lag carried from an earlier recording on the same activation (`SceneLagInForce` naming its episode) is used only when this recording measured none; a nod here wins for every window, retroactively.
#[test]
fn a_lag_measured_here_wins_over_a_carried_one() {
    use SceneLagSource::{Carried, FirstMeasuredLater, MeasuredBefore};
    let journal = vec![in_force_row(100.0, 1, Some("prev"), 28.0), applied_row(500.0, 1, "here", 31.0)];
    assert_eq!(scene_lag_for(&journal, 1, 200.0, 1000.0), estimate(31.0, FirstMeasuredLater, Some("here"), 0));
    assert_eq!(scene_lag_for(&journal, 1, 50.0, 60.0), estimate(31.0, FirstMeasuredLater, Some("here"), 0));
    assert_eq!(scene_lag_for(&journal, 1, 600.0, 700.0), estimate(31.0, MeasuredBefore, Some("here"), 0));

    let carried_only = vec![in_force_row(100.0, 1, Some("prev"), 28.0)];
    assert_eq!(scene_lag_for(&carried_only, 1, 50.0, 60.0), estimate(28.0, Carried, Some("prev"), 0));
    assert_eq!(scene_lag_for(&carried_only, 1, 200.0, 1000.0), estimate(28.0, Carried, Some("prev"), 0));
}

#[test]
fn scene_lag_at_takes_the_latest_row_before_else_the_first_after() {
    use crate::recorded_session::JournalRow;
    use gazedeck_core::recording_format::JournalEvent;
    let row = |wall_ts: f64, device_id: u32, lag_ms: f64| JournalRow {
        seq: 0,
        wall_ts,
        row: JournalEvent::SceneLagApplied {
            device_id,
            episode_id: "e".into(),
            lag_ms,
            ci_low_ms: lag_ms - 2.0,
            ci_high_ms: lag_ms + 2.0,
        },
    };
    let journal = vec![row(100.0, 1, 34.0), row(100.0, 2, -70.0), row(500.0, 1, 30.0)];
    assert!((scene_lag_at(&journal, 1, 50.0) - 0.034).abs() < 1e-12, "before any: the first");
    assert!((scene_lag_at(&journal, 1, 300.0) - 0.034).abs() < 1e-12);
    assert!((scene_lag_at(&journal, 1, 600.0) - 0.030).abs() < 1e-12, "after the second: the second");
    assert!((scene_lag_at(&journal, 2, 600.0) + 0.070).abs() < 1e-12, "per device");
    assert_eq!(scene_lag_at(&journal, 3, 600.0), 0.0, "none: zero");
}

/// A second recording on one activation starts with the lag carried from the first, then a new nod at 500. Reproduce-live follows the timeline; the best estimate takes the nod measured here, retroactively, over the carried value. A `SceneLagInForce` with no episode is the 0 live ran at, not a measurement.
#[test]
fn the_two_lag_modes_read_the_in_force_rows_as_the_spec_says() {
    use crate::recorded_session::JournalRow;
    use gazedeck_core::recording_format::JournalEvent;
    let in_force = |wall_ts: f64, device_id: u32, lag_ms: f64, episode: Option<&str>| JournalRow {
        seq: 0,
        wall_ts,
        row: JournalEvent::SceneLagInForce { device_id, lag_ms, episode_id: episode.map(str::to_owned) },
    };
    let applied = JournalRow {
        seq: 2,
        wall_ts: 500.0,
        row: JournalEvent::SceneLagApplied {
            device_id: 1,
            episode_id: "b".into(),
            lag_ms: 20.0,
            ci_low_ms: 18.0,
            ci_high_ms: 22.0,
        },
    };
    let journal = vec![in_force(100.0, 1, 34.0, Some("a")), in_force(100.0, 2, 0.0, None), applied];

    assert_eq!(scene_lag_in_force_at(&journal, 1, 50.0), 0.0, "before any row: what live ran at");
    assert!((scene_lag_in_force_at(&journal, 1, 300.0) - 0.034).abs() < 1e-12);
    assert!((scene_lag_in_force_at(&journal, 1, 600.0) - 0.020).abs() < 1e-12);
    assert!((scene_lag_at(&journal, 1, 300.0) - 0.020).abs() < 1e-12, "own nod wins over carried");
    assert!((scene_lag_at(&journal, 1, 50.0) - 0.020).abs() < 1e-12, "retroactive");

    // Device 2 ran at 0, nothing measured: nothing to apply, but a later nod would reach back.
    assert_eq!(scene_lag_at(&journal, 2, 300.0), 0.0);
    let mut later = journal.clone();
    later.push(JournalRow {
        seq: 3,
        wall_ts: 700.0,
        row: JournalEvent::SceneLagApplied {
            device_id: 2,
            episode_id: "c".into(),
            lag_ms: -70.0,
            ci_low_ms: -72.0,
            ci_high_ms: -68.0,
        },
    });
    assert!((scene_lag_at(&later, 2, 300.0) + 0.070).abs() < 1e-12);
    assert_eq!(scene_lag_in_force_at(&later, 2, 300.0), 0.0, "live had not applied it yet");
}

/// The 1-tag planar lock: live admits a tracked pose on one tag under the one-tag ceiling (`update_spatial_truth`); offline admits it too.
#[test]
fn a_tracked_one_tag_pose_is_accepted_as_live_accepts_it() {
    let mut locked = pose(1.000, 1000.0);
    locked.detected_tag_ids = vec![0];
    locked.pose_tag_count = Some(1);
    locked.tracked = Some(true);
    locked.reproj_err_px = Some(1.5);
    let g = ReprojectGates::default();
    assert!(pose_accepted(&locked, &g));

    let untracked = PoseRow { tracked: None, ..locked.clone() };
    assert!(!pose_accepted(&untracked, &g), "one tag without the lock is under-determined");
    let loose = PoseRow { reproj_err_px: Some(2.5), ..locked.clone() };
    assert!(!pose_accepted(&loose, &g), "the lock faces the 2.0 px ceiling of a one-tag fit");

    let out = reproject(&[refused_gaze(1.010, 0.01)], &[locked], &k_identity(), &[], &g);
    assert_eq!(out.stats.poses_admitted_by_tracked, 1);
    assert_eq!(out.stats.held, 1);
}

/// A multi-surface row: `detected_tag_ids` is the whole frame's (six tags), `pose_tag_count` what live counted for this surface (two). The count wins: two tags face the 2.0 px ceiling, so a 3.0 px pose is refused, where six would pick 6.0 px and admit it.
#[test]
fn a_multi_surface_row_is_judged_on_its_recorded_count() {
    let mut p = pose(1.000, 1000.0);
    p.detected_tag_ids = vec![0, 1, 10, 11, 12, 13];
    p.pose_tag_count = Some(2);
    p.reproj_err_px = Some(3.0);
    let g = ReprojectGates::default();
    assert_eq!(pose_tag_count(&p), 2);
    assert!(!pose_accepted(&p, &g));
    assert!(pose_accepted(&PoseRow { pose_tag_count: Some(6), ..p.clone() }, &g), "six tags: the 6.0 px ceiling");
    assert_eq!(pose_tag_count(&PoseRow { pose_tag_count: None, ..p.clone() }), 0, "no count: refused");

    let out = reproject(&[refused_gaze(1.010, 0.01)], &[p], &k_identity(), &[], &g);
    assert_eq!(out.stats.unanchored, 1);
}

/// The gates are the manifest's: no second ceiling is the one-ceiling rule.
#[test]
fn the_gates_come_from_the_manifest() {
    use gazedeck_core::recording_format::{LiveConfig, ManifestPipeline};
    let projection = ProjectionConfig {
        max_pose_age_s: 0.1,
        max_pose_lead_s: 0.005,
        max_reproj_error_px: 2.0,
        max_reproj_error_px_overdetermined: None,
        min_pose_tags: 2,
    };
    let p = ManifestPipeline { live: Some(LiveConfig { projection, ..LiveConfig::default() }), ..ManifestPipeline::default() };
    let g = ReprojectGates::from_manifest(Some(&p));
    assert_eq!(g.source, GateSource::ManifestLive);
    assert!((g.max_pose_age_seconds - 0.1).abs() < 1e-12);
    assert_eq!(g.max_reproj_error_px_overdetermined, None);

    assert_eq!(ReprojectGates::from_manifest(None).source, GateSource::Defaults);

    // 80 ms past its only pose: held under the session's 100 ms gate, lost under the 50 ms default.
    let live = ReprojectGates::from_manifest(Some(&p));
    let out = reproject(&[refused_gaze(1.080, 0.01)], &[pose(1.000, 1000.0)], &k_identity(), &[], &live);
    assert_eq!((out.stats.held, out.stats.gate_source), (1, GateSource::ManifestLive));
}

/// The recovery this module exists for: live had only a future pose in its ring and refused; offline the pose before it is on disk.
#[test]
fn a_sample_the_live_path_refused_for_lead_is_recovered_and_interpolated() {
    let poses = vec![pose(1.000, 1000.0), pose(1.040, 2000.0)];
    let gazes = vec![refused_gaze(1.020, 0.01)];

    let out = reproject(&gazes, &poses, &k_identity(), &[], &ReprojectGates::default());
    assert_eq!(out.stats.recovered, 1);
    assert_eq!(out.stats.interpolated, 1);
    assert_eq!(out.stats.unanchored, 0);
    assert_eq!(out.stats.lost_vs_live, 0);

    // Halfway → d = 1500, and with an identity camera x_mm = x_px · d.
    let x = out.rows[0].x_mm.expect("recovered");
    assert!((x - 15.0).abs() < 1e-9, "x_mm = {x}");
    assert_eq!(out.rows[0].interpolated_to_device_ts, Some(DeviceTime(1.040)));
    assert!(!out.rows[0].dropped_by_freshness, "no longer a freshness drop");
    // The geometry is the interpolated plane's, not an endpoint's, or the angular metrics would describe a different pose.
    assert!((out.samples[0].distance_mm - 1500.0).abs() < 1e-9);
}

/// The gates are physics, not availability: a sample outside the budget on both sides stays lost however much of the stream is on disk.
#[test]
fn a_sample_outside_the_age_budget_stays_lost() {
    // One pose 100 ms behind: no bracket, and the hold is past the 50 ms budget.
    let poses = vec![pose(1.000, 1000.0)];
    let gazes = vec![refused_gaze(1.100, 0.01)];

    let out = reproject(&gazes, &poses, &k_identity(), &[], &ReprojectGates::default());
    assert_eq!(out.stats.unanchored, 1);
    assert_eq!(out.stats.recovered, 0);
    assert!(out.rows[0].x_mm.is_none());
    assert!(out.samples[0].lost);
}

/// A row as live wrote a projected sample: surface 0, coordinates and 0-1 set.
fn projected_gaze(ts: f64, x_px: f64) -> GazeRow {
    GazeRow {
        surface: Some(0),
        used_pose_device_ts: Some(DeviceTime(ts - 0.010)),
        x_norm: Some(0.9),
        y_norm: Some(0.4),
        x_mm: Some(999.0),
        y_mm: Some(50.0),
        dropped_by_freshness: false,
        refusal: None,
        ..refused_gaze(ts, x_px)
    }
}

/// A bracket no wider than `MAX_BRACKET_SPAN_SECONDS` is interpolated whatever the endpoints' ages; the boundary itself is admitted.
#[test]
fn a_bracket_within_the_span_bound_is_interpolated() {
    // f64-exact: 0.9 - 0.5 == 0.4, so this pins `<=`, not a rounding side.
    assert_eq!(0.9 - 0.5, gazedeck_core::projection::MAX_BRACKET_SPAN_SECONDS);
    let poses = vec![pose(0.5, 1000.0), pose(0.9, 1000.0)];
    // 200 ms from both ends: only the span admits it.
    let out = reproject(&[refused_gaze(0.7, 0.01)], &poses, &k_identity(), &[], &ReprojectGates::default());
    assert_eq!((out.stats.interpolated, out.stats.unanchored), (1, 0));
    assert_eq!(out.rows[0].interpolated_to_device_ts, Some(DeviceTime(0.9)));
}

/// Tags lost for two seconds: the chord between the poses is a guess, and the sample, a second from both, stays lost.
#[test]
fn a_sample_deep_in_a_long_gap_is_unanchored() {
    let poses = vec![pose(1.0, 1000.0), pose(3.0, 1000.0)];
    let live = projected_gaze(2.0, 0.01);
    let out = reproject(std::slice::from_ref(&live), &poses, &k_identity(), &[], &ReprojectGates::default());
    assert_eq!((out.stats.unanchored, out.stats.held, out.stats.interpolated), (1, 0, 0));
    assert_eq!(out.stats.lost_vs_live, 1);
    let row = &out.rows[0];
    assert_eq!((row.surface, row.x_mm, row.y_mm, row.x_norm, row.y_norm), (None, None, None, None, None));
    assert_eq!(row.refusal, Some(gazedeck_core::recording_format::GazeRefusalReason::Stale), "the reason is recorded");
    assert!(!row.dropped_by_freshness);
    assert!(out.samples[0].lost);
}

/// The only pose in reach puts the plane behind the camera: the ray never meets it in front.
#[test]
fn a_sample_whose_plane_is_behind_the_camera_is_off_plane() {
    let poses = vec![PoseRow { tvec: Some([0.0, 0.0, -1000.0]), ..pose(1.0, 1000.0) }];
    let out = reproject(&[refused_gaze(1.0, 0.01)], &poses, &k_identity(), &[], &ReprojectGates::default());
    assert_eq!(out.rows[0].x_mm, None);
    assert_eq!(out.rows[0].refusal, Some(gazedeck_core::recording_format::GazeRefusalReason::OffPlane));
}

#[test]
fn a_sample_with_no_posed_surface_reads_no_anchor() {
    let out = reproject(&[refused_gaze(2.0, 0.01)], &[], &k_identity(), &[], &ReprojectGates::default());
    assert_eq!(out.rows[0].x_mm, None);
    assert_eq!(out.rows[0].refusal, Some(gazedeck_core::recording_format::GazeRefusalReason::NoAnchor));
}

/// Surface 0 never posed (NoAnchor), listed before surface 1 whose one pose is 1 s old under a 0.5 s age: the first reason other than NoAnchor.
#[test]
fn an_unposed_surface_beside_a_stale_one_reads_stale() {
    let gates = ReprojectGates { max_pose_age_seconds: 0.5, ..ReprojectGates::default() };
    let poses = vec![PoseRow { surface: 1, ..pose(1.0, 1000.0) }];
    let out = reproject(&[refused_gaze(2.0, 0.01)], &poses, &k_identity(), &[], &gates);
    let row = &out.rows[0];
    assert_eq!((row.surface, row.x_mm, row.y_mm), (None, None, None), "refused, not projected");
    assert_eq!(row.refusal, Some(gazedeck_core::recording_format::GazeRefusalReason::Stale));
}

/// Live carried a mid-gap sample by image motion; re-analysis has no carry, so it is lost there: expected divergence, counted.
#[test]
fn a_sample_deep_in_a_long_gap_is_carried_live_and_lost_offline() {
    let poses = vec![pose(1.0, 1000.0), pose(3.0, 1000.0)];
    let live = GazeRow { used_pose_device_ts: Some(DeviceTime(1.0)), carried_deg: Some(1.7), ..projected_gaze(2.0, 0.01) };
    let out = reproject(std::slice::from_ref(&live), &poses, &k_identity(), &[], &ReprojectGates::default());
    assert_eq!(out.stats.lost_vs_live, 1);
    assert_eq!(out.rows[0].x_mm, None);
}

/// In a long gap, a sample within `max_pose_age` of either endpoint rests on that pose: interpolated, the later endpoint named. The boundary is admitted.
#[test]
fn a_sample_near_a_long_gap_endpoint_is_interpolated() {
    let poses = vec![pose(1.0, 1000.0), pose(3.0, 1000.0)];
    let gazes = vec![refused_gaze(1.030, 0.01), refused_gaze(2.970, 0.01)];
    let out = reproject(&gazes, &poses, &k_identity(), &[], &ReprojectGates::default());
    assert_eq!((out.stats.interpolated, out.stats.unanchored), (2, 0));
    assert!(out.rows.iter().all(|r| r.interpolated_to_device_ts == Some(DeviceTime(3.0))));

    // f64-exact distance == age, on the later endpoint, where a hold could not rescue it.
    let gates = ReprojectGates { max_pose_age_seconds: 0.0625, ..ReprojectGates::default() };
    let poses = vec![pose(1.0, 1000.0), pose(2.0, 1000.0)];
    assert_eq!(2.0 - 1.9375, gates.max_pose_age_seconds);
    let out = reproject(&[refused_gaze(1.9375, 0.01)], &poses, &k_identity(), &[], &gates);
    assert_eq!(out.stats.interpolated, 1, "distance == age is admitted");
    assert_eq!(out.rows[0].interpolated_to_device_ts, Some(DeviceTime(2.0)));
}

/// A future pose still holds only under the lead bound: the bracket's age reach never becomes a hold on a later pose.
#[test]
fn a_pose_ahead_beyond_the_lead_is_still_refused() {
    let poses = vec![pose(1.0, 1000.0)];
    let out = reproject(&[refused_gaze(0.990, 0.01)], &poses, &k_identity(), &[], &ReprojectGates::default());
    assert_eq!(out.stats.unanchored, 1);
    assert_eq!(out.rows[0].refusal, Some(gazedeck_core::recording_format::GazeRefusalReason::Lead));
}

/// Seam placement (the classifier) asks the same rule: no sample placed via a multi-second chord.
#[test]
fn sample_on_refuses_a_sample_deep_in_a_long_gap() {
    let poses = vec![pose(1.0, 1000.0), pose(3.0, 1000.0)];
    let g = refused_gaze(2.0, 0.01);
    let out = reproject(std::slice::from_ref(&g), &poses, &k_identity(), &[], &ReprojectGates::default());
    assert!(out.planes.sample_on(0, &g).is_none());
    assert!(out.planes.sample_on(0, &refused_gaze(2.970, 0.01)).is_some(), "near the endpoint it is placed");
}

/// Surface 0 would win the rank (nearer, inside) were its two-second chord admitted; it is not, so the surface with a measured pose answers.
#[test]
fn a_deep_gap_on_one_surface_yields_to_the_anchored_surface() {
    let sizes = [SurfaceSize::new(500.0, 300.0), SurfaceSize::new(4000.0, 3000.0)];
    let on1 = |ts: f64, d: f64| PoseRow { surface: 1, ..pose(ts, d) };
    let poses = vec![pose(1.0, 600.0), on1(1.98, 2000.0), pose(3.0, 600.0)];
    let g = GazeRow { y_px: 0.01, ..refused_gaze(2.0, 0.01) };
    let out = reproject(std::slice::from_ref(&g), &poses, &k_identity(), &sizes, &ReprojectGates::default());
    let row = &out.rows[0];
    assert_eq!(row.surface, Some(1));
    assert!((row.x_mm.unwrap() - 20.0).abs() < 1e-9 && (row.y_mm.unwrap() - 20.0).abs() < 1e-9, "{row:?}");
    let n = SurfaceMm::new(20.0, 20.0).normalised(sizes[1]);
    assert!((row.x_norm.unwrap() - n.x).abs() < 1e-12 && (row.y_norm.unwrap() - n.y).abs() < 1e-12);
    assert_eq!(row.interpolated_to_device_ts, None);
    assert_eq!((out.stats.held, out.stats.interpolated), (1, 0));
    assert!(out.planes.sample_on(0, &g).is_none());
}

/// A re-anchored row on a surface with no manifest size has no 0-1 space: the live row's 0-1 (from another anchor) does not survive.
#[test]
fn a_reanchored_row_without_surface_size_drops_live_norm() {
    let live = projected_gaze(1.010, 0.01);
    let out = reproject(std::slice::from_ref(&live), &[pose(1.000, 1000.0)], &k_identity(), &[], &ReprojectGates::default());
    let row = &out.rows[0];
    assert!(row.x_mm.is_some());
    assert_eq!((row.x_norm, row.y_norm), (None, None));
}

/// A pose the live policy would have refused is not silently promoted to an anchor offline.
#[test]
fn poses_failing_the_live_acceptance_policy_are_not_used() {
    let mut bad_residual = pose(1.040, 2000.0);
    bad_residual.reproj_err_px = Some(9.0);
    let mut too_few_tags = pose(1.080, 2000.0);
    too_few_tags.detected_tag_ids = vec![0];
    too_few_tags.pose_tag_count = Some(1);

    let poses = vec![pose(1.000, 1000.0), bad_residual, too_few_tags];
    let gazes = vec![refused_gaze(1.020, 0.01)];

    let out = reproject(&gazes, &poses, &k_identity(), &[], &ReprojectGates::default());
    // Only the 1.000 pose survives, so this is a hold, not a bracket.
    assert_eq!(out.stats.held, 1);
    assert_eq!(out.stats.interpolated, 0);
    assert_eq!(out.rows[0].interpolated_to_device_ts, None);
    let x = out.rows[0].x_mm.expect("held");
    assert!((x - 10.0).abs() < 1e-9, "x_mm = {x}");
}

/// A forward-blurred pose has no detected corners and no residual, so it is admitted on its column and fit count and excluded by the one switch made for it; without the first half, re-analysis would discard the poses live leant on through the blur.
#[test]
fn a_forward_blurred_pose_is_judged_by_its_column() {
    let mut fitted = pose(1.000, 1000.0);
    fitted.detected_tag_ids = vec![];
    fitted.reproj_err_px = None;
    fitted.forward_blur = Some(true);
    fitted.pose_tag_count = Some(3);
    assert!(pose_accepted(&fitted, &ReprojectGates::default()));

    let strict = ReprojectGates { accept_forward_blur: false, ..Default::default() };
    assert!(!pose_accepted(&fitted, &strict));

    // Without the column it is the degenerate solve the policy refuses.
    let mut bare = fitted.clone();
    bare.forward_blur = None;
    assert!(!pose_accepted(&bare, &ReprojectGates::default()));
}

/// A not-valid sample has no gaze direction to re-project: it stays lost with the fields that make `build_rows` call it TrackingLoss, and must not inflate `stats.rows` (partition invariant of `rows_and_samples_stay_one_to_one_and_in_order`, and `footer.json`'s `anchor.interpolated_rate`).
#[test]
fn an_invalid_sample_is_not_reprojected() {
    let poses = vec![pose(1.000, 1000.0), pose(1.040, 1000.0)];
    let mut g = refused_gaze(1.020, 0.01);
    g.valid = Some(false);

    let out = reproject(&[g], &poses, &k_identity(), &[], &ReprojectGates::default());
    assert!(out.samples[0].lost);
    assert!(out.rows[0].x_mm.is_none());
    assert_eq!(out.stats.unanchored, 0);
    assert_eq!(out.stats.recovered, 0);
    assert_eq!(out.stats.rows, 0);
    assert_eq!(out.stats.tracker_invalid, 1);
}

/// Tracker-invalid and valid rows mixed: the invalid land in `tracker_invalid`, never in `rows` or an outcome, so `rows == interpolated + held + unanchored` holds exactly.
#[test]
fn tracker_invalid_rows_are_excluded_from_the_partition_not_just_zero_by_coincidence() {
    let poses = vec![pose(1.000, 1000.0), pose(1.040, 1000.0)];
    let mut invalid = refused_gaze(1.010, 0.01);
    invalid.valid = Some(false);
    let valid = refused_gaze(1.020, 0.01);

    let out = reproject(&[invalid, valid], &poses, &k_identity(), &[], &ReprojectGates::default());
    assert_eq!(out.rows.len(), 2, "one output row per input row still, invalid included");
    assert_eq!(out.stats.tracker_invalid, 1);
    assert_eq!(out.stats.rows, 1, "only the valid row counts toward rows");
    assert_eq!(
        out.stats.interpolated + out.stats.held + out.stats.unanchored,
        out.stats.rows,
        "outcomes partition rows, excluding tracker_invalid"
    );
}

/// Every input row produces exactly one output row and one sample, in order (`build_rows`).
#[test]
fn rows_and_samples_stay_one_to_one_and_in_order() {
    let poses = vec![pose(1.000, 1000.0), pose(1.040, 1000.0)];
    let gazes: Vec<GazeRow> = (0..7)
        .map(|i| refused_gaze(1.000 + f64::from(i) * 0.005, 0.01))
        .collect();

    let out = reproject(&gazes, &poses, &k_identity(), &[], &ReprojectGates::default());
    assert_eq!(out.rows.len(), gazes.len());
    assert_eq!(out.samples.len(), gazes.len());
    for (i, s) in out.samples.iter().enumerate() {
        assert!((s.device_ts - gazes[i].device_ts).abs() < 1e-12);
    }
    assert_eq!(out.stats.rows, 7);
    assert_eq!(
        out.stats.interpolated + out.stats.held + out.stats.unanchored,
        7,
        "outcomes partition the rows"
    );
}

/// `f` as an accepted pose row of `surface` at `ts`: the core fixture's own rvec and tvec.
fn placed(f: Fixture, surface: u8, ts: f64) -> PoseRow {
    PoseRow { surface, rvec: Some(f.rvec), tvec: Some(f.tvec), ..pose(ts, f.tvec[2]) }
}

/// Poster 7 mm too far, wall 7 mm too near (depth alone picks the wall): offline keeps the poster as live (`projection::tests::a_gaze_on_a_nested_poster_goes_to_the_poster_under_depth_noise`), with the poster's own hit. Then a tracker-invalid gaze, then a gaze when only the wall has a pose: no hit leaks across gazes.
#[test]
fn reproject_ranks_a_nested_poster_like_live() {
    let (poster, wall) = (fixture::POSTER.shifted_z(7.0), fixture::WALL.shifted_z(-7.0));
    let sizes = [poster.size, wall.size];
    let poses = vec![placed(poster, 0, 1.0), placed(wall, 1, 1.0), placed(wall, 1, 2.0)];
    let (px, py) = fixture::NESTED_GAZE_PX;
    let at = |ts: f64| GazeRow { y_px: py, ..refused_gaze(ts, px) };
    let gazes = [at(1.0), GazeRow { valid: Some(false), ..at(1.5) }, at(2.0)];
    let out = reproject(&gazes, &poses, &k_identity(), &sizes, &ReprojectGates::default());
    let hit = |f: Fixture| f.surface_pose().project(&k_identity(), px, py).expect("the ray meets the plane");
    let (on_poster, on_wall) = (hit(poster), hit(wall));
    assert!((on_poster.0 - on_wall.0).abs() > 1000.0, "the two hits are told apart");
    let surfaces: Vec<_> = out.rows.iter().map(|r| r.surface).collect();
    assert_eq!(surfaces, [Some(0), None, Some(1)]);
    let near = |r: &GazeRow, want: (f64, f64)| r.x_mm.zip(r.y_mm).is_some_and(|(x, y)| (x - want.0).abs() < 1e-6 && (y - want.1).abs() < 1e-6);
    assert!(near(&out.rows[0], on_poster), "the poster's hit: {:?}", out.rows[0].x_mm);
    assert!(out.rows[1].x_mm.is_none() && out.rows[1].y_mm.is_none());
    assert!(near(&out.rows[2], on_wall), "the wall's hit: {:?}", out.rows[2].x_mm);
}

/// The monitor beside a desk document (`projection::tests::a_gaze_below_a_monitor_goes_to_the_nearer_desk_document`): re-analysis picks as live.
#[test]
fn reproject_ranks_a_tilted_desk_document_like_live() {
    let document = Fixture::desk_document(0.0);
    let sizes = [fixture::MONITOR.size, document.size];
    let poses = vec![placed(fixture::MONITOR, 0, 1.0), placed(document, 1, 1.0)];
    for (el_deg, want) in [(21.0_f64, 1), (20.0, 0)] {
        let g = GazeRow { y_px: el_deg.to_radians().tan(), ..refused_gaze(1.0, 0.0) };
        let out = reproject(std::slice::from_ref(&g), &poses, &k_identity(), &sizes, &ReprojectGates::default());
        assert_eq!(out.rows[0].surface, Some(want), "{el_deg}°");
    }
}

/// `distance_mm` must be the orthogonal distance to the surface plane, not the corner depth.
#[test]
fn reproject_records_orthogonal_distance_not_corner_depth() {
    let pitch = 30.0_f64.to_radians();
    let mut p = pose(1.000, 600.0);
    p.rvec = Some([pitch, 0.0, 0.0]);
    // Origin at [0, 0, 600] in camera frame:
    p.tvec = Some([0.0, 0.0, 600.0]);
    // Corner depth tvec[2] is 600.0; orthogonal distance is 600 * cos(30 deg) = 519.615...
    let expected_orthogonal = 600.0 * pitch.cos();

    let gazes = vec![refused_gaze(1.010, 0.0)];
    let out = reproject(&gazes, &[p], &k_identity(), &[], &ReprojectGates::default());
    assert_eq!(out.samples.len(), 1);
    assert!(!out.samples[0].lost);

    let d = out.samples[0].distance_mm;
    assert!(
        (d - expected_orthogonal).abs() < 1e-6,
        "sample distance_mm was {d}, expected orthogonal distance {expected_orthogonal}"
    );
    assert!(
        (d - 600.0).abs() > 50.0,
        "sample distance_mm {d} must not be the corner depth 600.0"
    );
}

/// Two surfaces side by side on one wall, 10 mm bezel, 600 mm away, head yawing 100 deg/s; 30 Hz poses of both. Returns the pose rows and the camera-frame point of wall point `(x, y)` (surface 0 coordinates) at `ts`.
fn yawing_wall() -> (Vec<PoseRow>, impl Fn(f64, f64, f64) -> Vector3<f64>) {
    let yaw = |ts: f64| (100.0_f64 * (ts - 1.0)).to_radians();
    let origin = |s: u8| Vector3::new(if s == 0 { -150.0 } else { 160.0 }, -100.0, 600.0);
    let rot = move |ts: f64| nalgebra::Rotation3::from_axis_angle(&Vector3::y_axis(), yaw(ts));
    let mut poses = Vec::new();
    for f in 0..12 {
        let ts = 1.0 + f64::from(f) / 30.0;
        for s in 0..2u8 {
            let mut p = pose(ts, 600.0);
            p.surface = s;
            p.rvec = Some([0.0, yaw(ts), 0.0]);
            let t = rot(ts) * origin(s);
            p.tvec = Some([t.x, t.y, t.z]);
            poses.push(p);
        }
    }
    (poses, move |ts: f64, x: f64, y: f64| rot(ts) * (origin(0) + Vector3::new(x, y, 0.0)))
}

/// The plane lookup is the rule `reproject` ranked with: a sample's place on its ranked surface is the reprojected sample bit for bit (scene lag in force); on the other surface it is on the same scene-camera ray.
#[test]
fn reproject_and_the_plane_lookup_agree() {
    let (poses, world) = yawing_wall();
    // A look sweeping x 100 to 400 mm across the seam at 300 to 310, scene 25 ms late.
    let gazes: Vec<GazeRow> = (0..60)
        .map(|i| {
            let ts = 1.02 + f64::from(i) * 0.005;
            let p = world(ts + 0.025, 100.0 + 5.0 * f64::from(i), 100.0);
            GazeRow { y_px: p.y / p.z, ..refused_gaze(ts, p.x / p.z) }
        })
        .collect();
    let sizes = [SurfaceSize::new(300.0, 200.0), SurfaceSize::new(300.0, 200.0)];
    let gates = ReprojectGates { scene_lag: SceneLagEstimate::given(25.0), ..ReprojectGates::default() };
    let out = reproject(&gazes, &poses, &k_identity(), &sizes, &gates);
    let mut on = [0usize; 2];
    for (g, s) in gazes.iter().zip(&out.samples) {
        assert!(!s.lost, "{g:?}");
        on[usize::from(s.surface)] += 1;
        let again = out.planes.sample_on(s.surface, g).expect("its own surface");
        assert_eq!(format!("{again:?}"), format!("{s:?}"), "bit for bit");
        let other = out.planes.sample_on(1 - s.surface, g).expect("the other surface has an anchor");
        assert_eq!(other.surface, 1 - s.surface);
        let ray = Vector3::new(g.x_px, g.y_px, 1.0);
        let p = other.camera_point(other.x_mm, other.y_mm);
        assert!(angle_deg_between(&p, &ray) < 1e-7, "same ray");
    }
    assert!(on[0] > 0 && on[1] > 0, "the trace crosses the seam: {on:?}");
}

/// A sample placed on another surface uses that surface's anchor at the sample's own time, so under a 100 deg/s turn it lands where the wall point is (a pose borrowed from 25 ms away would be about 2.5 deg off).
#[test]
fn a_moved_sample_keeps_its_ray_under_head_rotation() {
    let (poses, world) = yawing_wall();
    let sizes = [SurfaceSize::new(300.0, 200.0), SurfaceSize::new(300.0, 200.0)];
    let mut worst = 0.0_f64;
    for i in 0..60 {
        let ts = 1.02 + f64::from(i) * 0.005;
        // 2 mm past surface 0's right edge, in the bezel.
        let truth = world(ts, 302.0, 100.0);
        let g = refused_gaze(ts, truth.x / truth.z);
        let g = GazeRow { y_px: truth.y / truth.z, ..g };
        let out = reproject(std::slice::from_ref(&g), &poses, &k_identity(), &sizes, &ReprojectGates::default());
        let moved = out.planes.sample_on(1, &g).expect("surface 1 has an anchor");
        assert!((moved.x_mm - (302.0 - 310.0)).abs() < 0.5, "x on surface 1: {}", moved.x_mm);
        let p = moved.camera_point(moved.x_mm, moved.y_mm);
        worst = worst.max(angle_deg_between(&p, &truth));
    }
    assert!(worst < 0.05, "worst error {worst} deg");
}

fn angle_deg_between(a: &Vector3<f64>, b: &Vector3<f64>) -> f64 {
    a.cross(b).norm().atan2(a.dot(b)).to_degrees()
}

/// Re-analysis re-solves the chosen surface and leaves `surface_mm`, the live wire evidence: after
/// it `surface_mm[surface]` may differ from `[x_mm, y_mm]` on purpose.
#[test]
fn reproject_keeps_live_surface_mm() {
    use gazedeck_core::recording_format::{SurfacePoints, SurfaceStatuses};
    let sizes = [SurfaceSize::new(400.0, 300.0), SurfaceSize::new(200.0, 100.0)];
    let live_mm = SurfacePoints::new([Some([210.0, 40.0]), Some([999.0, 50.0])]);
    // Live chose surface 1 at 999 mm; offline only surface 0 has poses.
    let live_projected = |ts: f64| GazeRow {
        surface: Some(1),
        surface_status: Some(SurfaceStatuses::new([1, 1])),
        surface_mm: Some(live_mm),
        used_pose_device_ts: Some(DeviceTime(ts - 0.005)),
        x_norm: Some(0.9),
        y_norm: Some(0.4),
        x_mm: Some(999.0),
        y_mm: Some(50.0),
        dropped_by_freshness: false,
        refusal: None,
        ..refused_gaze(ts, 0.01)
    };
    let gates = ReprojectGates::default();

    // Re-anchored: chosen surface and coordinates are the offline solve, surface_mm the live row's.
    let live = live_projected(1.010);
    let out = reproject(std::slice::from_ref(&live), &[pose(1.000, 1000.0)], &k_identity(), &sizes, &gates);
    assert_eq!(out.stats.surface_changed_vs_live, 1);
    let row = &out.rows[0];
    let offline = SurfaceMm::new(10.0, 0.0).normalised(sizes[0]);
    assert_eq!(row.surface, Some(0));
    assert!((row.x_mm.unwrap() - 10.0).abs() < 1e-9 && row.y_mm.unwrap().abs() < 1e-9, "{row:?}");
    assert_eq!((row.x_norm, row.y_norm), (Some(offline.x), Some(offline.y)));
    assert_ne!((row.surface, row.x_mm, row.x_norm), (live.surface, live.x_mm, live.x_norm));
    assert_eq!(row.surface_mm, live.surface_mm);
    assert_ne!(row.surface_mm.unwrap().get(0).map(|p| p[0]), row.x_mm, "divergence is intended");

    // Unanchorable: live projected it, offline cannot; coordinates go, surface_mm stays.
    let live = live_projected(1.100);
    let out = reproject(std::slice::from_ref(&live), &[pose(1.000, 1000.0)], &k_identity(), &sizes, &gates);
    assert_eq!(out.stats.lost_vs_live, 1);
    let row = &out.rows[0];
    assert_eq!((row.surface, row.x_mm, row.y_mm), (None, None, None));
    assert_eq!((row.x_norm, row.y_norm), (None, None), "no live 0-1 left on a lost row");
    assert_eq!(row.surface_mm, live.surface_mm);

    // Recovered: live refused every surface; offline anchors it, surface_mm stays all null.
    let refused = GazeRow {
        surface_status: Some(SurfaceStatuses::new([-3, -2])),
        surface_mm: Some(SurfacePoints::new([None, None])),
        ..refused_gaze(1.010, 0.01)
    };
    let out = reproject(std::slice::from_ref(&refused), &[pose(1.000, 1000.0)], &k_identity(), &sizes, &gates);
    assert_eq!(out.stats.recovered, 1);
    let row = &out.rows[0];
    assert_eq!(row.surface, Some(0));
    assert!(row.x_mm.is_some());
    assert_eq!(row.surface_mm, refused.surface_mm);
    assert!(row.surface_mm.unwrap().iter().all(|p| p.is_none()));
}
