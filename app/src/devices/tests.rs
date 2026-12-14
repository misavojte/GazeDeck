use crate::tests::recording_sink;
use crate::{AppEvent, GazeDeck, Orchestrator};
use std::sync::Arc;
use crate::orchestrator::DeviceLiveState;

/// A failed activation leaves no trace of the claim: the id is free and the client is told the device is not connected (else it sits in the list looking active and a session records against a tracker with no streams).
#[test]
fn a_rolled_back_activation_frees_the_id_and_says_so() {
    let (sink, seen) = recording_sink();
    let gazedeck = GazeDeck::for_tests_with(Orchestrator::for_tests(), sink);

    let why = gazedeck.rollback_activation(3, "no route to host".into());

    assert_eq!(why, "no route to host", "the reason is returned for the caller's Err");
    assert!(!gazedeck.orchestrator().devices.active.contains_key(&3));
    let seen = seen.lock().unwrap();
    assert!(
        matches!(seen.as_slice(), [AppEvent::DeviceDisconnected { device_id: 3 }]),
        "the client must be told, or the row stays lit: {seen:?}"
    );
}

/// Deactivating something that was never active is not an error, and
/// `live_state` for it is.
#[test]
fn an_inactive_device_deactivates_quietly_and_has_no_live_state() {
    let gazedeck = GazeDeck::for_tests();
    gazedeck.deactivate_device(11);
    assert!(gazedeck.live_state(11).is_err());
    assert!(gazedeck.active_device_ids().is_empty());
}

/// A `DeviceTask` over hand-made streams, as `activate_device` builds one, with the driver's ends handed back: the test is the driver. `driver_stopped` drops the driver's senders when the pipeline stops it (or drops the stop), as a stopping driver does; the `FinishedGuard` stays with the test, which decides when the driver's sessions are gone.
fn device_task(episode_progress: crate::session::EpisodeProgressSlots) -> (
    crate::devices::task::DeviceTask,
    tokio::sync::oneshot::Sender<()>,
    gazedeck_core::device::FinishedGuard,
) {
    use gazedeck_core::device::{gaze_queue_with_capacity, DeviceStreams, DriverFinished};
    let blueprint = gazedeck_core::device::DeviceBlueprint {
        device_type: gazedeck_core::device::DeviceType::Neon,
        device_id_numeric: 4,
        device_id_hardware: "hw".into(),
        name: "Neon".into(),
        label: "Neon".into(),
        address: "192.0.2.1".into(),
        port: 8080,
        calibration: gazedeck_core::camera::CalibrationData::identity(),
        configured_gaze_hz: Some(200),
        calibration_miss: None,
        camera_unit_id: None,
        attached_unit_id: None,
    };
    let setup = crate::config::StudyProfile::default().registration_setup();
    let projection = gazedeck_core::projection::ProjectionStage::for_live(&blueprint, &setup, Default::default())
        .expect("an identity camera projects");
    let (gaze_tx, gaze_rx) = gaze_queue_with_capacity(4);
    let (video_tx, video_rx) = tokio::sync::mpsc::channel(1);
    let (preview_tx, preview_rx) = tokio::sync::watch::channel(None);
    let (device_stop, stop_seen) = tokio::sync::oneshot::channel::<()>();
    let (guard, finished) = DriverFinished::pair();
    // The driver: on its stop (sent or dropped), its senders go, which ends the pipeline's gaze and video loops.
    tokio::spawn(async move {
        let _ = stop_seen.await;
        drop((gaze_tx, video_tx, preview_tx));
    });
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let task = crate::devices::task::DeviceTask {
        blueprint,
        live_state: Arc::new(parking_lot::Mutex::new(DeviceLiveState::default())),
        broadcast: gazedeck_core::current::current(None),
        stop_rx,
        surfaces: setup.surfaces,
        evidence: gazedeck_core::current::current(None),
        streams: DeviceStreams::new(gaze_rx, video_rx, preview_rx, None, device_stop, finished),
        projection: Arc::new(parking_lot::RwLock::new(projection)),
        clock: Default::default(),
        episode_progress,
    };
    (task, stop_tx, guard)
}

/// A one-point episode `ep-wired` on `device_id`.
fn episode_tracker(device_id: u32) -> crate::session::EpisodeTracker {
    let target = gazedeck_core::surface::ValidationTargetMm { x_mm: 100.0, y_mm: 100.0, label: "C".into() };
    crate::session::EpisodeTracker::new(
        "ep-wired".into(),
        device_id,
        0,
        vec![target],
        (200.0, 200.0),
        Default::default(),
        std::time::Instant::now(),
    )
}

/// `episode` of every `device:live_state` event of `device_id` seen.
fn live_state_episodes(seen: &std::sync::Mutex<Vec<AppEvent>>, device_id: u32) -> Vec<Option<String>> {
    seen.lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            AppEvent::LiveState { device_id: d, episode, .. } if *d == device_id => {
                Some(episode.as_ref().map(|p| p.episode_id.clone()))
            }
            _ => None,
        })
        .collect()
}

/// The emit tick pushes into the registry the task holds and carries its snapshot (the session tests read through a seam, not this tick).
#[tokio::test(start_paused = true)]
async fn the_emit_tick_carries_its_registrys_episode_progress() {
    let slots = crate::session::EpisodeProgressSlots::default();
    slots.lock().insert(4, episode_tracker(4));
    let (task, stop_tx, guard) = device_task(slots);
    let (sink, seen) = recording_sink();
    let (signal, _done) = crate::devices::DeviceDone::pair();
    tokio::spawn(task.run(sink, signal));
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let _ = stop_tx.send(());
    drop(guard);
    let episodes = live_state_episodes(&seen, 4);
    assert!(
        !episodes.is_empty() && episodes.iter().all(|e| e.as_deref() == Some("ep-wired")),
        "every emit tick carries the episode: {episodes:?}"
    );
}

/// Real activation hands its task the session's registry: a tracker inserted there after activation reaches the device's events.
#[tokio::test]
async fn activation_hands_the_task_the_sessions_episode_progress() {
    use crate::devices::reread_tests::{listed, Card, MockG3};
    let port = MockG3::new(None, Card::Empty).serve().await;
    let (sink, seen) = recording_sink();
    let deck = GazeDeck::for_tests_with(Orchestrator::for_tests(), sink);
    let logs = std::env::temp_dir().join(format!("gazedeck-progress-wiring-{}", uuid::Uuid::new_v4()));
    let id = {
        let mut orch = deck.orchestrator();
        orch.active_profile = Some(crate::config::StudyProfile {
            bcast_host: "127.0.0.1".into(),
            bcast_port: 0,
            ..crate::config::StudyProfile::default()
        });
        orch.settings.log_folder = logs.clone();
        orch.devices.admit(listed(port, gazedeck_core::camera::CalibrationSource::Device, None), false)
    };
    deck.activate_device(id).await.expect("activates");
    deck.orchestrator().session.episode_progress.lock().insert(id, episode_tracker(id));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !live_state_episodes(&seen, id).iter().any(|e| e.as_deref() == Some("ep-wired")) {
        assert!(
            std::time::Instant::now() < deadline,
            "the activated task never carried the session's episode: {:?}",
            live_state_episodes(&seen, id)
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    deck.deactivate_device(id);
    std::fs::remove_dir_all(&logs).ok();
}

/// Done follows the driver's `finished`, not the pipeline's join alone.
#[tokio::test(start_paused = true)]
async fn the_done_handle_waits_for_the_driver_streams() {
    let (task, stop_tx, guard) = device_task(Default::default());
    let (signal, mut done) = crate::devices::DeviceDone::pair();
    tokio::spawn(task.run(Arc::new(|_| {}), signal));
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    stop_tx.send(()).expect("the task is listening");
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(500), done.wait()).await.is_err(),
        "done fired while the driver still held a session"
    );
    drop(guard);
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(1), done.wait()).await.is_ok(),
        "done fires once the driver's sessions are gone"
    );
    assert!(done.is_done());
}

/// A panic in the pipeline (here the event sink, on its first event, before the streams are taken apart) still orders done after `finished`.
#[tokio::test(start_paused = true)]
async fn the_done_handle_waits_for_the_driver_streams_when_the_task_panics() {
    let (task, _stop_tx, guard) = device_task(Default::default());
    let (signal, mut done) = crate::devices::DeviceDone::pair();
    tokio::spawn(task.run(Arc::new(|_| panic!("scripted panic in the event sink")), signal));
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(500), done.wait()).await.is_err(),
        "a panicking task released done while the driver still held a session"
    );
    drop(guard);
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(1), done.wait()).await.is_ok(),
        "done fires once the driver's sessions are gone, panic or not"
    );
}

/// A unit keeps its label across processes (`DeviceLabels`).
pub(crate) mod labels {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use gazedeck_core::camera::CalibrationData;
    use gazedeck_core::device::{DeviceBlueprint, DeviceType};

    use crate::blocking::test_hooks::{disarm, hold_next};
    use crate::devices::device_labels::{DeviceLabels, LabelEntry, FILE_NAME};
    use crate::tests::recording_sink;
    use crate::{AppEvent, GazeDeck, Orchestrator};

    pub(crate) struct Dir(pub(crate) PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    pub(crate) fn temp() -> Dir {
        Dir(std::env::temp_dir().join(format!("gazedeck-labels-{}", uuid::Uuid::new_v4())))
    }
    pub(crate) fn config(dir: &Dir) -> PathBuf {
        dir.0.join("config")
    }
    pub(crate) fn labels_file(dir: &Dir) -> PathBuf {
        config(dir).join(FILE_NAME)
    }

    /// A process on the config dir in `dir`, recordings under
    /// `dir/logs/sessions`, its events kept.
    pub(crate) fn deck(dir: &Dir) -> (GazeDeck, Arc<Mutex<Vec<AppEvent>>>) {
        let (sink, seen) = recording_sink();
        let g = GazeDeck::for_tests_with(Orchestrator::at(config(dir), crate::orchestrator::test_log_folder(&config(dir))), sink);
        g.orchestrator().settings.log_folder = dir.0.join("logs");
        (g, seen)
    }

    pub(crate) fn unit(t: DeviceType, hw: &str, address: &str) -> DeviceBlueprint {
        DeviceBlueprint {
            device_type: t,
            device_id_numeric: 0,
            device_id_hardware: hw.into(),
            name: format!("{t:?} {hw}"),
            label: String::new(),
            address: address.into(),
            port: 8080,
            calibration: CalibrationData::identity(),
            configured_gaze_hz: None,
            calibration_miss: None,
            camera_unit_id: None,
            attached_unit_id: None,
        }
    }
    pub(crate) fn neon(hw: &str) -> DeviceBlueprint {
        unit(DeviceType::Neon, hw, "192.0.2.10")
    }

    /// Admit as discovery does: a fresh probe id, then the shared path.
    pub(crate) async fn admit(g: &GazeDeck, mut bp: DeviceBlueprint, manual: bool) -> (u32, String) {
        bp.device_id_numeric = g.orchestrator().devices.next_id();
        let a = g.admit_probed(bp, manual).await;
        (a.device_id, a.label)
    }
    async fn label_of(g: &GazeDeck, bp: DeviceBlueprint) -> String {
        admit(g, bp, false).await.1
    }

    pub(crate) fn stored(dir: &Dir) -> Vec<LabelEntry> {
        DeviceLabels::at(&config(dir)).load().unwrap_or_else(|e| panic!("{e}"))
    }
    pub(crate) fn stored_label(dir: &Dir, hw: &str) -> Option<String> {
        stored(dir).into_iter().find(|e| e.hardware_id.eq_ignore_ascii_case(hw)).map(|e| e.label)
    }
    pub(crate) fn logs(seen: &Arc<Mutex<Vec<AppEvent>>>, level: &str) -> Vec<String> {
        seen.lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                AppEvent::DeviceLog { level: l, message, .. } if l == level => Some(message.clone()),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn a_unit_keeps_its_label_across_processes_whatever_the_discovery_order() {
        let dir = temp();
        let (g1, _) = deck(&dir);
        assert_eq!(label_of(&g1, neon("PHONE-A")).await, "Pupil Neon 1");
        assert_eq!(label_of(&g1, neon("PHONE-B")).await, "Pupil Neon 2");

        let (g2, _) = deck(&dir);
        assert_eq!(label_of(&g2, neon("PHONE-B")).await, "Pupil Neon 2", "B found first keeps its label");
        assert_eq!(label_of(&g2, neon("PHONE-A")).await, "Pupil Neon 1");

        let (g3, _) = deck(&dir);
        assert_eq!(label_of(&g3, neon("PHONE-B")).await, "Pupil Neon 2");
        assert_eq!(label_of(&g3, neon("PHONE-C")).await, "Pupil Neon 3", "absent A keeps its label reserved");
        let g3_unit = unit(DeviceType::TobiiG3, "TG03B-1", "192.0.2.11");
        assert_eq!(label_of(&g3, g3_unit).await, "Tobii G3 1");
        assert_eq!(stored(&dir).len(), 4);
    }

    #[tokio::test]
    async fn a_rename_survives_the_process_and_takes_an_absent_units_label() {
        let dir = temp();
        let (g1, _) = deck(&dir);
        label_of(&g1, neon("PHONE-A")).await;
        let (b, _) = admit(&g1, neon("PHONE-B"), false).await;
        label_of(&g1, neon("PHONE-C")).await;
        g1.rename_device_label(b, "Left desk").await.unwrap_or_else(|e| panic!("{e}"));

        let (g2, seen) = deck(&dir);
        assert_eq!(label_of(&g2, neon("PHONE-B")).await, "Left desk", "the rename outlived its process");
        let (c, c_label) = admit(&g2, neon("PHONE-C"), false).await;
        assert_eq!(c_label, "Pupil Neon 3");
        g2.rename_device_label(c, "Pupil Neon 1").await.unwrap_or_else(|e| panic!("label of absent A: {e}"));
        assert!(logs(&seen, "INFO").iter().any(|m| m.contains("PHONE-A")), "the operator is told whose label it was");

        // Refusals leave the file as it is.
        let before = std::fs::read(labels_file(&dir)).unwrap();
        let (b2, _) = admit(&g2, neon("PHONE-B"), false).await;
        assert!(g2.rename_device_label(b2, "Pupil Neon 1").await.is_err(), "the label of a listed device");
        assert!(g2.rename_device_label(b2, "  ").await.is_err(), "an empty label");
        let base = dir.0.join("rec");
        let rec = gazedeck_core::recording::Recording::new_in(base, Some("live".into()), vec![]).unwrap();
        g2.orchestrator().session.evidence = Some(Arc::new(rec));
        assert!(g2.rename_device_label(b2, "Right desk").await.is_err(), "while evidence records");
        g2.orchestrator().session.evidence = None;
        assert_eq!(std::fs::read(labels_file(&dir)).unwrap(), before, "refused renames write nothing");

        let (g3, _) = deck(&dir);
        let a = label_of(&g3, neon("PHONE-A")).await;
        assert!(!["Pupil Neon 1", "Pupil Neon 3", "Left desk"].contains(&a.as_str()), "A gets a fresh label: {a}");
        assert_eq!(stored_label(&dir, "PHONE-A").as_deref(), Some(a.as_str()));
        let labels: Vec<String> = stored(&dir).into_iter().map(|e| e.label).collect();
        let mut unique = labels.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), labels.len(), "every entry distinct: {labels:?}");
    }

    /// In one process: A leaves the list, C takes the label of A, A comes
    /// back. A must not come back under it (two devices, one evidence folder).
    #[tokio::test]
    async fn a_label_taken_from_an_absent_unit_is_not_given_back_in_the_same_process() {
        let dir = temp();
        let (g, _) = deck(&dir);
        let (a, a_label) = admit(&g, neon("PHONE-A"), false).await;
        let (c, _) = admit(&g, neon("PHONE-C"), false).await;
        g.forget_device(a).unwrap_or_else(|e| panic!("{e}"));
        g.rename_device_label(c, &a_label).await.unwrap_or_else(|e| panic!("{e}"));
        let (a_again, back) = admit(&g, neon("PHONE-A"), false).await;
        assert_eq!(a_again, a, "same row");
        assert_ne!(back, a_label, "the label stays with C");
        assert_eq!(stored_label(&dir, "PHONE-A").as_deref(), Some(back.as_str()));
        assert_eq!(stored_label(&dir, "PHONE-C").as_deref(), Some(a_label.as_str()));
    }

    #[tokio::test]
    async fn a_rename_that_cannot_be_written_is_refused_and_changes_nothing() {
        let dir = temp();
        let (g, _) = deck(&dir);
        let (a, label) = admit(&g, neon("PHONE-A"), false).await;
        let file = labels_file(&dir);
        let mut perms = std::fs::metadata(&file).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&file, perms.clone()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(config(&dir), std::fs::Permissions::from_mode(0o555)).unwrap();
        }
        let before = std::fs::read(&file).unwrap();
        let err = g.rename_device_label(a, "Left desk").await.unwrap_err();
        assert!(err.contains(FILE_NAME), "{err}");
        assert_eq!(std::fs::read(&file).unwrap(), before);
        let shown = g.system_status().devices.into_iter().find(|d| d.device_id == a).unwrap().label;
        assert_eq!(shown, label, "the shown label is unchanged");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(config(&dir), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&file, perms).unwrap();
    }

    #[tokio::test]
    async fn a_rename_on_a_corrupt_label_file_is_refused() {
        let dir = temp();
        let (g, _) = deck(&dir);
        let (a, _) = admit(&g, neon("PHONE-A"), false).await;
        std::fs::write(labels_file(&dir), b"{ not json").unwrap();
        let err = g.rename_device_label(a, "Left desk").await.unwrap_err();
        assert!(err.contains(FILE_NAME), "{err}");
        assert_eq!(std::fs::read(labels_file(&dir)).unwrap(), b"{ not json");
    }

    #[tokio::test]
    async fn an_address_keyed_device_is_not_remembered() {
        let dir = temp();
        let (g, seen) = deck(&dir);
        let (n, _) = admit(&g, unit(DeviceType::Neon, "192.0.2.7", "192.0.2.7"), true).await;
        label_of(&g, unit(DeviceType::TobiiG3, "192.0.2.8", "g3.local")).await;
        label_of(&g, unit(DeviceType::Neon, "fe80::1", "neon.local")).await;
        label_of(&g, unit(DeviceType::Neon, "neon2.local", "neon2.local")).await;
        g.rename_device_label(n, "Left desk").await.unwrap_or_else(|e| panic!("{e}"));
        assert!(
            logs(&seen, "INFO").iter().any(|m| m.contains("Left desk") && m.contains("this run only")),
            "a rename that cannot be kept says so"
        );
        assert!(!labels_file(&dir).exists(), "no address-keyed entry written");

        let (g2, _) = deck(&dir);
        let other = unit(DeviceType::Neon, "PHONE-X", "192.0.2.7");
        assert_eq!(label_of(&g2, other).await, "Pupil Neon 1", "the address names no unit");
    }

    #[tokio::test]
    async fn a_unit_seen_in_two_cases_keeps_one_label_and_one_row() {
        let dir = temp();
        let (g, _) = deck(&dir);
        let lower = unit(DeviceType::TobiiG3, "tg03b-080200004381", "192.0.2.12");
        let upper = unit(DeviceType::TobiiG3, "TG03B-080200004381", "192.0.2.12");
        let (id1, l1) = admit(&g, lower, false).await;
        let (id2, l2) = admit(&g, upper, true).await;
        assert_eq!((id1, l1.as_str()), (id2, l2.as_str()));
        assert_eq!(g.system_status().devices.len(), 1, "one row");
        assert_eq!(stored(&dir).len(), 1, "one entry");
        let next = unit(DeviceType::TobiiG3, "TG03B-2", "192.0.2.13");
        assert_eq!(label_of(&g, next).await, "Tobii G3 2");
    }

    pub(crate) fn recording(dir: &Dir, name: &str, started_at: &str, devices: &[(&str, &str)]) -> PathBuf {
        recording_of(dir, name, started_at, DeviceType::Neon, devices)
    }

    /// `device_type` through serde, the writer's spelling.
    fn recording_of(dir: &Dir, name: &str, started_at: &str, tracker: DeviceType, devices: &[(&str, &str)]) -> PathBuf {
        let session = dir.0.join("logs").join("sessions").join(name);
        std::fs::create_dir_all(&session).unwrap();
        let devices: Vec<serde_json::Value> = devices
            .iter()
            .map(|(hw, label)| serde_json::json!({ "label": label, "device_type": tracker, "hardware_id": hw }))
            .collect();
        let manifest = serde_json::json!({
            "session_id": name, "schema_version": gazedeck_core::recording_format::FORMAT_VERSION, "started_at": started_at, "devices": devices,
        });
        std::fs::write(session.join("manifest.json"), serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
        session
    }
    fn tree_bytes(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                if e.file_type().unwrap().is_dir() {
                    out.push((e.path(), Vec::new()));
                    stack.push(e.path());
                } else {
                    out.push((e.path(), std::fs::read(e.path()).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    #[tokio::test]
    async fn a_first_label_is_taken_from_the_newest_recording_of_that_unit() {
        let dir = temp();
        recording(&dir, "old", "2026-01-01T09:00:00+01:00", &[("PHONE-A", "Pupil Neon 1"), ("PHONE-B", "Pupil Neon 2")]);
        recording(&dir, "new", "2026-02-01T09:00:00+01:00", &[("phone-a", "Pupil Neon 2"), ("PHONE-B", "Pupil Neon 1")]);
        let sessions = dir.0.join("logs").join("sessions");
        let before = tree_bytes(&sessions);
        let (g, _) = deck(&dir);
        assert_eq!(label_of(&g, neon("PHONE-A")).await, "Pupil Neon 2");
        assert_eq!(label_of(&g, neon("PHONE-B")).await, "Pupil Neon 1");
        assert_eq!(label_of(&g, neon("PHONE-C")).await, "Pupil Neon 3", "a unit in no manifest: first free");
        assert_eq!(stored_label(&dir, "PHONE-A").as_deref(), Some("Pupil Neon 2"));
        assert_eq!(stored_label(&dir, "PHONE-B").as_deref(), Some("Pupil Neon 1"));
        assert_eq!(tree_bytes(&sessions), before, "recordings are only read");
    }

    /// A G3 unit's label from a past recording seeds it, as a Neon's does.
    #[tokio::test]
    async fn a_past_g3_recording_seeds_its_label() {
        let dir = temp();
        recording_of(&dir, "g3", "2026-01-01T09:00:00+01:00", DeviceType::TobiiG3, &[("TG03B-7", "Left desk G3")]);
        let (g, _) = deck(&dir);
        assert_eq!(label_of(&g, unit(DeviceType::TobiiG3, "TG03B-7", "192.0.2.17")).await, "Left desk G3");
        assert_eq!(stored_label(&dir, "TG03B-7").as_deref(), Some("Left desk G3"));
    }

    #[tokio::test]
    async fn a_recorded_label_two_units_carry_goes_to_the_newer_recording() {
        let dir = temp();
        recording(&dir, "old", "2026-01-01T09:00:00+01:00", &[("PHONE-A", "Pupil Neon 1")]);
        recording(&dir, "new", "2026-02-01T09:00:00+01:00", &[("PHONE-B", "Pupil Neon 1")]);
        let (g, seen) = deck(&dir);
        let a = label_of(&g, neon("PHONE-A")).await;
        assert_ne!(a, "Pupil Neon 1", "the recording of B is newer");
        assert!(logs(&seen, "WARN").iter().any(|m| m.contains("PHONE-A") && m.contains("PHONE-B")));
        assert_eq!(label_of(&g, neon("PHONE-B")).await, "Pupil Neon 1");
    }

    #[tokio::test]
    async fn a_missing_recordings_root_seeds_nothing_and_says_nothing() {
        let dir = temp();
        let (g, seen) = deck(&dir);
        assert_eq!(label_of(&g, neon("PHONE-A")).await, "Pupil Neon 1");
        assert!(logs(&seen, "WARN").is_empty());
    }

    #[tokio::test]
    async fn a_corrupt_label_file_is_left_alone_and_said_once() {
        let dir = temp();
        std::fs::create_dir_all(config(&dir)).unwrap();
        std::fs::write(labels_file(&dir), b"garbage").unwrap();
        let (g, seen) = deck(&dir);
        assert_eq!(label_of(&g, neon("PHONE-A")).await, "Pupil Neon 1");
        assert_eq!(label_of(&g, neon("PHONE-B")).await, "Pupil Neon 2");
        assert_eq!(std::fs::read(labels_file(&dir)).unwrap(), b"garbage");
        let warned: Vec<String> = logs(&seen, "WARN").into_iter().filter(|m| m.contains(FILE_NAME)).collect();
        assert_eq!(warned.len(), 1, "{warned:?}");

        let newer = br#"{"version":2,"labels":[]}"#;
        std::fs::write(labels_file(&dir), newer).unwrap();
        let (g2, _) = deck(&dir);
        label_of(&g2, neon("PHONE-A")).await;
        assert_eq!(std::fs::read(labels_file(&dir)).unwrap(), newer, "a newer file is not clobbered");
    }

    #[tokio::test]
    async fn a_remembered_label_held_by_a_listed_device_is_not_reused() {
        let dir = temp();
        std::fs::create_dir_all(config(&dir)).unwrap();
        let file = serde_json::json!({ "version": 1, "labels": [
            { "device_type": "neon", "hardware_id": "PHONE-X", "label": "Pupil Neon 1" },
            { "device_type": "neon", "hardware_id": "PHONE-Y", "label": "Pupil Neon 1" },
        ]});
        std::fs::write(labels_file(&dir), file.to_string()).unwrap();
        let (g, seen) = deck(&dir);
        assert_eq!(label_of(&g, neon("PHONE-X")).await, "Pupil Neon 1");
        assert_eq!(label_of(&g, neon("PHONE-Y")).await, "Pupil Neon 2");
        assert!(logs(&seen, "WARN").iter().any(|m| m.contains("PHONE-X") && m.contains("PHONE-Y")));
    }

    #[tokio::test]
    async fn a_write_keeps_entries_another_process_wrote() {
        let dir = temp();
        let (g, _) = deck(&dir);
        let other = DeviceLabels::at(&config(&dir));
        let sessions = dir.0.join("logs").join("sessions");

        // The snapshot for Y predates the entry another process writes for X.
        let snapshot = other.recall(DeviceType::Neon, "PHONE-Y", true, &sessions);
        other.rename(DeviceType::Neon, "PHONE-X", "Left desk").unwrap();
        let mut y = neon("PHONE-Y");
        y.device_id_numeric = g.orchestrator().devices.next_id();
        assert_eq!(g.admit_recalled(y, false, snapshot).await.label, "Pupil Neon 1");
        assert_eq!(stored_label(&dir, "PHONE-X").as_deref(), Some("Left desk"));
        assert_eq!(stored_label(&dir, "PHONE-Y").as_deref(), Some("Pupil Neon 1"));

        // The snapshot for Z predates its own entry: that label is adopted.
        let snapshot = other.recall(DeviceType::Neon, "PHONE-Z", true, &sessions);
        other.rename(DeviceType::Neon, "PHONE-Z", "Right desk").unwrap();
        let mut z = neon("PHONE-Z");
        z.device_id_numeric = g.orchestrator().devices.next_id();
        assert_eq!(g.admit_recalled(z, false, snapshot).await.label, "Right desk");

        // The snapshot for W predates an entry of V holding the label W would get.
        let snapshot = other.recall(DeviceType::Neon, "PHONE-W", true, &sessions);
        other.rename(DeviceType::Neon, "PHONE-V", "Pupil Neon 2").unwrap();
        let mut w = neon("PHONE-W");
        w.device_id_numeric = g.orchestrator().devices.next_id();
        assert_eq!(g.admit_recalled(w, false, snapshot).await.label, "Pupil Neon 3", "not a second 'Pupil Neon 2'");
        assert_eq!(stored_label(&dir, "PHONE-V").as_deref(), Some("Pupil Neon 2"));
        assert_eq!(stored_label(&dir, "PHONE-W").as_deref(), Some("Pupil Neon 3"));
        assert_eq!(stored(&dir).len(), 5);
    }

    /// Writes of one process are serialised: none overwrites another read.
    #[test]
    fn concurrent_writes_in_one_process_keep_every_entry() {
        let dir = temp();
        let store = DeviceLabels::at(&config(&dir));
        let threads: Vec<_> = (0..2)
            .map(|t| {
                let store = store.clone();
                std::thread::spawn(move || {
                    for i in 0..10 {
                        store.remember_first(DeviceType::Neon, &format!("PHONE-{t}-{i}"), &format!("L {t} {i}")).unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(stored(&dir).len(), 20);
    }

    #[tokio::test]
    async fn an_old_recording_keeps_its_labels_after_the_unit_is_relabelled() {
        let dir = temp();
        let session = recording(&dir, "old", "2026-01-01T09:00:00+01:00", &[("PHONE-A", "Pupil Neon 1")]);
        let device_dir = session.join("devices").join("pupil-neon-1");
        std::fs::create_dir_all(&device_dir).unwrap();
        std::fs::write(device_dir.join("gaze.jsonl"), b"{}\n").unwrap();
        let before = tree_bytes(&session);
        let (g, _) = deck(&dir);
        let (a, label) = admit(&g, neon("PHONE-A"), false).await;
        assert_eq!(label, "Pupil Neon 1", "seeded from the recording");
        g.rename_device_label(a, "Left desk").await.unwrap_or_else(|e| panic!("{e}"));
        let listed = g.recorded_sessions().await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(tree_bytes(&session), before, "folder names and manifest label untouched");

        // Forget, then a new process: the remembered label comes back.
        g.forget_device(a).unwrap();
        let (g2, _) = deck(&dir);
        assert_eq!(label_of(&g2, neon("PHONE-A")).await, "Left desk");
    }

    /// A rename refused in its commit, after its write, takes the
    /// write back. Setup: absent U holds the target label (its entry first
    /// in the file), listed D and C; returns (deck, D, C, U's label).
    async fn refused_rename_setup(dir: &Dir) -> (GazeDeck, u32, u32, String) {
        let (g, _) = deck(dir);
        let (u, u_label) = admit(&g, neon("PHONE-U"), false).await;
        let (d, _) = admit(&g, neon("PHONE-D"), false).await;
        let (c, _) = admit(&g, neon("PHONE-C"), false).await;
        g.forget_device(u).unwrap_or_else(|e| panic!("{e}"));
        (g, d, c, u_label)
    }
    fn shown(g: &GazeDeck, id: u32) -> String {
        g.system_status().devices.into_iter().find(|d| d.device_id == id).unwrap().label
    }
    fn evidence(g: &GazeDeck, dir: &Dir) {
        let rec = gazedeck_core::recording::Recording::new_in(dir.0.join("rec"), Some("live".into()), vec![]).unwrap();
        g.orchestrator().session.evidence = Some(Arc::new(rec));
    }

    #[tokio::test]
    async fn a_rename_refused_after_its_write_restores_the_file() {
        let dir = temp();
        let (g, d, _, target) = refused_rename_setup(&dir).await;
        let old = shown(&g, d);
        let before = std::fs::read(labels_file(&dir)).unwrap();
        let held = hold_next();
        let interfere = async {
            held.entered().await;
            evidence(&g, &dir);
            held.release();
        };
        let (result, ()) = tokio::join!(g.rename_device_label(d, &target), interfere);
        assert_eq!(result.unwrap_err(), "Cannot rename device while recording");
        assert_eq!(shown(&g, d), old);
        assert_eq!(std::fs::read(labels_file(&dir)).unwrap(), before, "U's entry, D's label, the order");
        assert!(!disarm());
    }

    #[tokio::test]
    async fn a_rename_refused_by_a_slug_taken_during_its_write_restores_the_file() {
        let dir = temp();
        let (g, d, c, target) = refused_rename_setup(&dir).await;
        let old = shown(&g, d);
        let before = std::fs::read(labels_file(&dir)).unwrap();
        let held = hold_next();
        let interfere = async {
            held.entered().await;
            g.orchestrator().devices.discovered.get_mut(&c).unwrap().label = target.clone();
            held.release();
        };
        let (result, ()) = tokio::join!(g.rename_device_label(d, &target), interfere);
        assert!(result.unwrap_err().contains("collides"));
        assert_eq!(shown(&g, d), old);
        assert_eq!(std::fs::read(labels_file(&dir)).unwrap(), before);
        assert!(!disarm());
    }

    #[tokio::test]
    async fn a_rename_whose_restore_cannot_run_keeps_the_refusal_and_the_file() {
        let dir = temp();
        let (g, d, _, target) = refused_rename_setup(&dir).await;
        let old = shown(&g, d);
        let held = hold_next();
        let interfere = async {
            held.entered().await;
            evidence(&g, &dir);
            held.release();
            // Armed before the rename is polled again: its restore parks.
            let restore = hold_next();
            restore.entered().await;
            std::fs::write(labels_file(&dir), b"written by another process: not json").unwrap();
            restore.release();
        };
        let (result, ()) = tokio::join!(g.rename_device_label(d, &target), interfere);
        assert_eq!(result.unwrap_err(), "Cannot rename device while recording");
        assert_eq!(shown(&g, d), old);
        assert_eq!(std::fs::read(labels_file(&dir)).unwrap(), b"written by another process: not json");
        assert!(!disarm(), "the restore took its hold");
    }

    /// Two renames of one device in flight could be
    /// restored in the wrong order; the second is refused instead.
    #[tokio::test]
    async fn a_second_rename_of_a_device_while_one_is_written_is_refused_labels() {
        let dir = temp();
        let (g, d, _, _) = refused_rename_setup(&dir).await;
        let before = std::fs::read(labels_file(&dir)).unwrap();
        let held = hold_next();
        let interfere = async {
            held.entered().await;
            let second = g.rename_device_label(d, "Right desk").await;
            assert_eq!(second.unwrap_err(), "A rename of this device is still being written");
            assert_eq!(std::fs::read(labels_file(&dir)).unwrap(), before, "the second wrote nothing");
            held.release();
        };
        let (first, ()) = tokio::join!(g.rename_device_label(d, "Left desk"), interfere);
        first.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(shown(&g, d), "Left desk");
        g.rename_device_label(d, "Right desk").await.unwrap_or_else(|e| panic!("released once done: {e}"));
        assert_eq!(stored_label(&dir, "PHONE-D").as_deref(), Some("Right desk"));
        assert!(!disarm());
    }
}

/// Silent-link WARN is a link-topic line (GUI shows banner, no toast) naming the label, seconds and Wi-Fi remedy.
#[test]
fn a_silent_link_warn_is_a_link_line_naming_wifi() {
    let AppEvent::DeviceLog { device_id: 7, level, message, topic } =
        super::task::silent_link_log(7, "Neon A", 5)
    else {
        panic!("not a DeviceLog for device 7");
    };
    assert_eq!(topic, gazedeck_core::logging::LogTopic::Link);
    assert_eq!(level, "WARN");
    assert_eq!(
        message,
        "Neon A: connection open but no gaze or video for 5 s. Check the device's Wi-Fi; the stream reconnects on its own once data resumes or the link is torn down."
    );
}
