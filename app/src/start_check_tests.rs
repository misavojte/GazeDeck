use super::*;
use crate::status::BatteryStatus;
use gazedeck_core::device::DeviceType;

fn device(label: &str) -> DeviceStatus {
    DeviceStatus {
        device_id: 1,
        name: "Neon".into(),
        label: label.into(),
        hardware_id: "hw".into(),
        address: "192.0.2.1".into(),
        port: 8080,
        active: false,
        device_type: DeviceType::Neon,
        reachable: true,
        unreachable_for_s: None,
        manual: false,
        calibration_source: CalibrationSource::Device,
        calibration_miss: None,
        battery: None,
    }
}

fn broadcaster(running: bool, clients: usize) -> BroadcasterStatus {
    BroadcasterStatus {
        running,
        error: None,
        host: "127.0.0.1".into(),
        port: 8765,
        throughput: 0,
        client_count: clients,
        echo_count: 0,
        last_pong_rtt_ms: None,
        inbound_without_session: 0,
        echoing_clients: 0,
        consumer_lagged: 0,
        c_rt_ms_last: None,
        c_rt_ms_mean: None,
        c_rt_ms_max: None,
    }
}

fn profile_with_tags(n: u32) -> StudyProfile {
    let square = |x: f32| {
        vec![
            nalgebra::Point2::new(x, 0.0),
            nalgebra::Point2::new(x + 20.0, 0.0),
            nalgebra::Point2::new(x + 20.0, 20.0),
            nalgebra::Point2::new(x, 20.0),
        ]
    };
    let surface = gazedeck_core::surface::Surface {
        tag_layouts: (0..n).map(|i| (i, square(i as f32 * 50.0))).collect(),
        ..Default::default()
    };
    StudyProfile { surfaces: gazedeck_core::surface::SurfaceSet::single(surface), ..Default::default() }
}

/// Every check passes: one tracker, a name, room on disk, a consumer.
fn facts() -> StartFacts {
    StartFacts {
        profile: Some(profile_with_tags(2)),
        devices: vec![device("A")],
        broadcaster: broadcaster(true, 1),
        records: true,
        validates: true,
        label: "P01".into(),
        recorded_labels: vec![],
        other_format: vec![],
        free_disk: Some(read(LOW_DISK_BYTES, false)),
    }
}

fn read(bytes: u64, log_folder_missing: bool) -> FreeDisk {
    FreeDisk { bytes, measured_dir: "/media/lab/STICK".into(), log_folder_missing }
}

fn levels(f: &StartFacts) -> Vec<(StartLevel, StartFact)> {
    check_start(f).checks.into_iter().map(|c| (c.level, c.fact)).collect()
}

fn find(f: &StartFacts, pick: impl Fn(&StartFact) -> bool) -> Vec<(StartLevel, StartFact)> {
    levels(f).into_iter().filter(|(_, fact)| pick(fact)).collect()
}

fn battery(level_pct: u8, band: BatteryBand, charging: Option<bool>) -> Option<BatteryStatus> {
    let s = BatteryStatus::of(gazedeck_core::device::Battery { level_pct, charging }, 3);
    assert_eq!(s.band, band, "helper band matches level");
    Some(s)
}

#[test]
fn each_rule_sets_its_level() {
    use StartLevel::{Block, Ok, Warn};
    let all_ok = check_start(&facts());
    assert!(!all_ok.blocked);
    assert!(all_ok.checks.iter().all(|c| c.level == Ok), "{all_ok:?}");
    assert_eq!(all_ok.checks.len(), 5, "tags, trackers, name, disk, consumer");

    // Tags and profile.
    let mut f = facts();
    f.profile = None;
    assert_eq!(find(&f, |x| matches!(x, StartFact::NoProfileTags)), vec![(Block, StartFact::NoProfileTags)]);
    assert!(check_start(&f).blocked);
    f.profile = Some(profile_with_tags(0));
    assert!(check_start(&f).blocked);
    assert_eq!(find(&facts(), |x| matches!(x, StartFact::Tags { .. })), vec![(Ok, StartFact::Tags { count: 2 })]);

    // Trackers: count from rows; every unreachable label in one block.
    let mut f = facts();
    f.devices.clear();
    assert_eq!(find(&f, |x| matches!(x, StartFact::NoTracker)), vec![(Block, StartFact::NoTracker)]);
    let mut f = facts();
    f.devices = vec![device("A"), device("B"), device(""), device("D")];
    f.devices[1].reachable = false;
    f.devices[2].reachable = false;
    assert_eq!(
        find(&f, |x| matches!(x, StartFact::Unreachable { .. } | StartFact::Trackers { .. })),
        vec![(Block, StartFact::Unreachable { labels: vec!["B".into(), "Neon".into()] })]
    );
    f.devices.iter_mut().for_each(|d| d.reachable = true);
    assert_eq!(find(&f, |x| matches!(x, StartFact::Trackers { .. })), vec![(Ok, StartFact::Trackers { count: 4 })]);

    // Datasheet: one warn per tracker, with its miss.
    let mut f = facts();
    f.devices = vec![device("A"), device("B")];
    for d in &mut f.devices {
        d.calibration_source = CalibrationSource::SpecDefault;
    }
    f.devices[1].calibration_miss = Some(CalibrationMiss::NothingToRead);
    assert_eq!(
        find(&f, |x| matches!(x, StartFact::Datasheet { .. })),
        vec![
            (Warn, StartFact::Datasheet { label: "A".into(), miss: None }),
            (Warn, StartFact::Datasheet { label: "B".into(), miss: Some(CalibrationMiss::NothingToRead) }),
        ]
    );
    assert!(!check_start(&f).blocked);

    // Battery: low or critical and not charging warns; charging, ok band, unread: none.
    let mut f = facts();
    f.devices = vec![device("low"), device("crit"), device("charging"), device("ok"), device("unread"), device("unknown"), device("stale")];
    f.devices[6].battery = Some(BatteryStatus::of(gazedeck_core::device::Battery { level_pct: 8, charging: Some(true) }, 120));
    f.devices[0].battery = battery(15, BatteryBand::Low, Some(false));
    f.devices[1].battery = battery(5, BatteryBand::Critical, None);
    f.devices[2].battery = battery(5, BatteryBand::Critical, Some(true));
    f.devices[3].battery = battery(80, BatteryBand::Ok, Some(false));
    f.devices[5].battery = battery(18, BatteryBand::Low, None);
    assert_eq!(
        find(&f, |x| matches!(x, StartFact::Battery { .. })),
        vec![
            (Warn, StartFact::Battery { label: "low".into(), level_pct: 15, band: BatteryBand::Low }),
            (Warn, StartFact::Battery { label: "crit".into(), level_pct: 5, band: BatteryBand::Critical }),
            (Warn, StartFact::Battery { label: "unknown".into(), level_pct: 18, band: BatteryBand::Low }),
            (Warn, StartFact::Battery { label: "stale".into(), level_pct: 8, band: BatteryBand::Critical }),
        ]
    );

    // Validation off warns.
    let mut f = facts();
    f.validates = false;
    assert_eq!(find(&f, |x| matches!(x, StartFact::ValidationOff)), vec![(Warn, StartFact::ValidationOff)]);

    // Name: blank or whitespace blocks; taken (trimmed, any case) warns with the retake id.
    let mut f = facts();
    f.label = "   ".into();
    assert_eq!(find(&f, |x| matches!(x, StartFact::NoName)), vec![(Block, StartFact::NoName)]);
    assert!(check_start(&f).blocked);
    f.label = " p14 ".into();
    f.recorded_labels = vec!["P14 ".into()];
    assert_eq!(
        find(&f, |x| matches!(x, StartFact::NameTaken { .. })),
        vec![(Warn, StartFact::NameTaken { label: "p14".into(), retake: Some("p14b".into()) })]
    );

    // Disk bands; unknown warns.
    let disk = |bytes: Option<u64>| {
        let mut f = facts();
        f.free_disk = bytes.map(|b| read(b, false));
        find(&f, |x| matches!(x, StartFact::Disk { .. } | StartFact::DiskUnknown | StartFact::DiskFolderMissing { .. }))
    };
    assert_eq!(disk(None), vec![(Warn, StartFact::DiskUnknown)]);
    let bytes = CRITICAL_DISK_BYTES - 1;
    assert_eq!(disk(Some(bytes)), vec![(Warn, StartFact::Disk { free_bytes: bytes, band: DiskBand::Critical })]);
    let bytes = LOW_DISK_BYTES - 1;
    assert_eq!(disk(Some(bytes)), vec![(Warn, StartFact::Disk { free_bytes: bytes, band: DiskBand::Low })]);
    assert_eq!(disk(Some(LOW_DISK_BYTES)), vec![(Ok, StartFact::Disk { free_bytes: LOW_DISK_BYTES, band: DiskBand::Normal })]);

    // Broadcaster: not running blocks with host, port, error; no client warns; clients ok.
    let mut f = facts();
    f.broadcaster = broadcaster(false, 0);
    f.broadcaster.error = Some("address in use".into());
    assert_eq!(
        find(&f, |x| matches!(x, StartFact::PortUnavailable { .. })),
        vec![(Block, StartFact::PortUnavailable { host: "127.0.0.1".into(), port: 8765, error: Some("address in use".into()) })]
    );
    f.broadcaster = broadcaster(true, 0);
    assert_eq!(
        find(&f, |x| matches!(x, StartFact::NoConsumer { .. })),
        vec![(Warn, StartFact::NoConsumer { host: "127.0.0.1".into(), port: 8765 })]
    );
    // Broadcast-only: no consumer still only warns (one may connect after Start).
    f.records = false;
    assert_eq!(
        find(&f, |x| matches!(x, StartFact::NoConsumer { .. })),
        vec![(Warn, StartFact::NoConsumer { host: "127.0.0.1".into(), port: 8765 })]
    );
    f.records = true;
    f.broadcaster = broadcaster(true, 3);
    f.broadcaster.echoing_clients = 2;
    assert_eq!(
        find(&f, |x| matches!(x, StartFact::Consumers { .. })),
        vec![(Ok, StartFact::Consumers { count: 3, echoing: 2 })]
    );
}

/// Bytes read above a missing log folder belong to some other volume: a warn naming where, never a band.
#[test]
fn free_disk_off_a_missing_sessions_folder_warns_folder_missing() {
    let mut f = facts();
    f.free_disk = Some(read(1, true));
    let disk = find(&f, |x| matches!(x, StartFact::Disk { .. } | StartFact::DiskUnknown | StartFact::DiskFolderMissing { .. }));
    assert_eq!(disk, vec![(StartLevel::Warn, StartFact::DiskFolderMissing { measured_dir: "/media/lab/STICK".into() })]);
    assert!(!check_start(&f).blocked);
    assert_eq!(
        StartFact::DiskFolderMissing { measured_dir: "/media".into() }.to_string(),
        "recordings folder not found; free space read on /media"
    );
}

#[test]
fn not_recording_needs_no_name_or_disk() {
    let mut f = facts();
    f.records = false;
    f.validates = false;
    f.label = String::new();
    f.free_disk = Some(read(1, true));
    let r = check_start(&f);
    assert!(!r.blocked, "{r:?}");
    let facts: Vec<StartFact> = r.checks.into_iter().map(|c| c.fact).collect();
    assert!(facts.contains(&StartFact::NotRecording));
    assert!(!facts.iter().any(|x| matches!(
        x,
        StartFact::NoName | StartFact::NameSet | StartFact::NameTaken { .. } | StartFact::Disk { .. } | StartFact::DiskUnknown | StartFact::DiskFolderMissing { .. } | StartFact::ValidationOff
    )), "{facts:?}");
}

#[test]
fn blocks_lead_then_warns_then_passes() {
    use StartLevel::{Block, Ok, Warn};
    let mut f = facts();
    f.devices[0].reachable = false;
    f.recorded_labels = vec!["P01".into()];
    f.free_disk = Some(read(LOW_DISK_BYTES - 1, false));
    f.broadcaster = broadcaster(false, 0);
    let r = levels(&f);
    assert_eq!(r.iter().map(|(l, _)| *l).collect::<Vec<_>>(), vec![Block, Block, Warn, Warn, Ok], "{r:?}");
    assert!(matches!(r[0].1, StartFact::Unreachable { .. }), "{r:?}");
    assert!(matches!(r[1].1, StartFact::PortUnavailable { .. }), "{r:?}");
    assert!(matches!(r[2].1, StartFact::NameTaken { .. }), "{r:?}");
    assert!(matches!(r[3].1, StartFact::Disk { .. }), "{r:?}");
    assert!(matches!(r[4].1, StartFact::Tags { .. }), "{r:?}");
}

#[test]
fn retake_id_continues_from_its_stem() {
    let t = |labels: &[&str]| labels.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    assert_eq!(retake_id("P14", &t(&["P14"])).as_deref(), Some("P14b"));
    assert_eq!(retake_id("P14b", &t(&["P14", "P14b"])).as_deref(), Some("P14c"));
    // Typed case kept; taken set trimmed and case-insensitive.
    assert_eq!(retake_id("p14", &t(&[" P14 ", "P14B"])).as_deref(), Some("p14c"));
    // Empty labels ignored: "" does not make "b" a retake of it.
    assert_eq!(retake_id("b", &t(&["", "  ", "b"])).as_deref(), Some("bb"));
    // Letter-ending stem never a retake stem: Bob is not a retake of Bo.
    assert_eq!(retake_id("bob", &t(&["Bo", "Bob"])).as_deref(), Some("bobb"));
    let all: Vec<String> = std::iter::once("X".to_string()).chain(('b'..='z').map(|c| format!("X{c}"))).collect();
    assert_eq!(retake_id("X", &all), None);
    // The taken-name warn carries exactly this id.
    let mut f = facts();
    f.label = "P14b".into();
    f.recorded_labels = t(&["P14", "P14b"]);
    assert_eq!(
        find(&f, |x| matches!(x, StartFact::NameTaken { .. })),
        vec![(StartLevel::Warn, StartFact::NameTaken { label: "P14b".into(), retake: retake_id("P14b", &f.recorded_labels) })]
    );
}

#[test]
fn next_label_continues_from_a_retake_stem_and_skips_taken() {
    let t = |labels: &[&str]| labels.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    assert_eq!(next_label("P14b", &t(&["P14", "P14b"])).as_deref(), Some("P15"));
    assert_eq!(next_label("S09", &t(&["S09"])).as_deref(), Some("S10"));
    assert_eq!(next_label("P099", &t(&["P099"])).as_deref(), Some("P100"));
    assert_eq!(next_label("P99", &t(&[])).as_deref(), Some("P100"));
    // Taken result keeps bumping, case-insensitive.
    assert_eq!(next_label("P14", &t(&["P14", "p15"])).as_deref(), Some("P16"));
    // Padded taken label: still the stem, still taken.
    assert_eq!(next_label("P14b", &t(&[" P14 ", "P14b"])).as_deref(), Some("P15"));
    assert_eq!(next_label(" P13 ", &t(&[" P14 "])).as_deref(), Some("P15"));
    // A retake typed as the study's first label still offers the next participant.
    assert_eq!(next_label("P14b", &t(&["P14b"])).as_deref(), Some("P15"));
    // Retakes start at b: a is part of the name, no trailing number.
    assert_eq!(next_label("P14a", &t(&["P14a"])), None);
}

#[test]
fn next_label_none_without_trailing_number() {
    let t = |labels: &[&str]| labels.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    assert_eq!(next_label("S01_pre", &t(&["S01_pre"])), None);
    assert_eq!(next_label("Bob", &t(&["Bob"])), None);
    assert_eq!(next_label("  ", &t(&[])), None);
}

#[test]
fn block_sentences_name_the_cause() {
    let unreachable = StartFact::Unreachable { labels: vec!["Neon A".into(), "Glasses B".into()] }.to_string();
    assert!(unreachable.contains("Neon A") && unreachable.contains("Glasses B"), "{unreachable}");
    let port = StartFact::PortUnavailable { host: "127.0.0.1".into(), port: 8765, error: Some("Address already in use".into()) }.to_string();
    assert!(port.contains("ws://127.0.0.1:8765") && port.contains("Address already in use"), "{port}");
    let no_error = StartFact::PortUnavailable { host: "127.0.0.1".into(), port: 8765, error: None }.to_string();
    assert!(no_error.contains("ws://127.0.0.1:8765") && !no_error.contains("None") && !no_error.contains("()"), "{no_error}");
    assert!(StartFact::NoName.to_string().contains("session name"));
    assert!(StartFact::NoProfileTags.to_string().contains("tags"));
    assert!(StartFact::NoTracker.to_string().contains("tracker"));
    for s in [unreachable, port, no_error, StartFact::NoName.to_string(), StartFact::NoProfileTags.to_string(), StartFact::NoTracker.to_string()] {
        for word in ["port_unavailable", "no_name", "no_profile_tags", "no_tracker", "unreachable {", "PortUnavailable", "NoName"] {
            assert!(!s.contains(word), "{s}");
        }
        assert!(!s.contains('_'), "no snake_case name: {s}");
    }
    // The refusal joins every block.
    let mut f = facts();
    f.label = String::new();
    f.devices.clear();
    let refusal = check_start(&f).refusal().unwrap();
    assert_eq!(refusal, "Cannot start: connect an eye tracker; enter a session name");
    assert_eq!(check_start(&facts()).refusal(), None);
}

/// Never-exported recordings of the active profile in another format warn at Start, naming count and format; an exported one stops counting; a broadcast-only profile is not told.
#[tokio::test]
async fn start_warns_on_other_format_recordings() {
    let config = std::env::temp_dir().join(format!("gazedeck-other-format-{}", uuid::Uuid::new_v4()));
    let deck = crate::GazeDeck::for_tests_at(config.clone());
    let p = crate::offline::test_recording::plain_profile("Study");
    let old = crate::offline::test_recording::record(&deck.sessions_dir(), &p, 1);
    crate::offline::test_recording::edit_manifest(&old, |m| m["schema_version"] = "7.0".into());
    crate::offline::test_recording::record(&deck.sessions_dir(), &p, 1);
    let recorded = deck.recorded_for_start(Some(p.id.clone())).await.unwrap();
    assert_eq!(recorded.other_format, vec!["7.0".to_owned()]);

    let mut f = facts();
    f.other_format = recorded.other_format;
    let warned = find(&f, |x| matches!(x, StartFact::OtherFormat { .. }));
    assert_eq!(warned, vec![(StartLevel::Warn, StartFact::OtherFormat { count: 1, formats: vec!["7.0".into()] })]);
    let sentence = warned[0].1.to_string();
    assert!(sentence.contains("1 earlier recording of this profile is format 7.0") && sentence.contains("exported recording stops counting"), "{sentence}");
    assert!(sentence.contains("GazeDeck version that recorded") && sentence.contains("gazedeck recordings"), "{sentence}");
    // An export made elsewhere (`--out`) leaves the recording counted.
    assert!(sentence.contains("into each recording's own folder (without --out)"), "{sentence}");
    assert!(!check_start(&f).blocked);
    f.records = false;
    assert!(find(&f, |x| matches!(x, StartFact::OtherFormat { .. })).is_empty(), "broadcast only: not told");

    let export = old.join(crate::offline::export::DEFAULT_EXPORT_DIR).join("neon-0");
    std::fs::create_dir_all(&export).unwrap();
    std::fs::write(export.join(gazedeck_analysis::export::REPORT_FILE), b"{}").unwrap();
    let recorded = deck.recorded_for_start(Some(p.id.clone())).await.unwrap();
    assert!(recorded.other_format.is_empty(), "exported: {recorded:?}");
    let mut f = facts();
    f.other_format = recorded.other_format;
    assert!(find(&f, |x| matches!(x, StartFact::OtherFormat { .. })).is_empty());
    std::fs::remove_dir_all(&config).ok();
}

/// Status paths the GUI start-check dedupe (`steadyFacts`, tauri/app/lib/recorder/recorder.svelte.ts) blanks: one list drives both tests below.
const GUI_DEDUPE_BLANKS: &[&str] = &[
    "devices[].unreachable_for_s",
    "devices[].battery.age_s",
    "broadcaster.throughput",
    "broadcaster.echo_count",
    "broadcaster.last_pong_rtt_ms",
    "broadcaster.inbound_without_session",
    "broadcaster.consumer_lagged",
    "broadcaster.c_rt_ms_last",
    "broadcaster.c_rt_ms_mean",
    "broadcaster.c_rt_ms_max",
];

/// Writes `x` at `path` (`name[]` = every element); returns how many places it landed. Null parent or absent member = none.
fn write_path(v: &mut serde_json::Value, path: &[&str], x: u64) -> usize {
    let Some((head, rest)) = path.split_first() else { return 0 };
    let (name, each) = match head.strip_suffix("[]") { Some(n) => (n, true), None => (*head, false) };
    let Some(member) = v.as_object_mut().and_then(|o| o.get_mut(name)) else { return 0 };
    match (each, rest.is_empty()) {
        (true, _) => member.as_array_mut().map_or(0, |a| a.iter_mut().map(|e| if rest.is_empty() { 0 } else { write_path(e, rest, x) }).sum()),
        (false, true) => {
            *member = x.into();
            1
        }
        (false, false) => write_path(member, rest, x),
    }
}

#[test]
fn check_start_ignores_every_field_the_gui_dedupe_blanks() {
    let mut stopped = facts();
    stopped.broadcaster = broadcaster(false, 0);
    let mut unreachable = facts();
    unreachable.devices[0].active = true;
    unreachable.devices[0].reachable = false;
    unreachable.devices[0].unreachable_for_s = Some(5);
    // `warns` is the derived verdict check_start reads and stays unblanked; only the raw `age_s` is written (30 -> 90 would flip a rebuilt `warns`).
    let mut charging_low = facts();
    charging_low.devices[0].battery =
        Some(BatteryStatus::of(gazedeck_core::device::Battery { level_pct: 15, charging: Some(true) }, 30));
    assert!(!charging_low.devices[0].battery.as_ref().unwrap().warns);
    let mut critical = facts();
    critical.devices = vec![device("A"), device("B")];
    critical.devices[1].battery = battery(5, BatteryBand::Critical, Some(false));
    let mut broadcast_only = facts();
    broadcast_only.records = false;
    broadcast_only.broadcaster = broadcaster(true, 3);

    let mut resolved = vec![0usize; GUI_DEDUPE_BLANKS.len()];
    for f in [facts(), stopped, unreachable, charging_low, critical, broadcast_only] {
        let baseline = serde_json::to_value(check_start(&f)).unwrap();
        for x in [1u64, 90, 987_654] {
            let mut v = serde_json::to_value(&f).unwrap();
            for (i, path) in GUI_DEDUPE_BLANKS.iter().enumerate() {
                let segments: Vec<&str> = path.split('.').collect();
                resolved[i] += write_path(&mut v, &segments, x + i as u64);
            }
            let varied: StartFacts = serde_json::from_value(v).unwrap();
            assert_eq!(serde_json::to_value(check_start(&varied)).unwrap(), baseline, "check_start reads a GUI-blanked member (value {x}): {f:?}");
        }
    }
    for (path, n) in GUI_DEDUPE_BLANKS.iter().zip(&resolved) {
        assert!(*n > 0, "GUI_DEDUPE_BLANKS path `{path}` resolved in no fixture: typo, renamed field, or a fixture lacking it");
    }
}

/// Blank paths in the body of `function steadyFacts`: each `const` statement's prefix comes from what it blanks (`f.devices.map` or the broadcaster counters), nested `key: {` adds `key.`.
fn steady_facts_blanks(src: &str, file: &str) -> std::collections::BTreeSet<String> {
    let src = &src.replace("\r\n", "\n");
    let start = src
        .find("function steadyFacts(")
        .unwrap_or_else(|| panic!("{file}: `function steadyFacts(` not found; update the scraper in app/src/start_check_tests.rs to its new form"));
    let body = &src[start..];
    let body = &body[..body.find("\n}\n").unwrap_or_else(|| panic!("{file}: end of steadyFacts body (`\\n}}\\n`) not found"))];
    let mut out = std::collections::BTreeSet::new();
    for stmt in body.split(";\n") {
        let Some(eq) = stmt.find(" = ") else { continue };
        let prefix = if stmt.contains("f.devices.map") {
            "devices[]"
        } else if stmt.contains("keyof BroadcasterStatus") {
            "broadcaster"
        } else {
            if stmt.contains(": null") || stmt.contains(": 0") {
                panic!("{file}: steadyFacts statement blanks members the scraper cannot place: {stmt}");
            }
            continue;
        };
        let chars: Vec<char> = stmt[eq + 3..].chars().collect();
        let (mut stack, mut last_key, mut i): (Vec<Option<String>>, Option<String>, usize) = (vec![], None, 0);
        while i < chars.len() {
            let c = chars[i];
            if c.is_ascii_alphabetic() || c == '_' {
                let s = i;
                while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let ident: String = chars[s..i].iter().collect();
                let mut j = i;
                while j < chars.len() && chars[j] == ' ' {
                    j += 1;
                }
                if chars.get(j) != Some(&':') {
                    continue;
                }
                j += 1;
                while j < chars.len() && chars[j] == ' ' {
                    j += 1;
                }
                let v = j;
                while j < chars.len() && !matches!(chars[j], ',' | '}' | ' ' | '\n') {
                    j += 1;
                }
                let value: String = chars[v..j].iter().collect();
                if value == "null" || value == "0" {
                    let mut path = vec![prefix.to_owned()];
                    path.extend(stack.iter().flatten().cloned());
                    path.push(ident);
                    out.insert(path.join("."));
                    last_key = None;
                } else {
                    last_key = Some(ident);
                }
                i = v;
                continue;
            }
            match c {
                '{' => stack.push(last_key.take()),
                '}' => drop(stack.pop()),
                ',' => last_key = None,
                _ => {}
            }
            i += 1;
        }
    }
    assert!(!out.is_empty(), "{file}: steadyFacts found but no blanked member (`key: null` / `key: 0`) collected");
    out
}

#[test]
fn gui_dedupe_blank_list_matches_check_start_test() {
    let file = "tauri/app/lib/recorder/recorder.svelte.ts";
    let src = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(file))
        .unwrap_or_else(|e| panic!("{file}: {e}"));
    let gui = steady_facts_blanks(&src, file);
    let rust: std::collections::BTreeSet<String> = GUI_DEDUPE_BLANKS.iter().map(|s| s.to_string()).collect();
    assert_eq!(
        gui, rust,
        "`steadyFacts` in {file} (left) and Rust `GUI_DEDUPE_BLANKS` in app/src/start_check_tests.rs (right) differ: \
         a GUI blank must be added to GUI_DEDUPE_BLANKS so the invariance test varies it (and passes only if check_start ignores it); \
         a Rust-only path means steadyFacts stopped blanking it: drop it from GUI_DEDUPE_BLANKS"
    );
}
