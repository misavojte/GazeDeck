//! `Orchestrator`: the one lock, never held across an await: device registry, study session in progress, active profile.

use std::sync::atomic::Ordering;

use crate::config::StudyProfile;
use crate::config::settings::AppSettings;
use crate::broadcast::Broadcast;
use crate::devices::DeviceRegistry;
use crate::session::Session;
use crate::status::{BroadcasterStatus, DeviceStatus, DeviceValidations, DeviceWriteFailures, RecordingStatus, SystemStatus, ValidationState};

// `DeviceLiveState` lives in `gazedeck-core` so the headless pipeline can write to it. `GazeBinOut`/`PoseBinOut` are `device:window`'s wire types: the Tauri shell's `event_sink` serializes them from a borrowed struct, bypassing `AppEvent::payload()`'s intermediate `serde_json::Value`.
pub use gazedeck_core::live::{DeviceLiveState, GazeBinOut, PoseBinOut, ProbeStatusOut, SurfacePoseCounts};

pub struct Orchestrator {
    /// The profile in effect for any session about to be started; `None` when none exists (session start refuses). Every persisted profile is locked.
    pub active_profile: Option<StudyProfile>,
    pub devices: DeviceRegistry,
    pub session: Session,
    /// The WebSocket broadcaster, bound to the active profile, not a recording: see `broadcast.rs`.
    pub broadcast: Broadcast,
    /// This process's copy of `settings.json`. Every change goes through [`Orchestrator::update_settings`], which merges into the file on disk.
    pub settings: AppSettings,
    /// Why `settings` are defaults standing in for a file that exists but could not be read or parsed. While set, the saved fixation thresholds are unknown and [`Orchestrator::analysis_config`] refuses.
    settings_problem: Option<String>,
    /// Why no profile opened at launch though one was chosen. Cleared by any choice of profile.
    pub(crate) profile_problem: Option<String>,
    /// Where this process keeps `profiles/` and `settings.json`: the app data dir, or a temp dir in a test.
    config_dir: std::path::PathBuf,
    /// Log folder while `settings.json` names none: Documents in production, under the temp root in a test.
    default_log_folder: std::path::PathBuf,
    pub(crate) labels: crate::devices::DeviceLabels,
    /// Recordings being exported for gazeMapper now (canonical paths): a second export would write the same files at once.
    pub exports_in_flight: std::collections::HashSet<std::path::PathBuf>,
}

impl Orchestrator {
    /// Loads profiles and settings from `config_dir` and opens the profile chosen last ([`pick_active_profile`]). Recordings go to `default_log_folder` until `settings.json` names another.
    pub(crate) fn at(config_dir: std::path::PathBuf, default_log_folder: std::path::PathBuf) -> Self {
        if let Err(e) = crate::config::settings::move_retired_fixations(
            &config_dir.join("settings.json"),
            &crate::config::settings::profiles_dir(&config_dir),
            &default_log_folder,
        ) {
            log("warn", format!("{e}: older fixation thresholds not moved into the profiles"));
        }
        // A broken settings file still opens (the GUI repairs it, recordings do not depend on it).
        let (settings, settings_problem) =
            match crate::config::settings::read_settings_at(&config_dir.join("settings.json"), &default_log_folder) {
                Ok(settings) => (settings, None),
                Err(e) => {
                    let problem = e.to_string();
                    log("warn", format!("{problem}: running on default settings"));
                    (AppSettings::new(default_log_folder.clone()), Some(problem))
                }
            };
        // Only the default: a named folder that is missing is an unplugged drive, and its warning must stay.
        if settings.log_folder == default_log_folder {
            let sessions = settings.sessions_dir();
            if let Err(e) = std::fs::create_dir_all(&sessions) {
                log("warn", format!("{}: {e}: the recordings folder was not created", sessions.display()));
            }
        }
        let mut orch = Self {
            active_profile: None,
            devices: DeviceRegistry::new(),
            session: Session::new(),
            broadcast: Broadcast::new(),
            settings,
            settings_problem,
            profile_problem: None,
            labels: crate::devices::DeviceLabels::at(&config_dir),
            config_dir,
            default_log_folder,
            exports_in_flight: std::collections::HashSet::new(),
        };
        orch.open_launch_profile();
        orch
    }

    /// Opens the launch profile, or none and says why. A remembered profile whose file is there but does not load, and an unreadable `settings.json` while profiles exist, open nothing: the newest would be another study's tags and surfaces, unannounced. A remembered file that is gone opens the newest.
    fn open_launch_profile(&mut self) {
        let store = crate::profile_store_at(&self.config_dir);
        // One snapshot: the refusal and the pick see the same profiles.
        let listed = store.list();
        let remembered = self.settings.active_profile_id.clone();
        let problem = if let Some(settings) = &self.settings_problem {
            let any = !listed.is_empty();
            any.then(|| format!("{settings}; the remembered study profile is unknown, so none is open: choose a profile"))
        } else if let Some(id) = &remembered {
            store.open(id).err().map(|e| format!("{e}; no study profile is open: repair the file or choose a profile"))
        } else {
            None
        };
        if let Some(problem) = problem {
            log("warn", problem.clone());
            self.profile_problem = Some(problem);
            return;
        }
        self.active_profile = pick_active_profile(listed, remembered.as_deref());
    }

    /// `settings.json` and the log folder standing in while it names none: a fresh read outside the lock.
    pub(crate) fn settings_source(&self) -> (std::path::PathBuf, std::path::PathBuf) {
        (self.config_dir.join("settings.json"), self.default_log_folder.clone())
    }

    pub(crate) fn config_dir(&self) -> &std::path::Path {
        &self.config_dir
    }

    /// Changes one setting, merged into `settings.json` as it is on disk now (another process may have written other fields); this copy becomes what was written. Callers hold the orchestrator lock, which serialises updates in-process. Rule: profile and settings reads run outside the lock; writes stay under it, each paired with the session check or profile choice a session start must not interleave with.
    ///
    /// # Errors
    ///
    /// When `settings.json` does not parse (left untouched) or the write fails; this copy is then unchanged.
    pub(crate) fn update_settings(
        &mut self,
        change: impl FnOnce(&mut AppSettings),
    ) -> Result<(), String> {
        let path = self.config_dir.join("settings.json");
        self.settings = crate::config::settings::update_settings_at(&path, &self.default_log_folder, change)?;
        // The file parsed and this copy is what was written: known again.
        self.settings_problem = None;
        Ok(())
    }

    /// Disk-free constructor for unit tests: a test must never touch the operator's config dir.
    #[cfg(test)]
    pub(crate) fn for_tests() -> Self {
        let config_dir = std::env::temp_dir().join(format!("gazedeck-test-config-{}", uuid::Uuid::new_v4()));
        Self {
            active_profile: None,
            profile_problem: None,
            devices: DeviceRegistry::new(),
            session: Session::new(),
            broadcast: Broadcast::new(),
            settings: AppSettings::new(test_log_folder(&config_dir)),
            settings_problem: None,
            default_log_folder: test_log_folder(&config_dir),
            // Never created unless a test writes a profile, a setting or a label.
            config_dir: config_dir.clone(),
            labels: crate::devices::DeviceLabels::at(&config_dir),
            exports_in_flight: std::collections::HashSet::new(),
        }
    }

    /// `true` from the moment a start is in flight until the session ends (published as `SystemStatus::session_locked`): a start reads profile and settings under its own lock, so none may change under it.
    pub fn is_session_active(&self) -> bool {
        self.session.starting.is_some() || self.session.evidence.is_some() || !self.devices.active.is_empty()
    }

    /// Session-lock guard for the log folder setter: the error names what the caller tried to change.
    pub fn require_unlocked(&self, what: &str) -> Result<(), String> {
        if self.is_session_active() {
            Err(format!(
                "{what} is locked while a session is active. \
                 Stop the session (deactivate devices and end recording) before editing."
            ))
        } else {
            Ok(())
        }
    }

    pub fn broadcaster_status(&self) -> BroadcasterStatus {
        // With no handle, name the port the active profile asks for, so a failed bind's tile says which is taken.
        let (want_host, want_port) = self.active_profile.as_ref().map_or_else(
            || {
                let d = StudyProfile::default();
                (d.bcast_host, d.bcast_port)
            },
            |p| (p.bcast_host.clone(), p.bcast_port),
        );
        match &self.broadcast.handle {
            None => BroadcasterStatus {
                running: false,
                host: want_host,
                port: want_port,
                error: self.broadcast.bind_error.clone(),
                throughput: 0,
                client_count: 0,
                echo_count: 0,
                last_pong_rtt_ms: None,
                inbound_without_session: 0,
                echoing_clients: 0,
                consumer_lagged: 0,
                c_rt_ms_last: None,
                c_rt_ms_mean: None,
                c_rt_ms_max: None,
            },
            Some(b) => {
                let rtt_us = b.last_pong_rtt_us.load(Ordering::Relaxed);
                #[allow(clippy::cast_precision_loss)]
                let us_to_ms = |us: u64| (us > 0).then(|| us as f64 / 1000.0);
                BroadcasterStatus {
                    running: true,
                    error: None,
                    host: b.host.clone(),
                    port: b.port,
                    throughput: b.throughput.load(Ordering::Relaxed),
                    client_count: b.client_count.load(Ordering::Relaxed),
                    echo_count: b.echo_count.load(Ordering::Relaxed),
                    last_pong_rtt_ms: us_to_ms(rtt_us),
                    inbound_without_session: b.inbound_without_session.load(Ordering::Relaxed),
                    echoing_clients: b.echoing_clients.load(Ordering::Relaxed),
                    consumer_lagged: b.consumer_lagged.load(Ordering::Relaxed),
                    c_rt_ms_last: us_to_ms(b.c_rt_last_us.load(Ordering::Relaxed)),
                    c_rt_ms_mean: us_to_ms(b.c_rt_mean_us.load(Ordering::Relaxed)),
                    c_rt_ms_max: us_to_ms(b.c_rt_max_us.load(Ordering::Relaxed)),
                }
            }
        }
    }

    /// One entry per active device by id, with its counts in the open recording (zero when none scored). A device that dropped its link keeps its counts.
    fn validation_counts(&self) -> Vec<DeviceValidations> {
        let validates = self.validates();
        let mut ids: Vec<u32> = self.devices.active.keys().copied().collect();
        ids.sort_unstable();
        ids.into_iter()
            .map(|device_id| {
                let c = self.session.validation_counts.get(&device_id).copied().unwrap_or_default();
                let in_flight = self.session.validation.get(&device_id);
                let state = if !validates {
                    ValidationState::Unavailable
                } else if in_flight.is_some() {
                    ValidationState::InProgress
                } else if c.completed > 0 {
                    ValidationState::Done
                } else {
                    ValidationState::None
                };
                let episode_id = in_flight.map(|a| a.episode_id.clone());
                DeviceValidations { device_id, completed: c.completed, usable: c.usable, state, episode_id }
            })
            .collect()
    }

    /// The active profile opens a recording at Start; no profile reads true (`open_recording` refuses with its own sentence).
    pub fn records(&self) -> bool {
        self.active_profile.as_ref().is_none_or(|p| p.record_evidence)
    }

    /// The active profile records, has validation on and a surface with targets.
    pub fn validates(&self) -> bool {
        self.active_profile
            .as_ref()
            .is_some_and(|p| p.record_evidence && p.validation_enabled && p.surfaces.validation_surface().is_some())
    }

    pub fn evidence_status(&self) -> RecordingStatus {
        match &self.session.evidence {
            None => RecordingStatus {
                active: false,
                session_id: None,
                label: None,
                pose_rows: 0,
                gaze_rows: 0,
                write_failures: 0,
                device_write_failures: Vec::new(),
                session_dir: None,
                validations: Vec::new(),
                elapsed_s: 0.0,
                marks: 0,
                last_closed: self.session.last_closed.clone(),
            },
            Some(ev) => {
                let (pose_rows, gaze_rows) = ev.total_row_counts();
                RecordingStatus {
                    active: true,
                    session_id: Some(ev.session_id.clone()),
                    label: ev.label.clone(),
                    pose_rows,
                    gaze_rows,
                    write_failures: ev.write_failures(),
                    device_write_failures: ev
                        .device_write_failures()
                        .map(|(device_id, write_failures)| DeviceWriteFailures { device_id, write_failures })
                        .collect(),
                    session_dir: Some(ev.session_dir.display().to_string()),
                    validations: self.validation_counts(),
                    elapsed_s: ev.age().as_secs_f64(),
                    marks: self.session.marks,
                    last_closed: self.session.last_closed.clone(),
                }
            },
        }
    }

    pub fn system_status(&self) -> SystemStatus {
        // `active` (here and in `active_device_ids`) means activated and not deactivated, not that the driver finished connecting: RTSP setup takes seconds and `start_recording` can register a device still in DESCRIBE.
        let devices = self.devices.discovered.values().map(|bp| self.device_status(bp)).collect();

        let remembered = crate::devices::discovery::unheld_remembered(self)
            .into_iter()
            .filter_map(|e| {
                let outcome = self.devices.remembered_outcomes.get(&format!("{}:{}", e.address, e.port))?;
                let refused = match outcome {
                    crate::devices::registry::RememberedOutcome::Refused(why) => Some(why.clone()),
                    crate::devices::registry::RememberedOutcome::Unanswered => None,
                };
                Some(crate::status::RememberedAddress { device_type: e.device_type, address: e.address, port: e.port, refused })
            })
            .collect();

        SystemStatus {
            devices,
            remembered,
            active_device_ids: self.devices.active.keys().copied().collect(),
            broadcaster: self.broadcaster_status(),
            evidence: self.evidence_status(),
            records: self.records(),
            validates: self.validates(),
            session_locked: self.is_session_active(),
        }
    }

    /// What a start on `ids` is decided on: their status rows as `system_status` lists them (an id not listed has none), the active profile, the broadcaster. Under the caller's lock: no I/O.
    pub fn start_facts(
        &self,
        ids: &[u32],
        label: &str,
        recorded_labels: Vec<String>,
        other_format: Vec<String>,
        free_disk: Option<crate::start_check::FreeDisk>,
    ) -> crate::start_check::StartFacts {
        crate::start_check::StartFacts {
            profile: self.active_profile.clone(),
            devices: ids.iter().filter_map(|id| self.devices.discovered.get(id)).map(|bp| self.device_status(bp)).collect(),
            broadcaster: self.broadcaster_status(),
            records: self.records(),
            validates: self.validates(),
            label: label.to_owned(),
            recorded_labels,
            other_format,
            free_disk,
        }
    }

    fn device_status(&self, bp: &gazedeck_core::device::DeviceBlueprint) -> DeviceStatus {
        let active = self.devices.active.contains_key(&bp.device_id_numeric);
        // An active device is not pinged; its link state lives in `DeviceLiveState.link`, so report it reachable rather than show a stale pre-activation verdict.
        let (reachable, unreachable_for_s) = if active {
            (true, None)
        } else {
            self.devices.reachability_view(bp.device_id_numeric)
        };
        DeviceStatus {
            device_id: bp.device_id_numeric,
            name: bp.name.clone(),
            label: bp.label.clone(),
            hardware_id: bp.device_id_hardware.clone(),
            address: bp.address.clone(),
            port: bp.port,
            active,
            device_type: bp.device_type,
            reachable,
            unreachable_for_s,
            manual: self.devices.is_manual(bp.device_id_numeric),
            calibration_source: bp.calibration.source,
            calibration_miss: bp.calibration_miss.clone(),
            battery: self.devices.battery_view(bp.device_id_numeric),
        }
    }

}

/// Plain logger for orchestration events: a free function so no caller (the mDNS log callback included) takes the orchestrator mutex just to print.
///
/// stderr, not stdout: `gazedeck record` writes one JSON object per line to stdout for a study controller to parse.
/// Through core's stderr queue (`logging::enqueue_stderr_line`), not a direct write: this runs on stage tasks, and a locked write into a full unread pipe would stall them. A full queue drops the line and the next one says how many.
/// Not the `log` facade: it drains at WARN+ by default and would silence these unless `GAZEDECK_LOG` is set.
///
/// Never panics (`eprintln!` does on a closed stderr): this runs on the start's panic handler and rollback, where a second panic would escape the catch.
pub fn log(level: &str, message: impl Into<String>) {
    let line = format!("[{}] {}", level.to_uppercase(), message.into());
    #[cfg(test)]
    log_tap::note(&line);
    gazedeck_core::logging::enqueue_stderr_line(line);
}

/// The log folder of a launch on a config dir other than the production one (`GazeDeck::at`, every test constructor): under that dir, never Documents. Launch creates `<this>/sessions`: tests asserting nothing written snapshot after launch.
pub(crate) fn test_log_folder(config_dir: &std::path::Path) -> std::path::PathBuf {
    config_dir.join("logs")
}

/// The config dir a production client opens: the platform app data dir.
pub(crate) fn production_config_dir() -> std::path::PathBuf {
    crate::config::settings::app_data_dir()
}

/// The profile a launch opens: the one chosen last when still among `profiles` (a deleted or unreadable file is not), else the first of `profiles` (newest first). Never simply the newest: a pilot profile made yesterday would become every day's default.
pub(crate) fn pick_active_profile(
    profiles: Vec<StudyProfile>,
    remembered: Option<&str>,
) -> Option<StudyProfile> {
    let at = remembered
        .and_then(|id| profiles.iter().position(|p| p.id == id))
        .unwrap_or(0);
    profiles.into_iter().nth(at)
}

/// What [`log`] queued from the calling thread, with the process queue's `offered` count just after, so a test can tell its lines from parallel tests sharing the queue.
#[cfg(test)]
pub(crate) mod log_tap {
    use std::cell::RefCell;

    thread_local! {
        static LINES: RefCell<Option<Vec<(String, u64)>>> = const { RefCell::new(None) };
    }

    pub(crate) fn start() {
        LINES.with(|l| *l.borrow_mut() = Some(Vec::new()));
    }

    /// The lines since [`start`], each with `offered` counted before it was queued.
    pub(crate) fn take() -> Vec<(String, u64)> {
        LINES.with(|l| l.borrow_mut().take().unwrap_or_default())
    }

    pub(super) fn note(line: &str) {
        LINES.with(|l| {
            if let Some(lines) = l.borrow_mut().as_mut() {
                lines.push((line.to_string(), gazedeck_core::logging::stderr_stats().offered));
            }
        });
    }
}

#[path = "orchestrator_tests.rs"]
#[cfg(test)]
mod tests;
