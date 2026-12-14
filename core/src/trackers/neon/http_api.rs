/// HTTP client for the Pupil Labs Realtime API (Neon Companion, default port 8080): `GET /api/status` (phone info, sensors, hardware) and `GET /calibration.bin` (camera matrix, distortion). Streaming runs over RTSP via the sensor URLs in the status response.
use reqwest::Client;
use serde::Deserialize;
use nalgebra::Matrix3;
use crate::error::NetworkError;
use crate::camera::CalibrationData;
use crate::device::Battery;

/// Neon scene-camera resolution: fixed 1600x1200 @ 30 Hz (no resolution control; the factory intrinsics are defined on this image).
pub const NEON_SCENE_WIDTH_PX: u32 = 1600;
pub const NEON_SCENE_HEIGHT_PX: u32 = 1200;
/// Rolling-shutter readout of the Neon scene camera: 25 ms first row to last. A camera property travelling with the intrinsics in [`crate::camera::CalibrationData`], recorded per device.
///
/// Measured, no vendor publishes it: the value minimising the planar-PnP reprojection residual over over-determined frames. Per-frame argmin concentrates at 0.75-0.9 (n = 167 high-motion frames, mean 0.783, p25/p50 0.75), independent of motion direction and magnitude. Correcting by it takes mean residual 1.392 px to 0.706 px and acceptance at the strict 2.0 px ceiling from 74.9 % to 95.1 %. Stored in seconds, not that fraction: a sensor drops frame rate with blanking, not a slower line clock.
pub const NEON_SCENE_ROLLING_SHUTTER_READOUT_S: f64 = 0.025;


#[derive(Debug, Deserialize)]
struct StatusComponent {
    model: String,
    data: serde_json::Value,
}

#[derive(Debug, Deserialize)]
struct StatusResponse {
    result: Vec<StatusComponent>,
}

#[derive(Debug, Deserialize)]
struct PhoneData {
    #[serde(default)]
    device_id: Option<String>,
    #[serde(default)]
    device_name: Option<String>,
    /// TCP port of the Companion's Time Echo service; absent on versions that predate it.
    #[serde(default)]
    time_echo_port: Option<u16>,
    /// Phone charge in percent (`Phone.battery_level`), held as any JSON value and range-checked afterwards ([`phone_battery`]): a float, a string or Android's -1 must never fail this parse, which also carries the identity and the Time Echo port.
    #[serde(default)]
    battery_level: Option<serde_json::Value>,
}

/// `battery_level` as a [`Battery`]: a JSON number in 0..=100, rounded; anything else `None`. No charging state is reported.
fn phone_battery(level: Option<&serde_json::Value>) -> Option<Battery> {
    Battery::from_pct(level?.as_f64()?, None)
}

#[derive(Debug, Clone, Deserialize)]
struct SensorData {
    #[serde(default)]
    sensor: String,
    #[serde(default)]
    conn_type: String,
    #[serde(default)]
    connected: bool,
    #[serde(default)]
    ip: Option<String>,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    params: Option<String>,
    #[serde(default)]
    protocol: Option<String>,
}


pub struct ApiInfo {
    pub phone_name: Option<String>,
    pub phone_id: Option<String>,
    /// The phone's battery, `None` when the Companion did not report a usable level.
    pub battery: Option<Battery>,
}

#[derive(Debug, Clone)]
pub struct SensorInfo {
    pub name: String,
    pub conn_type: String,
    pub connected: bool,
    pub url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DeviceStatus {
    pub rtsp_port: u16,
    pub sensors: Vec<SensorInfo>,
    /// `Phone.time_echo_port`, when advertised; the driver measures the device-host clock offset against it.
    pub time_echo_port: Option<u16>,
}


pub struct PupilApiClient {
    client: Client,
    base_url: String,
}

impl PupilApiClient {
    #[must_use] 
    pub fn new(address: &str, port: u16) -> Self {
        Self {
            client: Client::builder()
                .timeout(std::time::Duration::from_secs(5))
                .build()
                .unwrap_or_default(),
            base_url: format!("http://{address}:{port}"),
        }
    }

    /// Fetch device info from GET /api/status: `phone_name` and `phone_id` from the Phone component.
    pub async fn info(&self) -> Result<ApiInfo, NetworkError> {
        let url = format!("{}/api/status", self.base_url);
        let resp: StatusResponse = self.client
            .get(&url)
            .send()
            .await
            .map_err(NetworkError::http("HTTP request failed"))?
            .json()
            .await
            .map_err(NetworkError::http("JSON parse failed"))?;

        for component in &resp.result {
            if component.model == "Phone" {
                if let Ok(phone) = serde_json::from_value::<PhoneData>(component.data.clone()) {
                    return Ok(ApiInfo {
                        battery: phone_battery(phone.battery_level.as_ref()),
                        phone_name: phone.device_name,
                        phone_id: phone.device_id,
                    });
                }
            }
        }

        // No Phone component: the device responded but has no phone info.
        Ok(ApiInfo {
            phone_name: None,
            phone_id: None,
            battery: None,
        })
    }

    /// Fetch device status including sensor stream URLs and RTSP port.
    pub async fn status(&self) -> Result<DeviceStatus, NetworkError> {
        let url = format!("{}/api/status", self.base_url);
        let resp: StatusResponse = self.client
            .get(&url)
            .send()
            .await
            .map_err(NetworkError::http("HTTP request failed"))?
            .json()
            .await
            .map_err(NetworkError::http("JSON parse failed"))?;

        let mut sensors = Vec::new();
        let mut rtsp_port: u16 = 8086; // default fallback
        let mut time_echo_port: Option<u16> = None;

        for component in &resp.result {
            if component.model == "Phone" {
                if let Ok(phone) = serde_json::from_value::<PhoneData>(component.data.clone()) {
                    time_echo_port = phone.time_echo_port;
                }
            } else if component.model == "Sensor" {
                if let Ok(s) = serde_json::from_value::<SensorData>(component.data.clone()) {
                    if s.connected && s.conn_type == "DIRECT" {
                        if let Some(p) = s.port {
                            rtsp_port = p;
                        }
                    }

                    let url = if s.connected {
                        match (&s.ip, s.port, &s.params) {
                            (Some(ip), Some(port), Some(params)) => {
                                let proto = s.protocol.as_deref().unwrap_or("rtsp");
                                Some(format!("{proto}://{ip}:{port}/?{params}"))
                            }
                            _ => None,
                        }
                    } else {
                        None
                    };

                    sensors.push(SensorInfo {
                        name: s.sensor,
                        conn_type: s.conn_type,
                        connected: s.connected,
                        url,
                    });
                }
            }
        }

        // Fallback: if no sensors discovered, assume standard Neon set
        if sensors.is_empty() {
            sensors = vec![
                SensorInfo { name: "gaze".into(), conn_type: "DIRECT".into(), connected: false, url: None },
                SensorInfo { name: "imu".into(), conn_type: "DIRECT".into(), connected: false, url: None },
                SensorInfo { name: "world".into(), conn_type: "DIRECT".into(), connected: false, url: None },
            ];
        }

        Ok(DeviceStatus { rtsp_port, sensors, time_echo_port })
    }

    /// Fetch calibration data from GET /calibration.bin. Layout: see `parse_binary_calibration`.
    pub async fn calibration(&self) -> Result<CalibrationData, NetworkError> {
        // Every failure is an Err, never a silent identity fallback: identity intrinsics make undistortion/PnP/projection produce plausible garbage. The caller decides (the Neon probe refuses the device).
        let bin_url = format!("{}/calibration.bin", self.base_url);
        let resp = self
            .client
            .get(&bin_url)
            .send()
            .await
            .map_err(NetworkError::http(format!("GET {bin_url} failed")))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(NetworkError::HttpStatus { url: bin_url, status });
        }
        let data = resp
            .bytes()
            .await
            .map_err(NetworkError::http(format!("reading {bin_url} body failed")))?;
        let calib = parse_binary_calibration(&data).map_err(|reason| {
            NetworkError::Payload(format!("calibration.bin refused ({} bytes): {reason}", data.len()))
        })?;
        log::info!("[neon control_api] Parsed binary calibration ({} bytes): fx={:.1} fy={:.1} cx={:.1} cy={:.1}",
            data.len(),
            calib.camera_matrix[(0,0)], calib.camera_matrix[(1,1)],
            calib.camera_matrix[(0,2)], calib.camera_matrix[(1,2)]);
        Ok(calib)
    }
}


/// Parse the Neon binary calibration blob (little-endian NumPy structured array): 0 version (u8), 1 serial (6 B ASCII), 7 `scene_camera_matrix` (9 × f64, row-major 3×3), 79 `scene_distortion_coefficients` (8 × f64), 143 extrinsics (16 × f64, skipped), 271 right camera onward (skipped), then CRC.
pub(crate) fn parse_binary_calibration(data: &[u8]) -> Result<CalibrationData, String> {
    // Minimum size: 1 + 6 + 72 + 64 = 143 bytes.
    if data.len() < 143 {
        return Err(format!("{} bytes, fewer than 143", data.len()));
    }

    let read_f64 = |offset: usize| -> f64 {
        if offset + 8 <= data.len() {
            f64::from_le_bytes([
                data[offset], data[offset+1], data[offset+2], data[offset+3],
                data[offset+4], data[offset+5], data[offset+6], data[offset+7],
            ])
        } else {
            0.0
        }
    };

    let base = 7;
    let camera_matrix = Matrix3::new(
        read_f64(base),      read_f64(base + 8),  read_f64(base + 16),
        read_f64(base + 24), read_f64(base + 32), read_f64(base + 40),
        read_f64(base + 48), read_f64(base + 56), read_f64(base + 64),
    );

    let dist_base = 79;
    let distortion_coefficients: Vec<f64> = (0..8)
        .map(|i| read_f64(dist_base + i * 8))
        .collect();

    // scene_extrinsics (4×4 at offset 143) is the IMU-to-camera transform, ignored.

    // The scene camera is 1600×1200 with no resolution setting. Deriving it from the principal point is wrong on real hardware (cx ≈ 829.8, so 2·cx = 1660) and skewed the pixel-normalised gaze by several percent.
    let (w, h) = (NEON_SCENE_WIDTH_PX, NEON_SCENE_HEIGHT_PX);
    let calib = CalibrationData {
        camera_matrix,
        distortion_coefficients,
        distortion_model: crate::camera::DistortionModel::BrownConrady,
        scene_camera_width_px: w,
        scene_camera_height_px: h,
        rolling_shutter_readout_s: NEON_SCENE_ROLLING_SHUTTER_READOUT_S,
        source: crate::camera::CalibrationSource::Device,
    }
    .checked()?;

    // Off-centre but inside the frame: maybe a changed blob layout (firmware), maybe the unit (real ones sit ~30 px off): warn, don't fail. After `checked`, so cx/cy are finite.
    let cx = calib.camera_matrix[(0, 2)];
    let cy = calib.camera_matrix[(1, 2)];
    if (cx - f64::from(w) / 2.0).abs() > f64::from(w) * 0.1
        || (cy - f64::from(h) / 2.0).abs() > f64::from(h) * 0.1
    {
        log::warn!(
            "[neon control_api] Principal point ({cx:.1}, {cy:.1}) is far from the centre of the \
             expected {w}×{h} scene image; verify the calibration.bin layout"
        );
    }
    Ok(calib)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Builds the minimal 143-byte blob: version + serial + row-major camera matrix + 8 zero distortion coefficients.
    pub(crate) fn calib_blob(fx: f64, fy: f64, cx: f64, cy: f64) -> Vec<u8> {
        let mut buf = vec![0u8; 143];
        buf[0] = 1;
        buf[1..7].copy_from_slice(b"NEON01");
        let m = [fx, 0.0, cx, 0.0, fy, cy, 0.0, 0.0, 1.0];
        for (i, v) in m.iter().enumerate() {
            let off = 7 + i * 8;
            buf[off..off + 8].copy_from_slice(&v.to_le_bytes());
        }
        buf
    }

    #[test]
    fn parse_calibration_extracts_intrinsics_and_resolution() {
        let blob = calib_blob(800.0, 800.0, 640.0, 480.0);
        let calib = parse_binary_calibration(&blob).expect("parse");
        assert!((calib.camera_matrix[(0, 0)] - 800.0).abs() < 1e-9);
        assert!((calib.camera_matrix[(1, 1)] - 800.0).abs() < 1e-9);
        assert!((calib.camera_matrix[(0, 2)] - 640.0).abs() < 1e-9);
        assert!((calib.camera_matrix[(1, 2)] - 480.0).abs() < 1e-9);
        // Scene resolution is the fixed 1600×1200, never derived from the principal point.
        assert_eq!(calib.scene_camera_width_px, NEON_SCENE_WIDTH_PX);
        assert_eq!(calib.scene_camera_height_px, NEON_SCENE_HEIGHT_PX);
        assert_eq!(calib.distortion_coefficients.len(), 8);
        assert!(calib.distortion_coefficients.iter().all(|&v| v == 0.0));
    }

    #[test]
    fn parse_calibration_rejects_unreasonable_focals() {
        // fx below 10 trips the sanity check (real cameras are 100-5000).
        assert!(parse_binary_calibration(&calib_blob(5.0, 5.0, 320.0, 240.0)).is_err());
        // fx above 10000 also rejected
        assert!(parse_binary_calibration(&calib_blob(20_000.0, 20_000.0, 320.0, 240.0)).is_err());
    }

    #[test]
    fn parse_calibration_rejects_short_blob() {
        assert!(parse_binary_calibration(&[]).is_err());
        assert!(parse_binary_calibration(&[0u8; 50]).is_err());
        assert!(parse_binary_calibration(&[0u8; 142]).is_err()); // 1 short of minimum
    }

    /// The 4×4 IMU-to-camera extrinsics block (offset 143..271) is ignored; parse must still succeed without it.
    #[test]
    fn parse_calibration_succeeds_without_extrinsics_block() {
        let blob = calib_blob(800.0, 800.0, 640.0, 480.0);
        let calib = parse_binary_calibration(&blob).unwrap();
        assert!((calib.camera_matrix[(0, 0)] - 800.0).abs() < 1e-9);
        assert_eq!(calib.scene_camera_width_px, NEON_SCENE_WIDTH_PX);
    }

    /// Real intrinsics have an off-centre principal point (cx ≈ 829.8, cy ≈ 607.0 on 1600×1200); the parser must report the true sensor resolution, not 2·cx = 1660×1214.
    #[test]
    fn parse_calibration_reports_true_resolution_for_off_centre_principal_point() {
        let blob = calib_blob(892.1746, 891.4721, 829.7903, 606.9966);
        let calib = parse_binary_calibration(&blob).expect("parse");
        assert_eq!(calib.scene_camera_width_px, 1600);
        assert_eq!(calib.scene_camera_height_px, 1200);
    }

    /// A non-finite value anywhere the parser reads is refused, naming the entry, before it can reach the manifest as `null`; the committed fuzz seed too.
    #[test]
    fn parse_calibration_refuses_non_finite_values() {
        let cases = [
            (79, f64::NAN, ["distortion", "[0]"]),
            (23, f64::NAN, ["camera matrix", "K[0][2]"]),
            (39, f64::INFINITY, ["camera matrix", "K[1][1]"]),
            (15, f64::NAN, ["camera matrix", "K[0][1]"]),
        ];
        for (offset, value, words) in cases {
            let mut blob = calib_blob(892.17, 891.47, 829.79, 606.99);
            blob[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
            let reason = parse_binary_calibration(&blob).expect_err(&format!("offset {offset}"));
            for word in words {
                assert!(reason.contains(word), "offset {offset}: {reason}");
            }
        }
        let seed = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../fuzz/seeds/neon_calibration/reject_nan_cx");
        let seed = std::fs::read(&seed).unwrap_or_else(|e| panic!("{}: {e}", seed.display()));
        assert!(parse_binary_calibration(&seed).is_err());
    }

    /// Outside the 1600x1200 frame refuses; off-centre inside it warns once; centred is silent.
    #[test]
    fn parse_calibration_refuses_principal_point_outside_frame() {
        for (cx, cy) in [(1700.0, 600.0), (800.0, -5.0)] {
            let reason = parse_binary_calibration(&calib_blob(892.0, 892.0, cx, cy)).expect_err("outside");
            assert!(reason.contains("principal point"), "{reason}");
        }
        for ((cx, cy), warns) in [((1000.0, 700.0), 1), ((800.0, 600.0), 0)] {
            let (parsed, records) = crate::logging::capture_log(|| {
                parse_binary_calibration(&calib_blob(892.0, 892.0, cx, cy))
            });
            assert!(parsed.is_ok(), "({cx}, {cy}): {parsed:?}");
            let n = records
                .iter()
                .filter(|(level, text)| *level == log::Level::Warn && text.contains("Principal point"))
                .count();
            assert_eq!(n, warns, "({cx}, {cy}): {records:?}");
        }
    }
}
