//! `DeviceLabels::restore` takes back a rename refused after its write.
//! A second `DeviceLabels` on the same config dir stands in for another
//! GazeDeck process (CLI or GUI).

use std::collections::HashSet;
use std::path::PathBuf;

use gazedeck_core::device::DeviceType::Neon;
use gazedeck_core::recording::device_label_slug;

use super::device_labels::{DeviceLabels, LabelEntry, Remembered, StoreError, FILE_NAME};

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn temp() -> Dir {
    let d = std::env::temp_dir().join(format!("gazedeck-labels-restore-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    Dir(d)
}
fn file(dir: &Dir) -> PathBuf {
    dir.0.join(FILE_NAME)
}
fn bytes(dir: &Dir) -> Vec<u8> {
    std::fs::read(file(dir)).unwrap()
}
fn first(store: &DeviceLabels, hw: &str, label: &str) {
    assert_eq!(store.remember_first(Neon, hw, label), Ok(Remembered::Written), "{hw} '{label}'");
}
fn entries(store: &DeviceLabels) -> Vec<(String, String)> {
    store.load().unwrap().into_iter().map(|e| (e.hardware_id, e.label)).collect()
}
fn pairs(p: &[(&str, &str)]) -> Vec<(String, String)> {
    p.iter().map(|(h, l)| ((*h).to_string(), (*l).to_string())).collect()
}
fn assert_slugs_unique(store: &DeviceLabels) {
    let all: Vec<LabelEntry> = store.load().unwrap();
    let slugs: HashSet<String> = all.iter().map(|e| device_label_slug(&e.label)).collect();
    assert_eq!(slugs.len(), all.len(), "two entries share a slug: {all:?}");
}

#[test]
fn restore_after_rename_gives_back_the_same_bytes() {
    // D had an entry: the rename drops absent U's entry (first in the file)
    // and moves D's to the end.
    let dir = temp();
    let store = DeviceLabels::at(&dir.0);
    first(&store, "PHONE-U", "Desk B");
    first(&store, "PHONE-D", "Desk A");
    first(&store, "PHONE-X", "Other");
    let before = bytes(&dir);
    let renamed = store.rename(Neon, "PHONE-D", "Desk B").unwrap();
    assert_eq!(renamed.dropped.len(), 1, "U's entry dropped");
    assert_ne!(bytes(&dir), before);
    store.restore(&renamed.undo).unwrap();
    assert_eq!(bytes(&dir), before, "entry order, the dropped entry and D's old label");

    // D had no entry: afterwards it has none.
    let dir = temp();
    let store = DeviceLabels::at(&dir.0);
    first(&store, "PHONE-U", "Desk B");
    first(&store, "PHONE-X", "Other");
    let before = bytes(&dir);
    let renamed = store.rename(Neon, "phone-d", "Desk B").unwrap();
    store.restore(&renamed.undo).unwrap();
    assert_eq!(bytes(&dir), before);
    assert!(!entries(&store).iter().any(|(h, _)| h.eq_ignore_ascii_case("PHONE-D")));
}

#[test]
fn restore_of_a_rename_on_no_file_leaves_no_file() {
    let dir = temp();
    let store = DeviceLabels::at(&dir.0);
    let renamed = store.rename(Neon, "PHONE-D", "Desk B").unwrap();
    assert!(file(&dir).exists());
    store.restore(&renamed.undo).unwrap();
    assert!(!file(&dir).exists(), "the file the rename created is removed");
    assert_eq!(DeviceLabels::at(&dir.0).load(), Ok(Vec::new()));
}

#[test]
fn restore_after_another_write_keeps_that_write() {
    // D had an entry; another process adds X after the rename.
    let dir = temp();
    let store = DeviceLabels::at(&dir.0);
    let other = DeviceLabels::at(&dir.0);
    first(&store, "PHONE-U", "Desk B");
    first(&store, "PHONE-D", "Desk A");
    let renamed = store.rename(Neon, "PHONE-D", "Desk B").unwrap();
    first(&other, "PHONE-X", "Other");
    store.restore(&renamed.undo).unwrap();
    assert_eq!(
        entries(&store),
        pairs(&[("PHONE-U", "Desk B"), ("PHONE-D", "Desk A"), ("PHONE-X", "Other")])
    );
    assert_slugs_unique(&store);

    // D had no entry: it has none afterwards; U comes back.
    let dir = temp();
    let store = DeviceLabels::at(&dir.0);
    let other = DeviceLabels::at(&dir.0);
    first(&store, "PHONE-U", "Desk B");
    let renamed = store.rename(Neon, "PHONE-D", "Desk B").unwrap();
    first(&other, "PHONE-X", "Other");
    store.restore(&renamed.undo).unwrap();
    assert_eq!(entries(&store), pairs(&[("PHONE-U", "Desk B"), ("PHONE-X", "Other")]));

    // The dropped unit got an entry from the other process meanwhile: not
    // given its old one back as well.
    let dir = temp();
    let store = DeviceLabels::at(&dir.0);
    let other = DeviceLabels::at(&dir.0);
    first(&store, "PHONE-U", "Desk B");
    first(&store, "PHONE-D", "Desk A");
    let renamed = store.rename(Neon, "PHONE-D", "Desk B").unwrap();
    first(&other, "phone-u", "Pupil Neon 7");
    store.restore(&renamed.undo).unwrap();
    assert_eq!(entries(&store), pairs(&[("phone-u", "Pupil Neon 7"), ("PHONE-D", "Desk A")]));
    assert_slugs_unique(&store);

    // The other process minted this unit's old label for a new unit Y.
    let dir = temp();
    let store = DeviceLabels::at(&dir.0);
    let other = DeviceLabels::at(&dir.0);
    first(&store, "PHONE-D", "Pupil Neon 1");
    let renamed = store.rename(Neon, "PHONE-D", "Lab").unwrap();
    first(&other, "PHONE-Y", "Pupil Neon 1");
    store.restore(&renamed.undo).unwrap();
    assert_eq!(entries(&store), pairs(&[("PHONE-Y", "Pupil Neon 1")]));
    assert_slugs_unique(&store);
}

#[test]
fn restore_never_undoes_another_writers_label() {
    // The other process renamed D to another label: it stays; U's label is
    // free again and comes back.
    let dir = temp();
    let store = DeviceLabels::at(&dir.0);
    let other = DeviceLabels::at(&dir.0);
    first(&store, "PHONE-U", "Desk B");
    first(&store, "PHONE-D", "Desk A");
    let renamed = store.rename(Neon, "PHONE-D", "Desk B").unwrap();
    other.rename(Neon, "PHONE-D", "Desk C").unwrap();
    store.restore(&renamed.undo).unwrap();
    assert_eq!(entries(&store), pairs(&[("PHONE-U", "Desk B"), ("PHONE-D", "Desk C")]));

    // A case-only rename by the other process is its word too; U's
    // slug is held by it, so U is not re-added.
    let dir = temp();
    let store = DeviceLabels::at(&dir.0);
    let other = DeviceLabels::at(&dir.0);
    first(&store, "PHONE-U", "Desk B");
    first(&store, "PHONE-D", "Desk A");
    let renamed = store.rename(Neon, "PHONE-D", "Desk B").unwrap();
    other.rename(Neon, "PHONE-D", "desk b").unwrap();
    let after_other = bytes(&dir);
    store.restore(&renamed.undo).unwrap();
    assert_eq!(entries(&store), pairs(&[("PHONE-D", "desk b")]));
    assert_eq!(bytes(&dir), after_other, "nothing to give back: nothing written");

    // The other process gave the label to X, dropping D's entry only
    // because our refused write had put that label on D: D's old label
    // comes back at its old index (1); U's slug is X's.
    let dir = temp();
    let store = DeviceLabels::at(&dir.0);
    let other = DeviceLabels::at(&dir.0);
    first(&store, "PHONE-U", "Desk B");
    first(&store, "PHONE-D", "Desk A");
    let renamed = store.rename(Neon, "PHONE-D", "Desk B").unwrap();
    other.rename(Neon, "PHONE-X", "Desk B").unwrap();
    store.restore(&renamed.undo).unwrap();
    assert_eq!(entries(&store), pairs(&[("PHONE-X", "Desk B"), ("PHONE-D", "Desk A")]));
    assert_slugs_unique(&store);
}

#[test]
fn restore_on_an_unusable_file_leaves_it_untouched() {
    let dir = temp();
    let store = DeviceLabels::at(&dir.0);
    // U's dropped entry gives a merge something to write.
    first(&store, "PHONE-U", "Desk B");
    first(&store, "PHONE-D", "Desk A");
    let renamed = store.rename(Neon, "PHONE-D", "Desk B").unwrap();
    std::fs::write(file(&dir), b"not json {").unwrap();
    assert!(matches!(store.restore(&renamed.undo), Err(StoreError::Unusable(_))));
    assert_eq!(bytes(&dir), b"not json {");
}

#[test]
fn restore_gives_back_a_hand_written_file_byte_for_byte() {
    let dir = temp();
    let hand = b"{\"labels\":[{\"label\":\"Desk B\",\"hardware_id\":\"PHONE-U\",\"device_type\":\"neon\"},\r\n{\"hardware_id\":\"PHONE-D\",\"label\":\"Desk A\",\"device_type\":\"neon\"}],\"version\":1}\r\n";
    std::fs::write(file(&dir), hand).unwrap();
    let store = DeviceLabels::at(&dir.0);
    let renamed = store.rename(Neon, "PHONE-D", "Desk B").unwrap();
    assert_eq!(renamed.dropped.len(), 1);
    store.restore(&renamed.undo).unwrap();
    assert_eq!(bytes(&dir), hand.to_vec());
}

#[tokio::test]
async fn restore_never_duplicates_a_slug_another_writer_took() {
    let dir = temp();
    let config = dir.0.join("config");
    let store = DeviceLabels::at(&config);
    let other = DeviceLabels::at(&config);
    first(&store, "PHONE-U", "Desk B");
    first(&store, "PHONE-D", "Desk A");
    let renamed = store.rename(Neon, "PHONE-D", "Desk B").unwrap();
    first(&other, "PHONE-X", "Desk A");
    store.restore(&renamed.undo).unwrap();
    assert_eq!(entries(&store), pairs(&[("PHONE-U", "Desk B"), ("PHONE-X", "Desk A")]), "D's entry removed");
    assert_slugs_unique(&store);

    // A fresh process admitting D mints a label of its own.
    let (sink, _) = crate::tests::recording_sink();
    let g = crate::GazeDeck::for_tests_with(crate::Orchestrator::at(config.clone(), crate::orchestrator::test_log_folder(&config)), sink);
    g.orchestrator().settings.log_folder = dir.0.join("logs");
    let mut bp = gazedeck_core::device::DeviceBlueprint {
        device_type: Neon,
        device_id_numeric: 0,
        device_id_hardware: "PHONE-D".into(),
        name: "Neon PHONE-D".into(),
        label: String::new(),
        address: "192.0.2.10".into(),
        port: 8080,
        calibration: gazedeck_core::camera::CalibrationData::identity(),
        configured_gaze_hz: None,
        calibration_miss: None,
        camera_unit_id: None,
        attached_unit_id: None,
    };
    bp.device_id_numeric = g.orchestrator().devices.next_id();
    let label = g.admit_probed(bp, false).await.label;
    assert!(!["Desk A", "Desk B"].contains(&label.as_str()), "D minted '{label}'");
    assert_slugs_unique(&store);
}

#[test]
fn restore_after_the_file_was_removed_leaves_no_file() {
    let dir = temp();
    let store = DeviceLabels::at(&dir.0);
    first(&store, "PHONE-D", "Desk A");
    let renamed = store.rename(Neon, "PHONE-D", "Desk B").unwrap();
    std::fs::remove_file(file(&dir)).unwrap();
    assert_eq!(store.restore(&renamed.undo), Ok(()));
    assert!(!file(&dir).exists());
    assert_eq!(DeviceLabels::at(&dir.0).load(), Ok(Vec::new()));
}

/// A recording in `sessions/<folder>` whose one Neon `hw` carried `label`.
fn write_recording(sessions: &std::path::Path, folder: &str, hw: &str, label: &str) {
    let dir = sessions.join(folder);
    std::fs::create_dir_all(&dir).unwrap();
    let m = serde_json::json!({ "schema_version": gazedeck_core::recording_format::FORMAT_VERSION, "session_id": folder,
        "started_at": "2026-11-08T10:00:00+01:00", "devices": [{ "label": label, "device_type": "neon", "hardware_id": hw }] });
    std::fs::write(dir.join(gazedeck_core::recording_format::MANIFEST_FILE), m.to_string()).unwrap();
}

/// The seed `recall` gives a unit with no store entry.
fn seeded(store: &DeviceLabels, hw: &str, sessions: &std::path::Path) -> Option<String> {
    store.recall(Neon, hw, true, sessions).seeds.get(&(Neon, hw.to_ascii_lowercase())).map(|s| s.label.clone())
}

#[test]
fn recall_scans_a_sessions_folder_once() {
    let dir = temp();
    let store = DeviceLabels::at(&dir.0);
    let sessions = dir.0.join("sessions");
    write_recording(&sessions, "a", "PHONE-U", "Left desk");
    assert_eq!(seeded(&store, "PHONE-U", &sessions).as_deref(), Some("Left desk"));
    write_recording(&sessions, "a", "PHONE-U", "Right desk");
    assert_eq!(seeded(&store, "PHONE-U", &sessions).as_deref(), Some("Left desk"), "no manifest re-read");
    let other = dir.0.join("other");
    write_recording(&other, "b", "PHONE-U", "Other desk");
    assert_eq!(seeded(&store, "PHONE-U", &other).as_deref(), Some("Other desk"), "another sessions folder scans");
}

#[test]
fn recall_rescans_after_a_new_recording_folder() {
    let dir = temp();
    let store = DeviceLabels::at(&dir.0);
    let sessions = dir.0.join("sessions");
    write_recording(&sessions, "a", "PHONE-X", "Left desk");
    assert_eq!(seeded(&store, "PHONE-U", &sessions), None);
    write_recording(&sessions, "b", "PHONE-U", "Right desk");
    assert_eq!(seeded(&store, "PHONE-U", &sessions).as_deref(), Some("Right desk"));
}

#[test]
fn recall_seeds_a_folder_whose_manifest_lands_after_a_scan() {
    let dir = temp();
    let store = DeviceLabels::at(&dir.0);
    let sessions = dir.0.join("sessions");
    write_recording(&sessions, "a", "PHONE-X", "Left desk");
    std::fs::create_dir_all(sessions.join("b")).unwrap();
    assert_eq!(seeded(&store, "PHONE-U", &sessions), None, "folder still opening");
    write_recording(&sessions, "b", "PHONE-U", "Right desk");
    assert_eq!(seeded(&store, "PHONE-U", &sessions).as_deref(), Some("Right desk"));
}

#[test]
fn recall_rescans_when_a_recording_lands_during_the_scan() {
    let dir = temp();
    let store = DeviceLabels::at(&dir.0);
    let sessions = dir.0.join("sessions");
    write_recording(&sessions, "a", "PHONE-X", "Left desk");
    let (root, mut landed) = (sessions.clone(), false);
    store.after_scan(move || {
        if !std::mem::replace(&mut landed, true) {
            write_recording(&root, "b", "PHONE-U", "Right desk");
        }
    });
    assert_eq!(seeded(&store, "PHONE-U", &sessions), None, "scanned before it landed");
    assert_eq!(seeded(&store, "PHONE-U", &sessions).as_deref(), Some("Right desk"));
}
