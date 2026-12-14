//! HTTP client for the Tobii Pro Glasses 3 web API: primarily WebSocket-RPC at `ws://<host>/websocket`, every element also served over HTTP at `/rest/<path>` (Developer Guide v1.6 §3.2). GazeDeck reads device identity (serial, firmware), the RTSP live URL (default `rtsp://<host>:8554/live/all`) and the unit's own scene-camera calibration from a recording.
//!
//! Calibration: the live scene stream is not rectified and `gaze2d` is normalised to that distorted frame (§4.2.2). Tobii writes each unit's calibration into every recording's `recording.g3` (`scenecamera.camera-calibration`: focal length, principal point, skew, three radial and two tangential coefficients), served as JSON (§4.5.1). No property returns it outside a recording, so a unit with an empty card runs on `tobii_g3_default_calibration`, unless gazedeck-app kept a copy.

use nalgebra::Matrix3;
use serde::Deserialize;

use crate::error::NetworkError;
use crate::device::Battery;
use crate::camera::{CalibrationData, CalibrationSource, DistortionModel};
use crate::trackers::tobii::recording_g3::parse_recording_calibration;
use crate::trackers::tobii::time_query::parse_system_time;

pub const DEFAULT_HTTP_PORT: u16 = 80;
pub const DEFAULT_RTSP_PORT: u16 = 8554;
pub const DEFAULT_RTSP_LIVE_PATH: &str = "/live/all";

/// REST-shim path for the configured gaze-frequency mode (Hz). Not verified against a device, so the probe records `None`; once confirmed, set `Some(...)` and the plumbing carries it to `configured_gaze_hz`.
const GAZE_FREQUENCY_REST_PATH: Option<&str> = None;

/// Scene-camera defaults from the Tobii Pro Glasses 3 datasheet: fx = fy = W / (2*tan(HFOV/2)), HFOV = 95 deg, about 880 px.
pub const SCENE_CAM_WIDTH_PX: u32 = 1920;
pub const SCENE_CAM_HEIGHT_PX: u32 = 1080;
const SCENE_CAM_FOCAL_PX: f64 = 880.0;

/// Recordings whose `created` is read to find the newest: this many from each end. The guide does not document the order (`g3pylib` reverses it to list newest first, so it is oldest first on its units); both ends find the newest under either order at the cost of at most twice this many round trips.
const NEWEST_FROM_EACH_END: usize = 8;

pub struct TobiiApiInfo {
    pub serial: Option<String>,
    pub firmware: Option<String>,
    /// Configured gaze-frequency mode in Hz (50 or 100); `None` when the REST path is unverified (`GAZE_FREQUENCY_REST_PATH`) or the device did not answer.
    pub gaze_frequency_hz: Option<u32>,
}

pub struct TobiiApiClient {
    base_url: String,
    http: reqwest::Client,
}

#[derive(Debug, Deserialize)]
struct JsonRpcResponse<T> {
    #[serde(default)]
    body: Option<T>,
}

impl TobiiApiClient {
    #[must_use] 
    pub fn new(address: &str, port: u16) -> Self {
        Self {
            base_url: format!("http://{address}:{port}"),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(3))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }

    #[must_use] 
    pub fn rtsp_url(&self, address: &str) -> String {
        format!("rtsp://{address}:{DEFAULT_RTSP_PORT}{DEFAULT_RTSP_LIVE_PATH}")
    }

    /// Fetch device identity; both fields best-effort (errors become `None`) so a partly unreachable device still shows in the picker.
    pub async fn info(&self) -> Result<TobiiApiInfo, NetworkError> {
        // Over HTTP every property is at `/rest/<object>.<property>` (§3.4): a dot before the property, a slash only between objects (`system/version` would name a nonexistent child). Concurrent: each GET may wait the client's 3 s.
        let (serial_res, firmware_res) = tokio::join!(
            self.rest_string("system.recording-unit-serial"),
            self.rest_string("system.version"),
        );

        let (serial, firmware) = match (serial_res, firmware_res) {
            (Err(e), Err(_)) => return Err(e),
            (serial_res, firmware_res) => (serial_res.ok(), firmware_res.ok()),
        };

        // Best-effort: no answer (or an unverified path) yields `None`, never an error.
        let gaze_frequency_hz = match GAZE_FREQUENCY_REST_PATH {
            Some(path) => self
                .rest_text(path)
                .await
                .ok()
                .and_then(|text| parse_gaze_frequency_response(&text)),
            None => None,
        };

        Ok(TobiiApiInfo {
            serial,
            firmware,
            gaze_frequency_hz,
        })
    }

    /// The attached head unit's serial (`system.head-unit-serial`): the camera the unit's calibration belongs to. Best-effort: `None` when unanswered or empty. Only the probe asks, joined with [`Self::info`], so a discovery ping or activation never waits for it.
    pub async fn head_unit_serial(&self) -> Option<String> {
        let text = self.rest_string("system.head-unit-serial").await.ok()?;
        parse_head_unit_serial(&text, false)
    }

    /// The recording unit's battery (`system/battery.level`, a fraction 0..1, and `.charging`, a bool), read together. Best-effort: `None` when the level did not answer or is outside 0..=1; a failed charging read leaves `charging: None`. Scale untested on hardware: [`Self::battery_level_text`] is logged once per activation for the human test.
    pub async fn battery(&self) -> Option<Battery> {
        let (level, charging) = tokio::join!(
            self.battery_level_text(),
            self.rest_string("system/battery.charging"),
        );
        let charging = charging.ok().and_then(|c| c.trim().parse::<bool>().ok());
        Battery::from_pct(parse_battery_fraction(&level.ok()?)? * 100.0, charging)
    }

    /// `system/battery.level` as the unit sent it.
    pub(crate) async fn battery_level_text(&self) -> Result<String, NetworkError> {
        self.rest_string("system/battery.level").await
    }

    /// `system.time`: the unit's UTC wall clock, RFC 3339 with decimal seconds (§4.6), read by the clock probe between two host stamps. Never written: GazeDeck measures clocks, it does not move them.
    pub async fn system_time(&self) -> Result<String, NetworkError> {
        self.rest_string("system.time").await
    }

    /// The unit's scene-camera calibration from the newest recording on its SD card (§4.5.1): list `recordings` children, take the newest by `created`, GET its `http-path`, then GET that path off the web root (`recording.g3` as JSON, no suffix, as `g3pylib` does).
    ///
    /// `Ok(None)` for an empty card, the one case a recording fixes, so the operator message can say so. The recording's head unit is a separate read ([`Self::recording_head_unit`]) so its failure never costs the calibration.
    ///
    /// # Errors
    ///
    /// A failed request, an unexpected listing shape, or a block [`parse_recording_calibration`] refuses.
    pub async fn scene_camera_calibration(&self) -> Result<Option<CardCalibration>, NetworkError> {
        let listing = self.rest_text("recordings").await?;
        let children = parse_children(&listing)
            .ok_or_else(|| NetworkError::Payload("GET /rest/recordings: no children list".into()))?;
        let Some(uuid) = self.newest_recording(&children).await else {
            return Ok(None);
        };
        let http_path = self.rest_string(&format!("recordings/{uuid}.http-path")).await?;
        let url = format!("{}/{}", self.base_url, http_path.trim_start_matches('/'));
        let text = self.get_text(url.clone()).await?;
        let calibration = parse_recording_calibration(&text)
            .map_err(|why| NetworkError::Payload(format!("GET {url}: {why}")))?;
        Ok(Some(CardCalibration { calibration, recording: uuid.to_string(), http_path }))
    }

    /// The head unit the recording of `card` was made with: its `meta/HuSerial` file (read by glassesTools' G3 import), else the recording's `meta-lookup` action (a base64 value). Best-effort: `None` when neither answers with a serial.
    pub async fn recording_head_unit(&self, card: &CardCalibration) -> Option<String> {
        let file = format!("{}/{}/meta/HuSerial", self.base_url, card.http_path.trim_matches('/'));
        if let Some(serial) = self.get_text(file).await.ok().and_then(|t| parse_head_unit_serial(&t, false)) {
            return Some(serial);
        }
        let action = format!("{}/rest/recordings/{}!meta-lookup", self.base_url, card.recording);
        let resp = self.http.post(&action).json(&["HuSerial"]).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        parse_head_unit_serial(&resp.text().await.ok()?, true)
    }

    /// The newest by `created` (UTC, §4.7) of the first and last [`NEWEST_FROM_EACH_END`] children; an unreadable `created` is skipped, if none the last listed.
    async fn newest_recording<'a>(&self, children: &'a [String]) -> Option<&'a str> {
        let n = NEWEST_FROM_EACH_END;
        let head = &children[..children.len().min(n)];
        let tail = &children[children.len().saturating_sub(n).max(head.len())..];
        let mut newest: Option<(f64, &str)> = None;
        for uuid in head.iter().chain(tail) {
            let Ok(text) = self.rest_string(&format!("recordings/{uuid}.created")).await else {
                continue;
            };
            let Ok(created) = parse_system_time(&text) else { continue };
            if newest.is_none_or(|(t, _)| created > t) {
                newest = Some((created, uuid));
            }
        }
        newest.map(|(_, uuid)| uuid).or_else(|| children.last().map(String::as_str))
    }

    async fn rest_string(&self, path: &str) -> Result<String, NetworkError> {
        let url = format!("{}/rest/{}", self.base_url, path);
        let text = self.rest_text(path).await?;
        let value: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| NetworkError::Json { context: format!("GET {url}: parse"), source: e })?;
        parse_rest_value(value).ok_or_else(|| NetworkError::Payload(format!("GET {url}: empty body")))
    }

    async fn rest_text(&self, path: &str) -> Result<String, NetworkError> {
        self.get_text(format!("{}/rest/{}", self.base_url, path)).await
    }

    async fn get_text(&self, url: String) -> Result<String, NetworkError> {
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(NetworkError::http(format!("GET {url}")))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(NetworkError::HttpStatus { url, status });
        }
        resp.text()
            .await
            .map_err(NetworkError::http(format!("GET {url}: read")))
    }
}

/// A calibration read from the card's newest recording, and which recording it was.
#[derive(Debug, Clone)]
pub struct CardCalibration {
    pub calibration: CalibrationData,
    /// The recording's uuid, for its `meta-lookup` action.
    pub recording: String,
    /// The recording's `http-path` (`/recordings/<uuid>`), the folder its files are under.
    pub http_path: String,
}

/// A head-unit serial from a reply: raw text or a JSON string (bare or in the WebSocket `{"body": ...}` envelope), trimmed. `base64`: the `meta-lookup` value, base64-decoded as `g3pylib` does; a value not decoding to printable ASCII is taken as is. `None` when empty or not text.
#[must_use]
pub fn parse_head_unit_serial(text: &str, base64: bool) -> Option<String> {
    let text = text.trim();
    let value = match serde_json::from_str::<serde_json::Value>(text) {
        Ok(serde_json::Value::String(s)) => s,
        Ok(v @ serde_json::Value::Object(_)) => match parse_rest_value(v)? {
            s if s.starts_with('{') || s.starts_with('[') => return None,
            s => s,
        },
        Ok(serde_json::Value::Null | serde_json::Value::Array(_) | serde_json::Value::Bool(_)) => return None,
        _ => text.to_string(),
    };
    let mut value = value.trim().to_string();
    if base64 {
        use base64::Engine as _;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(value.as_bytes())
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_graphic()));
        if let Some(decoded) = decoded {
            value = decoded;
        }
    }
    (!value.is_empty() && value.chars().all(|c| c.is_ascii_graphic() || c == ' ')).then_some(value)
}

/// Two head-unit serials name one unit: trimmed, ASCII case ignored (the REST API answers in capitals, a file may not).
#[must_use]
pub fn same_head_unit(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// The `recordings` children: the uuid list a GET answers with (`{"children": [...]}`),
/// bare or in the WebSocket `{"body": ...}` envelope. `None` otherwise.
fn parse_children(text: &str) -> Option<Vec<String>> {
    let mut value: serde_json::Value = serde_json::from_str(text).ok()?;
    if let Some(body) = value.get_mut("body") {
        value = body.take();
    }
    value
        .get("children")?
        .as_array()?
        .iter()
        .map(|c| c.as_str().map(str::to_owned))
        .collect()
}

/// A property GET's value: the REST shim answers with the value itself (§3.4.1), the WebSocket wraps it as `{"body": ...}`; accept both. A string is returned as is, other values as JSON text, `null` or missing body as `None`.
fn parse_rest_value(value: serde_json::Value) -> Option<String> {
    let inner = match value {
        serde_json::Value::Object(mut map) => map.remove("body")?,
        other => other,
    };
    match inner {
        serde_json::Value::String(s) => Some(s),
        serde_json::Value::Null => None,
        other => Some(other.to_string()),
    }
}

/// A `system/battery.level` value as a fraction in 0..=1; anything else (a percent-scale number
/// above 1, a non-number) `None`.
pub(super) fn parse_battery_fraction(text: &str) -> Option<f64> {
    let f = text.trim().parse::<f64>().ok()?;
    (f.is_finite() && (0.0..=1.0).contains(&f)).then_some(f)
}

/// Parse a REST-shim settings response (`{"body": <value>}`) into Hz: integer, integral float and numeric string bodies; anything else `None`.
#[must_use]
pub fn parse_gaze_frequency_response(text: &str) -> Option<u32> {
    let resp: JsonRpcResponse<serde_json::Value> = serde_json::from_str(text).ok()?;
    match resp.body? {
        serde_json::Value::Number(n) => {
            if let Some(v) = n.as_u64() {
                u32::try_from(v).ok()
            } else {
                // Integral floats only: 99.9 Hz is not a G3 mode, it is noise.
                n.as_f64()
                    .filter(|f| f.fract() == 0.0 && *f >= 0.0 && *f <= f64::from(u32::MAX))
                    .map(|f| f as u32)
            }
        }
        serde_json::Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Datasheet scene-camera intrinsics for the G3, the fallback when the unit's own calibration could not be read. A guess, wrong in two known ways: a unit's focal length and principal point differ (the guide's example: f about 917 px, cy about 514), and distortion is taken as zero though the stream is not rectified. `source` is `spec_default`.
#[must_use]
pub fn tobii_g3_default_calibration() -> CalibrationData {
    let mut k = Matrix3::identity();
    k[(0, 0)] = SCENE_CAM_FOCAL_PX;
    k[(1, 1)] = SCENE_CAM_FOCAL_PX;
    k[(0, 2)] = f64::from(SCENE_CAM_WIDTH_PX) * 0.5;
    k[(1, 2)] = f64::from(SCENE_CAM_HEIGHT_PX) * 0.5;

    CalibrationData {
        camera_matrix: k,
        distortion_coefficients: vec![0.0; 5],
        distortion_model: DistortionModel::BrownConrady,
        scene_camera_width_px: SCENE_CAM_WIDTH_PX,
        scene_camera_height_px: SCENE_CAM_HEIGHT_PX,
        // Not measured on the G3, and not a global-shutter claim: `0.0` makes `vision::RollingShutter` the identity, so the G3 registers without a borrowed readout that would shear its corners.
        rolling_shutter_readout_s: 0.0,
        source: CalibrationSource::SpecDefault,
    }
}

#[cfg(test)]
#[path = "http_api_tests.rs"]
mod tests;
