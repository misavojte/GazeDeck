//! `DeviceExport`: one device of a finished recording written as a glassesTools "Generic" recording folder with GazeDeck's sidecars.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::battery_row::BatteryRow;
use crate::recorded_session::{read_jsonl_zst, RecordedDevice, RecordedSession};
use crate::reproject::ReprojectGates;
use gazedeck_core::recording_format::{JournalEvent, VideoIndexRow, VIDEO_INDEX_FILE};

use super::battery_csv::{BatteryCsv, BATTERY_CSV_FILE};
use super::calibration_xml::CalibrationXml;
use super::coding_table::{CodingTable, EpisodeSpan};
use super::export_failure::{io_error, ExportFailure};
use super::export_report::{
    ExportCalibration, ExportClock, ExportCounts, ExportDevice, ExportPlane, ExportReport, ExportSceneLag, ExportSource,
    LagInForce, MeasuredLag, EXPORT_REPORT_SCHEMA, NOT_CONTAINED, REPORT_FILE,
};
use super::gaze_table::GazeTable;
use super::mp4_writer::Mp4Writer;
use super::notes_csv::{NotesCsv, NOTES_CSV_FILE};
use super::plane_definition::{PlaneDefinition, MARKER_FILE};
use super::plane_gaze_table::PlaneGazeTable;
use super::recording_info::RecordingInfo;
use super::sample_csv::{SampleCsv, SampleRows};
use super::scene_frames::SceneFrames;
use crate::wall_to_device::{WallClockSource, WallToDevice};

/// File names glassesTools' Generic importer looks for, and ours.
pub const VIDEO_FILE: &str = "worldCamera.mp4";
pub const GAZE_DATA_FILE: &str = "gazeData.tsv";
pub const FRAME_TIMESTAMPS_FILE: &str = "frameTimestamps.tsv";
pub const CALIBRATION_FILE: &str = "calibration.xml";
pub const RECORDING_INFO_FILE: &str = "recording_info.json";
pub const SAMPLE_CSV_FILE: &str = "gaze.csv";
pub const CODING_FILE: &str = "coding.tsv";

/// What the caller decides for a device: destination, the tracker name for gazeMapper, the episodes' nod boundaries.
pub struct DeviceExportRequest<'a> {
    pub session: &'a RecordedSession,
    /// `manifest.json` as written; read for what `RecordedSession`'s typed subset leaves out (lens, serial, video file).
    pub manifest: &'a Value,
    pub device: &'a RecordedDevice,
    pub out_dir: &'a Path,
    pub eye_tracker_name: &'a str,
    pub episodes: &'a [EpisodeSpan],
    /// Tracker-specific sentences for `not_contained`.
    pub not_contained: &'a [String],
    /// `ExportReport::quality`.
    pub quality: Option<&'a crate::recording_quality::DeviceQuality>,
    /// The session's consumer notes, read once for all devices.
    pub notes: &'a NotesCsv,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceExport {
    pub device: String,
    pub dir: PathBuf,
    pub frames: usize,
    pub gaze_rows: usize,
    pub episodes: usize,
    pub planes: usize,
    pub warnings: Vec<String>,
}

impl DeviceExport {
    /// # Errors
    ///
    /// When the device's video or rows cannot be read or written, or the video cannot be remuxed without re-encoding.
    #[allow(clippy::too_many_lines)]
    pub fn write(req: &DeviceExportRequest<'_>) -> Result<Self, ExportFailure> {
        let device = req.device;
        let entry = req
            .manifest
            .get("devices")
            .and_then(Value::as_array)
            .and_then(|list| list.iter().find(|d| d.get("device_id").and_then(Value::as_u64) == Some(u64::from(device.device_id()))))
            .cloned()
            .unwrap_or(Value::Null);
        let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_string);
        let dev_dir = req.session.dir().join("devices").join(device.directory());
        // First: a crash before the first gaze sample may also leave no video, and the row reads "No gaze was recorded".
        if device.gazes().is_empty() {
            return Err(ExportFailure::Refused("no gaze was recorded on this device: nothing to export".into()));
        }
        let mut warnings: Vec<String> = Vec::new();

        let video_stream = entry
            .get("streams")
            .and_then(Value::as_array)
            .and_then(|s| s.iter().find(|s| s.get("kind").and_then(Value::as_str) == Some("video")).cloned())
            .unwrap_or(Value::Null);
        let video_file = text(&video_stream, "file").unwrap_or_else(|| "video.h264".into());
        if let Some(format) = text(&video_stream, "format") {
            if !format.starts_with("h264") {
                return Err(ExportFailure::Refused(format!("the scene video is {format}, not H.264")));
            }
        }
        let video = dev_dir.join(&video_file);
        let index_path = dev_dir.join(VIDEO_INDEX_FILE);
        if !video.exists() || !index_path.exists() {
            return Err(ExportFailure::Refused("this device recorded no scene video".into()));
        }
        let (mut rows, index_complete): (Vec<VideoIndexRow>, bool) = read_jsonl_zst(&index_path)?;
        rows.sort_by_key(|r| r.seq);
        if !index_complete {
            warnings.push("The video index ends early (the recording was cut short); the export stops where it does.".into());
        }
        // B slices first: the plan would refuse their backwards stamps too, in less plain words.
        let first_keyframe = rows.iter().position(|r| r.keyframe).unwrap_or(rows.len());
        Mp4Writer::refuse_b_frames(&video, &rows[first_keyframe..])?;
        let frames = SceneFrames::plan(&rows)?;
        let params = Mp4Writer::parameter_sets(&video, &rows, &frames)?;

        let calibration: Option<CalibrationXml> = entry.get("calibration").and_then(|c| serde_json::from_value(c.clone()).ok());
        let (width_px, height_px) = calibration
            .as_ref()
            .map_or((params.width, params.height), |c| (c.scene_camera_width_px, c.scene_camera_height_px));
        // glassesTools refuses a calibration for another frame size than the video's; gaze belongs in the video's pixels.
        let resolution_matches = (width_px, height_px) == (params.width, params.height);
        let gazes = device.gazes();
        let table = GazeTable::build(gazes, &frames);
        // A header-only gazeData.tsv would count as exported while gazeMapper gets nothing.
        if table.rows.is_empty() {
            return Err(ExportFailure::Refused("no gaze falls within the scene video (gaze only before its first keyframe or after it ends): nothing to export".into()));
        }

        std::fs::create_dir_all(req.out_dir).map_err(|e| io_error(req.out_dir, e))?;
        let out = |name: &str| req.out_dir.join(name);

        let mp4 = Mp4Writer::write(&video, &frames, &params, frames.t0, &out(VIDEO_FILE))?;
        if mp4.parameter_set_changes > 0 {
            warnings.push(format!(
                "The scene video changes its encoding settings {} time(s) mid-recording; players that read only the file header may show the frames after a change wrongly.",
                mp4.parameter_set_changes
            ));
        }
        frames.write_frame_timestamps(&out(FRAME_TIMESTAMPS_FILE))?;
        if frames.splices > 0 || frames.non_increasing_stamps > 0 {
            let mut causes: Vec<String> = Vec::new();
            if frames.splices > 0 {
                causes.push(format!(
                    "{} gap(s) from network or recording loss ({} frame(s) left out)",
                    frames.splices, frames.dropped_after_gaps
                ));
            }
            if frames.non_increasing_stamps > 0 {
                causes.push(format!(
                    "{} frame stamp(s) out of order ({} frame(s) left out)",
                    frames.non_increasing_stamps, frames.dropped_after_bad_stamps
                ));
            }
            warnings.push(format!(
                "The scene video has {}; frames from there up to the next keyframe cannot be decoded.",
                causes.join(" and ")
            ));
        }

        table.write_gaze_data(gazes, f64::from(params.width), f64::from(params.height), &out(GAZE_DATA_FILE))?;
        if table.duplicates > 0 {
            warnings.push(format!("{} gaze sample(s) repeat the previous stamp and are left out of gazeData.tsv.", table.duplicates));
        }
        if table.without_frame > 0 {
            warnings.push(format!(
                "{} gaze sample(s) have no exported video frame within one frame interval (after the video ends, or in a stretch of video left out) and are left out of gazeData.tsv.",
                table.without_frame
            ));
        }
        if !device.gazes_complete() {
            warnings.push("The gaze stream ends early (the recording was cut short).".into());
        }

        let source = calibration.as_ref().and_then(|c| c.source.clone()).unwrap_or_else(|| "unknown".to_string());
        let calibration_written = match &calibration {
            Some(_) if !resolution_matches => {
                warnings.push(format!(
                    "No calibration.xml: the scene video is {}x{} but the calibration is for {width_px}x{height_px}, a pair glassesTools refuses. gazeMapper then maps gaze by homography only.",
                    params.width, params.height
                ));
                false
            }
            Some(c) => match c.unsupported() {
                None => {
                    std::fs::write(out(CALIBRATION_FILE), c.to_xml()).map_err(|e| io_error(&out(CALIBRATION_FILE), e))?;
                    true
                }
                Some(why) => {
                    warnings.push(format!("No calibration.xml: {why}. gazeMapper then maps gaze by homography only."));
                    false
                }
            },
            None => {
                warnings.push("No calibration.xml: the recording holds no camera calibration. gazeMapper then maps gaze by homography only.".into());
                false
            }
        };
        if calibration_written && source == "spec_default" {
            warnings.push(
                "calibration.xml is the tracker's datasheet calibration, not this unit's own: poses gazeMapper computes from it carry that error."
                    .into(),
            );
        }

        let last_frame_ms = frames.time_ms(frames.frames.len() - 1);
        let last_gaze_ms = table.rows.last().and_then(|r| r.timestamp.parse::<f64>().ok()).unwrap_or(0.0);
        let folder_name = req.out_dir.file_name().map_or_else(|| device.directory().to_string(), |n| n.to_string_lossy().into_owned());
        let absolute = std::path::absolute(req.out_dir).unwrap_or_else(|_| req.out_dir.to_path_buf());
        let manifest_profile = req.manifest.get("profile").and_then(|p| p.get("name")).and_then(Value::as_str).unwrap_or("");
        let participant = device.participant().to_string();
        #[allow(clippy::cast_possible_truncation)]
        let info = RecordingInfo {
            name: folder_name,
            source_directory: absolute.display().to_string(),
            start_time: frames.t0.floor() as i64,
            duration_ms: last_frame_ms.max(last_gaze_ms).round() as i64,
            eye_tracker_name: req.eye_tracker_name.to_string(),
            project: manifest_profile.to_string(),
            participant: participant.clone(),
            glasses_serial: text(&entry, "hardware_id").unwrap_or_default(),
        };
        write_json(&out(RECORDING_INFO_FILE), &info.to_json())?;

        let journal = req.session.journal();
        let clock = device.wall_to_device();
        let rows = SampleRows { gazes, surfaces: device.surfaces(), journal, device_id: device.device_id(), participant: &participant, clock: &clock };
        let placement = SampleCsv::write(&rows, &out(SAMPLE_CSV_FILE))?;
        warnings.extend(SampleCsv::warnings(device.clock_probe_error(), &placement, &clock));

        let min_markers = ReprojectGates::from_manifest(req.session.manifest().pipeline.as_ref()).min_pose_tags;
        let mut planes: Vec<ExportPlane> = Vec::new();
        let mut used: Vec<String> = Vec::new();
        for (i, s) in device.surfaces().iter().enumerate() {
            let mut folder = folder_name_for(&s.name, i);
            // Windows and macOS file systems ignore case: "Left" and "left" are one folder.
            if used.iter().any(|u| u.to_lowercase() == folder.to_lowercase()) {
                folder = format!("{folder}_{i}");
            }
            used.push(folder.clone());
            #[allow(clippy::cast_possible_truncation)]
            let with_point = PlaneGazeTable::write(&table, gazes, i as u8, &out(&format!("gazedeck_planeGaze_{folder}.tsv")))?;
            let (plane_written, reason) = match PlaneDefinition::of(s, min_markers) {
                Ok(def) => {
                    let dir = req.out_dir.join("planes").join(&folder);
                    std::fs::create_dir_all(&dir).map_err(|e| io_error(&dir, e))?;
                    write_json(&dir.join("plane_def.json"), &def.to_json())?;
                    std::fs::write(dir.join(MARKER_FILE), def.marker_csv()).map_err(|e| io_error(&dir.join(MARKER_FILE), e))?;
                    (true, None)
                }
                Err(why) => {
                    warnings.push(format!("{}.", capitalise(&why)));
                    (false, Some(why))
                }
            };
            planes.push(ExportPlane { surface: s.name.clone(), folder, plane_written, reason, plane_gaze_rows_with_point: with_point });
        }

        let coding = CodingTable::build(req.episodes, &clock, &frames);
        for why in &coding.skipped {
            warnings.push(format!("Validation {why}; not in coding.tsv."));
        }
        for gap in &coding.gaps {
            warnings.push(format!("Validation {gap}."));
        }
        if !coding.episodes.is_empty() {
            std::fs::write(out(CODING_FILE), coding.to_tsv()).map_err(|e| io_error(&out(CODING_FILE), e))?;
        }

        let scene_lag = scene_lag(journal, device.device_id(), &clock, frames.t0);
        let battery = BatteryRow::of_device(journal, device.device_id());
        BatteryCsv::write(&battery, &clock, frames.t0, &out(BATTERY_CSV_FILE))?;
        req.notes.write(&participant, &clock, &out(NOTES_CSV_FILE))?;
        // The consumer file is the session's: its problem is said once per export, not per device.
        if req.session.devices().first().is_some_and(|d| d.device_id() == device.device_id()) {
            warnings.extend(req.notes.problem().map(str::to_string));
        }
        let note_clocks: Vec<Option<WallClockSource>> = req.notes.clocks(&clock).map(|c| c.map(|(_, s)| s)).collect();
        let placed = coding.placed_by_clock > 0 || scene_lag.in_force.iter().any(|l| l.from_timestamp_ms.is_some()) || note_clocks.iter().any(Option::is_some);
        if clock.probe_contradicted() && placed {
            warnings.push(
                "The clock probe disagrees with the gaze timestamps (samples would arrive before they were captured), so validation episodes, lag changes and notes are placed through the gaze samples' arrival times; they can land a few frames early."
                    .into(),
            );
        } else if clock.source() == WallClockSource::GazeArrival && placed {
            warnings.push(
                "The recording holds no clock probe, so validation episodes, lag changes and notes are placed through the gaze samples' arrival times; they can land a few frames early."
                    .into(),
            );
        } else {
            let by_arrival = coding.episodes.iter().filter(|e| e.clock == Some(WallClockSource::GazeArrival)).count()
                + scene_lag.in_force.iter().filter(|l| l.clock == Some(WallClockSource::GazeArrival)).count()
                + note_clocks.iter().filter(|c| **c == Some(WallClockSource::GazeArrival)).count();
            if by_arrival > 0 {
                warnings.push(format!(
                    "The clock probe steps by more than 3 ms near {by_arrival} validation episode(s), lag change(s) or note(s), so those are placed through the gaze samples' arrival times (clock gaze_arrival in episodes, scene_lag and notes.csv); they can land a few frames early."
                ));
            }
        }

        let report = ExportReport {
            schema: EXPORT_REPORT_SCHEMA,
            analysis_revision: crate::provenance::EXPORT_REVISION,
            generated_at: chrono::Local::now().to_rfc3339(),
            software_version: env!("CARGO_PKG_VERSION").to_string(),
            source: ExportSource {
                session_dir: req.session.dir().display().to_string(),
                session_id: req.session.manifest().session_id.clone(),
                schema_version: text(req.manifest, "schema_version"),
                device_directory: device.directory().to_string(),
            },
            device: ExportDevice {
                device_id: device.device_id(),
                label: device.label().to_string(),
                device_type: text(&entry, "device_type"),
                hardware_id: text(&entry, "hardware_id"),
            },
            participant,
            quality: req.quality.cloned(),
            t0_device_s: frames.t0,
            calibration: ExportCalibration {
                source,
                written: calibration_written,
                resolution: [width_px, height_px],
                video_resolution: [params.width, params.height],
                rolling_shutter_readout_s: calibration.as_ref().map_or(0.0, |c| c.rolling_shutter_readout_s),
            },
            clock: ExportClock::of(&clock, device.clock_probe_error().is_some(), placement.empty_rows),
            scene_lag,
            last_battery: battery.last().cloned(),
            counts: ExportCounts {
                frames_exported: frames.frames.len(),
                frames_dropped_before_first_keyframe: frames.dropped_before_first_keyframe,
                frames_dropped_after_gaps: frames.dropped_after_gaps,
                frames_dropped_after_bad_stamps: frames.dropped_after_bad_stamps,
                splices: frames.splices,
                non_increasing_stamps: frames.non_increasing_stamps,
                parameter_set_changes: mp4.parameter_set_changes,
                gaze_samples_recorded: gazes.len(),
                gaze_rows: table.rows.len(),
                gaze_rows_nan: table.invalid,
                gaze_before_t0: table.before_t0,
                gaze_without_frame: table.without_frame,
                gaze_duplicate_stamps: table.duplicates,
            },
            planes,
            episodes: coding.episodes.clone(),
            not_contained: NOT_CONTAINED.iter().map(|s| (*s).to_string()).chain(req.not_contained.iter().cloned()).collect(),
            gazemapper: ExportReport::gazemapper(req.eye_tracker_name),
            warnings: warnings.clone(),
        };
        write_json(&out(REPORT_FILE), &serde_json::to_value(&report).unwrap_or(Value::Null))?;

        Ok(Self {
            device: device.label().to_string(),
            dir: req.out_dir.to_path_buf(),
            frames: frames.frames.len(),
            gaze_rows: table.rows.len(),
            episodes: coding.episodes.len(),
            planes: report.planes.iter().filter(|p| p.plane_written).count(),
            warnings,
        })
    }
}

pub(super) fn scene_lag(journal: &[crate::recorded_session::JournalRow], device_id: u32, clock: &WallToDevice, t0: f64) -> ExportSceneLag {
    let at = |wall: f64| clock.device_at(wall).map(|d| ((d - t0) * 1000.0, clock.source_at(wall)));
    let mut in_force: Vec<LagInForce> = Vec::new();
    let mut measured: Vec<MeasuredLag> = Vec::new();
    for row in journal {
        match &row.row {
            JournalEvent::SceneLagInForce { device_id: d, lag_ms, episode_id } if *d == device_id => {
                let placed = at(row.wall_ts);
                in_force.push(LagInForce { from_timestamp_ms: placed.map(|p| p.0), clock: placed.map(|p| p.1), lag_ms: *lag_ms, episode_id: episode_id.clone() });
                if let Some(e) = episode_id {
                    if !measured.iter().any(|m| &m.episode_id == e) {
                        measured.push(MeasuredLag { episode_id: e.clone(), lag_ms: *lag_ms, ci_low_ms: None, ci_high_ms: None });
                    }
                }
            }
            JournalEvent::SceneLagApplied { device_id: d, episode_id, lag_ms, ci_low_ms, ci_high_ms } if *d == device_id => {
                let placed = at(row.wall_ts);
                in_force.push(LagInForce {
                    from_timestamp_ms: placed.map(|p| p.0),
                    clock: placed.map(|p| p.1),
                    lag_ms: *lag_ms,
                    episode_id: Some(episode_id.clone()),
                });
                measured.retain(|m| &m.episode_id != episode_id);
                measured.push(MeasuredLag {
                    episode_id: episode_id.clone(),
                    lag_ms: *lag_ms,
                    ci_low_ms: Some(*ci_low_ms),
                    ci_high_ms: Some(*ci_high_ms),
                });
            }
            _ => {}
        }
    }
    if !journal.iter().any(|r| matches!(&r.row, JournalEvent::SceneLagInForce { device_id: d, .. } if *d == device_id)) {
        // No `SceneLagInForce` row (device activated by this recording): live ran at zero until the first applied row.
        in_force.insert(0, LagInForce { from_timestamp_ms: None, clock: None, lag_ms: 0.0, episode_id: None });
    }
    ExportSceneLag {
        note: "The lag live added to each gaze stamp before choosing its pose (anchor at timestamp + lag). \
               from_timestamp_ms is where a value took effect, ms from t0 on the device clock; null means from the recording's start. \
               No file of this folder applies it.",
        in_force,
        measured,
    }
}

/// A surface name as a folder name: letters, digits, space, `-`, `_`, `.` kept, else `_`. A Windows device name (`CON`, `NUL`, `COM1`...) gets a trailing `_`.
pub(super) fn folder_name_for(name: &str, index: usize) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.') { c } else { '_' })
        .collect();
    let clean = clean.trim_matches(|c| c == '.' || c == ' ').to_string();
    if clean.is_empty() {
        return format!("surface_{}", index + 1);
    }
    let stem = clean.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit() && stem.as_bytes()[3] != b'0');
    if reserved { format!("{clean}_") } else { clean }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn write_json(path: &Path, value: &Value) -> Result<(), ExportFailure> {
    let text = serde_json::to_string_pretty(value).map_err(|e| io_error(path, std::io::Error::other(e)))?;
    std::fs::write(path, text + "\n").map_err(|e| io_error(path, e))
}
