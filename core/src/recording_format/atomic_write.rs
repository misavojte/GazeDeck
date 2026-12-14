//! A contract file is written so no reader sees it torn: temp file beside it, renamed over it.

use std::path::Path;

/// Temp file beside `path` (`.{name}.{uuid}.tmp`), then rename: no reader sees an empty or
/// half-written file. Prevents a torn file, not a lost update (a merging caller serialises its own
/// read-merge-write). Data is synced before the rename and the directory after it (unix), so after a
/// power cut a reader sees the old or the new file whole. Windows: no directory sync (std cannot
/// open a directory); NTFS flushes its log lazily, so the rename itself may be lost there, leaving
/// the old file.
///
/// # Errors
///
/// Directory cannot be created, or temp file cannot be written or renamed. The error keeps its kind
/// and names the path; the temp file is removed.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_atomically_dated(path, bytes, None)
}

/// [`write_atomically`] with the temp file's mtime set to `mtime` before the rename (a rename keeps
/// mtime on NTFS and POSIX): the target carries it from the instant it appears, with no second open
/// (a scanner may hold it). For a store ordered by mtime as creation time
/// (`config::study_profile::ProfileStore::save`).
///
/// # Errors
///
/// As [`write_atomically`], and when the mtime cannot be set (temp file removed, target untouched).
pub fn write_atomically_dated(path: &Path, bytes: &[u8], mtime: Option<std::time::SystemTime>) -> std::io::Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| context(e, "creating", dir))?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dir.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4()));
    let written = (|| {
        use std::io::Write as _;
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        if let Some(t) = mtime {
            file.set_modified(t)?;
        }
        sync_to_disk(&file)
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(context(e, "writing", &tmp));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        context(e, "writing", path)
    })?;
    // The file is in place: a failed directory sync only weakens power-cut durability, so it must
    // not make the caller report the file absent.
    #[cfg(unix)]
    if let Err(e) = std::fs::File::open(dir).and_then(|d| sync_to_disk(&d)) {
        log::warn!("{} written, may not survive a power cut: syncing {}: {e}", path.display(), dir.display());
    }
    Ok(())
}

/// `sync_all` through the one classifier: a file system that cannot sync is not an error, a real
/// sync failure (EIO, ENOSPC) is.
pub(crate) fn sync_to_disk(file: &std::fs::File) -> std::io::Result<()> {
    tolerate_unsupported(file.sync_all())
}

/// Sync refused as unsupported (FUSE, some SMB/exFAT mounts, macOS `F_FULLFSYNC`): `Ok`. Other
/// errors keep their kind. macOS ENOTSUP may surface as an uncategorised kind, so the raw code counts.
fn tolerate_unsupported(r: std::io::Result<()>) -> std::io::Result<()> {
    use std::io::ErrorKind::{InvalidInput, Unsupported};
    match r {
        Err(e) if matches!(e.kind(), Unsupported | InvalidInput) || e.raw_os_error().is_some_and(unsupported_errno) => Ok(()),
        other => other,
    }
}

#[cfg(unix)]
fn unsupported_errno(code: i32) -> bool {
    [libc::ENOTSUP, libc::EOPNOTSUPP, libc::EINVAL].contains(&code)
}

#[cfg(not(unix))]
fn unsupported_errno(_: i32) -> bool {
    false
}

fn context(e: std::io::Error, doing: &str, path: &Path) -> std::io::Error {
    std::io::Error::new(e.kind(), format!("{doing} {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("gazedeck-atomic-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut n: Vec<String> =
            std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        n.sort();
        n
    }

    #[test]
    fn a_write_replaces_the_file_whole_and_leaves_only_it() {
        let dir = scratch("replace");
        let path = dir.join("a.json");
        write_atomically(&path, b"first, and longer than the second").unwrap();
        write_atomically(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert_eq!(names(&dir), ["a.json"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tolerate_unsupported_keeps_real_sync_errors() {
        use std::io::ErrorKind;
        for kind in [ErrorKind::Unsupported, ErrorKind::InvalidInput] {
            assert!(tolerate_unsupported(Err(kind.into())).is_ok(), "{kind:?}");
        }
        for kind in [ErrorKind::Other, ErrorKind::StorageFull] {
            assert_eq!(tolerate_unsupported(Err(kind.into())).unwrap_err().kind(), kind);
        }
        assert!(tolerate_unsupported(Ok(())).is_ok());
        #[cfg(unix)]
        {
            for code in [libc::ENOTSUP, libc::EOPNOTSUPP, libc::EINVAL] {
                assert!(unsupported_errno(code), "{code}");
                assert!(tolerate_unsupported(Err(Error::from_raw_os_error(code))).is_ok(), "{code}");
            }
            assert!(!unsupported_errno(libc::EIO));
            let e = tolerate_unsupported(Err(Error::from_raw_os_error(libc::EIO))).unwrap_err();
            assert_eq!(e.raw_os_error(), Some(libc::EIO));
        }
    }

    #[test]
    fn a_bare_file_name_writes_beside_the_working_directory() {
        let name = format!("gazedeck-bare-{}.json", uuid::Uuid::new_v4());
        write_atomically(Path::new(&name), b"x").expect("a bare name has an empty parent");
        std::fs::remove_file(&name).unwrap();
    }

    #[test]
    fn a_failed_rename_returns_the_path_and_leaves_no_temp_file() {
        let dir = scratch("blocked");
        // A directory where the file goes: the temp file writes, the rename fails.
        let path = dir.join("a.json");
        std::fs::create_dir_all(path.join("inside")).unwrap();
        let err = write_atomically(&path, b"x").unwrap_err();
        assert!(err.to_string().contains(&path.display().to_string()), "{err}");
        assert_eq!(names(&dir), ["a.json"], "no temp file left beside it");
        let _ = std::fs::remove_dir_all(dir);
    }
}
