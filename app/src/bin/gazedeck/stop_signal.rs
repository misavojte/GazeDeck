//! `StopSignal`: every way the OS asks `gazedeck record` to end.
//!
//! Only `GazeDeck::shutdown` writes the footer, clock probe and journal tail, so an uncaught
//! signal leaves a recording without them. Registered before the session starts, kept until
//! teardown returns so a second signal cannot cut it short.
//!
//! Windows: Ctrl-C, Ctrl-Break, console close, logoff, shutdown. For the last three tokio parks
//! the handler thread, so the process lives until teardown returns or the OS limit (about 5 s
//! after a console close). Windows does not send logoff/shutdown to a console process that loaded
//! user32 (`gazedeck.exe` does, via shell32): registered in case, not promised. Dropping the
//! signal hands every event back to the default handler (process killed). `TerminateProcess`
//! cannot be caught.
//!
//! Unix: SIGINT, SIGTERM, SIGHUP; SIGHUP is left alone when inherited ignored (`nohup`). tokio
//! never restores a Unix default action, so after the drop these stay ignored until exit (the
//! bounded stdout flush, at most 5 s).

use tokio::sync::mpsc;
use tokio::task::JoinSet;

use super::protocol::stop_reason;

pub(crate) struct StopSignal {
    reasons: mpsc::UnboundedReceiver<&'static str>,
    /// One task per OS signal; dropping the struct aborts them and releases each registration.
    _listeners: JoinSet<()>,
}

/// Register `$make` (an `io::Result` of a tokio signal stream), forwarding each arrival as
/// `$reason`. A failed registration is reported and skipped: that signal kills the process as before.
macro_rules! listen {
    ($set:ident, $tx:ident, $name:literal, $make:expr, $reason:expr) => {
        match $make {
            Ok(mut stream) => {
                let tx = $tx.clone();
                $set.spawn(async move {
                    while stream.recv().await.is_some() {
                        if tx.send($reason).is_err() {
                            break;
                        }
                    }
                });
            }
            Err(e) => gazedeck_app::orchestrator::log(
                "WARN",
                format!("cannot listen for {}: {e}; it will end the recording without a footer", $name),
            ),
        }
    };
}

impl StopSignal {
    /// Install the handlers; these signals then do not kill the process. Needs a tokio runtime.
    pub(crate) fn register() -> Self {
        let (tx, reasons) = mpsc::unbounded_channel();
        let mut set = JoinSet::new();
        #[cfg(windows)]
        {
            use tokio::signal::windows;
            listen!(set, tx, "Ctrl-C", windows::ctrl_c(), stop_reason::INTERRUPTED);
            listen!(set, tx, "Ctrl-Break", windows::ctrl_break(), stop_reason::INTERRUPTED);
            listen!(set, tx, "console close", windows::ctrl_close(), stop_reason::CONSOLE_CLOSED);
            listen!(set, tx, "logoff", windows::ctrl_logoff(), stop_reason::SYSTEM_SHUTDOWN);
            listen!(set, tx, "shutdown", windows::ctrl_shutdown(), stop_reason::SYSTEM_SHUTDOWN);
        }
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            listen!(set, tx, "SIGINT", signal(SignalKind::interrupt()), stop_reason::INTERRUPTED);
            listen!(set, tx, "SIGTERM", signal(SignalKind::terminate()), stop_reason::TERMINATED);
            if !hangup_is_ignored() {
                listen!(set, tx, "SIGHUP", signal(SignalKind::hangup()), stop_reason::CONSOLE_CLOSED);
            }
        }
        Self { reasons, _listeners: set }
    }

    /// The next stop signal as its reason; never resolves when none could be registered. Cancel-safe.
    pub(crate) async fn recv(&mut self) -> &'static str {
        match self.reasons.recv().await {
            Some(reason) => reason,
            None => std::future::pending().await,
        }
    }
}

/// Whether SIGHUP was inherited ignored (`nohup`, a daemon launcher).
#[cfg(unix)]
fn hangup_is_ignored() -> bool {
    // SAFETY: a query only (null new action); `old` is plain data.
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGHUP, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN
    }
}
