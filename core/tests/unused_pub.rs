//! A `pub fn` somebody calls.
//!
//! rustc's `dead_code` lint does not see a `pub` item of a library: a caller could be in
//! another crate. Here every crate is in the workspace, so this test checks it instead. It
//! lists every `pub fn` in `core/src`, `app/src` and `tauri/src`, and fails on one whose name
//! appears nowhere else in the workspace's Rust code (any crate, tests, examples and benches
//! count; comments do not).
//!
//! A name match is a heuristic: a dead `fn len` hides behind every other `len`. It misses
//! dead code, it never flags live code.
//!
//! A **ratchet**: `KNOWN_UNUSED_PUB` (as
//! `path::name`) only shrinks, and an entry that has a caller again fails as stale. The way
//! out of a failure is to delete the function, or to land it with its caller.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const KNOWN_UNUSED_PUB: &[&str] = &[];

/// Where definitions are collected: production files of the three crates
/// (`support/production_files.rs`; test-gated modules hold no definitions that need callers).
const DEFINED_IN: &[&str] = &["core/src", "analysis/src", "app/src", "tauri/src"];

/// Where uses are counted: every Rust file of the workspace.
const USED_IN: &[&str] = &["core", "analysis", "app", "tauri/src", "tools"];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

#[path = "support/production_files.rs"]
mod production_files;
use production_files::production_files;

/// Every Rust file under `dir`, test code included, on purpose: uses are counted here, and a
/// `pub fn` a test calls has a caller. Definitions come from `production_files` instead.
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if !matches!(path.file_name().and_then(|n| n.to_str()), Some("target" | "node_modules" | "gen")) {
                rust_files(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn rel(p: &Path) -> String {
    p.strip_prefix(repo()).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

/// The line without a trailing `//` comment (one outside a string literal).
fn code_part(line: &str) -> &str {
    let b = line.as_bytes();
    let mut in_str = false;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' if in_str => i += 1,
            b'"' if !(i > 0 && b[i - 1] == b'\'' && b.get(i + 1) == Some(&b'\'')) => in_str = !in_str,
            b'/' if !in_str && b.get(i + 1) == Some(&b'/') => return &line[..i],
            _ => {}
        }
        i += 1;
    }
    line
}

fn words(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|w| !w.is_empty())
}

/// `pub fn name`, `pub const fn`, `pub async fn`, `pub unsafe fn`; not `pub(crate)`, which
/// rustc already checks.
fn pub_fn_name(line: &str) -> Option<&str> {
    let mut rest = line.trim_start().strip_prefix("pub ")?;
    for q in ["const ", "async ", "unsafe ", "extern \"C\" "] {
        rest = rest.strip_prefix(q).unwrap_or(rest);
    }
    let rest = rest.strip_prefix("fn ")?;
    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
    Some(&rest[..end]).filter(|n| !n.is_empty() && *n != "main")
}

#[test]
fn every_pub_fn_has_a_caller() {
    let root = repo();
    let mut used = Vec::new();
    for dir in USED_IN {
        rust_files(&root.join(dir), &mut used);
    }
    assert!(used.len() > 100, "found only {} Rust files under {USED_IN:?}", used.len());
    // Both sets are `repo().join(..)` plus read_dir children, never canonicalised: `Path`
    // equality compares components, so the same file is the same key on both sides.
    let def_files: BTreeSet<PathBuf> = DEFINED_IN.iter().flat_map(|d| production_files(&root.join(d))).collect();
    assert!(!def_files.is_empty(), "no production files under {DEFINED_IN:?}");
    assert!(
        used.iter().any(|p| def_files.contains(p)),
        "no used file is a definition file: the two path sets differ in form"
    );

    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    let mut defined: Vec<(String, usize, String)> = Vec::new();
    for path in &used {
        let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let file = rel(path);
        let is_def_file = def_files.contains(path);
        for (i, line) in text.lines().enumerate() {
            let code = code_part(line);
            for w in words(code) {
                *count.entry(w.to_owned()).or_default() += 1;
            }
            if is_def_file {
                if let Some(name) = pub_fn_name(code) {
                    defined.push((file.clone(), i + 1, name.to_owned()));
                }
            }
        }
    }
    assert!(defined.len() > 200, "found only {} pub fns under {DEFINED_IN:?}", defined.len());

    let known: BTreeSet<&str> = KNOWN_UNUSED_PUB.iter().copied().collect();
    let mut fresh = Vec::new();
    let mut seen_known = BTreeSet::new();
    for (file, line, name) in &defined {
        if count.get(name).copied().unwrap_or(0) > 1 {
            continue;
        }
        let key = format!("{file}::{name}");
        if known.contains(key.as_str()) {
            seen_known.insert(key);
        } else {
            fresh.push(format!("{file}:{line} pub fn `{name}`"));
        }
    }
    let stale: Vec<&&str> = known.iter().filter(|k| !seen_known.contains(**k)).collect();
    assert!(
        fresh.is_empty(),
        "pub fn with no caller anywhere in the workspace (comments do not count); delete it, or land it with its caller:\n  {}",
        fresh.join("\n  ")
    );
    assert!(stale.is_empty(), "KNOWN_UNUSED_PUB entries that have a caller now or are gone; remove them: {stale:?}");
}

#[test]
fn the_scan_sees_a_dead_fn_and_ignores_comments() {
    assert_eq!(pub_fn_name("    pub async fn rename_device_label(&self)"), Some("rename_device_label"));
    assert_eq!(pub_fn_name("pub const fn max(a: u8)"), Some("max"));
    assert_eq!(pub_fn_name("pub(crate) fn inner()"), None);
    assert_eq!(pub_fn_name("pub fn main()"), None);
    assert_eq!(code_part("let x = f(); // calls g()"), "let x = f(); ");
    assert_eq!(code_part(r#"let url = "http://x"; // y"#), r#"let url = "http://x"; "#);
    assert_eq!(code_part("let q = '\"'; // z"), "let q = '\"'; ");
}
