use super::*;
use std::sync::Arc;
use tokio::sync::oneshot;
use gazedeck_core::device::{DeviceBlueprint, DeviceType};
use crate::devices::{ActivationOutcome, Device, DeviceRegistry, EXPIRE_AFTER_FAILED_SCANS};
use gazedeck_core::camera::CalibrationData;

fn blueprint(device_id: u32) -> DeviceBlueprint {
    DeviceBlueprint {
        device_type: DeviceType::Neon,
        device_id_numeric: device_id,
        device_id_hardware: format!("hw-{device_id}"),
        name: format!("Neon {device_id}"),
        label: format!("Pupil Neon {device_id}"),
        // 192.0.2.0/24 is the RFC 5737 documentation range: never a real device.
        address: "192.0.2.1".into(),
        port: 8080,
        calibration: CalibrationData::identity(),
        configured_gaze_hz: Some(200),
        calibration_miss: None,
        camera_unit_id: None,
        attached_unit_id: None,
    }
}

/// A cluster as `activate_device` builds it: the stop signal and the completion handle its task drops on exit. The task ends are returned so a test decides when the "task" dies.
#[allow(clippy::type_complexity)]
fn cluster(
    device_id: u32,
) -> (Device, oneshot::Receiver<()>, crate::devices::DoneSignal) {
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let (done_tx, done_rx) = crate::devices::DeviceDone::pair();
    (
        Device {
            blueprint: blueprint(device_id),
            live_state: Arc::new(parking_lot::Mutex::new(DeviceLiveState::default())),
            stop_tx,
            done_rx,
            clock: Default::default(),
            log: Arc::new(|_: u32, _: &str, _: &str, _| {}),
            scene_lag_us: Default::default(),
            scene_lag_episode: None,
            battery_poll: Default::default(),
        },
        stop_rx,
        done_tx,
    )
}

/// The activation is visible the instant it is claimed (the cluster is the claim); nothing observes a half-activated device.
#[test]
fn claiming_an_activation_publishes_the_cluster_immediately() {
    let mut reg = DeviceRegistry::new();
    let (c, _stop_rx, _done_tx) = cluster(7);
    assert!(matches!(
        reg.claim_activation(7, c),
        ActivationOutcome::Claimed { previous: None }
    ));
    assert!(reg.active.contains_key(&7));
}

/// A second, interleaved `activate_device` must not spawn a pipeline: check and insert share one critical section.
#[test]
fn a_second_activation_of_the_same_device_is_refused() {
    let mut reg = DeviceRegistry::new();
    let (first, _stop_rx, _done_tx) = cluster(7);
    let _ = reg.claim_activation(7, first);

    let (second, second_stop_rx, _second_done) = cluster(7);
    assert!(matches!(
        reg.claim_activation(7, second),
        ActivationOutcome::AlreadyActive
    ));
    // The refused cluster was dropped, so its stop channel is closed: no second pipeline can wait on a signal nobody holds.
    let mut second_stop_rx = second_stop_rx;
    assert_eq!(second_stop_rx.try_recv(), Err(oneshot::error::TryRecvError::Closed));
    assert_eq!(reg.active.len(), 1, "one cluster, not two");
}

/// A deactivate arriving at any point after the claim reaches the device: the stop is delivered and the id is gone (the cluster is inserted before the spawn).
#[test]
fn deactivating_reaches_a_device_whose_task_has_not_started_yet() {
    let mut reg = DeviceRegistry::new();
    let (c, mut stop_rx, _done_tx) = cluster(7);
    let _ = reg.claim_activation(7, c);

    assert!(reg.begin_deactivation(7), "the cluster was there to stop");
    assert!(!reg.active.contains_key(&7), "and the operator's instruction stuck");
    assert_eq!(
        stop_rx.try_recv(),
        Ok(()),
        "the stop signal reached the task's receiver, spawned or not"
    );
}

/// Idempotent for the button, but the registry must not claim to have deactivated something it never found.
#[test]
fn deactivating_an_inactive_device_reports_that_nothing_was_stopped() {
    let mut reg = DeviceRegistry::new();
    assert!(!reg.begin_deactivation(7));
    assert!(!reg.is_stopping(7), "nothing was torn down, so nothing is pending");
}

/// After a deactivation the id is re-activatable, and the next activation is handed its predecessor's completion handle (two pipelines for one device could write rows under one `device_id`).
#[test]
fn reactivating_hands_over_the_previous_incarnations_completion_handle() {
    let mut reg = DeviceRegistry::new();
    let (first, _stop_rx, first_done_tx) = cluster(7);
    let _ = reg.claim_activation(7, first);
    assert!(reg.begin_deactivation(7));
    assert!(reg.is_stopping(7));

    let (second, _stop_rx2, _done2) = cluster(7);
    let ActivationOutcome::Claimed { previous } = reg.claim_activation(7, second) else {
        panic!("a deactivated id must be activatable again");
    };
    let previous = previous.expect("the predecessor was still unwinding");
    assert!(!previous.is_done(), "not resolved while the old task is alive");

    // The old task exits by dropping its sender, how every exit path (a panic included) reports itself.
    drop(first_done_tx);
    assert!(previous.is_done(), "a dropped signal resolves the wait; every exit path reports itself");
    assert!(!reg.is_stopping(7), "the handle was consumed by the new activation");
}

/// A first-ever activation has nothing to wait for.
#[test]
fn a_fresh_activation_waits_for_nothing() {
    let mut reg = DeviceRegistry::new();
    let (c, _stop_rx, _done_tx) = cluster(9);
    assert!(matches!(
        reg.claim_activation(9, c),
        ActivationOutcome::Claimed { previous: None }
    ));
}

/// A device that stops answering its control API is reported with how long ago it last answered; the verdict is forgotten on activation (the streams supersede it).
#[test]
fn reachability_is_reported_for_inactive_devices_only() {
    let mut orch = Orchestrator::for_tests();
    orch.devices.discovered.insert(7, blueprint(7));
    let info = |orch: &Orchestrator| orch.system_status().devices[0].clone();

    assert!(info(&orch).reachable, "probed into `discovered` counts as seen");
    orch.devices.note_reachability(7, true);
    assert!(info(&orch).reachable);

    orch.devices.note_reachability(7, false);
    let d = info(&orch);
    assert!(!d.reachable);
    assert!(d.unreachable_for_s.is_some(), "it did answer once, so say how long ago");

    let (c, _stop_rx, _done_tx) = cluster(7);
    let _ = orch.devices.claim_activation(7, c);
    let d = info(&orch);
    assert!(d.active && d.reachable && d.unreachable_for_s.is_none());
    assert!(
        orch.devices.inactive_blueprints().is_empty(),
        "an active device is never pinged"
    );
}

/// An mDNS device leaves the list after `EXPIRE_AFTER_FAILED_SCANS` consecutive failed pings, one success resets the count, a manual entry never expires.
#[test]
fn discovered_devices_expire_after_consecutive_failures_manual_ones_do_not() {
    let mut reg = DeviceRegistry::new();
    let mut a = blueprint(reg.next_id());
    a.device_id_hardware = "hw-a".into();
    let mut b = blueprint(reg.next_id());
    b.device_id_hardware = "hw-b".into();
    let found = reg.admit(a, false);
    let typed = reg.admit(b, true);
    assert!(reg.discovered.contains_key(&found) && reg.discovered.contains_key(&typed));

    for _ in 0..EXPIRE_AFTER_FAILED_SCANS - 1 {
        reg.note_reachability(found, false);
        reg.note_reachability(typed, false);
    }
    reg.note_reachability(found, true);
    reg.note_reachability(found, false);
    assert!(reg.expire_unreachable().is_empty(), "a success in between resets the count");

    for _ in 0..EXPIRE_AFTER_FAILED_SCANS {
        reg.note_reachability(found, false);
        reg.note_reachability(typed, false);
    }
    let gone = reg.expire_unreachable();
    assert_eq!(gone.len(), 1);
    assert!(!reg.discovered.contains_key(&found), "the mDNS entry expired");
    assert!(reg.discovered.contains_key(&typed), "the manual entry stayed");
    assert!(!reg.is_reachable(typed), "and still reads unreachable");

    assert!(reg.forget(typed).is_ok());
    assert!(reg.discovered.is_empty());
}

/// A device that left the list and comes back is the same device: same numeric id (the frontend's row key) and label (the evidence subdirectory), including a rename in between. A fresh hardware id gets the smallest label no listed device or identity holds.
#[test]
fn a_returning_device_keeps_its_id_and_label() {
    let mut reg = DeviceRegistry::new();
    let mut first = blueprint(reg.next_id());
    first.label = String::new();
    let id = reg.admit(first, false);
    assert_eq!(reg.discovered[&id].label, "Pupil Neon 1");

    reg.remember_label(id, "Left eye tracker");
    reg.discovered.get_mut(&id).unwrap().label = "Left eye tracker".into();
    for _ in 0..EXPIRE_AFTER_FAILED_SCANS {
        reg.note_reachability(id, false);
    }
    assert_eq!(reg.expire_unreachable(), vec!["Left eye tracker".to_string()]);

    // Re-discovered: probed under a freshly minted id, as discovery does.
    let mut again = blueprint(reg.next_id());
    again.device_id_hardware = format!("hw-{id}");
    again.label = String::new();
    let back = reg.admit(again, false);
    assert_eq!(back, id, "same row");
    assert_eq!(reg.discovered[&id].label, "Left eye tracker", "same folder name");
    assert!(reg.is_reachable(id), "it just answered a probe");

    let mut other = blueprint(reg.next_id());
    other.device_id_hardware = "hw-other".into();
    other.label = String::new();
    let other_id = reg.admit(other, false);
    assert_ne!(other_id, id);
    // The smallest free label: the first unit was renamed away from "Pupil Neon 1".
    assert_eq!(reg.discovered[&other_id].label, "Pupil Neon 1");
}

/// An active device cannot be removed; deactivate first.
#[test]
fn forgetting_an_active_device_is_refused() {
    let mut reg = DeviceRegistry::new();
    let bp = blueprint(reg.next_id());
    let id = reg.admit(bp, false);
    let (c, _stop_rx, _done_tx) = cluster(id);
    let _ = reg.claim_activation(id, c);
    assert!(reg.forget(id).is_err());
    assert!(reg.discovered.contains_key(&id));
}

/// `system_status` reports exactly the devices that hold a cluster.
#[test]
fn system_status_reports_claimed_devices_and_forgets_deactivated_ones() {
    let mut orch = Orchestrator::for_tests();
    orch.devices.discovered.insert(7, blueprint(7));
    let (c, _stop_rx, _done_tx) = cluster(7);
    let _ = orch.devices.claim_activation(7, c);
    assert_eq!(orch.system_status().active_device_ids, vec![7]);

    orch.devices.begin_deactivation(7);
    assert!(
        orch.system_status().active_device_ids.is_empty(),
        "a device being torn down is not available for a new session"
    );
}

/// `session_locked` is `is_session_active`: from Start press (`starting`, no device yet) through every active device.
#[test]
fn system_status_says_the_session_is_locked_from_start_press() {
    let mut orch = Orchestrator::for_tests();
    assert!(!orch.system_status().session_locked, "idle");
    orch.session.starting = Some(1);
    assert!(orch.system_status().session_locked, "start in flight, no device active");
    orch.session.starting = None;
    assert!(!orch.system_status().session_locked, "start released, nothing active");
    orch.devices.discovered.insert(7, blueprint(7));
    let (c, _stop_rx, _done_tx) = cluster(7);
    let _ = orch.devices.claim_activation(7, c);
    assert!(orch.system_status().session_locked, "a device active");
    orch.devices.begin_deactivation(7);
    assert!(!orch.system_status().session_locked, "device torn down");
}

/// Each listed device's status names where its camera calibration came from and why it is the datasheet's: device, cache, spec_default with its miss.
#[test]
fn system_status_names_each_devices_calibration_source() {
    use gazedeck_core::camera::{CalibrationMiss, CalibrationSource};
    let mut orch = Orchestrator::for_tests();
    let cases = [
        (CalibrationSource::Device, None),
        (CalibrationSource::Cache, None),
        (CalibrationSource::SpecDefault, Some(CalibrationMiss::NothingToRead)),
        (CalibrationSource::SpecDefault, Some(CalibrationMiss::NotRead("skew 0.9 px".into()))),
        (
            CalibrationSource::SpecDefault,
            Some(CalibrationMiss::OtherHeadUnit { recorded: "H1".into(), attached: "H2".into() }),
        ),
    ];
    let mut ids = Vec::new();
    for (i, (source, miss)) in cases.iter().enumerate() {
        let mut bp = blueprint(i as u32 + 1);
        bp.calibration.source = *source;
        bp.calibration_miss = miss.clone();
        ids.push(orch.devices.admit(bp, false));
    }
    let status = orch.system_status();
    for (id, (source, miss)) in ids.iter().zip(cases) {
        let row = status.devices.iter().find(|d| d.device_id == *id).unwrap();
        assert_eq!((row.calibration_source, row.calibration_miss.clone()), (source, miss), "device {id}");
    }
}

fn launch_root(tag: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("gazedeck-launch-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    root
}

/// Start check's disk facts for a reading taken right after launch.
async fn launch_disk_facts(deck: &crate::GazeDeck) -> (crate::start_check::FreeDisk, Vec<crate::start_check::StartFact>) {
    use crate::start_check::StartFact;
    let reading = deck.measured_free_disk_space().await.expect("a reading");
    let facts = deck
        .start_readiness(&[1], "P01", crate::offline::RecordedForStart::default(), Some(reading.clone()))
        .checks
        .into_iter()
        .map(|c| c.fact)
        .filter(|f| matches!(f, StartFact::Disk { .. } | StartFact::DiskUnknown | StartFact::DiskFolderMissing { .. }))
        .collect();
    (reading, facts)
}

/// A fresh install has its default recordings folder at launch, so its first Start screen warns nothing; a folder settings.json names (an unplugged drive) is never created.
#[tokio::test]
async fn launch_creates_only_the_default_log_folder() {
    use crate::start_check::StartFact;
    let root = launch_root("default");
    let (config, default) = (root.join("config"), root.join("Documents").join("GazeDeck"));
    let deck = crate::GazeDeck::for_tests_with(Orchestrator::at(config.clone(), default.clone()), crate::null_sink());
    assert!(default.join("sessions").is_dir(), "the default sessions folder is created");
    let (reading, facts) = launch_disk_facts(&deck).await;
    assert!(!reading.log_folder_missing, "{reading:?}");
    assert!(matches!(facts[..], [StartFact::Disk { .. }]), "{facts:?}");

    let stick = root.join("STICK").join("Study");
    deck.set_log_folder(&stick).unwrap();
    drop(deck);
    let other_default = root.join("Other").join("GazeDeck");
    let deck = crate::GazeDeck::for_tests_with(Orchestrator::at(config, other_default.clone()), crate::null_sink());
    assert!(!stick.exists() && !other_default.exists(), "a named folder and an unused default stay absent");
    let (reading, facts) = launch_disk_facts(&deck).await;
    assert!(reading.log_folder_missing, "{reading:?}");
    assert!(matches!(facts[..], [StartFact::DiskFolderMissing { .. }]), "{facts:?}");
    std::fs::remove_dir_all(&root).ok();
}

/// Documents not writable (here: the default folder lies under a regular file): launch goes on with the default, and Start warns the folder is missing.
#[tokio::test]
async fn launch_survives_an_uncreatable_default_log_folder() {
    use crate::start_check::StartFact;
    let root = launch_root("uncreatable");
    std::fs::write(root.join("file.txt"), b"not a folder").unwrap();
    let default = root.join("file.txt").join("GazeDeck");
    let deck = crate::GazeDeck::for_tests_with(Orchestrator::at(root.join("config"), default.clone()), crate::null_sink());
    assert_eq!(deck.sessions_dir(), default.join("sessions"), "settings keep the default folder");
    let (reading, facts) = launch_disk_facts(&deck).await;
    assert!(reading.log_folder_missing, "{reading:?}");
    assert!(matches!(facts[..], [StartFact::DiskFolderMissing { .. }]), "{facts:?}");
    std::fs::remove_dir_all(&root).ok();
}
