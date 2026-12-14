//! `CalibrationData`, the scene camera's intrinsics and lens model, with `DistortionModel` (selects
//! the undistortion path), `CalibrationSource` (where the numbers came from) and `CalibrationMiss`
//! (why they are the datasheet's).

use std::ops::RangeInclusive;

use nalgebra::Matrix3;
use serde::{Deserialize, Serialize};

/// Plausible focal length: outside it the blob layout is not the one the reader was written for.
const FOCAL_PX: RangeInclusive<f64> = 10.0..=10_000.0;

/// Recorded per device (`devices[].calibration.source`): a pose solved under a datasheet guess is
/// not the same measurement as one under the unit's own numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CalibrationSource {
    /// Read from the tracker at probe time (Neon always; G3 from the newest recording on its card).
    Device,
    Cache,
    #[default]
    SpecDefault,
}

/// Why a probe fell back to the datasheet ([`CalibrationSource::SpecDefault`]): splits the cause
/// the operator can fix from the rest, so a remedy is told only when it helps. Not recorded (the
/// manifest's `source` says what the poses used); goes to the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CalibrationMiss {
    /// Nothing to read it from: a G3 whose SD card has no recording (a recording on the glasses
    /// fixes it).
    NothingToRead,
    /// Something to read, not read: a refused calibration block, a failed request, the read budget
    /// running out. A new recording would meet the same failure, so no recording remedy.
    NotRead(String),
    /// (G3) The card's newest recording was made with head unit `recorded`, not the `attached` one:
    /// another camera's calibration. A recording with these glasses fixes it.
    OtherHeadUnit { recorded: String, attached: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[derive(Default)]
pub enum DistortionModel {
    #[default]
    BrownConrady,
    KannalaBrandt,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibrationData {
    pub camera_matrix: Matrix3<f64>,
    pub distortion_coefficients: Vec<f64>,
    pub distortion_model: DistortionModel,
    pub scene_camera_width_px: u32,
    pub scene_camera_height_px: u32,
    /// Rolling-shutter readout time in seconds, first row to last. `0.0` = global shutter or
    /// unmeasured: the correction it switches on (`vision::RollingShutter`) is the identity at
    /// zero. An intrinsic recorded per device in the manifest so a reader knows the geometry the
    /// poses were solved under. 0.025 s for the Neon scene camera; G3
    /// not measured, `0.0`.
    /// Vendors publish nothing: it is the value minimising reprojection residual across a corpus,
    /// fitted per frame; the argmin concentrates at 0.75-0.9 of a 33.3 ms frame (25-30 ms)
    /// independently of the frame's motion, which a camera property passes and a curve fit does
    /// not.
    /// Seconds, not a fraction of the frame interval: a sensor drops its frame rate by adding
    /// vertical blanking, not slowing the line clock, so readout time stays put (measured: a long
    /// exposure took the camera to a steady 11.74 fps, where a stored fraction of 0.75 would apply
    /// 64 ms instead of 25, over-correcting 2.5x, worse than not correcting).
    #[serde(default)]
    pub rolling_shutter_readout_s: f64,
    #[serde(default)]
    pub source: CalibrationSource,
}

impl CalibrationData {
    #[must_use]
    pub fn identity() -> Self {
        Self {
            camera_matrix: Matrix3::identity(),
            distortion_coefficients: vec![0.0; 5],
            distortion_model: DistortionModel::BrownConrady,
            scene_camera_width_px: 1600,
            scene_camera_height_px: 1200,
            rolling_shutter_readout_s: 0.0,
            source: CalibrationSource::SpecDefault,
        }
    }

    /// `self` if registration and analysis can use it, else the reason, in words. One rule set for
    /// every tracker's reader: refuses what `ProjectionStage::new` would, except a skewed K with
    /// `K[0][1] * K[1][0] == fx * fy` (singular; the G3 parser bounds skew, Neon's does not), so a
    /// bad blob stops the device at probe, not as silent pose refusals and an unreadable manifest.
    ///
    /// # Errors
    ///
    /// The first implausible value: zero image size, non-finite or singular camera matrix, focal
    /// length outside 10 to 10 000 px, principal point outside the frame, non-finite distortion
    /// coefficient, negative or non-finite rolling-shutter readout.
    pub fn checked(self) -> Result<Self, String> {
        let (w, h) = (self.scene_camera_width_px, self.scene_camera_height_px);
        if w == 0 || h == 0 {
            return Err(format!("resolution {w}x{h} is not an image size"));
        }
        let k = &self.camera_matrix;
        for r in 0..3 {
            for c in 0..3 {
                let v = k[(r, c)];
                if !v.is_finite() {
                    return Err(format!("non-finite camera matrix entry K[{r}][{c}] = {v}"));
                }
            }
        }
        let (fx, fy) = (k[(0, 0)], k[(1, 1)]);
        if !FOCAL_PX.contains(&fx) || !FOCAL_PX.contains(&fy) {
            return Err(format!("focal length ({fx}, {fy}) px"));
        }
        let (cx, cy) = (k[(0, 2)], k[(1, 2)]);
        if !(0.0..=f64::from(w)).contains(&cx) || !(0.0..=f64::from(h)).contains(&cy) {
            return Err(format!("principal point ({cx}, {cy}) outside the {w}x{h} frame"));
        }
        // After focal + principal point: those name a layout change better than a singular K does.
        if k[(2, 0)] != 0.0 || k[(2, 1)] != 0.0 || k[(2, 2)] != 1.0 {
            return Err(format!(
                "camera matrix bottom row [{}, {}, {}] is not [0, 0, 1]",
                k[(2, 0)],
                k[(2, 1)],
                k[(2, 2)]
            ));
        }
        if let Some((i, v)) =
            self.distortion_coefficients.iter().enumerate().find(|(_, v)| !v.is_finite())
        {
            return Err(format!("non-finite distortion coefficient [{i}] = {v}"));
        }
        let r = self.rolling_shutter_readout_s;
        if !r.is_finite() || r < 0.0 {
            return Err(format!("rolling-shutter readout {r} s"));
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calibration_identity_has_sane_defaults() {
        let c = CalibrationData::identity();
        assert_eq!(c.camera_matrix, Matrix3::identity());
        assert!(c.distortion_coefficients.iter().all(|&v| v == 0.0));
    }

    /// Every refusal names its reason; a real Neon unit's intrinsics pass.
    #[test]
    fn checked_refuses_implausible_intrinsics() {
        let valid = || CalibrationData {
            camera_matrix: Matrix3::new(892.17, 0.0, 829.79, 0.0, 891.47, 607.0, 0.0, 0.0, 1.0),
            distortion_coefficients: vec![-0.13, 0.11, 1e-4, -2e-4, 0.02, 0.17, 0.05, 0.01],
            distortion_model: DistortionModel::BrownConrady,
            scene_camera_width_px: 1600,
            scene_camera_height_px: 1200,
            rolling_shutter_readout_s: 0.025,
            source: CalibrationSource::Device,
        };
        assert!(valid().checked().is_ok());
        let k = |r: usize, c: usize, v: f64| {
            move |d: &mut CalibrationData| d.camera_matrix[(r, c)] = v
        };
        type Edit = Box<dyn Fn(&mut CalibrationData)>;
        let cases: Vec<(&str, Edit, &str)> = vec![
            ("NaN K(0,1)", Box::new(k(0, 1, f64::NAN)), "camera matrix entry K[0][1]"),
            ("inf K(2,2)", Box::new(k(2, 2, f64::INFINITY)), "camera matrix entry K[2][2]"),
            ("fx 5", Box::new(k(0, 0, 5.0)), "focal length"),
            ("fy 20000", Box::new(k(1, 1, 20_000.0)), "focal length"),
            ("cx NaN", Box::new(k(0, 2, f64::NAN)), "camera matrix entry K[0][2]"),
            ("cx 1700", Box::new(k(0, 2, 1700.0)), "principal point"),
            ("cy 1300", Box::new(k(1, 2, 1300.0)), "principal point"),
            ("K(2,2) 0", Box::new(k(2, 2, 0.0)), "bottom row"),
            ("K(2,0) 1", Box::new(k(2, 0, 1.0)), "bottom row"),
            ("dist[3] NaN", Box::new(|d: &mut CalibrationData| d.distortion_coefficients[3] = f64::NAN), "distortion coefficient [3]"),
            ("width 0", Box::new(|d: &mut CalibrationData| d.scene_camera_width_px = 0), "resolution"),
            ("readout -0.01", Box::new(|d: &mut CalibrationData| d.rolling_shutter_readout_s = -0.01), "rolling-shutter"),
            ("readout NaN", Box::new(|d: &mut CalibrationData| d.rolling_shutter_readout_s = f64::NAN), "rolling-shutter"),
        ];
        for (name, edit, word) in cases {
            let mut d = valid();
            edit(&mut d);
            let reason = d.checked().expect_err(name);
            assert!(reason.contains(word), "{name}: {reason}");
        }
    }

    /// The manifest's words for the three sources; a calibration serialised before the field reads
    /// as not read from the unit.
    #[test]
    fn source_spells_the_manifest_words_and_defaults_to_spec() {
        let word = |s: CalibrationSource| serde_json::to_value(s).unwrap();
        assert_eq!(word(CalibrationSource::Device), "device");
        assert_eq!(word(CalibrationSource::Cache), "cache");
        assert_eq!(word(CalibrationSource::SpecDefault), "spec_default");
        let mut json = serde_json::to_value(CalibrationData::identity()).unwrap();
        json.as_object_mut().unwrap().remove("source");
        let old: CalibrationData = serde_json::from_value(json).unwrap();
        assert_eq!(old.source, CalibrationSource::SpecDefault);
    }
}
