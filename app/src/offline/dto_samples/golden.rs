//! Runs the real readers over the catalogue, renders the eight sample files and checks them
//! against the committed ones.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use gazedeck_analysis::fixations::OfflineFixationConfig;

use super::catalogue::{self, LAB2_ID, PILOT2025_ID, PILOT_ID, READING_ID, STARTED_AT};
use crate::offline::listing::recorded_sessions_in;
use crate::offline::{analysis_status, read_delivery_detail, read_validation_episodes, validation_summary};

const BLESS_DTO: &str = "GAZEDECK_BLESS_DTO=1 cargo test -p gazedeck-app --lib dto_samples_are_current";
const BLESS_TS: &str = "GAZEDECK_BLESS_TS=1 cargo test -p gazedeck-gui --lib ts_types_are_current";
/// The ids that may appear in a sample: the only UUID-shaped strings allowed.
const LITERAL_IDS: [&str; 5] = [READING_ID, "7F3C2A10-0000-4000-8000-000000000001", PILOT_ID, LAB2_ID, PILOT2025_ID];
const FILES: [&str; 8] = ["profiles", "recordings", "listed", "analysis", "validation_episodes", "validation_summary", "delivery_detail", "outdated_phrase"];

/// Keys sorted at every depth, every string under `root` made `<ROOT>/...` with `/` separators.
fn canon(v: Value, root: &str) -> Value {
    match v {
        Value::Object(o) => {
            let sorted: BTreeMap<String, Value> = o.into_iter().map(|(k, v)| (k, canon(v, root))).collect();
            Value::Object(sorted.into_iter().collect())
        }
        Value::Array(a) => Value::Array(a.into_iter().map(|v| canon(v, root)).collect()),
        Value::String(s) => match s.strip_prefix(root) {
            Some(rest) => Value::String(format!("<ROOT>{}", rest.replace('\\', "/"))),
            None => Value::String(s),
        },
        other => other,
    }
}

fn folders(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut v: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().to_string(), e.path()))
        .collect();
    v.sort();
    v
}

/// The eight files' contents, keyed by file name, and the temp root they were generated in.
fn generate(tag: &str) -> (BTreeMap<&'static str, Value>, String) {
    let root = std::env::temp_dir().join(format!("gazedeck-dto-{tag}-{}", uuid::Uuid::new_v4()));
    let cat = catalogue::write(&root);
    let current = OfflineFixationConfig::default();
    let mut out: BTreeMap<&'static str, serde_json::Map<String, Value>> = FILES.iter().map(|f| (*f, Default::default())).collect();
    let mut put = |file: &str, key: &str, v: Value| {
        out.get_mut(file).unwrap().insert(key.to_string(), v);
    };
    // Every cause in one phrase per analysis: Playwright reads the GUI's titles against it, so wording drift on either side fails.
    {
        use crate::offline::outdated_cause::{outdated_phrase, OutdatedCause::{Closed, Files, Rules, Settings}};
        for analysis in ["fixation", "latency"] {
            put("outdated_phrase", analysis, json!(outdated_phrase(&[Rules, Settings, Files, Closed], analysis)));
        }
    }
    put("profiles", "reading", serde_json::to_value(&cat.profiles[0]).unwrap());
    put("profiles", "pilot", serde_json::to_value(&cat.profiles[1]).unwrap());
    // STARTED_AT's own offset: `started_label` the same on every host.
    let zone = chrono::DateTime::parse_from_rfc3339(STARTED_AT).unwrap().timezone();
    for r in recorded_sessions_in(&cat.root.join("sessions"), &cat.profiles, &zone).unwrap() {
        put("recordings", &r.dir_name.clone(), serde_json::to_value(&r).unwrap());
    }
    // The analysed cases as the listing reads them: their validation and quality.
    for r in recorded_sessions_in(&root.join("analysed"), &cat.profiles, &zone).unwrap() {
        if !["ep_", "vs_", "dl_"].iter().any(|p| r.dir_name.starts_with(p)) {
            put("listed", &r.dir_name.clone(), serde_json::to_value(&r).unwrap());
        }
    }
    for (name, path) in folders(&root.join("analysed")) {
        let path_s = path.to_string_lossy().to_string();
        if let Some(key) = name.strip_prefix("ep_") {
            put("validation_episodes", key, serde_json::to_value(read_validation_episodes(&path)).unwrap());
        } else if let Some(key) = name.strip_prefix("vs_") {
            put("validation_summary", key, serde_json::to_value(validation_summary(&path)).unwrap());
        } else if let Some(key) = name.strip_prefix("dl_") {
            put("delivery_detail", key, serde_json::to_value(read_delivery_detail(&path).unwrap().unwrap()).unwrap());
        } else {
            let status = analysis_status(vec![path_s], &|_| Some(current.clone())).remove(0);
            put("analysis", &name, serde_json::to_value(status).unwrap());
        }
    }
    let root_s = root.to_string_lossy().to_string();
    let files = out.into_iter().map(|(k, m)| (k, canon(Value::Object(m), &root_s))).collect();
    let _ = std::fs::remove_dir_all(&root);
    (files, root_s)
}

fn render(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap() + "\n"
}

/// `Ok` when the file at `path` holds `rendered` (a CRLF checkout counts); with `bless` it is
/// written first. A stale file is never touched without `bless`.
fn check_current(path: &Path, rendered: &str, bless: bool) -> Result<(), String> {
    if bless {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, rendered).unwrap();
        return Ok(());
    }
    let on_disk = std::fs::read_to_string(path).unwrap_or_default().replace("\r\n", "\n");
    if on_disk == rendered {
        return Ok(());
    }
    Err(format!("{} is stale: regenerate it with {BLESS_DTO}, then {BLESS_TS}", path.display()))
}

fn sample_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("dto-samples").join(format!("{name}.json"))
}

#[test]
fn dto_samples_are_current() {
    let bless = std::env::var("GAZEDECK_BLESS_DTO").as_deref() == Ok("1");
    let (files, _) = generate("current");
    let errors: Vec<String> = files.iter().filter_map(|(name, v)| check_current(&sample_path(name), &render(v), bless).err()).collect();
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn a_stale_dto_sample_fails_with_the_bless_command() {
    let (files, _) = generate("stale");
    let rendered = render(&files["recordings"]);
    let dir = std::env::temp_dir().join(format!("gazedeck-dto-stale-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("recordings.json");
    let stale = rendered.replacen("\"closed\": true", "\"closed\": false", 1);
    assert_ne!(stale, rendered);
    std::fs::write(&path, &stale).unwrap();
    let err = check_current(&path, &rendered, false).unwrap_err();
    let (app, gui) = (err.find(BLESS_DTO).expect("names the app bless"), err.find(BLESS_TS).expect("names the GUI bless"));
    assert!(app < gui, "the app JSON is blessed first: {err}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), stale, "a stale check leaves the file alone");
    std::fs::write(&path, rendered.replace('\n', "\r\n")).unwrap();
    assert!(check_current(&path, &rendered, false).is_ok(), "a CRLF checkout of a current file is current");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 36 characters, hyphens at 8/13/18/23, version nibble 4.
fn is_uuid_v4(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { *c == b'-' } else { c.is_ascii_hexdigit() })
        && b[14] == b'4'
}

fn strings<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
    match v {
        Value::String(s) => out.push(s),
        Value::Array(a) => a.iter().for_each(|v| strings(v, out)),
        Value::Object(o) => o.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

#[test]
fn dto_samples_render_is_deterministic() {
    let ((a, root_a), (b, _)) = (generate("det-a"), generate("det-b"));
    assert_eq!(a, b, "two runs in two temp dirs agree");
    let text: String = a.values().map(render).collect();
    for (what, absent) in [("os error", "os error"), ("a backslash", "\\\\"), ("the temp root", root_a.as_str())] {
        assert!(!text.contains(absent), "no {what} in a sample");
    }
    let temp = std::env::temp_dir().to_string_lossy().to_string();
    assert!(!text.contains(&temp), "no host temp path");
    if let Some(commit) = gazedeck_analysis::provenance::build_commit() {
        assert!(commit == "7eb2a19c4f0e5d2b9a1c3e8f6d4b2a0918273645" || !text.contains(commit), "no runtime build commit");
    }
    if env!("CARGO_PKG_VERSION") != "0.1.0" {
        assert!(!text.contains(env!("CARGO_PKG_VERSION")), "no build version");
    }
    let mut all = Vec::new();
    a.values().for_each(|v| strings(v, &mut all));
    for s in all {
        assert!(!is_uuid_v4(s) || LITERAL_IDS.contains(&s), "random-looking id {s}");
    }
    for (key, r) in a["recordings"].as_object().unwrap() {
        assert_eq!(r["session_id"], json!(format!("case-{key}")));
        assert_eq!(r["started_at"], json!(STARTED_AT));
        assert_eq!(r["dir_name"], json!(key));
    }
    for (key, d) in a["delivery_detail"].as_object().unwrap() {
        assert_eq!(d["gazedeck_version"], json!("0.1.0"), "delivery_detail {key}");
    }
}

const NO_ID: &str = "This recording names no study profile, so its profile cannot be restored.";
const NO_LAYOUTS: &str = "This recording does not record its surfaces' tag layouts, so its profile cannot be restored.";

#[test]
fn dto_sample_catalogue_covers_every_case() {
    let (f, _) = generate("covers");
    let rec = |k: &str| &f["recordings"][k];
    let refusal = |k: &str| rec(k)["profile_restore_refusal"].as_str().map(str::to_string);
    assert_eq!(refusal("old_pilot_no_id").as_deref(), Some(NO_ID));
    assert_eq!(refusal("lab2_no_tag_layouts").as_deref(), Some(NO_LAYOUTS));
    let case_only = refusal("reading_case_only").expect("case-only refusal");
    assert!(case_only.contains("in another letter case"), "{case_only}");
    let same = refusal("reading").expect("same refusal");
    assert!(same.starts_with("The profile 'Reading study 2026' here already has"), "{same}");
    assert_ne!(case_only, same);
    assert!(rec("lab2_restorable")["profile_restore_refusal"].is_null());
    assert_eq!(rec("lab2_restorable")["closed"], json!(true));
    assert!(rec("lab2_restorable")["footer_error"].is_null());
    assert_eq!(rec("reading")["complete"], json!(true));
    let unclosed = rec("unclosed");
    assert_eq!((&unclosed["closed"], &unclosed["footer_error"], &unclosed["complete"]), (&json!(false), &Value::Null, &Value::Null));
    assert_eq!(rec("torn_footer")["closed"], json!(false));
    assert!(rec("torn_footer")["footer_error"].as_str().unwrap().contains("EOF while parsing a list at line 1 column 13"));
    for (k, r) in f["recordings"].as_object().unwrap() {
        let want = if k == "datasheet_g3" { json!(["G3 lab"]) } else { json!([]) };
        assert_eq!(r["datasheet_calibration"], want, "{k}");
        // The footer holds the manifest's devices, each labelled as the manifest names it.
        if let Some(devices) = r["integrity"]["devices"].as_array() {
            assert_eq!(json!(devices.len()), r["device_count"], "{k}");
            for (i, d) in devices.iter().enumerate() {
                let manifest = r["devices"].as_array().and_then(|m| m.iter().find(|m| m["device_id"] == json!(i + 1))).map(|m| m["label"].clone());
                assert_eq!((&d["device_id"], Some(&d["label"])), (&json!(i + 1), manifest.as_ref()), "{k}");
            }
        }
    }
    let incomplete = rec("integrity_incomplete");
    let d0 = &incomplete["integrity"]["devices"][0];
    assert_eq!((&incomplete["complete"], &d0["complete"], &d0["io_failures"], &d0["lost_before_writing"]), (&json!(false), &json!(false), &json!(3), &json!(2)));
    assert_eq!((&incomplete["integrity"]["journal_complete"], &incomplete["integrity"]["journal_io_failures"]), (&json!(false), &json!(1)));

    let a = |k: &str| &f["analysis"][k];
    let l = |k: &str| &f["listed"][k];
    let dev = |k: &str, id: u64| l(k)["validation"]["devices"].as_array().unwrap().iter().find(|d| d["device_id"] == json!(id)).unwrap().clone();
    let p03 = dev("p03", 1);
    assert_eq!((&p03["completed"], &p03["usable"], &p03["newest"]["state"]), (&json!(0), &json!(0), &json!("unreadable")));
    assert!(l("p03")["validation"]["unreadable"][0].as_str().unwrap().starts_with("4b1e09aa.json"));
    let p04 = dev("p04", 1);
    assert_eq!((&p04["completed"], &p04["usable"]), (&json!(2), &json!(2)));
    assert_eq!(l("p04")["validation"]["unreadable"].as_array().unwrap().len(), 1);
    assert!(l("p04")["validation"]["unreadable"][0].as_str().unwrap().starts_with("v3.json"));
    let p10 = dev("p10", 1);
    assert_eq!((&p10["newest"]["verdict"], &p10["newest"]["usable"]), (&json!("all_matched"), &json!(false)));
    let p02 = dev("p02", 1);
    assert_eq!((&p02["newest"]["verdict"], &p02["newest"]["usable"]), (&json!("points_step_short"), &json!(false)));
    assert_eq!(l("p02")["validation"]["worst"], p02["newest"]);
    assert_eq!((&l("p06")["quality"]["word"], &l("p02")["quality"]["word"], &l("p01")["quality"]["word"]), (&json!("usable"), &json!("problem"), &json!("check")));
    let says = |k: &str, want: &str| l(k)["quality"]["reasons"].as_array().unwrap().iter().any(|r| r.as_str().unwrap().contains(want));
    assert!(says("p06", "at most 25% of recorded gaze samples"), "{}", l("p06")["quality"]);
    assert_eq!(l("gaze_lossy")["quality"]["word"], json!("check"));
    assert!(
        l("gaze_lossy")["quality"]["reasons"].as_array().unwrap().iter().map(|r| r.as_str().unwrap()).any(|r| r.contains("Neon A") && r.contains("marked invalid by the tracker") && r.contains("25%")),
        "{}",
        l("gaze_lossy")["quality"]
    );
    assert_eq!(a("p02")["fixations"]["rules_match_current"], json!(false));
    assert!(a("p02")["fixations"]["analysis_revision"].is_null());
    assert_eq!(a("p04")["fixations"]["outdated_causes"], json!(["settings"]));
    assert_eq!(a("p05")["delivery"]["rules_match_current"], json!(false));
    assert!(!a("p07")["fixations"].is_null() && a("p07")["delivery"].is_null());
    assert!(f["delivery_detail"]["no_provenance"]["analysis_revision"].is_null());
    assert!(f["delivery_detail"]["no_provenance"]["build_commit"].is_null());
    assert_eq!(a("p04")["fixations"]["analysis_revision"], json!(gazedeck_analysis::provenance::FIXATIONS_REVISION));
    assert_eq!(a("p04")["fixations"]["rules_match_current"], json!(true));

    // The saved summary of a closed recording.
    let vs = |k: &str| &f["validation_summary"][k];
    let worst = |k: &str| (vs(k)["worst"]["device_id"].clone(), vs(k)["worst"]["verdict"].clone(), vs(k)["worst"]["usable"].clone());
    assert_eq!(worst("rushed_beside_pass"), (json!(1), json!("points_step_short"), json!(false)));
    let neon = &vs("rushed_beside_pass")["devices"][0];
    assert_eq!((&neon["completed"], &neon["usable"]), (&json!(2), &json!(1)));
    assert_eq!(worst("all_pass"), (json!(1), json!("all_matched"), json!(true)));
    assert_eq!(worst("none_matched_beside_unvalidated"), (json!(1), json!("none_matched"), json!(false)));
    assert!(vs("none_matched_beside_unvalidated")["devices"][1]["newest"].is_null());
    assert_eq!(vs("manifest_torn")["devices"], json!([]));
    assert_eq!(vs("manifest_torn")["unreadable"].as_array().unwrap().len(), 2);

    // Each verdict from a score the reader judges so; a verdict written by an older rule is kept apart.
    let eps = |k: &str| f["validation_episodes"][k].as_array().unwrap().clone();
    let verdicts: Vec<Value> = eps("every_verdict").iter().map(|e| e["verdict"].clone()).collect();
    let order = ["all_matched", "accuracy_over_threshold", "some_unmatched", "beyond_layout_reach", "points_step_short", "points_step_truncated", "none_matched"];
    assert_eq!(Value::Array(verdicts), json!(order));
    let recorded = eps("verdicts_recorded");
    assert!(recorded[0]["verdict_given"].is_null());
    let short = recorded.last().unwrap();
    assert_eq!((&short["verdict"], &short["verdict_given"], &short["usable"]), (&json!("points_step_short"), &json!("all_matched"), &json!(false)));
    let far = eps("beyond_reach_old").last().unwrap().clone();
    assert_eq!((&far["verdict"], &far["accuracy_threshold_source"]), (&json!("beyond_layout_reach"), &json!("default")));
}

#[test]
fn gaze_lossy_sample_reads_tracker_check() {
    let (f, _) = generate("lossy");
    let q = &f["listed"]["gaze_lossy"]["quality"];
    assert_eq!(q["word"], json!("check"), "{q}");
    let r: Vec<&str> = q["reasons"].as_array().unwrap().iter().map(|s| s.as_str().unwrap()).collect();
    assert!(r[0].contains("30.0%") && r[0].contains("marked invalid by the tracker"), "{r:?}");
    assert!(r.last().unwrap().contains("20.0%") && r.last().unwrap().contains("no usable surface pose live"), "{r:?}");
}
