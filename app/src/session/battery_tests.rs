//! The active battery poll's lifetime, its commits and its journal rows.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gazedeck_core::device::{Battery, BatteryBand, DriverError};
use gazedeck_core::error::NetworkError;
use gazedeck_core::recording::JournalEvent;

use super::tests::{add_device, gazedeck_with_a_device, gazedeck_with_a_streaming_device, journal_of, ready_state};
use crate::devices::battery_poll::BatteryPoll;
use crate::GazeDeck;

fn temp_base(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("gazedeck-battery-{tag}-{}", uuid::Uuid::new_v4()))
}

/// List active device `id` in `discovered` too, as an activation leaves it, so the status shows it.
fn list(deck: &GazeDeck, id: u32) {
    let mut orch = deck.orchestrator();
    let bp = orch.devices.active[&id].blueprint.clone();
    orch.devices.discovered.insert(id, bp);
}

fn battery(level_pct: u8) -> Battery {
    Battery { level_pct, charging: None }
}

/// A poll of device `id`'s current activation whose ping counts into `pings` and answers `answer`.
fn poll(
    deck: &GazeDeck,
    id: u32,
    pings: &Arc<AtomicUsize>,
    answer: impl Fn(usize) -> Result<Option<Battery>, DriverError> + Send + Sync + 'static,
) -> tokio::task::JoinHandle<()> {
    let (blueprint, clock) = {
        let orch = deck.orchestrator();
        let d = &orch.devices.active[&id];
        (d.blueprint.clone(), d.clock.clone())
    };
    let pings = pings.clone();
    let answer = Arc::new(answer);
    deck.spawn_battery_poll(BatteryPoll { device_id: id, blueprint, clock }, move |_| {
        let n = pings.fetch_add(1, Ordering::SeqCst);
        let answer = answer.clone();
        async move { answer(n) }
    })
}

fn shown(deck: &GazeDeck, id: u32) -> Option<crate::status::BatteryStatus> {
    deck.system_status().devices.iter().find(|d| d.device_id == id).and_then(|d| d.battery)
}

fn battery_rows(dir: &std::path::Path) -> Vec<(u32, u8)> {
    journal_of(dir)
        .into_iter()
        .filter_map(|r| match r.row {
            JournalEvent::BatteryReading { device_id, level_pct, .. } => Some((device_id, level_pct)),
            _ => None,
        })
        .collect()
}

/// Yield until `done` holds; the poll task runs between yields on this single-threaded runtime.
async fn until(mut done: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if done() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("condition not reached");
}

/// No read after deactivate. The deck is held by value, as the Tauri shell holds it.
#[tokio::test(start_paused = true)]
async fn battery_poll_stops_when_its_activation_ends() {
    let deck: GazeDeck = gazedeck_with_a_streaming_device(&temp_base("stops"), 7);
    list(&deck, 7);
    let pings = Arc::new(AtomicUsize::new(0));
    let task = poll(&deck, 7, &pings, |_| Ok(Some(battery(50))));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(pings.load(Ordering::SeqCst), 1, "read at activation");
    deck.deactivate_device(7);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(task.is_finished(), "the poll is aborted with its activation, not at its next tick");
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert_eq!(pings.load(Ordering::SeqCst), 1, "no read after deactivate");
}

/// A poll spawned for an activation that already ended (its `start_driver` returned
/// after a Stop and a new Start) is aborted at once and never takes the newer activation's place:
/// the newer poll still ends with its own activation.
#[tokio::test(start_paused = true)]
async fn late_poll_of_an_ended_activation_is_aborted_and_keeps_the_newer_handle() {
    let deck = gazedeck_with_a_streaming_device(&temp_base("late"), 7);
    list(&deck, 7);
    let (blueprint, old_clock) = {
        let orch = deck.orchestrator();
        (orch.devices.active[&7].blueprint.clone(), orch.devices.active[&7].clock.clone())
    };
    deck.deactivate_device(7);
    let _newer = add_device(&deck, 7, ready_state());
    let pings = Arc::new(AtomicUsize::new(0));
    let newer = poll(&deck, 7, &pings, |_| Ok(Some(battery(50))));
    let late = deck.spawn_battery_poll(BatteryPoll { device_id: 7, blueprint, clock: old_clock }, |_| async { Ok(Some(battery(9))) });
    assert!(late.await.expect_err("aborted").is_cancelled(), "the late poll is aborted at once");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(shown(&deck, 7).map(|b| b.level_pct), Some(50));
    assert!(!newer.is_finished());
    deck.deactivate_device(7);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(newer.is_finished(), "the newer poll's handle was kept, so it ends with its activation");
}

/// Activation plus 95 s is 4 reads (0, 30, 60, 90 s); none after deactivate; a
/// reactivation within 5 s runs one poll (61 s: 3 reads, not 5).
#[tokio::test(start_paused = true)]
async fn battery_poll_reads_every_30s_and_a_quick_reactivation_runs_one() {
    let deck = gazedeck_with_a_streaming_device(&temp_base("cadence"), 7);
    list(&deck, 7);
    let pings = Arc::new(AtomicUsize::new(0));
    let _first = poll(&deck, 7, &pings, |_| Ok(Some(battery(50))));
    tokio::time::sleep(Duration::from_secs(95)).await;
    assert_eq!(pings.load(Ordering::SeqCst), 4);
    deck.deactivate_device(7);
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert_eq!(pings.load(Ordering::SeqCst), 4, "no read after deactivate");

    let _second = add_device(&deck, 7, ready_state());
    let _second_poll = poll(&deck, 7, &pings, |_| Ok(Some(battery(50))));
    tokio::time::sleep(Duration::from_secs(10)).await;
    deck.deactivate_device(7);
    tokio::time::sleep(Duration::from_secs(4)).await;
    let _third = add_device(&deck, 7, ready_state());
    let before = pings.load(Ordering::SeqCst);
    let _third_poll = poll(&deck, 7, &pings, |_| Ok(Some(battery(50))));
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(pings.load(Ordering::SeqCst) - before, 3, "only the new activation's poll reads");
}

/// A ping still in flight when its activation ends commits nothing, though a new
/// activation of the same id is live by then: no reading, no WARN, no journal row.
#[tokio::test]
async fn battery_ping_in_flight_across_reactivation_commits_nothing() {
    let base = temp_base("in-flight");
    let (sink, seen) = crate::tests::recording_sink();
    let deck = gazedeck_with_a_device(&base, 7, ready_state(), sink);
    list(&deck, 7);
    deck.start_recording(None).await.expect("recording starts");
    let dir = deck.session_dir().expect("open");

    let gate = Arc::new(tokio::sync::Notify::new());
    let (old_blueprint, old_clock) = {
        let orch = deck.orchestrator();
        (orch.devices.active[&7].blueprint.clone(), orch.devices.active[&7].clock.clone())
    };
    let in_flight = Arc::new(AtomicUsize::new(0));
    let old = {
        let (gate, in_flight) = (gate.clone(), in_flight.clone());
        // Not through `spawn_battery_poll` (its handle would abort this poll at the deactivation): the ping has returned when the activation ends, so the clock check under the commit lock alone must refuse it.
        let ping = move |_| {
            let (gate, in_flight) = (gate.clone(), in_flight.clone());
            async move {
                in_flight.fetch_add(1, Ordering::SeqCst);
                gate.notified().await;
                Ok(Some(battery(9)))
            }
        };
        let poll = BatteryPoll { device_id: 7, blueprint: old_blueprint, clock: old_clock };
        tokio::spawn(poll.run(deck.orchestrator.clone(), deck.sink(), ping))
    };
    until(|| in_flight.load(Ordering::SeqCst) == 1).await;
    deck.deactivate_device(7);
    let _new = add_device(&deck, 7, ready_state());
    let pings = Arc::new(AtomicUsize::new(0));
    let _new_poll = poll(&deck, 7, &pings, |_| Ok(Some(battery(50))));
    until(|| shown(&deck, 7).is_some()).await;
    gate.notify_one();
    // Bound turns a broken clock check (old poll re-pinging on its 30 s tick) into a failure, not a hang.
    tokio::time::timeout(Duration::from_secs(10), old)
        .await
        .expect("old activation's poll did not end within 10 s: its commit was not refused")
        .expect("the old poll task did not panic");

    assert_eq!(shown(&deck, 7).map(|b| b.level_pct), Some(50), "only the new activation's reading");
    let warned = seen.lock().unwrap().iter().any(|e| matches!(e, crate::AppEvent::DeviceLog { level, .. } if level == "WARN"));
    assert!(!warned, "the old 9 % reading warned nobody");
    deck.stop_recording().await.expect("stops");
    assert_eq!(battery_rows(&dir), [(7, 50)]);
    std::fs::remove_dir_all(&base).ok();
}

/// A failed active read keeps the last reading (band unchanged, age grows) and
/// journals nothing.
#[tokio::test]
async fn failed_active_poll_keeps_last_battery_with_growing_age() {
    let base = temp_base("failed");
    let deck = gazedeck_with_a_streaming_device(&base, 7);
    list(&deck, 7);
    deck.start_recording(None).await.expect("recording starts");
    let dir = deck.session_dir().expect("open");
    tokio::time::pause();
    let pings = Arc::new(AtomicUsize::new(0));
    let _poll = poll(&deck, 7, &pings, |n| match n {
        0 => Ok(Some(battery(8))),
        _ => Err(DriverError::Unreachable(NetworkError::Payload("connection refused".into()))),
    });
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(pings.load(Ordering::SeqCst), 3, "read, then two failed ticks");
    let b = shown(&deck, 7).expect("the reading stays");
    assert_eq!((b.level_pct, b.band), (8, BatteryBand::Critical));
    assert!(b.age_s >= 60, "its age grows: {}", b.age_s);
    tokio::time::resume();
    deck.stop_recording().await.expect("stops");
    assert_eq!(battery_rows(&dir), [(7, 8)], "one poll row, not three");
    std::fs::remove_dir_all(&base).ok();
}

/// At start one row per active device with a reading, after every
/// `SceneLagInForce` row; then one per poll reading of a registered device; none for a device
/// activated after Start, none after the stop.
#[tokio::test]
async fn battery_rows_are_journalled_at_start_and_per_poll() {
    let base = temp_base("rows");
    let deck = gazedeck_with_a_streaming_device(&base, 7);
    let _nine = add_device(&deck, 9, ready_state());
    deck.orchestrator().devices.active.get_mut(&9).unwrap().blueprint.label = "Neon B".into();
    for id in [7, 9] {
        list(&deck, id);
        deck.orchestrator().devices.note_battery(id, battery(60 + u8::try_from(id).unwrap()));
    }
    // The readings are 5 s old at Start: the start rows carry that age, the poll row 0.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(5)).await;
    tokio::time::resume();
    deck.start_recording(None).await.expect("recording starts");
    let dir = deck.session_dir().expect("open");

    let pings = Arc::new(AtomicUsize::new(0));
    let _seven = poll(&deck, 7, &pings, |_| Ok(Some(battery(53))));
    until(|| shown(&deck, 7).map(|b| b.level_pct) == Some(53)).await;
    // Activated after Start (as a test registry insert: `activate_device` refuses while recording).
    let _eight = add_device(&deck, 8, ready_state());
    deck.orchestrator().devices.active.get_mut(&8).unwrap().blueprint.label = "Neon C".into();
    list(&deck, 8);
    let _eight_poll = poll(&deck, 8, &pings, |_| Ok(Some(battery(40))));
    until(|| shown(&deck, 8).is_some()).await;
    deck.stop_recording().await.expect("stops");
    // A reading after the stop: no row, and no write into a finished journal.
    let _after = poll(&deck, 7, &pings, |_| Ok(Some(battery(52))));
    until(|| shown(&deck, 7).map(|b| b.level_pct) == Some(52)).await;

    let kinds: Vec<String> = journal_of(&dir)
        .into_iter()
        .map(|r| match r.row {
            JournalEvent::SceneLagInForce { device_id, .. } => format!("lag {device_id}"),
            JournalEvent::BatteryReading { device_id, level_pct, .. } => format!("battery {device_id} {level_pct}"),
            other => format!("{other:?}"),
        })
        .collect();
    let lags = kinds.iter().filter(|k| k.starts_with("lag")).count();
    assert_eq!(lags, 2, "{kinds:?}");
    assert!(kinds[..2].iter().all(|k| k.starts_with("lag")), "the lag rows come first: {kinds:?}");
    let mut start: Vec<&String> = kinds[2..4].iter().collect();
    start.sort();
    assert_eq!(start, ["battery 7 67", "battery 9 69"], "{kinds:?}");
    assert_eq!(&kinds[4..], ["battery 7 53"], "one poll row, none for device 8 or after the stop: {kinds:?}");
    let ages: Vec<(u8, u64)> = journal_of(&dir)
        .into_iter()
        .filter_map(|r| match r.row {
            JournalEvent::BatteryReading { level_pct, age_s, .. } => Some((level_pct, age_s)),
            _ => None,
        })
        .collect();
    assert!(ages.iter().filter(|(l, _)| *l != 53).all(|(_, a)| *a >= 5), "start rows carry the reading's age: {ages:?}");
    assert!(ages.iter().filter(|(l, _)| *l == 53).all(|(_, a)| *a == 0), "the poll row is fresh: {ages:?}");
    std::fs::remove_dir_all(&base).ok();
}

/// A refused `BatteryReading` write leaves the recording published, the poll
/// polling and the status updated, and the stop writes the footer.
#[tokio::test]
async fn battery_row_write_failure_keeps_recording_and_poller() {
    let base = temp_base("write-failure");
    let deck = gazedeck_with_a_streaming_device(&base, 7);
    list(&deck, 7);
    deck.start_recording(None).await.expect("recording starts");
    let dir = deck.session_dir().expect("open");
    deck.orchestrator().session.battery_journal_fails = true;
    tokio::time::pause();
    let pings = Arc::new(AtomicUsize::new(0));
    let _poll = poll(&deck, 7, &pings, |n| Ok(Some(battery(50 - u8::try_from(n).unwrap()))));
    tokio::time::sleep(Duration::from_secs(31)).await;
    assert_eq!(pings.load(Ordering::SeqCst), 2, "the poll goes on");
    assert_eq!(shown(&deck, 7).map(|b| b.level_pct), Some(49), "the next tick still updates the status");
    assert!(deck.session_dir().is_some(), "the recording is still published");
    tokio::time::resume();
    deck.stop_recording().await.expect("stops");
    assert!(dir.join("footer.json").exists(), "the stop writes the footer");
    assert!(battery_rows(&dir).is_empty());
    std::fs::remove_dir_all(&base).ok();
}

/// A poll that cloned the `Arc<Recording>` just before the stop writes into a
/// finalised journal. That refusal is the stop, not a failure: no row and no channel-3 WARN. A
/// real refusal (the `fail` seam) still logs exactly one WARN.
#[tokio::test]
async fn battery_row_after_stop_is_silent_and_a_refused_write_warns() {
    let base = temp_base("after-stop");
    let deck = gazedeck_with_a_streaming_device(&base, 7);
    list(&deck, 7);
    deck.start_recording(None).await.expect("recording starts");
    let dir = deck.session_dir().expect("open");
    let recording = deck.orchestrator().session.evidence.clone().expect("published");
    deck.stop_recording().await.expect("stops");

    crate::orchestrator::log_tap::start();
    crate::devices::battery_poll::journal_battery(&recording, 7, battery(40), 0, false);
    let after_stop = crate::orchestrator::log_tap::take();
    assert!(after_stop.is_empty(), "a write after the stop is silent: {after_stop:?}");

    crate::orchestrator::log_tap::start();
    crate::devices::battery_poll::journal_battery(&recording, 7, battery(40), 0, true);
    let refused: Vec<String> = crate::orchestrator::log_tap::take().into_iter().map(|(l, _)| l).collect();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(refused[0].starts_with("[WARN] Journal write failed") && refused[0].contains("device 7"), "{refused:?}");

    drop(recording);
    assert!(battery_rows(&dir).is_empty(), "no row after the stop");
    std::fs::remove_dir_all(&base).ok();
}
