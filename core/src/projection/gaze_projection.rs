//! `GazeProjection`: one gaze sample against every surface, plus where the eye points in the scene camera.

use super::*;
use crate::surface::MAX_SURFACES;

/// One sample's answer for every surface, not only the rank's choice: a consumer
/// tied to one surface needs gaze relative to it.
/// Fixed-size: the 200 Hz path never allocates.
#[derive(Clone, Copy, Debug)]
pub struct GazeProjection {
    /// Eye direction vs the scene camera axis, degrees `[h, v]`, right/up positive
    /// (Fick). NaN when the sample is invalid or the lens model refused its pixel.
    pub eye_deg: [f64; 2],
    pub chosen: Result<Projection, Refusal>,
    on: [Result<Projection, Refusal>; MAX_SURFACES],
    len: u8,
}

impl GazeProjection {
    pub(crate) fn new(eye_deg: [f64; 2], len: usize) -> Self {
        // Bounded by MAX_SURFACES through SurfaceSet::validate.
        #[allow(clippy::cast_possible_truncation)]
        let len = len.min(MAX_SURFACES) as u8;
        Self { eye_deg, chosen: Err(Refusal::NoAnchor), on: [Err(Refusal::NoAnchor); MAX_SURFACES], len }
    }

    pub(crate) fn set(&mut self, i: usize, answer: Result<Projection, Refusal>) {
        if let Some(slot) = self.on.get_mut(i) {
            *slot = answer;
        }
    }

    /// Answers in profile order.
    pub fn surfaces(&self) -> &[Result<Projection, Refusal>] {
        &self.on[..usize::from(self.len)]
    }

    #[must_use]
    pub fn on(&self, i: u8) -> Option<&Result<Projection, Refusal>> {
        self.surfaces().get(usize::from(i))
    }
}

/// Eye-in-scene-camera angles of the ray `K⁻¹·[x, y, 1]`, degrees ([`GazeProjection::eye_deg`]).
#[inline]
#[must_use]
pub fn eye_angles_deg(k_inv: &Matrix3<f64>, x_px: f64, y_px: f64) -> [f64; 2] {
    let r = k_inv * Vector3::new(x_px, y_px, 1.0);
    let h = r[0].atan2(r[2]).to_degrees();
    let v = (-r[1]).atan2(r[0].hypot(r[2])).to_degrees();
    if h.is_finite() && v.is_finite() { [h, v] } else { [f64::NAN; 2] }
}
