//! `CornerTracker`: re-locates tags the detector lost by searching for their edges where the last pose says they are.
//!
//! The dominant recoverable failure is a frame that decoded one tag where two were needed: 69.6 % of addressable failures vs 25.8 % that found nothing. Identity carries over, so tags need only re-locating, easier than decoding a 6x6 payload through blur (a blurred step edge keeps its gradient extremum).
//!
//! Not prediction: the previous pose is only a search prior. Every returned corner is a gradient position measured in this frame and solved by the same `PnP` as detector corners (extrapolating a pose from motion is rejected). Edge search rather than optical flow: it needs the previous pose (six numbers), not the previous frame's pixels (in a pooled buffer owned by `decode`), and the outline degrades gracefully under blur where payload texture does not.
//!
//! Search: per missing layout tag the four corners are projected through the previous pose and each edge sampled at [`SAMPLES_PER_EDGE`] points. At each sample the image is walked along the outward normal from outside in and the strongest light-to-dark transition taken, refined to subpixel by a parabola through the gradient (outside-in keeps it on the outer boundary). Points are fitted per edge by total least squares with one outlier pass; corners are intersections of consecutive lines.
//!
//! Refusals: a tag is dropped, not guessed, when predicted corners fall outside the frame, an edge cannot seat [`MIN_INLIERS_PER_EDGE`] samples, consecutive edges are nearly parallel, or a refined corner lands beyond the search radius from its prediction. A wrong corner is a wrong pose the residual gate may miss (residuals over corners seeded from the previous pose are partly self-fulfilling).

use nalgebra::{Matrix3, Point2, Vector3};

use crate::camera::pixel::{RawPx, UndistortedPx};
use crate::camera::project::SurfaceProjector;
use crate::camera::DistortionModel;
use crate::surface::TagLayouts;

/// Points sampled per edge: over-determined 4x after the inlier cut.
const SAMPLES_PER_EDGE: usize = 16;

/// Samples that must survive the outlier cut for an edge's line to be used.
const MIN_INLIERS_PER_EDGE: usize = 6;

/// Fraction of each edge skipped at both ends (near a corner the window sees the adjacent edge).
const EDGE_MARGIN: f64 = 0.18;

/// Minimum gray step across the transition, else noise. Low on purpose: blur flattens the gradient without moving its extremum.
const MIN_EDGE_CONTRAST: f64 = 6.0;

/// Search radius along the normal, fraction of predicted edge length, clamped to [`MIN_SEARCH_PX`]..=[`MAX_SEARCH_PX`] (a radius fit for 100 px searches across a 20 px tag). The prior is at least one frame stale and a 30 Hz frame at the corpus p95 head rate (100 deg/s) moves a tag ~52 px; a narrower window refused 78 % of candidates at the line fit.
const SEARCH_FRACTION: f64 = 0.60;
const MIN_SEARCH_PX: f64 = 6.0;
const MAX_SEARCH_PX: f64 = 48.0;

/// A transition must reach this share of the strongest in the window to count as the border (the outermost competitive one beats a crisper interior edge).
const OUTERMOST_ACCEPT_FRACTION: f64 = 0.6;

/// How far outside the image a predicted corner may sit before the tag is refused as out of view.
const OFF_FRAME_MARGIN_PX: f64 = 24.0;

const LINE_INLIER_PX: f64 = 1.5;

pub(crate) struct TrackedTag {
    pub(crate) id: u32,
    /// `[TL, TR, BR, BL]`, raw (lens-distorted) pixels, the space of [`crate::vision::DetectedTag::corners`].
    pub(crate) corners: [RawPx; 4],
}

/// Edge-normal corner tracker with reusable scratch; holds no image and no pose (both passed per call).
pub(crate) struct CornerTracker {
    points: Vec<[f64; 2]>,
    lines: [([f64; 2], [f64; 2]); 4],
    /// Why tags were refused, cumulative; diagnosis only.
    pub(crate) stats: TrackStats,
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct TrackStats {
    pub(crate) candidates: u64,
    pub(crate) off_frame: u64,
    pub(crate) too_small: u64,
    pub(crate) edge_fit_failed: u64,
    pub(crate) intersect_failed: u64,
    pub(crate) corner_moved_too_far: u64,
    pub(crate) located: u64,
    /// Candidates on a frame with a detected tag to re-seat the prior, and how many were relocated. The unanchored rest are frames where the detector read nothing, so the prior is as stale as the outage is long.
    pub(crate) anchored_candidates: u64,
    pub(crate) anchored_located: u64,
}

impl CornerTracker {
    pub(crate) fn new() -> Self {
        Self {
            points: Vec::with_capacity(SAMPLES_PER_EDGE),
            lines: [([0.0; 2], [0.0; 2]); 4],
            stats: TrackStats::default(),
        }
    }

    /// Re-locate every layout tag whose id is not in `found`, appending each success to `out`; returns how many. `rvec`/`tvec` are the previous accepted pose, camera-from-surface.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn track(
        &mut self,
        gray: &[u8],
        width: u32,
        height: u32,
        rvec: &[f64; 3],
        tvec: &[f64; 3],
        layouts: &TagLayouts,
        camera_matrix: &Matrix3<f64>,
        distortion: &[f64],
        model: &DistortionModel,
        found: &[u32],
        anchors: &[(u32, [RawPx; 4])],
        out: &mut Vec<TrackedTag>,
    ) -> usize {
        if gray.len() < (width as usize) * (height as usize) {
            return 0;
        }
        let mut same_frame_proj: Option<SurfaceProjector<'_>> = None;
        let mut same_frame_anchors = 0usize;
        if !anchors.is_empty() {
            let mut anchor_obj = [(0.0f32, 0.0f32); 16];
            let mut anchor_undist = [UndistortedPx::default(); 16];
            let mut n_pts = 0;
            for &(id, observed) in anchors {
                if n_pts + 4 > 16 {
                    break;
                }
                if let Some(layout) = layouts.get(&id) {
                    if layout.len() == 4 {
                        for (k, pt) in layout.iter().enumerate() {
                            anchor_obj[n_pts + k] = (pt.x, pt.y);
                            anchor_undist[n_pts + k] = crate::camera::lens::undistort_point(
                                observed[k], camera_matrix, distortion, model,
                            );
                        }
                        n_pts += 4;
                    }
                }
            }
            if n_pts >= 4 {
                if let Some(fit) = crate::vision::pnp::solve_pnp_planar_fit(
                    &anchor_obj[..n_pts],
                    &anchor_undist[..n_pts],
                    camera_matrix,
                ) {
                    let r_prev = Vector3::new(rvec[0], rvec[1], rvec[2]);
                    if (fit.rvec - r_prev).norm() < std::f64::consts::FRAC_PI_2 {
                        let r_arr = [fit.rvec[0], fit.rvec[1], fit.rvec[2]];
                        let t_arr = [fit.tvec[0], fit.tvec[1], fit.tvec[2]];
                        same_frame_proj = Some(SurfaceProjector::new(
                            &r_arr,
                            &t_arr,
                            camera_matrix,
                            distortion,
                            model,
                            (width, height),
                        ));
                        same_frame_anchors = anchors.len();
                    }
                }
            }
        }

        let fallback_proj = SurfaceProjector::new(
            rvec,
            tvec,
            camera_matrix,
            distortion,
            model,
            (width, height),
        );

        // Velocity-adaptive: compare the observed anchor tag against where the previous pose says it should be.
        let mut motion_px = 0.0f64;
        if let Some(&(id, observed)) = anchors.first() {
            if let Some(layout) = layouts.get(&id) {
                if layout.len() == 4 {
                    let mut sum_disp = 0.0f64;
                    let mut valid_disp = 0usize;
                    for (k, pt) in layout.iter().enumerate() {
                        if let Some(pred_px) = fallback_proj.project_px(f64::from(pt.x), f64::from(pt.y)) {
                            sum_disp += (observed[k].x - f64::from(pred_px[0]))
                                .hypot(observed[k].y - f64::from(pred_px[1]));
                            valid_disp += 1;
                        }
                    }
                    if valid_disp > 0 {
                        motion_px = sum_disp / valid_disp as f64;
                    }
                }
            }
        }

        let is_same_frame = same_frame_proj.is_some();
        let proj = match same_frame_proj.as_ref() {
            Some(p) => p,
            None => &fallback_proj,
        };

        let mut n = 0;
        for (&id, layout) in layouts {
            if layout.len() != 4 || found.contains(&id) {
                continue;
            }
            self.stats.candidates += 1;
            if same_frame_anchors > 0 {
                self.stats.anchored_candidates += 1;
            }
            if let Some(corners) = self.track_one(gray, width, height, proj, layout, is_same_frame, motion_px) {
                self.stats.located += 1;
                if same_frame_anchors > 0 {
                    self.stats.anchored_located += 1;
                }
                out.push(TrackedTag { id, corners });
                n += 1;
            }
        }
        n
    }

    /// One tag, or `None` if any stage refused it.
    fn track_one(
        &mut self,
        gray: &[u8],
        width: u32,
        height: u32,
        proj: &SurfaceProjector<'_>,
        layout: &[Point2<f32>],
        is_same_frame: bool,
        motion_px: f64,
    ) -> Option<[RawPx; 4]> {
        // 1. Predict the four corners; all must land with room for the search window.
        let mut pred = [[0.0_f64; 2]; 4];
        for (i, p) in layout.iter().enumerate() {
            let Some(px) = proj.project_px(f64::from(p.x), f64::from(p.y)) else {
                self.stats.off_frame += 1;
                return None;
            };
            let (x, y) = (f64::from(px[0]), f64::from(px[1]));
            if !(x.is_finite() && y.is_finite()) {
                self.stats.off_frame += 1;
                return None;
            }
            if x < -OFF_FRAME_MARGIN_PX
                || y < -OFF_FRAME_MARGIN_PX
                || x > f64::from(width) + OFF_FRAME_MARGIN_PX
                || y > f64::from(height) + OFF_FRAME_MARGIN_PX
            {
                self.stats.off_frame += 1;
                return None;
            }
            pred[i] = [x, y];
        }

        let cen = [
            pred.iter().map(|p| p[0]).sum::<f64>() / 4.0,
            pred.iter().map(|p| p[1]).sum::<f64>() / 4.0,
        ];

        // 2. One line per edge.
        for e in 0..4 {
            let a = pred[e];
            let b = pred[(e + 1) % 4];
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len = dx.hypot(dy);
            if len < 4.0 {
                self.stats.too_small += 1;
                return None; // tag too small in frame to seat a line fit
            }
            let dir = [dx / len, dy / len];
            let mut nrm = [dir[1], -dir[0]];
            let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
            if nrm[0] * (mid[0] - cen[0]) + nrm[1] * (mid[1] - cen[1]) < 0.0 {
                nrm = [-nrm[0], -nrm[1]];
            }
            let radius = if is_same_frame {
                (len * 0.25 + motion_px * 0.4).clamp(MIN_SEARCH_PX, 36.0)
            } else {
                let motion_radius = if motion_px > 0.0 {
                    motion_px * 1.3 + len * 0.15
                } else {
                    len * SEARCH_FRACTION
                };
                motion_radius.clamp(MIN_SEARCH_PX, MAX_SEARCH_PX)
            };

            self.points.clear();
            for s in 0..SAMPLES_PER_EDGE {
                let t = EDGE_MARGIN
                    + (1.0 - 2.0 * EDGE_MARGIN) * (s as f64) / ((SAMPLES_PER_EDGE - 1) as f64);
                let p = [a[0] + dx * t, a[1] + dy * t];
                if let Some(off) = locate_edge(gray, width, height, p, nrm, radius) {
                    self.points.push([p[0] + nrm[0] * off, p[1] + nrm[1] * off]);
                }
            }
            let Some(line) = fit_line(&mut self.points, a, dir) else {
                self.stats.edge_fit_failed += 1;
                return None;
            };
            self.lines[e] = line;
        }

        // 3. Corner `i` is where edge `i-1` meets edge `i`.
        let mut out = [RawPx { x: 0.0, y: 0.0 }; 4];
        for i in 0..4 {
            let (c1, d1) = self.lines[(i + 3) % 4];
            let (c2, d2) = self.lines[i];
            let Some(p) = intersect(c1, d1, c2, d2) else {
                self.stats.intersect_failed += 1;
                return None;
            };
            // A corner moved further than the search could see is two lines meeting somewhere wrong.
            let a = pred[i];
            let edge_len = {
                let b = pred[(i + 1) % 4];
                (b[0] - a[0]).hypot(b[1] - a[1])
            };
            let radius = if is_same_frame {
                (edge_len * 0.25 + motion_px * 0.4).clamp(MIN_SEARCH_PX, 36.0)
            } else {
                let motion_radius = if motion_px > 0.0 {
                    motion_px * 1.3 + edge_len * 0.15
                } else {
                    edge_len * SEARCH_FRACTION
                };
                motion_radius.clamp(MIN_SEARCH_PX, MAX_SEARCH_PX)
            };
            if (p[0] - a[0]).hypot(p[1] - a[1]) > radius * 1.5 || !(p[0].is_finite() && p[1].is_finite()) {
                self.stats.corner_moved_too_far += 1;
                return None;
            }
            out[i] = RawPx { x: p[0], y: p[1] };
        }
        Some(out)
    }
}

/// Bilinear gray sample; out of bounds is `None` (clamping invents an edge at the frame border).
#[inline]
fn sample(gray: &[u8], width: u32, height: u32, x: f64, y: f64) -> Option<f64> {
    if !(x >= 0.0 && y >= 0.0) {
        return None;
    }
    let (w, h) = (width as usize, height as usize);
    let (x0, y0) = (x.floor(), y.floor());
    let (ix, iy) = (x0 as usize, y0 as usize);
    if ix + 1 >= w || iy + 1 >= h {
        return None;
    }
    let (fx, fy) = (x - x0, y - y0);
    let i = iy * w + ix;
    let p00 = f64::from(gray[i]);
    let p10 = f64::from(gray[i + 1]);
    let p01 = f64::from(gray[i + w]);
    let p11 = f64::from(gray[i + w + 1]);
    Some(p00 * (1.0 - fx) * (1.0 - fy) + p10 * fx * (1.0 - fy) + p01 * (1.0 - fx) * fy + p11 * fx * fy)
}

/// Offset along `nrm` from `p` of the strongest light-to-dark transition, scanning from `+radius` (outside) inward; the signed gradient keeps it on the outer border.
fn locate_edge(
    gray: &[u8],
    width: u32,
    height: u32,
    p: [f64; 2],
    nrm: [f64; 2],
    radius: f64,
) -> Option<f64> {
    let steps = (radius * 2.0).round() as usize + 1;
    if steps < 3 {
        return None;
    }
    let mut vals = [0.0_f64; (MAX_SEARCH_PX as usize) * 2 + 3];
    let n = steps.min(vals.len());
    // A sample leaving the frame ends the window, not the search: a tag at the frame edge keeps three usable sides.
    let mut valid = 0usize;
    for (k, v) in vals.iter_mut().enumerate().take(n) {
        let s = radius - k as f64;
        match sample(gray, width, height, p[0] + nrm[0] * s, p[1] + nrm[1] * s) {
            Some(x) => {
                *v = x;
                valid = k + 1;
            }
            None => break,
        }
    }
    let n = valid;
    if n < 3 {
        return None;
    }

    // 1D smoothing against sensor noise without shifting the symmetric blur midpoint.
    let mut s_vals = [0.0_f64; (MAX_SEARCH_PX as usize) * 2 + 3];
    s_vals[0] = vals[0];
    for k in 1..n - 1 {
        s_vals[k] = 0.25 * vals[k - 1] + 0.5 * vals[k] + 0.25 * vals[k + 1];
    }
    s_vals[n - 1] = vals[n - 1];

    // grad[k]: light-to-dark step between sample k and k+1 going inward.
    let mut grad = [0.0_f64; (MAX_SEARCH_PX as usize) * 2 + 3];
    let mut max_g = f64::MIN;
    for k in 0..n - 1 {
        let g = s_vals[k] - s_vals[k + 1];
        grad[k] = g;
        max_g = max_g.max(g);
    }
    if max_g < MIN_EDGE_CONTRAST {
        return None;
    }

    // Outermost transition competitive with the strongest: border beats a crisper payload edge.
    let floor = (max_g * OUTERMOST_ACCEPT_FRACTION).max(MIN_EDGE_CONTRAST);
    let mut in_transition = false;
    let mut sum_kg = 0.0;
    let mut sum_g = 0.0;
    let mut best_g = 0.0;

    for (k, &g) in grad[..n - 1].iter().enumerate() {
        if !in_transition {
            if g >= floor {
                in_transition = true;
                sum_kg += k as f64 * g;
                sum_g += g;
                best_g = g;
            }
        } else {
            if g >= floor * 0.5 && g > 0.0 {
                sum_kg += k as f64 * g;
                sum_g += g;
                best_g = best_g.max(g);
            } else {
                break;
            }
        }
    }

    if sum_g < 1e-6 || best_g < MIN_EDGE_CONTRAST {
        return None;
    }

    let k_centroid = sum_kg / sum_g;
    Some(radius - (k_centroid + 0.5))
}

/// Total-least-squares line through the points after a robust outlier cut; `(centroid, unit direction)`, `None` when too few survive.
fn fit_line(
    points: &mut Vec<[f64; 2]>,
    seed_pt: [f64; 2],
    seed_dir: [f64; 2],
) -> Option<([f64; 2], [f64; 2])> {
    if points.len() < MIN_INLIERS_PER_EDGE {
        return None;
    }
    // The cut uses offsets from the predicted edge about their median, not an LS fit: one gross outlier tilts an LS line until the band rejects the good points. The true edge is roughly parallel to the prediction, so its offsets cluster.
    let offset = |p: &[f64; 2]| {
        let (vx, vy) = (p[0] - seed_pt[0], p[1] - seed_pt[1]);
        vx * seed_dir[1] - vy * seed_dir[0]
    };
    let count = points.len();
    let mut offs = [0.0f64; SAMPLES_PER_EDGE];
    for (i, p) in points.iter().enumerate() {
        offs[i] = offset(p);
    }
    let offs_slice = &mut offs[..count];
    offs_slice.sort_by(f64::total_cmp);
    let median = offs_slice[count / 2];

    let mut dev = [0.0f64; SAMPLES_PER_EDGE];
    for (i, &o) in offs_slice.iter().enumerate() {
        dev[i] = (o - median).abs();
    }
    let dev_slice = &mut dev[..count];
    dev_slice.sort_by(f64::total_cmp);
    let mad = dev_slice[count / 2];
    // Floor the band so a consistent edge (MAD 0) is not cut to its exact median.
    let band = (3.0 * mad).max(LINE_INLIER_PX);
    points.retain(|p| (offset(p) - median).abs() <= band);
    if points.len() < MIN_INLIERS_PER_EDGE {
        return None;
    }
    tls(points)
}

fn tls(points: &[[f64; 2]]) -> Option<([f64; 2], [f64; 2])> {
    let n = points.len() as f64;
    let cx = points.iter().map(|p| p[0]).sum::<f64>() / n;
    let cy = points.iter().map(|p| p[1]).sum::<f64>() / n;
    let (mut sxx, mut sxy, mut syy) = (0.0, 0.0, 0.0);
    for p in points {
        let (dx, dy) = (p[0] - cx, p[1] - cy);
        sxx += dx * dx;
        sxy += dx * dy;
        syy += dy * dy;
    }
    let t = sxx + syy;
    let det = sxx * syy - sxy * sxy;
    let disc = (t * t / 4.0 - det).max(0.0).sqrt();
    let lam = t / 2.0 + disc;
    let (mut dx, mut dy) = if sxy.abs() > 1e-12 {
        (lam - syy, sxy)
    } else if sxx >= syy {
        (1.0, 0.0)
    } else {
        (0.0, 1.0)
    };
    let len = dx.hypot(dy);
    if !(len.is_finite() && len > 1e-12) {
        return None;
    }
    dx /= len;
    dy /= len;
    Some(([cx, cy], [dx, dy]))
}

/// Intersection of two `(point, direction)` lines; `None` when too close to parallel for a stable crossing.
fn intersect(c1: [f64; 2], d1: [f64; 2], c2: [f64; 2], d2: [f64; 2]) -> Option<[f64; 2]> {
    let cross = d1[0] * d2[1] - d1[1] * d2[0];
    // sin of the angle between unit directions; 0.09 is about 5 degrees.
    if cross.abs() < 0.09 {
        return None;
    }
    let (rx, ry) = (c2[0] - c1[0], c2[1] - c1[1]);
    let t = (rx * d2[1] - ry * d2[0]) / cross;
    Some([c1[0] + d1[0] * t, c1[1] + d1[1] * t])
}

/// Rodrigues vector and translation as plain arrays.
pub(crate) fn as_arrays(rvec: &Vector3<f64>, tvec: &Vector3<f64>) -> ([f64; 3], [f64; 3]) {
    ([rvec[0], rvec[1], rvec[2]], [tvec[0], tvec[1], tvec[2]])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dark square on a light field: corners come back onto it from a displaced prior.
    fn square_frame(w: usize, h: usize, x0: f64, y0: f64, side: f64) -> Vec<u8> {
        let mut img = vec![220u8; w * h];
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f64, y as f64);
                if fx >= x0 && fx < x0 + side && fy >= y0 && fy < y0 + side {
                    img[y * w + x] = 30;
                }
            }
        }
        img
    }

    #[test]
    fn locate_edge_finds_a_step_and_refuses_a_flat_field() {
        let (w, h) = (64usize, 64usize);
        let img = square_frame(w, h, 20.0, 20.0, 24.0);
        let off = locate_edge(&img, w as u32, h as u32, [20.0, 32.0], [-1.0, 0.0], 8.0);
        let off = off.expect("a step edge must be found");
        assert!((20.0 - off - 20.0).abs() < 1.0, "off {off}");

        let flat = vec![128u8; w * h];
        assert!(
            locate_edge(&flat, w as u32, h as u32, [32.0, 32.0], [-1.0, 0.0], 8.0).is_none(),
            "a flat field has no edge to find"
        );
    }

    #[test]
    fn locate_edge_finds_midpoint_of_blurred_ramp() {
        let (w, h) = (64usize, 64usize);
        // Horizontal motion-blurred edge at x = 30, smeared over x = 25..35 (light 210, dark 40).
        let mut img = vec![210u8; w * h];
        for y in 0..h {
            for x in 0..w {
                let fx = x as f64;
                let val = if fx < 25.0 {
                    210.0
                } else if fx > 35.0 {
                    40.0
                } else {
                    210.0 - (210.0 - 40.0) * ((fx - 25.0) / 10.0)
                };
                img[y * w + x] = val.round() as u8;
            }
        }

        // Search at p = [30, 32], normal [-1, 0], radius 12: s runs from +12 (x = 18, outside) to -12; the true midpoint x = 30 is s = 0.
        let off = locate_edge(&img, w as u32, h as u32, [30.0, 32.0], [-1.0, 0.0], 12.0)
            .expect("should find blurred edge");
        assert!(off.abs() < 0.6, "inflection point should be within 0.6 px of true midpoint, got off {off}");
    }

    #[test]
    fn fit_line_recovers_a_line_and_rejects_an_outlier() {
        let mut pts: Vec<[f64; 2]> = (0..12).map(|i| [f64::from(i), 5.0]).collect();
        pts.push([6.0, 40.0]); // gross outlier
        let (c, d) = fit_line(&mut pts, [0.0, 5.0], [1.0, 0.0])
            .expect("a line through 12 collinear points");
        assert!(d[1].abs() < 1e-6, "direction should be horizontal, got {d:?}");
        assert!((c[1] - 5.0).abs() < 0.2, "centroid y {c:?}");
        assert!(!pts.iter().any(|p| p[1] > 30.0), "the outlier must be dropped");
    }

    #[test]
    fn fit_line_refuses_too_few_points() {
        let mut pts: Vec<[f64; 2]> = (0..3).map(|i| [f64::from(i), 1.0]).collect();
        assert!(fit_line(&mut pts, [0.0, 1.0], [1.0, 0.0]).is_none());
    }

    #[test]
    fn intersect_refuses_near_parallel_lines() {
        assert!(intersect([0.0, 0.0], [1.0, 0.0], [0.0, 5.0], [1.0, 0.01]).is_none());
        let p = intersect([0.0, 0.0], [1.0, 0.0], [3.0, 5.0], [0.0, 1.0]).expect("perpendicular");
        assert!((p[0] - 3.0).abs() < 1e-9 && p[1].abs() < 1e-9, "{p:?}");
    }

    #[test]
    fn sample_refuses_out_of_bounds_instead_of_clamping() {
        let img = vec![100u8; 16 * 16];
        assert!(sample(&img, 16, 16, -0.5, 8.0).is_none());
        assert!(sample(&img, 16, 16, 15.5, 8.0).is_none());
        assert!(sample(&img, 16, 16, 8.0, 8.0).is_some());
    }
}
