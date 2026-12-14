//! `RollingShutter`: a frame is not one instant, and this is by how much.
//!
//! Row `y` is exposed `readout * T * y/H` after row 0, `readout` being a fraction of this frame's interval (the camera constant is seconds, `camera::CalibrationData::rolling_shutter_readout_s`, and the interval moves). While the head turns the surface is recorded sheared: each corner sits where the plane was when its own row was read and no single planar pose fits. That is a systematic bias, not noise: pose bias and a residual growing with head speed, the symptom behind the 6.0 px over-determined residual ceiling.
//!
//! Nothing new is measured: the global image motion computed every frame (`vision::image_motion::ImageMotionEstimator`) at the principal point is a camera rotation over one interval, `omega*T = (dy/fy, -dx/fx, 0)` (`wz` dropped: phase correlation cannot see roll). Rotational flow at normalised `(u, v)`:
//!
//! ```text
//! du/dt = wx*u*v - wy*(1 + u^2) + wz*v
//! dv/dt = wx*(1 + v^2) - wy*u*v - wz*u
//! ```
//!
//! A point read at row `y` is that flow times `s = readout * (y - H/2) / H` intervals from where it was at the centre-row instant. `H/2`, not the constellation's mean row: both remove the same shear, but only a fixed row makes every frame's pose refer to the same instant (a surface-following reference would move the effective timestamp by up to 25 ms and show up nowhere in the recording).
//!
//! Two directions, one model: `undo` de-shears detected corners to centre-row time (`vision::registration_stage`); `apply` re-shears the forward-blur template (`vision::forward_blur`).

/// Shear implied by one frame's own motion, built once per frame; `undo`/`apply` are a few multiplies. [`Self::none`] is the identity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RollingShutter {
    /// `omega_x * T`: camera pitch over one frame interval, radians.
    wx: f64,
    /// `omega_y * T`: camera yaw over one frame interval, radians.
    wy: f64,
    fx: f64,
    fy: f64,
    cx: f64,
    cy: f64,
    /// `readout / H`: the per-row fraction of a frame interval.
    per_row: f64,
    /// Reference row, `H/2`.
    y_ref: f64,
}

impl RollingShutter {
    /// The identity: no readout declared, or no motion measured this frame.
    #[must_use]
    pub const fn none() -> Self {
        Self { wx: 0.0, wy: 0.0, fx: 1.0, fy: 1.0, cx: 0.0, cy: 0.0, per_row: 0.0, y_ref: 0.0 }
    }

    /// Build from this frame's global image motion (raw pixels) and the readout as a fraction of this frame's interval (`readout_seconds / frame_interval`). [`Self::none`] for zero readout, a degenerate intrinsic or non-finite motion.
    #[must_use]
    pub fn new(
        readout: f64,
        motion: Option<(f64, f64)>,
        camera_matrix: &nalgebra::Matrix3<f64>,
        height: u32,
    ) -> Self {
        let Some((dx, dy)) = motion else { return Self::none() };
        let (fx, fy) = (camera_matrix[(0, 0)], camera_matrix[(1, 1)]);
        let h = f64::from(height);
        if readout <= 0.0
            || !readout.is_finite()
            || !dx.is_finite()
            || !dy.is_finite()
            || fx.abs() < 1e-6
            || fy.abs() < 1e-6
            || h < 2.0
        {
            return Self::none();
        }
        Self {
            wx: dy / fy,
            wy: -dx / fx,
            fx,
            fy,
            cx: camera_matrix[(0, 2)],
            cy: camera_matrix[(1, 2)],
            per_row: readout / h,
            y_ref: h * 0.5,
        }
    }

    #[must_use]
    pub fn is_identity(&self) -> bool {
        self.per_row == 0.0 || (self.wx == 0.0 && self.wy == 0.0)
    }

    /// Displacement (pixels) a point at `(x, y)` accumulated between the centre-row instant and its own row's. `row` is the sensor row (raw, lens-distorted): readout order is a property of the silicon, not the pinhole space `(x, y)` may be in (they coincide on the render path, differ at the edges on the detector path).
    #[must_use]
    pub fn delta(&self, x: f64, y: f64, row: f64) -> (f64, f64) {
        if self.per_row == 0.0 {
            return (0.0, 0.0);
        }
        let s = self.per_row * (row - self.y_ref);
        let (u, v) = ((x - self.cx) / self.fx, (y - self.cy) / self.fy);
        let du = self.wx * u * v - self.wy * (1.0 + u * u);
        let dv = self.wx * (1.0 + v * v) - self.wy * u * v;
        (s * self.fx * du, s * self.fy * dv)
    }

    /// Walk an observed point back to centre-row time.
    #[must_use]
    pub fn undo(&self, x: f64, y: f64, row: f64) -> (f64, f64) {
        let (dx, dy) = self.delta(x, y, row);
        (x - dx, y - dy)
    }

    /// Put a point the model placed at centre-row time where the sensor would have recorded it. Uses the point's own projected row, not its corrected one (second order, small next to the smear).
    #[must_use]
    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        let (dx, dy) = self.delta(x, y, y);
        (x + dx, y + dy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nalgebra::Matrix3;

    fn k() -> Matrix3<f64> {
        Matrix3::new(800.0, 0.0, 800.0, 0.0, 800.0, 600.0, 0.0, 0.0, 1.0)
    }

    #[test]
    fn no_readout_is_the_identity() {
        let rs = RollingShutter::new(0.0, Some((30.0, 0.0)), &k(), 1200);
        assert!(rs.is_identity());
        assert_eq!(rs.undo(100.0, 900.0, 900.0), (100.0, 900.0));
    }

    #[test]
    fn no_motion_is_the_identity() {
        assert!(RollingShutter::new(0.75, None, &k(), 1200).is_identity());
    }

    #[test]
    fn the_centre_row_is_the_fixed_point() {
        let rs = RollingShutter::new(0.75, Some((40.0, 10.0)), &k(), 1200);
        let (x, y) = rs.undo(800.0, 600.0, 600.0);
        assert!((x - 800.0).abs() < 1e-9, "{x}");
        assert!((y - 600.0).abs() < 1e-9, "{y}");
    }

    #[test]
    fn a_row_below_centre_is_pulled_back_along_the_motion() {
        // Pure horizontal pan: a row read later has travelled further, so undoing it moves it against the motion.
        let rs = RollingShutter::new(0.75, Some((40.0, 0.0)), &k(), 1200);
        let (x, _) = rs.undo(800.0, 1200.0, 1200.0);
        let expected = 800.0 - 0.75 * 0.5 * 40.0;
        assert!((x - expected).abs() < 1e-6, "{x} vs {expected}");
    }

    #[test]
    fn undo_and_apply_are_inverses_to_first_order() {
        let rs = RollingShutter::new(0.75, Some((35.0, -12.0)), &k(), 1200);
        let (x, y) = (1100.0, 950.0);
        let (ux, uy) = rs.undo(x, y, y);
        let (bx, by) = rs.apply(ux, uy);
        // Not exact: `apply` dates the point by its own row, which `undo` moved (the second-order term deliberately ignored).
        assert!((bx - x).abs() < 0.2, "{bx} vs {x}");
        assert!((by - y).abs() < 0.2, "{by} vs {y}");
    }

    #[test]
    fn the_flow_grows_away_from_the_principal_point() {
        // `(1 + u^2)`: a yaw moves the image edge further than its centre.
        let rs = RollingShutter::new(0.75, Some((40.0, 0.0)), &k(), 1200);
        let centre = rs.delta(800.0, 1200.0, 1200.0).0.abs();
        let edge = rs.delta(1600.0, 1200.0, 1200.0).0.abs();
        assert!(edge > centre * 1.5, "edge {edge} centre {centre}");
    }
}
