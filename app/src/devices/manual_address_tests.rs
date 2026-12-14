//! Addresses typed by hand: remembered in `settings.json`, probed by the next process's discovery, forgotten by Remove; against a G3 stand-in on loopback (`MockG3`).

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::config::settings::{read_settings_at, ManualAddress};
use gazedeck_core::device::DeviceType;

use super::reread_tests::{Card, MockG3, SERIAL};
use super::tests::labels::{admit, config, deck, logs, temp, unit, Dir};
use super::TypedAddress;
use crate::{AppEvent, GazeDeck};

fn settings_file(dir: &Dir) -> PathBuf {
    config(dir).join("settings.json")
}

fn remembered(dir: &Dir) -> Vec<ManualAddress> {
    read_settings_at(&settings_file(dir), &dir.0.join("logs")).unwrap_or_else(|e| panic!("{e}")).manual_devices
}

fn write_settings(dir: &Dir, json: &serde_json::Value) {
    std::fs::create_dir_all(config(dir)).unwrap();
    std::fs::write(settings_file(dir), serde_json::to_vec_pretty(json).unwrap()).unwrap();
}

fn remember(dir: &Dir, port: u16, hardware_id: Option<&str>) {
    write_settings(
        dir,
        &serde_json::json!({
            "log_folder": dir.0.join("logs"),
            "manual_devices": [{ "device_type": "tobii_g3", "address": "127.0.0.1", "port": port, "hardware_id": hardware_id }],
        }),
    );
}

async fn served() -> (MockG3, u16) {
    let mock = MockG3::new(None, Card::Empty);
    let port = mock.serve().await;
    (mock, port)
}

async fn discover_nothing_announced(g: &GazeDeck) -> Vec<crate::DeviceStatus> {
    g.discover_from(async { Ok(vec![]) }).await.unwrap_or_else(|e| panic!("{e}"))
}

fn device_logs(seen: &std::sync::Mutex<Vec<AppEvent>>) -> usize {
    seen.lock().unwrap().iter().filter(|e| matches!(e, AppEvent::DeviceLog { .. })).count()
}

#[tokio::test]
async fn an_address_connected_by_hand_is_listed_by_the_next_process() {
    let dir = temp();
    write_settings(&dir, &serde_json::json!({ "log_folder": "/data/study-logs", "active_profile_id": "p1" }));
    let (_mock, port) = served().await;
    let (a, _) = deck(&dir);
    let typed = a.connect_device_manual(DeviceType::TobiiG3, &format!("127.0.0.1:{port}")).await.unwrap_or_else(|e| panic!("{e}"));

    let (b, _) = deck(&dir);
    let listed = discover_nothing_announced(&b).await;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].label, typed.label);
    assert!(b.orchestrator().devices.is_manual(listed[0].device_id), "listed as hand-entered");

    let on_disk: serde_json::Value = serde_json::from_slice(&std::fs::read(settings_file(&dir)).unwrap()).unwrap();
    assert_eq!(on_disk["log_folder"], "/data/study-logs");
    assert_eq!(on_disk["active_profile_id"], "p1");
}

#[tokio::test]
async fn a_unit_typed_at_a_new_address_replaces_its_old_one() {
    let dir = temp();
    let ((_m1, p1), (_m2, p2)) = (served().await, served().await);
    let (g, _) = deck(&dir);
    for port in [p1, p2] {
        g.connect_device_manual(DeviceType::TobiiG3, &format!("127.0.0.1:{port}")).await.unwrap_or_else(|e| panic!("{e}"));
    }
    let one = |port| vec![ManualAddress { device_type: DeviceType::TobiiG3, address: "127.0.0.1".into(), port, hardware_id: Some(SERIAL.into()) }];
    assert_eq!(remembered(&dir), one(p2));
    g.connect_device_manual(DeviceType::TobiiG3, &format!("127.0.0.1:{p2}")).await.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(remembered(&dir), one(p2), "typed twice, kept once");
}

#[tokio::test]
async fn removing_a_hand_entered_device_forgets_its_address() {
    let dir = temp();
    let (mock, port) = served().await;
    let (a, _) = deck(&dir);
    let id = a.connect_device_manual(DeviceType::TobiiG3, &format!("127.0.0.1:{port}")).await.unwrap_or_else(|e| panic!("{e}")).device_id;
    a.forget_device(id).unwrap_or_else(|e| panic!("{e}"));
    assert!(remembered(&dir).is_empty());

    let probes = mock.probes.load(Ordering::SeqCst);
    let (b, _) = deck(&dir);
    assert!(discover_nothing_announced(&b).await.is_empty(), "not listed");
    assert_eq!(mock.probes.load(Ordering::SeqCst), probes, "not probed");

    // An entry the process cannot drop: Remove is refused, the device stays.
    let id = b.connect_device_manual(DeviceType::TobiiG3, &format!("127.0.0.1:{port}")).await.unwrap_or_else(|e| panic!("{e}")).device_id;
    std::fs::write(settings_file(&dir), b"{ not json").unwrap();
    let err = b.forget_device(id).unwrap_err();
    assert!(err.contains("settings.json"), "{err}");
    assert!(b.system_status().devices.iter().any(|d| d.device_id == id), "still listed");
}

/// Another process remembered the unit after this one launched: Remove still forgets it.
#[tokio::test]
async fn remove_forgets_an_address_another_process_remembered() {
    let dir = temp();
    let (_mock, port) = served().await;
    let (a, _) = deck(&dir);
    let (b, _) = deck(&dir);
    b.connect_device_manual(DeviceType::TobiiG3, &format!("127.0.0.1:{port}")).await.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(remembered(&dir).len(), 1);
    let (id, _) = admit(&a, unit(DeviceType::TobiiG3, SERIAL, "127.0.0.1"), false).await;
    a.forget_device(id).unwrap_or_else(|e| panic!("{e}"));
    assert!(remembered(&dir).is_empty());
}

#[tokio::test]
async fn an_unanswered_remembered_address_is_kept_and_quiet() {
    let dir = temp();
    remember(&dir, 1, None);
    let (g, seen) = deck(&dir);
    assert!(discover_nothing_announced(&g).await.is_empty());
    assert_eq!(remembered(&dir).len(), 1, "still remembered");
    assert_eq!(device_logs(&seen), 0, "no toast for a tracker left off");
}

/// A host that never answers costs one browse deadline, not a client timeout: the GUI's 10 s scan keeps its budget.
#[tokio::test]
async fn an_unroutable_remembered_address_costs_one_browse_deadline() {
    let dir = temp();
    write_settings(
        &dir,
        &serde_json::json!({
            "log_folder": dir.0.join("logs"),
            "manual_devices": [{ "device_type": "neon", "address": "192.0.2.1", "port": 8080 }],
        }),
    );
    let (g, _) = deck(&dir);
    let t0 = Instant::now();
    assert!(discover_nothing_announced(&g).await.is_empty());
    assert!(t0.elapsed() < Duration::from_millis(4500), "{:?}", t0.elapsed());
}

#[tokio::test]
async fn remembered_probes_overlap_the_browse() {
    let dir = temp();
    let (mock, port) = served().await;
    remember(&dir, port, Some(SERIAL));
    let (g, _) = deck(&dir);
    let probes = mock.probes.clone();
    let browse = async move {
        let t0 = Instant::now();
        while probes.load(Ordering::SeqCst) == 0 {
            if t0.elapsed() > Duration::from_secs(2) {
                return Err("the browse ended before any remembered probe".to_string());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Ok(vec![])
    };
    let listed = g.discover_from(browse).await.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].hardware_id, SERIAL);
}

/// A lease change put another unit at the remembered address: listed, but it expires like an mDNS find, and the entry stays the typed unit's.
#[tokio::test]
async fn another_unit_at_a_remembered_address_is_not_hand_entered() {
    let dir = temp();
    let (_mock, port) = served().await;
    remember(&dir, port, Some("TG03B-000000000001"));
    let (g, _) = deck(&dir);
    let listed = discover_nothing_announced(&g).await;
    assert_eq!(listed.len(), 1);
    assert!(!g.orchestrator().devices.is_manual(listed[0].device_id));
    assert_eq!(remembered(&dir)[0].hardware_id.as_deref(), Some("TG03B-000000000001"));
}

#[tokio::test]
async fn a_connect_whose_address_cannot_be_saved_still_lists_the_device() {
    let dir = temp();
    std::fs::create_dir_all(config(&dir)).unwrap();
    std::fs::write(settings_file(&dir), b"{ not json").unwrap();
    let (_mock, port) = served().await;
    let (g, seen) = deck(&dir);
    let status = g.connect_device_manual(DeviceType::TobiiG3, &format!("127.0.0.1:{port}")).await.unwrap_or_else(|e| panic!("{e}"));
    assert!(g.system_status().devices.iter().any(|d| d.device_id == status.device_id));
    let warned: Vec<String> = logs(&seen, "WARN").into_iter().filter(|m| m.contains("settings.json")).collect();
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert_eq!(std::fs::read(settings_file(&dir)).unwrap(), b"{ not json");
}

#[test]
fn typed_addresses_take_host_port_and_url_forms() {
    let parse = |vendor, text: &str| {
        let t = TypedAddress::parse(vendor, text).unwrap_or_else(|e| panic!("{text:?}: {e}"));
        (t.host, t.port)
    };
    assert_eq!(parse(DeviceType::Neon, "10.0.0.5"), ("10.0.0.5".into(), 8080));
    assert_eq!(parse(DeviceType::TobiiG3, "10.0.0.5"), ("10.0.0.5".into(), 80));
    assert_eq!(parse(DeviceType::Neon, " 10.0.0.5 "), ("10.0.0.5".into(), 8080));
    assert_eq!(parse(DeviceType::TobiiG3, "10.0.0.5:8081"), ("10.0.0.5".into(), 8081));
    assert_eq!(parse(DeviceType::TobiiG3, "http://10.0.0.5:8080/"), ("10.0.0.5".into(), 8080));
    assert_eq!(parse(DeviceType::TobiiG3, "HTTP://phone.local/live"), ("phone.local".into(), 80));
    assert_eq!(parse(DeviceType::Neon, "HTTP://phone.local/live"), ("phone.local".into(), 8080));
}

#[test]
fn malformed_typed_addresses_are_refused_with_the_reason() {
    let cases = [
        ("", "names no address"),
        ("   ", "names no address"),
        ("http://", "names no address"),
        ("10.0.0.5:0", "port must be a number 1-65535"),
        ("10.0.0.5:65536", "port must be a number 1-65535"),
        ("10.0.0.5:x", "port must be a number 1-65535"),
        ("10.0.0.5:", "port must be a number 1-65535"),
        ("fe80::1", "IPv6 addresses are not supported; type the IPv4 address or host name"),
        ("[::1]:80", "IPv6 addresses are not supported; type the IPv4 address or host name"),
        ("10.0 .0.5", "the address holds a space"),
    ];
    for (text, why) in cases {
        assert_eq!(TypedAddress::parse(DeviceType::Neon, text), Err(why.to_string()), "{text:?}");
    }
}

#[test]
fn a_query_or_fragment_after_the_authority_is_dropped() {
    for text in ["http://10.0.0.5:8081?x=1", "10.0.0.5:8081#a", "://10.0.0.5:8081"] {
        let t = TypedAddress::parse(DeviceType::Neon, text).unwrap_or_else(|e| panic!("{text}: {e}"));
        assert_eq!((t.host.as_str(), t.port), ("10.0.0.5", 8081), "{text}");
    }
}

#[tokio::test]
async fn a_typed_url_connects_and_a_bad_port_is_refused_unremembered() {
    let dir = temp();
    write_settings(&dir, &serde_json::json!({ "log_folder": dir.0.join("logs") }));
    let before = std::fs::read(settings_file(&dir)).unwrap();
    let (g, _) = deck(&dir);
    assert_eq!(
        g.connect_device_manual(DeviceType::TobiiG3, " 127.0.0.1:0 ").await.map(|_| ()),
        Err("Cannot connect to 127.0.0.1:0: port must be a number 1-65535".to_string())
    );
    assert_eq!(
        g.connect_device_manual(DeviceType::TobiiG3, "   ").await.map(|_| ()),
        Err("Cannot connect: names no address".to_string())
    );
    assert_eq!(std::fs::read(settings_file(&dir)).unwrap(), before);
    assert!(g.system_status().devices.is_empty(), "refused address listed");

    let (_mock, port) = served().await;
    g.connect_device_manual(DeviceType::TobiiG3, &format!("http://127.0.0.1:{port}/")).await.unwrap_or_else(|e| panic!("{e}"));
    let kept = remembered(&dir);
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!((kept[0].address.as_str(), kept[0].port), ("127.0.0.1", port));
}

fn listed_remembered(g: &GazeDeck) -> Vec<(u16, Option<String>)> {
    g.system_status().remembered.into_iter().map(|r| (r.port, r.refused)).collect()
}

/// Status lists a remembered address only once a probe of it failed, and never one a listed device holds.
#[tokio::test]
async fn system_status_lists_remembered_addresses_no_device_holds() {
    let dir = temp();
    let (_mock, port) = served().await;
    write_settings(
        &dir,
        &serde_json::json!({
            "log_folder": dir.0.join("logs"),
            "manual_devices": [
                { "device_type": "tobii_g3", "address": "127.0.0.1", "port": 1 },
                { "device_type": "tobii_g3", "address": "127.0.0.1", "port": port },
            ],
        }),
    );
    let (g, _) = deck(&dir);
    assert!(listed_remembered(&g).is_empty(), "not probed yet: no row");
    assert_eq!(discover_nothing_announced(&g).await.len(), 1, "the served unit is listed");
    let rows = g.system_status().remembered;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((rows[0].device_type, rows[0].address.as_str(), rows[0].port, rows[0].refused.as_deref()), (DeviceType::TobiiG3, "127.0.0.1", 1, None));
}

/// A refusal reaches the row, not a toast, at every scan; the address going silent drops the reason.
#[tokio::test]
async fn refused_remembered_probe_reason_reaches_status_not_device_log() {
    use crate::devices::registry::RememberedOutcome;
    let dir = temp();
    remember(&dir, 1, None);
    let (g, seen) = deck(&dir);
    let why = "answers, but GazeDeck cannot use it (No connected DIRECT sensors found in device status); check the tracker type and address, or remove it";
    for _ in 0..2 {
        assert!(g.settle_remembered("127.0.0.1:1", Err(RememberedOutcome::Refused(why.into()))).is_none());
    }
    assert_eq!(listed_remembered(&g), vec![(1, Some(why.to_string()))]);
    assert_eq!(device_logs(&seen), 0, "no toast at launch or later scans");
    discover_nothing_announced(&g).await;
    assert_eq!(listed_remembered(&g), vec![(1, None)], "stopped answering: no stale reason");
    assert_eq!(device_logs(&seen), 0);
}

/// Remove on a remembered row; also when another client (CLI `forget`) already dropped it from the file.
#[tokio::test]
async fn forget_address_drops_the_remembered_entry() {
    let dir = temp();
    remember(&dir, 1, None);
    let (a, _) = deck(&dir);
    let (b, _) = deck(&dir);
    discover_nothing_announced(&a).await;
    discover_nothing_announced(&b).await;
    assert_eq!(listed_remembered(&a), vec![(1, None)]);
    a.forget_address("127.0.0.1", 1).await.unwrap_or_else(|e| panic!("{e}"));
    assert!(remembered(&dir).is_empty());
    assert!(listed_remembered(&a).is_empty());

    // `b` still holds it in memory only.
    assert_eq!(listed_remembered(&b), vec![(1, None)]);
    b.forget_address("127.0.0.1", 1).await.unwrap_or_else(|e| panic!("{e}"));
    assert!(listed_remembered(&b).is_empty(), "row gone");
    let err = b.forget_address("127.0.0.1", 1).await.unwrap_err();
    assert!(err.contains("127.0.0.1:1"), "{err}");
}
