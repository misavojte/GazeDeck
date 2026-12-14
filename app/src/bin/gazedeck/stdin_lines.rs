//! `StdinLines`: the control lines of `gazedeck record`, read on a detached OS thread.
//!
//! Not `tokio::io::stdin`: it runs on the blocking pool, cannot be cancelled, and the runtime
//! drop waits for it, so a controller keeping stdin open would stop the process exiting after
//! `stopped`. Lines are decoded lossily: a non-UTF-8 line is unrecognised, never stdin closing.
//! Only the exact word `stop` ends a recording.

use std::io::BufRead;

use tokio::sync::mpsc;

/// Lines buffered between reader thread and control loop; a controller waits for each answer.
const DEPTH: usize = 64;

/// `recv` returning `None` means stdin reached EOF or failed.
pub(crate) type StdinLines = mpsc::Receiver<String>;

pub(crate) fn spawn_stdin_lines() -> StdinLines {
    let (tx, rx) = mpsc::channel(DEPTH);
    let spawned = std::thread::Builder::new()
        .name("gazedeck-stdin".into())
        .spawn(move || pump_lines(std::io::stdin().lock(), |line| tx.blocking_send(line).is_ok()));
    if let Err(e) = spawned {
        gazedeck_app::orchestrator::log("WARN", format!("cannot read control commands from stdin: {e}"));
    }
    rx
}

/// Hand every line of `reader` to `send` (lossy UTF-8, newline stripped) until EOF, a read
/// error (reported once on stderr, ends the stream like EOF), or `send` returning false.
pub(crate) fn pump_lines(mut reader: impl BufRead, mut send: impl FnMut(String) -> bool) {
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => return,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf);
                let line = line.trim_end_matches(['\n', '\r']);
                if !send(line.to_string()) {
                    return;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => {
                gazedeck_app::orchestrator::log("WARN", format!("reading control commands from stdin: {e}; treating it as closed"));
                return;
            }
        }
    }
}
