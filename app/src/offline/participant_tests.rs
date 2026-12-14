//! The participant both clients' offline calls write, and the batch's shared-participant warning.

use std::path::{Path, PathBuf};

use crate::orchestrator::Orchestrator;
use crate::{AppEvent, GazeDeck};

/// The exportable test recording, its manifest label set to `label`.
fn labelled(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gazedeck-p2-{}-{}", label.replace(|c: char| !c.is_alphanumeric(), "_"), uuid::Uuid::new_v4()));
    super::test_recording::write_exportable(&dir);
    let path = dir.join(gazedeck_core::recording_format::MANIFEST_FILE);
    let mut manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    manifest["label"] = label.into();
    std::fs::write(&path, manifest.to_string()).unwrap();
    dir
}

/// Puts the recording under a profile `g` has, as every real recording is.
fn under_a_profile(g: &GazeDeck, dir: &Path) {
    let p = super::test_recording::plain_profile("Study");
    crate::profile_store_at(g.config_dir()).save(&p).unwrap();
    super::test_recording::edit_manifest(dir, |m| m["profile"]["id"] = p.id.clone().into());
}

/// The `participant` field of each data row, by header name (gaze.csv appends pupil columns after it) or field 1 for fixations.csv.
fn column(path: &Path, index: Option<usize>) -> Vec<String> {
    let recs = super::test_csv::records(&std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())));
    let at = index.unwrap_or_else(|| super::test_csv::col(&recs, "participant"));
    recs[1..].iter().map(|r| r.get(at).cloned().unwrap_or_default()).collect()
}

/// A recording labelled P14, or `Smith, J` (a comma CSV must quote), analysed and exported as both clients do, names its label in every row of both CSVs and in recording_info.json.
#[tokio::test]
async fn participant_through_the_client_path() {
    for label in ["P14", "Smith, J"] {
        let dir = labelled(label);
        let g = GazeDeck::for_tests();
        under_a_profile(&g, &dir);
        g.compute_session_fixations(dir.clone()).await.expect("fixations run");
        let run = g.export_session_for_gazemapper(dir.clone(), None).await.expect("export runs");
        assert_eq!(run.devices[0].error, None);
        let out = PathBuf::from(run.devices[0].dir.clone().unwrap());

        let fixations = column(&dir.join(gazedeck_analysis::FIXATIONS_CSV), Some(1));
        assert!(!fixations.is_empty());
        assert!(fixations.iter().all(|p| p == label), "{fixations:?}");
        let gaze = column(&out.join("gaze.csv"), None);
        assert!(!gaze.is_empty());
        assert!(gaze.iter().all(|p| p == label), "{gaze:?}");
        let info: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(out.join("recording_info.json")).unwrap()).unwrap();
        assert_eq!(info["participant"], label);
        std::fs::remove_dir_all(&dir).ok();
    }
}

fn warnings(seen: &std::sync::Mutex<Vec<AppEvent>>) -> Vec<String> {
    seen.lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            AppEvent::DeviceLog { level, message, .. } if level == "WARN" => Some(message.clone()),
            _ => None,
        })
        .collect()
}

fn name(dir: &Path) -> String {
    dir.file_name().unwrap().to_string_lossy().into_owned()
}

/// Two P14 recordings and a P15: all analysed, one warning names both P14s. Distinct labels, or a batch cancelled before the second P14, give none.
#[tokio::test]
async fn shared_participant_named_once() {
    let (sink, seen) = crate::tests::recording_sink();
    let g = GazeDeck::for_tests_with(Orchestrator::for_tests(), sink);
    let (a, b, c) = (labelled("P14"), labelled("P14"), labelled("P15"));
    for dir in [&a, &b, &c] {
        under_a_profile(&g, dir);
        g.compute_session_fixations(dir.clone()).await.expect("each recording is analysed");
        assert!(dir.join(gazedeck_analysis::FIXATIONS_REPORT).exists());
    }

    let said = g.name_shared_participants(vec![a.clone(), b.clone(), c.clone()]).await.shared.expect("P14 shared");
    assert!(said.contains("P14") && said.contains(&name(&a)) && said.contains(&name(&b)), "{said}");
    assert!(!said.contains(&name(&c)) && !said.contains("P15"), "{said}");

    let none = g.name_shared_participants(vec![a.clone(), c.clone()]).await;
    assert_eq!(none, super::SharedParticipants::default(), "distinct participants, or a batch stopped before the second P14");
    assert!(warnings(&seen).is_empty(), "no device log stands for a recording");

    let gone = a.with_file_name("gazedeck-p2-missing");
    let partly = g.name_shared_participants(vec![a.clone(), b.clone(), gone]).await;
    let failed = partly.not_compared.expect("the missing one is named");
    assert!(failed.contains("Could not compare") && failed.contains("gazedeck-p2-missing"), "{failed}");
    let said = partly.shared.expect("the readable P14s still collide");
    assert!(said.contains(&name(&a)) && said.contains(&name(&b)) && !said.contains("gazedeck-p2-missing"), "{said}");
    for dir in [a, b, c] {
        std::fs::remove_dir_all(&dir).ok();
    }
}
