//! The catalogue: session folders written through core's recording writer, then edited into the
//! old-format and failure shapes the readers must judge. One case per profile relation, per
//! footer state, per validation outcome and per report age.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use gazedeck_app::config::StudyProfile;
use gazedeck_core::recording_format::{JOURNAL_FILE, MANIFEST_FILE};
use gazedeck_core::surface::{Surface, SurfaceSet, ValidationTarget};

use super::episode_inputs;
use super::report_inputs::{self as reports, result};
use super::test_recording::{self, edit_manifest, footer, Kind};

/// Every recording's `started_at`: a literal, never the host clock.
pub(crate) const STARTED_AT: &str = "2026-10-01T10:00:00+02:00";
/// Every closed recording's `stopped_at`: 12 min 30 s after [`STARTED_AT`].
pub(crate) const STOPPED_AT: &str = "2026-10-01T10:12:30+02:00";
/// The build every report names.
pub(super) const BUILD: &str = "7eb2a19c4f0e5d2b9a1c3e8f6d4b2a0918273645";
/// The version every report names, so a release bump does not stale the samples.
pub(super) const GAZEDECK_VERSION: &str = "0.1.0";
pub(super) const READING_ID: &str = "7f3c2a10-0000-4000-8000-000000000001";
pub(super) const PILOT_ID: &str = "7f3c2a10-0000-4000-8000-000000000002";
pub(super) const LAB2_ID: &str = "4c1e0000-0000-4000-8000-0000000000aa";
pub(super) const PILOT2025_ID: &str = "9a7b0000-0000-4000-8000-0000000000bb";
/// The written tree: `<root>/sessions` (recordings cases), `<root>/analysed` (analysis and detail cases).
pub(crate) struct Catalogue {
    pub(crate) root: PathBuf,
    pub(crate) profiles: Vec<StudyProfile>,
}

fn square(x: f32, y: f32, s: f32) -> Vec<nalgebra::Point2<f32>> {
    vec![
        nalgebra::Point2::new(x, y),
        nalgebra::Point2::new(x + s, y),
        nalgebra::Point2::new(x + s, y + s),
        nalgebra::Point2::new(x, y + s),
    ]
}

fn monitor() -> Surface {
    let t = |x: f64, y: f64, l: &str| ValidationTarget { x_norm: x, y_norm: y, label: l.into() };
    Surface {
        name: "Monitor".into(),
        width_mm: 520.0,
        height_mm: 290.0,
        tag_layouts: [(0, square(0.0, 0.0, 40.0)), (1, square(480.0, 0.0, 40.0)), (2, square(480.0, 250.0, 40.0)), (3, square(0.0, 250.0, 40.0))]
            .into_iter()
            .collect(),
        validation_targets: vec![t(0.5, 0.5, "C"), t(0.2, 0.25, "TL"), t(0.8, 0.25, "TR"), t(0.8, 0.75, "BR"), t(0.2, 0.75, "BL")],
        validation_accuracy_threshold_deg: None,
    }
}

fn paper() -> Surface {
    Surface {
        name: "Answer sheet".into(),
        width_mm: 297.0,
        height_mm: 210.0,
        tag_layouts: [(4, square(0.0, 0.0, 30.0)), (5, square(267.0, 0.0, 30.0)), (6, square(267.0, 180.0, 30.0))].into_iter().collect(),
        validation_targets: Vec::new(),
        validation_accuracy_threshold_deg: None,
    }
}

fn profile(id: &str, name: &str, surfaces: Vec<Surface>, port: u16) -> StudyProfile {
    let detection = gazedeck_core::vision::DetectionConfig {
        quad_decimate: 2.0,
        decode_sharpening: 0.25,
        nthreads: 4,
        max_pose_age_ms: 50,
        motion_budget_deg: 20.0,
    };
    StudyProfile {
        excluded: Vec::new(),
        id: id.into(),
        name: name.into(),
        surfaces: SurfaceSet::new(surfaces),
        detection_config: detection,
        bcast_host: "127.0.0.1".into(),
        bcast_port: port,
        record_evidence: true,
        validation_enabled: true,
        fixations: Default::default(),
        is_locked: true,
    }
}

fn reading() -> StudyProfile {
    profile(READING_ID, "Reading study 2026", vec![monitor(), paper()], 8765)
}

fn pilot() -> StudyProfile {
    profile(PILOT_ID, "Pilot, single monitor", vec![monitor()], 8766)
}

/// The profile block of a manifest naming `id` (none when `None`) as `name`.
fn named(id: Option<&str>, name: &str) -> Value {
    match id {
        Some(id) => json!({"id": id, "name": name, "validation_enabled": true}),
        None => json!({"name": name, "validation_enabled": true}),
    }
}

/// Record `p` with `devices` devices into `sessions/<key>`, with every identity a literal.
fn case(sessions: &Path, key: &str, p: &StudyProfile, devices: u32, edit: impl FnOnce(&mut Value)) -> PathBuf {
    let dir = test_recording::record(sessions, p, devices);
    let target = sessions.join(key);
    std::fs::rename(&dir, &target).unwrap();
    edit_manifest(&target, |m| {
        m["session_id"] = json!(format!("case-{key}"));
        m["started_at"] = json!(STARTED_AT);
        m["label"] = json!(key);
        for (i, d) in m["devices"].as_array_mut().unwrap().iter_mut().enumerate() {
            d["calibration"]["source"] = json!("device");
            d["device_id"] = json!(i + 1);
            d["label"] = json!(DEVICES[i]);
        }
        edit(m);
    });
    footer_names(&target);
    target
}

/// The labels of device ids 1 and 2 in every case.
pub(super) const DEVICES: [&str; 2] = ["Neon A", "G3 lab"];

/// Name the footer's devices as the manifest names them, as one recording writes both.
fn footer_names(dir: &Path) {
    let path = dir.join("footer.json");
    let Some(mut v) = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
        return;
    };
    // A literal, never the host clock: the listing's duration is stopped_at minus started_at.
    v["stopped_at"] = json!(STOPPED_AT);
    let Some(devices) = v.get_mut("devices").and_then(Value::as_array_mut) else {
        return;
    };
    for (i, d) in devices.iter_mut().enumerate() {
        d["device_id"] = json!(i + 1);
        d["label"] = json!(DEVICES[i]);
        // Overwritten: a writer stopped at once counts no gaze and no probe batch, which reads problem, and check in a dyad.
        d["q3_data_loss"] = test_recording::clean_loss();
        d["time_echo"] = test_recording::probe_answered();
    }
    std::fs::write(&path, v.to_string()).unwrap();
}

/// A manifest without tag layouts: its profile cannot be restored.
fn without_tag_layouts(m: &mut Value) {
    for d in m["devices"].as_array_mut().unwrap() {
        for s in d["surfaces"].as_array_mut().unwrap() {
            s.as_object_mut().unwrap().remove("tag_layouts");
        }
    }
}

fn lab2() -> Value {
    named(Some(LAB2_ID), "Reading, lab 2")
}

fn write_footer(dir: &Path, text: &str) {
    std::fs::write(dir.join("footer.json"), text).unwrap();
    footer_names(dir);
}

fn recordings(sessions: &Path, r: &StudyProfile, p: &StudyProfile) {
    case(sessions, "reading", r, 1, |_| {});
    case(sessions, "reading_two_devices", r, 2, |_| {});
    case(sessions, "pilot", p, 1, |_| {});
    // The only recording on datasheet camera values.
    case(sessions, "datasheet_g3", r, 1, |m| {
        m["devices"][0]["label"] = json!("G3 lab");
        m["devices"][0]["calibration"]["source"] = json!("spec_default");
    });
    case(sessions, "reading_case_only", r, 1, |m| m["profile"] = named(Some(&READING_ID.to_uppercase()), "Reading, upper case"));
    case(sessions, "lab2_restorable", r, 1, |m| m["profile"] = lab2());
    case(sessions, "lab2_named_like_pilot", r, 1, |m| m["profile"] = named(Some(LAB2_ID), &p.name));
    case(sessions, "lab2_no_tag_layouts", r, 1, |m| {
        m["profile"] = lab2();
        without_tag_layouts(m);
    });
    case(sessions, "pilot2025_no_tag_layouts", r, 1, |m| {
        m["profile"] = named(Some(PILOT2025_ID), "Pilot 2025");
        without_tag_layouts(m);
    });
    // The manifest names no profile id.
    case(sessions, "old_pilot_no_id", r, 1, |m| m["profile"] = named(None, "Old pilot"));
    let incomplete = footer(&[test_recording::device_integrity(false, 3, 2)], false).to_string();
    let dir = case(sessions, "lab2_incomplete", r, 1, |m| m["profile"] = lab2());
    write_footer(&dir, &incomplete);
    let dir = case(sessions, "lab2_unclosed", r, 1, |m| m["profile"] = lab2());
    std::fs::remove_file(dir.join("footer.json")).unwrap();
    let dir = case(sessions, "integrity_unknown", r, 1, |_| {});
    write_footer(&dir, r#"{"event":"session_stopped"}"#);
    let dir = case(sessions, "integrity_incomplete", r, 1, |_| {});
    write_footer(&dir, &incomplete);
    let dir = case(sessions, "torn_footer", r, 1, |_| {});
    write_footer(&dir, r#"{"devices": ["#);
    let dir = case(sessions, "unclosed", r, 1, |_| {});
    std::fs::remove_file(dir.join("footer.json")).unwrap();
    // A format this build refuses: no export again.
    case(sessions, "export_old_format", r, 1, |m| {
        m["schema_version"] = json!("5.3");
        m["software"]["version"] = json!("0.5.3");
        m["software"]["build_commit"] = json!("abc1234");
    });
    battery(sessions, r);
}

/// Last battery readings: closed (Neon A at 4 % read 25 s before stop, G3 lab none), not closed (one reading), not closed with the journal cut before its first block, and a journal that does not parse.
fn battery(sessions: &Path, r: &StudyProfile) {
    let dir = case(sessions, "battery_closed", r, 2, |_| {});
    battery_journal(&dir, &[json!({"device_id": 1, "level_pct": 4, "charging": null, "age_s": 5})], 20.0);
    let dir = case(sessions, "battery_unclosed", r, 1, |_| {});
    std::fs::remove_file(dir.join("footer.json")).unwrap();
    battery_journal(&dir, &[json!({"device_id": 1, "level_pct": 37, "charging": true, "age_s": 0})], 60.0);
    let dir = case(sessions, "battery_lost", r, 1, |_| {});
    std::fs::remove_file(dir.join("footer.json")).unwrap();
    battery_journal(&dir, &[json!({"device_id": 1, "level_pct": 50, "charging": null, "age_s": 0})], 60.0);
    let path = dir.join(JOURNAL_FILE);
    let header = std::fs::read(&path).unwrap()[..6].to_vec();
    std::fs::write(&path, header).unwrap();
    let dir = case(sessions, "battery_unreadable", r, 1, |_| {});
    let row = json!({"seq": 1, "wall_ts": 1.0, "type": "BatteryReading", "device_id": 1, "level_pct": 50, "charging": null, "age_s": 0});
    std::fs::write(dir.join(JOURNAL_FILE), zstd::encode_all(format!("not json\n{row}\n").as_bytes(), 3).unwrap()).unwrap();
}

/// Replace the journal with `BatteryReading` rows written `before_stop` s before [`STOPPED_AT`].
fn battery_journal(dir: &Path, readings: &[Value], before_stop: f64) {
    #[allow(clippy::cast_precision_loss)]
    let stop = chrono::DateTime::parse_from_rfc3339(STOPPED_AT).unwrap().timestamp() as f64;
    let rows: Vec<Value> = readings
        .iter()
        .enumerate()
        .map(|(seq, r)| {
            let mut row = r.clone();
            row["type"] = json!("BatteryReading");
            row["seq"] = json!(seq);
            row["wall_ts"] = json!(stop - before_stop);
            row
        })
        .collect();
    test_recording::write_zst(&dir.join(JOURNAL_FILE), &rows);
}

/// Analysis case `p01`..`p14`: which reports and validation it carries follows the
/// formulas the hand-written fixtures used, so the Sessions screens keep their rows.
fn analysis(analysed: &Path, r: &StudyProfile) {
    for i in 1..=14usize {
        let dir = case(analysed, &format!("p{i:02}"), r, if i % 4 == 0 { 2 } else { 1 }, |_| {});
        if i % 3 != 0 {
            reports::analysis_fixations(&dir, i);
            if i != 7 {
                reports::analysis_delivery(&dir, i);
            }
        }
        episode_inputs::validation(&dir, i);
    }
    let dir = case(analysed, "computed", r, 1, |_| {});
    reports::fixation_report(
        &dir,
        vec![result("Neon A", "Session", reports::session_durations(1120), Some(1004)), result("Neon A", "Validation 1", vec![200.0; 354], Some(331))],
        |_| {},
    );
    reports::delivery_report(&dir, 52000, |_| {});
    let dir = case(analysed, "validation_every_kind", r, 1, |_| {});
    episode_inputs::every_kind(&dir);
    // Validated as p06, but 30% of its gaze is tracker invalid, 20% without a usable surface pose.
    let dir = case(analysed, "gaze_lossy", r, 1, |_| {});
    episode_inputs::validation(&dir, 6);
    let path = dir.join("footer.json");
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    v["devices"][0]["q3_data_loss"] = test_recording::loss_block(1000, 300, 200, 0);
    std::fs::write(&path, v.to_string()).unwrap();
}

/// Detail cases: delivery reports (`dl_`) and validation episodes (`ep_`).
fn details(analysed: &Path, r: &StudyProfile) {
    let dl = |key: &str, edit: fn(&mut Value)| {
        let dir = case(analysed, key, r, 1, |_| {});
        reports::delivery_report(&dir, 0, edit);
    };
    dl("dl_current", |_| {});
    dl("dl_old_pose", reports::old_pose);
    dl("dl_old_pose_no_means", |v| {
        reports::old_pose(v);
        reports::drop_means(v);
    });
    dl("dl_no_provenance", reports::without_provenance);

    let wall_grid = [("A", 0.1, 0.1), ("D", 0.5, 0.1), ("B", 0.9, 0.1), ("I", 0.1, 0.5), ("C", 0.5, 0.5), ("E", 0.9, 0.5), ("F", 0.1, 0.9), ("G", 0.5, 0.9), ("H", 0.9, 0.9)];
    let dir = case(analysed, "ep_recorded", r, 2, |_| {});
    episode_inputs::recorded(&dir);
    let dir = case(analysed, "ep_plot_degrees", r, 1, |m| {
        let d = &mut m["devices"][0];
        d["surfaces"][0]["name"] = json!("Wall");
        d["surfaces"][0]["width_mm"] = json!(600.0);
        d["surfaces"][0]["height_mm"] = json!(340.0);
        d["validation_targets_norm"] = Value::Array(wall_grid.iter().map(|(l, x, y)| json!({"label": l, "x_norm": x, "y_norm": y})).collect());
    });
    episode_inputs::plot_degrees(&dir);
    let dir = case(analysed, "ep_plot_cap", r, 1, |m| {
        let targets = m["devices"][0]["validation_targets_norm"].as_array_mut().unwrap();
        targets[3]["label"] = json!("J");
    });
    episode_inputs::plot_cap(&dir);
    let dir = case(analysed, "ep_plot_tight", r, 1, |m| {
        let at = |l: &str, x: f64, y: f64| json!({"label": l, "x_norm": x, "y_norm": y});
        m["devices"][0]["validation_targets_norm"] = json!([at("P", 0.3, 0.4), at("Q", 0.3, 0.4 + 25.0 / 290.0), at("N", 0.7, 0.4)]);
    });
    episode_inputs::plot_tight(&dir, "ep-tight", "2026-10-12T11:30:00+02:00");
    // 2 mm: accepted by `Surface::validate`, far under the full-size glyph spacing.
    let dir = case(analysed, "ep_plot_crowded", r, 1, |m| {
        let at = |l: &str, x: f64, y: f64| json!({"label": l, "x_norm": x, "y_norm": y});
        m["devices"][0]["validation_targets_norm"] = json!([at("P", 0.3, 0.4), at("Q", 0.3, 0.4 + 2.0 / 290.0), at("N", 0.7, 0.4)]);
    });
    episode_inputs::plot_tight(&dir, "ep-crowded", "2026-10-12T11:35:00+02:00");
    episode_inputs::variants(&mut |key| case(analysed, key, r, 2, |_| {}));
    episode_inputs::every_verdict(&case(analysed, "ep_every_verdict", r, 1, |_| {}));
}

/// Recordings as `end_session` closes them, Neon A and G3 lab, read by the saved summary (`vs_`).
fn closed(analysed: &Path, r: &StudyProfile) {
    use Kind::{Fail, Pass, Rushed};
    let vs = |key: &str, list: &[(u32, Kind)]| {
        let dir = case(analysed, &format!("vs_{key}"), r, 2, |_| {});
        episode_inputs::episodes_in(&dir, list);
        dir
    };
    vs("rushed_beside_pass", &[(1, Pass), (2, Pass), (1, Rushed)]);
    vs("all_pass", &[(1, Pass), (2, Pass)]);
    vs("none_matched_beside_unvalidated", &[(1, Fail)]);
    // Its validation files are fine, but their targets cannot be drawn.
    let torn = vs("manifest_torn", &[(1, Pass), (2, Pass)]);
    std::fs::write(torn.join(MANIFEST_FILE), "{").unwrap();
}

/// Write the whole catalogue under `root`: its two profiles come back for the caller to save.
pub(crate) fn write(root: &Path) -> Catalogue {
    let (sessions, analysed) = (root.join("sessions"), root.join("analysed"));
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::create_dir_all(&analysed).unwrap();
    let (r, p) = (reading(), pilot());
    recordings(&sessions, &r, &p);
    analysis(&analysed, &r);
    details(&analysed, &r);
    closed(&analysed, &r);
    Catalogue { root: root.to_path_buf(), profiles: vec![r, p] }
}
