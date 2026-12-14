use super::*;

/// Spec coherence, and `parse_gaze` neither panics nor emits a non-finite coordinate on arbitrary bytes (`device::conformance`).
#[test]
fn conforms_to_the_tracker_contract() {
    // Eye-state seeds: 105 B with the left pupil NaN and the right 3.4 mm, and with every eye value +inf.
    let mut one_eye = vec![0u8; 105];
    one_eye[..4].copy_from_slice(&640.0f32.to_be_bytes());
    one_eye[4..8].copy_from_slice(&480.0f32.to_be_bytes());
    one_eye[8] = 1;
    let mut all_inf = one_eye.clone();
    one_eye[9..13].copy_from_slice(&f32::NAN.to_be_bytes());
    one_eye[37..41].copy_from_slice(&3.4f32.to_be_bytes());
    for at in (9..105).step_by(4) {
        all_inf[at..at + 4].copy_from_slice(&f32::INFINITY.to_be_bytes());
    }
    crate::device::conformance::assert_tracker_conformance::<NeonDriver>(&[&one_eye, &all_inf]);
}

/// A refused calibration.bin says why, so the probe's `NoCalibration` toast / CLI line names the cause.
#[tokio::test]
async fn neon_calibration_refusal_names_the_reason() {
    let mut blob = crate::trackers::neon::http_api::tests::calib_blob(5.0, 5.0, 0.0, 0.0);
    // K[2][2] = 1.0 has a non-UTF-8 byte (0xF0); the focal check runs first, so zero is fine.
    blob[71..79].fill(0);
    let body = String::from_utf8(blob).expect("5.0 LE bytes are valid UTF-8");
    let port = crate::trackers::mock_http::mock_http(vec![("/calibration.bin".into(), body)]).await;
    let err = crate::trackers::neon::http_api::PupilApiClient::new("127.0.0.1", port)
        .calibration()
        .await
        .expect_err("fx = fy = 5 px refused")
        .to_string();
    assert!(err.contains("focal length") && err.contains("143 bytes"), "{err}");
}

/// Payload length is the wire variant, so the footer's `gaze_payload_bytes` shows whether "Compute eye state" was on.
#[test]
fn the_gaze_payload_length_is_noted_as_the_variant() {
    assert!(NEON_SPEC.gaze_variant_by_len);
}
use crate::trackers::neon::http_api::SensorInfo;


fn sensor(name: &str, conn_type: &str, connected: bool, url: Option<&str>) -> SensorInfo {
    SensorInfo {
        name: name.into(),
        conn_type: conn_type.into(),
        connected,
        url: url.map(String::from),
    }
}

#[test]
fn sensor_urls_picks_first_connected_direct_per_type() {
    let sensors = [
        sensor("gaze", "DIRECT", false, Some("rtsp://disconnected")),
        sensor("gaze", "DIRECT", true, Some("rtsp://gaze1")),
        sensor("gaze", "DIRECT", true, Some("rtsp://gaze2")),    // ignored
        sensor("imu", "DIRECT", true, Some("rtsp://imu1")),       // ignored: IMU deferred
        sensor("world", "DIRECT", true, Some("rtsp://world")),
    ];
    let urls = SensorUrls::from_sensors(&sensors);
    assert_eq!(urls.gaze.as_deref(), Some("rtsp://gaze1"));
    assert_eq!(urls.world.as_deref(), Some("rtsp://world"));
}

#[test]
fn sensor_urls_empty_when_nothing_connected() {
    let sensors = [sensor("gaze", "DIRECT", false, Some("rtsp://x"))];
    let urls = SensorUrls::from_sensors(&sensors);
    assert!(urls.gaze.is_none());
    assert!(urls.world.is_none());
}


/// `ActivationConfig::port` must be the HTTP control-API port (8080 from mDNS SRV), never a sensor's RTSP port (8086): the wrong value made `resolve` and URL recovery GET `/api/status` on a streaming port, swallowed by `.ok()?`.
#[test]
fn session_config_carries_the_http_api_port_not_a_sensor_port() {
    let blueprint = DeviceBlueprint {
        device_type: DeviceType::Neon,
        device_id_numeric: 7,
        device_id_hardware: "phone-1".into(),
        name: "Neon".into(),
        label: String::new(),
        address: "192.168.1.50".into(),
        port: 8080,
        calibration: crate::camera::CalibrationData::identity(),
        configured_gaze_hz: None,
        calibration_miss: None,
        camera_unit_id: None,
        attached_unit_id: None,
    };
    let cfg = ActivationConfig::from_blueprint(&blueprint);
    assert_eq!(cfg.port, 8080, "port must come from blueprint.port");
    assert_ne!(cfg.port, 8086, "8086 is the sensor RTSP port, not the API port");
    assert_eq!(cfg.address, "192.168.1.50");
    assert_eq!(cfg.dev_id, 7);
}


/// Every stream the spec declares must resolve to a sensor URL: an unanswered name is a stream never started, with one WARN and no other symptom.
#[test]
fn every_declared_stream_maps_to_a_sensor() {
    let urls = SensorUrls {
        gaze: Some("rtsp://gaze".into()),
        world: Some("rtsp://world".into()),
    };
    for stream in NEON_SPEC.streams {
        assert!(
            urls.for_stream(stream.name).is_some(),
            "NEON_SPEC declares stream {:?}, which SensorUrls cannot resolve",
            stream.name
        );
    }
}

/// `battery_level` is read leniently: an integer or float in 0..=100 is a level (rounded); a string, Android's -1, a value above 100 or no field is none. The Phone component still yields identity and Time Echo port: a battery field must never cost the clock probe or the device's label.
#[tokio::test]
async fn neon_status_battery_is_read_and_its_absence_is_not_an_error() {
    use crate::trackers::neon::http_api::PupilApiClient;
    let cases: [(&str, Option<u8>); 7] = [
        (r#","battery_level":54"#, Some(54)),
        (r#","battery_level":85.0"#, Some(85)),
        (r#","battery_level":54.5"#, Some(55)),
        (r#","battery_level":"85""#, None),
        (r#","battery_level":-1"#, None),
        (r#","battery_level":101"#, None),
        ("", None),
    ];
    for (field, want) in cases {
        let body = format!(
            r#"{{"result":[{{"model":"Phone","data":{{"device_id":"abc123","device_name":"Neon Companion","time_echo_port":12321{field}}}}}]}}"#
        );
        let port = crate::trackers::mock_http::mock_http(vec![("/api/status".into(), body)]).await;
        let client = PupilApiClient::new("127.0.0.1", port);
        let info = client.info().await.expect("the ping still answers Ok");
        assert_eq!(info.phone_id.as_deref(), Some("abc123"), "{field}");
        assert_eq!(info.phone_name.as_deref(), Some("Neon Companion"), "{field}");
        assert_eq!(info.battery.map(|b| b.level_pct), want, "{field}");
        assert!(info.battery.is_none_or(|b| b.charging.is_none()), "the Companion reports no charging state");
        let status = client.status().await.expect("status reads");
        assert_eq!(status.time_echo_port, Some(12321), "{field}");
    }
}

/// A Companion advertising no Time Echo port starts no probe: the operator still hears it once per activation, before the session cannot be re-run.
#[test]
fn a_companion_without_time_echo_port_warns_once() {
    use crate::device::Tracker;
    let lines = std::sync::Arc::new(parking_lot::Mutex::new(Vec::<(String, String)>::new()));
    let l = lines.clone();
    let log: crate::logging::DeviceLogFn = std::sync::Arc::new(move |_, level: &str, msg: &str, _| l.lock().push((level.into(), msg.into())));
    let aux = AuxContext::for_tests(7, std::sync::Arc::default(), log);
    let cfg = std::sync::Arc::new(ActivationConfig {
        dev_id: 7,
        address: "192.168.1.50".into(),
        port: 8080,
        calibration: crate::camera::CalibrationData::identity(),
        calibration_miss: None,
    });
    let setup = NeonSetup { urls: SensorUrls { gaze: None, world: None }, time_echo_port: None };
    NeonDriver::spawn_aux(&cfg, &setup, &aux);
    assert_eq!(*lines.lock(), vec![("WARN".to_string(), super::driver::PROBE_NO_PORT.to_string())]);
}
