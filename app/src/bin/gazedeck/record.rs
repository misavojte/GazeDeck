//! `gazedeck record`: activate, record, and drive the session from control
//! commands on stdin until a `stop`, the duration, or a [`StopSignal`] ends it.

use std::sync::Arc;
use std::time::Duration;
use gazedeck_app::{AppEvent, EventSink, GazeDeck};
use super::*;
use super::cli::*;
use super::stdout_queue::*;
use super::stdin_lines::*;
use super::stop_signal::*;
use super::protocol::stop_reason;

pub(crate) async fn cmd_record(args: &[String]) -> Outcome {
    let opts = parse_record_options(args)?;
    let out = StdoutQueue::spawn();
    let out = Arc::new(out);

    // 30 Hz live state is suppressed by default (largest event, rate scales with device count),
    // at the sink: a discriminant test, not a queue slot.
    let all_events = opts.all_events;
    let sink_out = out.clone();
    let sink: EventSink = Arc::new(move |event: AppEvent| {
        if !prints(&event, all_events) {
            return;
        }
        sink_out.send(&super::protocol::event_line(&event));
    });
    let gazedeck = Arc::new(GazeDeck::new(sink));

    // Every failure must still flush the writer: body runs once, outcome handled in one place.
    let outcome = record_session(&gazedeck, &out, opts).await;
    out.finish().await;
    outcome
}

/// Whether `record` prints `event`: all but the 30 Hz live state (only `--events all`).
/// `device:log` prints at every level, also during start: the controller filters.
pub(crate) fn prints(event: &AppEvent, all_events: bool) -> bool {
    // The analysis run is reported as `analysed` rows after `stopped`, not step by step.
    if matches!(event, AppEvent::AnalysisRun(_)) {
        return false;
    }
    all_events || !matches!(event, AppEvent::LiveState { .. })
}

pub(crate) async fn record_session(gazedeck: &GazeDeck, out: &StdoutQueue, opts: RecordOptions) -> Outcome {

    if let Some(wanted) = &opts.profile {
        gazedeck.select_profile_for_run(wanted).await.map_err(Failure::Failed)?;
    }
    let profile = gazedeck.active_profile().ok_or_else(|| {
        Failure::Failed(match gazedeck.launch_profile_problem() {
            Some(problem) => format!("{problem}; pass --profile"),
            None => "no study profile is selected; pass --profile".into(),
        })
    })?;
    out.send(&super::protocol::profile_line(&profile.id, &profile.name));
    // Refused before any device is touched (exit 1).
    if !profile.record_evidence {
        return Err(Failure::Failed(format!(
            "the study profile \"{}\" does not record (its setting record_evidence is off); turn it on to record with gazedeck record",
            profile.name
        )));
    }

    // Bound to the active profile, up before any device activates (a taken port fails here).
    // The address goes out as its own line for the stimulus program.
    gazedeck.ensure_broadcaster().await.map_err(Failure::Failed)?;
    out.send(&super::protocol::broadcaster_line(&profile.bcast_host, profile.bcast_port));

    let (found, wanted) = devices_for_run(gazedeck, &opts.devices).await?;
    for line in remembered_refusals(&gazedeck.system_status(), &mut std::collections::HashSet::new()) {
        out.send(&line);
    }
    let chosen = choose_devices(&found, &wanted)?;
    start_check(gazedeck, out, &chosen, opts.label.as_deref()).await?;
    out.send(&super::protocol::activating_line(&chosen));

    // From here a signal ends the run through teardown; kept until it returns so a second signal cannot cut the footer short.
    let mut stop = StopSignal::register();
    let outcome = run_session(gazedeck, out, &opts, &chosen, &mut stop).await;

    // Teardown never waits on the writer: closing the recording must happen whatever the controller does with its pipe.
    let ended = end_run(out, outcome, teardown(gazedeck), ()).await;
    // `stop` is held through the wait: a second signal ends it, a kill is safe (reports are replaced whole, last).
    await_analysis(gazedeck, out, stop.recv()).await;
    drop(stop);
    ended
}

/// Emit the app's `start_check` for `chosen` under `label`, with the active profile's recorded labels, its other-format recordings and the free disk (each read bounded: a slow or failed listing drops only the taken-name warning). A blocking check exits 1 with the app's refusal before any device is touched, as `start_session` would.
pub(crate) async fn start_check(gazedeck: &GazeDeck, out: &StdoutQueue, chosen: &[(u32, String)], label: Option<&str>) -> Outcome {
    let ids: Vec<u32> = chosen.iter().map(|(id, _)| *id).collect();
    let profile_id = gazedeck.active_profile().map(|p| p.id);
    let recorded = gazedeck.start_recordings(profile_id).await;
    let free = gazedeck.measured_free_disk_space().await.ok();
    let readiness = gazedeck.start_readiness(&ids, label.unwrap_or(""), recorded, free);
    out.send(&super::protocol::start_check_line(&readiness));
    readiness.refusal().map_or(Ok(()), |r| Err(Failure::Failed(r)))
}

/// After `stopped`: waits for the app's run over the profile's recordings, prints one `analysed` row per recording it computed. A signal prints the rows done so far and returns.
/// A run waiting for another process's recording to stop prints the rows so far, then one `analysis_waiting` line, and returns: a script never hangs on another recording; the next trigger of the profile analyses the rest.
pub(crate) async fn await_analysis(
    gazedeck: &GazeDeck,
    out: &StdoutQueue,
    signal: impl std::future::Future<Output = &'static str>,
) {
    // Order matters: a ready signal wins, then a run that already exited beats a stale wait.
    let (rows, waiting) = tokio::select! {
        biased;
        _ = signal => (gazedeck.analysis_rows_so_far(), None),
        rows = gazedeck.analysis_settled() => (rows, None),
        folder = gazedeck.analysis_waiting_for() => (gazedeck.analysis_rows_so_far(), Some(folder)),
    };
    for row in &rows {
        out.send(&super::analyse::analysed_row(row));
    }
    if let Some(folder) = waiting {
        out.send(&super::protocol::analysis_waiting_line(&folder));
    }
}

/// End of every run that reached the [`StopSignal`]: await `close`, only then drop `hold` (so a
/// second signal during the close is absorbed), read stderr lines lost after the close's flush,
/// send `stopped` if any, return the outcome with the close's error folded in.
pub(crate) async fn end_run<G>(
    out: &StdoutQueue,
    outcome: Result<Option<String>, Failure>,
    close: impl std::future::Future<Output = Result<Option<gazedeck_app::ClosedRecording>, String>>,
    hold: G,
) -> Outcome {
    let closed = close.await;
    drop(hold);
    // After teardown's stderr flush: what is still unwritten is lost to the reader.
    let stderr_dropped = gazedeck_core::logging::stderr_stats().not_written();
    let (line, outcome) = decide_end(outcome, closed, stderr_dropped);
    if let Some(line) = line {
        out.send(&line);
    }
    outcome
}

/// The `stopped` line (if any) and exit outcome. A run that reached a recording (or ended without
/// one) gets `stopped` with the close error in `error`, and fails when the close failed (footer
/// may be missing). A run that already failed keeps its kind (usage stays exit 2) and text, with
/// the close error appended: no arm drops it. Footer integrity rides on `stopped`; an incomplete
/// recording still succeeds (the controller reads `complete`).
pub(crate) fn decide_end(
    outcome: Result<Option<String>, Failure>,
    closed: Result<Option<gazedeck_app::ClosedRecording>, String>,
    stderr_dropped: u64,
) -> (Option<serde_json::Value>, Outcome) {
    use super::protocol::stopped_line;
    match (outcome, closed) {
        (Ok(dir), Ok(rec)) => {
            (Some(stopped_line(dir.as_deref(), stderr_dropped, None, rec.as_ref())), Ok(()))
        }
        (Ok(dir), Err(e)) => {
            let line = stopped_line(dir.as_deref(), stderr_dropped, Some(&e), None);
            let folder = dir.map(|d| format!(" {d}")).unwrap_or_default();
            let msg = format!(
                "closing the recording{folder} failed (its footer.json, clock probe or journal tail may be missing): {e}"
            );
            (Some(line), Err(Failure::Failed(msg)))
        }
        (Err(f), Ok(_)) => (None, Err(f)),
        (Err(Failure::Failed(m)), Err(e)) => {
            (None, Err(Failure::Failed(format!("{m}; closing the recording also failed: {e}"))))
        }
        (Err(Failure::Usage(m)), Err(e)) => {
            (None, Err(Failure::Usage(format!("{m}; closing the recording also failed: {e}"))))
        }
    }
}

/// Start, then run the control loop until something ends the recording. Returns the session
/// folder; the caller tears down on every path.
async fn run_session(
    gazedeck: &GazeDeck,
    out: &StdoutQueue,
    opts: &RecordOptions,
    chosen: &[(u32, String)],
    stop: &mut StopSignal,
) -> Result<Option<String>, Failure> {
    // The GUI's start, one call; a failure has already stopped every device.
    let ids: Vec<u32> = chosen.iter().map(|(id, _)| *id).collect();
    let start = gazedeck.start_session(&ids, opts.label.clone(), opts.connect_timeout);
    tokio::pin!(start);
    let mut early = None;
    // Biased, start first: its first poll reads the start generation, so an already-waiting signal cancels it.
    let started = tokio::select! {
        biased;
        r = &mut start => r,
        why = stop.recv() => {
            // Cancel, keep polling so the start unwinds itself; a published recording ends below like any other.
            early = Some(why);
            gazedeck.cancel_start();
            start.await
        }
    };
    if let Err(e) = started {
        let (cancelled, msg) = start_failure(early, e);
        if let Some(why) = cancelled {
            out.send(&super::protocol::stopping_line(why, None));
        }
        return Err(Failure::Failed(msg));
    }
    let session_dir = send_recording_line(gazedeck, out).await;

    let stopped_by = match early {
        Some(why) => why,
        None => {
            control_loop(spawn_stdin_lines(), stop.recv(), opts.duration, |line| {
                handle_control(gazedeck, out, line)
            })
            .await
        }
    };
    // Read after the loop returned: a `validation complete` it answered is counted.
    out.send(&super::protocol::stopping_line(stopped_by, Some(&gazedeck.system_status())));
    Ok(session_dir)
}

/// The exit-1 message of a failed start, and the signal to name in a `stopping` line when the signal is what ended it. A start that failed for its own reason (connect timeout, recording not opened) keeps that error, signal or not.
pub(crate) fn start_failure(early: Option<&'static str>, e: String) -> (Option<&'static str>, String) {
    match early {
        Some(why) if e == gazedeck_app::session::START_CANCELLED => (Some(why), format!("{why} before the recording started")),
        _ => (None, e),
    }
}

/// One `remembered_refused` line per refused remembered address not in `told` (the CLI has no toast or row; the GUI shows it on its row).
pub(crate) fn remembered_refusals(status: &gazedeck_app::SystemStatus, told: &mut std::collections::HashSet<String>) -> Vec<serde_json::Value> {
    status
        .remembered
        .iter()
        .filter(|r| r.refused.is_some() && told.insert(format!("{}:{}", r.address, r.port)))
        .map(super::protocol::remembered_refused_line)
        .collect()
}

/// The devices listed for this run and the names to choose among them: each address is connected (and so listed) by hand; the network is browsed only when a device is named or none is given, so a network without multicast still records by address.
pub(crate) async fn devices_for_run(
    gazedeck: &GazeDeck,
    args: &[DeviceArg],
) -> Result<(Vec<gazedeck_app::DeviceStatus>, Vec<String>), Failure> {
    if args.is_empty() || args.iter().any(|a| matches!(a, DeviceArg::Named(_))) {
        gazedeck.discover_devices().await?;
    }
    let mut wanted = Vec::new();
    for arg in args {
        match arg {
            DeviceArg::Named(name) => wanted.push(name.clone()),
            DeviceArg::Address { vendor, address, port } => {
                let status = gazedeck.connect_address(*vendor, address, *port).await?;
                wanted.push(status.hardware_id);
            }
        }
    }
    Ok((gazedeck.system_status().devices, wanted))
}

/// Resolve `--device` arguments: by label (exact) or hardware id (case-insensitive), never by the
/// per-run numeric id (different hardware each run). A unit named twice is chosen once.
///
/// An unmatched argument is an error listing what was found: silently recording three trackers
/// instead of four looks complete and is not.
pub(crate) fn choose_devices(
    found: &[gazedeck_app::DeviceStatus],
    wanted: &[String],
) -> Result<Vec<(u32, String)>, Failure> {
    if found.is_empty() {
        return Err(Failure::Failed("no trackers found on the network".into()));
    }
    if wanted.is_empty() {
        return Ok(found.iter().map(|d| (d.device_id, d.label.clone())).collect());
    }
    let mut chosen: Vec<(u32, String)> = Vec::new();
    for want in wanted {
        let hit = resolve_device(found, want, false).map_err(Failure::Failed)?;
        if !chosen.iter().any(|(id, _)| *id == hit.device_id) {
            chosen.push((hit.device_id, hit.label.clone()));
        }
    }
    Ok(chosen)
}

/// The one device `want` names: label (exact) or hardware id (case-insensitive), and with
/// `run_id` also this run's numeric id (`validation start`, where it is stable and printed).
///
/// # Errors
///
/// Nothing matches (lists every device as `label (hardware id)`), or `want` names two devices.
pub(crate) fn resolve_device<'a>(
    devices: &'a [gazedeck_app::DeviceStatus],
    want: &str,
    run_id: bool,
) -> Result<&'a gazedeck_app::DeviceStatus, String> {
    let hits: Vec<&gazedeck_app::DeviceStatus> = devices
        .iter()
        .filter(|d| {
            d.label == want
                || d.hardware_id.eq_ignore_ascii_case(want)
                || (run_id && d.device_id.to_string() == want)
        })
        .collect();
    let list = |ds: &mut dyn Iterator<Item = &gazedeck_app::DeviceStatus>| {
        let names: Vec<String> = ds.map(|d| format!("{} ({})", d.label, d.hardware_id)).collect();
        if names.is_empty() { "none".to_string() } else { names.join(", ") }
    };
    match hits.as_slice() {
        [one] => Ok(one),
        [] => Err(format!("no device matched '{want}'. Found: {}", list(&mut devices.iter()))),
        many => Err(format!(
            "'{want}' names more than one device: {}. Name one by its serial",
            list(&mut many.iter().copied())
        )),
    }
}

/// Close the session and stop every device through `GazeDeck::shutdown` (the GUI's exit path).
/// Runs on failure paths too: no tracker may keep streaming into nothing. Returns `shutdown`'s
/// result; the caller ([`end_run`]) reports it as `stopped.error` and the exit code.
pub(crate) async fn teardown(gazedeck: &GazeDeck) -> Result<Option<gazedeck_app::ClosedRecording>, String> {
    gazedeck.shutdown().await
}

/// Hand control lines to `on_line` until the session should end; returns the [`stop_reason`].
///
/// stdin closing means "no more commands": without `duration` the run ends; with it the run lasts
/// its duration (`stdin=DEVNULL`, `< NUL` and Task Scheduler start with stdin already closed).
///
/// A handler runs to its end before the loop looks again: a deadline or signal waits, so a
/// `validation complete` being scored is answered before `stopping`. One line at a time, in order.
pub(crate) async fn control_loop<F: std::future::Future<Output = Control>>(
    mut lines: StdinLines,
    stop: impl std::future::Future<Output = &'static str>,
    duration: Option<Duration>,
    mut on_line: impl FnMut(String) -> F,
) -> &'static str {
    // `None` never resolves ("run until told to stop"); `select!` needs a branch either way.
    let deadline = async {
        match duration {
            Some(d) => tokio::time::sleep(d).await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(deadline);
    tokio::pin!(stop);
    let mut stdin_open = true;

    loop {
        tokio::select! {
            () = &mut deadline => return stop_reason::DURATION_ELAPSED,
            why = &mut stop => return why,
            line = lines.recv(), if stdin_open => match line {
                None if duration.is_some() => stdin_open = false,
                None => return stop_reason::STDIN_CLOSED,
                Some(line) => {
                    // Awaited in the branch body, not raced in the `select!` (see above).
                    if on_line(line.trim().to_string()).await == Control::Stop {
                        return stop_reason::STOP_REQUESTED;
                    }
                }
            },
        }
    }
}

/// Send the `recording` line (folder and free disk read). Returns the folder.
pub(crate) async fn send_recording_line(gazedeck: &GazeDeck, out: &StdoutQueue) -> Option<String> {
    let session_dir = gazedeck.session_dir().map(|d| d.display().to_string());
    let free = gazedeck.free_disk_space().await;
    out.send(&super::protocol::recording_line(session_dir.as_deref(), &free));
    session_dir
}

/// One parsed control line. Parsing is separate from acting so tests need no `GazeDeck`
/// (`GazeDeck::new` reads the operator's real profile directory, which a test must never touch).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ControlCommand {
    /// Blank or a comment.
    Nothing,
    Stop,
    Status,
    SegmentStart(String),
    SegmentEnd(String),
    /// One operator mark (journal `Mark`), answered with its number.
    Mark,
    /// A device's label, hardware id or run id, resolved among the active devices.
    ValidationStart(String),
    ValidationNod(String),
    ValidationProgress(String),
    ValidationComplete(String),
    ValidationCancel { episode: String, reason: String },
    /// Reported back and ignored: a typo must never end a recording; `stop` is spelled exactly one way.
    Unrecognised(String),
}

pub(crate) fn parse_control(line: &str) -> ControlCommand {
    let words: Vec<&str> = line.split_whitespace().collect();
    let unrecognised = |why: String| ControlCommand::Unrecognised(why);
    match words.as_slice() {
        [] => ControlCommand::Nothing,
        [first, ..] if first.starts_with('#') => ControlCommand::Nothing,
        ["stop"] => ControlCommand::Stop,
        ["status"] => ControlCommand::Status,
        ["segment", "start", kind] => ControlCommand::SegmentStart((*kind).to_string()),
        ["segment", "end", kind] => ControlCommand::SegmentEnd((*kind).to_string()),
        ["mark"] => ControlCommand::Mark,
        // The rest of the line as typed: a label may hold runs of spaces.
        ["validation", "start", _, ..] => ControlCommand::ValidationStart(rest_after_words(line, 2).to_string()),
        ["validation", "nod", episode] => ControlCommand::ValidationNod((*episode).to_string()),
        ["validation", "progress", episode] => ControlCommand::ValidationProgress((*episode).to_string()),
        ["validation", "complete", episode] => {
            ControlCommand::ValidationComplete((*episode).to_string())
        }
        ["validation", "cancel", episode, reason @ ..] => ControlCommand::ValidationCancel {
            episode: (*episode).to_string(),
            // A reasonless cancel is still a cancel: refusing it would leave the episode in flight, buffer growing.
            reason: if reason.is_empty() { "cancelled".into() } else { reason.join(" ") },
        },
        _ => unrecognised(format!("unrecognised control line: '{line}'")),
    }
}

/// `line` after its first `n` whitespace-separated words, ends trimmed.
fn rest_after_words(line: &str, n: usize) -> &str {
    let mut rest = line.trim();
    for _ in 0..n {
        rest = rest.split_once(char::is_whitespace).map_or("", |(_, r)| r).trim_start();
    }
    rest
}

#[derive(PartialEq, Eq)]
pub(crate) enum Control {
    Continue,
    Stop,
}

/// Act on one control line. Every outcome, rejections included, is answered on stdout.
pub(crate) async fn handle_control(gazedeck: &GazeDeck, out: &StdoutQueue, line: String) -> Control {
    handle_control_reading(gazedeck, out, line, || gazedeck.free_disk_space()).await
}

/// [`handle_control`] with the `status` free disk read injected, so a test can stall it.
pub(crate) async fn handle_control_reading<R: std::future::Future<Output = Result<u64, String>>>(
    gazedeck: &GazeDeck,
    out: &StdoutQueue,
    line: String,
    free_disk: impl FnOnce() -> R,
) -> Control {
    let line = line.as_str();
    // Answers ride the bounded event queue: a reading controller loses nothing; a non-reading one gets a `dropped_events` marker.
    use super::protocol::{cancelled_answer, error_answer, mark_answer, nod_started_answer, result_answer, segment_answer};
    let answer = |value: serde_json::Value| out.send(&super::protocol::command_line(line, value));
    let report = |r: Result<serde_json::Value, String>| answer(r.unwrap_or_else(|e| error_answer(&e)));

    match parse_control(line) {
        ControlCommand::Nothing => {}
        ControlCommand::Stop => return Control::Stop,
        ControlCommand::Status => {
            // Fresh on every `status`, bounded in the read; status read after it.
            let free = free_disk().await;
            answer(super::protocol::status_answer(&gazedeck.system_status(), &free));
        }
        ControlCommand::SegmentStart(kind) => {
            report(gazedeck.segment_start(&kind).map(|()| segment_answer(&kind)));
        }
        ControlCommand::SegmentEnd(kind) => {
            report(gazedeck.segment_end(&kind).map(|()| segment_answer(&kind)));
        }
        ControlCommand::Mark => report(gazedeck.mark().map(mark_answer)),
        ControlCommand::ValidationStart(want) => {
            let status = gazedeck.system_status();
            let active: Vec<gazedeck_app::DeviceStatus> = status
                .devices
                .into_iter()
                .filter(|d| status.active_device_ids.contains(&d.device_id))
                .collect();
            answer(result_answer(resolve_device(&active, &want, true).and_then(|d| gazedeck.validation_start(d.device_id))));
        }
        ControlCommand::ValidationNod(episode) => {
            report(
                gazedeck.validation_nod_start(&episode).map(|()| nod_started_answer(&episode)),
            );
        }
        ControlCommand::ValidationProgress(episode) => answer(result_answer(gazedeck.validation_progress(&episode).await)),
        ControlCommand::ValidationComplete(episode) => {
            answer(result_answer(gazedeck.validation_complete(&episode).await));
        }
        ControlCommand::ValidationCancel { episode, reason } => {
            report(
                gazedeck.validation_cancel(&episode, &reason).map(|()| cancelled_answer(&episode)),
            );
        }
        ControlCommand::Unrecognised(why) => answer(error_answer(&why)),
    }
    Control::Continue
}
