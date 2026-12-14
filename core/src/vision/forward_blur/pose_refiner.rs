//! `PoseRefiner`: Gauss-Newton on the 6-DoF pose against the blurred forward model (ESM-Blur, not a search).
//!
//! Why a gradient method: both alternatives fail. A rotation-only grid optimises a slice of pose space that does not contain the answer and returns poses worse than the seed; adding a free 2-D image offset raised the score (0.080 to 0.429) and made the pose worse (a pure image shift is not a camera motion, and for a target this small rotation about x/y and translation across the image are nearly the same picture). Here the only parameter is a left-composed twist in se(3), so every hypothesis is realisable and the near-degeneracy shows as a poorly conditioned Hessian, which Levenberg damping handles.
//!
//! The blur: Park, Lepetit and Woo (ISMAR 2009) model the image as the template averaged over the exposure's motion; with linear motion and a second-order warp expansion the Hessian term cancels, leaving ESM with one scalar changed: `J_blur = 1/2 (J_I + a J_T)`, `a = (t0 + t1) / (2 t1)` (1 infinitesimal exposure, 1/2 shutter always open). Blur widens the convergence basin.
//!
//! Guards: a step is accepted only if the objective improved (a Jacobian sign or scale error self-limits; the first version diverged to 26 degrees silently), and rotation and translation are bounded separately (radians and millimetres differ ~500x in image motion).

use std::collections::BTreeMap;

use crate::surface::Surface;

use super::config::ForwardBlurConfig;
use super::pyramid::Pyramid;
use super::template::{self, Grid, Template};

/// Largest rotation step (radians) and translation step (millimetres).
const MAX_ROT_STEP: f64 = 0.1;
const MAX_TRANS_STEP: f64 = 30.0;

/// The optimiser and its scratch, reused across frames so a warm refinement allocates nothing. No row buffer: each pixel goes straight into the normal equations (a per-pixel `Vec` would be ~1 MB written and read back per iteration per level).
pub(super) struct PoseRefiner {
    /// One slot per layout tag, in `Surface::tag_layouts` order: its rendered-and-blurred model and the frame patch under it. A pose is rendered once: each iteration scores a candidate with [`Self::score`] and, if accepted, builds the normal equations at the same pose from the slots. Rendering into the slots keeps that free.
    slots: Vec<Slot>,
    /// The `(pose, pyramid level)` `slots` holds. A refused step leaves them describing the candidate, so this is checked, not assumed.
    valid: Option<([f64; 3], [f64; 3], usize)>,
}

/// One tag's render and where it landed; `geom` is `None` when the tag did not render at the cached pose (off frame, or a lens-refused corner), and accumulation skips it.
struct Slot {
    tpl: Template,
    geom: Option<(usize, usize, f64, f64)>,
}

impl PoseRefiner {
    pub(super) fn new() -> Self {
        Self { slots: Vec::new(), valid: None }
    }

    /// Forget the rendered slots: a new frame's pixels invalidate them even at an identical pose.
    fn invalidate(&mut self) {
        self.valid = None;
    }

    /// Score a pose: mean NCC over every layout tag that projects into the frame, and how many did; `None` when fewer than three do (one pose must explain the constellation). `exclude` drops one tag id (`None` on every live call; for [`super::ForwardBlur::score_pose`], to score on evidence the pose was not fitted to). The count is this path's only honest "how over-determined": there are no detected corners, and the layout size would count off-frame tags.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn score(
        &mut self,
        rvec: &[f64; 3],
        tvec: &[f64; 3],
        surface: &Surface,
        grids: &BTreeMap<u32, Grid>,
        camera_matrix: &nalgebra::Matrix3<f64>,
        distortion: &[f64],
        model: &crate::camera::DistortionModel,
        gray: &[u8],
        lw: usize,
        lh: usize,
        full: (u32, u32),
        scale: f64,
        motion: (f64, f64, f64),
        shutter: &crate::vision::RollingShutter,
        level: usize,
        cfg: &ForwardBlurConfig,
        exclude: Option<u32>,
    ) -> Option<(f64, usize)> {
        let proj = Template::projector(rvec, tvec, camera_matrix, distortion, model, full);
        let (mut total, mut used) = (0.0f64, 0usize);
        // Slots are per tag, indexed by `tag_layouts` position (a `BTreeMap`: same iteration order here and in the accumulation below).
        if self.slots.len() < surface.tag_layouts.len() {
            self.slots.resize_with(surface.tag_layouts.len(), || Slot {
                tpl: Template::new(),
                geom: None,
            });
        }
        self.valid = None;
        for (slot, (&id, layout)) in self.slots.iter_mut().zip(&surface.tag_layouts) {
            slot.geom = None;
            if exclude == Some(id) {
                continue;
            }
            let Some(grid) = grids.get(&id) else { continue };
            let Some(corners) = Template::corners_of(&proj, layout, scale, shutter) else {
                continue;
            };
            let Some((bw, bh, bx0, by0)) = slot.tpl.render(grid, &corners, gray, lw, lh) else {
                continue;
            };
            slot.tpl.blur(bw, bh, motion.0, motion.1, motion.2 * scale);
            slot.geom = Some((bw, bh, bx0, by0));
            let c = template::ncc(&slot.tpl.model, &slot.tpl.image);
            if c.is_finite() {
                total += c;
                used += 1;
            }
        }
        self.valid = Some((*rvec, *tvec, level));
        (used >= cfg.min_score_tags.max(1)).then(|| (total / used as f64, used))
    }

    /// Refine `seed` against the frame; returns the pose and its score.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub(super) fn refine(
        &mut self,
        seed: ([f64; 3], [f64; 3]),
        surface: &Surface,
        grids: &BTreeMap<u32, Grid>,
        camera_matrix: &nalgebra::Matrix3<f64>,
        distortion: &[f64],
        model: &crate::camera::DistortionModel,
        pyr: &Pyramid,
        gray: &[u8],
        full_w: usize,
        full_h: usize,
        motion: (f64, f64, f64),
        shutter: &crate::vision::RollingShutter,
        cfg: &ForwardBlurConfig,
    ) -> Option<([f64; 3], [f64; 3], f64, usize)> {
        let (mut rv, mut tv) = seed;
        // The slots outlive the frame: a new frame's pixels invalidate them at any pose, and consecutive frames can be offered the same seed, so the key is dropped here.
        self.invalidate();
        let fx = camera_matrix[(0, 0)];
        let fy = camera_matrix[(1, 1)];
        let full = (full_w as u32, full_h as u32);
        // Best score at any level and the tag count of that evaluation, as a pair: the gated number and the recorded width must describe one evaluation.
        let (mut best, mut best_tags) = (f64::MIN, 0usize);

        for level in (0..pyr.len()).rev() {
            let (lg, lw, lh) = pyr.level(gray, level);
            let k = pyr.scale(level);
            let mut lambda = 1e-3f64;
            let (mut score, mut tags) = self.score(
                &rv, &tv, surface, grids, camera_matrix, distortion, model, lg, lw, lh, full, k,
                motion, shutter, level, cfg, None,
            )?;
            // Normal equations for the pose in hand, kept across iterations (`stale` says the pose moved): Levenberg re-solves the same `J'J` and `J'r` with more damping after a refused step, so recomputing would be a wasted accumulation pass over every tag window. Damping is applied to a copy so the kept values stay undamped.
            //
            // Upper triangle only: `J'J` is symmetric and `j[p]*j[q]` is the same f64 either way round, so 36 products a pixel become 21.
            let mut h6 = [[0.0f64; 6]; 6];
            let mut b6 = [0.0f64; 6];
            let mut n_rows = 0usize;
            let mut rot = [[0.0f64; 3]; 3];
            let mut stale = true;
            for _ in 0..cfg.max_iterations {
                if stale {
                    h6 = [[0.0f64; 6]; 6];
                    b6 = [0.0f64; 6];
                    n_rows = 0;
                    let proj =
                        Template::projector(&rv, &tv, camera_matrix, distortion, model, full);
                    rot = super::exp_so3(&rv);
                    // The slots hold this pose already (the level's opening score or the accepting score rendered it); a mismatch is not expected but rendering is the fallback.
                    if self.valid != Some((rv, tv, level)) {
                        let _ = self.score(
                            &rv, &tv, surface, grids, camera_matrix, distortion, model, lg, lw,
                            lh, full, k, motion, shutter, level, cfg, None,
                        );
                    }
                    for (slot, (_, layout)) in self.slots.iter().zip(&surface.tag_layouts) {
                        let Some(corners) = Template::corners_of(&proj, layout, k, shutter) else {
                            continue;
                        };
                        let Some((bw, bh, bx0, by0)) = slot.geom else { continue };
                        let Some((mn, ms)) = template::norm_stats(&slot.tpl.model) else {
                            continue;
                        };
                        let Some((imn, is)) = template::norm_stats(&slot.tpl.image) else {
                            continue;
                        };
                        let Some(hm) = template::homography(&corners) else { continue };
                        let Some(inv) = template::invert3(&hm) else { continue };
                        let tl = [f64::from(layout[0].x), f64::from(layout[0].y)];
                        let tr = [f64::from(layout[1].x), f64::from(layout[1].y)];
                        let bl = [f64::from(layout[3].x), f64::from(layout[3].y)];

                        for py in 1..bh.saturating_sub(1) {
                            // Inverse homography split into row-constant and `px`-dependent parts, as `Template::render` does: three multiply-adds and one reciprocal a pixel instead of six and two divides. Hottest loop in the refinement.
                            let yq = by0 + py as f64 + 0.5;
                            let (rx, ry, rw) = (
                                inv[0][1] * yq + inv[0][2],
                                inv[1][1] * yq + inv[1][2],
                                inv[2][1] * yq + inv[2][2],
                            );
                            for px in 1..bw.saturating_sub(1) {
                                let i = py * bw + px;
                                let xq = bx0 + px as f64 + 0.5;
                                let hw = rw + inv[2][0] * xq;
                                if hw.abs() < 1e-12 {
                                    continue;
                                }
                                let iw = 1.0 / hw;
                                let u = (rx + inv[0][0] * xq) * iw;
                                let v = (ry + inv[1][0] * xq) * iw;
                                if !(0.0..8.0).contains(&u) || !(0.0..8.0).contains(&v) {
                                    continue;
                                }
                                let m = &slot.tpl.model;
                                let im = &slot.tpl.image;
                                // Gradients of the blurred model and the image; ESM averages them, ESM-Blur weights the model's by `a`. Scaled by `k`: taken in pyramid pixels, the Jacobian below is full-res.
                                let gmx = f64::from(m[i + 1] - m[i - 1]) * 0.5 / ms;
                                let gmy = f64::from(m[i + bw] - m[i - bw]) * 0.5 / ms;
                                let gix = f64::from(im[i + 1] - im[i - 1]) * 0.5 / is;
                                let giy = f64::from(im[i + bw] - im[i - bw]) * 0.5 / is;
                                let gx = 0.5 * (cfg.exposure * gmx + gix) * k;
                                let gy = 0.5 * (cfg.exposure * gmy + giy) * k;

                                let (su, sv) = (u / 8.0, v / 8.0);
                                let xm = tl[0] + (tr[0] - tl[0]) * su + (bl[0] - tl[0]) * sv;
                                let ym = tl[1] + (tr[1] - tl[1]) * su + (bl[1] - tl[1]) * sv;
                                let pc = [
                                    rot[0][0] * xm + rot[0][1] * ym + tv[0],
                                    rot[1][0] * xm + rot[1][1] * ym + tv[1],
                                    rot[2][0] * xm + rot[2][1] * ym + tv[2],
                                ];
                                if pc[2] <= 1.0 {
                                    continue;
                                }
                                let iz = 1.0 / pc[2];
                                let dudp = [fx * iz, 0.0, -fx * pc[0] * iz * iz];
                                let dvdp = [0.0, fy * iz, -fy * pc[1] * iz * iz];
                                // d(p)/d(twist), left composition: [-[p]x | I].
                                let jw = [
                                    [0.0, pc[2], -pc[1]],
                                    [-pc[2], 0.0, pc[0]],
                                    [pc[1], -pc[0], 0.0],
                                ];
                                let mut j = [0.0f64; 6];
                                for c in 0..3 {
                                    let dpu: f64 = (0..3).map(|q| dudp[q] * jw[q][c]).sum();
                                    let dpv: f64 = (0..3).map(|q| dvdp[q] * jw[q][c]).sum();
                                    j[c] = gx * dpu + gy * dpv;
                                    j[3 + c] = gx * dudp[c] + gy * dvdp[c];
                                }
                                let r = (f64::from(m[i]) - mn) / ms - (f64::from(im[i]) - imn) / is;
                                // Sign matters (a wrong one diverges quietly and looks like the method failing): standard form is `r_std = I - T` with update `-(JtJ)^-1 Jt r_std`; here `r = model - image = -r_std`, so `b` accumulates plus J*r.
                                for p in 0..6 {
                                    b6[p] += j[p] * r;
                                    for q in p..6 {
                                        h6[p][q] += j[p] * j[q];
                                    }
                                }
                                n_rows += 1;
                            }
                        }
                    }
                    // Indexed: the mirror reads `h6[q][p]` while writing `h6[p][q]`, which no `iter_mut` form expresses.
                    #[allow(clippy::needless_range_loop)]
                    for p in 1..6 {
                        for q in 0..p {
                            h6[p][q] = h6[q][p];
                        }
                    }
                    stale = false;
                }
                if n_rows < 64 {
                    break;
                }
                // Damp a copy: `h6` stays undamped so a refused step re-solves at a larger lambda without another pass.
                let mut damped = h6;
                for (p, hr) in damped.iter_mut().enumerate() {
                    hr[p] *= 1.0 + lambda;
                }
                let Some(d) = solve6(&damped, &b6) else { break };
                let rot_step = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                let tr_step = (d[3] * d[3] + d[4] * d[4] + d[5] * d[5]).sqrt();
                if !rot_step.is_finite()
                    || !tr_step.is_finite()
                    || rot_step > MAX_ROT_STEP
                    || tr_step > MAX_TRANS_STEP
                {
                    lambda *= 4.0;
                    if lambda > 1e5 {
                        break;
                    }
                    continue;
                }
                let dr = super::exp_so3(&[d[0], d[1], d[2]]);
                let cand_r = super::log_so3(&super::mul3(&dr, &rot));
                let cand_t = [
                    dr[0][0] * tv[0] + dr[0][1] * tv[1] + dr[0][2] * tv[2] + d[3],
                    dr[1][0] * tv[0] + dr[1][1] * tv[1] + dr[1][2] * tv[2] + d[4],
                    dr[2][0] * tv[0] + dr[2][1] * tv[1] + dr[2][2] * tv[2] + d[5],
                ];
                let cand = self.score(
                    &cand_r, &cand_t, surface, grids, camera_matrix, distortion, model, lg, lw,
                    lh, full, k, motion, shutter, level, cfg, None,
                );
                match cand {
                    Some((v, n)) if v > score => {
                        let gain = v - score;
                        rv = cand_r;
                        tv = cand_t;
                        score = v;
                        tags = n;
                        if v > best {
                            best = v;
                            best_tags = n;
                        }
                        stale = true;
                        lambda = (lambda * 0.5).max(1e-6);
                        // Converged: the step is microscopic or the objective stopped moving. The second fires: `1e-5` rad (0.0006 degrees) is reached about never, so alone it would spend the budget in full (`ForwardBlurConfig::min_score_gain`).
                        if rot_step < 1e-5 || gain < cfg.min_score_gain {
                            break;
                        }
                    }
                    _ => {
                        lambda *= 4.0;
                        if lambda > 1e5 {
                            break;
                        }
                    }
                }
            }
            if score > best {
                best = score;
                best_tags = tags;
            }
        }
        (best > f64::MIN).then_some((rv, tv, best, best_tags))
    }
}

#[allow(clippy::needless_range_loop)]
fn solve6(a_in: &[[f64; 6]; 6], b_in: &[f64; 6]) -> Option<[f64; 6]> {
    let mut a = *a_in;
    let mut b = *b_in;
    for col in 0..6 {
        let mut piv = col;
        for r in col + 1..6 {
            if a[r][col].abs() > a[piv][col].abs() {
                piv = r;
            }
        }
        if a[piv][col].abs() < 1e-12 {
            return None;
        }
        a.swap(col, piv);
        b.swap(col, piv);
        for r in 0..6 {
            if r == col {
                continue;
            }
            let f = a[r][col] / a[col][col];
            for c in col..6 {
                a[r][c] -= f * a[col][c];
            }
            b[r] -= f * b[col];
        }
    }
    let mut x = [0.0f64; 6];
    for i in 0..6 {
        x[i] = b[i] / a[i][i];
    }
    Some(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Known system solves; singular one is refused.
    #[test]
    fn the_normal_equations_solve_and_refuse() {
        let mut a = [[0.0f64; 6]; 6];
        for (i, row) in a.iter_mut().enumerate() {
            row[i] = f64::from(i as u32 + 1);
        }
        let b = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let x = solve6(&a, &b).expect("diagonal is solvable");
        for (i, xi) in x.iter().enumerate() {
            assert!((xi - 1.0).abs() < 1e-12, "x[{i}] = {xi}");
        }
        assert!(solve6(&[[0.0; 6]; 6], &b).is_none());
    }
}
