//! Each listed recording carries its footer integrity (`closed`, `integrity`, `complete`,
//! `footer_error`), for both clients.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use gazedeck_core::recording::RecordingIntegrity;
use gazedeck_core::recording_format::{FOOTER_FILE, MANIFEST_FILE};

use super::test_recording::{device_integrity, footer};
use super::listing::{recorded_sessions, RecordedSessionInfo};

fn temp_sessions(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gazedeck-listing-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A recording folder with a minimal manifest and, when given, footer.json holding `footer`.
fn recording(sessions: &Path, name: &str, footer: Option<&str>) -> PathBuf {
    let dir = sessions.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = json!({"session_id": format!("id-{name}"), "label": name, "devices": [{"device_id": 1, "label": "Neon 1"}]});
    std::fs::write(dir.join(MANIFEST_FILE), manifest.to_string()).unwrap();
    if let Some(f) = footer {
        std::fs::write(dir.join(FOOTER_FILE), f).unwrap();
    }
    dir
}

fn by_dir<'a>(listed: &'a [RecordedSessionInfo], name: &str) -> &'a RecordedSessionInfo {
    listed.iter().find(|s| s.dir_name == name).unwrap_or_else(|| panic!("{name} is listed"))
}

/// A closed recording lists the footer's integrity and `complete` from it.
#[test]
fn a_listed_recording_carries_its_footer_integrity() {
    let sessions = temp_sessions("carries");
    let clean = footer(&[device_integrity(true, 0, 0), device_integrity(true, 0, 0)], true);
    let lossy = footer(&[device_integrity(true, 0, 0), device_integrity(false, 3, 2)], false);
    recording(&sessions, "a_clean", Some(&clean.to_string()));
    recording(&sessions, "b_lossy", Some(&lossy.to_string()));
    let listed = recorded_sessions(&sessions, &[]).expect("listed");

    let c = by_dir(&listed, "a_clean");
    assert!(c.closed);
    assert_eq!(c.integrity, RecordingIntegrity::from_footer(&clean));
    assert_eq!((c.complete, c.footer_error.as_deref()), (Some(true), None));
    assert_eq!(c.integrity.as_ref().unwrap().devices.len(), 2);

    let l = by_dir(&listed, "b_lossy");
    assert!(l.closed);
    let integ = l.integrity.as_ref().expect("a footer with its flags is known");
    assert_eq!(l.integrity, RecordingIntegrity::from_footer(&lossy));
    assert_eq!(l.complete, Some(false));
    assert_eq!((integ.devices[1].io_failures, integ.devices[1].lost_before_writing), (3, 2));
    assert!(!integ.journal_complete);
    assert_eq!(l.footer_error, None);
    std::fs::remove_dir_all(&sessions).ok();
}

/// An unclosed recording serialises `duration_s` as JSON null, key present: unknown, never a guessed span.
#[test]
fn unclosed_recording_lists_no_duration() {
    let sessions = temp_sessions("duration");
    let manifest = |name: &str| json!({"session_id": format!("id-{name}"), "label": name, "started_at": "2026-10-01T10:00:00Z", "devices": [{"device_id": 1, "label": "Neon 1"}]});
    let mut stopped = footer(&[device_integrity(true, 0, 0)], true);
    stopped["stopped_at"] = json!("2026-10-01T10:12:30Z");
    for (name, foot) in [("a_closed", Some(stopped)), ("b_open", None)] {
        let dir = sessions.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), manifest(name).to_string()).unwrap();
        if let Some(f) = foot {
            std::fs::write(dir.join(FOOTER_FILE), f.to_string()).unwrap();
        }
    }
    let listed = recorded_sessions(&sessions, &[]).expect("listed");

    let closed = serde_json::to_value(by_dir(&listed, "a_closed")).unwrap();
    assert_eq!(closed["duration_s"], json!(750.0));
    let open = serde_json::to_value(by_dir(&listed, "b_open")).unwrap();
    assert_eq!(open.get("duration_s"), Some(&Value::Null), "key present, null");
    std::fs::remove_dir_all(&sessions).ok();
}

/// No footer, a footer that is not JSON and a torn footer list as not closed beside
/// a clean and an incomplete one; only a footer.json that exists names its error.
#[test]
fn a_recording_without_a_readable_footer_lists_as_not_closed() {
    let sessions = temp_sessions("unreadable");
    recording(&sessions, "a_none", None);
    recording(&sessions, "b_not_json", Some("{not json"));
    recording(&sessions, "c_torn", Some(r#"{"devices": ["#));
    recording(&sessions, "d_clean", Some(&footer(&[device_integrity(true, 0, 0)], true).to_string()));
    recording(&sessions, "e_incomplete", Some(&footer(&[device_integrity(false, 1, 0)], true).to_string()));
    let listed = recorded_sessions(&sessions, &[]).expect("a listing is never all-or-nothing");
    assert_eq!(listed.len(), 5);

    let none = by_dir(&listed, "a_none");
    assert_eq!((none.closed, &none.integrity, none.complete, &none.footer_error), (false, &None, None, &None));
    for name in ["b_not_json", "c_torn"] {
        let s = by_dir(&listed, name);
        assert_eq!((s.closed, &s.integrity, s.complete), (false, &None, None), "{name}");
        let e = s.footer_error.as_deref().unwrap_or_else(|| panic!("{name} names why"));
        assert!(e.contains(FOOTER_FILE) && e.contains("not valid JSON"), "{name}: {e}");
    }
    let clean = by_dir(&listed, "d_clean");
    assert_eq!((clean.closed, clean.complete, &clean.footer_error), (true, Some(true), &None));
    let inc = by_dir(&listed, "e_incomplete");
    assert_eq!((inc.closed, inc.complete, &inc.footer_error), (true, Some(false), &None));
    std::fs::remove_dir_all(&sessions).ok();
}

/// A recording whose manifest does not read is still listed with its footer.
#[test]
fn a_recording_with_a_corrupt_manifest_lists_its_integrity() {
    let sessions = temp_sessions("corrupt");
    let corrupt = recording(&sessions, "c_corrupt_manifest", Some(&footer(&[device_integrity(true, 0, 0)], true).to_string()));
    std::fs::write(corrupt.join(MANIFEST_FILE), "{ not a manifest").unwrap();
    let listed = recorded_sessions(&sessions, &[]).expect("listed");
    let c = by_dir(&listed, "c_corrupt_manifest");
    assert_eq!((c.session_id.as_str(), c.device_count), ("c_corrupt_manifest", 0));
    assert_eq!((c.closed, c.complete), (true, Some(true)));
    assert!(c.integrity.is_some());
    std::fs::remove_dir_all(&sessions).ok();
}

/// About 20 KB per device, as a footer of a long session carries: one clock probe a minute, eight
/// per-surface blocks, pose latency and anchor.
fn heavy_device(i: usize) -> Value {
    let samples: Vec<Value> = (0..110)
        .map(|k| json!({"host_s": 1.7e9 + f64::from(k) * 60.0, "offset_ms_min_rtt": 1.234_567, "offset_ms_median": 1.345_678, "rtt_ms_min": 2.5, "n": 20}))
        .collect();
    let per_surface: Vec<Value> =
        (0..8).map(|s| json!({"surface": format!("surface {s}"), "p50": 12.3, "p95": 25.1, "p99": 40.2, "n": 120_000})).collect();
    json!({
        "device_id": i, "label": format!("Neon {i}"),
        "q1_latency_ms": {"p50": 10.0, "p95": 20.0, "per_surface": per_surface},
        "integrity": device_integrity(true, 0, 0),
        "time_echo": {"sign": "device_minus_host_ms", "method": "time_echo_ms", "failures": 0, "samples": samples},
        "anchor": {"ring": (0..40).map(|k| json!({"age_ms": k, "used": 1000 + k})).collect::<Vec<_>>()},
        "pose_latency_ms": {"decode": {"p50": 4.0, "p95": 6.0}, "detect": {"p50": 8.0, "p95": 12.0}, "solve": {"p50": 1.0, "p95": 2.0}},
    })
}

/// Two scored episodes on device 1, journalled, as a validated recording holds them.
fn validated(dir: &Path) {
    use gazedeck_core::recording_format::VALIDATION_DIR;
    super::test_recording::edit_manifest(dir, |m| {
        m["schema_version"] = json!(gazedeck_core::recording_format::FORMAT_VERSION);
        m["devices"][0]["surfaces"] = json!([{ "name": "Sheet", "width_mm": 297.0, "height_mm": 210.0 }]);
        m["devices"][0]["validation_targets_norm"] = json!([
            { "x_norm": 0.2, "y_norm": 0.5, "label": "T1" }, { "x_norm": 0.5, "y_norm": 0.5, "label": "T2" }, { "x_norm": 0.8, "y_norm": 0.5, "label": "T3" },
        ]);
    });
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    for (id, at) in [("e1", "2026-11-08T10:00:00+01:00"), ("e2", "2026-11-08T10:20:00+01:00")] {
        let text = super::test_recording::artefact(id, 1, at, super::test_recording::Kind::Pass);
        std::fs::write(dir.join(VALIDATION_DIR).join(format!("{id}.json")), text).unwrap();
    }
    super::test_recording::journal(dir, &[], &[("e1", 1), ("e2", 1)], &["e2"]);
}

/// Listing 100 two-device recordings with full footers, each validated twice, stays under 200 ms
/// (release; debug: the note's 2 s premise). Prints it beside what the split listing + status
/// read took (each journal decoded twice), and without footers.
#[test]
fn listing_of_100_footers_stays_within_budget() {
    let sessions = temp_sessions("budget");
    let mut f = footer(&[], true);
    f["devices"] = json!([heavy_device(1), heavy_device(2)]);
    let text = serde_json::to_string_pretty(&f).unwrap();
    println!("footer bytes: {} ({} per device)", text.len(), text.len() / 2);
    for i in 0..100 {
        let dir = recording(&sessions, &format!("2026{i:04}"), Some(&text));
        validated(&dir);
    }
    let time = || {
        let t = std::time::Instant::now();
        let listed = recorded_sessions(&sessions, &[]).expect("listed");
        (t.elapsed(), listed)
    };
    let _ = time(); // warm the file cache
    let (with_footers, listed) = time();
    assert!(listed.iter().all(|s| s.complete == Some(true)));
    assert!(listed.iter().all(|s| s.validation.as_ref().is_some_and(|v| v.episode_count == 2)), "each read its validation");
    let t = std::time::Instant::now();
    for s in &listed {
        assert!(super::validation::validation_summary(Path::new(&s.path)).is_some());
    }
    let status_read = t.elapsed();
    for s in &listed {
        std::fs::rename(Path::new(&s.path).join(gazedeck_core::recording_format::VALIDATION_DIR), Path::new(&s.path).join("v")).unwrap();
    }
    let (unvalidated, _) = time();
    for s in &listed {
        std::fs::remove_file(Path::new(&s.path).join(FOOTER_FILE)).unwrap();
    }
    let (without, _) = time();
    println!("listing 100 validated recordings: {with_footers:?}; split: listing {unvalidated:?} + status validation read {status_read:?}; without footers or validation {without:?}");
    std::fs::remove_dir_all(&sessions).ok();
    let budget = std::time::Duration::from_millis(if cfg!(debug_assertions) { 2000 } else { 200 });
    assert!(with_footers < budget, "{with_footers:?}");
}

/// Each listing branch states its problems, `[]` exactly when complete.
#[test]
fn listing_problems_cover_incomplete_unclosed_and_complete_recordings() {
    const NOT_CLOSED: &str = "footer.json missing or unreadable: the recording did not close (crashed, still being written, or copied without it); its last rows may be missing.";
    let sessions = temp_sessions("problems");
    // (a) Device incomplete, no cause counted.
    recording(&sessions, "a_old", Some(&footer(&[device_integrity(false, 0, 0)], true).to_string()));
    // (b) No footer.json.
    recording(&sessions, "b_no_footer", None);
    // (c) Unparseable footer.
    recording(&sessions, "c_torn", Some("{\"totals\": {"));
    // (d) Footer readable, completeness flags absent.
    recording(&sessions, "d_unknown", Some(&json!({"totals": {"frames": 3}, "devices": []}).to_string()));
    // (e) Complete.
    recording(&sessions, "e_complete", Some(&footer(&[device_integrity(true, 0, 0)], true).to_string()));
    let listed = recorded_sessions(&sessions, &[]).expect("listed");

    let a = by_dir(&listed, "a_old");
    assert_eq!((a.closed, a.complete), (true, Some(false)));
    assert_eq!(a.problems, vec!["Neon 1: incomplete (see footer.json integrity)"]);

    let b = by_dir(&listed, "b_no_footer");
    assert_eq!(b.problems, vec![NOT_CLOSED]);

    let c = by_dir(&listed, "c_torn");
    let err = c.footer_error.as_deref().expect("a torn footer names its error");
    assert_eq!(c.problems, vec![format!("{NOT_CLOSED} {err}")]);

    let d = by_dir(&listed, "d_unknown");
    assert_eq!((d.closed, d.complete), (true, None));
    assert_eq!(d.problems, vec!["footer.json states no completeness: see footer.json"]);

    let e = by_dir(&listed, "e_complete");
    assert_eq!(e.complete, Some(true));
    assert!(e.problems.is_empty());

    for s in &listed {
        assert_eq!(s.problems.is_empty(), s.complete == Some(true), "{}", s.dir_name);
    }
    std::fs::remove_dir_all(&sessions).ok();
}

/// The listing names a recording by the participant rule's base: whitespace label is none (the id's first 8 characters, as `participants()` before its device suffix), a label is trimmed, a non-ASCII id is cut by characters.
#[test]
fn listing_name_is_the_participant_base() {
    let sessions = temp_sessions("name");
    let write = |name: &str, manifest: Value| {
        let dir = sessions.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), manifest.to_string()).unwrap();
    };
    let two = json!([{"device_id": 1, "label": "Neon 1", "directory": "a"}, {"device_id": 2, "label": "Neon 2", "directory": "b"}]);
    let blank = json!({"session_id": "3f2a9c1b-77aa-4e0e", "label": "  ", "devices": two});
    write("blank", blank.clone());
    write("padded", json!({"session_id": "x", "label": "  P14 ", "devices": two}));
    write("accented", json!({"session_id": "ééééééééàà", "devices": two}));
    write("unicode", json!({"session_id": "x", "label": "Účastník 😀", "devices": two}));
    let listed = recorded_sessions(&sessions, &[]).expect("listed");
    let participants = serde_json::from_value::<gazedeck_analysis::recorded_session::Manifest>(blank).unwrap().participants();
    assert_eq!(by_dir(&listed, "blank").name, "3f2a9c1b");
    assert_eq!(participants[0], format!("{} / Neon 1", by_dir(&listed, "blank").name));
    assert_eq!(by_dir(&listed, "padded").name, "P14");
    assert_eq!(by_dir(&listed, "accented").name, "éééééééé");
    assert_eq!(by_dir(&listed, "unicode").name, "Účastník 😀");
    std::fs::remove_dir_all(&sessions).ok();
}

/// Each row's next label comes from its own profile's labels only: study A's P15 skips A's offer to P16, study B's P15 never counts for A.
#[test]
fn listing_next_label_follows_the_profile_labels() {
    let sessions = temp_sessions("next-label");
    let write = |name: &str, label: &str, profile: Option<&str>| {
        let dir = sessions.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = json!({"session_id": format!("id-{name}"), "label": label, "profile": {"id": profile, "name": "Study"}, "devices": []});
        std::fs::write(dir.join(MANIFEST_FILE), manifest.to_string()).unwrap();
    };
    write("a14", "P14", Some("a"));
    write("a14b", "P14b", Some("a"));
    write("a15", "P15", Some("a"));
    write("b14", "P14", Some("b"));
    write("b14b", "P14b", Some("b"));
    write("b16", "P16", Some("b"));
    write("pre", "S01_pre", Some("a"));
    write("none", "Q3", None);
    write("c14b", "P14b", Some("c"));
    let listed = recorded_sessions(&sessions, &[]).expect("listed");
    let next = |name: &str| by_dir(&listed, name).next_label.clone();
    assert_eq!(next("a14b").as_deref(), Some("P16"), "A's P15 taken");
    assert_eq!(next("b14b").as_deref(), Some("P15"), "A's P15 not B's");
    assert_eq!(next("b16").as_deref(), Some("P17"));
    assert_eq!(next("pre"), None, "no trailing number");
    assert_eq!(next("none").as_deref(), Some("Q4"), "no profile id is its own group");
    assert_eq!(next("c14b").as_deref(), Some("P15"), "retake as first label");
    std::fs::remove_dir_all(&sessions).ok();
}

/// `started_label`: the manifest's start in local time; unreadable manifest: the folder stamp by the writer's format; neither: "Unknown date".
#[test]
fn listing_started_label_falls_back_to_the_folder_stamp() {
    let sessions = temp_sessions("started");
    let dir = recording(&sessions, "stamped", None);
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(MANIFEST_FILE)).unwrap()).unwrap();
    m["started_at"] = "2026-11-29T17:04:26+00:00".into();
    std::fs::write(dir.join(MANIFEST_FILE), m.to_string()).unwrap();
    for name in ["20261129_170426_P1_3f2a9c1b", "loose"] {
        let d = sessions.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(MANIFEST_FILE), "{\"session_id\": ").unwrap();
    }
    let listed = recorded_sessions(&sessions, &[]).expect("listed");
    let local = chrono::DateTime::parse_from_rfc3339("2026-11-29T17:04:26+00:00").unwrap().with_timezone(&chrono::Local);
    assert_eq!(by_dir(&listed, "stamped").started_label, local.format("%Y-%m-%d %H:%M").to_string());
    assert_eq!(by_dir(&listed, "20261129_170426_P1_3f2a9c1b").started_label, "2026-11-29 17:04");
    assert_eq!(by_dir(&listed, "loose").started_label, "Unknown date");
    std::fs::remove_dir_all(&sessions).ok();
}
