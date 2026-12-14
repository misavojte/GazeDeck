//! Listing finished recordings: `recorded_sessions`, `read_manifest`, the folder-opening check, `analysis_status` and their DTOs.





use super::delivery::*;
use super::fixations::*;
use super::validation::*;
use super::recording_quality::{DeviceFooter, LossCounts, ProbeCounts};

use std::path::{Path, PathBuf};

use serde::Serialize;

use gazedeck_analysis::fixations::OfflineFixationConfig;
use gazedeck_analysis::recorded_session::{read_jsonl_zst, JournalRow};
use gazedeck_core::recording_format::{JOURNAL_FILE, MANIFEST_FILE};
use gazedeck_core::recording::RecordingIntegrity;

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct SessionAnalysisStatus {
    /// Echoed so the caller keys results by session, not by order.
    pub path: String,
    pub fixations: Option<FixationsStatus>,
    pub delivery: Option<DeliveryStatus>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct RecordedSessionInfo {
    pub session_id: String,
    pub label: Option<String>,
    pub started_at: Option<String>,
    /// What every client names the recording by: the participant rule's base (`participant_base`: label trimmed, else the first 8 characters of `session_id`).
    pub name: String,
    /// The start as clients show it: `started_at` local `YYYY-MM-DD HH:MM`, else the folder's start stamp, else "Unknown date".
    pub started_label: String,
    /// Footer `stopped_at` minus `started_at`, seconds; `None` when not closed or either stamp is unreadable.
    pub duration_s: Option<f64>,
    pub dir_name: String,
    pub path: String,
    pub device_count: usize,
    /// Manifest devices with their last battery reading; empty when the manifest is unreadable.
    pub devices: Vec<super::listed_device::ListedDevice>,
    /// The journal read to its end; `false` when cut short (crash, power loss), so a missing battery reading may be lost, not absent. `None` when not read (refused format) or unreadable (named in `problems`).
    pub journal_complete: Option<bool>,
    pub profile_name: Option<String>,
    pub profile_id: Option<String>,
    /// Device labels whose poses were solved under datasheet camera values (manifest
    /// `calibration.source` `spec_default`): their surface coordinates carry the datasheet's
    /// error. Empty when none, or the manifest is unreadable.
    pub datasheet_calibration: Vec<String>,
    /// `None` when the recording can restore its study profile
    /// (`GazeDeck::restore_profile_from_recording`), else restore's own refusal sentence.
    pub profile_restore_refusal: Option<String>,
    /// footer.json is present and parses as JSON. `false` while another process writes it,
    /// after a crash, or when copied without it.
    pub closed: bool,
    /// The footer's `integrity` (`RecordingIntegrity::from_footer`), each device labelled as the manifest names it ([`name_as_manifest`]; footer label when the manifest lacks it). `None` when not closed
    /// or the footer states no completeness (unknown).
    pub integrity: Option<RecordingIntegrity>,
    /// `integrity.complete()`; `None` exactly when `integrity` is.
    pub complete: Option<bool>,
    /// Why an existing footer.json could not be read or parsed; `None` when closed or no footer.
    pub footer_error: Option<String>,
    /// Why this build does not analyse the recording (older or unreadable format), naming the GazeDeck version and build that recorded it when the manifest does; `None` when it does.
    pub analysis_refusal: Option<String>,
    /// Its format, when this build refuses it as another format (manifest parses, `schema_version` is not this build's); `None` otherwise.
    pub other_format: Option<String>,
    /// Start counts this row as an other-format recording: refused by format (`other_format` set) and `export/` holds no gazeMapper export. Decided here so CLI and GUI count the same rows.
    pub counts_at_start: bool,
    /// One sentence per incomplete part (`RecordingIntegrity::problems`, devices named as `integrity` names them); not closed ->
    /// [`NOT_CLOSED`] (+ `footer_error`); completeness unknown -> [`UNKNOWN_COMPLETENESS`].
    /// An unreadable journal adds one sentence (battery readings unknown). Empty only when
    /// `complete == Some(true)`, so `if problems` never reads unknown as whole.
    pub problems: Vec<String>,
    /// The lines of `problems` about no one device (all but `integrity` device lines): quality says these to every device, the device lines to their own.
    #[serde(skip)]
    pub(crate) wide_problems: Vec<String>,
    /// `validation_summary`: `None` when `validation/` holds nothing, or the listing read no journal.
    pub validation: Option<ValidationSummary>,
    /// The app's verdict, shown as given; `None` (not judged) from `recorded_sessions_without_journals` and for another format (`other_format` set).
    pub quality: Option<super::recording_quality::RecordingQuality>,
    /// The label offered for the next participant: `start_check::next_label` of `label` among the labels of rows with the same `profile_id` (none = one group). `None` without label or trailing number (after one retake letter b-z after a digit), and always from `listed_recording` (only `listing` fills it).
    pub next_label: Option<String>,
}

/// ` It was recorded by ...` for a refused recording: version = `0.<format>` (root `Cargo.toml`); no format read: the manifest's own version.
fn recorded_by(manifest: &serde_json::Value, format: Option<gazedeck_core::recording_format::FormatVersion>) -> String {
    let text = |p: &str| manifest.pointer(p).and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    let from_format = format.map(|f| format!("0.{f}"));
    let version = from_format.or_else(|| text("/software/version").map(String::from));
    let what = match (version, text("/software/build_commit")) {
        (Some(v), Some(c)) => format!("GazeDeck {v}, build {c}; export it with that version"),
        (Some(v), None) => format!("GazeDeck {v}; export it with that version"),
        (None, Some(c)) => format!("GazeDeck build {c}; export it with that build"),
        (None, None) => return String::new(),
    };
    format!(" It was recorded by {what}.")
}

/// A gazeMapper export exists: `export/gazedeck_export.json`, or one per device folder under `export/`.
fn exported(dir: &Path) -> bool {
    let root = dir.join(super::DEFAULT_EXPORT_DIR);
    let report = gazedeck_analysis::export::REPORT_FILE;
    root.join(report).is_file()
        || std::fs::read_dir(&root).into_iter().flatten().flatten().any(|e| e.path().join(report).is_file())
}

const NOT_CLOSED: &str = "footer.json missing or unreadable: the recording did not close (crashed, still being written, or copied without it); its last rows may be missing.";

/// Parses but lacks a key the writer puts there: unknown, never complete.
const UNKNOWN_COMPLETENESS: &str = "footer.json states no completeness: see footer.json";

/// (per-device lines, recording-wide lines); both together are `problems`.
pub(crate) fn listing_problems(closed: bool, integrity: Option<&RecordingIntegrity>, footer_error: Option<&str>) -> (Vec<String>, Vec<String>) {
    match (closed, integrity, footer_error) {
        (true, Some(i), _) => (i.device_problems(), i.recording_problems()),
        (true, None, _) => (Vec::new(), vec![UNKNOWN_COMPLETENESS.to_string()]),
        (false, _, Some(e)) => (Vec::new(), vec![format!("{NOT_CLOSED} {e}")]),
        (false, _, None) => (Vec::new(), vec![NOT_CLOSED.to_string()]),
    }
}

/// Label each integrity device as manifest `devs` names it (`manifest_device_name`), so one fault has one name in every field; a device the manifest lacks keeps its footer label.
pub(crate) fn name_as_manifest(integrity: &mut RecordingIntegrity, devs: &[serde_json::Value]) {
    for d in &mut integrity.devices {
        if let Some(m) = devs.iter().find(|m| m.get("device_id").and_then(serde_json::Value::as_u64) == Some(u64::from(d.device_id))) {
            d.label = manifest_device_name(m);
        }
    }
}

/// [`name_as_manifest`] reading `dir`'s manifest; unreadable: labels kept.
pub(crate) fn name_as_manifest_in(integrity: &mut RecordingIntegrity, dir: &Path) {
    if let Ok(m) = read_manifest(dir) {
        name_as_manifest(integrity, m.get("devices").and_then(serde_json::Value::as_array).map_or(&[][..], Vec::as_slice));
    }
}

/// What both analyses produced, for many recordings in one call. Reads only small JSON
/// headers (no gaze or pose row decoded). An unreadable half reports `None`, never fails the batch.
#[must_use]
pub fn analysis_status(
    paths: Vec<String>,
    config_for: &dyn Fn(&Path) -> Option<OfflineFixationConfig>,
) -> Vec<SessionAnalysisStatus> {
    paths
        .into_iter()
        .map(|path| {
            let dir = PathBuf::from(&path);
            let delivery = gazedeck_analysis::delivery::DeliveryReport::read(&dir)
                .ok()
                .flatten()
                .map(|r| DeliveryStatus::of(&dir, r));
            SessionAnalysisStatus {
                fixations: read_fixations_status(&dir, config_for(&dir).as_ref()).ok().flatten(),
                delivery,
                path,
            }
        })
        .collect()
}

/// Reshaped from the core report so the IPC wire shape is independent of `analysis` internals.
///
/// # Errors
///
/// The report exists but cannot be parsed.
pub fn read_delivery_detail(dir: &Path) -> Result<Option<DeliveryDetail>, String> {
    let Some(report) = gazedeck_analysis::delivery::DeliveryReport::read(dir)? else {
        return Ok(None);
    };
    let rules_match_current = report.rules_match();
    let devices = report
        .devices
        .into_iter()
        .map(|d| DeviceDeliveryDetail {
            label: d.label,
            a_ms: d.a_ms.as_ref().map(PercentilesDto::from),
            offset_source: d.offset_source,
            b_ms: d.b_ms.as_ref().map(PercentilesDto::from),
            pose: d.pose.as_ref().map(PoseDeliveryDetail::from),
        })
        .collect();
    let consumers = report
        .consumers
        .into_iter()
        .map(|c| ConsumerDeliveryDetail {
            peer: c.peer,
            c_rt_ms: c.c_rt_ms.as_ref().map(PercentilesDto::from),
            c_fwd_ms: c.c_fwd_ms.as_ref().map(PercentilesDto::from),
            c_back_ms: c.c_back_ms.as_ref().map(PercentilesDto::from),
            d1_ms: c.d1_ms.as_ref().map(PercentilesDto::from),
            ping_rtt_ms: c.ping_rtt_ms.as_ref().map(PercentilesDto::from),
            same_clock: c.same_clock,
        })
        .collect();
    Ok(Some(DeliveryDetail {
        generated_at: report.generated_at,
        devices,
        consumers,
        flags: report.flags,
        gazedeck_version: report.gazedeck_version,
        build_commit: report.build_commit,
        analysis_revision: report.analysis_revision,
        rules_match_current,
    }))
}

/// Every recording under `sessions_dir`, newest first; `profiles` feed `profile_restore_refusal`.
/// A session with a missing or unreadable manifest is still listed under its directory name.
///
/// # Errors
///
/// `sessions_dir` exists but cannot be read; a missing one is an empty list.
pub fn recorded_sessions(
    sessions_dir: &Path,
    profiles: &[crate::config::StudyProfile],
) -> Result<Vec<RecordedSessionInfo>, String> {
    listing(sessions_dir, profiles, true, &chrono::Local)
}

/// `recorded_sessions` with `started_label` in `zone`: golden samples equal on every host.
#[cfg(test)]
pub(crate) fn recorded_sessions_in<Tz: chrono::TimeZone>(
    sessions_dir: &Path,
    profiles: &[crate::config::StudyProfile],
    zone: &Tz,
) -> Result<Vec<RecordedSessionInfo>, String>
where
    Tz::Offset: std::fmt::Display,
{
    listing(sessions_dir, profiles, true, zone)
}

/// `recorded_sessions` without decoding any journal: `last_battery` and `journal_complete`
/// null. For callers that need neither, under a time bound or per trigger (a journal decode
/// is ~20x the rest of an entry).
///
/// # Errors
///
/// As `recorded_sessions`.
pub(crate) fn recorded_sessions_without_journals(
    sessions_dir: &Path,
    profiles: &[crate::config::StudyProfile],
) -> Result<Vec<RecordedSessionInfo>, String> {
    listing(sessions_dir, profiles, false, &chrono::Local)
}

fn listing<Tz: chrono::TimeZone>(
    sessions_dir: &Path,
    profiles: &[crate::config::StudyProfile],
    read_journals: bool,
    zone: &Tz,
) -> Result<Vec<RecordedSessionInfo>, String>
where
    Tz::Offset: std::fmt::Display,
{
    if !sessions_dir.exists() {
        return Ok(Vec::new());
    }

    let entries = std::fs::read_dir(sessions_dir)
        .map_err(|e| format!("cannot read {}: {e}", sessions_dir.display()))?;

    let mut sessions: Vec<RecordedSessionInfo> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| listed_recording_in(&e.path(), Some(profiles), read_journals, zone))
        .collect();
    // Newest first by the instant it started: a folder name is local time, wrong across DST or time zones. Undated last.
    sessions.sort_by(|a, b| (started_ms(b), &b.dir_name).cmp(&(started_ms(a), &a.dir_name)));
    fill_next_labels(&mut sessions);
    Ok(sessions)
}

/// Each row's `next_label` among its own profile's labels: another study's P15 never pushes this one's offer.
fn fill_next_labels(sessions: &mut [RecordedSessionInfo]) {
    let mut taken: std::collections::HashMap<Option<String>, Vec<String>> = std::collections::HashMap::new();
    for s in sessions.iter() {
        if let Some(label) = &s.label {
            taken.entry(s.profile_id.clone()).or_default().push(label.clone());
        }
    }
    for s in sessions.iter_mut() {
        let labels = taken.get(&s.profile_id).map_or(&[][..], Vec::as_slice);
        s.next_label = s.label.as_deref().and_then(|l| crate::start_check::next_label(l, labels));
    }
}

fn started_ms(info: &RecordedSessionInfo) -> Option<i64> {
    Some(chrono::DateTime::parse_from_rfc3339(info.started_at.as_deref()?).ok()?.timestamp_millis())
}

/// `started_at` (RFC 3339) as `YYYY-MM-DD HH:MM` in `zone`; else the folder name's stamp, read with the writer's format; else "Unknown date".
fn started_label<Tz: chrono::TimeZone>(started_at: Option<&str>, dir_name: &str, zone: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    const SHOWN: &str = "%Y-%m-%d %H:%M";
    if let Some(t) = started_at.and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()) {
        return t.with_timezone(zone).format(SHOWN).to_string();
    }
    chrono::NaiveDateTime::parse_and_remainder(dir_name, gazedeck_core::recording_format::FOLDER_STAMP_FORMAT)
        .map_or_else(|_| "Unknown date".to_string(), |(t, _)| t.format(SHOWN).to_string())
}

/// One recording as the listing gives it; the study bundle and gazeMapper report take its `quality`.
/// `profiles` `None`: `profile_restore_refusal` not judged (quality never reads it).
pub(crate) fn listed_recording(
    path: &Path,
    profiles: Option<&[crate::config::StudyProfile]>,
    read_journals: bool,
) -> RecordedSessionInfo {
    listed_recording_in(path, profiles, read_journals, &chrono::Local)
}

fn listed_recording_in<Tz: chrono::TimeZone>(
    path: &Path,
    profiles: Option<&[crate::config::StudyProfile]>,
    read_journals: bool,
    zone: &Tz,
) -> RecordedSessionInfo
where
    Tz::Offset: std::fmt::Display,
{
    // `..` or a root has no file name.
    let dir_name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());

    let mut info = RecordedSessionInfo {
        session_id: dir_name.clone(),
        label: None,
        started_at: None,
        name: String::new(),
        started_label: String::new(),
        duration_s: None,
        dir_name,
        path: path.to_string_lossy().to_string(),
        device_count: 0,
        devices: Vec::new(),
        journal_complete: None,
        profile_name: None,
        profile_id: None,
        datasheet_calibration: Vec::new(),
        profile_restore_refusal: None,
        closed: false,
        integrity: None,
        complete: None,
        footer_error: None,
        analysis_refusal: None,
        other_format: None,
        counts_at_start: false,
        problems: Vec::new(),
        wide_problems: Vec::new(),
        validation: None,
        quality: None,
        next_label: None,
    };
    let mut stopped_at: Option<String> = None;
    let mut footer_devices: Option<Vec<FooterDevice>> = None;
    let mut loss = None;
    let mut journal = None;
    let mut datasheet = Vec::new();
    // Unreadable manifest: validation assumed on, so no episode is never excused.
    let mut validates = true;
    match read_footer(path) {
        Ok(Some(footer)) => {
            info.closed = true;
            info.complete = footer.integrity.as_ref().map(RecordingIntegrity::complete);
            info.integrity = footer.integrity;
            stopped_at = footer.stopped_at;
            footer_devices = footer.devices;
        }
        Ok(None) => {}
        Err(e) => info.footer_error = Some(e),
    }
    // Unreadable journal: said after the integrity lines.
    let mut journal_problem = None;

    let manifest = read_manifest(path);
    if let Some(profiles) = profiles {
        info.profile_restore_refusal = crate::profile_transfer::restore_refusal(&manifest, profiles);
    }
    if let Err(e) = &manifest {
        info.analysis_refusal = Some(format!("{e}, so it cannot be analysed or exported."));
    }
    if let Ok(j) = manifest {
        if let Err(refusal) = gazedeck_core::recording_format::FormatVersion::check_manifest(&j) {
            let format = match &refusal {
                gazedeck_core::recording_format::FormatRefusal::NotCurrent(v) => Some(*v),
                _ => None,
            };
            info.analysis_refusal = Some(format!("{refusal}{}", recorded_by(&j, format)));
            if let gazedeck_core::recording_format::FormatRefusal::NotCurrent(v) = refusal {
                info.other_format = Some(v.to_string());
                info.counts_at_start = !exported(path);
            }
        }
        if let Some(id) = j.get("session_id").and_then(|v| v.as_str()) {
            info.session_id = id.to_string();
        }
        info.label = j.get("label").and_then(|v| v.as_str()).map(String::from);
        info.started_at = j.get("started_at").and_then(|v| v.as_str()).map(String::from);
        if info.closed {
            info.duration_s = duration_s(stopped_at.as_deref(), info.started_at.as_deref());
        }
        // One decode feeds batteries and the validation summary.
        if read_journals && info.analysis_refusal.is_none() {
            journal = Some(read_jsonl_zst::<JournalRow>(&path.join(JOURNAL_FILE)));
        }
        if let Some(devs) = j.get("devices").and_then(|v| v.as_array()) {
            info.device_count = devs.len();
            datasheet = datasheet_devices(devs);
            info.datasheet_calibration = datasheet.iter().map(|(_, n)| n.clone()).collect();
            loss = Some(footer_gaze_loss(footer_devices.as_deref(), devs));
            let stop = stopped_at.as_deref().and_then(unix_s);
            let listed = super::listed_device::ListedDevice::of_recording(devs, journal.as_ref(), stop);
            info.devices = listed.devices;
            info.journal_complete = listed.journal_complete;
            journal_problem = listed.problem;
            if let Some(i) = info.integrity.as_mut() {
                name_as_manifest(i, devs);
            }
        }
        if let Some(prof) = j.get("profile") {
            info.profile_name = prof.get("name").and_then(|v| v.as_str()).map(String::from);
            info.profile_id = prof.get("id").and_then(|v| v.as_str()).map(String::from);
            validates = prof.get("validation_enabled").and_then(serde_json::Value::as_bool).unwrap_or(true);
        }
    }
    info.name = gazedeck_analysis::recorded_session::participant_base(info.label.as_deref(), &info.session_id);
    info.started_label = started_label(info.started_at.as_deref(), &info.dir_name, zone);
    // Outside the manifest block: a torn or unreadable manifest still states its integrity lines.
    let (device_lines, mut wide) = listing_problems(info.closed, info.integrity.as_ref(), info.footer_error.as_deref());
    wide.extend(journal_problem);
    info.problems = device_lines.into_iter().chain(wide.iter().cloned()).collect();
    info.wide_problems = wide;
    if read_journals {
        // A recording this build refuses: its artefacts are not read.
        info.validation = if info.analysis_refusal.is_some() {
            None
        } else {
            match &journal {
                Some(read) => validation_summary_with_journal(path, read.as_ref().ok().map(|(rows, _)| rows.as_slice())),
                None => validation_summary(path),
            }
        };
        let loss = loss.unwrap_or_else(|| footer_gaze_loss(footer_devices.as_deref(), &[]));
        let rows = journal.as_ref().and_then(|r| r.as_ref().ok()).map(|(rows, _)| rows.as_slice());
        // Another format: a software refusal, not a data verdict; its damage stays in `problems`.
        info.quality = info
            .other_format
            .is_none()
            .then(|| super::recording_quality::recording_quality(&info, validates, &loss, &datasheet, rows));
    }
    info
}

/// An RFC 3339 stamp as Unix seconds.
fn unix_s(stamp: &str) -> Option<f64> {
    // Millisecond resolution is far below a battery reading's age.
    #[allow(clippy::cast_precision_loss)]
    let s = chrono::DateTime::parse_from_rfc3339(stamp).ok()?.timestamp_millis() as f64 / 1000.0;
    Some(s)
}

/// How long the recording ran, from the footer's `stopped_at`.
fn duration_s(stopped_at: Option<&str>, started_at: Option<&str>) -> Option<f64> {
    let stop = chrono::DateTime::parse_from_rfc3339(stopped_at?).ok()?;
    let start = chrono::DateTime::parse_from_rfc3339(started_at?).ok()?;
    // Millisecond resolution is far below what a duration column shows.
    #[allow(clippy::cast_precision_loss)]
    let seconds = (stop - start).num_milliseconds() as f64 / 1000.0;
    (seconds >= 0.0).then_some(seconds)
}

/// The part of footer.json the listing reads; serde skips every other block unbuilt.
#[derive(serde::Deserialize)]
struct FooterHead {
    stopped_at: Option<String>,
    totals: Option<serde_json::Value>,
    devices: Option<Vec<FooterDeviceHead>>,
}

#[derive(serde::Deserialize, Serialize)]
struct FooterDeviceHead {
    #[serde(skip_serializing_if = "Option::is_none")]
    device_id: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    integrity: Option<serde_json::Value>,
    /// Not reserialised: `RecordingIntegrity::from_footer` reads the rest.
    #[serde(default, skip_serializing)]
    q3_data_loss: Option<LossCounts>,
    #[serde(default, skip_serializing)]
    time_echo: Option<FooterProbeHead>,
}

/// Footer `time_echo`, counted only.
#[derive(serde::Deserialize)]
struct FooterProbeHead {
    samples: Vec<serde::de::IgnoredAny>,
    #[serde(default)]
    exchanges_recorded: u64,
}

/// A footer device as the gaze loss reads it.
struct FooterDevice {
    device_id: Option<serde_json::Value>,
    /// `{label, device_id}`: named by [`manifest_device_name`] when the manifest lacks the device.
    own_name: serde_json::Value,
    counts: Option<LossCounts>,
    probe: Option<ProbeCounts>,
}

/// Each footer device's gaze loss and probe counts, named as the manifest names it; a manifest device missing from
/// the footer has no counts. `None` footer devices: footer unread, nothing said.
fn footer_gaze_loss(footer: Option<&[FooterDevice]>, manifest: &[serde_json::Value]) -> Vec<DeviceFooter> {
    let Some(footer) = footer else { return Vec::new() };
    let same = |f: &FooterDevice, m: &serde_json::Value| f.device_id.is_some() && f.device_id.as_ref() == m.get("device_id");
    let id = |v: Option<&serde_json::Value>| v.and_then(serde_json::Value::as_u64).and_then(|n| u32::try_from(n).ok());
    let mut loss: Vec<DeviceFooter> = footer
        .iter()
        .map(|f| {
            let m = manifest.iter().find(|m| same(f, m));
            DeviceFooter {
                device: manifest_device_name(m.unwrap_or(&f.own_name)),
                device_id: id(f.device_id.as_ref()),
                tracker: m.and_then(gazedeck_core::recording_format::manifest_device_type),
                counts: f.counts,
                probe: f.probe,
            }
        })
        .collect();
    for m in manifest.iter().filter(|m| !footer.iter().any(|f| same(f, m))) {
        loss.push(DeviceFooter { device: manifest_device_name(m), device_id: id(m.get("device_id")), tracker: gazedeck_core::recording_format::manifest_device_type(m), counts: None, probe: None });
    }
    loss
}

/// What the listing reads of footer.json, parsed once.
struct Footer {
    /// `None`: completeness unknown.
    integrity: Option<RecordingIntegrity>,
    stopped_at: Option<String>,
    /// `None`: footer of another shape.
    devices: Option<Vec<FooterDevice>>,
}

/// footer.json: `Ok(None)` no footer (not closed), `integrity` `None` closed with completeness unknown,
/// `Err` an existing footer unreadable or not JSON; with `stopped_at` and per-device gaze loss counts.
fn read_footer(dir: &Path) -> Result<Option<Footer>, String> {
    let file = gazedeck_core::recording_format::FOOTER_FILE;
    let bytes = match std::fs::read(dir.join(file)) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{file} could not be read: {e}")),
    };
    match serde_json::from_slice::<FooterHead>(&bytes) {
        Ok(head) => {
            let own: Vec<FooterDevice> = head
                .devices
                .iter()
                .flatten()
                .map(|d| FooterDevice {
                    device_id: d.device_id.clone(),
                    own_name: serde_json::json!({ "label": d.label, "device_id": d.device_id }),
                    counts: d.q3_data_loss,
                    probe: d.time_echo.as_ref().map(|t| ProbeCounts { batches: t.samples.len(), exchanges: t.exchanges_recorded }),
                })
                .collect();
            let devices = head.devices.map(|d| serde_json::to_value(d).unwrap_or_default());
            let footer = serde_json::json!({ "totals": head.totals, "devices": devices });
            Ok(Some(Footer { integrity: RecordingIntegrity::from_footer(&footer), stopped_at: head.stopped_at, devices: Some(own) }))
        }
        // Valid JSON of another shape: closed, completeness unknown.
        Err(_) if serde_json::from_slice::<serde::de::IgnoredAny>(&bytes).is_ok() => Ok(Some(Footer { integrity: None, stopped_at: None, devices: None })),
        Err(e) => Err(format!("{file} is not valid JSON ({e}): torn or cut short")),
    }
}

/// Id and name ([`manifest_device_name`]) of `devices[]` entries with `calibration.source` `spec_default`; id `None` when not numeric (said to every device).
fn datasheet_devices(devices: &[serde_json::Value]) -> Vec<(Option<u32>, String)> {
    devices
        .iter()
        .filter(|d| gazedeck_core::recording_format::manifest_calibration_source(d) == "spec_default")
        .map(|d| (d.get("device_id").and_then(serde_json::Value::as_u64).and_then(|n| u32::try_from(n).ok()), manifest_device_name(d)))
        .collect()
}

/// The one name a recorded device has: label, else model and hardware id, else `device <id>`.
pub(crate) fn manifest_device_name(d: &serde_json::Value) -> String {
    let text = |key: &str| d.get(key).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let label = text("label");
    if !label.is_empty() {
        return label;
    }
    let model = format!("{} {}", text("device_type"), text("hardware_id")).trim().to_string();
    if !model.is_empty() {
        return model;
    }
    match d.get("device_id").and_then(serde_json::Value::as_u64) {
        Some(id) => format!("device {id}"),
        None => "device".into(),
    }
}

/// Why a recording's manifest did not read: the clause restore and the listing each end with their own consequence; never names the absolute path.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ManifestUnread {
    #[error("This recording's {MANIFEST_FILE} cannot be read (not found)")]
    NotFound,
    #[error("This recording's {MANIFEST_FILE} cannot be read ({0})")]
    Io(std::io::Error),
    #[error("This recording's {MANIFEST_FILE} is not valid JSON ({0})")]
    Json(serde_json::Error),
}

impl ManifestUnread {
    /// The gate's error as the listing says it, so a gated reader and the listing row never disagree; `Err`: the format refusal, said by its own sentence.
    pub(crate) fn of(e: gazedeck_core::recording_format::ManifestFileError) -> Result<Self, gazedeck_core::recording_format::FormatRefusal> {
        use gazedeck_core::recording_format::ManifestFileError as E;
        match e {
            E::NotFound { .. } => Ok(Self::NotFound),
            E::Io { source, .. } => Ok(Self::Io(source)),
            E::Json { source, .. } => Ok(Self::Json(source)),
            E::Format(r) => Err(r),
        }
    }
}

/// The manifest as JSON, any format: a recording this build refuses to analyse is still listed. The one ungated reader (`core/tests/layering.rs`); every other goes through `ManifestFile::read`. Bytes as the gate reads them, so both say one thing of one file.
fn read_manifest(session_dir: &Path) -> Result<serde_json::Value, ManifestUnread> {
    let bytes = match std::fs::read(session_dir.join(MANIFEST_FILE)) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(ManifestUnread::NotFound),
        Err(e) => return Err(ManifestUnread::Io(e)),
    };
    serde_json::from_slice(&bytes).map_err(ManifestUnread::Json)
}

/// A recording's identity as its listing row states it, any format: an exclusion is a listing decision (row `session_id` + `profile.id`), so another format stays excludable.
pub(super) struct ListedIdentity {
    /// Manifest `session_id`, else the folder name, as the row's.
    pub(super) session_id: String,
    pub(super) profile_id: Option<String>,
    /// The row's name: the label's base.
    pub(super) name: String,
    /// As `recordings[].participants[].name` reads them: one device the base, more `<base> / <device>` each in manifest order; the base alone when the format is unknown.
    pub(super) participants: Vec<String>,
}

/// [`ListedIdentity`] of `path`; `None` when the manifest cannot be read.
pub(super) fn listed_identity(path: &Path) -> Option<ListedIdentity> {
    use gazedeck_core::recording_format::{FormatRefusal, FormatVersion};
    let j = read_manifest(path).ok()?;
    let dir_name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    let session_id = j.get("session_id").and_then(|v| v.as_str()).map_or(dir_name, String::from);
    let name = gazedeck_analysis::recorded_session::participant_base(j.get("label").and_then(|v| v.as_str()), &session_id);
    let labels: Vec<String> = match FormatVersion::check_manifest(&j) {
        Ok(_) => serde_json::from_value::<gazedeck_analysis::recorded_session::Manifest>(j.clone())
            .map(|m| m.devices.into_iter().map(|d| d.label).collect())
            .unwrap_or_default(),
        // Never read as this build's `Manifest`: device names as the listing reads them.
        Err(FormatRefusal::NotCurrent(_)) => j.get("devices").and_then(|v| v.as_array()).map(|d| d.iter().map(manifest_device_name).collect()).unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    let participants = if labels.len() > 1 { labels.iter().map(|l| format!("{name} / {l}")).collect() } else { vec![name.clone()] };
    Some(ListedIdentity { session_id, profile_id: manifest_profile_id(&j).map(String::from), name, participants })
}

/// `profile.id` of a manifest's JSON.
pub(crate) fn manifest_profile_id(manifest: &serde_json::Value) -> Option<&str> {
    manifest.get("profile")?.get("id")?.as_str()
}

/// Words naming a shared folder in [`checked_folder`]'s refusals, so each opener names its own root.
pub(crate) struct OpenRoot {
    noun: &'static str,
    holds: &'static str,
    one: &'static str,
}

pub(crate) const SESSIONS_ROOT: OpenRoot =
    OpenRoot { noun: "sessions folder", holds: "every profile's recordings", one: "one recording's folder" };
pub(crate) const EXPORTS_ROOT: OpenRoot =
    OpenRoot { noun: "exports folder", holds: "every study export", one: "one study export's folder" };

/// Whether `target` may be shown in the file manager: a folder under `root` (as settings
/// spell it, named by `kind`), never the shared root itself or outside it.
/// Blocking: canonicalising a synced path can stall.
///
/// Existence first, so a missing folder keeps its "is gone" sentence (the GUI reloads its
/// list on it) and nothing is created. The root or an ancestor of it is refused. Inside = canonical
/// target strictly under canonical root, or target as spelled strictly under `root`
/// (a junction recording inside the root still opens). Sentences use paths as given, not `\\?\`.
pub(crate) fn checked_folder(root: &Path, target: &Path, kind: &OpenRoot) -> Result<(), String> {
    if target.as_os_str().is_empty() {
        return Err("No folder was named to open.".to_string());
    }
    match std::fs::metadata(target) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Err(format!("{} is a file, not a folder.", target.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("The folder {} is gone; it was moved or deleted outside GazeDeck.", target.display()));
        }
        Err(e) => return Err(format!("Cannot open the folder {}: {e}", target.display())),
    }
    let canonical_root = std::fs::canonicalize(root).map_err(|e| {
        format!(
            "The {} {} cannot be read ({e}), so {} is not inside it.",
            kind.noun,
            root.display(),
            target.display()
        )
    })?;
    let canonical_target =
        std::fs::canonicalize(target).map_err(|e| format!("Cannot open the folder {}: {e}", target.display()))?;
    // The root or an ancestor of it, as resolved or as spelled (a symlinked root): it holds the root.
    if canonical_root.starts_with(&canonical_target) || on_spelled_path(root, &canonical_target) {
        return Err(format!(
            "GazeDeck opens {}, never the {} {}: it holds {}.",
            kind.one,
            kind.noun,
            root.display(),
            kind.holds
        ));
    }
    let canonically_inside =
        canonical_target.strip_prefix(&canonical_root).is_ok_and(|rest| !rest.as_os_str().is_empty());
    if canonically_inside || lexically_inside(root, target) {
        Ok(())
    } else {
        Err(format!("{} is not inside the {} {}.", target.display(), kind.noun, root.display()))
    }
}

/// A folder on `root`'s path as spelled resolves to `canonical_target`: with the root itself a link to another disk, its spelled parent still holds it.
fn on_spelled_path(root: &Path, canonical_target: &Path) -> bool {
    root.ancestors().skip(1).any(|a| std::fs::canonicalize(a).is_ok_and(|a| a == canonical_target))
}

/// Absolute, no `..`, strict descendant of `root` as spelled (case ignored on Windows).
fn lexically_inside(root: &Path, target: &Path) -> bool {
    use std::path::Component;
    if !target.is_absolute() || target.components().any(|c| c == Component::ParentDir) {
        return false;
    }
    let same = |a: &std::ffi::OsStr, b: &std::ffi::OsStr| {
        if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
    };
    let mut rest = target.components();
    for r in root.components() {
        match rest.next() {
            Some(t) if same(t.as_os_str(), r.as_os_str()) => {}
            _ => return false,
        }
    }
    rest.next().is_some()
}

/// Opens `path` as spelled: given a canonical `\\?\` path, explorer opens a default folder and exits 0.
#[cfg(not(test))]
pub(crate) fn launch(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let opener = "explorer";
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(target_os = "linux")]
    let opener = "xdg-open";

    std::process::Command::new(opener)
        .arg(path)
        .spawn()
        .map_err(|e| format!("Failed to open folder: {e}"))?;
    Ok(())
}

/// Parallel tests: assert on your own temp path, never the length.
#[cfg(test)]
pub(crate) static LAUNCHED: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

/// Test launcher: records the path (only unit tests in `app/src` get it).
#[cfg(test)]
pub(crate) fn launch(path: &Path) -> Result<(), String> {
    LAUNCHED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(path.to_path_buf());
    Ok(())
}

/// Selects the file `path` in the host's file manager (Windows `explorer /select,`, macOS
/// `open -R`; elsewhere its folder opens).
#[cfg(not(test))]
pub(crate) fn reveal_file(path: &Path) -> Result<(), String> {
    let mut command;
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt as _;
        command = std::process::Command::new("explorer");
        // One raw argument: explorer parses `/select,` unquoted.
        command.raw_arg(format!("/select,\"{}\"", path.display()));
    }
    #[cfg(target_os = "macos")]
    {
        command = std::process::Command::new("open");
        command.arg("-R").arg(path);
    }
    #[cfg(target_os = "linux")]
    {
        command = std::process::Command::new("xdg-open");
        command.arg(path.parent().unwrap_or(path));
    }
    command.spawn().map_err(|e| format!("Failed to show the file: {e}"))?;
    Ok(())
}

/// As [`LAUNCHED`].
#[cfg(test)]
pub(crate) static REVEALED: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

/// Test revealer: records the path.
#[cfg(test)]
pub(crate) fn reveal_file(path: &Path) -> Result<(), String> {
    REVEALED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(path.to_path_buf());
    Ok(())
}
