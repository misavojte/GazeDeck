//! Restore of a study profile from a recording: what is rebuilt, what takes a default,
//! what is refused, and that a refusal writes nothing. Every test runs on its own temp dirs.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::config::StudyProfile;
use crate::config::study_profile::ProfileStore;
use gazedeck_core::surface::{Surface, SurfaceSet, ValidationTarget};

use crate::offline::test_recording::{edit_manifest, record};
use crate::GazeDeck;

/// A temp root holding a config dir (`config/`) and a sessions dir (`sessions/`), removed on drop.
pub(crate) struct Lab(pub(crate) PathBuf);

impl Lab {
    pub(crate) fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("gazedeck-transfer-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("config").join("profiles")).unwrap();
        std::fs::create_dir_all(root.join("sessions")).unwrap();
        Self(root)
    }

    pub(crate) fn config(&self) -> PathBuf {
        self.0.join("config")
    }

    pub(crate) fn sessions(&self) -> PathBuf {
        self.0.join("sessions")
    }

    pub(crate) fn profiles(&self) -> PathBuf {
        self.config().join("profiles")
    }

    pub(crate) fn launch(&self) -> GazeDeck {
        GazeDeck::for_tests_at(self.config())
    }

    pub(crate) fn save(&self, p: &StudyProfile) {
        ProfileStore::at(self.profiles()).save(p).unwrap();
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn square(x: f32, y: f32) -> Vec<nalgebra::Point2<f32>> {
    vec![
        nalgebra::Point2::new(x, y),
        nalgebra::Point2::new(x + 20.0, y),
        nalgebra::Point2::new(x + 20.0, y + 20.0),
        nalgebra::Point2::new(x, y + 20.0),
    ]
}

/// The study a recording is made under: two surfaces, the second with three validation
/// targets and a 0.8 deg threshold, detection off its defaults.
pub(crate) fn study(id: &str, name: &str) -> StudyProfile {
    let first = Surface {
        name: "Left".into(),
        width_mm: 300.0,
        height_mm: 200.0,
        tag_layouts: std::collections::HashMap::from([(0, square(0.0, 0.0)), (1, square(270.0, 170.0))]),
        validation_targets: Vec::new(),
        validation_accuracy_threshold_deg: None,
    };
    let target = |x: f64, label: &str| ValidationTarget { x_norm: x, y_norm: 0.5, label: label.into() };
    let second = Surface {
        name: "Right".into(),
        width_mm: 400.0,
        height_mm: 300.0,
        tag_layouts: std::collections::HashMap::from([(2, square(0.0, 0.0)), (3, square(370.0, 270.0))]),
        validation_targets: vec![target(0.3, "T1"), target(0.5, "T2"), target(0.7, "T3")],
        validation_accuracy_threshold_deg: Some(0.8),
    };
    let detection =
        gazedeck_core::vision::DetectionConfig { quad_decimate: 3.0, nthreads: 2, ..Default::default() };
    StudyProfile {
        excluded: Vec::new(),
        id: id.into(),
        name: name.into(),
        surfaces: SurfaceSet::new(vec![first, second]),
        detection_config: detection,
        bcast_host: "127.0.0.1".into(),
        bcast_port: crate::offline::test_recording::TEST_BCAST_PORT,
        record_evidence: true,
        validation_enabled: true,
        fixations: Default::default(),
        is_locked: true,
    }
}

fn listed_profile_id(lab: &Lab, dir: &Path) -> Option<String> {
    crate::offline::recorded_sessions(&lab.sessions(), &[])
        .unwrap()
        .into_iter()
        .find(|s| Path::new(&s.path) == dir)
        .and_then(|s| s.profile_id)
}

fn surfaces_json(p: &StudyProfile) -> Value {
    serde_json::to_value(&p.surfaces).unwrap()
}

#[tokio::test]
async fn restore_rebuilds_the_recorded_study() {
    let lab = Lab::new("rebuild");
    let original = study("study-a", "Reading");
    let dir = record(&lab.sessions(), &original, 2);
    let g = lab.launch();
    let choice = g.restore_profile_from_recording(dir.clone()).await.unwrap();
    let p = &choice.profile;
    assert_eq!(p.id, "study-a");
    assert_eq!(p.name, "Reading");
    assert_eq!(surfaces_json(p), surfaces_json(&original), "surfaces, layouts, validation surface and targets");
    assert_eq!(p.surfaces.validation_surface().map(|(i, _)| i), Some(1));
    assert_eq!(p.surfaces.as_slice()[1].validation_targets.len(), 3);
    assert_eq!(p.surfaces.as_slice()[1].accuracy_threshold_deg(), 0.8);
    assert_eq!(serde_json::to_value(&p.detection_config).unwrap(), serde_json::to_value(&original.detection_config).unwrap());
    assert!(p.is_locked);
    assert!(lab.profiles().join("study-a.json").exists());
    assert_eq!(g.active_profile().map(|p| p.id).as_deref(), Some("study-a"));
    let settings = crate::config::settings::read_settings_at(&lab.config().join("settings.json"), &lab.config().join("settings.json").parent().unwrap().join("logs")).unwrap();
    assert_eq!(settings.active_profile_id.as_deref(), Some("study-a"), "the GUI restore is remembered");
    let warning = choice.warning.unwrap();
    assert!(warning.contains("broadcast") && warning.contains("127.0.0.1:8888"), "{warning}");
    assert!(!warning.contains("threshold"), "the recording records it: {warning}");
    assert_eq!(listed_profile_id(&lab, &dir).as_deref(), Some("study-a"));
    assert!(g.profiles().iter().any(|p| p.id == "study-a"), "the recording lists under a profile here");
}

#[tokio::test]
async fn run_import_and_restore_are_never_remembered() {
    let lab = Lab::new("run-never");
    let settings = lab.config().join("settings.json");
    let active_id = |g: &GazeDeck| g.active_profile().map(|p| p.id);
    let gui = lab.launch();
    let mine = gui.create_profile(study("ignored", "Mine")).await.unwrap().profile.id;
    let dir = record(&lab.sessions(), &study("study-a", "Reading"), 2);
    let before = std::fs::read(&settings).unwrap();
    let json = |p: &StudyProfile| serde_json::to_string(p).unwrap();

    let cli = lab.launch();
    let restored = cli.restore_profile_for_run(dir).await.unwrap().profile.id;
    assert_ne!(restored, mine);
    assert_eq!(active_id(&cli), Some(restored.clone()));
    assert_eq!(std::fs::read(&settings).unwrap(), before, "restore for run wrote settings.json");
    assert_eq!(active_id(&lab.launch()), Some(mine.clone()), "fresh launch keeps Mine after a run restore");

    let imported = cli.import_profile_for_run(&json(&study("study-b", "Imported"))).await.unwrap().profile.id;
    assert!(![&mine, &restored].contains(&&imported));
    assert_eq!(active_id(&cli), Some(imported));
    assert_eq!(std::fs::read(&settings).unwrap(), before, "import for run wrote settings.json");
    assert_eq!(active_id(&lab.launch()), Some(mine.clone()), "fresh launch keeps Mine after a run import");

    let kept = cli.import_profile(&json(&study("study-c", "Kept"))).await.unwrap().profile.id;
    assert!(![&mine, &restored].contains(&&kept));
    assert_eq!(active_id(&lab.launch()), Some(kept), "the GUI import is remembered");
}

#[tokio::test]
async fn restore_beside_a_same_name_profile_warns() {
    let lab = Lab::new("samename");
    lab.save(&study("study-x", "Study A"));
    let dir = record(&lab.sessions(), &study("study-y", "Study A"), 1);
    let g = lab.launch();
    let choice = g.restore_profile_from_recording(dir).await.unwrap();
    assert_eq!(choice.profile.id, "study-y");
    assert_eq!(g.profiles().len(), 2);
    let warning = choice.warning.unwrap();
    assert!(warning.contains("'Study A'") && warning.contains("separate"), "{warning}");
}

/// What a refusal must leave alone: the profiles dir, its parent and settings.json.
fn snapshot(lab: &Lab) -> (Vec<String>, Vec<String>, Option<Vec<u8>>) {
    let names = |d: &Path| {
        let mut v: Vec<String> =
            std::fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    };
    (names(&lab.profiles()), names(&lab.config()), std::fs::read(lab.config().join("settings.json")).ok())
}

/// A refusal is one sentence: no newline, one sentence end (a parenthesised OS error may hold
/// its own full stop).
fn one_sentence(e: &str) {
    assert!(!e.contains('\n') && e.ends_with('.'), "{e}");
    let mut depth = 0i32;
    let outside: String = e
        .chars()
        .filter(|c| {
            depth += i32::from(*c == '(') - i32::from(*c == ')');
            depth == 0 && *c != ')'
        })
        .collect();
    assert_eq!(outside.matches(". ").count(), 0, "more than one sentence: {e}");
}

/// A torn manifest: restore and the listing's restore refusal say the profile cannot be restored, in one sentence.
#[tokio::test]
async fn restore_refuses_a_torn_manifest() {
    let lab = Lab::new("refuse-torn");
    let dir = record(&lab.sessions(), &study("study-a", "Reading"), 1);
    std::fs::write(dir.join("manifest.json"), "{ not json").unwrap();
    let e = lab.launch().restore_profile_from_recording(dir).await.unwrap_err();
    assert!(e.starts_with("This recording's manifest.json is not valid JSON ("), "{e}");
    assert!(e.ends_with("so its study profile cannot be restored."), "{e}");
    let listed = crate::offline::recorded_sessions(&lab.sessions(), &[]).unwrap();
    assert_eq!(listed[0].profile_restore_refusal.as_deref(), Some(e.as_str()));
}

#[tokio::test]
async fn restore_refuses_and_writes_nothing() {
    type Case = (&'static str, u32, Box<dyn Fn(&mut Value)>);
    let set = |key: &'static str, v: Value| -> Box<dyn Fn(&mut Value)> {
        Box::new(move |m: &mut Value| m["profile"][key] = v.clone())
    };
    let cases: Vec<Case> = vec![
        // No profile and no layouts: the profile sentence comes first.
        ("names no study profile", 1, Box::new(|m| {
            m.as_object_mut().unwrap().remove("profile");
            m["devices"][0]["surfaces"][0]["tag_layouts"] = Value::Array(vec![]);
        })),
        ("tag layouts", 1, Box::new(|m| {
            for s in m["devices"][0]["surfaces"].as_array_mut().unwrap() {
                s["tag_layouts"] = Value::Array(vec![]);
            }
        })),
        ("accuracy threshold", 1, Box::new(|m| {
            m["devices"][0].as_object_mut().unwrap().remove("validation_accuracy_threshold_deg");
        })),
        ("reads only format", 1, Box::new(|m| m["schema_version"] = "4.12".into())),
        ("different", 2, Box::new(|m| m["devices"][1]["surfaces"][0]["width_mm"] = 301.0.into())),
        ("different", 2, Box::new(|m| m["devices"][1]["validation_accuracy_threshold_deg"] = 1.5.into())),
        ("safe file name", 1, set("id", "../x".into())),
        ("safe file name", 1, set("id", "a/b".into())),
        ("safe file name", 1, set("id", "x".repeat(65).into())),
        ("names no study profile", 1, set("id", "".into())),
        ("names no study and", 1, set("name", "  ".into())),
        ("lists no device", 1, Box::new(|m| m["devices"] = Value::Array(vec![]))),
        // Wrong type, then wrong arity; then only the second of two devices: never "different".
        ("validation targets cannot be read", 1, Box::new(|m| m["devices"][0]["validation_targets_norm"] = "0.5".into())),
        ("validation targets cannot be read", 1, Box::new(|m| {
            m["devices"][0]["validation_targets_norm"] = serde_json::json!([[0.5]]);
        })),
        ("validation targets cannot be read", 2, Box::new(|m| {
            m["devices"][1]["validation_targets_norm"] = serde_json::json!([{ "x": "0.5", "y": 0.5 }]);
        })),
        ("reads only format", 1, Box::new(|m| {
            let next = gazedeck_core::recording_format::FormatVersion::next_major();
            m["schema_version"] = next.to_string().into();
        })),
        ("format 7.1 and this build reads only format", 1, Box::new(|m| m["schema_version"] = "7.1".into())),
        ("not a readable", 1, Box::new(|m| {
            m["devices"][0].as_object_mut().unwrap().remove("directory");
        })),
        ("is not one of", 1, Box::new(|m| m["devices"][0]["validation_surface"] = 5.into())),
        ("detection settings", 1, Box::new(|m| {
            m["pipeline"].as_object_mut().unwrap().remove("live");
        })),
    ];
    for (i, (expect, devices, edit)) in cases.into_iter().enumerate() {
        let lab = Lab::new("refuse");
        let dir = record(&lab.sessions(), &study("study-a", "Reading"), devices);
        edit_manifest(&dir, edit);
        let g = lab.launch();
        let before = snapshot(&lab);
        let e = g.restore_profile_from_recording(dir.clone()).await.unwrap_err();
        assert!(e.contains(expect), "case {i}: {e}");
        if expect != "different" {
            assert!(!e.contains("different") && !e.contains("today's profile rules"), "case {i}: {e}");
        }
        one_sentence(&e);
        assert_eq!(snapshot(&lab), before, "case {i} wrote");
        let listed = crate::offline::recorded_sessions(&lab.sessions(), &[]).unwrap();
        assert_eq!(listed[0].profile_restore_refusal.as_deref(), Some(e.as_str()), "case {i}: the listing's sentence");
    }

    // A manifest that is not JSON.
    let lab = Lab::new("refuse-json");
    let dir = record(&lab.sessions(), &study("study-a", "Reading"), 1);
    std::fs::write(dir.join("manifest.json"), "{\"session_id\":").unwrap();
    let g = lab.launch();
    let before = snapshot(&lab);
    let e = g.restore_profile_from_recording(dir).await.unwrap_err();
    assert!(e.contains("not valid JSON"), "{e}");
    assert_eq!(snapshot(&lab), before);

    // The id a profile here already has: the profile is named.
    let lab = Lab::new("refuse-taken");
    lab.save(&study("study-a", "Reading here"));
    let dir = record(&lab.sessions(), &study("study-a", "Reading"), 1);
    let g = lab.launch();
    let before = snapshot(&lab);
    let e = g.restore_profile_from_recording(dir).await.unwrap_err();
    assert!(e.contains("'Reading here'") && e.contains("already has"), "{e}");
    one_sentence(&e);
    assert_eq!(snapshot(&lab), before);

    // The id a profile here has only in another letter case: said so, never "switch to it",
    // and the listing carries the same sentence.
    let lab = Lab::new("refuse-case");
    lab.save(&study("study-a", "Reading here"));
    let dir = record(&lab.sessions(), &study("Study-A", "Reading"), 1);
    let g = lab.launch();
    let before = snapshot(&lab);
    let e = g.restore_profile_from_recording(dir.clone()).await.unwrap_err();
    assert!(e.contains("letter case") && e.contains("'Reading here'") && !e.contains("switch to it"), "{e}");
    assert!(e.contains("edit the id inside one of the two profile files") && !e.contains("rename"), "{e}");
    one_sentence(&e);
    assert_eq!(snapshot(&lab), before);
    let listed = crate::offline::recorded_sessions(&lab.sessions(), &g.profiles()).unwrap();
    assert_eq!(listed[0].profile_restore_refusal.as_deref(), Some(e.as_str()));

    // The same id under another file name (a copied export), in another letter case.
    let lab = Lab::new("refuse-copied");
    let copied = serde_json::to_string(&study("Study-A", "Copied")).unwrap();
    std::fs::write(lab.profiles().join("copied-export.json"), copied).unwrap();
    let dir = record(&lab.sessions(), &study("study-a", "Reading"), 1);
    let g = lab.launch();
    let before = snapshot(&lab);
    let e = g.restore_profile_from_recording(dir).await.unwrap_err();
    assert!(e.contains("'Copied'"), "{e}");
    assert_eq!(snapshot(&lab), before);

    // A file for the id that does not load is never replaced.
    let lab = Lab::new("refuse-unreadable");
    std::fs::write(lab.profiles().join("study-a.json"), "{ not a profile").unwrap();
    let dir = record(&lab.sessions(), &study("study-a", "Reading"), 1);
    let g = lab.launch();
    let before = snapshot(&lab);
    let e = g.restore_profile_from_recording(dir).await.unwrap_err();
    assert!(e.contains("does not load"), "{e}");
    assert_eq!(snapshot(&lab), before);
    assert_eq!(std::fs::read_to_string(lab.profiles().join("study-a.json")).unwrap(), "{ not a profile");

    // A session in progress.
    let lab = Lab::new("refuse-session");
    let dir = record(&lab.sessions(), &study("study-a", "Reading"), 1);
    let g = lab.launch();
    let live = gazedeck_core::recording::Recording::new_in(lab.0.join("live"), None, vec![]).unwrap();
    g.orchestrator().session.evidence = Some(std::sync::Arc::new(live));
    let before = snapshot(&lab);
    let e = g.restore_profile_from_recording(dir).await.unwrap_err();
    assert!(e.contains("session is active"), "{e}");
    one_sentence(&e);
    assert_eq!(snapshot(&lab), before);
    g.orchestrator().session.evidence = None;
}

/// Listing and restore classify a taken id by one rule: the exact id wins over a letter-case variant, in any order.
#[test]
fn classify_prefers_the_exact_id() {
    use super::{classify, Taken};
    let (upper, lower) = (study("ABC", "Upper"), study("abc", "Lower"));
    for listed in [[upper.clone(), lower.clone()], [lower, upper.clone()]] {
        assert!(matches!(classify(&listed, "abc"), Some(Taken::Same(p)) if p.id == "abc"));
    }
    assert!(matches!(classify(std::slice::from_ref(&upper), "abc"), Some(Taken::CaseOnly(p)) if p.id == "ABC"));
    assert!(classify(&[], "abc").is_none());
}

/// On NTFS and APFS the fresh load of `abc.json` opens `ABC.json`; the exact id in a copied export still wins, and the listing says the same.
#[tokio::test]
async fn taken_prefers_the_exact_id_across_files() {
    let lab = Lab::new("across");
    lab.save(&study("ABC", "Study A"));
    std::fs::write(lab.profiles().join("copy.json"), serde_json::to_string(&study("abc", "Study B")).unwrap()).unwrap();
    let store = ProfileStore::at(lab.profiles());
    assert!(matches!(super::taken(&store, &store.list(), "abc"), Some(super::Taken::Same(p)) if p.id == "abc"));
    let upper = std::fs::read(lab.profiles().join("ABC.json")).unwrap();
    let dir = record(&lab.sessions(), &study("abc", "Reading"), 1);
    let g = lab.launch();
    let before = snapshot(&lab);
    let e = g.restore_profile_from_recording(dir).await.unwrap_err();
    assert!(e.contains("'Study B'") && e.contains("switch to it"), "{e}");
    let listed = crate::offline::recorded_sessions(&lab.sessions(), &g.profiles()).unwrap();
    assert_eq!(listed[0].profile_restore_refusal.as_deref(), Some(e.as_str()), "the listing and restore give one sentence");
    assert_eq!(snapshot(&lab), before);
    assert_eq!(std::fs::read(lab.profiles().join("ABC.json")).unwrap(), upper, "ABC.json overwritten");
}

/// A file rename leaves the id inside it, which activation resolves: only editing that id restores, and its recordings then list under neither profile.
#[test]
fn case_only_refusal_names_the_id_inside_the_file() {
    let e = super::taken_refusal("Study-A", &super::Taken::CaseOnly(study("study-a", "Reading here")));
    assert!(e.contains("edit the id inside one of the two profile files") && e.contains("list under neither profile"), "{e}");
    assert!(!e.contains("rename"), "{e}");
}

/// A missing manifest: restore says the listing row's sentence, with no host path.
#[tokio::test]
async fn restore_of_a_missing_manifest_says_what_the_listing_says() {
    let lab = Lab::new("refuse-missing");
    let dir = record(&lab.sessions(), &study("study-a", "Reading"), 1);
    std::fs::remove_file(dir.join("manifest.json")).unwrap();
    let e = lab.launch().restore_profile_from_recording(dir.clone()).await.unwrap_err();
    assert!(e.starts_with("This recording's manifest.json cannot be read ("), "{e}");
    assert!(e.ends_with("so its study profile cannot be restored."), "{e}");
    let folder = dir.file_name().unwrap().to_string_lossy().into_owned();
    assert!(!e.contains(&folder) && !e.contains(&*lab.sessions().to_string_lossy()), "host path: {e}");
    let listed = crate::offline::recorded_sessions(&lab.sessions(), &[]).unwrap();
    assert_eq!(listed[0].profile_restore_refusal.as_deref(), Some(e.as_str()));
}
