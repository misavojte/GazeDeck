//! The battery's channel-2 latch per device and the discovery tick's reading.

use std::sync::{Arc, Mutex};
use gazedeck_core::camera::CalibrationSource;
use gazedeck_core::device::{Battery, BatteryBand};
use crate::tests::recording_sink;
use crate::{AppEvent, GazeDeck, Orchestrator};
use super::reread_tests::{listed, Card, MockG3};

/// A deck with idle (inactive) Neons `ids` listed, labelled "Neon <id>".
fn deck_with(ids: &[u32]) -> (GazeDeck, Arc<Mutex<Vec<AppEvent>>>) {
    let (sink, seen) = recording_sink();
    let deck = GazeDeck::for_tests_with(Orchestrator::for_tests(), sink);
    for &id in ids {
        let mut bp = listed(0, CalibrationSource::Device, None);
        bp.device_type = gazedeck_core::device::DeviceType::Neon;
        bp.device_id_numeric = id;
        bp.label = format!("Neon {id}");
        deck.orchestrator().devices.discovered.insert(id, bp);
    }
    (deck, seen)
}

/// The battery WARNs seen since the last call, emptied.
fn warns(seen: &Arc<Mutex<Vec<AppEvent>>>) -> Vec<(u32, String)> {
    seen.lock()
        .unwrap()
        .drain(..)
        .filter_map(|e| match e {
            AppEvent::DeviceLog { device_id, level, message, .. } if level == "WARN" => Some((device_id, message)),
            _ => None,
        })
        .collect()
}

fn read(deck: &GazeDeck, id: u32, level_pct: u8, charging: Option<bool>) {
    deck.note_battery(id, Battery { level_pct, charging });
}

/// Once per band worsening; charging silences and clears the latch; a rising level
/// lowers the latch to the band of the level (above 15 % critical becomes low, above 25 % clear),
/// also with `charging: None`; per device.
#[test]
fn low_battery_warns_once_per_band_and_rearms_after_charging() {
    let (deck, seen) = deck_with(&[1, 2, 3]);
    let steps: [(u8, Option<bool>, Option<BatteryBand>); 9] = [
        (14, Some(false), Some(BatteryBand::Low)),
        (13, Some(false), None),
        (9, Some(false), Some(BatteryBand::Critical)),
        (8, Some(true), None),
        (12, Some(false), Some(BatteryBand::Low)),
        (22, Some(false), None),
        (26, Some(false), None),
        (19, Some(false), Some(BatteryBand::Low)),
        (18, Some(false), None),
    ];
    for (level, charging, want) in steps {
        crate::orchestrator::log_tap::start();
        read(&deck, 1, level, charging);
        let stderr: Vec<String> = crate::orchestrator::log_tap::take().into_iter().map(|l| l.0).filter(|l| l.starts_with("[WARN]")).collect();
        let got = warns(&seen);
        // The CLI operator reads it on stderr, not only in the event stream.
        assert_eq!(stderr.len(), got.len(), "{level} %: one stderr WARN per event, got {stderr:?}");
        match want {
            None => assert!(got.is_empty(), "{level} % {charging:?}: no WARN, got {got:?}"),
            Some(band) => {
                assert_eq!(got.len(), 1, "{level} %: one WARN, got {got:?}");
                let (id, msg) = &got[0];
                assert_eq!(*id, 1);
                assert!(msg.contains("Neon 1") && msg.contains("Pupil Neon"), "label and model: {msg}");
                assert!(msg.contains(&format!("{level} %")) && msg.contains("swap"), "level and remedy: {msg}");
                assert_eq!(msg.contains("critical"), band == BatteryBand::Critical, "{msg}");
            }
        }
    }
    // A second device has its own latch.
    read(&deck, 2, 14, None);
    assert_eq!(warns(&seen).iter().map(|w| w.0).collect::<Vec<_>>(), [2]);
    // A Neon (charging never reported) charging unseen from 9 % past 15 % is not told it is low.
    let mut n = 0;
    for level in [9, 16, 26] {
        read(&deck, 3, level, None);
        n += warns(&seen).len();
    }
    assert_eq!(n, 1, "9 % warns, 16 % and 26 % do not");
    assert_eq!(
        deck.system_status().devices.iter().find(|d| d.device_id == 3).and_then(|d| d.battery).map(|b| (b.level_pct, b.band)),
        Some((26, BatteryBand::Ok))
    );
}

/// A first reading already critical is one WARN, as critical, not low then critical.
#[test]
fn first_battery_reading_already_critical_warns_once() {
    let (deck, seen) = deck_with(&[4]);
    read(&deck, 4, 7, None);
    let got = warns(&seen);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].1.contains("7 %") && got[0].1.contains("critical"), "{}", got[0].1);
}

/// The discovery tick's ping of an idle device carries its battery onto
/// `DeviceStatus`; a later failed read keeps it (band unchanged, age grows).
#[tokio::test]
async fn discovery_ping_carries_battery_onto_device_status() {
    let mut unit = MockG3::new(None, Card::Empty);
    unit.battery = Some(("0.14", "false"));
    let port = unit.serve().await;
    let (deck, seen) = deck_with(&[]);
    deck.orchestrator().devices.discovered.insert(5, listed(port, CalibrationSource::Device, None));
    let battery = |deck: &GazeDeck| deck.system_status().devices.iter().find(|d| d.device_id == 5).and_then(|d| d.battery);
    assert_eq!(battery(&deck), None, "never read: null");

    deck.ping_inactive().await;
    let b = battery(&deck).expect("the ping's reading is on the status");
    assert_eq!((b.level_pct, b.charging, b.band), (14, Some(false), BatteryBand::Low));
    assert_eq!(warns(&seen).len(), 1, "a first low reading warns");

    // The unit stops reporting its battery: the reading stays.
    let mut mute = MockG3::new(None, Card::Empty);
    mute.battery = None;
    let mute_port = mute.serve().await;
    deck.orchestrator().devices.discovered.get_mut(&5).unwrap().port = mute_port;
    deck.ping_inactive().await;
    let kept = battery(&deck).expect("a failed read keeps the last reading");
    assert_eq!((kept.level_pct, kept.band), (14, BatteryBand::Low));
    assert!(warns(&seen).is_empty());
}

/// The step itself: `activate_device` alone reads the activated device's battery onto its status and through the channel-2 latch. Real loopback I/O, no paused clock: the 30 s cadence, stop and in-flight cases are `session::battery_tests` over the same `BatteryPoll::run`.
#[tokio::test]
async fn activation_reads_the_battery() {
    let mut unit = MockG3::new(None, Card::Empty);
    unit.battery = Some(("0.14", "false"));
    let port = unit.serve().await;
    let (deck, seen) = deck_with(&[]);
    let id = {
        let mut orch = deck.orchestrator();
        orch.active_profile = Some(crate::config::StudyProfile {
            bcast_host: "127.0.0.1".into(),
            bcast_port: 0,
            ..crate::config::StudyProfile::default()
        });
        orch.settings.log_folder = std::env::temp_dir().join(format!("gazedeck-battery-{}", uuid::Uuid::new_v4()));
        orch.devices.admit(listed(port, CalibrationSource::Device, None), false)
    };
    let battery = |deck: &GazeDeck| deck.system_status().devices.iter().find(|d| d.device_id == id).and_then(|d| d.battery);
    assert_eq!(battery(&deck), None, "nothing read before activation");

    deck.activate_device(id).await.expect("activates");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let b = loop {
        if let Some(b) = battery(&deck) {
            break b;
        }
        assert!(std::time::Instant::now() < deadline, "activation never read the battery");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    };
    deck.deactivate_device(id);
    assert_eq!((b.level_pct, b.charging, b.band), (14, Some(false), BatteryBand::Low));
    let w = warns(&seen);
    let battery_warns: Vec<_> = w.iter().filter(|(_, m)| m.contains("battery 14 %")).collect();
    assert_eq!(battery_warns.len(), 1, "one low WARN from the activation's read: {w:?}");
    assert_eq!(battery_warns[0].0, id);
}

/// Status of one reading `age_s` old, through `PowerEntry::view` (the one constructor).
fn viewed_at(level_pct: u8, charging: Option<bool>, age_s: u64) -> crate::BatteryStatus {
    let mut e = super::power_entry::PowerEntry::new(Battery { level_pct, charging });
    e.read_at = tokio::time::Instant::now() - std::time::Duration::from_secs(age_s);
    e.view()
}

/// A charging tracker read within 2 poll periods (60 s) is not running down: no care asked.
#[tokio::test(start_paused = true)]
async fn battery_charging_fresh_needs_no_care() {
    tokio::time::advance(std::time::Duration::from_secs(600)).await;
    for age in [10, 60] {
        let b = viewed_at(8, Some(true), age);
        assert_eq!((b.band, b.age_s, b.warns), (BatteryBand::Critical, age, false), "8 % charging, {age} s old");
    }
    assert!(!viewed_at(14, Some(true), 30).warns, "low and charging, fresh");
    assert!(!viewed_at(80, Some(false), 5).warns, "ok band never warns");
}

/// Stale = older than 2 poll periods (60 s); a charging low reading warns exactly when stale.
#[tokio::test(start_paused = true)]
async fn battery_reading_is_stale_after_two_poll_periods() {
    tokio::time::advance(std::time::Duration::from_secs(600)).await;
    let at_60 = viewed_at(8, Some(true), 60);
    assert_eq!((at_60.stale, at_60.warns), (false, false), "60 s: fresh");
    let at_61 = viewed_at(8, Some(true), 61);
    assert_eq!((at_61.stale, at_61.warns), (true, true), "61 s: stale, charging no longer trusted");
    assert!(viewed_at(80, Some(false), 61).stale && !viewed_at(80, Some(false), 61).warns, "ok band: stale, no care");
}

/// A charging reading older than 60 s warns like an unplugged one: the cable may be gone.
#[tokio::test(start_paused = true)]
async fn stale_charging_low_battery_warns() {
    tokio::time::advance(std::time::Duration::from_secs(600)).await;
    let b = viewed_at(8, Some(true), 61);
    assert_eq!((b.band, b.age_s, b.warns), (BatteryBand::Critical, 61, true));
    assert!(viewed_at(8, Some(true), 120).warns);
    assert!(viewed_at(14, Some(false), 0).warns, "not charging, low");
    assert!(viewed_at(14, None, 0).warns, "charging unknown, low");
}
