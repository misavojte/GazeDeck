//! The stdout contract of the `gazedeck` CLI: one JSON object per line, and the version a
//! controller checks before parsing anything else.
//!
//! Every line is a JSON object whose first key says what it is; `{"event": <name>, "data": ...}`
//! carries an `AppEvent` (`gazedeck_app::event`). Every line and command answer is built here, by
//! a `*_line`, `*_answer` or `*_row` function; nothing else in the binary writes a JSON object.
//! `contract.rs` samples each builder into `app/protocol/contract.ts`; a shape change fails its test
//! until blessed, and the bless bumps `PROTOCOL_VERSION`.

use serde::Serialize;
use serde_json::{json, Value};

/// `app/protocol/VERSION`, `<major>.<minor>`, which the contract test's bless bumps when `contract.ts`
/// changes shape (`contract.rs`).
pub const PROTOCOL_VERSION: &str = version_text(include_str!("../../../protocol/VERSION"));

/// `s` up to its first line break, at compile time.
const fn version_text(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut n = 0;
    while n < bytes.len() && bytes[n] != b'\n' && bytes[n] != b'\r' {
        n += 1;
    }
    match std::str::from_utf8(bytes.split_at(n).0) {
        Ok(line) => line,
        Err(_) => panic!("app/protocol/VERSION is not UTF-8"),
    }
}

/// The CLI protocol: `major` moves on a rename, removal, type or meaning change (a controller pins it),
/// `minor` on additions only and restarts at 0 with each major.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProtocolVersion {
    pub(crate) major: u32,
    pub(crate) minor: u32,
}

impl ProtocolVersion {
    /// `M.m`; a bare `M` reads as `M.0`.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (major, minor) = text.split_once('.').unwrap_or((text, "0"));
        Some(Self { major: major.parse().ok()?, minor: minor.parse().ok()? })
    }

    pub(crate) fn current() -> Self {
        Self::parse(PROTOCOL_VERSION).expect("app/protocol/VERSION reads <major>.<minor>")
    }

    /// The next version: a breaking change moves the major and restarts the minor.
    #[cfg(test)]
    pub(crate) fn bumped(self, breaking: bool) -> Self {
        if breaking {
            Self { major: self.major + 1, minor: 0 }
        } else {
            Self { minor: self.minor + 1, ..self }
        }
    }
}

impl std::fmt::Display for ProtocolVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// `{version, protocol, protocol_minor, build_commit, fixations_revision, delivery_revision}`: first line of every run.
pub(crate) fn version_line() -> Value {
    version_line_of(gazedeck_analysis::provenance::build_commit())
}

/// The version line for a given build commit: the contract samples both a commit and none.
pub(crate) fn version_line_of(build_commit: Option<&str>) -> Value {
    use gazedeck_analysis::provenance;
    let protocol = ProtocolVersion::current();
    json!({ "version": env!("CARGO_PKG_VERSION"),
        "protocol": protocol.major,
        "protocol_minor": protocol.minor,
        "build_commit": build_commit,
        "fixations_revision": provenance::FIXATIONS_REVISION,
        "delivery_revision": provenance::DELIVERY_REVISION,
    })
}

/// An `AppEvent` as the desktop shell's bus carries it: its name and payload.
pub(crate) fn event_line(event: &gazedeck_app::AppEvent) -> Value {
    event_line_of(event.name(), &event.payload())
}

/// [`event_line`] from a name and payload.
pub(crate) fn event_line_of<T: Serialize>(name: &str, payload: &T) -> Value {
    json!({ "event": name, "data": payload })
}

/// The profile a `record` run uses.
pub(crate) fn profile_line(id: &str, name: &str) -> Value {
    json!({ "profile": { "id": id, "name": name } })
}

/// `profile restore <dir>`: the restored profile, its source folder, and why it was not copied as is.
pub(crate) fn restored_line(choice: &gazedeck_app::study_profile::ProfileChoice, restored_from: &str) -> Value {
    json!({
        "profile": { "id": choice.profile.id, "name": choice.profile.name },
        "restored_from": restored_from,
        "warning": choice.warning,
    })
}

/// `profile import <file>`: the imported profile, the file as given, and why its id or contents changed.
pub(crate) fn imported_line(choice: &gazedeck_app::study_profile::ProfileChoice, imported_from: &str) -> Value {
    json!({
        "profile": { "id": choice.profile.id, "name": choice.profile.name },
        "imported_from": imported_from,
        "warning": choice.warning,
    })
}

/// `profile export <id>`: the exported profile and the file written.
pub(crate) fn exported_line(id: &str, name: &str, path: &str) -> Value {
    json!({ "profile": { "id": id, "name": name }, "path": path })
}

/// `profile check <file>`: the draft's `ProfileCheck`.
pub(crate) fn profile_check_line(check: &impl serde::Serialize) -> Value {
    json!({ "profile_check": check })
}

/// `record` before its start, `start check`: the app's `StartReadiness`.
pub(crate) fn start_check_line(readiness: &impl serde::Serialize) -> Value {
    json!({ "start_check": readiness })
}

/// Where the stimulus program connects.
pub(crate) fn broadcaster_line(host: &str, port: u16) -> Value {
    json!({ "broadcaster": { "host": host, "port": port } })
}

/// The devices a `record` run activates, by id and label.
pub(crate) fn activating_line(chosen: &[(u32, String)]) -> Value {
    let devices: Vec<Value> = chosen.iter().map(|(id, label)| json!({ "device_id": id, "label": label })).collect();
    json!({ "activating": devices })
}

/// `gazedeck devices`: every device found, as the GUI lists them.
pub(crate) fn devices_line<T: Serialize>(devices: &[T]) -> Value {
    json!({ "devices": devices })
}

/// The answer to one stdin command, echoing the command line.
pub(crate) fn command_line(line: &str, result: Value) -> Value {
    json!({ "command": line, "result": result })
}

/// A refused or unrecognised command.
pub(crate) fn error_answer(error: &str) -> Value {
    json!({ "error": error })
}

/// `segment start|end <kind>`.
pub(crate) fn segment_answer(kind: &str) -> Value {
    json!({ "segment": kind })
}

/// `mark`: the mark's number in the recording, from 1.
pub(crate) fn mark_answer(number: u32) -> Value {
    json!({ "mark": number })
}

/// `validation nod <episode>`.
pub(crate) fn nod_started_answer(episode: &str) -> Value {
    json!({ "nod_started": episode })
}

/// `validation cancel <episode> <reason>`.
pub(crate) fn cancelled_answer(episode: &str) -> Value {
    json!({ "cancelled": episode })
}

/// An app result answered as serialised (`validation start|progress|complete`).
pub(crate) fn result_answer<T: Serialize>(r: Result<T, String>) -> Value {
    match r.and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())) {
        Ok(v) => v,
        Err(e) => error_answer(&e),
    }
}

/// One exported device of a recording: `ExportDeviceResult` beside the recording's folder.
pub(crate) fn export_line<R: Serialize>(session: &str, result: &R) -> Value {
    json!({ "export": ExportRow { session, result } })
}

/// The `export` member: `ExportDeviceResult` serialised as is, after the CLI key `session`.
#[derive(Serialize)]
pub(crate) struct ExportRow<'a, R = gazedeck_app::offline::ExportDeviceResult> {
    pub(crate) session: &'a str,
    #[serde(flatten)]
    pub(crate) result: &'a R,
}

/// A recording the export refused as a whole.
pub(crate) fn export_error_line(session: &str, error: &str) -> Value {
    json!({ "export": { "session": session, "error": error } })
}

/// `export --gazeplotter`: `done` of `total` recordings handled, one per recording before the `study_export` line.
pub(crate) fn study_export_step_line<T: Serialize>(step: &T) -> Value {
    json!({ "study_export_step": step })
}

/// `export --gazeplotter`: the one bundle written.
pub(crate) fn study_export_line<T: Serialize>(summary: &T) -> Value {
    json!({ "study_export": summary })
}

/// One `analyse` row (`key` `session`) or one recording the app's run computed (`key` `analysed`):
/// each analysis present is its run summary as serialised, or `{error}`.
pub(crate) fn analysis_row(key: &str, path: &str, fixations: Option<Value>, delivery: Option<Value>) -> Value {
    let mut row = serde_json::Map::new();
    row.insert(key.into(), json!(path));
    if let Some(f) = fixations {
        row.insert("fixations".into(), f);
    }
    if let Some(d) = delivery {
        row.insert("delivery".into(), d);
    }
    Value::Object(row)
}

/// An analysis of an `analysis_row`: the app's summary as serialised (a key the GUI gets the CLI gets too), or `{error}`.
pub(crate) fn analysis_part<T: Serialize>(r: &Result<T, String>) -> Value {
    match r {
        Ok(s) => serde_json::to_value(s).unwrap_or_else(|e| error_answer(&format!("summary not serialisable: {e}"))),
        Err(e) => error_answer(e),
    }
}

/// `analyse` after its rows: recordings of the batch that name one participant.
pub(crate) fn shared_participants_line(sentence: &str) -> Value {
    json!({ "shared_participants": sentence })
}

/// `analyse` after its rows: the participants could not be compared (a manifest unreadable or refused); never a collision.
pub(crate) fn participants_not_compared_line(sentence: &str) -> Value {
    json!({ "participants_not_compared": sentence })
}

/// `forget`: the remembered address dropped from `settings.json`.
pub(crate) fn forgotten_line(address: &str, port: u16) -> Value {
    json!({ "forgotten": { "address": address, "port": port } })
}

/// `record`: a remembered address answered and was refused (the GUI shows it on its row).
pub(crate) fn remembered_refused_line(r: &gazedeck_app::RememberedAddress) -> Value {
    json!({ "remembered_refused": r })
}

/// `record` after its rows: the app's run waits for another process's recording in progress (`folder`) to stop; record returns without it.
pub(crate) fn analysis_waiting_line(folder: &str) -> Value {
    json!({ "analysis_waiting": folder })
}

/// The in-band gap flag: `n` lines the controller did not read in time were dropped before this one.
pub(crate) fn dropped_events_line(n: u64) -> String {
    json!({ "dropped_events": n }).to_string()
}

/// The `profiles` line: every profile, the active id, `profile_problem` (why no profile opened
/// though one was remembered, else null), and free disk where recordings go: `sessions_dir`,
/// `free_disk_measured_dir` (folder queried, maybe an ancestor on another volume; null on a failed
/// read), `free_disk_bytes`, `free_disk_error`.
pub(crate) fn profiles_line(gazedeck: &gazedeck_app::GazeDeck, free: &Result<gazedeck_app::start_check::FreeDisk, String>) -> serde_json::Value {
    let active = gazedeck.active_profile().map(|p| p.id);
    let problem = gazedeck.launch_profile_problem();
    profiles_line_of(&gazedeck.profiles(), active, problem, &gazedeck.sessions_dir(), free)
}

/// [`profiles_line`] from its inputs.
pub(crate) fn profiles_line_of(
    profiles: &[gazedeck_app::config::StudyProfile],
    active: Option<String>,
    problem: Option<String>,
    sessions_dir: &std::path::Path,
    free: &Result<gazedeck_app::start_check::FreeDisk, String>,
) -> serde_json::Value {
    let profiles: Vec<serde_json::Value> = profiles
        .iter()
        .map(|p| {
            serde_json::json!({
                "id": p.id,
                "name": p.name,
                "active": Some(&p.id) == active.as_ref(),
                "excluded": p.excluded,
                "surfaces": p.surfaces.as_slice().iter().map(|s| serde_json::json!({
                    "name": s.name, "width_mm": s.width_mm, "height_mm": s.height_mm,
                    "validation": !s.validation_targets.is_empty(),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let mut row = serde_json::json!({ "profiles": profiles, "active": active });
    row["profile_problem"] = serde_json::json!(problem);
    row["sessions_dir"] = serde_json::json!(sessions_dir.display().to_string());
    let measured = free.as_ref().ok().map(|d| d.measured_dir.clone());
    row["free_disk_measured_dir"] = serde_json::json!(measured);
    let (bytes, error) = free_disk_members(&free.as_ref().map(|d| d.bytes).map_err(Clone::clone));
    row["free_disk_bytes"] = bytes;
    row["free_disk_error"] = error;
    row
}

/// `free_disk_bytes` and `free_disk_error` members, shared by the `recording` line and `status` answer.
pub(crate) fn free_disk_members(free: &Result<u64, String>) -> (serde_json::Value, serde_json::Value) {
    match free {
        Ok(bytes) => (serde_json::json!(bytes), serde_json::Value::Null),
        Err(e) => (serde_json::Value::Null, serde_json::json!(e)),
    }
}

/// The `recording` line. Built only by `record::send_recording_line`.
#[allow(clippy::let_and_return)] // as `stopping_line`
pub fn recording_line(session_dir: Option<&str>, free: &Result<u64, String>) -> serde_json::Value {
    let (bytes, error) = free_disk_members(free);
    let line = serde_json::json!({ "recording": {
        "session_dir": session_dir, "free_disk_bytes": bytes, "free_disk_error": error,
    } });
    line
}

/// The `status` answer with the free disk read in `evidence`; a failed read never fails it.
pub fn status_answer<T: Serialize>(status: &T, free: &Result<u64, String>) -> serde_json::Value {
    let mut value = match serde_json::to_value(status) {
        Ok(v) => v,
        Err(e) => return serde_json::json!({ "error": e.to_string() }),
    };
    let (bytes, error) = free_disk_members(free);
    if let Some(evidence) = value.get_mut("evidence").and_then(serde_json::Value::as_object_mut) {
        evidence.insert("free_disk_bytes".into(), bytes);
        evidence.insert("free_disk_error".into(), error);
    }
    value
}

/// The `stopping` line: why the run ends and per-device validation counts. `status` is read after
/// the control loop returned, so an answered `validation complete` is counted; `None` before a
/// recording was published (`"validations": []`).
#[allow(clippy::let_and_return)] // `let line = json!({ "key"` is what `every_key_the_binary_writes_is_listed` finds.
pub fn stopping_line(why: &str, status: Option<&gazedeck_app::SystemStatus>) -> serde_json::Value {
    let validations: Vec<StoppingValidations<'_, gazedeck_app::DeviceValidations>> = status
        .map(|s| {
            s.evidence
                .validations
                .iter()
                .map(|counts| {
                    let device = s.devices.iter().find(|d| d.device_id == counts.device_id).map(|d| d.label.as_str());
                    StoppingValidations { device, counts }
                })
                .collect()
        })
        .unwrap_or_default();
    stopping_line_of(why, &validations)
}

/// [`stopping_line`] from its entries.
#[allow(clippy::let_and_return)] // `let line = serde_json::json!({ "key"`: one shape per builder.
pub(crate) fn stopping_line_of<C: Serialize>(why: &str, validations: &[StoppingValidations<'_, C>]) -> serde_json::Value {
    let line = serde_json::json!({ "stopping": why, "validations": validations });
    line
}

/// One `stopping.validations` entry: the app's `DeviceValidations` serialised as is, beside the
/// device's label (CLI key `device`, `null` when the device left the status).
#[derive(serde::Serialize)]
pub(crate) struct StoppingValidations<'a, C> {
    pub(crate) device: Option<&'a str>,
    #[serde(flatten)]
    pub(crate) counts: &'a C,
}

/// The `stopped` line: the closed recording's folder (`None`: none published), stderr lines lost
/// (`LineStats::not_written`, read after the shutdown flush), `error` (`None`: it closed), and
/// from `closed` (`None`: none closed, or the close failed): `integrity` (the `RecordingIntegrity`
/// alone, never the flattened `ClosedRecording`), `validation`, `problems`, `quality`
/// (the listing's verdict; `null` also when its read failed).
#[allow(clippy::let_and_return)] // as `stopping_line`
pub fn stopped_line(
    session_dir: Option<&str>,
    stderr_dropped: u64,
    error: Option<&str>,
    closed: Option<&gazedeck_app::ClosedRecording>,
) -> serde_json::Value {
    let parts = closed.map(|c| (&c.integrity, c.validation.as_ref(), c.problems(), c.quality.as_ref()));
    stopped_line_of(session_dir, stderr_dropped, error, parts)
}

/// [`stopped_line`] from the closed recording's `(integrity, validation, problems, quality)`.
#[allow(clippy::let_and_return)] // as `stopping_line_of`
pub(crate) fn stopped_line_of<I: Serialize, V: Serialize, P: Serialize, Q: Serialize>(
    session_dir: Option<&str>,
    stderr_dropped: u64,
    error: Option<&str>,
    closed: Option<(I, Option<V>, P, Option<Q>)>,
) -> serde_json::Value {
    let (integrity, validation, problems, quality) = match closed {
        Some((i, v, p, q)) => (Some(i), v, Some(p), q),
        None => (None, None, None, None),
    };
    let line = serde_json::json!({ "stopped": {
        "session_dir": session_dir, "stderr_dropped": stderr_dropped, "error": error,
        "integrity": integrity, "validation": validation, "problems": problems, "quality": quality,
    } });
    line
}

/// The `recordings` line: each entry is the listing's `RecordedSessionInfo` as the GUI reads it.
#[allow(clippy::let_and_return)] // as `stopping_line`
pub fn recordings_line<T: Serialize>(sessions: &[T]) -> serde_json::Value {
    let line = serde_json::json!({ "recordings": sessions });
    line
}

/// Why a recording ended: the value of the `stopping` line. With `--duration`, closing stdin
/// does not stop a run early (it ends "duration elapsed"): send `stop` or a signal. Without
/// `--duration` EOF stops.
pub mod stop_reason {
    pub const STOP_REQUESTED: &str = "stop requested";
    pub const DURATION_ELAPSED: &str = "duration elapsed";
    /// stdin reached EOF (or failed) and no `--duration` was given.
    pub const STDIN_CLOSED: &str = "stdin closed";
    /// Ctrl-C, Ctrl-Break, SIGINT.
    pub const INTERRUPTED: &str = "interrupted";
    /// SIGTERM.
    pub const TERMINATED: &str = "terminated";
    /// Console closed, or SIGHUP.
    pub const CONSOLE_CLOSED: &str = "console closed";
    pub const SYSTEM_SHUTDOWN: &str = "system shutdown";
}

/// Every value of the `stopping` line.
#[cfg_attr(not(test), allow(dead_code))]
pub const STOP_REASONS: &[&str] = &[
    stop_reason::STOP_REQUESTED,
    stop_reason::DURATION_ELAPSED,
    stop_reason::STDIN_CLOSED,
    stop_reason::INTERRUPTED,
    stop_reason::TERMINATED,
    stop_reason::CONSOLE_CLOSED,
    stop_reason::SYSTEM_SHUTDOWN,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_check_line_carries_readiness() {
        use gazedeck_app::start_check::{StartCheck, StartFact, StartLevel, StartReadiness};
        let fact = StartFact::NameTaken { label: "P14".into(), retake: Some("P14b".into()) };
        let line = start_check_line(&StartReadiness { checks: vec![StartCheck { level: StartLevel::Warn, fact }], blocked: false });
        let want = json!({"level": "warn", "fact": {"code": "name_taken", "label": "P14", "retake": "P14b"}});
        assert_eq!((&line["start_check"]["checks"][0], &line["start_check"]["blocked"]), (&want, &json!(false)));
    }

    /// Devices 1 ("Neon A", one usable episode) and 2 ("Neon B", none) active, as `system_status` reports.
    fn status_with_two_devices() -> gazedeck_app::SystemStatus {
        let device = |device_id: u32, label: &str| gazedeck_app::DeviceStatus {
            device_id, name: label.into(), label: label.into(), hardware_id: format!("SERIAL-{device_id}"),
            address: "192.0.2.1".into(), port: 8080, active: true, device_type: gazedeck_core::device::DeviceType::Neon,
            reachable: true, unreachable_for_s: None, manual: false,
            calibration_source: gazedeck_core::camera::CalibrationSource::Device, calibration_miss: None,
            battery: None,
        };
        gazedeck_app::SystemStatus {
            devices: vec![device(1, "Neon A"), device(2, "Neon B")],
            remembered: vec![],
            active_device_ids: vec![1, 2],
            broadcaster: gazedeck_app::BroadcasterStatus {
                running: true, error: None, host: "127.0.0.1".into(), port: 9000, throughput: 0, client_count: 0,
                echo_count: 0, last_pong_rtt_ms: None, inbound_without_session: 0, echoing_clients: 0,
                consumer_lagged: 0, c_rt_ms_last: None, c_rt_ms_mean: None, c_rt_ms_max: None,
            },
            evidence: gazedeck_app::RecordingStatus {
                active: true, session_id: Some("s".into()), label: None, pose_rows: 0, gaze_rows: 0, write_failures: 12,
                device_write_failures: vec![
                    gazedeck_app::DeviceWriteFailures { device_id: 1, write_failures: 0 },
                    gazedeck_app::DeviceWriteFailures { device_id: 2, write_failures: 9 },
                ],
                session_dir: Some("d".into()),
                validations: vec![
                    gazedeck_app::DeviceValidations { device_id: 1, completed: 1, usable: 1, state: gazedeck_app::ValidationState::Done, episode_id: None },
                    gazedeck_app::DeviceValidations { device_id: 2, completed: 0, usable: 0, state: gazedeck_app::ValidationState::InProgress, episode_id: Some("ep-2".into()) },
                ],
                elapsed_s: 125.5,
                marks: 3,
                last_closed: Some(gazedeck_app::LastClosed { dir: "D:/s/0".into(), problems: vec!["Neon: 3 failed disk writes".into()] }),
            },
            records: true,
            validates: true,
            session_locked: true,
        }
    }


    /// Each `stopping` reason is listed once and named in the usage text.
    #[test]
    fn stop_reasons_are_the_documented_ones() {
        assert_eq!(STOP_REASONS.len(), 7);
        let mut sorted = STOP_REASONS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), STOP_REASONS.len(), "a reason is listed twice");
        for reason in STOP_REASONS {
            assert!(crate::USAGE.contains(&format!("\"{reason}\"")), "USAGE does not name \"{reason}\"");
        }
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/bin/gazedeck");
        for f in ["record.rs", "stop_signal.rs", "stdin_lines.rs"] {
            let src = std::fs::read_to_string(dir.join(f)).unwrap();
            for reason in STOP_REASONS {
                assert!(!src.contains(&format!("\"{reason}\"")), "{f} spells \"{reason}\" as a literal");
            }
        }
    }

    /// One matched target, past its 1.5 deg threshold's reach (layout angles), no points step.
    fn complete_device() -> gazedeck_core::validation::DeviceScore {
        use gazedeck_core::validation::{DeviceScore, NodBoundary, TargetScore};
        let target = TargetScore {
            label: "C".into(), acc_x_deg: 0.6, acc_y_deg: 0.53, acc_deg: 0.8, rms_x_deg: 0.1, rms_y_deg: 0.1,
            rms_deg: 0.14, std_x_deg: 0.2, std_y_deg: 0.2, std_deg: 0.28, data_loss_pct: 1.0, matched_fixation: true,
            match_distance_mm: 8.0, fixation_duration_ms: 800.0, offset_x_mm: 6.0, offset_y_mm: 5.0,
        };
        DeviceScore {
            device_id: 1, device_label: "Neon".into(), targets: vec![target],
            overall_data_loss_pct: 28.0, loss_missing_pct: 20.0, loss_tracker_pct: 8.0, loss_freshness_pct: 0.0,
            loss_registration_pct: 0.0, loss_of_received_pct: 10.0, n_samples: 800, n_expected_samples: 1000,
            gaze_rate_hz: Some(199.5), classifier_rate_hz: 200.0, n_fixations: 0, n_eligible_fixations: 0, dist_lim_mm: 0.0, classifier_distance_mm: 0.0,
            layout_max_distance_mm: 0.0, classifier_distance_measured: true, layout_min_angle_deg: Some(3.1),
            layout_needed_angle_deg: Some(4.76), accuracy_threshold_deg: Some(1.5),
            median_acc_deg: f64::NAN, median_n: 0, global_shift_applied: false, capture_truncated: false, lag: None,
            nod_boundary: NodBoundary::NotFound, points_window: None, nod_window: None,
        }
    }

    /// `validation complete`: `condition_notes` carry core's sentences, one per condition, same order, beside unchanged `warnings`.
    #[test]
    fn validation_complete_answer_carries_condition_notes() {
        use gazedeck_core::validation::EpisodeVerdict;
        let device = complete_device();
        let conditions = EpisodeVerdict::conditions(&device);
        let notes = EpisodeVerdict::notes(&device);
        assert!(conditions.len() >= 2, "{conditions:?}");
        let result = gazedeck_app::session::ValidationCompleteResult {
            episode_id: "ab12cd34".into(),
            device_id: 1,
            target_count: 1,
            number: Some(1),
            verdict: conditions[0],
            conditions: conditions.clone(),
            condition_notes: notes.clone(),
            matches_trusted: conditions[0].matches_trusted(),
            usable: EpisodeVerdict::usable(&device),
            lag_usable: false,
            artefact_path: None,
            warnings: vec!["journal write failed".into()],
            lag_applied_ms: None,
            device,
        };
        let out = crate::stdout_queue::StdoutQueue::capturing();
        out.send(&command_line("validation complete ab12cd34", result_answer(Ok::<_, String>(&result))));
        let line = out.captured().remove(0);
        let answer = &line["result"];
        let want: Vec<String> = conditions.iter().map(|c| c.note(&result.device).unwrap()).collect();
        assert_eq!(answer["condition_notes"], serde_json::json!(want));
        assert_eq!(answer["warnings"], serde_json::json!(["journal write failed"]), "warnings as given");
    }

    /// `validation complete <episode>` answer, through `handle_control`'s builders: `verdict`, `conditions`, threshold, median and layout angles.
    #[tokio::test]
    async fn the_validation_complete_answer_carries_the_verdict() {
        use gazedeck_core::validation::EpisodeVerdict;
        let device = complete_device();
        let verdict = EpisodeVerdict::PointsStepTruncated;
        let (matches_trusted, usable) = (verdict.matches_trusted(), EpisodeVerdict::usable(&device));
        let conditions = vec![EpisodeVerdict::PointsStepTruncated, EpisodeVerdict::BeyondLayoutReach];
        let condition_notes = conditions.iter().map(|c| c.note(&device).unwrap()).collect();
        let result = gazedeck_app::session::ValidationCompleteResult {
            episode_id: "ab12cd34".into(),
            device_id: 1,
            target_count: 0,
            number: Some(3),
            device,
            verdict,
            conditions,
            condition_notes,
            matches_trusted,
            usable,
            lag_usable: false,
            artefact_path: None,
            warnings: vec![],
            lag_applied_ms: None,
        };
        let unnumbered = gazedeck_app::session::ValidationCompleteResult { number: None, ..result.clone() };
        let out = crate::stdout_queue::StdoutQueue::capturing();
        out.send(&command_line("validation complete ab12cd34", result_answer(Ok::<_, String>(result))));
        let line = out.captured().remove(0);
        let answer = &line["result"];
        assert_eq!(answer["number"], serde_json::json!(3), "the result's number, unchanged");
        {
            let out = crate::stdout_queue::StdoutQueue::capturing();
            out.send(&command_line("validation complete ab12cd34", result_answer(Ok::<_, String>(unnumbered))));
            let line = out.captured().remove(0);
            let answer = &line["result"];
            assert_eq!(answer.get("number"), Some(&serde_json::Value::Null), "key present, null");
        }
        assert_eq!(answer["verdict"], "points_step_truncated");
        assert_eq!((&answer["matches_trusted"], &answer["usable"]), (&serde_json::json!(false), &serde_json::json!(false)));
        assert_eq!(answer["conditions"], serde_json::json!(["points_step_truncated", "beyond_layout_reach"]));
        for k in ["accuracy_threshold_deg", "median_acc_deg", "median_n", "classifier_distance_measured",
                  "layout_min_angle_deg", "layout_needed_angle_deg"] {
            assert!(answer["device"].get(k).is_some(), "the score carries {k}");
        }
        let loss = |k: &str| answer["device"][k].clone();
        assert_eq!(
            [loss("gaze_rate_hz"), loss("classifier_rate_hz"), loss("n_expected_samples"), loss("loss_missing_pct"), loss("loss_of_received_pct")],
            [serde_json::json!(199.5), serde_json::json!(200.0), serde_json::json!(1000), serde_json::json!(20.0), serde_json::json!(10.0)]
        );
        assert_eq!(answer["device"]["targets"][0]["acc_deg"], 0.8);
        assert_eq!(answer["device"]["targets"][0]["matched_fixation"], true);

        let (gazedeck, root) = crate::tests::temp_gazedeck("complete-unknown");
        let out = crate::stdout_queue::StdoutQueue::capturing();
        crate::record::handle_control(&gazedeck, &out, "validation complete nosuchep".into()).await;
        let lines = out.captured();
        assert_eq!(lines.len(), 1, "{lines:?}");
        // The evidence check runs before the episode lookup: no episode is in flight without a recording.
        assert_eq!(lines[0]["result"]["error"], "Cannot complete validation: no recording is open.", "{}", lines[0]);
        assert!(lines[0]["result"].get("verdict").is_none(), "{}", lines[0]);
        std::fs::remove_dir_all(&root).ok();
    }

    /// `stopping` names each active device by label with its counts (an unvalidated wearer is visible before the participant leaves); empty before a recording. `validations` is a member, not a line key.
    #[test]
    fn stopping_line_carries_validations() {
        let line = stopping_line(stop_reason::STOP_REQUESTED, Some(&status_with_two_devices()));
        assert_eq!(
            line,
            serde_json::json!({ "stopping": "stop requested", "validations": [
                { "device": "Neon A", "device_id": 1, "completed": 1, "usable": 1, "state": "done", "episode_id": null },
                { "device": "Neon B", "device_id": 2, "completed": 0, "usable": 0, "state": "in_progress", "episode_id": "ep-2" },
            ]})
        );
        let early = stopping_line(stop_reason::INTERRUPTED, None);
        assert_eq!(early, serde_json::json!({ "stopping": "interrupted", "validations": [] }));
    }

    /// Each `stopping.validations` entry = serialised `DeviceValidations` + CLI key `device`.
    #[test]
    fn stopping_validations_carry_every_struct_key() {
        let status = status_with_two_devices();
        let line = stopping_line(stop_reason::STOP_REQUESTED, Some(&status));
        for (entry, counts) in line["validations"].as_array().unwrap().iter().zip(&status.evidence.validations) {
            let mut want = serde_json::to_value(counts).unwrap();
            let label = status.devices.iter().find(|d| d.device_id == counts.device_id).map(|d| d.label.clone());
            want.as_object_mut().unwrap().insert("device".into(), serde_json::json!(label));
            assert_eq!(entry, &want);
        }
    }

    /// `stopped.stderr_dropped`: a stdout-only controller learns of lost stderr.
    #[test]
    fn stopped_line_reports_stderr_drops() {
        let lost = gazedeck_core::logging::LineStats { offered: 600, dropped: 0, written: 41 };
        assert_eq!(lost.not_written(), 559, "queued behind a blocked writer counts as lost");
        assert_eq!(
            stopped_line(Some("C:/rec/s1"), lost.not_written(), None, None),
            serde_json::json!({ "stopped": { "session_dir": "C:/rec/s1", "stderr_dropped": 559, "error": null, "integrity": null, "validation": null, "problems": null, "quality": null } })
        );
        let clean = gazedeck_core::logging::LineStats { offered: 9, dropped: 0, written: 9 };
        assert_eq!(
            stopped_line(None, clean.not_written(), None, None),
            serde_json::json!({ "stopped": { "session_dir": null, "stderr_dropped": 0, "error": null, "integrity": null, "validation": null, "problems": null, "quality": null } })
        );
        let refused = gazedeck_core::logging::LineStats { offered: 2000, dropped: 975, written: 1025 };
        assert_eq!(refused.not_written(), 975);
    }

    /// `stopped.integrity`: per-device and session-stream footer integrity, journal rows and close included. Incomplete is reported, not failed (`decide_end`).
    #[test]
    fn stopped_integrity_carries_journal_failures() {
        use gazedeck_core::recording::{DeviceIntegrity, RecordingIntegrity};
        let device = |device_id: u32, label: &str, io_failures: u64, truncated: &[&str]| DeviceIntegrity {
            device_id, label: label.into(), complete: io_failures == 0 && truncated.is_empty(), io_failures,
            truncated_streams: truncated.iter().map(|s| s.to_string()).collect(), writer_panicked: false,
            lost_before_writing: 0,
        };
        let integrity = RecordingIntegrity {
            devices: vec![device(1, "Neon A", 12, &[]), device(2, "Neon B", 0, &["gazes.jsonl.zst"])],
            journal_complete: false,
            journal_io_failures: 3,
            journal_truncated: true,
            consumer_complete: true,
        };
        let closed = gazedeck_app::ClosedRecording::new("C:/rec/s1".into(), integrity, None, None);
        assert_eq!(
            stopped_line(Some("C:/rec/s1"), 0, None, Some(&closed)),
            serde_json::json!({ "stopped": {
                "session_dir": "C:/rec/s1", "stderr_dropped": 0, "error": null,
                "integrity": {
                    "devices": [
                        { "label": "Neon A", "device_id": 1, "complete": false, "io_failures": 12,
                          "truncated_streams": [], "writer_panicked": false, "lost_before_writing": 0 },
                        { "label": "Neon B", "device_id": 2, "complete": false, "io_failures": 0,
                          "truncated_streams": ["gazes.jsonl.zst"], "writer_panicked": false, "lost_before_writing": 0 },
                    ],
                    "journal_complete": false, "journal_io_failures": 3, "journal_truncated": true,
                    "consumer_complete": true,
                },
                "validation": null,
                "problems": [
                    "Neon A: 12 disk writes failed", "Neon B: gaze rows cut short when closing",
                    "journal: 3 rows not written", "journal cut short when closing",
                ],
                "quality": null,
            } })
        );
        let (line, outcome) = crate::record::decide_end(Ok(Some("C:/rec/s1".into())), Ok(Some(closed)), 0);
        assert!(outcome.is_ok(), "an incomplete recording still exits 0");
        let line = line.expect("stopped");
        assert_eq!(line["stopped"]["integrity"]["devices"][0]["io_failures"], 12);
        assert_eq!(line["stopped"]["integrity"]["journal_io_failures"], 3);
        assert_eq!(line["stopped"]["integrity"]["journal_truncated"], true);
    }

    /// `recordings` entries serialise `RecordedSessionInfo` as is; `stopped.integrity` is the same `RecordingIntegrity`.
    #[test]
    fn recordings_line_serialises_the_listing() {
        use gazedeck_app::offline::recorded_sessions;
        let root = std::env::temp_dir().join(format!("gazedeck-recordings-line-{}", uuid::Uuid::new_v4()));
        for (name, complete) in [("20261110_a", true), ("20261110_b", false)] {
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("manifest.json"), serde_json::json!({"session_id": name, "devices": [{"device_id": 1}]}).to_string()).unwrap();
            let footer = serde_json::json!({
                "totals": {"journal_complete": true, "consumer_complete": true, "journal_io_failures": 0, "journal_truncated": false},
                "devices": [{"device_id": 1, "label": "Neon A", "integrity": {
                    "complete": complete, "io_failures": u64::from(!complete), "truncated_streams": [], "writer_panicked": false,
                    "channel_overflow_drops": 0, "gaze_queue_drops": 0, "pump_shed_packets": 0, "raw_nal_drops": 0,
                }}],
            });
            std::fs::write(dir.join(gazedeck_core::recording_format::FOOTER_FILE), footer.to_string()).unwrap();
        }
        let sessions = recorded_sessions(&root, &[]).expect("listed");
        assert_eq!(sessions.len(), 2);
        let line: serde_json::Value = serde_json::from_str(&recordings_line(&sessions).to_string()).expect("one JSON line");
        let entries = line["recordings"].as_array().expect("recordings");
        for (entry, info) in entries.iter().zip(&sessions) {
            assert_eq!(entry, &serde_json::to_value(info).unwrap());
            assert!(entry["complete"].is_boolean() && entry["integrity"].is_object(), "{entry}");
            assert!(entry.get("closed").is_some() && entry.get("footer_error").is_some(), "{entry}");
            assert_eq!(entry["problems"], serde_json::to_value(&info.problems).unwrap(), "{entry}");
        }
        assert_eq!(entries.iter().map(|e| e["complete"].clone()).collect::<Vec<_>>(), [false, true].map(serde_json::Value::from));

        let integrity = sessions[0].integrity.clone().expect("known");
        assert_eq!(
            stopped_line(Some("C:/rec/s1"), 0, None, Some(&gazedeck_app::ClosedRecording::new("C:/rec/s1".into(), integrity.clone(), None, None)))["stopped"]["integrity"],
            serde_json::to_value(&integrity).unwrap(),
            "one integrity shape on both lines"
        );
        std::fs::remove_dir_all(&root).ok();

        let absent = recorded_sessions(&root, &[]).expect("an absent folder is an empty list");
        assert_eq!(recordings_line(&absent), serde_json::json!({"recordings": []}));
    }

    /// An export folder, old, current or absent, changes nothing on the line: no `export` per entry, no `export_revision`.
    #[test]
    fn recordings_line_carries_no_export_judgement() {
        use gazedeck_app::offline::recorded_sessions;
        use gazedeck_analysis::export::REPORT_FILE;
        let root = std::env::temp_dir().join(format!("gazedeck-recordings-export-{}", uuid::Uuid::new_v4()));
        let manifest = serde_json::json!({"session_id": "s", "schema_version": gazedeck_core::recording_format::FORMAT_VERSION, "devices": [{"device_id": 1, "directory": "neon-a"}]});
        for (name, report) in [("a_old", Some(serde_json::json!({"schema": 1}))), ("b_current", Some(serde_json::json!({"schema": 1, "analysis_revision": 1}))), ("c_none", None)] {
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
            if let Some(report) = report {
                let dev = dir.join("export").join("neon-a");
                std::fs::create_dir_all(&dev).unwrap();
                std::fs::write(dev.join(REPORT_FILE), report.to_string()).unwrap();
            }
        }
        let sessions = recorded_sessions(&root, &[]).expect("listed");
        let line: serde_json::Value = serde_json::from_str(&recordings_line(&sessions).to_string()).expect("one JSON line");
        assert!(line.get("export_revision").is_none(), "{line}");
        let entries = line["recordings"].as_array().unwrap();
        for name in ["a_old", "b_current", "c_none"] {
            let entry = entries.iter().find(|e| e["dir_name"] == name).unwrap_or_else(|| panic!("{name} listed"));
            assert!(entry.get("export").is_none(), "{name}: {entry}");
        }
        assert_eq!(entries.len(), 3);
        std::fs::remove_dir_all(&root).ok();
    }

    /// `stopped.validation`: the summary as `ClosedRecording` carries it; `null` when none or the close failed.
    #[test]
    fn the_stopped_line_carries_the_validation_summary() {
        use gazedeck_app::offline::{DeviceValidationSummary, NewestEpisode, NewestState, ValidationSummary};
        use gazedeck_core::recording::RecordingIntegrity;
        use gazedeck_core::validation::EpisodeVerdict;
        let rushed = NewestEpisode {
            device_id: 1, state: NewestState::Scored, verdict: Some(EpisodeVerdict::PointsStepShort),
            matched: 9, total: 9, usable: false, inaccurate: false,
        };
        let mut count = gazedeck_app::session::ValidationCount::default();
        count.add(true);
        count.add(false);
        let validation = ValidationSummary {
            episode_count: 2, device_count: 1, unreadable: vec![],
            devices: vec![
                DeviceValidationSummary { device_id: 1, device: "Neon A".into(), count, timed_lag_ms: Some(31.0), newest: Some(rushed.clone()) },
                DeviceValidationSummary {
                    device_id: 2, device: "Neon B".into(), count: Default::default(), timed_lag_ms: None, newest: None,
                },
            ],
            worst: Some(rushed),
        };
        let integrity = RecordingIntegrity {
            devices: vec![], journal_complete: true, journal_io_failures: 0, journal_truncated: false, consumer_complete: true,
        };
        let closed = gazedeck_app::ClosedRecording::new("C:/rec/s1".into(), integrity, Some(validation), None);
        let (line, outcome) = crate::record::decide_end(Ok(Some("C:/rec/s1".into())), Ok(Some(closed)), 0);
        assert!(outcome.is_ok());
        let newest = serde_json::json!({
            "device_id": 1, "state": "scored", "verdict": "points_step_short", "matched": 9, "total": 9, "usable": false, "inaccurate": false,
        });
        assert_eq!(
            line.expect("stopped")["stopped"]["validation"],
            serde_json::json!({
                "episode_count": 2, "device_count": 1, "unreadable": [],
                "devices": [
                    { "device_id": 1, "device": "Neon A", "completed": 2, "usable": 1, "timed_lag_ms": 31.0, "newest": newest },
                    { "device_id": 2, "device": "Neon B", "completed": 0, "usable": 0, "timed_lag_ms": null, "newest": null },
                ],
                "worst": newest,
            })
        );
        let (none, _) = crate::record::decide_end(Ok(Some("C:/rec/s1".into())), Ok(None), 0);
        assert_eq!(none.expect("stopped")["stopped"]["validation"], serde_json::Value::Null);
        let (failed, _) = crate::record::decide_end(Ok(Some("C:/rec/s1".into())), Err("boom".into()), 0);
        assert_eq!(failed.expect("stopped")["stopped"]["validation"], serde_json::Value::Null);
    }

    /// `stopped.quality`: the `{word, reasons}` Stop returned; `null` when none closed, the close failed, or the read failed.
    #[test]
    fn the_stopped_line_carries_the_quality() {
        use gazedeck_app::offline::{QualityWord, RecordingQuality};
        use gazedeck_core::recording::RecordingIntegrity;
        let integrity = || RecordingIntegrity {
            devices: vec![], journal_complete: true, journal_io_failures: 0, journal_truncated: false, consumer_complete: true,
        };
        let quality = RecordingQuality { word: QualityWord::Check, reasons: vec!["Not validated: x".into()], devices: vec![] };
        let closed = gazedeck_app::ClosedRecording::new("C:/rec/s1".into(), integrity(), None, Some(quality.clone()));
        let (line, outcome) = crate::record::decide_end(Ok(Some("C:/rec/s1".into())), Ok(Some(closed)), 0);
        assert!(outcome.is_ok());
        let line = line.expect("stopped");
        assert_eq!(line["stopped"]["quality"], serde_json::to_value(&quality).unwrap());
        assert_eq!(line["stopped"]["quality"], serde_json::json!({ "word": "check", "reasons": ["Not validated: x"], "devices": [] }));
        let unread = gazedeck_app::ClosedRecording::new("C:/rec/s1".into(), integrity(), None, None);
        assert_eq!(stopped_line(Some("C:/rec/s1"), 0, None, Some(&unread))["stopped"]["quality"], serde_json::Value::Null);
        let (none, _) = crate::record::decide_end(Ok(Some("C:/rec/s1".into())), Ok(None), 0);
        assert_eq!(none.expect("stopped")["stopped"]["quality"], serde_json::Value::Null);
        let (failed, _) = crate::record::decide_end(Ok(Some("C:/rec/s1".into())), Err("boom".into()), 0);
        assert_eq!(failed.expect("stopped")["stopped"]["quality"], serde_json::Value::Null);
    }

    /// A failed close is in band: `stopped.error` carries its text verbatim.
    #[test]
    fn stopped_line_carries_the_close_error() {
        assert_eq!(
            stopped_line(Some("C:/rec/s1"), 3, Some("recording teardown panicked"), None),
            serde_json::json!({ "stopped": {
                "session_dir": "C:/rec/s1", "stderr_dropped": 3, "error": "recording teardown panicked", "integrity": null,
                "validation": null, "problems": null, "quality": null
            } })
        );
        assert_eq!(
            stopped_line(None, 0, Some("boom"), None),
            serde_json::json!({ "stopped": { "session_dir": null, "stderr_dropped": 0, "error": "boom", "integrity": null, "validation": null, "problems": null, "quality": null } })
        );
    }

    /// `status` counts join the devices by `device_id`.
    #[test]
    fn status_reply_carries_validations() {
        let out = crate::stdout_queue::StdoutQueue::capturing();
        out.send(&serde_json::json!({ "command": "status", "result": status_with_two_devices() }));
        let line = out.captured().remove(0);
        let answer = &line["result"];
        let first = &answer["evidence"]["validations"][0];
        assert_eq!((first["completed"].as_u64(), first["usable"].as_u64()), (Some(1), Some(1)));
        let label = answer["devices"].as_array().unwrap().iter().find(|d| d["device_id"] == first["device_id"]).map(|d| &d["label"]);
        assert_eq!(label, Some(&serde_json::json!("Neon A")), "the count joins a device");
        assert_eq!(answer["evidence"]["validations"][1]["completed"], 0, "a device with none is listed at zero");
    }

    /// `evidence.write_failures`: the only live signal a stdout-only controller has before `stopped`.
    #[test]
    fn status_reply_carries_write_failures() {
        let out = crate::stdout_queue::StdoutQueue::capturing();
        out.send(&serde_json::json!({ "command": "status", "result": status_with_two_devices() }));
        let line = out.captured().remove(0);
        let answer = &line["result"];
        assert_eq!(answer["evidence"]["write_failures"], 12);
    }

    /// The `recording` line carries the free disk read: a number, or `null` with the reason.
    #[test]
    fn recording_line_carries_free_disk_bytes() {
        let ok = recording_line(Some("D:/s/1"), &Ok(123));
        assert_eq!(
            ok,
            serde_json::json!({ "recording": { "session_dir": "D:/s/1", "free_disk_bytes": 123, "free_disk_error": null } })
        );
        let failed = recording_line(Some("D:/s/1"), &Err("x".into()));
        assert_eq!(
            failed,
            serde_json::json!({ "recording": { "session_dir": "D:/s/1", "free_disk_bytes": null, "free_disk_error": "x" } })
        );
        assert!(failed.get("error").is_none());
    }

    /// A failed read keeps the whole status.
    #[test]
    fn status_answer_keeps_status_when_disk_read_fails() {
        let answer = status_answer(&status_with_two_devices(), &Err("the share is gone".into()));
        assert!(answer.get("error").is_none());
        assert!(answer["devices"].as_array().is_some_and(|d| d.len() == 2));
        assert!(answer["evidence"]["validations"].is_array());
        assert_eq!(answer["evidence"]["write_failures"], 12);
        assert!(answer["evidence"]["free_disk_bytes"].is_null());
        assert_eq!(answer["evidence"]["free_disk_error"], "the share is gone");
        let ok = status_answer(&status_with_two_devices(), &Ok(7));
        assert_eq!(ok["evidence"]["free_disk_bytes"], 7);
        assert!(ok["evidence"]["free_disk_error"].is_null());
    }

    /// A script reads the app's session lock, as the GUI does.
    #[test]
    fn status_answer_says_whether_the_session_is_locked() {
        assert_eq!(status_answer(&status_with_two_devices(), &Ok(1))["session_locked"], true);
    }

    /// A script that lost track (restart, reload) reads the open recording's age, marks and each device's episode in flight from `status`.
    #[test]
    fn status_answer_carries_age_marks_episode() {
        let answer = status_answer(&status_with_two_devices(), &Ok(7));
        let evidence = &answer["evidence"];
        assert_eq!(evidence["elapsed_s"], 125.5);
        assert_eq!(evidence["marks"], 3);
        assert_eq!(evidence["last_closed"]["dir"], "D:/s/0");
        assert!(evidence["last_closed"]["problems"].is_array());
        assert_eq!(evidence["last_closed"]["problems"][0], "Neon: 3 failed disk writes");
        assert!(evidence.get("last_closed_dir").is_none(), "the old key is gone");
        assert!(evidence["validations"][0]["episode_id"].is_null(), "no episode in flight");
        assert_eq!(evidence["validations"][1]["episode_id"], "ep-2");
        let stopping = stopping_line("stop requested", Some(&status_with_two_devices()));
        assert_eq!(stopping["validations"][1]["episode_id"], "ep-2");
    }

    /// `record` names each refused remembered address once per run, with its reason; an unanswered one is the GUI row's only.
    #[test]
    fn cli_record_reports_refused_remembered_address() {
        let mut status = status_with_two_devices();
        let at = |port: u16, refused: Option<&str>| gazedeck_app::RememberedAddress {
            device_type: gazedeck_core::device::DeviceType::TobiiG3,
            address: "192.0.2.30".into(),
            port,
            refused: refused.map(str::to_string),
        };
        status.remembered = vec![at(80, Some("answers, but GazeDeck cannot use it (x); check the tracker type and address, or remove it")), at(81, None)];
        let mut told = std::collections::HashSet::new();
        let lines = crate::remembered_refusals(&status, &mut told);
        assert_eq!(lines.len(), 1, "{lines:?}");
        let r = &lines[0]["remembered_refused"];
        assert_eq!((r["address"].as_str(), r["port"].as_u64()), (Some("192.0.2.30"), Some(80)));
        assert!(r["refused"].as_str().is_some_and(|s| s.contains("cannot use it")), "{r}");
        assert!(crate::remembered_refusals(&status, &mut told).is_empty(), "a later scan repeats nothing");
    }
}
