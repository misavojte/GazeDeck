#![cfg(test)]
//! Declaration parsing and the wire-key checks against the rendered types.

use std::collections::BTreeSet;

use gazedeck_analysis::delivery::OffsetSource;

use super::command_wrappers::{lower_camel, render_api};
use super::types_ts::render;
use super::wire_samples::samples;

/// The lines of `export type {name} ...` up to the first line ending in `;`,
/// without doc lines.
pub(super) fn declaration<'a>(ts: &'a str, name: &str) -> Vec<&'a str> {
    let head = format!("export type {name} ");
    let mut out = Vec::new();
    let mut inside = false;
    for line in ts.lines() {
        if !inside && line.starts_with(&head) {
            inside = true;
        }
        if !inside {
            continue;
        }
        let t = line.trim();
        if t.starts_with("/**") || t.starts_with('*') {
            continue;
        }
        out.push(line);
        if t.ends_with(';') {
            return out;
        }
    }
    assert!(inside, "{name} has no declaration in the rendered types");
    out
}

pub(super) fn flat(lines: &[&str]) -> String {
    lines.join(" ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// (required, optional) keys declared on `name`, flattened types included.
pub(super) fn declared_keys(ts: &str, name: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let lines = declaration(ts, name);
    let (mut req, mut opt) = (BTreeSet::new(), BTreeSet::new());
    for l in &lines {
        let Some(rest) = l.strip_prefix('\t') else { continue };
        let key: String = rest.chars().take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_').collect();
        if key.is_empty() {
            continue;
        }
        match &rest[key.len()..] {
            r if r.starts_with("?:") => opt.insert(key),
            r if r.starts_with(':') => req.insert(key),
            _ => false,
        };
    }
    if let Some(last) = lines.last() {
        if let Some(tail) = last.trim().strip_prefix("} &") {
            for other in tail.trim_end_matches(';').split('&') {
                let (r, o) = declared_keys(ts, other.trim());
                req.extend(r);
                opt.extend(o);
            }
        }
    }
    (req, opt)
}

#[test]
fn sample_wire_keys_are_declared() {
    let ts = render();
    let all = samples();
    let json = |name: &str| all.iter().find(|s| s.name == name).unwrap().json.clone();
    for s in &all {
        if s.ty == "DeviceLink" {
            let kind = s.json["kind"].as_str().unwrap();
            let decl = flat(&declaration(&ts, "DeviceLink"));
            assert!(decl.contains(&format!("kind: \"{kind}\"")), "DeviceLink has no kind \"{kind}\": {decl}");
            continue;
        }
        // A type expression (`Record<LagStatus, boolean>`) has no declaration; ui:check's `satisfies` checks it.
        if s.ty.starts_with("Record<") {
            continue;
        }
        let Some(obj) = s.json.as_object() else { continue };
        let (req, opt) = declared_keys(&ts, s.ty);
        for k in obj.keys() {
            assert!(req.contains(k) || opt.contains(k), "{k} emitted by {} but not declared", s.ty);
        }
        for k in &req {
            assert!(obj.contains_key(k), "{k} declared required on {} but not emitted", s.ty);
        }
    }
    for (ty, case) in super::session_samples::cases() {
        let Some(obj) = case.as_object() else { continue };
        let (req, opt) = declared_keys(&ts, ty);
        for k in obj.keys() {
            assert!(req.contains(k) || opt.contains(k), "{k} emitted by {ty} but not declared");
        }
        for k in &req {
            assert!(obj.contains_key(k), "{k} declared required on {ty} but not emitted");
        }
    }
    let has = |name: &str, line: &str| {
        let d = declaration(&ts, name);
        assert!(d.contains(&line), "{name} lacks {line:?}");
    };
    // nan_as_null: declared number | null, emitted null (a good lag sample carries its lag: acc_deg shows the null).
    has("LagScore", "\tlag_ms: number | null,");
    let vcr = json("validationCompleteResult");
    assert!(vcr["device"]["targets"][0]["acc_deg"].is_null());
    has("TargetScore", "\tacc_deg: number | null,");
    // Overlay: a refused vertex is null in the matching place.
    let ov = &json("deviceLiveState")["surfaces"][0]["surface_overlay"];
    assert!(ov["outline"][1].is_null() && ov["expected_tags"][0]["corners"][1].is_null() && ov["targets"][0].is_null());
    has("SurfaceOverlay", "\toutline: ([number, number] | null)[],");
    has("SurfaceOverlay", "\ttargets: ([number, number] | null)[],");
    // Flatten and the lossy path.
    has("ClosedRecording", "\tdir: string,");
    assert_eq!(declaration(&ts, "ClosedRecording").last().unwrap().trim(), "} & RecordingIntegrity;");
    assert!(declaration(&ts, "DeviceValidationSummary").last().unwrap().contains("& ValidationCount"));
    // Literal unions survive, and the strings are the wire strings.
    assert_eq!(flat(&declaration(&ts, "OutdatedCause")), r#"export type OutdatedCause = "rules" | "settings" | "files" | "closed";"#);
    for n in ["deliveryStatus", "fixationsStatus"] {
        assert_eq!(json(n)["outdated_causes"], serde_json::json!(["rules", "settings"]));
    }
    assert_eq!(
        flat(&declaration(&ts, "OffsetSource")),
        r#"export type OffsetSource = "two_way_probe" | "sender_reports" | "unavailable";"#
    );
    for (v, s) in [
        (OffsetSource::TwoWayProbe, "two_way_probe"),
        (OffsetSource::SenderReports, "sender_reports"),
        (OffsetSource::Unavailable, "unavailable"),
    ] {
        assert_eq!(serde_json::to_value(v).unwrap(), s);
        assert_eq!(v.as_str(), s);
    }
    has("DeviceDeliveryDetail", "\toffset_source: OffsetSource,");
}

/// The `ClosedRecording` wire sample's `problems` is its integrity's `problems()`.
#[test]
fn closed_recording_sample_problems_match_its_integrity() {
    let all = samples();
    let closed = &all.iter().find(|s| s.name == "closedRecording").expect("closedRecording sample").json;
    let want = super::wire_samples::journal_short().problems();
    assert!(!want.is_empty());
    assert_eq!(closed["problems"], serde_json::to_value(&want).unwrap());
}

#[test]
fn every_registered_command_has_a_wrapper() {
    let (_, functions) = super::roots::collected();
    let names: BTreeSet<String> = functions.iter().map(|f| lower_camel(&f.name)).collect();
    assert!(!functions.is_empty(), "the command list is empty");
    assert_eq!(names.len(), functions.len(), "no duplicate command");
    let committed = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("app/lib/api.ts")).unwrap();
    let wrapped: BTreeSet<String> = committed
        .lines()
        .filter_map(|l| l.strip_prefix("export const "))
        .filter_map(|r| r.split_once(" = (").map(|(n, _)| n.to_string()))
        .filter(|n| n != "listenEvent")
        .collect();
    assert_eq!(wrapped, names, "api.ts wraps exactly the registered commands");
    for f in &functions {
        for (arg, _) in &f.args {
            assert!(arg != "state" && arg != "app", "{}: {arg} is Tauri-injected, not a wrapper parameter", f.name);
        }
    }
    assert_eq!(render_api().matches("invoke<").count(), functions.len());
}

/// The wrapper's keys are the ones Tauri reads: heck's lowerCamelCase of the
/// Rust identifier (the rule tauri-macros applies), not the generator's own.
#[test]
fn wrapper_keys_match_tauri_argument_names() {
    use heck::ToLowerCamelCase;
    let api = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("app/lib/api.ts"))
        .unwrap()
        .replace("\r\n", "\n");
    let (_, functions) = super::roots::collected();
    for f in &functions {
        let at = api.find(&format!("(\"{}\"", f.name)).unwrap();
        let line_end = api[at..].find(";\n").unwrap() + at;
        let call = &api[at..line_end];
        let head_start = api[..at].rfind("export const ").unwrap();
        let head = &api[head_start..at];
        let want: BTreeSet<String> = f.args.iter().map(|(ident, _)| ident.to_lower_camel_case()).collect();
        let got: BTreeSet<String> = call
            .split_once('{')
            .map(|(_, obj)| obj.split('}').next().unwrap_or("").split(',').map(|k| k.split(':').next().unwrap_or("").trim().to_string()).filter(|k| !k.is_empty()).collect())
            .unwrap_or_default();
        if let Some(k) = got.difference(&want).next() {
            panic!("{}: extra key {k} in {call}", f.name);
        }
        if let Some(k) = want.difference(&got).next() {
            panic!("{}: key {k} missing from {call}", f.name);
        }
        for key in &want {
            assert!(head.contains(&format!("{key}: ")), "{}: {key} missing from {head}", f.name);
            assert!(!key.contains('_'));
        }
    }
    let has = |cmd: &str, key: &str| {
        let f = functions.iter().find(|f| f.name == cmd).unwrap();
        assert!(f.args.iter().any(|(i, _)| i.to_lower_camel_case() == key), "{cmd} has no {key}");
        let at = api.find(&format!("(\"{cmd}\"")).unwrap();
        let end = api[at..].find(";\n").unwrap() + at;
        assert!(api[at..end].contains(key), "{cmd} wrapper lacks {key}");
    };
    has("start_session", "deviceIds");
    has("connect_device_manual", "deviceType");
    has("connect_device_manual", "address");
}

#[test]
fn wrapper_result_shapes() {
    let api = render_api();
    let has = |a: &str, b: &str| {
        let at = api.find(a).unwrap_or_else(|| panic!("{a} missing"));
        let end = api[at..].find(";
").unwrap() + at;
        assert!(api[at..end].contains(b), "{a} / {b} not on one wrapper");
    };
    has("forgetDevice = (deviceId: number) =>", "invoke<void>(\"forget_device\"");
    has("forgetAddress = (address: string, port: number) =>", "invoke<void>(\"forget_address\"");
    has("endSession = () =>", "invoke<ClosedRecording | null>(\"end_session\")");
    has("getProfileProblem = () =>", "invoke<string | null>");
    has("discoverDevices = () =>", "invoke<DeviceStatus[]>");
    has("exportRecordingsForGazemapper = (paths: string[], out: string | null) =>", "invoke<MapperRunSummary>");
    assert!(!api.contains("Result<"), "Result is unwrapped");
}
