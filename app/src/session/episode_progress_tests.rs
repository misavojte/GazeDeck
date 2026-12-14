//! Episode progress ported from the GUI's tracker: every sequence test's expected trace is the TS tracker's output on the same ticks (33 ms apart), run-length coded `first-last:points|shakes/nods|hint`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gazedeck_core::live::SurfaceLiveState;
use gazedeck_core::surface::ValidationTargetMm;
use gazedeck_core::validation::{held_target, match_radius_mm, INFERRED_S_PER_TARGET};

use super::episodes::validation_config;
use super::{EpisodeTracker, NodHint};
use crate::orchestrator::DeviceLiveState;

fn t(label: &str, x_mm: f64, y_mm: f64) -> ValidationTargetMm {
    ValidationTargetMm { x_mm, y_mm, label: label.into() }
}

/// Five targets on a 200 x 200 mm surface; `C` is the middle (held while nodding).
fn targets() -> Vec<ValidationTargetMm> {
    vec![t("TL", 40.0, 40.0), t("TR", 160.0, 40.0), t("C", 100.0, 100.0), t("BL", 40.0, 160.0), t("BR", 160.0, 160.0)]
}

fn at(label: &str) -> (f64, f64) {
    let tg = targets().into_iter().find(|x| x.label == label).unwrap();
    (tg.x_mm, tg.y_mm)
}

fn tracker(targets: Vec<ValidationTargetMm>, surface_mm: (f64, f64), start: Instant) -> EpisodeTracker {
    EpisodeTracker::new("ep".into(), 1, 0, targets, surface_mm, validation_config().matching, start)
}

#[derive(Clone, Copy)]
struct Tick {
    gaze: Option<(f64, f64)>,
    rvec: Option<[f64; 3]>,
    valid: bool,
    dist: f64,
}

fn still(gaze: Option<(f64, f64)>) -> Tick {
    Tick { gaze, rvec: Some([0.0; 3]), valid: true, dist: 600.0 }
}

fn swing(gaze: (f64, f64), yaw_deg: f64, pitch_deg: f64) -> Tick {
    Tick { gaze: Some(gaze), rvec: Some([pitch_deg.to_radians(), yaw_deg.to_radians(), 0.0]), valid: true, dist: 600.0 }
}

fn lost(gaze: (f64, f64)) -> Tick {
    Tick { gaze: Some(gaze), rvec: None, valid: false, dist: 600.0 }
}

fn sin_deg(amp: f64, period_s: f64, i: usize) -> f64 {
    amp * (2.0 * std::f64::consts::PI * i as f64 * 0.033 / period_s).sin()
}

fn live(tk: Tick) -> DeviceLiveState {
    DeviceLiveState {
        gaze_surface: tk.gaze.map(|_| 0),
        gaze_mm: tk.gaze,
        surfaces: Arc::from(vec![SurfaceLiveState { distance_mm: tk.dist, pose_valid: tk.valid, rvec: tk.rvec, ..Default::default() }]),
        ..Default::default()
    }
}

fn hint_word(h: NodHint) -> &'static str {
    match h {
        NodHint::Slower => "slower",
        NodHint::Bigger => "bigger",
        NodHint::Smaller => "smaller",
        NodHint::Eyes => "eyes",
        NodHint::View => "view",
    }
}

/// The run-length trace of `ticks` through a fresh tracker, as the parity script prints it.
fn trace(nodding: bool, ticks: &[Tick]) -> String {
    let mut tr = tracker(targets(), (200.0, 200.0), Instant::now());
    if nodding {
        tr.set_nodding();
    }
    let per_tick: Vec<String> = ticks
        .iter()
        .enumerate()
        .map(|(i, tk)| {
            let now = i as f64 * 33.0;
            tr.push(now, &live(*tk));
            let p = tr.snapshot(now);
            format!("{}|{}/{}|{}", p.points_seen.join(","), p.shakes, p.nods, p.hint.map_or("-", hint_word))
        })
        .collect();
    let mut out = Vec::new();
    let mut s = 0;
    for i in 1..=per_tick.len() {
        if i == per_tick.len() || per_tick[i] != per_tick[s] {
            out.push(format!("{s}-{}:{}", i - 1, per_tick[s]));
            s = i;
        }
    }
    out.join(" ")
}

fn n(count: usize, f: impl Fn(usize) -> Tick) -> Vec<Tick> {
    (0..count).map(f).collect()
}

#[test]
fn point_ticks_after_dwell() {
    let ticks = [n(60, |_| still(Some((43.0, 42.0)))), n(60, |_| still(Some(at("TR"))))].concat();
    assert_eq!(trace(false, &ticks), "0-30:|0/0|- 31-91:TL|0/0|- 92-119:TL,TR|0/0|-");
}

#[test]
fn one_jump_tick_keeps_dwell() {
    let ticks = n(45, |i| still(Some(if i == 15 { at("BR") } else { at("TL") })));
    assert_eq!(trace(false, &ticks), "0-30:|0/0|- 31-44:TL|0/0|-");
}

#[test]
fn look_away_restarts_dwell() {
    let ticks = [n(20, |_| still(Some(at("TL")))), n(5, |_| still(Some((100.0, 180.0)))), n(40, |_| still(Some(at("TL"))))].concat();
    assert_eq!(trace(false, &ticks), "0-56:|0/0|- 57-64:TL|0/0|-");
}

#[test]
fn qualified_swings_count_shakes_and_nods() {
    let ticks = [n(121, |i| swing(at("C"), sin_deg(6.0, 0.8, i), 0.0)), n(120, |i| swing(at("C"), 0.0, sin_deg(6.0, 0.8, i)))].concat();
    assert_eq!(
        trace(true, &ticks),
        "0-33:|0/0|- 34-57:|1/0|- 58-82:|2/0|- 83-154:|3/0|- 155-178:|3/1|- 179-203:|3/2|- 204-240:|3/3|-"
    );
}

#[test]
fn counts_cap_at_per_direction() {
    let ticks = n(300, |i| swing(at("C"), sin_deg(6.0, 0.8, i), 0.0));
    assert_eq!(trace(true, &ticks), "0-33:|0/0|- 34-57:|1/0|- 58-82:|2/0|- 83-299:|3/0|-");
}

#[test]
fn translation_alone_counts_nothing() {
    let ticks = n(150, |i| Tick {
        gaze: Some(at("C")),
        rvec: Some([0.05, -0.02, 0.01]),
        valid: true,
        dist: 500.0 + 100.0 * (i as f64 * 0.2).sin(),
    });
    assert_eq!(trace(true, &ticks), "0-149:|0/0|-");
}

#[test]
fn hint_per_failed_swing_condition() {
    let ticks = [
        n(90, |i| swing(at("C"), sin_deg(6.0, 0.3, i), 0.0)),
        n(90, |i| swing(at("C"), sin_deg(2.5, 0.8, i), 0.0)),
        n(150, |i| swing(at("C"), sin_deg(20.0, 2.0, i), 0.0)),
    ]
    .concat();
    assert_eq!(
        trace(true, &ticks),
        "0-8:|0/0|- 9-69:|0/0|slower 70-71:|0/0|- 72-132:|0/0|slower 133-137:|0/0|- 138-198:|0/0|bigger 199-229:|0/0|- 230-329:|0/0|smaller"
    );
}

#[test]
fn pose_lost_past_grace_says_view() {
    let ticks = [n(10, |_| still(Some(at("C")))), n(30, |_| lost(at("C")))].concat();
    assert_eq!(trace(true, &ticks), "0-25:|0/0|- 26-39:|0/0|view");
}

#[test]
fn one_hint_held_two_seconds() {
    let ticks = [n(10, |_| still(Some(at("TL")))), n(90, |_| lost(at("C")))].concat();
    assert_eq!(trace(true, &ticks), "0-60:|0/0|eyes 61-99:|0/0|view");
}

/// Literals = the TS tracker's `matchRadiusMm` on the same targets: half the closest spacing; one target, 4.76 deg at the pose's distance, 600 mm without one.
#[test]
fn gaze_target_radius_is_matchers() {
    let cfg = validation_config().matching;
    let five = tracker(targets(), (200.0, 200.0), Instant::now());
    let one = tracker(vec![t("TL", 40.0, 40.0)], (200.0, 200.0), Instant::now());
    for (got, ts, core) in [
        (five.radius_mm(700.0), 42.42640687119285, match_radius_mm(&cfg, &targets(), 700.0)),
        (one.radius_mm(f64::NAN), 50.00000000000001, match_radius_mm(&cfg, &[t("TL", 40.0, 40.0)], f64::NAN)),
        (one.radius_mm(800.0), 66.66666666666667, match_radius_mm(&cfg, &[t("TL", 40.0, 40.0)], 800.0)),
    ] {
        assert!((got - ts).abs() < 1e-9, "{got} vs TS {ts}");
        assert_eq!(got.to_bits(), core.to_bits(), "the scorer's config, not a copy");
    }
    // Gaze 41 mm from TL ticks it, 43 mm does not.
    let mut tr = tracker(targets(), (200.0, 200.0), Instant::now());
    tr.push(0.0, &live(still(Some((81.0, 40.0)))));
    assert_eq!(tr.snapshot(0.0).gaze_target.as_deref(), Some("TL"));
    tr.push(33.0, &live(still(Some((83.0, 40.0)))));
    assert_eq!(tr.snapshot(33.0).gaze_target, None);
}

/// Normalised nearest the middle (TS `nodTargetLabel` picked "4"); nearest in mm would be "3".
#[test]
fn hold_target_is_scored_held_point() {
    let surface = (600.0, 100.0);
    let norm = [("1", 0.1, 0.1), ("2", 0.9, 0.1), ("3", 0.45, 0.6), ("4", 0.56, 0.42), ("5", 0.1, 0.9)];
    let targets: Vec<ValidationTargetMm> = norm.iter().map(|&(l, x, y)| t(l, x * surface.0, y * surface.1)).collect();
    let held = held_target(&targets, surface).map(|t| t.label.clone());
    let tr = tracker(targets, surface, Instant::now());
    assert_eq!(tr.snapshot(0.0).hold_target.as_deref(), Some("4"));
    assert_eq!(tr.snapshot(0.0).hold_target, held);
}

#[test]
fn nod_due_on_all_points_or_cap() {
    let cap_ms = 2.0 * INFERRED_S_PER_TARGET * 5.0 * 1000.0;
    let idle = tracker(targets(), (200.0, 200.0), Instant::now());
    assert!(!idle.snapshot(cap_ms - 1.0).nod_due);
    assert!(idle.snapshot(cap_ms).nod_due);

    let mut tr = tracker(targets(), (200.0, 200.0), Instant::now());
    let mut now = 0.0;
    for (k, label) in ["TL", "TR", "C", "BL", "BR"].into_iter().enumerate() {
        for _ in 0..35 {
            tr.push(now, &live(still(Some(at(label)))));
            now += 33.0;
        }
        let p = tr.snapshot(now);
        assert_eq!(p.points_seen.len(), k + 1, "{label}");
        assert_eq!(p.nod_due, k == 4, "due only once every point is ticked: {label}");
    }
    assert!(now < cap_ms);
    assert!(tr.snapshot(now).nod_due_in_s.abs() < 1e-12, "0 once due");
}

#[test]
fn nod_due_in_s_counts_down_to_cap() {
    let nine: Vec<ValidationTargetMm> = (0..9).map(|i| t(&i.to_string(), 20.0 + 70.0 * f64::from(i % 3), 20.0 + 70.0 * f64::from(i / 3))).collect();
    let start = Instant::now();
    let tr = tracker(nine, (200.0, 200.0), start);
    let cap_s = 2.0 * INFERRED_S_PER_TARGET * 9.0;
    let at_s = |s: f64| tr.snapshot(tr.ms_at(start + Duration::from_secs_f64(s)));
    assert!((at_s(0.0).nod_due_in_s - cap_s).abs() < 1e-9);
    assert!(!at_s(0.0).nod_due);
    assert!((at_s(10.0).nod_due_in_s - (cap_s - 10.0)).abs() < 1e-9);
    assert!(!at_s(10.0).nod_due);
    assert!(at_s(cap_s).nod_due_in_s.abs() < 1e-12);
    assert!(at_s(cap_s).nod_due);
}
