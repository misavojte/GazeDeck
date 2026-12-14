//! Stop returns the closed recording's validation summary, the listing's own.

use gazedeck_core::recording_format::VALIDATION_DIR;
use gazedeck_core::validation::EpisodeVerdict;

use super::closed_recording::SUMMARY_READ;
use super::tests::{add_device, gazedeck_with_a_streaming_device, look_at_every_target_from, ready_state};
use crate::blocking::test_hooks::fail_at;
use crate::offline::NewestState;

fn temp_base(what: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("gazedeck-h35-{what}-{}", uuid::Uuid::new_v4()))
}

/// What Stop returns equals what the listing reads from the same folder; `None` exactly when
/// `validation/` holds nothing; every manifest device once one file exists; a corrupt file never
/// fails Stop; a failed read is `None`, Stop still Ok with footer.json written.
#[tokio::test]
async fn closed_recording_carries_the_listings_validation_summary() {
    let base = temp_base("closed");

    // An empty `validation/`: null, as the listing's.
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("open");
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    let closed = gazedeck.end_session().await.expect("stops").expect("closed");
    assert!(closed.validation.is_none());
    assert!(crate::offline::validation_summary(&dir).is_none(), "the listing agrees");
    gazedeck.stop_broadcaster();

    // One episode on device 7 of two: both devices listed, the listing's values.
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let _b = add_device(&gazedeck, 8, ready_state());
    gazedeck.orchestrator().devices.active.get_mut(&8).expect("added").blueprint.label = "Neon B".into();
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("open");
    let ev = gazedeck.orchestrator().session.evidence.clone().expect("open");
    let a = gazedeck.validation_start(7).expect("starts").episode_id;
    look_at_every_target_from(&ev, 7, 1000.0, 0.0, 600.0);
    gazedeck.validation_nod_start(&a).expect("nodding step");
    gazedeck.validation_complete(&a).await.expect("scores");
    let closed = gazedeck.end_session().await.expect("stops").expect("closed");
    let summary = closed.validation.expect("an episode was saved");
    let ids: Vec<(u32, u32)> = summary.devices.iter().map(|d| (d.device_id, d.count.completed)).collect();
    assert_eq!(ids, [(7, 1), (8, 0)]);
    let newest = summary.devices[0].newest.as_ref().expect("device 7 ran one");
    assert_eq!((newest.state, newest.verdict), (NewestState::Scored, Some(EpisodeVerdict::AllMatched)));
    assert!(summary.devices[1].newest.is_none());
    assert_eq!(summary.devices[1].device, "Neon B");
    let listed = crate::offline::validation_summary(&dir).expect("listed");
    assert_eq!(serde_json::to_value(&summary).unwrap(), serde_json::to_value(&listed).unwrap(), "one function, one answer");
    gazedeck.stop_broadcaster();

    // A corrupt artefact: Stop is Ok, the file counted.
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("open");
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    std::fs::write(dir.join(VALIDATION_DIR).join("ep-bad.json"), "{ half").unwrap();
    let closed = gazedeck.end_session().await.expect("a corrupt artefact never fails Stop").expect("closed");
    let summary = closed.validation.expect("an unreadable file is something");
    assert_eq!(summary.unreadable.len(), 1, "{:?}", summary.unreadable);
    assert_eq!(summary.devices.len(), 1);
    gazedeck.stop_broadcaster();

    // The summary read panics: Stop is Ok, validation null, footer.json written.
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("open");
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    std::fs::write(dir.join(VALIDATION_DIR).join("ep-bad.json"), "{ half").unwrap();
    fail_at(Some(SUMMARY_READ));
    let stopped = gazedeck.end_session().await;
    fail_at(None);
    let closed = stopped.expect("a failed summary read never fails Stop").expect("closed");
    assert!(closed.validation.is_none());
    assert!(dir.join("footer.json").is_file(), "the footer was written before the read");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// Stop's quality is the listing's for the same folder: no validation says the not-validated
/// sentence; a corrupt artefact says its could-not-be-read sentence (both problem: the fake device's gaze never reaches a surface);
/// journal and device write failures each give their integrity sentence once; a read that panics
/// gives quality and validation null, Stop still Ok with footer.json written.
#[tokio::test]
async fn closed_recording_quality_is_the_listings() {
    use crate::offline::QualityWord;
    let base = temp_base("quality");
    let listed = |dir: &std::path::Path| {
        serde_json::to_value(crate::offline::listed_recording(dir, None, true).quality).unwrap()
    };

    // An empty `validation/`: not validated.
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("open");
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    let closed = gazedeck.end_session().await.expect("stops").expect("closed");
    let quality = closed.quality.clone().expect("read");
    assert_eq!(quality.word, QualityWord::Problem);
    assert!(quality.reasons.iter().any(|r| r.starts_with("Not validated: no saved validation episode")), "{:?}", quality.reasons);
    assert_eq!(serde_json::to_value(&closed.quality).unwrap(), listed(&dir), "one function, one answer");
    gazedeck.stop_broadcaster();

    // A corrupt artefact: its sentence.
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("open");
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    std::fs::write(dir.join(VALIDATION_DIR).join("ep-bad.json"), "{ half").unwrap();
    let closed = gazedeck.end_session().await.expect("stops").expect("closed");
    let quality = closed.quality.clone().expect("read");
    assert_eq!(quality.word, QualityWord::Problem);
    assert!(quality.reasons.iter().any(|r| r.contains("could not be read")), "{:?}", quality.reasons);
    assert_eq!(serde_json::to_value(&closed.quality).unwrap(), listed(&dir));
    gazedeck.stop_broadcaster();

    // Journal and device write failures: each integrity sentence exactly once.
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("open");
    let ev = gazedeck.orchestrator().session.evidence.clone().expect("open");
    ev.refuse_next_journal_emit_for_tests();
    ev.emit_journal(gazedeck_core::recording::JournalEvent::ValidationRejected { episode_id: "e".into() })
        .expect_err("refused");
    ev.count_write_failures_for_tests(7, 3);
    drop(ev);
    let closed = gazedeck.end_session().await.expect("stops").expect("closed");
    assert!(closed.integrity.journal_io_failures > 0);
    let quality = closed.quality.clone().expect("read");
    assert_ne!(quality.word, QualityWord::Usable);
    assert!(closed.problems().len() >= 2, "{:?}", closed.problems());
    for p in closed.problems() {
        assert_eq!(quality.reasons.iter().filter(|r| *r == p).count(), 1, "{p}: {:?}", quality.reasons);
    }
    assert_eq!(serde_json::to_value(&closed.quality).unwrap(), listed(&dir));
    gazedeck.stop_broadcaster();

    // The read panics: Stop Ok, quality and validation null, footer.json written.
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("open");
    fail_at(Some(SUMMARY_READ));
    let stopped = gazedeck.end_session().await;
    fail_at(None);
    let closed = stopped.expect("a failed read never fails Stop").expect("closed");
    assert!(closed.quality.is_none() && closed.validation.is_none());
    assert!(dir.join("footer.json").is_file());
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// The manifest names device 7 "Cam 1", the footer its live label: Stop's problems, its integrity label and `last_closed` say "Cam 1: ...", as the listing does for that folder.
#[tokio::test]
async fn a_closed_recording_names_devices_as_the_listing_does() {
    let base = temp_base("named");
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("open");
    let path = dir.join(gazedeck_core::recording_format::MANIFEST_FILE);
    let mut manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    manifest["devices"][0]["label"] = "Cam 1".into();
    std::fs::write(&path, manifest.to_string()).unwrap();
    let ev = gazedeck.orchestrator().session.evidence.clone().expect("open");
    ev.count_write_failures_for_tests(7, 3);
    drop(ev);
    let closed = gazedeck.end_session().await.expect("stops").expect("closed");
    let listed = crate::offline::listed_recording(&dir, None, true);
    assert_eq!(closed.problems(), listed.problems.as_slice());
    assert!(closed.problems().iter().any(|p| p.starts_with("Cam 1: ")), "{:?}", closed.problems());
    assert_eq!(closed.integrity.devices[0].label, "Cam 1");
    let last = gazedeck.orchestrator().session.last_closed.clone().expect("closed");
    assert_eq!(last.problems, listed.problems);
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}
