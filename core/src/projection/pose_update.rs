//! `PoseUpdate` (what installing a registration returned) and `ProjectionError`.


/// Outcome of [`ProjectionStage::update_spatial_truth`](crate::projection::ProjectionStage::update_spatial_truth):
/// "not registered" and "pose refused" look identical on a frozen gaze dot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PoseUpdate {
    /// Now the projection anchor.
    Accepted,
    /// No tags, or the solve failed.
    NoPose,
    /// Not newer than the anchor, or stamp not finite: ignored.
    OutOfOrder,
    /// Residual above the ceiling, or `None` when non-computable (a correspondence at the camera plane).
    HighResidual { reproj_err_px: Option<f64> },
    /// Fewer than [`MIN_POSE_TAGS`](crate::projection::MIN_POSE_TAGS): exactly determined fit, residual says nothing.
    UnderdeterminedFit { pose_tag_count: usize },
}

impl PoseUpdate {
    #[must_use]
    pub fn accepted(self) -> bool {
        self == Self::Accepted
    }
}

/// Why a [`ProjectionStage`](crate::projection::ProjectionStage) refused to construct (a garbage `K⁻¹` gives plausible nonsense).
#[derive(Debug, thiserror::Error)]
pub enum ProjectionError {
    #[error(
        "camera matrix for device {device_id} contains non-finite entries; \
         check the device's calibration data"
    )]
    NonFiniteCameraMatrix { device_id: u32 },

    #[error(
        "camera matrix for device {device_id} is singular; \
         check the device's calibration data"
    )]
    SingularCameraMatrix { device_id: u32 },
}

