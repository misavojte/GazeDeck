//! The recording quality word and its reasons, per cause.

use gazedeck_core::device::DeviceType;
use gazedeck_core::validation::EpisodeVerdict;

use super::listing::RecordedSessionInfo;
use gazedeck_analysis::recorded_session::JournalRow;
use gazedeck_core::recording_format::JournalEvent;

use super::listed_device::ListedDevice;
use super::recording_quality::{recording_quality, DeviceFooter, DeviceQuality, LossCounts, ProbeCounts, QualityWord, RecordingQuality, LAG_NOT_MEASURED};
use super::test_recording::{device_integrity, footer, loss_block};

/// No journal read: no timing said.
fn quality_with(info: &RecordedSessionInfo, validates: bool, loss: &[DeviceFooter]) -> RecordingQuality {
    recording_quality(info, validates, loss, &[], None)
}

/// No device's gaze loss said.
fn quality_without_loss(info: &RecordedSessionInfo, validates: bool) -> RecordingQuality {
    quality_with(info, validates, &[])
}

/// No gaze loss, `events` as the journal, one second apart.
fn timed(info: &RecordedSessionInfo, validates: bool, events: Vec<JournalEvent>) -> RecordingQuality {
    let rows: Vec<JournalRow> = (0u32..)
        .zip(events)
        .map(|(seq, row)| JournalRow { seq: u64::from(seq), wall_ts: 1000.0 + f64::from(seq), row })
        .collect();
    recording_quality(info, validates, &[], &[], Some(&rows))
}

fn in_force(device_id: u32, lag_ms: f64, episode: Option<&str>) -> JournalEvent {
    JournalEvent::SceneLagInForce { device_id, lag_ms, episode_id: episode.map(String::from) }
}

fn applied(device_id: u32, episode: &str, lag_ms: f64) -> JournalEvent {
    JournalEvent::SceneLagApplied { device_id, episode_id: episode.into(), lag_ms, ci_low_ms: lag_ms - 5.0, ci_high_ms: lag_ms + 5.0 }
}

/// `info` with manifest devices `names`, ids from 1.
fn with_devices(mut i: RecordedSessionInfo, names: &[&str]) -> RecordedSessionInfo {
    i.devices = (1u32..).zip(names).map(|(device_id, n)| ListedDevice { device_id, label: (*n).into(), last_battery: None }).collect();
    i
}

fn counts(samples: u64, c1: u64, c2: u64) -> LossCounts {
    LossCounts { samples, c1_tracker_invalid: c1, c2_registration_failed: c2 }
}

fn loss(device: &str, samples: u64, c1: u64, c2: u64) -> DeviceFooter {
    DeviceFooter { device: device.into(), device_id: None, tracker: None, counts: Some(counts(samples, c1, c2)), probe: None }
}

const MARK_JOURNAL: &str = "{\"seq\":0,\"wall_ts\":1000.0,\"type\":\"Mark\",\"number\":1}\n";

/// The quality the listing gives one closed recording of `devices` (manifest) and `footer`,
/// validation off in its profile.
fn listed(devices: serde_json::Value, footer: serde_json::Value) -> RecordingQuality {
    listed_with(devices, footer, Some(MARK_JOURNAL), false)
}

/// As [`listed`]; `journal`: its jsonl rows, `None` = a line that does not parse (unreadable). `episode`: a passing validation artefact on device 1.
fn listed_with(devices: serde_json::Value, footer: serde_json::Value, journal: Option<&str>, episode: bool) -> RecordingQuality {
    let pass = super::test_recording::artefact("ep-1", 1, "2026-10-01T12:00:00+00:00", super::test_recording::Kind::Pass);
    let files = if episode { vec![("ep-1.json", pass)] } else { Vec::new() };
    listed_in(devices, Some(footer), false, journal, &files)
}

/// As [`listed_with`], every input given: `footer` `None` = not closed; `validates`: profile validation; `files`: `validation/` (name, contents).
fn listed_in(
    devices: serde_json::Value,
    footer: Option<serde_json::Value>,
    validates: bool,
    journal: Option<&str>,
    files: &[(&str, String)],
) -> RecordingQuality {
    listed_info(devices, footer, validates, journal, files).quality.unwrap()
}

/// The whole listing entry of [`listed_in`]; `devices` a string: the manifest's whole text.
fn listed_info(
    devices: serde_json::Value,
    footer: Option<serde_json::Value>,
    validates: bool,
    journal: Option<&str>,
    files: &[(&str, String)],
) -> RecordedSessionInfo {
    let sessions = std::env::temp_dir().join(format!("gazedeck-quality-{}", uuid::Uuid::new_v4()));
    let dir = sessions.join("r");
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = serde_json::json!({
        "schema_version": gazedeck_core::recording_format::FORMAT_VERSION, "session_id": "r", "devices": devices,
        "profile": {"id": null, "name": null, "validation_enabled": validates},
    });
    let text = devices.as_str().map_or_else(|| manifest.to_string(), String::from);
    std::fs::write(dir.join("manifest.json"), text).unwrap();
    if let Some(footer) = footer {
        std::fs::write(dir.join("footer.json"), footer.to_string()).unwrap();
    }
    let journal = match journal {
        Some(rows) => zstd::encode_all(rows.as_bytes(), 0).unwrap(),
        // Mid-file, not a torn tail.
        None => zstd::encode_all(format!("not json\n{MARK_JOURNAL}").as_bytes(), 0).unwrap(),
    };
    std::fs::write(dir.join(gazedeck_core::recording_format::JOURNAL_FILE), journal).unwrap();
    let v = dir.join(gazedeck_core::recording_format::VALIDATION_DIR);
    for (name, contents) in files {
        std::fs::create_dir_all(&v).unwrap();
        std::fs::write(v.join(name), contents).unwrap();
    }
    let listed = super::listing::recorded_sessions(&sessions, &[]);
    std::fs::remove_dir_all(&sessions).ok();
    listed.unwrap().remove(0)
}

/// One clean footer device whose `q3_data_loss` is `q3`.
fn footer_with_loss(q3: serde_json::Value) -> serde_json::Value {
    let mut f = footer(&[device_integrity(true, 0, 0)], true);
    f["devices"][0]["q3_data_loss"] = q3;
    f
}
use super::validation::{DeviceValidationSummary, NewestEpisode, NewestState, ValidationSummary};

/// Closed and complete, nothing else said.
fn info(validation: Option<ValidationSummary>) -> RecordedSessionInfo {
    RecordedSessionInfo {
        session_id: "s".into(),
        label: None,
        started_at: None,
        name: "s".into(),
        started_label: "Unknown date".into(),
        duration_s: None,
        dir_name: "d".into(),
        path: "p".into(),
        device_count: 1,
        devices: Vec::new(),
        journal_complete: Some(true),
        profile_name: None,
        profile_id: None,
        datasheet_calibration: Vec::new(),
        profile_restore_refusal: None,
        closed: true,
        integrity: None,
        complete: Some(true),
        footer_error: None,
        analysis_refusal: None,
        other_format: None,
        counts_at_start: false,
        problems: Vec::new(),
        wide_problems: Vec::new(),
        validation,
        quality: None,
        next_label: None,
    }
}

fn scored(verdict: EpisodeVerdict, matched: usize, total: usize, usable: bool, inaccurate: bool) -> NewestEpisode {
    NewestEpisode { device_id: 0, state: NewestState::Scored, verdict: Some(verdict), matched, total, usable, inaccurate }
}

fn unsettled(state: NewestState) -> NewestEpisode {
    NewestEpisode { device_id: 0, state, verdict: None, matched: 0, total: 0, usable: false, inaccurate: false }
}

fn summary(devices: Vec<(&str, Option<NewestEpisode>)>, unreadable: &[&str]) -> ValidationSummary {
    let devices: Vec<DeviceValidationSummary> = devices
        .into_iter()
        .enumerate()
        .map(|(i, (name, newest))| DeviceValidationSummary {
            device_id: u32::try_from(i).unwrap() + 1,
            device: name.into(),
            count: crate::session::ValidationCount::default(),
            timed_lag_ms: None,
            newest,
        })
        .collect();
    ValidationSummary {
        episode_count: devices.iter().filter(|d| d.newest.is_some()).count(),
        device_count: devices.len(),
        unreadable: unreadable.iter().map(|u| super::validation::UnreadableLine { line: (*u).to_string(), device: None, newest_of: Vec::new() }).collect(),
        devices,
        worst: None,
    }
}

fn pass() -> NewestEpisode {
    scored(EpisodeVerdict::AllMatched, 9, 9, true, false)
}

fn has(q: &RecordingQuality, pattern: &str) -> bool {
    q.reasons.iter().any(|r| r.contains(pattern))
}

#[test]
fn an_unvalidated_recording_with_validation_off_reads_usable() {
    let off = quality_without_loss(&info(None), false);
    assert_eq!(off.word, QualityWord::Usable, "{:?}", off.reasons);
    assert_eq!(off.reasons.len(), 1);
    assert!(has(&off, "Validation was off"), "{:?}", off.reasons);
    assert!(has(&off, "at most 25% of recorded gaze samples"), "{:?}", off.reasons);

    // Same recording, validation on: no episode is a missing one.
    let on = quality_without_loss(&info(None), true);
    assert_eq!(on.word, QualityWord::Check);
    assert!(has(&on, "Not validated") && has(&on, "no saved validation episode"), "{:?}", on.reasons);
    assert!(!on.reasons.iter().any(|r| r.contains("no validation episode")), "never claims none ran: {:?}", on.reasons);
}

#[test]
fn integrity_and_calibration_set_the_word() {
    let mut i = info(Some(summary(vec![("Neon A", Some(pass()))], &[])));
    i.complete = Some(false);
    i.wide_problems = vec!["Neon A: incomplete (see footer.json integrity)".into()];
    let q = recording_quality(&i, true, &[], &[(None, "Neon A".into())], None);
    assert_eq!(q.word, QualityWord::Problem);
    assert_eq!(q.reasons[0], "Neon A: incomplete (see footer.json integrity)", "problem first");
    assert!(has(&q, "solved under datasheet camera values"));

    let mut unclosed = info(None);
    unclosed.closed = false;
    unclosed.complete = None;
    unclosed.wide_problems = vec!["footer.json missing".into()];
    assert_eq!(quality_without_loss(&unclosed, false).word, QualityWord::Problem);

    // Completeness unknown on a closed recording: look before trusting.
    let mut unknown = info(None);
    unknown.complete = None;
    unknown.wide_problems = vec!["footer.json states no completeness".into()];
    assert_eq!(quality_without_loss(&unknown, false).word, QualityWord::Check);

    let datasheet = info(Some(summary(vec![("Neon A", Some(pass()))], &[])));
    let q = recording_quality(&datasheet, true, &[], &[(Some(1), "Neon A".into())], None);
    assert_eq!(q.word, QualityWord::Check);
    assert_eq!(q.reasons, vec!["Neon A: solved under datasheet camera values, not the unit's own calibration. The surface coordinates carry the datasheet's error."]);
}

#[test]
fn a_tracker_without_an_episode_beside_a_validated_one_reads_check() {
    let q = quality_without_loss(&info(Some(summary(vec![("Neon A", Some(pass())), ("G3 B", None)], &[]))), true);
    assert_eq!(q.word, QualityWord::Check);
    assert_eq!(q.reasons, vec!["Not validated on G3 B: no saved validation episode."]);
}

#[test]
fn a_not_usable_newest_reads_problem() {
    let rushed = scored(EpisodeVerdict::PointsStepShort, 9, 9, false, false);
    let q = quality_without_loss(&info(Some(summary(vec![("Neon A", Some(unsettled(NewestState::NotSaved))), ("G3 B", Some(rushed))], &[]))), true);
    assert_eq!(q.word, QualityWord::Problem);
    assert_eq!(
        q.reasons,
        vec!["G3 B: newest validation episode not usable: points step too short (9/9 targets matched).", "Neon A: newest validation episode not saved."],
        "both trackers, problem first"
    );
}

#[test]
fn every_unusable_newest_names_its_cause() {
    let cases = [
        (EpisodeVerdict::PointsStepShort, "points step too short"),
        (EpisodeVerdict::PointsStepTruncated, "points step cut off at the capture cap"),
        (EpisodeVerdict::BeyondLayoutReach, "too far from the targets to tell them apart"),
        (EpisodeVerdict::NoneMatched, "no target matched"),
        (EpisodeVerdict::SomeUnmatched, "no matched target has an accuracy"),
        (EpisodeVerdict::AllMatched, "no matched target has an accuracy"),
    ];
    for (verdict, cause) in cases {
        let q = quality_without_loss(&info(Some(summary(vec![("G3 B", Some(scored(verdict, 3, 9, false, false)))], &[]))), true);
        assert_eq!(q.word, QualityWord::Problem, "{verdict:?}");
        assert_eq!(q.reasons, vec![format!("G3 B: newest validation episode not usable: {cause} (3/9 targets matched).")], "{verdict:?}");
    }
}

#[test]
fn a_usable_newest_with_a_caveat_reads_check() {
    let inaccurate = scored(EpisodeVerdict::AccuracyOverThreshold, 9, 9, true, true);
    let q = quality_without_loss(&info(Some(summary(vec![("Neon A", Some(inaccurate))], &[]))), true);
    assert_eq!(q.word, QualityWord::Check);
    assert!(has(&q, "Neon A: newest validation episode inaccurate"), "{:?}", q.reasons);

    let partial = scored(EpisodeVerdict::SomeUnmatched, 8, 9, true, false);
    let q = quality_without_loss(&info(Some(summary(vec![("Neon A", Some(partial))], &[]))), true);
    assert_eq!((q.word, q.reasons.as_slice()), (QualityWord::Check, ["Neon A: newest validation episode matched 8 of 9 targets.".to_string()].as_slice()));

    // The worse condition is the verdict; inaccuracy is still said.
    let both = scored(EpisodeVerdict::SomeUnmatched, 8, 9, true, true);
    let q = quality_without_loss(&info(Some(summary(vec![("Neon A", Some(both))], &[]))), true);
    assert_eq!(q.word, QualityWord::Check);
    assert!(q.reasons.iter().any(|r| r.contains("inaccurate") && r.contains("threshold")), "{:?}", q.reasons);
    assert!(has(&q, "matched 8 of 9 targets"), "{:?}", q.reasons);
}

#[test]
fn an_unsettled_or_unreadable_validation_reads_check() {
    let q = quality_without_loss(&info(Some(summary(vec![("Neon A", Some(unsettled(NewestState::NotSaved)))], &[]))), true);
    assert_eq!(q.word, QualityWord::Check);
    assert_eq!(q.reasons, vec!["Neon A: newest validation episode not saved."]);
    let mut vs = summary(vec![("Neon A", Some(unsettled(NewestState::Unreadable)))], &["e.json: not JSON"]);
    vs.unreadable[0].newest_of.push(1);
    let q = quality_without_loss(&info(Some(vs)), true);
    assert_eq!(q.word, QualityWord::Check);
    assert_eq!(q.reasons, vec!["Neon A: newest validation episode unreadable: 1 validation file could not be read: e.json: not JSON."]);
    let q = quality_without_loss(&info(Some(summary(vec![("Neon A", Some(pass()))], &["x.json: not JSON"]))), true);
    assert_eq!(q.word, QualityWord::Check);
    assert_eq!(q.reasons, vec!["1 validation file could not be read: x.json: not JSON."]);
}

#[test]
fn an_all_passed_recording_reads_usable() {
    // Started on carried lags, each re-measured at the same value: the latest measured row wins, no note.
    let journal = vec![
        in_force(1, 34.8, Some("earlier")),
        in_force(2, 20.0, Some("earlier-g3")),
        applied(1, "ep-1", 34.8),
        applied(2, "ep-2", 20.0),
    ];
    let i = with_devices(info(Some(summary(vec![("Neon A", Some(pass())), ("G3 B", Some(pass()))], &[]))), &["Neon A", "G3 B"]);
    let q = timed(&i, true, journal);
    assert_eq!(q.word, QualityWord::Usable);
    assert_eq!(
        q.reasons,
        vec!["Closed and complete, validated, at most 25% of recorded gaze samples marked invalid by the tracker, no calibration or validation caveat."]
    );
    assert!(has(&q, "at most 25% of recorded gaze samples"), "{:?}", q.reasons);
}

#[test]
fn a_device_losing_over_a_quarter_of_gaze_reads_check() {
    let q = quality_with(&info(None), false, &[loss("Neon A", 1000, 300, 200)]);
    assert_eq!(q.word, QualityWord::Check, "{:?}", q.reasons);
    assert_eq!(q.reasons.len(), 2, "{:?}", q.reasons);
    assert_eq!(q.reasons[0], "Neon A: 30.0% of recorded gaze samples were marked invalid by the tracker, over the 25% that reads check.");
    assert!(q.reasons[1].starts_with("Neon A: 20.0% of recorded gaze samples had no usable surface pose live"), "{:?}", q.reasons);

    // Exactly on the line: not over it.
    let on = quality_with(&info(None), false, &[loss("Neon A", 1000, 250, 700)]);
    assert_eq!(on.word, QualityWord::Usable, "{:?}", on.reasons);

    // Just over: the total never prints at or below the line.
    let just = quality_with(&info(None), false, &[loss("Neon A", 10000, 2501, 0)]);
    assert_eq!(just.word, QualityWord::Check, "{:?}", just.reasons);
    assert!(has(&just, "Neon A: 25.1% of recorded gaze samples"), "{:?}", just.reasons);

    // Of two devices only the lossy one is named.
    let two = quality_with(&info(None), false, &[loss("Neon A", 1000, 300, 0), loss("G3 B", 1000, 10, 0)]);
    assert_eq!(two.reasons.len(), 1, "{:?}", two.reasons);
    assert!(two.reasons[0].starts_with("Neon A: 30.0%"), "{:?}", two.reasons);

    // Loss sits with the check reasons, below a problem.
    let mut broken = info(None);
    broken.complete = Some(false);
    broken.wide_problems = vec!["Data missing.".into()];
    let p = quality_with(&broken, false, &[loss("Neon A", 1000, 300, 200)]);
    assert_eq!(p.word, QualityWord::Problem);
    assert_eq!(p.reasons[0], "Data missing.");
    assert!(p.reasons[1].starts_with("Neon A: 30.0%"), "{:?}", p.reasons);
    assert!(p.reasons.last().unwrap().contains("no usable surface pose live"), "{:?}", p.reasons);
}

#[test]
fn time_without_usable_pose_never_reads_check() {
    let i = info(Some(summary(vec![("Neon A", Some(pass()))], &[])));
    let q = quality_with(&i, true, &[loss("Neon A", 1000, 100, 600)]);
    assert_eq!(q.word, QualityWord::Usable, "{:?}", q.reasons);
    assert_eq!(q.reasons.len(), 2, "{:?}", q.reasons);
    assert!(q.reasons[0].starts_with("Closed and complete, validated, at most 25%"), "{:?}", q.reasons);
    assert!(q.reasons[1].starts_with("Neon A: 60.0%"), "{:?}", q.reasons);
    assert!(q.reasons[1].contains("not counted toward check"), "{:?}", q.reasons);
    assert!(!q.reasons[1].contains("25%") && !q.reasons[1].contains("exclu"), "{:?}", q.reasons);
    let none = quality_with(&i, true, &[loss("Neon A", 1000, 100, 0)]);
    assert_eq!(none.reasons.len(), 1, "{:?}", none.reasons);
}

#[test]
fn never_registered_surface_reads_problem() {
    for validates in [true, false] {
        let i = info(Some(summary(vec![("Neon A", Some(pass()))], &[])));
        let q = quality_with(&i, validates, &[loss("Neon A", 1000, 0, 1000)]);
        assert_eq!(q.word, QualityWord::Problem, "{:?}", q.reasons);
        assert!(has(&q, "surface never registered"), "{:?}", q.reasons);
    }
    // Tracker-invalid and unregistered together leave nothing projected too.
    let mixed = quality_with(&info(None), false, &[loss("Neon A", 1000, 100, 900)]);
    assert_eq!(mixed.word, QualityWord::Problem, "{:?}", mixed.reasons);
    assert!(has(&mixed, "surface never registered"), "{:?}", mixed.reasons);
    let one = quality_with(&info(None), false, &[loss("Neon A", 1000, 0, 999)]);
    assert_eq!(one.word, QualityWord::Usable, "{:?}", one.reasons);
    assert!(!has(&one, "never registered") && has(&one, "99.9%"), "{:?}", one.reasons);
}

/// Every sample tracker-invalid (glasses off all session, G3 never tracking the eyes): nothing to analyse, problem; its own sentence, not the never-registered one.
#[test]
fn a_device_with_no_valid_gaze_reads_problem() {
    let all = quality_with(&info(None), false, &[DeviceFooter { tracker: Some(DeviceType::Neon), ..loss("Neon A", 1000, 1000, 0) }]);
    assert_eq!(all.word, QualityWord::Problem, "{:?}", all.reasons);
    assert_eq!(all.reasons.len(), 1, "{:?}", all.reasons);
    assert!(all.reasons[0].starts_with("Neon A: no valid gaze sample recorded"), "{:?}", all.reasons);
    assert!(all.reasons[0].contains(NEON_CLAUSE), "{:?}", all.reasons);
    assert!(!has(&all, "never registered"), "{:?}", all.reasons);
}

/// c3 (freshness drops) had a pose and is recovered offline: with no projected sample live the surface still registered.
#[test]
fn freshness_only_drops_are_not_never_registered() {
    let devices = serde_json::json!([{"device_id": 1, "label": "Neon 1"}]);
    for (c1, c2, c3) in [(0, 500, 500), (0, 0, 1000), (100, 400, 500)] {
        let q = listed(devices.clone(), footer_with_loss(loss_block(1000, c1, c2, c3)));
        assert_eq!(q.word, QualityWord::Usable, "{c1} {c2} {c3}: {:?}", q.reasons);
        assert!(!has(&q, "never registered"), "{c1} {c2} {c3}: {:?}", q.reasons);
    }
}

#[test]
fn freshness_drops_are_not_gaze_loss() {
    let devices = serde_json::json!([{"device_id": 1, "label": "Neon 1"}]);
    let q = listed(devices.clone(), footer_with_loss(loss_block(1000, 0, 0, 900)));
    assert_eq!(q.word, QualityWord::Usable, "{:?}", q.reasons);
    let lossy = listed(devices.clone(), footer_with_loss(loss_block(1000, 300, 0, 0)));
    assert_eq!(lossy.word, QualityWord::Check, "{:?}", lossy.reasons);
    // Listing passes c2 through to the never-registered guard.
    let never = listed(devices, footer_with_loss(loss_block(1000, 0, 1000, 0)));
    assert_eq!(never.word, QualityWord::Problem, "{:?}", never.reasons);
    assert!(has(&never, "never registered"), "{:?}", never.reasons);
}

#[test]
fn a_device_with_no_gaze_reads_problem_and_partner_keeps_its_word() {
    let none = quality_with(&info(None), false, &[DeviceFooter { counts: Some(counts(0, 0, 0)), ..loss("Neon A", 0, 0, 0) }]);
    assert_eq!(none.word, QualityWord::Problem);
    assert_eq!(none.reasons, vec!["Neon A: no gaze samples recorded."]);

    let dyad = with_devices(info(None), &["Neon A", "Neon B"]);
    let q = quality_with(&dyad, false, &[DeviceFooter { device_id: Some(1), ..loss("Neon A", 0, 0, 0) }, DeviceFooter { device_id: Some(2), ..loss("Neon B", 1000, 0, 0) }]);
    assert_eq!(q.word, QualityWord::Problem, "{q:?}");
    assert_eq!(entry(&q, 1).word, QualityWord::Problem, "{q:?}");
    assert_eq!(entry(&q, 1).reasons[0], "Neon A: no gaze samples recorded.", "{q:?}");
    assert_eq!(entry(&q, 2).word, QualityWord::Usable, "{q:?}");
    assert!(!holds(entry(&q, 2), "no gaze samples"), "{q:?}");
}

#[test]
fn a_device_with_no_loss_counts_reads_check() {
    // Through the listing: footer device without the block, and a manifest device the footer lacks.
    let mut f = footer(&[device_integrity(true, 0, 0)], true);
    f["devices"][0].as_object_mut().unwrap().remove("q3_data_loss");
    let devices = serde_json::json!([{"device_id": 1, "label": "Neon 1"}, {"device_id": 7, "label": "G3 lab"}]);
    let q = listed(devices, f);
    assert_eq!(q.word, QualityWord::Check, "{:?}", q.reasons);
    for d in ["Neon 1", "G3 lab"] {
        assert!(q.reasons.iter().any(|r| r.starts_with(&format!("{d}: footer.json has no gaze data loss counts"))), "{:?}", q.reasons);
    }
}

#[test]
fn loss_sentence_uses_manifest_device_name() {
    let devices = serde_json::json!([{
        "device_id": 1, "label": "", "device_type": "Neon", "hardware_id": "ABC123", "calibration": {"source": "spec_default"},
    }]);
    let mut f = footer_with_loss(loss_block(1000, 300, 200, 0));
    f["devices"][0]["label"] = serde_json::json!("");
    let q = listed(devices, f);
    assert!(q.reasons.iter().any(|r| r.starts_with("Neon ABC123: solved under datasheet")), "{:?}", q.reasons);
    assert!(q.reasons.iter().any(|r| r.starts_with("Neon ABC123: 30.0% of recorded gaze samples")), "{:?}", q.reasons);
}

#[test]
fn a_validated_recording_without_a_measured_lag_reads_check() {
    let i = with_devices(info(Some(summary(vec![("Neon A", Some(pass()))], &[]))), &["Neon A"]);
    let q = timed(&i, true, vec![in_force(1, 0.0, None)]);
    assert_eq!(q.word, QualityWord::Check, "{:?}", q.reasons);
    assert_eq!(q.reasons, vec![format!("Neon A: {LAG_NOT_MEASURED}")]);
    assert!(!has(&q, "no validation episode"), "{:?}", q.reasons);
    assert!(LAG_NOT_MEASURED.split(". ").any(|s| s.contains("head speed") && s.contains("lag")), "mechanism in one sentence");
    for figure in ["6.7", "14.1", "35 ms"] {
        assert!(!LAG_NOT_MEASURED.contains(figure), "no one-session effect size: {figure}");
    }
}

#[test]
fn a_validation_device_missing_from_the_manifest_still_reads_check() {
    let i = info(Some(summary(vec![("Neon A", Some(pass()))], &[])));
    assert!(i.devices.is_empty());
    let q = timed(&i, true, vec![in_force(1, 0.0, None)]);
    assert_eq!(q.word, QualityWord::Check, "{:?}", q.reasons);
    assert_eq!(q.reasons, vec![format!("Neon A: {LAG_NOT_MEASURED}")]);
}

/// The nod's NoHeadMotion is no episode verdict: an episode with 8 of 9 matched and no lag says both.
#[test]
fn a_no_head_motion_episode_keeps_both_sentences() {
    let partial = scored(EpisodeVerdict::SomeUnmatched, 8, 9, true, false);
    let i = with_devices(info(Some(summary(vec![("Neon A", Some(partial))], &[]))), &["Neon A"]);
    let q = timed(&i, true, vec![in_force(1, 0.0, None)]);
    assert_eq!(q.word, QualityWord::Check, "{:?}", q.reasons);
    assert_eq!(
        q.reasons,
        vec![format!("Neon A: {LAG_NOT_MEASURED}"), "Neon A: newest validation episode matched 8 of 9 targets.".to_string()]
    );
}

const CARRIED: &str = "Neon A: gaze is mapped with a scene lag of 34.8 ms carried from an earlier recording on this connection (episode earlier), not measured in this one; the headset may have been refitted since.";

/// An episode here and only a carried lag: as unmeasured as no lag at all, whatever the profile.
#[test]
fn a_carried_lag_beside_an_episode_reads_check() {
    let i = with_devices(info(Some(summary(vec![("Neon A", Some(pass()))], &[]))), &["Neon A"]);
    for validates in [true, false] {
        let q = timed(&i, validates, vec![in_force(1, 34.8, Some("earlier"))]);
        assert_eq!(q.word, QualityWord::Check, "{:?}", q.reasons);
        assert_eq!(q.reasons, vec![CARRIED]);
    }
}

#[test]
fn a_carried_lag_without_an_episode_is_a_note() {
    let q = timed(&with_devices(info(None), &["Neon A"]), false, vec![in_force(1, 34.8, Some("earlier"))]);
    assert_eq!(q.word, QualityWord::Usable, "{:?}", q.reasons);
    assert_eq!(q.reasons.len(), 2, "{:?}", q.reasons);
    assert_eq!(q.reasons[1], CARRIED);
}

/// The artefact holds a usable lag the journal lost: the carried one runs, and the reason says the file holds its own.
#[test]
fn a_lost_own_nod_names_its_lag() {
    let mut s = summary(vec![("Neon A", Some(pass()))], &[]);
    s.devices[0].timed_lag_ms = Some(31.0);
    let q = timed(&with_devices(info(Some(s)), &["Neon A"]), true, vec![in_force(1, 34.8, Some("earlier"))]);
    assert_eq!(q.word, QualityWord::Check, "{:?}", q.reasons);
    assert_eq!(
        q.reasons,
        vec!["Neon A: gaze is mapped with a scene lag of 34.8 ms carried from an earlier recording on this connection (episode earlier): the validation file holds a usable lag of its own (31.0 ms), but this recording's journal has no row applying it, so re-analysis uses the carried one."]
    );
    assert!(!has(&q, "not measured"), "{:?}", q.reasons);
}

#[test]
fn an_episode_without_a_lag_reads_check_whatever_the_profile() {
    let i = with_devices(info(Some(summary(vec![("Neon A", Some(pass()))], &[]))), &["Neon A"]);
    let q = timed(&i, false, vec![in_force(1, 0.0, None)]);
    assert_eq!(q.word, QualityWord::Check, "{:?}", q.reasons);
    assert_eq!(q.reasons, vec![format!("Neon A: {LAG_NOT_MEASURED}")]);
    let off = timed(&with_devices(info(None), &["Neon A"]), false, vec![in_force(1, 0.0, None)]);
    assert_eq!(off.word, QualityWord::Usable, "{:?}", off.reasons);
    assert_eq!(
        off.reasons,
        vec!["Closed and complete, at most 25% of recorded gaze samples marked invalid by the tracker, no calibration caveat. Validation was off in this recording's profile, so accuracy and scene timing are not measured."]
    );
}

#[test]
fn an_unvalidated_device_gets_no_second_timing_sentence() {
    let i = with_devices(info(Some(summary(vec![("Neon A", None)], &[]))), &["Neon A"]);
    let q = timed(&i, true, vec![in_force(1, 0.0, None)]);
    assert_eq!(q.reasons, vec!["Not validated on Neon A: no saved validation episode."]);
    let q = timed(&with_devices(info(None), &["Neon A"]), true, vec![in_force(1, 0.0, None)]);
    assert_eq!(q.reasons, vec![super::recording_quality::NOT_VALIDATED]);
}

#[test]
fn a_lag_missing_from_the_journal_is_not_blamed_on_the_episode() {
    let mut s = summary(vec![("Neon A", Some(pass()))], &[]);
    s.devices[0].timed_lag_ms = Some(31.0);
    let mut i = with_devices(info(Some(s)), &["Neon A"]);
    i.journal_complete = Some(false);
    let q = timed(&i, true, vec![in_force(1, 0.0, None)]);
    assert_eq!(q.word, QualityWord::Check, "{:?}", q.reasons);
    assert_eq!(q.reasons.len(), 1, "{:?}", q.reasons);
    let r = &q.reasons[0];
    assert!(r.starts_with("Neon A:") && r.contains("without") && r.contains("journal"), "{r}");
    assert!(!r.contains("no validation episode") && !r.contains("holds no measured"), "{r}");
}

#[test]
fn live_gaze_before_the_nod_is_noted_with_the_lag_it_ran_at() {
    let i = with_devices(info(Some(summary(vec![("Neon A", Some(pass()))], &[]))), &["Neon A"]);
    let q = timed(&i, true, vec![in_force(1, 0.0, None), JournalEvent::Mark { number: 1 }, applied(1, "ep-1", 34.8)]);
    assert_eq!(q.word, QualityWord::Usable, "{:?}", q.reasons);
    assert_eq!(
        q.reasons,
        vec![
            "Closed and complete, validated, at most 25% of recorded gaze samples marked invalid by the tracker, no calibration caveat; see the scene timing note.",
            "Neon A: live gaze (gaze.csv) before validation episode ep-1 ran at a scene lag of 0.0 ms; re-analysis uses 34.8 ms there.",
        ]
    );
    // A row written before the start row leaves the note as it is.
    let battery = JournalEvent::BatteryReading { device_id: 1, level_pct: 80, charging: None, age_s: 0 };
    let late = timed(&i, true, vec![battery, in_force(1, 0.0, None), applied(1, "ep-1", 34.8)]);
    assert_eq!(late.reasons.get(1), q.reasons.get(1), "{:?}", late.reasons);
    let two = timed(&i, true, vec![in_force(1, 0.0, None), applied(1, "ep-1", 20.0), applied(1, "ep-2", 34.8)]);
    assert_eq!(
        two.reasons[1],
        "Neon A: live gaze (gaze.csv) before validation episode ep-1 ran at a scene lag of 0.0 ms; re-analysis uses 20.0 ms there."
    );
    // Live started at a carried lag; re-analysis uses this recording's own nod from the start.
    let remeasured = timed(&i, true, vec![in_force(1, 34.8, Some("earlier")), applied(1, "ep-1", 33.1)]);
    assert_eq!(remeasured.reasons.len(), 2, "{:?}", remeasured.reasons);
    assert_eq!(
        remeasured.reasons[1],
        "Neon A: live gaze (gaze.csv) before validation episode ep-1 ran at a scene lag of 34.8 ms; re-analysis uses 33.1 ms there."
    );
    let zero = timed(&i, true, vec![in_force(1, 34.8, Some("earlier")), applied(1, "ep-1", 0.0)]);
    assert_eq!(zero.reasons.len(), 2, "{:?}", zero.reasons);
    assert_eq!(
        zero.reasons[1],
        "Neon A: live gaze (gaze.csv) before validation episode ep-1 ran at a scene lag of 34.8 ms; re-analysis uses 0.0 ms there."
    );
    let same = timed(&i, true, vec![in_force(1, 34.8, Some("earlier")), applied(1, "ep-1", 34.8)]);
    assert_eq!(same.reasons.len(), 1, "{:?}", same.reasons);
}

#[test]
fn a_carried_lag_in_the_journal_reaches_the_listed_reasons() {
    let devices = serde_json::json!([{"device_id": 1, "label": "Neon 1"}]);
    let rows = "{\"seq\":0,\"wall_ts\":1000.0,\"type\":\"SceneLagInForce\",\"device_id\":1,\"lag_ms\":34.8,\"episode_id\":\"earlier\"}\n";
    let q = listed_with(devices, footer_with_loss(loss_block(1000, 0, 0, 0)), Some(rows), false);
    assert_eq!(q.word, QualityWord::Usable, "{:?}", q.reasons);
    assert!(q.reasons.iter().any(|r| r.starts_with("Neon 1: gaze is mapped with a scene lag of 34.8 ms carried") && r.contains("earlier")), "{:?}", q.reasons);
}

#[test]
fn a_torn_journal_adds_no_timing_sentence() {
    let devices = serde_json::json!([{"device_id": 1, "label": "Neon 1"}]);
    let q = listed_with(devices, footer_with_loss(loss_block(1000, 0, 0, 0)), None, true);
    assert!(has(&q, super::listed_device::JOURNAL_UNREADABLE), "the unreadable journal is said: {:?}", q.reasons);
    assert!(!has(&q, "gaze-to-scene lag"), "{:?}", q.reasons);
}

/// The blessed catalogue's lag cases, listed afresh: p06 measured, p08 two episode devices with no lag, p14 carried; p03, p04 unreadable newest episode, no lag. Timing alone sets check for p08 and p14.
#[test]
fn catalogue_lag_cases_read_as_designed() {
    let root = std::env::temp_dir().join(format!("gazedeck-quality-cat-{}", uuid::Uuid::new_v4()));
    let c = super::dto_samples::catalogue::write(&root);
    let listed = super::listing::recorded_sessions(&root.join("analysed"), &c.profiles);
    std::fs::remove_dir_all(&root).ok();
    let listed = listed.unwrap();
    let q = |id: &str| listed.iter().find(|r| r.dir_name == id).and_then(|r| r.quality.clone()).unwrap();
    let p06 = q("p06");
    assert_eq!(p06.word, QualityWord::Usable, "{:?}", p06.reasons);
    assert!(!has(&p06, "scene lag") && !has(&p06, "scene timing"), "{:?}", p06.reasons);
    let p08 = q("p08");
    assert_eq!(p08.word, QualityWord::Check, "{:?}", p08.reasons);
    assert_eq!(p08.reasons, vec![format!("Neon A: {LAG_NOT_MEASURED}"), format!("G3 lab: {LAG_NOT_MEASURED}")], "timing alone");
    for id in ["p03", "p04"] {
        assert!(has(&q(id), LAG_NOT_MEASURED), "{id}: {:?}", q(id).reasons);
    }
    let p14 = q("p14");
    assert_eq!(p14.word, QualityWord::Check, "{:?}", p14.reasons);
    assert_eq!(p14.reasons.len(), 1, "timing alone: {:?}", p14.reasons);
    assert!(p14.reasons[0].starts_with("Neon A: gaze is mapped with a scene lag of 34.8 ms carried") && p14.reasons[0].contains("episode earlier"), "{:?}", p14.reasons);
    for (id, word) in [("p02", QualityWord::Problem), ("gaze_lossy", QualityWord::Check)] {
        let r = q(id);
        assert_eq!(r.word, word, "{id}: {:?}", r.reasons);
        assert!(!has(&r, "scene lag"), "{id}: {:?}", r.reasons);
    }
}

/// Stopped before the surface was ever registered: every sample without a usable surface pose, none lost by the tracker.
#[test]
fn a_recording_stopped_before_registration_reads_problem() {
    let q = quality_with(&info(None), false, &[loss("Neon A", 40, 0, 40)]);
    assert_eq!(q.word, QualityWord::Problem, "{:?}", q.reasons);
    assert_eq!(q.reasons[0], "Neon A: no recorded gaze sample was projected onto a surface live (surface never registered).");
    let last = q.reasons.last().unwrap();
    assert!(last.starts_with("Neon A: 100.0% of recorded gaze samples had no usable surface pose live"), "{:?}", q.reasons);
}

/// A manifest device whose validation targets can be drawn.
fn surfaced(id: u32, label: &str, device_type: &str) -> serde_json::Value {
    serde_json::json!({
        "device_id": id, "label": label, "device_type": device_type, "hardware_id": format!("hw{id}"),
        "surfaces": [{
            "id": 0, "name": "Screen", "width_mm": 345.0, "height_mm": 188.4, "tag_ids": [0, 1],
            "tag_layouts": [
                {"id": 0, "corners_mm": [[10.0, 10.0], [40.0, 10.0], [40.0, 40.0], [10.0, 40.0]]},
                {"id": 1, "corners_mm": [[300.0, 10.0], [330.0, 10.0], [330.0, 40.0], [300.0, 40.0]]}
            ]
        }],
        "validation_targets_norm": [{"x_norm": 0.5, "y_norm": 0.5, "label": "T1"}],
    })
}

/// Journal jsonl of `events`, one second apart.
fn jsonl(events: &[serde_json::Value]) -> String {
    events
        .iter()
        .zip(0u32..)
        .map(|(e, seq)| {
            let mut e = e.clone();
            e["seq"] = seq.into();
            e["wall_ts"] = (1000.0 + f64::from(seq)).into();
            format!("{e}\n")
        })
        .collect()
}

fn start(episode: &str, device_id: u32) -> serde_json::Value {
    serde_json::json!({"type": "ValidationStart", "episode_id": episode, "device_id": device_id})
}

fn complete(episode: &str) -> serde_json::Value {
    serde_json::json!({"type": "ValidationComplete", "episode_id": episode})
}

/// A lag carried from an earlier recording, as the recording's first row.
fn carried_row(device_id: u32) -> serde_json::Value {
    serde_json::json!({"type": "SceneLagInForce", "device_id": device_id, "lag_ms": 34.8, "episode_id": "earlier"})
}

fn pass_file(episode: &str, device_id: u32) -> String {
    super::test_recording::artefact(episode, device_id, "2026-10-01T12:00:00+00:00", super::test_recording::Kind::Pass)
}

fn entry(q: &RecordingQuality, id: u32) -> &DeviceQuality {
    q.device(id).unwrap_or_else(|| panic!("no entry {id}: {:?}", q.devices))
}

fn holds(d: &DeviceQuality, pattern: &str) -> bool {
    d.reasons.iter().any(|r| r.contains(pattern))
}

fn rank(w: QualityWord) -> u8 {
    match w {
        QualityWord::Usable => 0,
        QualityWord::Check => 1,
        QualityWord::Problem => 2,
    }
}

/// Two clean footer devices, ids 1 and 2.
fn two_clean() -> serde_json::Value {
    let ok = device_integrity(true, 0, 0);
    footer(&[ok.clone(), ok], true)
}

/// Neon A (1) validated and timed, G3 B (2) beside it, validation on: `g3_c1` of 1000 G3 gaze samples lost to the tracker;
/// `g3_torn`: a completed G3 episode whose file is torn.
fn dyad(g3_c1: u64, g3_torn: bool) -> RecordingQuality {
    let mut f = two_clean();
    f["devices"][1]["q3_data_loss"] = loss_block(1000, g3_c1, 0, 0);
    let applied = serde_json::json!({"type": "SceneLagApplied", "device_id": 1, "episode_id": "e1", "lag_ms": 20.0, "ci_low_ms": 15.0, "ci_high_ms": 25.0});
    let mut events = vec![start("e1", 1), complete("e1"), applied];
    let mut files = vec![("e1.json", pass_file("e1", 1))];
    if g3_torn {
        events.extend([start("e2", 2), complete("e2")]);
        files.push(("e2.json", "{".into()));
    }
    listed_in(serde_json::json!([surfaced(1, "Neon A", "neon"), surfaced(2, "G3 B", DeviceType::TobiiG3.wire_name())]), Some(f), true, Some(&jsonl(&events)), &files)
}

#[test]
fn a_partner_loss_leaves_the_clean_wearer_usable() {
    for torn in [false, true] {
        let q = dyad(300, torn);
        assert_eq!(q.word, QualityWord::Check, "{q:?}");
        assert_eq!(q.devices.iter().map(|d| d.device_id).collect::<Vec<_>>(), [1, 2], "{q:?}");
        let (neon, g3) = (entry(&q, 1), entry(&q, 2));
        assert_eq!(g3.word, QualityWord::Check, "{g3:?}");
        assert!(holds(g3, "G3 B: 30.0% of recorded gaze samples were marked invalid by the tracker"), "{g3:?}");
        assert_eq!(neon.word, QualityWord::Usable, "torn {torn}: {neon:?}");
        assert!(!holds(neon, "G3 B"), "{neon:?}");
        assert!(neon.reasons.iter().any(|r| r.starts_with("Closed and complete, validated,")), "{neon:?}");
        if torn {
            assert!(holds(g3, "G3 B: newest validation episode unreadable: 1 validation file could not be read: e2.json"), "{g3:?}");
            assert_eq!(g3.reasons.iter().filter(|r| r.contains("e2.json")).count(), 1, "{g3:?}");
        }
    }
}

#[test]
fn an_unvalidated_partner_leaves_the_validated_wearer_usable() {
    let q = dyad(0, false);
    let not = "Not validated on G3 B: no saved validation episode.";
    assert_eq!(q.word, QualityWord::Check, "{q:?}");
    let (neon, g3) = (entry(&q, 1), entry(&q, 2));
    assert_eq!(g3.word, QualityWord::Check, "{g3:?}");
    assert!(g3.reasons.iter().any(|r| r == not), "{g3:?}");
    assert_eq!(neon.word, QualityWord::Usable, "{neon:?}");
    assert!(!holds(neon, "Not validated"), "{neon:?}");
    assert!(neon.reasons.iter().any(|r| r.starts_with("Closed and complete, validated,")), "{neon:?}");

    // Validation off, only the G3 validated: the Neon is never told it was validated by its partner's episode.
    let applied = serde_json::json!({"type": "SceneLagApplied", "device_id": 2, "episode_id": "e2", "lag_ms": 20.0, "ci_low_ms": 15.0, "ci_high_ms": 25.0});
    let events = [start("e2", 2), complete("e2"), applied];
    let off = listed_in(
        serde_json::json!([surfaced(1, "Neon A", "neon"), surfaced(2, "G3 B", DeviceType::TobiiG3.wire_name())]),
        Some(two_clean()),
        false,
        Some(&jsonl(&events)),
        &[("e2.json", pass_file("e2", 2))],
    );
    let (neon, g3) = (entry(&off, 1), entry(&off, 2));
    assert_eq!(neon.word, QualityWord::Usable, "{neon:?}");
    assert!(holds(neon, "Validation was off in this recording's profile") && !holds(neon, "validated,"), "{neon:?}");
    assert!(g3.reasons.iter().any(|r| r.starts_with("Closed and complete, validated,")), "{g3:?}");
}

#[test]
fn a_recording_wide_reason_reaches_every_wearer() {
    let q = listed_in(serde_json::json!([surfaced(1, "Neon A", "neon"), surfaced(2, "G3 B", DeviceType::TobiiG3.wire_name())]), None, false, Some(MARK_JOURNAL), &[]);
    assert_eq!(q.word, QualityWord::Problem, "{q:?}");
    assert!(has(&q, "did not close"), "{q:?}");
    assert_eq!(q.devices.len(), 2, "{q:?}");
    for d in &q.devices {
        assert_eq!(d.word, QualityWord::Problem, "{d:?}");
        assert!(q.reasons.iter().all(|r| d.reasons.contains(r)), "{d:?} lacks one of {:?}", q.reasons);
    }
}

#[test]
fn an_incomplete_device_is_named_as_the_manifest_names_it() {
    let devices = serde_json::json!([
        {"device_id": 1, "label": "Neon A"},
        {"device_id": 2, "label": "", "device_type": DeviceType::TobiiG3, "hardware_id": "TG03B-1"},
    ]);
    let mut f = footer(&[device_integrity(true, 0, 0), device_integrity(false, 3, 0)], true);
    f["devices"][1]["label"] = "".into();
    let info = listed_info(devices.clone(), Some(f.clone()), false, Some(MARK_JOURNAL), &[]);
    // One fault, one name in every field.
    assert_eq!(info.problems, vec!["tobii_g3 TG03B-1: 3 disk writes failed"]);
    assert_eq!(info.integrity.as_ref().unwrap().devices[1].label, "tobii_g3 TG03B-1");
    let q = info.quality.unwrap();
    let (neon, g3) = (entry(&q, 1), entry(&q, 2));
    assert_eq!(g3.device, "tobii_g3 TG03B-1");
    assert_eq!(g3.word, QualityWord::Problem, "{g3:?}");
    assert!(g3.reasons.iter().any(|r| r == "tobii_g3 TG03B-1: 3 disk writes failed"), "{g3:?}");
    assert!(!q.reasons.iter().any(|r| r.starts_with("device 2")), "{q:?}");
    assert_eq!(neon.word, QualityWord::Usable, "{neon:?}");
    assert!(!holds(neon, "disk write"), "{neon:?}");

    // A journal no device owns is the clean wearer's check, never raised to problem by its partner's loss.
    let torn = listed_in(devices.clone(), Some(f.clone()), false, None, &[]);
    assert_eq!(entry(&torn, 1).word, QualityWord::Check, "{torn:?}");
    assert_eq!(entry(&torn, 2).word, QualityWord::Problem, "{torn:?}");

    // A footer device without an id is no one's: completeness unknown for every wearer, no line pinned on a guessed device.
    f["devices"][1].as_object_mut().unwrap().remove("device_id");
    let q = listed_in(devices, Some(f), false, Some(MARK_JOURNAL), &[]);
    for d in &q.devices {
        assert!(holds(d, "states no completeness") && !holds(d, "disk write"), "{d:?}");
        assert_ne!(d.word, QualityWord::Usable, "{d:?}");
    }
}

/// Exporters rely on it: no entry would make a device folder or participant read "not judged". Unclosed: the footer adds no device, so only the manifest gives them.
#[test]
fn every_manifest_device_has_a_quality_entry() {
    let devices = serde_json::json!([{"device_id": 1, "label": "Neon A"}, {"device_id": 2, "label": "G3 B"}]);
    let unclosed = listed_in(devices.clone(), None, false, Some(MARK_JOURNAL), &[]);
    assert_eq!(unclosed.devices.iter().map(|d| d.device_id).collect::<Vec<_>>(), vec![1, 2], "{unclosed:?}");
    let mut f = footer(&[device_integrity(true, 0, 0)], true);
    f["devices"][0]["device_id"] = 3.into();
    let closed = listed_in(devices, Some(f), true, Some(MARK_JOURNAL), &[("ep-1.json", pass_file("ep-1", 3))]);
    for id in [1, 2, 3] {
        entry(&closed, id);
    }
}

/// An unreadable manifest, or one of unknown format, is damage, not a software version: problem, its refusal first, artefacts not read.
#[test]
fn a_refused_recording_reads_problem_with_its_refusal() {
    let unversioned = serde_json::json!({
        "session_id": "r", "devices": [{"device_id": 1, "label": "Neon A"}],
        "profile": {"id": null, "name": null, "validation_enabled": true},
    })
    .to_string();
    let info = listed_info(unversioned.into(), Some(footer(&[device_integrity(true, 0, 0)], true)), true, Some(MARK_JOURNAL), &[("ep-1.json", pass_file("ep-1", 1))]);
    let refusal = info.analysis_refusal.clone().unwrap();
    assert!(refusal.contains("no schema_version"), "{refusal}");
    assert!(info.validation.is_none(), "{:?}", info.validation);
    assert_eq!(info.other_format, None);
    let q = info.quality.unwrap();
    assert_eq!(q.word, QualityWord::Problem, "{q:?}");
    assert_eq!(q.reasons[0], refusal, "{q:?}");
    assert_eq!(entry(&q, 1).word, QualityWord::Problem, "{q:?}");
    let torn = listed_info("{torn".into(), None, true, Some(MARK_JOURNAL), &[]);
    let refusal = torn.analysis_refusal.clone().unwrap();
    assert!(refusal.contains("manifest.json") && refusal.contains("analysed") && refusal.contains("exported"), "{refusal}");
    assert!(!refusal.contains("restored"), "the listing's own consequence, not restore's: {refusal}");
    let q = torn.quality.unwrap();
    assert_eq!(q.word, QualityWord::Problem, "{q:?}");
    assert_eq!(q.reasons[0], refusal, "{q:?}");
}

/// A torn manifest names no device, yet the footer's incomplete device keeps its line, under its footer label, in problems and in its own quality entry.
#[test]
fn a_torn_manifest_keeps_its_integrity_lines() {
    let f = footer(&[device_integrity(false, 3, 0)], true);
    let info = listed_info("{torn".into(), Some(f), false, Some(MARK_JOURNAL), &[]);
    let line = "Neon 1: 3 disk writes failed";
    assert!(info.problems.iter().any(|p| p == line), "{:?}", info.problems);
    let q = info.quality.unwrap();
    assert!(q.reasons.iter().any(|r| r == line), "{q:?}");
    assert!(entry(&q, 1).reasons.iter().any(|r| r == line), "{q:?}");
}

#[test]
fn a_reason_for_an_id_outside_the_set_reaches_every_wearer() {
    let devices = serde_json::json!([{"device_id": 1, "label": "Neon A"}, {"device_id": 2, "label": "G3 B"}]);
    let journal = format!("{MARK_JOURNAL}\n{}\n{}", start("e9", 7), complete("e9"));
    let q = listed_in(devices, Some(two_clean()), false, Some(&journal), &[("e9.json", "{torn".into())]);
    assert_eq!(q.devices.len(), 2, "{q:?}");
    for d in &q.devices {
        assert!(holds(d, "e9.json"), "{d:?}");
    }
    let worst = q.devices.iter().map(|d| rank(d.word)).max().unwrap();
    assert_eq!(rank(q.word), worst, "{q:?}");
}

#[test]
fn datasheet_calibration_is_said_per_device() {
    let spec = serde_json::json!({"source": "spec_default"});
    let devices = serde_json::json!([
        {"device_id": 1, "label": "G3 lab", "calibration": spec},
        {"device_id": 2, "label": "G3 b", "calibration": spec},
    ]);
    let q = listed_in(devices, Some(two_clean()), false, Some(MARK_JOURNAL), &[]);
    assert!(!has(&q, ", G3"), "no joined names: {q:?}");
    for d in &q.devices {
        let own: Vec<&String> = d.reasons.iter().filter(|r| r.contains("solved under datasheet camera values")).collect();
        assert_eq!(own.len(), 1, "{d:?}");
        assert!(own[0].starts_with(&format!("{}: ", d.device)), "{d:?}");
        assert_eq!(d.word, QualityWord::Check, "{d:?}");
    }

    // Same label twice, only device 2 on the datasheet: only its entry reads check.
    let devices = serde_json::json!([{"device_id": 1, "label": "Neon"}, {"device_id": 2, "label": "Neon", "calibration": spec}]);
    let q = listed_in(devices, Some(two_clean()), false, Some(MARK_JOURNAL), &[]);
    let words: Vec<QualityWord> = q.devices.iter().map(|d| d.word).collect();
    assert_eq!(words, [QualityWord::Usable, QualityWord::Check], "{q:?}");
}

/// Every catalogue recording with devices: reasons reach a device, the word is the worst device's, a reason naming a device sits only in its entry.
#[test]
fn catalogue_reasons_each_reach_a_device() {
    let root = std::env::temp_dir().join(format!("gazedeck-quality-reach-{}", uuid::Uuid::new_v4()));
    let c = super::dto_samples::catalogue::write(&root);
    let listed = super::listing::recorded_sessions(&root.join("analysed"), &c.profiles);
    std::fs::remove_dir_all(&root).ok();
    let mut torn_seen = false;
    for r in &listed.unwrap() {
        let Some(q) = &r.quality else { continue };
        if r.dir_name == "vs_manifest_torn" {
            torn_seen = true;
            // Footer loss ids give the set when the manifest is unreadable: dropping footer-only devices fails here.
            assert_eq!(q.devices.iter().map(|d| d.device_id).collect::<Vec<_>>(), [1, 2], "{q:?}");
        }
        // No device known (manifest unreadable, no footer devices): recording reasons only, nothing to reach.
        if q.devices.is_empty() {
            continue;
        }
        let id = &r.dir_name;
        assert_eq!(Some(rank(q.word)), q.devices.iter().map(|d| rank(d.word)).max(), "{id}: {q:?}");
        for reason in &q.reasons {
            // Each device states its own usable sentence: its validation basis may differ from the recording's.
            if q.word == QualityWord::Usable && reason.starts_with("Closed and complete") {
                continue;
            }
            assert!(q.devices.iter().any(|d| d.reasons.contains(reason)), "{id}: {reason} in no entry: {q:?}");
            let named: Vec<&DeviceQuality> = q.devices.iter().filter(|d| reason.starts_with(&format!("{}: ", d.device))).collect();
            if let [d] = named[..] {
                for o in q.devices.iter().filter(|o| o.device_id != d.device_id) {
                    assert!(!o.reasons.contains(reason), "{id}: {reason} in {}'s entry", o.device);
                }
            }
        }
    }
    assert!(torn_seen, "catalogue lists manifest_torn");
}

#[test]
fn a_carried_lag_beside_an_unreadable_episode_reads_check() {
    let events = [carried_row(1), start("e1", 1), complete("e1")];
    let q = listed_in(serde_json::json!([surfaced(1, "Neon A", "neon")]), Some(footer_with_loss(loss_block(1000, 0, 0, 0))), false, Some(&jsonl(&events)), &[("e1.json", "{".into())]);
    let neon = entry(&q, 1);
    assert_eq!(neon.word, QualityWord::Check, "{neon:?}");
    let at = |p: &str| neon.reasons.iter().position(|r| r.starts_with(p)).unwrap_or_else(|| panic!("{p}: {neon:?}"));
    // Check-level reasons precede notes: said before the validation sentence, it is check.
    assert!(at("Neon A: gaze is mapped with a scene lag of 34.8 ms carried") < at("Neon A: newest validation episode unreadable: "), "{neon:?}");
}

#[test]
fn an_unreadable_newest_file_is_said_once() {
    let one = serde_json::json!([surfaced(1, "Neon A", "neon")]);
    let two = || serde_json::json!([surfaced(1, "Neon A", "neon"), surfaced(2, "G3 B", DeviceType::TobiiG3.wire_name())]);
    let naming = |r: &[String], f: &str| r.iter().filter(|s| s.contains(f)).cloned().collect::<Vec<_>>();
    // Tied newest file: one sentence, file and consequence together.
    let q = listed_in(one.clone(), Some(footer_with_loss(loss_block(1000, 0, 0, 0))), true, Some(&jsonl(&[start("e1", 1), complete("e1")])), &[("e1.json", "{".into())]);
    let neon = entry(&q, 1);
    let said = naming(&neon.reasons, "e1.json");
    assert_eq!(said.len(), 1, "{neon:?}");
    assert!(said[0].starts_with("Neon A: newest validation episode unreadable: 1 validation file could not be read: e1.json"), "{neon:?}");
    assert!(!q.reasons.iter().any(|r| r.ends_with("episode unreadable.")), "{q:?}");
    assert_eq!(naming(&q.reasons, "e1.json").len(), 1, "{q:?}");
    // Journal Z (unreadable), R, X (unreadable): the newest sentence names X only, Z keeps its own.
    let events = [start("z", 1), complete("z"), start("r", 1), complete("r"), start("x", 1), complete("x")];
    let files = [("z.json", "{".to_string()), ("r.json", pass_file("r", 1)), ("x.json", "{".to_string())];
    let q = listed_in(one, Some(footer_with_loss(loss_block(1000, 0, 0, 0))), true, Some(&jsonl(&events)), &files);
    let neon = entry(&q, 1);
    let newest = naming(&neon.reasons, "newest validation episode unreadable");
    assert_eq!(newest.len(), 1, "{neon:?}");
    assert!(newest[0].contains("x.json") && !newest[0].contains("z.json"), "{neon:?}");
    assert!(holds(neon, "Neon A: 1 validation file could not be read: z.json"), "{neon:?}");
    assert_eq!(naming(&neon.reasons, "x.json").len(), 1, "{neon:?}");
    // Foreign-tied file keeps other device at check: W tied to 7 (outside the set) is no one's newest.
    let events = [start("x", 1), complete("x"), start("w", 7), complete("w"), start("b", 2), complete("b")];
    let files = [("x.json", "{".to_string()), ("w.json", "{".to_string()), ("b.json", pass_file("b", 2))];
    let q = listed_in(two(), Some(two_clean()), true, Some(&jsonl(&events)), &files);
    let (neon, g3) = (entry(&q, 1), entry(&q, 2));
    assert!(holds(g3, "w.json"), "{g3:?}");
    assert_eq!(g3.word, QualityWord::Check, "{g3:?}");
    assert!(naming(&neon.reasons, "newest validation episode unreadable").iter().all(|r| !r.contains("w.json")), "{neon:?}");
    // Untied file stays with NotSaved device: A is unreadable through it, B's newest is not saved.
    let events = [start("b", 2), complete("b")];
    let q = listed_in(two(), Some(two_clean()), true, Some(&jsonl(&events)), &[("u.json", "{".into())]);
    let (neon, g3) = (entry(&q, 1), entry(&q, 2));
    assert!(holds(neon, "Neon A: newest validation episode unreadable: 1 validation file could not be read: u.json"), "{neon:?}");
    assert!(holds(g3, "G3 B: newest validation episode not saved."), "{g3:?}");
    assert!(holds(g3, "u.json"), "{g3:?}");
}

#[test]
fn a_carried_lag_beside_a_cancelled_episode_stays_a_note() {
    let events = [carried_row(1), start("e1", 1)];
    let q = listed_in(serde_json::json!([surfaced(1, "Neon A", "neon")]), Some(footer_with_loss(loss_block(1000, 0, 0, 0))), false, Some(&jsonl(&events)), &[]);
    let neon = entry(&q, 1);
    assert_eq!(neon.word, QualityWord::Usable, "{neon:?}");
    let at = |p: &str| neon.reasons.iter().position(|r| r.starts_with(p)).unwrap_or_else(|| panic!("{p}: {neon:?}"));
    // Notes follow the usable sentence.
    assert!(at("Closed and complete") < at("Neon A: gaze is mapped with a scene lag of 34.8 ms carried"), "{neon:?}");
}

#[test]
fn no_lag_beside_an_unreadable_episode_reads_lag_not_measured() {
    let events = [start("e1", 1), complete("e1")];
    let q = listed_in(
        serde_json::json!([surfaced(1, "Neon A", "neon"), surfaced(2, "G3 B", DeviceType::TobiiG3.wire_name())]),
        Some(two_clean()),
        false,
        Some(&jsonl(&events)),
        &[("e1.json", "{".into())],
    );
    let (neon, g3) = (entry(&q, 1), entry(&q, 2));
    assert_eq!(neon.word, QualityWord::Check, "{neon:?}");
    assert!(neon.reasons.contains(&format!("Neon A: {LAG_NOT_MEASURED}")), "{neon:?}");
    assert!(!holds(g3, LAG_NOT_MEASURED), "{g3:?}");
    assert_eq!(g3.word, QualityWord::Usable, "{g3:?}");
}

/// Validation off, only the G3 validated: the recording's usable sentence says validation was off, as the Neon's does. The set is the full device set (manifest, validation, loss): a loss-only footer device without an episode keeps it off too.
#[test]
fn recording_usable_sentence_follows_its_wearers() {
    let off = "Validation was off in this recording's profile";
    let clean = |id: u32| DeviceFooter { device_id: Some(id), ..loss(&format!("device {id}"), 1000, 0, 0) };
    let only_g3 = with_devices(info(Some(summary(vec![("Neon", None), ("G3", Some(pass()))], &[]))), &["Neon", "G3"]);
    let q = quality_with(&only_g3, false, &[clean(1), clean(2)]);
    assert_eq!(q.word, QualityWord::Usable, "{q:?}");
    assert!(q.reasons[0].contains(off) && !q.reasons[0].contains("validated"), "{q:?}");
    assert!(holds(entry(&q, 1), off), "{q:?}");
    assert!(!holds(entry(&q, 2), off), "{q:?}");

    let both = with_devices(info(Some(summary(vec![("Neon", Some(pass())), ("G3", Some(pass()))], &[]))), &["Neon", "G3"]);
    let q = quality_with(&both, false, &[clean(1), clean(2)]);
    assert!(q.reasons[0].contains(", validated,"), "every wearer validated: {q:?}");
    let q = quality_with(&both, false, &[clean(1), clean(2), clean(3)]);
    assert_eq!((q.word, q.devices.len()), (QualityWord::Usable, 3), "{q:?}");
    assert!(q.reasons[0].contains(off), "loss-only device 3 has no episode: {q:?}");
}

/// c2 note: names the ray missing the plane as in the share and outside-bounds gaze as projected; never says off-surface.
#[test]
fn registration_loss_note_says_outside_gaze_is_projected() {
    let q = quality_with(&info(None), false, &[loss("Neon A", 1000, 0, 200)]);
    let note = q.reasons.iter().find(|r| r.starts_with("Neon A: 20.0% of recorded gaze samples had no usable surface pose live")).unwrap_or_else(|| panic!("{:?}", q.reasons));
    for want in ["not counted toward check", "gaze ray missing its plane", "meets a surface's plane outside its bounds is projected"] {
        assert!(note.contains(want), "{want}: {note}");
    }
    assert!(q.reasons.iter().all(|r| !r.to_lowercase().contains("off-surface")), "{:?}", q.reasons);
}

const NEON_CLAUSE: &str = "Neon marks gaze invalid only while the glasses are not worn: blinks stay valid";
const G3_CLAUSE: &str = "G3 marks gaze invalid whenever it reports no gaze, blinks included";

/// Same c1 counts, same word for every tracker; the check sentence names what c1 counts on the device's tracker, nothing for an unknown one.
#[test]
fn tracker_invalid_sentence_names_what_each_tracker_counts() {
    let base = "Neon A: 30.0% of recorded gaze samples were marked invalid by the tracker, over the 25% that reads check.";
    for (tracker, clause) in [(None, None), (Some(DeviceType::Neon), Some(NEON_CLAUSE)), (Some(DeviceType::TobiiG3), Some(G3_CLAUSE))] {
        let at = |c1: u64| quality_with(&info(None), false, &[DeviceFooter { tracker, ..loss("Neon A", 1000, c1, 0) }]);
        let over = at(300);
        assert_eq!(over.word, QualityWord::Check, "{tracker:?}: {:?}", over.reasons);
        let sentence = &over.reasons[0];
        assert!(sentence.starts_with(base), "{tracker:?}: {sentence}");
        match clause {
            None => assert_eq!(sentence, base),
            Some(c) => assert!(sentence.contains(c), "{tracker:?}: {sentence}"),
        }
        for other in [NEON_CLAUSE, G3_CLAUSE].into_iter().filter(|o| Some(*o) != clause) {
            assert!(!sentence.contains(other), "{tracker:?}: {sentence}");
        }
        let on = at(250);
        assert_eq!(on.word, QualityWord::Usable, "{tracker:?}: {:?}", on.reasons);
    }
}

/// Tracker clause only from the footer device's own manifest match by device_id: never guessed.
#[test]
fn gaze_loss_tracker_comes_from_manifest_device_type() {
    let lossy = || footer_with_loss(loss_block(1000, 300, 0, 0));
    let said = |q: &RecordingQuality, clause: &str| {
        assert!(has(q, "marked invalid by the tracker"), "{:?}", q.reasons);
        has(q, clause)
    };
    let neon = listed(serde_json::json!([{"device_id": 1, "label": "Neon 1", "device_type": "neon"}]), lossy());
    assert!(said(&neon, NEON_CLAUSE) && !has(&neon, G3_CLAUSE), "{:?}", neon.reasons);
    let g3 = listed(serde_json::json!([{"device_id": 1, "label": "G3 1", "device_type": DeviceType::TobiiG3}]), lossy());
    assert!(said(&g3, G3_CLAUSE) && !has(&g3, NEON_CLAUSE), "{:?}", g3.reasons);
    // Footer device 1 absent from the manifest.
    let absent = listed(serde_json::json!([{"device_id": 2, "label": "G3 2", "device_type": DeviceType::TobiiG3}]), lossy());
    assert!(!said(&absent, G3_CLAUSE) && !has(&absent, NEON_CLAUSE), "{:?}", absent.reasons);
    // Footer device without an id beside the only manifest device: no match guessed.
    let mut no_id = lossy();
    no_id["devices"][0].as_object_mut().unwrap().remove("device_id");
    let unmatched = listed(serde_json::json!([{"device_id": 1, "label": "G3 1", "device_type": DeviceType::TobiiG3}]), no_id);
    assert!(!said(&unmatched, G3_CLAUSE) && !has(&unmatched, NEON_CLAUSE), "{:?}", unmatched.reasons);
}

/// A G3 recording through core's writer, 300 of 1000 gaze samples tracker-invalid, `edit` applied to its manifest; its listed quality (CLI `recordings` and GUI both read `listed_recording`).
fn writer_g3_listed(edit: impl FnOnce(&mut serde_json::Value)) -> RecordingQuality {
    use super::test_recording::{edit_manifest, plain_profile, record_trackers};
    let sessions = std::env::temp_dir().join(format!("gazedeck-m78-{}", uuid::Uuid::new_v4()));
    let dir = record_trackers(&sessions, &plain_profile("m78"), &[DeviceType::TobiiG3]);
    edit_manifest(&dir, edit);
    let mut f = footer(&[device_integrity(true, 0, 0)], true);
    f["devices"][0]["device_id"] = 10.into();
    f["devices"][0]["q3_data_loss"] = loss_block(1000, 300, 0, 0);
    std::fs::write(dir.join(gazedeck_core::recording_format::FOOTER_FILE), f.to_string()).unwrap();
    let q = super::listing::listed_recording(&dir, None, true).quality.expect("a quality");
    std::fs::remove_dir_all(&sessions).ok();
    q
}

/// The G3 blink clause reaches a G3 recording the app writes, not only a hand-spelled manifest.
#[test]
fn writer_g3_recording_reads_check_with_the_g3_blink_clause() {
    let q = writer_g3_listed(|_| {});
    assert_eq!(q.word, QualityWord::Check, "{:?}", q.reasons);
    assert!(has(&q, "30.0% of recorded gaze samples were marked invalid by the tracker"), "{:?}", q.reasons);
    assert!(has(&q, G3_CLAUSE) && !has(&q, NEON_CLAUSE), "{:?}", q.reasons);
}

/// A G3 recorded before the shared spelling (`tobiig3`) still lists: tracker unknown, so no clause, never a load failure.
#[test]
fn pre_fix_g3_recording_still_lists_with_tracker_unknown() {
    let q = writer_g3_listed(|m| m["devices"][0]["device_type"] = "tobiig3".into());
    assert_eq!(q.word, QualityWord::Check, "{:?}", q.reasons);
    assert!(has(&q, "30.0% of recorded gaze samples were marked invalid by the tracker"), "{:?}", q.reasons);
    assert!(!has(&q, G3_CLAUSE) && !has(&q, NEON_CLAUSE), "{:?}", q.reasons);
}

/// Footer `time_echo` with `batches` summaries and `exchanges` raw rows.
fn probe_block(batches: usize, exchanges: u64) -> serde_json::Value {
    let samples: Vec<serde_json::Value> =
        (0..batches).map(|k| serde_json::json!({"host_s": 1.7e9 + 5.0 * k as f64, "offset_ms_min_rtt": 1.0, "offset_ms_median": 1.1, "rtt_ms_min": 4.0, "n": 10})).collect();
    serde_json::json!({"sign": "device_minus_host_ms", "method": null, "failures": 3, "exchanges_recorded": exchanges, "samples": samples})
}

const NO_PROBE: &str = "no clock probe reading in this recording, so its gaze is timed on the recording computer by arrival";

/// Dyad: the device without a probe reading reads check with the arrival sentence, its partner keeps its word.
#[test]
fn a_dyad_device_without_probe_reading_reads_check() {
    let devices = serde_json::json!([{"device_id": 1, "label": "Neon 1"}, {"device_id": 2, "label": "Neon 2"}]);
    let mut f = footer(&[device_integrity(true, 0, 0), device_integrity(true, 0, 0)], true);
    f["devices"][0]["time_echo"] = probe_block(0, 0);
    f["devices"][1]["time_echo"] = probe_block(12, 132);
    let q = listed(devices.clone(), f.clone());
    assert_eq!(q.word, QualityWord::Check, "{q:?}");
    assert_eq!(entry(&q, 1).word, QualityWord::Check, "{q:?}");
    assert!(entry(&q, 1).reasons[0].starts_with(&format!("Neon 1: {NO_PROBE}")), "{q:?}");
    assert!(entry(&q, 1).reasons[0].contains("off by tens of ms"), "{q:?}");
    assert_eq!(entry(&q, 2).word, QualityWord::Usable, "{q:?}");
    assert!(!holds(entry(&q, 2), NO_PROBE), "{q:?}");

    // Raw exchanges without a summary may still time export by the probe: not claimed here.
    f["devices"][0]["time_echo"] = probe_block(0, 7);
    let raw = listed(devices, f);
    assert!(!has(&raw, NO_PROBE), "{raw:?}");

    // Direct: a device without the block says nothing.
    let probed = |id: u32, p: Option<ProbeCounts>| DeviceFooter { device_id: Some(id), probe: p, ..loss(&format!("Neon {id}"), 1000, 0, 0) };
    let q = quality_with(&with_devices(info(None), &["Neon 1", "Neon 2"]), false, &[probed(1, None), probed(2, Some(ProbeCounts { batches: 0, exchanges: 0 }))]);
    assert!(!holds(entry(&q, 1), NO_PROBE) && holds(entry(&q, 2), NO_PROBE), "{q:?}");
}

/// One tracker: nothing cross-stream to time, no probe sentence.
#[test]
fn a_single_device_without_probe_reading_says_nothing() {
    let devices = serde_json::json!([{"device_id": 1, "label": "Neon 1"}]);
    let mut f = footer(&[device_integrity(true, 0, 0)], true);
    f["devices"][0]["time_echo"] = probe_block(0, 0);
    let q = listed(devices, f);
    assert_eq!(q.word, QualityWord::Usable, "{q:?}");
    assert!(!has(&q, "clock probe"), "{q:?}");
}
