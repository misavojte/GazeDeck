//! A generated file is committed; its test renders it fresh and compares.

use std::path::Path;

/// LF endings and one final newline: a CRLF checkout of a current file is current.
pub fn normalise(s: &str) -> String {
    let mut out = s.replace("\r\n", "\n");
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// `Ok` when `path` holds `rendered`; with `bless` writes it instead. The error names `bless_cmd`.
pub fn check_current(path: &Path, rendered: &str, bless: bool, bless_cmd: &str) -> Result<(), String> {
    let committed = std::fs::read_to_string(path).unwrap_or_default();
    if normalise(&committed) == normalise(rendered) {
        return Ok(());
    }
    if bless {
        return std::fs::write(path, normalise(rendered)).map_err(|e| format!("{}: {e}", path.display()));
    }
    Err(format!("{} is stale: regenerate it with {bless_cmd}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_fails_naming_the_bless_and_writes_nothing_until_blessed() {
        let path = std::env::temp_dir().join(format!("gazedeck-contract-golden-{}.txt", std::process::id()));
        std::fs::write(&path, "old\n").unwrap();
        let err = check_current(&path, "new", false, "BLESS-ME").expect_err("stale");
        assert!(err.contains("BLESS-ME"), "{err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old\n");
        std::fs::write(&path, "new\r\n").unwrap();
        assert_eq!(check_current(&path, "new", false, "x"), Ok(()), "CRLF checkout is current");
        std::fs::write(&path, "old\n").unwrap();
        assert_eq!(check_current(&path, "new", true, "x"), Ok(()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new\n");
        std::fs::remove_file(&path).unwrap();
    }
}
