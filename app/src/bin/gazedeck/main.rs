//! `gazedeck`: the headless client of `gazedeck_app` (shares no code with the desktop app beyond it).
//! Discover trackers, run a recording, mark segments, run validation episodes, re-run offline analyses.
//!
//! # Streams
//!
//! stdout: one JSON object per line, nothing else. stderr: diagnostics.
//!
//! During `record`, stdout is owned by a writer thread behind a bounded queue ([`StdoutQueue`]).
//! A direct `println!` into an unread pipe would block the per-packet `DeviceLogFn` sites and the
//! control loop, so a controller that stops reading could stall the session (dropped RTP, no
//! `--duration`/`stop`/Ctrl-C, recording never closing).
//!
//! stderr is the same queue (`gazedeck_core::logging::LineQueue`), one per process: every writer
//! enqueues with `try_send`, one OS thread writes. A gap is marked in band and totalled in
//! `stopped.stderr_dropped`. `main` queues its final usage/error text and flushes once (bounded):
//! it never writes stderr directly, so an unread pipe cannot hold the exit code.
//!
//! # Control
//!
//! `gazedeck record` takes commands on stdin, one per line, and answers each on stdout. No socket
//! or wire protocol: that would be a second API surface to version.
//!
//! # Exit status
//!
//! 0 success, 1 failure, 2 usage. A recording ending on `stop`, its duration, stdin closing
//! (without `--duration`) or a stop signal is a success: each runs `GazeDeck::shutdown`, so the
//! recording has its footer, unless closing fails (`stopped` carries `error`, exit 1).
//! `TerminateProcess` and SIGKILL cannot be caught. A signal while connecting exits 1,
//! "<reason> before the recording started".

// Same allocator as the desktop shell, so latency tails transfer between clients.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;


use gazedeck_app::GazeDeck;

mod analyse;
mod cli;
mod export;
mod profile;
mod protocol;
mod record;
mod start;
mod stdin_lines;
mod stdout_queue;
mod stop_signal;
#[cfg(test)]
mod contract;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod format_refusal_tests;
#[cfg(test)]
mod profile_selection_tests;
#[cfg(test)]
mod record_end_tests;
#[cfg(test)]
mod stopped_line_tests;
#[cfg(test)]
// Shared with the library and integration tests: each uses its own part.
#[allow(dead_code)]
#[path = "../../offline/test_recording.rs"]
mod test_recording;

use analyse::*;
use export::*;
use record::*;
use stdout_queue::*;

const USAGE: &str = "\
gazedeck: headless GazeDeck

USAGE
    gazedeck <command> [options]

COMMANDS
    devices                 Discover trackers on the network and list them
    profiles                List study profiles and the free disk space where
                            recordings go; each profile's excluded = the
                            session ids its study leaves out of exports
    profile restore <dir>   Rebuild the study profile a recording ran under
                            from its manifest (an analysis laptop, after a
                            reinstall), keeping its id so its recordings list
                            under it; one line {profile, restored_from,
                            warning}. Not remembered by the GUI
    profile check <file>    Check a draft profile (- = stdin) against every
                            rule a new profile must pass; one line
                            {profile_check}, exit 1 when it lists a problem.
                            A draft check: import also fills default targets
    profile import <file>   Import a profile file (an export from another
                            computer), keeping its id when free so its
                            recordings list under it; one line {profile,
                            imported_from, warning}, exit 1 when refused
                            (nothing written). Not remembered by the GUI
    profile export <id>     Write the profile to <config>/profile-exports/;
                            one line {profile, path}
    start check <file>      Ask whether a session may start, from start facts
                            JSON (- = stdin; the GUI's check_start argument);
                            one line {start_check}, exit 1 when a check blocks
    record [options]        Run a recording session
    analyse <dir>... | --profile <id|name>
                            Re-run the offline analyses over finished sessions
    export <dir>... | --profile <id|name>
                            Write finished sessions as glassesTools Generic
                            recordings for gazeMapper, one folder per device;
                            with --gazeplotter, one GazePlotter study bundle
                            (fixations.csv, fixation_samples.csv, notes.csv,
                            gaze.csv, gazeplotter.json) under
                            <log folder>/exports/gazeplotter/, one line
                            {study_export: {dir, recordings, rows, gaze_rows,
                            left_out, warnings}}; exit 0 while at least
                            one recording is included (check left_out), an
                            error and exit 1 when none is; warnings =
                            gazeplotter.json's (shared participant, twin
                            folder names, notes problems, host_s clock);
                            a folder listed twice is joined once, so
                            recordings + left_out can be fewer than the
                            paths given; run `analyse --fixations` first.
                            Before it, one line {study_export_step: {done,
                            total}} per recording handled. A folder its
                            study excludes (any format) refuses the whole
                            bundle, nothing written, unless
                            --include-excluded (`profiles` lists each
                            study's excluded); --profile leaves them out
    forget <neon@IP[:port]|g3@IP[:port]>
                            Forget an address remembered by --device or the
                            GUI, one line {forgotten: {address, port}}; an
                            address not remembered exits 1
    recordings              List the recordings in the sessions folder, one
                            line {recordings: [...]}; each entry says whether
                            it closed and is complete (footer integrity)
    version                 Print the version

RECORD OPTIONS
    --profile <id|name>     Study profile for this run only, not remembered
                            (default: the profile last chosen in the GUI,
                            else the newest)
    --device <label|serial> Activate this device; repeatable
                            (default: every discovered device)
                            or neon@IP[:port] / g3@IP[:port] (ports 8080,
                            80): connect by address when the network does
                            not announce it; the address is remembered
                            and tried at every launch (Remove on its GUI
                            row or `gazedeck forget neon@IP` forgets it).
                            Only addresses given: no network scan. Without
                            --device, each remembered address that answers
                            but is refused prints one line
                            {remembered_refused: {device_type, address,
                            port, refused}}
    --label <text>          Participant id: every export names the participant
                            by it (fixations.csv, gaze.csv, recording_info);
                            also in the directory name (required when the
                            profile records; refused without it)
    --duration <seconds>    Stop after this long. Stdin closing then only
                            ends the commands, so `< NUL` or a scheduler
                            records the full duration (default: run until
                            stdin closes, `stop` is read, or a stop signal)
    --connect-timeout <s>   How long to wait for every device to stream
                            (default: 30)
    --events <set>          Which events to print: `default` (everything but
                            the 30 Hz live state) or `all`

ANALYSE OPTIONS
    --fixations             Only classify fixations
    --delivery              Only decompose delivery latency
                            (neither flag runs both)
    --profile <id|name>     Instead of <dir>...: the study's recordings in
                            the sessions folder that this build reads,
                            excluded ones too

EXPORT OPTIONS
    --out <dir>             Write to <dir>/<session folder>/<device>/
                            (default: <session>/export/<device>/)
    --gazeplotter           One GazePlotter bundle instead; a recording
                            without current fixations is left out, named
    --study <name>          The bundle's study name (default: the
                            recordings' profile name); recordings of
                            two profiles, or one surface name with two
                            sizes or tag sets, are refused
    --profile <id|name>     Instead of <dir>...: the study's recordings in
                            the sessions folder minus those it excludes;
                            gazeMapper skips other formats, a bundle names
                            them in left_out
    --include-excluded      Export the study's excluded recordings too;
                            needs --gazeplotter or --profile

RECORD CONTROL (stdin, one per line)
    segment start <kind>            Open a protocol segment
    segment end <kind>              Close it
    mark                            Journal one operator mark (an instant)
    validation start <device>       Begin a validation episode on a device
                                    (its label, serial or run id)
    validation nod <episode>        Its nodding step starts now; accuracy
                                    is scored before it, the lag after it
                                    (unmarked: 2 s per target after start)
    validation progress <episode>   Its nodding lag so far; poll until
                                    `measured` is true
    validation complete <episode>   Score and persist it
    validation cancel <episode> <reason>
    status                          Print the current system status
    stop                            End the session and exit

STOPPING
    The `stopping` line names why the recording ended: \"stop requested\",
    \"duration elapsed\", \"stdin closed\" (EOF without --duration),
    \"interrupted\" (Ctrl-C, Ctrl-Break, SIGINT), \"terminated\" (SIGTERM),
    \"console closed\" (console window closed, SIGHUP) or \"system shutdown\"
    (Windows logoff or shutdown, when Windows delivers them to a console
    process; often it does not). Each one finishes the recording and exits 0,
    unless closing the recording fails: `stopped` carries `error` (null when
    it closed) and the exit is 1; inspect the folder it names.
    Its `validations` lists each active device (`device` label, `completed`,
    `usable`): a device at `usable` 0 has no usable validation in the recording.
    `stopped.validation` judges the closed recording per device (`newest`
    verdict, `usable` of `completed`, `timed_lag_ms`) and names the `worst`; null
    when it holds no validation episode.
    Windows ends the process about 5 s after its console closes, which can
    cut the stop of a long recording short; prefer `stop` or Ctrl-C.
    Task Manager \"End task\", Task Scheduler \"End\" or its time limit, and
    Python's Popen.terminate() kill the process on Windows: no footer. Stop
    a scheduled run with --duration or `stop` instead. A SIGHUP inherited
    as ignored (nohup) stays ignored.
    A signal while the trackers connect exits 1, \"<reason> before the
    recording started\"; a start that fails for its own reason keeps that
    error.
";

fn main() -> std::process::ExitCode {
    // Channel 3's drain: installed by the binary, never a library.
    gazedeck_core::logging::init_stderr_logger();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first().map(String::as_str) else {
        return final_text(USAGE.to_string(), std::process::ExitCode::from(2));
    };

    let runtime = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            return final_text(format!("cannot start a tokio runtime: {e}\n"), std::process::ExitCode::FAILURE);
        }
    };

    let rest = &args[1..];
    let outcome = match command {
        "devices" => runtime.block_on(cmd_devices()),
        "profiles" => runtime.block_on(cmd_profiles()),
        "profile" => runtime.block_on(profile::cmd_profile(rest)),
        "record" => runtime.block_on(cmd_record(rest)),
        "start" => start::cmd_start(rest, &mut emit),
        "analyse" | "analyze" => runtime.block_on(cmd_analyse(rest)),
        "export" => runtime.block_on(cmd_export(rest)),
        "recordings" => runtime.block_on(cmd_recordings()),
        "forget" => runtime.block_on(cmd_forget(rest)),
        "version" => {
            version_line(emit);
            Ok(())
        }
        "help" | "--help" | "-h" => {
            print!("{USAGE}");
            Ok(())
        }
        other => {
            return final_text(format!("unknown command: {other}\n\n{USAGE}"), std::process::ExitCode::from(2));
        }
    };

    let (text, code) = exit_of(outcome);
    end_runtime(runtime);
    final_text(text, std::process::ExitCode::from(code))
}

/// Grace for blocking-pool tasks at exit.
const RUNTIME_END_GRACE: std::time::Duration = std::time::Duration::from_secs(1);

/// Ends the runtime without waiting on a blocking read stuck on a hung share or NFS hard mount: an
/// implicit drop waits on `spawn_blocking` without limit, so a script waiting on exit would hang.
/// Lines already queued drain on their own OS threads. Blocking work a command needs must be
/// awaited before it returns: runtime end cuts what still runs after the grace.
fn end_runtime(runtime: tokio::runtime::Runtime) {
    runtime.shutdown_timeout(RUNTIME_END_GRACE);
}

/// A command's outcome as the process ends: the last stderr text and the exit code (0 success,
/// 1 failure, 2 usage).
fn exit_of(outcome: Outcome) -> (String, u8) {
    match outcome {
        Ok(()) => (String::new(), 0),
        Err(Failure::Usage(msg)) => (format!("{msg}\n\n{USAGE}"), 2),
        Err(Failure::Failed(msg)) => (format!("error: {msg}\n"), 1),
    }
}

/// Queue `text` (the last stderr output), flush once (bounded), return `code`. Never a direct
/// write: USAGE alone is close to a Windows pipe buffer, so a controller reading only stdout
/// would never get the exit code.
fn final_text(text: String, code: std::process::ExitCode) -> std::process::ExitCode {
    gazedeck_core::logging::finish_stderr(&text);
    code
}

/// Usage error and runtime failure exit differently: scripts tell "called wrong" from "tracker not there".
enum Failure {
    Usage(String),
    Failed(String),
}

impl From<String> for Failure {
    fn from(msg: String) -> Self {
        Self::Failed(msg)
    }
}

type Outcome = Result<(), Failure>;

async fn cmd_devices() -> Outcome {
    let gazedeck = GazeDeck::new(gazedeck_app::null_sink());
    let devices = gazedeck.discover_devices().await?;
    emit(&protocol::devices_line(&devices));
    Ok(())
}

async fn cmd_profiles() -> Outcome {
    let gazedeck = GazeDeck::new(gazedeck_app::null_sink());
    profiles_outcome(&gazedeck, gazedeck.measured_free_disk_space(), emit).await
}

/// One `profiles` line; a failed or stalled free disk read is in the line, never a failure.
async fn profiles_outcome(
    gazedeck: &GazeDeck,
    read: impl std::future::Future<Output = Result<gazedeck_app::start_check::FreeDisk, String>>,
    mut emit: impl FnMut(&serde_json::Value),
) -> Outcome {
    let free = read.await;
    emit(&protocol::profiles_line(gazedeck, &free));
    Ok(())
}


async fn cmd_recordings() -> Outcome {
    let gazedeck = GazeDeck::new(gazedeck_app::null_sink());
    recordings_outcome(gazedeck.recorded_sessions().await, emit)
}

/// One `recordings` line for a listing; a sessions folder that cannot be read is a failure
/// (exit 1), never an empty list.
fn recordings_outcome(
    listing: Result<Vec<gazedeck_app::offline::RecordedSessionInfo>, String>,
    emit: impl FnOnce(&serde_json::Value),
) -> Outcome {
    let sessions = listing?;
    emit(&protocol::recordings_line(&sessions));
    Ok(())
}

async fn cmd_forget(args: &[String]) -> Outcome {
    let gazedeck = GazeDeck::new(gazedeck_app::null_sink());
    forget_outcome(&gazedeck, args, emit).await
}

/// `forget neon@IP[:port]` / `g3@IP[:port]`: one `forgotten` line; an address not remembered fails naming it.
async fn forget_outcome(gazedeck: &GazeDeck, args: &[String], emit: impl FnOnce(&serde_json::Value)) -> Outcome {
    let usage = || Failure::Usage("forget takes one neon@IP[:port] or g3@IP[:port]".into());
    let [arg] = args else { return Err(usage()) };
    let cli::DeviceArg::Address { address, port, .. } = cli::parse_device_arg(arg)? else { return Err(usage()) };
    gazedeck.forget_address(&address, port).await.map_err(Failure::Failed)?;
    emit(&protocol::forgotten_line(&address, port));
    Ok(())
}

/// Emit the `version` line through `emit`, so a test reads what the binary writes.
fn version_line(emit: impl FnOnce(&serde_json::Value)) {
    emit(&protocol::version_line());
}

#[cfg(test)]
mod dto_samples;

#[cfg(test)]
#[test]
fn release_version_is_format_version() {
    assert_eq!(protocol::version_line()["version"], format!("0.{}", gazedeck_core::recording_format::FORMAT_VERSION));
}
