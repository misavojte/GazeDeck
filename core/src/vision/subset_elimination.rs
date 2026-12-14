//! Greedy backward elimination over tracked tags: drop the one whose removal helps the fit most until the residual clears the gate. A tracked tag's corners are predicted, not decoded, so one can be wrong and drag the plane off every other correspondence; detected tags are never candidates, and the search stops once a subset clears `max_reproj_error_px`. Touches no stage state beyond the buffers it is handed.

use nalgebra::Matrix3;

use crate::camera::pixel::UndistortedPx;
use crate::vision::pnp::{solve_pnp_planar_fit, PlanarPose};

/// Most tracked tags considered for dropping (fixed-array scratch, no allocation); a layout with more keeps the first [`MAX_TRACKED`] in play.
const MAX_TRACKED: usize = 16;

/// Solve over the detected tags plus the best subset of the tracked ones; returns the fit and the number of distinct tags scored. `obj`/`img` are the stage's buffers, detected tags first (`detected_count`); `scratch_obj`/`scratch_img` are reused workspace. `max_solves` bounds the per-frame worst case, as `MAX_POSE_HYPOTHESES` does.
pub(super) fn solve_with_subset_elimination(
    obj: &[(f32, f32)],
    img: &[UndistortedPx],
    camera_matrix: &Matrix3<f64>,
    detected_count: usize,
    tracked_count: usize,
    min_pose_tags: usize,
    max_reproj_error_px: f64,
    max_solves: usize,
    scratch_obj: &mut Vec<(f32, f32)>,
    scratch_img: &mut Vec<UndistortedPx>,
) -> (Option<PlanarPose>, usize) {
    let mut active = [0usize; MAX_TRACKED];
    let mut num_active = tracked_count.min(MAX_TRACKED);
    for (i, slot) in active[..num_active].iter_mut().enumerate() {
        *slot = i;
    }
    let det_pts = detected_count * 4;

    // Scratch = detected correspondences plus `active[..n]` minus the one at `skip` (excluded by index, so allocation-free).
    let build = |scratch_obj: &mut Vec<(f32, f32)>,
                 scratch_img: &mut Vec<UndistortedPx>,
                 active: &[usize],
                 skip: Option<usize>| {
        scratch_obj.clear();
        scratch_img.clear();
        scratch_obj.extend_from_slice(&obj[..det_pts]);
        scratch_img.extend_from_slice(&img[..det_pts]);
        for (pos, &t) in active.iter().enumerate() {
            if skip == Some(pos) {
                continue;
            }
            let base = (detected_count + t) * 4;
            scratch_obj.extend_from_slice(&obj[base..base + 4]);
            scratch_img.extend_from_slice(&img[base..base + 4]);
        }
    };

    // 1. Everything in: the answer on any frame whose tracked tags are all good, for one solve.
    build(scratch_obj, scratch_img, &active[..num_active], None);
    let initial = solve_pnp_planar_fit(scratch_obj, scratch_img, camera_matrix);
    if let Some(fit) = initial {
        if fit.mean_reproj_px <= max_reproj_error_px {
            return (Some(fit), detected_count + num_active);
        }
    }

    let mut best_fit = initial;
    let mut best_tags = detected_count + num_active;
    let mut solves = 1usize;

    // 2. Drop one tracked tag at a time, always the one leaving the lowest sum of squared residuals.
    while solves < max_solves && num_active > 0 && (detected_count + num_active - 1) >= min_pose_tags
    {
        let mut step_fit: Option<PlanarPose> = None;
        let mut step_drop: Option<usize> = None;

        for drop in 0..num_active {
            if solves >= max_solves {
                break;
            }
            build(scratch_obj, scratch_img, &active[..num_active], Some(drop));
            solves += 1;
            if let Some(fit) = solve_pnp_planar_fit(scratch_obj, scratch_img, camera_matrix) {
                if step_fit.is_none_or(|curr| fit.ssr_px2 < curr.ssr_px2) {
                    step_fit = Some(fit);
                    step_drop = Some(drop);
                }
            }
        }

        let (Some(fit), Some(drop)) = (step_fit, step_drop) else {
            break;
        };
        active[drop] = active[num_active - 1];
        num_active -= 1;

        if fit.mean_reproj_px <= max_reproj_error_px {
            return (Some(fit), detected_count + num_active);
        }
        if best_fit.is_none_or(|curr| fit.mean_reproj_px < curr.mean_reproj_px) {
            best_fit = Some(fit);
            best_tags = detected_count + num_active;
        }
    }

    (best_fit, best_tags)
}
