//! The automatic analysis policy: what it computes, when it waits, what it keeps.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use gazedeck_analysis::fixations::OfflineFixationConfig;
use crate::config::StudyProfile;

use super::auto_analysis::{FOREIGN_POLL, GROWING, PANIC_ON};
use super::test_recording::{growing_folder, record, APPEND};
use super::*;
use crate::profile_transfer::tests::study;
use crate::GazeDeck;

type Runs = std::sync::Arc<parking_lot::Mutex<Vec<AnalysisRun>>>;

pub(super) struct Lab {
    config: PathBuf,
}

impl Lab {
    pub(super) fn new() -> Self {
        let config = std::env::temp_dir().join(format!("gazedeck-auto-{}", uuid::Uuid::new_v4()));
        Self { config }
    }

    pub(super) fn deck(&self) -> GazeDeck {
        GazeDeck::for_tests_at(self.config.clone())
    }

    /// A deck whose every published run is kept, in order.
    fn watched_deck(&self) -> (GazeDeck, Runs) {
        let seen: Runs = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
        let sink = seen.clone();
        let deck = GazeDeck::for_tests_with(
            crate::Orchestrator::at(self.config.clone(), self.config.join("logs")),
            std::sync::Arc::new(move |e| {
                if let crate::AppEvent::AnalysisRun(run) = e {
                    sink.lock().push(run);
                }
            }),
        );
        (deck, seen)
    }

    pub(super) fn profile(&self, id: &str) -> StudyProfile {
        let p = study(id, id);
        crate::profile_store_at(&self.config).save(&p).unwrap();
        p
    }

    fn recording(&self, deck: &GazeDeck, p: &StudyProfile) -> PathBuf {
        record(&deck.sessions_dir(), p, 1)
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.config);
    }
}

fn current(dir: &Path, config: &OfflineFixationConfig) -> bool {
    matches!(read_fixations_status(dir, Some(config)), Ok(Some(s)) if s.current)
        && matches!(gazedeck_analysis::delivery::DeliveryReport::read(dir), Ok(Some(_)))
}

fn has_report(dir: &Path) -> bool {
    dir.join(gazedeck_analysis::FIXATIONS_REPORT).exists()
}

pub(super) async fn settled(deck: &GazeDeck) {
    tokio::time::timeout(Duration::from_secs(60), deck.analysis_settled()).await.expect("the run settles");
}

/// A directory where delivery.csv goes: the atomic replace fails, the recording fails on its own row.
fn break_delivery(dir: &Path) {
    std::fs::create_dir(dir.join(gazedeck_analysis::delivery::DELIVERY_CSV)).unwrap();
}

#[tokio::test]
async fn auto_analysis_computes_stale_recordings_of_the_profile() {
    let lab = Lab::new();
    let deck = lab.deck();
    let (a, b) = (lab.profile("A"), lab.profile("B"));
    let (a1, a2, b1) = (lab.recording(&deck, &a), lab.recording(&deck, &a), lab.recording(&deck, &b));
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let reference = OfflineFixationConfig::default();
    assert!(current(&a1, &reference) && current(&a2, &reference));
    assert!(!has_report(&b1), "another profile is untouched");
    let run = deck.analysis_run();
    assert_eq!((run.profile_id.as_str(), run.total, run.done, run.finished), ("A", 2, 2, true));
}

#[tokio::test]
async fn auto_analysis_skips_current_recordings() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let a1 = lab.recording(&deck, &a);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let report = a1.join(gazedeck_analysis::FIXATIONS_REPORT);
    let before = std::fs::metadata(&report).unwrap().modified().unwrap();
    deck.start_auto_analysis("A");
    settled(&deck).await;
    assert!(deck.analysis_rows_so_far().is_empty(), "nothing was stale");
    assert_eq!(std::fs::metadata(&report).unwrap().modified().unwrap(), before);
}

#[tokio::test]
async fn profile_switch_starts_auto_analysis() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let a1 = lab.recording(&deck, &a);
    deck.set_active_profile("A").await.unwrap();
    settled(&deck).await;
    assert!(current(&a1, &OfflineFixationConfig::default()));
    deck.stop_broadcaster();
}

#[tokio::test]
async fn session_end_starts_auto_analysis() {
    let base = std::env::temp_dir().join(format!("gazedeck-auto-end-{}", uuid::Uuid::new_v4()));
    let deck = crate::session::tests::gazedeck_with_a_streaming_device(&base, 7);
    deck.start_recording(None).await.expect("recording starts");
    deck.end_session().await.expect("closes");
    settled(&deck).await;
    let active = deck.active_profile().unwrap().id;
    assert_eq!(deck.analysis_run().profile_id, active, "the close path triggered the run");
    deck.stop_broadcaster();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn auto_analysis_waits_for_session_end() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let a1 = lab.recording(&deck, &a);
    crate::session::tests::add_device(&deck, 7, crate::session::tests::ready_state());
    deck.start_auto_analysis("A");
    settled(&deck).await;
    assert!(!has_report(&a1), "no analysis during a session");
    for id in deck.active_device_ids() {
        deck.deactivate_device(id);
    }
    deck.start_auto_analysis("A");
    settled(&deck).await;
    assert!(current(&a1, &OfflineFixationConfig::default()), "the rest runs after Stop");
}

#[tokio::test]
async fn auto_analysis_early_return_publishes_final_state() {
    let lab = Lab::new();
    let a = lab.profile("A");
    let seen = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let sink = seen.clone();
    let deck = GazeDeck::for_tests_with(
        crate::Orchestrator::at(lab.config.clone(), lab.config.join("logs")),
        std::sync::Arc::new(move |e| {
            if let crate::AppEvent::AnalysisRun(run) = e {
                sink.lock().push(run);
            }
        }),
    );
    lab.recording(&deck, &a);
    crate::session::tests::add_device(&deck, 7, crate::session::tests::ready_state());
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let last = seen.lock().last().cloned().expect("a final state was published");
    assert!(last.computing.is_none() && last.finished);
    assert!(deck.analysis_run().computing.is_none());
}

/// Two polls and a margin: the run has compared the folder's writes at least twice.
const TWO_POLLS: Duration = Duration::from_millis(2 * FOREIGN_POLL.as_millis() as u64 + 200);
// A pause of two polls must end before the folder ages out (one append missed at its start), with slack for a loaded scheduler.
const _: () = assert!(TWO_POLLS.as_millis() + APPEND.as_millis() + 400 < GROWING.as_millis());

async fn waiting_for(deck: &GazeDeck) -> String {
    tokio::time::timeout(Duration::from_secs(5), deck.analysis_waiting_for()).await.expect("the run names the recording it waits for")
}

#[tokio::test]
async fn auto_analysis_waits_for_growing_unclosed_recording() {
    let lab = Lab::new();
    let (deck, seen) = lab.watched_deck();
    let a = lab.profile("A");
    let a1 = lab.recording(&deck, &a);
    let (growing, pause) = growing_folder(&deck.sessions_dir(), "20260101-000000_live");
    deck.start_auto_analysis("A");
    assert_eq!(waiting_for(&deck).await, growing.display().to_string());
    // Two more polls while it keeps growing: still one event naming it.
    tokio::time::sleep(TWO_POLLS).await;
    assert!(!has_report(&a1) && !deck.analysis_run().finished, "waits while the other recording grows");
    // Two polls with no new write (a stalled stream, a coarse mtime): the shown wait stays, no flap.
    pause.store(true, Ordering::Relaxed);
    tokio::time::sleep(TWO_POLLS).await;
    pause.store(false, Ordering::Relaxed);
    assert!(deck.analysis_run().waiting_for.is_some(), "a poll without growth keeps the shown wait");
    let named = seen.lock().iter().filter(|r| r.waiting_for.is_some()).count();
    assert_eq!(named, 1, "one event per change, not per poll");
    std::fs::write(growing.join(gazedeck_core::recording_format::FOOTER_FILE), b"{}").unwrap();
    settled(&deck).await;
    assert!(current(&a1, &OfflineFixationConfig::default()));
    let run = deck.analysis_run();
    assert!(run.waiting_for.is_none() && run.finished, "{run:?}");
}

/// A superseded run's wait never shows in the next run: the generation and its reset are one change.
#[tokio::test]
async fn auto_analysis_supersede_clears_waiting_for() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let a1 = lab.recording(&deck, &a);
    let (growing, _) = growing_folder(&deck.sessions_dir(), "20260101-000000_live");
    deck.start_auto_analysis("A");
    waiting_for(&deck).await;
    std::fs::remove_dir_all(&growing).unwrap();
    deck.start_auto_analysis("A");
    assert!(deck.analysis_run().waiting_for.is_none());
    tokio::select! {
        biased;
        () = settled(&deck) => {}
        folder = deck.analysis_waiting_for() => panic!("the new run reports the old wait on {folder}"),
    }
    assert!(current(&a1, &OfflineFixationConfig::default()));
}

/// A killed recorder's folder: written once, never again. Not a recording in progress: never named, analysed once it ages out.
#[tokio::test]
async fn auto_analysis_dead_unclosed_folder_never_waits() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let a1 = lab.recording(&deck, &a);
    let stream = deck.sessions_dir().join("20260101-000000_killed").join("devices").join("neon");
    std::fs::create_dir_all(&stream).unwrap();
    std::fs::write(stream.join("gazes.part"), b"x").unwrap();
    deck.start_auto_analysis("A");
    tokio::select! {
        biased;
        () = settled(&deck) => {}
        folder = deck.analysis_waiting_for() => panic!("a dead folder named as in progress: {folder}"),
    }
    assert!(current(&a1, &OfflineFixationConfig::default()));
}

/// This process's own folder whose footer write failed is fresh and unclosed, yet nobody writes it: no wait.
#[tokio::test]
async fn record_end_failed_close_never_waits_on_own_folder() {
    let lab = Lab::new();
    let (deck, seen) = lab.watched_deck();
    let a = lab.profile("A");
    let a1 = lab.recording(&deck, &a);
    let (own, _) = growing_folder(&deck.sessions_dir(), "20260101-000000_own");
    deck.orchestrator().session.last_closed = Some(crate::status::LastClosed { dir: own.display().to_string(), problems: vec!["footer.json not written".into()] });
    deck.start_auto_analysis("A");
    tokio::time::timeout(Duration::from_secs(3), deck.analysis_settled()).await.expect("no wait on the own folder");
    assert!(current(&a1, &OfflineFixationConfig::default()));
    assert!(seen.lock().iter().all(|r| r.waiting_for.is_none()), "{:?}", seen.lock());
}

#[tokio::test]
async fn auto_analysis_failure_stays_on_its_recording() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let (bad, good) = (lab.recording(&deck, &a), lab.recording(&deck, &a));
    break_delivery(&bad);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let run = deck.analysis_run();
    assert_eq!(run.failures.len(), 1, "{run:?}");
    assert_eq!(run.failures[0].path, bad.display().to_string());
    assert!(!run.failures[0].error.is_empty());
    assert!(current(&good, &OfflineFixationConfig::default()), "the run continued");
}

#[tokio::test]
async fn auto_analysis_panic_is_row_failure() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let (bad, good) = (lab.recording(&deck, &a), lab.recording(&deck, &a));
    PANIC_ON.lock().push(bad.clone());
    deck.start_auto_analysis("A");
    settled(&deck).await;
    PANIC_ON.lock().retain(|p| p != &bad);
    let run = deck.analysis_run();
    assert!(run.failures.iter().any(|f| f.path == bad.display().to_string() && f.error.contains("panicked")), "{run:?}");
    assert!(run.computing.is_none() && run.finished);
    assert!(current(&good, &OfflineFixationConfig::default()));
}

#[tokio::test]
async fn auto_analysis_skips_known_failure_until_inputs_change() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let bad = lab.recording(&deck, &a);
    break_delivery(&bad);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    assert_eq!(deck.analysis_rows_so_far().len(), 1);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    assert!(deck.analysis_rows_so_far().is_empty(), "a known failure is not recomputed");
    assert_eq!(deck.analysis_run().failures.len(), 1, "and still shows");
    let mut config = OfflineFixationConfig::default();
    config.i2mc.min_dur_ms += 20.0;
    deck.set_profile_fixations("A", config).await.unwrap();
    settled(&deck).await;
    assert_eq!(deck.analysis_rows_so_far().len(), 1, "changed thresholds try it again");
}

/// After a threshold save the old failure is never published while the retry runs; only its new outcome is.
#[tokio::test]
async fn auto_analysis_retry_hides_old_failure() {
    let lab = Lab::new();
    let (deck, seen) = lab.watched_deck();
    let a = lab.profile("A");
    let bad = lab.recording(&deck, &a);
    break_delivery(&bad);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    assert_eq!(deck.analysis_run().failures.len(), 1);
    seen.lock().clear();
    let mut config = OfflineFixationConfig::default();
    config.i2mc.min_dur_ms += 20.0;
    deck.set_profile_fixations("A", config).await.unwrap();
    settled(&deck).await;
    let runs = seen.lock().clone();
    let path = bad.display().to_string();
    let first = runs.iter().position(|r| r.failures.iter().any(|f| f.path == path)).expect("it fails again under the new thresholds");
    assert_eq!(runs[first].computing.as_deref(), Some(path.as_str()), "first listed by its recompute, not before: {runs:?}");
    assert!(runs.last().unwrap().finished, "the run's final state lands last: {runs:?}");
}

/// A trigger queued behind a run in flight shows the failure under unchanged thresholds on every event, start through finished.
#[tokio::test]
async fn auto_analysis_queued_trigger_keeps_unchanged_failure() {
    let lab = Lab::new();
    let (deck, seen) = lab.watched_deck();
    let a = lab.profile("A");
    let bad = lab.recording(&deck, &a);
    break_delivery(&bad);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    // The next run holds the one-writer lock, waiting on another process's recording, with a stale recording queued.
    lab.recording(&deck, &a);
    let (growing, _) = growing_folder(&deck.sessions_dir(), "20260101-000000_live");
    deck.start_auto_analysis("A");
    waiting_for(&deck).await;
    seen.lock().clear();
    deck.start_auto_analysis("A");
    tokio::time::sleep(FOREIGN_POLL).await;
    std::fs::write(growing.join(gazedeck_core::recording_format::FOOTER_FILE), b"{}").unwrap();
    settled(&deck).await;
    let runs = seen.lock().clone();
    let path = bad.display().to_string();
    assert!(runs.len() >= 2 && runs.last().unwrap().finished, "{runs:?}");
    for r in &runs {
        assert!(r.failures.iter().any(|f| f.path == path), "an event of the new run hides the unchanged failure: {r:?}");
    }
}

/// The GUI reads the run on reload with nothing subscribed: a change is kept without receivers.
#[tokio::test]
async fn analysis_run_reflects_publish_without_subscribers() {
    let lab = Lab::new();
    let deck = lab.deck();
    lab.profile("A");
    deck.start_auto_analysis("A");
    let run = deck.analysis_run();
    assert_eq!(run.profile_id, "A");
    settled(&deck).await;
    assert!(deck.analysis_run().finished);
}

#[tokio::test]
async fn auto_analysis_superseded_by_profile_switch() {
    let lab = Lab::new();
    let deck = lab.deck();
    let (a, b) = (lab.profile("A"), lab.profile("B"));
    let a_all: Vec<PathBuf> = (0..3).map(|_| lab.recording(&deck, &a)).collect();
    let b1 = lab.recording(&deck, &b);
    let b_bad = lab.recording(&deck, &b);
    break_delivery(&b_bad);
    deck.start_auto_analysis("B");
    settled(&deck).await;
    deck.start_auto_analysis("A");
    // Past the first recording's start: the switch waits for it, none after it runs.
    // Checked every scheduler turn, not every 5 ms: on a RAM disk (Linux /tmp) a
    // recording is analysed inside 5 ms, all three finished between two looks.
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while deck.analysis_run().computing.is_none() && std::time::Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    assert!(deck.analysis_run().computing.is_some(), "the run never started a recording");
    deck.start_auto_analysis("B");
    settled(&deck).await;
    assert!(current(&b1, &OfflineFixationConfig::default()));
    assert_eq!(deck.analysis_run().profile_id, "B");
    let done = a_all.iter().filter(|d| has_report(d)).count();
    assert!(done <= 1, "only the recording in flight finished: {done}");
    // A's step in flight writes nothing into B's state.
    let run = deck.analysis_run();
    assert!(run.failures.iter().any(|f| f.path == b_bad.display().to_string()), "B's known failure shows: {run:?}");
    assert!(run.done <= run.total, "{run:?}");
    assert!(deck.analysis_rows_so_far().iter().all(|r| !a_all.contains(&r.path)), "rows name B's recordings only");
}

#[tokio::test]
async fn analysis_killed_run_leaves_no_current_report() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let a1 = lab.recording(&deck, &a);
    let reference = OfflineFixationConfig::default();
    deck.start_auto_analysis("A");
    settled(&deck).await;
    assert!(current(&a1, &reference), "a current report the next run must not outlive");
    // The csv cannot be replaced: a directory stands where it goes.
    let csv = a1.join(gazedeck_analysis::FIXATIONS_CSV);
    std::fs::remove_file(&csv).unwrap();
    std::fs::create_dir(&csv).unwrap();
    let mut changed = reference.clone();
    changed.i2mc.min_dur_ms += 20.0;
    deck.set_profile_fixations("A", changed).await.unwrap();
    settled(&deck).await;
    // A kept report would read current again once thresholds go back, beside a csv it never described.
    assert!(matches!(read_fixations_status(&a1, Some(&reference)), Ok(None)), "no report next to a failed csv");
    std::fs::remove_dir(&csv).unwrap();
    // Other thresholds than the known failure's: the next run recomputes it whole.
    deck.set_profile_fixations("A", reference.clone()).await.unwrap();
    settled(&deck).await;
    assert!(current(&a1, &reference));
    let rows = deck.analysis_rows_so_far();
    let Some(Ok(summary)) = rows.iter().find(|r| r.path == a1).and_then(|r| r.fixations.clone()) else {
        panic!("recomputed: {rows:?}")
    };
    let data_rows = std::fs::read_to_string(&csv).unwrap().lines().skip(1).filter(|l| !l.is_empty()).count();
    assert_eq!(summary.n_rows, data_rows, "the report counts the csv beside it");
}

#[tokio::test]
async fn analysis_killed_delivery_run_leaves_no_current_report() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let a1 = lab.recording(&deck, &a);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    assert!(matches!(gazedeck_analysis::delivery::DeliveryReport::read(&a1), Ok(Some(_))));
    let csv = a1.join(gazedeck_analysis::delivery::DELIVERY_CSV);
    std::fs::remove_file(&csv).unwrap();
    std::fs::create_dir(&csv).unwrap();
    assert!(super::delivery::compute_delivery(a1.clone()).await.is_err());
    assert!(
        matches!(gazedeck_analysis::delivery::DeliveryReport::read(&a1), Ok(None)),
        "no delivery report next to a failed csv"
    );
}

/// A current report whose `fixation_samples.csv` is gone (deleted, skipped by a copy) reads outdated by its files, and auto-analysis restores the file.
#[tokio::test]
async fn a_missing_samples_file_reads_not_current() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let a1 = lab.recording(&deck, &a);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let reference = OfflineFixationConfig::default();
    assert!(current(&a1, &reference));
    let samples = a1.join(gazedeck_analysis::FIXATION_SAMPLES_CSV);
    std::fs::remove_file(&samples).unwrap();
    let status = read_fixations_status(&a1, Some(&reference)).unwrap().expect("report reads");
    assert!(!status.current);
    assert_eq!(status.outdated_causes, [OutdatedCause::Files]);
    assert!(status.rules_match_current && status.config_matches_current, "only the file is missing");
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let text = std::fs::read_to_string(&samples).expect("auto-analysis restored the file");
    assert_eq!(text.lines().next(), Some("participant,fixation_id,device_ts,surface,x_mm,y_mm"));
    assert!(current(&a1, &reference));
    deck.stop_broadcaster();
}

/// A recording of a profile that is not saved here: it lists under the profile's id once adopted.
fn unsaved_recording(deck: &GazeDeck, id: &str) -> (StudyProfile, PathBuf) {
    let p = study(id, id);
    let dir = record(&deck.sessions_dir(), &p, 1);
    (p, dir)
}

fn assert_run(deck: &GazeDeck, id: &str, n: usize) {
    let run = deck.analysis_run();
    assert_eq!((run.profile_id.as_str(), run.total, run.done, run.finished), (id, n, n, true), "{run:?}");
}

#[tokio::test]
async fn profile_import_starts_auto_analysis() {
    let lab = Lab::new();
    let deck = lab.deck();
    let (p, a1) = unsaved_recording(&deck, "A");
    let choice = deck.import_profile(&serde_json::to_string(&p).unwrap()).await.expect("imports");
    assert_eq!(choice.profile.id, "A", "the id is kept, not re-stamped");
    settled(&deck).await;
    assert!(current(&a1, &OfflineFixationConfig::default()));
    assert_run(&deck, "A", 1);
    deck.stop_broadcaster();
}

#[tokio::test]
async fn profile_restore_starts_auto_analysis() {
    let lab = Lab::new();
    let deck = lab.deck();
    let (_, a1) = unsaved_recording(&deck, "A");
    let choice = deck.restore_profile_from_recording(a1.clone()).await.expect("the helper recording is restorable");
    settled(&deck).await;
    assert!(current(&a1, &OfflineFixationConfig::default()));
    assert_run(&deck, &choice.profile.id, 1);
    deck.stop_broadcaster();
}

#[tokio::test]
async fn profile_create_starts_auto_analysis() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    lab.recording(&deck, &a);
    deck.set_active_profile("A").await.unwrap();
    settled(&deck).await;
    let choice = deck.create_profile(study("x", "New")).await.expect("creates");
    settled(&deck).await;
    assert_ne!(choice.profile.id, "A");
    assert_run(&deck, &choice.profile.id, 0);
    deck.stop_broadcaster();
}

#[tokio::test]
async fn run_restore_and_refused_restore_start_no_analysis() {
    let lab = Lab::new();
    let deck = lab.deck();
    let (_, a1) = unsaved_recording(&deck, "A");
    let before = format!("{:?}", deck.analysis_run());
    deck.restore_profile_for_run(a1.clone()).await.expect("the helper recording is restorable");
    settled(&deck).await;
    assert_eq!(format!("{:?}", deck.analysis_run()), before);
    assert!(deck.analysis_run().profile_id.is_empty());
    assert!(deck.analysis_rows_so_far().is_empty() && !has_report(&a1));
    let refusal = deck.restore_profile_from_recording(a1.clone()).await.expect_err("the id is taken now");
    assert!(refusal.contains("already has this recording's id"), "{refusal}");
    settled(&deck).await;
    assert_eq!(format!("{:?}", deck.analysis_run()), before);
    assert!(deck.analysis_run().profile_id.is_empty());
    assert!(deck.analysis_rows_so_far().is_empty() && !has_report(&a1));
    deck.stop_broadcaster();
}

/// The plan's listing opens no journal: with every report current, a journal that never finishes opening still settles an empty run.
#[cfg(unix)]
#[tokio::test]
async fn auto_analysis_plan_reads_no_journal() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let a1 = lab.recording(&deck, &a);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    assert!(current(&a1, &OfflineFixationConfig::default()));
    let _journal = super::listed_device_tests::fifo_journal(&a1);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let run = deck.analysis_run();
    assert_eq!((run.profile_id.as_str(), run.total, run.finished), ("A", 0, true));
}

/// A report a newer GazeDeck wrote: the run fails for it naming a newer GazeDeck, the report stays, and it is not retried under the same thresholds.
#[tokio::test]
async fn auto_analysis_keeps_a_newer_schema_report_and_reports_why() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let a1 = lab.recording(&deck, &a);
    let report = a1.join(gazedeck_analysis::FIXATIONS_REPORT);
    let newer = br#"{"schema_version": 99, "renamed_key": true}"#;
    std::fs::write(&report, newer).unwrap();
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let run = deck.analysis_run();
    let failure = run
        .failures
        .iter()
        .find(|f| f.path == a1.display().to_string() && f.kind == "fixations")
        .unwrap_or_else(|| panic!("the newer report fails its run: {run:?}"));
    assert!(failure.error.contains("written by a newer GazeDeck"), "{}", failure.error);
    assert_eq!(std::fs::read(&report).unwrap(), newer);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    assert!(deck.analysis_rows_so_far().is_empty(), "not retried under the same thresholds");
    assert_eq!(std::fs::read(&report).unwrap(), newer);
}

/// A truncated report is not a newer one: recomputed, then current.
#[tokio::test]
async fn auto_analysis_recomputes_a_truncated_report() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let a1 = lab.recording(&deck, &a);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let report = a1.join(gazedeck_analysis::FIXATIONS_REPORT);
    let bytes = std::fs::read(&report).unwrap();
    std::fs::write(&report, &bytes[..bytes.len() / 2]).unwrap();
    assert!(!current(&a1, &OfflineFixationConfig::default()));
    deck.start_auto_analysis("A");
    settled(&deck).await;
    assert!(current(&a1, &OfflineFixationConfig::default()), "recomputed");
    assert!(deck.analysis_run().failures.is_empty());
}

/// A start in flight counts as a session: a run gives up, the next trigger after the start is gone finishes the rest.
#[tokio::test]
async fn auto_analysis_yields_to_a_session_start() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let a1 = lab.recording(&deck, &a);
    deck.orchestrator().session.starting = Some(1);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    assert!(!has_report(&a1), "no analysis while a start is in flight");
    deck.orchestrator().session.starting = None;
    deck.start_auto_analysis("A");
    settled(&deck).await;
    assert!(current(&a1, &OfflineFixationConfig::default()), "the next trigger analyses what is left");
}

/// Every file under `dir` last written an hour ago: no longer growing.
pub(super) fn age(dir: &Path) {
    let old = std::time::SystemTime::now() - Duration::from_secs(3600);
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.file_type().unwrap().is_dir() {
            age(&e.path());
        } else {
            std::fs::File::options().write(true).open(e.path()).unwrap().set_modified(old).unwrap();
        }
    }
}

/// Cut `path` to about 2/3 of its bytes, mid zstd frame, as a killed writer leaves it. Rewritten first as the writer flushes, several frames (a lone row twice), so whole frames precede the cut.
fn cut(path: &Path) {
    let text = String::from_utf8(zstd::decode_all(std::fs::File::open(path).unwrap()).unwrap()).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    if lines.len() == 1 {
        lines.push(lines[0]);
    }
    let mut framed = Vec::new();
    for chunk in lines.chunks(lines.len().div_ceil(6)) {
        framed.extend(zstd::encode_all(format!("{}\n", chunk.join("\n")).as_bytes(), 3).unwrap());
    }
    std::fs::write(path, framed).unwrap();
    let len = std::fs::metadata(path).unwrap().len();
    std::fs::File::options().write(true).open(path).unwrap().set_len(len * 2 / 3).unwrap();
}

/// A recording of `p` (fixations on a surface) under label `label`; `crashed`: no footer, both streams cut, last written an hour ago.
pub(super) fn fixation_recording(deck: &GazeDeck, p: &StudyProfile, name: &str, label: &str, crashed: bool) -> PathBuf {
    let dir = deck.sessions_dir().join(name);
    std::fs::create_dir_all(&dir).unwrap();
    super::fixations_tests::write_recording(&dir);
    super::test_recording::edit_manifest(&dir, |m| {
        m["profile"] = serde_json::json!({ "id": p.id, "name": p.name, "validation_enabled": true });
        m["label"] = label.into();
        m["session_id"] = name.into();
    });
    let stream = dir.join("devices").join("neon");
    if crashed {
        cut(&stream.join(gazedeck_core::recording_format::GAZES_FILE));
        cut(&stream.join(gazedeck_core::recording_format::POSES_FILE));
    } else {
        close(&dir);
    }
    age(&dir);
    dir
}

fn close(dir: &Path) {
    let footer = super::test_recording::footer(&[super::test_recording::device_integrity(true, 0, 0)], true);
    std::fs::write(dir.join(gazedeck_core::recording_format::FOOTER_FILE), footer.to_string()).unwrap();
}

fn status_of(dir: &Path) -> SessionAnalysisStatus {
    let reference = OfflineFixationConfig::default();
    analysis_status(vec![dir.display().to_string()], &|_| Some(reference.clone())).remove(0)
}

/// A crashed recording (no footer, streams cut, not growing) is analysed as CLI `analyse` does, and joins the study bundle.
#[tokio::test]
async fn auto_analysis_analyses_crashed_recording() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let crash = fixation_recording(&deck, &a, "20260101-000000_crash", "P01", true);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let status = status_of(&crash);
    let fixations = status.fixations.expect("fixations computed");
    assert!(fixations.current && fixations.n_fixations > 0, "{fixations:?}");
    assert!(status.delivery.is_some_and(|d| d.current), "a delivery report");
    let summary = deck.export_study_for_gazeplotter(vec![crash.clone()], Some("study".into()), false).await.expect("bundle");
    assert_eq!((summary.recordings, summary.left_out.len()), (1, 0), "{summary:?}");
}

/// Reports computed without a footer read outdated (cause `closed`) once it appears, both through `analysis_status`; the bundle names it; the next run recomputes both.
#[tokio::test]
async fn reports_outdated_once_recording_closes() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let crash = fixation_recording(&deck, &a, "20260101-000000_crash", "P01", true);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let before = status_of(&crash);
    assert!(before.fixations.as_ref().is_some_and(|f| f.current) && before.delivery.as_ref().is_some_and(|d| d.current));
    close(&crash);
    let after = status_of(&crash);
    let (fixations, delivery) = (after.fixations.unwrap(), after.delivery.unwrap());
    assert_eq!((fixations.current, fixations.outdated_causes.as_slice()), (false, &[OutdatedCause::Closed][..]));
    assert_eq!((delivery.current, delivery.outdated_causes.as_slice()), (false, &[OutdatedCause::Closed][..]));
    let refused = deck.export_study_for_gazeplotter(vec![crash.clone()], Some("study".into()), false).await.unwrap_err();
    assert!(refused.contains("it closed later") && !refused.contains("classifier settings"), "{refused}");
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let rows = deck.analysis_rows_so_far();
    let row = rows.iter().find(|r| r.path == crash).unwrap_or_else(|| panic!("replanned: {rows:?}"));
    assert!(matches!((&row.fixations, &row.delivery), (Some(Ok(_)), Some(Ok(_)))), "{rows:?}");
    let again = status_of(&crash);
    assert!(again.fixations.is_some_and(|f| f.current) && again.delivery.is_some_and(|d| d.current));
}

/// A footer that exists but does not parse counts as closed on both sides: the report reads current, the next run plans nothing.
#[tokio::test]
async fn unreadable_footer_report_stays_current() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let torn = fixation_recording(&deck, &a, "20260101-000000_torn", "P01", true);
    std::fs::write(torn.join(gazedeck_core::recording_format::FOOTER_FILE), r#"{"devices": ["#).unwrap();
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let status = status_of(&torn);
    assert!(status.fixations.is_some_and(|f| f.current) && status.delivery.is_some_and(|d| d.current));
    deck.start_auto_analysis("A");
    settled(&deck).await;
    assert!(deck.analysis_rows_so_far().is_empty(), "no replan: {:?}", deck.analysis_rows_so_far());
}

/// A profile's folder another process still writes is planned but waited out; once closed it is analysed and reads current.
#[tokio::test]
async fn auto_analysis_waits_for_growing_recording_of_profile() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let (growing, _) = growing_folder(&deck.sessions_dir(), "20260101-000000_live");
    super::fixations_tests::write_recording(&growing);
    super::test_recording::edit_manifest(&growing, |m| m["profile"] = serde_json::json!({ "id": a.id, "name": a.name, "validation_enabled": true }));
    deck.start_auto_analysis("A");
    assert_eq!(waiting_for(&deck).await, growing.display().to_string());
    tokio::time::sleep(TWO_POLLS).await;
    assert!(!has_report(&growing), "not computed while it grows");
    close(&growing);
    settled(&deck).await;
    let status = status_of(&growing);
    let fixations = status.fixations.expect("analysed once closed");
    assert!(fixations.current && fixations.outdated_causes.is_empty(), "{fixations:?}");
    assert!(status.delivery.is_some_and(|d| d.current));
}

/// A crash seconds in (no gaze row, no footer): a readable failure on its row, the same the CLI's `analyse` gets; the run goes on.
#[tokio::test]
async fn auto_analysis_crash_without_gaze_fails_readably() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let (empty, good) = (lab.recording(&deck, &a), lab.recording(&deck, &a));
    std::fs::remove_file(empty.join(gazedeck_core::recording_format::FOOTER_FILE)).unwrap();
    age(&empty);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let run = deck.analysis_run();
    let failure = run.failures.iter().find(|f| f.path == empty.display().to_string()).unwrap_or_else(|| panic!("{run:?}"));
    assert!(failure.error.starts_with("No gaze was recorded"), "{}", failure.error);
    assert!(!failure.error.contains(&empty.display().to_string()) && !failure.error.contains("jsonl"), "{}", failure.error);
    assert!(current(&good, &OfflineFixationConfig::default()), "the run continued");
    let cli = deck.compute_session_fixations(empty.clone()).await.unwrap_err();
    assert_eq!(cli, failure.error, "the CLI's analyse line carries the same sentence");
}

/// A GazePlotter bundle holding a crash and its retake of one participant names that participant; distinct participants: no sentence.
#[tokio::test]
async fn study_bundle_export_names_shared_participant() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let crash = fixation_recording(&deck, &a, "20260101-000000_crash", "P01", true);
    let retake = fixation_recording(&deck, &a, "20260101-010000_retake", "P01", false);
    let other = fixation_recording(&deck, &a, "20260101-020000_other", "P02", false);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let both = deck.export_study_for_gazeplotter(vec![crash.clone(), retake.clone()], Some("study".into()), false).await.unwrap();
    assert_eq!(both.recordings, 2, "{both:?}");
    let shared = both.warnings.first().cloned().expect("the shared participant is named");
    assert!(shared.contains("P01") && shared.contains("share a participant"), "{shared}");
    assert_eq!(bundle_warnings(&both), serde_json::json!(both.warnings), "the folder carries it");
    let distinct = deck.export_study_for_gazeplotter(vec![crash.clone(), other], Some("study".into()), false).await.unwrap();
    assert_eq!((distinct.recordings, distinct.warnings.clone()), (2, Vec::<String>::new()));
    assert_eq!(bundle_warnings(&distinct), serde_json::json!([]));
    // A retake left out of the bundle pools nothing.
    std::fs::remove_file(retake.join(gazedeck_analysis::FIXATIONS_REPORT)).unwrap();
    let left = deck.export_study_for_gazeplotter(vec![crash, retake], Some("study".into()), false).await.unwrap();
    assert_eq!((left.recordings, left.left_out.len(), left.warnings.clone()), (1, 1, Vec::<String>::new()), "{left:?}");
    assert_eq!(bundle_warnings(&left), serde_json::json!([]));
}

/// `gazeplotter.json` `warnings` of the bundle `s` wrote.
fn bundle_warnings(s: &StudyExportSummary) -> serde_json::Value {
    let text = std::fs::read_to_string(Path::new(&s.dir).join(GAZEPLOTTER_MANIFEST)).unwrap();
    serde_json::from_str::<serde_json::Value>(&text).unwrap()["warnings"].clone()
}

/// An outdated recording's bundle reason names every cause, worded as the GUI title; a missing output file reads missing, never changed.
#[tokio::test]
async fn study_bundle_reason_names_every_cause() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let crash = fixation_recording(&deck, &a, "20260101-000000_crash", "P01", true);
    let gone = fixation_recording(&deck, &a, "20260101-010000_gone", "P02", false);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    close(&crash);
    std::fs::remove_file(gone.join(gazedeck_analysis::FIXATION_SAMPLES_CSV)).unwrap();
    let mut other = OfflineFixationConfig::default();
    other.i2mc.min_dur_ms += 20.0;
    let root = deck.sessions_dir().parent().unwrap().join("bundles");
    let refused = export_study_for_gazeplotter(std::slice::from_ref(&crash), &[], Some("study"), &root, &|_| Some(other.clone()), &|_| {}).unwrap_err();
    for part in ["the classifier settings", "it closed later", "analyse it again"] {
        assert!(refused.contains(part), "{part}: {refused}");
    }
    let reference = OfflineFixationConfig::default();
    let refused = export_study_for_gazeplotter(std::slice::from_ref(&gone), &[], Some("study"), &root, &|_| Some(reference.clone()), &|_| {}).unwrap_err();
    assert!(refused.contains("missing") && !refused.contains("changed since") && refused.contains("analyse it again"), "{refused}");
}

/// One `export:gazeplotter` step per selected path, joined, left out or listed twice alike, done 1..N of N, all sent before the call returns.
#[tokio::test]
async fn study_export_steps_once_per_recording() {
    let lab = Lab::new();
    let steps = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let seen = steps.clone();
    let deck = GazeDeck::for_tests_with(
        crate::Orchestrator::at(lab.config.clone(), lab.config.join("logs")),
        std::sync::Arc::new(move |e| {
            if let crate::AppEvent::StudyExport(s) = e {
                seen.lock().push((s.done, s.total));
            }
        }),
    );
    let a = lab.profile("A");
    let joined = fixation_recording(&deck, &a, "20260101-000000_a", "P01", false);
    let bare = fixation_recording(&deck, &a, "20260101-010000_b", "P02", false);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    std::fs::remove_file(bare.join(gazedeck_analysis::FIXATIONS_REPORT)).unwrap();
    let summary = deck.export_study_for_gazeplotter(vec![joined.clone(), bare, joined], Some("study".into()), false).await.unwrap();
    assert_eq!((summary.recordings, summary.left_out.len()), (1, 1), "{summary:?}");
    assert_eq!(*steps.lock(), [(1, 3), (2, 3), (3, 3)]);
}

/// Launch call and Analyse mount back to back start one run; an Analyse opening while that run is unfinished keeps it.
#[tokio::test]
async fn open_analysis_keeps_a_run_in_flight() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    deck.orchestrator().active_profile = Some(a.clone());
    let before = deck.analysis_generation();
    deck.open_analysis();
    deck.open_analysis();
    assert_eq!(deck.analysis_generation(), before + 1, "the idle check and the start are one step");
    settled(&deck).await;
    let a1 = lab.recording(&deck, &a);
    let (growing, _pause) = growing_folder(&deck.sessions_dir(), "20260101-000000_live");
    deck.open_analysis();
    let started = deck.analysis_generation();
    waiting_for(&deck).await;
    deck.open_analysis();
    assert_eq!(deck.analysis_generation(), started, "a run in flight keeps going, no replan");
    std::fs::write(growing.join(gazedeck_core::recording_format::FOOTER_FILE), b"{}").unwrap();
    settled(&deck).await;
    assert!(current(&a1, &OfflineFixationConfig::default()));
}

/// The session's Stop starts the run: an Analyse opening meanwhile plans nothing.
#[tokio::test]
async fn open_analysis_starts_no_run_during_a_session() {
    let lab = Lab::new();
    let deck = lab.deck();
    deck.orchestrator().active_profile = Some(lab.profile("A"));
    deck.orchestrator().session.starting = Some(1);
    let before = deck.analysis_generation();
    deck.open_analysis();
    assert_eq!(deck.analysis_generation(), before);
    deck.orchestrator().session.starting = None;
    deck.open_analysis();
    assert_eq!(deck.analysis_generation(), before + 1);
    settled(&deck).await;
}

/// A recording copied into the sessions folder after a run finished is analysed at the next Analyse opening.
#[tokio::test]
async fn open_analysis_analyses_a_recording_added_after_the_last_run() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    deck.orchestrator().active_profile = Some(a.clone());
    let a1 = lab.recording(&deck, &a);
    deck.open_analysis();
    settled(&deck).await;
    assert!(current(&a1, &OfflineFixationConfig::default()));
    let a2 = lab.recording(&deck, &a);
    deck.open_analysis();
    settled(&deck).await;
    assert!(current(&a2, &OfflineFixationConfig::default()), "the copied-in recording is analysed");
    let rows = deck.analysis_rows_so_far();
    assert_eq!(rows.len(), 1, "only what the listing lacked: {rows:?}");
}

/// A copy keeping the source mtimes (Explorer, robocopy, `cp -p`) and landing footer.json early still creates its files now: waited out, never computed half copied.
#[tokio::test]
async fn a_copied_in_recording_with_old_mtimes_is_waited_out() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let copied_at = std::time::Instant::now();
    let dir = fixation_recording(&deck, &a, "20260101-000000_copied", "P01", false);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    assert!(copied_at.elapsed() >= GROWING, "computed {:?} after the copy began", copied_at.elapsed());
    assert!(has_report(&dir), "analysed once the copy stopped");
}

/// A recording that failed while still being copied is planned again once its folder changed (the copy finished): no relaunch.
#[tokio::test]
async fn a_failed_recording_is_tried_again_once_its_folder_changes() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    deck.orchestrator().active_profile = Some(a.clone());
    let bad = lab.recording(&deck, &a);
    break_delivery(&bad);
    deck.open_analysis();
    settled(&deck).await;
    assert_eq!(deck.analysis_run().failures.len(), 1);
    deck.open_analysis();
    settled(&deck).await;
    assert!(deck.analysis_rows_so_far().is_empty(), "an unchanged folder stays a known failure");
    assert_eq!(deck.analysis_run().failures.len(), 1, "and still shows after a re-entry with nothing to compute");
    let manifest = bad.join(gazedeck_core::recording_format::MANIFEST_FILE);
    std::fs::File::options().write(true).open(&manifest).unwrap().set_modified(std::time::SystemTime::now()).unwrap();
    deck.open_analysis();
    settled(&deck).await;
    assert_eq!(deck.analysis_rows_so_far().len(), 1, "a changed folder is tried again");
}

/// A GazePlotter bundle refuses a recording its profile excludes before writing anything, naming the folder as given and the participant; `include_excluded` bundles it.
#[tokio::test]
async fn gazeplotter_export_refuses_an_excluded_recording() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let kept = fixation_recording(&deck, &a, "20260101-000000_p01", "P01", false);
    let left = fixation_recording(&deck, &a, "20260101-000001_p02", "P02", false);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    deck.set_profile_excluded("A", vec!["20260101-000001_p02".into()]).await.unwrap();
    let exports = deck.sessions_dir().parent().unwrap().join(super::study_export::EXPORTS_DIR);
    let refused = deck.export_study_for_gazeplotter(vec![kept.clone(), left.clone()], Some("study".into()), false).await.unwrap_err();
    assert!(refused.contains(&format!("P02 ({})", left.display())) && refused.contains("--include-excluded"), "{refused}");
    assert!(!refused.contains(&kept.display().to_string()), "{refused}");
    assert!(!exports.exists() || std::fs::read_dir(&exports).unwrap().next().is_none(), "no bundle folder written");
    let summary = deck.export_study_for_gazeplotter(vec![kept, left], Some("study".into()), true).await.expect("included on request");
    assert_eq!(summary.recordings, 2, "{summary:?}");
}

/// `gazeplotter.json` of an export (`summary.dir`).
pub(super) fn bundle_manifest(summary: &super::study_export::StudyExportSummary) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(Path::new(&summary.dir).join("gazeplotter.json")).unwrap()).unwrap()
}

fn folders(list: &serde_json::Value) -> Vec<&str> {
    list.as_array().unwrap().iter().map(|r| r["folder"].as_str().unwrap()).collect()
}

/// Recorder-shaped session id; its first 8 characters end the folder name.
const P03_SESSION: &str = "a1b2c3d4-0000-4000-8000-000000000003";
const P03_FOLDER: &str = "20260101-000002_p03a1b2c3d4";

/// The bundle names the study's exclusions found beside the sent folders, once each, with every wearer's name, `in_bundle` false; a deleted one and unreadable siblings nowhere; of two folders holding one, the recorder's, though a backup copy's name sorts first.
#[tokio::test]
async fn gazeplotter_bundle_names_the_study_exclusions() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let p01 = fixation_recording(&deck, &a, "20260101-000000_p01", "P01", false);
    let p02 = fixation_recording(&deck, &a, "20260101-000001_p02", "P02", false);
    let p03 = fixation_recording(&deck, &a, P03_FOLDER, "P03", false);
    super::test_recording::edit_manifest(&p03, |m| m["session_id"] = P03_SESSION.into());
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let manifest = p03.join(gazedeck_core::recording_format::MANIFEST_FILE);
    super::test_recording::edit_manifest(&p03, |m| {
        let mut second = m["devices"][0].clone();
        second["device_id"] = 8.into();
        second["label"] = "Neon B".into();
        m["devices"][0]["label"] = "Neon A".into();
        m["devices"].as_array_mut().unwrap().push(second);
    });
    let sessions = deck.sessions_dir();
    std::fs::create_dir_all(sessions.join("20260101-000001y_empty")).unwrap();
    // A backup copy of p03, sorting first: one recording, named once, by the recorder's folder.
    let twin = sessions.join("0_backup");
    std::fs::create_dir_all(&twin).unwrap();
    std::fs::copy(&manifest, twin.join(gazedeck_core::recording_format::MANIFEST_FILE)).unwrap();
    let bad = sessions.join("20260101-000001x_bad");
    std::fs::create_dir_all(&bad).unwrap();
    std::fs::write(bad.join(gazedeck_core::recording_format::MANIFEST_FILE), "{ \"session_id\": ").unwrap();
    deck.set_profile_excluded("A", vec![P03_SESSION.into(), "20250101-000000_gone".into()]).await.unwrap();
    let summary = deck.export_study_for_gazeplotter(vec![p01, p02], Some("study".into()), false).await.unwrap();
    let m = bundle_manifest(&summary);
    assert_eq!(m["excluded"], serde_json::json!([{ "folder": P03_FOLDER, "participants": ["P03 / Neon A", "P03 / Neon B"], "in_bundle": false }]));
    assert_eq!(folders(&m["recordings"]), ["20260101-000000_p01", "20260101-000001_p02"]);
    assert_eq!(m["left_out"], serde_json::json!([]));
    let text = m.to_string();
    for absent in ["20250101-000000_gone", "20260101-000001x_bad", "20260101-000001y_empty", "0_backup"] {
        assert!(!text.contains(absent), "{absent} in {text}");
    }
}

/// Sent with `include_excluded`: an excluded recording in the bundle is in `recordings` and `excluded` (`in_bundle` true, its wearers as `recordings` names them) and one warning sentence says which rows to drop; one left out (no fixations) reads `in_bundle` false, sits in `left_out`, outside the sentence.
#[tokio::test]
async fn gazeplotter_bundle_lists_sent_exclusions_in_bundle() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let p01 = fixation_recording(&deck, &a, "20260101-000000_p01", "P01", false);
    let p02 = fixation_recording(&deck, &a, "20260101-000001_p02", "P02", false);
    let p03 = fixation_recording(&deck, &a, "20260101-000002_p03", "P03", false);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    // Made after the analysis: no fixations, left out.
    let p04 = fixation_recording(&deck, &a, "20260101-000003_p04", "P04", false);
    deck.set_profile_excluded("A", vec!["20260101-000002_p03".into(), "20260101-000003_p04".into()]).await.unwrap();
    let summary = deck.export_study_for_gazeplotter(vec![p01, p02, p03, p04], Some("study".into()), true).await.unwrap();
    let m = bundle_manifest(&summary);
    assert_eq!(
        m["excluded"],
        serde_json::json!([
            { "folder": "20260101-000002_p03", "participants": ["P03"], "in_bundle": true },
            { "folder": "20260101-000003_p04", "participants": ["P04"], "in_bundle": false },
        ])
    );
    assert_eq!(folders(&m["recordings"]), ["20260101-000000_p01", "20260101-000001_p02", "20260101-000002_p03"]);
    assert_eq!(m["recordings"][2]["participants"][0]["name"], "P03");
    assert_eq!(folders(&m["left_out"]), ["20260101-000003_p04"]);
    let sentence = "Exported on request although the study excludes them: 20260101-000002_p03 (P03). To report the study's own sample, drop their rows by the recording column in fixations.csv, fixation_samples.csv, notes.csv and gaze.csv.";
    assert_eq!(summary.warnings.iter().filter(|w| *w == sentence).count(), 1, "{:?}", summary.warnings);
    assert!(!summary.warnings.iter().any(|w| w.contains("20260101-000003_p04")), "{:?}", summary.warnings);
    assert_eq!(m["warnings"], serde_json::json!(summary.warnings));
}

/// An excluded recording sent beside a kept one of the same folder name cannot be dropped by the recording column: the sentence says rename, never offers the drop.
#[tokio::test]
async fn gazeplotter_bundle_sent_exclusion_with_a_same_named_folder_says_rename() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let excluded = fixation_recording(&deck, &a, "20260101-000002_p03", "P03", false);
    let kept = fixation_recording(&deck, &a, "20260101-000009_x", "P09", false);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let sub = deck.sessions_dir().join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let twin = sub.join("20260101-000002_p03");
    std::fs::rename(&kept, &twin).unwrap();
    deck.set_profile_excluded("A", vec!["20260101-000002_p03".into()]).await.unwrap();
    let summary = deck.export_study_for_gazeplotter(vec![excluded, twin], Some("study".into()), true).await.unwrap();
    let m = bundle_manifest(&summary);
    assert_eq!(m["excluded"][0]["in_bundle"], true, "{m}");
    assert!(summary.warnings.iter().any(|w| w.contains("rename the folder and export again")), "{:?}", summary.warnings);
    assert!(!summary.warnings.iter().any(|w| w.contains("To report the study's own sample")), "{:?}", summary.warnings);
}

/// A left-out recording of another study loads that profile; its exclusions stay out of this study's bundle, as does a copy of an excluded recording under another profile.
#[tokio::test]
async fn gazeplotter_bundle_names_only_this_studys_exclusions() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let b = lab.profile("B");
    let p01 = fixation_recording(&deck, &a, "20260101-000000_p01", "P01", false);
    let p02 = fixation_recording(&deck, &a, "20260101-000001_p02", "P02", false);
    fixation_recording(&deck, &a, "20260101-000002_p03", "P03", false);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    let q01 = fixation_recording(&deck, &b, "20260101-000010_q01", "Q01", false);
    fixation_recording(&deck, &b, "20260101-000014_q05", "Q05", false);
    // Sorts before p03: kept, it would be listed in p03's stead.
    let copy = fixation_recording(&deck, &b, "20260101-000002_a03", "X03", false);
    super::test_recording::edit_manifest(&copy, |m| m["session_id"] = "20260101-000002_p03".into());
    // Study A's, excluded only by B: not A's exclusion.
    fixation_recording(&deck, &a, "20260101-000003_p04", "P04", false);
    deck.set_profile_excluded("A", vec!["20260101-000002_p03".into()]).await.unwrap();
    deck.set_profile_excluded("B", vec!["20260101-000014_q05".into(), "20260101-000003_p04".into()]).await.unwrap();
    let summary = deck.export_study_for_gazeplotter(vec![p01, p02, q01], Some("study".into()), false).await.unwrap();
    let m = bundle_manifest(&summary);
    assert_eq!(folders(&m["left_out"]), ["20260101-000010_q01"], "{m}");
    assert_eq!(m["excluded"], serde_json::json!([{ "folder": "20260101-000002_p03", "participants": ["P03"], "in_bundle": false }]));
}

/// Two folders holding one recording (a copy from each recording PC) are refused naming both: the bundle would carry the participant twice.
#[tokio::test]
async fn gazeplotter_export_refuses_one_recording_under_two_folders() {
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let one = fixation_recording(&deck, &a, "20260101-000000_p01", "P01", false);
    let copy = deck.sessions_dir().join("20260101-000000_p01 - Copy");
    let twin = fixation_recording(&deck, &a, "20260101-000000_p01 - Copy", "P01", false);
    super::test_recording::edit_manifest(&twin, |m| m["session_id"] = "20260101-000000_p01".into());
    let refused = deck.export_study_for_gazeplotter(vec![one.clone(), copy.clone()], Some("study".into()), false).await.unwrap_err();
    assert!(refused.contains(&one.display().to_string()) && refused.contains(&copy.display().to_string()), "{refused}");
}
