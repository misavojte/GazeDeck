//! No production file in `core/src` or `app/src` replaces a file with a bare writer.
//!
//! A bare `fs::write`, `File::create` or `OpenOptions` with `truncate(true)` tears the file when
//! the process dies between its truncate and its last byte; `write_atomically` (temp file, then
//! rename) cannot. Profiles, the calibration cache, `manifest.json` and
//! `footer.json` go through it. What still writes bare is listed here, by file and count, with
//! the reason. The list shrinks, never grows: a count that rises (a new writer), a count that
//! falls (a stale entry) and an unlisted file all fail.
//!
//! Test code is skipped as `support/production_files.rs` defines it: `tests.rs`,
//! `<parent>_tests.rs`, and any module its parent declares under `#[cfg(test)]`, file or folder.
//! This file also holds the walker's own tests, every structure scan's file selection.
//!
//! Appending stream writers (`OpenOptions` without `truncate`) are out of reach by design.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[path = "support/production_code.rs"]
mod production_code;
use production_code::production_code;

/// Which files are production code: the file selection the structure scans share.
#[path = "support/production_files.rs"]
mod production_files;
use production_files::{production_files, test_gated_modules};

/// (file under `core/src` or `app/src`, bare writers in its production code, why).
const KNOWN_BARE_WRITERS: &[(&str, usize, &str)] = &[
    ("recording_format/atomic_write.rs", 1, "the helper's own temp file"),
    ("recording/clock_sidecars.rs", 1, "written once at stop before footer.json; a missing footer flags a torn sidecar"),
    ("analysis/export/device_export.rs", 4, "export output, P57"),
    ("analysis/export/gaze_table.rs", 1, "export output, P57"),
    ("analysis/export/mp4_writer.rs", 1, "export output, P57"),
    ("analysis/export/plane_gaze_table.rs", 1, "export output, P57"),
    ("analysis/export/sample_csv.rs", 1, "export output, P57"),
    ("analysis/export/scene_frames.rs", 1, "export output, P57"),
];

/// Bare writers in `source`'s production code (comments and `#[cfg(test)]` items stripped).
fn bare_writers(path_for_errors: &str, source: &str) -> usize {
    let code = production_code(path_for_errors, source);
    ["fs::write(", "File::create(", "truncate(true)"].iter().map(|p| code.matches(p).count()).sum()
}

fn observed() -> BTreeMap<String, usize> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = BTreeMap::new();
    // `analysis/src` is named with its `analysis/` prefix (`engine_production_files`).
    for (crate_src, prefix) in [("core/src", ""), ("analysis/src", "analysis/"), ("app/src", "")] {
        let base = root.join(crate_src);
        let files = production_files(&base);
        for file in files {
            let source = std::fs::read_to_string(&file).expect("source file reads");
            let rel = format!("{prefix}{}", file.strip_prefix(&base).expect("under base").to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"));
            let n = bare_writers(&rel, &source);
            if n > 0 {
                found.insert(rel, n);
            }
        }
    }
    found
}

#[test]
fn config_and_contract_files_are_written_atomically() {
    let found = observed();
    let mut problems = Vec::new();
    for (file, n) in &found {
        match KNOWN_BARE_WRITERS.iter().find(|(f, _, _)| f == file) {
            None => problems.push(format!("{file}: {n} bare writer(s), not listed: use write_atomically")),
            Some((_, want, _)) if want < n => problems.push(format!("{file}: {n} bare writers, {want} listed: a new one")),
            Some((_, want, _)) if want > n => problems.push(format!("{file}: {n} bare writers, {want} listed: stale entry, lower it")),
            Some(_) => {}
        }
    }
    for (file, _, _) in KNOWN_BARE_WRITERS {
        if !found.contains_key(*file) {
            problems.push(format!("{file}: listed but has no bare writer: delete the entry"));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn a_bare_writer_after_a_mid_file_test_item_is_flagged() {
    let after_decl = "fn a() {}\n#[cfg(test)]\nmod tests;\nfn b() { std::fs::write(p, x).ok(); }\n";
    assert_eq!(bare_writers("x.rs", after_decl), 1);
    let truncating = "fn c() { OpenOptions::new().write(true).truncate(true).open(p); }\n";
    assert_eq!(bare_writers("y.rs", truncating), 1);
    let in_tests = "fn d() {}\n#[cfg(test)]\nmod t { fn e() { std::fs::write(p, x).ok(); } }\n";
    assert_eq!(bare_writers("z.rs", in_tests), 0);
    let appending = "fn f() { OpenOptions::new().append(true).open(p); }\n";
    assert_eq!(bare_writers("w.rs", appending), 0);
}

#[test]
fn test_gated_module_declarations_are_skipped() {
    let a = PathBuf::from("src").join("a");
    let in_mod = a.join("mod.rs");
    assert_eq!(test_gated_modules(&in_mod, "#[cfg(test)]
mod x;
"), vec![a.join("x.rs"), a.join("x")]);
    assert_eq!(
        test_gated_modules(&in_mod, "#[cfg(test)]
#[path = \"y_impl.rs\"]
pub(crate) mod y;
"),
        vec![a.join("y_impl.rs")]
    );
    assert!(test_gated_modules(&in_mod, "mod z;
").is_empty());
    assert!(test_gated_modules(&in_mod, "#[cfg(test)]
fn f() {}
mod w;
").is_empty());
    assert!(test_gated_modules(&in_mod, "#[cfg(test)]
mod t {
}
").is_empty());
    let foo = a.join("foo.rs");
    assert_eq!(test_gated_modules(&foo, "#[cfg(test)]
pub mod x;
"), vec![a.join("foo").join("x.rs"), a.join("foo").join("x")]);
}

#[test]
fn the_shared_walker_drops_every_test_gated_module_of_the_workspace() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    // (source root, gated files, gated folders, a production file the walk must keep)
    let cases: [(&str, &[&str], &[&str], &str); 4] = [
        ("core/src", &["core/src/device/conformance.rs", "core/src/trackers/mock_http.rs"], &[], "core/src/device/mod.rs"),
        ("analysis/src", &["analysis/src/golden.rs"], &[], "analysis/src/recorded_session.rs"),
        ("app/src", &["app/src/offline/test_recording.rs"], &["app/src/offline/dto_samples"], "app/src/offline/mod.rs"),
        ("tauri/src", &[], &["tauri/src/app/ts_export"], "tauri/src/app/commands.rs"),
    ];
    for (src, files, folders, kept) in cases {
        let found = production_files(&repo.join(src));
        assert!(found.contains(&repo.join(kept)), "{kept} missing from production_files({src})");
        for f in files {
            let p = repo.join(f);
            // Exists first: a renamed or moved fixture cannot pass vacuously.
            assert!(p.exists(), "{f} no longer exists; name its new path here");
            assert!(!found.contains(&p), "test-gated {f} counted as production");
        }
        for d in folders {
            let dir = repo.join(d);
            assert!(dir.is_dir(), "{d} no longer exists; name its new path here");
            // Component-wise, never a string match on display (Windows separators).
            let inside: Vec<_> = found.iter().filter(|p| p.starts_with(&dir)).collect();
            assert!(inside.is_empty(), "test-gated folder {d} counted as production: {inside:?}");
        }
    }
    assert!(repo.join("app/src/offline/dto_samples/catalogue.rs").exists());
    assert!(repo.join("core/src/trackers/mod.rs").exists());
    assert!(production_files(&repo.join("core/src")).contains(&repo.join("core/src/trackers/mod.rs")));
}

#[test]
#[should_panic(expected = "no_such_src")]
fn the_shared_walker_fails_on_a_missing_root() {
    production_files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("no_such_src"));
}

#[test]
fn the_shared_walker_keeps_a_test_prefixed_production_file() {
    let dir = std::env::temp_dir().join(format!("gazedeck_production_files_keeps_a_test_prefixed_file_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    std::fs::write(dir.join("lib.rs"), "mod test_card;
#[cfg(test)]
mod gated;
").expect("lib.rs");
    std::fs::write(dir.join("test_card.rs"), "pub fn f() {}
").expect("test_card.rs");
    std::fs::write(dir.join("gated.rs"), "").expect("gated.rs");
    let found = production_files(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(found, vec![dir.join("lib.rs"), dir.join("test_card.rs")], "ungated test_card.rs is production");
}
