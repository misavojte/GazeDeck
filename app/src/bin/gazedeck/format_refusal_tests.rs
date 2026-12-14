//! `export` and `analyse` given a recording of another format and a current one: the first
//! is a line with the gate's sentence, the second still runs, and the command fails.

use std::path::PathBuf;

use gazedeck_core::recording_format::{FormatRefusal, FormatVersion, MANIFEST_FILE};

use super::analyse::analyse_sessions;
use super::export::{export_sessions, export_sink, ExportOptions};
use super::Failure;

/// A newer-major copy and a current recording, in that order.
fn two_sessions(tag: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("gazedeck-cli-a62-{tag}-{}", uuid::Uuid::new_v4()));
    let (newer, current) = (root.join("a_newer"), root.join("b_current"));
    for dir in [&newer, &current] {
        std::fs::create_dir_all(dir).unwrap();
        super::test_recording::write_exportable(dir);
    }
    let path = newer.join(MANIFEST_FILE);
    let mut m: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    m["schema_version"] = FormatVersion::next_major().to_string().into();
    std::fs::write(&path, m.to_string()).unwrap();
    (newer, current)
}

fn sentence() -> String {
    FormatRefusal::NotCurrent(FormatVersion::next_major()).to_string()
}

#[tokio::test]
async fn cli_reports_format_refusal() {
    // export: the refused session's line, then the current one's device lines.
    let (newer, current) = two_sessions("export");
    let collected = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = collected.clone();
    let gazedeck = gazedeck_app::GazeDeck::at(newer.parent().unwrap().join("config"), export_sink(move |r| seen.lock().unwrap().push(r.clone())));
    let outcome =
        export_sessions(&gazedeck, ExportOptions { dirs: vec![newer.clone(), current.clone()], profile: None, out: None, gazeplotter: false, study: None, include_excluded: false }).await;
    let rows: Vec<serde_json::Value> = collected.lock().unwrap().clone();
    assert!(matches!(outcome, Err(Failure::Failed(_))), "exit 1");
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0]["export"]["session"], serde_json::json!(newer.display().to_string()));
    assert!(rows[0]["export"]["error"].as_str().unwrap().contains(&sentence()), "{rows:?}");
    assert_eq!(rows[1]["export"]["session"], serde_json::json!(current.display().to_string()));
    assert_eq!(rows[1]["export"]["error"], serde_json::Value::Null, "{rows:?}");
    assert!(PathBuf::from(rows[1]["export"]["dir"].as_str().unwrap()).is_dir(), "the current one's folder");
    assert!(!newer.join("export").exists(), "nothing for the refused one");
    std::fs::remove_dir_all(newer.parent().unwrap()).ok();

    // analyse: each analysis of the refused session carries the sentence; the current one runs.
    let (newer, current) = two_sessions("analyse");
    let mut rows = Vec::new();
    let config = newer.parent().unwrap().join("config");
    let profile = crate::test_recording::plain_profile("Study");
    let store = gazedeck_app::config::study_profile::ProfileStore::at(gazedeck_app::config::settings::profiles_dir(&config));
    store.save(&profile).unwrap();
    for dir in [&newer, &current] {
        crate::test_recording::edit_manifest(dir, |m| m["profile"]["id"] = profile.id.clone().into());
    }
    let gazedeck = gazedeck_app::GazeDeck::at(config, gazedeck_app::null_sink());
    let outcome = analyse_sessions(&gazedeck, vec![newer.clone(), current.clone()], (true, true), &mut |r| rows.push(r.clone())).await;
    assert!(matches!(outcome, Err(Failure::Failed(_))), "exit 1");
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(rows[2]["participants_not_compared"].as_str().unwrap().contains(&sentence()), "the refused manifest's participant is unknown: {rows:?}");
    for analysis in ["fixations", "delivery"] {
        assert!(rows[0][analysis]["error"].as_str().unwrap().contains(&sentence()), "{analysis}: {rows:?}");
        assert!(rows[1][analysis].get("error").is_none(), "{analysis}: {rows:?}");
        assert!(PathBuf::from(rows[1][analysis]["csv"].as_str().unwrap()).is_file(), "{analysis}");
    }
    for f in ["fixations.report.json", "delivery.report.json"] {
        assert!(current.join(f).is_file() && !newer.join(f).exists(), "{f}");
    }
    std::fs::remove_dir_all(newer.parent().unwrap()).ok();
}
