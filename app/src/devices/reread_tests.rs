//! The activation re-read of a listed G3's calibration (`GazeDeck::reread_calibration`,
//! `reread_replaces`), against a G3 stand-in on loopback (`MockG3`), which
//! `calibration_cache`'s tests share.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gazedeck_core::camera::{CalibrationData, CalibrationMiss, CalibrationSource};
use gazedeck_core::device::{DeviceBlueprint, DeviceType};
use gazedeck_core::logging::DeviceLogFn;

use crate::devices::reread::reread_replaces;
use crate::devices::{CalibrationCache, Device};
use crate::orchestrator::DeviceLiveState;
use crate::GazeDeck;

/// The recording unit every stand-in answers as, and two head units.
pub(crate) const SERIAL: &str = "TG03B-080200004381";
pub(crate) const H1: &str = "TG03H-010100000001";
pub(crate) const H2: &str = "TG03H-010100000002";

/// What the stand-in's SD card holds.
#[derive(Clone, Copy)]
pub(crate) enum Card {
    Empty,
    /// One recording, its calibration with focal length `focal`, made with head unit
    /// `head` (its `meta/HuSerial`; `None` serves no such file).
    Recorded { focal: f64, head: Option<&'static str> },
    /// Two recordings listed, and every request about either never answered: without the
    /// budget the read would take three client timeouts (two `created`, one `http-path`).
    Hangs,
}

/// A G3 stand-in: recording unit [`SERIAL`], attached head unit `head` (`None` answers
/// 404), `card`. `head_hangs` holds the head-unit request unanswered. Counts identity
/// requests (`probes`) and requests left hanging (`hung`).
#[derive(Clone)]
pub(crate) struct MockG3 {
    pub head: Option<&'static str>,
    pub head_hangs: bool,
    pub card: Card,
    pub probes: Arc<AtomicUsize>,
    pub hung: Arc<AtomicUsize>,
    /// `system/battery.level` and `.charging` bodies; `None` answers 404.
    pub battery: Option<(&'static str, &'static str)>,
}

impl MockG3 {
    pub(crate) fn new(head: Option<&'static str>, card: Card) -> Self {
        Self { head, head_hangs: false, card, probes: Arc::default(), hung: Arc::default(), battery: None }
    }

    /// Serve on loopback; the port.
    pub(crate) async fn serve(&self) -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let unit = self.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let unit = unit.clone();
                tokio::spawn(async move {
                    let mut req = Vec::new();
                    let mut byte = [0u8; 1];
                    while !req.ends_with(b"\r\n\r\n") && sock.read_exact(&mut byte).await.is_ok() {
                        req.push(byte[0]);
                    }
                    let head = String::from_utf8_lossy(&req).into_owned();
                    let path = head.split_whitespace().nth(1).unwrap_or_default().to_string();
                    let Some(body) = unit.answer(&path) else {
                        unit.hung.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_secs(3600)).await;
                        return;
                    };
                    let status = if body.is_empty() { "404 Not Found" } else { "200 OK" };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        port
    }

    /// The body for `path`: empty for 404, `None` to hang.
    fn answer(&self, path: &str) -> Option<String> {
        let recording = |focal: f64| {
            format!(
                r#"{{"scenecamera":{{"camera-calibration":{{
                "focal-length":[{focal},916.74],"principal-point":[961.65,514.30],
                "skew":0.0,"radial-distortion":[-0.0511,0.0758,-0.0480],
                "tangential-distortion":[-0.000331,0.0000081]}}}}}}"#
            )
        };
        Some(match (path, self.card) {
            ("/rest/system.recording-unit-serial", _) => {
                self.probes.fetch_add(1, Ordering::SeqCst);
                format!("\"{SERIAL}\"")
            }
            ("/rest/system.version", _) => "\"1.29.0\"".into(),
            ("/rest/system/battery.level", _) => self.battery.map(|b| b.0.to_string()).unwrap_or_default(),
            ("/rest/system/battery.charging", _) => self.battery.map(|b| b.1.to_string()).unwrap_or_default(),
            ("/rest/system.head-unit-serial", _) if self.head_hangs => return None,
            ("/rest/system.head-unit-serial", _) => self.head.map(|h| format!("\"{h}\"")).unwrap_or_default(),
            ("/rest/recordings", Card::Empty) => r#"{"children":[]}"#.into(),
            ("/rest/recordings", Card::Hangs) => r#"{"children":["r1","r2"]}"#.into(),
            ("/rest/recordings", _) => r#"{"children":["r1"]}"#.into(),
            (_, Card::Hangs) if path.starts_with("/rest/recordings/") || path.starts_with("/recordings/") => return None,
            ("/rest/recordings/r1.created", _) => "\"2021-01-02T08:00:00Z\"".into(),
            ("/rest/recordings/r1.http-path", _) => "\"/recordings/r1\"".into(),
            ("/recordings/r1", Card::Recorded { focal, .. }) => recording(focal),
            ("/recordings/r1/meta/HuSerial", Card::Recorded { head: Some(h), .. }) => format!("{h}\n"),
            _ => String::new(),
        })
    }
}

/// A listed G3 at `port` as mDNS spells it (lower case), on `source` for camera unit
/// `camera`: datasheet values, or the guide unit's focal length for `cache`.
pub(crate) fn listed(port: u16, source: CalibrationSource, camera: Option<&str>) -> DeviceBlueprint {
    let mut calibration = CalibrationData::identity();
    calibration.camera_matrix[(0, 0)] = if source == CalibrationSource::Cache { 917.21 } else { 880.0 };
    calibration.camera_matrix[(1, 1)] = 880.0;
    calibration.source = source;
    DeviceBlueprint {
        device_type: DeviceType::TobiiG3,
        device_id_numeric: 5,
        device_id_hardware: SERIAL.to_lowercase(),
        name: format!("Tobii G3 {}", SERIAL.to_lowercase()),
        label: "Tobii G3 1".into(),
        address: "127.0.0.1".into(),
        port,
        calibration,
        configured_gaze_hz: None,
        calibration_miss: (source == CalibrationSource::SpecDefault).then_some(CalibrationMiss::NothingToRead),
        camera_unit_id: camera.map(str::to_string),
        attached_unit_id: camera.map(str::to_string),
    }
}

fn quiet() -> DeviceLogFn {
    Arc::new(|_: u32, _: &str, _: &str, _| {})
}

/// A fresh cache directory per test: tests run in parallel in one process.
pub(crate) fn cache(tag: &str) -> CalibrationCache {
    let dir = std::env::temp_dir().join(format!("gazedeck-reread-{tag}-{}", uuid::Uuid::new_v4()));
    CalibrationCache::at(dir)
}

/// The guide unit's calibration as a kept copy of `head`, in `cache`.
fn keep_copy(cache: &CalibrationCache, head: &str) {
    let mut c = CalibrationData::identity();
    c.camera_matrix[(0, 0)] = 917.21;
    c.source = CalibrationSource::Device;
    cache.store(DeviceType::TobiiG3, head, &c).unwrap();
}

/// `id`'s listed blueprint and what `system_status()` says of it.
fn listed_now(gazedeck: &GazeDeck, id: u32) -> (DeviceBlueprint, CalibrationSource, Option<CalibrationMiss>) {
    let bp = gazedeck.orchestrator().devices.discovered[&id].clone();
    let status = gazedeck.system_status();
    let row = status.devices.iter().find(|d| d.device_id == id).expect("listed");
    (bp, row.calibration_source, row.calibration_miss.clone())
}

/// The remedy the driver gives is true: a unit listed on datasheet values whose card now
/// holds a recording made with its head unit activates on its own calibration, a copy is
/// kept under that head unit, and the status says `device`, no miss.
#[tokio::test]
async fn a_reread_takes_the_units_own_calibration_and_keeps_a_copy() {
    let port = MockG3::new(Some(H1), Card::Recorded { focal: 917.21, head: Some(H1) }).serve().await;
    let gazedeck = GazeDeck::for_tests();
    let id = gazedeck.orchestrator().devices.admit(listed(port, CalibrationSource::SpecDefault, Some(H1)), false);
    let cache = cache("own");
    gazedeck.reread_calibration(id, &quiet(), &cache).await;
    let (bp, source, miss) = listed_now(&gazedeck, id);
    assert_eq!(bp.calibration.source, CalibrationSource::Device);
    assert_eq!(bp.calibration.camera_matrix[(0, 0)], 917.21);
    assert_eq!(bp.camera_unit_id.as_deref(), Some(H1));
    assert_eq!((source, miss), (CalibrationSource::Device, None), "the status shows the re-read");
    assert!(cache.load(DeviceType::TobiiG3, H1).is_some(), "a copy is kept under the head unit");
}

/// Another unit answering at that address now is not this one, and an active device is
/// left alone: its pipeline was built from what is listed.
#[tokio::test]
async fn a_reread_leaves_another_unit_and_an_active_one_alone() {
    let other = MockG3::new(Some(H1), Card::Recorded { focal: 917.21, head: Some(H1) }).serve().await;
    let gazedeck = GazeDeck::for_tests();
    let mut elsewhere = listed(other, CalibrationSource::SpecDefault, None);
    elsewhere.device_id_hardware = "TG03B-000000000009".into();
    let id = gazedeck.orchestrator().devices.admit(elsewhere, false);
    gazedeck.reread_calibration(id, &quiet(), &cache("other")).await;
    let source = gazedeck.orchestrator().devices.discovered[&id].calibration.source;
    assert_eq!(source, CalibrationSource::SpecDefault, "another unit's calibration");

    let own = MockG3::new(Some(H1), Card::Recorded { focal: 917.21, head: Some(H1) }).serve().await;
    let gazedeck = GazeDeck::for_tests();
    let id = gazedeck.orchestrator().devices.admit(listed(own, CalibrationSource::SpecDefault, None), false);
    let (stop_tx, _stop_rx) = tokio::sync::oneshot::channel::<()>();
    let (_done_tx, done_rx) = crate::devices::DeviceDone::pair();
    let device = Device {
        blueprint: listed(own, CalibrationSource::SpecDefault, None),
        live_state: Arc::new(parking_lot::Mutex::new(DeviceLiveState::default())),
        stop_tx,
        done_rx,
        clock: Default::default(),
        log: quiet(),
        scene_lag_us: Default::default(),
        scene_lag_episode: None,
        battery_poll: Default::default(),
    };
    let _ = gazedeck.orchestrator().devices.claim_activation(id, device);
    gazedeck.reread_calibration(id, &quiet(), &cache("active")).await;
    let source = gazedeck.orchestrator().devices.discovered[&id].calibration.source;
    assert_eq!(source, CalibrationSource::SpecDefault, "an active device's calibration");
}

/// A unit listed on H1's kept copy now carries H2 over an empty card: the re-read finds no
/// copy of H2, so datasheet values with the recording remedy replace H1's numbers before
/// anything is built from them, and the status says so.
#[tokio::test]
async fn activation_drops_a_cached_copy_when_the_head_unit_changed() {
    let cache = cache("swapped");
    keep_copy(&cache, H1);
    let port = MockG3::new(Some(H2), Card::Empty).serve().await;
    let gazedeck = GazeDeck::for_tests();
    let id = gazedeck.orchestrator().devices.admit(listed(port, CalibrationSource::Cache, Some(H1)), false);
    gazedeck.reread_calibration(id, &quiet(), &cache).await;
    let (bp, source, miss) = listed_now(&gazedeck, id);
    assert_eq!(bp.calibration.source, CalibrationSource::SpecDefault);
    assert_eq!(bp.calibration.camera_matrix[(0, 0)], 880.0, "the datasheet's, not H1's 917.21");
    assert_eq!(bp.camera_unit_id.as_deref(), Some(H2));
    assert_eq!(bp.calibration_miss, Some(CalibrationMiss::NothingToRead));
    assert_eq!((source, miss), (CalibrationSource::SpecDefault, Some(CalibrationMiss::NothingToRead)));
}

/// A unit listed on its own read is not probed again: no added Start time.
#[tokio::test]
async fn a_unit_on_its_own_read_is_not_probed_again() {
    let unit = MockG3::new(Some(H2), Card::Empty);
    let port = unit.serve().await;
    let gazedeck = GazeDeck::for_tests();
    let id = gazedeck.orchestrator().devices.admit(listed(port, CalibrationSource::Device, Some(H1)), false);
    gazedeck.reread_calibration(id, &quiet(), &cache("own-read")).await;
    assert_eq!(unit.probes.load(Ordering::SeqCst), 0, "no request reached the unit");
    assert_eq!(gazedeck.orchestrator().devices.discovered[&id].calibration.source, CalibrationSource::Device);
}

/// A re-read that cannot name the head unit this time (its serial unread) never replaces a
/// listed copy; it still replaces datasheet values listed for an empty card, today's remedy.
#[tokio::test]
async fn a_reread_without_a_head_serial_keeps_the_listed_copy() {
    let cache = cache("no-head");
    keep_copy(&cache, H1);
    let port = MockG3::new(None, Card::Recorded { focal: 900.0, head: Some(H2) }).serve().await;
    let gazedeck = GazeDeck::for_tests();
    let id = gazedeck.orchestrator().devices.admit(listed(port, CalibrationSource::Cache, Some(H1)), false);
    gazedeck.reread_calibration(id, &quiet(), &cache).await;
    let (bp, source, miss) = listed_now(&gazedeck, id);
    assert_eq!(bp.calibration.source, CalibrationSource::Cache);
    assert_eq!(bp.calibration.camera_matrix[(0, 0)], 917.21);
    assert_eq!(bp.camera_unit_id.as_deref(), Some(H1));
    assert_eq!((source, miss), (CalibrationSource::Cache, None));

    let gazedeck = GazeDeck::for_tests();
    let id = gazedeck.orchestrator().devices.admit(listed(port, CalibrationSource::SpecDefault, Some(H1)), false);
    gazedeck.reread_calibration(id, &quiet(), &cache).await;
    let bp = gazedeck.orchestrator().devices.discovered[&id].clone();
    assert_eq!(bp.calibration.source, CalibrationSource::Device, "an unverified read over an empty card's datasheet");
    assert_eq!(bp.calibration.camera_matrix[(0, 0)], 900.0);
    assert_eq!(bp.camera_unit_id, None);
}

/// Datasheet values listed because the card's recording came from another head unit stay
/// when the re-read cannot name the head unit: one lost GET is no evidence the card changed.
#[tokio::test]
async fn a_reread_without_a_head_serial_keeps_a_head_mismatch() {
    let port = MockG3::new(None, Card::Recorded { focal: 900.0, head: Some(H1) }).serve().await;
    let gazedeck = GazeDeck::for_tests();
    let mut mismatch = listed(port, CalibrationSource::SpecDefault, Some(H2));
    mismatch.calibration_miss = Some(CalibrationMiss::OtherHeadUnit { recorded: H1.into(), attached: H2.into() });
    let id = gazedeck.orchestrator().devices.admit(mismatch, false);
    gazedeck.reread_calibration(id, &quiet(), &cache("mismatch")).await;
    let bp = gazedeck.orchestrator().devices.discovered[&id].clone();
    assert_eq!(bp.calibration.source, CalibrationSource::SpecDefault);
    assert_eq!(bp.calibration.camera_matrix[(0, 0)], 880.0);
    assert_eq!(bp.camera_unit_id.as_deref(), Some(H2));
    assert_eq!(bp.calibration_miss, Some(CalibrationMiss::OtherHeadUnit { recorded: H1.into(), attached: H2.into() }));
}

/// The rule itself: the same unit only; a fresh result naming its camera unit replaces
/// whatever its source; one naming none replaces only datasheet values that say nothing of
/// the head unit.
#[test]
fn the_reread_rule_replaces_only_this_units_better_founded_result() {
    let fresh = |hw: &str, device_type, source, camera: Option<&str>| {
        let mut bp = listed(80, source, camera);
        bp.device_id_hardware = hw.into();
        bp.device_type = device_type;
        bp
    };
    let (g3, dev, cache, spec) =
        (DeviceType::TobiiG3, CalibrationSource::Device, CalibrationSource::Cache, CalibrationSource::SpecDefault);
    let cached = listed(80, cache, Some(H1));
    assert!(reread_replaces(&cached, &fresh(SERIAL, g3, spec, Some(H2))), "another head unit attached");
    assert!(reread_replaces(&cached, &fresh(SERIAL, g3, dev, Some(H1))), "its own read now");
    assert!(!reread_replaces(&cached, &fresh(SERIAL, g3, dev, None)), "an unverified read");
    assert!(!reread_replaces(&cached, &fresh(SERIAL, g3, spec, None)), "head unit unread");
    assert!(!reread_replaces(&cached, &fresh("TG03B-000000000009", g3, dev, Some(H1))), "another unit");
    assert!(!reread_replaces(&cached, &fresh(SERIAL, DeviceType::Neon, dev, Some(H1))), "another model");

    let empty_card = listed(80, spec, Some(H1));
    assert!(reread_replaces(&empty_card, &fresh(SERIAL, g3, dev, None)), "the recording remedy");
    let unknown = listed(80, spec, None);
    assert!(reread_replaces(&unknown, &fresh(SERIAL, g3, dev, None)));
    let mut mismatch = listed(80, spec, Some(H2));
    mismatch.calibration_miss = Some(CalibrationMiss::OtherHeadUnit { recorded: H1.into(), attached: H2.into() });
    assert!(!reread_replaces(&mismatch, &fresh(SERIAL, g3, dev, None)), "head unit unread: one lost GET");
    assert!(reread_replaces(&mismatch, &fresh(SERIAL, g3, dev, Some(H2))), "the recording remedy with these glasses");
}

/// A deck with a profile, a kept copy of H1, and a G3 listed on it at `port`.
fn deck_on_cached_g3(port: u16, cache: CalibrationCache) -> (GazeDeck, u32) {
    keep_copy(&cache, H1);
    let gazedeck = GazeDeck::for_tests().with_calibrations(cache);
    {
        let mut orch = gazedeck.orchestrator();
        orch.active_profile = Some(crate::session::tests::fixture_profile());
        orch.settings.log_folder = std::env::temp_dir().join(format!("gazedeck-reread-{}", uuid::Uuid::new_v4()));
    }
    let id = gazedeck.orchestrator().devices.admit(listed(port, CalibrationSource::Cache, Some(H1)), false);
    (gazedeck, id)
}

/// Wait (at most 5 s) until `counter` exceeds `above`.
async fn until_above(counter: &AtomicUsize, above: usize) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while counter.load(Ordering::SeqCst) <= above {
        assert!(Instant::now() < deadline, "the stand-in was never asked");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// A Start cancelled while the re-read's card read hangs returns `START_CANCELLED` and
/// leaves the listed calibration, miss and camera unit as they were; the next Start
/// probes again.
#[tokio::test]
async fn a_start_cancelled_during_the_reread_leaves_the_listed_calibration() {
    let unit = MockG3::new(Some(H2), Card::Hangs);
    let port = unit.serve().await;
    let (gazedeck, id) = deck_on_cached_g3(port, cache("cancel"));
    let gazedeck = Arc::new(gazedeck);
    let before = gazedeck.orchestrator().devices.discovered[&id].clone();
    for round in 0..2 {
        let probes = unit.probes.load(Ordering::SeqCst);
        let hung = unit.hung.load(Ordering::SeqCst);
        let start = {
            let gazedeck = gazedeck.clone();
            tokio::spawn(async move { gazedeck.start_session(&[id], Some("P01".into()), Duration::from_secs(30)).await })
        };
        until_above(&unit.probes, probes).await;
        until_above(&unit.hung, hung).await;
        gazedeck.cancel_start();
        let outcome = tokio::time::timeout(Duration::from_secs(2), start)
            .await
            .expect("a cancelled start returns at once")
            .unwrap();
        assert_eq!(outcome, Err(crate::session::START_CANCELLED.into()), "round {round}");
        let (after, source, miss) = listed_now(&gazedeck, id);
        assert_eq!(after.calibration.source, before.calibration.source, "round {round}");
        assert_eq!(after.calibration.camera_matrix, before.calibration.camera_matrix, "round {round}");
        assert_eq!(after.calibration_miss, before.calibration_miss, "round {round}");
        assert_eq!(after.camera_unit_id, before.camera_unit_id, "round {round}");
        assert_eq!((source, miss), (CalibrationSource::Cache, None), "round {round}");
        assert!(gazedeck.active_device_ids().is_empty());
    }
}

/// A cached unit whose card read hangs activates within the calibration budget (5 s) plus
/// normal activation time and keeps its own head unit's copy; with the head-unit request
/// hanging too, the probe adds at most its 3 s client timeout, once.
#[tokio::test]
async fn a_hanging_reread_of_a_cached_unit_does_not_delay_start_past_the_budget() {
    for head_hangs in [false, true] {
        let mut unit = MockG3::new(Some(H1), Card::Hangs);
        unit.head_hangs = head_hangs;
        let port = unit.serve().await;
        let (gazedeck, id) = deck_on_cached_g3(port, cache("hang"));
        let started = Instant::now();
        gazedeck.activate_device(id).await.expect("activates");
        let took = started.elapsed();
        gazedeck.deactivate_device(id);
        // Re-read: head-unit GET (3 s when it hangs, joined with identity) plus card budget 5 s.
        let bound = if head_hangs { Duration::from_secs(10) } else { Duration::from_millis(6500) };
        assert!(took < bound, "head hangs {head_hangs}: activation took {took:?}");
        eprintln!("head hangs {head_hangs}: activation took {took:?}");
        let (bp, source, _) = listed_now(&gazedeck, id);
        assert_eq!(bp.calibration.camera_matrix[(0, 0)], 917.21, "head hangs {head_hangs}");
        assert_eq!(bp.camera_unit_id.as_deref(), Some(H1), "head hangs {head_hangs}");
        assert_eq!(source, CalibrationSource::Cache, "head hangs {head_hangs}");
    }
}
