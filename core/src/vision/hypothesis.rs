//! The duplicate-id hypothesis search: one solve per candidate assignment when a layout tag was read twice in one frame (second print, reflection, Hamming-corrected false decode). One solve over both fits between the copies and the residual gate refuses a frame where one copy was good; one candidate per id, lowest residual wins, fairly (every combination has one quad per id). No stage state, scratch from the caller.

use crate::camera::pixel::UndistortedPx;
use crate::vision::pnp::{solve_pnp_planar_fit, PlanarPose};

/// Twice the unsigned shoelace area of the quad at `slot` (only ordering is used).
pub(super) fn quad_area2(corners: &[UndistortedPx], slot: u16) -> f32 {
    let base = usize::from(slot) * 4;
    let Some(q) = corners.get(base..base + 4) else {
        return 0.0;
    };
    let mut a = 0.0f32;
    for i in 0..4 {
        let (x0, y0) = q[i].as_f32();
        let (x1, y1) = q[(i + 1) % 4].as_f32();
        a += x0 * y1 - x1 * y0;
    }
    a.abs()
}

/// Solve one `PnP` per combination of candidates (one quad per distinct tag ID); returns the lowest sum of squared residuals (`ssr_px2` orders combinations as `mean_reproj_px` would, all having four points per group). Combinations run as an odometer with digit 0 the group's nearest candidate, so all-nearest is first and `<` keeps it on a tie. At most `MAX_POSE_HYPOTHESES` solves; scratch is the caller's, so nothing allocates after the first duplicate-bearing frame.
#[allow(clippy::too_many_arguments)]
pub(super) fn solve_best_hypothesis(
    surface_pts: &[(f32, f32)],
    image_pts: &[UndistortedPx],
    group_slots: &[u16],
    group_spans: &[(u16, u16)],
    camera_matrix: &nalgebra::Matrix3<f64>,
    odometer: &mut Vec<u16>,
    obj: &mut Vec<(f32, f32)>,
    img: &mut Vec<UndistortedPx>,
) -> Option<PlanarPose> {
    odometer.clear();
    odometer.resize(group_spans.len(), 0);
    let mut best: Option<PlanarPose> = None;

    loop {
        obj.clear();
        img.clear();
        for (group, &(start, _)) in group_spans.iter().enumerate() {
            let slot = usize::from(group_slots[usize::from(start) + usize::from(odometer[group])]);
            let base = slot * 4;
            obj.extend_from_slice(&surface_pts[base..base + 4]);
            img.extend_from_slice(&image_pts[base..base + 4]);
        }
        if let Some(fit) = solve_pnp_planar_fit(obj, img, camera_matrix) {
            let better = match best {
                None => true,
                Some(current) => fit.ssr_px2 < current.ssr_px2,
            };
            if better {
                best = Some(fit);
            }
        }

        // Advance the odometer; the last group is the least significant digit.
        let mut group = group_spans.len();
        loop {
            if group == 0 {
                return best;
            }
            group -= 1;
            odometer[group] += 1;
            if odometer[group] < group_spans[group].1 {
                break;
            }
            odometer[group] = 0;
        }
    }
}
