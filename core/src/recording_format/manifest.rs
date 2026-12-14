//! What `manifest.json` is built from: per-device registration, pipeline parameters in force, the
//! footer blocks it advertises, the episode capture the validation writer hands back.

use serde::{Deserialize, Serialize};

use crate::camera::CalibrationData;
use super::DeviceType;
use crate::vision::DetectionConfig;
use crate::surface::{ValidationTarget, ValidationTargetMm};

use super::{GazeRow, PoseRow};

/// Per-device analysis blocks `footer.json` carries, named once so the manifest's advertisement and
/// the footer writer cannot disagree.
pub const FOOTER_PER_DEVICE_BLOCKS: [&str; 7] = [
    "q1_latency_ms",
    "q3_data_loss",
    "clock_sync",
    "integrity",
    "time_echo",
    "anchor",
    "pose_latency_ms",
];

/// One surface as the recording describes it. `width_mm`/`height_mm` turn `x_mm` into `x_norm`;
/// `tag_layouts` is the plane every pose row was solved against, which re-detection needs and a
/// later profile edit would lose.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SurfaceSnapshot {
    pub name: String,
    pub width_mm: f64,
    pub height_mm: f64,
    /// Tag ids belonging to this surface, ascending (a pose row's `detected_tag_ids` lists the
    /// whole frame). Gone once the profile is edited.
    #[serde(default)]
    pub tag_ids: Vec<u32>,
    #[serde(default)]
    pub tag_layouts: Vec<TagLayoutSnapshot>,
}

/// A profile's `f32` mm as the `f64` of their shortest decimal (10.2, not 10.199999809265137);
/// round trip to `f32` stays exact.
fn widen(v: f32) -> f64 {
    match v.to_string().parse::<f64>() {
        #[allow(clippy::cast_possible_truncation)]
        Ok(w) if w as f32 == v => w,
        _ => f64::from(v),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TagLayoutSnapshot {
    pub id: u32,
    pub corners_mm: [[f64; 2]; 4],
}

impl SurfaceSnapshot {
    #[must_use]
    pub fn of(s: &crate::surface::Surface) -> Self {
        let mut tag_layouts: Vec<TagLayoutSnapshot> = s
            .tag_layouts
            .iter()
            // `Surface::validate` holds every layout to four corners; an unvalidated profile with
            // fewer is not recorded as a tag it cannot be.
            .filter_map(|(&id, c)| {
                let corner = |i: usize| c.get(i).map(|p| [widen(p.x), widen(p.y)]);
                Some(TagLayoutSnapshot { id, corners_mm: [corner(0)?, corner(1)?, corner(2)?, corner(3)?] })
            })
            .collect();
        tag_layouts.sort_unstable_by_key(|t| t.id);
        Self {
            name: s.name.clone(),
            width_mm: s.width_mm,
            height_mm: s.height_mm,
            tag_ids: {
                let mut ids: Vec<u32> = s.tag_layouts.keys().copied().collect();
                ids.sort_unstable();
                ids
            },
            tag_layouts,
        }
    }

    /// The surface for re-detecting with the recorded layout rather than today's profile. `None`
    /// without layouts. Validation targets are not rebuilt (registration does not read them).
    #[must_use]
    pub fn surface(&self) -> Option<crate::surface::Surface> {
        if self.tag_layouts.is_empty() {
            return None;
        }
        #[allow(clippy::cast_possible_truncation)]
        let tag_layouts = self
            .tag_layouts
            .iter()
            .map(|t| (t.id, t.corners_mm.iter().map(|c| nalgebra::Point2::new(c[0] as f32, c[1] as f32)).collect()))
            .collect();
        Some(crate::surface::Surface {
            name: self.name.clone(),
            width_mm: self.width_mm,
            height_mm: self.height_mm,
            tag_layouts,
            validation_targets: Vec::new(),
            validation_accuracy_threshold_deg: None,
        })
    }
}

/// One device to register at session start. `validation_targets_norm` and `validation_targets_mm`
/// are required: the immutable snapshot of the operator's surface, embedded in `manifest.json` so
/// consumers need not re-derive them.
// `Debug` is hand-written because `log` is a boxed `Fn`, which is not `Debug`.
#[derive(Clone)]
pub struct DeviceRegistration {
    pub device_id: u32,
    pub label: String,
    pub device_type: DeviceType,
    pub hardware_id: String,
    pub video_ext: String,
    pub video_format: String,
    /// Scene-camera intrinsics and lens model every pose was solved with; serialised as
    /// `calibration`. Without it poses cannot be re-derived.
    pub calibration: CalibrationData,
    /// Configured gaze-frequency mode in Hz where the vendor API exposes it (`configured_gaze_hz`,
    /// else `null`). The realised rate comes from timestamps.
    pub configured_gaze_hz: Option<u32>,
    /// Every surface of the study in profile order; a row's `surface` indexes it.
    pub surfaces: Vec<SurfaceSnapshot>,
    pub validation_surface: u8,
    pub validation_targets_norm: Vec<ValidationTarget>,
    pub validation_targets_mm: Vec<ValidationTargetMm>,
    /// The validation surface's accuracy criterion at session start, degrees
    /// (`Surface::accuracy_threshold_deg`, default resolved): every episode is judged at it
    /// whatever a profile says later.
    pub validation_accuracy_threshold_deg: f64,
    /// Live clock-telemetry handle, drained into the footer's `clock_sync` at stop. Required, not
    /// optional: created at activation long before registration, and an optional sink always `None`
    /// in production is how a broadcast bug stayed invisible for months. A synthetic session passes
    /// `Arc::default()` (an empty media list, the true answer).
    pub clock: std::sync::Arc<crate::telemetry::DeviceTelemetry>,
    /// Operator-log sink (`device:log` toast): surfaces channel overflow onset to the operator
    /// (channel 2); magnitude lands in `integrity.channel_overflow_drops` (channel 1). Created at
    /// activation like `clock`; a synthetic session passes a no-op.
    pub log: crate::logging::DeviceLogFn,
}

/// One device's gaze and pose samples drained from the validation capture at `validation_complete`,
/// with the target snapshot to score them.
pub struct CapturedEpisode {
    pub device_label: String,
    pub targets_mm: Vec<ValidationTargetMm>,
    pub gazes: Vec<GazeRow>,
    pub poses: Vec<PoseRow>,
    /// The capture hit `MAX_CAPTURE_*_ROWS` and the tail was not kept in memory (the on-disk
    /// streams hold everything).
    pub truncated: bool,
    /// Accuracy criterion the episode is judged at, degrees
    /// (`DeviceRegistration::validation_accuracy_threshold_deg`).
    pub accuracy_threshold_deg: f64,
    /// Scene camera matrix, row-major, for the lag score's gaze projection.
    pub camera_matrix: Option<[f64; 9]>,
    pub surface_mm: Option<(f64, f64)>,
    /// Index in `gazes` of the first row after the nodding step was marked
    /// (`JournalEvent::ValidationNodStart`); `None` without a mark.
    pub nod_start: Option<usize>,
}

/// Slug a device label into its directory name under `devices/`. One definition on purpose: it
/// creates the directory (`DeviceWriter::new`), is the manifest's `directory` pointer, and is
/// collision-checked by the rename command; drift would orphan the pointer or interleave two
/// devices' streams. A path separator or Windows-refused character becomes `-`; a dots-only name is
/// not left to mean a directory.
#[must_use]
pub fn device_label_slug(label: &str) -> String {
    let slug = path_safe(label, '-').replace(' ', "-").to_lowercase();
    if slug.chars().all(|c| c == '.') { "-".repeat(slug.len().max(1)) } else { slug }
}

/// Slug a session label into `{ts}_{slug}{short_id}`: spaces and path characters become `_`, so the
/// session is one directory under the sessions root; the manifest keeps the label verbatim.
#[must_use]
pub fn session_label_slug(label: &str) -> String {
    path_safe(label, '_').replace(' ', "_")
}

/// `calibration.source` of a manifest `devices[]` entry, `unknown` when absent.
#[must_use]
pub fn manifest_calibration_source(device: &serde_json::Value) -> &str {
    device.get("calibration").and_then(|c| c.get("source")).and_then(serde_json::Value::as_str).unwrap_or("unknown")
}

/// `device_type` of a manifest `devices[]` entry, the one parse every reader shares; `None`: absent or unknown to this build.
#[must_use]
pub fn manifest_device_type(device: &serde_json::Value) -> Option<DeviceType> {
    device.get("device_type").and_then(|v| <DeviceType as Deserialize>::deserialize(v).ok())
}

fn path_safe(label: &str, with: char) -> String {
    label
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { with } else { c })
        .collect()
}

/// Manifest `profile`: the study profile the session ran, `id` null without one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManifestProfile {
    pub id: Option<String>,
    pub name: Option<String>,
    /// `false` = validation off on purpose, so no episode is not a forgotten one.
    pub validation_enabled: bool,
}

/// Manifest `pipeline`: parameters pinned as part of the scientific contract (the pose-age gate
/// controls what counts as data loss; the segments name what `latency_ms` measures).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ManifestPipeline {
    pub max_pose_age_ms: Option<u32>,
    pub q1_latency_segment: String,
    pub pose_latency_segment: String,
    /// Every tunable in force, as the structs the subsystems run on. `None` only for a synthetic
    /// session.
    pub live: Option<LiveConfig>,
}

/// What the recorder writes into the manifest's `profile` and `pipeline`.
#[derive(Debug, Clone)]
pub struct SessionPipelineMeta {
    pub max_pose_age_ms: Option<u32>,
    pub profile: ManifestProfile,
    pub live: Option<LiveConfig>,
}

impl Default for SessionPipelineMeta {
    fn default() -> Self {
        Self {
            max_pose_age_ms: None,
            profile: ManifestProfile { id: None, name: None, validation_enabled: true },
            live: None,
        }
    }
}

/// The projection gates in force: the manifest carries the struct verbatim so a reader sees the
/// gate that decided what counted as loss. Defaults: `projection/config.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ProjectionConfig {
    pub max_pose_age_s: f64,
    /// Lead side: how far a zero-order hold may reach into the future, seconds.
    pub max_pose_lead_s: f64,
    /// Mean reprojection residual ceiling, pixels, while the fit is weakly constrained (fewer than
    /// `OVERDETERMINED_POSE_TAGS` tags).
    pub max_reproj_error_px: f64,
    /// The same ceiling once over-determined, where the residual measures motion blur rather than
    /// plane error. `None` = one ceiling at every tag count; the live path writes `Some`.
    #[serde(default)]
    pub max_reproj_error_px_overdetermined: Option<f64>,
    /// Distinct layout tags in the solve, at least.
    pub min_pose_tags: usize,
}

/// The scene decoder's tunables in force (defaults: `decode/`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DecodeConfig {
    /// Access units with no RTP marker ever seen before the per-access-unit decoder is retired for
    /// the activation.
    pub au_markerless_frames: u64,
}

/// What the live flow ran on: detection (the profile's), projection, decode. A block belongs here
/// if an analyst cannot read the rows correctly without it: `projection`'s gates decide which poses
/// exist (footer `anchor` and Q3 are not comparable across a change); `detection`'s
/// `max_pose_age_ms` and `motion_budget_deg` decide which gaze samples were projected. Engine
/// policy is not the test: a constant tells a reader nothing, and where a per-row column carries
/// the truth (`poses.forward_blur`, `poses.tracked`) repeating it gives two
/// places to disagree.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveConfig {
    pub detection: DetectionConfig,
    pub projection: ProjectionConfig,
    pub decode: DecodeConfig,
}

impl std::fmt::Debug for DeviceRegistration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceRegistration")
            .field("device_id", &self.device_id)
            .field("label", &self.label)
            .field("device_type", &self.device_type)
            .field("hardware_id", &self.hardware_id)
            .field("video_ext", &self.video_ext)
            .field("video_format", &self.video_format)
            .field("calibration", &self.calibration)
            .field("configured_gaze_hz", &self.configured_gaze_hz)
            .field("surfaces", &self.surfaces)
            .field("validation_surface", &self.validation_surface)
            .field("validation_targets_norm", &self.validation_targets_norm)
            .field("validation_targets_mm", &self.validation_targets_mm)
            .field("validation_accuracy_threshold_deg", &self.validation_accuracy_threshold_deg)
            .field("clock", &self.clock)
            .field("log", &"<DeviceLogFn>")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nalgebra::Point2;

    #[test]
    fn calibration_source_is_the_manifests_own_word() {
        let g3 = serde_json::json!({ "device_type": DeviceType::TobiiG3, "calibration": { "source": "device" } });
        let neon = serde_json::json!({ "device_type": "neon", "calibration": { "source": "spec_default" } });
        assert_eq!(manifest_calibration_source(&g3), "device");
        assert_eq!(manifest_calibration_source(&neon), "spec_default");
        assert_eq!(manifest_calibration_source(&serde_json::json!({ "device_type": "neon" })), "unknown");
    }

    /// Each tag's corners, ascending id, and the surface re-detection needs, round-trip.
    #[test]
    fn a_surface_snapshot_records_the_layout_and_gives_it_back() {
        let mut s = crate::surface::Surface::default();
        s.tag_layouts.insert(3, vec![Point2::new(10.0, 10.0), Point2::new(60.0, 10.0), Point2::new(60.0, 60.0), Point2::new(10.0, 60.0)]);
        s.tag_layouts.insert(1, vec![Point2::new(0.5, 0.25), Point2::new(40.5, 0.25), Point2::new(40.5, 40.25), Point2::new(0.5, 40.25)]);
        let snap = SurfaceSnapshot::of(&s);
        assert_eq!(snap.tag_layouts.iter().map(|t| t.id).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(snap.tag_layouts[1].corners_mm[1], [60.0, 10.0], "TR");

        let json = serde_json::to_string(&snap).unwrap();
        let read: SurfaceSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(read.surface().expect("5.2 snapshot").tag_layouts, s.tag_layouts);

        let mut typed = crate::surface::Surface::default();
        typed.tag_layouts.insert(0, vec![Point2::new(10.2, 0.1), Point2::new(60.3, 0.1), Point2::new(60.3, 50.7), Point2::new(10.2, 50.7)]);
        let snap = SurfaceSnapshot::of(&typed);
        assert_eq!(snap.tag_layouts[0].corners_mm[0], [10.2, 0.1], "the entered decimal, not the f32's widening");
        let read: SurfaceSnapshot = serde_json::from_str(&serde_json::to_string(&snap).unwrap()).unwrap();
        assert_eq!(read.surface().unwrap().tag_layouts, typed.tag_layouts);

        let old: SurfaceSnapshot =
            serde_json::from_str(r#"{"id":0,"name":"s","width_mm":297.0,"height_mm":210.0,"tag_ids":[1,3]}"#).unwrap();
        assert!(old.tag_layouts.is_empty() && old.surface().is_none());
    }
}
