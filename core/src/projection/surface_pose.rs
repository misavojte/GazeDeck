//! `SurfacePose`: an accepted registration as a plane in camera space, with interpolation and ray intersection.

use super::*;

/// Accepted surface pose in camera coordinates, plane pre-computed (200 Hz reads).
/// Public so `analysis::reproject` shares [`Self::interpolate`] and [`Self::project`] with the live stage: no drift between live and offline.
#[derive(Clone, Copy, Debug)]
pub struct SurfacePose {
    pub(super) pose: Pose,
    /// Device-Unix timestamp of the source video frame.
    pub(super) device_ts: DeviceTime,
    /// Plane `(p − origin_cam) · normal_cam = 0`.
    pub(super) origin_cam: Vector3<f64>,
    pub(super) normal_cam: Vector3<f64>,
}

impl SurfacePose {
    /// Filler for the unused tail of [`PoseRing`]; never read.
    pub(super) const ZERO: Self = Self {
        pose: Pose::IDENTITY,
        device_ts: DeviceTime(0.0),
        origin_cam: Vector3::new(0.0, 0.0, 0.0),
        normal_cam: Vector3::new(0.0, 0.0, 1.0),
    };

    #[must_use]
    pub fn new(rvec: Vector3<f64>, tvec: Vector3<f64>, device_ts: DeviceTime) -> Self {
        Self::from_pose(Pose::from_rvec_tvec(&rvec, tvec), device_ts)
    }

    #[must_use]
    pub fn from_pose(pose: Pose, device_ts: DeviceTime) -> Self {
        Self { origin_cam: pose.t, normal_cam: pose.plane_normal(), pose, device_ts }
    }

    #[must_use]
    pub fn pose(&self) -> &Pose {
        &self.pose
    }

    #[must_use]
    pub fn device_ts(&self) -> DeviceTime {
        self.device_ts
    }

    /// Rotation, row-major flat (`validation::GazeSampleMm` shape).
    #[must_use]
    pub fn r_row_major(&self) -> [f64; 9] {
        self.pose.r_row_major()
    }

    /// Translation, object to camera: camera-frame position of surface origin (0, 0), NOT the orthogonal distance ([`Self::orthogonal_distance_mm`]).
    #[must_use]
    pub fn t_array(&self) -> [f64; 3] {
        [self.pose.t[0], self.pose.t[1], self.pose.t[2]]
    }

    /// Shortest camera-to-plane distance.
    #[must_use]
    pub fn orthogonal_distance_mm(&self) -> f64 {
        self.origin_cam.dot(&self.normal_cam).abs()
    }

    /// Slerp rotation, lerp translation (a matrix mean is not a rotation). `ts` is clamped into the span; equal timestamps return `self`.
    #[must_use]
    pub fn interpolate(&self, later: &Self, ts: DeviceTime) -> Self {
        // `is_finite` first: NaN passes a bare `<=` guard.
        let span = later.device_ts - self.device_ts;
        if !span.is_finite() || span <= 1e-9 {
            return *self;
        }
        let u = ((ts - self.device_ts) / span).clamp(0.0, 1.0);
        Self::from_pose(self.pose.interpolate(&later.pose, u), ts)
    }

    /// Gaze ray against the plane, surface mm. Pixels are *undistorted*. `None` when parallel, behind the camera, or non-finite.
    #[must_use]
    pub fn project(&self, k_inv: &Matrix3<f64>, x_px: f64, y_px: f64) -> Option<(f64, f64)> {
        self.project_depth(k_inv, x_px, y_px).map(|(x, y, _)| (x, y))
    }

    /// Camera-frame point of surface mm `(x_mm, y_mm)`.
    #[must_use]
    #[expect(clippy::wrong_self_convention, reason = "by reference: 184 B, read per surface")]
    pub(crate) fn to_camera(&self, x_mm: f64, y_mm: f64) -> Vector3<f64> {
        self.pose.r * Vector3::new(x_mm, y_mm, 0.0) + self.pose.t
    }

    /// Camera-Z of surface mm `(x_mm, y_mm)`: [`Self::to_camera`]'s third row only.
    #[must_use]
    pub(crate) fn camera_z(&self, x_mm: f64, y_mm: f64) -> f64 {
        self.pose.r[(2, 0)] * x_mm + self.pose.r[(2, 1)] * y_mm + self.pose.t.z
    }

    /// [`Self::project`] plus depth along the ray (un-normalised `K⁻¹·[x, y, 1]`, camera-Z mm); `SurfaceRank` compares it between surfaces that both contain the ray.
    #[must_use]
    pub fn project_depth(&self, k_inv: &Matrix3<f64>, x_px: f64, y_px: f64) -> Option<(f64, f64, f64)> {
        self.intersect(k_inv, x_px, y_px).map(|(x, y, lam, _)| (x, y, lam))
    }

    /// [`Self::project_depth`] plus [`Self::metric_at`] at the hit.
    #[must_use]
    pub fn project_metric(&self, k_inv: &Matrix3<f64>, x_px: f64, y_px: f64) -> Option<(f64, f64, f64, [f64; 3])> {
        self.intersect(k_inv, x_px, y_px).map(|(x, y, lam, p)| (x, y, lam, self.metric_at(&p)))
    }

    /// Local metric at camera-frame `p`, deg² per mm², `[m_xx, m_xy, m_yy]`: Gram
    /// matrix of `a_j = (I − u·uᵀ)·r_j / |p|` (ray turn per mm along surface axis
    /// `j`), i.e. `(JᵀJ)⁻¹` of the mm-per-degree Jacobian without inverting.
    /// Head-on at `D` mm: `(180/(π·D))²` on the diagonal.
    #[must_use]
    pub fn metric_at(&self, p: &Vector3<f64>) -> [f64; 3] {
        let d = p.norm();
        let u = p / d;
        let r1 = self.pose.r.column(0).into_owned();
        let r2 = self.pose.r.column(1).into_owned();
        let a1 = (r1 - u * u.dot(&r1)) / d;
        let a2 = (r2 - u * u.dot(&r2)) / d;
        let k = std::f64::consts::FRAC_1_PI * 180.0;
        let k2 = k * k;
        [k2 * a1.dot(&a1), k2 * a1.dot(&a2), k2 * a2.dot(&a2)]
    }

    /// Surface mm, depth, and the camera-frame hit.
    #[inline]
    fn intersect(&self, k_inv: &Matrix3<f64>, x_px: f64, y_px: f64) -> Option<(f64, f64, f64, Vector3<f64>)> {
        let ray_dir = k_inv * Vector3::new(x_px, y_px, 1.0);
        let denominator = ray_dir.dot(&self.normal_cam);
        if denominator.abs() < 1e-6 {
            return None;
        }

        let lam = self.origin_cam.dot(&self.normal_cam) / denominator;
        if lam <= 0.0 {
            return None;
        }

        let intersection_cg = ray_dir * lam;
        let p_obj = self.pose.r.transpose() * (intersection_cg - self.pose.t);

        if !p_obj[0].is_finite() || !p_obj[1].is_finite() {
            return None;
        }
        Some((p_obj[0], p_obj[1], lam, intersection_cg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NaN pixels pass the parallel and behind-camera checks (comparisons false): only the hit guard stops them.
    #[test]
    fn project_metric_refuses_a_non_finite_hit() {
        let pose = SurfacePose::new(Vector3::zeros(), Vector3::new(0.0, 0.0, 600.0), DeviceTime(1.0));
        let k_inv = Matrix3::identity();
        assert!(pose.project_metric(&k_inv, 0.1, 0.1).is_some(), "a finite ray hits the facing plane");
        assert!(pose.project_metric(&k_inv, f64::NAN, 0.0).is_none());
        assert!(pose.project_metric(&k_inv, 0.0, f64::NAN).is_none());
    }
}
