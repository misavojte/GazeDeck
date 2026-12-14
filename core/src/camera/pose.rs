//! `Pose`: a rigid transform `R|t` from object to camera, built once from the Rodrigues
//! `rvec`/`tvec`, kept as matrix (projection) and unit quaternion (interpolation).
//! `rvec_to_rotation_matrix` is shared by `camera::project` and `validation::samples`.
//! Dependency-free apart from `nalgebra`.

use nalgebra::{Matrix3, Rotation3, Unit, UnitQuaternion, Vector3};

/// Object (surface) to camera. `r` and `q` are one rotation; `q` is re-orthonormalised from `r` (a
/// Rodrigues expansion drifts off SO(3), and slerping a non-unit quaternion would carry the drift).
#[derive(Clone, Copy, Debug)]
pub struct Pose {
    pub r: Matrix3<f64>,
    pub t: Vector3<f64>,
    pub q: UnitQuaternion<f64>,
}

impl Pose {
    pub const IDENTITY: Self = Self {
        r: Matrix3::new(1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0),
        t: Vector3::new(0.0, 0.0, 0.0),
        q: UnitQuaternion::new_unchecked(nalgebra::Quaternion::new(1.0, 0.0, 0.0, 0.0)),
    };

    /// The quaternion is re-orthonormalised from `r`, so drift from repeated composition
    /// (`projection::MotionCarry`) cannot reach a later slerp.
    #[must_use]
    pub fn from_parts(r: Matrix3<f64>, t: Vector3<f64>) -> Self {
        Self { r, t, q: UnitQuaternion::from_rotation_matrix(&Rotation3::from_matrix_unchecked(r)) }
    }

    #[must_use]
    pub fn from_rvec_tvec(rvec: &Vector3<f64>, tvec: Vector3<f64>) -> Self {
        let r = rvec_to_rotation_matrix(rvec);
        Self { r, t: tvec, q: UnitQuaternion::from_rotation_matrix(&Rotation3::from_matrix_unchecked(r)) }
    }

    /// Fraction `u` in `[0, 1]` from `self` to `later`: slerp rotation, lerp translation (a mean of
    /// rotation matrices is not a rotation).
    #[must_use]
    pub fn interpolate(&self, later: &Self, u: f64) -> Self {
        let q = self.q.slerp(&later.q, u);
        Self { r: q.to_rotation_matrix().into_inner(), t: self.t.lerp(&later.t, u), q }
    }

    #[must_use]
    pub fn plane_normal(&self) -> Vector3<f64> {
        self.r.column(2).into_owned()
    }

    #[must_use]
    pub fn r_row_major(&self) -> [f64; 9] {
        let r = &self.r;
        [
            r[(0, 0)], r[(0, 1)], r[(0, 2)],
            r[(1, 0)], r[(1, 1)], r[(1, 2)],
            r[(2, 0)], r[(2, 1)], r[(2, 2)],
        ]
    }
}

/// OpenCV-style Rodrigues `rvec` (axis x angle) to a 3x3 rotation matrix; zero norm returns the
/// identity.
#[inline]
#[must_use] 
pub fn rvec_to_rotation_matrix(rvec: &Vector3<f64>) -> Matrix3<f64> {
    let omega = *rvec;
    let angle = omega.norm();
    if angle < 1e-6 {
        return Matrix3::identity();
    }
    let axis = omega / angle;
    UnitQuaternion::from_axis_angle(&Unit::new_unchecked(axis), angle)
        .to_rotation_matrix()
        .into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_rvec_returns_identity() {
        assert_eq!(rvec_to_rotation_matrix(&Vector3::zeros()), Matrix3::identity());
    }

    #[test]
    fn rvec_about_z_rotates_x_to_y_at_90_deg() {
        let rvec = Vector3::new(0.0, 0.0, std::f64::consts::FRAC_PI_2);
        let m = rvec_to_rotation_matrix(&rvec);
        let v = m * Vector3::new(1.0, 0.0, 0.0);
        assert!((v - Vector3::new(0.0, 1.0, 0.0)).norm() < 1e-12);
    }

    #[test]
    fn pose_keeps_one_rotation_in_two_forms() {
        let pose = Pose::from_rvec_tvec(&Vector3::new(0.3, -0.4, 0.5), Vector3::new(1.0, 2.0, 3.0));
        let from_q = pose.q.to_rotation_matrix().into_inner();
        assert!((from_q - pose.r).norm() < 1e-12);
        let mid = pose.interpolate(&pose, 0.5);
        assert!((mid.r - pose.r).norm() < 1e-12);
        assert!((mid.t - pose.t).norm() < 1e-12);
        assert!((pose.plane_normal() - pose.r.column(2)).norm() < 1e-12);
    }

    #[test]
    fn rotation_matrix_is_orthonormal() {
        let rvec = Vector3::new(0.3, -0.4, 0.5);
        let r = rvec_to_rotation_matrix(&rvec);
        let prod = r * r.transpose();
        assert!((prod - Matrix3::identity()).norm() < 1e-12);
        assert!((r.determinant() - 1.0).abs() < 1e-12);
    }
}
