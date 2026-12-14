//! What: live GlassesValidator-style spatial validation: a captured episode scored against its targets.
//! In: `CapturedEpisode` (gaze + pose rows).
//! Out: `DeviceScore`, one `TargetScore` per matched target (points step), the lag from the nodding step (`NodBoundary`).
//! Records: `validation/{episode_id}.json` (`ValidationArtefact`: its one writer and its readers).
//!
//! Thresholds are visual angles under each sample's pose.

use serde::{Deserialize, Serialize};
use crate::clock::DeviceTime;

use crate::recording::{CapturedEpisode, GazeRow, PoseRow};
use crate::surface::ValidationTargetMm;
use crate::camera::pose::rvec_to_rotation_matrix;

pub mod hungarian;
pub mod gaze_rate;
pub mod i2mc;
pub mod matching;
pub mod nod_sim;

mod artefact;
mod score;
mod lag_score;
mod samples;
mod fixation;
mod engine;
mod time_grid;
pub use time_grid::same_segment;
mod nod_boundary;
mod episode_verdict;
#[cfg(test)]
mod tests;

use samples::*;
use nod_boundary::device_span;
pub use samples::capture_to_samples;
pub(crate) use samples::min_inter_target_distance_mm;
pub use score::nan_median;
pub use artefact::{ArtefactReadError, ArtefactScan, UnreadableArtefact, ValidationArtefact};
pub use score::{accuracy_median, DeviceScore, TargetScore};
pub use lag_score::{lag_pose_accepted, score_lag, LagScore, LagStatus, FAIR_CI_MS, GOOD_CI_MS};
pub use samples::{GazeSampleMm};
pub use fixation::{Fixation};
pub use engine::{compute_episode_metrics, held_target, score_nod, ValidationConfig, ValidationEngine};
pub use matching::match_radius_mm;
pub use nod_boundary::{split_at_nod, NodBoundary, INFERRED_S_PER_TARGET};
pub use episode_verdict::{EpisodeVerdict, MIN_POINTS_S_PER_TARGET};
