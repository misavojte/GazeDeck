//! Re-reads a finished evidence session directory: `manifest.json`, each device's `gazes.jsonl.zst` / `poses.jsonl.zst`, and `journal.jsonl.zst`.
//!
//! Rows, envelope and the manifest's `profile` and `pipeline` are the writer's own types (`recording_format`); the rest of the manifest is a typed subset.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::Deserialize;

use gazedeck_core::recording_format::{ClockProbeRow, JournalEvent, CLOCK_PROBE_FILE};
use gazedeck_core::recording_format::{Enveloped, GazeRow, ManifestFile, PoseRow, MANIFEST_FILE};
use gazedeck_core::recording_format::{FooterFile, FormatVersion, GazePayloadBytes, ManifestPipeline, ManifestProfile};

use super::wall_to_device::WallToDevice;
use super::AnalysisError;

pub type JournalRow = Enveloped<JournalEvent>;

/// The recording's name before any device suffix: `label` trimmed, else the first 8 characters (chars, not bytes) of `session_id`. Listing names a recording by it.
#[must_use]
pub fn participant_base(label: Option<&str>, session_id: &str) -> String {
    match label.map(str::trim) {
        Some(label) if !label.is_empty() => label.to_string(),
        _ => session_id.chars().take(8).collect(),
    }
}

/// The participant rule ([`RecordedDevice::participant`]) over the manifest's `label` and `session_id`, the device count and the device's label.
fn participant_name(manifest: &Manifest, n_devices: usize, device_label: &str) -> String {
    let base = participant_base(manifest.label.as_deref(), &manifest.session_id);
    if n_devices > 1 {
        format!("{base} / {device_label}")
    } else {
        base
    }
}

impl Manifest {
    /// Each listed device's participant in manifest order, counted over `devices` (what [`RecordedDevice::participant`] holds), without reading a stream (what a batch over many recordings compares).
    #[must_use]
    pub fn participants(&self) -> Vec<String> {
        self.devices.iter().map(|d| participant_name(self, self.devices.len(), &d.label)).collect()
    }
}

/// Typed subset of `manifest.json`; unknown fields are ignored.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Manifest {
    pub session_id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub devices: Vec<ManifestDevice>,
    /// The gates the live flow ran under, reapplied by re-analysis (`reproject::ReprojectGates::from_manifest`).
    #[serde(default)]
    pub pipeline: Option<ManifestPipeline>,
    /// The study profile the session ran (`profile.id`); its `id` is `null` when the session had none.
    #[serde(default)]
    pub profile: Option<ManifestProfile>,
}

#[allow(clippy::unnecessary_wraps)] // serde's `default` needs the field's type
fn no_targets() -> Option<Vec<gazedeck_core::surface::ValidationTarget>> {
    Some(Vec::new())
}

fn lenient_targets<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<gazedeck_core::surface::ValidationTarget>>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).ok())
}

#[derive(Clone, Debug, Deserialize)]
pub struct ManifestDevice {
    pub device_id: u32,
    pub label: String,
    pub directory: String,
    /// The intrinsics in force when recorded; `None` when absent, which makes offline re-projection optional.
    #[serde(default)]
    pub calibration: Option<ManifestCalibration>,
    #[serde(default)]
    pub surfaces: Vec<gazedeck_core::recording_format::SurfaceSnapshot>,
    #[serde(default)]
    pub validation_surface: u8,
    /// The validation targets on that surface as the session ran them; an absent key is no targets, `None` when the key is there but does not parse (wrong type or arity): the manifest still opens, and a profile restore refuses rather than rebuild the surface with its targets dropped.
    #[serde(default = "no_targets", deserialize_with = "lenient_targets")]
    pub validation_targets_norm: Option<Vec<gazedeck_core::surface::ValidationTarget>>,
    #[serde(default)]
    pub validation_accuracy_threshold_deg: Option<f64>,
}

impl ManifestDevice {
    /// The surfaces as recorded with their tag layouts, in index order; `None` when there are none or any snapshot lacks layouts (a set is never part recorded, part today's profile).
    #[must_use]
    pub fn recorded_surfaces(&self) -> Option<gazedeck_core::surface::SurfaceSet> {
        if self.surfaces.is_empty() {
            return None;
        }
        let surfaces: Option<Vec<gazedeck_core::surface::Surface>> =
            self.surfaces.iter().map(gazedeck_core::recording_format::SurfaceSnapshot::surface).collect();
        let mut surfaces = surfaces?;
        // The recorded targets on the validation surface: profile restore reads them here.
        if let (Some(vs), Some(targets)) = (surfaces.get_mut(usize::from(self.validation_surface)), &self.validation_targets_norm) {
            vs.validation_targets.clone_from(targets);
            vs.validation_accuracy_threshold_deg = self
                .validation_accuracy_threshold_deg
                .filter(|t| *t != gazedeck_core::surface::DEFAULT_ACCURACY_THRESHOLD_DEG);
        }
        Some(gazedeck_core::surface::SurfaceSet::new(surfaces))
    }
}

/// The camera calibration as recorded. Only the matrix is read: `GazeRow.x_px`/`y_px` are already undistorted, so re-projecting needs `K⁻¹` only; a reader using the distortion coefficients would undistort twice.
#[derive(Clone, Debug, Deserialize)]
pub struct ManifestCalibration {
    pub camera_matrix_row_major: Vec<f64>,
}

impl ManifestCalibration {
    /// `K⁻¹`, or `None` when the matrix is malformed or singular ([`gazedeck_core::projection::ProjectionStage::new`]'s refusal: a garbage inverse yields plausible nonsense).
    #[must_use]
    pub fn k_inverse(&self) -> Option<nalgebra::Matrix3<f64>> {
        if self.camera_matrix_row_major.len() != 9
            || !self.camera_matrix_row_major.iter().all(|v| v.is_finite())
        {
            return None;
        }
        nalgebra::Matrix3::from_row_slice(&self.camera_matrix_row_major).try_inverse()
    }
}

/// The full lens model as recorded, for re-running detection and projection on recorded frames (benches only; analysis reads [`ManifestCalibration`]). Every field required: a missing or unknown value is refused, never read as a default.
#[derive(Deserialize)]
pub struct RecordedLens {
    camera_matrix_row_major: Vec<f64>,
    distortion_coefficients: Vec<f64>,
    distortion_model: gazedeck_core::camera::DistortionModel,
    scene_camera_width_px: u32,
    scene_camera_height_px: u32,
    rolling_shutter_readout_s: f64,
    source: gazedeck_core::camera::CalibrationSource,
}

impl RecordedLens {
    /// The calibration the recorder wrote for the device in `directory`, or one sentence naming what is wrong.
    pub fn of(file: &ManifestFile, directory: &str) -> Result<gazedeck_core::camera::CalibrationData, String> {
        let device = file.value["devices"]
            .as_array()
            .and_then(|ds| ds.iter().find(|d| d["directory"].as_str() == Some(directory)))
            .ok_or_else(|| format!("manifest.json lists no device {directory}"))?;
        let lens = Self::deserialize(&device["calibration"]).map_err(|e| format!("device {directory}: calibration in manifest.json: {e}"))?;
        let m = &lens.camera_matrix_row_major;
        if m.len() != 9 || !m.iter().all(|v| v.is_finite()) {
            return Err(format!("device {directory}: camera_matrix_row_major in manifest.json is not 9 finite numbers"));
        }
        Ok(gazedeck_core::camera::CalibrationData {
            camera_matrix: nalgebra::Matrix3::from_row_slice(m),
            distortion_coefficients: lens.distortion_coefficients,
            distortion_model: lens.distortion_model,
            scene_camera_width_px: lens.scene_camera_width_px,
            scene_camera_height_px: lens.scene_camera_height_px,
            rolling_shutter_readout_s: lens.rolling_shutter_readout_s,
            source: lens.source,
        })
    }
}

pub struct RecordedDevice {
    device_id: u32,
    label: Arc<str>,
    /// Fixed at open from [`Manifest::participants`], index-aligned with the manifest's devices.
    participant: Arc<str>,
    /// The manifest's `directory`: where its sidecars live (clock pairs, raw video, index).
    directory: String,
    gazes: Vec<Enveloped<GazeRow>>,
    poses: Vec<Enveloped<PoseRow>>,
    gazes_complete: bool,
    poses_complete: bool,
    k_inverse: Option<nalgebra::Matrix3<f64>>,
    surfaces: Vec<gazedeck_core::recording_format::SurfaceSnapshot>,
    /// Footer `gaze_payload_bytes`: the distinct gaze payload lengths received, or why unknown.
    gaze_payload_bytes: GazePayloadBytes,
    /// `clock_probe.jsonl.zst` rows read; a truncated file keeps the rows before the cut.
    clock_probe: Vec<ClockProbeRow>,
    /// Why an existing probe file could not be read whole; `None` when absent or read whole.
    clock_probe_error: Option<String>,
}

impl RecordedDevice {
    /// The footer's `gaze_payload_bytes` for this device (Neon: which payload variants arrived; `[]` on a tracker whose length is not the variant), or no footer, or no key for this device.
    pub fn gaze_payload_bytes(&self) -> &GazePayloadBytes {
        &self.gaze_payload_bytes
    }

    pub fn surfaces(&self) -> &[gazedeck_core::recording_format::SurfaceSnapshot] {
        &self.surfaces
    }

    pub fn surface_sizes(&self) -> Vec<gazedeck_core::surface::SurfaceSize> {
        self.surfaces
            .iter()
            .map(|s| gazedeck_core::surface::SurfaceSize::new(s.width_mm, s.height_mm))
            .collect()
    }

    pub fn device_id(&self) -> u32 {
        self.device_id
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    /// The participant this device's wearer is named by in every export (glossary): the manifest `label` trimmed, else the first 8 characters of `session_id`. A multi-device session appends ` / <device label>`, counted over every device the manifest lists, with gaze rows or not, so one empty stream never renames another's participant.
    pub fn participant(&self) -> &str {
        &self.participant
    }

    pub fn directory(&self) -> &str {
        &self.directory
    }

    pub fn gazes(&self) -> &[Enveloped<GazeRow>] {
        &self.gazes
    }

    /// Host wall time onto this device's clock: the probe, else gaze arrival. The one clock export and fixations place journal stamps by.
    #[must_use]
    pub fn wall_to_device(&self) -> WallToDevice {
        WallToDevice::new(&self.clock_probe, &self.gazes)
    }

    pub fn clock_probe_error(&self) -> Option<&str> {
        self.clock_probe_error.as_deref()
    }

    pub fn poses(&self) -> &[Enveloped<PoseRow>] {
        &self.poses
    }

    pub fn gazes_complete(&self) -> bool {
        self.gazes_complete
    }

    pub fn poses_complete(&self) -> bool {
        self.poses_complete
    }

    /// `K⁻¹`, when usable intrinsics were recorded; `None` disables offline re-projection (recorded coordinates are used).
    pub fn k_inverse(&self) -> Option<&nalgebra::Matrix3<f64>> {
        self.k_inverse.as_ref()
    }

    pub fn wall_span(&self) -> Option<(f64, f64)> {
        let first = self.gazes.first()?.wall_ts;
        let last = self.gazes.last()?.wall_ts;
        Some((first, last))
    }

    #[cfg(test)]
    pub(crate) fn synthetic(
        label: &str,
        gazes: Vec<GazeRow>,
        poses: Vec<PoseRow>,
    ) -> Self {
        let gazes = gazes
            .into_iter()
            .enumerate()
            .map(|(i, row)| Enveloped { seq: i as u64, wall_ts: row.device_ts.secs(), row })
            .collect();
        let poses = poses
            .into_iter()
            .enumerate()
            .map(|(i, row)| Enveloped { seq: i as u64, wall_ts: row.device_ts.secs(), row })
            .collect();
        Self {
            device_id: 0,
            label: Arc::from(label),
            participant: Arc::from(label),
            directory: label.to_string(),
            gazes,
            poses,
            gazes_complete: true,
            poses_complete: true,
            k_inverse: None,
            surfaces: Vec::new(),
            gaze_payload_bytes: GazePayloadBytes::NoFooter,
            clock_probe: Vec::new(),
            clock_probe_error: None,
        }
    }

    /// Restamp each gaze row's arrival as `wall(device_ts)`.
    #[cfg(test)]
    pub(crate) fn with_gaze_wall(mut self, wall: impl Fn(f64) -> f64) -> Self {
        for g in &mut self.gazes {
            g.wall_ts = wall(g.row.device_ts.secs());
        }
        self
    }

    #[cfg(test)]
    pub(crate) fn with_clock_probe(mut self, rows: Vec<ClockProbeRow>) -> Self {
        self.clock_probe = rows;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_k_inverse(mut self, k_inv: nalgebra::Matrix3<f64>) -> Self {
        self.k_inverse = Some(k_inv);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_surfaces(mut self, names: &[&str]) -> Self {
        self.surfaces = names
            .iter()
            .map(|n| gazedeck_core::recording_format::SurfaceSnapshot {
                name: (*n).to_string(),
                width_mm: 500.0,
                height_mm: 300.0,
                tag_ids: Vec::new(),
                tag_layouts: Vec::new(),
            })
            .collect();
        self
    }

    #[cfg(test)]
    pub(crate) fn with_surface_sizes(mut self, surfaces: &[(&str, f64, f64)]) -> Self {
        self.surfaces = surfaces
            .iter()
            .map(|(n, w, h)| gazedeck_core::recording_format::SurfaceSnapshot {
                name: (*n).to_string(),
                width_mm: *w,
                height_mm: *h,
                tag_ids: Vec::new(),
                tag_layouts: Vec::new(),
            })
            .collect();
        self
    }

    #[cfg(test)]
    pub(crate) fn with_device_id(mut self, device_id: u32) -> Self {
        self.device_id = device_id;
        self
    }
}

pub struct RecordedSession {
    dir: PathBuf,
    manifest: Manifest,
    devices: Vec<RecordedDevice>,
    journal: Vec<JournalRow>,
    closed: bool,
}

impl RecordedSession {
    /// [`Self::open_with_manifest`] without the raw manifest.
    pub fn open(dir: &Path) -> Result<Self, AnalysisError> {
        Self::open_with_manifest(dir).map(|(session, _)| session)
    }

    /// Open the session directory at `dir`: check the manifest's format ([`ManifestFile::read`], before any typed parse), parse it, read every device's streams and the journal (an absent journal is empty). Also returns the gated raw manifest, so a caller needing untyped fields reads it once.
    pub fn open_with_manifest(dir: &Path) -> Result<(Self, ManifestFile), AnalysisError> {
        let file = ManifestFile::read(dir)?;
        Self::open_gated(dir, file)
    }

    /// [`Self::open_with_manifest`] through [`ManifestFile::read_for_replay`] (a same-keys older format also opens), with the format read. Replay tools only: its rows' recorded meaning may be another format's.
    pub fn open_for_replay(dir: &Path) -> Result<(Self, ManifestFile, FormatVersion), AnalysisError> {
        let (file, version) = ManifestFile::read_for_replay(dir)?;
        let (session, file) = Self::open_gated(dir, file)?;
        Ok((session, file, version))
    }

    fn open_gated(dir: &Path, file: ManifestFile) -> Result<(Self, ManifestFile), AnalysisError> {
        let manifest = Manifest::deserialize(&file.value)
            .map_err(|e| AnalysisError::Json { path: dir.join(MANIFEST_FILE), source: e })?;
        if manifest.devices.is_empty() {
            return Err(AnalysisError::NoDevices);
        }

        // Before the streams: a footer written while they are read must not mark a partial read closed. Exists, not readable: `provenance::closed_since` uses the same rule.
        let closed = dir.join(gazedeck_core::recording_format::FOOTER_FILE).exists();
        let footer = FooterFile::read(dir);
        let mut devices = Vec::with_capacity(manifest.devices.len());
        for (d, participant) in manifest.devices.iter().zip(manifest.participants()) {
            let dev_dir = dir.join("devices").join(&d.directory);

            let gazes_path = dev_dir.join(gazedeck_core::recording_format::GAZES_FILE);
            // Not closed: a writer killed before its first write leaves no file; empty, not unreadable.
            let (mut gazes, gazes_complete): (Vec<Enveloped<GazeRow>>, bool) =
                if !closed && !gazes_path.exists() { (Vec::new(), false) } else { read_jsonl_zst(&gazes_path)? };
            gazes.sort_by(|a, b| {
                a.row.device_ts.partial_cmp(&b.row.device_ts).unwrap_or(std::cmp::Ordering::Equal)
            });

            let poses_path = dev_dir.join(gazedeck_core::recording_format::POSES_FILE);
            let (mut poses, poses_complete): (Vec<Enveloped<PoseRow>>, bool) =
                if !closed && !poses_path.exists() { (Vec::new(), false) } else { read_jsonl_zst(&poses_path)? };
            poses.sort_by(|a, b| {
                a.row.device_ts.partial_cmp(&b.row.device_ts).unwrap_or(std::cmp::Ordering::Equal)
            });

            // A sidecar: unreadable falls back to gaze arrival, never blocks the analysis.
            let probe_path = dev_dir.join(CLOCK_PROBE_FILE);
            let (clock_probe, clock_probe_error) = if probe_path.exists() {
                match read_jsonl_zst::<ClockProbeRow>(&probe_path) {
                    Ok((rows, true)) => (rows, None),
                    Ok((rows, false)) => {
                        let why = format!("{CLOCK_PROBE_FILE} is cut short or corrupt after {} rows", rows.len());
                        (rows, Some(why))
                    }
                    Err(e) => (Vec::new(), Some(e.to_string())),
                }
            } else {
                (Vec::new(), None)
            };

            devices.push(RecordedDevice {
                device_id: d.device_id,
                label: Arc::from(d.label.as_str()),
                participant: Arc::from(participant),
                directory: d.directory.clone(),
                gazes,
                poses,
                gazes_complete,
                poses_complete,
                k_inverse: d.calibration.as_ref().and_then(ManifestCalibration::k_inverse),
                surfaces: d.surfaces.clone(),
                gaze_payload_bytes: FooterFile::gaze_payload_bytes(footer.as_ref(), d.device_id),
                clock_probe,
                clock_probe_error,
            });
        }

        let journal_path = dir.join(gazedeck_core::recording_format::JOURNAL_FILE);
        let journal: Vec<JournalRow> = if journal_path.exists() {
            read_jsonl_zst(&journal_path)?.0
        } else {
            Vec::new()
        };

        Ok((Self { dir: dir.to_path_buf(), manifest, devices, journal, closed }, file))
    }

    /// [`Self::open`] for a report: a not-closed recording with no gaze row (a crash seconds in) is [`AnalysisError::NoGaze`], one readable sentence.
    pub fn open_for_analysis(dir: &Path) -> Result<Self, AnalysisError> {
        let session = Self::open(dir)?;
        if !session.closed && session.devices.iter().all(|d| d.gazes.is_empty()) {
            return Err(AnalysisError::NoGaze);
        }
        Ok(session)
    }

    /// `footer.json` existed when the session was opened, sampled before its streams were read.
    #[must_use]
    pub fn closed(&self) -> bool {
        self.closed
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn devices(&self) -> &[RecordedDevice] {
        &self.devices
    }

    pub fn journal(&self) -> &[JournalRow] {
        &self.journal
    }

    #[cfg(test)]
    pub(crate) fn synthetic(devices: Vec<RecordedDevice>, journal: Vec<JournalRow>) -> Self {
        let listed = devices
            .iter()
            .map(|d| ManifestDevice {
                device_id: d.device_id(),
                label: d.label().to_string(),
                directory: d.directory().to_string(),
                calibration: None,
                surfaces: Vec::new(),
                validation_surface: 0,
                validation_targets_norm: Some(Vec::new()),
                validation_accuracy_threshold_deg: None,
            })
            .collect();
        Self {
            dir: PathBuf::new(),
            manifest: Manifest {
                session_id: "synthetic".to_string(),
                label: None,
                started_at: None,
                devices: listed,
                pipeline: None,
                profile: None,
            },
            devices,
            journal,
            closed: true,
        }
        .named()
    }

    /// Each device's participant from the manifest, as open sets it.
    #[cfg(test)]
    fn named(mut self) -> Self {
        for (d, p) in self.devices.iter_mut().zip(self.manifest.participants()) {
            d.participant = Arc::from(p);
        }
        self
    }

    #[cfg(test)]
    pub(crate) fn with_label(mut self, label: &str) -> Self {
        self.manifest.label = Some(label.to_string());
        self.named()
    }

    #[cfg(test)]
    pub(crate) fn with_session_id(mut self, session_id: &str) -> Self {
        self.manifest.session_id = session_id.to_string();
        self.named()
    }
}

/// The bench replay's stderr line for a recording of a non-current format (`open_for_replay`); `None` at the current format. One sentence for every replay tool.
#[must_use]
pub fn replay_notice(dir: &Path, version: FormatVersion) -> Option<String> {
    (version != FormatVersion::CURRENT).then(|| {
        format!("{}: recording format {version}, replayed under current rules (format {})", dir.display(), FormatVersion::CURRENT)
    })
}

/// [`gazedeck_core::recording_format::read_jsonl_zst`] with this crate's error.
pub fn read_jsonl_zst<T: DeserializeOwned>(path: &Path) -> Result<(Vec<T>, bool), AnalysisError> {
    Ok(gazedeck_core::recording_format::read_jsonl_zst(path)?)
}

/// [`gazedeck_core::recording_format::read_jsonl_zst_where`] with this crate's error.
pub fn read_jsonl_zst_where<T: DeserializeOwned>(path: &Path, keep: impl FnMut(&T) -> bool) -> Result<(Vec<T>, bool), AnalysisError> {
    Ok(gazedeck_core::recording_format::read_jsonl_zst_where(path, keep)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;
    use uuid::Uuid;

    fn temp_path(suffix: &str) -> PathBuf {
        std::env::temp_dir().join(format!("gazedeck-analysis-session-{}-{suffix}", Uuid::new_v4()))
    }

    #[derive(Debug, serde::Serialize, serde::Deserialize, PartialEq)]
    struct Row {
        seq: u64,
        wall_ts: f64,
        v: u32,
    }

    fn write_zst_jsonl(path: &Path, rows: &[Row]) {
        let file = File::create(path).unwrap();
        let mut enc = zstd::stream::write::Encoder::new(file, 3).unwrap();
        for (i, r) in rows.iter().enumerate() {
            writeln!(enc, "{}", serde_json::to_string(r).unwrap()).unwrap();
            if (i + 1) % 50 == 0 {
                enc.flush().unwrap();
            }
        }
        enc.finish().unwrap();
    }

    #[test]
    fn read_jsonl_zst_round_trips_clean_file() {
        let path = temp_path("clean.jsonl.zst");
        let rows: Vec<Row> = (0..5).map(|i| Row { seq: i, wall_ts: i as f64, v: i as u32 * 10 }).collect();
        write_zst_jsonl(&path, &rows);

        let (read, complete): (Vec<Row>, bool) = read_jsonl_zst(&path).unwrap();
        assert!(complete);
        assert_eq!(read, rows);

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn read_jsonl_zst_missing_file_is_an_error() {
        let path = temp_path("missing.jsonl.zst");
        let result: Result<(Vec<Row>, bool), AnalysisError> = read_jsonl_zst(&path);
        assert!(matches!(result, Err(AnalysisError::Io { .. })));
    }

    #[test]
    fn read_jsonl_zst_truncated_stream_returns_partial_rows_incomplete() {
        let path = temp_path("truncated.jsonl.zst");
        let rows: Vec<Row> = (0..200).map(|i| Row { seq: i, wall_ts: i as f64, v: i as u32 }).collect();
        write_zst_jsonl(&path, &rows);

        let full = std::fs::read(&path).unwrap();
        let cut = &full[..full.len() / 2];
        std::fs::write(&path, cut).unwrap();

        let (read, complete): (Vec<Row>, bool) = read_jsonl_zst(&path).unwrap();
        assert!(!complete, "truncated stream must report complete = false");
        assert!(!read.is_empty(), "rows before the cut must still be returned");
        assert!(read.len() < rows.len(), "truncation must have lost some rows");
        for (a, b) in read.iter().zip(rows.iter()) {
            assert_eq!(a, b);
        }

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn read_jsonl_zst_corrupt_row_in_the_middle_is_an_error() {
        let path = temp_path("corrupt-middle.jsonl.zst");
        let file = File::create(&path).unwrap();
        let mut enc = zstd::stream::write::Encoder::new(file, 3).unwrap();
        writeln!(enc, r#"{{"seq":0,"wall_ts":0.0,"v":1}}"#).unwrap();
        writeln!(enc, "not json at all").unwrap();
        writeln!(enc, r#"{{"seq":2,"wall_ts":2.0,"v":3}}"#).unwrap();
        enc.finish().unwrap();
        let result: Result<(Vec<Row>, bool), AnalysisError> = read_jsonl_zst(&path);
        assert!(matches!(result, Err(AnalysisError::Json { .. })));

        std::fs::remove_file(&path).ok();
    }

    /// The one participant rule: label or short id, ` / <device>` when the session has more than one device, counted with or without gaze rows.
    #[test]
    fn participant_rule() {
        let one = || vec![RecordedDevice::synthetic("Neon A", Vec::new(), Vec::new())];
        let two = || {
            vec![
                RecordedDevice::synthetic("Neon A", Vec::new(), Vec::new()),
                RecordedDevice::synthetic("Neon B", Vec::new(), Vec::new()),
            ]
        };
        let names = |s: &RecordedSession| s.devices().iter().map(|d| d.participant().to_string()).collect::<Vec<_>>();
        let id = "3f2a9c1b-77aa-4e0e-9c1d-0123456789ab";

        let s = RecordedSession::synthetic(one(), Vec::new()).with_label("P14");
        assert_eq!(names(&s), ["P14"]);
        let s = RecordedSession::synthetic(one(), Vec::new()).with_label("  P14 ");
        assert_eq!(names(&s), ["P14"], "the label is trimmed");
        let s = RecordedSession::synthetic(two(), Vec::new()).with_label("P14");
        assert_eq!(names(&s), ["P14 / Neon A", "P14 / Neon B"]);
        let s = RecordedSession::synthetic(one(), Vec::new()).with_session_id(id);
        assert_eq!(names(&s), ["3f2a9c1b"]);
        let s = RecordedSession::synthetic(two(), Vec::new()).with_session_id(id).with_label("  ");
        assert_eq!(names(&s), ["3f2a9c1b / Neon A", "3f2a9c1b / Neon B"], "whitespace is no label");

        let gaze = crate::tests::gaze_row(1.0, 0.0, 0.0);
        let devices = vec![
            RecordedDevice::synthetic("Neon A", vec![gaze], Vec::new()),
            RecordedDevice::synthetic("Neon B", Vec::new(), Vec::new()),
        ];
        let s = RecordedSession::synthetic(devices, Vec::new()).with_label("P14");
        assert_eq!(s.devices()[0].participant(), "P14 / Neon A");

        let s = RecordedSession::synthetic(one(), Vec::new()).with_session_id("s");
        assert_eq!(names(&s), ["s"], "an id shorter than 8 is whole");
        let s = RecordedSession::synthetic(one(), Vec::new()).with_session_id("ééééééééàà");
        assert_eq!(names(&s), ["éééééééé"], "chars, not bytes");

        let s = RecordedSession::synthetic(two(), Vec::new());
        assert_eq!(names(&s), ["syntheti / Neon A", "syntheti / Neon B"]);

        let device = |label: &str| serde_json::json!({ "device_id": 1, "label": label, "directory": label });
        let m: Manifest = serde_json::from_value(serde_json::json!({
            "session_id": id, "label": "P14", "devices": [device("Neon A"), device("Neon B")],
        }))
        .unwrap();
        assert_eq!(m.participants(), ["P14 / Neon A", "P14 / Neon B"]);
        let m: Manifest =
            serde_json::from_value(serde_json::json!({ "session_id": id, "devices": [device("Neon A")] })).unwrap();
        assert_eq!(m.participants(), ["3f2a9c1b"]);
    }

    /// The recorded targets and threshold sit on the validation surface only, in its own mm.
    #[test]
    fn recorded_surfaces_carry_the_recorded_targets() {
        let tag = |id: u32| serde_json::json!({ "id": id, "corners_mm": [[0.0, 0.0], [40.0, 0.0], [40.0, 40.0], [0.0, 40.0]] });
        let surface = |w: f64, h: f64, id: u32| serde_json::json!({ "name": format!("s{id}"), "width_mm": w, "height_mm": h, "tag_layouts": [tag(id)] });
        let d: ManifestDevice = serde_json::from_value(serde_json::json!({
            "device_id": 1, "label": "Neon", "directory": "neon",
            "surfaces": [surface(400.0, 300.0, 1), surface(600.0, 400.0, 2)],
            "validation_surface": 1,
            "validation_targets_norm": [{ "x_norm": 0.5, "y_norm": 0.25, "label": "a" }],
            "validation_accuracy_threshold_deg": 2.5,
        }))
        .unwrap();
        let set = d.recorded_surfaces().unwrap();
        let [s0, s1] = set.as_slice() else { panic!("two surfaces") };
        assert!(s0.validation_targets.is_empty());
        assert_eq!(s1.validation_targets, d.validation_targets_norm.clone().unwrap());
        assert_eq!(s1.validation_accuracy_threshold_deg, Some(2.5));
        let mm = s1.validation_targets_mm();
        assert_eq!((mm[0].x_mm, mm[0].y_mm), (300.0, 100.0));

        let mut out_of_range = d.clone();
        out_of_range.validation_surface = 2;
        assert!(out_of_range.recorded_surfaces().unwrap().as_slice().iter().all(|s| s.validation_targets.is_empty()));
    }

    /// One sentence for every bench replay: the recording's format and the current one; none at the current format.
    #[test]
    fn replay_notice_names_both_formats() {
        let v71 = FormatVersion { major: 7, minor: 1 };
        let line = replay_notice(Path::new("/rec"), v71).expect("a line");
        assert_eq!(line, format!("/rec: recording format 7.1, replayed under current rules (format {})", FormatVersion::CURRENT));
        assert_eq!(replay_notice(Path::new("/rec"), FormatVersion::CURRENT), None);
    }

    /// Each opened device carries its own manifest participant, index-aligned.
    #[test]
    fn devices_carry_their_manifest_participant() {
        let dir = std::env::temp_dir().join(format!("participant-per-device-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut listed = Vec::new();
        for (id, label) in [(1, "Neon A"), (2, "Neon B")] {
            let dev = dir.join("devices").join(label);
            std::fs::create_dir_all(&dev).unwrap();
            for f in [gazedeck_core::recording_format::GAZES_FILE, gazedeck_core::recording_format::POSES_FILE] {
                zstd::stream::write::Encoder::new(std::fs::File::create(dev.join(f)).unwrap(), 3).unwrap().finish().unwrap();
            }
            listed.push(serde_json::json!({ "device_id": id, "label": label, "directory": label }));
        }
        let manifest = serde_json::json!({ "session_id": "3f2a9c1b-77", "schema_version": gazedeck_core::recording_format::FORMAT_VERSION, "label": "P7", "devices": listed });
        std::fs::write(dir.join(MANIFEST_FILE), manifest.to_string()).unwrap();
        std::fs::write(dir.join(gazedeck_core::recording_format::FOOTER_FILE), "{}").unwrap();
        let s = RecordedSession::open(&dir).unwrap();
        let names: Vec<&str> = s.devices().iter().map(RecordedDevice::participant).collect();
        assert_eq!(names, s.manifest().participants());
        assert_eq!(names, ["P7 / Neon A", "P7 / Neon B"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The recorder's own manifest, read back bit-equal: every lens field, KannalaBrandt and a cached source included.
    #[test]
    fn recorded_lens_reads_what_the_recorder_wrote() {
        use gazedeck_core::camera::{CalibrationData, CalibrationSource, DistortionModel};
        let lens = CalibrationData {
            camera_matrix: nalgebra::Matrix3::new(891.25, 0.0, 803.5, 0.0, 890.75, 598.125, 0.0, 0.0, 1.0),
            distortion_coefficients: vec![0.1, -0.02, 0.003, -0.0004],
            distortion_model: DistortionModel::KannalaBrandt,
            scene_camera_width_px: 1920,
            scene_camera_height_px: 1080,
            rolling_shutter_readout_s: 0.025,
            source: CalibrationSource::Cache,
        };
        let mut reg = crate::recorder_tests::reg(7, "Tobii G3 1", gazedeck_core::device::DeviceType::TobiiG3, "hw", Some(100));
        reg.calibration = lens.clone();
        let base = temp_path("lens");
        let rec = gazedeck_core::recording::Recording::new_in(base.clone(), None, vec![reg]).expect("create session");
        rec.stop().expect("footer written");
        let file = ManifestFile::read(&rec.session_dir).expect("manifest opens");
        let directory = file.value["devices"][0]["directory"].as_str().expect("directory").to_string();
        let read = RecordedLens::of(&file, &directory).expect("lens reads");
        assert_eq!(serde_json::to_value(&read).unwrap(), serde_json::to_value(&lens).unwrap());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn recorded_lens_refuses_an_unknown_distortion_model() {
        let file = ManifestFile {
            value: serde_json::json!({ "devices": [{ "directory": "neon", "calibration": {
                "camera_matrix_row_major": [890.0, 0.0, 800.0, 0.0, 890.0, 600.0, 0.0, 0.0, 1.0],
                "distortion_coefficients": [0.0, 0.0, 0.0, 0.0], "distortion_model": "Fisheye",
                "scene_camera_width_px": 1600, "scene_camera_height_px": 1200,
                "rolling_shutter_readout_s": 0.025, "source": "device" } }] }),
        };
        let e = RecordedLens::of(&file, "neon").map(|_| ()).unwrap_err();
        assert!(e.contains("Fisheye") && e.contains("neon"), "{e}");
    }
}
