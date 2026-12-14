//! `CalibrationMismatch`: the scene stream and the published intrinsics disagree about resolution. Latched by the stage, drained by `decode::registration_worker` (which has the device context); operator-actionable and a property of every later pose, so it reaches both `device:log` and `footer.json` (three channels).

/// The scene stream and the published intrinsics disagree about resolution.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CalibrationMismatch {
    pub stream: (u32, u32),
    pub calibrated_for: (u32, u32),
    pub scale_x: f64,
    pub scale_y: f64,
}

impl CalibrationMismatch {
    /// A changed aspect ratio means a cropped or letterboxed stream, or calibration from another sensor mode: no per-axis scale fixes it, every pose is suspect. A uniform scale is recoverable and only recorded.
    #[must_use]
    pub fn is_uncorrectable(&self) -> bool {
        (self.scale_x - self.scale_y).abs() > 0.01
    }
}

#[cfg(test)]
mod tests {
    use super::CalibrationMismatch;

    #[test]
    fn it_separates_recoverable_scaling_from_a_cropped_stream() {
        let uniform = CalibrationMismatch {
            stream: (800, 600),
            calibrated_for: (1600, 1200),
            scale_x: 0.5,
            scale_y: 0.5,
        };
        assert!(!uniform.is_uncorrectable());

        let cropped = CalibrationMismatch {
            stream: (1600, 900),
            calibrated_for: (1600, 1200),
            scale_x: 1.0,
            scale_y: 0.75,
        };
        assert!(cropped.is_uncorrectable());
    }
}
