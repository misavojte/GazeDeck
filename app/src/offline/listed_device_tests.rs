//! The recordings list's per-device last battery reading, and how a damaged journal reads.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::test_recording::{device_integrity, edit_manifest, footer, write_exportable};
use gazedeck_core::recording_format::{FOOTER_FILE, JOURNAL_FILE};

const STOPPED_AT: &str = "2026-11-18T10:10:00+00:00";

fn stop_unix() -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let s = chrono::DateTime::parse_from_rfc3339(STOPPED_AT).unwrap().timestamp() as f64;
    s
}

/// A closed two-device recording in its own sessions folder; device 2 has no files (the listing reads only the manifest and the journal).
fn closed_recording() -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("gazedeck-battery-list-{}", uuid::Uuid::new_v4()));
    let dir = root.join("20261118_100000_a");
    write_exportable(&dir);
    edit_manifest(&dir, |m| {
        m["started_at"] = "2026-11-18T10:00:00+00:00".into();
        let second = json!({"device_id": 2, "label": "Cam 2", "directory": "cam-2", "device_type": "test_tracker", "hardware_id": "def"});
        m["devices"].as_array_mut().unwrap().push(second);
    });
    let mut f = footer(&[device_integrity(true, 0, 0), device_integrity(true, 0, 0)], true);
    f["stopped_at"] = STOPPED_AT.into();
    std::fs::write(dir.join(FOOTER_FILE), f.to_string()).unwrap();
    (root, dir)
}

/// Device 1's readings: 90 %, 85 %, then 4 % read 5 s before its row was written 30 s before stop.
fn battery_rows() -> Vec<Value> {
    let stop = stop_unix();
    [(stop - 100.0, 90, 0), (stop - 60.0, 85, 0), (stop - 30.0, 4, 5)]
        .into_iter()
        .enumerate()
        .map(|(seq, (wall, level, age))| {
            json!({"seq": seq, "wall_ts": wall, "type": "BatteryReading", "device_id": 1, "level_pct": level, "charging": null, "age_s": age})
        })
        .collect()
}

fn lines(rows: &[Value]) -> Vec<u8> {
    rows.iter().flat_map(|r| format!("{r}\n").into_bytes()).collect()
}

fn compress(bytes: &[u8]) -> Vec<u8> {
    let mut enc = zstd::stream::write::Encoder::new(Vec::new(), 3).unwrap();
    enc.write_all(bytes).unwrap();
    enc.finish().unwrap()
}

/// The one entry, as the CLI prints it.
fn entry(root: &Path) -> Value {
    let sessions = super::recorded_sessions(root, &[]).expect("listing never fails on a damaged recording");
    assert_eq!(sessions.len(), 1);
    serde_json::to_value(&sessions[0]).unwrap()
}

fn last_battery(e: &Value, device: usize) -> Value {
    e["devices"][device]["last_battery"].clone()
}

#[test]
fn recordings_json_names_last_battery_reading() {
    let (root, dir) = closed_recording();
    std::fs::write(dir.join(JOURNAL_FILE), compress(&lines(&battery_rows()))).unwrap();
    let wall = stop_unix() - 30.0;

    let e = entry(&root);
    assert_eq!(e["devices"][0]["device_id"], 1);
    assert_eq!(e["devices"][0]["label"], "Cam 1");
    assert_eq!(last_battery(&e, 0), json!({"level_pct": 4, "charging": null, "age_s": 5, "wall_ts": wall, "age_at_stop_s": 35.0}));
    assert_eq!((e["devices"][1]["label"].clone(), last_battery(&e, 1)), (json!("Cam 2"), Value::Null));
    assert_eq!(e["journal_complete"], true);
    assert_eq!(e["device_count"], 2);

    std::fs::remove_file(dir.join(FOOTER_FILE)).unwrap();
    let e = entry(&root);
    assert_eq!(e["closed"], false);
    assert_eq!(last_battery(&e, 0), json!({"level_pct": 4, "charging": null, "age_s": 5, "wall_ts": wall, "age_at_stop_s": null}));

    edit_manifest(&dir, |m| m["schema_version"] = "7.0".into());
    let e = entry(&root);
    assert_eq!(e["devices"].as_array().unwrap().len(), 2, "a refused format still names its devices");
    assert!(last_battery(&e, 0).is_null() && last_battery(&e, 1).is_null(), "{e}");
    assert!(e["journal_complete"].is_null(), "journal not read: {e}");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn recordings_json_survives_unreadable_journal() {
    let rows = battery_rows();
    let second = || json!({"level_pct": 85, "charging": null, "age_s": 0, "wall_ts": stop_unix() - 60.0, "age_at_stop_s": 60.0});
    let unreadable = super::listed_device::JOURNAL_UNREADABLE;

    // (a) zstd stream cut after the second row: a block flushed, the rest never written.
    let mut enc = zstd::stream::write::Encoder::new(Vec::new(), 3).unwrap();
    enc.write_all(&lines(&rows[..2])).unwrap();
    enc.flush().unwrap();
    let cut = enc.get_ref().len();
    enc.write_all(&lines(&rows[2..])).unwrap();
    let mut a = enc.finish().unwrap();
    a.truncate(cut);
    // (b) last line cut mid-JSON.
    let mut text = lines(&rows[..2]);
    text.extend_from_slice(br#"{"seq": 2, "wall_ts": 1.0, "type": "Battery"#);
    let b = compress(&text);
    // (c) a garbage line followed by valid rows.
    let mut text = b"not json\n".to_vec();
    text.extend(lines(&rows));
    let c = compress(&text);
    // (d) hard kill: the frame header written, no complete block.
    let d = compress(&lines(&rows))[..6].to_vec();

    for (case, bytes) in [("a", a), ("b", b), ("c", c), ("d", d)] {
        let (root, dir) = closed_recording();
        std::fs::write(dir.join(JOURNAL_FILE), bytes).unwrap();
        let e = entry(&root);
        let problems: Vec<&str> = e["problems"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(last_battery(&e, 1).is_null(), "{case}: {e}");
        match case {
            "a" | "b" => {
                assert_eq!(last_battery(&e, 0), second(), "{case}");
                assert_eq!(e["journal_complete"], false, "{case}");
                assert!(!problems.iter().any(|p| p.starts_with(unreadable)), "{case}: {problems:?}");
            }
            "c" => {
                assert!(last_battery(&e, 0).is_null(), "{e}");
                let journal: Vec<&str> = problems.iter().copied().filter(|p| p.starts_with(unreadable)).collect();
                assert_eq!(journal.len(), 1, "one journal sentence: {problems:?}");
                assert!(journal[0].len() > unreadable.len() + 1, "it names the read error: {problems:?}");
                assert_eq!(entry(&root)["problems"], e["problems"], "a second listing: the same sentence, once");
            }
            _ => {
                assert!(last_battery(&e, 0).is_null(), "{e}");
                assert_eq!(e["journal_complete"], false, "{e}");
                assert!(!problems.iter().any(|p| p.starts_with(unreadable)), "{case}: {problems:?}");
            }
        }
        std::fs::remove_dir_all(&root).ok();
    }
}

/// An export written under an older revision has no battery.csv: exporting again replaces its report with this build's revision and writes battery.csv per device.
#[tokio::test]
async fn an_export_again_writes_battery_csv() {
    let (root, dir) = closed_recording();
    edit_manifest(&dir, |m| {
        m["devices"].as_array_mut().unwrap().truncate(1);
    });
    let mut f: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(FOOTER_FILE)).unwrap()).unwrap();
    f["devices"].as_array_mut().unwrap().truncate(1);
    std::fs::write(dir.join(FOOTER_FILE), f.to_string()).unwrap();
    std::fs::write(dir.join(JOURNAL_FILE), compress(&lines(&battery_rows()))).unwrap();
    let old = dir.join(super::DEFAULT_EXPORT_DIR).join("cam-1");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join(gazedeck_analysis::export::REPORT_FILE), json!({"schema": 1, "analysis_revision": 0}).to_string()).unwrap();

    let g = crate::GazeDeck::for_tests();
    let run = g.export_session_for_gazemapper(dir.clone(), None).await.expect("export runs");
    for d in &run.devices {
        assert_eq!(d.error, None);
        assert!(PathBuf::from(d.dir.clone().unwrap()).join("battery.csv").exists());
    }
    let report: Value = serde_json::from_str(&std::fs::read_to_string(old.join(gazedeck_analysis::export::REPORT_FILE)).unwrap()).unwrap();
    assert_eq!(report["analysis_revision"], gazedeck_analysis::provenance::EXPORT_REVISION, "the old report is replaced");
    std::fs::remove_dir_all(&root).ok();
}

/// The recording's journal swapped for a FIFO no one writes: opening it to read blocks until this drops, so a listing that reads the journal never returns.
#[cfg(unix)]
pub(super) struct FifoJournal(PathBuf);

#[cfg(unix)]
pub(super) fn fifo_journal(dir: &Path) -> FifoJournal {
    let path = dir.join(JOURNAL_FILE);
    let _ = std::fs::remove_file(&path);
    let made = std::process::Command::new("mkfifo").arg(&path).status().expect("mkfifo runs");
    assert!(made.success(), "mkfifo {}", path.display());
    FifoJournal(path)
}

#[cfg(unix)]
impl Drop for FifoJournal {
    // A reader blocked in open then reads EOF: a regressed test fails instead of hanging runtime shutdown on its blocking thread.
    // Linux only: O_WRONLY|O_NONBLOCK there unblocks the reader; on macOS a regressed test may hang at shutdown instead of failing.
    fn drop(&mut self) {
        use std::os::unix::fs::OpenOptionsExt as _;
        let _ = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&self.0);
    }
}

/// A deck on its own config dir holding one recording of `p` (label "p").
fn deck_with_recording(tag: &str) -> (PathBuf, crate::GazeDeck, crate::config::StudyProfile, PathBuf) {
    let config = std::env::temp_dir().join(format!("gazedeck-{tag}-{}", uuid::Uuid::new_v4()));
    let g = crate::GazeDeck::for_tests_at(config.clone());
    let p = super::test_recording::plain_profile("Pilot");
    let dir = super::test_recording::record(&g.sessions_dir(), &p, 1);
    (config, g, p, dir)
}

/// The CLI start check's taken-label read opens no journal: it bounds the read and would drop the warning.
#[cfg(unix)]
#[tokio::test]
async fn recorded_for_start_reads_no_journal() {
    let (config, g, p, dir) = deck_with_recording("labels-fifo");
    let journal = fifo_journal(&dir);
    let read = tokio::time::timeout(std::time::Duration::from_secs(60), g.recorded_for_start(Some(p.id.clone()))).await;
    drop(journal);
    let labels = read.expect("the label read opens no journal").unwrap().labels;
    assert_eq!(labels, vec!["p".to_owned()]);
    std::fs::remove_dir_all(&config).ok();
}

#[tokio::test]
async fn listing_without_journals_ignores_unreadable_journal() {
    let (config, g, p, dir) = deck_with_recording("labels-garbage");
    let mut text = b"not json\n".to_vec();
    text.extend(lines(&battery_rows()));
    std::fs::write(dir.join(JOURNAL_FILE), compress(&text)).unwrap();
    let sessions = g.sessions_dir();

    let bare = super::recorded_sessions_without_journals(&sessions, &[]).unwrap();
    assert_eq!(bare.len(), 1);
    let e = serde_json::to_value(&bare[0]).unwrap();
    assert_eq!(e["label"], "p", "{e}");
    assert_eq!(e["problems"], json!([]), "{e}");
    assert!(e["journal_complete"].is_null(), "{e}");
    assert!(e["devices"].as_array().unwrap().iter().all(|d| d["last_battery"].is_null()), "{e}");

    let full = super::recorded_sessions(&sessions, &[]).unwrap();
    let e = serde_json::to_value(&full[0]).unwrap();
    let unreadable = super::listed_device::JOURNAL_UNREADABLE;
    let journal: Vec<&str> = e["problems"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|s| s.starts_with(unreadable)).collect();
    assert_eq!(journal.len(), 1, "{e}");
    assert!(journal[0].len() > unreadable.len() + 1, "it names the read error: {e}");

    assert_eq!(g.recorded_for_start(Some(p.id.clone())).await.unwrap().labels, vec!["p".to_owned()]);
    std::fs::remove_dir_all(&config).ok();
}
