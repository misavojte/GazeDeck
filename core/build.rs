//! Two jobs: record the build's commit for report provenance, and refuse to
//! build the x86 software decoder without its assembly.
//!
//! Build commit (`recording_format::build_commit`): `GAZEDECK_BUILD_COMMIT` set and
//! non-empty wins (source `env`). Else GazeDeck's own checkout: the git
//! toplevel must hold this very `core/build.rs` (canonical paths compared on
//! both sides), so a source tree inside another repository records nothing.
//! Then `HEAD` (40 hex), `-dirty` when tracked files under `src` or `build.rs`
//! differ from it (source `git`). Any git failure records nothing (source
//! `none`). Watched, each only when it exists (cargo reruns forever on a
//! missing path): `HEAD` and this worktree's reflog `logs/HEAD`, which git
//! appends to on every move of this worktree's HEAD, a commit on a packed-only
//! branch included, and the branch's loose ref when it exists (a commit with
//! reflogs off). With neither: `refs/heads` and `packed-refs` (shared by
//! every worktree: a commit there then reruns this script). Never the index. `src` and `build.rs` for the
//! dirty mark.
//!
//! `openh264-sys2` assembles OpenH264's SIMD kernels through `nasm`. When
//! `nasm` is missing it prints one line into a build log nobody reads and
//! links the C-only decoder — 2–3× slower per frame, indistinguishable at
//! runtime. This
//! turns that into a build error naming the package to install. The lookup
//! mirrors `nasm-rs`'s own (`NASM` env var, else `nasm` on `PATH`), so a
//! build that passes here is one where the sys crate finds the assembler
//! too. `OPENH264_NO_ASM=1` opts out on purpose, as it does in the sys crate.
//!
//! aarch64 is deliberately not covered: the crate has no assembly path there
//! at all (upstream's NEON kernels exist and are never assembled), and macOS decodes in VideoToolbox.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    build_commit();
    nasm_check();
}

fn build_commit() {
    for var in ["GAZEDECK_BUILD_COMMIT", "GIT_DIR", "GIT_WORK_TREE"] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    println!("cargo:rerun-if-changed=src");
    // The offline reports carry this stamp too (`gazedeck-analysis` re-exports it): an uncommitted edit there is as dirty as one here.
    println!("cargo:rerun-if-changed=../analysis/src");
    println!("cargo:rerun-if-changed=build.rs");
    let (commit, source) = match std::env::var("GAZEDECK_BUILD_COMMIT") {
        Ok(v) if !v.trim().is_empty() => (v.trim().to_string(), "env"),
        _ => match git_commit() {
            Some(c) => (c, "git"),
            None => (String::new(), "none"),
        },
    };
    if !commit.is_empty() {
        println!("cargo:rustc-env=GAZEDECK_BUILD_COMMIT={commit}");
    }
    println!("cargo:rustc-env=GAZEDECK_BUILD_COMMIT_SOURCE={source}");
}

fn git(manifest: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(manifest).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8(out.stdout).ok()?.trim().to_string())
}

fn git_commit() -> Option<String> {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR")?);
    let top = git(&manifest, &["rev-parse", "--show-toplevel"])?;
    let ours = std::fs::canonicalize(Path::new(&top).join("core").join("build.rs")).ok()?;
    if ours != std::fs::canonicalize(manifest.join("build.rs")).ok()? {
        return None;
    }
    let head = git(&manifest, &["rev-parse", "HEAD"])?;
    if head.len() != 40 || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    // `--git-path` may print a path relative to `core/`: join it onto the
    // manifest directory before the existence check and the watch line.
    let git_path = |p: &str| git(&manifest, &["rev-parse", "--git-path", p]).map(|g| manifest.join(g));
    let watch = |p: &Path| {
        if p.exists() {
            println!("cargo:rerun-if-changed={}", p.display());
            true
        } else {
            false
        }
    };
    if let Some(p) = git_path("HEAD") {
        watch(&p);
    }
    // Both, when they exist: the reflog alone misses a commit made with
    // reflogs turned off, the loose ref alone misses one on a packed branch.
    let reflog = git_path("logs/HEAD").is_some_and(|p| watch(&p));
    let loose = git(&manifest, &["symbolic-ref", "-q", "HEAD"])
        .and_then(|r| git_path(&r))
        .is_some_and(|p| watch(&p));
    if !reflog && !loose {
        for p in ["refs/heads", "packed-refs"] {
            if let Some(p) = git_path(p) {
                watch(&p);
            }
        }
    }
    let status = git(
        &manifest,
        &["--no-optional-locks", "status", "--porcelain", "--untracked-files=no", "--", "src", "build.rs", "../analysis/src"],
    )?;
    Some(if status.is_empty() { head } else { format!("{head}-dirty") })
}

fn nasm_check() {
    println!("cargo:rerun-if-env-changed=OPENH264_NO_ASM");
    println!("cargo:rerun-if-env-changed=NASM");
    println!("cargo:rerun-if-env-changed=PATH");

    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if !matches!(arch.as_str(), "x86" | "x86_64") || std::env::var_os("OPENH264_NO_ASM").is_some() {
        return;
    }
    if let Some(nasm) = std::env::var_os("NASM") {
        if std::path::Path::new(&nasm).is_file() {
            return;
        }
    }
    let on_path = std::env::var_os("PATH")
        .map(|p| {
            std::env::split_paths(&p)
                .any(|d| d.join("nasm").is_file() || d.join("nasm.exe").is_file())
        })
        .unwrap_or(false);
    if on_path {
        return;
    }
    panic!(
        "gazedeck-core: `nasm` was not found. Without it openh264-sys2 silently builds the C-only \
         H.264 decoder, 2-3x slower per frame with nothing at runtime to tell you. Install it \
         (`winget install nasm` then reopen the shell, `apt install nasm`, `brew install nasm`) \
         or point NASM at the executable; set OPENH264_NO_ASM=1 to build the slow decoder on \
         purpose."
    );
}
