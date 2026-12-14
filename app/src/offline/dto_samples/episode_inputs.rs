//! The validation artefacts the catalogue writes. An unreadable one is always content the reader
//! rejects (torn JSON), never an I/O failure, so no sample carries OS text.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use gazedeck_core::recording_format::VALIDATION_DIR;

use super::test_recording::{artefact, journal, Kind};

fn put(dir: &Path, file: &str, text: &str) {
    std::fs::write(dir.join(VALIDATION_DIR).join(file), text).unwrap();
}

/// Episodes of `(device, kind)` in completion order, with their journal; every episode put a lag on live gaze.
fn episodes(dir: &Path, list: &[(u32, Kind)]) {
    episodes_timed(dir, list, true, &[]);
}

/// As [`episodes`]; `lagged` false: no nod measured a lag. `in_force`: the journal's leading `SceneLagInForce` rows.
fn episodes_timed(dir: &Path, list: &[(u32, Kind)], lagged: bool, in_force: &[(u32, f64, Option<&str>)]) {
    let mut ids = Vec::new();
    for (n, (device, kind)) in list.iter().enumerate() {
        let id = format!("ep-{}", n + 1);
        let at = format!("2026-10-0{}T12:00:00+00:00", n + 1);
        put(dir, &format!("{id}.json"), &artefact(&id, *device, &at, *kind));
        ids.push((id, *device));
    }
    let named: Vec<(&str, u32)> = ids.iter().map(|(i, d)| (i.as_str(), *d)).collect();
    let all: Vec<&str> = if lagged { ids.iter().map(|(i, _)| i.as_str()).collect() } else { Vec::new() };
    journal(dir, in_force, &named, &all);
}

/// A validation folder of `(device, kind)` episodes, oldest first.
pub(super) fn episodes_in(dir: &Path, list: &[(u32, Kind)]) {
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    episodes(dir, list);
}

/// The validation folder of analysis case `i`; odd cases have none.
pub(super) fn validation(dir: &Path, i: usize) {
    if !i.is_multiple_of(2) && i != 3 {
        return;
    }
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    match i {
        // Its only artefact is torn.
        3 => put(dir, "4b1e09aa.json", "{"),
        2 | 12 => episodes(dir, &[(1, Kind::Pass), (1, Kind::Rushed)]),
        4 => {
            episodes(dir, &[(1, Kind::Pass), (1, Kind::Pass)]);
            put(dir, "v3.json", "x");
        }
        // Both devices validated, no nod measured a lag: gaze mapped without one, so timing alone sets check.
        8 => episodes_timed(dir, &[(1, Kind::Pass), (2, Kind::Pass)], false, &[(1, 0.0, None)]),
        // Only lag carried from an earlier recording on the connection.
        14 => episodes_timed(dir, &[(1, Kind::Pass), (1, Kind::Pass)], false, &[(1, 34.8, Some("earlier"))]),
        10 => episodes(dir, &[(1, Kind::Old), (1, Kind::Old)]),
        _ if i.is_multiple_of(4) => episodes(dir, &[(1, Kind::Pass), (2, Kind::Pass)]),
        _ => episodes(dir, &[(1, Kind::Pass), (1, Kind::Pass)]),
    }
}

/// One of each verdict, oldest first.
pub(super) fn every_kind(dir: &Path) {
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    episodes(dir, &[(1, Kind::Pass), (1, Kind::Fail), (1, Kind::BeyondReach), (1, Kind::Old), (1, Kind::Rushed)]);
}

/// One target's score: `acc` and per-axis angles as given (`None` axes write null), `mm` the
/// residual offset.
fn target(label: &str, acc: Option<f64>, axes: Option<[f64; 2]>, mm: Option<[f64; 2]>, matched: bool) -> Value {
    let m = |v: f64| if matched { json!(v) } else { Value::Null };
    json!({
        "label": label,
        "acc_x_deg": axes.map(|a| a[0]), "acc_y_deg": axes.map(|a| a[1]),
        "acc_deg": if matched { json!(acc) } else { Value::Null },
        "rms_x_deg": m(0.08), "rms_y_deg": m(0.09), "rms_deg": m(0.12),
        "std_x_deg": m(0.15), "std_y_deg": m(0.17), "std_deg": m(0.23),
        "data_loss_pct": m(1.5), "matched_fixation": matched,
        // sqrt, not hypot: sqrt is correctly rounded everywhere, hypot's last bit is the
        // libm's (15.6, -11.7: MSVC 19.499999999999996 as sqrt, glibc 19.5), and the golden
        // file must hold on every OS.
        "match_distance_mm": mm.map(|v| (v[0] * v[0] + v[1] * v[1]).sqrt()), "fixation_duration_ms": m(640.0),
        "offset_x_mm": mm.map(|v| v[0]), "offset_y_mm": mm.map(|v| v[1]),
    })
}

/// A device score around `targets`; the reader re-derives the median.
fn device(label: &str, device_id: u32, good: bool, targets: Vec<Value>, threshold: f64) -> Value {
    json!({
        "device_id": device_id, "device_label": label, "targets": targets,
        "overall_data_loss_pct": if good { 2.4 } else { 29.8 }, "loss_tracker_pct": if good { 1.1 } else { 2.0 },
        "loss_freshness_pct": if good { 0.9 } else { 5.3 }, "loss_registration_pct": if good { 0.4 } else { 2.5 },
        "loss_missing_pct": if good { 0.0 } else { 20.0 }, "loss_of_received_pct": if good { 2.4 } else { 12.25 },
        "n_samples": 4000, "n_expected_samples": if good { 4000 } else { 5000 }, "gaze_rate_hz": 200.0, "classifier_rate_hz": 200.0, "n_fixations": 14, "n_eligible_fixations": 9, "dist_lim_mm": 38.0,
        "classifier_distance_mm": 640.0, "layout_max_distance_mm": 2100.0, "layout_min_angle_deg": 9.4,
        "layout_needed_angle_deg": 4.76, "classifier_distance_measured": true, "accuracy_threshold_deg": threshold,
        "global_shift_applied": false, "capture_truncated": false,
        "lag": {
            "status": if good { "good" } else { "imprecise" }, "lag_ms": if good { -22.0 } else { -40.0 },
            "ci_low_ms": if good { -28.0 } else { -90.0 }, "ci_high_ms": if good { -16.0 } else { 10.0 },
            "vor_gain": if good { 0.96 } else { 0.81 }, "windows": if good { 9 } else { 3 },
            "rejected": if good { 2 } else { 11 }, "head_motion_deg": if good { 31.0 } else { 7.0 },
        },
        "nod_boundary": "marked", "points_window": [1793000000.0, 1793000014.0], "nod_window": [1793000014.0, 1793000024.0],
    })
}

/// The monitor's five targets, scored well or with one missed (`good == false`).
fn monitor_targets(good: bool) -> Vec<Value> {
    ["C", "TL", "TR", "BR", "BL"]
        .iter()
        .enumerate()
        .map(|(k, label)| {
            let miss = !good && k == 3;
            let kf = k as f64;
            let acc = if good { 0.4 + kf * 0.12 } else { 0.9 + kf * 0.35 };
            let mut t = target(label, Some(acc), Some([acc * 0.7, acc * 0.6]), Some([acc * 8.0, -acc * 6.0]), !miss);
            if !miss {
                t["data_loss_pct"] = json!(1.2 + kf);
                t["fixation_duration_ms"] = json!(820.0 - kf * 40.0);
                t["match_distance_mm"] = json!(acc * 11.0);
                t["rms_deg"] = json!(0.12);
            }
            t
        })
        .collect()
}

/// One episode file: the score and the given keys (`verdict`, `conditions`; either may be absent).
fn file(dir: &Path, id: &str, device_id: u32, at: &str, score: Value, keys: Value) {
    let n = score["targets"].as_array().unwrap().len();
    let mut a = json!({
        "episode_id": id, "device_id": device_id, "completed_at": at, "target_count": n,
        "config": gazedeck_core::validation::ValidationConfig::default(), "device": score,
    });
    a.as_object_mut().unwrap().extend(keys.as_object().unwrap().clone());
    put(dir, &format!("{id}.json"), &a.to_string());
}

/// One current episode file: `(episode id, device id, completed_at, device score, verdict, conditions)`.
fn episode_file(dir: &Path, id: &str, device_id: u32, at: &str, score: Value, verdict: &str, conditions: &[&str]) {
    file(dir, id, device_id, at, score, json!({"verdict": verdict, "conditions": conditions}));
}

/// `v` with the keys of `edits` set (null clears an optional key).
fn with(mut v: Value, edits: Value) -> Value {
    v.as_object_mut().unwrap().extend(edits.as_object().unwrap().clone());
    v
}

/// The Neon's good score on the monitor, its 1.5 deg threshold recorded.
fn good() -> Value {
    device("Neon A", 1, true, monitor_targets(true), 1.5)
}

/// `ep_recorded`: the Neon passes, a G3 sits over its own 0.5 deg threshold, the Neon misses one.
pub(super) fn recorded(dir: &Path) {
    recorded_and(dir, vec![]);
}

/// `ep_recorded`'s three episodes plus `extra` Neon episodes `(id, completed_at, score, keys)`.
fn recorded_and(dir: &Path, extra: Vec<(&str, &str, Value, Value)>) {
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    episode_file(dir, "ep-1", 1, "2026-10-12T10:12:40+02:00", good(), "all_matched", &[]);
    episode_file(dir, "ep-g3", 2, "2026-10-12T10:30:15+02:00", device("G3 lab", 2, true, monitor_targets(true), 0.5), "accuracy_over_threshold", &["accuracy_over_threshold"]);
    episode_file(dir, "ep-2", 1, "2026-10-12T10:41:05+02:00", device("Neon A", 1, false, monitor_targets(false), 1.5), "some_unmatched", &["some_unmatched"]);
    let mut ids = vec![("2026-10-12T10:12:40+02:00", ("ep-1", 1)), ("2026-10-12T10:30:15+02:00", ("ep-g3", 2)), ("2026-10-12T10:41:05+02:00", ("ep-2", 1))];
    for (id, at, score, keys) in extra {
        file(dir, id, 1, at, score, keys);
        ids.push((at, (id, 1)));
    }
    // The journal completes in `completed_at` order (one offset per list but the tilted case, which is later anyway).
    ids.sort_by_key(|&(at, _)| at);
    let ids: Vec<(&str, u32)> = ids.into_iter().map(|(_, e)| e).collect();
    journal(dir, &[], &ids, &["ep-1", "ep-g3"]);
}

/// The recorded list as each episode-detail test reads it: `ep_recorded` plus one more episode,
/// in the session folder `case(key)` returns.
pub(super) fn variants(case: &mut dyn FnMut(&str) -> PathBuf) {
    let current = |verdict: &str| json!({"verdict": verdict, "conditions": [verdict]});
    let too_close = json!({"layout_min_angle_deg": 2.4, "layout_needed_angle_deg": 4.76});
    // An episode with no verdict before the list; after it a rushed one written as all matched.
    let short = with(good(), json!({"points_window": [1_793_000_000.0, 1_793_000_001.2]}));
    recorded_and(&case("ep_verdicts_recorded"), vec![
        ("ep-0", "2026-10-12T09:58:00+02:00", device("Neon A", 1, false, monitor_targets(false), 1.5), json!({})),
        ("ep-3", "2026-10-12T11:02:10+02:00", short, json!({"verdict": "all_matched"})),
    ]);
    // An episode 260 cm away: no threshold, no layout angles, written all matched.
    let far = with(good(), json!({"classifier_distance_mm": 2600.0, "accuracy_threshold_deg": null, "layout_min_angle_deg": null, "layout_needed_angle_deg": null}));
    recorded_and(&case("ep_beyond_reach_old"), vec![("ep-3", "2026-10-12T11:02:10+02:00", far, json!({"verdict": "all_matched"}))]);
    // An episode with no threshold: 0.8 and 2.4 deg on its first two targets.
    let mut old = with(good(), json!({"accuracy_threshold_deg": null}));
    old["targets"][0]["acc_deg"] = json!(0.8);
    old["targets"][1]["acc_deg"] = json!(2.4);
    recorded_and(&case("ep_no_threshold"), vec![("ep-5", "2026-10-12T11:02:10+02:00", old, json!({"verdict": "all_matched"}))]);
    // An episode on a tilted surface at 30 cm.
    let tilted = with(with(good(), json!({"classifier_distance_mm": 300.0})), too_close.clone());
    recorded_and(&case("ep_beyond_reach_tilted"), vec![("ep-4", "2026-11-06T18:30:00+01:00", tilted, current("beyond_layout_reach"))]);
    // Beyond reach with a miss and a median over a 1.0 deg threshold.
    let missed = with(device("Neon A", 1, false, monitor_targets(false), 1.0), too_close);
    let all = json!({"verdict": "beyond_layout_reach", "conditions": ["beyond_layout_reach", "some_unmatched", "accuracy_over_threshold"]});
    recorded_and(&case("ep_beyond_reach_missed"), vec![("ep-far", "2026-10-12T11:02:10+02:00", missed, all)]);
}

/// `ep_every_verdict`: one Neon episode per verdict, in the verdicts' order, each a score core
/// judges so.
pub(super) fn every_verdict(dir: &Path) {
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    let mut one_missed = good();
    one_missed["targets"][3] = target("BR", None, None, None, false);
    let unmatched: Vec<Value> = ["C", "TL", "TR", "BR", "BL"].iter().map(|l| target(l, None, None, None, false)).collect();
    let none = with(good(), json!({ "targets": unmatched }));
    let scores = [
        ("all_matched", good()),
        ("accuracy_over_threshold", device("Neon A", 1, true, monitor_targets(true), 0.5)),
        ("some_unmatched", one_missed),
        ("beyond_layout_reach", with(good(), json!({"layout_min_angle_deg": 2.4}))),
        ("points_step_short", with(good(), json!({"points_window": [1_793_000_000.0, 1_793_000_001.2]}))),
        ("points_step_truncated", with(good(), json!({"capture_truncated": true, "nod_window": null}))),
        ("none_matched", none),
    ];
    let mut ids = Vec::new();
    for (i, (verdict, score)) in scores.into_iter().enumerate() {
        let id = format!("ep-{}", i + 1);
        let conditions: &[&str] = if verdict == "all_matched" { &[] } else { &[verdict] };
        episode_file(dir, &id, 1, &format!("2026-10-12T1{i}:00:00+02:00"), score, verdict, conditions);
        ids.push(id);
    }
    let named: Vec<(&str, u32)> = ids.iter().map(|i| (i.as_str(), 1)).collect();
    journal(dir, &[], &named, &[]);
}

/// The nine-grid episode on a 600 x 340 mm wall, as the plot test draws it.
pub(super) fn plot_degrees(dir: &Path) {
    let t = vec![
        target("A", Some(0.05), Some([0.03, 0.04]), Some([-0.5, -0.4]), true),
        target("B", Some(1.4), Some([-0.84, 1.12]), Some([20.0, 15.0]), true),
        target("C", Some(2.0), Some([1.2, -1.6]), Some([-5.0, 8.0]), true),
        target("D", Some(6.0), Some([0.0, -6.0]), Some([3.0, 4.0]), true),
        target("E", None, None, None, false),
        target("F", Some(1.0), None, Some([2.0, 2.0]), true),
        target("G", None, None, Some([1.0, 1.0]), true),
        target("H", Some(1.4996), Some([1.0608, 1.0608]), Some([-6.0, -6.0]), true),
        target("I", Some(6.0), Some([-6.0, 0.0]), Some([5.0, 5.0]), true),
    ];
    plot(dir, "ep-deg", "2026-10-12T11:20:00+02:00", t);
}

/// The monitor's layout with TL at 6 deg pointing straight down at BL, J matched with no axes, TR over threshold with zero axes.
pub(super) fn plot_cap(dir: &Path) {
    let t = vec![
        target("C", Some(0.6), Some([0.36, 0.48]), Some([3.0, 4.0]), true),
        target("TL", Some(6.0), Some([0.0, 6.0]), Some([0.0, -40.0]), true),
        target("TR", Some(2.0), Some([0.0, 0.0]), Some([-4.0, 5.0]), true),
        target("J", Some(0.9), None, Some([4.0, 4.0]), true),
        target("BL", Some(0.7), Some([0.42, -0.56]), Some([3.0, -4.0]), true),
    ];
    plot(dir, "ep-cap", "2026-10-12T11:25:00+02:00", t);
}

/// P and Q close on the monitor, P at 6 deg pointing straight down at Q; N 1.7 deg warn, under the cap.
pub(super) fn plot_tight(dir: &Path, id: &str, at: &str) {
    let t = vec![
        target("P", Some(6.0), Some([0.0, 6.0]), Some([0.0, -40.0]), true),
        target("Q", Some(0.7), Some([0.42, -0.56]), Some([3.0, -4.0]), true),
        target("N", Some(1.7), Some([1.02, -1.36]), Some([-4.0, 5.0]), true),
    ];
    plot(dir, id, at, t);
}

fn plot(dir: &Path, id: &str, at: &str, targets: Vec<Value>) {
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    let all = targets.iter().all(|t| t["matched_fixation"] == json!(true));
    let (verdict, conditions): (&str, &[&str]) = if all { ("all_matched", &[]) } else { ("some_unmatched", &["some_unmatched"]) };
    episode_file(dir, id, 1, at, device("Neon A", 1, true, targets, 1.5), verdict, conditions);
    journal(dir, &[], &[(id, 1)], &[id]);
}
