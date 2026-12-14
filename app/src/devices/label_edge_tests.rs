//! Device label edge cases: a blank stored label, message spelling of hardware ids, a recording rival renamed away.

use gazedeck_core::device::DeviceType;

use super::device_labels::LabelEntry;
use super::tests::labels::{admit, deck, labels_file, logs, neon, recording, stored_label, temp, unit, Dir};

fn store(dir: &Dir, entries: &[LabelEntry]) {
    let path = labels_file(dir);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = serde_json::json!({ "version": 1, "labels": entries });
    std::fs::write(path, serde_json::to_vec_pretty(&file).unwrap()).unwrap();
}

fn entry(t: DeviceType, hw: &str, label: &str) -> LabelEntry {
    LabelEntry { device_type: t, hardware_id: hw.into(), label: label.into() }
}

const G3_A: &str = "TG03B-080200004381";

#[tokio::test]
async fn a_blank_remembered_label_is_not_used() {
    let dir = temp();
    store(&dir, &[entry(DeviceType::Neon, "PHONE-A", "  ")]);
    let (g, _) = deck(&dir);
    assert_eq!(admit(&g, neon("PHONE-A"), false).await.1, "Pupil Neon 1");
    assert_eq!(stored_label(&dir, "PHONE-A").as_deref(), Some("Pupil Neon 1"));
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(labels_file(&dir)).unwrap()).unwrap();
    let labels = raw["labels"].as_array().unwrap();
    assert!(labels.iter().all(|e| !e["label"].as_str().unwrap().trim().is_empty()), "{labels:?}");
}

#[tokio::test]
async fn label_messages_name_the_hardware_id_as_the_device_spells_it() {
    // Rename INFO: the absent holder of the label.
    let dir = temp();
    let (g, seen) = deck(&dir);
    let (a, label) = admit(&g, unit(DeviceType::TobiiG3, G3_A, "192.0.2.11"), false).await;
    assert_eq!(label, "Tobii G3 1");
    g.forget_device(a).unwrap_or_else(|e| panic!("{e}"));
    let (b, _) = admit(&g, unit(DeviceType::TobiiG3, "TG03B-2", "192.0.2.12"), false).await;
    g.rename_device_label(b, "Tobii G3 1").await.unwrap_or_else(|e| panic!("{e}"));
    let info = logs(&seen, "INFO");
    assert!(info.iter().any(|m| m.contains(G3_A)), "{info:?}");

    // Minted-instead WARN: a second unit remembered under a label this process gave the first.
    let dir = temp();
    let (g, seen) = deck(&dir);
    let (a, _) = admit(&g, unit(DeviceType::TobiiG3, G3_A, "192.0.2.11"), false).await;
    g.forget_device(a).unwrap_or_else(|e| panic!("{e}"));
    store(&dir, &[entry(DeviceType::TobiiG3, "TG03B-2", "Tobii G3 1")]);
    let (_, label) = admit(&g, unit(DeviceType::TobiiG3, "TG03B-2", "192.0.2.12"), false).await;
    assert_ne!(label, "Tobii G3 1");
    let warn = logs(&seen, "WARN");
    assert!(warn.iter().any(|m| m.contains(G3_A)), "{warn:?}");
}

#[tokio::test]
async fn a_renamed_rival_does_not_block_a_recorded_label() {
    let dir = temp();
    recording(&dir, "old", "2026-01-01T09:00:00+01:00", &[("PHONE-A", "Pupil Neon 1")]);
    recording(&dir, "new", "2026-02-01T09:00:00+01:00", &[("PHONE-B", "Pupil Neon 1")]);
    store(&dir, &[entry(DeviceType::Neon, "PHONE-B", "Left desk")]);
    let (g, seen) = deck(&dir);
    assert_eq!(admit(&g, neon("PHONE-A"), false).await.1, "Pupil Neon 1");
    assert!(logs(&seen, "WARN").is_empty(), "{:?}", logs(&seen, "WARN"));
}
