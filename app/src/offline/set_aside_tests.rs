//! Recordings recomputed under this build's rules: what the run state keeps of their set-aside.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::test_recording::record;
use crate::profile_transfer::tests::study;
use crate::GazeDeck;

fn lab() -> (PathBuf, GazeDeck) {
    let config = std::env::temp_dir().join(format!("gazedeck-set-aside-{}", uuid::Uuid::new_v4()));
    crate::profile_store_at(&config).save(&study("A", "A")).unwrap();
    let deck = GazeDeck::for_tests_at(config.clone());
    (config, deck)
}

fn recording(deck: &GazeDeck) -> PathBuf {
    let p = crate::profile_store_at(&deck.config_dir).load("A").unwrap();
    record(&deck.sessions_dir(), &p, 1)
}

/// As if an older build (rules revision 0) wrote the fixations.
fn set_revision_older(dir: &Path) {
    set_revision(dir, 0);
}

/// As if a build of rules `revision` wrote the fixations; the trio's bytes after.
fn set_revision(dir: &Path, revision: u32) -> Vec<Vec<u8>> {
    let path = dir.join(gazedeck_analysis::FIXATIONS_REPORT);
    let mut json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    json["analysis_revision"] = revision.into();
    std::fs::write(&path, json.to_string()).unwrap();
    trio(dir, None)
}

/// Bytes of `fixations.csv`, `fixation_samples.csv`, `fixations.report.json`, or of their `rev<N>` names.
fn trio(dir: &Path, revision: Option<u32>) -> Vec<Vec<u8>> {
    let rev = revision.map_or(String::new(), |r| format!(".rev{r}"));
    ["fixations{}.csv", "fixation_samples{}.csv", "fixations{}.report.json"]
        .iter()
        .map(|f| std::fs::read(dir.join(f.replace("{}", &rev))).unwrap_or_else(|e| panic!("{f} {rev}: {e}")))
        .collect()
}

/// `(path, revision)` of every set-aside entry, sorted: a run computes in listing order.
fn set_aside(deck: &GazeDeck) -> Vec<(String, u32)> {
    let mut v: Vec<_> = deck.analysis_run().set_aside.into_iter().map(|s| (s.path, s.revision)).collect();
    v.sort();
    v
}

fn sorted<const N: usize>(mut v: [(String, u32); N]) -> [(String, u32); N] {
    v.sort();
    v
}

fn entry(dir: &Path, revision: u32) -> (String, u32) {
    (dir.display().to_string(), revision)
}

async fn run_a(deck: &GazeDeck) {
    deck.start_auto_analysis("A");
    tokio::time::timeout(Duration::from_secs(60), deck.analysis_settled()).await.expect("the run settles");
}

/// A later run finds the set-aside recordings current: the line stays. A superseded run's set-aside shows too.
#[tokio::test]
async fn set_aside_survives_a_later_run_of_the_same_profile() {
    let (config, deck) = lab();
    let dirs = [recording(&deck), recording(&deck), recording(&deck)];
    run_a(&deck).await;
    set_revision_older(&dirs[0]);
    run_a(&deck).await;
    assert_eq!(set_aside(&deck), [entry(&dirs[0], 0)]);
    run_a(&deck).await;
    assert_eq!(set_aside(&deck), [entry(&dirs[0], 0)], "nothing stale: kept");
    // Superseded mid-run: the recording in flight is set aside, the next run finds it current.
    set_revision_older(&dirs[1]);
    set_revision_older(&dirs[2]);
    deck.start_auto_analysis("A");
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while deck.analysis_run().computing.is_none() && std::time::Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    run_a(&deck).await;
    assert_eq!(set_aside(&deck), sorted([entry(&dirs[0], 0), entry(&dirs[1], 0), entry(&dirs[2], 0)]));
    assert!(dirs.iter().all(|d| d.join("fixations.rev0.csv").is_file()));
    // Set aside again: its entry replaced, not added; also when named with a trailing separator.
    // A newer build's report reads current to the run: computed explicitly.
    set_revision(&dirs[0], 99);
    deck.compute_session_fixations(dirs[0].clone()).await.unwrap();
    assert_eq!(set_aside(&deck), sorted([entry(&dirs[0], 99), entry(&dirs[1], 0), entry(&dirs[2], 0)]));
    set_revision_older(&dirs[0]);
    let slashed = PathBuf::from(format!("{}{}", dirs[0].display(), std::path::MAIN_SEPARATOR));
    deck.compute_session_fixations(slashed).await.unwrap();
    assert_eq!(set_aside(&deck), sorted([entry(&dirs[0], 0), entry(&dirs[1], 0), entry(&dirs[2], 0)]));
    deck.stop_broadcaster();
    std::fs::remove_dir_all(&config).ok();
}

/// Compute on a rules-stale recording: the app keeps the set-aside in the run state, no client decides it.
#[tokio::test]
async fn explicit_compute_reports_the_set_aside() {
    let (config, deck) = lab();
    let dir = recording(&deck);
    run_a(&deck).await;
    set_revision_older(&dir);
    let summary = deck.compute_session_fixations(dir.clone()).await.unwrap();
    assert_eq!(summary.set_aside_revision, Some(0));
    assert_eq!(set_aside(&deck), [entry(&dir, 0)]);
    deck.stop_broadcaster();
    std::fs::remove_dir_all(&config).ok();
}

/// Compute on a rules-stale recording of profile B while the run state is A's: A's line counts none of it.
#[tokio::test]
async fn explicit_compute_of_another_profile_leaves_the_set_aside_line_alone() {
    let (config, deck) = lab();
    crate::profile_store_at(&config).save(&study("B", "B")).unwrap();
    let p = crate::profile_store_at(&config).load("B").unwrap();
    let dir = record(&deck.sessions_dir(), &p, 1);
    run_a(&deck).await;
    deck.compute_session_fixations(dir.clone()).await.unwrap();
    set_revision_older(&dir);
    let summary = deck.compute_session_fixations(dir.clone()).await.unwrap();
    assert_eq!(summary.set_aside_revision, Some(0));
    assert!(deck.analysis_run().set_aside.is_empty(), "{:?}", deck.analysis_run().set_aside);
    deck.stop_broadcaster();
    std::fs::remove_dir_all(&config).ok();
}

/// Output renames done, old report still at its main name: the next compute names the set-aside.
#[tokio::test]
async fn a_cut_short_set_aside_is_reported_by_the_next_compute() {
    let (config, deck) = lab();
    let dir = recording(&deck);
    run_a(&deck).await;
    set_revision_older(&dir);
    for (from, to) in [("fixations.csv", "fixations.rev0.csv"), ("fixation_samples.csv", "fixation_samples.rev0.csv")] {
        std::fs::rename(dir.join(from), dir.join(to)).unwrap();
    }
    let summary = deck.compute_session_fixations(dir.clone()).await.unwrap();
    assert_eq!(summary.set_aside_revision, Some(0));
    assert_eq!(set_aside(&deck), [entry(&dir, 0)]);
    deck.stop_broadcaster();
    std::fs::remove_dir_all(&config).ok();
}

/// Same rules, report removed and the run stopped (csv open in Excel, app closed): the older set-aside is not named again.
#[tokio::test]
async fn a_failed_same_rules_rerun_reports_no_set_aside() {
    let (config, deck) = lab();
    let dir = recording(&deck);
    run_a(&deck).await;
    set_revision_older(&dir);
    assert_eq!(deck.compute_session_fixations(dir.clone()).await.unwrap().set_aside_revision, Some(0));
    std::fs::remove_file(dir.join(gazedeck_analysis::FIXATIONS_REPORT)).unwrap();
    let summary = deck.compute_session_fixations(dir.clone()).await.unwrap();
    assert_eq!(summary.set_aside_revision, None);
    assert_eq!(set_aside(&deck), [entry(&dir, 0)], "no second line");
    deck.stop_broadcaster();
    std::fs::remove_dir_all(&config).ok();
}

/// Higher revision, run stopped after the new csv + samples writes (report already aside): no status, left out of the study bundle, restored by the next compute.
#[tokio::test]
async fn a_higher_revision_set_aside_stopped_after_the_writes_is_left_out() {
    let (config, deck) = lab();
    let dir = recording(&deck);
    let kept = recording(&deck);
    run_a(&deck).await;
    let earlier = set_revision(&dir, 99);
    for (from, to) in [
        ("fixations.csv", "fixations.rev99.csv"),
        ("fixation_samples.csv", "fixation_samples.rev99.csv"),
        ("fixations.report.json", "fixations.rev99.report.json"),
    ] {
        std::fs::rename(dir.join(from), dir.join(to)).unwrap();
    }
    std::fs::write(dir.join("fixations.csv"), b"partial").unwrap();
    std::fs::write(dir.join("fixation_samples.csv"), b"partial").unwrap();
    assert!(super::fixations::read_fixations_status(&dir, None).unwrap().is_none_or(|s| !s.current));
    let bundle = deck.export_study_for_gazeplotter(vec![dir.clone(), kept.clone()], Some("study".into()), false).await.unwrap();
    assert_eq!((bundle.recordings, bundle.left_out.len()), (1, 1), "{bundle:?}");
    let summary = deck.compute_session_fixations(dir.clone()).await.unwrap();
    assert_eq!(summary.set_aside_revision, Some(99));
    assert!(trio(&dir, Some(99)) == earlier, "rev99 trio holds the earlier bytes");
    deck.stop_broadcaster();
    std::fs::remove_dir_all(&config).ok();
}

/// A rules change stopped before its report write (here the report's set-aside name blocked), lower or higher revision: never current, left out of the study bundle, restored by the next compute.
#[tokio::test]
async fn a_cut_short_set_aside_never_reads_current() {
    let (config, deck) = lab();
    let dir = recording(&deck);
    let kept = recording(&deck);
    run_a(&deck).await;
    for revision in [0, 99] {
        let earlier = set_revision(&dir, revision);
        let block = dir.join(format!("fixations.rev{revision}.report.json"));
        std::fs::create_dir_all(block.join("x")).unwrap();
        deck.compute_session_fixations(dir.clone()).await.expect_err("a blocked report rename stops the run");
        let status = super::fixations::read_fixations_status(&dir, None).unwrap().expect("a report");
        assert!(!status.current, "rev{revision}: {status:?}");
        let bundle = deck.export_study_for_gazeplotter(vec![dir.clone(), kept.clone()], Some("study".into()), false).await.unwrap();
        assert_eq!((bundle.recordings, bundle.left_out.len()), (1, 1), "rev{revision}: {bundle:?}");
        assert!(bundle.left_out[0].reason.contains("outdated"), "rev{revision}: {}", bundle.left_out[0].reason);
        std::fs::remove_dir_all(&block).unwrap();
        let summary = deck.compute_session_fixations(dir.clone()).await.unwrap();
        assert_eq!(summary.set_aside_revision, Some(revision));
        assert!(trio(&dir, Some(revision)) == earlier, "rev{revision} trio holds the earlier bytes");
        assert!(super::fixations::read_fixations_status(&dir, None).unwrap().expect("a report").current, "rev{revision}");
    }
    deck.stop_broadcaster();
    std::fs::remove_dir_all(&config).ok();
}
