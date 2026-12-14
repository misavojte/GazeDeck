//! Application layer: every session decision (discover, activate, record, segments, validation, re-analyse), no UI.
//! GUI and CLI are equal clients; a scripted rig or CI re-analysis needs no GUI command.
//! No daemon and no control protocol: the CLI takes mid-session commands on stdin.

// `offline/test_recording.rs` and `offline/dto_samples/catalogue.rs` are also compiled into the CLI's tests and `tests/cli_stderr.rs` (`#[path]`): one spelling of this crate's paths for all three.
extern crate self as gazedeck_app;

mod blocking;
pub mod broadcast;
pub mod config;
pub mod devices;
pub mod event;
pub mod offline;
pub mod orchestrator;
pub mod profile_check;
mod profile_transfer;
pub mod session;
pub mod start_check;
pub mod status;
pub mod study_profile;

pub use event::{null_sink, AppEvent, EventSink};
pub use crate::broadcast::Broadcast;
pub use crate::session::ClosedRecording;
pub use crate::devices::{ActivationOutcome, ActiveValidation, Device};
pub use crate::orchestrator::{DeviceLiveState, GazeBinOut, Orchestrator, PoseBinOut};
pub use crate::status::{BatteryStatus, RememberedAddress, BroadcasterStatus, DeviceStatus, DeviceValidations, DeviceWriteFailures, LastClosed, RecordingStatus, SystemStatus, ValidationState};
pub use gazedeck_core::device::DeviceType;

use std::sync::Arc;

/// The application, one per process.
///
/// # Locking
///
/// Never hold the orchestrator lock across an `.await`: validate and snapshot under it, do I/O outside, commit under it again.
///
/// # Concurrency
///
/// `DeviceRegistry::claim_activation` is the sole authority on whether an activation may proceed.
pub struct GazeDeck {
    /// Shared so per-activation tasks (battery poll) can reach it.
    orchestrator: Arc<parking_lot::Mutex<Orchestrator>>,
    events: EventSink,
    awake: session::Awake,
    scoring: session::ScoringInFlight,
    calibrations: devices::CalibrationCache,
    auto_analysis: Arc<offline::AutoAnalysis>,
    /// The orchestrator's, copied once: profile and settings reads need no lock.
    config_dir: std::path::PathBuf,
}

impl GazeDeck {
    /// Loads profiles and settings from the app data dir. Tests use `GazeDeck::for_tests`.
    #[must_use]
    pub fn new(events: EventSink) -> Self {
        Self::assemble(
            Orchestrator::at(
                orchestrator::production_config_dir(),
                crate::config::settings::default_log_folder(),
            ),
            events,
        )
    }

    /// [`GazeDeck::new`] on another config dir, for tests outside the library (the CLI's).
    /// Without a `log_folder` setting, recordings go to `config_dir/logs`.
    #[must_use]
    pub fn at(config_dir: std::path::PathBuf, events: EventSink) -> Self {
        let logs = orchestrator::test_log_folder(&config_dir);
        Self::assemble(Orchestrator::at(config_dir, logs), events)
    }

    /// Calibrations live under the orchestrator's config dir, so a test never touches the operator's.
    fn assemble(orchestrator: Orchestrator, events: EventSink) -> Self {
        let config_dir = orchestrator.config_dir().to_path_buf();
        let calibrations = devices::CalibrationCache::at(config_dir.join("calibrations"));
        Self {
            config_dir,
            orchestrator: Arc::new(parking_lot::Mutex::new(orchestrator)),
            events,
            awake: session::Awake::os(session::AwakeScope::System),
            scoring: session::ScoringInFlight::default(),
            calibrations,
            auto_analysis: Arc::default(),
        }
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_calibrations(mut self, cache: devices::CalibrationCache) -> Self {
        self.calibrations = cache;
        self
    }

    pub(crate) fn calibrations(&self) -> &devices::CalibrationCache {
        &self.calibrations
    }

    /// Also keeps the display on, for a client whose operator watches the live view.
    #[must_use]
    pub fn with_display_awake(mut self) -> Self {
        self.awake.scope = session::AwakeScope::SystemAndDisplay;
        self
    }

    /// Not `pub`: clients get methods, not the orchestrator.
    pub(crate) fn orchestrator(&self) -> parking_lot::MutexGuard<'_, Orchestrator> {
        self.orchestrator.lock()
    }

    pub(crate) fn config_dir(&self) -> &std::path::Path {
        &self.config_dir
    }

    /// Profiles are read without the orchestrator lock; a write takes it (see `Orchestrator::update_settings`).
    pub(crate) fn profile_store(&self) -> crate::config::study_profile::ProfileStore {
        profile_store_at(&self.config_dir)
    }

    /// Never fails: a gone client is not actionable.
    pub(crate) fn emit(&self, event: AppEvent) {
        (self.events)(event);
    }

    pub(crate) fn sink(&self) -> EventSink {
        self.events.clone()
    }

    /// Channel 2 for a device not yet activated (probe path): the refusal reason is the operator's only explanation.
    /// Writes to the stderr queue (never blocking) and the event sink.
    pub(crate) fn device_log(&self) -> gazedeck_core::logging::DeviceLogFn {
        let events = self.events.clone();
        Arc::new(move |device_id, level, message, topic| {
            orchestrator::log(level, message);
            events(AppEvent::device_log(device_id, level, message, topic))
        })
    }

    /// [`Self::device_log`] with topic General, for app-layer lines: stderr queue + event sink.
    pub(crate) fn general_log(&self, device_id: u32, level: &str, message: &str) {
        orchestrator::log(level, message);
        self.emit(AppEvent::general(device_id, level, message));
    }

    /// Channel 2 for a consumer leaving an open recording (core decides when): a session-wide event, never blocking.
    pub(crate) fn consumer_left(&self) -> gazedeck_core::egress::broadcaster::ConsumerLeftFn {
        let events = self.events.clone();
        Arc::new(move |peer, remaining, close_code| {
            events(AppEvent::ConsumerLeft {
                peer: peer.to_string(),
                remaining: u32::try_from(remaining).unwrap_or(u32::MAX),
                close_code,
            })
        })
    }

    /// [`GazeDeck::end_session`], then waits (at most `SHUTDOWN_TEARDOWN_WAIT`) for every device so each RTSP TEARDOWN goes out before `process::exit` (runs no drop), then drops the broadcaster.
    /// Every client calls this on exit. Idempotent.
    ///
    /// # Errors
    ///
    /// When closing the recording fails; devices and broadcaster stop either way. Logged here before the flush so an exiting client does not lose it.
    /// Last, the stderr queue is flushed (at most `STDERR_FLUSH_WAIT`) on the blocking pool.
    pub async fn shutdown(&self) -> Result<Option<ClosedRecording>, String> {
        let ended = self.end_session().await;
        self.await_device_teardown().await;
        self.stop_broadcaster();
        if let Err(e) = &ended {
            orchestrator::log("WARN", format!("stopping the recording: {e}"));
        }
        let flushed = blocking::run("flushing stderr", || {
            gazedeck_core::logging::flush_stderr(gazedeck_core::logging::STDERR_FLUSH_WAIT)
        });
        let _ = flushed.await;
        ended
    }

    /// What a client asks before closing: `Some` (naming label and folder) exactly while a recording is published, since closing stops and saves it; `None` idle, stream-only or while a start is in flight (nothing recorded yet).
    #[must_use]
    pub fn close_prompt(&self) -> Option<String> {
        let orch = self.orchestrator();
        let ev = orch.session.evidence.as_ref()?;
        let name = ev.label.as_deref().map_or_else(|| "The recording".to_owned(), |l| format!("Recording {l}"));
        Some(format!(
            "{name} is still running. Closing GazeDeck stops it and saves it to {}.",
            ev.session_dir.display()
        ))
    }

    /// Closes the recording first (its last rows are participant data, closing journal rows are stamped while streams run), then stops every registry device, including ones still connecting.
    /// Broadcaster stays up. Cancels an in-flight start; releases keep-awake last. Idempotent.
    ///
    /// Returns the closed recording, `None` when none was open (a start cancelled before publishing leaves no folder).
    ///
    /// # Errors
    ///
    /// When closing the recording fails; devices are stopped either way.
    pub async fn end_session(&self) -> Result<Option<ClosedRecording>, String> {
        self.cancel_start();
        let stopped = self.stop_recording().await;
        for id in self.active_device_ids() {
            self.deactivate_device(id);
        }
        // Last: a sleep before the footer is written would cut the recording short.
        let keep_awake = self.orchestrator().session.keep_awake.take();
        drop(keep_awake);
        // Footer written, devices gone: the closed recording's profile catches up on its reports.
        if matches!(stopped, Ok(Some(_))) {
            self.open_analysis();
        }
        stopped
    }

    #[cfg(test)]
    pub(crate) fn for_tests() -> Self {
        Self::for_tests_with(Orchestrator::for_tests(), null_sink())
    }

    /// [`GazeDeck::new`] defaults with a keep-awake backend that touches no power setting.
    #[cfg(test)]
    pub(crate) fn for_tests_with(orchestrator: Orchestrator, events: EventSink) -> Self {
        let mut gazedeck = Self::assemble(orchestrator, events);
        gazedeck.awake.backend = session::Awake::inert_backend();
        gazedeck
    }

    /// A launch on a test's own config dir, for tests of what persists between launches.
    #[cfg(test)]
    pub(crate) fn for_tests_at(config_dir: std::path::PathBuf) -> Self {
        let logs = orchestrator::test_log_folder(&config_dir);
        Self::for_tests_with(Orchestrator::at(config_dir, logs), null_sink())
    }
}

/// The one place the profiles folder is derived from the config dir.
pub(crate) fn profile_store_at(config_dir: &std::path::Path) -> crate::config::study_profile::ProfileStore {
    crate::config::study_profile::ProfileStore::at(crate::config::settings::profiles_dir(config_dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    pub(crate) fn recording_sink() -> (EventSink, Arc<Mutex<Vec<AppEvent>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink_seen = seen.clone();
        let sink: EventSink = Arc::new(move |ev| sink_seen.lock().unwrap().push(ev));
        (sink, seen)
    }

    /// Stderr logging goes through core's queue, never a locked write an unread pipe blocks.
    #[test]
    fn every_stderr_sink_goes_through_the_queue() {
        const N: u64 = 20;
        let offered = || gazedeck_core::logging::stderr_stats().offered;
        let before = offered();
        for i in 0..N {
            orchestrator::log("WARN", format!("every_stderr_sink orchestrator {i}"));
        }
        let mid = offered();
        assert!(mid - before >= N, "{N} orchestrator::log calls offered {}", mid - before);
        let gazedeck = GazeDeck::for_tests_at(std::env::temp_dir().join(format!("gazedeck-sinks-{}", uuid::Uuid::new_v4())));
        let device_log = gazedeck.device_log();
        for i in 0..N {
            device_log(3, "WARN", &format!("every_stderr_sink device_log {i}"), gazedeck_core::logging::LogTopic::General);
        }
        let end = offered();
        assert!(end - mid >= N, "{N} DeviceLogFn calls offered {}", end - mid);
    }

    /// The driver-facing log callback reaches the client (probe path).
    #[test]
    fn a_drivers_log_callback_reaches_the_clients_event_stream() {
        let (sink, seen) = recording_sink();
        let gazedeck = GazeDeck::for_tests_with(Orchestrator::for_tests(), sink);
        (gazedeck.device_log())(4, "ERROR", "video failed: no H.264 decoder (404); not retrying (fatal)", gazedeck_core::logging::LogTopic::Link);

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        let AppEvent::DeviceLog { device_id, level, message, topic } = &seen[0] else {
            panic!("a device log must arrive as a device log");
        };
        assert_eq!((*device_id, level.as_str(), *topic), (4, "ERROR", gazedeck_core::logging::LogTopic::Link));
        assert!(message.contains("404"));
    }

    /// App-layer operator warnings reach the client as General and stderr as a queued line.
    #[test]
    fn general_log_reaches_the_event_stream_and_stderr_as_general() {
        let (sink, seen) = recording_sink();
        let gazedeck = GazeDeck::for_tests_with(Orchestrator::for_tests(), sink);
        crate::orchestrator::log_tap::start();
        gazedeck.general_log(4, "WARN", "general_log test line");
        let lines = crate::orchestrator::log_tap::take();
        assert_eq!(lines.iter().map(|l| l.0.as_str()).collect::<Vec<_>>(), ["[WARN] general_log test line"], "one stderr queue line");

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        let AppEvent::DeviceLog { device_id, level, message, topic } = &seen[0] else {
            panic!("general_log must arrive as a device log");
        };
        assert_eq!((*device_id, level.as_str(), message.as_str(), *topic), (4, "WARN", "general_log test line", gazedeck_core::logging::LogTopic::General));
    }

    /// No test constructor resolves recordings into the operator's Documents.
    #[test]
    fn test_constructors_never_record_into_documents() {
        let documents = crate::config::settings::default_log_folder();
        let root = std::env::temp_dir().join(format!("gazedeck-no-documents-{}", uuid::Uuid::new_v4()));
        let built = [
            GazeDeck::for_tests(),
            GazeDeck::for_tests_at(root.join("a")),
            GazeDeck::at(root.join("b"), null_sink()),
        ];
        for gazedeck in &built {
            let mut orch = gazedeck.orchestrator();
            let config = orch.config_dir().to_path_buf();
            orch.update_settings(|s| s.active_profile_id = Some("x".into())).unwrap();
            let sessions = orch.settings.sessions_dir();
            assert!(sessions.starts_with(&config), "{} is outside {}", sessions.display(), config.display());
            assert!(!sessions.starts_with(&documents), "{} is in Documents", sessions.display());
            let _ = std::fs::remove_dir_all(&config);
        }
        let _ = std::fs::remove_dir_all(root);
    }
}
