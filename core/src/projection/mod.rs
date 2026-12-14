//! What: gaze ray × registered plane, against the accepted pose nearest each
//! sample's device time.
//! In: `GazeSample`s (undistorted pixels) and `SceneRegistration`s.
//! Out: `Projection`s in surface mm and normalised units; refusals counted by reason.
//! Records: nothing itself; `live` writes the rows.
//!
//! No sensor fusion, no IMU.
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;
use crate::clock::DeviceTime;

use nalgebra::{Matrix3, Vector3};
use serde::Serialize;

use crate::device::{DeviceBlueprint, GazeSample};
use crate::vision::{RegistrationSetup, SceneRegistration};
use crate::camera::Pose;
use crate::surface::{Surface, SurfaceSize};

mod config;
mod gaze_projection;
mod pose_update;
#[expect(clippy::module_inception, reason = "the file is named for the `Projection` type it holds: one file per object")]
mod projection;
mod stage;
mod motion_carry;
mod pose_ring;
mod scene_lag;
mod target_lag;
mod surface_pose;
mod surface_rank;
#[cfg(any(test, feature = "test-hooks"))]
pub mod fixture;
#[cfg(test)]
mod tests;

use config::*;
use motion_carry::*;
use pose_ring::*;
pub use config::{
    bracket_admitted, reproj_ceiling_px, ProjectionConfig, MAX_BRACKET_SPAN_SECONDS,
    MAX_POSE_AGE_SECONDS, MAX_POSE_LEAD_SECONDS,
    MAX_REPROJ_ERROR_PX, MAX_REPROJ_ERROR_PX_OVERDETERMINED, MIN_POSE_TAGS,
    OVERDETERMINED_POSE_TAGS,
};
pub use gaze_projection::{eye_angles_deg, GazeProjection};
pub use pose_update::{PoseUpdate, ProjectionError};
pub use projection::{Projection, Refusal};
pub use scene_lag::{LagGaze, LagWindow, SceneLag, SceneLagConfig, SceneLagEstimate};
pub use target_lag::{TargetLag, TargetLagConfig, TargetLagEstimate};
pub use stage::ProjectionStage;
pub use surface_pose::SurfacePose;
pub use surface_rank::SurfaceRank;
