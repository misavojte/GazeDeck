//! `KinematicPrior`: zero-allocation SE(3) rigid-body motion extrapolation from the angular and translational velocity of consecutive accepted registrations. Centres the search prior for tracking fallback (including the 1-tag planar lock) across blur dropouts without accumulating feedback drift.

use nalgebra::{Matrix3, Vector3};

use crate::clock::DeviceTime;

/// Stamped 6-DOF camera pose sample from a verified detection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KinematicSample {
    pub rvec: Vector3<f64>,
    pub tvec: Vector3<f64>,
    pub timestamp: DeviceTime,
}

/// Keeps a two-slot history of verified detected poses; on fallback extrapolates to the target timestamp with constant body velocity and exponential attenuation.
#[derive(Debug, Clone)]
pub struct KinematicPrior {
    history: [Option<KinematicSample>; 2],
    damping: f64,
    max_horizon_s: f64,
}

impl Default for KinematicPrior {
    fn default() -> Self {
        Self {
            history: [None, None],
            damping: 0.85,
            max_horizon_s: 0.150,
        }
    }
}

impl KinematicPrior {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_params(damping: f64, max_horizon_s: f64) -> Self {
        Self {
            history: [None, None],
            damping: damping.clamp(0.0, 1.0),
            max_horizon_s: max_horizon_s.max(0.010),
        }
    }

    pub fn reset(&mut self) {
        self.history = [None, None];
    }

    /// Record a verified detected pose. Strict non-drift invariant: only poses from primary fiducial decoders, never tracked ones.
    pub fn push_detected(&mut self, rvec: &[f64; 3], tvec: &[f64; 3], timestamp: DeviceTime) {
        if !timestamp.0.is_finite() {
            return;
        }

        let sample = KinematicSample {
            rvec: Vector3::new(rvec[0], rvec[1], rvec[2]),
            tvec: Vector3::new(tvec[0], tvec[1], tvec[2]),
            timestamp,
        };

        if let Some(ref latest) = self.history[0] {
            if timestamp.0 <= latest.timestamp.0 {
                self.history[0] = Some(sample);
                return;
            }
        }

        self.history[1] = self.history[0];
        self.history[0] = Some(sample);
    }

    /// Predict the camera pose at `target_time` across `run_step` consecutive tracking frames: no prior is `None`, one prior a zero-order hold, two priors an SE(3) velocity-extrapolated pose.
    #[must_use]
    pub fn predict(&self, target_time: DeviceTime, run_step: u32) -> Option<([f64; 3], [f64; 3])> {
        let curr = self.history[0]?;

        let Some(prev) = self.history[1] else {
            return Some((
                [curr.rvec[0], curr.rvec[1], curr.rvec[2]],
                [curr.tvec[0], curr.tvec[1], curr.tvec[2]],
            ));
        };

        let dt_base = curr.timestamp.0 - prev.timestamp.0;
        let dt_target = target_time.0 - curr.timestamp.0;

        // Irregular intervals or an excessive horizon fall back to a static hold.
        if dt_base <= 1e-4 || dt_base > self.max_horizon_s || dt_target < 0.0 || dt_target > self.max_horizon_s {
            return Some((
                [curr.rvec[0], curr.rvec[1], curr.rvec[2]],
                [curr.tvec[0], curr.tvec[1], curr.tvec[2]],
            ));
        }

        // Exponential velocity attenuation across consecutive coasting frames.
        let alpha = self.damping.powi(run_step as i32);

        let v = (curr.tvec - prev.tvec) / dt_base;
        let pred_t = curr.tvec + (v * (alpha * dt_target));

        let r_curr = rodrigues_to_matrix(&curr.rvec);
        let r_prev = rodrigues_to_matrix(&prev.rvec);
        let delta_r = r_curr * r_prev.transpose();
        let omega = matrix_to_rodrigues(&delta_r) / dt_base;

        let pred_rot_step = rodrigues_to_matrix(&(omega * (alpha * dt_target)));
        let pred_r_mat = pred_rot_step * r_curr;
        let pred_r = matrix_to_rodrigues(&pred_r_mat);

        Some((
            [pred_r[0], pred_r[1], pred_r[2]],
            [pred_t[0], pred_t[1], pred_t[2]],
        ))
    }
}

/// Rodrigues rotation vector to rotation matrix.
#[must_use]
pub fn rodrigues_to_matrix(rvec: &Vector3<f64>) -> Matrix3<f64> {
    let theta = rvec.norm();
    if theta < 1e-12 {
        return Matrix3::identity();
    }
    let k = rvec / theta;
    let kx = Matrix3::new(
        0.0, -k[2], k[1],
        k[2], 0.0, -k[0],
        -k[1], k[0], 0.0,
    );
    Matrix3::identity() + theta.sin() * kx + (1.0 - theta.cos()) * (kx * kx)
}

/// Rodrigues rotation vector `theta*u` from an orthogonal matrix.
#[must_use]
pub fn matrix_to_rodrigues(r: &Matrix3<f64>) -> Vector3<f64> {
    let tr = (r.trace() - 1.0) / 2.0;
    let theta = tr.clamp(-1.0, 1.0).acos();
    if theta < 1e-12 {
        Vector3::zeros()
    } else {
        let factor = theta / (2.0 * theta.sin());
        Vector3::new(
            factor * (r[(2, 1)] - r[(1, 2)]),
            factor * (r[(0, 2)] - r[(2, 0)]),
            factor * (r[(1, 0)] - r[(0, 1)]),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unprimed_returns_none() {
        let prior = KinematicPrior::new();
        assert!(prior.predict(DeviceTime(1.0), 0).is_none());
    }

    #[test]
    fn single_sample_returns_static_hold() {
        let mut prior = KinematicPrior::new();
        prior.push_detected(&[0.1, 0.2, 0.3], &[10.0, 20.0, 30.0], DeviceTime(1.0));

        let pred = prior.predict(DeviceTime(1.033), 0).expect("should predict");
        assert_eq!(pred.0, [0.1, 0.2, 0.3]);
        assert_eq!(pred.1, [10.0, 20.0, 30.0]);
    }

    #[test]
    fn constant_translation_extrapolates_accurately() {
        let mut prior = KinematicPrior::new();
        prior.push_detected(&[0.0, 0.0, 0.0], &[100.0, 200.0, 300.0], DeviceTime(1.000));
        prior.push_detected(&[0.0, 0.0, 0.0], &[110.0, 200.0, 300.0], DeviceTime(1.033));

        let pred = prior.predict(DeviceTime(1.066), 0).expect("should predict");
        assert!((pred.1[0] - 120.0).abs() < 1e-3, "X should advance by 10 mm to 120 mm");
        assert!((pred.1[1] - 200.0).abs() < 1e-3);
        assert!((pred.1[2] - 300.0).abs() < 1e-3);
    }

    #[test]
    fn constant_rotation_extrapolates_accurately() {
        let mut prior = KinematicPrior::new();
        let r1 = [0.0, 0.05, 0.0];
        let r2 = [0.0, 0.10, 0.0];
        prior.push_detected(&r1, &[0.0, 0.0, 500.0], DeviceTime(1.000));
        prior.push_detected(&r2, &[0.0, 0.0, 500.0], DeviceTime(1.033));

        let pred = prior.predict(DeviceTime(1.066), 0).expect("should predict");
        assert!((pred.0[1] - 0.15).abs() < 1e-3, "Yaw should advance by 0.05 rad to 0.15 rad");
    }

    #[test]
    fn damping_attenuates_velocity_on_coasting_runs() {
        let mut prior = KinematicPrior::with_params(0.80, 0.200);
        prior.push_detected(&[0.0, 0.0, 0.0], &[0.0, 0.0, 0.0], DeviceTime(1.000));
        prior.push_detected(&[0.0, 0.0, 0.0], &[10.0, 0.0, 0.0], DeviceTime(1.033));

        let pred1 = prior.predict(DeviceTime(1.066), 1).expect("predict run 1");
        assert!((pred1.1[0] - 18.0).abs() < 1e-3);

        let pred2 = prior.predict(DeviceTime(1.066), 2).expect("predict run 2");
        assert!((pred2.1[0] - 16.4).abs() < 1e-3);
    }
}
