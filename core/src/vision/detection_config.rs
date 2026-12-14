//! `DetectionConfig`: per-frame detector settings and the pose-age gate the profile carries.

use serde::{Deserialize, Serialize};

/// Default for [`DetectionConfig::max_pose_age_ms`]; mirrors `projection::MAX_POSE_AGE_SECONDS` (50 ms = 1.5x the 30 Hz frame interval). `u32` ms: no float round-trip on the wire.
pub const DEFAULT_MAX_POSE_AGE_MS: u32 = 50;
/// Bounds for [`DetectionConfig::max_pose_age_ms`]: 5 ms is one 200 Hz gaze interval (tighter and every sample is stale); 500 ms accepts a pose ~15 missed frames old, where the plane is not credible.
pub const MIN_MAX_POSE_AGE_MS: u32 = 5;
pub const MAX_MAX_POSE_AGE_MS: u32 = 500;

/// Default for [`DetectionConfig::motion_budget_deg`]: head rotation path length, measured from the video, allowed before a gaze sample stops being projected against the last accepted pose. This is the gate `max_pose_age_ms` is a proxy for (an age assumes the worst rotation rate: it drops a 400 ms-old pose of a still head and admits a 90 ms-old one through a fast turn); `projection::MotionCarry` carries the plane through the measured rotation, so the budget bounds what is left.
///
/// Measured on the session recorded to provoke the failure (baseline 100 ms age gate, no carry), no-projection yeet / calm: off 46.5 % / 11.9 %, 10 deg 32.8 % / 5.7 %, 20 deg 18.1 % / 0.7 %, 30 deg 7.5 % / 0.0 %. 10 deg improves every column (err p50 21.5 to 20.6 mm, off-surface 37.7 to 33.2 %), so the extra samples are real, not stale ones shipped to flatter delivery. 20 deg is the default because the gap is the complaint: it more than halves missing samples again, gives near-continuous delivery in the calm window and fewer off-surface samples than baseline, for 2.4 mm median error. The cost is the jump tail, monotone in the budget (p99 40.96, 39.89, 44.62, 46.53), hence a profile knob: a study that values each sample over continuity should lower it.
///
/// 0 switches the carry off, leaving `max_pose_age_ms` as the only rule.
pub const DEFAULT_MOTION_BUDGET_DEG: f64 = 20.0;
/// Upper bound: past it the carried plane is mostly integration and registration has failed. Enforced by `StudyProfile::validate` (0 is the lower bound).
pub const MAX_MOTION_BUDGET_DEG: f64 = 45.0;

fn default_max_pose_age_ms() -> u32 {
    DEFAULT_MAX_POSE_AGE_MS
}

fn default_motion_budget_deg() -> f64 {
    DEFAULT_MOTION_BUDGET_DEG
}

/// Surface-registration parameters carried by the study profile: per-frame detector behaviour and how old a registered pose may be when a gaze sample is projected against it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct DetectionConfig {
    pub quad_decimate: f64,
    pub decode_sharpening: f64,
    pub nthreads: u32,
    /// Pose-age gate for `projection::ProjectionStage::project_gaze`: a gaze sample whose device timestamp is more than this many ms after its pose is refused (`Refusal::Stale`, recorded as `c2_registration_failed`; `dropped_by_freshness` is the lead side only). Part of the study's scientific contract: it decides what counts as data loss and bounds the held pose's error (`|w|*dt`). A profile without it loads the default; bounds [`MIN_MAX_POSE_AGE_MS`]..=[`MAX_MAX_POSE_AGE_MS`], enforced by `StudyProfile::validate`.
    #[serde(default = "default_max_pose_age_ms")]
    pub max_pose_age_ms: u32,
    /// Rotation path length (degrees) a gaze sample may be projected across after its anchor pose (see `DEFAULT_MOTION_BUDGET_DEG`, `projection::MotionCarry`); `0.0` switches the carry off. Part of the scientific contract like `max_pose_age_ms`.
    #[serde(default = "default_motion_budget_deg")]
    pub motion_budget_deg: f64,
}

impl Default for DetectionConfig {
    fn default() -> Self {
        Self {
            // Measured (Apple M5, 1600x1200, 4 tags + noise, `benches/detection.rs`; corner noise from `tiers/noise_model.rs`): decimate 1/2/3/4 cost 11.9 / 2.95 / 1.43 / 0.90 ms, sigma_c 0.298 / 0.327 / 0.333 / 0.335 px, corners found 121928 / 112928 / 76184 / 53432. Above 2 the corners found stay about as accurate but a third to half stop being found (decimation erases small tags), and yield feeds `pose_tag_count` and the residual gate.
            //
            // 2.0 is the last value with full yield. A study with large markers should raise it per profile. Changing it means re-deriving MAX_REPROJ_ERROR_PX and MIN_POSE_TAGS with `tiers/degeneracy.rs` (calibrated at 2.0).
            quad_decimate: 2.0,
            decode_sharpening: 0.25,
            // Threads change wall time only: on 456 frames of a Neon session, tags, corners, rvec and tvec were bit-identical at 1, 2, 4, 8 threads. Cost per frame with >=3 tags (Apple M5): 7.4 / 4.8 / 3.3 / 2.9 ms at 1 / 2 / 4 / 8; four is where the curve flattens, total CPU is constant. Not measured on the Windows study laptop.
            nthreads: 4,
            max_pose_age_ms: DEFAULT_MAX_POSE_AGE_MS,
            motion_budget_deg: DEFAULT_MOTION_BUDGET_DEG,
        }
    }
}
