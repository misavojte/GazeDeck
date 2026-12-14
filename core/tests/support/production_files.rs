//! Which `.rs` files under a source folder are production code: the file selection the
//! structure scans share, as `production_code.rs` is their item stripping.
//!
//! Every scan of production code includes this file with
//! `#[path = "support/production_files.rs"] mod production_files;`: `atomic_writes`,
//! `layering`, `hot_path` (clock reads, stderr writers), `vendor_isolation`, `unused_pub`
//! (definitions), `shell_commands`, `code_layout` (review budget). Scans of every file on
//! purpose keep their own walker: `unused_pub` uses (a test caller is a caller) and the
//! `code_layout` shape rules (a reader navigates test folders too). Skipping test files by
//! name only would count a module its parent declares `#[cfg(test)] mod x;`
//! (`app/src/offline/dto_samples/`, `analysis/src/golden.rs`) as production: `layering`
//! would read the dto_samples catalogue as the app layer reaching `vision`.
//!
//! Test code: `tests.rs`, `<parent>_tests.rs` (the layout rules' names), and every module
//! declared under a bare `#[cfg(test)]` line in its parent, file or folder (with everything
//! under that folder). Any other name is production: `test_card.rs` counts unless gated.
//! The declaration scan is a line scan: `#[cfg(any(test, ..))]`, a comment after `mod x;`
//! or a doc comment between the attribute and `mod` is not recognised. Such a module then
//! counts as production, so a scan fails loud instead of hiding code.

use std::path::{Path, PathBuf};

/// The engine's production files as `(relative name, path)`, sorted: `core/src` as it is,
/// and `analysis/src` (crate `gazedeck-analysis`)
/// under `analysis/`. A list entry of a structure test names an analysis file by that
/// prefix, and every scan of the engine covers it.
#[allow(dead_code)]
pub fn engine_production_files(repo: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for (src, prefix) in [("core/src", ""), ("analysis/src", "analysis/")] {
        let root = repo.join(src);
        for f in production_files(&root) {
            let rel = f.strip_prefix(&root).expect("under its root").to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
            out.push((format!("{prefix}{rel}"), f));
        }
    }
    out.sort();
    out
}

/// Production `.rs` files under `src`, sorted. Panics naming the folder when `src` or a
/// folder under it cannot be read, so a moved root fails its scan instead of passing empty.
pub fn production_files(src: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    walk(src, &[], &mut all);
    let gated: Vec<PathBuf> = all
        .iter()
        .flat_map(|f| {
            test_gated_modules(f, &std::fs::read_to_string(f).expect("source file reads"))
        })
        .collect();
    let mut out = Vec::new();
    walk(src, &gated, &mut out);
    out.sort();
    out
}

/// `.rs` files under `dir`, minus test files by name and every path in `gated`
/// (a gated folder is skipped whole).
fn walk(dir: &Path, gated: &[PathBuf], out: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("source folder {} unreadable: {e}", dir.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|e| panic!("entry in {} unreadable: {e}", dir.display()));
        let path = entry.path();
        if gated.contains(&path) {
            continue;
        }
        if path.is_dir() {
            walk(&path, gated, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name == "tests.rs" || name.ends_with("_tests.rs") {
                continue;
            }
            out.push(path);
        }
    }
}

/// Files and folders that `source` (the file at `parent`) declares as `#[cfg(test)] mod x;`,
/// any visibility, other attributes allowed between: `x.rs` and `x/`, or the `#[path]` target.
/// Inline `mod x { }` is ignored: `production_code` strips it.
pub fn test_gated_modules(parent: &Path, source: &str) -> Vec<PathBuf> {
    let here = parent.parent().unwrap_or(Path::new("")).to_path_buf();
    let stem = parent
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dir = if matches!(stem.as_str(), "mod" | "lib" | "main") {
        here.clone()
    } else {
        here.join(&stem)
    };
    let mut out = Vec::new();
    let mut gated = false;
    let mut path_attr: Option<String> = None;
    for line in source.lines().map(str::trim) {
        if line == "#[cfg(test)]" {
            gated = true;
            continue;
        }
        if line.starts_with("#[") {
            if let Some(rest) = line.strip_prefix("#[path = \"") {
                path_attr = rest.strip_suffix("\"]").map(str::to_owned);
            }
            continue;
        }
        if gated {
            let decl = ["pub(crate) ", "pub(super) ", "pub "]
                .iter()
                .find_map(|v| line.strip_prefix(v))
                .unwrap_or(line);
            if let Some(name) = decl.strip_prefix("mod ").and_then(|r| r.strip_suffix(';')) {
                match path_attr.take() {
                    Some(p) => out.push(here.join(p)),
                    None => {
                        out.push(dir.join(format!("{name}.rs")));
                        out.push(dir.join(name));
                    }
                }
            }
        }
        gated = false;
        path_attr = None;
    }
    out
}
