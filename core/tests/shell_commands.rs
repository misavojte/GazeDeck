//! No Tauri command blocks the window's thread.
//!
//! Tauri 2 runs a non-`async` `#[tauri::command]` on the main thread, which paints the
//! window and forwards every `device:live_state` emit. File I/O there (`validation_complete`
//! reads up to 120 k rows) freezes the live view for seconds on a OneDrive sessions folder.
//!
//! Rule: every command is an `async fn` whose body awaits (the `GazeDeck` method runs
//! blocking work on the blocking pool), unless named below. `SYNC_BY_DESIGN` holds
//! commands touching only memory or the orchestrator lock, or with no `GazeDeck` behind.
//! `KNOWN_BLOCKING` holds sync commands doing file I/O that cannot move yet; it only
//! shrinks. `#[tauri::command(async)]` on a sync fn is a violation: it blocks a runtime
//! worker the device pipelines share. A stale entry in either list fails.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Sync by design: in memory or under the lock only, or no `GazeDeck` behind.
const SYNC_BY_DESIGN: &[(&str, &str)] = &[
    ("check_profile", "pure rules on the draft text, no GazeDeck"),
    ("check_start", "pure rules on the facts the client sends, no GazeDeck"),
    ("compute_default_validation_targets", "pure geometry, no GazeDeck"),
    ("forget_device", "registry entry under the lock"),
    ("get_active_profile", "a clone under the lock"),
    ("get_build_commit", "a compile-time constant"),
    ("get_analysis_run", "a clone under the lock"),
    ("open_analysis", "reads the active profile under the lock, spawns the run"),
    ("get_profile_problem", "a clone under the lock"),
    ("get_live_state", "a clone under the lock"),
    ("get_log_folder", "a clone under the lock"),
    ("get_system_status", "a snapshot under the lock"),
    ("mark", "a journal row append"),
    ("validation_cancel", "a journal row append, the capture dropped"),
    ("validation_nod_start", "a journal row append"),
    ("validation_start", "a journal row append, the capture armed"),
];

/// Sync commands doing file I/O under the orchestrator lock. Moving them needs
/// profile and settings I/O outside it first. Shrinks only.
const KNOWN_BLOCKING: &[(&str, &str)] = &[
    ("delete_profile", "profile file removed and settings written under the lock"),
    ("get_profiles", "every profile file parsed under the lock"),
    ("set_log_folder", "settings written under the lock"),
];

/// One `#[tauri::command]` as written.
struct Command {
    name: String,
    file: String,
    is_async: bool,
    async_attribute: bool,
    awaits: bool,
}

fn shell_src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tauri/src")
}

/// Production files of the shell (test-gated `app/ts_export/` dropped): `support/production_files.rs`.
#[path = "support/production_files.rs"]
mod production_files;
use production_files::production_files;

/// The source without `//` comments.
fn without_comments(source: &str) -> String {
    source
        .lines()
        .map(|line| match line.find("//") {
            Some(i) => &line[..i],
            None => line,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The text between the brace at `open` and its match.
fn block(code: &str, open: usize) -> &str {
    let mut depth = 0usize;
    for (i, c) in code[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &code[open + 1..open + i];
                }
            }
            _ => {}
        }
    }
    panic!("unbalanced braces after byte {open}");
}

fn commands() -> Vec<Command> {
    let root = shell_src();
    let files = production_files(&root);
    assert!(!files.is_empty(), "no production files under {}", root.display());
    let mut found = Vec::new();
    for file in files {
        let code = without_comments(&std::fs::read_to_string(&file).expect("readable"));
        let rel = file.strip_prefix(&root).unwrap_or(&file).display().to_string().replace('\\', "/");
        let mut from = 0;
        while let Some(at) = code[from..].find("#[tauri::command") {
            let attr_start = from + at;
            let attr_end = attr_start + code[attr_start..].find(']').expect("attribute closes");
            let attribute = &code[attr_start..=attr_end];
            let fn_at = attr_end + code[attr_end..].find("fn ").expect("a fn follows the attribute");
            let head = &code[attr_end..fn_at];
            let name: String =
                code[fn_at + 3..].chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            let open = fn_at + code[fn_at..].find('{').expect("the fn has a body");
            found.push(Command {
                name,
                file: rel.clone(),
                is_async: head.split_whitespace().any(|w| w == "async"),
                async_attribute: attribute.contains("async"),
                awaits: block(&code, open).contains(".await"),
            });
            from = open;
        }
    }
    found
}

fn names(list: &[(&str, &str)]) -> BTreeSet<String> {
    list.iter().map(|(n, _)| (*n).to_string()).collect()
}

#[test]
fn no_command_blocks_the_window_thread() {
    let all = commands();
    assert!(all.len() > 30, "the scan found only {} commands; is tauri/src where it was?", all.len());
    let sync_ok = names(SYNC_BY_DESIGN);
    let known = names(KNOWN_BLOCKING);
    let mut violations = Vec::new();
    for c in &all {
        let listed = sync_ok.contains(&c.name) || known.contains(&c.name);
        if c.async_attribute {
            violations.push(format!(
                "{} ({}): #[tauri::command(async)] runs its blocking work inline on a runtime worker; \
                 make the GazeDeck method async over the blocking pool",
                c.name, c.file
            ));
        } else if c.is_async && !c.awaits {
            violations.push(format!(
                "{} ({}): an async command that awaits nothing blocks a runtime worker; await the GazeDeck method",
                c.name, c.file
            ));
        } else if !c.is_async && !listed {
            violations.push(format!(
                "{} ({}): a sync command runs on the window's main thread; make it async over a GazeDeck \
                 method that uses the blocking pool, or list it in SYNC_BY_DESIGN with why it touches no file",
                c.name, c.file
            ));
        }
    }
    assert!(violations.is_empty(), "commands that block:\n{}", violations.join("\n"));
}

#[test]
fn the_sync_lists_name_only_sync_commands() {
    let all = commands();
    let mut stale = Vec::new();
    for (list, entries) in [("SYNC_BY_DESIGN", SYNC_BY_DESIGN), ("KNOWN_BLOCKING", KNOWN_BLOCKING)] {
        for (name, _) in entries {
            match all.iter().find(|c| c.name == *name) {
                None => stale.push(format!("{list}: {name} is no command any more")),
                Some(c) if c.is_async => stale.push(format!("{list}: {name} is async now")),
                Some(_) => {}
            }
        }
    }
    assert!(stale.is_empty(), "stale entries; delete them, the lists only shrink:\n{}", stale.join("\n"));
    let both: Vec<_> = names(SYNC_BY_DESIGN).intersection(&names(KNOWN_BLOCKING)).cloned().collect();
    assert!(both.is_empty(), "listed twice: {both:?}");
}
