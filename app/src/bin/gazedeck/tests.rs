use super::*;
use std::time::Duration;
use super::cli::*;
use super::export::*;
use super::record::*;
use super::stdout_queue::*;
use super::stdin_lines::*;
use super::protocol::stop_reason;

fn args(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| (*w).to_string()).collect()
}

fn device(device_id: u32, label: &str) -> gazedeck_app::DeviceStatus {
    unit(device_id, label, &format!("SERIAL-{device_id}"))
}

fn unit(device_id: u32, label: &str, hardware_id: &str) -> gazedeck_app::DeviceStatus {
    gazedeck_app::DeviceStatus {
        device_id,
        name: label.to_string(),
        label: label.to_string(),
        hardware_id: hardware_id.to_string(),
        address: "192.0.2.1".into(),
        port: 8080,
        active: false,
        device_type: gazedeck_core::device::DeviceType::Neon,
        reachable: true,
        unreachable_for_s: None,
        manual: false,
        calibration_source: gazedeck_core::camera::CalibrationSource::Device,
        calibration_miss: None,
        battery: None,
    }
}

/// Each `devices` object carries `battery`: `null` when unread, else `{level_pct, charging, band, age_s, stale, warns}`.
#[test]
fn devices_json_carries_battery() {
    let mut read = device(1, "Neon");
    read.battery = Some(gazedeck_app::BatteryStatus::of(gazedeck_core::device::Battery { level_pct: 14, charging: None }, 12));
    let line = serde_json::json!({ "devices": [read, device(2, "Neon 2")] });
    let d = &line["devices"];
    assert_eq!(d[0]["battery"], serde_json::json!({"level_pct": 14, "charging": null, "band": "low", "age_s": 12, "stale": false, "warns": true}));
    assert!(d[1]["battery"].is_null() && d[1].get("battery").is_some(), "null, not absent");
}

/// `devices` objects (and `status`) say where the camera calibration came from and why it is the datasheet's.
#[test]
fn the_devices_line_carries_the_calibration_source() {
    use gazedeck_core::camera::{CalibrationMiss, CalibrationSource};
    let mut empty_card = unit(1, "Tobii G3 1", "TG03B-1");
    empty_card.calibration_source = CalibrationSource::SpecDefault;
    empty_card.calibration_miss = Some(CalibrationMiss::NothingToRead);
    let mut refused = unit(2, "Tobii G3 2", "TG03B-2");
    refused.calibration_source = CalibrationSource::SpecDefault;
    refused.calibration_miss = Some(CalibrationMiss::NotRead("no answer within 5 s".into()));
    let mut kept = unit(3, "Tobii G3 3", "TG03B-3");
    kept.calibration_source = CalibrationSource::Cache;
    let mut swapped = unit(5, "Tobii G3 5", "TG03B-5");
    swapped.calibration_source = CalibrationSource::SpecDefault;
    swapped.calibration_miss = Some(CalibrationMiss::OtherHeadUnit { recorded: "H1".into(), attached: "H2".into() });
    let line = serde_json::json!({ "devices": [empty_card, refused, kept, device(4, "Neon"), swapped] });
    let d = &line["devices"];
    assert_eq!(d[0]["calibration_source"], "spec_default");
    assert_eq!(d[0]["calibration_miss"], "nothing_to_read");
    assert_eq!(d[1]["calibration_miss"]["not_read"], "no answer within 5 s");
    assert_eq!(d[2]["calibration_source"], "cache");
    assert!(d[2]["calibration_miss"].is_null() && d[2].get("calibration_miss").is_some(), "null, not absent");
    assert_eq!(d[3]["calibration_source"], "device");
    assert_eq!(d[4]["calibration_miss"], serde_json::json!({"other_head_unit": {"recorded": "H1", "attached": "H2"}}));
}

/// `--device` is repeatable; activation order follows argument order, not discovery order.
#[test]
fn record_options_accumulate_devices_in_the_order_given() {
    let opts = parse_record_options(&args(&[
        "--device", "Pupil Neon 2", "--device", "A1B2C3", "--label", "pilot", "--duration", "90",
    ]))
    .unwrap_or_else(|_| panic!("valid options"));
    assert_eq!(opts.devices, [DeviceArg::Named("Pupil Neon 2".into()), DeviceArg::Named("A1B2C3".into())]);
    assert_eq!(opts.label.as_deref(), Some("pilot"));
    assert_eq!(opts.duration, Some(Duration::from_secs(90)));
    assert!(!opts.all_events, "the 30 Hz live state is opt-in");
}

/// A flag with no value, an unparseable number and an unknown flag are usage errors, not silent defaults.
#[test]
fn malformed_record_options_are_usage_errors() {
    for bad in [
        args(&["--label"]),
        args(&["--duration", "soon"]),
        args(&["--connect-timeout", "later"]),
        args(&["--events", "some"]),
        args(&["--colour", "red"]),
    ] {
        assert!(
            matches!(parse_record_options(&bad), Err(Failure::Usage(_))),
            "{bad:?} should not parse"
        );
    }
}

/// `--sample-every-n` and `--frame-retention` are rejected with a message, not silently accepted.
#[test]
fn the_removed_sampling_options_are_refused() {
    for gone in [args(&["--sample-every-n", "30"]), args(&["--frame-retention", "continuous"])] {
        let Err(Failure::Usage(msg)) = parse_record_options(&gone) else {
            panic!("{gone:?} must be a usage error");
        };
        assert!(msg.contains("unknown option"), "{msg}");
    }
}

/// `export` takes sessions in any order around `--out`; no session, a bare
/// `--out` and an unknown flag are usage errors.
#[test]
fn export_options_parse_sessions_and_the_output_folder() {
    let opts = parse_export_options(&args(&["a", "--out", "exp", "b"])).unwrap_or_else(|_| panic!("valid options"));
    assert_eq!(opts.dirs, [std::path::PathBuf::from("a"), std::path::PathBuf::from("b")]);
    assert_eq!(opts.out, Some(std::path::PathBuf::from("exp")));
    for bad in [args(&[]), args(&["a", "--out"]), args(&["a", "--gazemapper"])] {
        assert!(matches!(parse_export_options(&bad), Err(Failure::Usage(_))), "{bad:?} should not parse");
    }
}

/// No `--device`: every discovered tracker; an unmatched name fails and names what was found.
#[test]
fn unmatched_device_arguments_fail_and_list_what_was_found() {
    let found = vec![device(0, "Pupil Neon 1"), device(1, "Tobii G3 1")];

    let all = choose_devices(&found, &[]).unwrap_or_else(|_| panic!("all devices"));
    assert_eq!(all, [(0, "Pupil Neon 1".into()), (1, "Tobii G3 1".into())]);

    let Err(Failure::Failed(msg)) = choose_devices(&found, &args(&["Pupil Neon 9"])) else {
        panic!("an unmatched device must fail");
    };
    assert!(msg.contains("Pupil Neon 1") && msg.contains("Tobii G3 1"), "{msg}");

    assert!(
        matches!(choose_devices(&[], &[]), Err(Failure::Failed(_))),
        "an empty network is not an empty session"
    );
}

/// The CLI never filters `device:log` by text (it would drop WARN "stream ended" and panics). Every level prints; only the 30 Hz live state waits for `--events all`.
#[test]
fn every_device_log_is_printed_at_any_level() {
    use gazedeck_app::AppEvent;
    use gazedeck_core::logging::LogTopic;
    for level in ["DEBUG", "INFO", "WARN", "ERROR"] {
        for (topic, word) in [(LogTopic::Link, "link"), (LogTopic::General, "general"), (LogTopic::WriteFailures, "write_failures")] {
            let log = AppEvent::DeviceLog {
                device_id: 1,
                level: level.into(),
                message: "gaze stream ended: stream task panicked (attempt 1)".into(),
                topic,
            };
            assert!(prints(&log, false), "{level} {word} prints by default");
            assert!(prints(&log, true), "{level} {word} prints with --events all");
            let line = super::protocol::event_line(&log);
            assert_eq!(line["data"]["topic"], word, "the printed line names its topic");
        }
    }
    let left = AppEvent::ConsumerLeft { peer: "10.0.0.5:51234".into(), remaining: 0, close_code: None };
    assert!(prints(&left, false), "a consumer leaving prints by default");
    let live = AppEvent::LiveState { device_id: 1, state: Box::default(), episode: None };
    assert!(!prints(&live, false), "the live state is held back by default");
    assert!(prints(&live, true), "and printed with --events all");
}

/// `device:window` carries each surface's own pose counts, in profile order, as the GUI event does; a never-registered surface has judged frames and no accepted one.
#[test]
fn device_window_line_carries_surface_counts() {
    use gazedeck_app::AppEvent;
    use gazedeck_core::live::{PoseBin, SecondBins, SurfacePoseCounts};
    let mut bin = PoseBin { frames: 30, accepted: 30, n_surfaces: 2, ..PoseBin::default() };
    bin.surfaces[0] = SurfacePoseCounts { judged: 30, accepted: 30, accepted_tracked: 4, accepted_forward_blur: 2, rejected_no_pose: 0 };
    bin.surfaces[1] = SurfacePoseCounts { judged: 30, rejected_no_pose: 30, ..SurfacePoseCounts::default() };
    let mut bins = SecondBins::default();
    bins.merge_pose(10, &bin);
    let (gaze, pose) = bins.recent(3);
    let event = AppEvent::Window { device_id: 1, gaze, pose, max_reproj_err_px: 2.0, max_pose_age_ms: 50.0, probe: None };
    assert!(prints(&event, false), "the window line prints by default");
    let line = serde_json::json!({ "event": event.name(), "data": event.payload() }).to_string();
    let v: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v["event"], "device:window");
    let surfaces = v["data"]["pose"][0]["surfaces"].as_array().expect("pose bins carry `surfaces`");
    assert_eq!(surfaces.len(), 2, "one object per profile surface");
    let get = |i: usize, k: &str| surfaces[i][k].as_u64();
    assert_eq!(
        (get(0, "judged"), get(0, "accepted"), get(0, "accepted_tracked"), get(0, "accepted_forward_blur"), get(0, "rejected_no_pose")),
        (Some(30), Some(30), Some(4), Some(2), Some(0)),
        "surface 0 in profile order"
    );
    assert_eq!((get(1, "judged"), get(1, "accepted"), get(1, "rejected_no_pose")), (Some(30), Some(0), Some(30)), "never registered");
}

/// A controller that stops reading must not stall a session: the sink is called from per-packet
/// paths and the control loop, so a blocking write would stop a driver's socket reader and
/// `--duration`/`stop`/Ctrl-C. The writer is held on a warm-up line and the queue overrun: every
/// send returns, and the loss is counted so a resumed reader learns of the gap.
#[test]
fn a_controller_that_stops_reading_cannot_block_the_session() {
    let out = StdoutQueue::capturing();
    let overrun = 64;
    let line = serde_json::json!({ "event": "device:window" });
    out.hold_writer_on(&serde_json::json!({ "event": "warm-up" }));

    let started = std::time::Instant::now();
    for _ in 0..StdoutQueue::CAPACITY + overrun {
        out.send(&line);
    }
    let elapsed = started.elapsed();

    assert!(
        elapsed < Duration::from_secs(1),
        "sending past a full queue took {elapsed:?}; it must never block"
    );
    assert_eq!(out.dropped(), overrun as u64, "everything past the queue depth is dropped, and counted exactly");
    // The backlog survives, the trailing gap marked once after it.
    out.set_gate(true);
    let lines = out.captured();
    assert_eq!(lines.len(), StdoutQueue::CAPACITY + 2);
    assert_eq!(lines.last(), Some(&serde_json::json!({ "dropped_events": overrun })));
}

/// Each gap is one `dropped_events` line with its own count, after every line queued before the gap
/// and right before the first line accepted after it.
#[test]
fn stdout_gap_is_marked_before_the_first_line_after_it() {
    let out = StdoutQueue::capturing();
    let cap = StdoutQueue::CAPACITY;
    let line = |tag: &str, i: usize| serde_json::json!({ "line": format!("{tag}{i}") });
    let mut expected = Vec::new();
    let mut written = 0;
    for (tag, lost) in [("a", 7), ("c", 13)] {
        out.hold_writer_on(&line(tag, 0));
        expected.push(line(tag, 0));
        for i in 1..=cap {
            out.send(&line(tag, i));
            expected.push(line(tag, i));
        }
        for i in 0..lost {
            out.send(&line("lost", i));
        }
        written += cap as u64 + 1;
        out.release_until_written(written);
        out.send(&line("after-", 0));
        expected.push(serde_json::json!({ "dropped_events": lost }));
        expected.push(line("after-", 0));
        written += 1;
        out.release_until_written(written);
    }
    assert_eq!(out.captured(), expected);
}

/// Drops no later line carries are marked by `finish` once the writer catches up; a send after
/// `finish` is refused and counted, never written, never marked: nothing follows the final rows.
#[tokio::test]
async fn stdout_finish_marks_trailing_drops_and_refuses_later_sends() {
    let out = StdoutQueue::capturing();
    let lost = 5;
    out.hold_writer_on(&serde_json::json!({ "line": 0 }));
    for i in 1..=StdoutQueue::CAPACITY {
        out.send(&serde_json::json!({ "line": i }));
    }
    for _ in 0..lost {
        out.send(&serde_json::json!({ "line": "lost" }));
    }
    out.set_gate(true);
    out.finish().await;
    out.send(&serde_json::json!({ "stopped": "too late" }));
    assert_eq!(out.dropped(), lost + 1, "the late send counts as dropped");
    let lines = out.captured();
    assert_eq!(lines.len(), StdoutQueue::CAPACITY + 2, "{:?}", lines.last());
    assert_eq!(lines.last(), Some(&serde_json::json!({ "dropped_events": lost })), "written lines end at the trailing marker");
}

/// A writer blocked at record end (controller stopped reading) cannot hold `finish` past its deadline.
#[tokio::test(start_paused = true)]
async fn stdout_finish_is_bounded_behind_a_held_writer() {
    let out = StdoutQueue::capturing();
    out.hold_writer_on(&serde_json::json!({ "line": 0 }));
    for i in 0..StdoutQueue::CAPACITY + 3 {
        out.send(&serde_json::json!({ "line": i }));
    }
    tokio::time::timeout(Duration::from_secs(7), out.finish()).await.expect("finish returns at its deadline");
    out.set_gate(true);
    let lines = out.captured();
    assert_eq!(lines.last(), Some(&serde_json::json!({ "dropped_events": 3 })));
}

/// Only the exact word `stop` ends a recording: a typo, blank line, comment or half-typed command continues.
#[test]
fn only_the_word_stop_ends_a_recording() {
    assert_eq!(parse_control("stop"), ControlCommand::Stop);
    for line in ["", "   ", "# start of block 2", "sto", "stop now", "quit", "segment"] {
        assert_ne!(parse_control(line), ControlCommand::Stop, "'{line}' must not stop");
    }
}

/// Control grammar edge cases: a cancel reason is the rest of the line; a non-numeric device id is reported.
#[test]
fn control_lines_parse_to_the_commands_they_name() {
    assert_eq!(parse_control("segment start calibration"),
               ControlCommand::SegmentStart("calibration".into()));
    assert_eq!(parse_control("  segment end free_use  "),
               ControlCommand::SegmentEnd("free_use".into()));
    assert_eq!(parse_control("validation start 2"), ControlCommand::ValidationStart("2".into()));
    assert_eq!(
        parse_control("validation start Pupil Neon 1"),
        ControlCommand::ValidationStart("Pupil Neon 1".into()),
        "a label may hold spaces"
    );
    assert_eq!(parse_control("validation nod a1b2c3d4"), ControlCommand::ValidationNod("a1b2c3d4".into()));
    assert_eq!(parse_control("validation progress a1b2c3d4"), ControlCommand::ValidationProgress("a1b2c3d4".into()));
    assert!(matches!(parse_control("validation nod"), ControlCommand::Unrecognised(_)));
    assert_eq!(parse_control("validation complete a1b2c3d4"),
               ControlCommand::ValidationComplete("a1b2c3d4".into()));
    assert_eq!(
        parse_control("validation cancel a1b2c3d4 participant blinked through target 3"),
        ControlCommand::ValidationCancel {
            episode: "a1b2c3d4".into(),
            reason: "participant blinked through target 3".into(),
        },
        "the reason is the rest of the line, spaces and all"
    );
    assert_eq!(
        parse_control("validation cancel a1b2c3d4"),
        ControlCommand::ValidationCancel {
            episode: "a1b2c3d4".into(),
            reason: "cancelled".into(),
        },
        "a reasonless cancel still journals; refusing it strands the capture"
    );
    assert!(matches!(parse_control("validation start"), ControlCommand::Unrecognised(_)));
}

/// `--device` names a unit by label (exact) or serial (any case), never by the per-run numeric id. A value that is one device's label and another's serial is refused naming both; a unit named twice is chosen once.
#[test]
fn a_device_is_chosen_by_label_or_serial_never_by_run_id() {
    let found = vec![
        unit(1, "Pupil Neon 1", "A1B2C3"),
        unit(2, "Tobii G3 1", "TG03B-080200004381"),
    ];
    let by_label = choose_devices(&found, &args(&["Tobii G3 1"])).unwrap_or_else(|_| panic!("by label"));
    assert_eq!(by_label, [(2, "Tobii G3 1".to_string())]);
    let by_serial =
        choose_devices(&found, &args(&["tg03b-080200004381"])).unwrap_or_else(|_| panic!("by serial"));
    assert_eq!(by_serial, [(2, "Tobii G3 1".to_string())], "a serial in any case");

    let Err(Failure::Failed(msg)) = choose_devices(&found, &args(&["1"])) else {
        panic!("a run id must be refused");
    };
    assert!(msg.contains("Pupil Neon 1 (A1B2C3)") && msg.contains("Tobii G3 1 (TG03B-080200004381)"), "{msg}");

    let twice = choose_devices(&found, &args(&["Pupil Neon 1", "a1b2c3"])).unwrap_or_else(|_| panic!("twice"));
    assert_eq!(twice, [(1, "Pupil Neon 1".to_string())], "one unit, chosen once");

    let clash = vec![unit(1, "LEFT", "RIGHT"), unit(2, "RIGHT", "B2")];
    let Err(Failure::Failed(msg)) = choose_devices(&clash, &args(&["RIGHT"])) else {
        panic!("an ambiguous value must be refused");
    };
    assert!(msg.contains("LEFT (RIGHT)") && msg.contains("RIGHT (B2)"), "{msg}");
}

/// `validation start` uses the same resolver and keeps the stable run id. A miss lists `label (hardware id)`.
#[test]
fn validation_start_names_a_device_by_label_serial_or_run_id() {
    let active = vec![unit(3, "Pupil Neon 1", "A1B2C3"), unit(4, "Tobii G3 1", "TG03B-1")];
    for want in ["Pupil Neon 1", "a1b2c3", "3"] {
        let hit = resolve_device(&active, want, true).unwrap_or_else(|e| panic!("{want}: {e}"));
        assert_eq!(hit.device_id, 3, "{want}");
    }
    let Err(msg) = resolve_device(&active, "nosuch", true) else { panic!("a miss must fail") };
    assert!(msg.contains("Pupil Neon 1 (A1B2C3)") && msg.contains("Tobii G3 1 (TG03B-1)"), "{msg}");
    assert!(resolve_device(&[], "3", true).is_err(), "no active device is an error line, not a crash");
}

/// `gazedeck devices` objects carry the hardware id, what `--device` takes.
#[test]
fn a_device_status_carries_its_hardware_id() {
    let json = serde_json::to_value(unit(1, "Pupil Neon 1", "A1B2C3")).unwrap_or_default();
    assert_eq!(json["hardware_id"], "A1B2C3");
}

/// A line source already at EOF, as `stdin=DEVNULL`, `< NUL` and Task Scheduler give.
fn closed_stdin() -> StdinLines {
    tokio::sync::mpsc::channel(1).1
}

/// A stop signal that never arrives.
fn no_signal() -> std::future::Pending<&'static str> {
    std::future::pending()
}

/// With `--duration`, stdin at EOF means "no more commands", not "stop".
#[tokio::test(start_paused = true)]
async fn stdin_eof_with_a_duration_runs_to_the_duration() {
    let duration = Duration::from_secs(90);
    let started = tokio::time::Instant::now();
    let why = control_loop(closed_stdin(), no_signal(), Some(duration), |_| async { Control::Continue }).await;
    let took = started.elapsed();
    assert_eq!(why, stop_reason::DURATION_ELAPSED);
    assert!(took >= duration && took < duration + Duration::from_millis(100), "ended after {took:?}");
}

/// Without `--duration`, stdin closing ends the run.
#[tokio::test(start_paused = true)]
async fn stdin_eof_without_a_duration_stops() {
    let why = control_loop(closed_stdin(), no_signal(), None, |_| async { Control::Continue }).await;
    assert_eq!(why, stop_reason::STDIN_CLOSED);
}

/// A signal ends the loop with its own reason, whatever stdin is doing.
#[tokio::test(start_paused = true)]
async fn a_stop_signal_ends_the_loop_with_its_reason() {
    let (_held_open, lines) = tokio::sync::mpsc::channel::<String>(1);
    let signal = async {
        tokio::time::sleep(Duration::from_secs(3)).await;
        stop_reason::TERMINATED
    };
    let started = tokio::time::Instant::now();
    let why = control_loop(lines, signal, Some(Duration::from_secs(90)), |_| async { Control::Continue }).await;
    assert_eq!(why, stop_reason::TERMINATED);
    assert!(started.elapsed() < Duration::from_secs(4));
}

/// A read error ends the line stream as EOF does.
#[test]
fn a_stdin_read_error_is_eof() {
    struct Broken(bool);
    impl std::io::Read for Broken {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if std::mem::replace(&mut self.0, true) {
                return Err(std::io::Error::other("pipe broke"));
            }
            let line = b"status\n";
            buf[..line.len()].copy_from_slice(line);
            Ok(line.len())
        }
    }
    let mut got = Vec::new();
    pump_lines(std::io::BufReader::new(Broken(false)), |l| {
        got.push(l);
        true
    });
    assert_eq!(got, vec!["status".to_string()], "the line before the error, then the end");
}

/// A non-UTF-8 line is answered as unrecognised, not read as stdin closing; the later `stop` still ends the run.
#[tokio::test(start_paused = true)]
async fn a_non_utf8_line_is_answered_not_a_stop() {
    let bytes: &[u8] = b"segment start a\r\nst\xffop\nstop\n";
    let mut lines = Vec::new();
    pump_lines(bytes, |l| {
        lines.push(l);
        true
    });
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0], "segment start a", "CRLF stripped");
    assert!(matches!(parse_control(&lines[1]), ControlCommand::Unrecognised(_)));

    let (tx, rx) = tokio::sync::mpsc::channel(8);
    for l in lines {
        tx.send(l).await.unwrap();
    }
    let mut seen = Vec::new();
    let why = control_loop(rx, no_signal(), Some(Duration::from_secs(90)), |line| {
        let control = if parse_control(&line) == ControlCommand::Stop { Control::Stop } else { Control::Continue };
        seen.push(line);
        async move { control }
    })
    .await;
    assert_eq!(why, stop_reason::STOP_REQUESTED);
    assert_eq!(seen.len(), 3, "the bad line was handed on, then the stop");
}

/// A `--duration` deadline passing mid-command lets it finish and answer, then ends the loop (racing the handler would drop it after its episode left the session).
#[tokio::test(start_paused = true)]
async fn a_deadline_during_a_command_lets_it_answer() {
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    tx.send("validation complete ep".to_string()).await.unwrap();
    let answered = std::cell::Cell::new(false);
    let why = control_loop(rx, no_signal(), Some(Duration::from_secs(1)), |_| async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        answered.set(true);
        Control::Continue
    })
    .await;
    assert!(answered.get(), "the command ran to its answer");
    assert_eq!(why, stop_reason::DURATION_ELAPSED);
    drop(tx);
}

/// A stop signal arriving mid-command is not lost: the command answers, then the loop ends with its reason.
#[tokio::test(start_paused = true)]
async fn a_signal_during_a_command_is_kept() {
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    tx.send("validation complete ep".to_string()).await.unwrap();
    let signal = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        stop_reason::TERMINATED
    };
    let answered = std::cell::Cell::new(false);
    let why = control_loop(rx, signal, Some(Duration::from_secs(90)), |_| async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        answered.set(true);
        Control::Continue
    })
    .await;
    assert!(answered.get(), "the command ran to its answer");
    assert_eq!(why, stop_reason::TERMINATED);
    drop(tx);
}

/// The `version` line names the build and both rules revisions; `build_commit` is null exactly when none was recorded.
#[test]
fn the_version_line_carries_the_build_and_both_revisions() {
    use gazedeck_analysis::provenance;
    let mut line = serde_json::Value::Null;
    super::version_line(|l| line = l.clone());
    let version = super::protocol::ProtocolVersion::parse(super::protocol::PROTOCOL_VERSION).unwrap();
    assert_eq!(line["protocol"].as_u64(), Some(u64::from(version.major)), "{line}");
    assert_eq!(line["protocol_minor"].as_u64(), Some(u64::from(version.minor)), "{line}");
    assert_eq!(line["fixations_revision"], provenance::FIXATIONS_REVISION);
    assert_eq!(line["delivery_revision"], provenance::DELIVERY_REVISION);
    assert_eq!(line, super::protocol::version_line_of(provenance::build_commit()), "one builder for the binary and the contract samples");
    match provenance::build_commit() {
        Some(c) => assert_eq!(line["build_commit"], c),
        None => assert!(line.get("build_commit").is_some_and(serde_json::Value::is_null), "{line}"),
    }
}

pub(crate) fn temp_gazedeck(tag: &str) -> (gazedeck_app::GazeDeck, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("gazedeck-cli-{tag}-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_app::GazeDeck::at(root.join("config"), gazedeck_app::null_sink());
    (gazedeck, root)
}

fn the_held_line(out: &StdoutQueue) -> serde_json::Value {
    out.captured().into_iter().next().expect("a line was sent")
}

/// The `recording` line reads the live free disk itself.
#[tokio::test]
async fn recording_line_reads_the_live_free_disk() {
    let (gazedeck, root) = temp_gazedeck("p62-recording");
    let out = StdoutQueue::capturing();
    let session_dir = send_recording_line(&gazedeck, &out).await;
    assert_eq!(session_dir, None);
    let line = the_held_line(&out);
    let recording = &line["recording"];
    assert!(recording.as_object().unwrap().contains_key("session_dir"));
    assert!(recording["session_dir"].is_null(), "no session is open");
    assert!(recording["free_disk_bytes"].as_u64().is_some(), "{line}");
    assert!(recording["free_disk_error"].is_null(), "{line}");
    std::fs::remove_dir_all(&root).ok();
}

/// Every `status` reads the free disk afresh; a failed read is `null` plus the reason inside the whole status.
#[tokio::test]
async fn status_command_answers_free_disk_bytes() {
    let (gazedeck, root) = temp_gazedeck("p62-status");
    let out = StdoutQueue::capturing();
    handle_control(&gazedeck, &out, "status".into()).await;
    let first = the_held_line(&out);
    assert!(first["result"]["evidence"]["free_disk_bytes"].as_u64().is_some(), "{first}");
    assert!(first["result"]["evidence"]["free_disk_error"].is_null(), "{first}");
    if !cfg!(windows) {
        eprintln!("SKIPPED the failed-read half: it needs a Windows volume path that fails at once");
        std::fs::remove_dir_all(&root).ok();
        return;
    }
    // A drive letter no volume holds: the read fails at once.
    let Some(missing) = ('D'..='Z').rev().map(|l| format!("{l}:\\")).find(|r| !std::path::Path::new(r).exists()) else {
        eprintln!("SKIPPED the failed-read half: every drive letter D-Z is in use");
        std::fs::remove_dir_all(&root).ok();
        return;
    };
    gazedeck.set_log_folder(&std::path::Path::new(&missing).join("study")).unwrap();
    handle_control(&gazedeck, &out, "status".into()).await;
    let second = the_held_line(&out);
    let result = &second["result"];
    assert!(result.get("error").is_none(), "{second}");
    assert!(result.get("devices").is_some(), "{second}");
    assert!(result["evidence"].get("write_failures").is_some(), "{second}");
    assert!(result["evidence"]["free_disk_bytes"].is_null(), "{second}");
    let sessions = gazedeck.sessions_dir().display().to_string();
    assert!(result["evidence"]["free_disk_error"].as_str().is_some_and(|e| e.contains(&sessions)), "names {sessions}: {second}");
    std::fs::remove_dir_all(&root).ok();
}

/// A free disk read that never returns, bounded here as the library bounds its own.
async fn stalled_free_disk_read<T>() -> Result<T, String> {
    let bound = gazedeck_app::GazeDeck::FREE_DISK_BOUND;
    tokio::time::timeout(bound, std::future::pending())
        .await
        .unwrap_or_else(|_| Err(format!("free disk read timed out after {} s", bound.as_secs())))
}

/// A free disk read that never returns holds neither `status` nor a following `stop` longer than the bound.
#[tokio::test(start_paused = true)]
async fn status_answers_within_the_bound_when_the_disk_read_stalls() {
    let (gazedeck, root) = temp_gazedeck("p62-stall");
    let out = StdoutQueue::capturing();
    let (tx, rx) = tokio::sync::mpsc::channel(2);
    tx.send("status".to_string()).await.unwrap();
    tx.send("stop".to_string()).await.unwrap();
    let why = tokio::time::timeout(
        Duration::from_secs(3),
        control_loop(rx, std::future::pending(), None, |line| {
            handle_control_reading(&gazedeck, &out, line, stalled_free_disk_read)
        }),
    )
    .await
    .expect("the stalled read is bounded");
    assert_eq!(why, stop_reason::STOP_REQUESTED);
    let answer = the_held_line(&out);
    let result = &answer["result"];
    assert!(result.get("devices").is_some(), "{answer}");
    assert!(result["evidence"].get("write_failures").is_some(), "{answer}");
    assert!(result["evidence"]["free_disk_bytes"].is_null(), "{answer}");
    assert!(result["evidence"]["free_disk_error"].as_str().is_some_and(|e| e.contains("timed out after 2 s")), "{answer}");
    drop(tx);
    std::fs::remove_dir_all(&root).ok();
}

/// A recording of profile `cli-study` in this build's format, with detection recorded.
fn restorable_recording(root: &std::path::Path) -> std::path::PathBuf {
    let dir = root.join("sessions").join("20261109_120000_p_00000000");
    std::fs::create_dir_all(&dir).unwrap();
    crate::test_recording::write_exportable(&dir);
    let path = dir.join("manifest.json");
    let mut m: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    m["profile"] = serde_json::json!({"id": "cli-study", "name": "Study", "validation_enabled": true});
    for d in m["devices"].as_array_mut().unwrap() {
        d["validation_accuracy_threshold_deg"] = serde_json::json!(gazedeck_core::surface::DEFAULT_ACCURACY_THRESHOLD_DEG);
    }
    m["pipeline"] = serde_json::json!(gazedeck_core::recording_format::ManifestPipeline {
        live: Some(gazedeck_core::recording_format::LiveConfig::default()),
        ..Default::default()
    });
    std::fs::write(&path, m.to_string()).unwrap();
    dir
}

fn listing(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// `gazedeck profile <args>` on the GazeDeck at `root/config`: its lines and its exit (text, code).
async fn profile_command(root: &std::path::Path, args: &[&str]) -> (Vec<serde_json::Value>, (String, u8)) {
    let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
    let config = root.join("config");
    let mut lines = Vec::new();
    let outcome = super::profile::run_profile(
        || gazedeck_app::GazeDeck::at(config, gazedeck_app::null_sink()),
        &args,
        &mut |v: &serde_json::Value| lines.push(v.clone()),
    )
    .await;
    (lines, super::exit_of(outcome))
}

/// `profile restore` prints one line, saves the profile, leaves the remembered choice alone, exit 0; an unrestorable recording exits 1 with the refusal and writes nothing.
#[tokio::test]
async fn profile_restore_prints_one_line_and_never_remembers() {
    let root = std::env::temp_dir().join(format!("gazedeck-cli-profile-restore-{}", uuid::Uuid::new_v4()));
    let settings = root.join("config").join("settings.json");
    gazedeck_app::config::settings::update_settings_at(&settings, &settings.parent().unwrap().join("logs"), |s| s.active_profile_id = Some("gui-choice".into())).unwrap();
    let dir = restorable_recording(&root);
    let (lines, (_, code)) = profile_command(&root, &["restore", &dir.display().to_string()]).await;
    assert_eq!(code, 0);
    assert_eq!(lines.len(), 1);
    let line = &lines[0];
    assert_eq!(line["profile"]["id"], "cli-study");
    assert_eq!(line["profile"]["name"], "Study");
    assert_eq!(line["restored_from"], dir.display().to_string());
    assert!(line["warning"].as_str().is_some_and(|w| w.contains("broadcast")), "{line}");
    assert!(root.join("config").join("profiles").join("cli-study.json").exists());
    let after = gazedeck_app::config::settings::read_settings_at(&settings, &settings.parent().unwrap().join("logs")).unwrap();
    assert_eq!(after.active_profile_id.as_deref(), Some("gui-choice"), "never remembered");

    // Another format: exit 1 with the refusal, nothing written.
    let _ = std::fs::remove_dir_all(&root);
    let root = std::env::temp_dir().join(format!("gazedeck-cli-profile-restore-old-{}", uuid::Uuid::new_v4()));
    let dir = restorable_recording(&root);
    let path = dir.join("manifest.json");
    let mut m: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    m["schema_version"] = "3.6".into();
    m["profile"] = serde_json::json!({"name": "Study"});
    std::fs::write(&path, m.to_string()).unwrap();
    let profiles = root.join("config").join("profiles");
    let (before, settings_before) = (listing(&profiles), std::fs::read(root.join("config").join("settings.json")).ok());
    let (lines, (msg, code)) = profile_command(&root, &["restore", &dir.display().to_string()]).await;
    assert_eq!(code, 1, "a refusal exits 1");
    assert!(msg.contains("format 3.6") && msg.starts_with("error: "), "{msg}");
    assert!(lines.is_empty());
    assert_eq!(listing(&profiles), before);
    assert_eq!(std::fs::read(root.join("config").join("settings.json")).ok(), settings_before);
    let _ = std::fs::remove_dir_all(&root);
}

fn preset_settings(root: &std::path::Path) -> std::path::PathBuf {
    let settings = root.join("config").join("settings.json");
    gazedeck_app::config::settings::update_settings_at(&settings, &settings.parent().unwrap().join("logs"), |s| s.active_profile_id = Some("gui-choice".into())).unwrap();
    settings
}

/// A config dir at `root` holding `cli-study`, restored from its recording; the export file path.
async fn exported_study(root: &std::path::Path) -> std::path::PathBuf {
    let dir = restorable_recording(root);
    assert_eq!(profile_command(root, &["restore", &dir.display().to_string()]).await.1 .1, 0);
    let (lines, (msg, code)) = profile_command(root, &["export", "cli-study"]).await;
    assert_eq!(code, 0, "{msg}");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["profile"]["id"], "cli-study");
    assert_eq!(lines[0]["profile"]["name"], "Study");
    let path = std::path::PathBuf::from(lines[0]["path"].as_str().unwrap());
    assert!(path.is_file() && path.starts_with(root.join("config").join("profile-exports")), "{}", path.display());
    path
}

fn stored(root: &std::path::Path, id: &str) -> gazedeck_app::config::StudyProfile {
    gazedeck_app::config::study_profile::ProfileStore::at(root.join("config").join("profiles")).load(id).unwrap()
}

/// `profile export` then `profile import` on another config dir: one line each, same id and surfaces, the remembered choice untouched; a second import changes nothing; a BOM copy checks and imports.
#[tokio::test]
async fn profile_export_then_import_keeps_id_and_surfaces() {
    let lab = std::env::temp_dir().join(format!("gazedeck-cli-profile-export-{}", uuid::Uuid::new_v4()));
    let path = exported_study(&lab).await;
    let exported = stored(&lab, "cli-study");

    let laptop = std::env::temp_dir().join(format!("gazedeck-cli-profile-import-{}", uuid::Uuid::new_v4()));
    let settings = preset_settings(&laptop);
    let settings_before = std::fs::read(&settings).unwrap();
    let given = path.display().to_string();
    let (lines, (msg, code)) = profile_command(&laptop, &["import", &given]).await;
    assert_eq!(code, 0, "{msg}");
    assert_eq!(lines.len(), 1);
    let line = &lines[0];
    assert_eq!(line["profile"]["id"], "cli-study");
    assert_eq!(line["profile"]["name"], "Study");
    assert_eq!(line["imported_from"], given.as_str());
    assert!(line["warning"].is_null(), "{line}");
    let imported = stored(&laptop, "cli-study");
    assert_eq!(serde_json::to_value(&imported.surfaces).unwrap(), serde_json::to_value(&exported.surfaces).unwrap());
    assert_eq!(std::fs::read(&settings).unwrap(), settings_before, "never remembered");

    // Again: same id, says already here, nothing rewritten.
    let profiles = laptop.join("config").join("profiles");
    let (names, bytes) = (listing(&profiles), std::fs::read(profiles.join("cli-study.json")).unwrap());
    let (lines, (msg, code)) = profile_command(&laptop, &["import", &given]).await;
    assert_eq!(code, 0, "{msg}");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["profile"]["id"], "cli-study");
    assert!(lines[0]["warning"].as_str().is_some_and(|w| w.contains("already here")), "{}", lines[0]);
    assert_eq!(listing(&profiles), names);
    assert_eq!(std::fs::read(profiles.join("cli-study.json")).unwrap(), bytes);
    assert_eq!(std::fs::read(&settings).unwrap(), settings_before);

    // A hand-edited copy saved by PowerShell 5 starts with a BOM.
    let fresh = std::env::temp_dir().join(format!("gazedeck-cli-profile-bom-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&fresh).unwrap();
    let bom = fresh.join("bom.json");
    std::fs::write(&bom, format!("\u{feff}{}", std::fs::read_to_string(&path).unwrap())).unwrap();
    let bom = bom.display().to_string();
    let (_, (msg, code)) = profile_command(&fresh, &["check", &bom]).await;
    assert_eq!(code, 0, "{msg}");
    let (lines, (msg, code)) = profile_command(&fresh, &["import", &bom]).await;
    assert_eq!(code, 0, "{msg}");
    assert_eq!(lines[0]["profile"]["id"], "cli-study");
    for root in [lab, laptop, fresh] {
        let _ = std::fs::remove_dir_all(root);
    }
}

/// A restored profile (default thresholds) takes the lab's tuned thresholds from its export, so offline analysis uses them; still never remembered.
#[tokio::test]
async fn profile_import_takes_the_files_fixation_thresholds() {
    let lab = std::env::temp_dir().join(format!("gazedeck-cli-fix-lab-{}", uuid::Uuid::new_v4()));
    let path = exported_study(&lab).await;
    let mut tuned: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    tuned["fixations"]["i2mc"]["min_dur_ms"] = 120.0.into();
    std::fs::write(&path, tuned.to_string()).unwrap();
    let wanted: gazedeck_analysis::fixations::OfflineFixationConfig = serde_json::from_value(tuned["fixations"].clone()).unwrap();

    let laptop = std::env::temp_dir().join(format!("gazedeck-cli-fix-laptop-{}", uuid::Uuid::new_v4()));
    let settings = preset_settings(&laptop);
    let recording = restorable_recording(&laptop);
    assert_eq!(profile_command(&laptop, &["restore", &recording.display().to_string()]).await.1 .1, 0);
    assert!(stored(&laptop, "cli-study").fixations != wanted, "restore takes the default thresholds");
    let settings_before = std::fs::read(&settings).unwrap();
    let (lines, (msg, code)) = profile_command(&laptop, &["import", &path.display().to_string()]).await;
    assert_eq!(code, 0, "{msg}");
    assert_eq!(lines[0]["profile"]["id"], "cli-study");
    assert!(lines[0]["warning"].as_str().is_some_and(|w| w.contains("fixation thresholds")), "{}", lines[0]);
    assert_eq!(stored(&laptop, "cli-study").fixations, wanted);
    assert_eq!(gazedeck_app::offline::profile_fixations(&laptop.join("config"), "cli-study").unwrap(), wanted);
    assert_eq!(std::fs::read(&settings).unwrap(), settings_before);
    for root in [lab, laptop] {
        let _ = std::fs::remove_dir_all(root);
    }
}

/// Unknown id, not a profile, missing file: exit 1, nothing written; wrong subcommand or arg count: exit 2 naming import and export.
#[tokio::test]
async fn profile_import_and_export_refusals_write_nothing() {
    let root = std::env::temp_dir().join(format!("gazedeck-cli-profile-refusals-{}", uuid::Uuid::new_v4()));
    let settings = preset_settings(&root);
    let profiles = root.join("config").join("profiles");
    let (before, settings_before) = (listing(&profiles), std::fs::read(&settings).unwrap());
    let unchanged = || {
        assert_eq!(listing(&profiles), before);
        assert_eq!(std::fs::read(&settings).unwrap(), settings_before);
    };

    let (lines, (msg, code)) = profile_command(&root, &["export", "nope"]).await;
    assert_eq!(code, 1, "{msg}");
    assert!(msg.contains("nope") && lines.is_empty(), "{msg}");
    assert!(!root.join("config").join("profile-exports").exists());
    unchanged();

    let file = root.join("x.json");
    std::fs::write(&file, r#"{"x":1}"#).unwrap();
    let file = file.display().to_string();
    let (_, (checked, code)) = profile_command(&root, &["check", &file]).await;
    assert_eq!(code, 1);
    let (lines, (msg, code)) = profile_command(&root, &["import", &file]).await;
    assert_eq!(code, 1);
    assert_eq!(msg, checked, "the check's first sentence");
    assert!(lines.is_empty());
    unchanged();

    let missing = root.join("missing.json").display().to_string();
    let (lines, (msg, code)) = profile_command(&root, &["import", &missing]).await;
    assert_eq!(code, 1);
    assert!(msg.contains(&missing) && lines.is_empty(), "{msg}");
    unchanged();

    for args in [&[][..], &["frob"]] {
        let (_, (msg, code)) = profile_command(&root, args).await;
        assert_eq!(code, 2, "{args:?}");
        // The sentence itself, not the USAGE appended after it.
        let sentence = msg.split("\n\n").next().unwrap();
        assert!(sentence.contains("import <file>") && sentence.contains("export <id>"), "{msg}");
    }
    for args in [&["import"][..], &["import", "a", "b"], &["export"], &["export", "a", "b"]] {
        assert_eq!(profile_command(&root, args).await.1 .1, 2, "{args:?}");
    }
    unchanged();
    let _ = std::fs::remove_dir_all(&root);
}

/// A sessions path that is no folder is an error naming it; `recordings` fails (exit 1) with no line.
#[test]
fn a_listing_that_cannot_read_its_folder_fails() {
    let dir = std::env::temp_dir().join(format!("gazedeck-recordings-file-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("not-a-folder");
    std::fs::write(&file, "x").unwrap();
    let listing = gazedeck_app::offline::recorded_sessions(&file, &[]);
    let e = listing.clone().expect_err("a file is no sessions folder");
    assert!(e.contains(&file.display().to_string()), "{e}");
    let mut lines = Vec::new();
    let outcome = recordings_outcome(listing, |l| lines.push(l.clone()));
    assert!(matches!(outcome, Err(Failure::Failed(m)) if m == e), "a runtime failure, exit 1");
    assert!(lines.is_empty(), "no recordings line: {lines:?}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A config dir whose remembered profile `broken` does not load; returns the gazedeck and the broken file's path.
fn gazedeck_with_unreadable_remembered(tag: &str) -> (gazedeck_app::GazeDeck, std::path::PathBuf, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("gazedeck-cli-{tag}-{}", uuid::Uuid::new_v4()));
    let config = root.join("config");
    std::fs::create_dir_all(config.join("profiles")).unwrap();
    let broken = config.join("profiles").join("broken.json");
    std::fs::write(&broken, "{ not json").unwrap();
    gazedeck_app::config::settings::update_settings_at(&config.join("settings.json"), &config.join("settings.json").parent().unwrap().join("logs"), |s| {
        s.active_profile_id = Some("broken".into());
    })
    .unwrap();
    (gazedeck_app::GazeDeck::at(config, gazedeck_app::null_sink()), broken, root)
}

#[test]
fn profiles_reports_an_unreadable_remembered_profile() {
    let (gazedeck, broken, root) = gazedeck_with_unreadable_remembered("problem-line");
    let line = crate::protocol::profiles_line(&gazedeck, &Ok(present(&root)));
    let problem = line["profile_problem"].as_str().expect("a string");
    assert!(problem.contains(&broken.display().to_string()), "{problem}");
    assert!(line["active"].is_null(), "{line}");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn profiles_reports_no_problem_as_null() {
    let (gazedeck, root) = temp_gazedeck("no-problem-line");
    let line = crate::protocol::profiles_line(&gazedeck, &Ok(present(&root)));
    assert!(line.as_object().unwrap().contains_key("profile_problem"), "{line}");
    assert!(line["profile_problem"].is_null(), "{line}");
    std::fs::remove_dir_all(&root).ok();
}

fn present(dir: &std::path::Path) -> gazedeck_app::start_check::FreeDisk {
    gazedeck_app::start_check::FreeDisk { bytes: 1, measured_dir: dir.display().to_string(), log_folder_missing: false }
}

fn assert_profiles_keys(line: &serde_json::Value) {
    let keys = line.as_object().unwrap();
    for key in ["profiles", "active", "profile_problem", "sessions_dir", "free_disk_measured_dir", "free_disk_bytes", "free_disk_error"] {
        assert!(keys.contains_key(key), "{key} missing: {line}");
    }
}

/// A script reads free disk before `record`, with no tracker and before any sessions folder exists.
#[tokio::test]
async fn idle_command_answers_free_disk_bytes() {
    let (gazedeck, root) = temp_gazedeck("p70-idle");
    // A named folder: launch creates only the default one.
    gazedeck.set_log_folder(&root.join("unplugged")).unwrap();
    assert!(!gazedeck.sessions_dir().exists());
    let mut lines = Vec::new();
    let outcome = profiles_outcome(&gazedeck, gazedeck.measured_free_disk_space(), |l| lines.push(l.clone())).await;
    assert_eq!(exit_of(outcome).1, 0);
    assert_eq!(lines.len(), 1);
    let line = &lines[0];
    assert_profiles_keys(line);
    assert!(line["free_disk_bytes"].as_u64().is_some_and(|b| b > 0), "{line}");
    assert!(line["free_disk_error"].is_null(), "{line}");
    assert_eq!(line["sessions_dir"], gazedeck.sessions_dir().display().to_string());
    let mut ancestor = gazedeck.sessions_dir();
    while !ancestor.exists() {
        ancestor = ancestor.parent().unwrap().to_path_buf();
    }
    assert_eq!(line["free_disk_measured_dir"], ancestor.display().to_string());
    std::fs::remove_dir_all(&root).ok();
}

/// An unmounted USB log folder (macOS/Linux) walks up onto another volume: the measured folder shows it.
#[tokio::test]
async fn profiles_line_names_the_measured_ancestor_of_a_missing_log_folder() {
    let (gazedeck, root) = temp_gazedeck("p70-missing");
    std::fs::create_dir_all(&root).unwrap();
    gazedeck.set_log_folder(&root.join("STUDY").join("gazedeck")).unwrap();
    let line = crate::protocol::profiles_line(&gazedeck, &gazedeck.measured_free_disk_space().await);
    assert_profiles_keys(&line);
    assert_eq!(line["free_disk_measured_dir"], root.display().to_string());
    assert_ne!(line["free_disk_measured_dir"], line["sessions_dir"]);
    std::fs::remove_dir_all(&root).ok();
}

/// A stalled share still gets its one `profiles` line, and exit 0, within the bound.
#[tokio::test(start_paused = true)]
async fn profiles_command_survives_a_stalled_free_disk_read() {
    let (gazedeck, root) = temp_gazedeck("p70-stall");
    let mut lines = Vec::new();
    let outcome = tokio::time::timeout(
        Duration::from_secs(3),
        profiles_outcome(&gazedeck, stalled_free_disk_read(), |l| {
            lines.push(l.clone());
        }),
    )
    .await
    .expect("the stalled read is bounded");
    assert_eq!(exit_of(outcome).1, 0);
    assert_eq!(lines.len(), 1);
    let line = &lines[0];
    assert_profiles_keys(line);
    assert!(line["free_disk_bytes"].is_null(), "{line}");
    assert!(line["free_disk_measured_dir"].is_null(), "{line}");
    assert!(line["free_disk_error"].as_str().is_some_and(|e| e.contains("timed out after 2 s")), "{line}");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn profiles_line_names_a_failed_free_disk_read() {
    let (gazedeck, root) = temp_gazedeck("p70-failed");
    let line = crate::protocol::profiles_line(&gazedeck, &Err("the share is gone".into()));
    assert_profiles_keys(&line);
    assert!(line["free_disk_bytes"].is_null(), "{line}");
    assert_eq!(line["free_disk_error"], "the share is gone");
    std::fs::remove_dir_all(&root).ok();
}

/// A blocking read stuck on a hung share must not hold process exit.
#[test]
fn runtime_end_does_not_wait_on_a_stuck_blocking_read() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let (started_tx, started) = std::sync::mpsc::channel();
    runtime.spawn_blocking(move || {
        started_tx.send(()).ok();
        rx.recv().ok();
    });
    started.recv().unwrap();
    // Releases the read late, so a waiting end fails the assertion instead of hanging the suite.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(6));
        drop(tx);
    });
    let begun = std::time::Instant::now();
    super::end_runtime(runtime);
    assert!(begun.elapsed() < Duration::from_secs(3), "took {:?}", begun.elapsed());
}

#[tokio::test]
async fn record_without_profile_names_the_unreadable_remembered_file() {
    let (gazedeck, broken, root) = gazedeck_with_unreadable_remembered("record-problem");
    let out = StdoutQueue::capturing();
    let failure = record_session(&gazedeck, &out, RecordOptions::default()).await.unwrap_err();
    let Failure::Failed(text) = failure else { panic!("a failure, not usage") };
    assert!(text.contains(&broken.display().to_string()), "{text}");
    assert!(text.contains("--profile"), "{text}");
    std::fs::remove_dir_all(&root).ok();
}

/// The CLI `recordings` line has one row per catalogue case, each equal to the GUI fixtures' sample (two profiles saved so refusal sentences read the same); only `path` is normalised (temp root to `<ROOT>`).
#[tokio::test]
async fn cli_recordings_line_matches_dto_samples() {
    let (gazedeck, root) = temp_gazedeck("t29");
    let catalogue = crate::dto_samples::catalogue::write(&root);
    let store = gazedeck_app::config::study_profile::ProfileStore::at(root.join("config").join("profiles"));
    for p in &catalogue.profiles {
        store.save(p).unwrap();
    }
    gazedeck.set_log_folder(&catalogue.root).unwrap();
    let line = super::protocol::recordings_line(&gazedeck.recorded_sessions().await.unwrap());
    // Before any assert: a failing one leaves no folder behind.
    std::fs::remove_dir_all(&root).ok();
    let cases: serde_json::Value = serde_json::from_str(include_str!("../../../tests/dto-samples/recordings.json")).unwrap();
    let rows = line["recordings"].as_array().unwrap();
    assert_eq!(rows.len(), cases.as_object().unwrap().len(), "one row per case");
    let prefix = root.to_string_lossy().to_string();
    for row in rows {
        let mut row = row.clone();
        let path = row["path"].as_str().unwrap().strip_prefix(&prefix).unwrap().replace('\\', "/");
        row["path"] = format!("<ROOT>{path}").into();
        if let Some(dir) = row["export"]["dir"].as_str().map(|d| d.strip_prefix(&prefix).unwrap().replace('\\', "/")) {
            row["export"]["dir"] = format!("<ROOT>{dir}").into();
        }
        let key = row["dir_name"].as_str().unwrap().to_string();
        assert_eq!(row, cases[&key], "{key}");
    }
}

/// `profile check <file>` prints one `profile_check` line and never opens a GazeDeck: exit 0 with no
/// problem (a file without `id` reads as import reads it), 1 with the first sentence otherwise, 1 on
/// an unreadable file (no line), 2 without a file.
#[tokio::test]
async fn profile_check_line_lists_problems_and_sets_exit() {
    let root = std::env::temp_dir().join(format!("gazedeck-cli-profile-check-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let square = |x: f32| vec![
        nalgebra::Point2::new(x, 0.0), nalgebra::Point2::new(x + 20.0, 0.0),
        nalgebra::Point2::new(x + 20.0, 20.0), nalgebra::Point2::new(x, 20.0),
    ];
    let surface = gazedeck_core::surface::Surface {
        tag_layouts: std::collections::HashMap::from([(0, square(0.0)), (1, square(250.0))]),
        ..Default::default()
    };
    let profile = gazedeck_app::config::StudyProfile {
        surfaces: gazedeck_core::surface::SurfaceSet::single(surface),
        ..Default::default()
    };
    let check = |args: Vec<String>| async move {
        let mut lines = Vec::new();
        let outcome = super::profile::run_profile(
            || panic!("profile check opened a GazeDeck"),
            &args,
            &mut |v: &serde_json::Value| lines.push(v.clone()),
        )
        .await;
        (lines, super::exit_of(outcome))
    };
    let mut v = serde_json::to_value(&profile).unwrap();
    v.as_object_mut().unwrap().remove("id");
    let ok = root.join("ok.json");
    std::fs::write(&ok, v.to_string()).unwrap();
    let (lines, (_, code)) = check(vec!["check".into(), ok.display().to_string()]).await;
    assert_eq!(code, 0, "{lines:?}");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["profile_check"]["problems"], serde_json::json!([]));
    assert_eq!(lines[0]["profile_check"]["limits"]["max_tag_id"], 586);

    v["bcast_port"] = 80.into();
    let bad = root.join("bad.json");
    std::fs::write(&bad, v.to_string()).unwrap();
    let (lines, (msg, code)) = check(vec!["check".into(), bad.display().to_string()]).await;
    assert_eq!(code, 1);
    let problems = &lines[0]["profile_check"]["problems"];
    assert_eq!(problems[0]["field"], "broadcast");
    assert_eq!(problems[0]["sentence"], "Port must be between 1024 and 65535.");
    assert_eq!(msg, "error: Port must be between 1024 and 65535.\n");

    let (lines, (msg, code)) = check(vec!["check".into(), root.join("missing.json").display().to_string()]).await;
    assert_eq!((code, lines.len()), (1, 0));
    assert!(msg.starts_with("error: cannot read "), "{msg}");
    let (_, (_, code)) = check(vec!["check".into()]).await;
    assert_eq!(code, 2);
    let _ = std::fs::remove_dir_all(&root);
}

/// `validation progress` during the points step: the app's progress, `timing` null (the nodding step has not started). The episode itself is the app's (`session::tests::validation_progress_answers_both_steps`); here the line it makes.
#[test]
fn validation_progress_answers_points_step_with_null_timing() {
    let progress = gazedeck_app::session::EpisodeProgress {
        episode_id: "a1b2c3d4".into(),
        device_id: 7,
        points_seen: vec!["1".into()],
        shakes: 0,
        nods: 0,
        per_direction: gazedeck_app::session::NODS_PER_DIRECTION,
        hint: None,
        hold_target: Some("5".into()),
        gaze_target: Some("1".into()),
        nod_due: false,
        nod_due_in_s: 12.0,
    };
    let answer = super::protocol::result_answer(Ok::<_, String>(gazedeck_app::session::ValidationProgress { progress, timing: None }));
    let line = super::protocol::command_line("validation progress a1b2c3d4", answer);
    assert!(line["result"]["timing"].is_null(), "{line}");
    assert_eq!(line["result"]["progress"]["points_seen"], serde_json::json!(["1"]), "{line}");
    assert_eq!(line["result"]["progress"]["nod_due_in_s"], 12.0, "{line}");
}

/// An episode not in flight is an error line naming it (`nod` and `complete` check the recording first).
#[tokio::test]
async fn validation_progress_unknown_episode_is_error_line() {
    let (gazedeck, root) = temp_gazedeck("progress-unknown");
    let out = StdoutQueue::capturing();
    handle_control(&gazedeck, &out, "validation progress nosuchep".into()).await;
    let line = the_held_line(&out);
    let error = line["result"]["error"].as_str().unwrap_or_default();
    assert!(error.contains("'nosuchep'"), "{line}");
    std::fs::remove_dir_all(&root).ok();
}

/// A footer `q3_data_loss` block: these counts, no freshness drop.
fn loss(samples: u64, c1: u64, c2: u64) -> serde_json::Value {
    serde_json::json!({
        "samples": samples, "c1_tracker_invalid": c1, "c2_registration_failed": c2, "c3_dropped_by_freshness": 0,
        "validity_unknown": 0,
    })
}

fn reasons(r: &serde_json::Value) -> String {
    r["quality"]["reasons"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect::<Vec<_>>().join("\n")
}

/// Over 25% of one device's recorded gaze marked invalid by the tracker reads check; 60% without a usable surface pose
/// reads usable with its own sentence. Validation off in the profile.
#[test]
fn recordings_line_names_gaze_loss() {
    let sessions = std::env::temp_dir().join(format!("gazedeck-cli-loss-{}", uuid::Uuid::new_v4()));
    for (name, c1, c2) in [("a_lossy", 300, 200), ("b_fine", 100, 600)] {
        let dir = sessions.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = serde_json::json!({
            "schema_version": gazedeck_core::recording_format::FORMAT_VERSION, "session_id": name,
            "devices": [{"device_id": 1, "label": "Neon 1"}],
            "profile": {"id": null, "name": null, "validation_enabled": false},
        });
        std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
        let integrity = serde_json::json!({
            "complete": true, "io_failures": 0, "truncated_streams": [], "writer_panicked": false,
            "channel_overflow_drops": 0, "gaze_queue_drops": 0, "pump_shed_packets": 0, "raw_nal_drops": 0,
            "registration_handoff_drops": 0, "broadcast_fanin_drops": 0,
        });
        let footer = serde_json::json!({
            "event": "session_stopped",
            "totals": {"journal_complete": true, "journal_io_failures": 0, "journal_truncated": false, "consumer_complete": true},
            "devices": [{"device_id": 1, "label": "Neon 1", "integrity": integrity, "q3_data_loss": loss(1000, c1, c2)}],
        });
        std::fs::write(dir.join("footer.json"), footer.to_string()).unwrap();
        let journal = zstd::encode_all(&b"{\"seq\":0,\"wall_ts\":1000.0,\"type\":\"Mark\",\"number\":1}\n"[..], 0).unwrap();
        std::fs::write(dir.join(gazedeck_core::recording_format::JOURNAL_FILE), journal).unwrap();
    }
    let listed = gazedeck_app::offline::recorded_sessions(&sessions, &[]);
    // Before any assert: a failing one leaves no folder behind.
    std::fs::remove_dir_all(&sessions).ok();
    let line = super::protocol::recordings_line(&listed.unwrap());
    let row = |name: &str| line["recordings"].as_array().unwrap().iter().find(|r| r["dir_name"] == name).cloned().unwrap();
    let lossy = row("a_lossy");
    assert_eq!(lossy["quality"]["word"], "check", "{lossy}");
    let r = reasons(&lossy);
    for want in ["Neon 1", "recorded gaze samples", "marked invalid by the tracker", "25%"] {
        assert!(r.contains(want), "{want}: {r}");
    }
    let fine = row("b_fine");
    assert_eq!(fine["quality"]["word"], "usable", "{fine}");
    let r = reasons(&fine);
    for want in ["60.0%", "no usable surface pose live", "not counted toward check", "missing its plane", "projected", "marked invalid by the tracker, no calibration caveat", "accuracy and scene timing are not measured"] {
        assert!(r.contains(want), "{want}: {r}");
    }
    assert!(!r.contains("exclu"), "{r}");
}

/// Each `recordings` row carries the app's quality: no saved episode under a validating profile
/// reads check "Not validated"; validation off in its profile reads usable.
#[test]
fn recordings_line_carries_each_recordings_quality() {
    let sessions = std::env::temp_dir().join(format!("gazedeck-cli-quality-{}", uuid::Uuid::new_v4()));
    for (name, validates) in [("a_on", true), ("b_off", false), ("c_validation", true)] {
        write_quality_recording(&sessions, name, validates, b"{\"seq\":0,\"wall_ts\":1000.0,\"type\":\"Mark\",\"number\":1}\n");
    }
    // Any file in validation/ lists every manifest device's summary.
    let v = sessions.join("c_validation").join(gazedeck_core::recording_format::VALIDATION_DIR);
    std::fs::create_dir_all(&v).unwrap();
    std::fs::write(v.join("x.json"), "{").unwrap();
    let line = super::protocol::recordings_line(&gazedeck_app::offline::recorded_sessions(&sessions, &[]).unwrap());
    let row = |name: &str| line["recordings"].as_array().unwrap().iter().find(|r| r["dir_name"] == name).cloned().unwrap();
    let on = row("a_on");
    assert_eq!(on["quality"]["word"], "check", "{on}");
    assert!(reasons(&on).contains("Not validated") && reasons(&on).contains("no saved validation episode"), "{on}");
    let devices = on["quality"]["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 1, "one entry per recorded device: {on}");
    assert_eq!((&devices[0]["device_id"], &devices[0]["device"], &devices[0]["word"]), (&1.into(), &"Neon 1".into(), &"check".into()), "{on}");
    let off = row("b_off");
    assert_eq!(off["quality"]["word"], "usable", "{off}");
    assert!(reasons(&off).contains("Validation was off"), "{off}");
    let validated = row("c_validation");
    let device = &validated["validation"]["devices"][0];
    assert!(device.get("timed_lag_ms").is_some_and(|t| t.is_null() || t.is_number()), "timed_lag_ms, number or null: {validated}");
    assert!(device.get("timed").is_none(), "{validated}");
    std::fs::remove_dir_all(&sessions).ok();
}

/// A journal holding only a lag carried from an earlier recording: the CLI row says so.
#[test]
fn recordings_line_carries_a_carried_lag_sentence() {
    let sessions = std::env::temp_dir().join(format!("gazedeck-cli-carried-{}", uuid::Uuid::new_v4()));
    let rows = b"{\"seq\":0,\"wall_ts\":1000.0,\"type\":\"SceneLagInForce\",\"device_id\":1,\"lag_ms\":34.8,\"episode_id\":\"earlier\"}\n";
    write_quality_recording(&sessions, "r", false, rows);
    let line = super::protocol::recordings_line(&gazedeck_app::offline::recorded_sessions(&sessions, &[]).unwrap());
    let row = line["recordings"][0].clone();
    std::fs::remove_dir_all(&sessions).ok();
    assert!(reasons(&row).contains("34.8 ms carried from an earlier recording") && reasons(&row).contains("earlier"), "{row}");
}

/// One closed, complete recording of device 1 "Neon 1" under `sessions/name`, no loss, `journal` as its jsonl rows.
fn write_quality_recording(sessions: &std::path::Path, name: &str, validates: bool, journal: &[u8]) {
    let dir = sessions.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = serde_json::json!({
        "schema_version": gazedeck_core::recording_format::FORMAT_VERSION, "session_id": name,
        "devices": [{"device_id": 1, "label": "Neon 1"}],
        "profile": {"id": null, "name": null, "validation_enabled": validates},
    });
    std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
    let integrity = serde_json::json!({
        "complete": true, "io_failures": 0, "truncated_streams": [], "writer_panicked": false,
        "channel_overflow_drops": 0, "gaze_queue_drops": 0, "pump_shed_packets": 0, "raw_nal_drops": 0,
        "registration_handoff_drops": 0, "broadcast_fanin_drops": 0,
    });
    let footer = serde_json::json!({
        "event": "session_stopped",
        "totals": {"journal_complete": true, "journal_io_failures": 0, "journal_truncated": false, "consumer_complete": true},
        "devices": [{"device_id": 1, "label": "Neon 1", "integrity": integrity, "q3_data_loss": loss(1000, 0, 0)}],
    });
    std::fs::write(dir.join("footer.json"), footer.to_string()).unwrap();
    let journal = zstd::encode_all(journal, 0).unwrap();
    std::fs::write(dir.join(gazedeck_core::recording_format::JOURNAL_FILE), journal).unwrap();
}

/// Every syntax line of the help's RECORD CONTROL block, placeholders filled, parses to a command, and every command has a line: a parser arm added without help fails here.
#[test]
fn help_lists_every_control_command() {
    let block = USAGE.split("RECORD CONTROL").nth(1).and_then(|b| b.split("\nSTOPPING").next()).expect("the block");
    let mut seen = [false; 10];
    for line in block.lines().skip(1) {
        let Some(body) = line.strip_prefix("    ").filter(|b| b.starts_with(|c: char| c.is_ascii_lowercase())) else {
            continue;
        };
        let syntax = body.split("  ").next().unwrap_or(body).trim();
        let filled = syntax.replace(['<', '>'], "");
        let index = match parse_control(&filled) {
            ControlCommand::Stop => 0,
            ControlCommand::Status => 1,
            ControlCommand::SegmentStart(_) => 2,
            ControlCommand::SegmentEnd(_) => 3,
            ControlCommand::Mark => 4,
            ControlCommand::ValidationStart(_) => 5,
            ControlCommand::ValidationNod(_) => 6,
            ControlCommand::ValidationProgress(_) => 7,
            ControlCommand::ValidationComplete(_) => 8,
            ControlCommand::ValidationCancel { .. } => 9,
            other @ (ControlCommand::Nothing | ControlCommand::Unrecognised(_)) => {
                panic!("help line '{syntax}' parses to {other:?}")
            }
        };
        seen[index] = true;
    }
    assert!(seen.iter().all(|s| *s), "commands without a help line (by index): {seen:?}");
}

/// The device text is the rest of the line as typed, ends trimmed.
#[test]
fn validation_start_keeps_the_label_spacing() {
    assert_eq!(parse_control("validation start Left  desk "), ControlCommand::ValidationStart("Left  desk".into()));
    assert_eq!(parse_control("validation   start Left desk"), ControlCommand::ValidationStart("Left desk".into()));
    assert_eq!(parse_control("validation start\tPupil Neon 1"), ControlCommand::ValidationStart("Pupil Neon 1".into()));
}

#[test]
fn device_addresses_parse_as_addresses_or_names() {
    let address = |v: &str| match parse_device_arg(v) {
        Ok(DeviceArg::Address { vendor, address, port }) => (vendor, address, port),
        Ok(DeviceArg::Named(n)) => panic!("{v} parsed as the name {n}"),
        Err(_) => panic!("{v} refused"),
    };
    use gazedeck_core::device::DeviceType;
    assert_eq!(address("neon@10.0.0.5"), (DeviceType::Neon, "10.0.0.5".into(), 8080));
    assert_eq!(address("g3@10.0.0.6:8081"), (DeviceType::TobiiG3, "10.0.0.6".into(), 8081));
    assert_eq!(address("G3@10.0.0.6"), (DeviceType::TobiiG3, "10.0.0.6".into(), 80));
    assert_eq!(address("NEON@phone.local:8080"), (DeviceType::Neon, "phone.local".into(), 8080));
    assert_eq!(address("neon@http://10.0.0.5:8080/"), (DeviceType::Neon, "10.0.0.5".into(), 8080));
    assert_eq!(address("NEON@10.0.0.5:8081"), (DeviceType::Neon, "10.0.0.5".into(), 8081));
    assert_eq!(address("g3@10.0.0.6"), (DeviceType::TobiiG3, "10.0.0.6".into(), 80));
    for bad in ["neon@host:notaport", "neon@10.0.0.5:65536", "g3@:80", "neon@fe80::1"] {
        assert!(matches!(parse_device_arg(bad), Err(Failure::Usage(_))), "{bad} must be a usage error");
    }
    for (bad, why) in [
        ("neon@", "names no address"),
        ("neon@10.0.0.5:0", "port must be a number 1-65535"),
        ("g3@[::1]:80", "IPv6 addresses are not supported; type the IPv4 address or host name"),
    ] {
        match parse_device_arg(bad) {
            Err(Failure::Usage(msg)) => assert_eq!(msg, format!("--device {bad}: {why}")),
            _ => panic!("{bad} must be a usage error"),
        }
    }
    assert!(matches!(parse_device_arg("Left desk"), Ok(DeviceArg::Named(n)) if n == "Left desk"));
    assert!(matches!(parse_device_arg("TG03B-080200004381"), Ok(DeviceArg::Named(_))));
    assert!(matches!(parse_record_options(&args(&["--device", "neon@"])), Err(Failure::Usage(_))));
}

/// A G3 stand-in on loopback answering the probe (serial, version; no head unit, empty card).
async fn serve_g3() -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut req = Vec::new();
                let mut byte = [0u8; 1];
                while !req.ends_with(b"\r\n\r\n") && sock.read_exact(&mut byte).await.is_ok() {
                    req.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&req).into_owned();
                let body = match head.split_whitespace().nth(1).unwrap_or_default() {
                    "/rest/system.recording-unit-serial" => "\"TG03B-080200004381\"",
                    "/rest/system.version" => "\"1.29.0\"",
                    "/rest/recordings" => r#"{"children":[]}"#,
                    _ => "",
                };
                let status = if body.is_empty() { "404 Not Found" } else { "200 OK" };
                let resp = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    port
}

/// Only addresses given: connected by hand and chosen without browsing mDNS (a network without multicast still records); the address is remembered.
#[tokio::test]
async fn a_device_address_is_chosen_without_a_scan() {
    let port = serve_g3().await;
    let (gazedeck, root) = temp_gazedeck("address");
    let started = std::time::Instant::now();
    let Ok(arg) = parse_device_arg(&format!("g3@127.0.0.1:{port}")) else { panic!("parses") };
    let Ok((found, wanted)) = devices_for_run(&gazedeck, &[arg]).await else { panic!("connects") };
    let Ok(chosen) = choose_devices(&found, &wanted) else { panic!("chosen") };
    assert_eq!(chosen.len(), 1);
    assert_eq!(chosen[0].1, "Tobii G3 1");
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}: no browse", started.elapsed());
    let settings = std::fs::read_to_string(root.join("config").join("settings.json")).unwrap();
    assert!(settings.contains("manual_devices") && settings.contains(&port.to_string()), "{settings}");
    std::fs::remove_dir_all(&root).ok();
}

#[tokio::test]
async fn an_unreachable_device_address_fails_the_run_naming_it() {
    let (gazedeck, root) = temp_gazedeck("unreachable");
    let Ok(arg) = parse_device_arg("neon@127.0.0.1:1") else { panic!("parses") };
    let Err(Failure::Failed(msg)) = devices_for_run(&gazedeck, &[arg]).await else { panic!("must fail") };
    assert!(msg.contains("127.0.0.1:1"), "{msg}");
    std::fs::remove_dir_all(&root).ok();
}

/// A deck whose `settings.json` remembers Neon 192.0.2.7:8080.
fn remembering(tag: &str) -> (gazedeck_app::GazeDeck, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("gazedeck-cli-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("config")).unwrap();
    let settings = serde_json::json!({
        "log_folder": root.join("logs"),
        "manual_devices": [{ "device_type": "neon", "address": "192.0.2.7", "port": 8080 }],
    });
    std::fs::write(root.join("config").join("settings.json"), settings.to_string()).unwrap();
    (gazedeck_app::GazeDeck::at(root.join("config"), gazedeck_app::null_sink()), root)
}

#[tokio::test]
async fn cli_forget_drops_a_remembered_address() {
    let (gazedeck, root) = remembering("forget");
    let mut lines = Vec::new();
    let outcome = forget_outcome(&gazedeck, &["neon@192.0.2.7".into()], |l| lines.push(l.clone())).await;
    assert_eq!(exit_of(outcome).1, 0);
    assert_eq!(lines, vec![serde_json::json!({ "forgotten": { "address": "192.0.2.7", "port": 8080 } })]);
    let settings = std::fs::read_to_string(root.join("config").join("settings.json")).unwrap();
    assert!(!settings.contains("192.0.2.7"), "{settings}");
    std::fs::remove_dir_all(&root).ok();
}

#[tokio::test]
async fn cli_forget_unknown_address_fails() {
    let (gazedeck, root) = remembering("forget-unknown");
    let outcome = forget_outcome(&gazedeck, &["g3@192.0.2.9".into()], |l| panic!("no line: {l}")).await;
    let (text, code) = exit_of(outcome);
    assert_eq!(code, 1);
    assert!(text.contains("192.0.2.9:80"), "{text}");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn cli_usage_lists_forget() {
    assert!(USAGE.contains("gazedeck forget"), "{USAGE}");
    assert!(!USAGE.contains("GUI Remove forgets it)"));
}

/// The CLI row offers the next label as the GUI does: the listing's `next_label`, null without a trailing number.
#[test]
fn recordings_rows_name_next_label() {
    let sessions = std::env::temp_dir().join(format!("gazedeck-cli-next-label-{}", uuid::Uuid::new_v4()));
    for (name, label) in [("p14", "P14"), ("p14b", "P14b"), ("pre", "S01_pre")] {
        let dir = sessions.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = serde_json::json!({"session_id": name, "label": label, "devices": []});
        std::fs::write(dir.join(gazedeck_core::recording_format::MANIFEST_FILE), manifest.to_string()).unwrap();
    }
    let line = super::protocol::recordings_line(&gazedeck_app::offline::recorded_sessions(&sessions, &[]).unwrap());
    let row = |name: &str| line["recordings"].as_array().unwrap().iter().find(|r| r["dir_name"] == name).cloned().unwrap();
    assert_eq!(row("p14b")["next_label"], "P15");
    assert_eq!(row("pre")["next_label"], serde_json::Value::Null);
    std::fs::remove_dir_all(&sessions).ok();
}

/// The CLI row names a recording and its start as the GUI does: the listing's `name` and `started_label`.
#[test]
fn recordings_line_carries_name_and_started_label() {
    let sessions = std::env::temp_dir().join(format!("gazedeck-cli-name-{}", uuid::Uuid::new_v4()));
    let dir = sessions.join("20261129_170426_x");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(gazedeck_core::recording_format::MANIFEST_FILE), "{\"session_id\": ").unwrap();
    let named = sessions.join("named");
    std::fs::create_dir_all(&named).unwrap();
    let manifest = serde_json::json!({"session_id": "3f2a9c1b-77", "label": " P3 ", "devices": []});
    std::fs::write(named.join(gazedeck_core::recording_format::MANIFEST_FILE), manifest.to_string()).unwrap();
    let listed = gazedeck_app::offline::recorded_sessions(&sessions, &[]).unwrap();
    let line = super::protocol::recordings_line(&listed);
    for info in &listed {
        let row = line["recordings"].as_array().unwrap().iter().find(|r| r["dir_name"] == info.dir_name.as_str()).cloned().unwrap();
        assert_eq!((&row["name"], &row["started_label"]), (&info.name.as_str().into(), &info.started_label.as_str().into()), "{row}");
    }
    let row = |name: &str| line["recordings"].as_array().unwrap().iter().find(|r| r["dir_name"] == name).cloned().unwrap();
    assert_eq!(row("named")["name"], "P3");
    assert_eq!(row("20261129_170426_x")["started_label"], "2026-11-29 17:04");
    assert_eq!(row("20261129_170426_x")["name"], "20261129");
    std::fs::remove_dir_all(&sessions).ok();
}

#[test]
fn export_parses_include_excluded() {
    let opts = parse_export_options(&args(&["--gazeplotter", "a", "--include-excluded"])).unwrap_or_else(|_| panic!("valid options"));
    assert!(opts.gazeplotter && opts.include_excluded);
    let opts = parse_export_options(&args(&["--gazeplotter", "a"])).unwrap_or_else(|_| panic!("valid options"));
    assert!(!opts.include_excluded, "refusing is the default");
    assert!(matches!(parse_export_options(&args(&["a", "--include-excluded"])), Err(Failure::Usage(_))), "gazeMapper folders honour no exclusion");
}

/// A controller reads each study's exclusions from the `profiles` line, never the profile file.
#[test]
fn profiles_line_lists_excluded_sessions() {
    let root = std::env::temp_dir();
    let profile = gazedeck_app::config::StudyProfile { excluded: vec!["s-1".into(), "s-2".into()], ..Default::default() };
    let line = crate::protocol::profiles_line_of(std::slice::from_ref(&profile), None, None, &root, &Ok(present(&root)));
    assert_eq!(line["profiles"][0]["excluded"], serde_json::json!(["s-1", "s-2"]), "{line}");
}
