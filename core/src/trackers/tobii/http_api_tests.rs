use super::*;
use crate::trackers::tobii::recording_g3::GUIDE_EXAMPLE_RECORDING_G3;
use crate::trackers::tobii::tests::mock_unit;

#[test]
fn default_calibration_has_spec_intrinsics() {
    let c = tobii_g3_default_calibration();
    assert_eq!(c.scene_camera_width_px, 1920);
    assert_eq!(c.scene_camera_height_px, 1080);
    assert!((c.camera_matrix[(0, 0)] - 880.0).abs() < 1e-9);
    assert!((c.camera_matrix[(1, 1)] - 880.0).abs() < 1e-9);
    assert!((c.camera_matrix[(0, 2)] - 960.0).abs() < 1e-9);
    assert!((c.camera_matrix[(1, 2)] - 540.0).abs() < 1e-9);
    assert!(c.distortion_coefficients.iter().all(|&v| v == 0.0));
    assert_eq!(c.source, CalibrationSource::SpecDefault);
    assert!(c.checked().is_ok(), "the datasheet default must pass the plausibility check");
}

/// The object listing reads bare or enveloped; anything else is `None`.
#[test]
fn recordings_children_are_read_bare_or_enveloped() {
    let bare = r#"{"name":"recordings","children":["a","b"],"properties":[]}"#;
    assert_eq!(parse_children(bare), Some(vec!["a".into(), "b".into()]));
    assert_eq!(parse_children(r#"{"body":{"children":[]}}"#), Some(vec![]));
    assert_eq!(parse_children(r#"{"children":[1]}"#), None);
    assert_eq!(parse_children(r#""recordings""#), None);
    assert_eq!(parse_children("not json"), None);
}

/// The whole §4.5.1 walk against a stand-in: listing, `created` to find the newest (listed first here, against `g3pylib`'s order), `http-path`, `recording.g3` off the root.
#[tokio::test]
async fn the_newest_recordings_calibration_is_read_over_http() {
    let (old, new) = ("0b5aaf39-1407-4a2b-825c-a12914ab1783", "04c097a3-eaf1-454f-b541-488920974c0e");
    let routes = vec![
        ("/rest/recordings".to_string(), format!(r#"{{"name":"recordings","children":["{new}","{old}"]}}"#)),
        (format!("/rest/recordings/{old}.created"), r#""2020-03-17T11:41:56.852577Z""#.to_string()),
        (format!("/rest/recordings/{new}.created"), r#""2021-01-02T08:00:00Z""#.to_string()),
        (format!("/rest/recordings/{old}.http-path"), format!(r#""/recordings/{old}""#)),
        (format!("/rest/recordings/{new}.http-path"), format!(r#""/recordings/{new}""#)),
        (format!("/recordings/{old}"), GUIDE_EXAMPLE_RECORDING_G3.replace("917.21", "880.0")),
        (format!("/recordings/{new}"), GUIDE_EXAMPLE_RECORDING_G3.to_string()),
    ];
    let port = mock_unit(routes).await;
    let c = TobiiApiClient::new("127.0.0.1", port).scene_camera_calibration().await.unwrap().unwrap().calibration;
    assert_eq!(c.camera_matrix[(0, 0)], 917.21, "the newer recording's calibration");
    assert_eq!(c.source, CalibrationSource::Device);
}

/// Thirty recordings, newest first or last: either order finds it, reading `created` at the two ends only.
#[tokio::test]
async fn a_long_listing_is_searched_at_both_ends() {
    for newest_first in [true, false] {
        let mut ids: Vec<String> = (0..30).map(|i| format!("rec-{i:02}")).collect();
        if newest_first {
            ids.reverse();
        }
        let mut routes = vec![(
            "/rest/recordings".to_string(),
            serde_json::json!({ "children": ids }).to_string(),
        )];
        for i in 0..30 {
            let id = format!("rec-{i:02}");
            routes.push((format!("/rest/recordings/{id}.created"), format!(r#""2021-01-01T00:00:{i:02}Z""#)));
            routes.push((format!("/rest/recordings/{id}.http-path"), format!(r#""/recordings/{id}""#)));
            let focal = if i == 29 { "917.21" } else { "880.0" };
            routes.push((format!("/recordings/{id}"), GUIDE_EXAMPLE_RECORDING_G3.replace("917.21", focal)));
        }
        let port = mock_unit(routes).await;
        let c = TobiiApiClient::new("127.0.0.1", port).scene_camera_calibration().await.unwrap().unwrap().calibration;
        assert_eq!(c.camera_matrix[(0, 0)], 917.21, "newest first: {newest_first}");
    }
}

/// An empty card is nothing to read, not an error: the probe falls back (the one case a recording fixes).
#[tokio::test]
async fn an_empty_card_is_nothing_to_read() {
    let port = mock_unit(vec![("/rest/recordings".to_string(), r#"{"children":[]}"#.to_string())]).await;
    let read = TobiiApiClient::new("127.0.0.1", port).scene_camera_calibration().await.unwrap();
    assert!(read.is_none());
}

/// The guide's bare value and the WebSocket envelope read alike; an absent or null body is nothing, not the text "null".
#[test]
fn rest_values_are_read_bare_or_enveloped() {
    let v = |s: &str| parse_rest_value(serde_json::from_str(s).unwrap());
    assert_eq!(v(r#""2020-07-16T07:56:04.089725Z""#).as_deref(), Some("2020-07-16T07:56:04.089725Z"));
    assert_eq!(v(r#"{"body":"TG03B-080200004381"}"#).as_deref(), Some("TG03B-080200004381"));
    assert_eq!(v(r#"{"body":100}"#).as_deref(), Some("100"));
    assert_eq!(v("null"), None);
    assert_eq!(v(r#"{"body":null}"#), None);
    assert_eq!(v(r#"{"id":3}"#), None);
}

#[test]
fn rtsp_url_uses_defaults() {
    let c = TobiiApiClient::new("192.168.1.42", DEFAULT_HTTP_PORT);
    assert_eq!(
        c.rtsp_url("192.168.1.42"),
        "rtsp://192.168.1.42:8554/live/all"
    );
}

#[test]
fn gaze_frequency_parses_integer_body() {
    assert_eq!(parse_gaze_frequency_response(r#"{"body": 100}"#), Some(100));
    assert_eq!(parse_gaze_frequency_response(r#"{"body": 50}"#), Some(50));
}

#[test]
fn gaze_frequency_parses_integral_float_and_string_bodies() {
    assert_eq!(parse_gaze_frequency_response(r#"{"body": 100.0}"#), Some(100));
    assert_eq!(parse_gaze_frequency_response(r#"{"body": "50"}"#), Some(50));
}

#[test]
fn gaze_frequency_rejects_non_numeric_bodies() {
    assert_eq!(parse_gaze_frequency_response(r#"{"body": null}"#), None);
    assert_eq!(parse_gaze_frequency_response(r#"{"body": "fast"}"#), None);
    assert_eq!(parse_gaze_frequency_response(r#"{"body": 99.9}"#), None);
    assert_eq!(parse_gaze_frequency_response(r#"{"body": -50}"#), None);
    assert_eq!(parse_gaze_frequency_response(r#"{"body": [100]}"#), None);
    assert_eq!(parse_gaze_frequency_response(r"{}"), None);
    assert_eq!(parse_gaze_frequency_response("not json"), None);
}

#[test]
fn gaze_frequency_rest_path_is_unverified_and_off() {
    // Guard: the settings resource is unverified on a device; enabling needs a documented path.
    assert!(GAZE_FREQUENCY_REST_PATH.is_none());
}

/// Properties are `<object>.<property>` (§3.4.1): a stand-in serving only that form yields serial and firmware.
#[tokio::test]
async fn identity_is_read_from_the_dotted_property_paths() {
    let port = mock_unit(vec![
        ("/rest/system.recording-unit-serial".into(), r#""TG03B-080200004381""#.into()),
        ("/rest/system.version".into(), r#""1.29.0""#.into()),
    ])
    .await;
    let info = TobiiApiClient::new("127.0.0.1", port).info().await.unwrap();
    assert_eq!(info.serial.as_deref(), Some("TG03B-080200004381"));
    assert_eq!(info.firmware.as_deref(), Some("1.29.0"));
}

/// The ping reads `system/battery.level` (a fraction) and `.charging` beside the identity: a 404 or out-of-range level is no battery and the ping stays Ok; a failed charging read keeps the level; a failed identity read is still Err.
#[tokio::test]
async fn g3_battery_fraction_is_read_and_a_failed_read_leaves_ping_ok() {
    use crate::device::{Battery, DeviceDriver};
    let identity = || {
        vec![
            ("/rest/system.recording-unit-serial".to_string(), r#""TG03B-1""#.to_string()),
            ("/rest/system.version".to_string(), r#""1.29.0""#.to_string()),
        ]
    };
    let ping = |port: u16| async move {
        let bp = crate::device::DeviceBlueprint {
            device_type: crate::device::DeviceType::TobiiG3,
            device_id_numeric: 0,
            device_id_hardware: "TG03B-1".into(),
            name: "G3".into(),
            label: String::new(),
            address: "127.0.0.1".into(),
            port,
            calibration: crate::camera::CalibrationData::identity(),
            configured_gaze_hz: None,
            calibration_miss: None,
            camera_unit_id: None,
            attached_unit_id: None,
        };
        crate::trackers::tobii::TobiiDriver.ping(&bp).await
    };
    let with = |extra: &[(&str, &str)]| {
        let mut r = identity();
        r.extend(extra.iter().map(|(p, b)| ((*p).to_string(), (*b).to_string())));
        r
    };
    type Case<'a> = (&'a [(&'a str, &'a str)], Option<Battery>);
    let cases: [Case; 5] = [
        (&[("/rest/system/battery.level", "0.54"), ("/rest/system/battery.charging", "true")],
            Some(Battery { level_pct: 54, charging: Some(true) })),
        (&[("/rest/system/battery.level", r#"{"body":0.08}"#), ("/rest/system/battery.charging", "false")],
            Some(Battery { level_pct: 8, charging: Some(false) })),
        (&[("/rest/system/battery.level", "0.5")], Some(Battery { level_pct: 50, charging: None })),
        (&[("/rest/system/battery.level", "54"), ("/rest/system/battery.charging", "false")], None),
        (&[], None),
    ];
    for (extra, want) in cases {
        let port = super::tests::mock_unit(with(extra)).await;
        assert_eq!(ping(port).await.expect("identity answered: the ping is Ok"), want, "{extra:?}");
    }
    let port = super::tests::mock_unit(with(&[("/rest/system/battery.level", "0.5")])[2..].to_vec()).await;
    assert!(ping(port).await.is_err(), "no identity: the ping fails whatever the battery says");
}
