//! The recorded validation summary judges each device by its newest episode.

use std::path::{Path, PathBuf};
use gazedeck_core::recording_format::VALIDATION_DIR;
use gazedeck_core::validation::{EpisodeVerdict, LagScore, LagStatus};
use super::test_recording::{artefact, journal, Kind};
use super::validation::{validation_summary, DeviceValidationSummary, NewestState, ValidationSummary};

fn temp(what: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gazedeck-h35-{what}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    dir
}

/// Devices 1 ("Neon A") and 2 (no label: named by model and hardware id), each with a
/// validation surface of three targets.
fn manifest(dir: &Path) {
    let device = |id: u32, extra: serde_json::Value| {
        let mut d = serde_json::json!({
            "device_id": id,
            "surfaces": [{ "name": "Sheet", "width_mm": 297.0, "height_mm": 210.0 }],
            "validation_targets_norm": [
                { "x_norm": 0.2, "y_norm": 0.5, "label": "T1" },
                { "x_norm": 0.5, "y_norm": 0.5, "label": "T2" },
                { "x_norm": 0.8, "y_norm": 0.5, "label": "T3" },
            ],
        });
        d.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        d
    };
    let m = serde_json::json!({ "schema_version": gazedeck_core::recording_format::FORMAT_VERSION, "devices": [
        device(1, serde_json::json!({ "label": "Neon A", "device_type": "neon", "hardware_id": "a1" })),
        device(2, serde_json::json!({ "label": "", "device_type": "neon", "hardware_id": "b2" })),
    ]});
    std::fs::write(dir.join("manifest.json"), m.to_string()).unwrap();
}

fn put(dir: &Path, file: &str, text: &str) {
    std::fs::write(dir.join(VALIDATION_DIR).join(file), text).unwrap();
}

fn device(s: &ValidationSummary, id: u32) -> &DeviceValidationSummary {
    s.devices.iter().find(|d| d.device_id == id).expect("listed")
}

/// (state, verdict, completed, usable) of `id`'s newest.
fn newest(s: &ValidationSummary, id: u32) -> Option<(NewestState, Option<EpisodeVerdict>, u32, u32)> {
    let d = device(s, id);
    d.newest.as_ref().map(|n| (n.state, n.verdict, d.count.completed, d.count.usable))
}

/// A device that failed then passed reads newest `all_matched`; one that passed then rushed
/// reads `points_step_short`, usable 1 of 2. The file names sort against `completed_at`.
#[test]
fn validation_summary_newest_verdict_per_device() {
    let dir = temp("newest");
    manifest(&dir);
    put(&dir, "z-fail.json", &artefact("z-fail", 1, "2026-11-08T10:00:00+01:00", Kind::Fail));
    put(&dir, "a-pass.json", &artefact("a-pass", 1, "2026-11-08T10:20:00+01:00", Kind::Pass));
    put(&dir, "y-pass.json", &artefact("y-pass", 2, "2026-11-08T10:05:00+01:00", Kind::Pass));
    put(&dir, "b-rush.json", &artefact("b-rush", 2, "2026-11-08T10:25:00+01:00", Kind::Rushed));
    let s = validation_summary(&dir).expect("listed");
    assert_eq!(s.episode_count, 4);
    assert_eq!(newest(&s, 1), Some((NewestState::Scored, Some(EpisodeVerdict::AllMatched), 2, 1)));
    assert_eq!(newest(&s, 2), Some((NewestState::Scored, Some(EpisodeVerdict::PointsStepShort), 2, 1)));
    let n = device(&s, 1).newest.as_ref().unwrap();
    assert_eq!((n.matched, n.total, n.usable), (3, 3, true));
    std::fs::remove_dir_all(&dir).ok();

    // A manifest device with no episode: listed with zeros, newest none.
    let dir = temp("zeros");
    manifest(&dir);
    put(&dir, "e1.json", &artefact("e1", 1, "2026-11-08T10:00:00+01:00", Kind::Pass));
    let s = validation_summary(&dir).expect("listed");
    assert_eq!(s.devices.iter().map(|d| d.device_id).collect::<Vec<_>>(), [1, 2], "every manifest device");
    assert_eq!((device(&s, 2).count.completed, device(&s, 2).count.usable), (0, 0));
    assert!(device(&s, 2).newest.is_none());
    std::fs::remove_dir_all(&dir).ok();
}

/// Across the October DST change the later stamp's text sorts first: newest is the later instant.
#[test]
fn validation_summary_newest_compares_instants_across_offsets() {
    let dir = temp("dst");
    manifest(&dir);
    put(&dir, "a.json", &artefact("a", 1, "2026-10-25T02:50:00+02:00", Kind::Fail));
    put(&dir, "b.json", &artefact("b", 1, "2026-10-25T02:10:00+01:00", Kind::Pass));
    let s = validation_summary(&dir).expect("listed");
    assert_eq!(newest(&s, 1), Some((NewestState::Scored, Some(EpisodeVerdict::AllMatched), 2, 1)));
    std::fs::remove_dir_all(&dir).ok();
}

/// `timed` from the journal's applied lags; `device` the manifest label, else model and
/// hardware id, as the listing names it.
#[test]
fn validation_summary_timed_and_label_per_device() {
    let dir = temp("timed");
    manifest(&dir);
    put(&dir, "e1.json", &artefact("e1", 1, "2026-11-08T10:00:00+01:00", Kind::Pass));
    put(&dir, "e2.json", &artefact("e2", 2, "2026-11-08T10:01:00+01:00", Kind::Pass));
    journal(&dir, &[], &[("e1", 1), ("e2", 2)], &["e1"]);
    let s = validation_summary(&dir).expect("listed");
    assert_eq!(device(&s, 1).timed_lag_ms, Some(20.0), "the journal's applied lag");
    assert_eq!(device(&s, 2).timed_lag_ms, None);
    assert_eq!(device(&s, 1).device, "Neon A");
    assert_eq!(device(&s, 2).device, "neon b2");
    std::fs::remove_dir_all(&dir).ok();
}

/// A usable nod lag in the artefact makes the device timed though the journal applies none (lost
/// tail); an imprecise one does not.
#[test]
fn summary_timed_follows_usable_artefact_lag() {
    let dir = temp("timed-artefact");
    manifest(&dir);
    put(&dir, "a.json", &artefact_with_lag("a", 1, Some(LagStatus::Good)));
    put(&dir, "b.json", &artefact_with_lag("b", 2, Some(LagStatus::Imprecise)));
    journal(&dir, &[], &[("a", 1), ("b", 2)], &[]);
    let s = validation_summary(&dir);
    std::fs::remove_dir_all(&dir).ok();
    let s = s.expect("listed");
    assert_eq!(device(&s, 1).timed_lag_ms, Some(30.0));
    assert_eq!(device(&s, 2).timed_lag_ms, None);
}

/// A later episode whose nod gave no usable lag never clears the earlier one's; a device whose every nod failed has none.
#[test]
fn timed_lag_survives_a_later_failed_nod() {
    let dir = temp("timed-later-failed-nod");
    manifest(&dir);
    let mut first: serde_json::Value = serde_json::from_str(&artefact_with_lag("a", 1, Some(LagStatus::Good))).unwrap();
    first["device"]["lag"]["lag_ms"] = 31.0.into();
    put(&dir, "a.json", &first.to_string());
    put(&dir, "b.json", &artefact_with_lag("b", 1, None));
    put(&dir, "c.json", &artefact_with_lag("c", 2, Some(LagStatus::Imprecise)));
    put(&dir, "d.json", &artefact_with_lag("d", 2, None));
    journal(&dir, &[], &[("a", 1), ("b", 1), ("c", 2), ("d", 2)], &[]);
    let s = validation_summary(&dir);
    std::fs::remove_dir_all(&dir).ok();
    let s = s.expect("listed");
    assert_eq!(device(&s, 1).count.completed, 2, "both episodes scanned");
    assert_eq!(device(&s, 1).timed_lag_ms, Some(31.0));
    assert_eq!(device(&s, 2).timed_lag_ms, None);
}

/// A not-usable newest outranks a usable one whatever their verdicts; among the not usable,
/// declaration order.
#[test]
fn validation_summary_worst_newest_ranks_unusable_first() {
    let dir = temp("worst");
    manifest(&dir);
    // Device 1 newest: beyond reach (not usable). Device 2 newest: none matched (not usable,
    // worse by order).
    put(&dir, "e1.json", &artefact("e1", 1, "2026-11-08T10:00:00+01:00", Kind::BeyondReach));
    put(&dir, "e2.json", &artefact("e2", 2, "2026-11-08T10:01:00+01:00", Kind::Fail));
    let s = validation_summary(&dir).expect("listed");
    let w = s.worst.as_ref().expect("a worst");
    assert_eq!((w.device_id, w.verdict), (2, Some(EpisodeVerdict::NoneMatched)));
    std::fs::remove_dir_all(&dir).ok();

    // An old all_matched with no accuracy (not usable) outranks a usable all_matched; a usable
    // device alone is never the worst then.
    let dir = temp("worst-old");
    manifest(&dir);
    put(&dir, "e1.json", &artefact("e1", 1, "2026-11-08T10:00:00+01:00", Kind::Pass));
    put(&dir, "e2.json", &artefact("e2", 2, "2026-11-08T10:01:00+01:00", Kind::Old));
    let s = validation_summary(&dir).expect("listed");
    let w = s.worst.as_ref().expect("a worst");
    assert_eq!((w.device_id, w.verdict, w.usable), (2, Some(EpisodeVerdict::AllMatched), false));
    std::fs::remove_dir_all(&dir).ok();
}

/// An artefact with no accuracy or threshold and a `beyond_layout_reach` one are
/// newest, not usable, counted, and `worst` points at one of them.
#[test]
fn validation_summary_old_and_beyond_reach_episodes_are_not_usable() {
    let dir = temp("old");
    manifest(&dir);
    put(&dir, "e1.json", &artefact("e1", 1, "2026-11-08T10:00:00+01:00", Kind::Old));
    put(&dir, "e2.json", &artefact("e2", 2, "2026-11-08T10:01:00+01:00", Kind::BeyondReach));
    let s = validation_summary(&dir).expect("listed");
    assert_eq!(newest(&s, 1), Some((NewestState::Scored, Some(EpisodeVerdict::AllMatched), 1, 0)));
    assert_eq!(newest(&s, 2), Some((NewestState::Scored, Some(EpisodeVerdict::BeyondLayoutReach), 1, 0)));
    assert!(device(&s, 1).newest.as_ref().is_some_and(|n| !n.usable));
    let w = s.worst.as_ref().expect("a worst");
    assert!(!w.usable && w.device_id == 2, "beyond reach ranks before all_matched: {w:?}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A newest that cannot be read is never replaced by an older one, and never reads 'none'.
#[test]
fn validation_summary_missing_or_unreadable_newest_is_not_settled() {
    // The journal completed ep2 after ep1, and only ep1.json exists: a failed write.
    let dir = temp("not-saved");
    manifest(&dir);
    put(&dir, "ep1.json", &artefact("ep1", 1, "2026-11-08T10:00:00+01:00", Kind::Pass));
    journal(&dir, &[], &[("ep1", 1), ("ep2", 1)], &[]);
    let s = validation_summary(&dir).expect("listed");
    assert_eq!(newest(&s, 1), Some((NewestState::NotSaved, None, 2, 1)), "not the older pass");
    assert!(device(&s, 2).newest.is_none(), "device 2 ran nothing");
    let w = s.worst.as_ref().expect("a worst");
    assert_eq!((w.device_id, w.state, w.usable), (1, NewestState::NotSaved, false));
    std::fs::remove_dir_all(&dir).ok();

    // ep2.json is corrupt and the journal ties it to device 1: device 1 unreadable, device 2
    // keeps its settled newest.
    let dir = temp("corrupt");
    manifest(&dir);
    put(&dir, "ep1.json", &artefact("ep1", 1, "2026-11-08T10:00:00+01:00", Kind::Pass));
    put(&dir, "ep2.json", "{ half an artefact");
    put(&dir, "ep3.json", &artefact("ep3", 2, "2026-11-08T10:02:00+01:00", Kind::Pass));
    journal(&dir, &[], &[("ep1", 1), ("ep3", 2), ("ep2", 1)], &[]);
    let s = validation_summary(&dir).expect("listed");
    assert_eq!(s.unreadable.len(), 1);
    assert_eq!(newest(&s, 1), Some((NewestState::Unreadable, None, 2, 1)));
    assert_eq!(newest(&s, 2), Some((NewestState::Scored, Some(EpisodeVerdict::AllMatched), 1, 1)));
    std::fs::remove_dir_all(&dir).ok();

    // ...and with no journal to tie it, no device's newest is settled, none reads 'none'.
    let dir = temp("corrupt-untied");
    manifest(&dir);
    put(&dir, "ep1.json", &artefact("ep1", 1, "2026-11-08T10:00:00+01:00", Kind::Pass));
    put(&dir, "ep2.json", "{ half an artefact");
    let s = validation_summary(&dir).expect("listed");
    assert_eq!(s.unreadable.len(), 1);
    for id in [1, 2] {
        assert_eq!(device(&s, id).newest.as_ref().map(|n| (n.state, n.verdict)), Some((NewestState::Unreadable, None)));
    }
    std::fs::remove_dir_all(&dir).ok();

    // A `validation/` that cannot be listed: one unreadable entry, no device reads 'none'.
    let dir = std::env::temp_dir().join(format!("gazedeck-h35-unlisted-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(VALIDATION_DIR), "a file where the folder should be").unwrap();
    manifest(&dir);
    let s = validation_summary(&dir).expect("listed");
    assert_eq!(s.unreadable.len(), 1, "{:?}", s.unreadable);
    assert_eq!(s.devices.len(), 2);
    assert!(s.devices.iter().all(|d| d.newest.as_ref().is_some_and(|n| n.state == NewestState::Unreadable)));
    std::fs::remove_dir_all(&dir).ok();

    // A refused manifest (newer major) and an unparseable one: no devices, every artefact unreadable.
    for (what, text) in [("refused", r#"{"schema_version": "99.0", "devices": []}"#), ("garbled", "not json")] {
        let dir = temp(what);
        std::fs::write(dir.join("manifest.json"), text).unwrap();
        put(&dir, "ep1.json", &artefact("ep1", 1, "2026-11-08T10:00:00+01:00", Kind::Pass));
        put(&dir, "ep2.json", &artefact("ep2", 2, "2026-11-08T10:01:00+01:00", Kind::Pass));
        let s = validation_summary(&dir).expect("listed");
        assert!(s.devices.is_empty(), "{what}");
        assert_eq!((s.episode_count, s.unreadable.len()), (0, 2), "{what}: {:?}", s.unreadable);
        assert!(s.worst.is_none(), "{what}");
        std::fs::remove_dir_all(&dir).ok();
    }
}

/// The episode list numbers from the journal by episode id, never by counting artefacts.
#[test]
fn validation_episodes_number_from_journal() {
    use super::validation::read_validation_episodes;
    let listed = |dir: &Path| -> Vec<(String, Option<u32>)> {
        read_validation_episodes(dir).into_iter().map(|e| (e.episode_id, e.number)).collect()
    };
    let n = |id: &str, k: Option<u32>| (id.to_string(), k);
    let dir = temp("numbers");
    manifest(&dir);
    // (a) ep2's artefact write failed: #1 and #3. (b) stray has no journal rows: unnumbered.
    put(&dir, "ep1.json", &artefact("ep1", 1, "2026-11-08T10:00:00+01:00", Kind::Pass));
    put(&dir, "ep3.json", &artefact("ep3", 1, "2026-11-08T10:02:00+01:00", Kind::Pass));
    put(&dir, "stray.json", &artefact("stray", 1, "2026-11-08T10:03:00+01:00", Kind::Pass));
    journal(&dir, &[], &[("ep1", 1), ("ep2", 1), ("ep3", 1)], &[]);
    assert_eq!(listed(&dir), [n("ep1", Some(1)), n("ep3", Some(3)), n("stray", None)]);
    // (d) journal undecodable: nobody numbered, never an artefact count.
    let journal_file = dir.join(gazedeck_core::recording::JOURNAL_FILE);
    std::fs::write(&journal_file, b"\x00\x01 not zstd at all").unwrap();
    assert_eq!(listed(&dir), [n("ep1", None), n("ep3", None), n("stray", None)]);
    // (c) journal missing: the same.
    std::fs::remove_file(&journal_file).unwrap();
    assert_eq!(listed(&dir), [n("ep1", None), n("ep3", None), n("stray", None)]);
    std::fs::remove_dir_all(&dir).ok();

    // (e) A (#1) written after B (#2) on one device: A still lists first; device 2 keeps its slot.
    let dir = temp("numbers-late-write");
    manifest(&dir);
    put(&dir, "a.json", &artefact("a", 1, "2026-11-08T10:05:00+01:00", Kind::Pass));
    put(&dir, "b.json", &artefact("b", 1, "2026-11-08T10:01:00+01:00", Kind::Pass));
    put(&dir, "c.json", &artefact("c", 2, "2026-11-08T10:03:00+01:00", Kind::Pass));
    journal(&dir, &[], &[("a", 1), ("b", 1), ("c", 2)], &[]);
    assert_eq!(listed(&dir), [n("a", Some(1)), n("c", Some(1)), n("b", Some(2))]);
    std::fs::remove_dir_all(&dir).ok();
}

/// A passing artefact on `device` whose nod lag scored `status` (`None`: no lag score).
fn artefact_with_lag(id: &str, device: u32, status: Option<LagStatus>) -> String {
    let mut a: serde_json::Value = serde_json::from_str(&artefact(id, device, "2026-11-08T10:00:00+01:00", Kind::Pass)).unwrap();
    a["device"]["lag"] = serde_json::to_value(status.map(|status| LagScore {
        status,
        lag_ms: 30.0,
        ci_low_ms: 25.0,
        ci_high_ms: 35.0,
        vor_gain: 1.0,
        windows: 10,
        rejected: 0,
        head_motion_deg: 40.0,
    }))
    .unwrap();
    a.to_string()
}

/// The listing rejudges the nod's lag on read, apart from the verdict: an imprecise lag on a
/// usable episode is not usable timing; a good one is; none is not.
#[test]
fn summary_lag_usable_follows_lag_score() {
    use super::validation::read_validation_episodes;
    let dir = temp("lag-usable");
    manifest(&dir);
    put(&dir, "a.json", &artefact_with_lag("a", 1, Some(LagStatus::Imprecise)));
    put(&dir, "b.json", &artefact_with_lag("b", 1, Some(LagStatus::Good)));
    put(&dir, "c.json", &artefact_with_lag("c", 1, None));
    let got: Vec<(String, bool, bool)> =
        read_validation_episodes(&dir).into_iter().map(|e| (e.episode_id, e.usable, e.lag_usable)).collect();
    let row = |id: &str, lag_usable: bool| (id.to_string(), true, lag_usable);
    assert_eq!(got, [row("a", false), row("b", true), row("c", false)]);
    std::fs::remove_dir_all(&dir).ok();
}
