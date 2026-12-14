//! `fixations.report.json`, beside `fixations.csv` (whose shape is GazePlotter's fixed import): what a reviewer needs to trust or reproduce a run (config, provenance, per-stimulus stats).

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::classify::{time_origin_device_ts, OfflineFixationConfig, SessionFixations, StimulusResult};
use crate::recorded_session::RecordedSession;
use super::stimuli::OperatorSegment;
use crate::provenance::{self, FIXATIONS_REVISION};
use crate::{AnalysisError, FIXATION_SAMPLES_CSV, FIXATIONS_REPORT};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceStream {
    pub device: String,
    /// The `fixations.csv` `participant` of this device's rows (`RecordedSession::participant`).
    pub participant: String,
    /// Gaze rows this device's analysis read; the study bundle leaves out a copy holding another count.
    pub gazes_rows: usize,
    pub poses_rows: usize,
    pub gazes_complete: bool,
    pub poses_complete: bool,
    /// Zero of this device's `fixations.csv` `timestamp`: the earliest gaze row's device time, NTP-aligned Unix seconds (a row's device time is `time_origin_device_ts + timestamp / 1000`). Rows join here by `participant`. `None`: no gaze rows.
    #[serde(default)]
    pub time_origin_device_ts: Option<f64>,
    /// Realised gaze rate over all this device's rows (1 / mean device-time step, holes gated out); null under two rows. Classification, hole typing and these counts use it.
    #[serde(default)]
    pub gaze_rate_hz: Option<f64>,
    /// The rate I2MC's windows were sized at: `gaze_rate_hz` snapped to a known schedule, 200 without a rate.
    #[serde(default)]
    pub classifier_rate_hz: f64,
    /// Rows the device-time grid holds from first to last gaze row at `gaze_rate_hz` (never below `gazes_rows`).
    #[serde(default)]
    pub n_expected_samples: usize,
    /// `n_expected_samples - gazes_rows`: rows absent from the grid (device or link drops, refused packets, host drops), stated apart from row typing. `fixations.csv` types a hole over 1.5 intervals outside one fixation's span as `TrackingLoss`; inside one it stays fixation time.
    #[serde(default)]
    pub n_missing_samples: usize,
}

fn default_eyemovementtype_values() -> Vec<&'static str> {
    vec!["Fixation", "NotClassified", "TrackingLoss", "SurfaceLoss"]
}

/// The report schema this build writes. An older one was classified under other rules, so it is out of date whatever its config says ([`Report::config_matches`]). Bump on a key rename, removal or meaning change, not on an added key (an older build reads past it): an older build refuses a newer schema (`provenance::read_report`).
pub const REPORT_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Report {
    pub schema_version: u32,
    /// RFC3339, host wall clock at write time.
    pub generated_at: String,
    pub gazedeck_version: String,
    /// The fixation rules that wrote it ([`FIXATIONS_REVISION`]); absent: outdated.
    #[serde(default)]
    pub analysis_revision: Option<u32>,
    /// The build's commit ([`provenance::build_commit`]); null when not recorded.
    #[serde(default)]
    pub build_commit: Option<String>,
    #[serde(default)]
    pub recording_format: Option<String>,
    pub session_id: String,
    pub config: OfflineFixationConfig,
    pub is_reference: bool,
    pub source: Vec<SourceStream>,
    pub journal_rows: usize,
    pub operator_segments: Vec<OperatorSegment>,
    pub results: Vec<StimulusResult>,
    /// Beside the report: each `Fixation` row's samples the inside rule counts, keyed by `participant` + `fixation_id`. Empty in an older report, which reads outdated by its revision, not unreadable.
    #[serde(default)]
    pub fixation_samples: String,
    /// The four type names of the CSV's `eyemovementtype` column: a compile-time constant, reconstructed on read, not trusted from disk.
    #[serde(default = "default_eyemovementtype_values", skip_deserializing)]
    pub eyemovementtype_values: Vec<&'static str>,
    /// No `footer.json` when analysed (crashed, or still written): outdated once one appears ([`provenance::closed_since`]).
    #[serde(default)]
    pub recording_unclosed: bool,
}

impl Report {
    #[must_use]
    pub fn build(
        session: &RecordedSession,
        config: &OfflineFixationConfig,
        fixations: &SessionFixations,
    ) -> Self {
        // Rates pair with devices by position: another session's would be written as this one's science output.
        assert_eq!(fixations.session_id(), session.manifest().session_id, "fixations classified from another session");
        assert_eq!(fixations.gaze_rates().len(), session.devices().len(), "fixations classified for another device count");
        let source: Vec<SourceStream> = session
            .devices()
            .iter()
            .enumerate()
            .map(|(i, d)| {
                // Classified from this session: one rate per device, in its order.
                let rate = fixations.gaze_rates()[i];
                let n_expected_samples = rate.expected_over(d.gazes().iter().map(|e| e.row.device_ts.secs()));
                SourceStream {
                device: d.label().to_string(),
                participant: d.participant().to_string(),
                gazes_rows: d.gazes().len(),
                poses_rows: d.poses().len(),
                gazes_complete: d.gazes_complete(),
                poses_complete: d.poses_complete(),
                time_origin_device_ts: time_origin_device_ts(d),
                gaze_rate_hz: rate.hz,
                classifier_rate_hz: rate.classifier_hz,
                n_expected_samples,
                n_missing_samples: n_expected_samples - d.gazes().len(),
            }
            })
            .collect();

        Self {
            schema_version: REPORT_SCHEMA_VERSION,
            generated_at: chrono::Local::now().to_rfc3339(),
            gazedeck_version: env!("CARGO_PKG_VERSION").to_string(),
            analysis_revision: Some(FIXATIONS_REVISION),
            build_commit: provenance::build_commit().map(str::to_string),
            recording_format: Some(gazedeck_core::recording_format::FORMAT_VERSION.to_string()),
            session_id: session.manifest().session_id.clone(),
            config: config.clone(),
            is_reference: config.is_reference(),
            source,
            journal_rows: session.journal().len(),
            // Reuse what `classify_session` derived from the same first-device journal scan.
            operator_segments: fixations.operator_segments().to_vec(),
            results: fixations.results().to_vec(),
            fixation_samples: FIXATION_SAMPLES_CSV.to_string(),
            eyemovementtype_values: default_eyemovementtype_values(),
            recording_unclosed: !session.closed(),
        }
    }

    pub fn write(&self, path: &Path) -> Result<(), AnalysisError> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| AnalysisError::Json { path: path.to_path_buf(), source: e })?;
        gazedeck_core::recording_format::write_atomically(path, json.as_bytes())
            .map_err(|e| AnalysisError::Io { path: path.to_path_buf(), source: e })
    }

    /// [`FIXATIONS_REPORT`] in `dir`, if present; a newer schema is [`AnalysisError::NewerReport`].
    pub fn read(dir: &Path) -> Result<Option<Report>, AnalysisError> {
        provenance::read_report(&dir.join(FIXATIONS_REPORT), REPORT_SCHEMA_VERSION)
    }

    /// Whether this report's rules are this build's ([`provenance::rules_current`] against [`FIXATIONS_REVISION`]).
    #[must_use]
    pub fn rules_match(&self) -> bool {
        provenance::rules_current(self.analysis_revision, FIXATIONS_REVISION)
    }

    /// Whether the classifier settings that produced this report match `current` (to the epsilon of [`OfflineFixationConfig::effectively_equals`]). Settings only: older rules are [`Self::rules_match`], so an old report names its real cause.
    ///
    /// The cheap half of [`Self::is_stale`]: answers from the report alone, so listing many sessions never opens a `RecordedSession` (which decodes every row). Bit-exact `==` would mark a fresh report stale on reload.
    #[must_use]
    pub fn config_matches(&self, current: &OfflineFixationConfig) -> bool {
        self.config.effectively_equals(current)
    }

    /// Stale when the rules ([`Self::rules_match`]) or the config no longer match, or any device's recorded row counts changed (re-run or extended recording). No hash: comparing the small config structurally is debuggable.
    #[must_use]
    pub fn is_stale(
        &self,
        session: &RecordedSession,
        current: &OfflineFixationConfig,
    ) -> bool {
        if !self.rules_match() || !self.config_matches(current) {
            return true;
        }
        let devices = session.devices();
        if self.source.len() != devices.len() {
            return true;
        }
        for (src, dev) in self.source.iter().zip(devices.iter()) {
            if src.device != dev.label()
                || src.participant != dev.participant()
                || src.gazes_rows != dev.gazes().len() || src.poses_rows != dev.poses().len() {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use gazedeck_core::clock::DeviceTime;
    use super::*;
    use gazedeck_core::recording_format::{GazeRow, PoseRow};

    use crate::recorded_session::{JournalRow, RecordedDevice, RecordedSession};

    fn gaze(device_ts: f64) -> GazeRow {
        GazeRow {
            surface: None,
            surface_status: None, surface_mm: None, eye_deg: None, metric: None,
            device_ts: DeviceTime(device_ts),
            x_px: 0.0,
            y_px: 0.0,
            valid: Some(true),
            source_seq: None,
            raw_x_norm: 0.5,
            raw_y_norm: 0.5,
            eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
            used_pose_device_ts: Some(DeviceTime(0.0)),
            interpolated_to_device_ts: None,
            x_norm: Some(0.5),
            y_norm: Some(0.5),
            x_mm: Some(10.0),
            y_mm: Some(10.0),
            dropped_by_freshness: false, refusal: None,
            carried_deg: None,
            latency_ms: Some(1.0),
        }
    }

    fn pose(device_ts: f64) -> PoseRow {
        PoseRow {
            surface: 0,
            device_ts: DeviceTime(device_ts),
            rvec: Some([0.0, 0.0, 0.0]),
            tvec: Some([0.0, 0.0, 600.0]),
            distance_mm: 600.0,
            detected_tag_ids: vec![0, 1, 2, 3],
            reproj_err_px: Some(0.1),
            processing_ms: Some(1.0),
            latency_ms: None, queue_ms: None, decode_ms: None, mailbox_ms: None, handoff_ms: None,
            tracked: None,
            forward_blur: None, fit_tag_count: None, pose_tag_count: Some(4), image_motion_px: None,
        }
    }

    fn make_session(n_gazes: usize) -> RecordedSession {
        let gazes: Vec<GazeRow> = (0..n_gazes).map(|i| gaze(i as f64 / 200.0)).collect();
        let device = RecordedDevice::synthetic("Neon", gazes, vec![pose(0.0)]);
        RecordedSession::synthetic(vec![device], Vec::<JournalRow>::new())
    }

    /// Same device count, another session: refused, never written with another session's rates.
    #[test]
    #[should_panic(expected = "fixations classified from another session")]
    fn a_report_from_another_sessions_fixations_panics() {
        let config = OfflineFixationConfig::default();
        let fixations = super::super::classify::classify_session(&make_session(10), &config);
        let _ = Report::build(&make_session(10).with_session_id("other"), &config, &fixations);
    }

    /// Same session id, another device count: refused.
    #[test]
    #[should_panic(expected = "fixations classified for another device count")]
    fn a_report_from_fixations_of_other_devices_panics() {
        let config = OfflineFixationConfig::default();
        let fixations = super::super::classify::classify_session(&make_session(10), &config);
        let two = vec![
            RecordedDevice::synthetic("Neon", vec![gaze(0.0)], vec![pose(0.0)]),
            RecordedDevice::synthetic("G3", vec![gaze(0.0)], vec![pose(0.0)]),
        ];
        let _ = Report::build(&RecordedSession::synthetic(two, Vec::<JournalRow>::new()), &config, &fixations);
    }

    #[test]
    fn fresh_report_is_not_stale() {
        let session = make_session(10);
        let config = OfflineFixationConfig::default();
        let fixations = super::super::classify::classify_session(&session, &config);
        let report = Report::build(&session, &config, &fixations);
        assert!(!report.is_stale(&session, &config));
    }

    #[test]
    fn config_change_makes_it_stale() {
        let session = make_session(10);
        let config = OfflineFixationConfig::default();
        let fixations = super::super::classify::classify_session(&session, &config);
        let report = Report::build(&session, &config, &fixations);

        let mut other = OfflineFixationConfig::default();
        other.i2mc.min_dur_ms += 10.0;
        assert!(report.is_stale(&session, &other));
    }

    #[test]
    fn a_lower_analysis_revision_is_stale_with_schema_and_config_unchanged() {
        let session = make_session(10);
        let config = OfflineFixationConfig::default();
        let fixations = super::super::classify::classify_session(&session, &config);
        let mut report = Report::build(&session, &config, &fixations);
        assert_eq!(report.analysis_revision, Some(FIXATIONS_REVISION));
        assert!(report.rules_match() && !report.is_stale(&session, &config), "positive control");
        report.analysis_revision = Some(FIXATIONS_REVISION - 1);
        assert_eq!(report.schema_version, REPORT_SCHEMA_VERSION, "schema unchanged");
        assert!(!report.rules_match(), "older rules: outdated");
        assert!(report.config_matches(&config), "the settings did not change");
        assert!(report.is_stale(&session, &config));
        report.analysis_revision = Some(FIXATIONS_REVISION + 1);
        assert!(report.rules_match(), "a newer build's report reads current");
    }

    #[test]
    fn row_count_change_makes_it_stale() {
        let session = make_session(10);
        let config = OfflineFixationConfig::default();
        let fixations = super::super::classify::classify_session(&session, &config);
        let report = Report::build(&session, &config, &fixations);

        let grown = make_session(20);
        assert!(report.is_stale(&grown, &config));
    }

    #[test]
    fn write_then_read_round_trips() {
        let dir = std::env::temp_dir().join(format!("gazedeck-analysis-report-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let session = make_session(10);
        let config = OfflineFixationConfig::default();
        let fixations = super::super::classify::classify_session(&session, &config);
        let report = Report::build(&session, &config, &fixations);
        report.write(&dir.join(FIXATIONS_REPORT)).unwrap();

        let read_back = Report::read(&dir).unwrap().expect("report present");
        assert_eq!(read_back.session_id, report.session_id);
        // Not `assert_eq!` on the whole config: a derived `I2mcConfig` threshold can lose a ULP through serde_json's float parser.
        assert!(read_back.config.effectively_equals(&report.config));
        assert_eq!(read_back.eyemovementtype_values, report.eyemovementtype_values);
        assert_eq!(read_back.schema_version, REPORT_SCHEMA_VERSION);
        assert_eq!(REPORT_SCHEMA_VERSION, 1);
        assert_eq!(read_back.analysis_revision, Some(FIXATIONS_REVISION));
        assert_eq!(read_back.build_commit.as_deref(), provenance::build_commit());
        assert_eq!(read_back.source[0].time_origin_device_ts, Some(0.0));
        let src = &read_back.source[0];
        assert_eq!((src.gaze_rate_hz.is_some(), src.n_expected_samples - src.n_missing_samples), (true, src.gazes_rows));
        let surfaces = &read_back.results[0].surfaces;
        assert_eq!(surfaces.len(), 1);
        assert_eq!(surfaces[0].csv_stimulus, read_back.results[0].stimulus);
        assert_eq!(surfaces[0].viewing_distance_mm, report.results[0].surfaces[0].viewing_distance_mm);
        assert!(!read_back.is_stale(&session, &config), "a freshly-read, unchanged report must not be stale");

        std::fs::remove_dir_all(&dir).ok();
    }

    fn report_json(what: &str) -> (std::path::PathBuf, serde_json::Value) {
        let dir = std::env::temp_dir().join(format!("gazedeck-analysis-report-{what}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let session = make_session(10);
        let config = OfflineFixationConfig::default();
        let fixations = super::super::classify::classify_session(&session, &config);
        (dir, serde_json::to_value(Report::build(&session, &config, &fixations)).unwrap())
    }

    /// `json` at `schema` with its results replaced by copies of the first, one per `(stimulus, number)`; `None` writes a null `validation_number`.
    fn with_results(json: &mut serde_json::Value, schema: u32, results: &[(&str, Option<u32>)]) {
        json["schema_version"] = schema.into();
        let template = json["results"][0].clone();
        json["results"] = results
            .iter()
            .map(|(name, number)| {
                let mut r = template.clone();
                r["stimulus"] = (*name).into();
                let o = r.as_object_mut().unwrap();
                o.insert("validation_number".into(), number.map_or(serde_json::Value::Null, Into::into));
                r
            })
            .collect();
    }

    fn read_written(dir: &Path, json: &serde_json::Value) -> Report {
        std::fs::write(dir.join(FIXATIONS_REPORT), serde_json::to_vec(json).unwrap()).unwrap();
        Report::read(dir).unwrap().expect("the report reads")
    }

    fn numbers(report: &Report) -> Vec<Option<u32>> {
        report.results.iter().map(|r| r.validation_number).collect()
    }

    fn names(report: &Report) -> Vec<String> {
        super::super::classify::stimulus_names(&report.results)
    }

    /// A report at a lower `analysis_revision` with this build's recording format is outdated by the rules, not the format; one without a revision too.
    #[test]
    fn a_lower_revision_report_is_outdated_by_the_rules() {
        let (dir, mut json) = report_json("rev-lower");
        json["analysis_revision"] = (FIXATIONS_REVISION - 1).into();
        let old = read_written(&dir, &json);
        assert_eq!(old.analysis_revision, Some(FIXATIONS_REVISION - 1));
        assert!(!old.rules_match());
        json.as_object_mut().unwrap().remove("analysis_revision");
        assert!(!read_written(&dir, &json).rules_match(), "no revision: outdated");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Devices without gaze rows or without a finite device time, before a normal one: each states its own (no) rate, the normal one its own, as measured over its rows.
    #[test]
    fn a_device_without_gaze_keeps_its_own_rate_in_the_report() {
        let normal: Vec<GazeRow> = (0..10).map(|i| gaze(i as f64 / 200.0)).collect();
        let devices = vec![
            RecordedDevice::synthetic("Empty", Vec::new(), vec![pose(0.0)]),
            RecordedDevice::synthetic("Stampless", vec![gaze(f64::NAN), gaze(f64::NAN)], vec![pose(0.0)]),
            RecordedDevice::synthetic("Neon", normal.clone(), vec![pose(0.0)]),
        ];
        let session = RecordedSession::synthetic(devices, Vec::<JournalRow>::new());
        let config = OfflineFixationConfig::default();
        let fixations = super::super::classify::classify_session(&session, &config);
        let report = Report::build(&session, &config, &fixations);
        for (src, rows) in report.source[..2].iter().zip([0, 2]) {
            assert_eq!((src.gaze_rate_hz, src.classifier_rate_hz, src.n_expected_samples, src.n_missing_samples), (None, 200.0, rows, 0), "{}", src.device);
        }
        let rate = gazedeck_core::validation::gaze_rate::GazeRate::of(normal.iter().map(|g| g.device_ts.secs()));
        let src = &report.source[2];
        assert_eq!((src.gaze_rate_hz, src.classifier_rate_hz), (rate.hz, rate.classifier_hz));
        assert_eq!((src.n_expected_samples, src.n_missing_samples), (rate.expected_samples(9.0 / 200.0, 10), 0));
    }

    /// A null number stays null whatever the name and sorts after the numbered.
    #[test]
    fn a_report_is_not_numbered_from_names() {
        let (dir, mut json) = report_json("not-parsed");
        with_results(&mut json, REPORT_SCHEMA_VERSION, &[("Session", None), ("Validation 9", None), ("Validation 10", Some(10))]);
        let read_back = read_written(&dir, &json);
        assert_eq!(numbers(&read_back), [None, None, Some(10)]);
        assert_eq!(names(&read_back), ["Session", "Validation 10", "Validation 9"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn report_names_the_fixation_samples_file() {
        let session = make_session(10);
        let config = OfflineFixationConfig::default();
        let report = Report::build(&session, &config, &super::super::classify::classify_session(&session, &config));
        assert_eq!(report.fixation_samples, "fixation_samples.csv");
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["fixation_samples"], "fixation_samples.csv");
    }

    /// An older report without the `fixation_samples` key reads, outdated by its rules, never unreadable.
    #[test]
    fn an_older_report_without_samples_reads_as_outdated() {
        let session = make_session(10);
        let config = OfflineFixationConfig::default();
        let report = Report::build(&session, &config, &super::super::classify::classify_session(&session, &config));
        let mut json = serde_json::to_value(&report).unwrap();
        json.as_object_mut().unwrap().remove("fixation_samples");
        json["analysis_revision"] = (FIXATIONS_REVISION - 1).into();
        let dir = std::env::temp_dir().join(format!("gazedeck-analysis-report-older-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FIXATIONS_REPORT), serde_json::to_vec(&json).unwrap()).unwrap();
        let read = Report::read(&dir);
        std::fs::remove_dir_all(&dir).ok();
        let read = read.expect("an older report reads").expect("present");
        assert!(!read.rules_match());
        assert_eq!(read.fixation_samples, "");
    }

    #[test]
    fn read_missing_report_returns_none() {
        let dir = std::env::temp_dir().join(format!("gazedeck-analysis-report-missing-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(Report::read(&dir).unwrap().is_none());
        std::fs::remove_dir_all(&dir).ok();
    }
}
