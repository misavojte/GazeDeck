//! `StderrLogger`: the one sanctioned sink for the `log` facade (stderr, opt-in, WARN+), and the
//! panic hook beside it. Both hand formatted lines to the stderr queue and never write themselves.

use log::{LevelFilter, Metadata, Record};

use super::stderr_queue::{enqueue_stderr_line, flush_stderr, STDERR_FLUSH_WAIT};

/// Maximum level to print: `error`, `warn`, `info`, `debug`, `trace`, `off`. Unrecognised keeps the
/// default.
pub const LOG_LEVEL_ENV: &str = "GAZEDECK_LOG";

/// WARN, not INFO: INFO lines are startup banners, and burying warnings among them trains the
/// reader to skip both.
const DEFAULT_LEVEL: LevelFilter = LevelFilter::Warn;

struct StderrLogger;

impl log::Log for StderrLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= log::max_level()
    }

    /// Formats only a record passing the filter, then `try_send`: runs on the RTP socket reader
    /// (`note_stray`, the relock) and must not wait on stderr.
    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        #[cfg(test)]
        if CAPTURE.with_borrow_mut(|c| c.as_mut().map(|v| v.push((record.level(), record.args().to_string())))).is_some() {
            return;
        }
        enqueue_stderr_line(format!("[{:<5} {}] {}", record.level(), record.target(), record.args()));
    }

    fn flush(&self) {
        flush_stderr(STDERR_FLUSH_WAIT);
    }
}

static LOGGER: StderrLogger = StderrLogger;

#[cfg(test)]
thread_local! {
    /// Thread-local: lib tests run in parallel, and each asserts only its own thread's records.
    static CAPTURE: std::cell::RefCell<Option<Vec<(log::Level, String)>>> = const { std::cell::RefCell::new(None) };
}

/// Runs `f`, returning every record the facade (channel 3) received on this thread meanwhile,
/// instead of enqueuing them. The level raise is process-global: other threads' WARN reach stderr
/// meanwhile (test binary only).
#[cfg(test)]
pub(crate) fn capture_log<R>(f: impl FnOnce() -> R) -> (R, Vec<(log::Level, String)>) {
    init_stderr_logger();
    // `GAZEDECK_LOG=off` in the test environment must not hide the records under test.
    if log::max_level() < LevelFilter::Warn {
        log::set_max_level(LevelFilter::Warn);
    }
    CAPTURE.set(Some(Vec::new()));
    let out = f();
    (out, CAPTURE.take().unwrap_or_default())
}

/// Install the stderr sink and panic hook. Idempotent (a second call, or a host that installed its
/// own logger first, is a no-op). Libraries must never install a logger implicitly (an embedding
/// caller of `gazedeck-core` owns that), hence a function, not a constructor side effect.
pub fn init_stderr_logger() {
    // `Once`, not bare `set_logger`: a concurrent caller must return only after the level is set,
    // else its later `set_max_level` could undo `capture_log`'s raise.
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let level = std::env::var(LOG_LEVEL_ENV)
            .ok()
            .and_then(|v| v.parse::<LevelFilter>().ok())
            .unwrap_or(DEFAULT_LEVEL);
        if log::set_logger(&LOGGER).is_ok() {
            log::set_max_level(level);
            // Not under `cargo test` of this crate: libtest captures a test's panic message only
            // from the default hook, and a failure without its message costs more than the stall
            // this prevents.
            if cfg!(not(test)) {
                std::panic::set_hook(Box::new(queued_panic_hook));
            }
        }
    });
}

/// The panic message through the queue, not the default hook's locked write: a panic caught at one
/// of the three catch sites is meant to be survived, but the default hook would take std's stderr
/// lock, which the queue's writer holds while an unread pipe blocks it, and the driver would never
/// reconnect. A panic on the main thread ends the process, so that one waits, bounded, for its
/// line.
fn queued_panic_hook(info: &std::panic::PanicHookInfo<'_>) {
    let thread = std::thread::current();
    let name = thread.name().unwrap_or("<unnamed>");
    let payload = info
        .payload()
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
        .unwrap_or("Box<dyn Any>");
    let at = info.location().map(|l| format!(" at {}:{}:{}", l.file(), l.line(), l.column())).unwrap_or_default();
    let mut line = format!("thread '{name}' panicked{at}:\n{payload}");
    let trace = std::backtrace::Backtrace::capture();
    if trace.status() == std::backtrace::BacktraceStatus::Captured {
        line.push_str(&format!("\nstack backtrace:\n{trace}"));
    }
    enqueue_stderr_line(line);
    if name == "main" {
        flush_stderr(STDERR_FLUSH_WAIT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use log::Level;

    /// Installing twice must not panic (tests, harnesses and the app may all call it in one
    /// process).
    #[test]
    fn init_is_idempotent() {
        init_stderr_logger();
        init_stderr_logger();
    }

    /// An unparseable value keeps the default: a typo must not look like "no warnings occurred".
    #[test]
    fn an_unparseable_level_keeps_the_default() {
        assert_eq!("nonsense".parse::<LevelFilter>().ok(), None);
        assert_eq!(DEFAULT_LEVEL, LevelFilter::Warn);
    }

    #[test]
    fn default_level_admits_warnings_and_excludes_info() {
        assert!(Level::Warn <= DEFAULT_LEVEL);
        assert!(Level::Info > DEFAULT_LEVEL);
    }

    #[test]
    fn stderr_logger_enqueues() {
        init_stderr_logger();
        const N: u64 = 25;
        let before = crate::logging::stderr_stats().offered;
        for i in 0..N {
            log::warn!("stderr_logger_enqueues {i}");
        }
        let after = crate::logging::stderr_stats().offered;
        assert!(after - before >= N, "{N} warnings raised offered by {}", after - before);
    }
}
