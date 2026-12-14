//! Forward projection: surface millimetres to the frame's own raw pixels. Mirror of
//! `projection::SurfacePose::project`: a surface point, through `R|t` and the forward lens model,
//! to its distorted pixel. The live overlay needs distorted pixels because only points are ever
//! undistorted, never frames.

use std::cell::Cell;

use nalgebra::{Matrix3, Vector3};

use crate::camera::DistortionModel;
use crate::camera::pose::rvec_to_rotation_matrix;
use crate::camera::lens::distort_point;

/// Segments per surface edge of an outline polyline. Distortion bows straight edges: chord error of
/// `N` segments across sagitta `s` is ~`s/N^2`; Neon's peripheral bow is ~20 px, so 16 segments
/// give ~0.08 px.
pub const OUTLINE_SEGMENTS: usize = 16;

/// How far past the image corner's normalised radius a point may sit before the forward model is
/// refused. Loose: a fold guard, not a field boundary.
pub const CLIP_RADIUS_FACTOR: f64 = 1.5;

/// Samples of the distorted radius in [`turn_r2`] before bisecting; fine enough to bracket the
/// first turn of a five- or eight-coefficient polynomial.
const TURN_SEARCH_STEPS: u32 = 32;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectedPoint {
    pub u: f64,
    pub v: f64,
    pub depth_mm: f64,
    pub half_px: f64,
}

/// One pose plus one lens, ready to project many points; holds the rotation matrix and fold-guard
/// radius so neither is rebuilt per point (an outline is 64 vertices).
pub struct SurfaceProjector<'a> {
    r: Matrix3<f64>,
    t: Vector3<f64>,
    camera_matrix: &'a Matrix3<f64>,
    distortion: &'a [f64],
    model: &'a DistortionModel,
    max_r2: f64,
}

impl<'a> SurfaceProjector<'a> {
    /// `rvec`/`tvec` are camera-from-surface in mm, as `PnP` returns them. `frame_dims` sets the
    /// fold guard's radius.
    #[must_use]
    pub fn new(
        rvec: &[f64; 3],
        tvec: &[f64; 3],
        camera_matrix: &'a Matrix3<f64>,
        distortion: &'a [f64],
        model: &'a DistortionModel,
        frame_dims: (u32, u32),
    ) -> Self {
        let r = rvec_to_rotation_matrix(&Vector3::new(rvec[0], rvec[1], rvec[2]));
        let t = Vector3::new(tvec[0], tvec[1], tvec[2]);
        let w = f64::from(frame_dims.0);
        let h = f64::from(frame_dims.1);

        // The fold guard. `brown_conrady_forward` is rational: its denominator `1 + k4 r^2 + k5 r^4
        // + k6 r^6` can pass through zero beyond the fitted radius, and the radial factor then
        // blows up or flips sign and folds a far-off point back into the frame, drawing geometry
        // that looks real. Such points are off-image anyway, so refusing them is free.
        // The bound is the largest normalised radius an image corner maps to, read off the raw
        // corner without inverting distortion, hence the generous `CLIP_RADIUS_FACTOR`.
        // A plain polynomial can turn over inside that bound: the Tobii G3 guide's example unit
        // (five coefficients) peaks at radius 1.34 while 1.5 x its corner radius is 1.83, so a
        // point between lands back inside the frame. So the guard is also where the model stops
        // growing outward ([`turn_r2`]). Neon's rational set (one unit, all 54 corpus sessions)
        // turns at 2.38, past its corner bound of 1.70, and keeps that bound exactly.
        let fx = camera_matrix[(0, 0)];
        let fy = camera_matrix[(1, 1)];
        let cx = camera_matrix[(0, 2)];
        let cy = camera_matrix[(1, 2)];
        let mut corner_r2 = 0.0_f64;
        for (u, v) in [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)] {
            let xn = (u - cx) / fx;
            let yn = (v - cy) / fy;
            corner_r2 = corner_r2.max(xn * xn + yn * yn);
        }

        Self {
            r,
            t,
            camera_matrix,
            distortion,
            model,
            max_r2: turn_r2(distortion, model, corner_r2 * CLIP_RADIUS_FACTOR * CLIP_RADIUS_FACTOR),
        }
    }

    /// Surface point `(x_mm, y_mm, 0)` to a raw pixel; `None` when behind the camera, outside the
    /// fold guard (see [`Self::new`]) or non-finite.
    #[must_use]
    pub fn project(&self, x_mm: f64, y_mm: f64, half_mm: f64) -> Option<ProjectedPoint> {
        let p = self.r * Vector3::new(x_mm, y_mm, 0.0) + self.t;
        if p.z <= 1.0 {
            return None;
        }
        let xn = p.x / p.z;
        let yn = p.y / p.z;
        if xn * xn + yn * yn > self.max_r2 {
            return None;
        }
        let raw = distort_point(xn, yn, self.camera_matrix, self.distortion, self.model);
        let (u, v) = raw.as_pair();
        if !u.is_finite() || !v.is_finite() {
            return None;
        }
        let fx = self.camera_matrix[(0, 0)];
        Some(ProjectedPoint { u, v, depth_mm: p.z, half_px: half_mm * fx / p.z })
    }

    /// As [`Self::project`] as a bare `f32` pair: the UI wire form, in the same space as
    /// `types::DetectedTag::corners` (measured and expected quads must not arrive in two
    /// conventions). The consumer scales by `DeviceLiveState::frame_width`/`frame_height`.
    #[must_use]
    pub fn project_px(&self, x_mm: f64, y_mm: f64) -> Option<[f32; 2]> {
        let p = self.project(x_mm, y_mm, 0.0)?;
        Some([p.u as f32, p.v as f32])
    }
}

thread_local! {
    /// The last [`turn_r2`] answer on this thread, keyed by all it reads: projectors are rebuilt
    /// per frame and surface from one lens, so the search runs once per lens (~110 ns vs a 24 ns
    /// projector, lookup ~8 ns, release).
    static LAST_TURN: Cell<([u64; 10], f64)> = const { Cell::new(([0; 10], f64::NAN)) };
}

/// The squared normalised radius where the distorted radius stops growing, searched to `limit_r2`
/// (returned if it never turns). Radial terms only: tangential ones are four decades smaller.
fn turn_r2(distortion: &[f64], model: &DistortionModel, limit_r2: f64) -> f64 {
    let mut d = [0.0_f64; 8];
    for (slot, &c) in d.iter_mut().zip(distortion) {
        *slot = c;
    }
    if matches!(model, DistortionModel::BrownConrady) {
        if d.iter().all(|&c| c == 0.0) {
            return limit_r2;
        }
        // Drop the tangential pair `[k1, k2, p1, p2, ...]`.
        d[2] = 0.0;
        d[3] = 0.0;
    }
    let mut key = [0_u64; 10];
    for (k, c) in key.iter_mut().zip(&d) {
        *k = c.to_bits();
    }
    key[8] = match model {
        DistortionModel::BrownConrady => 0,
        DistortionModel::KannalaBrandt => 1,
    };
    key[9] = limit_r2.to_bits();
    let (last_key, last) = LAST_TURN.get();
    if last_key == key && !last.is_nan() {
        return last;
    }
    let turn = search_turn_r2(&d, model, limit_r2);
    LAST_TURN.set((key, turn));
    turn
}

/// [`turn_r2`]'s search over radial-only `d`: a coarse scan brackets the first turn, a bisection on
/// the slope's sign finds it; the result is just inside it (at most 32 + 41 forward evaluations; 32
/// for a lens that never turns).
fn search_turn_r2(d: &[f64; 8], model: &DistortionModel, limit_r2: f64) -> f64 {
    let unit = Matrix3::identity();
    let radius = |r: f64| distort_point(r, 0.0, &unit, d, model).x;
    let limit = limit_r2.sqrt();
    let step = limit / f64::from(TURN_SEARCH_STEPS);
    let mut prev = 0.0;
    for i in 1..=TURN_SEARCH_STEPS {
        let r = step * f64::from(i);
        let v = radius(r);
        if !v.is_finite() || v <= prev {
            // Rising up to `r - step` but not to `r`: the turn lies in `(r - 2 step, r)`. `lo`
            // stays on the rising branch, which also stops it short of a pole.
            let (mut lo, mut hi) = ((r - 2.0 * step).max(0.0), r);
            let mut at_lo = radius(lo);
            for _ in 0..20 {
                let mid = 0.5 * (lo + hi);
                let at_mid = radius(mid);
                if at_mid.is_finite() && at_mid > at_lo && radius(mid + 1e-9) > at_mid {
                    (lo, at_lo) = (mid, at_mid);
                } else {
                    hi = mid;
                }
            }
            return lo * lo;
        }
        prev = v;
    }
    limit_r2
}

/// Replace `out` with the surface border as a closed polyline in raw frame pixels,
/// [`OUTLINE_SEGMENTS`] per edge. Vertices the lens refused are `None`; the consumer must break the
/// line there.
pub fn project_outline_into(
    proj: &SurfaceProjector,
    width_mm: f64,
    height_mm: f64,
    out: &mut Vec<Option<[f32; 2]>>,
) {
    out.clear();
    let corners =
        [(0.0, 0.0), (width_mm, 0.0), (width_mm, height_mm), (0.0, height_mm)];
    let n = OUTLINE_SEGMENTS as f64;
    for i in 0..4 {
        let (x0, y0) = corners[i];
        let (x1, y1) = corners[(i + 1) % 4];
        for s in 0..OUTLINE_SEGMENTS {
            let f = s as f64 / n;
            out.push(proj.project_px(x0 + (x1 - x0) * f, y0 + (y1 - y0) * f));
        }
    }
}

#[cfg(test)]
#[path = "project_tests.rs"]
mod tests;
