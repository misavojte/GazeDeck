//! The fixation and delivery report files the catalogue writes: bodies from core's golden
//! fixtures, headers with fixed literals, so no build or host value reaches a sample.

use std::path::Path;

use serde_json::{json, Value};

use gazedeck_analysis::delivery::{Definitions, DELIVERY_REPORT, DELIVERY_SCHEMA_VERSION};
use gazedeck_analysis::fixations::report::REPORT_SCHEMA_VERSION;
use gazedeck_analysis::fixations::OfflineFixationConfig;
use gazedeck_analysis::provenance::{DELIVERY_REVISION, FIXATIONS_REVISION};
use gazedeck_analysis::FIXATIONS_REPORT;

use super::catalogue::{BUILD, GAZEDECK_VERSION};

const FIXATION_BODY: &str = include_str!("../../../../analysis/tests/fixtures/fixations_one_surface.report.json");
const DELIVERY_BODY: &str = include_str!("../../../../analysis/tests/fixtures/delivery_report.json");

/// Write `fixations.report.json` into `dir`: this build's header, `results`, then `edit`.
pub(super) fn fixation_report(dir: &Path, results: Vec<Value>, edit: impl FnOnce(&mut Value)) {
    let mut v: Value = serde_json::from_str(FIXATION_BODY).unwrap();
    let o = v.as_object_mut().unwrap();
    o.insert("schema_version".into(), json!(REPORT_SCHEMA_VERSION));
    o.insert("generated_at".into(), json!("2026-10-30T14:02:11+01:00"));
    o.insert("gazedeck_version".into(), json!(GAZEDECK_VERSION));
    o.insert("session_id".into(), json!("case"));
    o.insert("config".into(), serde_json::to_value(OfflineFixationConfig::default()).unwrap());
    o.insert("analysis_revision".into(), json!(FIXATIONS_REVISION));
    o.insert("build_commit".into(), json!(BUILD));
    o.insert("is_reference".into(), json!(true));
    // Every case folder has a footer: analysed closed, unlike the golden body's footerless fixture.
    o.insert("recording_unclosed".into(), json!(false));
    o.insert("results".into(), Value::Array(results));
    edit(&mut v);
    std::fs::write(dir.join(FIXATIONS_REPORT), v.to_string()).unwrap();
    // Every run writes both beside the report; without either a current report reads outdated by its files.
    let fixations = format!("{}\n", gazedeck_analysis::fixations::csv::HEADER);
    std::fs::write(dir.join(gazedeck_analysis::FIXATIONS_CSV), fixations).unwrap();
    let samples = format!("{}\n", gazedeck_analysis::fixations::csv::SAMPLES_HEADER);
    std::fs::write(dir.join(gazedeck_analysis::FIXATION_SAMPLES_CSV), samples).unwrap();
}

/// One stimulus result: `durations`, the first `inside` of them inside the surface (all unknown
/// when `None`), on the fixture's own result as template.
pub(super) fn result(device: &str, stimulus: &str, durations: Vec<f64>, inside: Option<usize>) -> Value {
    let body: Value = serde_json::from_str(FIXATION_BODY).unwrap();
    let mut r = body["results"][0].clone();
    let n = durations.len();
    r["device"] = json!(device);
    r["stimulus"] = json!(stimulus);
    r["n_fixations"] = json!(n);
    r["fixation_durations_ms"] = json!(durations);
    r["fixation_inside"] = Value::Array((0..n).map(|k| inside.map_or(Value::Null, |m| json!(k < m))).collect());
    let whole = stimulus == "Session";
    r["validation_number"] = if whole { Value::Null } else { json!(1) };
    r["episode_id"] = if whole { Value::Null } else { json!("ep-1") };
    r["surfaces"][0]["n_fixations"] = json!(n);
    r["surfaces"][0]["n_fixations_inside"] = json!(inside);
    r
}

/// `durations` of Neon A's whole session as the detail dialog's fixture draws them.
pub(super) fn session_durations(n: usize) -> Vec<f64> {
    (0..n).map(|k| 80.0 + ((k * 7919) % 420) as f64 * ((k % 9) as f64 / 9.0 + 0.4)).collect()
}

/// The fixation report of analysis case `i` (`p01`..`p14`).
pub(super) fn analysis_fixations(dir: &Path, i: usize) {
    let tuned = i.is_multiple_of(4);
    let (n, inside) = (1400 + i * 37, (!tuned).then_some(1180 + i * 31));
    let results = vec![
        result("Neon A", "Session", vec![200.0; n], inside),
        result("Neon A", "Validation 1", vec![200.0; 300], (!tuned).then_some(280)),
    ];
    fixation_report(dir, results, |v| {
        v["is_reference"] = json!(!i.is_multiple_of(5));
        if tuned {
            // Settings the operator tuned since: one threshold differs from the saved ones.
            v["config"]["i2mc"]["min_dur_ms"] = json!(60.0);
        }
        if i == 2 {
            outdate_fixations(v);
        }
    });
}

/// A report from before this build's rules: no revision and no build.
pub(super) fn outdate_fixations(v: &mut Value) {
    let o = v.as_object_mut().unwrap();
    o.remove("analysis_revision");
    o.remove("build_commit");
}

/// Write `delivery.report.json` into `dir`: this build's header on core's fixture body, then `edit`.
pub(super) fn delivery_report(dir: &Path, echoes: usize, edit: impl FnOnce(&mut Value)) {
    let mut v: Value = serde_json::from_str(DELIVERY_BODY).unwrap();
    let o = v.as_object_mut().unwrap();
    o.insert("schema_version".into(), json!(DELIVERY_SCHEMA_VERSION));
    o.insert("generated_at".into(), json!("2026-10-30T14:02:40+01:00"));
    o.insert("gazedeck_version".into(), json!(GAZEDECK_VERSION));
    o.insert("session_id".into(), json!("case"));
    o.insert("analysis_revision".into(), json!(DELIVERY_REVISION));
    o.insert("build_commit".into(), json!(BUILD));
    o.insert("definitions".into(), serde_json::to_value(Definitions::default()).unwrap());
    o.insert("echo_rows_total".into(), json!(echoes));
    o.insert("flags".into(), json!(["One clock step of 4 ms at 10:22:31 was absorbed by the probe."]));
    o.insert("recording_unclosed".into(), json!(false));
    v["devices"][0]["label"] = json!("Neon A");
    edit(&mut v);
    std::fs::write(dir.join(DELIVERY_REPORT), v.to_string()).unwrap();
}

/// The delivery report of analysis case `i`.
pub(super) fn analysis_delivery(dir: &Path, i: usize) {
    delivery_report(dir, 52000 + i, |v| {
        if i == 5 {
            v["analysis_revision"] = json!(DELIVERY_REVISION - 1);
        }
    });
}

/// Report keys a build before provenance did not write.
pub(super) fn without_provenance(v: &mut Value) {
    let o = v.as_object_mut().unwrap();
    o.remove("analysis_revision");
    o.remove("build_commit");
}

/// No pose latency stamp, Sender Reports only, no consumer.
pub(super) fn old_pose(v: &mut Value) {
    without_provenance(v);
    v["consumers"] = json!([]);
    let d = &mut v["devices"][0];
    d["offset_source"] = json!("sender_reports");
    d["pose"]["rows_with_latency"] = json!(0);
    for k in ["a_ms", "queue_ms", "decode_ms", "mailbox_ms", "detect_ms", "handoff_ms", "total_ms"] {
        d["pose"][k] = Value::Null;
    }
    v["flags"] = json!(["Neon A: no pose row carries a latency stamp, so the pose path's decomposition and its A are unavailable"]);
}

/// Every `mean` key removed: a report without means.
pub(super) fn drop_means(v: &mut Value) {
    match v {
        Value::Object(o) => {
            o.remove("mean");
            o.values_mut().for_each(drop_means);
        }
        Value::Array(a) => a.iter_mut().for_each(drop_means),
        _ => {}
    }
}
