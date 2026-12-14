//! `SceneRegistration`: one scene frame's registration result (pose or its absence, tags seen, overlay, cost) and `DetectedTag`.

use nalgebra::Vector3;
use serde::{Deserialize, Serialize};

use crate::clock::DeviceTime;

use super::SurfaceOverlay;

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct DetectedTag {
    pub tag_id: u32,
    /// Four corners in raw, distorted pixels of the detecting frame, `[TL, TR, BR, BL]` (`vision::apriltag` owns the order). Distorted on purpose: the `PnP` solve undistorts a copy, so these stay where the tag appears in the viewed image and the live canvas draws a quad with no lens math.
    pub corners: [(f32, f32); 4],
    pub center: (f32, f32),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SceneRegistration {
    pub device_id_numeric: u32,
    /// Index of this pose's surface in the profile's `SurfaceSet`; a frame yields one registration per surface, sharing timestamp, detections and image motion.
    pub surface: u8,
    pub timestamp: DeviceTime,
    pub rvec: Option<Vector3<f64>>,
    pub tvec: Option<Vector3<f64>>,
    pub distance_mm: f64,
    pub width: u32,
    pub height: u32,
    /// Refcounted so the hand-off to [`DeviceLiveState`](crate::live::DeviceLiveState) is a bump, not a copy under its lock; built once per frame, never mutated.
    pub detected_tags: std::sync::Arc<[DetectedTag]>,
    pub source_seq: Option<u64>,
    pub processing_duration_ms: Option<f64>,
    /// RMS per-corner reprojection residual of `rvec`/`tvec`, pixels. Present whenever a pose is; `Some(pose)` with `None` here means it could not be computed (a correspondence at Z = 0) and `ProjectionStage` refuses it as degenerate (`projection::MAX_REPROJ_ERROR_PX`).
    pub reprojection_error_px: Option<f64>,
    /// Tags with known layout whose four corners entered the `PnP` solve; at most `detected_tags.len()` (which also counts tags absent from the surface). `ProjectionStage` refuses too few (`projection::MIN_POSE_TAGS`).
    #[serde(default)]
    pub pose_tag_count: usize,
    /// Surface geometry projected into this frame's pixels ([`SurfaceOverlay`]); `None` without a pose.
    #[serde(default)]
    pub surface_overlay: Option<std::sync::Arc<SurfaceOverlay>>,
    /// Host-side stages this frame passed, as one chain of monotonic instants ([`FrameTiming`](crate::vision::FrameTiming)); `None` on synthetic frames and the six-argument `process_frame`. `#[serde(skip)]`: an `Instant` means nothing outside this process; the recorded form is `PoseRow`'s segment columns (as `device::GazeSample::host_ingress`).
    #[serde(skip)]
    pub timing: Option<super::FrameTiming>,
    /// Whether this registration was bridged via the tracking fallback rather than detected by the primary detector.
    #[serde(default)]
    pub tracked: bool,
    /// This frame's global image motion against the previous frame, raw pixels `(dx, dy)` from `image_motion::ImageMotionEstimator`; `None` on the first frame after a discontinuity. Measured on every frame, including those with no pose (phase correlation needs image structure, not a decodable tag): `projection` integrates it to carry a held anchor through a registration gap.
    #[serde(default)]
    pub image_motion: Option<(f64, f64)>,
    /// Whether this pose came from `vision::forward_blur` (fitted through a blurred model), not a solve over detected corners. It faces a different gate: no residual, a photometric score instead; ~8 mm on the surface vs sub-millimetre for a detection, far better than a held plane costing `|omega|*dt`. `poses.forward_blur` lets an analyst separate the populations.
    ///
    /// `projection` reads it as part of the acceptance rule: `update_spatial_truth` refuses a pose with no residual as degenerate, and this says the residual is absent, not failed. Without it the fallback is silently dead.
    #[serde(default)]
    pub forward_blurred: bool,
}
