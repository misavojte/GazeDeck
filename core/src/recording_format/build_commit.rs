//! `build_commit`, `BuildCommitSource`: which build of GazeDeck wrote a file.
//! The git commit of GazeDeck's own checkout at build time, `-dirty` when tracked files under
//! `core/src` or `core/build.rs` differed; `GAZEDECK_BUILD_COMMIT` when set; `None` when no
//! checkout was found (tarball, tree inside another repo, no git). `None` means "not recorded",
//! never "clean". Set by `core/build.rs`, read at compile time (the cwd never enters). Written as
//! manifest `software.build_commit` and in the offline reports (`analysis::provenance`).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildCommitSource {
    Git,
    Env,
    None,
}

impl BuildCommitSource {
    /// Anything but the build script's known values (unset included) is `None`.
    #[must_use]
    pub fn parse(s: Option<&str>) -> Self {
        match s {
            Some("git") => Self::Git,
            Some("env") => Self::Env,
            _ => Self::None,
        }
    }
}

#[must_use]
pub fn build_commit_source() -> BuildCommitSource {
    BuildCommitSource::parse(option_env!("GAZEDECK_BUILD_COMMIT_SOURCE"))
}

/// `None` whenever the source is `None` or the value is empty: a report never holds a guess.
#[must_use]
pub fn commit_for(source: BuildCommitSource, value: Option<&'static str>) -> Option<&'static str> {
    match source {
        BuildCommitSource::None => None,
        BuildCommitSource::Git | BuildCommitSource::Env => value.filter(|v| !v.is_empty()),
    }
}

#[must_use]
pub fn build_commit() -> Option<&'static str> {
    commit_for(build_commit_source(), option_env!("GAZEDECK_BUILD_COMMIT"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_none_records_no_commit() {
        assert_eq!(BuildCommitSource::parse(None), BuildCommitSource::None);
        assert_eq!(BuildCommitSource::parse(Some("garbage")), BuildCommitSource::None);
        assert_eq!(commit_for(BuildCommitSource::None, Some("deadbeef")), None);
        assert_eq!(commit_for(BuildCommitSource::Git, Some("")), None);
        assert_eq!(commit_for(BuildCommitSource::Env, Some("deadbeef")), Some("deadbeef"));
        if build_commit_source() == BuildCommitSource::None {
            assert_eq!(build_commit(), None);
        }
    }

    /// The recorded sha is the checkout's HEAD at test time. Skips loudly when the commit came from
    /// `GAZEDECK_BUILD_COMMIT` or git is missing; fails when this is GazeDeck's checkout and
    /// nothing was recorded.
    #[test]
    fn build_commit_is_the_checkout_head() {
        if build_commit_source() == BuildCommitSource::Env {
            eprintln!("SKIP build_commit_is_the_checkout_head: GAZEDECK_BUILD_COMMIT overrode the commit");
            return;
        }
        let manifest = env!("CARGO_MANIFEST_DIR");
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .arg("-C")
                .arg(manifest)
                .args(args)
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        };
        let Some(top) = git(&["rev-parse", "--show-toplevel"]) else {
            eprintln!("SKIP build_commit_is_the_checkout_head: no git checkout found at test time");
            return;
        };
        let ours = std::fs::canonicalize(std::path::Path::new(&top).join("core").join("build.rs")).ok()
            == std::fs::canonicalize(std::path::Path::new(manifest).join("build.rs")).ok();
        if !ours {
            eprintln!("SKIP build_commit_is_the_checkout_head: the git toplevel is not GazeDeck's checkout");
            assert_eq!(build_commit(), None, "a foreign repository's HEAD is never recorded");
            return;
        }
        let head = git(&["rev-parse", "HEAD"]).expect("HEAD resolves in GazeDeck's checkout");
        let commit = build_commit().expect("GazeDeck's own checkout records its commit");
        let sha = commit.strip_suffix("-dirty").unwrap_or(commit);
        assert_eq!(sha, head, "the build recorded another commit than HEAD");
        assert_eq!(sha.len(), 40);
    }
}
