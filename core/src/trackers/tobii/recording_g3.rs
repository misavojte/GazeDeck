//! `recording.g3`'s scene-camera calibration block read into `CalibrationData` (Developer Guide v1.6 A1, A2.4): the pure half (text in, calibration or reason out) of `TobiiApiClient::scene_camera_calibration`.

use nalgebra::Matrix3;
use serde::Deserialize;

use crate::camera::{CalibrationData, CalibrationSource, DistortionModel};
use crate::trackers::tobii::http_api::{SCENE_CAM_HEIGHT_PX, SCENE_CAM_WIDTH_PX};

/// Largest skew (`K[0][1]`, px) read as zero. The lens model uses `fx, fy, cx, cy` only (`camera::lens`), so skew is dropped, not half applied: it moves a point by `s * |y_n|`, `|y_n|` at most 0.69 over the guide's example frame, so 0.5 px of skew costs at most 0.35 px. Refusing costs far more (the datasheet fallback is 4 % off in focal length, 17.9 px off at raw (200, 100)). Past this bound the block is refused: such a skew says the layout is not the one this was written for. The guide's unit has 0.0; real units are for hardware to confirm.
const SKEW_EPSILON_PX: f64 = 0.5;

/// The slice of `recording.g3` this reads (A1).
#[derive(Debug, Deserialize)]
struct RecordingG3 {
    scenecamera: RecordingSceneCamera,
}

#[derive(Debug, Deserialize)]
struct RecordingSceneCamera {
    #[serde(rename = "camera-calibration")]
    camera_calibration: G3CameraCalibration,
}

/// `scenecamera.camera-calibration` (A2.4). `position` and `rotation` (camera in the 3D gaze frame, unused) are not parsed. Every other field is required, as glassesTools requires, except `resolution`: the guide's own example (A1) omits it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct G3CameraCalibration {
    focal_length: [f64; 2],
    principal_point: [f64; 2],
    skew: f64,
    radial_distortion: [f64; 3],
    tangential_distortion: [f64; 2],
    #[serde(default)]
    resolution: Option<[f64; 2]>,
}

/// A `recording.g3`'s scene-camera calibration as `CalibrationData`, `source` `device`. Coefficients in OpenCV order `[k1, k2, p1, p2, k3]` as glassesTools builds `distCoeff`; the lens model reads the missing `k4..k6` as zero.
///
/// `resolution` is the size the calibration was made at; absent, it reads as 1920x1080 (live stream and recording both, §4.2.2, A2.1). `K` is not rescaled here: if the stream arrives at another size the registration stage scales `K` and tells the operator (`vision::CalibrationMismatch`); gaze stays in the calibration's own pixel space.
///
/// Refused, with the reason (the caller falls back): a missing or mistyped field, or a resolution that is not a whole positive size; a skew beyond `SKEW_EPSILON_PX`; anything `CalibrationData::checked` refuses (focal length outside 10 to 10 000 px or principal point outside the frame: a firmware layout this was not written for).
///
/// Not refused: a radial polynomial that turns over before the frame corner. The guide's example unit does (forward map peaks at pinhole radius 1.34, distorted 1.17, corners at 1.22), so refusing would refuse the reference unit. The forward projector stops at the turn (`camera::project`); the corner patches past distorted radius 1.17 (0.24 % of the frame) have no inverse and the undistorter returns a wrong point there, as over 0.15 % of the Neon's frame.
///
/// # Errors
///
/// The reason the block was refused, in words.
pub fn parse_recording_calibration(text: &str) -> Result<CalibrationData, String> {
    let rec: RecordingG3 = serde_json::from_str(text)
        .map_err(|e| format!("no usable scenecamera.camera-calibration: {e}"))?;
    let c = rec.scenecamera.camera_calibration;
    let (w, h) = match c.resolution {
        None => (SCENE_CAM_WIDTH_PX, SCENE_CAM_HEIGHT_PX),
        Some([rw, rh]) => {
            let whole = |v: f64| {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let px = v as u32;
                (v.fract() == 0.0 && (1.0..=16_384.0).contains(&v)).then_some(px)
            };
            whole(rw)
                .zip(whole(rh))
                .ok_or_else(|| format!("resolution {rw}x{rh} is not an image size"))?
        }
    };
    let [fx, fy] = c.focal_length;
    let [cx, cy] = c.principal_point;
    if c.skew.abs() > SKEW_EPSILON_PX || !c.skew.is_finite() {
        return Err(format!("skew {} px, which the lens model does not apply", c.skew));
    }
    if c.skew != 0.0 {
        log::info!("[tobii] recording.g3 skew {} px read as zero", c.skew);
    }
    let [k1, k2, k3] = c.radial_distortion;
    let [p1, p2] = c.tangential_distortion;
    let distortion_coefficients = vec![k1, k2, p1, p2, k3];

    // `K[0][1]` stays zero: skew was checked negligible, and a matrix carrying it would
    // disagree with the undistorter.
    let mut k = Matrix3::identity();
    k[(0, 0)] = fx;
    k[(1, 1)] = fy;
    k[(0, 2)] = cx;
    k[(1, 2)] = cy;
    CalibrationData {
        camera_matrix: k,
        distortion_coefficients,
        distortion_model: DistortionModel::BrownConrady,
        scene_camera_width_px: w,
        scene_camera_height_px: h,
        // Not measured on the G3 and absent from `recording.g3`; not a global-shutter claim: `0.0` makes `vision::RollingShutter` the identity, never a borrowed readout that would shear its corners.
        rolling_shutter_readout_s: 0.0,
        source: CalibrationSource::Device,
    }
    .checked()
}

/// The guide's example `recording.g3` (A1) with the listing's two typos fixed (comma for the colon after `"camera-calibration"`, a trailing comma after `eyecameras`); shared with the HTTP and probe tests.
#[cfg(test)]
pub(super) const GUIDE_EXAMPLE_RECORDING_G3: &str = r#"{
    "uuid": "03e9dfbf-83b8-45dd-8ee7-6fa28b0ba760",
    "name": "My First Recording",
    "version": 1,
    "duration": 12.767,
    "created": "2020-03-17T11:41:56.852577Z",
    "timezone": "Europe/Stockholm",
    "meta-folder": "meta",
    "scenecamera": {
        "file": "scenevideo.mp4",
        "camera-calibration": {
            "position": [0.0, 0.0, 0.0],
            "rotation": [
                [-0.999, 0.014, -0.0207],
                [-0.0139, -0.999, -0.0131],
                [-0.0209, -0.0128, 0.999]
            ],
            "focal-length": [917.21, 916.74],
            "skew": 0.0,
            "principal-point": [961.65, 514.30],
            "radial-distortion": [-0.0511, 0.0758, -0.0480],
            "tangential-distortion": [-0.000331, 0.00000810]
        },
        "snapshots": [{"file": "snap0.jpg", "time": 0.970396335}]
    },
    "eyecameras": {"file": "eyevideo.mp4"},
    "gaze": {"file": "gazedata.gz", "samples": 641, "valid-samples": 623},
    "events": {"file": "eventdata.gz"}
}"#;

#[cfg(test)]
mod tests {
    use super::*;

    /// K from focal length and principal point, and the five coefficients in OpenCV order.
    #[test]
    fn the_guides_example_parses_into_k_and_opencv_order() {
        let c = parse_recording_calibration(GUIDE_EXAMPLE_RECORDING_G3).unwrap();
        let k = c.camera_matrix;
        assert_eq!([k[(0, 0)], k[(0, 1)], k[(0, 2)]], [917.21, 0.0, 961.65]);
        assert_eq!([k[(1, 0)], k[(1, 1)], k[(1, 2)]], [0.0, 916.74, 514.30]);
        assert_eq!([k[(2, 0)], k[(2, 1)], k[(2, 2)]], [0.0, 0.0, 1.0]);
        assert_eq!(c.distortion_coefficients, vec![-0.0511, 0.0758, -0.000331, 0.0000081, -0.0480]);
        assert!(matches!(c.distortion_model, DistortionModel::BrownConrady));
        assert_eq!((c.scene_camera_width_px, c.scene_camera_height_px), (1920, 1080));
        assert_eq!(c.rolling_shutter_readout_s, 0.0);
        assert_eq!(c.source, CalibrationSource::Device);
        // The lens model acts: a pixel toward the top-left corner moves about 18 px (16 in x) where the spec default's zero coefficients leave it, and the forward model returns it.
        use crate::camera::lens::{distort_point, undistort_point};
        let raw = crate::camera::RawPx::new(200.0, 100.0);
        let u = undistort_point(raw, &k, &c.distortion_coefficients, &c.distortion_model);
        assert!(u.x < 190.0 && u.y < 95.0, "{u:?}");
        let (xn, yn) = ((u.x - k[(0, 2)]) / k[(0, 0)], (u.y - k[(1, 2)]) / k[(1, 1)]);
        let back = distort_point(xn, yn, &k, &c.distortion_coefficients, &c.distortion_model);
        assert!((back.x - raw.x).abs() < 0.05 && (back.y - raw.y).abs() < 0.05, "{back:?}");
    }

    /// A skew within the bound reads as zero; a stated resolution is recorded as the calibration's own size, `K` untouched (scaling is the registration stage's).
    #[test]
    fn a_negligible_skew_is_zero_and_a_stated_resolution_is_kept() {
        let text = GUIDE_EXAMPLE_RECORDING_G3
            .replace(r#""skew": 0.0"#, r#""skew": 0.3, "resolution": [1920, 1080]"#);
        let c = parse_recording_calibration(&text).unwrap();
        assert_eq!(c.camera_matrix[(0, 1)], 0.0);
        assert_eq!((c.scene_camera_width_px, c.scene_camera_height_px), (1920, 1080));

        let text = GUIDE_EXAMPLE_RECORDING_G3
            .replace(r#"[961.65, 514.30]"#, "[641.1, 342.9]")
            .replace(r#""skew": 0.0"#, r#""skew": 0.0, "resolution": [1280, 720]"#);
        let c = parse_recording_calibration(&text).unwrap();
        assert_eq!((c.scene_camera_width_px, c.scene_camera_height_px), (1280, 720));
        assert_eq!(c.camera_matrix[(0, 0)], 917.21);
    }

    /// Missing or garbled fields refuse the block, with a reason; nothing is half-read.
    #[test]
    fn missing_or_garbled_calibration_is_refused() {
        let with = |from: &str, to: &str| {
            let text = GUIDE_EXAMPLE_RECORDING_G3.replace(from, to);
            assert_ne!(text, GUIDE_EXAMPLE_RECORDING_G3, "fixture edit {from:?} did not apply");
            parse_recording_calibration(&text)
        };
        for (from, to, why) in [
            (r#""radial-distortion": [-0.0511, 0.0758, -0.0480],"#, "", "radial-distortion"),
            (r#"[-0.0511, 0.0758, -0.0480]"#, "[-0.0511, 0.0758]", "invalid length 2"),
            (r#""skew": 0.0,"#, "", "skew"),
            (r#"[917.21, 916.74]"#, r#""917.21""#, "invalid type"),
            (r#"[917.21, 916.74]"#, "[0.0, 916.74]", "focal length"),
            (r#"[961.65, 514.30]"#, "[961.65, 1514.30]", "principal point"),
            (r#""skew": 0.0"#, r#""skew": 0.9"#, "skew 0.9"),
            (r#""skew": 0.0"#, r#""skew": 0.0, "resolution": [1920.5, 1080]"#, "not an image size"),
            (r#""skew": 0.0"#, r#""skew": 0.0, "resolution": [960, 540]"#, "outside the 960x540 frame"),
            (r#""camera-calibration""#, r#""camera-calib""#, "camera-calibration"),
        ] {
            let err = with(from, to).expect_err(why);
            assert!(err.contains(why), "{why}: {err}");
        }
        assert!(parse_recording_calibration("not json").is_err());
        assert!(parse_recording_calibration(r#"{"scenecamera": {"file": null}}"#).is_err());
    }
}
