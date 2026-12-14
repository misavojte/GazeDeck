//! `KeepAwake`: the OS's promise not to sleep while a session runs. Wi-Fi traffic does not reset the idle timer, so a laptop on its default power plan sleeps mid-task and the recording has a hole. `start_session` takes one request as soon as its refusals pass (warm-up covered); `end_session` drops it after recording and devices have stopped. One acquisition per session.
//! A power request does not override a closed lid or an explicit Sleep. Linux: the logind inhibitor counts as held once it has run 100 ms; a later failure is not seen, and a GNOME or KDE screen saver is not governed by it, so a display may still blank.

use std::sync::Arc;

/// What the request keeps on, chosen by the client (the GUI operator watches the live view).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AwakeScope {
    /// The system stays awake; the display may turn off.
    System,
    SystemAndDisplay,
}

/// A held request. Dropping it releases it; the OS releases it when the process dies.
pub struct KeepAwake {
    _held: Box<dyn Send + Sync>,
}

impl KeepAwake {
    pub(crate) fn new(held: impl Send + Sync + 'static) -> Self {
        Self { _held: Box::new(held) }
    }
}

/// How a request is taken: the OS in production, a fake in tests. Called on a blocking thread (Unix backends spawn a process).
pub(crate) type KeepAwakeBackend = Arc<dyn Fn(AwakeScope) -> Result<KeepAwake, String> + Send + Sync>;

#[derive(Clone)]
pub(crate) struct Awake {
    pub scope: AwakeScope,
    pub backend: KeepAwakeBackend,
}

impl Awake {
    pub(crate) fn os(scope: AwakeScope) -> Self {
        Self { scope, backend: Arc::new(os::acquire) }
    }

    /// Holds nothing, refuses nothing: tests not about it touch no power setting.
    #[cfg(test)]
    pub(crate) fn inert_backend() -> KeepAwakeBackend {
        Arc::new(|_| Ok(KeepAwake::new(())))
    }
}

/// The reason the OS shows (`powercfg /requests`, `pmset -g assertions`, `systemd-inhibit --list`); caffeinate takes none.
#[cfg_attr(target_os = "macos", allow(dead_code))]
const REASON: &str = "GazeDeck session: recording eye-tracking data";

/// The operator's sentence when the OS refuses: a sleep would cut the recording, the power plan is theirs to change.
pub(crate) fn refused_message(error: &str) -> String {
    format!(
        "This computer may sleep during this session: it did not accept the request to stay awake ({error}). \
         Set the power plan to never sleep while recording."
    )
}

#[cfg(windows)]
mod os {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Power::{
        PowerClearRequest, PowerCreateRequest, PowerRequestDisplayRequired, PowerRequestSystemRequired,
        PowerSetRequest, POWER_REQUEST_TYPE,
    };
    use windows_sys::Win32::System::Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0};

    use super::{AwakeScope, KeepAwake, REASON};

    /// `POWER_REQUEST_CONTEXT_VERSION` (avoids pulling in the `Win32_System_SystemServices` feature for one constant).
    const CONTEXT_VERSION: u32 = 0;

    /// A power request handle and its request types. Unlike `SetThreadExecutionState` it belongs to no thread: taken on a blocking thread, dropped on any other.
    struct Request {
        handle: HANDLE,
        set: Vec<POWER_REQUEST_TYPE>,
    }

    // SAFETY: a power request is a kernel handle; Win32 lets any thread of the
    // process set, clear and close it, and `Request` is only ever dropped once.
    unsafe impl Send for Request {}
    // SAFETY: `Request` exposes no method; shared references do nothing.
    unsafe impl Sync for Request {}

    impl Drop for Request {
        fn drop(&mut self) {
            for kind in &self.set {
                // SAFETY: `handle` is a live power request this value owns.
                unsafe { PowerClearRequest(self.handle, *kind) };
            }
            // SAFETY: closed exactly once, here.
            unsafe { CloseHandle(self.handle) };
        }
    }

    pub(super) fn acquire(scope: AwakeScope) -> Result<KeepAwake, String> {
        let mut reason: Vec<u16> = REASON.encode_utf16().chain(Some(0)).collect();
        let context = REASON_CONTEXT {
            Version: CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 { SimpleReasonString: reason.as_mut_ptr() },
        };
        // SAFETY: `context` and the NUL-terminated string it points to outlive
        // the call; the system copies the reason into the request.
        let handle = unsafe { PowerCreateRequest(&context) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Err(format!("PowerCreateRequest: {}", std::io::Error::last_os_error()));
        }
        let mut request = Request { handle, set: Vec::with_capacity(2) };
        let kinds: &[POWER_REQUEST_TYPE] = match scope {
            AwakeScope::System => &[PowerRequestSystemRequired],
            AwakeScope::SystemAndDisplay => &[PowerRequestSystemRequired, PowerRequestDisplayRequired],
        };
        for &kind in kinds {
            // SAFETY: `handle` is the live request created above.
            if unsafe { PowerSetRequest(handle, kind) } == 0 {
                // `request` drops here: clears what was set, closes the handle.
                return Err(format!("PowerSetRequest: {}", std::io::Error::last_os_error()));
            }
            request.set.push(kind);
        }
        Ok(KeepAwake::new(request))
    }
}

#[cfg(unix)]
mod os {
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use super::{AwakeScope, KeepAwake};

    /// How long a fresh inhibitor gets to fail (no session bus, access denied) before it counts as holding.
    const SETTLE: Duration = Duration::from_millis(100);

    /// The inhibitor process; the request lasts while it runs and ends with GazeDeck if it dies: `caffeinate -w` watches our pid, Linux `cat` reads a pipe only this process writes.
    struct Inhibitor(Child);

    impl Drop for Inhibitor {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[cfg(target_os = "macos")]
    fn command(scope: AwakeScope) -> Command {
        let mut c = Command::new("caffeinate");
        c.arg(if scope == AwakeScope::SystemAndDisplay { "-di" } else { "-i" });
        c.arg("-w").arg(std::process::id().to_string());
        c.stdin(Stdio::null());
        c
    }

    #[cfg(not(target_os = "macos"))]
    fn command(scope: AwakeScope) -> Command {
        let mut c = Command::new("systemd-inhibit");
        c.arg(if scope == AwakeScope::SystemAndDisplay { "--what=sleep:idle" } else { "--what=sleep" });
        // No polkit prompt: a refusal must come back as a warning, not wait on an operator who cannot see a prompt.
        c.args(["--no-ask-password", "--who=GazeDeck", &format!("--why={}", super::REASON), "--mode=block", "cat"]);
        c.stdin(Stdio::piped());
        c
    }

    pub(super) fn acquire(scope: AwakeScope) -> Result<KeepAwake, String> {
        spawn(scope).map(KeepAwake::new)
    }

    fn spawn(scope: AwakeScope) -> Result<Inhibitor, String> {
        let mut command = command(scope);
        let program = command.get_program().to_string_lossy().into_owned();
        let mut child = command
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{program}: {e}"))?;
        let deadline = Instant::now() + SETTLE;
        while Instant::now() < deadline {
            match child.try_wait() {
                Ok(Some(status)) => return Err(format!("{program} exited at once ({status})")),
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(e) => return Err(format!("{program}: {e}")),
            }
        }
        Ok(Inhibitor(child))
    }

    /// Dropping the request ends the inhibitor process. Skips where the tool is missing.
    #[cfg(test)]
    #[test]
    fn dropping_the_request_ends_the_inhibitor() {
        for scope in [AwakeScope::System, AwakeScope::SystemAndDisplay] {
            let held = match spawn(scope) {
                Ok(held) => held,
                Err(e) => {
                    eprintln!("SKIPPED dropping_the_request_ends_the_inhibitor ({scope:?}): {e}");
                    continue;
                }
            };
            let pid = libc::pid_t::try_from(held.0.id()).expect("pid fits");
            drop(held);
            // SAFETY: signal 0 only asks whether `pid` exists; it was reaped by the drop.
            let alive = unsafe { libc::kill(pid, 0) } == 0;
            assert!(!alive, "the inhibitor {pid} outlived its request ({scope:?})");
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod os {
    use super::{AwakeScope, KeepAwake};

    pub(super) fn acquire(_: AwakeScope) -> Result<KeepAwake, String> {
        Err("not supported on this operating system".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real backend on the machine running the test; skips where the tool is missing (session tests cover the lifecycle with a fake).
    #[test]
    fn keep_awake_holds_an_os_request() {
        for scope in [AwakeScope::System, AwakeScope::SystemAndDisplay] {
            match os::acquire(scope) {
                Ok(held) => drop(held),
                Err(e) if cfg!(all(unix, not(target_os = "macos"))) => {
                    eprintln!("SKIPPED keep_awake_holds_an_os_request ({scope:?}): {e}");
                }
                Err(e) => panic!("the OS refused a {scope:?} keep-awake request: {e}"),
            }
        }
    }

    #[test]
    fn the_refusal_tells_the_operator_what_to_do() {
        let message = refused_message("access denied");
        assert!(message.contains("may sleep"), "{message}");
        assert!(message.contains("access denied"), "{message}");
        assert!(message.contains("never sleep"), "{message}");
    }
}
