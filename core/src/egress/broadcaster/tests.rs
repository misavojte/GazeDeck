use super::*;
use crate::clock::DeviceTime;
use crate::surface::MAX_SURFACES;

/// A one-surface frame: projected at `(x_norm, y_norm)` when `valid`, else
/// tracker-invalid (status 0, NaN everywhere else).
fn sample(device_id: u32, timestamp: f64, x_norm: f64, y_norm: f64, valid: bool) -> BroadcastPacket {
    let record = if valid { WireRecord::projected(x_norm, y_norm, [1.0, 0.0, 1.0]) } else { WireRecord::refused(0) };
    frame_of(device_id, timestamp, &[record])
}

fn frame_of(device_id: u32, timestamp: f64, records: &[WireRecord]) -> BroadcastPacket {
    let mut all = [WireRecord::refused(-2); MAX_SURFACES];
    all[..records.len()].copy_from_slice(records);
    BroadcastPacket {
        header: WireHeader {
            device_id: f64::from(device_id),
            device_ts: timestamp,
            gaze_surface: if records.first().is_some_and(|r| r.status == 1.0) { 0.0 } else { -1.0 },
            eye_h_deg: 1.25,
            eye_v_deg: -0.5,
        },
        records: all,
        surfaces: u8::try_from(records.len()).unwrap(),
        emitted_wall_s: host_wall_s(),
    }
}

/// Offsets by name, as a consumer takes them from the hello.
fn offset(fields: &[WireField], name: &str) -> usize {
    fields.iter().position(|f| f.name == name).unwrap_or_else(|| panic!("no field {name}"))
}

/// The emission ring matches an echo to its packet's stamp, newest
/// first, and forgets what fell out of its length.
#[test]
fn the_emission_ring_finds_recent_packets_and_forgets_old_ones() {
    let mut ring = EmissionRing::new();
    for i in 0..(EMISSION_RING_LEN + 10) {
        #[allow(clippy::cast_precision_loss)]
        ring.push(7, (i as f64).to_bits(), 1000.0 + i as f64);
    }
    assert_eq!(ring.find(7, 5.0f64.to_bits()), None, "overwritten");
    assert_eq!(ring.find(7, 10.0f64.to_bits()), Some(1010.0), "oldest survivor");
    assert_eq!(ring.find(7, 1033.0f64.to_bits()), Some(2033.0), "newest");
    assert_eq!(ring.find(8, 1033.0f64.to_bits()), None, "another device's stamp is not a match");
}

type Client = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
>;

async fn next_data(ws: &mut Client) -> Message {
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            match ws.next().await.expect("stream open").expect("ws ok") {
                Message::Ping(_) | Message::Pong(_) => {}
                other => return other,
            }
        }
    })
    .await
    .expect("a data frame within 3 s")
}

async fn next_hello(ws: &mut Client) -> serde_json::Value {
    match next_data(ws).await {
        Message::Text(t) => {
            let v: serde_json::Value = serde_json::from_str(t.as_str()).expect("hello is JSON");
            assert_eq!(v["type"], "hello");
            v
        }
        other => panic!("expected the hello, got {other:?}"),
    }
}

fn read_slot(p: &[u8], i: usize) -> f64 {
    f64::from_le_bytes(p[i * 8..(i + 1) * 8].try_into().unwrap())
}

fn two_surfaces() -> Hello {
    Hello {
        surfaces: vec![
            HelloSurface { name: "Left monitor".into(), width_mm: 531.4, height_mm: 298.9 },
            HelloSurface { name: "Desk sheet".into(), width_mm: 297.0, height_mm: 210.0 },
        ],
        validation_surface: Some(1),
        ..Hello::default()
    }
}

/// The hello a consumer reads: `/3`, the header, record and echo fields in
/// wire order (the writer's own lists), the status legend, the surfaces in
/// record order, and `type` first on the wire.
#[test]
fn the_hello_is_the_schema_of_every_frame() {
    let text = two_surfaces().to_json();
    assert!(text.starts_with(r#"{"type":"hello","protocol":"gazedeck-gaze/1""#), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["protocol"], PROTOCOL);
    let names = |k: &str| -> Vec<String> {
        v[k].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(names("header"), ["device_id", "device_ts", "gaze_surface", "eye_h_deg", "eye_v_deg"]);
    assert_eq!(names("record"), ["x_norm", "y_norm", "status", "m_xx", "m_xy", "m_yy"]);
    assert_eq!(names("echo"), ["device_id", "device_ts", "recv_ms", "done_ms"]);
    // The hello's lists are the writer's, so their lengths give the frame.
    assert_eq!(v["header"], serde_json::to_value(WireHeader::FIELDS).unwrap());
    assert_eq!(v["record"], serde_json::to_value(WireRecord::FIELDS).unwrap());
    let (h, r) = (v["header"].as_array().unwrap().len(), v["record"].as_array().unwrap().len());
    let n = v["surfaces"].as_array().unwrap().len();
    let mut pool = PacketPool::new();
    let built = pool.build_packet(&frame_of(1, 2.0, &[WireRecord::refused(-1), WireRecord::refused(-4)]));
    assert_eq!(built.len(), 8 * (h + r * n));
    assert_eq!((frame_bytes(1), frame_bytes(3), frame_bytes(8)), (88, 184, 424));
    assert_eq!(WireEcho::BYTES, 32);
    assert_eq!(v["record"][offset(WireRecord::FIELDS, "m_xx")]["unit"], "deg2/mm2");
    // The legend is the one definition, and every refusal maps into it.
    for (code, _) in STATUS_LEGEND {
        assert!(v["status"][code.to_string()].is_string(), "status {code}");
    }
    use crate::projection::Refusal;
    for r in [Refusal::Invalid, Refusal::Stale, Refusal::NoAnchor, Refusal::Lead, Refusal::OffPlane] {
        assert!(v["status"][r.wire_status().to_string()].is_string(), "{r:?}");
    }
    assert_eq!(v["surfaces"][0], serde_json::json!({"name": "Left monitor", "width_mm": 531.4, "height_mm": 298.9}));
    assert_eq!(v["validation_surface"], 1, "an index");
    let notes = v["notes"].as_str().unwrap();
    for needle in ["own stamp", "width_mm", "by name", "appended", "scene camera", "sent again", "session is null outside a recording", "frame header device_id"] {
        assert!(notes.contains(needle), "notes must say {needle:?}: {notes}");
    }
    assert!(!notes.contains('\n'), "notes carry no newline");
    let empty: serde_json::Value = serde_json::from_str(&Hello::default().to_json()).unwrap();
    assert_eq!(empty["surfaces"], serde_json::json!([]));
    assert!(empty["validation_surface"].is_null());
    assert!(empty["session"].is_null(), "no recording: null, not absent");
    assert_eq!(empty["devices"], serde_json::json!([]));
    assert_eq!(
        top_level_keys(&text),
        ["type", "protocol", "header", "record", "echo", "status", "surfaces", "validation_surface", "session", "devices", "notes"],
        "earlier keys keep their place; the new ones are appended before notes"
    );
}

/// A recording and its devices as the consumer reads them: the session's id, label and folder name, each device by the frame header's `device_id` with label, hardware id and tracker.
#[test]
fn the_hello_names_session_and_devices() {
    let hello = Hello {
        session: Some(HelloSession { session_id: "0c1d".into(), label: Some("P07".into()), folder: "20261114_101500_P07_0c1d".into() }),
        devices: vec![
            HelloDevice { device_id: 3, label: "Left desk".into(), hardware_id: "abc123".into(), tracker: "neon".into() },
            HelloDevice { device_id: 7, label: "Tobii 1".into(), hardware_id: "TG03B".into(), tracker: "tobii_g3".into() },
        ],
        ..two_surfaces()
    };
    let v: serde_json::Value = serde_json::from_str(&hello.to_json()).unwrap();
    assert_eq!(v["session"], serde_json::json!({"session_id": "0c1d", "label": "P07", "folder": "20261114_101500_P07_0c1d"}));
    assert_eq!(
        v["devices"],
        serde_json::json!([
            {"device_id": 3, "label": "Left desk", "hardware_id": "abc123", "tracker": "neon"},
            {"device_id": 7, "label": "Tobii 1", "hardware_id": "TG03B", "tracker": "tobii_g3"},
        ])
    );
    assert_eq!(v["protocol"], "gazedeck-gaze/1", "appended keys keep the protocol");
    let unlabelled = Hello { session: hello.session.clone().map(|s| HelloSession { label: None, ..s }), ..hello };
    let v: serde_json::Value = serde_json::from_str(&unlabelled.to_json()).unwrap();
    assert!(v["session"]["label"].is_null(), "a Start without a label: null");
}

/// The top-level keys of a JSON object in text order (serde_json's map sorts them).
fn top_level_keys(text: &str) -> Vec<String> {
    struct Keys(Vec<String>);
    impl<'de> serde::Deserialize<'de> for Keys {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> serde::de::Visitor<'de> for V {
                type Value = Keys;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("an object")
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> Result<Keys, A::Error> {
                    let mut keys = Vec::new();
                    while let Some((k, _)) = m.next_entry::<String, serde::de::IgnoredAny>()? {
                        keys.push(k);
                    }
                    Ok(Keys(keys))
                }
            }
            d.deserialize_map(V)
        }
    }
    serde_json::from_str::<Keys>(text).expect("a JSON object").0
}

/// End of a session sets hellos microseconds apart (Stop, then each deactivation). With the fan-in queue full each waits on a spawned send, and a later one can be queued first; the consumer's last hello must still be the last set, never an overtaken one naming a closed recording.
#[tokio::test]
async fn the_last_hello_set_is_the_last_received_when_the_queue_is_full() {
    let mut b = Broadcaster::start("127.0.0.1", 0, &two_surfaces(), crate::current::current(None), quiet()).await.expect("start");
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}", b.port)).await.expect("connect");
    assert!(next_hello(&mut ws).await["session"].is_null());
    // Current-thread runtime: the fan-out does not run until this test awaits, so the queue stays full.
    let mut queued = 0u32;
    while b.data_tx.try_send(Outbound::Frame(frame_of(3, f64::from(queued), &[WireRecord::refused(-2); 2]))).is_ok() {
        queued += 1;
    }
    assert_eq!(queued, 256, "the fan-in queue is full");
    let recording = Hello {
        session: Some(HelloSession { session_id: "s1".into(), label: None, folder: "f".into() }),
        ..two_surfaces()
    };
    assert!(b.set_hello(&recording));
    assert!(b.set_hello(&two_surfaces()), "back to no session");
    // The spawned sends queue first (their waits precede this test's), then the overtaken one, as a spawned send scheduled late delivers it.
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    b.data_tx.send(Outbound::Hello(1, recording.to_json().into())).await.unwrap();
    b.data_tx.send(Outbound::Frame(frame_of(99, 0.0, &[WireRecord::refused(-2); 2]))).await.unwrap();
    let mut last = None;
    loop {
        match next_data(&mut ws).await {
            Message::Text(t) => last = Some(serde_json::from_str::<serde_json::Value>(t.as_str()).unwrap()),
            Message::Binary(p) if read_slot(&p, 0) == 99.0 => break,
            _ => {}
        }
    }
    let last = last.expect("the hellos were sent");
    assert!(last["session"].is_null(), "the last hello names a closed recording: {}", last["session"]);
    b.stop();
}

/// A replaced hello reaches a connection that is already open, idle or not,
/// ahead of the next packet; a connection opened later gets it first; and
/// the same hello set twice is sent once.
#[tokio::test]
async fn a_replaced_hello_reaches_open_and_new_connections() {
    let mut b = Broadcaster::start("127.0.0.1", 0, &Hello::default(), crate::current::current(None), quiet())
        .await
        .expect("start");
    let url = format!("ws://127.0.0.1:{}", b.port);
    let (mut open, _) = tokio_tungstenite::connect_async(&url).await.expect("connect");
    assert_eq!(next_hello(&mut open).await["surfaces"], serde_json::json!([]));
    // The connection's first ping: its loop is running, the first tick spent.
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !matches!(open.next().await, Some(Ok(Message::Ping(_)))) {}
    })
    .await
    .expect("a ping within 2 s");

    // Idle: no packet flows, the next ping tick carries it.
    assert!(b.set_hello(&two_surfaces()), "a different hello is a change");
    assert!(!b.set_hello(&two_surfaces()), "the same hello again is not");
    let resent = next_hello(&mut open).await;
    assert_eq!(resent["surfaces"][0]["name"], "Left monitor");
    assert_eq!(resent["validation_surface"], 1);

    let (mut later, _) = tokio_tungstenite::connect_async(&url).await.expect("connect");
    assert_eq!(next_hello(&mut later).await["validation_surface"], 1, "a new connection starts from the new hello");

    // Streaming: the hello goes out ahead of the frame that follows it.
    let one = Hello { validation_surface: Some(0), ..two_surfaces() };
    assert!(b.set_hello(&one));
    b.data_tx.send(Outbound::Frame(frame_of(3, 1.0, &[WireRecord::refused(-2); 2]))).await.unwrap();
    for ws in [&mut open, &mut later] {
        assert_eq!(next_hello(ws).await["validation_surface"], 0);
        assert!(matches!(next_data(ws).await, Message::Binary(p) if p.len() == frame_bytes(2)));
    }
    b.stop();
}

/// A profile switch mid-stream: frames of the old length already queued
/// arrive first, then the new hello, then frames of the new length. No frame
/// of a new length ever precedes the hello that describes it.
#[tokio::test]
async fn the_hello_after_a_profile_switch_arrives_after_the_old_frames() {
    let one = Hello { surfaces: two_surfaces().surfaces[..1].to_vec(), validation_surface: Some(0), ..Hello::default() };
    let mut b = Broadcaster::start("127.0.0.1", 0, &one, crate::current::current(None), quiet()).await.expect("start");
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}", b.port)).await.expect("connect");
    assert_eq!(next_hello(&mut ws).await["surfaces"].as_array().unwrap().len(), 1);
    for i in 0..50 {
        b.data_tx.send(Outbound::Frame(frame_of(3, f64::from(i), &[WireRecord::refused(-2)]))).await.unwrap();
    }
    // The app sets the hello, then the new profile's pipeline sends.
    assert!(b.set_hello(&two_surfaces()));
    for i in 50..100 {
        b.data_tx.send(Outbound::Frame(frame_of(3, f64::from(i), &[WireRecord::refused(-2); 2]))).await.unwrap();
    }
    let mut surfaces = 1usize;
    let mut seen = 0;
    while seen < 100 {
        match next_data(&mut ws).await {
            Message::Text(t) => {
                let v: serde_json::Value = serde_json::from_str(t.as_str()).unwrap();
                surfaces = v["surfaces"].as_array().unwrap().len();
            }
            Message::Binary(p) => {
                assert_eq!(p.len(), frame_bytes(surfaces), "frame {seen} matches the hello before it");
                assert_eq!(read_slot(&p, 1), f64::from(seen), "in order");
                seen += 1;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(surfaces, 2);
    b.stop();
}

/// Golden bytes: every status as a consumer receives it, header and records
/// in the hello's order, NaN wherever the status is not 1.
#[test]
fn golden_bytes_per_status() {
    let mut pool = PacketPool::new();
    let records = [
        WireRecord::projected(0.25, 1.5, [2.0, -0.5, 3.0]),
        WireRecord::refused(0),
        WireRecord::refused(-1),
        WireRecord::refused(-2),
        WireRecord::refused(-3),
        WireRecord::refused(-4),
    ];
    let p = pool.build_packet(&frame_of(7, 1_772_000_000.125, &records));
    let want_len = frame_bytes(records.len());
    assert_eq!(p.len(), want_len);
    let mut golden: Vec<f64> = vec![7.0, 1_772_000_000.125, 0.0, 1.25, -0.5];
    golden.extend([0.25, 1.5, 1.0, 2.0, -0.5, 3.0]);
    for code in [0.0, -1.0, -2.0, -3.0, -4.0] {
        golden.extend([f64::NAN, f64::NAN, code, f64::NAN, f64::NAN, f64::NAN]);
    }
    let bytes: Vec<u8> = golden.iter().flat_map(|v| v.to_le_bytes()).collect();
    for (i, (got, want)) in p.chunks(8).zip(bytes.chunks(8)).enumerate() {
        let (g, w) = (f64::from_le_bytes(got.try_into().unwrap()), f64::from_le_bytes(want.try_into().unwrap()));
        assert!(g.to_bits() == w.to_bits() || (g.is_nan() && w.is_nan()), "slot {i}: {g} vs {w}");
    }
    let (h, s) = (WireHeader::FIELDS.len(), WireRecord::FIELDS.len());
    let status = |i: usize| read_slot(&p, h + s * i + offset(WireRecord::FIELDS, "status"));
    assert_eq!((0..6).map(status).collect::<Vec<_>>(), [1.0, 0.0, -1.0, -2.0, -3.0, -4.0]);
    assert_eq!(read_slot(&p, offset(WireHeader::FIELDS, "gaze_surface")), 0.0);
    assert_eq!(read_slot(&p, offset(WireHeader::FIELDS, "eye_h_deg")), 1.25);
}

/// An invalid sample leaves with status 0 and NaN coordinates, and its echo,
/// with or without the consumer's times, is still matched to the emission:
/// the ring keys on `(device_id, device_ts)`, never on the coordinates.
#[tokio::test]
async fn an_invalid_sample_goes_out_as_status_0_and_its_echo_still_matches() {
    let mut b = Broadcaster::start("127.0.0.1", 0, &Hello::default(), crate::current::current(None), quiet())
        .await
        .expect("start");
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}", b.port))
        .await
        .expect("connect");
    let ts = 1_772_000_000.125;
    b.data_tx.send(Outbound::Frame(sample(9, ts, 0.5, 0.5, false))).await.unwrap();
    let packet = next_binary(&mut ws).await;
    let h = WireHeader::FIELDS.len();
    assert!(read_slot(&packet, h).is_nan() && read_slot(&packet, h + 1).is_nan());
    assert_eq!(read_slot(&packet, h + 2), 0.0);
    assert_eq!(read_slot(&packet, 1).to_bits(), ts.to_bits());

    let echo = |recv: f64, done: f64| -> Vec<u8> {
        [9.0, ts, recv, done].iter().flat_map(|v| v.to_le_bytes()).collect()
    };
    for bytes in [echo(f64::NAN, f64::NAN), echo(1.0, 2.0)] {
        assert_eq!(bytes.len(), WireEcho::BYTES);
        b.c_rt_last_us.store(0, Ordering::Relaxed);
        let before = b.echo_count.load(Ordering::Relaxed);
        ws.send(Message::Binary(bytes.into())).await.unwrap();
        let matched = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while b.c_rt_last_us.load(Ordering::Relaxed) == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await;
        assert!(matched.is_ok(), "the echo of a status-0 frame matched its emission");
        assert_eq!(b.echo_count.load(Ordering::Relaxed), before + 1);
    }
    b.stop();
}

async fn next_binary(ws: &mut Client) -> Bytes {
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            match ws.next().await.expect("stream open").expect("ws ok") {
                Message::Binary(b) => return b,
                Message::Text(_) | Message::Ping(_) | Message::Pong(_) => {}
                other => panic!("unexpected frame {other:?}"),
            }
        }
    })
    .await
    .expect("binary frame within 2 s")
}

fn read_jsonl(path: &std::path::Path) -> Vec<serde_json::Value> {
    use std::io::BufRead;
    let f = std::fs::File::open(path).expect("open zst");
    let dec = zstd::stream::read::Decoder::new(f).expect("open zstd decoder");
    std::io::BufReader::new(dec)
        .lines()
        .map(|l| serde_json::from_str(&l.unwrap()).expect("jsonl line"))
        .collect()
}

/// The inbound half: a consumer's echo (with and without clock stamps), GazeDeck's
/// ping round trip and a JSON note land in the consumer stream stamped on arrival;
/// junk is counted, not stored; the first frame is the hello. Outbound is unchanged.
#[tokio::test]
async fn echoes_pongs_and_notes_reach_the_session_and_junk_is_counted() {
    use crate::recording::{DeviceRegistration, Recording, GazeRow, CONSUMER_FILE};
    let base = std::env::temp_dir().join(format!("gazedeck-bcast-{}", uuid::Uuid::new_v4()));
    let reg = DeviceRegistration {
        device_id: 7,
        label: "Pupil Neon 1".into(),
        device_type: crate::device::DeviceType::Neon,
        hardware_id: "t".into(),
        video_ext: "h264".into(),
        video_format: "h264-annex-b".into(),
        calibration: crate::camera::CalibrationData::identity(),
        configured_gaze_hz: None,
        surfaces: vec![crate::recording::SurfaceSnapshot { name: "Surface 1".into(), width_mm: 297.0, height_mm: 210.0, tag_ids: vec![], tag_layouts: vec![] }],
        validation_surface: 0,
        validation_targets_norm: vec![],
        validation_targets_mm: vec![],
        validation_accuracy_threshold_deg: crate::surface::DEFAULT_ACCURACY_THRESHOLD_DEG,
        clock: Default::default(),
        log: Arc::new(|_: u32, _: &str, _: &str, _| {}),
    };
    let sess = Arc::new(
        Recording::new_in(base.clone(), Some("bcast".into()), vec![reg])
            .expect("session"),
    );
    let slot = crate::current::current(Some(sess.clone()));
    let mut b = Broadcaster::start("127.0.0.1", 0, &Hello::default(), slot, quiet()).await.expect("start");
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}", b.port))
        .await
        .expect("connect");

    let first = ws.next().await.expect("open").expect("ok");
    let Message::Text(hello) = first else { panic!("first frame must be the hello, got {first:?}") };
    let hello: serde_json::Value = serde_json::from_str(hello.as_str()).unwrap();
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["protocol"], "gazedeck-gaze/1");
    assert_eq!(hello["echo"].as_array().unwrap().len(), 4);

    // A gaze row the echoes answer for, emitted before the packet goes out.
    let ts = 1_772_000_000.005;
    sess.emit_gaze(7, GazeRow {
        surface: None,
        surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(ts),
        x_px: 1.0, y_px: 1.0, valid: Some(true), source_seq: None,
        raw_x_norm: 0.5, raw_y_norm: 0.5, used_pose_device_ts: None,
        eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        interpolated_to_device_ts: None,
        x_norm: Some(0.5), y_norm: Some(0.5), x_mm: Some(1.0), y_mm: Some(1.0),
        dropped_by_freshness: false, refusal: None, latency_ms: Some(0.5), carried_deg: None,
    });
    let emitted_at = host_wall_s();
    b.data_tx.send(Outbound::Frame(sample(7, ts, 0.5, 0.5, true))).await.unwrap();
    let packet = next_binary(&mut ws).await;

    // Echo it without and with consumer times, then junk and notes. The
    // frame itself sent back is not an echo any more: it is counted junk.
    assert_eq!(read_slot(&packet, 1).to_bits(), ts.to_bits());
    let echo = |recv: f64, done: f64| -> Vec<u8> {
        [7.0, ts, recv, done].iter().flat_map(|v| v.to_le_bytes()).collect()
    };
    ws.send(Message::Binary(echo(f64::NAN, f64::NAN).into())).await.unwrap();
    ws.send(Message::Binary(echo(1_772_000_000_012.4, 1_772_000_000_012.9).into())).await.unwrap();
    ws.send(Message::Binary(packet.clone())).await.unwrap();
    ws.send(Message::Text(r#"{"type":"probe-geometry","square_mm":{"x":10,"y":10,"w":40,"h":40}}"#.into()))
        .await
        .unwrap();
    ws.send(Message::Text("not json".into())).await.unwrap();

    // Keep the client polled so the library answers GazeDeck's pings.
    let _ = tokio::time::timeout(std::time::Duration::from_millis(1600), async {
        while ws.next().await.is_some() {}
    })
    .await;

    assert_eq!(b.echo_count.load(Ordering::Relaxed), 2);
    // The live round trip: the echo was matched to its emission in the
    // ring and timed, loopback-fast; and after a ping tick the connection
    // counts as echoing.
    let last = b.c_rt_last_us.load(Ordering::Relaxed);
    assert!(last > 0 && last < 1_000_000, "live echo round trip {last} µs");
    assert_eq!(b.echoing_clients.load(Ordering::Relaxed), 1, "one connection, echoing");
    assert_eq!(b.client_count.load(Ordering::Relaxed), 1);
    b.stop();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    sess.stop().expect("footer.json is written");

    let rows = read_jsonl(&sess.session_dir.join(CONSUMER_FILE));
    let echoes: Vec<_> = rows.iter().filter(|r| r["kind"] == "echo").collect();
    assert_eq!(echoes.len(), 2);
    for e in &echoes {
        assert_eq!(e["device_id"], 7);
        assert_eq!(e["device_ts"], ts, "the echo keys the gaze row bit-for-bit");
        assert!(e["wall_ts"].as_f64().unwrap() >= emitted_at, "arrival cannot precede emission");
        assert!(e["peer"].as_str().unwrap().starts_with("127.0.0.1:"));
    }
    assert!(echoes[0]["recv_ms_k"].is_null());
    assert_eq!(echoes[1]["recv_ms_k"], 1_772_000_000_012.4);
    assert_eq!(echoes[1]["done_ms_k"], 1_772_000_000_012.9);

    let pongs: Vec<_> = rows.iter().filter(|r| r["kind"] == "pong").collect();
    assert!(!pongs.is_empty(), "at least one ping was answered within 1.6 s");
    let rtt = pongs[0]["rtt_ms"].as_f64().unwrap();
    assert!(rtt > 0.0 && rtt < 1000.0, "loopback pong rtt {rtt} ms");
    assert!(b.last_pong_rtt_us.load(Ordering::Relaxed) > 0);

    let notes: Vec<_> = rows.iter().filter(|r| r["kind"] == "note").collect();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0]["raw"]["type"], "probe-geometry");

    let footer: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(sess.session_dir.join("footer.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(footer["totals"]["echo_rows"], 2);
    assert_eq!(footer["totals"]["note_rows"], 1);
    assert_eq!(footer["totals"]["consumer_malformed"], 2, "the frame sent back whole and non-JSON text");
    assert_eq!(footer["totals"]["consumer_complete"], true);

    std::fs::remove_dir_all(&base).ok();
}

/// Regression guard for the accept-loop leak: after `stop()` the port is rebindable
/// and clients observe the close (the accept task once ran to process exit).
#[tokio::test]
async fn stop_releases_port_and_disconnects_clients() {
    let mut b = Broadcaster::start("127.0.0.1", 0, &Hello::default(), crate::current::current(None), quiet())
        .await
        .expect("start");
    let port = b.port;
    assert_ne!(port, 0, "ephemeral bind must report the real port");

    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}"))
            .await
            .expect("client connect");
    b.data_tx.send(Outbound::Frame(sample(3, 1.0, 0.25, 0.75, true)))
        .await
        .expect("send sample");
    let packet = next_binary(&mut ws).await;
    assert_eq!(packet.len(), frame_bytes(1));

    b.stop();

    // Client sees the connection end...
    let closed = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            match ws.next().await {
                None | Some(Ok(Message::Close(_))) | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            }
        }
    })
    .await;
    assert!(closed.is_ok(), "client must disconnect after stop()");

    // ...and the port frees up for a rebind.
    let mut rebound = false;
    for _ in 0..40 {
        if TcpListener::bind(("127.0.0.1", port)).await.is_ok() {
            rebound = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(rebound, "port {port} must be released after stop()");
}

/// Only the profile's surfaces are written: records past `surfaces` never
/// reach the wire, whatever they hold.
#[test]
fn build_packet_writes_the_profiles_records_only() {
    let mut pool = PacketPool::new();
    let mut f = sample(7, 1.5, -2.5, 3.5, true);
    f.records[1] = WireRecord::projected(9.0, 9.0, [9.0; 3]);
    let p = pool.build_packet(&f);
    assert_eq!(p.len(), frame_bytes(1));
    let h = WireHeader::FIELDS.len();
    assert_eq!(read_slot(&p, 0), 7.0);
    assert_eq!(read_slot(&p, 1), 1.5);
    assert_eq!((read_slot(&p, h), read_slot(&p, h + 1), read_slot(&p, h + 2)), (-2.5, 3.5, 1.0));
}

#[test]
fn build_packet_handles_extreme_values() {
    let mut pool = PacketPool::new();
    let p = pool.build_packet(&sample(u32::MAX, f64::MIN_POSITIVE, f64::INFINITY, f64::NEG_INFINITY, true));
    let read = |i: usize| f64::from_le_bytes(p[i * 8..(i + 1) * 8].try_into().unwrap());
    let h = WireHeader::FIELDS.len();
    assert_eq!(read(0), f64::from(u32::MAX));
    assert_eq!(read(1), f64::MIN_POSITIVE);
    assert!(read(h).is_infinite() && read(h) > 0.0);
    assert!(read(h + 1).is_infinite() && read(h + 1) < 0.0);
}

/// Pin the zero-copy contract: cloning a packet is a refcount bump; `as_ptr()` equality keeps a `Vec<u8>` regression loud.
#[test]
fn build_packet_clone_shares_buffer() {
    let mut pool = PacketPool::new();
    let p1 = pool.build_packet(&sample(1, 0.0, 0.0, 0.0, true));
    let p2 = p1.clone();
    assert_eq!(p1.as_ptr(), p2.as_ptr(), "Bytes::clone must share the same backing buffer");
}

// -- pool invariants -----------------------------------------------------

/// Consecutive packets from one chunk occupy adjacent slots in one allocation; pins
/// against `Bytes::copy_from_slice` per packet.
#[test]
fn pool_packs_consecutive_packets_in_one_chunk() {
    let mut pool = PacketPool::new();
    let a = pool.build_packet(&sample(1, 0.0, 0.0, 0.0, true));
    let b = pool.build_packet(&sample(2, 0.0, 0.0, 0.0, true));
    let a_addr = a.as_ptr() as usize;
    let b_addr = b.as_ptr() as usize;
    assert_eq!(
        b_addr, a_addr + frame_bytes(1),
        "consecutive pool packets must be contiguous in memory \
         (got a={a_addr:#x} b={b_addr:#x})"
    );
}

/// Spanning many chunks preserves every packet's contents across `split_to` rollover.
#[test]
fn pool_preserves_data_across_chunk_boundaries() {
    let mut pool = PacketPool::new();
    let n = (POOL_CHUNK_BYTES / frame_bytes(1)) * 3 + 17; // ~3 chunks worth
    let packets: Vec<Bytes> = (0..n)
        .map(|i| pool.build_packet(&sample(i as u32, i as f64, 0.0, 0.0, true)))
        .collect();

    for (i, p) in packets.iter().enumerate() {
        let dev_id = f64::from_le_bytes(p[0..8].try_into().unwrap());
        let ts = f64::from_le_bytes(p[8..16].try_into().unwrap());
        assert_eq!(dev_id as u32, i as u32, "packet {i} dev_id corrupted");
        assert_eq!(ts as usize, i, "packet {i} ts corrupted");
    }
}

/// Subscribers holding `Bytes` from a chunk keep its storage alive after the pool
/// rolls over (a slow client must not see freed memory); asserted by re-reading content.
#[test]
fn old_packets_survive_pool_chunk_rollover() {
    let mut pool = PacketPool::new();
    let early = pool.build_packet(&sample(0xCAFEBABE, 1.0, 2.0, 3.0, true));
    let x_at = 8 * WireHeader::FIELDS.len();
    let early_x = f64::from_le_bytes(early[x_at..x_at + 8].try_into().unwrap());

    for _ in 0..(POOL_CHUNK_BYTES / frame_bytes(1)) * 4 {
        let _ = pool.build_packet(&sample(0, 0.0, 0.0, 0.0, true));
    }

    let dev_id = f64::from_le_bytes(early[0..8].try_into().unwrap());
    let x_after = f64::from_le_bytes(early[x_at..x_at + 8].try_into().unwrap());
    assert_eq!(dev_id as u32, 0xCAFEBABE);
    assert_eq!(early_x, 2.0);
    assert_eq!(x_after, 2.0, "Bytes from rolled-over chunk lost its data");
}

/// A connection whose broadcast queue (256) overran before it ran gets the newest
/// 256 packets; every packet skipped behind it is counted. Overrun before the
/// connection exists, so no socket buffer size enters.
#[tokio::test]
async fn a_consumer_behind_its_queue_has_every_skipped_packet_counted() {
    let (tx, rx) = broadcast::channel::<Message>(256);
    let mut pool = PacketPool::new();
    let sent = 1000u32;
    for i in 0..sent {
        tx.send(Message::Binary(pool.build_packet(&sample(7, f64::from(i), 0.5, 0.5, true)))).unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().unwrap().port();
    let hello = Utf8Bytes::from(Hello::default().to_json());
    let (_published_tx, published) = watch::channel(hello.clone());
    let lagged = Arc::new(AtomicU64::new(0));
    let sinks = InboundSinks {
        evidence: crate::current::current(None),
        echo_count: Arc::default(),
        pong_rtt_us: Arc::default(),
        without_session: Arc::default(),
        lagged: lagged.clone(),
        ring: Arc::new(Mutex::new(EmissionRing::new())),
        echo_window: Arc::default(),
        c_rt_last_us: Arc::default(),
        echoing_clients: Arc::default(),
        on_consumer_left: quiet(),
    };
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        handle_client(stream, Arc::from("test"), rx, hello, published, Arc::new(AtomicUsize::new(1)), sinks).await;
    });
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}")).await.expect("connect");
    next_hello(&mut ws).await;
    let mut delivered = 0u64;
    loop {
        let p = next_binary(&mut ws).await;
        if delivered == 0 {
            assert_eq!(read_slot(&p, 1), f64::from(sent - 256), "oldest packet still queued");
        }
        delivered += 1;
        if read_slot(&p, 1) == f64::from(sent - 1) {
            break;
        }
    }
    let missed = lagged.load(Ordering::Relaxed);
    assert_eq!(delivered, 256);
    assert_eq!(missed, u64::from(sent) - 256);
    assert_eq!(delivered + missed, u64::from(sent), "every packet delivered or counted");
    drop(ws);
    drop(tx);
    server.await.unwrap();
}

/// Two devices at 200 Hz, every sample sent (refused ones too, since
/// `gazedeck-gaze/1`), eight surfaces each, into one broadcaster with a
/// consumer reading: the shared fan-in never refuses a frame. The gaze task
/// uses `try_send`, so a `Full` here is a `broadcast_fanin_drops` live.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_devices_at_200_hz_fill_no_fan_in_slot() {
    let mut b = Broadcaster::start("127.0.0.1", 0, &Hello::default(), crate::current::current(None), quiet())
        .await
        .expect("start");
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}", b.port))
        .await
        .expect("connect");
    next_hello(&mut ws).await;
    let per_device = 400u32;
    let producers: Vec<_> = [1u32, 2].into_iter().map(|dev| {
        let tx = b.data_tx.clone();
        tokio::spawn(async move {
            let mut full = 0u32;
            let mut tick = tokio::time::interval(std::time::Duration::from_millis(5));
            for i in 0..per_device {
                tick.tick().await;
                let f = frame_of(dev, f64::from(i), &[WireRecord::refused(-1); MAX_SURFACES]);
                if tx.try_send(Outbound::Frame(f)).is_err() {
                    full += 1;
                }
            }
            full
        })
    }).collect();
    let mut received = 0u32;
    while received < 2 * per_device {
        let p = next_binary(&mut ws).await;
        assert_eq!(p.len(), frame_bytes(MAX_SURFACES));
        received += 1;
    }
    for p in producers {
        assert_eq!(p.await.unwrap(), 0, "no frame refused at the fan-in");
    }
    assert_eq!(b.consumer_lagged.load(Ordering::Relaxed), 0);
    b.stop();
}

fn quiet() -> ConsumerLeftFn {
    Arc::new(|_: &str, _: usize, _: Option<u16>| {})
}

type Reports = Arc<Mutex<Vec<(String, usize, Option<u16>)>>>;

/// A `ConsumerLeftFn` that keeps every call.
fn reporter() -> (ConsumerLeftFn, Reports) {
    let seen: Reports = Arc::default();
    let s = seen.clone();
    (Arc::new(move |peer: &str, remaining: usize, code: Option<u16>| s.lock().push((peer.to_string(), remaining, code))), seen)
}

/// An empty recording in its own temp folder, as the app opens one.
fn open_recording() -> Arc<Recording> {
    let base = std::env::temp_dir().join(format!("gazedeck-bcast-{}", uuid::Uuid::new_v4()));
    Arc::new(Recording::new_in(base, Some("p52".into()), vec![]).expect("recording"))
}

/// The journal's consumer rows as `(type, peer)`, in file order.
fn consumer_rows(rec: &Recording) -> Vec<(&'static str, String)> {
    rec.journal_rows()
        .into_iter()
        .filter_map(|r| match r.row {
            JournalEvent::ConsumerConnected { peer, .. } => Some(("Connected", peer)),
            JournalEvent::ConsumerDisconnected { peer, .. } => Some(("Disconnected", peer)),
            _ => None,
        })
        .collect()
}

/// The server-side `ip:port` of a client: its local address.
fn peer_of(ws: &Client) -> String {
    let tokio_tungstenite::MaybeTlsStream::Plain(s) = ws.get_ref() else { panic!("plain socket") };
    s.local_addr().unwrap().to_string()
}

/// Yields (I/O polled, tokio time untouched, so it also works with time paused and held) until
/// `cond`, or panics after 10 s of wall time.
async fn until(what: &str, cond: impl Fn() -> bool) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !cond() {
        assert!(std::time::Instant::now() < end, "timed out waiting for {what}");
        tokio::task::yield_now().await;
    }
}

/// Lets every task that can run, run.
async fn settle() {
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
}

async fn close_normally(ws: &mut Client) {
    use tokio_tungstenite::tungstenite::protocol::{frame::coding::CloseCode, CloseFrame};
    ws.close(Some(CloseFrame { code: CloseCode::Normal, reason: "".into() })).await.expect("close");
}

/// The connection's first ping: its immediate tick is spent, the next is at most one period away.
async fn first_ping(ws: &mut Client) {
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while !matches!(ws.next().await, Some(Ok(Message::Ping(_)))) {}
    })
    .await
    .expect("a ping");
}

/// A consumer present through part of a recording: `ConsumerConnected` then `ConsumerDisconnected`
/// under its `ip:port`, after the start rows, with the close code it sent; one report, none left.
#[tokio::test]
async fn a_consumer_session_is_journalled_connect_and_disconnect() {
    let rec = open_recording();
    rec.emit_journal(JournalEvent::SceneLagInForce { device_id: 1, lag_ms: 0.0, episode_id: None }).unwrap();
    rec.emit_journal(JournalEvent::BatteryReading { device_id: 1, level_pct: 80, charging: None, age_s: 0 }).unwrap();
    let (report, reports) = reporter();
    let mut b = Broadcaster::start("127.0.0.1", 0, &Hello::default(), crate::current::current(Some(rec.clone())), report)
        .await
        .expect("start");
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}", b.port)).await.expect("connect");
    let peer = peer_of(&ws);
    next_hello(&mut ws).await;
    until("the Connected row", || consumer_rows(&rec).len() == 1).await;
    assert_eq!(b.client_count.load(Ordering::Relaxed), 1);
    close_normally(&mut ws).await;
    until("the report", || !reports.lock().is_empty()).await;

    let rows = rec.journal_rows();
    let types: Vec<String> = rows
        .iter()
        .map(|r| serde_json::to_value(&r.row).unwrap()["type"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(types, ["SceneLagInForce", "BatteryReading", "ConsumerConnected", "ConsumerDisconnected"]);
    assert_eq!(consumer_rows(&rec), [("Connected", peer.clone()), ("Disconnected", peer.clone())]);
    let JournalEvent::ConsumerConnected { connected_wall_ts, .. } = rows[2].row else { panic!("Connected") };
    assert!(connected_wall_ts <= rows[2].wall_ts, "handshake precedes its row");
    assert!(matches!(rows[3].row, JournalEvent::ConsumerDisconnected { close_code: Some(1000), .. }));
    assert_eq!(*reports.lock(), [(peer, 0, Some(1000))]);
    assert_eq!(b.client_count.load(Ordering::Relaxed), 0);
    b.stop();
    rec.stop().expect("stop");
}

/// A consumer connected before Start is journalled in the new recording within one ping period of
/// its publish (tokio time paused after the connection's first tick); closing after Stop adds no
/// row, no report and no journal failure.
#[tokio::test]
async fn a_consumer_present_at_recording_start_is_journalled() {
    let slot = crate::current::current(None);
    let (report, reports) = reporter();
    let mut b = Broadcaster::start("127.0.0.1", 0, &Hello::default(), slot.clone(), report).await.expect("start");
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}", b.port)).await.expect("connect");
    let peer = peer_of(&ws);
    next_hello(&mut ws).await;
    first_ping(&mut ws).await;

    tokio::time::pause();
    let rec = open_recording();
    *slot.write() = Some(rec.clone());
    let published = tokio::time::Instant::now();
    while consumer_rows(&rec).is_empty() {
        assert!(published.elapsed() <= PING_PERIOD, "no Connected row one ping period after publish");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(consumer_rows(&rec), [("Connected", peer)]);
    tokio::time::resume();

    let integrity = rec.stop().expect("stop");
    let rows_at_stop = rec.journal_rows().len();
    close_normally(&mut ws).await;
    until("the close", || b.client_count.load(Ordering::Relaxed) == 0).await;
    settle().await;
    assert_eq!(rec.journal_rows().len(), rows_at_stop, "no row after Stop");
    assert!(reports.lock().is_empty(), "no report after Stop");
    assert_eq!(integrity.journal_io_failures, 0);
    assert!(integrity.journal_complete);
    b.stop();
}

/// Each consumer leaving an open recording is reported once with how many remain, the first of two
/// as well as the last; with no recording open, leaving reports nothing and writes nothing.
#[tokio::test]
async fn every_consumer_leaving_a_recording_is_reported_once() {
    let rec = open_recording();
    let slot = crate::current::current(Some(rec.clone()));
    let (report, reports) = reporter();
    let mut b = Broadcaster::start("127.0.0.1", 0, &Hello::default(), slot.clone(), report).await.expect("start");
    let url = format!("ws://127.0.0.1:{}", b.port);
    let (mut one, _) = tokio_tungstenite::connect_async(&url).await.expect("connect");
    let (mut two, _) = tokio_tungstenite::connect_async(&url).await.expect("connect");
    let (p1, p2) = (peer_of(&one), peer_of(&two));
    next_hello(&mut one).await;
    next_hello(&mut two).await;
    until("two Connected rows", || consumer_rows(&rec).len() == 2).await;

    drop(one); // no Close frame: a crash
    until("the first report", || reports.lock().len() == 1).await;
    assert_eq!(reports.lock()[0], (p1.clone(), 1, None));
    close_normally(&mut two).await;
    until("the second report", || reports.lock().len() == 2).await;
    assert_eq!(reports.lock()[1], (p2.clone(), 0, Some(1000)));

    *slot.write() = None;
    let (mut three, _) = tokio_tungstenite::connect_async(&url).await.expect("connect");
    next_hello(&mut three).await;
    until("the third counted", || b.client_count.load(Ordering::Relaxed) == 1).await;
    drop(three);
    until("the third gone", || b.client_count.load(Ordering::Relaxed) == 0).await;
    settle().await;
    assert_eq!(reports.lock().len(), 2, "no recording open: no report");
    let rows = consumer_rows(&rec);
    assert_eq!(rows.len(), 4, "{rows:?}");
    assert!(rows.contains(&("Disconnected", p1)) && rows.contains(&("Disconnected", p2)));
    b.stop();
    rec.stop().expect("stop");
}

/// A consumer present before Start that closes before its first tick in the new recording: tokio
/// time is paused and held (a running blocking task inhibits auto-advance), so no tick runs; the
/// close still writes Connected then Disconnected and reports once.
#[tokio::test]
async fn a_consumer_present_at_start_leaving_before_the_first_tick_is_reported() {
    let slot = crate::current::current(None);
    let (report, reports) = reporter();
    let mut b = Broadcaster::start("127.0.0.1", 0, &Hello::default(), slot.clone(), report).await.expect("start");
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}", b.port)).await.expect("connect");
    let peer = peer_of(&ws);
    next_hello(&mut ws).await;
    first_ping(&mut ws).await;

    tokio::time::pause();
    let (hold, held) = std::sync::mpsc::channel::<()>();
    let frozen = tokio::task::spawn_blocking(move || held.recv());
    let rec = open_recording();
    *slot.write() = Some(rec.clone());
    let published = tokio::time::Instant::now();
    drop(ws);
    until("the report", || !reports.lock().is_empty()).await;
    assert_eq!(published.elapsed(), std::time::Duration::ZERO, "no tick could run");
    assert_eq!(*reports.lock(), [(peer.clone(), 0, None)]);
    assert_eq!(consumer_rows(&rec), [("Connected", peer.clone()), ("Disconnected", peer)]);
    drop(hold);
    let _ = frozen.await;
    tokio::time::resume();
    b.stop();
    rec.stop().expect("stop");
}

/// Stop racing a close: the recording is stopped while still in the slot, then the consumer closes.
/// No row, no report, and the closed recording counts no journal failure. Slot cleared only after
/// the close: with it cleared first, `announce` finds no recording and the guard goes untested.
#[tokio::test]
async fn a_consumer_leaving_after_stop_writes_nothing() {
    let rec = open_recording();
    let slot = crate::current::current(Some(rec.clone()));
    let (report, reports) = reporter();
    let mut b = Broadcaster::start("127.0.0.1", 0, &Hello::default(), slot.clone(), report).await.expect("start");
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}", b.port)).await.expect("connect");
    next_hello(&mut ws).await;
    until("the Connected row", || consumer_rows(&rec).len() == 1).await;
    let integrity = rec.stop().expect("stop");
    let rows_at_stop = rec.journal_rows().len();
    drop(ws);
    until("the close", || b.client_count.load(Ordering::Relaxed) == 0).await;
    settle().await;
    *slot.write() = None;
    assert_eq!(rec.journal_rows().len(), rows_at_stop);
    assert!(reports.lock().is_empty(), "no report after Stop");
    assert_eq!(integrity.journal_io_failures, 0);
    assert!(integrity.journal_complete);
    b.stop();
}

/// A peer that never finishes the WebSocket handshake (silent, or sending junk) is no consumer:
/// not counted, not journalled, not reported.
#[tokio::test]
async fn a_connection_that_never_completes_the_handshake_is_not_counted() {
    use tokio::io::AsyncWriteExt;
    let rec = open_recording();
    let (report, reports) = reporter();
    let mut b = Broadcaster::start("127.0.0.1", 0, &Hello::default(), crate::current::current(Some(rec.clone())), report)
        .await
        .expect("start");
    let addr = format!("127.0.0.1:{}", b.port);
    let silent = tokio::net::TcpStream::connect(&addr).await.expect("connect");
    let mut junk = tokio::net::TcpStream::connect(&addr).await.expect("connect");
    junk.write_all(b"not an upgrade\r\n\r\n").await.unwrap();
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}")).await.expect("connect");
    next_hello(&mut ws).await;
    until("the consumer's row", || consumer_rows(&rec).len() == 1).await;
    settle().await;
    assert_eq!(b.client_count.load(Ordering::Relaxed), 1, "only the WebSocket consumer counts");
    drop(junk);
    drop(silent);
    settle().await;
    assert!(reports.lock().is_empty());
    assert_eq!(consumer_rows(&rec), [("Connected", peer_of(&ws))]);
    b.stop();
    rec.stop().expect("stop");
}
