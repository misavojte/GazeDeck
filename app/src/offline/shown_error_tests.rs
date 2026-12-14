//! `shown_error`: which paths it makes relative and which it leaves.

use std::path::{Path, PathBuf};

use gazedeck_analysis::export::ExportFailure;
use gazedeck_analysis::AnalysisError;
use gazedeck_core::recording_format::{FormatRefusal, ManifestFileError};

use super::shown_error::{shown_error, shown_export_failure};

fn io(path: PathBuf) -> AnalysisError {
    AnalysisError::Io { path, source: std::io::Error::other("unexpected end of file") }
}

#[test]
fn shown_error_names_a_file_relative_to_the_recording() {
    let dir = Path::new("/s/rec");
    let file = dir.join("devices").join("neon").join("gazes.jsonl.zst");
    let want = format!("{}: unexpected end of file", Path::new("devices").join("neon").join("gazes.jsonl.zst").display());
    assert_eq!(shown_error(dir, &io(file.clone())), want);
    assert_eq!(shown_error(Path::new("/s/rec/"), &io(file)), want, "a trailing separator changes nothing");
    let json = serde_json::from_str::<serde_json::Value>("{ not json").unwrap_err();
    let torn = AnalysisError::Manifest(ManifestFileError::Json { path: dir.join("manifest.json"), source: json });
    assert!(shown_error(dir, &torn).starts_with("manifest.json: "), "{}", shown_error(dir, &torn));
}

#[test]
fn shown_error_names_the_bare_folder_and_keeps_an_outside_path() {
    let dir = Path::new("/s/rec");
    assert_eq!(shown_error(dir, &io(dir.to_path_buf())), "the recording folder: unexpected end of file");
    // A sibling of a longer name is another folder; an `--out` target is the operator's own.
    let sibling = PathBuf::from("/s/rec2/a");
    assert_eq!(shown_error(dir, &io(sibling.clone())), format!("{}: unexpected end of file", sibling.display()));
    let out = ExportFailure::Io { path: PathBuf::from("/out/rec/neon"), source: std::io::Error::other("denied") };
    assert_eq!(shown_export_failure(dir, &out), "/out/rec/neon: denied");
}

#[test]
fn shown_error_without_a_path_keeps_its_sentence() {
    let dir = Path::new("/s/rec");
    let missing = AnalysisError::Manifest(ManifestFileError::NotFound { dir: dir.to_path_buf() });
    assert_eq!(shown_error(dir, &missing), "manifest.json: not found");
    let refusal = FormatRefusal::Unparseable("x".into());
    let format = AnalysisError::Manifest(ManifestFileError::Format(refusal.clone()));
    assert_eq!(shown_error(dir, &format), refusal.to_string());
    assert_eq!(shown_error(dir, &AnalysisError::NoGaze), AnalysisError::NoGaze.to_string());
    assert_eq!(shown_export_failure(dir, &ExportFailure::Refused("the scene video holds no keyframe".into())), "The scene video holds no keyframe.");
}

#[cfg(windows)]
#[test]
fn shown_error_strips_a_windows_folder_with_backslashes() {
    let dir = Path::new(r"C:\s\rec\");
    let file = PathBuf::from(r"C:\s\rec\devices\neon\gazes.jsonl.zst");
    assert_eq!(shown_error(dir, &io(file)), r"devices\neon\gazes.jsonl.zst: unexpected end of file");
}
