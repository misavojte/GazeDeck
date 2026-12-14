//! Import of an id already here (identity, not existence; atomic rewrite keeping the
//! mtime; a copied export; letter case; a double import), the lock an import shares with a
//! session start, and the export reveal. Mounted inside `study_profile_tests`.

use std::path::Path;
use std::time::{Duration, SystemTime};

use crate::config::settings::read_settings_at;
use crate::config::study_profile::ProfileStore;
use crate::config::StudyProfile;

use super::{json_of, profile_files, with_id, ConfigDir};

/// The same study at another broadcast address (not recorded, so it is the same study).
fn moved(p: &StudyProfile) -> StudyProfile {
    StudyProfile { bcast_host: "192.168.1.20".into(), bcast_port: 9000, ..p.clone() }
}

fn mtime(path: &Path) -> SystemTime {
    std::fs::metadata(path).unwrap().modified().unwrap()
}

fn secs(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs()
}

#[tokio::test]
async fn reimport_applies_the_address_atomically_keeping_the_mtime() {
    let dir = ConfigDir::new("reimport-mtime");
    let here = with_id("Reading", "study-a");
    let g = dir.launch();
    g.import_profile(&json_of(&here)).await.unwrap();
    let file = dir.0.join("profiles").join("study-a.json");
    let then = SystemTime::now() - Duration::from_secs(86_400);
    std::fs::File::options().write(true).open(&file).unwrap().set_modified(then).unwrap();
    let choice = g.import_profile(&json_of(&moved(&here))).await.unwrap();
    assert!(choice.warning.unwrap().contains("192.168.1.20:9000 was applied"));
    let loaded = ProfileStore::at(dir.0.join("profiles")).load("study-a").unwrap();
    assert_eq!((loaded.bcast_host.as_str(), loaded.bcast_port), ("192.168.1.20", 9000));
    assert_eq!(secs(mtime(&file)), secs(then), "the picker order is kept");
    assert_eq!(profile_files(&dir), ["study-a.json"], "no temp file left");
}

#[tokio::test]
async fn reimport_never_overwrites_an_unreadable_profile_file() {
    let dir = ConfigDir::new("reimport-unreadable");
    let profiles = dir.0.join("profiles");
    let here = with_id("Reading", "study-a");
    std::fs::write(profiles.join("study-a.json"), b"{ not a profile").unwrap();
    std::fs::write(profiles.join("other.json"), json_of(&here)).unwrap();
    let pilot = dir.add("Pilot", Duration::ZERO);
    let g = dir.launch();
    g.set_active_profile(&pilot.id).await.unwrap();
    let settings = std::fs::read(dir.settings()).unwrap();
    let e = g.import_profile(&json_of(&moved(&here))).await.unwrap_err();
    assert!(e.contains("study-a.json") && e.contains("192.168.1.20:9000") && e.contains("not applied"), "{e}");
    assert_eq!(std::fs::read(profiles.join("study-a.json")).unwrap(), b"{ not a profile");
    assert_eq!(std::fs::read(dir.settings()).unwrap(), settings);
    assert_eq!(g.active_profile().map(|p| p.id), Some(pilot.id));
}

#[tokio::test]
async fn importing_beside_a_copied_export_saves_under_the_id() {
    let dir = ConfigDir::new("import-beside-copy");
    let copied = dir.0.join("profiles").join("study-a-1a2b3c4d.json");
    let text = json_of(&with_id("Reading", "study-a"));
    std::fs::write(&copied, &text).unwrap();
    let choice = dir.launch().import_profile(&text).await.unwrap();
    assert_eq!(choice.profile.id, "study-a");
    assert!(choice.warning.unwrap().contains("already here"));
    assert!(ProfileStore::at(dir.0.join("profiles")).load("study-a").is_some(), "found by its id");
    let relaunched = dir.launch();
    assert_eq!(relaunched.active_profile().map(|p| p.id).as_deref(), Some("study-a"), "found after a restart");
    assert_eq!(read_settings_at(&dir.settings(), &dir.settings().parent().unwrap().join("logs")).unwrap().active_profile_id.as_deref(), Some("study-a"));
    assert_eq!(std::fs::read_to_string(&copied).unwrap(), text, "the copied file is untouched");
}

/// A restored profile (same id and surfaces, default thresholds) takes the lab's tuned thresholds from its export, stays remembered and active.
#[tokio::test]
async fn importing_the_same_study_takes_the_files_fixation_thresholds() {
    let dir = ConfigDir::new("import-fixations");
    let here = with_id("Reading", "study-a");
    let g = dir.launch();
    g.import_profile(&json_of(&here)).await.unwrap();
    let mut tuned = here.clone();
    tuned.fixations.i2mc.min_dur_ms = 120.0;
    let choice = g.import_profile(&json_of(&tuned)).await.unwrap();
    assert_eq!(choice.profile.id, "study-a");
    assert!(choice.warning.unwrap().contains("fixation thresholds were applied"));
    let loaded = ProfileStore::at(dir.0.join("profiles")).load("study-a").unwrap();
    assert!(loaded.fixations.effectively_equals(&tuned.fixations), "{:?}", loaded.fixations);
    assert_eq!(profile_files(&dir), ["study-a.json"]);
    assert_eq!(read_settings_at(&dir.settings(), &dir.settings().parent().unwrap().join("logs")).unwrap().active_profile_id.as_deref(), Some("study-a"));
    assert!(dir.launch().active_profile().is_some_and(|p| p.fixations.effectively_equals(&tuned.fixations)), "found after a restart");
}

/// Which recordings a study leaves out is decided on each machine: an import neither compares nor takes it.
#[tokio::test]
async fn profile_import_keeps_local_exclusions() {
    let dir = ConfigDir::new("import-excluded");
    let g = dir.launch();
    g.import_profile(&json_of(&with_id("Reading", "study-a"))).await.unwrap();
    g.set_profile_excluded("study-a", vec!["here".into()]).await.unwrap();
    let file = StudyProfile { excluded: vec!["there".into()], ..with_id("Reading", "study-a") };
    let choice = g.import_profile(&json_of(&file)).await.unwrap();
    assert_eq!(choice.profile.id, "study-a", "another exclusion set is the same study");
    assert_eq!(choice.profile.excluded, ["here"]);
    assert_eq!(crate::profile_store_at(&dir.0).load("study-a").unwrap().excluded, ["here"]);
    let other = StudyProfile { excluded: vec!["there".into()], ..with_id("Writing", "study-b") };
    let added = g.import_profile(&json_of(&other)).await.unwrap();
    assert!(added.profile.excluded.is_empty(), "a new study takes none of the file's: {:?}", added.profile.excluded);
}

#[tokio::test]
async fn importing_a_case_only_different_id_says_so() {
    let dir = ConfigDir::new("import-case");
    let g = dir.launch();
    g.import_profile(&json_of(&with_id("Reading", "study-a"))).await.unwrap();
    let choice = g.import_profile(&json_of(&with_id("Reading", "Study-A"))).await.unwrap();
    assert!(uuid::Uuid::parse_str(&choice.profile.id).is_ok(), "{}", choice.profile.id);
    let warning = choice.warning.unwrap();
    assert!(warning.contains("letter case") && !warning.contains("already here"), "{warning}");
    assert_eq!(profile_files(&dir).len(), 2);
    assert!(profile_files(&dir).contains(&"study-a.json".to_string()));
}

#[tokio::test]
async fn importing_the_same_file_twice_succeeds_twice_and_adds_one() {
    let dir = ConfigDir::new("import-twice");
    let g = dir.launch();
    let text = json_of(&with_id("Reading", "study-a"));
    let first = g.import_profile(&text).await.unwrap();
    assert_eq!(first.profile.id, "study-a");
    let file = dir.0.join("profiles").join("study-a.json");
    let (bytes, written) = (std::fs::read(&file).unwrap(), mtime(&file));
    let second = g.import_profile(&text).await.unwrap();
    assert_eq!(second.profile.id, "study-a");
    assert!(second.warning.unwrap().contains("already here"));
    assert_eq!(profile_files(&dir), ["study-a.json"]);
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
    assert_eq!(mtime(&file), written);
}

/// An import and a session start race on a multi-thread runtime. The session check and the one
/// save share one orchestrator lock: a refused import leaves no file, and a session that started
/// keeps the profile its manifest names until it ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn import_racing_a_session_start_never_changes_the_session_profile() {
    let dir = ConfigDir::new("import-race");
    let base = dir.0.join("logs");
    let g = std::sync::Arc::new(dir.launch());
    g.orchestrator().settings.log_folder = base.clone();
    // A profile to record under when the first import loses the race.
    let mut seed = with_id("Seed", "seed");
    seed.bcast_host = "127.0.0.1".into();
    g.import_profile(&json_of(&seed)).await.unwrap();
    let (mut refused, mut imported) = (0, 0);
    for round in 0..200u32 {
        let id = format!("race-{round}");
        let mut p = with_id("Reading", &id);
        p.bcast_host = "127.0.0.1".into();
        let text = json_of(&p);
        let import = {
            let g = g.clone();
            tokio::spawn(async move { g.import_profile(&text).await })
        };
        let start = {
            let g = g.clone();
            tokio::spawn(async move {
                // Registering the device is the session's first step (activate).
                let _ = crate::session::tests::add_device(&g, 7, crate::session::tests::ready_state());
                g.start_session(&[7], Some("P01".into()), Duration::from_secs(10)).await
            })
        };
        let imported_ok = import.await.unwrap();
        start.await.unwrap().expect("the session starts");
        let file = dir.0.join("profiles").join(format!("{id}.json"));
        match &imported_ok {
            Ok(_) => imported += 1,
            Err(e) => {
                assert!(e.contains("session"), "{e}");
                assert!(!file.exists(), "round {round}: a refused import left {id}.json");
                refused += 1;
            }
        }
        let at_end = g.active_profile().map(|p| p.id);
        let closed = g.end_session().await.unwrap().expect("a recording closed");
        let manifest: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(closed.dir.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(
            manifest["profile"]["id"].as_str().map(String::from),
            at_end,
            "round {round}: the session's profile changed under it"
        );
    }
    g.stop_broadcaster();
    let _ = std::fs::remove_dir_all(&base);
    // Not asserted: which side wins is up to the scheduler. Both counts only document the run.
    let _ = (refused, imported);
}

#[tokio::test]
async fn reveal_profile_export_accepts_only_export_files() {
    let revealed = || crate::offline::REVEALED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    let dir = ConfigDir::new("reveal");
    let g = dir.launch();
    let p = g.import_profile(&json_of(&with_id("Reading", "study-a"))).await.unwrap().profile;
    let path = g.export_profile(&p.id).await.unwrap().1;
    g.reveal_profile_export(path.clone()).await.unwrap();
    assert!(revealed().contains(&path), "the export file is selected");

    let recording = dir.0.join("sessions").join("s1").join("manifest.json");
    std::fs::create_dir_all(recording.parent().unwrap()).unwrap();
    std::fs::write(&recording, "{}").unwrap();
    let exports = path.parent().unwrap().to_path_buf();
    let refused = [
        exports.clone(),
        dir.0.join("profiles").join("study-a.json"),
        recording,
        exports.join("..").join("profiles").join("study-a.json"),
        exports.join("missing.json"),
    ];
    for bad in refused {
        assert!(g.reveal_profile_export(bad.clone()).await.is_err(), "{}", bad.display());
        assert!(!revealed().contains(&bad), "{} launched", bad.display());
    }
}

/// Import refuses what the editor's check refuses, with its first sentence, writing nothing; a
/// port-80 file is refused as the editor refuses it.
#[tokio::test]
async fn import_refuses_with_the_first_check_sentence() {
    let dir = ConfigDir::new("import-check");
    let g = dir.launch();
    for broken in [
        StudyProfile { bcast_port: 1023, ..with_id("Reading", "study-a") },
        StudyProfile { bcast_port: 80, ..with_id("Reading", "study-a") },
        StudyProfile { name: String::new(), ..with_id("Reading", "study-a") },
    ] {
        let first = crate::profile_check::check_profile(&json_of(&broken)).problems[0].sentence.clone();
        let e = g.import_profile(&json_of(&broken)).await.unwrap_err();
        assert_eq!(e, first);
    }
    let mut unreadable: serde_json::Value = serde_json::from_str(&json_of(&with_id("Reading", "study-a"))).unwrap();
    unreadable["bcast_port"] = 70000.into();
    let first = crate::profile_check::check_profile(&unreadable.to_string()).problems[0].sentence.clone();
    assert_eq!(first, "Port must be between 1024 and 65535.");
    assert_eq!(g.import_profile(&unreadable.to_string()).await.unwrap_err(), first);
    assert!(profile_files(&dir).is_empty(), "nothing written");
}
