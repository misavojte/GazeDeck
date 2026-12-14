//! The broadcaster's lifetime is the active profile, asserted on ephemeral ports (`bcast_port = 0`) so tests never contend for a real one.

use crate::config::StudyProfile;

use crate::GazeDeck;

/// A profile that binds on an ephemeral port, or on `port` when given one.
fn profile_on(port: u16) -> StudyProfile {
    StudyProfile {
        bcast_host: "127.0.0.1".into(),
        bcast_port: port,
        ..crate::session::tests::fixture_profile()
    }
}

fn gazedeck_with(port: u16) -> GazeDeck {
    let gazedeck = GazeDeck::for_tests();
    gazedeck.orchestrator().active_profile = Some(profile_on(port));
    gazedeck
}

#[tokio::test]
async fn ensure_is_idempotent() {
    let gazedeck = gazedeck_with(0);
    gazedeck.ensure_broadcaster().await.unwrap();
    let first = gazedeck.orchestrator().broadcast.handle.as_ref().unwrap().port;
    gazedeck.ensure_broadcaster().await.unwrap();
    let orch = gazedeck.orchestrator();
    assert_eq!(orch.broadcast.handle.as_ref().unwrap().port, first, "a second call rebound");
    assert!(orch.broadcast.slot.read().is_some(), "the gaze tasks' slot must be filled");
}

/// A profile switch moves the broadcaster and the slot with it: a device activated before the switch reads the slot per sample, and a stale sender feeds a consumer from a torn-down server.
#[tokio::test]
async fn switching_profile_rebinds_on_a_new_port() {
    let gazedeck = gazedeck_with(0);
    gazedeck.ensure_broadcaster().await.unwrap();
    let first = gazedeck.orchestrator().broadcast.handle.as_ref().unwrap().port;

    // A *different* explicit port, so the reconcile cannot short-circuit.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let free = listener.local_addr().unwrap().port();
    drop(listener);
    gazedeck.orchestrator().active_profile = Some(profile_on(free));
    gazedeck.ensure_broadcaster().await.unwrap();

    let orch = gazedeck.orchestrator();
    assert_eq!(orch.broadcast.handle.as_ref().unwrap().port, free);
    assert_ne!(free, first);
    assert!(orch.broadcast.slot.read().is_some());
}

#[tokio::test]
async fn no_profile_means_no_broadcaster() {
    let gazedeck = GazeDeck::for_tests();
    gazedeck.ensure_broadcaster().await.unwrap();
    let orch = gazedeck.orchestrator();
    assert!(orch.broadcast.handle.is_none());
    assert!(orch.broadcast.slot.read().is_none());
    assert!(!orch.broadcaster_status().running);
}

/// A taken port is a red pre-flight tile with the reason, not a panic or a lost profile; the next call (Start) retries.
#[tokio::test]
async fn a_taken_port_is_reported_not_fatal() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let taken = listener.local_addr().unwrap().port();
    let gazedeck = gazedeck_with(taken);

    assert!(gazedeck.ensure_broadcaster().await.is_err());
    {
        let status = gazedeck.orchestrator().broadcaster_status();
        assert!(!status.running);
        assert_eq!(status.port, taken, "the tile must name the port that failed");
        assert!(status.error.is_some(), "and why it failed");
    }

    drop(listener);
    gazedeck.ensure_broadcaster().await.unwrap();
    let status = gazedeck.orchestrator().broadcaster_status();
    assert!(status.running);
    assert!(status.error.is_none());
}

/// The whole point: a consumer keeps its connection across recordings.
#[tokio::test]
async fn stop_recording_leaves_the_broadcaster_up() {
    let gazedeck = gazedeck_with(0);
    gazedeck.ensure_broadcaster().await.unwrap();
    gazedeck.stop_recording().await.unwrap();
    assert!(gazedeck.orchestrator().broadcaster_status().running);
}


/// A bare WebSocket client on a raw socket: this crate has no WebSocket
/// dependency, and a hello needs only the handshake and text frames.
async fn ws_connect(port: u16) -> tokio::net::TcpStream {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.expect("connect");
    let request = format!(
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    s.write_all(request.as_bytes()).await.expect("upgrade request");
    // Byte by byte, so no frame byte is read with the response head.
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0u8; 1];
        s.read_exact(&mut b).await.expect("response head");
        head.push(b[0]);
    }
    assert!(head.starts_with(b"HTTP/1.1 101"), "{}", String::from_utf8_lossy(&head));
    s
}

/// WebSocket opcodes the server sends here.
const TEXT: u8 = 0x1;
const PING: u8 = 0x9;

/// The next text frame, parsed, skipping pings and packets.
async fn next_text(s: &mut tokio::net::TcpStream) -> serde_json::Value {
    serde_json::from_slice(&next_frame(s, TEXT).await).expect("text frame is JSON")
}

/// The payload of the next frame with `opcode`, skipping every other one.
async fn next_frame(s: &mut tokio::net::TcpStream, opcode: u8) -> Vec<u8> {
    // Pings come every second: a deadline over the whole skip, or a missing frame hangs instead of failing.
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let (op, payload) = next_any(s).await;
            if op == opcode {
                return payload;
            }
        }
    })
    .await
    .expect("the frame within 3 s")
}

/// The next frame's opcode and payload. Server frames are unmasked and unfragmented.
async fn next_any(s: &mut tokio::net::TcpStream) -> (u8, Vec<u8>) {
    use tokio::io::AsyncReadExt;
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        {
            let mut h = [0u8; 2];
            s.read_exact(&mut h).await.expect("frame header");
            let len = match h[1] & 0x7f {
                126 => {
                    let mut e = [0u8; 2];
                    s.read_exact(&mut e).await.expect("16-bit length");
                    u64::from(u16::from_be_bytes(e))
                }
                127 => {
                    let mut e = [0u8; 8];
                    s.read_exact(&mut e).await.expect("64-bit length");
                    u64::from_be_bytes(e)
                }
                n => u64::from(n),
            };
            let mut payload = vec![0u8; usize::try_from(len).unwrap()];
            s.read_exact(&mut payload).await.expect("frame payload");
            (h[0] & 0x0f, payload)
        }
    })
    .await
    .expect("the frame within 3 s")
}

/// Two surfaces, the second one carrying the validation targets.
fn two_surface_profile() -> StudyProfile {
    use gazedeck_core::surface::{Surface, SurfaceSet};
    let left = Surface {
        name: "Left monitor".into(),
        width_mm: 531.4,
        height_mm: 298.9,
        validation_targets: vec![],
        ..Surface::default()
    };
    let desk = Surface { name: "Desk sheet".into(), ..Surface::default() };
    StudyProfile { surfaces: SurfaceSet::new(vec![left, desk]), ..profile_on(0) }
}

/// The hello names the active profile's surfaces in record order, by name,
/// with their extent, and the index of the one validation runs on.
#[tokio::test]
async fn the_hello_names_the_active_profiles_surfaces() {
    let gazedeck = GazeDeck::for_tests();
    gazedeck.orchestrator().active_profile = Some(two_surface_profile());
    gazedeck.ensure_broadcaster().await.unwrap();
    let port = gazedeck.orchestrator().broadcast.handle.as_ref().unwrap().port;

    let mut ws = ws_connect(port).await;
    let hello = next_text(&mut ws).await;
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["protocol"], "gazedeck-gaze/1");
    assert_eq!(
        hello["surfaces"],
        serde_json::json!([
            {"name": "Left monitor", "width_mm": 531.4, "height_mm": 298.9},
            {"name": "Desk sheet", "width_mm": 297.0, "height_mm": 210.0},
        ])
    );
    assert_eq!(hello["validation_surface"], 1);
    assert_eq!(hello["record"][2]["name"], "status");
    gazedeck.stop_broadcaster();
}

/// A switch to a profile on the same host and port keeps the socket, and a
/// consumer already connected receives the new profile's hello on it.
#[tokio::test]
async fn a_profile_switch_on_the_same_port_resends_the_hello() {
    let gazedeck = gazedeck_with(0);
    gazedeck.ensure_broadcaster().await.unwrap();
    let port = gazedeck.orchestrator().broadcast.handle.as_ref().unwrap().port;

    let mut ws = ws_connect(port).await;
    let first = next_text(&mut ws).await;
    assert_eq!(first["surfaces"][0]["name"], "Surface 1");
    assert_eq!(first["validation_surface"], 0);
    // The first ping: the connection's loop is running and idle, so the new
    // hello has to come out on a later tick, not on the first one.
    next_frame(&mut ws, PING).await;

    gazedeck.orchestrator().active_profile = Some(two_surface_profile());
    gazedeck.ensure_broadcaster().await.unwrap();
    assert_eq!(
        gazedeck.orchestrator().broadcast.handle.as_ref().unwrap().port,
        port,
        "the same host and port must not rebind"
    );

    let again = next_text(&mut ws).await;
    assert_eq!(again["surfaces"][1]["name"], "Desk sheet");
    assert_eq!(again["validation_surface"], 1, "the open connection now describes the new profile");
    gazedeck.stop_broadcaster();
}

/// A consumer leaving an open recording reaches the event sink as `consumer:left` with its peer and
/// how many remain: the GUI toasts it, the CLI prints it.
#[tokio::test]
async fn consumer_left_reaches_the_event_sink_during_a_recording() {
    let (sink, seen) = crate::tests::recording_sink();
    let gazedeck = GazeDeck::for_tests_with(crate::Orchestrator::for_tests(), sink);
    gazedeck.orchestrator().active_profile = Some(profile_on(0));
    let base = std::env::temp_dir().join(format!("gazedeck-p52-{}", uuid::Uuid::new_v4()));
    let rec = std::sync::Arc::new(gazedeck_core::recording::Recording::new_in(base.clone(), Some("p52".into()), vec![]).unwrap());
    *gazedeck.orchestrator().session.evidence_slot.write() = Some(rec.clone());
    gazedeck.ensure_broadcaster().await.unwrap();
    let port = gazedeck.orchestrator().broadcast.handle.as_ref().unwrap().port;

    let mut ws = ws_connect(port).await;
    let peer = ws.local_addr().unwrap().to_string();
    next_text(&mut ws).await;
    drop(ws);
    let left = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let found = seen.lock().unwrap().iter().find_map(|e| match e {
                crate::AppEvent::ConsumerLeft { peer, remaining, close_code } => Some((peer.clone(), *remaining, *close_code)),
                _ => None,
            });
            if let Some(f) = found {
                return f;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("consumer:left within 5 s");
    assert_eq!(left, (peer, 0, None));
    gazedeck.stop_broadcaster();
    rec.stop().unwrap();
    std::fs::remove_dir_all(&base).ok();
}

const BINARY: u8 = 0x2;

/// Pushes one gaze frame through the slot the gaze tasks read, as a device would.
fn push_gaze(gazedeck: &GazeDeck) {
    push_gaze_of(gazedeck, 1);
}

/// [`push_gaze`] with frame header `device_id`.
fn push_gaze_of(gazedeck: &GazeDeck, device_id: u32) {
    use gazedeck_core::egress::broadcaster::{BroadcastPacket, Outbound, WireHeader, WireRecord};
    let tx = gazedeck.orchestrator().broadcast.slot.read().clone().expect("the slot is filled");
    let header = WireHeader { device_id: f64::from(device_id), device_ts: 1.0, gaze_surface: -1.0, eye_h_deg: 0.0, eye_v_deg: 0.0 };
    let records = [WireRecord::refused(-2); gazedeck_core::surface::MAX_SURFACES];
    tx.try_send(Outbound::Frame(BroadcastPacket { header, records, surfaces: 1, emitted_wall_s: 0.0 })).expect("queued");
}

/// A recording open on `gazedeck` with one consumer connected past its hello.
async fn recording_with_consumer(gazedeck: &GazeDeck, base: &std::path::Path) -> (std::sync::Arc<gazedeck_core::recording::Recording>, u16, tokio::net::TcpStream) {
    let rec = std::sync::Arc::new(gazedeck_core::recording::Recording::new_in(base.to_path_buf(), Some("a150".into()), vec![]).unwrap());
    gazedeck.ensure_broadcaster().await.unwrap();
    {
        let mut orch = gazedeck.orchestrator();
        orch.session.evidence = Some(rec.clone());
        *orch.session.evidence_slot.write() = Some(rec.clone());
    }
    let port = gazedeck.orchestrator().broadcast.handle.as_ref().unwrap().port;
    let mut ws = ws_connect(port).await;
    next_text(&mut ws).await;
    (rec, port, ws)
}

/// The consumer was neither dropped nor reported: it still gets gaze, and neither the event sink nor the journal heard of it leaving.
async fn assert_consumer_kept(gazedeck: &GazeDeck, ws: &mut tokio::net::TcpStream, port: u16, seen: &std::sync::Arc<std::sync::Mutex<Vec<crate::AppEvent>>>, rec: &gazedeck_core::recording::Recording) {
    assert_eq!(gazedeck.orchestrator().broadcast.handle.as_ref().map(|h| h.port), Some(port), "the broadcaster moved");
    push_gaze(gazedeck);
    assert!(!next_frame(ws, BINARY).await.is_empty(), "a gaze frame after the refusal");
    assert!(!seen.lock().unwrap().iter().any(|e| matches!(e, crate::AppEvent::ConsumerLeft { .. })), "consumer:left reported");
    let left = rec.journal_rows().into_iter().filter(|r| matches!(r.row, gazedeck_core::recording_format::JournalEvent::ConsumerDisconnected { .. }));
    assert_eq!(left.count(), 0, "ConsumerDisconnected journalled");
}

/// Ends the recording as the session does (journal finished first), then the broadcaster.
fn end(gazedeck: &GazeDeck, rec: &gazedeck_core::recording::Recording) {
    rec.stop().unwrap();
    {
        let mut orch = gazedeck.orchestrator();
        orch.session.evidence = None;
        *orch.session.evidence_slot.write() = None;
    }
    gazedeck.stop_broadcaster();
}

/// A rebind while recording would drop every consumer and journal each as gone: refused before the slot is cleared.
#[tokio::test]
async fn a_rebind_while_recording_is_refused_and_reports_nothing() {
    let (sink, seen) = crate::tests::recording_sink();
    let gazedeck = GazeDeck::for_tests_with(crate::Orchestrator::for_tests(), sink);
    gazedeck.orchestrator().active_profile = Some(profile_on(0));
    let base = std::env::temp_dir().join(format!("gazedeck-a150-{}", uuid::Uuid::new_v4()));
    let (rec, port, mut ws) = recording_with_consumer(&gazedeck, &base).await;

    let other = if port == 1 { 2 } else { 1 };
    gazedeck.orchestrator().active_profile = Some(profile_on(other));
    let e = gazedeck.ensure_broadcaster().await.unwrap_err();
    assert!(e.contains("while recording"), "{e}");
    assert_eq!(gazedeck.orchestrator().broadcast.bind_error, None, "bind_error untouched");
    assert_consumer_kept(&gazedeck, &mut ws, port, &seen, &rec).await;

    end(&gazedeck, &rec);
    let left = rec.journal_rows().into_iter().filter(|r| matches!(r.row, gazedeck_core::recording_format::JournalEvent::ConsumerDisconnected { .. }));
    assert_eq!(left.count(), 0, "ConsumerDisconnected after stop");
    std::fs::remove_dir_all(&base).ok();
}

/// Every way to change profile refuses while recording, so none reaches the rebind.
#[tokio::test]
async fn profile_changes_while_recording_keep_the_broadcaster() {
    use crate::profile_transfer::tests::{study, Lab};
    let lab = Lab::new("a150");
    let (sink, seen) = crate::tests::recording_sink();
    let gazedeck = GazeDeck::for_tests_with(crate::Orchestrator::at(lab.config(), lab.0.join("logs")), sink);
    gazedeck.orchestrator().active_profile = Some(profile_on(0));
    let other = StudyProfile { bcast_port: 1, ..study("study-other", "Other") };
    lab.save(&other);
    let free = crate::offline::test_recording::record(&lab.sessions(), &study("study-free", "Free"), 1);
    let (rec, port, mut ws) = recording_with_consumer(&gazedeck, &lab.0.join("live")).await;

    let refusals = [
        gazedeck.set_active_profile(&other.id).await.map(|_| ()),
        gazedeck.select_profile_for_run(&other.id).await.map(|_| ()),
        gazedeck.create_profile(study("study-new", "New")).await.map(|_| ()),
        gazedeck.import_profile(&serde_json::to_string(&study("study-imported", "Imported")).unwrap()).await.map(|_| ()),
        gazedeck.restore_profile_from_recording(free).await.map(|_| ()),
    ];
    for (i, r) in refusals.into_iter().enumerate() {
        let e = r.expect_err("refused while recording");
        assert!(e.contains("session is active"), "{i}: {e}");
    }
    assert_eq!(gazedeck.orchestrator().active_profile.as_ref().map(|p| p.bcast_port), Some(0), "the profile changed");
    assert_consumer_kept(&gazedeck, &mut ws, port, &seen, &rec).await;
    end(&gazedeck, &rec);
}

/// A GazeDeck recording under `base`, broadcasting on an ephemeral port, no device yet.
fn deck_recording_into(base: &std::path::Path) -> GazeDeck {
    let gazedeck = GazeDeck::for_tests();
    {
        let mut orch = gazedeck.orchestrator();
        orch.active_profile = Some(profile_on(0));
        orch.settings.log_folder = base.to_path_buf();
    }
    gazedeck
}

/// Activates a fake ready Neon through the claim `activate_device` makes, listed under the same blueprint. Hardware id = address: no label file write on rename.
fn activate(gazedeck: &GazeDeck, device_id: u32, label: &str) {
    activate_as(gazedeck, device_id, label, gazedeck_core::device::DeviceType::Neon);
}

/// As [`activate`], a `tracker` unit.
fn activate_as(gazedeck: &GazeDeck, device_id: u32, label: &str, tracker: gazedeck_core::device::DeviceType) {
    let mut bp = crate::session::tests::fake_blueprint(device_id, label, "192.0.2.1");
    bp.device_type = tracker;
    bp.address = bp.device_id_hardware.clone();
    let (device, stop_rx, done_tx) = crate::session::tests::fake_device(bp.clone(), crate::session::tests::ready_state());
    // The task's ends, dropped: a task already gone.
    drop((stop_rx, done_tx));
    let mut orch = gazedeck.orchestrator();
    orch.devices.discovered.insert(device_id, bp);
    assert!(matches!(
        crate::devices::activation::claim_and_publish(&mut orch, device_id, device),
        crate::devices::ActivationOutcome::Claimed { .. }
    ));
}

/// A consumer connected to `gazedeck`'s broadcaster, past its first hello (returned).
async fn consumer(gazedeck: &GazeDeck) -> (tokio::net::TcpStream, serde_json::Value) {
    gazedeck.ensure_broadcaster().await.unwrap();
    let port = gazedeck.orchestrator().broadcast.handle.as_ref().unwrap().port;
    let mut ws = ws_connect(port).await;
    let first = next_text(&mut ws).await;
    (ws, first)
}

/// The last hello the consumer received before a gaze frame pushed now; `before` when none came. Proves nothing is still in flight behind it.
async fn last_hello(gazedeck: &GazeDeck, ws: &mut tokio::net::TcpStream, before: serde_json::Value) -> serde_json::Value {
    push_gaze_of(gazedeck, 9999);
    let mut last = before;
    loop {
        match next_any(ws).await {
            (TEXT, p) => last = serde_json::from_slice(&p).expect("hello is JSON"),
            (BINARY, p) if f64::from_le_bytes(p[..8].try_into().unwrap()) == 9999.0 => return last,
            _ => {}
        }
    }
}

fn manifest_of(dir: &std::path::Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).expect("manifest.json")).expect("manifest is JSON")
}

fn temp_base(what: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("gazedeck-p53-{what}-{}", uuid::Uuid::new_v4()))
}

/// A consumer connected before Start learns which recording the frames go to: the session id Start opened (manifest.json's), its label and folder name. One connecting mid-recording gets the same in its first hello.
#[tokio::test]
async fn the_hello_names_the_open_recording() {
    let base = temp_base("open");
    let gazedeck = deck_recording_into(&base);
    activate(&gazedeck, 3, "Left desk");
    let (mut ws, first) = consumer(&gazedeck).await;
    assert!(first["session"].is_null(), "no recording yet");

    gazedeck.start_session(&[3], Some("P07".into()), std::time::Duration::from_secs(5)).await.expect("the start records");
    let dir = gazedeck.session_dir().expect("a recording is open");
    let session_id = gazedeck.orchestrator().session.evidence.as_ref().unwrap().session_id.clone();
    let hello = last_hello(&gazedeck, &mut ws, first).await;
    let expected = serde_json::json!({
        "session_id": session_id,
        "label": "P07",
        "folder": dir.file_name().unwrap().to_str().unwrap(),
    });
    assert_eq!(hello["session"], expected);
    assert_eq!(manifest_of(&dir)["session_id"], session_id, "the manifest's session_id");

    let port = gazedeck.orchestrator().broadcast.handle.as_ref().unwrap().port;
    let mut later = ws_connect(port).await;
    assert_eq!(next_text(&mut later).await["session"], expected, "a consumer connecting mid-recording");
    gazedeck.end_session().await.expect("stop");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// Each device the hello lists during a recording is one manifest.json entry with the same device_id, hardware_id and label: frame header id -> device directory through the manifest alone.
#[tokio::test]
async fn the_hello_devices_match_the_recordings_manifest() {
    let base = temp_base("manifest");
    let gazedeck = deck_recording_into(&base);
    activate(&gazedeck, 3, "Left desk");
    activate(&gazedeck, 5, "Right desk");
    let (mut ws, first) = consumer(&gazedeck).await;
    gazedeck.start_session(&[3, 5], Some("P01".into()), std::time::Duration::from_secs(5)).await.expect("the start records");
    let dir = gazedeck.session_dir().expect("a recording is open");
    let hello = last_hello(&gazedeck, &mut ws, first).await;
    assert_eq!(hello["session"]["label"], "P01");
    let manifest = manifest_of(&dir);
    let entries = manifest["devices"].as_array().expect("manifest devices");
    let devices = hello["devices"].as_array().expect("hello devices");
    assert_eq!(devices.len(), 2);
    for d in devices {
        let matching: Vec<_> = entries
            .iter()
            .filter(|m| m["device_id"] == d["device_id"] && m["hardware_id"] == d["hardware_id"] && m["label"] == d["label"])
            .collect();
        assert_eq!(matching.len(), 1, "{d} in {entries:?}");
        assert!(matching[0]["directory"].is_string());
    }
    gazedeck.end_session().await.expect("stop");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A consumer joins frames to manifest devices by tracker too: hello `tracker` is the manifest's `device_type`, for every tracker.
#[tokio::test]
async fn hello_tracker_equals_recorded_manifest_device_type() {
    use gazedeck_core::device::DeviceType;
    let base = temp_base("tracker");
    let gazedeck = deck_recording_into(&base);
    activate_as(&gazedeck, 3, "Left desk", DeviceType::TobiiG3);
    activate_as(&gazedeck, 5, "Right desk", DeviceType::Neon);
    let (mut ws, first) = consumer(&gazedeck).await;
    gazedeck.start_session(&[3, 5], Some("P01".into()), std::time::Duration::from_secs(5)).await.expect("the start records");
    let dir = gazedeck.session_dir().expect("a recording is open");
    let hello = last_hello(&gazedeck, &mut ws, first).await;
    let manifest = manifest_of(&dir);
    gazedeck.end_session().await.expect("stop");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
    for (id, want) in [(3, "tobii_g3"), (5, "neon")] {
        let entry = manifest["devices"].as_array().unwrap().iter().find(|m| m["device_id"] == id).unwrap_or_else(|| panic!("{id}: {manifest}"));
        let said = hello["devices"].as_array().unwrap().iter().find(|d| d["device_id"] == id).unwrap_or_else(|| panic!("{id}: {hello}"));
        assert_eq!(said["tracker"], entry["device_type"], "{id}");
        assert_eq!(entry["device_type"], want, "{id}");
    }
}

/// Stop re-sends the hello without a session; the consumer stays connected and keeps receiving gaze.
#[tokio::test]
async fn stopping_resends_the_hello_without_a_session() {
    let base = temp_base("stop");
    let gazedeck = deck_recording_into(&base);
    activate(&gazedeck, 3, "Left desk");
    let (mut ws, first) = consumer(&gazedeck).await;
    gazedeck.start_session(&[3], Some("P07".into()), std::time::Duration::from_secs(5)).await.expect("the start records");
    let open = last_hello(&gazedeck, &mut ws, first).await;
    assert!(open["session"].is_object());

    gazedeck.stop_recording().await.expect("stop");
    let stopped = last_hello(&gazedeck, &mut ws, open).await;
    assert!(stopped["session"].is_null(), "{}", stopped["session"]);
    assert_eq!(stopped["devices"][0]["device_id"], 3, "the device still streams");
    push_gaze_of(&gazedeck, 3);
    assert!(!next_frame(&mut ws, BINARY).await.is_empty(), "gaze after Stop");
    gazedeck.end_session().await.expect("end");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// end_session with two devices returns (one guard across each deactivation and its hello, no deadlock) and the consumer's last hello has no session and no device.
#[tokio::test]
async fn ending_a_session_with_two_devices_ends_with_an_empty_hello() {
    let base = temp_base("end");
    let gazedeck = deck_recording_into(&base);
    activate(&gazedeck, 3, "Left desk");
    activate(&gazedeck, 5, "Right desk");
    let (mut ws, first) = consumer(&gazedeck).await;
    gazedeck.start_session(&[3, 5], Some("P07".into()), std::time::Duration::from_secs(5)).await.expect("the start records");
    let open = last_hello(&gazedeck, &mut ws, first).await;
    assert_eq!(open["devices"].as_array().unwrap().len(), 2);

    // On its own thread and runtime: a deadlock blocks the thread in a sync lock, where no timeout on this runtime could fire; the stuck thread is left behind.
    let gazedeck = std::sync::Arc::new(gazedeck);
    let (tx, rx) = tokio::sync::oneshot::channel();
    {
        let gazedeck = gazedeck.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let _ = tx.send(rt.block_on(gazedeck.end_session()));
        });
    }
    tokio::time::timeout(std::time::Duration::from_secs(10), rx)
        .await
        .expect("end_session returns within 10 s")
        .unwrap()
        .expect("closes");
    let ended = last_hello(&gazedeck, &mut ws, open).await;
    assert!(ended["session"].is_null());
    assert_eq!(ended["devices"], serde_json::json!([]));
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A consumer connecting once Stop returned is never told of the closed recording.
#[tokio::test]
async fn a_consumer_connecting_after_stop_sees_no_session() {
    let base = temp_base("after-stop");
    let gazedeck = deck_recording_into(&base);
    activate(&gazedeck, 3, "Left desk");
    gazedeck.ensure_broadcaster().await.unwrap();
    gazedeck.start_session(&[3], Some("P07".into()), std::time::Duration::from_secs(5)).await.expect("the start records");
    gazedeck.stop_recording().await.expect("stop");
    let port = gazedeck.orchestrator().broadcast.handle.as_ref().unwrap().port;
    let mut ws = ws_connect(port).await;
    let first = next_text(&mut ws).await;
    assert!(first["session"].is_null(), "{}", first["session"]);
    assert_eq!(first["devices"][0]["label"], "Left desk");
    gazedeck.end_session().await.expect("end");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A refused Start and a Start cancelled before its publish name no session; the next Start names only its own, which has a folder.
#[tokio::test]
async fn a_refused_start_sends_no_session_hello() {
    let base = temp_base("refused");
    let gazedeck = deck_recording_into(&base);
    let (mut ws, first) = consumer(&gazedeck).await;
    gazedeck.start_session(&[], Some("P01".into()), std::time::Duration::from_secs(5)).await.expect_err("no tracker");
    let refused = last_hello(&gazedeck, &mut ws, first).await;
    assert!(refused["session"].is_null());

    activate(&gazedeck, 3, "Left desk");
    // Cancelled while opening: the commit's cancelled arm.
    let generation = *gazedeck.orchestrator().session.start_generation.borrow();
    gazedeck.cancel_start();
    let err = gazedeck.open_recording(None, Some(generation)).await.expect_err("cancelled");
    assert!(err.contains("cancelled"), "{err}");
    let cancelled = last_hello(&gazedeck, &mut ws, refused).await;
    assert!(cancelled["session"].is_null(), "{}", cancelled["session"]);

    gazedeck.start_session(&[3], Some("P01".into()), std::time::Duration::from_secs(5)).await.expect("the start records");
    let dir = gazedeck.session_dir().expect("open");
    let started = last_hello(&gazedeck, &mut ws, cancelled).await;
    assert_eq!(started["session"]["session_id"], manifest_of(&dir)["session_id"]);
    assert_eq!(started["session"]["folder"], dir.file_name().unwrap().to_str().unwrap());
    gazedeck.end_session().await.expect("end");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// Activation re-sends the hello listing the device by its frame header id before its first frame; deactivation re-sends it without.
#[tokio::test]
async fn the_hello_lists_active_devices_by_frame_id() {
    let gazedeck = gazedeck_with(0);
    let (mut ws, first) = consumer(&gazedeck).await;
    assert_eq!(first["devices"], serde_json::json!([]));
    activate(&gazedeck, 3, "Left desk");
    push_gaze_of(&gazedeck, 3);
    let (op, p) = loop {
        let (op, p) = next_any(&mut ws).await;
        if op != PING {
            break (op, p);
        }
    };
    assert_eq!(op, TEXT, "the hello comes before the device's first frame");
    let hello: serde_json::Value = serde_json::from_slice(&p).unwrap();
    let hardware_id = gazedeck.orchestrator().devices.active[&3].blueprint.device_id_hardware.clone();
    assert_eq!(
        hello["devices"],
        serde_json::json!([{"device_id": 3, "label": "Left desk", "hardware_id": hardware_id, "tracker": "neon"}])
    );
    assert_eq!(f64::from_le_bytes(next_frame(&mut ws, BINARY).await[..8].try_into().unwrap()), 3.0, "the frame's header id");

    gazedeck.deactivate_device(3);
    let gone = last_hello(&gazedeck, &mut ws, hello).await;
    assert_eq!(gone["devices"], serde_json::json!([]));
    gazedeck.stop_broadcaster();
}

/// A re-announce of an active device whose label slug another listed device now holds re-mints its listed label; the hello keeps the recorded one (the manifest's) until a rename.
#[tokio::test]
async fn a_reannounce_keeps_the_active_device_in_the_hello() {
    let base = temp_base("reannounce");
    let gazedeck = deck_recording_into(&base);
    let unit = |id| {
        let mut bp = crate::session::tests::fake_blueprint(id, "ignored", "unitA");
        bp.address = "192.0.2.7".into();
        bp
    };
    let id = gazedeck.orchestrator().devices.admit(unit(3), false);
    let listed = gazedeck.orchestrator().devices.discovered[&id].clone();
    let label = listed.label.clone();
    let (device, stop_rx, done_tx) = crate::session::tests::fake_device(listed, crate::session::tests::ready_state());
    drop((stop_rx, done_tx));
    assert!(matches!(
        crate::devices::activation::claim_and_publish(&mut gazedeck.orchestrator(), id, device),
        crate::devices::ActivationOutcome::Claimed { .. }
    ));
    let (mut ws, first) = consumer(&gazedeck).await;
    gazedeck.start_session(&[id], Some("P01".into()), std::time::Duration::from_secs(5)).await.expect("the start records");
    let dir = gazedeck.session_dir().expect("open");
    let open = last_hello(&gazedeck, &mut ws, first).await;

    // Another unit listed under the same slug, then the active one announces again.
    let mut rival = crate::session::tests::fake_blueprint(id + 1, &label, "unitB");
    rival.address = "192.0.2.8".into();
    gazedeck.orchestrator().devices.discovered.insert(id + 1, rival);
    let again = gazedeck.orchestrator().devices.admit(unit(id), false);
    assert_eq!(again, id, "the same row");
    assert_ne!(gazedeck.orchestrator().devices.discovered[&id].label, label, "re-minted in the list");

    gazedeck.stop_recording().await.expect("stop");
    let stopped = last_hello(&gazedeck, &mut ws, open).await;
    let recorded = manifest_of(&dir)["devices"][0]["label"].clone();
    assert_eq!(recorded, label);
    assert_eq!(stopped["devices"][0]["device_id"], id);
    assert_eq!(stopped["devices"][0]["label"], recorded, "the hello keeps the manifest's label");
    gazedeck.end_session().await.expect("end");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A rename of an active device outside a recording re-sends the hello with the new label.
#[tokio::test]
async fn renaming_an_active_device_resends_the_hello() {
    let gazedeck = gazedeck_with(0);
    activate(&gazedeck, 3, "Left desk");
    let (mut ws, first) = consumer(&gazedeck).await;
    assert_eq!(first["devices"][0]["label"], "Left desk");
    gazedeck.rename_device_label(3, "Window desk").await.expect("renamed");
    let renamed = last_hello(&gazedeck, &mut ws, first).await;
    assert_eq!(renamed["devices"][0]["label"], "Window desk");
    gazedeck.stop_broadcaster();
}

/// Start after a failed bind binds anew; that hello still lists the devices active before it (broadcast-only profile: no session publish hides a bind hello without them).
#[tokio::test]
async fn a_rebind_at_start_keeps_the_devices_in_the_hello() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let taken = listener.local_addr().unwrap().port();
    let gazedeck = GazeDeck::for_tests();
    gazedeck.orchestrator().active_profile = Some(StudyProfile { record_evidence: false, ..profile_on(taken) });
    assert!(gazedeck.ensure_broadcaster().await.is_err(), "the port is taken");
    activate(&gazedeck, 3, "Left desk");

    drop(listener);
    gazedeck.start_session(&[3], Some("P01".into()), std::time::Duration::from_secs(5)).await.expect("the start binds");
    let port = gazedeck.orchestrator().broadcast.handle.as_ref().expect("bound at Start").port;
    let mut ws = ws_connect(port).await;
    let first = next_text(&mut ws).await;
    assert_eq!(first["devices"][0]["device_id"], 3, "{}", first["devices"]);
    assert_eq!(first["devices"][0]["label"], "Left desk");
    gazedeck.end_session().await.expect("end");
    gazedeck.stop_broadcaster();
}

/// An activation that claimed its id and then failed leaves the consumer's last hello without it; the device active before stays listed.
#[tokio::test]
async fn a_failed_activation_resends_the_hello_without_it() {
    let gazedeck = gazedeck_with(0);
    activate(&gazedeck, 3, "Left desk");
    let (mut ws, first) = consumer(&gazedeck).await;
    activate(&gazedeck, 5, "Right desk");
    let both = last_hello(&gazedeck, &mut ws, first).await;
    assert_eq!(both["devices"].as_array().unwrap().len(), 2);

    gazedeck.rollback_activation(5, "calibration rejected".into());
    let after = last_hello(&gazedeck, &mut ws, both).await;
    let ids: Vec<_> = after["devices"].as_array().unwrap().iter().map(|d| d["device_id"].clone()).collect();
    assert_eq!(ids, [serde_json::json!(3)]);
    gazedeck.stop_broadcaster();
}
