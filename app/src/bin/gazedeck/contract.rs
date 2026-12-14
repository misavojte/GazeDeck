//! The stdout contract as one generated file, `app/protocol/contract.ts`: every line and command
//! answer sampled through its builder in `protocol.rs`, then the app types those lines carry.
//! A changed shape fails `protocol_contract_is_current`; its bless writes the file and bumps
//! `app/protocol/VERSION` (`<major>.<minor>`). Nobody edits a version by hand.
//! A `-` line in the shape diff needs `GAZEDECK_PROTOCOL_CHANGE=breaking`; `+` lines alone bump the minor.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::Value;
use specta::Types;

use crate::protocol::{self, stop_reason, ProtocolVersion};

const BLESS: &str = "GAZEDECK_BLESS_PROTOCOL=1 cargo test -p gazedeck-app --bin gazedeck protocol_contract_is_current";
/// `breaking` (rename, removal, type or meaning change: major) or `additive` (minor). Needed when the diff has a `-` line;
/// given with no shape change it declares a meaning change, which bumps too. Read only by a bless.
const CHANGE: &str = "GAZEDECK_PROTOCOL_CHANGE";

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("protocol")
}

/// Stands for a value of `T` in a sample: the line shows the type's name, declared in full below it.
const MARK: &str = "\u{1}type:";

fn dto<T: specta::Type>() -> Value {
    Value::String(format!("{MARK}{}", gazedeck_contract::type_name_of::<T>()))
}

/// As [`dto`] for a value serde flattens into its parent: the parent reads `{...} & T`.
fn flattened<T: specta::Type>() -> Value {
    serde_json::json!({ MARK: gazedeck_contract::type_name_of::<T>() })
}

fn free_disk(dir: &Path) -> gazedeck_app::start_check::FreeDisk {
    gazedeck_app::start_check::FreeDisk { bytes: 7, measured_dir: dir.display().to_string(), log_folder_missing: false }
}

fn reading_profile() -> gazedeck_app::config::StudyProfile {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/dto-samples/profiles.json");
    let cases: BTreeMap<String, Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    serde_json::from_value(cases["reading"].clone()).expect("the reading profile sample")
}

/// One sample per line or answer kind, each through the builder the binary uses. Kinds sharing a
/// name merge (a key some lack is optional).
fn samples() -> Vec<(&'static str, Value)> {
    use gazedeck_app::offline::{DeliveryRunSummary, ExportDeviceResult, FixationsRunSummary, RecordedSessionInfo, StudyExportStep, StudyExportSummary};
    use gazedeck_app::session::{ValidationCompleteResult, ValidationProgress, ValidationStartResult};
    use gazedeck_app::event::*;
    let profile = gazedeck_app::config::StudyProfile { excluded: vec!["s-1".into()], ..reading_profile() };
    let status = serde_json::json!({ MARK: gazedeck_contract::type_name_of::<gazedeck_app::SystemStatus>(), "evidence": flattened::<gazedeck_app::RecordingStatus>() });
    let counts = flattened::<gazedeck_app::DeviceValidations>();
    let stopping = [
        protocol::StoppingValidations { device: Some("Neon A"), counts: &counts },
        protocol::StoppingValidations { device: None, counts: &counts },
    ];
    let integrity = dto::<gazedeck_core::recording::RecordingIntegrity>();
    let summary = dto::<gazedeck_app::offline::ValidationSummary>();
    let problems = vec!["p".to_string()];
    let quality = dto::<gazedeck_app::offline::RecordingQuality>();
    let choice = gazedeck_app::study_profile::ProfileChoice { profile: reading_profile(), warning: Some("w".into()) };
    let fresh = gazedeck_app::study_profile::ProfileChoice { profile: reading_profile(), warning: None };
    let (gazedeck, root) = {
        let root = TempRoot(std::env::temp_dir().join(format!("gazedeck-contract-{}", uuid::Uuid::new_v4())));
        (gazedeck_app::GazeDeck::at(root.join("config"), gazedeck_app::null_sink()), root)
    };
    let command = |line: &str, result: Value| protocol::command_line(line, result);
    let remembered = |refused: Option<&str>| gazedeck_app::RememberedAddress {
        device_type: gazedeck_core::device::DeviceType::Neon,
        address: "192.0.2.1".into(),
        port: 8080,
        refused: refused.map(str::to_string),
    };
    let fixations = protocol::analysis_part(&Ok::<_, String>(dto::<FixationsRunSummary>()));
    let delivery = protocol::analysis_part(&Ok::<_, String>(dto::<DeliveryRunSummary>()));
    let failed = protocol::analysis_part(&Err::<Value, _>("e".to_string()));
    let out = vec![
        ("version", protocol::version_line_of(Some("c"))),
        ("version", protocol::version_line_of(None)),
        ("event", protocol::event_line_of("device:connected", &dto::<DevicePayload>())),
        ("event", protocol::event_line_of("device:log", &dto::<DeviceLogPayload<'static>>())),
        ("event", protocol::event_line_of("device:frame_server", &dto::<FrameServerPayload>())),
        ("event", protocol::event_line_of("device:live_state", &dto::<LiveStatePayload<'static>>())),
        ("event", protocol::event_line_of("device:window", &dto::<WindowPayload<'static>>())),
        ("event", protocol::event_line_of("device:warmup", &dto::<WarmupPayload>())),
        ("event", protocol::event_line_of("consumer:left", &dto::<ConsumerLeftPayload<'static>>())),
        ("event", protocol::event_line_of("analysis:run", &dto::<gazedeck_app::offline::AnalysisRun>())),
        ("profile", protocol::profile_line("id", "name")),
        ("profile restored", protocol::restored_line(&choice, "C:/rec/s1")),
        ("profile imported", protocol::imported_line(&choice, "C:/p.json")),
        ("profile restored", protocol::restored_line(&fresh, "C:/rec/s1")),
        ("profile imported", protocol::imported_line(&fresh, "C:/p.json")),
        ("profile exported", protocol::exported_line("id", "name", "C:/x.json")),
        ("profile check", protocol::profile_check_line(&dto::<gazedeck_app::profile_check::ProfileCheck>())),
        ("start check", protocol::start_check_line(&dto::<gazedeck_app::start_check::StartReadiness>())),
        ("broadcaster", protocol::broadcaster_line("127.0.0.1", 9000)),
        ("activating", protocol::activating_line(&[(1, "Neon A".into())])),
        ("devices", protocol::devices_line(&[dto::<gazedeck_app::DeviceStatus>()])),
        ("profiles", protocol::profiles_line(&gazedeck, &Ok(free_disk(&root)))),
        ("profiles", protocol::profiles_line(&gazedeck, &Err("e".into()))),
        ("profiles", protocol::profiles_line_of(std::slice::from_ref(&profile), Some(profile.id.clone()), Some("p".into()), &root, &Ok(free_disk(&root)))),
        ("recording", protocol::recording_line(Some("D:/s/1"), &Ok(1))),
        ("recording", protocol::recording_line(None, &Err("e".into()))),
        ("command status", command("status", protocol::status_answer(&status, &Ok(7)))),
        ("command status", command("status", protocol::status_answer(&status, &Err("e".into())))),
        ("command segment", command("segment start x", protocol::segment_answer("x"))),
        ("command mark", command("mark", protocol::mark_answer(1))),
        ("command validation start", command("validation start 1", protocol::result_answer(Ok::<_, String>(dto::<ValidationStartResult>())))),
        ("command validation nod", command("validation nod e", protocol::nod_started_answer("e"))),
        ("command validation progress", command("validation progress e", protocol::result_answer(Ok::<_, String>(dto::<ValidationProgress>())))),
        ("command validation complete", command("validation complete e", protocol::result_answer(Ok::<_, String>(dto::<ValidationCompleteResult>())))),
        ("command validation cancel", command("validation cancel e r", protocol::cancelled_answer("e"))),
        ("command error", command("x", protocol::error_answer("e"))),
        ("stopping", protocol::stopping_line(stop_reason::STOP_REQUESTED, None)),
        ("stopping", protocol::stopping_line_of(stop_reason::STOP_REQUESTED, &stopping)),
        ("stopped", protocol::stopped_line(None, 0, Some("e"), None)),
        ("stopped", protocol::stopped_line_of(Some("C:/rec/s1"), 0, None, Some((&integrity, Some(&summary), &problems, Some(&quality))))),
        ("stopped", protocol::stopped_line_of(Some("C:/rec/s1"), 0, None, Some((&integrity, None::<&Value>, &problems, None::<&Value>)))),
    ];
    let mut out = out;
    for key in ["session", "analysed"] {
        for (f, d) in [(Some(&fixations), Some(&delivery)), (Some(&failed), None), (None, Some(&failed))] {
            out.push((key, protocol::analysis_row(key, "C:/rec/s1", f.cloned(), d.cloned())));
        }
    }
    out.extend([
        ("analysis_waiting", protocol::analysis_waiting_line("C:/rec/s2")),
        ("export", protocol::export_line("C:/rec/s1", &flattened::<ExportDeviceResult>())),
        ("export refused", protocol::export_error_line("C:/rec/s1", "e")),
        ("study_export_step", protocol::study_export_step_line(&dto::<StudyExportStep>())),
        ("study_export", protocol::study_export_line(&dto::<StudyExportSummary>())),
        ("recordings", protocol::recordings_line(&[dto::<RecordedSessionInfo>()])),
        ("forgotten", protocol::forgotten_line("192.0.2.1", 8080)),
        ("remembered_refused", protocol::remembered_refused_line(&remembered(Some("r")))),
        ("remembered_refused", protocol::remembered_refused_line(&remembered(None))),
        ("shared_participants", protocol::shared_participants_line("s")),
        ("participants_not_compared", protocol::participants_not_compared_line("e")),
        ("dropped_events", serde_json::from_str(&protocol::dropped_events_line(3)).unwrap()),
    ]);
    out
}

/// Removes the sample root on drop, also when a builder panics.
struct TempRoot(std::path::PathBuf);

impl std::ops::Deref for TempRoot {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// The app types the lines carry, declared in full (every variant, every optional member).
fn roots() -> Types {
    use gazedeck_app::event::*;
    let mut t = Types::default();
    t.register_mut::<gazedeck_app::SystemStatus>()
        .register_mut::<gazedeck_app::ClosedRecording>()
        .register_mut::<gazedeck_app::profile_check::ProfileCheck>()
        .register_mut::<gazedeck_app::start_check::StartReadiness>()
        .register_mut::<gazedeck_app::start_check::StartFacts>()
        .register_mut::<gazedeck_app::offline::RecordedSessionInfo>()
        .register_mut::<gazedeck_app::offline::FixationsRunSummary>()
        .register_mut::<gazedeck_app::offline::DeliveryRunSummary>()
        .register_mut::<gazedeck_app::offline::ExportDeviceResult>()
        .register_mut::<gazedeck_app::offline::StudyExportStep>()
        .register_mut::<gazedeck_app::offline::StudyExportSummary>()
        .register_mut::<gazedeck_app::offline::AnalysisRun>()
        .register_mut::<gazedeck_app::session::ValidationStartResult>()
        .register_mut::<gazedeck_app::session::ValidationProgress>()
        .register_mut::<gazedeck_app::session::ValidationCompleteResult>()
        .register_mut::<DeviceLogPayload<'static>>()
        .register_mut::<DevicePayload>()
        .register_mut::<FrameServerPayload>()
        .register_mut::<LiveStatePayload<'static>>()
        .register_mut::<WindowPayload<'static>>()
        .register_mut::<WarmupPayload>()
        .register_mut::<ConsumerLeftPayload<'static>>();
    t
}

/// A value's structure, merged over samples: which JSON kinds it took and, for objects, how often each key.
#[derive(Default, Clone)]
struct Shape {
    kinds: BTreeSet<String>,
    items: Option<Box<Shape>>,
    objects: usize,
    keys: BTreeMap<String, (Shape, usize)>,
    flattened: BTreeSet<String>,
}

impl Shape {
    fn add(&mut self, v: &Value) {
        match v {
            Value::Null => drop(self.kinds.insert("null".into())),
            Value::Bool(_) => drop(self.kinds.insert("boolean".into())),
            Value::Number(_) => drop(self.kinds.insert("number".into())),
            Value::String(s) => drop(self.kinds.insert(s.strip_prefix(MARK).unwrap_or("string").into())),
            Value::Array(a) => {
                let items = self.items.get_or_insert_with(Box::default);
                for x in a {
                    items.add(x);
                }
            }
            Value::Object(o) => {
                self.objects += 1;
                for (k, x) in o {
                    if k == MARK {
                        self.flattened.insert(x.as_str().unwrap_or_default().to_string());
                        continue;
                    }
                    let (shape, n) = self.keys.entry(k.clone()).or_default();
                    shape.add(x);
                    *n += 1;
                }
            }
        }
    }

    /// Paths whose sampled values fix no type: an array only ever empty (renders `unknown`) or a value only ever null.
    fn untyped(&self, path: &str, out: &mut Vec<String>) {
        if self.objects == 0 && self.items.is_none() && self.kinds.iter().all(|k| k == "null") {
            out.push(path.to_string());
            return;
        }
        for (k, (shape, _)) in &self.keys {
            shape.untyped(&format!("{path}.{k}"), out);
        }
        if let Some(items) = &self.items {
            items.untyped(&format!("{path}[]"), out);
        }
    }

    fn render(&self, indent: usize) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.objects > 0 {
            let pad = "  ".repeat(indent + 1);
            let mut s = String::from("{\n");
            for (k, (shape, n)) in &self.keys {
                let opt = if *n < self.objects { "?" } else { "" };
                s.push_str(&format!("{pad}{k}{opt}: {};\n", shape.render(indent + 1)));
            }
            s.push_str(&format!("{}}}", "  ".repeat(indent)));
            for t in &self.flattened {
                s.push_str(&format!(" & {t}"));
            }
            parts.push(s);
        }
        if let Some(items) = &self.items {
            let inner = if items.objects == 0 && items.items.is_none() && items.kinds.is_empty() { "unknown".into() } else { items.render(indent) };
            parts.push(if inner.contains(" | ") { format!("({inner})[]") } else { format!("{inner}[]") });
        }
        // `null` last: `T | null` reads as an optional value.
        parts.extend(self.kinds.iter().filter(|k| *k != "null").cloned());
        if self.kinds.contains("null") {
            parts.push("null".into());
        }
        parts.join(" | ")
    }
}

fn type_name(kind: &str) -> String {
    let mut out: String = kind
        .split([' ', '_'])
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
        })
        .collect();
    out.push_str("Line");
    out
}

/// Each line kind's shape, merged over its samples.
fn merged() -> BTreeMap<&'static str, Shape> {
    let mut merged: BTreeMap<&str, Shape> = BTreeMap::new();
    for (kind, line) in samples() {
        merged.entry(kind).or_default().add(&line);
    }
    merged
}

fn render() -> String {
    let merged = merged();
    let mut out = format!(
        "// gazedeck CLI stdout: one JSON object per line. Generated by app/src/bin/gazedeck/contract.rs from\n\
         // the line builders (protocol.rs) and the app types below. Do not edit. Bless: {BLESS}\n\
         // A shape change bumps app/protocol/VERSION (major on GAZEDECK_PROTOCOL_CHANGE=breaking).\n\n\
         export type StdoutLine =\n"
    );
    for kind in merged.keys() {
        out.push_str(&format!("  | {}\n", type_name(kind)));
    }
    out.push_str(";\n");
    for (kind, shape) in &merged {
        out.push_str(&format!("\nexport type {} = {};\n", type_name(kind), shape.render(0)));
    }
    out.push('\n');
    out + &gazedeck_contract::render_types(roots(), "// The app types the lines carry.")
}

/// The file without comments or blank lines, each line under its type and nesting path (`T.result.evidence`): what a
/// client parses. Docs change without a bump; a field moved between nested objects is a `-`/`+` pair.
fn shape_of(ts: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_doc = false;
    // (label, anonymous blocks opened inside so far); a bare `{` (union variant) is labelled by its ordinal.
    let mut nest: Vec<(String, usize)> = vec![(String::new(), 0)];
    for line in ts.lines() {
        let mut l = line.trim().to_string();
        loop {
            if in_doc {
                match l.find("*/") {
                    Some(i) => {
                        l = l[i + 2..].trim().to_string();
                        in_doc = false;
                    }
                    None => {
                        l.clear();
                        break;
                    }
                }
            } else if let Some(i) = l.find("/*") {
                let rest = l[i..].to_string();
                l = l[..i].trim().to_string();
                match rest.find("*/") {
                    Some(j) => l.push_str(rest[j + 2..].trim()),
                    None => in_doc = true,
                }
                if !in_doc {
                    continue;
                }
                break;
            } else {
                break;
            }
        }
        if l.starts_with("//") || l.is_empty() {
            continue;
        }
        let export = l.strip_prefix("export type ");
        if let Some(rest) = export {
            nest = vec![(rest.split([' ', '<', '=']).next().unwrap_or_default().to_string(), 0)];
        }
        let (closes, opens) = braces(&l);
        // A closer's members (`} | X`, `}[]`) belong to the outermost nest it closes: popped after the emit.
        let kept = nest.len().saturating_sub(closes).max(1);
        let end = if closes > 0 { (kept + 1).min(nest.len()) } else { nest.len() };
        let at = nest[..end].iter().map(|(n, _)| n.as_str()).filter(|n| !n.is_empty()).collect::<Vec<_>>().join(".");
        out.extend(members(&l).into_iter().map(|m| format!("{at}: {m}")));
        nest.truncate(kept);
        let field = field_prefix(&l);
        for k in 0..opens {
            let label = match (k, export) {
                (0, Some(_)) => String::new(),
                (0, None) if field > 0 => l[..field].trim_end_matches([':', ' ', '?']).to_string(),
                _ => {
                    let parent = nest.last_mut().expect("root kept");
                    parent.1 += 1;
                    format!("#{}", parent.1 - 1)
                }
            };
            nest.push((label, 0));
        }
    }
    out
}

/// Braces `l` closes before opening any (pops) and leaves open after that (pushes), string literals skipped.
fn braces(l: &str) -> (usize, usize) {
    let (mut depth, mut low, mut quoted, mut prev) = (0i32, 0i32, false, ' ');
    for c in l.chars() {
        match c {
            '"' if !(quoted && prev == '\\') => quoted = !quoted,
            '{' if !quoted => depth += 1,
            '}' if !quoted => {
                depth -= 1;
                low = low.min(depth);
            }
            _ => {}
        }
        prev = c;
    }
    (low.unsigned_abs() as usize, (depth - low) as usize)
}

/// One shape line per union member, terminators stripped: union order and wrapping mean nothing to a JSON reader,
/// so a new member is a `+` line alone. An alias or field of one type stays whole (`x: A`) and its union members
/// are tagged (`x: | A`): widening one type to a union keeps a `-` line.
fn members(l: &str) -> Vec<String> {
    let clean = |p: &str| p.trim().trim_end_matches([';', ',']).trim_end().to_string();
    let (head, body) = match l.find('=').filter(|_| l.starts_with("export type ")) {
        Some(i) => (Some(&l[..=i]), &l[i + 1..]),
        None => (None, &l[field_prefix(l)..]),
    };
    let pieces = split_union(body);
    if pieces.len() < 2 {
        return vec![clean(l)];
    }
    let tag = match head {
        Some(_) => String::new(),
        None if body.len() < l.len() => format!("{}| ", &l[..l.len() - body.len()]),
        None => String::new(),
    };
    head.map(str::to_string)
        .into_iter()
        .chain(pieces.into_iter().map(clean).filter(|p| !p.is_empty()).map(|p| format!("{tag}{p}")))
        .collect()
}

/// Length of a leading `name: ` or `name?: `, 0 if none.
fn field_prefix(l: &str) -> usize {
    let name = l.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$')).unwrap_or(l.len());
    if name == 0 || l.starts_with(|c: char| c.is_ascii_digit()) {
        return 0;
    }
    let rest = &l[name..];
    let rest = rest.strip_prefix('?').unwrap_or(rest);
    if rest.starts_with(": ") { l.len() - rest.len() + 2 } else { 0 }
}

/// `s` cut at every `|` outside brackets and string literals; a closer opened on an earlier line counts as outside.
fn split_union(s: &str) -> Vec<&str> {
    let (mut out, mut depth, mut quoted, mut start, mut prev) = (Vec::new(), 0i32, false, 0, ' ');
    for (i, c) in s.char_indices() {
        match c {
            '"' if !(quoted && prev == '\\') => quoted = !quoted,
            _ if quoted => {}
            '{' | '(' | '[' | '<' => depth += 1,
            '}' | ')' | ']' => depth -= 1,
            '>' if prev != '=' => depth -= 1,
            '|' if depth <= 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        prev = c;
    }
    out.push(&s[start..]);
    out
}

/// Lines in `new` that `old` lacks (`+`) and the reverse (`-`), counted as multisets.
fn diff(old: &[String], new: &[String]) -> (Vec<String>, Vec<String>) {
    let count = |v: &[String]| {
        let mut m: BTreeMap<String, i64> = BTreeMap::new();
        for l in v {
            *m.entry(l.clone()).or_default() += 1;
        }
        m
    };
    let (o, n) = (count(old), count(new));
    let added = new.iter().filter(|l| n[*l] > *o.get(*l).unwrap_or(&0)).cloned().collect::<BTreeSet<_>>();
    let removed = old.iter().filter(|l| o[*l] > *n.get(*l).unwrap_or(&0)).cloned().collect::<BTreeSet<_>>();
    (added.into_iter().collect(), removed.into_iter().collect())
}

/// `git show HEAD:app/protocol/<file>`; `None` outside a checkout or for a file HEAD lacks.
fn at_head(file: &str) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["show", &format!("HEAD:app/protocol/{file}")])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `(added, removed)` lines from `old` to `new`; a removed line an added one only widens is dropped.
fn changes(old: &str, new: &str) -> (Vec<String>, Vec<String>) {
    let (added, mut removed) = diff(&shape_of(old), &shape_of(new));
    removed.retain(|r| !added.iter().any(|a| widens(r, a)));
    (added, removed)
}

/// A client sees a shape change: the same test [`bless_plan`] diffs with, so a reorder rewrites contract.ts unbumped.
fn reshaped(old: &str, new: &str) -> bool {
    let (added, removed) = changes(old, new);
    !added.is_empty() || !removed.is_empty()
}

/// `new` = one-line object member `old` with fields appended (terminators already stripped): additive, so its `+` line alone tells a client.
fn widens(old: &str, new: &str) -> bool {
    let (Some(o), Some(n)) = (old.rfind('}'), new.rfind('}')) else { return false };
    let body = old[..o].trim_end();
    old.contains('{') && old[o..] == new[n..] && new[..n].strip_prefix(body).is_some_and(|rest| rest.starts_with(';'))
}

fn version_of(text: &str) -> ProtocolVersion {
    ProtocolVersion::parse(text).expect("app/protocol/VERSION reads <major>.<minor>")
}

/// The bless has nothing to write: no shape change (or the first contract.ts) and no kind given.
/// A kind given alone declares a meaning change: it goes through [`bless_plan`] and bumps.
fn nothing_to_bless(reshaped: bool, first: bool, change: Option<&str>) -> bool {
    (!reshaped || first) && change.is_none()
}

/// Whether this change is breaking. A `-` line is a rename, removal, retype or narrowing: breaking, decided by the diff.
/// A meaning change shows no line: the author declares it. `+` lines alone never are.
fn change_kind(removed: &[String], change: Option<&str>) -> Result<bool, String> {
    match change {
        Some("breaking") => Ok(true),
        _ if !removed.is_empty() => Err(format!(
            "the shape diff has a - line (rename, removal, retype or narrowing): set {CHANGE}=breaking\n{}",
            removed.iter().map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n")
        )),
        Some("additive") | None => Ok(false),
        Some(other) => Err(format!("{CHANGE}={other} is neither: set {CHANGE}=breaking (rename, removal, type or meaning change) or {CHANGE}=additive")),
    }
}

/// The files one bless decides from.
struct Bless<'a> {
    /// HEAD's VERSION; `None` outside git.
    head: Option<ProtocolVersion>,
    /// VERSION on disk.
    file: ProtocolVersion,
    head_contract: &'a str,
    committed: &'a str,
    rendered: &'a str,
}

/// The version a bless writes, or why nothing is written.
fn bless_plan(b: &Bless, change: Option<&str>) -> Result<ProtocolVersion, String> {
    // One bump per commit: a VERSION already moved past HEAD's is rewritten in place, from HEAD's version and contract.
    let (pending, base_version, base) = match b.head {
        Some(h) if h != b.file => (true, h, b.head_contract),
        _ => (false, b.file, b.committed),
    };
    let (added, removed) = changes(base, b.rendered);
    if added.is_empty() && removed.is_empty() && change.is_none() {
        let restore = if pending { "; restore with git checkout HEAD -- app/protocol/" } else { "" };
        return Err(format!("shape is back to HEAD's and no {CHANGE}: nothing to bless{restore}"));
    }
    Ok(base_version.bumped(change_kind(&removed, change)?))
}

#[test]
fn protocol_contract_is_current() {
    let bless = std::env::var("GAZEDECK_BLESS_PROTOCOL").as_deref() == Ok("1");
    let change = std::env::var(CHANGE).ok().filter(|c| !c.trim().is_empty());
    let (contract, version_file) = (dir().join("contract.ts"), dir().join("VERSION"));
    let rendered = gazedeck_contract::normalise(&render());
    let committed = std::fs::read_to_string(&contract).unwrap_or_default();
    let version = version_of(&std::fs::read_to_string(&version_file).unwrap());
    // split_union and braces skip only `"` literals.
    assert!(!shape_of(&rendered).iter().any(|l| l.contains(['\'', '`'])), "contract.ts has a ' or ` literal: teach split_union and braces it");
    let reshaped = reshaped(&committed, &rendered);
    if !bless {
        assert!(!reshaped, "the CLI stdout shape changed from protocol {version}: {BLESS} writes app/protocol/contract.ts and bumps VERSION; a - line in the diff needs {CHANGE}=breaking (moves the major); a meaning change with no shape change: {CHANGE}=additive|breaking");
        gazedeck_contract::check_current(&contract, &rendered, false, BLESS).unwrap();
        return;
    }
    // The first contract.ts records the protocol in force; nothing changed for a controller.
    if nothing_to_bless(reshaped, committed.is_empty(), change.as_deref()) {
        gazedeck_contract::check_current(&contract, &rendered, true, BLESS).unwrap();
        return;
    }
    let head_contract = at_head("contract.ts").unwrap_or_default();
    let plan = Bless {
        head: at_head("VERSION").map(|v| version_of(&v)),
        file: version,
        head_contract: &head_contract,
        committed: &committed,
        rendered: &rendered,
    };
    let next = bless_plan(&plan, change.as_deref()).unwrap_or_else(|e| panic!("nothing written: {e}"));
    std::fs::write(&version_file, format!("{next}\n")).unwrap();
    std::fs::write(&contract, &rendered).unwrap();
    panic!("blessed protocol {next}: rebuild and rerun without GAZEDECK_BLESS_PROTOCOL (PROTOCOL_VERSION is compiled in)");
}

#[test]
fn a_second_bless_counts_from_head() {
    let v = |s: &str| ProtocolVersion::parse(s).unwrap();
    let (at_77, at_77_1) = ("export type A = {\nx: number,\n};\n", "export type A = {\nx: number,\ny: string,\n};\n");
    // Pending 77.1 (HEAD at 77), shape unchanged since the first bless.
    let pending = Bless { head: Some(v("77")), file: v("77.1"), head_contract: at_77, committed: at_77_1, rendered: at_77_1 };
    // Additive 77.1 turned breaking: 78.0 from HEAD's 77, one bump per commit.
    assert_eq!(bless_plan(&pending, Some("breaking")), Ok(v("78.0")));
    // Re-blessed additive: keeps 77.1, counted from HEAD's 77, not the file's 77.1.
    assert_eq!(bless_plan(&pending, Some("additive")), Ok(v("77.1")));
    assert_eq!(bless_plan(&pending, None), Ok(v("77.1")));
    // No pending bump (VERSION = HEAD's): next from HEAD.
    let committed = Bless { head: Some(v("77.1")), committed: at_77, ..pending };
    assert_eq!(bless_plan(&committed, None), Ok(v("77.2")));
}

#[test]
fn a_meaning_change_bumps_with_no_shape_change() {
    let v = |s: &str| ProtocolVersion::parse(s).unwrap();
    let at = "export type A = {\nx: number,\n};\n";
    let unchanged = Bless { head: Some(v("77")), file: v("77"), head_contract: at, committed: at, rendered: at };
    assert_eq!(bless_plan(&unchanged, Some("breaking")), Ok(v("78.0")));
    assert_eq!(bless_plan(&unchanged, Some("additive")), Ok(v("77.1")));
    assert!(bless_plan(&unchanged, None).is_err(), "no shape change, no kind: nothing to bless");
    assert!(!nothing_to_bless(false, false, Some("breaking")), "a kind alone reaches bless_plan");
    assert!(nothing_to_bless(false, false, None));
}

#[test]
fn a_breaking_change_moves_the_major_and_restarts_the_minor() {
    let v = |s: &str| ProtocolVersion::parse(s).unwrap();
    assert_eq!(v("77\n"), ProtocolVersion { major: 77, minor: 0 }, "bare 77 reads as 77.0");
    assert_eq!(v("78.3"), ProtocolVersion { major: 78, minor: 3 });
    assert_eq!(ProtocolVersion::parse("78.x"), None);
    assert_eq!(v("78.3").bumped(true).to_string(), "79.0");
    assert_eq!(v("78.3").bumped(false).to_string(), "78.4");
    assert_eq!(v("77").bumped(false).to_string(), "77.1");
    assert_eq!(v("77").bumped(true).to_string(), "78.0");
}

#[test]
fn the_change_kind_is_required_unless_lines_are_only_added() {
    let minus = ["A: x: number".to_string()];
    assert_eq!(change_kind(&[], None), Ok(false), "+ lines alone: additive, no kind needed");
    assert_eq!(change_kind(&[], Some("additive")), Ok(false));
    assert_eq!(change_kind(&[], Some("breaking")), Ok(true), "a meaning change: the author declares");
    assert_eq!(change_kind(&minus, Some("breaking")), Ok(true));
    // A - line: breaking is the only answer, whatever else is given.
    for change in [None, Some("additive"), Some("major")] {
        let err = change_kind(&minus, change).unwrap_err();
        assert!(err.contains(&format!("{CHANGE}=breaking")) && err.contains("\n- A: x: number"), "{err}");
    }
    let err = change_kind(&[], Some("major")).unwrap_err();
    assert!(err.contains(CHANGE) && err.contains("additive") && err.contains("breaking"), "{err}");
}

#[test]
fn a_doc_change_is_not_a_shape_change() {
    let a = "/** one */\nexport type A = {\n\t/**  x\n * y */\n\tx: number,\n};\n";
    let b = "/** two */\nexport type A = {\n\tx: number, /* inline */\n};\n// note\n";
    assert_eq!(shape_of(a), shape_of(b));
    let (added, removed) = diff(&shape_of(a), &shape_of("export type A = {\nx: number,\ny: string,\n};\n"));
    assert_eq!((added, removed), (vec!["A: y: string".to_string()], vec![]));
    let renamed = changes("export type A = {\nx: number,\n};\n", "export type A = {\ny: number,\n};\n");
    assert_eq!(renamed, (vec!["A: y: number".to_string()], vec!["A: x: number".to_string()]));
}

#[test]
fn a_field_appended_to_a_one_line_variant_is_a_plus_line_only() {
    let old = "export type L = { kind: \"a\"; x: string } |\n{ kind: \"b\"; y: number };\n";
    let new = "export type L = { kind: \"a\"; x: string; z: boolean } |\n{ kind: \"b\"; w: number };\n";
    let (added, removed) = changes(old, new);
    assert!(added.iter().any(|l| l == "L: { kind: \"a\"; x: string; z: boolean }"), "{added:?}");
    assert!(!removed.iter().any(|l| l.starts_with("L: { kind: \"a\"")), "appended field: no - line\n{removed:?}");
    assert!(!added.iter().chain(&removed).any(|l| l.contains("export type L")), "alias head unchanged\n{added:?} {removed:?}");
    assert!(removed.iter().any(|l| l == "L: { kind: \"b\"; y: number }"), "renamed field keeps its - line\n{removed:?}");
    assert!(!widens("L: { a: string }", "L: { a: string } |"), "suffix differs");
    assert!(!widens("L: { a: string }", "L: { a: stringy }"), "field changed, not appended");
}

#[test]
fn union_growth_is_plus_lines_only() {
    let plus = |old: &str, new: &str, line: &str| {
        assert_eq!(changes(old, new), (vec![line.to_string()], vec![]), "{old} -> {new}");
    };
    // Multi-line, a member per line, docs between.
    let topic = "export type LogTopic = \n/** a */\n\"general\" | \n\"link\";\n";
    plus(topic, "export type LogTopic = \n/** a */\n\"general\" | \n\"link\" | \n/** b */\n\"write_failures\";\n", "LogTopic: \"write_failures\"");
    assert_eq!(shape_of(topic), ["LogTopic: export type LogTopic =", "LogTopic: \"general\"", "LogTopic: \"link\""]);
    // One line.
    let cause = "export type OutdatedCause = \"rules\" | \"settings\";\n";
    plus(cause, "export type OutdatedCause = \"rules\" | \"settings\" | \"files\";\n", "OutdatedCause: \"files\"");
    assert_eq!(shape_of(cause), ["OutdatedCause: export type OutdatedCause =", "OutdatedCause: \"rules\"", "OutdatedCause: \"settings\""]);
    // Two members on one line of a multi-line union.
    let word = "export type W = \n\"fair\" | \"imprecise\" | \n\"good\";\n";
    assert_eq!(shape_of(word), ["W: export type W =", "W: \"fair\"", "W: \"imprecise\"", "W: \"good\""]);
    plus(word, "export type W = \n\"fair\" | \"imprecise\" | \"poor\" | \n\"good\";\n", "W: \"poor\"");
    // A field already a union gains a member: tagged with its field.
    plus("export type E = {\n  data: A | B;\n};\n", "export type E = {\n  data: A | B | C;\n};\n", "E: data: | C");
    // A one-line object variant with a nullable field is one member.
    assert_eq!(shape_of("export type K = { kind: \"x\"; e: string | null } |\n{ kind: \"y\" };\n")[1], "K: { kind: \"x\"; e: string | null }");
}

#[test]
fn union_member_removal_keeps_its_minus_line() {
    let minus = |old: &str, new: &str, line: &str| {
        let (_, removed) = changes(old, new);
        assert!(removed.iter().any(|r| r == line), "{old} -> {new}: no - {line} in {removed:?}");
    };
    let topic = "export type T =\n\"general\" |\n\"link\";\n";
    minus(topic, "export type T =\n\"general\";\n", "T: \"link\"");
    minus(topic, "export type T =\n\"general\" |\n\"links\";\n", "T: \"link\"");
    // A member moved from one field's union to another's in the same type.
    minus("export type E = {\na: X | Y;\nb: Z | null;\n};\n", "export type E = {\na: X | null;\nb: Z | Y;\n};\n", "E: a: | Y");
    // A field changed inside a one-line object variant.
    minus("export type L = { kind: \"a\"; x: string } |\n{ kind: \"b\" };\n", "export type L = { kind: \"a\"; x: number } |\n{ kind: \"b\" };\n", "L: { kind: \"a\"; x: string }");
    // A | inside a string literal is no member boundary.
    assert_eq!(shape_of("export type S = \"a|b\";\n"), ["S: export type S = \"a|b\""]);
    minus("export type S = \"a|b\" | \"c\";\n", "export type S = \"a\" | \"b\" | \"c\";\n", "S: \"a|b\"");
    // One type widened to a union is a retype, null included.
    minus("export type P = {\nresult: NodProgress;\n};\n", "export type P = {\nresult: NodProgress | ValidationProgress;\n};\n", "P: result: NodProgress");
    minus("export type P = {\nx: number;\n};\n", "export type P = {\nx: number | null;\n};\n", "P: x: number");
    minus("export type Q = A;\n", "export type Q = A | B;\n", "Q: export type Q = A");
    // Two variants swapping null between their v fields: the members are tagged, so the sides differ.
    let (added, removed) = changes(
        "export type V =\n{\nv: string | null;\n} |\n{\nv: number;\n};\n",
        "export type V =\n{\nv: string;\n} |\n{\nv: number | null;\n};\n",
    );
    assert!(!added.is_empty() && !removed.is_empty(), "{added:?} {removed:?}");
}

#[test]
fn a_reorder_is_not_a_shape_change() {
    let old = "export type T =\n\"a\" |\n\"b\";\nexport type O = {\nx: number;\ny: string;\n};\nexport type S = \"p\" | \"q\";\n";
    let new = "export type T =\n\"b\" |\n\"a\";\nexport type O = {\ny: string;\nx: number;\n};\nexport type S = \"q\" | \"p\";\n";
    assert_ne!(shape_of(old), shape_of(new), "the lines are reordered");
    assert_eq!(changes(old, new), (vec![], vec![]));
    assert!(!reshaped(old, new), "same test as the bless diff");
    assert!(nothing_to_bless(reshaped(old, new), false, None), "contract.ts rewritten, VERSION unchanged");
}

#[test]
fn a_nested_move_is_a_shape_change() {
    let status = "export type C = {\nresult: {\nevidence: {\nb: number | null;\ne: string | null;\n} & R;\n} & S;\n};\n";
    let moved = "export type C = {\nresult: {\nevidence: {\nb: number | null;\n} & R;\ne: string | null;\n} & S;\n};\n";
    let analysed = "export type A = {\nd?: {\nerror: string;\n} | D;\nf?: {\n} | F;\n};\n";
    let to_f = "export type A = {\nd?: {\n} | D;\nf?: {\nerror: string;\n} | F;\n};\n";
    let variants = "export type V =\n{\nx: number;\n} |\n{\ny: string;\n};\n";
    let swapped = "export type V =\n{\nx: number;\ny: string;\n} |\n{\n};\n";
    let (added, removed) = changes(status, moved);
    assert_eq!(added, ["C.result: e: | null", "C.result: e: | string"]);
    assert_eq!(removed, ["C.result.evidence: e: | null", "C.result.evidence: e: | string"]);
    let v = |s: &str| ProtocolVersion::parse(s).unwrap();
    // Closer suffixes swapped or moved between sibling nests: a retype of each field.
    let suffixed = "export type A = {\nd?: {\nerror: string;\n} | D;\nf?: {\nerror: string;\n} | F;\n};\n";
    let suffix_swap = "export type A = {\nd?: {\nerror: string;\n} | F;\nf?: {\nerror: string;\n} | D;\n};\n";
    let (array, array_moved) = ("export type A = {\nd: {\nx: number;\n}[];\nf: {\nx: number;\n};\n};\n", "export type A = {\nd: {\nx: number;\n};\nf: {\nx: number;\n}[];\n};\n");
    assert_eq!(changes(suffixed, suffix_swap).1, ["A.d: D", "A.f: F"]);
    for (old, new) in [(status, moved), (analysed, to_f), (variants, swapped), (suffixed, suffix_swap), (array, array_moved)] {
        let (_, removed) = changes(old, new);
        assert!(!removed.is_empty() && reshaped(old, new), "{new}: {removed:?}");
        let b = Bless { head: Some(v("77")), file: v("77"), head_contract: old, committed: old, rendered: new };
        assert!(bless_plan(&b, Some("additive")).unwrap_err().contains(&format!("{CHANGE}=breaking")));
    }
    // One-line closers and openers keep the path: `} }) & { .. }` pops two.
    let one = "export type O = {\na: ({ b: {\nc: number;\n} }) & { d?: never };\ne: string;\n};\n";
    assert_eq!(shape_of(one)[2..5], ["O.a.#0: c: number".to_string(), "O.a: } }) & { d?: never }".into(), "O: e: string".into()]);
}

#[test]
fn a_removal_cannot_be_declared_additive() {
    let v = |s: &str| ProtocolVersion::parse(s).unwrap();
    let at_77 = "export type A = {\nx: number,\ny: string,\n};\n";
    let b = Bless {
        head: Some(v("77")),
        file: v("77"),
        head_contract: at_77,
        committed: at_77,
        rendered: "export type A = {\nx: number,\n};\n",
    };
    for change in [None, Some("additive")] {
        let err = bless_plan(&b, change).unwrap_err();
        assert!(err.contains(&format!("{CHANGE}=breaking")) && err.contains("\n- A: y: string"), "{err}");
    }
    assert_eq!(bless_plan(&b, Some("breaking")), Ok(v("78.0")));
    let grown = Bless { rendered: "export type A = {\nx: number,\ny: string,\nz: boolean,\n};\n", ..b };
    assert_eq!(bless_plan(&grown, None), Ok(v("77.1")), "+ lines only: minor, no kind");
}

#[test]
fn a_shape_back_at_head_names_the_restore() {
    let v = |s: &str| ProtocolVersion::parse(s).unwrap();
    let (at_77, at_77_1) = ("export type A = {\nx: number,\n};\n", "export type A = {\nx: number,\ny: string,\n};\n");
    let restore = "git checkout HEAD -- app/protocol/";
    // Pending 77.1, shape reverted to HEAD's contract, no kind: nothing a controller sees moved.
    let b = Bless { head: Some(v("77")), file: v("77.1"), head_contract: at_77, committed: at_77_1, rendered: at_77 };
    assert!(bless_plan(&b, None).unwrap_err().contains(restore));
    // No pending VERSION: nothing to restore.
    let b = Bless { head: Some(v("77")), file: v("77"), head_contract: at_77, committed: at_77, rendered: at_77 };
    assert!(!bless_plan(&b, None).unwrap_err().contains(restore));
}

/// A member sampled only as `[]` or only as null would bless `unknown[]` or bare `null`: the contract would lie about its type.
#[test]
fn every_line_member_has_a_sampled_type() {
    let mut untyped = Vec::new();
    for (kind, shape) in merged() {
        shape.untyped(&type_name(kind), &mut untyped);
    }
    assert!(untyped.is_empty(), "sampled without a type: {untyped:?}; give one sample a non-empty array / a non-null (Some) value");
}

#[test]
fn null_only_array_items_are_untyped() {
    let mut shape = Shape::default();
    shape.add(&serde_json::json!({ "x": [null], "y": ["s"] }));
    let mut untyped = Vec::new();
    shape.untyped("T", &mut untyped);
    assert_eq!(untyped, ["T.x[]"]);
}

/// Production code outside protocol.rs builds no JSON object: every shape is a builder the samples reach.
#[test]
fn every_line_is_built_in_protocol_rs_and_sampled() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/bin/gazedeck");
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name == "protocol.rs" || name == "contract.rs" || name.ends_with("tests.rs") || name == "dto_samples.rs" {
            continue;
        }
        let src = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
        let production = src.split("#[cfg(test)]\nmod tests {").next().unwrap();
        assert!(!production.contains("json!("), "{name} builds a JSON object: add a builder to protocol.rs and a sample here");
    }
    let protocol = std::fs::read_to_string(dir.join("protocol.rs")).unwrap().replace("\r\n", "\n");
    let production = protocol.split("#[cfg(test)]\nmod tests {").next().unwrap();
    let this = std::fs::read_to_string(dir.join("contract.rs")).unwrap();
    let builders: Vec<&str> = production
        .split("fn ")
        .skip(1)
        .filter_map(|s| s.split(['(', '<']).next())
        .filter(|n| n.ends_with("_line") || n.ends_with("_answer") || n.ends_with("_row"))
        .collect();
    assert!(builders.len() > 15, "{builders:?}");
    for b in builders {
        let sampled = this.contains(&format!("protocol::{b}(")) || this.contains(&format!("protocol::{b}_of("));
        assert!(sampled, "protocol::{b} (or its `_of` form) has no sample in samples()");
    }
}
