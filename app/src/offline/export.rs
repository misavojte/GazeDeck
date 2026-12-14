//! gazeMapper export of a finished recording: destination, tracker name, nod starts.
//! Writers are `gazedeck_analysis::export`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Serialize;
use gazedeck_analysis::export::{DeviceExport, DeviceExportRequest, EpisodeSpan, NotesCsv};
use gazedeck_analysis::recorded_session::{JournalRow, RecordedDevice, RecordedSession};
use gazedeck_core::recording_format::{GazePayloadBytes, JournalEvent};
use gazedeck_core::device::DeviceType;
use gazedeck_core::recording_format::VALIDATION_DIR;
use gazedeck_core::validation::{ArtefactReadError, NodBoundary, ValidationArtefact, INFERRED_S_PER_TARGET};

/// Default export folder inside the recording. Device folders sit directly in it: a second
/// copy of the recording name would push plane files past Windows' 260-character paths.
pub const DEFAULT_EXPORT_DIR: &str = "export";

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ExportDeviceResult {
    pub device: String,
    /// Register in gazeMapper before importing the folder.
    pub eye_tracker_name: String,
    /// glassesTools recording folder; `None` when the device failed.
    pub dir: Option<String>,
    pub frames: usize,
    pub gaze_rows: usize,
    pub episodes: usize,
    pub planes: usize,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ExportRunSummary {
    pub session: String,
    /// `<out>/<recording folder name>`, or `<recording>/export`; one subfolder per device.
    pub dir: String,
    pub devices: Vec<ExportDeviceResult>,
}

/// Export every device into `<out>/<recording folder name>/<device>/`, default
/// `<recording>/`[`DEFAULT_EXPORT_DIR`]`/<device>/`. A failed device is reported in its row;
/// the others are still written.
///
/// # Errors
///
/// Recording unreadable, or the task panicked.
pub(crate) async fn export_for_gazemapper(session_dir: PathBuf, out: Option<PathBuf>) -> Result<ExportRunSummary, String> {
    let dir = session_dir.clone();
    tokio::task::spawn_blocking(move || export_blocking(&session_dir, out.as_deref()))
        .await
        .map_err(|e| format!("export task panicked: {e}"))?
        .map_err(|e| super::shown_error::shown_error(&dir, &e))
}

fn export_blocking(session_dir: &Path, out: Option<&Path>) -> Result<ExportRunSummary, gazedeck_analysis::AnalysisError> {
    // One gated read: the session and the raw manifest cannot disagree.
    let (session, manifest) = RecordedSession::open_with_manifest(session_dir)?;
    let manifest = manifest.value;
    let name = session_dir.file_name().map_or_else(|| "session".into(), |n| n.to_string_lossy().into_owned());
    let root = out.map_or_else(|| session_dir.join(DEFAULT_EXPORT_DIR), |o| o.join(&name));
    let marked = nod_starts_in(session.journal());
    // One listing read; each device folder gets its own entry.
    let quality = super::listing::listed_recording(session_dir, None, true).quality;
    let notes = NotesCsv::read(session_dir);

    let mut devices = Vec::with_capacity(session.devices().len());
    for device in session.devices() {
        let entry = manifest
            .get("devices")
            .and_then(serde_json::Value::as_array)
            .and_then(|l| l.iter().find(|d| d.get("device_id").and_then(serde_json::Value::as_u64) == Some(u64::from(device.device_id()))));
        // Same parse as the quality's tracker clause, so words and clause never disagree.
        let model = entry.and_then(gazedeck_core::recording_format::manifest_device_type);
        let raw = entry.and_then(|d| d.get("device_type")).and_then(serde_json::Value::as_str).unwrap_or("");
        let tracker = TrackerWords::of(model, raw, device);
        let (episodes, artefact_warnings) = episodes_with_nod(session_dir, session.journal(), device.device_id(), &marked);
        let out_dir = root.join(device.directory());
        let request = DeviceExportRequest {
            session: &session,
            manifest: &manifest,
            device,
            out_dir: &out_dir,
            eye_tracker_name: &tracker.eye_tracker_name,
            episodes: &episodes,
            not_contained: &tracker.not_contained,
            quality: quality.as_ref().and_then(|q| q.device(device.device_id())),
            notes: &notes,
        };
        devices.push(match DeviceExport::write(&request) {
            Ok(d) => ExportDeviceResult {
                device: d.device,
                eye_tracker_name: tracker.eye_tracker_name.clone(),
                dir: Some(d.dir.display().to_string()),
                frames: d.frames,
                gaze_rows: d.gaze_rows,
                episodes: d.episodes,
                planes: d.planes,
                warnings: d.warnings.into_iter().chain(tracker.warnings.iter().cloned()).chain(artefact_warnings).collect(),
                error: None,
            },
            Err(e) => ExportDeviceResult {
                device: device.label().to_string(),
                eye_tracker_name: tracker.eye_tracker_name.clone(),
                dir: None,
                frames: 0,
                gaze_rows: 0,
                episodes: 0,
                planes: 0,
                warnings: tracker.warnings.iter().cloned().chain(artefact_warnings).collect(),
                error: Some(super::shown_error::shown_export_failure(session_dir, &e)),
            },
        });
    }
    Ok(ExportRunSummary { session: session_dir.display().to_string(), dir: root.display().to_string(), devices })
}

/// What gazeMapper and the sidecar reader are told about a tracker.
struct TrackerWords {
    /// Registered in gazeMapper's `import_known_custom_eye_trackers`.
    eye_tracker_name: String,
    not_contained: Vec<String>,
    /// Pupil sentences also shown as export warnings (CLI line, GUI row).
    warnings: Vec<String>,
}

impl TrackerWords {
    /// `raw`: the manifest's `device_type` text, named when `model` is unknown.
    fn of(model: Option<DeviceType>, raw: &str, device: &RecordedDevice) -> Self {
        let mut words = Self::model(model, raw);
        words.not_contained.insert(
            0,
            "Pupil diameter and eyelid aperture, when the tracker sent them, are in gaze.csv only: an empty cell where the tracker sent nothing, otherwise the value as sent, 0 included."
                .into(),
        );
        let any_pupil = device.gazes().iter().any(|g| g.row.pupil_diameter_mm.iter().any(Option::is_some));
        let why = if any_pupil {
            Self::part_without_eye_state(model, device.gaze_payload_bytes())
        } else {
            Some(Self::why_no_pupil(model, device.gaze_payload_bytes()))
        };
        if let Some(why) = why {
            words.not_contained.insert(1, why.clone());
            words.warnings.push(why);
        }
        words
    }

    /// Some rows have pupil: a Neon that sent payloads with and without eye state had Compute eye state off for part of the recording.
    fn part_without_eye_state(model: Option<DeviceType>, payload_bytes: &GazePayloadBytes) -> Option<String> {
        let GazePayloadBytes::Sent(lens) = payload_bytes else { return None };
        let mixed = lens.iter().any(|&n| gazedeck_core::trackers::payload_carries_pupil(DeviceType::Neon, n)) && lens.iter().any(|&n| !gazedeck_core::trackers::payload_carries_pupil(DeviceType::Neon, n));
        (model == Some(DeviceType::Neon) && mixed).then(|| format!(
            "Part of this recording has no pupil diameter: the Neon sent gaze payloads of {} B (footer gaze_payload_bytes), so Compute eye state was off for part of it; those rows have empty pupil cells.",
            lens_list(lens)
        ))
    }

    /// Why no row has a pupil value, from the footer's `gaze_payload_bytes`.
    fn why_no_pupil(model: Option<DeviceType>, payload_bytes: &GazePayloadBytes) -> String {
        match (model, payload_bytes) {
            (Some(DeviceType::Neon), GazePayloadBytes::Sent(lens)) if lens.is_empty() => {
                "No pupil diameter in this recording: the Neon sent no gaze (footer gaze_payload_bytes is empty).".into()
            }
            (Some(DeviceType::Neon), GazePayloadBytes::Sent(lens)) if lens.iter().all(|&n| !gazedeck_core::trackers::payload_carries_pupil(DeviceType::Neon, n)) => format!(
                "No pupil diameter in this recording: the Neon sent gaze payloads of {} B (footer gaze_payload_bytes), which carry no eye state. Turn on Compute eye state in the Companion app.",
                lens_list(lens)
            ),
            (Some(DeviceType::Neon), GazePayloadBytes::Sent(lens)) => format!(
                "No pupil diameter in this recording, although the Neon sent eye-state payloads ({} B, footer gaze_payload_bytes): every value it sent was missing or not finite.",
                lens_list(lens)
            ),
            (Some(DeviceType::Neon), GazePayloadBytes::NotInFooter) => "No pupil diameter in this recording, and the Neon's gaze payload lengths are unknown: footer.json has no gaze_payload_bytes for this device. Check Compute eye state in the Companion app before the next recording.".into(),
            (Some(DeviceType::Neon), GazePayloadBytes::NoFooter) => "No pupil diameter in this recording, and the Neon's gaze payload lengths are unknown: the recording did not close (no footer.json gaze_payload_bytes). Check Compute eye state in the Companion app before the next recording.".into(),
            (Some(DeviceType::TobiiG3), _) => "No pupil diameter in this recording: the G3 sent no finite eyeleft or eyeright pupildiameter.".into(),
            _ => "No pupil diameter in this recording: the tracker sent none.".into(),
        }
    }

    fn model(model: Option<DeviceType>, raw: &str) -> Self {
        match model {
            Some(DeviceType::Neon) => Self {
                eye_tracker_name: "GazeDeck Neon".into(),
                warnings: Vec::new(),
                not_contained: vec![
                    "A Neon blink stays in gazeData.tsv: its valid flag is wear detection (worn). \
                     glassesTools' own Pupil Cloud import blanks blinks from the blink events, which GazeDeck does not record."
                        .into(),
                ],
            },
            Some(DeviceType::TobiiG3) => Self {
                eye_tracker_name: "GazeDeck Tobii Glasses 3".into(),
                warnings: Vec::new(),
                not_contained: vec!["A G3 blink has no gaze2d, so it is not valid and nan in gazeData.tsv.".into()],
            },
            None => Self {
                eye_tracker_name: format!("GazeDeck {raw}"),
                warnings: Vec::new(),
                not_contained: Vec::new(),
            },
        }
    }
}

/// `9, 25`.
fn lens_list(lens: &[u32]) -> String {
    lens.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
}

/// `ValidationNodStart` rows: episode id to host wall time; the first per episode stands, as in the live score.
pub(crate) fn nod_starts_in(journal: &[JournalRow]) -> HashMap<String, f64> {
    let mut marks = HashMap::new();
    for row in journal {
        if let JournalEvent::ValidationNodStart { episode_id } = &row.row {
            marks.entry(episode_id.clone()).or_insert(row.wall_ts);
        }
    }
    marks
}

/// The device's completed episodes with nod boundary (see [`code_nod`]), plus one warning
/// per completed episode whose artefact is missing or unreadable, saying how it was coded.
pub(crate) fn episodes_with_nod(
    session_dir: &Path,
    journal: &[JournalRow],
    device_id: u32,
    marked: &HashMap<String, f64>,
) -> (Vec<EpisodeSpan>, Vec<String>) {
    let mut episodes = EpisodeSpan::from_journal(journal, device_id);
    let mut warnings = Vec::new();
    for ep in &mut episodes {
        let read = ValidationArtefact::read(session_dir, &ep.episode_id);
        code_nod(ep, read.as_ref().ok(), marked);
        ep.verdict = ValidationArtefact::verdict_of(&read);
        if let Err(e) = read {
            let file = format!("{VALIDATION_DIR}/{}.json", ep.episode_id);
            let what = match e {
                ArtefactReadError::Missing => format!("{file} is missing"),
                ArtefactReadError::Unreadable(reason) => format!("{file} could not be read ({reason})"),
            };
            let coded = if ep.nod_boundary == NodBoundary::Marked {
                "is coded on the journal's nod mark"
            } else {
                "is coded without a nod boundary (the journal has no nod mark, and inferring one needs the artefact's lag score)"
            };
            warnings.push(format!("{what}; episode {} {coded}.", ep.episode_id));
        }
    }
    (episodes, warnings)
}

/// Nod boundary: the artefact's scored split (even when the journal lacks the mark), else the
/// journal's mark, else inferred (start + `INFERRED_S_PER_TARGET` per target) when the artefact has a lag score, else none.
fn code_nod(ep: &mut EpisodeSpan, artefact: Option<&ValidationArtefact>, marked: &HashMap<String, f64>) {
    let scored = artefact.and_then(|a| match (a.device.nod_boundary, a.device.points_window, a.device.nod_window) {
        (NodBoundary::Marked | NodBoundary::Inferred, Some([p, _]), Some([n, e])) => {
            Some((a.device.nod_boundary, [p.secs(), n.secs(), e.secs()]))
        }
        // No nodding step: the points span the episode, no nod start.
        (NodBoundary::NotFound, Some([p, e]), None) => Some((NodBoundary::NotFound, [p.secs(), e.secs(), e.secs()])),
        _ => None,
    });
    if let Some((boundary, split)) = scored {
        ep.scored_split_s = Some(split);
        ep.nod_boundary = boundary;
        ep.nod_wall_ts = marked.get(&ep.episode_id).copied();
        return;
    }
    if let Some(&wall) = marked.get(&ep.episode_id) {
        ep.nod_wall_ts = Some(wall);
        ep.nod_boundary = NodBoundary::Marked;
        return;
    }
    if let Some(a) = artefact.filter(|a| a.device.lag.is_some()) {
        ep.nod_wall_ts = Some(ep.start_wall_ts + INFERRED_S_PER_TARGET * f64::from(a.target_count));
        ep.nod_boundary = NodBoundary::Inferred;
    }
}
