//! A study's recordings by profile (CLI `--profile`): one rule for export, analyse and the automatic analysis.

use std::path::{Path, PathBuf};

use crate::config::StudyProfile;
use crate::profile_transfer::tests::study;
use crate::GazeDeck;

use super::auto_analysis_tests::{bundle_manifest, fixation_recording, settled};
use super::format_gate_tests::set_version;
use super::StudySelection;

const BUNDLE: StudySelection = StudySelection::Export { bundle: true, include_excluded: false };
const MAPPER: StudySelection = StudySelection::Export { bundle: false, include_excluded: false };

/// A config folder with profiles `a-id` ("Reading") and `b-id` ("Pilot"), `b-id` remembered as the active one.
struct Study {
    config: PathBuf,
    deck: GazeDeck,
    a: StudyProfile,
    b: StudyProfile,
}

impl Study {
    async fn new() -> Self {
        let config = std::env::temp_dir().join(format!("gazedeck-selection-{}", uuid::Uuid::new_v4()));
        let deck = GazeDeck::for_tests_at(config.clone());
        let (a, b) = (study("a-id", "Reading"), study("b-id", "Pilot"));
        for p in [&a, &b] {
            crate::profile_store_at(&config).save(p).unwrap();
        }
        deck.set_active_profile("b-id").await.unwrap();
        settled(&deck).await;
        Self { config, deck, a, b }
    }

    fn save(&self, p: &StudyProfile) {
        crate::profile_store_at(&self.config).save(p).unwrap();
    }

    fn recording(&self, p: &StudyProfile, name: &str) -> PathBuf {
        fixation_recording(&self.deck, p, name, name, false)
    }

    /// Active profile and the remembered one in settings.json are still `b-id`.
    fn assert_choice_unchanged(&self, after: &str) {
        assert_eq!(self.deck.active_profile().map(|p| p.id).as_deref(), Some("b-id"), "active after {after}");
        let settings = crate::config::settings::read_settings_at(&self.config.join("settings.json"), &self.config.join("logs")).unwrap();
        assert_eq!(settings.active_profile_id.as_deref(), Some("b-id"), "remembered after {after}");
    }

    /// Kept a1 and a4, excluded a2, other-format a3 (all `a-id`), b1 of `b-id`.
    async fn four_of_a(&self) -> [PathBuf; 5] {
        let a1 = self.recording(&self.a, "20260101-000001_a1");
        let a2 = self.recording(&self.a, "20260101-000002_a2");
        let a3 = self.recording(&self.a, "20260101-000003_a3");
        let a4 = self.recording(&self.a, "20260101-000004_a4");
        let b1 = self.recording(&self.b, "20260101-000005_b1");
        set_version(&a3, Some("7.0"));
        self.deck.set_profile_excluded("a-id", vec!["20260101-000002_a2".into()]).await.unwrap();
        [a1, a2, a3, a4, b1]
    }

    /// The listing's order of `paths`.
    fn listing_order(&self, paths: &[&PathBuf]) -> Vec<PathBuf> {
        let listed = super::listing::recorded_sessions_without_journals(&self.deck.sessions_dir(), &crate::profile_store_at(&self.config).list()).unwrap();
        listed.iter().map(|r| PathBuf::from(&r.path)).filter(|p| paths.contains(&p)).collect()
    }
}

impl Drop for Study {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.config);
    }
}

fn names(paths: &[PathBuf]) -> Vec<String> {
    let mut v: Vec<String> = paths.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

fn name(p: &Path) -> String {
    p.file_name().unwrap().to_string_lossy().into_owned()
}

/// By id or name: the profile's rows in listing order minus its excluded; bundle keeps other formats, gazeMapper drops them; never another profile's.
#[tokio::test]
async fn export_selection_is_the_profiles_rows_minus_excluded() {
    let s = Study::new().await;
    let [a1, _a2, a3, a4, _b1] = s.four_of_a().await;
    for wanted in ["a-id", "Reading"] {
        let bundle = s.deck.study_recordings(wanted.into(), BUNDLE).await.unwrap();
        assert_eq!(bundle, s.listing_order(&[&a1, &a3, &a4]), "{wanted}");
        let mapper = s.deck.study_recordings(wanted.into(), MAPPER).await.unwrap();
        assert_eq!(mapper, s.listing_order(&[&a1, &a4]), "{wanted}");
    }
    s.assert_choice_unchanged("a selection");
}

/// `include_excluded`: the excluded row is selected for either target, and the bundle lists it `in_bundle`.
#[tokio::test]
async fn export_selection_with_include_excluded_keeps_excluded_rows() {
    let s = Study::new().await;
    let [_a1, a2, ..] = s.four_of_a().await;
    s.deck.start_auto_analysis("a-id");
    settled(&s.deck).await;
    for bundle in [true, false] {
        let got = s.deck.study_recordings("Reading".into(), StudySelection::Export { bundle, include_excluded: true }).await.unwrap();
        assert!(got.contains(&a2), "bundle {bundle}: {:?}", names(&got));
    }
    let paths = s.deck.study_recordings("Reading".into(), StudySelection::Export { bundle: true, include_excluded: true }).await.unwrap();
    let summary = s.deck.export_study_for_gazeplotter(paths, None, true).await.unwrap();
    let m = bundle_manifest(&summary);
    let excluded = m["excluded"].as_array().unwrap();
    assert_eq!(excluded.len(), 1, "{m}");
    assert_eq!((excluded[0]["folder"].as_str(), excluded[0]["in_bundle"].as_bool()), (Some(name(&a2).as_str()), Some(true)), "{m}");
}

/// Analyse = the profile's rows this build reads, excluded ones too; the automatic analysis plans over the same rows, so the excluded one is analysed (current if re-ticked), the other-format one never.
#[tokio::test]
async fn analyse_selection_is_the_auto_analysis_rows() {
    let s = Study::new().await;
    let [a1, a2, a3, a4, _b1] = s.four_of_a().await;
    let got = s.deck.study_recordings("a-id".into(), StudySelection::Analyse).await.unwrap();
    assert_eq!(got, s.listing_order(&[&a1, &a2, &a4]));
    s.deck.start_auto_analysis("a-id");
    settled(&s.deck).await;
    for (dir, analysed) in [(&a1, true), (&a2, true), (&a4, true), (&a3, false)] {
        assert_eq!(dir.join(gazedeck_analysis::FIXATIONS_REPORT).exists(), analysed, "{}", name(dir));
    }
}

/// Unknown, shared-name and empty profiles refuse with sentences naming what was looked for; none activates or remembers a profile.
#[tokio::test]
async fn study_selection_refuses_unknown_shared_or_empty_profile() {
    let s = Study::new().await;
    let dir = s.deck.sessions_dir();
    // No sessions folder yet.
    let none = s.deck.study_recordings("Reading".into(), BUNDLE).await.unwrap_err();
    assert_eq!(none, format!("Profile 'Reading' has no recordings to export in {}.", dir.display()));
    s.assert_choice_unchanged("missing sessions folder");

    let unknown = s.deck.study_recordings("Nope".into(), StudySelection::Analyse).await.unwrap_err();
    assert_eq!(
        unknown,
        "No profile has id or name 'Nope': import the study's profile on this computer (gazedeck profile import <file>, or profile restore <recording>)."
    );
    assert_eq!(s.deck.select_profile_for_run("Nope").await.unwrap_err(), unknown, "record --profile says the same");
    s.assert_choice_unchanged("unknown");

    s.save(&study("t1", "Twin"));
    s.save(&study("t2", "Twin"));
    let shared = s.deck.study_recordings("Twin".into(), BUNDLE).await.unwrap_err();
    assert!(shared.contains("t1") && shared.contains("t2") && shared.contains("'Twin'"), "{shared}");
    s.assert_choice_unchanged("shared name");

    s.recording(&s.b, "20260101-000009_b9");
    let empty = s.deck.study_recordings("Reading".into(), MAPPER).await.unwrap_err();
    assert_eq!(empty, format!("Profile 'Reading' has no recordings to export in {}.", dir.display()));
    s.assert_choice_unchanged("no rows of the profile");

    let excluded = s.recording(&s.a, "20260101-000001_a1");
    s.deck.set_profile_excluded("a-id", vec![name(&excluded)]).await.unwrap();
    let all_excluded = s.deck.study_recordings("Reading".into(), BUNDLE).await.unwrap_err();
    assert_eq!(
        all_excluded,
        format!("Profile 'Reading' has no recordings to export in {}: excluded from the study: 1 of 1 (pass --include-excluded to include them).", dir.display())
    );
    s.assert_choice_unchanged("all excluded");

    set_version(&excluded, Some("7.0"));
    let other = s.deck.study_recordings("Reading".into(), StudySelection::Analyse).await.unwrap_err();
    assert_eq!(other, format!("Profile 'Reading' has no recordings to analyse in {}: in another format this build cannot read: 1 of 1.", dir.display()));
    s.assert_choice_unchanged("all other format");

    assert!(s.deck.study_recordings("a-id".into(), StudySelection::Export { bundle: true, include_excluded: true }).await.is_ok());
    s.assert_choice_unchanged("a selection");
}
