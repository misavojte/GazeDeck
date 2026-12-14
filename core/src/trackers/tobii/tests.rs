use super::*;
use super::driver::{live_url, CALIBRATION_REMEDY};

/// Spec coherence, and `parse_gaze` neither panics nor emits a non-finite coordinate on arbitrary bytes (`device::conformance`).
#[test]
fn conforms_to_the_tracker_contract() {
    // Eye-state seeds: well-formed JSON with hostile eye objects: 1e39 is finite as f64 and inf as f32; 1e-46 is below f32's smallest subnormal (0 after the cast).
    let seeds: &[&[u8]] = &[
        br#"{"gaze2d":[0.5,0.5],"eyeleft":{"pupildiameter":1e39},"eyeright":{"pupildiameter":3.4}}"#,
        br#"{"gaze2d":[0.5,0.5],"eyeleft":{"pupildiameter":-0.0},"eyeright":{"pupildiameter":1e-46}}"#,
        br#"{"gaze2d":[0.5,0.5],"eyeleft":"open","eyeright":{"pupildiameter":null}}"#,
        br#"{"eyeleft":[[1,2],{"pupildiameter":5}],"eyeright":{"pupildiameter":"3.4"}}"#,
        br#"{"eyeleft":{"pupildiameter":[3.4]},"eyeright":{"pupildiameter":{"mm":3.4}}}"#,
        br#"{"eyeleft":true,"eyeright":-1e308}"#,
    ];
    crate::device::conformance::assert_tracker_conformance::<TobiiDriver>(seeds);
}

/// A JSON payload's length is its digits' length, not a variant: noting it would fill `gaze_payload_bytes` with noise.
#[test]
fn the_gaze_payload_length_is_not_a_variant() {
    assert!(!TOBII_SPEC.gaze_variant_by_len);
}

#[test]
fn rtsp_url_uses_the_protocol_defaults() {
    assert_eq!(live_url("192.168.1.42"), "rtsp://192.168.1.42:8554/live/all");
}

/// The G3 carries both kinds on one connection, so the pump's overflow flag is unattributable: a shed gaze sample must not blank video for a GOP (`SceneStage` reads this).
#[test]
fn the_single_stream_carries_both_roles_and_its_gap_flag_is_ambiguous() {
    let [stream] = TOBII_SPEC.streams else {
        panic!("the G3 opens exactly one connection");
    };
    assert!(stream.carries(PacketKind::Gaze) && stream.carries(PacketKind::Scene));
    assert!(!stream.gap_flag_is_unambiguous());
}

/// A recording-unit stand-in, as every tracker's HTTP tests use (`trackers::mock_http`).
pub(super) use crate::trackers::mock_http::mock_http as mock_unit;

/// The head unit the stand-in carries, and the one its recording was made with, by default.
const HEAD: &str = "TG03H-010100000001";

/// A unit answering its identity on the dotted paths (§3.4.1), with one recording whose `recording.g3` is `recording_g3` (or an empty card); both head units are [`HEAD`].
fn unit(recording_g3: Option<&str>) -> Vec<(String, String)> {
    unit_with_heads(recording_g3, Some(HEAD), Some(HEAD))
}

/// [`unit`] with the attached head unit (`system.head-unit-serial`) and the recording's
/// (`meta/HuSerial`, raw text as on the card) given; `None` answers 404.
fn unit_with_heads(recording_g3: Option<&str>, attached: Option<&str>, recorded: Option<&str>) -> Vec<(String, String)> {
    let mut routes = vec![
        ("/rest/system.recording-unit-serial".to_string(), r#""TG03B-080200004381""#.to_string()),
        ("/rest/system.version".to_string(), r#""1.29.0""#.to_string()),
    ];
    if let Some(head) = attached {
        routes.push(("/rest/system.head-unit-serial".into(), format!("\"{head}\"")));
    }
    match recording_g3 {
        None => routes.push(("/rest/recordings".into(), r#"{"children":[]}"#.into())),
        Some(text) => routes.extend([
            ("/rest/recordings".into(), r#"{"children":["r1"]}"#.into()),
            ("/rest/recordings/r1.created".into(), r#""2021-01-02T08:00:00Z""#.into()),
            ("/rest/recordings/r1.http-path".into(), r#""/recordings/r1""#.into()),
            ("/recordings/r1".into(), text.to_string()),
        ]),
    }
    if let (Some(head), Some(_)) = (recorded, recording_g3) {
        routes.push(("/recordings/r1/meta/HuSerial".into(), format!("{head}\n")));
    }
    routes
}

async fn probe_unit(recording_g3: Option<&str>) -> Result<DeviceBlueprint, DriverError> {
    probe_routes(unit(recording_g3)).await
}

async fn probe_routes(routes: Vec<(String, String)>) -> Result<DeviceBlueprint, DriverError> {
    let port = mock_unit(routes).await;
    let dev = crate::device::discovery::DiscoveredDevice {
        vendor: DeviceType::TobiiG3,
        name: "tg03b-080200004381".into(),
        ip_address: "127.0.0.1".into(),
        port,
        phone_name: None,
        phone_id: Some("tg03b-080200004381".into()),
    };
    super::driver::probe(&dev, 3, Arc::new(|_: u32, _: &str, _: &str, _| {})).await
}

use crate::trackers::tobii::recording_g3::GUIDE_EXAMPLE_RECORDING_G3 as GUIDE;

/// The attached head unit is read, and a recording made with it (`meta/HuSerial` in another case, with a newline, as a file may hold it) is this camera's: `device`, keyed by that head unit.
#[tokio::test]
async fn probe_reads_the_head_unit_serial() {
    let routes = unit_with_heads(Some(GUIDE), Some(HEAD), Some(&HEAD.to_lowercase()));
    let bp = probe_routes(routes).await.unwrap();
    assert_eq!(bp.calibration.source, CalibrationSource::Device);
    assert_eq!(bp.calibration.camera_matrix[(0, 0)], 917.21);
    assert_eq!(bp.camera_unit_id.as_deref(), Some(HEAD));
    assert_eq!(bp.calibration_miss, None);

    // An empty card: datasheet values, keyed by the attached head unit so the app's copy can replace them.
    let bp = probe_routes(unit_with_heads(None, Some(HEAD), None)).await.unwrap();
    assert_eq!(bp.calibration.source, CalibrationSource::SpecDefault);
    assert_eq!(bp.calibration_miss, Some(CalibrationMiss::NothingToRead));
    assert_eq!(bp.camera_unit_id.as_deref(), Some(HEAD));
}

/// No head-unit serial anywhere: the probe still lists the unit, on its card's read or the
/// datasheet, keyed by nothing.
#[tokio::test]
async fn probe_without_a_head_unit_serial_still_succeeds() {
    for card in [Some(GUIDE), None] {
        let bp = probe_routes(unit_with_heads(card, None, None)).await.expect("never refused over a serial");
        assert_eq!(bp.device_id_hardware, "TG03B-080200004381");
        assert_eq!(bp.camera_unit_id, None, "{card:?}");
        let source = if card.is_some() { CalibrationSource::Device } else { CalibrationSource::SpecDefault };
        assert_eq!(bp.calibration.source, source);
    }
}

/// The newest recording was made with another head unit (heads swapped, or a card from other glasses): datasheet values, a miss naming both serials, keyed by the attached head unit.
#[tokio::test]
async fn a_recording_from_another_head_unit_is_not_this_cameras_calibration() {
    let other = "TG03H-010100000002";
    let bp = probe_routes(unit_with_heads(Some(GUIDE), Some(HEAD), Some(other))).await.unwrap();
    assert_eq!(bp.calibration.source, CalibrationSource::SpecDefault);
    assert_eq!(bp.calibration.camera_matrix, tobii_g3_default_calibration().camera_matrix);
    assert_eq!(bp.camera_unit_id.as_deref(), Some(HEAD));
    assert_eq!(
        bp.calibration_miss,
        Some(CalibrationMiss::OtherHeadUnit { recorded: other.into(), attached: HEAD.into() })
    );
}

/// Another head unit's recording gets the recording remedy, after both serials.
#[test]
fn calibration_warning_names_the_recording_remedy_for_another_head_unit() {
    use super::driver::calibration_warning;
    let miss = CalibrationMiss::OtherHeadUnit { recorded: "TG03H-1".into(), attached: "TG03H-2".into() };
    let text = calibration_warning(Some(&miss));
    assert!(text.contains("TG03H-1") && text.contains("TG03H-2"), "{text}");
    assert!(text.contains("short recording"), "{text}");
    assert!(text.ends_with(CALIBRATION_REMEDY), "{text}");
    assert!(!text.contains("  "), "operator text without a run of spaces: {text}");
    assert_eq!(calibration_warning(Some(&CalibrationMiss::NothingToRead)), CALIBRATION_REMEDY);
    assert_eq!(
        CALIBRATION_REMEDY,
        "Make one short recording on the glasses and stop it; the next session start reads this unit's camera calibration again."
    );
    assert!(!CALIBRATION_REMEDY.contains("reconnect"), "the re-read runs at session start");
}

/// Attached head unit known, recording's not (no `meta/HuSerial`, no `meta-lookup`): the read is used, keyed by nothing so never kept.
#[tokio::test]
async fn an_unverified_read_is_used_and_not_kept() {
    let bp = probe_routes(unit_with_heads(Some(GUIDE), Some(HEAD), None)).await.unwrap();
    assert_eq!(bp.calibration.source, CalibrationSource::Device);
    assert_eq!(bp.calibration.camera_matrix[(0, 0)], 917.21);
    assert_eq!(bp.calibration_miss, None);
    assert_eq!(bp.camera_unit_id, None);
    assert_eq!(bp.attached_unit_id.as_deref(), Some(HEAD), "the app may prefer this head unit's copy");
}

/// The recording's head unit through the `meta-lookup` action when the file is not served:
/// `g3pylib`'s base64 value, in a JSON string.
#[tokio::test]
async fn the_recordings_head_unit_is_looked_up_when_its_file_is_not_served() {
    use base64::Engine as _;
    let mut routes = unit_with_heads(Some(GUIDE), Some(HEAD), None);
    let encoded = base64::engine::general_purpose::STANDARD.encode(HEAD);
    routes.push(("/rest/recordings/r1!meta-lookup".into(), format!("\"{encoded}\"")));
    let bp = probe_routes(routes).await.unwrap();
    assert_eq!(bp.calibration.source, CalibrationSource::Device);
    assert_eq!(bp.camera_unit_id.as_deref(), Some(HEAD));
}

/// Every case of the decision: each unread serial has its own warning text (attached first), a budget cut-off is told apart from a route that gave no serial, and the client-facing miss never carries a recording text. The last rows go through `recording_head`, the mapping `probe` applies to its budgeted lookup.
#[tokio::test(start_paused = true)]
async fn each_unread_head_unit_serial_has_its_own_probe_warning() {
    use super::driver::{
        decide_calibration, recording_head, CardRead, RecordingHead, HEAD_UNIT_UNKNOWN, RECORDING_HEAD_UNIT_TIMED_OUT,
        RECORDING_HEAD_UNIT_UNKNOWN,
    };
    use CalibrationMiss::{NotRead, NothingToRead, OtherHeadUnit};
    use CalibrationSource::{Device, SpecDefault};
    let read = || crate::trackers::tobii::recording_g3::parse_recording_calibration(GUIDE).unwrap();
    let known = |s: &str| RecordingHead::Known(s.into());
    let why = "no answer within 5 s";
    let failed = || CardRead::Failed(why.into());
    let both_unread = format!("{HEAD_UNIT_UNKNOWN}; {RECORDING_HEAD_UNIT_UNKNOWN}");
    let both_timed_out = format!("{HEAD_UNIT_UNKNOWN}; {RECORDING_HEAD_UNIT_TIMED_OUT}");
    let other = "other-head";
    let other_head = Some(OtherHeadUnit { recorded: other.into(), attached: HEAD.into() });
    /// The card, the attached head unit, then the source, key, miss and warning expected.
    type Case<'a> =
        (CardRead, Option<&'a str>, CalibrationSource, Option<&'a str>, Option<CalibrationMiss>, Option<&'a str>);
    let elapsed = tokio::time::timeout(std::time::Duration::ZERO, std::future::pending::<()>()).await.unwrap_err();
    let cases: [Case; 14] = [
        (CardRead::Read(read(), known(HEAD)), Some(HEAD), Device, Some(HEAD), None, None),
        (CardRead::Read(read(), known(other)), Some(HEAD), SpecDefault, Some(HEAD), other_head, None),
        (CardRead::Read(read(), RecordingHead::Unread), Some(HEAD), Device, None, None, Some(RECORDING_HEAD_UNIT_UNKNOWN)),
        (CardRead::Read(read(), RecordingHead::TimedOut), Some(HEAD), Device, None, None, Some(RECORDING_HEAD_UNIT_TIMED_OUT)),
        (CardRead::Read(read(), known(HEAD)), None, Device, None, None, Some(HEAD_UNIT_UNKNOWN)),
        (CardRead::Read(read(), RecordingHead::Unread), None, Device, None, None, Some(&both_unread)),
        (CardRead::Read(read(), RecordingHead::TimedOut), None, Device, None, None, Some(&both_timed_out)),
        (CardRead::Empty, Some(HEAD), SpecDefault, Some(HEAD), Some(NothingToRead), None),
        (CardRead::Empty, None, SpecDefault, None, Some(NothingToRead), Some(HEAD_UNIT_UNKNOWN)),
        (failed(), Some(HEAD), SpecDefault, Some(HEAD), Some(NotRead(why.into())), None),
        (
            failed(),
            None,
            SpecDefault,
            None,
            Some(NotRead("no answer within 5 s; head-unit serial not read; calibration cache not used".into())),
            Some(HEAD_UNIT_UNKNOWN),
        ),
        (CardRead::Read(read(), recording_head(Ok(Some(HEAD.into())))), Some(HEAD), Device, Some(HEAD), None, None),
        (CardRead::Read(read(), recording_head(Ok(None))), Some(HEAD), Device, None, None, Some(RECORDING_HEAD_UNIT_UNKNOWN)),
        (CardRead::Read(read(), recording_head(Err(elapsed))), Some(HEAD), Device, None, None, Some(RECORDING_HEAD_UNIT_TIMED_OUT)),
    ];
    assert_eq!(HEAD_UNIT_UNKNOWN, "head-unit serial not read; calibration cache not used");
    assert_eq!(
        RECORDING_HEAD_UNIT_UNKNOWN,
        "recording's head unit not read (no serial from meta/HuSerial or meta-lookup); card calibration unverified, not kept"
    );
    assert_eq!(
        RECORDING_HEAD_UNIT_TIMED_OUT,
        "recording's head unit not read: no answer within 5 s; card calibration unverified, not kept"
    );
    assert!(!RECORDING_HEAD_UNIT_UNKNOWN.contains("head-unit serial not read"));
    assert!(!RECORDING_HEAD_UNIT_UNKNOWN.contains("cache not used"));
    assert!(!RECORDING_HEAD_UNIT_TIMED_OUT.contains("meta/HuSerial"));
    assert!(!RECORDING_HEAD_UNIT_TIMED_OUT.contains("meta-lookup"));
    assert!(!RECORDING_HEAD_UNIT_TIMED_OUT.contains("cache not used"));
    assert!(!HEAD_UNIT_UNKNOWN.contains("recording's head unit not read"));
    for (i, (read, attached, source, camera, miss, warning)) in cases.into_iter().enumerate() {
        let decided = decide_calibration(read, attached);
        assert_eq!(decided.calibration.source, source, "case {i}");
        assert_eq!(decided.camera_unit_id.as_deref(), camera, "case {i}");
        assert_eq!(decided.warning.as_deref(), warning, "case {i}");
        assert_eq!(decided.miss, miss, "case {i}");
        if let Some(NotRead(text)) = &decided.miss {
            assert!(!text.contains("recording's head unit not read"), "case {i}: {text}");
        }
    }
}

/// A head-unit serial reads alike as raw text, JSON string, with a trailing newline, or in the WebSocket envelope; the action's base64 is decoded (a non-base64 value is taken as is); empty, null or structured replies are no serial.
#[test]
fn head_unit_serials_parse_from_every_reply_shape() {
    use crate::trackers::tobii::http_api::{parse_head_unit_serial, same_head_unit};
    for body in ["TG03H-1\n", "\"TG03H-1\"", " TG03H-1 ", r#"{"body":"TG03H-1"}"#] {
        assert_eq!(parse_head_unit_serial(body, false).as_deref(), Some("TG03H-1"), "{body:?}");
    }
    assert_eq!(parse_head_unit_serial("\"VEcwM0gtMQ==\"", true).as_deref(), Some("TG03H-1"));
    assert_eq!(parse_head_unit_serial("\"TG03H-1\"", true).as_deref(), Some("TG03H-1"));
    for body in ["", "  \n", "null", "\"\"", r#"{"body":null}"#, "[1,2]", r#"{"body":{"a":1}}"#] {
        assert_eq!(parse_head_unit_serial(body, false), None, "{body:?}");
    }
    assert!(same_head_unit("tg03h-1 ", "TG03H-1"));
    assert!(!same_head_unit("TG03H-1", "TG03H-2"));
}

/// No calibration to read (empty card or garbled `recording.g3`): the probe lists the unit on datasheet values, labelled so, with the serial from the dotted property path, not mDNS.
#[tokio::test]
async fn the_probe_falls_back_to_the_datasheet_and_never_refuses() {
    let garbled = crate::trackers::tobii::recording_g3::GUIDE_EXAMPLE_RECORDING_G3
        .replace("\"focal-length\"", "\"focal\"");
    for card in [None, Some(garbled.as_str()), Some("<html>not json</html>")] {
        let bp = probe_unit(card).await.expect("a G3 is never refused over its calibration");
        assert_eq!(bp.device_id_hardware, "TG03B-080200004381");
        assert_eq!(bp.calibration.source, CalibrationSource::SpecDefault, "{card:?}");
        match (card, &bp.calibration_miss) {
            (None, Some(CalibrationMiss::NothingToRead)) | (Some(_), Some(CalibrationMiss::NotRead(_))) => {}
            (_, miss) => panic!("{card:?}: {miss:?}"),
        }
        let spec = tobii_g3_default_calibration();
        assert_eq!(bp.calibration.camera_matrix, spec.camera_matrix);
        assert_eq!(bp.calibration.distortion_coefficients, spec.distortion_coefficients);
    }
}

/// A recording on the card: the probe carries the unit's own calibration.
#[tokio::test]
async fn the_probe_reads_the_units_calibration_from_its_card() {
    let bp = probe_unit(Some(crate::trackers::tobii::recording_g3::GUIDE_EXAMPLE_RECORDING_G3))
        .await
        .unwrap();
    assert_eq!(bp.calibration.source, CalibrationSource::Device);
    assert_eq!(bp.calibration.camera_matrix[(0, 0)], 917.21);
    assert_eq!(bp.calibration_miss, None);
}

/// The operator hears about calibration once per activation, only on datasheet values; the recording remedy is for an empty card (the remedy alone) and another head unit's recording (after both serials); a refused block names its reason and asks for nothing a recording cannot fix.
#[tokio::test]
async fn resolve_warns_once_on_datasheet_values_only() {
    let port = mock_unit(Vec::new()).await;
    let refused = CalibrationMiss::NotRead("skew 0.9 px".into());
    let swapped = CalibrationMiss::OtherHeadUnit { recorded: "TG03H-1".into(), attached: "TG03H-2".into() };
    for (source, miss, warns, remedy) in [
        (CalibrationSource::SpecDefault, Some(CalibrationMiss::NothingToRead), 1, true),
        (CalibrationSource::SpecDefault, Some(swapped.clone()), 1, true),
        (CalibrationSource::SpecDefault, Some(refused.clone()), 1, false),
        (CalibrationSource::SpecDefault, None, 1, false),
        (CalibrationSource::Device, None, 0, false),
        (CalibrationSource::Cache, Some(refused.clone()), 0, false),
    ] {
        let seen = Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
        let sink = seen.clone();
        let log: DeviceLogFn = Arc::new(move |_: u32, level: &str, msg: &str, _| {
            sink.lock().unwrap().push((level.to_string(), msg.to_string()));
        });
        let mut calibration = tobii_g3_default_calibration();
        calibration.source = source;
        let cfg = ActivationConfig { dev_id: 3, address: "127.0.0.1".into(), port, calibration, calibration_miss: miss.clone() };
        TobiiDriver::resolve(&cfg, &log).await.unwrap();
        let seen = seen.lock().unwrap();
        let warnings: Vec<_> = seen.iter().filter(|(level, _)| level == "WARN").collect();
        assert_eq!(warnings.len(), warns, "{source:?} {miss:?}: {seen:?}");
        // The empty card's WARN is the remedy verbatim; another head unit's ends with it.
        let exact = miss == Some(CalibrationMiss::NothingToRead);
        assert!(
            warnings.iter().all(|(_, msg)| (if exact { msg == CALIBRATION_REMEDY } else { msg.ends_with(CALIBRATION_REMEDY) }) == remedy),
            "{miss:?}: {seen:?}"
        );
        if miss == Some(refused.clone()) && warns == 1 {
            assert!(warnings[0].1.contains("skew 0.9 px"), "the reason is named: {seen:?}");
        }
    }
}


fn media(media_id: usize, media_type: &str, encoding: &str, pt: u8) -> crate::rtsp::MediaInfo {
    crate::rtsp::MediaInfo {
        media_id,
        media_type: media_type.into(),
        encoding: encoding.into(),
        clock_rate: 90_000,
        payload_type: Some(pt),
        control: format!("stream={media_id}"),
        sprop_parameter_sets: Vec::new(),
    }
}

/// The seven media of the Developer Guide v1.6 §4.2.2 table, in its order.
fn documented_media() -> Vec<crate::rtsp::MediaInfo> {
    vec![
        media(0, "video", "H264", 96),
        media(1, "audio", "MPA", 97),
        media(2, "video", "H264", 98),
        media(3, "application", "x-gaze", 99),
        media(4, "application", "x-sync", 100),
        media(5, "application", "x-imu", 101),
        media(6, "application", "x-events", 102),
    ]
}

/// On the documented SDP the positional rule (first video, first application) and the documented payload types agree.
#[test]
fn the_documented_sdp_picks_pt_96_and_pt_99() {
    assert_eq!(super::rtsp::pick_media(&documented_media()).unwrap(), G3Media { scene: 0, gaze: 3 });
    // SDP encoding names are case-insensitive.
    let mut lower = documented_media();
    lower[0].encoding = "h264".into();
    assert_eq!(super::rtsp::pick_media(&lower).unwrap().scene, 0);
}

/// When position and payload type disagree, the documented payload type wins if a media of
/// the right kind carries it; otherwise position stands.
#[test]
fn a_disagreement_prefers_the_documented_payload_type() {
    // The eye cameras listed first: position would pick them.
    let eye_first = vec![
        media(0, "video", "H264", 98),
        media(1, "video", "H264", 96),
        media(2, "application", "x-sync", 100),
        media(3, "application", "x-gaze", 99),
    ];
    assert_eq!(super::rtsp::pick_media(&eye_first).unwrap(), G3Media { scene: 1, gaze: 3 });
    // Renumbered payload types: nothing carries 96 or 99, position stands.
    let renumbered = vec![media(0, "video", "H264", 110), media(1, "video", "H264", 111), media(2, "application", "x", 112)];
    assert_eq!(super::rtsp::pick_media(&renumbered).unwrap(), G3Media { scene: 0, gaze: 2 });
    // A PT 96 that is not H.264 video is not the scene camera.
    let wrong_kind = vec![media(0, "video", "H264", 110), media(1, "application", "x", 96), media(2, "application", "x", 99)];
    assert_eq!(super::rtsp::pick_media(&wrong_kind).unwrap().scene, 0);
}

/// With no media carrying the documented payload type, a positional pick on a payload type the table gives another media is refused: gaze without `a=rtpmap:` (dropped by `parse_sdp`) would make sync (PT 100) the gaze media, and an SDP whose only H.264 video is the eye cameras (PT 98) would make them the scene.
#[test]
fn a_positional_pick_onto_another_documented_media_is_refused() {
    let no_gaze_rtpmap: Vec<_> = documented_media().into_iter().filter(|m| m.payload_type != Some(99)).collect();
    let err = super::rtsp::pick_media(&no_gaze_rtpmap).unwrap_err();
    assert!(matches!(&err, crate::error::NetworkError::MissingMedia(m) if m.contains("PT 99")), "{err}");
    let eye_only: Vec<_> = documented_media().into_iter().filter(|m| m.payload_type != Some(96)).collect();
    let err = super::rtsp::pick_media(&eye_only).unwrap_err();
    assert!(matches!(&err, crate::error::NetworkError::MissingMedia(m) if m.contains("PT 96")), "{err}");
}

#[test]
fn an_sdp_without_scene_or_gaze_is_refused() {
    let no_gaze: Vec<_> = documented_media().into_iter().filter(|m| m.media_type != "application").collect();
    assert!(matches!(super::rtsp::pick_media(&no_gaze), Err(crate::error::NetworkError::MissingMedia(_))));
    let no_video: Vec<_> = documented_media().into_iter().filter(|m| m.media_type != "video").collect();
    assert!(matches!(super::rtsp::pick_media(&no_video), Err(crate::error::NetworkError::MissingMedia(_))));
}

/// The whole connect against the G3-shaped fake: SETUP of scene camera and gaze only (never the eye cameras), one PLAY on the aggregate (the fake answers 460 elsewhere, as GStreamer does), packets routed by media, no SDP parameter sets forwarded, both media in the housekeeping view, one TEARDOWN at close.
#[tokio::test]
async fn the_g3_session_routes_scene_and_gaze_by_media() {
    use crate::rtsp::session::multi_tests::{fake_server, Fake, FAKE_SESSION};
    let server = fake_server(Fake::g3(2, 2)).await;
    let (session, media) = super::rtsp::connect("127.0.0.1", server.port, &server.url()).await.unwrap();
    assert_eq!(media, G3Media { scene: 0, gaze: 3 });
    assert_eq!(session.media[media.scene].payload_type, Some(super::rtsp::SCENE_PAYLOAD_TYPE));
    let base = server.content_base();
    let setups: Vec<String> = server.seen("SETUP").into_iter().map(|s| s.url).collect();
    assert_eq!(setups, [format!("{base}stream=0"), format!("{base}stream=3")]);
    let plays = server.seen("PLAY");
    assert_eq!(plays.len(), 1, "one aggregate PLAY: {plays:?}");
    assert_eq!(plays[0].url, base);
    assert_eq!(plays[0].header("Session").as_deref(), Some(FAKE_SESSION));

    let mut stream = TobiiSession { session, media, _turn: None };
    let mut sprops = Vec::new();
    stream.sprop_parameter_sets(&mut sprops);
    assert!(sprops.is_empty(), "in band on the G3, and never the eye cameras': {sprops:?}");

    let mut got = Vec::new();
    while got.len() < 4 {
        let next = tokio::time::timeout(std::time::Duration::from_secs(2), stream.next()).await;
        if let Some(p) = next.expect("a packet within 2 s").unwrap() {
            got.push((p.kind, p.media_id, p.payload[0]));
        }
    }
    for (kind, media_id, pt) in &got {
        match kind {
            PacketKind::Scene => assert_eq!((*media_id, *pt), (0, 96)),
            PacketKind::Gaze => assert_eq!((*media_id, *pt), (3, 99)),
        }
    }
    assert!(got.iter().any(|g| g.0 == PacketKind::Scene) && got.iter().any(|g| g.0 == PacketKind::Gaze));

    let mut views = Vec::new();
    stream.drain_media_state(&mut views);
    let named: Vec<_> = views.iter().map(|v| (v.name, v.media_id, v.link.rtp_received)).collect();
    assert_eq!(named, [("gaze", 3, 2), ("video", 0, 2)]);

    drop(stream);
    let teardown = server.wait_for("TEARDOWN").await.expect("TEARDOWN at close");
    assert_eq!(teardown.url, base);
    assert_eq!(teardown.header("Session").as_deref(), Some(FAKE_SESSION));
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(server.seen("TEARDOWN").len(), 1, "the session's own drop sends no second one");
}

/// A live `TobiiSession` holds its unit's turn: the next connect waits while it lives and
/// gets the turn once dropped, by which time its TEARDOWN is written.
#[tokio::test]
async fn a_reconnect_waits_for_the_live_g3_session() {
    use crate::rtsp::session::multi_tests::{fake_server, Fake};
    let server = fake_server(Fake::g3(0, 0)).await;
    let order = ReconnectOrder::new();
    let turn = order.wait_turn().await;
    let (session, media) = super::rtsp::connect("127.0.0.1", server.port, &server.url()).await.unwrap();
    let live = TobiiSession { session, media, _turn: turn };
    let next = tokio::spawn({
        let order = order.clone();
        async move { order.wait_turn().await.is_some() }
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(!next.is_finished(), "waits while the session lives");
    drop(live);
    assert!(next.await.unwrap(), "the turn passes at the drop");
    assert_eq!(server.wait_for("TEARDOWN").await.map(|t| t.url), Some(server.content_base()));
}

/// A reconnect starts only once the previous session is dropped (TEARDOWN written); a
/// session something still holds delays the reconnect by the bound, never stops it.
#[tokio::test(start_paused = true)]
async fn a_reconnect_waits_for_the_unit_s_previous_session_within_a_bound() {
    let order = ReconnectOrder::new();
    let live = order.wait_turn().await.expect("the first connect has the turn");
    let next = tokio::spawn({
        let order = order.clone();
        async move { order.wait_turn().await.is_some() }
    });
    tokio::task::yield_now().await;
    assert!(!next.is_finished(), "waits while the previous session is alive");
    drop(live);
    assert!(next.await.unwrap(), "the turn passes when the previous session drops");

    let _held = order.wait_turn().await.expect("free again");
    assert!(order.wait_turn().await.is_none(), "past the bound the connect goes ahead");
}
