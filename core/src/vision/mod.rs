//! What: surface registration: a scene frame in, the surface's pose in it out.
//! In: a `GrayFrame` and the surface's tag layout.
//! Out: a `SceneRegistration` per frame: pose, residual, tags, overlay.
//! Records: nothing directly; the live flow writes the pose row.
//!
//! `registration` is the per-frame stage, the only thing called from outside (`decode::stage::DecodeStage`, detached latest-wins worker). [`apriltag`] and [`pnp`] are its machinery, `pub` for the benches and the `surface_truth` harness. The camera model is [`crate::camera`]. [`pnp`] stays independent of [`apriltag`]: `solve_pnp_planar` takes object/image point pairs, so a checkerboard or screen-corner detector would feed it unchanged.

pub mod apriltag;
mod calibration_mismatch;
mod corner_tracker;
pub mod forward_blur;
mod detection_config;
mod fallback_config;
mod frame_timing;
mod hypothesis;
pub(crate) mod image_motion;
mod kinematic_prior;
mod overlay;
pub mod pnp;
mod registration_setup;
pub mod registration_stage;
mod rolling_shutter;
mod scene_registration;
mod search_region;
mod subset_elimination;
mod surface_track;
mod tracking_config;

/// The stage, re-exported so callers write `vision::RegistrationStage`.
pub use apriltag::AprilTagFamily;
pub use calibration_mismatch::CalibrationMismatch;
pub use forward_blur::{ForwardBlur, ForwardBlurConfig, ForwardBlurStats};
pub use fallback_config::FallbackConfig;
pub use detection_config::{
    DetectionConfig, DEFAULT_MAX_POSE_AGE_MS, MAX_MAX_POSE_AGE_MS, MAX_MOTION_BUDGET_DEG,
    MIN_MAX_POSE_AGE_MS,
};
pub use frame_timing::FrameTiming;
pub use image_motion::{ImageMotion, ImageMotionEstimator};
pub use kinematic_prior::{rodrigues_to_matrix, KinematicPrior, KinematicSample};
pub use overlay::{ExpectedTagQuad, SurfaceOverlay};
pub use pnp::{
    PlanarPose, PlanarPose3DoF, solve_pnp_planar, solve_pnp_planar_3dof, solve_pnp_planar_4dof,
    solve_pnp_planar_fit,
};
pub use registration_setup::RegistrationSetup;
pub use registration_stage::{RegistrationStage, TrackingConfig, TrackingMethod};
pub use rolling_shutter::RollingShutter;
pub use scene_registration::{DetectedTag, SceneRegistration};
pub use search_region::{SearchRegion, SearchRegionAnchor, SearchRegionConfig};
