//! `DeviceLiveState` / `PoseReject`: what the client is told at 30 Hz about one device.

use super::*;

/// Why the newest frame did *not* become the anchor. `pose_valid: false` alone is not actionable: no tags wants the camera moved, a residual above the gate with tags in view means the profile geometry does not match the print (measured: 5-7 px residuals vs a 2 px gate). Carries the limit in force so the UI never mirrors a constant.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PoseReject {
    /// `PnP` produced no pose (no tags, or the solve failed).
    NoPose { tag_count: usize },
    /// Frame not newer than the current anchor.
    OutOfOrder,
    /// Residual above the gate, or non-computable (degenerate solve).
    HighResidual { reproj_err_px: Option<f64>, max_reproj_err_px: f64 },
    /// Fewer correspondences than the gate requires.
    UnderdeterminedFit { pose_tag_count: usize, min_pose_tags: usize },
}

/// Newest live telemetry of a device, read by the 30 Hz ticker.
#[derive(Debug, Clone, Serialize, Default, specta::Type)]
pub struct DeviceLiveState {
    /// Refcounted: the struct is cloned under `live_state`'s lock by the 30 Hz ticker while the 200 Hz gaze task takes the same lock per burst; a `Vec` put an allocation inside that critical section.
    pub detected_tags: Arc<[DetectedTag]>,
    pub gaze_px: Option<(f64, f64)>,
    /// Raw normalised gaze from the device (0-1 of the scene camera), for the camera
    /// overlay. Differs from the surface-normalised gaze when off the surface.
    pub gaze_raw_norm: Option<(f64, f64)>,
    /// The newest projected sample in mm and 0–1 of its surface ([`Self::gaze_surface`]).
    pub gaze_mm: Option<(f64, f64)>,
    pub gaze_norm: Option<(f64, f64)>,
    /// Surface the newest projected sample landed on; `None` while refused. One gaze dot.
    pub gaze_surface: Option<u8>,
    /// The vendor supplied a gaze estimate for the newest sample (`device::RawGaze::valid`). Not `pose_valid`.
    pub gaze_valid: bool,
    pub raw_gaze_reason: String,
    /// Size of the frame the newest detection ran on: pixel space of `detected_tags` and every `surface_overlay` point. `0` until the first frame.
    pub frame_width: u32,
    pub frame_height: u32,
    /// One entry per surface, in `SurfaceSet` order; rebuilt outside the lock and swapped in.
    pub surfaces: Arc<[SurfaceLiveState]>,
    pub gaze_throughput: u64,
    /// Frames that completed AprilTag/PnP in the last 1 s.
    pub detect_throughput: u64,
    /// Decoded frames skipped in the last 1 s (latest-wins mailbox). Sustained non-zero: detection cannot keep up.
    pub detect_skipped: u64,
    /// Gaze samples refused in the last 1 s because the anchor sat in the sample's future by more than [`crate::projection::MAX_POSE_LEAD_SECONDS`]. Causally impossible: sustained non-zero means the gaze and video RTP->Unix mappings disagree. Apart from `pose_lead_worst_ms`: a few small leads are delivery jitter.
    pub pose_lead_refusals: u64,
    /// Largest pose lead on any refusal this session, ms; `None` until one.
    pub pose_lead_worst_ms: Option<f64>,
    /// Whether the device is delivering data now, and why not ([`crate::telemetry::DeviceLink`]); `Connecting` until the first 1 s tick.
    pub link: crate::telemetry::DeviceLink,
}

/// One surface's registration on the newest frame, as the client draws it.
#[derive(Debug, Clone, Serialize, Default, specta::Type)]
pub struct SurfaceLiveState {
    pub distance_mm: f64,
    pub pose_valid: bool,
    /// Why the latest frame was refused as anchor; `None` when `pose_valid`. See [`PoseReject`].
    pub pose_reject: Option<PoseReject>,
    /// The pose was **fitted** by `vision::forward_blur`, not solved from detected corners: `reprojection_error_px` is `None`, error ~8 mm vs sub-mm for a detection, so the client draws it differently.
    pub pose_forward_blur: bool,
    /// The pose was bridged by 1-tag 3-DoF planar lock ([`crate::vision::TrackingMethod::PlanarLock`]): depth and normal locked to the prior frame, 3-frame run cap, drifts under head tilt.
    pub pose_tracked: bool,
    pub reprojection_error_px: Option<f64>,
    /// Surface geometry projected into that frame ([`crate::vision::SurfaceOverlay`]). May be `Some` while `pose_valid` is `false`: a refused pose's placement is the operator's diagnosis. Refcounted like `detected_tags`.
    pub surface_overlay: Option<Arc<crate::vision::SurfaceOverlay>>,
    /// The pose's rotation vector (surface in camera, Rodrigues); `None` without a pose.
    /// The validation nod counter reads head rotation from it (immune to translation).
    pub rvec: Option<[f64; 3]>,
}
