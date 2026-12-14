//! The `gazedeck` binary's final stderr text against real pipes: a
//! controller that reads only stdout still gets the exit code, and one that
//! reads stderr gets the text byte for byte. Spawns the built binary.

use std::io::Read;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const GUARD: Duration = Duration::from_secs(20);

/// Longer than the stderr pipe's buffer: `std::io::pipe` holds 4 KiB on Windows,
/// whose command line is at most 32 767 chars; Linux's pipe is 64 KiB, under its
/// 128 KiB limit for one argument.
const LONG_ARG: usize = if cfg!(windows) { 30_000 } else { 100_000 };

fn gazedeck(args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_gazedeck"));
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd
}

/// Read a pipe to its end on its own thread, so the child never blocks on it.
fn drain(mut pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = pipe.read_to_end(&mut buf);
        buf
    })
}

/// Poll the child until it exits or `GUARD` passes; on timeout kill it and fail.
fn wait_within_guard(child: &mut Child) -> ExitStatus {
    let deadline = Instant::now() + GUARD;
    loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            return status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("gazedeck did not exit within {GUARD:?} with stderr unread: the final text blocked the exit (killed)");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Run to completion with both pipes read: (exit code, stdout, stderr).
fn run_read(args: &[&str]) -> (Option<i32>, Vec<u8>, Vec<u8>) {
    let mut child = gazedeck(args).spawn().expect("spawn gazedeck");
    let out = drain(child.stdout.take().unwrap());
    let err = drain(child.stderr.take().unwrap());
    let status = wait_within_guard(&mut child);
    (status.code(), out.join().unwrap(), err.join().unwrap())
}

/// Criterion 1: a usage error longer than any pipe buffer, stderr piped and
/// never read (its read end held open), still exits 2 within the guard.
#[test]
fn unread_stderr_does_not_hold_the_exit_code() {
    let name = "x".repeat(LONG_ARG);
    // `std::io::pipe`, not `Stdio::piped()`: on Windows the latter's buffer
    // took 30 KB unread, more than one argument can
    // carry, while `io::pipe` holds 4 KiB, as Python's subprocess pipes do.
    // The read end is held, never read, never dropped until the child is gone:
    // a closed read end would make the write fail fast and prove nothing.
    let (held, stderr_end) = std::io::pipe().expect("pipe");
    let mut cmd = gazedeck(&[&name]);
    cmd.stderr(stderr_end);
    let mut child = cmd.spawn().expect("spawn gazedeck");
    drop(cmd); // our copy of the write end
    let out = drain(child.stdout.take().unwrap());
    let status = wait_within_guard(&mut child);
    assert_eq!(status.code(), Some(2), "usage error exit code");
    assert!(out.join().unwrap().is_empty(), "stdout is not empty");
    drop(held);
}

/// Criterion 2: a reading controller gets USAGE ending in one newline, and an
/// unknown command gets its line, a blank line, then the same text.
#[test]
fn usage_error_text_reaches_a_reading_stderr() {
    let (code, out, usage) = run_read(&[]);
    assert_eq!(code, Some(2));
    assert!(out.is_empty(), "stdout is not empty");
    let text = String::from_utf8(usage.clone()).unwrap();
    assert!(text.starts_with("gazedeck: headless GazeDeck\n"), "{text}");
    assert!(text.ends_with('\n') && !text.ends_with("\n\n"), "USAGE must end in exactly one newline");

    let (code, out, err) = run_read(&["no-such-command"]);
    assert_eq!(code, Some(2));
    assert!(out.is_empty(), "stdout is not empty");
    let mut expected = b"unknown command: no-such-command\n\n".to_vec();
    expected.extend_from_slice(&usage);
    assert_eq!(String::from_utf8(err).unwrap(), String::from_utf8(expected).unwrap());
}

/// Criterion 7: a failure inside a command (no tracker needed) is one
/// `error: ...` line on stderr, exit 1; stdout has only the command's own row.
#[test]
fn runtime_failure_text_reaches_a_reading_stderr() {
    let missing = std::env::temp_dir().join(format!("gazedeck-no-such-session-{}", std::process::id()));
    assert!(!missing.exists());
    let (code, out, err) = run_read(&["analyse", "--fixations", missing.to_str().unwrap()]);
    assert_eq!(code, Some(1), "stderr: {}", String::from_utf8_lossy(&err));
    let err = String::from_utf8(err).unwrap();
    assert!(err.starts_with("error: "), "{err}");
    assert!(err.ends_with('\n') && err.matches('\n').count() == 1, "not exactly one line: {err:?}");

    let out = String::from_utf8(out).unwrap();
    let rows: Vec<&str> = out.lines().collect();
    assert_eq!(rows.len(), 1, "stdout: {out}");
    let row: serde_json::Value = serde_json::from_str(rows[0]).unwrap();
    assert_eq!(row["session"], missing.display().to_string());
    assert!(row["fixations"]["error"].is_string(), "{row}");
}

/// The usage text names the `recordings` command.
#[test]
fn usage_lists_the_recordings_command() {
    let (code, _, err) = run_read(&["no-such-command"]);
    assert_eq!(code, Some(2));
    let err = String::from_utf8(err).unwrap();
    // The command column (4 spaces), not a wrapped description line such as export's
    // "recordings for gazeMapper".
    assert!(err.lines().any(|l| l.starts_with("    recordings ")), "{err}");
}

#[allow(dead_code)]
#[path = "../src/offline/test_recording.rs"]
mod test_recording;

