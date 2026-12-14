//! `Fixture`: test geometry shared by core rank tests and `analysis::reproject` tests, so live and offline judge one layout.
//!
//! Identity camera (pixel = ray). One source, `(size, rvec, tvec)`: core builds `Pose` from it, analysis `PoseRow`s.

use super::*;

#[derive(Clone, Copy, Debug)]
pub struct Fixture {
    pub size: SurfaceSize,
    pub rvec: [f64; 3],
    pub tvec: [f64; 3],
}

/// Monitor 600 mm ahead, bottom edge 150 mm below the camera.
pub const MONITOR: Fixture =
    Fixture { size: SurfaceSize::new(500.0, 300.0), rvec: [0.0; 3], tvec: [-250.0, -150.0, 600.0] };

/// Wall 1000 mm ahead, head-on, centred on the optical axis.
pub const WALL: Fixture =
    Fixture { size: SurfaceSize::new(4000.0, 3000.0), rvec: [0.0; 3], tvec: [-2000.0, -1500.0, 1000.0] };

/// Poster on [`WALL`], 2 mm in front of it, centred on the optical axis.
pub const POSTER: Fixture =
    Fixture { size: SurfaceSize::new(600.0, 900.0), rvec: [0.0; 3], tvec: [-300.0, -450.0, 998.0] };

/// [`Fixture::desk_document`]'s extent.
pub const DESK_DOCUMENT: SurfaceSize = SurfaceSize::new(210.0, 300.0);

/// Pixel `(x, y)` inside both [`WALL`] and [`POSTER`].
pub const NESTED_GAZE_PX: (f64, f64) = (0.05, -0.1);

impl Fixture {
    /// Desk document (210x300) on the plane 300 mm below the camera, readable from the viewer: x right, y toward the viewer, far edge at z 600; `askew_deg` turns it in its plane about its centre (0, 300, 450).
    #[must_use]
    pub fn desk_document(askew_deg: f64) -> Self {
        let flat = nalgebra::Rotation3::from_scaled_axis(Vector3::new(-std::f64::consts::FRAC_PI_2, 0.0, 0.0));
        let turn = nalgebra::Rotation3::from_scaled_axis(Vector3::new(0.0, 0.0, askew_deg.to_radians()));
        let r = flat * turn;
        let t = Vector3::new(0.0, 300.0, 450.0) - r * Vector3::new(105.0, 150.0, 0.0);
        let rvec = r.scaled_axis();
        Self { size: DESK_DOCUMENT, rvec: [rvec.x, rvec.y, rvec.z], tvec: [t.x, t.y, t.z] }
    }

    /// Moved `dz_mm` along camera-Z: depth noise.
    #[must_use]
    pub const fn shifted_z(self, dz_mm: f64) -> Self {
        Self { tvec: [self.tvec[0], self.tvec[1], self.tvec[2] + dz_mm], ..self }
    }

    #[must_use]
    pub fn pose(&self) -> Pose {
        let [rx, ry, rz] = self.rvec;
        let [tx, ty, tz] = self.tvec;
        Pose::from_rvec_tvec(&Vector3::new(rx, ry, rz), Vector3::new(tx, ty, tz))
    }

    #[must_use]
    pub fn surface_pose(&self) -> SurfacePose {
        SurfacePose::from_pose(self.pose(), DeviceTime(0.0))
    }
}

/// `a` chosen over `b` whichever is listed first.
#[cfg(test)]
pub(crate) fn wins(a: SurfaceRank, b: SurfaceRank) -> bool {
    SurfaceRank::pick(&[Some(a), Some(b)]) == Some(0) && SurfaceRank::pick(&[Some(b), Some(a)]) == Some(1)
}

/// Neither wins: the first listed is chosen in both orders.
#[cfg(test)]
pub(crate) fn ties(a: SurfaceRank, b: SurfaceRank) -> bool {
    SurfaceRank::pick(&[Some(a), Some(b)]) == Some(0) && SurfaceRank::pick(&[Some(b), Some(a)]) == Some(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Pose::from_rvec_tvec` and nalgebra's axis-angle agree, so analysis `PoseRow`s from these consts mean the core `Pose`.
    #[test]
    fn fixture_poses_round_trip_to_their_rvec() {
        for f in [MONITOR, WALL, POSTER, Fixture::desk_document(0.0), Fixture::desk_document(30.0)] {
            let back = nalgebra::Rotation3::from_matrix_unchecked(f.pose().r).scaled_axis();
            let rvec = Vector3::new(f.rvec[0], f.rvec[1], f.rvec[2]);
            assert!((back - rvec).norm() < 1e-12, "{f:?}: {back:?}");
        }
        // The askew document is not the flat one: the turn reached the rvec.
        let (flat, askew) = (Fixture::desk_document(0.0).rvec, Fixture::desk_document(30.0).rvec);
        assert!((flat[0] + std::f64::consts::FRAC_PI_2).abs() < 1e-12 && askew[2].abs() > 0.1, "{flat:?} {askew:?}");
    }
}
