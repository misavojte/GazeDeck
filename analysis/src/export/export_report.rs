//! `ExportReport`: `gazedeck_export.json`, what a device folder was made from, what it leaves out and how gazeMapper is told about it. The one export file glassesTools does not read.

use serde::Serialize;

use super::coding_table::CodedEpisode;
use crate::battery_row::BatteryRow;
use crate::wall_to_device::{WallClockSource, WallToDevice};

/// Bumped when a key changes meaning.
pub const EXPORT_REPORT_SCHEMA: u32 = 1;

/// Written last into each device folder: a folder without it is a half-written export.
pub const REPORT_FILE: &str = "gazedeck_export.json";

/// What no file of the export carries, stated once. The caller adds sentences naming eye measures or a tracker (`vendor_isolation` keeps those words out of the engine).
pub const NOT_CONTAINED: [&str; 6] = [
    "3D gaze (gaze_pos_3d) and per-eye gaze directions and origins: GazeDeck does not record them.",
    "The scene camera's rolling-shutter readout (calibration.rolling_shutter_readout_s): glassesTools has no field for it, so poses gazeMapper computes are not corrected for it. GazeDeck's live poses were.",
    "Frames before the first keyframe (a recording opens mid-GOP) and frames after a splice up to the next keyframe: they cannot be decoded, so they are not in worldCamera.mp4 (counts.frames_dropped_*). Frame numbers are contiguous over the frames kept; timestamps keep the real gap.",
    "The scene lag: every timestamp is the raw gaze stamp and no timestamp_VOR column is written, so gazeMapper's own synchronisation stays independent. The lag GazeDeck applied live is under scene_lag.",
    "Samples that never reached the recording (network loss, packets without a device timestamp, queue evictions): footer.json integrity counts them.",
    "Blink removal: gaze is nan only where the tracker marked the sample not valid. A tracker whose valid flag is wear detection leaves blinks in.",
];

#[derive(Debug, Clone, Serialize)]
pub struct ExportReport {
    pub schema: u32,
    /// `EXPORT_REVISION` of the build that wrote it.
    pub analysis_revision: u32,
    pub generated_at: String,
    pub software_version: String,
    pub source: ExportSource,
    pub device: ExportDevice,
    /// `RecordedSession::participant`, as in `recording_info.json` and `gaze.csv`.
    pub participant: String,
    /// The app's verdict on this device as the listing gave it at `generated_at` by `software_version` (its entry of the recording's `quality.devices`): a partner's fault never sets it. A later rule change is no export revision: current word in `gazedeck recordings`. `None`: the caller judged none.
    pub quality: Option<crate::recording_quality::DeviceQuality>,
    /// Device time of frame 0, NTP-aligned Unix seconds: timestamp 0 of every file here. `recording_info.json` holds only `floor(t0)`.
    pub t0_device_s: f64,
    pub calibration: ExportCalibration,
    /// How the journal's host stamps were placed on the device clock.
    pub clock: ExportClock,
    pub scene_lag: ExportSceneLag,
    /// The last row of `battery.csv`; null when the journal holds no reading of this device.
    pub last_battery: Option<BatteryRow>,
    pub counts: ExportCounts,
    pub planes: Vec<ExportPlane>,
    pub episodes: Vec<CodedEpisode>,
    pub not_contained: Vec<String>,
    pub gazemapper: ExportGazeMapper,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportSource {
    pub session_dir: String,
    pub session_id: String,
    pub schema_version: Option<String>,
    pub device_directory: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportDevice {
    pub device_id: u32,
    pub label: String,
    pub device_type: Option<String>,
    pub hardware_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportCalibration {
    /// `device`, `cache` or `spec_default`.
    pub source: String,
    pub written: bool,
    pub resolution: [u32; 2],
    pub video_resolution: [u32; 2],
    pub rolling_shutter_readout_s: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportClock {
    pub source: WallClockSource,
    /// Rows of `gaze.csv` whose `host_s` is empty: what a join on `host_s` drops.
    pub host_s_empty_rows: usize,
    /// The trusted probe's offset error bound (largest half smallest-round-trip over its windows), ms; null without one.
    pub probe_error_bound_ms: Option<f64>,
    pub note: String,
}

impl ExportClock {
    /// `probe_unreadable`: an existing probe file failed to read; `host_s_empty_rows`: from writing `gaze.csv`.
    #[must_use]
    pub fn of(clock: &WallToDevice, probe_unreadable: bool, host_s_empty_rows: usize) -> Self {
        let source = clock.source();
        let note = match source {
            WallClockSource::TwoWayProbe => "Journal stamps (host wall clock) are placed on the device clock through the two-way clock probe \
                 (clock_probe.jsonl.zst): the smallest round trip per 10 s window, linear between windows. \
                 Error at most half that round trip. An episode or lag change within about 20 s of a probe offset step over 3 ms \
                 is placed through the gaze samples' arrival times instead; its own clock field says gaze_arrival. \
                 gaze.csv host_s (device stamp on the host wall clock) is placed through the probe; rows near such a step or across a probe silence the offset moves over 3 ms across are left empty, and clock.host_s_empty_rows counts them."
                .to_string(),
            WallClockSource::GazeArrival => {
                let why = if clock.probe_contradicted() {
                    "The clock probe disagrees with the gaze timestamps (samples would arrive before they were captured)"
                } else if probe_unreadable {
                    "The clock probe file could not be read"
                } else {
                    "No clock probe was recorded"
                };
                format!(
                    "{why}: journal stamps (host wall clock) are placed on the device clock through \
                     the gaze samples' arrival times, which run late by the delivery delay (measured p50 19 to 75 ms), \
                     so episode frames and lag changes land that much early and gaze.csv host_s runs that much late."
                )
            }
        };
        Self { source, host_s_empty_rows, probe_error_bound_ms: clock.probe_error_bound_s().map(|s| s * 1000.0), note }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LagInForce {
    /// ms from t0 on the device clock; negative before the video starts.
    pub from_timestamp_ms: Option<f64>,
    /// Clock that placed `from_timestamp_ms`; null with it.
    pub clock: Option<WallClockSource>,
    pub lag_ms: f64,
    pub episode_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MeasuredLag {
    pub episode_id: String,
    pub lag_ms: f64,
    pub ci_low_ms: Option<f64>,
    pub ci_high_ms: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportSceneLag {
    pub note: &'static str,
    /// What the live projection added from the recording's start; the first entry is the lag before any journal row (0 when none).
    pub in_force: Vec<LagInForce>,
    /// Lags measured by a validation episode's nodding.
    pub measured: Vec<MeasuredLag>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ExportCounts {
    pub frames_exported: usize,
    pub frames_dropped_before_first_keyframe: usize,
    /// Up to the next keyframe after network or recording loss.
    pub frames_dropped_after_gaps: usize,
    /// Up to the next keyframe after a frame stamp out of order (tracker clock).
    pub frames_dropped_after_bad_stamps: usize,
    pub splices: usize,
    pub non_increasing_stamps: usize,
    pub parameter_set_changes: usize,
    pub gaze_samples_recorded: usize,
    pub gaze_rows: usize,
    pub gaze_rows_nan: usize,
    pub gaze_before_t0: usize,
    /// Left out: more than one frame interval from every exported frame.
    pub gaze_without_frame: usize,
    pub gaze_duplicate_stamps: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportPlane {
    pub surface: String,
    /// `planes/<folder>` and the `<folder>` of gazedeck_planeGaze_<folder>.tsv.
    pub folder: String,
    pub plane_written: bool,
    pub reason: Option<String>,
    /// Rows of the planeGaze file with a point: projected onto this surface, whether or not rank chose it.
    pub plane_gaze_rows_with_point: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportGazeMapper {
    pub eye_tracker_name: String,
    pub register: String,
    pub coding: String,
    pub planes: String,
}

impl ExportReport {
    #[must_use]
    pub fn gazemapper(eye_tracker_name: &str) -> ExportGazeMapper {
        ExportGazeMapper {
            eye_tracker_name: eye_tracker_name.to_string(),
            register: format!(
                "In the gazeMapper project settings, add \"{eye_tracker_name}\" to import_known_custom_eye_trackers \
                 (Registered custom eye trackers), then import this folder as a Generic eye tracker of that name."
            ),
            coding: "coding.tsv holds the validation episodes (Validate: the points; Sync ET Data: the nodding). \
                     Copy it into the recording's folder in the gazeMapper session, after import, when the study's \
                     coding setup has one event of each of these types. \
                     gazeMapper's own validation (run_validation) needs a glassesValidator plane for Validate; \
                     with the planes of this export those episodes can only be mapped. \
                     Its VOR synchronisation on Sync ET Data (get_cam_movement_for_et_sync_method 'plane') follows the plane's origin: \
                     for it, set up a second plane from the same markerPositions.csv whose origin is the target held while nodding \
                     (the validation target nearest the surface's middle, in surface mm, plus this plane's origin)."
                .into(),
            planes: "Copy each planes/<surface> folder into the gazeMapper project's config folder, beside study_def.json. \
                     gazedeck_planeGaze_<surface>.tsv is GazeDeck's own live projection onto that surface, \
                     in gazeMapper's planeGaze column names, for a join on timestamp and frame_idx. \
                     A point means the sample was projected onto that surface, not that it was looked at; off the surface it lies outside the extent. \
                     gaze.csv surface is the one surface rank chose (occlusion)."
                .into(),
        }
    }
}
