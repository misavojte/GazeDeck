use super::fixtures::*;


use crate::wall_to_device::WallClockSource;

/// Episodes completing out of start order and a retry reusing its id: export and fixations pair them alike and place each id's bounds on one clock.
#[test]
fn export_and_fixations_share_episode_window() {
    use crate::fixations::stimuli::{StimulusKind, Window};
    use serde_json::json;
    let dir = temp("shared-window");
    let manifest = write_recording(&dir);
    let journal: Vec<serde_json::Value> = [
        (999.6, json!({"type": "ValidationStart", "episode_id": "a", "device_id": 3})),
        (999.8, json!({"type": "ValidationStart", "episode_id": "b", "device_id": 3})),
        (1000.2, json!({"type": "ValidationComplete", "episode_id": "b"})),
        (1000.6, json!({"type": "ValidationComplete", "episode_id": "a"})),
        (1000.7, json!({"type": "ValidationStart", "episode_id": "c", "device_id": 3})),
        (1000.8, json!({"type": "ValidationStart", "episode_id": "c", "device_id": 3})),
        (1001.0, json!({"type": "ValidationComplete", "episode_id": "c"})),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (wall, e))| with(e, json!({"seq": i, "wall_ts": wall})))
    .collect();
    write_zst(&dir.join(gazedeck_core::recording_format::JOURNAL_FILE), &journal);
    let (written, report) = export_with(&dir, &manifest, &dir.join("out"), None);
    assert!(written.warnings.is_empty(), "{:?}", written.warnings);

    let session = crate::recorded_session::RecordedSession::open(&dir).unwrap();
    let clock = session.devices()[0].wall_to_device();
    let stimuli = stimuli_of(&dir);
    let coded = report["episodes"].as_array().unwrap();
    let mut fixation_ids: Vec<String> = Vec::new();
    for s in &stimuli.stimuli()[1..] {
        let StimulusKind::Validation { episode_id, .. } = s.kind() else { panic!("validation") };
        fixation_ids.push(episode_id.clone());
        let Window::Device { start, end, clock: source } = s.window() else { panic!("{episode_id} placed") };
        assert_eq!(source, WallClockSource::TwoWayProbe);
        assert_eq!((Some(start), Some(end)), (clock.device_at(s.wall_start()), clock.device_at(s.wall_end())), "{episode_id}");
        let e = coded.iter().find(|e| e["episode_id"] == episode_id.as_str()).expect("id in export");
        // 30 Hz frames from device 1000 s.
        let nearest = |d: f64| ((d - 1000.0) * 30.0).round();
        let frames: Vec<f64> = e["validate_frames"].as_array().unwrap().iter().map(|f| f.as_f64().unwrap()).collect();
        assert_eq!(frames, [nearest(start), nearest(end)], "{episode_id}");
    }
    assert_eq!(fixation_ids, ["b", "a", "c"], "numbered by completion");
    let mut export_ids: Vec<&str> = coded.iter().map(|e| e["episode_id"].as_str().unwrap()).collect();
    assert_eq!(export_ids, ["a", "b", "c"], "ordered by start");
    export_ids.sort_unstable();
    fixation_ids.sort();
    assert_eq!(export_ids, fixation_ids);
    let c = stimuli.stimuli().iter().find(|s| s.name() == "Validation 3").unwrap();
    assert!((c.wall_start() - 1000.8).abs() < 1e-9, "the retry's start, not the abandoned one's");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn unreadable_probe_falls_back_to_gaze_arrival() {
    let dir = temp("garbage-probe");
    let manifest = write_recording(&dir);
    std::fs::write(probe_path(&dir), b"not zstd at all").unwrap();
    let (written, report) = export_to(&dir, &manifest, &dir.join("out"));
    assert!(written.warnings.iter().any(|w| w.contains("The clock probe file could not be read")), "{:?}", written.warnings);
    assert_eq!(report["clock"]["source"], "gaze_arrival");
    assert!(report["clock"]["note"].as_str().unwrap().starts_with("The clock probe file could not be read"), "{}", report["clock"]["note"]);
    assert!(!report["clock"]["note"].as_str().unwrap().contains("  "), "{}", report["clock"]["note"]);
    assert_eq!(validation_clock(&dir), Some(WallClockSource::GazeArrival));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn missing_probe_falls_back_without_read_warning() {
    let dir = temp("no-probe");
    let manifest = write_recording(&dir);
    std::fs::remove_file(probe_path(&dir)).unwrap();
    let (written, _) = export_to(&dir, &manifest, &dir.join("out"));
    assert!(!written.warnings.iter().any(|w| w.contains("could not be read")), "{:?}", written.warnings);
    assert_eq!(written.warnings.iter().filter(|w| w.contains("holds no clock probe")).count(), 1, "{:?}", written.warnings);
    assert_eq!(validation_clock(&dir), Some(WallClockSource::GazeArrival));
    std::fs::remove_dir_all(dir).ok();
}

/// A session killed mid-write: the rows before the cut still carry the probe (flat beyond the last window), and the operator is told.
#[test]
fn truncated_probe_keeps_rows_read() {
    use crate::fixations::stimuli::Window;
    let dir = temp("cut-probe");
    let manifest = write_recording(&dir);
    write_zst(&probe_path(&dir), &probe_json(999.0, 20_000, 0.0005, 0.5));
    let full = std::fs::read(probe_path(&dir)).unwrap();
    std::fs::write(probe_path(&dir), &full[..full.len() / 2]).unwrap();
    let (written, _) = export_to(&dir, &manifest, &dir.join("out"));
    assert!(written.warnings.iter().any(|w| w.contains("The clock probe file could not be read")), "{:?}", written.warnings);
    let stimuli = stimuli_of(&dir);
    let Window::Device { start, end, clock } = stimuli.stimuli()[1].window() else { panic!("placed") };
    assert_eq!(clock, WallClockSource::TwoWayProbe);
    assert!((start - 1000.5).abs() < 1e-6 && (end - 1001.5).abs() < 1e-6, "probe-mapped: {start} {end}");
    std::fs::remove_dir_all(dir).ok();
}

/// A probe 250 ms behind the gaze stamp clock (gaze would arrive before capture), stepping 10 ms away from the gaze rows: export places coding.tsv and every gaze.csv host_s by gaze arrival, as fixations do; no row is left empty for the step.
#[test]
fn contradicting_probe_falls_back_to_gaze_arrival_in_export() {
    let dir = temp("wrong-probe");
    let manifest = write_recording(&dir);
    let mut probe = probe_json(999.0, 62, 0.5, 0.25);
    probe.extend(probe_json(1030.0, 20, 0.5, 0.24));
    write_zst(&probe_path(&dir), &probe);
    let (written, report) = export_to(&dir, &manifest, &dir.join("out"));
    // As with no probe at all: 425 / 925 / 1425 ms, frames 13 / 28 / 43.
    assert_eq!(
        std::fs::read_to_string(dir.join("out").join("coding.tsv")).unwrap(),
        "event\tstart_frame\tend_frame\nValidate\t13\t28\nSync ET Data\t28\t43\n"
    );
    assert_eq!(report["clock"]["source"], "gaze_arrival");
    assert!(written.warnings.iter().any(|w| w.contains("disagrees with the gaze timestamps")), "{:?}", written.warnings);
    assert!(report["clock"]["note"].as_str().unwrap().starts_with("The clock probe disagrees"), "{}", report["clock"]["note"]);
    assert_eq!(validation_clock(&dir), Some(WallClockSource::GazeArrival));
    assert!(!written.warnings.iter().any(|w| w.contains("host_s is empty")), "{:?}", written.warnings);
    let session = crate::recorded_session::RecordedSession::open(&dir).unwrap();
    let d = &session.devices()[0];
    let clock = d.wall_to_device();
    let probe_rows: Vec<gazedeck_core::recording_format::ClockProbeRow> = probe.iter().map(|v| serde_json::from_value(v.clone()).unwrap()).collect();
    let series = crate::delivery::OffsetSeries::from_probe_rows(&probe_rows, crate::delivery::PROBE_WINDOW_S).unwrap();
    assert!(series.windows.windows(2).any(|p| (p[1].offset_s - p[0].offset_s).abs() > 0.003), "the probe steps");
    let rows = crate::export::SampleRows { gazes: d.gazes(), surfaces: d.surfaces(), journal: session.journal(), device_id: d.device_id(), participant: "P", clock: &clock };
    assert_eq!(crate::export::SampleCsv::write_rows(&mut Vec::new(), &rows, |_, _| {}).unwrap().clock, crate::wall_to_device::HostClock::GazeArrival);
    let text = std::fs::read_to_string(dir.join("out").join("gaze.csv")).unwrap();
    let gaze = crate::fixations::csv::records(&text);
    let h = gaze[0].iter().position(|c| c == "host_s").unwrap();
    for r in &gaze[1..] {
        // Arrival-placed: 75 ms late on the fixture's host + 0.5 s device clock.
        let (host, time): (f64, f64) = (r[h].parse().unwrap(), r[0].parse().unwrap());
        assert!((host - (time - 0.5 + 0.075)).abs() < 0.001, "{r:?}");
    }
    std::fs::remove_dir_all(dir).ok();
}

/// Probe offset steps 10 ms at host 1010, one window after the episode: export places episode and lag changes by gaze arrival, says so per item and warns, as fixations do.
#[test]
fn clock_step_near_episode_is_stated_in_export() {
    let dir = temp("step-probe");
    let manifest = write_recording(&dir);
    let mut probe = probe_json(980.0, 60, 0.5, 0.5);
    probe.extend(probe_json(1010.0, 20, 0.5, 0.49));
    write_zst(&probe_path(&dir), &probe);
    let (written, report) = export_to(&dir, &manifest, &dir.join("out"));
    // As with no probe at all: frames 13 / 28 / 43.
    assert_eq!(
        std::fs::read_to_string(dir.join("out").join("coding.tsv")).unwrap(),
        "event\tstart_frame\tend_frame\nValidate\t13\t28\nSync ET Data\t28\t43\n"
    );
    assert_eq!(report["clock"]["source"], "two_way_probe");
    assert!(!report["clock"]["note"].as_str().unwrap().contains("  "), "{}", report["clock"]["note"]);
    assert_eq!(report["episodes"][0]["clock"], "gaze_arrival");
    let lag_clocks: Vec<&serde_json::Value> = report["scene_lag"]["in_force"].as_array().unwrap().iter().map(|l| &l["clock"]).collect();
    assert_eq!(lag_clocks, [&serde_json::json!("gaze_arrival"), &serde_json::json!("gaze_arrival")]);
    // 3 episode bounds and lag changes, and the fixture's 2 notes beside them.
    assert_eq!(written.warnings.iter().filter(|w| w.contains("steps by more than 3 ms near 5 ")).count(), 1, "{:?}", written.warnings);
    assert_eq!(validation_clock(&dir), Some(WallClockSource::GazeArrival));
    std::fs::remove_dir_all(dir).ok();
}


/// A probe stepping near the gaze rows: the export warns once that `host_s` is empty there and why, the clock note says the same, and no sentence calls `host_s` late or stepping back.
#[test]
fn export_states_empty_host_s_near_a_probe_step() {
    let dir = temp("step-host-s");
    let manifest = write_recording(&dir);
    let mut probe = probe_json(980.0, 60, 0.5, 0.5);
    probe.extend(probe_json(1010.0, 20, 0.5, 0.49));
    write_zst(&probe_path(&dir), &probe);
    let (written, report) = export_to(&dir, &manifest, &dir.join("out"));
    let empty: Vec<&String> = written.warnings.iter().filter(|w| w.contains("gaze.csv host_s is empty on") && w.contains("rows, within about 20 s of each step")).collect();
    assert_eq!(empty.len(), 1, "{:?}", written.warnings);
    assert!(empty[0].contains("late by the delivery delay"), "says why: {}", empty[0]);
    let note = report["clock"]["note"].as_str().unwrap();
    assert!(note.contains("gaze.csv host_s") && note.contains("rows near such a step") && note.contains("clock.host_s_empty_rows counts them"), "{note}");
    for text in written.warnings.iter().map(String::as_str).chain([note]) {
        assert!(!text.contains("runs late") && !text.contains("step back"), "{text}");
    }
    std::fs::remove_dir_all(dir).ok();
}

/// gaze.csv `host_s` cells of an export folder: how many are empty, of how many rows.
fn empty_host_s(out: &std::path::Path) -> (usize, usize) {
    let gaze = crate::fixations::csv::records(&std::fs::read_to_string(out.join("gaze.csv")).unwrap());
    let h = gaze[0].iter().position(|c| c == "host_s").unwrap();
    (gaze[1..].iter().filter(|r| r[h].is_empty()).count(), gaze.len() - 1)
}

/// `clock.host_s_empty_rows` is the folder's empty `host_s` cells: some near a probe step, none on a clean probe or on gaze arrival.
#[test]
fn export_report_counts_empty_host_s_rows() {
    let dir = temp("count-host-s");
    let manifest = write_recording(&dir);
    let (_, report) = export_to(&dir, &manifest, &dir.join("clean"));
    assert_eq!(report["schema"], crate::export::export_report::EXPORT_REPORT_SCHEMA);
    assert_eq!((report["clock"]["source"].as_str(), report["clock"]["host_s_empty_rows"].as_u64()), (Some("two_way_probe"), Some(0)));
    assert_eq!(empty_host_s(&dir.join("clean")).0, 0);
    let mut probe = probe_json(980.0, 60, 0.5, 0.5);
    probe.extend(probe_json(1010.0, 20, 0.5, 0.49));
    write_zst(&probe_path(&dir), &probe);
    let (_, report) = export_to(&dir, &manifest, &dir.join("step"));
    let (empty, _) = empty_host_s(&dir.join("step"));
    assert!(empty > 0, "the step empties rows");
    assert_eq!(report["clock"]["host_s_empty_rows"].as_u64(), Some(empty as u64));
    std::fs::remove_file(probe_path(&dir)).unwrap();
    let (_, report) = export_to(&dir, &manifest, &dir.join("arrival"));
    assert_eq!((report["clock"]["source"].as_str(), report["clock"]["host_s_empty_rows"].as_u64()), (Some("gaze_arrival"), Some(0)));
    std::fs::remove_dir_all(dir).ok();
}

/// A probe step with contiguous windows: the warning counts the empty rows as `n of N`, the step only.
#[test]
fn probe_step_warning_counts_empty_rows() {
    let dir = temp("step-count");
    let manifest = write_recording(&dir);
    let mut probe = probe_json(980.0, 60, 0.5, 0.5);
    probe.extend(probe_json(1010.0, 20, 0.5, 0.49));
    write_zst(&probe_path(&dir), &probe);
    let (written, _) = export_to(&dir, &manifest, &dir.join("out"));
    let (n, total) = empty_host_s(&dir.join("out"));
    let w: Vec<&String> = written.warnings.iter().filter(|w| w.contains("gaze.csv host_s is empty on")).collect();
    assert_eq!(w.len(), 1, "{:?}", written.warnings);
    assert!(w[0].contains("steps by more than 3 ms") && w[0].contains(&format!("empty on {n} of {total} rows")), "{}", w[0]);
    assert!(!w[0].contains("silent") && !w[0].contains("of these"), "{}", w[0]);
    std::fs::remove_dir_all(dir).ok();
}

/// Export of the fixture with a probe of `rtt_ms` round trip reading `behind_ms` behind gaze arrival (fixture transit 75 ms, device = host + 0.5 s), spanning every gaze row.
fn export_with_probe(name: &str, rtt_ms: f64, behind_ms: f64) -> (std::path::PathBuf, crate::export::DeviceExport, serde_json::Value) {
    let dir = temp(name);
    let manifest = write_recording(&dir);
    write_zst(&probe_path(&dir), &probe_json_rtt(990.0, 60, 0.5, 0.5 - 0.075 - behind_ms / 1000.0, rtt_ms));
    let (written, report) = export_to(&dir, &manifest, &dir.join("out"));
    (dir, written, report)
}

/// Every gaze.csv row's `host_s` minus its `time_s`.
fn host_minus_time(out: &std::path::Path) -> Vec<f64> {
    let gaze = crate::fixations::csv::records(&std::fs::read_to_string(out.join("gaze.csv")).unwrap());
    let h = gaze[0].iter().position(|c| c == "host_s").unwrap();
    gaze[1..].iter().map(|r| r[h].parse::<f64>().unwrap() - r[0].parse::<f64>().unwrap()).collect()
}

fn assert_rejected(written: &crate::export::DeviceExport, report: &serde_json::Value) {
    assert_eq!(report["clock"]["source"], "gaze_arrival");
    assert!(written.warnings.iter().any(|w| w.contains("disagrees with the gaze timestamps")), "{:?}", written.warnings);
    assert!(report["clock"]["note"].as_str().unwrap().starts_with("The clock probe disagrees"), "{}", report["clock"]["note"]);
    assert!(report["clock"]["probe_error_bound_ms"].is_null(), "{}", report["clock"]);
}

/// 40 ms round trip, 15 ms behind gaze arrival: inside the probe's own error bound, so it is kept and places every row.
#[test]
fn high_round_trip_genuine_probe_is_kept() {
    let (dir, written, report) = export_with_probe("rtt-kept", 40.0, 15.0);
    assert_eq!(report["clock"]["source"], "two_way_probe", "{:?}", written.warnings);
    assert!((report["clock"]["probe_error_bound_ms"].as_f64().unwrap() - 20.0).abs() < 1e-6, "{}", report["clock"]);
    for d in host_minus_time(&dir.join("out")) {
        assert!((d + 0.410).abs() < 0.001, "probe-placed: {d}");
    }
    std::fs::remove_dir_all(dir).ok();
}

/// The same 15 ms behind on a 2 ms round trip: past the probe's bound, rejected device-wide.
#[test]
fn low_round_trip_probe_behind_gaze_is_rejected() {
    let (dir, written, report) = export_with_probe("rtt-low", 2.0, 15.0);
    assert_rejected(&written, &report);
    let session = crate::recorded_session::RecordedSession::open(&dir).unwrap();
    assert!(session.devices()[0].wall_to_device().probe_contradicted());
    std::fs::remove_dir_all(&dir).ok();
    let (dir, _, report) = export_with_probe("rtt-low-genuine", 2.0, 0.0);
    assert!((report["clock"]["probe_error_bound_ms"].as_f64().unwrap() - 1.0).abs() < 1e-6, "{}", report["clock"]);
    std::fs::remove_dir_all(dir).ok();
}

/// 40 ms round trip, 25 ms behind: past half the round trip, rejected; every row placed by gaze arrival.
#[test]
fn high_round_trip_contradicting_probe_is_rejected() {
    let (dir, written, report) = export_with_probe("rtt-high-bad", 40.0, 25.0);
    assert_rejected(&written, &report);
    for d in host_minus_time(&dir.join("out")) {
        assert!((d - (-0.5 + 0.075)).abs() < 0.001, "arrival-placed: {d}");
    }
    std::fs::remove_dir_all(dir).ok();
}
