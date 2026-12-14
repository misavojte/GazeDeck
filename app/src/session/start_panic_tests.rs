//! A panic in `start_session`: caught onto the failure path, the
//! session ended, `starting` released, no folder left that holds nothing.
//! Each test awaits the start directly, so a panic that escapes fails it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::tests::{add_device, gazedeck_with_a_device, ready_state};
use super::StartPanic;
use crate::orchestrator::DeviceLiveState;
use crate::{AppEvent, GazeDeck};

/// The entries of a sessions root, sorted.
fn entries(root: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> =
        std::fs::read_dir(root).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    all.sort();
    all
}

/// A GazeDeck with one ready device (7), events into `sink`, and its
/// sessions root holding one earlier recording, so "as before" is not "empty".
async fn with_an_earlier_recording(name: &str, sink: crate::EventSink) -> (GazeDeck, PathBuf, PathBuf) {
    let base = std::env::temp_dir().join(format!("gazedeck-{name}-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_device(&base, 7, ready_state(), sink);
    gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(5)).await.expect("the earlier start records");
    gazedeck.end_session().await.expect("stop");
    add_device(&gazedeck, 7, ready_state());
    let root = gazedeck.orchestrator().settings.sessions_dir();
    (gazedeck, base, root)
}

/// Nothing of the start is left: no device, no start, no keep-awake, no recording.
fn assert_ended(gazedeck: &GazeDeck) {
    assert!(gazedeck.active_device_ids().is_empty(), "every device is stopped");
    let orch = gazedeck.orchestrator();
    assert!(orch.session.starting.is_none(), "the start is released");
    assert!(orch.session.keep_awake.is_none(), "keep-awake is released");
    assert!(orch.session.evidence.is_none(), "no recording is open");
}

/// A panic once every device is active and keep-awake is held: the start
/// returns the panic as its error, the session is ended, and a second start
/// on the same GazeDeck is not refused and records.
#[tokio::test]
async fn start_panic_after_activation_ends_the_session() {
    let (gazedeck, base, root) = with_an_earlier_recording("panic-activation", crate::event::null_sink()).await;
    let before = entries(&root);
    gazedeck.orchestrator().session.panic_at = Some(StartPanic::AfterActivation);

    let err = gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(5)).await.expect_err("the start panicked");

    assert!(err.contains("test seam: panic after activation"), "the panic's message: {err}");
    assert!(!err.contains(super::START_CANCELLED), "not a cancel: {err}");
    assert!(!err.contains("already starting") && !err.contains("Timed out"), "{err}");
    assert_ended(&gazedeck);
    assert_eq!(entries(&root), before, "the sessions root is as it was");

    gazedeck.orchestrator().session.panic_at = None;
    add_device(&gazedeck, 7, ready_state());
    gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(5)).await.expect("the next start records");
    let dir = gazedeck.session_dir().expect("a recording is open");
    assert_eq!(gazedeck.end_session().await.expect("stop").map(|c| c.dir), Some(dir.clone()));
    assert!(dir.join("footer.json").is_file(), "the second start's recording closes as usual");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A panic after the recording's folder exists and before it is published:
/// the folder goes with the session.
#[tokio::test]
async fn start_panic_while_opening_leaves_no_folder() {
    let (gazedeck, base, root) = with_an_earlier_recording("panic-opening", crate::event::null_sink()).await;
    let before = entries(&root);
    gazedeck.orchestrator().session.panic_at = Some(StartPanic::Unpublished);

    let err = gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(5)).await.expect_err("the start panicked");

    assert!(err.contains("test seam: panic while opening"), "the panic's message: {err}");
    assert_ended(&gazedeck);
    assert_eq!(entries(&root), before, "no folder from the panicked start");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// The same panic with a folder that cannot be removed: the operator is told
/// which, on the first device's log, as for a cancelled start.
#[tokio::test]
async fn start_panic_while_opening_names_an_unremovable_folder() {
    let (sink, seen) = crate::tests::recording_sink();
    let (gazedeck, base, root) = with_an_earlier_recording("panic-unremovable", sink).await;
    seen.lock().unwrap().clear();
    {
        let mut orch = gazedeck.orchestrator();
        orch.session.panic_at = Some(StartPanic::Unpublished);
        orch.session.discard_fails = true;
    }

    gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(5)).await.expect_err("the start panicked");

    assert_ended(&gazedeck);
    let warnings: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            AppEvent::DeviceLog { device_id: 7, level, message, .. } if level == "WARN" => Some(message.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(warnings.len(), 1, "one warning: {warnings:?}");
    assert!(warnings[0].contains("could not be removed"), "the discard's wording: {}", warnings[0]);
    let under_root = format!("{}{}", root.display(), std::path::MAIN_SEPARATOR);
    let named = warnings[0].split(&under_root).nth(1).unwrap_or("");
    assert!(named.starts_with(|c: char| c.is_ascii_digit()), "names the session folder: {}", warnings[0]);
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A panic after the publish: the recording is closed with its footer and
/// kept, and the error names its folder so either client reports it.
#[tokio::test]
async fn start_panic_after_publish_names_the_kept_folder() {
    let (gazedeck, base, root) = with_an_earlier_recording("panic-published", crate::event::null_sink()).await;
    let before = entries(&root);
    gazedeck.orchestrator().session.panic_at = Some(StartPanic::AfterPublish);

    let err = gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(5)).await.expect_err("the start panicked");

    assert_ended(&gazedeck);
    let new: Vec<PathBuf> = entries(&root).into_iter().filter(|e| !before.contains(e)).collect();
    assert_eq!(new.len(), 1, "the published folder is kept: {new:?}");
    assert!(new[0].join("footer.json").is_file(), "closed with its footer");
    assert!(err.contains("test seam: panic after the publish"), "the panic's message: {err}");
    assert!(err.contains(&new[0].display().to_string()), "names the kept folder: {err}");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A start dropped by its caller mid-wait releases `starting`; the next
/// start on the same device is not refused, records, and its end takes back
/// what the dropped one left (the device, keep-awake). Nothing here moves
/// the start generation, so both starts share one.
#[tokio::test]
async fn dropped_start_releases_starting() {
    let base = std::env::temp_dir().join(format!("gazedeck-dropped-start-{}", uuid::Uuid::new_v4()));
    let gazedeck =
        std::sync::Arc::new(gazedeck_with_a_device(&base, 7, DeviceLiveState::default(), crate::event::null_sink()));
    let generation = *gazedeck.orchestrator().session.start_generation.borrow();

    let start = {
        let gazedeck = gazedeck.clone();
        tokio::spawn(async move { gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(30)).await })
    };
    while gazedeck.orchestrator().session.starting.is_none() {
        tokio::task::yield_now().await;
    }
    // Past `hold_awake`: the next start's end must take back the request too. Bounded: a refusing backend never stores one.
    tokio::time::timeout(Duration::from_secs(5), async {
        while gazedeck.orchestrator().session.keep_awake.is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("fixture grants keep-awake");
    start.abort();
    assert!(start.await.expect_err("aborted").is_cancelled());

    assert!(gazedeck.orchestrator().session.starting.is_none(), "the dropped start released it");
    assert_eq!(*gazedeck.orchestrator().session.start_generation.borrow(), generation, "no cancel moved it");
    {
        let orch = gazedeck.orchestrator();
        *orch.devices.active.get(&7).expect("device 7 stays active (fixture)").live_state.lock() = ready_state();
    }

    gazedeck.start_session(&[7], Some("P01".into()), Duration::from_secs(5)).await.expect("the next start records");
    let dir = gazedeck.session_dir().expect("published");
    assert_eq!(gazedeck.end_session().await.expect("stop").map(|c| c.dir), Some(dir.clone()));
    assert!(dir.join("footer.json").is_file());
    assert_ended(&gazedeck);
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}
