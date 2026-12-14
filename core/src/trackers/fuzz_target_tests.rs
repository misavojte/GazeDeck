use super::*;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn fuzz_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../fuzz")
}

/// `(file name, bytes)` of every seed of `t`, sorted.
fn seeds(t: FuzzTarget) -> Vec<(String, Vec<u8>)> {
    let dir = fuzz_dir().join("seeds").join(t.name());
    let mut out: Vec<(String, Vec<u8>)> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| {
            let path = e.expect("dir entry").path();
            let name = path.file_name().expect("file name").to_string_lossy().into_owned();
            (name, std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
        })
        .collect();
    out.sort();
    out
}

fn names_in(dir: &Path, keep: impl Fn(&Path) -> Option<String>) -> BTreeSet<String> {
    std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .filter_map(|e| keep(&e.expect("dir entry").path()))
        .collect()
}

/// A crash input copied into `fuzz/seeds/<target>/` fails here until fixed: the fuzz crate is never built in the gate.
#[test]
fn every_target_replays_its_seeds() {
    let mut panicked = Vec::new();
    for t in FuzzTarget::ALL {
        let seeds = seeds(t);
        assert!(!seeds.is_empty(), "fuzz/seeds/{} has no seed", t.name());
        for (name, bytes) in seeds {
            if std::panic::catch_unwind(|| t.run(&bytes)).is_err() {
                panicked.push(format!("fuzz/seeds/{}/{name}", t.name()));
            }
        }
    }
    assert!(panicked.is_empty(), "seeds panicked: {panicked:?}");
}

/// Seeds that reach the accepting path, so the fuzzer starts past each parser's refusals.
#[test]
fn every_target_has_an_accepted_seed() {
    let mut refused = Vec::new();
    for t in FuzzTarget::ALL {
        let mut accepted = 0;
        for (name, bytes) in seeds(t) {
            if name.starts_with("reject_") {
                continue;
            }
            if t.run(&bytes) {
                accepted += 1;
            } else {
                refused.push(format!("fuzz/seeds/{}/{name}", t.name()));
            }
        }
        assert!(accepted > 0 || !refused.is_empty(), "fuzz/seeds/{} has no seed without the reject_ prefix", t.name());
    }
    assert!(refused.is_empty(), "seeds not named reject_* were refused: {refused:?}");
}

/// `[[bin]]` `(name, path)` pairs of `fuzz/Cargo.toml`.
fn manifest_bins(manifest: &str) -> Vec<(String, String)> {
    let value = |line: &str, key: &str| -> Option<String> {
        let (k, v) = line.split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"').to_string())
    };
    let mut bins = Vec::new();
    for block in manifest.split("[[bin]]").skip(1) {
        let block = block.split("\n[").next().unwrap_or("");
        let name = block.lines().find_map(|l| value(l, "name")).expect("[[bin]] without name");
        let path = block.lines().find_map(|l| value(l, "path")).expect("[[bin]] without path");
        bins.push((name, path));
    }
    bins
}

/// The fuzz crate is outside the workspace and never compiled in the gate, so its bins, manifest and seed folders are checked against `FuzzTarget::ALL` here.
#[test]
fn bins_and_seed_dirs_match_targets() {
    let dir = fuzz_dir();
    let targets: BTreeSet<String> = FuzzTarget::ALL.iter().map(|t| t.name().to_string()).collect();

    let sources = names_in(&dir.join("fuzz_targets"), |p| {
        assert!(p.extension().is_some_and(|e| e == "rs"), "stray non-.rs entry in fuzz/fuzz_targets: {}", p.display());
        Some(p.file_stem()?.to_string_lossy().into_owned())
    });
    assert_eq!(sources, targets, "fuzz/fuzz_targets/*.rs vs FuzzTarget::ALL");

    let seed_dirs = names_in(&dir.join("seeds"), |p| {
        if !p.is_dir() {
            return None;
        }
        Some(p.file_name()?.to_string_lossy().into_owned())
    });
    assert_eq!(seed_dirs, targets, "fuzz/seeds/* vs FuzzTarget::ALL");

    let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).expect("fuzz/Cargo.toml");
    let bins = manifest_bins(&manifest);
    let bin_names: BTreeSet<String> = bins.iter().map(|(n, _)| n.clone()).collect();
    assert_eq!(bins.len(), bin_names.len(), "duplicate [[bin]] name in fuzz/Cargo.toml");
    assert_eq!(bin_names, targets, "fuzz/Cargo.toml [[bin]] names vs FuzzTarget::ALL");
    for (name, path) in &bins {
        assert_eq!(path, &format!("fuzz_targets/{name}.rs"), "fuzz/Cargo.toml [[bin]] {name}");
    }

    for t in FuzzTarget::ALL {
        let file = dir.join("fuzz_targets").join(format!("{}.rs", t.name()));
        let body = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        let call = format!("FuzzTarget::{t:?}.run(");
        assert_eq!(body.matches("FuzzTarget::").count(), 1, "{} must name exactly one FuzzTarget", file.display());
        assert!(body.contains(&call), "{} must call {call}", file.display());
    }
}
