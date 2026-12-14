use gazedeck_app::start_check::StartFacts;
use gazedeck_app::GazeDeck;

use crate::stdout_queue::StdoutQueue;

fn temp_root(tag: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("gazedeck-cli-start-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn device() -> gazedeck_app::DeviceStatus {
    gazedeck_app::DeviceStatus {
        device_id: 1, name: "Neon".into(), label: "Neon A".into(), hardware_id: "SERIAL-1".into(),
        address: "192.0.2.1".into(), port: 8080, active: false, device_type: gazedeck_core::device::DeviceType::Neon,
        reachable: true, unreachable_for_s: None, manual: false,
        calibration_source: gazedeck_core::camera::CalibrationSource::Device, calibration_miss: None, battery: None,
    }
}

fn facts() -> StartFacts {
    StartFacts {
        profile: Some(crate::test_recording::plain_profile("Study")),
        devices: vec![device()],
        broadcaster: gazedeck_app::BroadcasterStatus {
            running: true, error: None, host: "127.0.0.1".into(), port: 9000, throughput: 0, client_count: 0,
            echo_count: 0, last_pong_rtt_ms: None, inbound_without_session: 0, echoing_clients: 0,
            consumer_lagged: 0, c_rt_ms_last: None, c_rt_ms_mean: None, c_rt_ms_max: None,
        },
        records: true,
        validates: false,
        label: "P01".into(),
        recorded_labels: vec![],
        other_format: vec![],
        free_disk: None,
    }
}

/// `start check <file>`: one line and exit 0 when nothing blocks; one line and exit 1 with the refusal when a check blocks; exit 2 and no line on unparseable facts.
#[test]
fn start_check_command_exit_codes() {
    let root = temp_root("command");
    let run = |text: String| {
        let file = root.join(format!("{}.json", uuid::Uuid::new_v4()));
        std::fs::write(&file, text).unwrap();
        let mut lines = Vec::new();
        let outcome = super::cmd_start(&["check".into(), file.display().to_string()], &mut |v: &serde_json::Value| lines.push(v.clone()));
        (lines, crate::exit_of(outcome))
    };
    let (lines, (_, code)) = run(serde_json::to_string(&facts()).unwrap());
    assert_eq!((code, lines.len()), (0, 1), "{lines:?}");
    assert_eq!(lines[0]["start_check"]["blocked"], false);

    let mut blank = facts();
    blank.label = " ".into();
    let (lines, (msg, code)) = run(serde_json::to_string(&blank).unwrap());
    assert_eq!((code, lines.len()), (1, 1), "{lines:?}");
    assert_eq!(lines[0]["start_check"]["blocked"], true);
    assert!(msg.starts_with("error: Cannot start: ") && msg.contains("session name"), "{msg}");

    let (lines, (msg, code)) = run("{\"label\": 3}".into());
    assert_eq!((code, lines.len()), (2, 0));
    assert!(msg.contains("do not parse"), "{msg}");
    std::fs::remove_dir_all(&root).ok();
}

/// A missing-folder reading prints its fact with the folder read, and warns only: exit 0.
#[test]
fn start_check_prints_folder_missing_fact() {
    let root = temp_root("folder-missing-fact");
    let file = root.join("facts.json");
    let mut f = facts();
    f.free_disk = Some(gazedeck_app::start_check::FreeDisk { bytes: 9, measured_dir: "/run/media".into(), log_folder_missing: true });
    std::fs::write(&file, serde_json::to_string(&f).unwrap()).unwrap();
    let mut lines = Vec::new();
    let outcome = super::cmd_start(&["check".into(), file.display().to_string()], &mut |v: &serde_json::Value| lines.push(v.clone()));
    assert_eq!((crate::exit_of(outcome).1, lines.len()), (0, 1), "{lines:?}");
    let checks = lines[0]["start_check"]["checks"].as_array().unwrap();
    let missing = checks.iter().find(|c| c["fact"]["code"] == "disk_folder_missing").expect("the folder-missing fact");
    assert_eq!(missing["level"], "warn");
    assert_eq!(missing["fact"]["measured_dir"], "/run/media");
    assert!(!checks.iter().any(|c| c["fact"]["code"] == "disk"), "no band for another volume's bytes: {checks:?}");
    std::fs::remove_dir_all(&root).ok();
}

/// A controller still sending the retired `free_disk_bytes` key is refused with the key named, not read as disk unknown.
#[test]
fn start_check_refuses_the_retired_free_disk_bytes_key() {
    let root = temp_root("stale-disk-key");
    let file = root.join("facts.json");
    let mut v = serde_json::to_value(facts()).unwrap();
    v["free_disk_bytes"] = serde_json::json!(1);
    std::fs::write(&file, v.to_string()).unwrap();
    let mut lines = Vec::new();
    let outcome = super::cmd_start(&["check".into(), file.display().to_string()], &mut |v: &serde_json::Value| lines.push(v.clone()));
    let (text, code) = crate::exit_of(outcome);
    assert_ne!(code, 0, "{lines:?}");
    assert!(text.contains("free_disk_bytes"), "{text}");
    std::fs::remove_dir_all(&root).ok();
}

/// The app's reading flags only a log folder the walk climbed above; a permission error is a failed read, never "not found".
#[tokio::test]
async fn measured_reading_flags_a_missing_log_folder_and_readiness_warns() {
    use gazedeck_app::start_check::{StartFact, StartLevel};
    let root = temp_root("folder-missing");
    let gazedeck = deck_on(&root, &crate::test_recording::plain_profile("Study")).await;
    let disk = |reading: Option<gazedeck_app::start_check::FreeDisk>| {
        let r = gazedeck.start_readiness(&[1], "P01", gazedeck_app::offline::RecordedForStart::default(), reading);
        r.checks
            .into_iter()
            .filter(|c| matches!(c.fact, StartFact::Disk { .. } | StartFact::DiskUnknown | StartFact::DiskFolderMissing { .. }))
            .map(|c| (c.level, c.fact))
            .collect::<Vec<_>>()
    };

    // Log folder under a missing child: measured on the nearest existing ancestor, flagged.
    gazedeck.set_log_folder(&root.join("STICK").join("Study")).unwrap();
    let reading = gazedeck.measured_free_disk_space().await.unwrap();
    assert!(reading.log_folder_missing, "{reading:?}");
    assert_eq!(reading.measured_dir, root.display().to_string());
    assert_eq!(disk(Some(reading)), vec![(StartLevel::Warn, StartFact::DiskFolderMissing { measured_dir: root.display().to_string() })]);

    // Log folder present, sessions folder absent (a fresh pick): no flag, the usual band.
    std::fs::create_dir_all(root.join("STICK").join("Study")).unwrap();
    let reading = gazedeck.measured_free_disk_space().await.unwrap();
    assert!(!reading.log_folder_missing, "{reading:?}");
    assert!(matches!(disk(Some(reading))[..], [(_, StartFact::Disk { .. })]));

    // Sessions folder present: measured there, no flag.
    std::fs::create_dir_all(gazedeck.sessions_dir()).unwrap();
    let reading = gazedeck.measured_free_disk_space().await.unwrap();
    assert!(!reading.log_folder_missing, "{reading:?}");
    assert_eq!(reading.measured_dir, gazedeck.sessions_dir().display().to_string());
    assert!(matches!(disk(Some(reading))[..], [(_, StartFact::Disk { .. })]));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let locked = root.join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        gazedeck.set_log_folder(&locked.join("Study")).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Root reads through mode 000: nothing to check there.
        if std::fs::read_dir(&locked).is_err() {
            let reading = gazedeck.measured_free_disk_space().await;
            assert!(reading.is_err(), "{reading:?}");
            assert_eq!(disk(reading.ok()), vec![(StartLevel::Warn, StartFact::DiskUnknown)]);
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::remove_dir_all(&root).ok();
}

/// A GazeDeck recording under `root` with profile `p` saved and active for the run.
async fn deck_on(root: &std::path::Path, p: &gazedeck_app::config::StudyProfile) -> GazeDeck {
    let store = gazedeck_app::config::study_profile::ProfileStore::at(root.join("config").join("profiles"));
    store.save(p).unwrap();
    let gazedeck = GazeDeck::at(root.join("config"), gazedeck_app::null_sink());
    gazedeck.set_log_folder(root).unwrap();
    gazedeck.select_profile_for_run(&p.id).await.unwrap();
    gazedeck
}

fn start_check_of(out: &StdoutQueue) -> serde_json::Value {
    out.captured().first().expect("a line")["start_check"].clone()
}

fn codes(check: &serde_json::Value) -> Vec<String> {
    check["checks"].as_array().unwrap().iter().map(|c| c["fact"]["code"].as_str().unwrap().to_string()).collect()
}

/// `record` without `--label` on a recording profile: the line, then exit 1 with the app's refusal naming the session name; no folder.
#[tokio::test]
async fn record_start_check_blocks_unlabeled_recording() {
    let root = temp_root("unlabeled");
    let gazedeck = deck_on(&root, &crate::test_recording::plain_profile("Study")).await;
    let out = StdoutQueue::capturing();
    let outcome = crate::record::start_check(&gazedeck, &out, &[(1, "Neon A".into())], None).await;
    let (msg, code) = crate::exit_of(outcome);
    assert_eq!(code, 1);
    assert!(msg.starts_with("error: Cannot start: ") && msg.contains("session name"), "{msg}");
    assert!(codes(&start_check_of(&out)).contains(&"no_name".to_string()));
    let made = std::fs::read_dir(gazedeck.sessions_dir()).map(|d| d.count()).unwrap_or(0);
    assert_eq!(made, 0, "no recording folder");
    std::fs::remove_dir_all(&root).ok();
}

/// A profile with a recording named P14: `record --label P14` prints the taken-name warning with retake P14b.
#[tokio::test]
async fn record_start_check_carries_retake_id() {
    let root = temp_root("retake");
    let mut p = crate::test_recording::plain_profile("Study");
    p.id = "cli-study".into();
    let gazedeck = deck_on(&root, &p).await;
    let dir = gazedeck.sessions_dir().join("20261109_120000_p_00000000");
    std::fs::create_dir_all(&dir).unwrap();
    crate::test_recording::write_exportable(&dir);
    let path = dir.join("manifest.json");
    let mut m: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    m["profile"] = serde_json::json!({"id": "cli-study", "name": "Study"});
    m["label"] = "P14".into();
    std::fs::write(&path, m.to_string()).unwrap();

    let out = StdoutQueue::capturing();
    let _ = crate::record::start_check(&gazedeck, &out, &[(1, "Neon A".into())], Some("P14")).await;
    let check = start_check_of(&out);
    let taken = check["checks"].as_array().unwrap().iter().find(|c| c["fact"]["code"] == "name_taken").cloned();
    let taken = taken.unwrap_or_else(|| panic!("{check}"));
    assert_eq!((&taken["level"], &taken["fact"]["retake"]), (&"warn".into(), &"P14b".into()));
    std::fs::remove_dir_all(&root).ok();
}

/// A not-exported recording of the active profile in another format: the line carries `other_format` with its count; once exported, none.
#[tokio::test]
async fn start_check_counts_other_format_recordings() {
    let root = temp_root("other-format");
    let mut p = crate::test_recording::plain_profile("Study");
    p.id = "cli-study".into();
    let gazedeck = deck_on(&root, &p).await;
    let dir = gazedeck.sessions_dir().join("20261109_120000_p_00000000");
    std::fs::create_dir_all(&dir).unwrap();
    crate::test_recording::write_exportable(&dir);
    crate::test_recording::edit_manifest(&dir, |m| {
        m["profile"] = serde_json::json!({"id": "cli-study", "name": "Study"});
        m["schema_version"] = "7.0".into();
    });
    let other = |out: &StdoutQueue| {
        let check = start_check_of(out);
        check["checks"].as_array().unwrap().iter().find(|c| c["fact"]["code"] == "other_format").map(|c| (c["level"].clone(), c["fact"]["count"].clone()))
    };
    let out = StdoutQueue::capturing();
    let _ = crate::record::start_check(&gazedeck, &out, &[(1, "Neon A".into())], Some("P15")).await;
    assert_eq!(other(&out), Some(("warn".into(), 1.into())), "{}", start_check_of(&out));
    let export = dir.join("export").join("cam-1");
    std::fs::create_dir_all(&export).unwrap();
    std::fs::write(export.join("gazedeck_export.json"), b"{}").unwrap();
    let out = StdoutQueue::capturing();
    let _ = crate::record::start_check(&gazedeck, &out, &[(1, "Neon A".into())], Some("P15")).await;
    assert_eq!(other(&out), None, "exported: {}", start_check_of(&out));
    std::fs::remove_dir_all(&root).ok();
}

/// An unreadable sessions folder reads as a profile with no recordings: the line equals the app's readiness for the same device and label with none listed.
#[tokio::test]
async fn record_start_check_survives_failed_listing() {
    let root = temp_root("listing");
    let gazedeck = deck_on(&root, &crate::test_recording::plain_profile("Study")).await;
    std::fs::write(gazedeck.sessions_dir(), "not a folder").unwrap();
    let out = StdoutQueue::capturing();
    let outcome = crate::record::start_check(&gazedeck, &out, &[(1, "Neon A".into())], Some("P14")).await;
    let check = start_check_of(&out);
    assert!(!codes(&check).contains(&"name_taken".to_string()), "{check}");
    assert!(codes(&check).contains(&"name_set".to_string()), "{check}");
    // Free disk from the line's own fact: a second read would differ by whatever was written meanwhile.
    let disk = check["checks"].as_array().unwrap().iter().find(|c| c["fact"]["code"] == "disk");
    let free = disk.map(|c| gazedeck_app::start_check::FreeDisk {
        bytes: c["fact"]["free_bytes"].as_u64().unwrap(),
        measured_dir: gazedeck.sessions_dir().display().to_string(),
        log_folder_missing: false,
    });
    let unlisted = gazedeck.start_readiness(&[1], "P14", gazedeck_app::offline::RecordedForStart::default(), free);
    assert_eq!(check["checks"], serde_json::to_value(&unlisted.checks).unwrap(), "the failed listing reads as no recordings");
    let refused = match outcome {
        Ok(()) => None,
        Err(crate::Failure::Failed(r)) => Some(r),
        Err(crate::Failure::Usage(u)) => panic!("usage: {u}"),
    };
    assert_eq!(refused, unlisted.refusal());
    std::fs::remove_dir_all(&root).ok();
}

/// Facts built from a status line without `battery.stale` still parse and check as a fresh reading: input stays tolerant.
#[test]
fn start_check_parses_battery_without_stale() {
    let root = temp_root("battery-no-stale");
    let run = |v: &serde_json::Value| {
        let file = root.join(format!("{}.json", uuid::Uuid::new_v4()));
        std::fs::write(&file, v.to_string()).unwrap();
        let mut lines = Vec::new();
        let outcome = super::cmd_start(&["check".into(), file.display().to_string()], &mut |v: &serde_json::Value| lines.push(v.clone()));
        (lines, crate::exit_of(outcome).1)
    };
    let mut f = facts();
    f.devices[0].battery = Some(gazedeck_app::BatteryStatus::of(gazedeck_core::device::Battery { level_pct: 14, charging: Some(false) }, 12));
    let with = serde_json::to_value(&f).unwrap();
    assert_eq!(with["devices"][0]["battery"]["stale"], false);
    let mut without = with.clone();
    without["devices"][0]["battery"].as_object_mut().unwrap().remove("stale");
    let (lines_with, code_with) = run(&with);
    let (lines_without, code_without) = run(&without);
    assert_eq!(code_without, code_with, "{lines_without:?}");
    assert_ne!(code_without, 2, "parses");
    assert_eq!(lines_without, lines_with);
    std::fs::remove_dir_all(&root).ok();
}
