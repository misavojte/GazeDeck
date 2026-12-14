//! `CalibrationXml`: the manifest's scene-camera calibration as the OpenCV FileStorage file glassesTools reads (`resolution`, `cameraMatrix`, `distCoeff`).

use serde::Deserialize;

/// A device's `calibration` block of `manifest.json`, the fields the export needs. Distortion in OpenCV order `[k1, k2, p1, p2, k3, k4, k5, k6]` (rational Brown-Conrady).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CalibrationXml {
    pub camera_matrix_row_major: Vec<f64>,
    #[serde(default)]
    pub distortion_coefficients: Vec<f64>,
    #[serde(default)]
    pub distortion_model: Option<String>,
    pub scene_camera_width_px: u32,
    pub scene_camera_height_px: u32,
    /// Seconds from the sensor's first row to its last; no glassesTools field.
    #[serde(default)]
    pub rolling_shutter_readout_s: f64,
    /// `device`, `cache` or `spec_default`.
    #[serde(default)]
    pub source: Option<String>,
}

impl CalibrationXml {
    /// Why this calibration cannot be written for glassesTools: a malformed matrix, or a lens model OpenCV's `distCoeff` (colmap `FULL_OPENCV`, at most 8 values) cannot express.
    #[must_use]
    pub fn unsupported(&self) -> Option<String> {
        if self.camera_matrix_row_major.len() != 9 || !self.camera_matrix_row_major.iter().all(|v| v.is_finite()) {
            return Some("the recorded camera matrix is malformed".into());
        }
        if self.distortion_coefficients.len() > 8 || !self.distortion_coefficients.iter().all(|v| v.is_finite()) {
            return Some(format!("{} distortion coefficients do not fit OpenCV's distCoeff", self.distortion_coefficients.len()));
        }
        match self.distortion_model.as_deref() {
            None | Some("BrownConrady") => None,
            Some(other) => Some(format!("the {other} lens model has no glassesTools equivalent")),
        }
    }

    #[must_use]
    pub fn to_xml(&self) -> String {
        let mut out = String::from("<?xml version=\"1.0\"?>\n<opencv_storage>\n");
        // Integers, as glassesTools' importers write it: pycolmap refuses double frame sizes.
        let resolution = [self.scene_camera_width_px.to_string(), self.scene_camera_height_px.to_string()];
        matrix(&mut out, "resolution", 1, 2, "i", &resolution);
        let doubles = |v: &[f64]| v.iter().map(|x| format!("{x:e}")).collect::<Vec<String>>();
        matrix(&mut out, "cameraMatrix", 3, 3, "d", &doubles(&self.camera_matrix_row_major));
        matrix(&mut out, "distCoeff", 1, self.distortion_coefficients.len(), "d", &doubles(&self.distortion_coefficients));
        out.push_str("</opencv_storage>\n");
        out
    }
}

/// One row-major `opencv-matrix` node of element type `dt` (`i` int, `d` double).
fn matrix(out: &mut String, name: &str, rows: usize, cols: usize, dt: &str, data: &[String]) {
    out.push_str(&format!(
        "<{name} type_id=\"opencv-matrix\">\n  <rows>{rows}</rows>\n  <cols>{cols}</cols>\n  <dt>{dt}</dt>\n  <data>\n    "
    ));
    out.push_str(&data.join(" "));
    out.push_str(&format!("</data></{name}>\n"));
}
