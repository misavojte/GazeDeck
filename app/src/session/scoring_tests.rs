//! Scoring and recording files run on the blocking pool, and a stop
//! waits for an episode being scored.

use std::sync::atomic::{AtomicBool, Ordering};
use std::future::Future;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use gazedeck_core::recording::{JournalEvent, Recording};
use gazedeck_core::validation::nod_sim::NodSim;
use gazedeck_core::validation::NodBoundary;
use tokio::task::JoinHandle;

use super::nod_progress::TAIL_READ;
use super::tests::{counts, gazedeck_with_a_streaming_device, journal_of, look_at_every_target_from, look_at_the_targets_of, record};
use crate::blocking::test_hooks::{disarm, hold, hold_next, offloads, panic_next, Hold};
use crate::session::{NodProgress, ValidationCompleteResult};
use crate::GazeDeck;

fn temp_base(what: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("gazedeck-{what}-{}", uuid::Uuid::new_v4()))
}

/// An episode on device 7 with its nodding step marked and a simulated
/// quick nod captured: points for 2 s, then the nodding to the end.
fn an_episode_with_a_nod(g: &GazeDeck) -> String {
    an_episode_with_a_nod_after(g, |_| {})
}

/// As [`an_episode_with_a_nod`], `before` emitting rows once the episode started, ahead of the simulation's.
fn an_episode_with_a_nod_after(g: &GazeDeck, before: impl FnOnce(&Recording)) -> String {
    let ev: Arc<Recording> = g.orchestrator().session.evidence.clone().expect("a recording is open");
    let sim = NodSim::REFERENCE.generate();
    let episode = g.validation_start(7).expect("an episode starts").episode_id;
    before(&ev);
    let feed = |from: f64, until: f64| {
        let in_span = |t: f64| t >= 1000.0 + from && t < 1000.0 + until;
        for r in sim.poses.iter().filter(|r| in_span(r.device_ts.secs())) {
            ev.emit_pose(7, r.clone());
        }
        for r in sim.gazes.iter().filter(|r| in_span(r.device_ts.secs())) {
            ev.emit_gaze(7, r.clone());
        }
    };
    feed(f64::NEG_INFINITY, 2.0);
    g.validation_nod_start(&episode).expect("the nodding step starts");
    feed(2.0, f64::INFINITY);
    episode
}

/// The runtime that awaits a score is free while it scores: a task spawned before the call has run by the time the call returns. The hold keeps the first poll pending however fast scoring is.
#[tokio::test]
async fn validation_scoring_leaves_the_runtime_free() {
    let base = temp_base("runtime-free");
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    record(&gazedeck, async |g| {
        let episode = an_episode_with_a_nod(g);
        for call in ["validation_nod_progress", "validation_complete"] {
            let ran = Arc::new(AtomicBool::new(false));
            let flag = ran.clone();
            let held = hold_next();
            tokio::spawn(async move { flag.store(true, Ordering::SeqCst) });
            let scoring = async {
                let ok = if call == "validation_complete" {
                    g.validation_complete(&episode).await.is_ok()
                } else {
                    g.validation_nod_progress(&episode).await.is_ok()
                };
                (ok, ran.load(Ordering::SeqCst))
            };
            let release = async {
                // Bounded: an inline call never parks, and the test must fail, not hang.
                let _ = tokio::time::timeout(Duration::from_secs(2), held.entered()).await;
                held.release();
            };
            let ((ok, ran_meanwhile), ()) = tokio::join!(scoring, release);
            assert!(ok, "{call} scores");
            assert!(ran_meanwhile, "{call} held the runtime while it scored");
        }
    })
    .await;
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// Every method behind a GUI command that reads, writes or scores hands the
/// work to the blocking pool exactly once per call.
#[tokio::test]
async fn blocking_work_runs_on_the_blocking_pool() {
    let base = temp_base("offloads");
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let mut episode = String::new();
    let dir = record(&gazedeck, async |g| {
        episode = an_episode_with_a_nod(g);
        let before = offloads();
        let _ = g.validation_nod_progress(&episode).await;
        assert_eq!(offloads(), before + 1, "validation_nod_progress scores inline");
        let before = offloads();
        g.validation_complete(&episode).await.expect("scores");
        assert_eq!(offloads(), before + 1, "validation_complete scores inline");
    })
    .await;
    let path = dir.display().to_string();
    let missing = base.join("no-such-recording");
    macro_rules! offloaded {
        ($name:literal, $call:expr) => {{
            let before = offloads();
            let _ = $call.await;
            assert_eq!(offloads(), before + 1, "{} runs its I/O inline", $name);
        }};
    }
    offloaded!("recorded_sessions", gazedeck.recorded_sessions());
    offloaded!("sessions_analysis_status", gazedeck.sessions_analysis_status(vec![path.clone()]));
    offloaded!("get_session_delivery_detail", gazedeck.get_session_delivery_detail(dir.clone()));
    offloaded!("get_session_validation_episodes", gazedeck.get_session_validation_episodes(dir.clone()));
    offloaded!("free_disk_space", gazedeck.free_disk_space());
    // A missing folder: refused before any file manager is launched.
    offloaded!("open_recording_folder", gazedeck.open_recording_folder(missing));
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A panic while scoring is an error naming the episode; the episode is gone
/// (its rows stay in the recording), its device starts the next one, a stop
/// does not wait for it, and the recording's episode list still reads.
#[tokio::test]
async fn a_scoring_panic_frees_the_device() {
    let base = temp_base("scoring-panic");
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    match_the_nod_sim(&gazedeck);
    let dir = record(&gazedeck, async |g| {
        let episode = g.validation_start(7).expect("an episode starts").episode_id;
        panic_next();
        let err = g.validation_complete(&episode).await.expect_err("the scoring panicked");
        assert!(err.contains(&episode) && err.contains("panicked"), "{err}");
        let next = g.validation_start(7).expect("the device starts a new episode");
        g.validation_cancel(&next.episode_id, "test").expect("cancels");
    })
    .await;
    let listed = tokio::time::timeout(Duration::from_secs(5), gazedeck.get_session_validation_episodes(dir.clone()))
        .await
        .expect("reads")
        .expect("no error");
    assert!(listed.is_empty(), "no artefact for a panicked episode: {} listed", listed.len());
    assert!(
        !journal_of(&dir).iter().any(|r| matches!(r.row, JournalEvent::SceneLagApplied { .. })),
        "a panicked episode journals no lag"
    );
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A stop while an episode is scored waits for it: the artefact, the lag and
/// its journal row land in the recording before it closes, never after (a
/// GUI window closed mid-scoring exits through the same stop).
#[tokio::test]
async fn stop_waits_for_an_in_flight_scoring() {
    let base = temp_base("stop-waits");
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    match_the_nod_sim(&gazedeck);
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("open");
    let episode = an_episode_with_a_nod(&gazedeck);

    let held = hold_next();
    let complete = gazedeck.validation_complete(&episode);
    tokio::pin!(complete);
    tokio::select! {
        biased;
        _ = &mut complete => panic!("the complete finished while its scoring was held"),
        () = held.entered() => {}
    }
    let stop = gazedeck.stop_recording();
    tokio::pin!(stop);
    assert!(
        tokio::time::timeout(Duration::from_secs(1), &mut stop).await.is_err(),
        "the stop closed the recording while an episode was being scored"
    );
    held.release();
    let (scored, stopped) = tokio::join!(complete, stop);

    let scored = scored.expect("the episode scores");
    assert!(scored.lag_usable && !scored.usable, "none matched, the timing still usable: {:?}", scored.verdict);
    assert_eq!(stopped.expect("the recording stops").map(|c| c.dir), Some(dir.clone()));
    assert!(!scored.warnings.iter().any(|w| w.contains("Journal write failed")), "{:?}", scored.warnings);
    assert!(dir.join("footer.json").exists(), "the recording finished");
    let artefact = std::fs::read_to_string(dir.join("validation").join(format!("{episode}.json"))).expect("written");
    gazedeck_core::validation::ValidationArtefact::parse(&artefact).expect("the artefact parses whole");
    let journal = journal_of(&dir);
    let is = |f: &dyn Fn(&JournalEvent) -> bool| journal.iter().any(|r| f(&r.row));
    assert!(is(&|e| matches!(e, JournalEvent::ValidationComplete { episode_id } if *episode_id == episode)));
    let lag = scored.lag_applied_ms.expect("the nod fixture gives a usable lag");
    let rows: Vec<f64> = journal
        .iter()
        .filter_map(|r| match &r.row {
            JournalEvent::SceneLagApplied { episode_id, lag_ms, .. } if *episode_id == episode => Some(*lag_ms),
            _ => None,
        })
        .collect();
    assert_eq!(rows, vec![lag], "the applied lag is journalled once, before the recording closes");
    assert!(!is(&|e| matches!(e, JournalEvent::ValidationCancel { episode_id, .. } if *episode_id == episode)));
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A verdict that fails still applies its usable lag: the timing does not rest on the points. The nod sim alone matches no target (`NoneMatched` hides every other condition), so 1 s looks 5 mm off every target (about 0.5 deg, inside the default 1.5) come first; a 0.05 deg study fails them, so the threshold demonstrably took.
#[tokio::test]
async fn a_failing_verdict_still_applies_the_lag() {
    use gazedeck_core::validation::EpisodeVerdict;
    let base = temp_base("failing-lag");
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    match_the_nod_sim(&gazedeck);
    // After the match (it replaces the profile), before the start (which snapshots the threshold).
    {
        let mut orch = gazedeck.orchestrator();
        let profile = orch.active_profile.as_mut().expect("a profile");
        let mut surfaces = profile.surfaces.as_slice().to_vec();
        for s in surfaces.iter_mut().filter(|s| !s.validation_targets.is_empty()) {
            s.validation_accuracy_threshold_deg = Some(0.05);
        }
        profile.surfaces = gazedeck_core::surface::SurfaceSet::new(surfaces);
    }
    let mut episode = String::new();
    let mut scored: Option<ValidationCompleteResult> = None;
    let dir = record(&gazedeck, async |g| {
        let profile = g.orchestrator().active_profile.clone().expect("a profile");
        episode = an_episode_with_a_nod_after(g, |ev| {
            // Centre target may match these looks or the sim's hold; both are far above 0.05 deg.
            let end = look_at_the_targets_of(&profile, ev, 7, 985.0, 5.0, 600.0);
            assert!(end < 1000.0, "looks must end before the sim rows begin");
        });
        scored = Some(g.validation_complete(&episode).await.expect("the episode scores"));
    })
    .await;
    let scored = scored.expect("scored");
    assert_eq!(scored.device.accuracy_threshold_deg, Some(0.05));
    assert_eq!(scored.conditions, [EpisodeVerdict::AccuracyOverThreshold], "{:?}", scored.device.targets);
    assert_eq!(scored.verdict, EpisodeVerdict::AccuracyOverThreshold);
    assert!(scored.lag_usable, "the timing is judged apart from the verdict");
    let lag = scored.lag_applied_ms.expect("the nod gives a usable lag whatever the verdict");
    let rows: Vec<f64> = journal_of(&dir)
        .iter()
        .filter_map(|r| match &r.row {
            JournalEvent::SceneLagApplied { episode_id, lag_ms, .. } if *episode_id == episode => Some(*lag_ms),
            _ => None,
        })
        .collect();
    assert_eq!(rows, vec![lag], "the applied lag is journalled once");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// Device 7 and the profile's surface as the nod simulation renders them
/// (intrinsics, surface size, centre target held), so the nod scores a
/// usable lag. Before `start_recording`, which reads both.
fn match_the_nod_sim(g: &GazeDeck) {
    use gazedeck_core::validation::nod_sim::SIM_SURFACE;
    let m = nalgebra::Matrix3::from_row_slice(&NodSim::REFERENCE.generate().camera_matrix);
    assert!((m[(0, 2)] - 800.0).abs() < 1e-9, "camera matrix read row-major");
    let mut orch = g.orchestrator();
    let mut profile = super::tests::fixture_profile();
    let mut surface = profile.surfaces.as_slice()[0].clone();
    surface.width_mm = SIM_SURFACE.0;
    surface.height_mm = SIM_SURFACE.1;
    surface.validation_targets = gazedeck_core::surface::default_validation_targets_for(SIM_SURFACE.0, SIM_SURFACE.1);
    profile.surfaces = gazedeck_core::surface::SurfaceSet::single(surface);
    orch.active_profile = Some(profile);
    orch.devices.active.get_mut(&7).expect("device 7").blueprint.calibration.camera_matrix = m;
    orch.devices.discovered.get_mut(&7).expect("device 7").calibration.camera_matrix = m;
}

/// Bound on a lock phase: from a call to its hold or pause point. Lookup, a
/// row copy and a thread spawn: milliseconds. The complete's phase also
/// appends its one ValidationComplete journal row (in memory). No scoring or file work runs
/// inside it, so load cannot push a correct run past it.
const LOCK_PHASE: Duration = Duration::from_secs(5);
/// Hang guard on scoring after release, not the assertion: nothing contends
/// there, the calls score one after the other (about 2 s alone in debug).
const HANG_GUARD: Duration = Duration::from_secs(60);

async fn within_lock_phase(what: &str, phase: impl Future<Output = ()>) {
    if tokio::time::timeout(LOCK_PHASE, phase).await.is_err() {
        panic!("lock-phase bound ({LOCK_PHASE:?}) passed: {what}");
    }
}

async fn stop_guarded(g: &GazeDeck) {
    match tokio::time::timeout(HANG_GUARD, g.stop_recording()).await {
        Ok(stopped) => drop(stopped.expect("recording stops")),
        Err(_) => panic!("hang guard ({HANG_GUARD:?}) passed: stop_recording did not return"),
    }
}

async fn hang_guarded<T>(what: &str, call: JoinHandle<T>) -> T {
    match tokio::time::timeout(HANG_GUARD, call).await {
        Ok(joined) => joined.unwrap_or_else(|e| panic!("{what}: the task failed: {e}")),
        Err(_) => panic!("hang guard ({HANG_GUARD:?}) passed: {what} did not return after release"),
    }
}

/// Run `call` in a task on a runtime worker with `hold` armed on that worker.
/// A sync block in the call then blocks that worker, never the test thread,
/// so a bound fails instead of hanging. The call reaches `blocking::run` in
/// its first poll (no await before it), which takes the hold on the worker
/// that armed it; a call that returns in that poll without offloading leaves
/// the hold armed, so it is cleared before any await can move the task.
fn spawn_held<T, F, Fut>(hold: Hold, call: F) -> JoinHandle<T>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    tokio::spawn(async move {
        hold.arm();
        let mut call = std::pin::pin!(call());
        let first = std::future::poll_fn(|cx| Poll::Ready(call.as_mut().poll(cx))).await;
        disarm();
        match first {
            Poll::Ready(out) => out,
            Poll::Pending => call.await,
        }
    })
}

fn spawn_progress(hold: Hold, g: &Arc<GazeDeck>, episode: &str) -> JoinHandle<Result<NodProgress, String>> {
    let (g, episode) = (g.clone(), episode.to_string());
    spawn_held(hold, move || async move { g.validation_nod_progress(&episode).await })
}

fn spawn_complete(hold: Hold, g: &Arc<GazeDeck>, episode: &str) -> JoinHandle<Result<ValidationCompleteResult, String>> {
    let (g, episode) = (g.clone(), episode.to_string());
    spawn_held(hold, move || async move { g.validation_complete(&episode).await })
}

/// The complete of a racing pair: whole episode scored, journalled.
fn assert_completed(scored: &ValidationCompleteResult, dir: &std::path::Path, episode: &str) {
    assert_eq!(scored.device.nod_boundary, NodBoundary::Marked, "the complete scored the whole nod");
    assert!(!scored.warnings.iter().any(|w| w.contains("Journal write failed")), "{:?}", scored.warnings);
    let journal = journal_of(dir);
    assert!(
        journal.iter().any(|r| matches!(&r.row, JournalEvent::ValidationComplete { episode_id } if episode_id == episode)),
        "no ValidationComplete row for {episode}"
    );
}

/// A nod-progress poll parked holding its episode's progress lock, the
/// capture tail read: the complete still passes its whole phase 1 (the
/// orchestrator lock, its journal row, the capture drained, the entry
/// removed) and reaches its offload, so the complete never waits on that
/// lock. Released in turn, both score: reading the tail consumed nothing
/// the complete scores.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn progress_racing_complete_settles() {
    let base = temp_base("progress-race");
    let g = Arc::new(gazedeck_with_a_streaming_device(&base, 7));
    g.start_recording(None).await.expect("recording starts");
    let dir = g.session_dir().expect("a session is open");
    let episode = an_episode_with_a_nod(&g);
    // Every `Held` is in this body before the first bound: a failed bound
    // drops them all, and the parked work runs on.
    let (progress_held, progress_hold) = hold(Some(TAIL_READ));
    let (complete_held, complete_hold) = hold(None);

    let progress = spawn_progress(progress_hold, &g, &episode);
    within_lock_phase("progress did not park at its tail-read point", progress_held.entered()).await;
    let complete = spawn_complete(complete_hold, &g, &episode);
    within_lock_phase(
        "validation_complete did not reach its offload while progress held its lock",
        complete_held.entered(),
    )
    .await;

    progress_held.release();
    let progress = hang_guarded("progress", progress).await.expect("progress scores");
    assert_eq!(progress.episode_id, episode);
    assert!(progress.nod_s > 0.0, "progress scored no nodding: {}", progress.nod_s);
    complete_held.release();
    let scored = hang_guarded("validation_complete", complete).await.expect("the complete scores");

    stop_guarded(&g).await;
    assert_completed(&scored, &dir, &episode);
    g.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A nod-progress poll released only after the complete drained the
/// capture: an error, not a score of nothing, and its lock is free after.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn progress_after_a_drain_reports_no_capture() {
    let base = temp_base("progress-drained");
    let g = Arc::new(gazedeck_with_a_streaming_device(&base, 7));
    g.start_recording(None).await.expect("recording starts");
    let dir = g.session_dir().expect("a session is open");
    let episode = an_episode_with_a_nod(&g);
    let state = g.orchestrator().session.validation[&7].nod_progress.clone();
    let (progress_held, progress_hold) = hold(None);
    let (complete_held, complete_hold) = hold(None);

    let progress = spawn_progress(progress_hold, &g, &episode);
    within_lock_phase("progress did not park before its work", progress_held.entered()).await;
    let complete = spawn_complete(complete_hold, &g, &episode);
    within_lock_phase("validation_complete did not drain and reach its offload", complete_held.entered()).await;

    progress_held.release();
    let err = hang_guarded("progress", progress).await.expect_err("progress on a drained capture");
    assert!(err.contains("no capture armed"), "{err}");
    assert!(state.try_lock().is_some(), "the drained episode's progress lock is still held");
    complete_held.release();
    let scored = hang_guarded("validation_complete", complete).await.expect("the complete scores");

    stop_guarded(&g).await;
    assert_completed(&scored, &dir, &episode);
    g.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A held call that errors before it offloads leaves no hold behind on its
/// thread: the next call there runs unheld. One thread runs the test and
/// every task, so a leaked hold would catch the very next offload.
#[tokio::test]
async fn a_spent_hold_does_not_catch_the_next_call() {
    let base = temp_base("spent-hold");
    let g = Arc::new(gazedeck_with_a_streaming_device(&base, 7));
    g.start_recording(None).await.expect("recording starts");
    let episode = an_episode_with_a_nod(&g);
    let (held, hold_start) = hold(None);

    let err = hang_guarded("progress on no episode", spawn_progress(hold_start, &g, "no-such-episode"))
        .await
        .expect_err("no such episode");
    assert!(err.contains("in flight"), "{err}");
    // `held` stays alive: a leaked hold would park this call.
    tokio::select! {
        biased;
        () = held.entered() => panic!("a hold armed for a call that never offloaded caught the next one"),
        scored = tokio::time::timeout(HANG_GUARD, g.validation_nod_progress(&episode)) => {
            scored.expect("hang guard").expect("the next call scores");
        }
    }

    stop_guarded(&g).await;
    g.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A scoring that panics counts nothing.
#[tokio::test]
async fn failed_scoring_counts_no_validation() {
    let base = temp_base("counts-failed");
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    record(&gazedeck, async |g| {
        let episode = g.validation_start(7).expect("an episode starts").episode_id;
        panic_next();
        g.validation_complete(&episode).await.expect_err("the scoring panicked");
        assert_eq!(counts(g), [(7, 0, 0)]);
    })
    .await;
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// An episode with no matched target is scored but is no validation.
#[tokio::test]
async fn unusable_verdict_not_counted_usable() {
    let base = temp_base("counts-unusable");
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    record(&gazedeck, async |g| {
        let episode = g.validation_start(7).expect("an episode starts").episode_id;
        let scored = g.validation_complete(&episode).await.expect("scores");
        assert_eq!(scored.verdict, gazedeck_core::validation::EpisodeVerdict::NoneMatched);
        assert!(!scored.usable && scored.matches_trusted, "none matched: nothing to distrust, nothing measured");
        assert_eq!(counts(g), [(7, 1, 0)], "completed, not usable");
    })
    .await;
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// Every target matched with a finite accuracy, but from 3 m neighbouring targets
/// may have merged: completed, not usable, and its matches untrusted.
#[tokio::test]
async fn beyond_reach_complete_counts_completed_not_usable() {
    let base = temp_base("counts-beyond-reach");
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    record(&gazedeck, async |g| {
        let ev = g.orchestrator().session.evidence.clone().expect("open");
        let episode = g.validation_start(7).expect("an episode starts").episode_id;
        look_at_every_target_from(&ev, 7, 1000.0, 0.0, 3000.0);
        g.validation_nod_start(&episode).expect("marked");
        let scored = g.validation_complete(&episode).await.expect("scores");
        assert_eq!(scored.verdict, gazedeck_core::validation::EpisodeVerdict::BeyondLayoutReach);
        let targets = &scored.device.targets;
        assert!(targets.iter().all(|t| t.matched_fixation && t.acc_deg.is_finite()), "{targets:?}");
        assert!(!scored.usable && !scored.matches_trusted);
        assert_eq!(counts(g), [(7, 1, 0)], "completed, not usable");
    })
    .await;
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A cancelled episode is neither completed nor usable.
#[tokio::test]
async fn cancelled_validation_counts_nothing() {
    let base = temp_base("counts-cancel");
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    record(&gazedeck, async |g| {
        let episode = g.validation_start(7).expect("an episode starts").episode_id;
        g.validation_cancel(&episode, "test").expect("cancels");
        assert_eq!(counts(g), [(7, 0, 0)]);
    })
    .await;
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A complete still scoring when the stop detaches the recording adds
/// to no recording: not to the closed one's cleared counts, not to the next.
#[tokio::test]
async fn scoring_across_stop_not_counted_in_next_recording() {
    let base = temp_base("counts-across-stop");
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.start_recording(None).await.expect("recording starts");
    let episode = an_episode_with_a_nod(&gazedeck);
    let held = hold_next();
    let complete = gazedeck.validation_complete(&episode);
    tokio::pin!(complete);
    tokio::select! {
        biased;
        _ = &mut complete => panic!("the complete finished while its scoring was held"),
        () = held.entered() => {}
    }
    let stop = gazedeck.stop_recording();
    tokio::pin!(stop);
    assert!(tokio::time::timeout(Duration::from_secs(1), &mut stop).await.is_err(), "the stop waits on the scoring");
    held.release();
    let (scored, stopped) = tokio::join!(complete, stop);
    scored.expect("the episode scores");
    stopped.expect("the recording stops");
    assert!(gazedeck.orchestrator().session.validation_counts.is_empty(), "the detached recording's count went nowhere");
    gazedeck.start_recording(None).await.expect("the next recording starts");
    assert_eq!(counts(&gazedeck), [(7, 0, 0)]);
    gazedeck.stop_recording().await.expect("stops");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// Every Complete answer's number is the one analysis gives the episode from the finished journal:
/// two devices interleaved, a cancel, a reject (keeps later numbers), a scoring panic after the Complete row
/// (number used up) and, last (a recording that lost a row refuses starts), a refused Complete row (`None`).
#[tokio::test]
async fn complete_number_matches_journal_numbering() {
    use gazedeck_analysis::validation_episode::ValidationEpisode;
    let base = temp_base("complete-number");
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let _b = super::tests::add_device(&gazedeck, 8, super::tests::ready_state());
    gazedeck.orchestrator().devices.active.get_mut(&8).expect("added").blueprint.label = "Neon B".into();
    let mut answers: Vec<(String, u32, Option<u32>)> = Vec::new();
    let mut panicked = String::new();
    let dir = record(&gazedeck, async |g| {
        let ev = g.orchestrator().session.evidence.clone().expect("open");
        let start = |d: u32| g.validation_start(d).expect("starts").episode_id;
        let mut complete = async |id: &str| {
            let r = g.validation_complete(id).await.expect("scores");
            answers.push((r.episode_id.clone(), r.device_id, r.number));
            r
        };
        let (a1, b1) = (start(7), start(8));
        assert_eq!(complete(&b1).await.number, Some(1));
        assert_eq!(complete(&a1).await.number, Some(1));
        let a2 = start(7);
        g.validation_cancel(&a2, "test").expect("cancels");
        let a3 = start(7);
        assert_eq!(complete(&a3).await.number, Some(2));
        ev.emit_journal(JournalEvent::ValidationRejected { episode_id: a3.clone() }).expect("journaled");
        let a4 = start(7);
        assert_eq!(complete(&a4).await.number, Some(3), "a reject shifts nothing");
        let a6 = start(7);
        assert_eq!(complete(&a6).await.number, Some(4));
        panicked = start(7);
        panic_next();
        let err = g.validation_complete(&panicked).await.expect_err("the scoring panicked");
        assert!(err.contains(&panicked), "{err}");
        let a8 = start(7);
        assert_eq!(complete(&a8).await.number, Some(6), "the panicked episode used up 5");
        let b2 = start(8);
        assert_eq!(complete(&b2).await.number, Some(2));
        let a5 = start(7);
        ev.refuse_next_journal_emit_for_tests();
        let refused = complete(&a5).await;
        assert_eq!(refused.number, None, "no Complete row: analysis cannot pair it");
        assert!(refused.warnings.iter().any(|w| w.contains("Journal write failed")), "{:?}", refused.warnings);
    })
    .await;
    let journal = journal_of(&dir);
    for (id, device, number) in &answers {
        assert_eq!(*number, ValidationEpisode::number_of(&journal, *device, id), "{id} on device {device}");
    }
    assert_eq!(answers.len(), 8);
    assert_eq!(ValidationEpisode::number_of(&journal, 7, &panicked), Some(5));
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// Progress is feedback only: an episode with no point ticked and no nod completes, and progress pushed on the same rows changes no score.
#[tokio::test]
async fn progress_never_gates_complete_or_score() {
    let score = |push_progress: bool| async move {
        let base = temp_base("progress-feedback");
        let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
        let mut device = None;
        record(&gazedeck, async |g| {
            let ev: Arc<Recording> = g.orchestrator().session.evidence.clone().expect("open");
            let episode = g.validation_start(7).expect("starts").episode_id;
            look_at_every_target_from(&ev, 7, 1000.0, 0.0, 600.0);
            if push_progress {
                let live = g.orchestrator().devices.active[&7].live_state.clone();
                let (index, surface) = g.orchestrator().active_profile.clone().unwrap().surfaces.validation_surface().map(|(i, s)| (i, s.clone())).unwrap();
                let mut now = std::time::Instant::now();
                for target in surface.validation_targets_mm() {
                    live.lock().gaze_surface = Some(index);
                    live.lock().gaze_mm = Some((target.x_mm, target.y_mm));
                    for _ in 0..40 {
                        let _ = g.live_state_event_at(7, now);
                        now += Duration::from_millis(33);
                    }
                }
                match g.live_state_event_at(7, now) {
                    crate::AppEvent::LiveState { episode: Some(p), .. } => assert!(!p.points_seen.is_empty(), "{p:?}"),
                    _ => panic!("progress expected"),
                }
            } else {
                match g.live_state_event_at(7, std::time::Instant::now()) {
                    crate::AppEvent::LiveState { episode: Some(p), .. } => assert!(p.points_seen.is_empty() && p.shakes == 0 && p.nods == 0),
                    _ => panic!("progress expected"),
                }
            }
            let done: ValidationCompleteResult = g.validation_complete(&episode).await.expect("completes whatever the progress");
            device = Some(serde_json::to_value(&done.device).unwrap());
        })
        .await;
        gazedeck.stop_broadcaster();
        std::fs::remove_dir_all(&base).ok();
        device.expect("scored")
    };
    assert_eq!(score(false).await, score(true).await, "progress feeds no score");
}

/// A recording that lost rows to failed writes is replaced, never validated: device-row and journal failures alike.
#[tokio::test]
async fn validation_start_refused_once_the_disk_refuses_writes() {
    let base = temp_base("start-refused-disk");
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    record(&gazedeck, async |g| {
        let ev: Arc<Recording> = g.orchestrator().session.evidence.clone().expect("a recording is open");
        let ok = g.validation_start(7).expect("starts before any failed write").episode_id;
        g.validation_cancel(&ok, "test").expect("cancels");
        ev.count_write_failures_for_tests(7, 1);
        assert!(ev.write_failures() > 0, "precondition: the fixture counts the device's failure");
        let err = g.validation_start(7).expect_err("a recording that lost rows is refused");
        assert!(err.contains("disk") && err.contains("new recording"), "{err}");
        assert!(!g.orchestrator().session.validation.contains_key(&7), "no episode in flight");
    })
    .await;
    record(&gazedeck, async |g| {
        let ev: Arc<Recording> = g.orchestrator().session.evidence.clone().expect("a recording is open");
        ev.refuse_next_journal_emit_for_tests();
        let _ = g.mark();
        assert!(ev.write_failures() > 0, "precondition: the refused journal emit counts");
        let err = g.validation_start(7).expect_err("a journal failure alone is refused");
        assert!(err.contains("disk"), "{err}");
        assert!(!g.orchestrator().session.validation.contains_key(&7), "no episode in flight");
    })
    .await;
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}
