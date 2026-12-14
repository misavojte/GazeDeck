//! `CaptureTail`: what a validation capture gained since a cursor, for scoring the nodding step.

use crate::recording::{GazeRow, PoseRow};
use crate::surface::ValidationTargetMm;

/// Rows an armed capture took since the cursors; only new rows are cloned (the capture lock is
/// taken per gaze sample).
#[derive(Debug, Clone)]
pub struct CaptureTail {
    /// Nodding-step gaze rows from `max(gaze_from, nod_start)`; none before the mark.
    pub gazes: Vec<GazeRow>,
    /// Pose rows from `pose_from`, points step included (a sample near the mark may anchor across
    /// it).
    pub poses: Vec<PoseRow>,
    pub gaze_next: usize,
    pub pose_next: usize,
    pub nod_start: Option<usize>,
    pub camera_matrix: Option<[f64; 9]>,
    pub surface_mm: Option<(f64, f64)>,
    pub targets_mm: Vec<ValidationTargetMm>,
}
