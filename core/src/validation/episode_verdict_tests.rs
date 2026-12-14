//! Tests for `EpisodeVerdict`: each condition, its independence, and the worst one winning.

use super::*;

fn target(matched: bool) -> TargetScore {
    TargetScore {
        label: "T".into(),
        acc_x_deg: 0.5,
        acc_y_deg: 0.5,
        acc_deg: 0.7,
        rms_x_deg: 0.1,
        rms_y_deg: 0.1,
        rms_deg: 0.1,
        std_x_deg: 0.1,
        std_y_deg: 0.1,
        std_deg: 0.1,
        data_loss_pct: 1.0,
        matched_fixation: matched,
        match_distance_mm: 5.0,
        fixation_duration_ms: 800.0,
        offset_x_mm: 1.0,
        offset_y_mm: 1.0,
    }
}

/// A score with `matched` of `total` targets matched and `points_s` seconds of points
/// step (`None`: no row captured).
fn score(matched: usize, total: usize, points_s: Option<f64>) -> DeviceScore {
    DeviceScore {
        device_id: 1,
        device_label: "d".into(),
        targets: (0..total).map(|k| target(k < matched)).collect(),
        overall_data_loss_pct: 0.0,
        loss_tracker_pct: 0.0,
        loss_freshness_pct: 0.0,
        loss_registration_pct: 0.0,
        loss_missing_pct: 0.0,
        loss_of_received_pct: 0.0,
        n_samples: 1000,
        n_expected_samples: 1000,
        gaze_rate_hz: Some(200.0),
        classifier_rate_hz: 200.0,
        n_fixations: 5,
        n_eligible_fixations: 5,
        dist_lim_mm: 30.0,
        classifier_distance_mm: 600.0,
        layout_max_distance_mm: 2000.0,
        classifier_distance_measured: true,
        layout_min_angle_deg: None,
        layout_needed_angle_deg: None,
        accuracy_threshold_deg: Some(1.5),
        median_acc_deg: f64::NAN,
        median_n: 0,
        global_shift_applied: false,
        capture_truncated: false,
        lag: None,
        nod_boundary: NodBoundary::Marked,
        points_window: points_s.map(|s| [DeviceTime(100.0), DeviceTime(100.0 + s)]),
        nod_window: None,
    }
}

#[test]
fn episode_verdict_is_the_worst_condition() {
    use EpisodeVerdict::*;
    // (matched, total, points step s, verdict). 5 targets need 2.5 s.
    let cases = [
        (5, 5, Some(10.0), AllMatched),
        (5, 5, Some(2.5), AllMatched),
        (4, 5, Some(10.0), SomeUnmatched),
        (5, 5, Some(2.4), PointsStepShort),
        (5, 5, None, PointsStepShort),
        (0, 5, Some(10.0), NoneMatched),
        // Precedence: no match beats a short step, which beats a missing match.
        (0, 5, Some(1.0), NoneMatched),
        (0, 5, None, NoneMatched),
        (3, 5, Some(1.0), PointsStepShort),
        // No target at all: nothing can have matched.
        (0, 0, Some(10.0), NoneMatched),
    ];
    for (matched, total, points_s, want) in cases {
        let s = score(matched, total, points_s);
        assert_eq!(EpisodeVerdict::of(&s), want, "{matched}/{total}, points {points_s:?}");
    }
}

#[test]
fn episode_verdict_note_is_said_for_every_verdict_but_all_matched() {
    let all = score(5, 5, Some(10.0));
    assert_eq!(EpisodeVerdict::of(&all).note(&all), None);
    let none = score(0, 5, Some(10.0));
    assert!(EpisodeVerdict::of(&none).note(&none).unwrap().contains("unusable"));
    let short = score(5, 5, Some(1.2));
    let text = EpisodeVerdict::of(&short).note(&short).unwrap();
    assert!(text.contains("1.2 s for 5 targets") && text.contains("unreliable"), "{text}");
    let some = score(3, 5, Some(10.0));
    assert!(EpisodeVerdict::of(&some).note(&some).unwrap().contains("3/5"));
}

#[test]
fn episode_verdict_serialises_snake_case() {
    assert_eq!(serde_json::to_value(EpisodeVerdict::PointsStepShort).unwrap(), "points_step_short");
    assert_eq!(serde_json::to_value(EpisodeVerdict::AllMatched).unwrap(), "all_matched");
}

/// `score` with every target's accuracy set from `accs` (matched ones).
fn with_accs(mut s: DeviceScore, accs: &[f64]) -> DeviceScore {
    for (t, a) in s.targets.iter_mut().zip(accs) {
        t.acc_deg = *a;
    }
    s
}

#[test]
fn a_capped_points_step_is_never_all_matched() {
    let mut s = score(5, 5, Some(600.0));
    s.capture_truncated = true;
    assert_eq!(EpisodeVerdict::of(&s), EpisodeVerdict::PointsStepTruncated);
    assert!(EpisodeVerdict::PointsStepTruncated.note(&s).unwrap().contains("capture cap"));
    // Ranked above a short step.
    s.points_window = None;
    assert_eq!(EpisodeVerdict::conditions(&s), [EpisodeVerdict::PointsStepTruncated, EpisodeVerdict::PointsStepShort]);
}

#[test]
fn a_cap_in_the_nodding_step_keeps_the_points_verdict() {
    let mut s = score(5, 5, Some(10.0));
    s.capture_truncated = true;
    s.nod_window = Some([DeviceTime(110.0), DeviceTime(700.0)]);
    assert_eq!(EpisodeVerdict::of(&s), EpisodeVerdict::AllMatched);
}

#[test]
fn an_episode_beyond_layout_reach_is_never_all_matched() {
    let mut s = score(5, 5, Some(10.0));
    s.classifier_distance_mm = 900.0;
    s.layout_max_distance_mm = 800.0;
    assert_eq!(EpisodeVerdict::of(&s), EpisodeVerdict::BeyondLayoutReach);
    let text = EpisodeVerdict::BeyondLayoutReach.note(&s).unwrap();
    assert!(text.contains("90 cm") && text.contains("80 cm"), "{text}");
    // At the reach exactly it holds.
    s.classifier_distance_mm = 800.0;
    assert_eq!(EpisodeVerdict::of(&s), EpisodeVerdict::AllMatched);
}

#[test]
fn a_placeholder_distance_is_not_judged_for_reach() {
    let mut s = score(5, 5, Some(10.0));
    s.classifier_distance_mm = 600.0;
    s.layout_max_distance_mm = 500.0;
    s.classifier_distance_measured = false;
    assert_eq!(EpisodeVerdict::of(&s), EpisodeVerdict::AllMatched);
    s.classifier_distance_measured = true;
    assert_eq!(EpisodeVerdict::of(&s), EpisodeVerdict::BeyondLayoutReach);
}

#[test]
fn a_single_target_layout_has_no_reach_limit() {
    let mut s = score(1, 1, Some(10.0));
    s.classifier_distance_mm = 5000.0;
    s.layout_max_distance_mm = f64::INFINITY;
    assert_eq!(EpisodeVerdict::of(&s), EpisodeVerdict::AllMatched);
    // Read back from disk the infinite reach is NaN (written as null).
    s.layout_max_distance_mm = f64::NAN;
    assert_eq!(EpisodeVerdict::of(&s), EpisodeVerdict::AllMatched);
}

#[test]
fn accuracy_above_the_threshold_is_its_own_verdict() {
    // Median of 1.0, 1.2, 1.6, 1.8, 2.0 is 1.6 > 1.5; a corner at 3 deg with the rest good
    // passes: the median is the criterion.
    let s = with_accs(score(5, 5, Some(10.0)), &[1.0, 1.2, 1.6, 1.8, 2.0]);
    assert_eq!(EpisodeVerdict::of(&s), EpisodeVerdict::AccuracyOverThreshold);
    let text = EpisodeVerdict::AccuracyOverThreshold.note(&s).unwrap();
    assert!(text.contains("1.60 deg over 5 targets") && text.contains("1.50 deg"), "{text}");
    let s = with_accs(score(5, 5, Some(10.0)), &[0.5, 0.6, 0.7, 0.8, 3.0]);
    assert_eq!(EpisodeVerdict::of(&s), EpisodeVerdict::AllMatched);
}

#[test]
fn the_threshold_is_inclusive() {
    let s = with_accs(score(3, 3, Some(10.0)), &[1.0, 1.5, 2.0]);
    assert_eq!(EpisodeVerdict::of(&s), EpisodeVerdict::AllMatched);
}

#[test]
fn accuracy_is_not_judged_without_a_threshold() {
    let mut s = with_accs(score(5, 5, Some(10.0)), &[5.0; 5]);
    s.accuracy_threshold_deg = None;
    assert_eq!(EpisodeVerdict::of(&s), EpisodeVerdict::AllMatched);
}

#[test]
fn a_matched_target_without_accuracy_is_left_out_of_the_median() {
    let s = with_accs(score(3, 3, Some(10.0)), &[f64::NAN, 1.0, 1.2]);
    assert_eq!(accuracy_median(&s.targets), (1.1, 2));
    assert_eq!(EpisodeVerdict::of(&s), EpisodeVerdict::AllMatched);
    // None with an accuracy: no pass.
    let s = with_accs(score(2, 2, Some(10.0)), &[f64::NAN, f64::NAN]);
    let (median, n) = accuracy_median(&s.targets);
    assert!(median.is_nan() && n == 0);
    assert_eq!(EpisodeVerdict::of(&s), EpisodeVerdict::AccuracyOverThreshold);
    assert!(EpisodeVerdict::AccuracyOverThreshold.note(&s).unwrap().contains("No matched target has an accuracy"));
}

#[test]
fn conditions_are_independent() {
    use EpisodeVerdict::*;
    // An unmatched target does not hide poor accuracy on the matched ones; its own 0.7 deg
    // (the helper's) stays out of the median, where it would pull it to 1.0, under 1.5.
    let s = with_accs(score(3, 5, Some(10.0)), &[1.0, 2.0, 2.0]);
    assert_eq!(accuracy_median(&s.targets), (2.0, 3));
    assert_eq!(EpisodeVerdict::conditions(&s), [SomeUnmatched, AccuracyOverThreshold]);
    let mut s = score(5, 5, Some(1.0));
    s.classifier_distance_mm = 900.0;
    s.layout_max_distance_mm = 800.0;
    assert_eq!(EpisodeVerdict::conditions(&s), [PointsStepShort, BeyondLayoutReach]);
    // No match hides everything else.
    let mut s = score(0, 5, None);
    s.capture_truncated = true;
    s.classifier_distance_mm = 900.0;
    s.layout_max_distance_mm = 800.0;
    assert_eq!(EpisodeVerdict::conditions(&s), [NoneMatched]);
}

#[test]
fn every_condition_is_listed_worst_first() {
    use EpisodeVerdict::*;
    let mut s = with_accs(score(4, 5, None), &[3.0; 4]);
    s.capture_truncated = true;
    s.classifier_distance_mm = 900.0;
    s.layout_max_distance_mm = 800.0;
    assert_eq!(EpisodeVerdict::conditions(&s), [PointsStepTruncated, PointsStepShort, BeyondLayoutReach]);
    assert_eq!(EpisodeVerdict::of(&s), PointsStepTruncated);
    for c in EpisodeVerdict::conditions(&s) {
        assert!(c.note(&s).is_some(), "{c:?} has no sentence");
    }
    assert_eq!(serde_json::to_value(BeyondLayoutReach).unwrap(), "beyond_layout_reach");
    assert_eq!(serde_json::to_value(PointsStepTruncated).unwrap(), "points_step_truncated");
    assert_eq!(serde_json::to_value(AccuracyOverThreshold).unwrap(), "accuracy_over_threshold");
}

/// Two targets 50 mm apart along the depth axis of a table tilted 60 deg (line of sight 600 mm, perpendicular 300 mm) are about 2.4 deg apart as seen, under the 4.76 deg the classifier needs: flagged. Head-on at 300 mm they are about 9.5 deg apart: not flagged. A head-on distance rule (reach 600 mm for 50 mm) is silent on the tilt.
#[test]
fn a_tilted_layout_beyond_its_angular_reach_is_flagged() {
    use crate::validation::engine::{layout_min_angle_deg, layout_needed_angle_deg};
    use crate::validation::tests::tilted;
    let targets: Vec<ValidationTargetMm> = [(0.0, -25.0), (0.0, 25.0)]
        .iter()
        .map(|&(x, y)| ValidationTargetMm { x_mm: x, y_mm: y, label: String::new() })
        .collect();
    let judged = |tilt_deg: f64, los_mm: f64| {
        let samples: Vec<_> = (0..10).map(|i| tilted(f64::from(i) * 0.005, (0.0, 0.0), tilt_deg, los_mm, (0.0, 0.0))).collect();
        let mut s = score(2, 2, Some(10.0));
        s.classifier_distance_mm = samples[0].distance_mm;
        s.layout_max_distance_mm = crate::surface::max_viewing_distance_mm(50.0);
        s.layout_min_angle_deg = layout_min_angle_deg(&samples, &targets);
        s.layout_needed_angle_deg = Some(layout_needed_angle_deg(&crate::validation::i2mc::I2mcConfig::default()));
        s
    };
    let tilt = judged(60.0, 600.0);
    assert!((tilt.classifier_distance_mm - 300.0).abs() < 1e-9);
    let min = tilt.layout_min_angle_deg.unwrap();
    assert!((2.3..2.5).contains(&min), "{min}");
    assert_eq!(EpisodeVerdict::of(&tilt), EpisodeVerdict::BeyondLayoutReach);
    let text = EpisodeVerdict::BeyondLayoutReach.note(&tilt).unwrap();
    assert!(text.contains("2.4 deg") && text.contains("4.8 deg"), "{text}");

    let head_on = judged(0.0, 300.0);
    assert!(head_on.layout_min_angle_deg.unwrap() > 9.0);
    assert_eq!(EpisodeVerdict::of(&head_on), EpisodeVerdict::AllMatched);

    // Positive control: without the angles (the distance rule) the tilt passes.
    let mut old = tilt;
    old.layout_min_angle_deg = None;
    old.layout_needed_angle_deg = None;
    assert_eq!(EpisodeVerdict::of(&old), EpisodeVerdict::AllMatched);
}

/// A score without angles: its reach is judged by the distance rule, and its artefact text still reads.
#[test]
fn a_5_7_score_without_angles_keeps_the_distance_rule() {
    let mut s = score(5, 5, Some(10.0));
    s.classifier_distance_mm = 900.0;
    s.layout_max_distance_mm = 800.0;
    let mut json = serde_json::to_value(&s).unwrap();
    let obj = json.as_object_mut().unwrap();
    obj.remove("layout_min_angle_deg");
    obj.remove("layout_needed_angle_deg");
    let read: DeviceScore = serde_json::from_value(json).unwrap();
    assert_eq!((read.layout_min_angle_deg, read.layout_needed_angle_deg), (None, None));
    assert_eq!(EpisodeVerdict::of(&read), EpisodeVerdict::BeyondLayoutReach);
    assert!(EpisodeVerdict::BeyondLayoutReach.note(&read).unwrap().contains("90 cm"));
    // With angles that clear the need, the distance no longer decides.
    s.layout_min_angle_deg = Some(6.0);
    s.layout_needed_angle_deg = Some(4.76);
    assert_eq!(EpisodeVerdict::of(&s), EpisodeVerdict::AllMatched);
}

const ALL: [EpisodeVerdict; 7] = {
    use EpisodeVerdict::*;
    [NoneMatched, PointsStepTruncated, PointsStepShort, BeyondLayoutReach, SomeUnmatched, AccuracyOverThreshold, AllMatched]
};

/// Fails to compile on a new variant, so `ALL` cannot miss one.
const fn listed(v: EpisodeVerdict) -> usize {
    use EpisodeVerdict::*;
    match v {
        NoneMatched => 0,
        PointsStepTruncated => 1,
        PointsStepShort => 2,
        BeyondLayoutReach => 3,
        SomeUnmatched => 4,
        AccuracyOverThreshold => 5,
        AllMatched => 6,
    }
}

/// Chance and merged matches are not per-target evidence; the other four keep theirs.
#[test]
fn episode_verdict_matches_trusted_table() {
    use EpisodeVerdict::*;
    for (k, v) in ALL.into_iter().enumerate() {
        assert_eq!(listed(v), k);
        let want = !matches!(v, PointsStepTruncated | PointsStepShort | BeyondLayoutReach);
        assert_eq!(v.matches_trusted(), want, "{v:?}");
    }
}

/// `matches_trusted` reads the worst condition only, so it equals trust over every condition only
/// while each untrusted variant is declared before each trusted one. `NoneMatched` (trusted,
/// declared first) is exempt: `conditions` returns it alone.
#[test]
fn episode_verdict_untrusted_declared_before_trusted() {
    use EpisodeVerdict::*;
    for a in ALL.into_iter().filter(|&v| v != NoneMatched) {
        for b in ALL.into_iter().filter(|&v| v != NoneMatched) {
            if !a.matches_trusted() && b.matches_trusted() {
                assert!(a < b, "untrusted {a:?} declared after trusted {b:?}");
            }
        }
    }
    assert_eq!(EpisodeVerdict::conditions(&score(0, 5, Some(10.0))), [NoneMatched], "no match hides every other condition");
}

/// Usable means trusted matches that measured an accuracy; trust holds over every condition,
/// whatever their order.
#[test]
fn episode_verdict_usable_is_trusted_and_measured() {
    use EpisodeVerdict::*;
    let far = {
        let mut s = with_accs(score(5, 5, Some(10.0)), &[0.5, 0.6, 0.7, 0.8, 0.9]);
        s.classifier_distance_mm = 900.0;
        s.layout_max_distance_mm = 800.0;
        s
    };
    let over = with_accs(score(5, 5, Some(10.0)), &[2.0, 2.1, 2.2, 2.3, 2.4]);
    let no_acc = with_accs(score(5, 5, Some(10.0)), &[f64::NAN; 5]);
    let pre_5_7 = {
        let mut s = no_acc.clone();
        s.accuracy_threshold_deg = None;
        s
    };
    let merged_partial = {
        let mut s = score(3, 5, Some(10.0));
        s.layout_min_angle_deg = Some(3.0);
        s.layout_needed_angle_deg = Some(4.76);
        s
    };
    let cases = [
        (&far, BeyondLayoutReach, false),
        (&over, AccuracyOverThreshold, true),
        (&no_acc, AccuracyOverThreshold, false),
        (&pre_5_7, AllMatched, false),
        (&merged_partial, BeyondLayoutReach, false),
        (&score(4, 5, Some(10.0)), SomeUnmatched, true),
        (&score(5, 5, Some(10.0)), AllMatched, true),
        (&score(0, 5, Some(10.0)), NoneMatched, false),
        (&score(5, 5, Some(1.0)), PointsStepShort, false),
    ];
    for (s, verdict, usable) in cases {
        assert_eq!(EpisodeVerdict::of(s), verdict);
        assert_eq!(EpisodeVerdict::usable(s), usable, "{verdict:?}");
        assert_eq!(
            EpisodeVerdict::of(s).matches_trusted(),
            EpisodeVerdict::conditions(s).iter().all(|c| c.matches_trusted()),
            "{verdict:?}"
        );
    }
    assert_eq!(EpisodeVerdict::conditions(&merged_partial), [BeyondLayoutReach]);
}

/// The ui-review mock's table, as core would write it.
fn verdict_rules() -> serde_json::Value {
    let map: serde_json::Map<_, _> = ALL
        .into_iter()
        .map(|v| {
            let name = serde_json::to_value(v).unwrap().as_str().unwrap().to_owned();
            (name, serde_json::json!({ "matches_trusted": v.matches_trusted() }))
        })
        .collect();
    serde_json::Value::Object(map)
}

/// `Ok` when `text` parses to core's table; else the expected JSON to paste.
fn check_verdict_rules(text: Option<&str>) -> Result<(), String> {
    let want = verdict_rules();
    let got = text.and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok());
    if got.as_ref() == Some(&want) {
        Ok(())
    } else {
        Err(format!(
            "tauri/ui-review/verdict-rules.json must read:\n{}",
            serde_json::to_string_pretty(&want).unwrap()
        ))
    }
}

/// The ui-review mock reads trust from a file core writes, never from a hand list.
#[test]
fn verdict_rules_file_is_cores() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tauri/ui-review/verdict-rules.json");
    let text = std::fs::read_to_string(&path).ok();
    if let Err(e) = check_verdict_rules(text.as_deref()) {
        panic!("{e}");
    }
    let text = text.unwrap();
    let lf = text.replace("\r\n", "\n");
    assert!(check_verdict_rules(Some(&lf)).is_ok());
    assert!(check_verdict_rules(Some(&lf.replace('\n', "\r\n"))).is_ok());
    // Negative controls: missing, one value flipped, an unknown verdict.
    assert!(check_verdict_rules(None).is_err());
    let mut flipped = verdict_rules();
    flipped["beyond_layout_reach"]["matches_trusted"] = serde_json::Value::Bool(true);
    assert!(check_verdict_rules(Some(&flipped.to_string())).is_err());
    let mut extra = verdict_rules();
    extra["lag_missing"] = serde_json::json!({ "matches_trusted": true });
    assert!(check_verdict_rules(Some(&extra.to_string())).is_err());
}

/// Chance or absent matches are no validation under `usable`, whatever the accuracies read;
/// a poor measured accuracy is one.
#[test]
fn episode_verdict_usable_excludes_chance_and_none() {
    let truncated = {
        let mut s = score(5, 5, Some(600.0));
        s.capture_truncated = true;
        s
    };
    for s in [score(0, 5, Some(10.0)), score(5, 5, Some(1.0)), truncated] {
        assert!(!EpisodeVerdict::usable(&s), "{:?}", EpisodeVerdict::of(&s));
    }
    let poor = with_accs(score(5, 5, Some(10.0)), &[2.0, 2.1, 2.2, 2.3, 2.4]);
    assert_eq!(EpisodeVerdict::of(&poor), EpisodeVerdict::AccuracyOverThreshold);
    assert!(EpisodeVerdict::usable(&poor));
}

/// `Ord` is the declaration order, worst least, and `conditions` lists in that order, so a
/// summary ranking verdicts by `Ord` ranks them as the operator is told.
#[test]
fn episode_verdict_order_is_worst_first() {
    use EpisodeVerdict::*;
    let declared = [
        NoneMatched,
        PointsStepTruncated,
        PointsStepShort,
        BeyondLayoutReach,
        SomeUnmatched,
        AccuracyOverThreshold,
        AllMatched,
    ];
    assert!(declared.windows(2).all(|w| w[0] < w[1]), "declaration order is worst first");
    let mut s = score(1, 3, Some(0.1));
    s.capture_truncated = true;
    s.layout_min_angle_deg = Some(1.0);
    s.layout_needed_angle_deg = Some(2.0);
    s.accuracy_threshold_deg = Some(0.1);
    let conditions = EpisodeVerdict::conditions(&s);
    assert_eq!(conditions, [PointsStepTruncated, PointsStepShort, BeyondLayoutReach]);
    assert!(conditions.windows(2).all(|w| w[0] < w[1]), "conditions are sorted by Ord");
    assert_eq!(conditions.iter().min(), Some(&EpisodeVerdict::of(&s)), "the verdict is the least");
    // Trusted: both per-target conditions, in order.
    let mut s = with_accs(score(2, 3, Some(10.0)), &[1.0, 1.0]);
    s.accuracy_threshold_deg = Some(0.1);
    let conditions = EpisodeVerdict::conditions(&s);
    assert_eq!(conditions, [SomeUnmatched, AccuracyOverThreshold]);
    assert!(conditions.windows(2).all(|w| w[0] < w[1]), "trusted conditions are sorted by Ord");
}

/// An untrusted condition's matches are chance: no per-target condition, so no remedy
/// (recalibrate, check the unmatched targets) rests on them.
#[test]
fn untrusted_conditions_hide_per_target_ones() {
    use EpisodeVerdict::*;
    let base = || {
        let mut s = with_accs(score(4, 5, Some(10.0)), &[3.0; 4]);
        s.accuracy_threshold_deg = Some(0.5);
        s
    };
    let trusted = base();
    assert_eq!(EpisodeVerdict::conditions(&trusted), [SomeUnmatched, AccuracyOverThreshold]);
    let mut truncated = base();
    truncated.capture_truncated = true;
    let mut short = with_accs(score(4, 5, Some(1.0)), &[3.0; 4]);
    short.accuracy_threshold_deg = Some(0.5);
    let mut far = base();
    far.classifier_distance_mm = 900.0;
    far.layout_max_distance_mm = 800.0;
    for (s, only) in [(&truncated, PointsStepTruncated), (&short, PointsStepShort), (&far, BeyondLayoutReach)] {
        assert_eq!(EpisodeVerdict::conditions(s), [only], "{only:?}");
        for n in EpisodeVerdict::notes(s) {
            assert!(!n.contains("ecalibrat") && !n.contains("unmatched targets"), "{only:?}: {n}");
        }
    }
}
