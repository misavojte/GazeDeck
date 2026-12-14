//! `GazeDeck::shutdown` waits for every stopped device to finish, within one bound, after the footer, without hiding a predecessor from an activation; `end_session` does not wait.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::time::Instant;

use super::tests::{add_device, gazedeck_with_a_device, ready_state};
use crate::devices::{DeviceDone, DoneSignal};
use crate::GazeDeck;

/// A GazeDeck whose only device is `id`, its task still running: the test holds the stop it will see and its done signal.
fn gazedeck_with_a_running_device(id: u32) -> (GazeDeck, tokio::sync::oneshot::Receiver<()>, DoneSignal) {
    let base = std::env::temp_dir().join(format!("gazedeck-teardown-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_device(&base, 99, ready_state(), crate::event::null_sink());
    let (stop, signal) = add_device(&gazedeck, id, ready_state());
    (gazedeck, stop, signal)
}

/// The fake task: on its stop, it takes `linger` to finish, then drops its done signal. The flag is set just before the drop.
fn lingering_task(
    stop: tokio::sync::oneshot::Receiver<()>,
    signal: DoneSignal,
    linger: Duration,
) -> Arc<AtomicBool> {
    let finished = Arc::new(AtomicBool::new(false));
    let flag = finished.clone();
    tokio::spawn(async move {
        let _ = stop.await;
        tokio::time::sleep(linger).await;
        flag.store(true, Ordering::SeqCst);
        drop(signal);
    });
    finished
}

#[tokio::test(start_paused = true)]
async fn shutdown_waits_for_every_device_task_to_finish() {
    let (gazedeck, stop, signal) = gazedeck_with_a_running_device(7);
    let finished = lingering_task(stop, signal, Duration::from_millis(200));

    let t0 = Instant::now();
    gazedeck.shutdown().await.expect("nothing to close");
    assert!(finished.load(Ordering::SeqCst), "shutdown returned before the device task finished");
    assert!(t0.elapsed() >= Duration::from_millis(200));
    assert!(!gazedeck.orchestrator().devices.is_stopping(7), "a finished device leaves no handle");
    assert!(!gazedeck.orchestrator().devices.is_stopping(99));

    let t1 = Instant::now();
    gazedeck.shutdown().await.expect("a second shutdown is a no-op");
    assert_eq!(t1.elapsed(), Duration::ZERO, "nothing left to wait for");
}

/// One deadline for all devices, then the broadcaster still goes and the stuck handles stay parked for a later activation.
#[tokio::test(start_paused = true)]
async fn shutdown_gives_up_on_a_stuck_device_after_the_bound() {
    let (gazedeck, _stop7, signal7) = gazedeck_with_a_running_device(7);
    let (_stop8, _signal8) = add_device(&gazedeck, 8, ready_state());
    let (fresh, _fresh_stop, _fresh_signal) = cluster_for(&gazedeck, 7);

    crate::orchestrator::log_tap::start();
    let t0 = Instant::now();
    gazedeck.shutdown().await.expect("the end_session result is returned unchanged");
    let took = t0.elapsed();
    let lines = crate::orchestrator::log_tap::take();
    let warns: Vec<_> = lines
        .iter()
        .filter(|(l, _)| l.starts_with("[WARN]") && l.contains("did not finish shutting down"))
        .collect();
    assert_eq!(warns.len(), 1, "{lines:?}");
    assert!(warns[0].0.contains("[7, 8]"), "{}", warns[0].0);
    assert!(took >= crate::devices::device_done::SHUTDOWN_TEARDOWN_WAIT, "gave up after {took:?}");
    assert!(took < Duration::from_millis(1100), "one deadline for both devices, took {took:?}");
    assert!(gazedeck.orchestrator().broadcast.handle.is_none(), "the broadcaster is dropped anyway");
    assert!(gazedeck.orchestrator().devices.is_stopping(7), "a stuck predecessor stays parked");
    assert!(gazedeck.orchestrator().devices.is_stopping(8));

    // The old task finally ends; the next activation of its id (the claim `activate_device` makes) finds the handle and passes it at once.
    drop(signal7);
    let crate::devices::ActivationOutcome::Claimed { previous } =
        gazedeck.orchestrator().devices.claim_activation(7, fresh)
    else {
        panic!("7 is not active");
    };
    let mut previous = previous.expect("the stuck handle was kept for the next activation");
    let t1 = Instant::now();
    previous.wait().await;
    assert_eq!(t1.elapsed(), Duration::ZERO, "a finished predecessor costs the activation nothing");
}

/// A cluster for `id` as `activate_device` builds one, with its task's ends.
fn cluster_for(
    gazedeck: &GazeDeck,
    id: u32,
) -> (crate::devices::Device, tokio::sync::oneshot::Receiver<()>, DoneSignal) {
    let blueprint = gazedeck.orchestrator().devices.active[&id].blueprint.clone();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let (signal, done_rx) = DeviceDone::pair();
    let device = crate::devices::Device {
        blueprint,
        live_state: Arc::new(parking_lot::Mutex::new(ready_state())),
        stop_tx,
        done_rx,
        clock: Default::default(),
        log: Arc::new(|_: u32, _: &str, _: &str, _| {}),
        scene_lag_us: Default::default(),
        scene_lag_episode: None,
        battery_poll: Default::default(),
    };
    (device, stop_rx, signal)
}

/// An activation of X during the shutdown wait still gets X's predecessor and waits for it; the prune afterwards judges the entry in the map (the new incarnation, stopped again), not the clone shutdown waited on.
#[tokio::test(start_paused = true)]
async fn an_activation_during_the_shutdown_wait_still_waits_for_its_predecessor() {
    let (gazedeck, _stop, old_signal) = gazedeck_with_a_running_device(7);
    let (fresh, _fresh_stop, fresh_signal) = cluster_for(&gazedeck, 7);

    let activation = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let crate::devices::ActivationOutcome::Claimed { previous } =
            gazedeck.orchestrator().devices.claim_activation(7, fresh)
        else {
            panic!("shutdown deactivated 7, so it can be claimed");
        };
        let mut previous = previous.expect("the predecessor is still visible during the shutdown wait");
        assert!(!previous.is_done(), "the old task is still running");
        // The new incarnation is stopped again before the old one ends: its handle is parked, not done.
        assert!(gazedeck.orchestrator().devices.begin_deactivation(7));
        let waited = Instant::now();
        let release = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            drop(old_signal);
        };
        tokio::join!(previous.wait(), release);
        assert!(waited.elapsed() >= Duration::from_millis(100), "the activation waited for its predecessor");
    };
    let (ended, ()) = tokio::join!(gazedeck.shutdown(), activation);
    ended.expect("nothing to close");

    assert!(
        gazedeck.orchestrator().devices.is_stopping(7),
        "the new incarnation's handle is not done and must stay parked"
    );
    drop(fresh_signal);
    gazedeck.shutdown().await.expect("no-op");
    assert!(!gazedeck.orchestrator().devices.is_stopping(7), "pruned once the new incarnation is done");
}

/// A second shutdown racing the first waits for the same devices.
#[tokio::test(start_paused = true)]
async fn a_concurrent_shutdown_waits_with_the_first() {
    let (gazedeck, stop, signal) = gazedeck_with_a_running_device(7);
    let finished = lingering_task(stop, signal, Duration::from_millis(200));

    let t0 = Instant::now();
    let timed = |label: &'static str| {
        let gazedeck = &gazedeck;
        async move {
            gazedeck.shutdown().await.expect(label);
            t0.elapsed()
        }
    };
    let (first, second) = tokio::join!(timed("first"), timed("second"));
    assert!(finished.load(Ordering::SeqCst));
    for took in [first, second] {
        assert!(took >= Duration::from_millis(200), "returned before the device finished: {took:?}");
        assert!(took < Duration::from_millis(1100), "past the bound: {took:?}");
    }
}

/// Stop does not wait for teardown.
#[tokio::test(start_paused = true)]
async fn end_session_does_not_wait_for_device_teardown() {
    let (gazedeck, _stop, _signal) = gazedeck_with_a_running_device(7);
    let t0 = Instant::now();
    gazedeck.end_session().await.expect("nothing to close");
    assert_eq!(t0.elapsed(), Duration::ZERO, "Stop returns at once");
    assert!(gazedeck.orchestrator().devices.is_stopping(7), "the device is still unwinding");
    gazedeck.stop_broadcaster();
}

/// The footer is on disk before shutdown starts waiting on a device. Real time: the recording writers run on threads.
#[tokio::test]
async fn shutdown_writes_the_footer_before_waiting_on_device_teardown() {
    let base = std::env::temp_dir().join(format!("gazedeck-footer-first-{}", uuid::Uuid::new_v4()));
    let gazedeck = Arc::new(gazedeck_with_a_device(&base, 7, ready_state(), crate::event::null_sink()));
    let (_stop, _signal) = add_device(&gazedeck, 8, ready_state());
    // Two labels, two evidence directories.
    gazedeck.orchestrator().devices.active.get_mut(&8).unwrap().blueprint.label = "Neon 8".into();
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("a session is open");

    let t0 = std::time::Instant::now();
    let shutdown = {
        let gazedeck = gazedeck.clone();
        tokio::spawn(async move { gazedeck.shutdown().await })
    };
    while !dir.join("footer.json").is_file() && !shutdown.is_finished() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(dir.join("footer.json").is_file(), "the footer is written");
    assert!(!shutdown.is_finished(), "shutdown is still waiting on device 8 once the footer is on disk");
    shutdown.await.unwrap().expect("past the bound, the recording's result");
    assert!(t0.elapsed() >= crate::devices::device_done::SHUTDOWN_TEARDOWN_WAIT);
    std::fs::remove_dir_all(&base).ok();
}

/// A shutdown while a start waits on a device still connecting cancels the start and returns within the bound.
#[tokio::test]
async fn shutdown_during_a_start_in_flight_returns_within_the_bound() {
    let base = std::env::temp_dir().join(format!("gazedeck-shutdown-start-{}", uuid::Uuid::new_v4()));
    let gazedeck = Arc::new(gazedeck_with_a_device(
        &base,
        99,
        crate::orchestrator::DeviceLiveState::default(),
        crate::event::null_sink(),
    ));
    let (_stop, _signal) = add_device(&gazedeck, 7, crate::orchestrator::DeviceLiveState::default());
    let start = {
        let gazedeck = gazedeck.clone();
        tokio::spawn(async move { gazedeck.start_session(&[7, 99], Some("P01".into()), Duration::from_secs(30)).await })
    };
    while gazedeck.orchestrator().session.starting.is_none() {
        tokio::task::yield_now().await;
    }

    let t0 = std::time::Instant::now();
    gazedeck.shutdown().await.expect("nothing was recorded");
    let took = t0.elapsed();
    assert!(took < Duration::from_millis(1500), "shutdown took {took:?}");
    let started = tokio::time::timeout(Duration::from_secs(2), start).await.expect("the start unwinds").unwrap();
    assert_eq!(started, Err(super::start::START_CANCELLED.into()));
    assert!(gazedeck.active_device_ids().is_empty());
    assert!(!base.exists(), "no session directory");
}

/// A shutdown whose close fails reports it through the stderr
/// queue itself, and the queue has written it before shutdown returns: the GUI
/// calls `process::exit` right after, which kills the queue's writer.
#[tokio::test]
async fn shutdown_error_is_flushed_before_return() {
    let base = std::env::temp_dir().join(format!("gazedeck-close-fails-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_device(&base, 7, ready_state(), crate::event::null_sink());
    gazedeck.start_recording(None).await.expect("recording starts");
    crate::orchestrator::log_tap::start();
    // The next offload from this thread is the recording's teardown: it panics.
    crate::blocking::test_hooks::panic_next();
    let closed = gazedeck.shutdown().await;
    let after = gazedeck_core::logging::stderr_stats();
    let lines = crate::orchestrator::log_tap::take();

    assert!(closed.is_err(), "the close failed");
    let (_, offered_before) = lines
        .iter()
        .find(|(l, _)| l.contains("stopping the recording"))
        .expect("shutdown offered its close error to the stderr queue");
    assert!(
        after.written + after.dropped > *offered_before,
        "shutdown returned before its warning left the queue: {after:?}, warning was line {}",
        offered_before + 1
    );
    std::fs::remove_dir_all(&base).ok();
}

/// Source `Device` skips the re-probe; the refused K stops activation after the predecessor wait.
/// Swap it for another post-wait stop if validation moves before the claim.
fn stuck_predecessor() -> (GazeDeck, tokio::sync::oneshot::Receiver<()>, DoneSignal) {
    let (gazedeck, stop, signal) = gazedeck_with_a_running_device(7);
    gazedeck.deactivate_device(7);
    {
        let mut orch = gazedeck.orchestrator();
        let bp = orch.devices.discovered.get_mut(&7).expect("7 is listed");
        bp.calibration.camera_matrix.fill(0.0);
        bp.calibration.source = gazedeck_core::camera::CalibrationSource::Device;
    }
    (gazedeck, stop, signal)
}

#[tokio::test(start_paused = true)]
async fn activation_waits_for_its_unwinding_predecessor() {
    use crate::devices::device_done::TEARDOWN_WAIT;
    let (gazedeck, _stop, signal) = stuck_predecessor();
    crate::orchestrator::log_tap::start();
    let t0 = Instant::now();
    let fut = gazedeck.activate_device(7);
    tokio::pin!(fut);
    assert!(
        tokio::time::timeout(TEARDOWN_WAIT - Duration::from_secs(1), &mut fut).await.is_err(),
        "activation went past an unwinding predecessor"
    );
    drop(signal);
    let result = fut.await;
    let took = t0.elapsed();
    let lines = crate::orchestrator::log_tap::take();

    let err = result.expect_err("the refused calibration ends the activation");
    assert!(err.contains("calibration rejected"), "{err}");
    assert!(took < TEARDOWN_WAIT, "returned at the bound, not on the done signal: {took:?}");
    assert!(!lines.iter().any(|(l, _)| l.contains("did not finish shutting down")), "{lines:?}");
    assert!(!gazedeck.orchestrator().devices.active.contains_key(&7));
}

#[tokio::test(start_paused = true)]
async fn activation_gives_up_on_a_stuck_predecessor_with_a_warn() {
    use crate::devices::device_done::TEARDOWN_WAIT;
    let (gazedeck, _stop, _signal) = stuck_predecessor();
    crate::orchestrator::log_tap::start();
    let t0 = Instant::now();
    let result = gazedeck.activate_device(7).await;
    let took = t0.elapsed();
    let lines = crate::orchestrator::log_tap::take();

    let err = result.expect_err("the refused calibration ends the activation");
    assert!(err.contains("calibration rejected"), "{err}");
    assert!(took >= TEARDOWN_WAIT, "gave up early: {took:?}");
    let warns: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, (l, _))| {
            l.starts_with("[WARN]") && l.contains("Device 7") && l.contains("did not finish shutting down")
        })
        .map(|(i, _)| i)
        .collect();
    assert_eq!(warns.len(), 1, "{lines:?}");
    let rollback = lines
        .iter()
        .position(|(l, _)| l.contains("Device 7 not activated"))
        .expect("the post-claim path continued to the rollback");
    assert!(warns[0] < rollback, "the wait WARN comes before the rollback: {lines:?}");
    assert!(!gazedeck.orchestrator().devices.active.contains_key(&7));
}
