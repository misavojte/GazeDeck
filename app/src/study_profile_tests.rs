//! Which profile a launch opens, and what a choice leaves on disk. Every test runs on its own temp config dir.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::config::StudyProfile;
use crate::config::settings::{read_settings_at, update_settings_at};
use gazedeck_core::surface::SurfaceSet;

use crate::GazeDeck;
use crate::orchestrator::pick_active_profile;

struct ConfigDir(PathBuf);

impl ConfigDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("gazedeck-profile-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("profiles")).unwrap();
        Self(dir)
    }

    fn settings(&self) -> PathBuf {
        self.0.join("settings.json")
    }

    fn launch(&self) -> GazeDeck {
        GazeDeck::for_tests_at(self.0.clone())
    }

    /// Write a valid profile; `age` back-dates its file, which sets the
    /// newest-first order the store lists in.
    fn add(&self, name: &str, age: Duration) -> StudyProfile {
        let p = profile(name);
        let store = crate::config::study_profile::ProfileStore::at(self.0.join("profiles"));
        store.save(&p).unwrap();
        let file = std::fs::File::options()
            .write(true)
            .open(self.0.join("profiles").join(format!("{}.json", p.id)))
            .unwrap();
        file.set_modified(SystemTime::now() - age).unwrap();
        p
    }
}

impl Drop for ConfigDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A profile that loads (two tags, validation targets) and binds its
/// broadcaster on an ephemeral port.
fn profile(name: &str) -> StudyProfile {
    crate::offline::test_recording::plain_profile(name)
}

fn active_name(g: &GazeDeck) -> Option<String> {
    g.active_profile().map(|p| p.name)
}

const HOUR: Duration = Duration::from_secs(3600);

#[test]
fn pick_active_profile_opens_the_remembered_one_even_with_a_newer_on_disk() {
    let newest = profile("Reading");
    let older = profile("Pilot");
    let picked = pick_active_profile(vec![newest, older.clone()], Some(&older.id));
    assert_eq!(picked.map(|p| p.id), Some(older.id));
}

#[test]
fn pick_active_profile_falls_back_to_the_newest() {
    let newest = profile("Reading");
    let older = profile("Pilot");
    let list = || vec![newest.clone(), older.clone()];
    assert_eq!(pick_active_profile(list(), None).map(|p| p.id), Some(newest.id.clone()));
    assert_eq!(pick_active_profile(list(), Some("deleted-id")).map(|p| p.id), Some(newest.id.clone()));
    assert!(pick_active_profile(Vec::new(), Some(&newest.id)).is_none());
}

/// Remember `id` and put `text` in its file, beside a newer valid profile of another study.
fn remember_file(dir: &ConfigDir, id: &str, text: &str) -> PathBuf {
    dir.add("Reading", Duration::ZERO);
    let path = dir.0.join("profiles").join(format!("{id}.json"));
    std::fs::write(&path, text).unwrap();
    // The remembered file is older than the other study's.
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(SystemTime::now() - HOUR).unwrap();
    update_settings_at(&dir.settings(), &dir.settings().parent().unwrap().join("logs"), |s| s.active_profile_id = Some(id.into())).unwrap();
    path
}

#[test]
fn a_remembered_profile_that_fails_to_load_opens_none_and_says_why() {
    let invalid = {
        let mut v = serde_json::to_value(profile("Pilot")).unwrap();
        v["id"] = "broken".into();
        v["surfaces"][0]["tag_layouts"] = serde_json::json!({});
        v.to_string()
    };
    let newer = r#"{"id": "broken", "name": ["a format this build does not know"], "surfaces": 7}"#.to_string();
    for (tag, text) in [("garbled", "{ not json".to_string()), ("invalid", invalid), ("newer", newer)] {
        let dir = ConfigDir::new(tag);
        let path = remember_file(&dir, "broken", &text);
        let g = dir.launch();
        assert!(g.active_profile().is_none(), "{tag}: another study's profile opened");
        let problem = g.launch_profile_problem().unwrap_or_else(|| panic!("{tag}: no problem reported"));
        assert!(problem.contains(&path.display().to_string()), "{tag}: {problem}");
        assert!(problem.contains("choose a profile"), "{tag}: {problem}");
    }
}

#[test]
fn a_remembered_file_holding_another_id_opens_none_and_says_why() {
    let dir = ConfigDir::new("other-id");
    let copied = serde_json::to_string(&profile("Pilot")).unwrap();
    let path = remember_file(&dir, "study-a", &copied);
    let g = dir.launch();
    assert!(g.active_profile().is_none());
    assert!(g.launch_profile_problem().unwrap().contains(&path.display().to_string()));
}

#[test]
fn a_deleted_remembered_profile_opens_the_newest() {
    let dir = ConfigDir::new("deleted");
    dir.add("Reading", Duration::ZERO);
    update_settings_at(&dir.settings(), &dir.settings().parent().unwrap().join("logs"), |s| s.active_profile_id = Some("gone".into())).unwrap();
    let g = dir.launch();
    assert_eq!(active_name(&g).as_deref(), Some("Reading"));
    assert!(g.launch_profile_problem().is_none());
}

#[test]
fn an_unreadable_settings_file_opens_no_profile_and_says_why() {
    let dir = ConfigDir::new("settings-garbled");
    dir.add("Pilot", HOUR);
    dir.add("Reading", Duration::ZERO);
    std::fs::write(dir.settings(), BROKEN).unwrap();
    let g = dir.launch();
    assert!(g.active_profile().is_none());
    let problem = g.launch_profile_problem().unwrap();
    assert!(problem.contains("settings.json") && problem.contains("choose a profile"), "{problem}");
}

#[test]
fn an_unreadable_settings_file_with_no_profiles_reports_no_profile_problem() {
    let dir = ConfigDir::new("settings-garbled-empty");
    std::fs::write(dir.settings(), BROKEN).unwrap();
    let g = dir.launch();
    assert!(g.active_profile().is_none());
    assert!(g.launch_profile_problem().is_none());
}

/// Each way of choosing a profile clears the launch problem.
#[tokio::test]
async fn choosing_a_profile_clears_the_launch_problem() {
    // A fresh launch with an unreadable remembered profile, and one valid profile to choose.
    let launch = |tag: &str| {
        let dir = ConfigDir::new(tag);
        let chosen = dir.add("Pilot", 2 * HOUR);
        remember_file(&dir, "broken", "{ not json");
        let g = dir.launch();
        assert!(g.launch_profile_problem().is_some(), "{tag}: the launch has a problem");
        (dir, g, chosen)
    };
    let (_d, g, chosen) = launch("switch");
    g.set_active_profile(&chosen.id).await.unwrap();
    assert!(g.launch_profile_problem().is_none(), "switch");
    let (_d, g, _) = launch("create");
    g.create_profile(profile("New")).await.unwrap();
    assert!(g.launch_profile_problem().is_none(), "create");
    let (_d, g, _) = launch("import");
    g.import_profile(&serde_json::to_string(&profile("Imported")).unwrap()).await.unwrap();
    assert!(g.launch_profile_problem().is_none(), "import");
    let (_d, g, chosen) = launch("run");
    g.select_profile_for_run(&chosen.name).await.unwrap();
    assert!(g.launch_profile_problem().is_none(), "run");
    // Restore: a recording of a study that is not on disk.
    let lab = crate::profile_transfer::tests::Lab::new("restore-clears");
    lab.save(&profile("Reading"));
    std::fs::write(lab.profiles().join("broken.json"), "{ not json").unwrap();
    update_settings_at(&lab.config().join("settings.json"), &lab.config().join("settings.json").parent().unwrap().join("logs"), |s| s.active_profile_id = Some("broken".into())).unwrap();
    let g = lab.launch();
    assert!(g.launch_profile_problem().is_some(), "restore: the launch has a problem");
    let dir = crate::offline::test_recording::record(&lab.sessions(), &crate::profile_transfer::tests::study("study-a", "Reading A"), 1);
    g.restore_profile_from_recording(dir).await.unwrap();
    assert!(g.launch_profile_problem().is_none(), "restore");
}

#[tokio::test]
async fn a_run_profile_is_chosen_under_the_launch_problem() {
    let dir = ConfigDir::new("run-under-problem");
    let pilot = dir.add("Pilot", 2 * HOUR);
    remember_file(&dir, "broken", "{ not json");
    let g = dir.launch();
    assert!(g.launch_profile_problem().is_some());
    assert_eq!(g.select_profile_for_run("Pilot").await.unwrap().id, pilot.id);
    assert!(g.launch_profile_problem().is_none());
}

#[tokio::test]
async fn a_chosen_profile_is_restored_at_the_next_launch() {
    let dir = ConfigDir::new("restore");
    let pilot = dir.add("Pilot", HOUR);
    dir.add("Reading", Duration::ZERO);
    let first = dir.launch();
    assert_eq!(active_name(&first).as_deref(), Some("Reading"), "nothing remembered: the newest");
    let choice = first.set_active_profile(&pilot.id).await.unwrap();
    assert_eq!(choice.profile.id, pilot.id);
    assert!(choice.warning.is_none());
    drop(first);
    assert_eq!(active_name(&dir.launch()).as_deref(), Some("Pilot"));
}

#[tokio::test]
async fn a_run_profile_is_not_remembered() {
    let dir = ConfigDir::new("run");
    dir.add("Pilot", HOUR);
    let reading = dir.add("Reading", Duration::ZERO);
    let gui = dir.launch();
    gui.set_active_profile(&reading.id).await.unwrap();
    let before = std::fs::read(dir.settings()).unwrap();

    let cli = dir.launch();
    let p = cli.select_profile_for_run("Pilot").await.unwrap();
    assert_eq!(p.name, "Pilot");
    assert_eq!(active_name(&cli).as_deref(), Some("Pilot"));
    assert_eq!(std::fs::read(dir.settings()).unwrap(), before, "settings.json changed");
    assert_eq!(active_name(&dir.launch()).as_deref(), Some("Reading"));
}

#[tokio::test]
async fn select_profile_for_run_matches_id_or_name() {
    let dir = ConfigDir::new("match");
    let pilot = dir.add("Pilot", HOUR);
    dir.add("Reading", Duration::ZERO);
    let g = dir.launch();
    assert_eq!(g.select_profile_for_run(&pilot.id).await.unwrap().id, pilot.id);
    assert_eq!(g.select_profile_for_run("Reading").await.unwrap().name, "Reading");
    let e = g.select_profile_for_run("Nope").await.unwrap_err();
    assert!(e.contains("'Nope'"), "{e}");
    assert_eq!(active_name(&g).as_deref(), Some("Reading"), "a refused selection keeps the profile");
}

#[tokio::test]
async fn creating_remembers_and_deleting_forgets() {
    let dir = ConfigDir::new("create");
    let pilot = dir.add("Pilot", HOUR);
    let reading = dir.add("Reading", 2 * HOUR);
    let g = dir.launch();
    assert_eq!(active_name(&g).as_deref(), Some("Pilot"));

    let created = g.create_profile(profile("Duplicate of Reading")).await.unwrap();
    assert!(created.warning.is_none());
    let id = created.profile.id.clone();
    assert_eq!(active_name(&dir.launch()).as_deref(), Some("Duplicate of Reading"));

    // Deleting another profile leaves the remembered one.
    g.delete_profile(&reading.id).unwrap();
    assert_eq!(read_settings_at(&dir.settings(), &dir.settings().parent().unwrap().join("logs")).unwrap().active_profile_id.as_deref(), Some(id.as_str()));

    // Deleting the remembered one forgets it: the next launch opens the newest.
    g.delete_profile(&id).unwrap();
    assert!(g.active_profile().is_none());
    assert!(read_settings_at(&dir.settings(), &dir.settings().parent().unwrap().join("logs")).unwrap().active_profile_id.is_none());
    assert_eq!(dir.launch().active_profile().map(|p| p.id), Some(pilot.id));
}

#[tokio::test]
async fn settings_updates_in_one_process_keep_each_other() {
    let dir = ConfigDir::new("merge");
    let pilot = dir.add("Pilot", Duration::ZERO);
    let g = dir.launch();
    g.set_log_folder(Path::new("/data/study")).unwrap();
    // Another process writes a field after this one loaded.
    update_settings_at(&dir.settings(), &dir.settings().parent().unwrap().join("logs"), |s| s.log_folder = PathBuf::from("/data/other")).unwrap();
    g.set_active_profile(&pilot.id).await.unwrap();

    let on_disk = read_settings_at(&dir.settings(), &dir.settings().parent().unwrap().join("logs")).unwrap();
    assert_eq!(on_disk.log_folder, PathBuf::from("/data/other"));
    assert_eq!(on_disk.active_profile_id.as_deref(), Some(pilot.id.as_str()));
}

#[tokio::test]
async fn offline_fixation_refusal_reads_plainly() {
    let dir = ConfigDir::new("refusal");
    let g = dir.launch();
    let p = dir.add("Pilot", Duration::ZERO);
    let base = g.profile_fixations(&p.id).await.unwrap().config;
    let keys = ["threshold_n_std", "merge_gap_ms", "merge_dist_deg", "min_dur_ms", "max_disp_deg"];
    let set = |c: &mut gazedeck_analysis::fixations::OfflineFixationConfig, key: &str, v: f64| {
        let i = &mut c.i2mc;
        match key {
            "threshold_n_std" => i.threshold_n_std = v,
            "merge_gap_ms" => i.merge_gap_ms = v,
            "merge_dist_deg" => i.merge_dist_deg = v,
            "min_dur_ms" => i.min_dur_ms = v,
            _ => i.max_disp_deg = v,
        }
    };
    for key in keys {
        for (v, says) in [(-1.0, "must be greater than 0; got -1"), (0.0, "must be greater than 0; got 0"), (f64::NAN, "must be a number")] {
            let mut c = base.clone();
            set(&mut c, key, v);
            let e = g.set_profile_fixations(&p.id, c).await.unwrap_err();
            assert!(e.starts_with(&format!("{key} ")), "{e}");
            assert!(e.contains(says), "{e}");
            assert!(!e.contains("finite"), "{e}");
        }
    }
    // Two refused fields: both named in one refusal.
    let mut c = base.clone();
    set(&mut c, "merge_dist_deg", -1.0);
    set(&mut c, "max_disp_deg", -1.0);
    let e = g.set_profile_fixations(&p.id, c).await.unwrap_err();
    assert!(e.contains("merge_dist_deg must be greater than 0"), "{e}");
    assert!(e.contains("max_disp_deg must be greater than 0"), "{e}");
}

#[tokio::test]
async fn a_failed_remember_still_switches_and_warns() {
    let dir = ConfigDir::new("unwritable");
    let pilot = dir.add("Pilot", HOUR);
    dir.add("Reading", Duration::ZERO);
    let g = dir.launch();
    std::fs::create_dir_all(dir.settings()).unwrap();
    let choice = g.set_active_profile(&pilot.id).await.unwrap();
    assert_eq!(active_name(&g).as_deref(), Some("Pilot"));
    let warning = choice.warning.expect("a warning for the operator");
    assert!(warning.contains("Pilot"), "{warning}");
}

/// Profile files are read on the blocking pool, never on the runtime worker: a switch refused under the lock has still offloaded its one read.
#[tokio::test]
async fn profile_reads_run_on_the_blocking_pool() {
    use crate::blocking::test_hooks::offloads;
    let dir = ConfigDir::new("offload");
    let pilot = dir.add("Pilot", HOUR);
    let g = dir.launch();
    let _device = crate::session::tests::add_device(&g, 7, crate::orchestrator::DeviceLiveState::default());
    let before = offloads();
    let e = g.set_active_profile(&pilot.id).await.unwrap_err();
    assert!(e.contains("session is active"), "{e}");
    assert_eq!(offloads(), before + 1, "set_active_profile");
    let before = offloads();
    let e = g.select_profile_for_run(&pilot.id).await.unwrap_err();
    assert!(e.contains("session is active"), "{e}");
    assert_eq!(offloads(), before + 1, "select_profile_for_run");
}

/// A delete landing between the switch's file read and its lock leaves the previous profile active, unremembered, unanalysed.
#[tokio::test]
async fn a_profile_deleted_during_the_read_is_not_activated() {
    let dir = ConfigDir::new("delete-race");
    let pilot = dir.add("Pilot", HOUR);
    dir.add("Reading", Duration::ZERO);
    let g = dir.launch();
    let held = crate::blocking::test_hooks::hold_next_at(crate::study_profile::PROFILE_READ);
    let interfere = async {
        held.entered().await;
        g.delete_profile(&pilot.id).unwrap();
        held.release();
    };
    let (result, ()) = tokio::join!(g.set_active_profile(&pilot.id), interfere);
    assert_eq!(result.unwrap_err(), "Profile not found");
    assert_eq!(active_name(&g).as_deref(), Some("Reading"));
    let remembered = read_settings_at(&dir.settings(), &dir.0.join("logs")).unwrap().active_profile_id;
    assert_ne!(remembered.as_deref(), Some(pilot.id.as_str()));
    assert_ne!(g.analysis_run().profile_id, pilot.id, "no analysis for the deleted profile");
}

/// settings.json read raw: whether a key is on disk is a fact about the file.
fn raw_settings(dir: &ConfigDir) -> serde_json::Map<String, serde_json::Value> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.settings()).unwrap()).unwrap();
    v.as_object().expect("settings.json top level is an object").clone()
}

fn write_raw_settings(dir: &ConfigDir, settings: serde_json::Map<String, serde_json::Value>) {
    std::fs::write(dir.settings(), serde_json::Value::Object(settings).to_string()).unwrap();
}

/// Keys a newer build wrote, before this process loaded (A) and after (B), survive every
/// settings write either client makes, checked on disk after each write.
#[tokio::test]
async fn an_unknown_settings_key_survives_every_app_settings_write() {
    let dir = ConfigDir::new("foreign");
    let pilot = dir.add("Pilot", HOUR);
    let a = serde_json::json!({"layout": [1, 0.5, -1.25, "x", null], "on": true});
    let b = serde_json::json!("written after launch");
    std::fs::write(dir.settings(), serde_json::json!({"log_folder": "/data/start", "newer_a": a}).to_string()).unwrap();
    let g = dir.launch();
    // Another build writes key B after this process loaded.
    let mut edited = raw_settings(&dir);
    edited.insert("newer_b".into(), b.clone());
    write_raw_settings(&dir, edited);

    let assert_kept = |after: &str| {
        let on_disk = raw_settings(&dir);
        assert_eq!(on_disk.get("newer_a"), Some(&a), "after {after}: {on_disk:?}");
        assert_eq!(on_disk.get("newer_b"), Some(&b), "after {after}: {on_disk:?}");
        on_disk
    };

    g.set_log_folder(Path::new("/data/study")).unwrap();
    let on_disk = assert_kept("set_log_folder");
    assert_eq!(on_disk.get("log_folder"), Some(&serde_json::json!("/data/study")));

    let mut config = g.profile_fixations(&pilot.id).await.unwrap().config;
    config.i2mc.min_dur_ms = 77.0;
    g.set_profile_fixations(&pilot.id, config).await.unwrap();
    assert_kept("set_profile_fixations");

    g.set_active_profile(&pilot.id).await.unwrap();
    let on_disk = assert_kept("set_active_profile");
    assert_eq!(on_disk.get("active_profile_id"), Some(&serde_json::json!(pilot.id)));

    let created = g.create_profile(profile("Reading")).await.unwrap().profile;
    let on_disk = assert_kept("create_profile");
    assert_eq!(on_disk.get("active_profile_id"), Some(&serde_json::json!(created.id)));

    g.delete_profile(&created.id).unwrap();
    let on_disk = assert_kept("deleting the active profile");
    assert!(!on_disk.contains_key("active_profile_id"), "{on_disk:?}");
}

/// A foreign key another build removed after this process loaded is not written back: this
/// process's copy is not the source of foreign keys, the file is.
#[tokio::test]
async fn a_foreign_key_removed_by_another_build_is_not_resurrected() {
    let dir = ConfigDir::new("removed");
    dir.add("Pilot", Duration::ZERO);
    std::fs::write(dir.settings(), r#"{"log_folder": "/data/start", "newer_x": 1}"#).unwrap();
    let g = dir.launch();
    let mut edited = raw_settings(&dir);
    assert!(edited.remove("newer_x").is_some());
    write_raw_settings(&dir, edited);

    g.set_log_folder(Path::new("/data/study")).unwrap();
    let on_disk = raw_settings(&dir);
    assert!(!on_disk.contains_key("newer_x"), "{on_disk:?}");
    assert_eq!(on_disk.get("log_folder"), Some(&serde_json::json!("/data/study")));
}


const BROKEN: &str = r#"{"log_folder": "/data/study",}"#;

/// The default thresholds with a longer minimum fixation: not the reference.
fn custom_thresholds() -> gazedeck_analysis::fixations::OfflineFixationConfig {
    let mut c = gazedeck_analysis::fixations::OfflineFixationConfig::default();
    c.i2mc.min_dur_ms += 20.0;
    c
}

#[tokio::test]
async fn profile_without_fixations_loads_reference() {
    let dir = ConfigDir::new("nofix");
    let p = dir.add("Pilot", Duration::ZERO);
    let path = dir.0.join("profiles").join(format!("{}.json", p.id));
    let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    v.as_object_mut().unwrap().remove("fixations").expect("the key is written");
    std::fs::write(&path, v.to_string()).unwrap();
    assert!(dir.launch().profile_fixations(&p.id).await.unwrap().is_reference);
}

#[tokio::test]
async fn locked_profile_saves_thresholds() {
    let dir = ConfigDir::new("locked-fix");
    let p = dir.add("Pilot", Duration::ZERO);
    assert!(p.is_locked);
    let g = dir.launch();
    g.set_profile_fixations(&p.id, custom_thresholds()).await.unwrap();
    let panel = g.profile_fixations(&p.id).await.unwrap();
    assert!(!panel.is_reference);
    assert!((panel.config.i2mc.min_dur_ms - custom_thresholds().i2mc.min_dur_ms).abs() < 1e-9);
    let kept = crate::config::study_profile::ProfileStore::at(dir.0.join("profiles")).load(&p.id).unwrap();
    assert!(kept.is_locked, "registration stays locked");
    assert!(g.profile_fixations("nobody").await.unwrap_err().contains("nobody"));
}

#[tokio::test]
async fn saving_thresholds_recomputes_only_that_profile() {
    let dir = ConfigDir::new("recompute");
    let (a, b) = (dir.add("A", Duration::ZERO), dir.add("B", Duration::ZERO));
    let g = dir.launch();
    let rec_a = crate::offline::test_recording::record(&g.sessions_dir(), &a, 1);
    let rec_b = crate::offline::test_recording::record(&g.sessions_dir(), &b, 1);
    g.set_profile_fixations(&a.id, custom_thresholds()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(60), g.analysis_settled()).await.unwrap();
    let report = |d: &Path| d.join(gazedeck_analysis::FIXATIONS_REPORT).exists();
    assert!(report(&rec_a) && !report(&rec_b));
    assert_eq!(g.analysis_run().profile_id, a.id);
}

#[tokio::test]
async fn analysis_status_reads_the_recordings_profile_thresholds() {
    let dir = ConfigDir::new("status-profile");
    let mut a = profile("A");
    a.fixations = custom_thresholds();
    // Written straight to the store: a save through the app would start the automatic run this test must not race.
    let store = crate::config::study_profile::ProfileStore::at(dir.0.join("profiles"));
    store.save(&a).unwrap();
    let g = dir.launch();
    let rec = crate::offline::test_recording::record(&g.sessions_dir(), &a, 1);
    assert!(!g.compute_session_fixations(rec.clone()).await.unwrap().is_reference);
    let status = |g: GazeDeck| {
        let paths = vec![rec.display().to_string()];
        async move { g.sessions_analysis_status(paths).await.unwrap().remove(0).fixations.unwrap() }
    };
    assert!(status(dir.launch()).await.current, "judged against its own profile");
    a.fixations.i2mc.min_dur_ms += 20.0;
    store.save(&a).unwrap();
    assert!(!status(dir.launch()).await.current, "outdated once the profile moved");
}

/// A GazeDeck lists the profiles in `profiles_dir(config dir)`.
#[test]
fn profiles_are_listed_from_the_config_dirs_profiles_dir() {
    let dir = ConfigDir::new("a30-profiles");
    let p = profile("By hand");
    let folder = crate::config::settings::profiles_dir(&dir.0);
    std::fs::write(folder.join(format!("{}.json", p.id)), serde_json::to_vec(&p).unwrap()).unwrap();
    assert!(dir.launch().profiles().iter().any(|q| q.id == p.id));
}

/// A production launch opens the app data dir, where
/// calibrations and profiles were always kept.
#[test]
fn production_config_dir_is_app_data() {
    assert_eq!(crate::orchestrator::production_config_dir(), crate::config::settings::app_data_dir());
}

/// Before any recording the sessions folder does not exist
/// yet; the read walks up to the nearest existing ancestor and answers.
#[tokio::test]
async fn free_disk_space_answers_before_the_sessions_folder_exists() {
    let config = ConfigDir::new("free-disk-walk-up");
    let gazedeck = config.launch();
    let log_folder = config.0.join("not").join("created").join("yet");
    gazedeck.set_log_folder(&log_folder).unwrap();
    assert!(!gazedeck.sessions_dir().exists());
    let free = gazedeck.free_disk_space().await.expect("answers from an existing ancestor");
    assert!(free > 0);
    // Windows resolves a missing path's volume itself, so the answer alone
    // does not show the walk-up there: where it lands does.
    assert_eq!(super::nearest_existing(gazedeck.sessions_dir()), config.0);
}

/// The value is what this process can write
/// (`available_space`), never the free blocks that include the root reserve.
#[tokio::test]
async fn free_disk_space_reports_space_this_process_can_write() {
    let config = ConfigDir::new("free-disk-available");
    let gazedeck = config.launch();
    gazedeck.set_log_folder(&config.0).unwrap();
    let answered = gazedeck.free_disk_space().await.expect("answers");
    let available = fs2::available_space(&config.0).unwrap();
    let free = fs2::free_space(&config.0).unwrap();
    const SLACK: u64 = 64 * 1024 * 1024;
    assert!(answered.abs_diff(available) <= SLACK, "{answered} is not the writable {available}");
    // Slack on both: other processes write to the disk between the reads.
    assert!(answered <= free + SLACK, "{answered} above the free blocks {free}");
}

/// A read that does not finish within the bound is a failed
/// read naming it, and the call returns at the bound.
#[tokio::test]
async fn free_disk_space_times_out_at_the_bound() {
    let config = ConfigDir::new("free-disk-stall");
    let gazedeck = config.launch();
    let held = crate::blocking::test_hooks::hold_next();
    let started = std::time::Instant::now();
    let answer = tokio::time::timeout(Duration::from_secs(5), gazedeck.free_disk_space())
        .await
        .expect("the read is bounded");
    held.release();
    let err = answer.expect_err("a stalled read fails");
    assert!(err.contains("timed out after 2 s"), "{err}");
    let sessions = gazedeck.sessions_dir().display().to_string();
    assert!(err.contains(&sessions), "names {sessions}: {err}");
    assert!(started.elapsed() < Duration::from_secs(3));
}


fn with_id(name: &str, id: &str) -> StudyProfile {
    StudyProfile { id: id.into(), ..profile(name) }
}

fn json_of(p: &StudyProfile) -> String {
    serde_json::to_string(p).unwrap()
}

fn dir_names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> =
        std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

fn profile_files(dir: &ConfigDir) -> Vec<String> {
    dir_names(&dir.0.join("profiles"))
}

#[tokio::test]
async fn import_keeps_a_free_id() {
    let dir = ConfigDir::new("import-free");
    let g = dir.launch();
    let recorded = crate::profile_transfer::tests::study("study-a", "Reading");
    let choice = g.import_profile(&json_of(&recorded)).await.unwrap();
    assert_eq!(choice.profile.id, "study-a");
    assert!(dir.0.join("profiles").join("study-a.json").exists());
    assert_eq!(g.active_profile().map(|p| p.id).as_deref(), Some("study-a"));
    assert_eq!(read_settings_at(&dir.settings(), &dir.settings().parent().unwrap().join("logs")).unwrap().active_profile_id.as_deref(), Some("study-a"));
    // A recording made under it on another computer lists under it here.
    let sessions = dir.0.join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    crate::offline::test_recording::record(&sessions, &recorded, 1);
    let listed = crate::offline::recorded_sessions(&sessions, &[]).unwrap();
    assert_eq!(listed[0].profile_id.as_deref(), Some("study-a"));
    assert!(g.profiles().iter().any(|p| Some(&p.id) == listed[0].profile_id.as_ref()));

    // The id carried by a profile under another file name (a copied export) is taken too.
    let other = ConfigDir::new("import-copied");
    std::fs::write(other.0.join("profiles").join("other.json"), json_of(&with_id("Pilot", "study-a"))).unwrap();
    let g = other.launch();
    let choice = g.import_profile(&json_of(&with_id("Reading", "study-a"))).await.unwrap();
    assert_ne!(choice.profile.id, "study-a");
    assert_eq!(profile_files(&other).len(), 2);
}

#[tokio::test]
async fn import_restamps_an_unsafe_id() {
    let long = "x".repeat(65);
    for id in ["", "../x", r"..\x", "a/b", "a b", long.as_str()] {
        let dir = ConfigDir::new("import-unsafe");
        let without_settings = |d: &Path| {
            let mut v = dir_names(d);
            v.retain(|n| n != "settings.json");
            v
        };
        // After launch: it creates the default recordings folder.
        let deck = dir.launch();
        let parent = without_settings(&dir.0);
        let choice = deck.import_profile(&json_of(&with_id("Reading", id))).await.unwrap();
        assert!(uuid::Uuid::parse_str(&choice.profile.id).is_ok(), "{id:?}: {}", choice.profile.id);
        assert_eq!(profile_files(&dir), [format!("{}.json", choice.profile.id)], "{id:?}");
        assert_eq!(without_settings(&dir.0), parent, "{id:?}: nothing beside the profiles dir");
    }
}

#[tokio::test]
async fn import_refuses_while_a_session_is_active() {
    let dir = ConfigDir::new("import-session");
    let reading = dir.add("Reading", Duration::ZERO);
    let g = dir.launch();
    g.set_active_profile(&reading.id).await.unwrap();
    let live = gazedeck_core::recording::Recording::new_in(dir.0.join("live"), None, vec![]).unwrap();
    g.orchestrator().session.evidence = Some(std::sync::Arc::new(live));
    let (files, settings) = (profile_files(&dir), std::fs::read(dir.settings()).unwrap());
    let e = g.import_profile(&json_of(&with_id("Other", "study-a"))).await.unwrap_err();
    assert!(e.contains("session"), "{e}");
    assert_eq!(profile_files(&dir), files);
    assert_eq!(std::fs::read(dir.settings()).unwrap(), settings);
    assert_eq!(active_name(&g).as_deref(), Some("Reading"));
    g.orchestrator().session.evidence = None;
}

#[tokio::test]
async fn reimporting_the_same_profile_adds_none() {
    let dir = ConfigDir::new("reimport");
    let here = with_id("Reading", "study-a");
    dir.launch().import_profile(&json_of(&here)).await.unwrap();
    dir.add("Pilot", Duration::ZERO);
    let g = dir.launch();
    // The same file; the same study with the default threshold written out; and with another
    // broadcast address (not recorded, so a restore would default it).
    let mut explicit = here.clone();
    let mut list = explicit.surfaces.as_slice().to_vec();
    list[0].validation_accuracy_threshold_deg = Some(gazedeck_core::surface::DEFAULT_ACCURACY_THRESHOLD_DEG);
    explicit.surfaces = SurfaceSet::new(list);
    let moved = StudyProfile { bcast_host: "192.168.1.20".into(), bcast_port: 9000, ..here.clone() };
    for (i, file) in [here.clone(), explicit, moved].iter().enumerate() {
        let choice = g.import_profile(&json_of(file)).await.unwrap();
        assert_eq!(g.profiles().len(), 2, "case {i}");
        assert_eq!(choice.profile.id, "study-a", "case {i}");
        assert_eq!(g.active_profile().map(|p| p.id).as_deref(), Some("study-a"), "case {i}");
        let warning = choice.warning.unwrap();
        assert!(warning.contains("already here"), "case {i}: {warning}");
        assert!(!warning.contains("also named"), "case {i}: no false name collision: {warning}");
        assert_eq!(warning.contains("192.168.1.20:9000"), i == 2, "case {i}: {warning}");
        assert_eq!(warning.contains("192.168.1.20:9000 was applied (it was 127.0.0.1:"), i == 2, "case {i}: {warning}");
    }
    // The broadcast address is not recorded: the same study's file applies its address to the
    // profile here under the same id (a restored profile defaults it), saved and active.
    let saved = g.profiles().into_iter().find(|p| p.id == "study-a").unwrap();
    assert_eq!((saved.bcast_host.as_str(), saved.bcast_port), ("192.168.1.20", 9000));
    let active = g.active_profile().unwrap();
    assert_eq!((active.bcast_host.as_str(), active.bcast_port), ("192.168.1.20", 9000));
    assert_eq!(profile_files(&dir).len(), 2);
}

#[tokio::test]
async fn importing_a_different_profile_under_a_taken_id_restamps() {
    let dir = ConfigDir::new("restamp");
    let g = dir.launch();
    g.import_profile(&json_of(&with_id("Reading", "study-a"))).await.unwrap();
    let mut file = with_id("Reading", "study-a");
    let mut list = file.surfaces.as_slice().to_vec();
    list[0].validation_accuracy_threshold_deg = Some(0.8);
    file.surfaces = SurfaceSet::new(list);
    let choice = g.import_profile(&json_of(&file)).await.unwrap();
    assert_ne!(choice.profile.id, "study-a");
    assert_eq!(g.profiles().len(), 2);
    let warning = choice.warning.unwrap();
    assert!(warning.contains("'Reading'") && warning.contains("recordings stay with it"), "{warning}");
    assert!(warning.contains("accuracy threshold 0.8 deg in the file, 1.5 deg here"), "{warning}");
    assert!(!warning.contains("also named"), "named once: {warning}");
}

#[tokio::test]
async fn create_profile_always_restamps_the_id() {
    let dir = ConfigDir::new("create-restamp");
    let g = dir.launch();
    let a = g.create_profile(with_id("Reading", "study-a")).await.unwrap();
    let b = g.create_profile(with_id("Reading", "study-a")).await.unwrap();
    assert_ne!(a.profile.id, "study-a");
    assert_ne!(b.profile.id, "study-a");
    assert_ne!(a.profile.id, b.profile.id);
    let template = StudyProfile { excluded: vec!["pilot-session".into()], ..with_id("Main", "study-a") };
    let c = g.create_profile(template).await.unwrap();
    assert!(c.profile.excluded.is_empty(), "a duplicate keeps none of the template's session ids");
}

#[tokio::test]
async fn set_profile_excluded_persists_in_the_profile_file() {
    let dir = ConfigDir::new("excluded-saved");
    let g = dir.launch();
    let p = g.create_profile(profile("Reading")).await.unwrap().profile;
    let saved = g.set_profile_excluded(&p.id, vec!["s-2".into(), "s-1".into(), "s-2".into()]).await.unwrap();
    assert_eq!(saved, ["s-1", "s-2"], "sorted, once each");
    assert_eq!(g.active_profile().unwrap().excluded, saved, "the active copy follows");
    let relaunched = dir.launch();
    assert_eq!(relaunched.profiles().iter().find(|q| q.id == p.id).unwrap().excluded, saved, "found after a restart");
    assert!(g.set_profile_excluded("gone", Vec::new()).await.is_err());
}

/// Each setter loads, edits and saves the whole file: racing, neither drops the other's field.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn excluded_and_threshold_saves_racing_keep_both() {
    let dir = ConfigDir::new("excluded-race");
    let g = dir.launch();
    let p = g.create_profile(profile("Reading")).await.unwrap().profile;
    let mut config = g.profile_fixations(&p.id).await.unwrap().config;
    for i in 0..20 {
        config.i2mc.min_dur_ms = 40.0 + f64::from(i);
        let ids = vec![format!("s-{i}")];
        let (a, b) = tokio::join!(g.set_profile_excluded(&p.id, ids.clone()), g.set_profile_fixations(&p.id, config.clone()));
        a.unwrap();
        b.unwrap();
        let on_disk = crate::profile_store_at(&dir.0).load(&p.id).unwrap();
        assert_eq!(on_disk.excluded, ids, "round {i}");
        assert!(on_disk.fixations.effectively_equals(&config), "round {i}");
    }
}

#[tokio::test]
async fn import_migrates_a_legacy_file_and_gives_default_targets() {
    let dir = ConfigDir::new("import-legacy");
    let mut v = serde_json::to_value(with_id("Legacy", "legacy-1")).unwrap();
    let mut surface = v["surfaces"][0].take();
    surface.as_object_mut().unwrap().remove("validation_targets");
    surface["detection_config"] = v["detection_config"].take();
    let obj = v.as_object_mut().unwrap();
    obj.remove("surfaces");
    obj.remove("detection_config");
    obj.insert("surface".into(), surface);
    let choice = dir.launch().import_profile(&v.to_string()).await.unwrap();
    let s = &choice.profile.surfaces.as_slice()[0];
    assert!(!s.validation_targets.is_empty());
    assert!(s.targets_on_tags().is_empty(), "the default pattern avoids the tags");
    assert_eq!(choice.profile.id, "legacy-1");
}

#[tokio::test]
async fn export_then_import_on_another_computer_keeps_the_id() {
    let lab = ConfigDir::new("export");
    let g = lab.launch();
    let made = g.import_profile(&json_of(&with_id("Reading Study", "study-a"))).await.unwrap().profile;
    let path = g.export_profile(&made.id).await.unwrap().1;
    assert!(path.starts_with(lab.0.join("profile-exports")), "{}", path.display());
    assert_eq!(path.file_name().unwrap(), "reading-study-study-a.json");
    let laptop = ConfigDir::new("export-laptop");
    let other = laptop.launch();
    let text = std::fs::read_to_string(&path).unwrap();
    let imported = other.import_profile(&text).await.unwrap().profile;
    assert_eq!(imported.id, made.id);
    assert_eq!(serde_json::to_value(&imported.surfaces).unwrap(), serde_json::to_value(&made.surfaces).unwrap());
    // Two ids sharing their first 8 characters and a name do not overwrite each other.
    let twin = g.import_profile(&json_of(&with_id("Reading Study", "study-a-main"))).await.unwrap().profile;
    let second = g.export_profile(&twin.id).await.unwrap().1;
    assert_ne!(second, path);
    assert!(path.exists() && second.exists());
}

#[tokio::test]
async fn export_refuses_an_unknown_profile() {
    let lab = ConfigDir::new("export-unknown");
    let e = lab.launch().export_profile("nope").await.unwrap_err();
    assert!(e.contains("nope"), "{e}");
    assert!(!lab.0.join("profile-exports").exists());
}

#[tokio::test]
async fn select_profile_for_run_refuses_a_name_two_profiles_share() {
    let dir = ConfigDir::new("ambiguous");
    let a = dir.add("Reading", HOUR);
    let b = dir.add("Reading", Duration::ZERO);
    let g = dir.launch();
    let e = g.select_profile_for_run("Reading").await.unwrap_err();
    assert!(e.contains(&a.id) && e.contains(&b.id) && e.contains("--profile <id>"), "{e}");
    assert_eq!(g.select_profile_for_run(&a.id).await.unwrap().id, a.id, "the id still selects");
}

#[path = "study_profile_import_tests.rs"]
mod import;

/// Profile reads take no orchestrator lock: a session start or profile save holding it does not stall the GUI's list, the CLI's, or an export.
#[test]
fn profile_reads_run_without_the_orchestrator_lock() {
    let dir = ConfigDir::new("a29-lock-free");
    let reading = dir.add("Reading", Duration::ZERO);
    let g = std::sync::Arc::new(dir.launch());
    let held = g.orchestrator();
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = g.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let listed = reader.profiles();
        let exported = rt.block_on(reader.export_profile(&reading.id));
        tx.send((listed, exported)).ok();
    });
    // Taking the lock would never return while `held` lives: not a timing bound.
    let (listed, exported) = rx.recv_timeout(Duration::from_secs(10)).expect("the reads returned while the lock was held");
    drop(held);
    assert_eq!(listed.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Reading"]);
    assert!(exported.unwrap().1.is_file());
}

/// With the load moved out of the lock, a choice still says session first, then not found, and changes nothing.
#[tokio::test]
async fn a_profile_choice_keeps_its_refusals() {
    let dir = ConfigDir::new("a29-refusals");
    let reading = dir.add("Reading", Duration::ZERO);
    let g = dir.launch();
    g.set_active_profile(&reading.id).await.unwrap();
    let live = gazedeck_core::recording::Recording::new_in(dir.0.join("live"), None, vec![]).unwrap();
    g.orchestrator().session.evidence = Some(std::sync::Arc::new(live));
    for (expect, live) in [("Cannot switch profile while a session is active.", true), ("Profile not found", false)] {
        if !live {
            g.orchestrator().session.evidence = None;
        }
        let by_id = g.set_active_profile("no-such-id").await.map(|c| c.profile).unwrap_err();
        let for_run = g.select_profile_for_run("no-such-id").await.unwrap_err();
        assert!(by_id.starts_with(expect), "{by_id}");
        let run_expect = if live { expect } else { "No profile has id or name 'no-such-id'" };
        assert!(for_run.starts_with(run_expect), "{for_run}");
        assert_eq!(active_name(&g).as_deref(), Some("Reading"));
    }
}

/// A start in flight with no device active yet: `Session::starting` alone.
fn begin_start(g: &GazeDeck) {
    let mut orch = g.orchestrator();
    assert!(orch.devices.active.is_empty() && orch.session.evidence.is_none());
    orch.session.starting = Some(1);
}

fn cancel_start(g: &GazeDeck) {
    g.orchestrator().session.starting = None;
}

#[tokio::test]
async fn a_profile_switch_is_refused_while_a_session_is_starting() {
    let dir = ConfigDir::new("switch-starting");
    let a = dir.add("Reading", HOUR);
    let b = dir.add("Pilot", Duration::ZERO);
    let g = dir.launch();
    g.set_active_profile(&a.id).await.unwrap();
    let logs = dir.settings().parent().unwrap().join("logs");

    begin_start(&g);
    let refused = g.set_active_profile(&b.id).await;
    assert_eq!(refused.err().as_deref(), Some("Cannot switch profile while a session is active."));
    assert_eq!(active_name(&g).as_deref(), Some("Reading"));
    assert_eq!(read_settings_at(&dir.settings(), &logs).unwrap().active_profile_id.as_deref(), Some(a.id.as_str()), "nothing remembered");

    cancel_start(&g);
    g.set_active_profile(&b.id).await.expect("free again once the start is gone");
    assert_eq!(active_name(&g).as_deref(), Some("Pilot"));
}

#[tokio::test]
async fn config_changes_are_refused_while_a_session_is_starting() {
    let dir = ConfigDir::new("config-starting");
    let a = dir.add("Reading", Duration::ZERO);
    let g = dir.launch();
    g.set_active_profile(&a.id).await.unwrap();
    begin_start(&g);

    let folder = g.set_log_folder(&dir.0.join("elsewhere")).unwrap_err();
    assert!(folder.contains("locked while a session is active"), "{folder}");
    let json = serde_json::to_string(&profile("Imported")).unwrap();
    let import = g.import_profile(&json).await.unwrap_err();
    assert!(import.contains("while a session is active"), "{import}");
    let job = g.compute_session_fixations(dir.0.join("no-such-recording")).await.unwrap_err();
    assert!(job.starts_with("Not available during a session"), "{job}");

    cancel_start(&g);
    g.set_log_folder(&dir.0.join("elsewhere")).expect("free again once the start is gone");
}
