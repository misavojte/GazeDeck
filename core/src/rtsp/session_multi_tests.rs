//! Sessions of several media against a scripted server shaped like the G3's `/live/all`, the pin on the one-media (Neon) wire behaviour, and TEARDOWN at close.
//! The fake answers as a GStreamer RTSP server does: session `a=control:*`, per-media `a=control:stream=N`, a `Content-Base` of the request URL plus `/`, `Session: <id>;timeout=60`, and `460` to a PLAY or TEARDOWN on one media's URL. Media and payload types follow the Developer Guide v1.6 §4.2.2 table; data-media encoding names are placeholders, not checked against a unit.

use std::sync::{Arc, Mutex};
use tokio::net::UdpSocket;
use super::*;
use super::super::{control::*, media_sockets::*, transport::*};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    /// `/live/all`: seven media, GStreamer-style controls and Content-Base.
    G3,
    /// One gaze media with `a=control:*` and no Content-Base: a Neon sensor.
    OneMedia,
}

/// What the fake does. Packets go out right after the PLAY reply: one Sender Report per media, then every scene packet, then every gaze packet, so the scene burst queues ahead of gaze.
#[derive(Clone, Copy)]
pub(crate) struct Fake {
    pub(crate) shape: Shape,
    /// RTP packets on the PT 96 media (the G3 shape only).
    pub(crate) scene_packets: usize,
    /// RTP packets on the gaze media (PT 99 for the G3, PT 98 for one media).
    pub(crate) gaze_packets: usize,
    /// Answer every SETUP after the first with another `Session` id.
    pub(crate) later_setup_other_session: bool,
    /// After each media's Sender Report, send another stream's: a Sender
    /// Report 1000 s off and one RTP packet, both under [`STRAY_SSRC`] and to
    /// the same client ports, as an earlier session on a reused port would.
    pub(crate) stray: bool,
    /// Name each media's stream id in the SETUP reply (`ssrc=`).
    pub(crate) name_ssrc: bool,
}

/// The stream id of [`Fake::stray`]'s packets. The real streams use their PT.
pub(crate) const STRAY_SSRC: u32 = 0xDEAD_BEEF;

impl Fake {
    pub(crate) fn g3(scene_packets: usize, gaze_packets: usize) -> Self {
        Self {
            shape: Shape::G3,
            scene_packets,
            gaze_packets,
            later_setup_other_session: false,
            stray: false,
            name_ssrc: false,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Seen {
    pub(crate) method: String,
    pub(crate) url: String,
    pub(crate) head: String,
}

impl Seen {
    pub(crate) fn header(&self, name: &str) -> Option<String> {
        extract_header(&self.head, name)
    }
}

pub(crate) struct FakeServer {
    pub(crate) port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
}

/// The session id the fake hands out at the first SETUP.
pub(crate) const FAKE_SESSION: &str = "5c8a0f31";

/// Sender Report anchors: the scene media's RTP 1000 is this Unix second, the
/// gaze media's is ten seconds later, so a report applied to the wrong media
/// shows up as a 10 s error.
pub(crate) const SCENE_ANCHOR_S: f64 = 1_772_000_000.0;
pub(crate) const GAZE_ANCHOR_S: f64 = 1_772_000_010.0;

impl FakeServer {
    pub(crate) fn url(&self) -> String {
        format!("rtsp://127.0.0.1:{}/live/all", self.port)
    }

    /// The `Content-Base` the G3 shape answers: the request URL plus `/`.
    pub(crate) fn content_base(&self) -> String {
        format!("{}/", self.url())
    }

    pub(crate) fn seen(&self, method: &str) -> Vec<Seen> {
        self.seen.lock().unwrap().iter().filter(|s| s.method == method).cloned().collect()
    }

    pub(crate) fn all_seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    pub(crate) async fn wait_for(&self, method: &str) -> Option<Seen> {
        for _ in 0..200 {
            if let Some(s) = self.seen(method).into_iter().next() {
                return Some(s);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        None
    }
}

fn sdp(shape: Shape) -> String {
    match shape {
        Shape::G3 => [
            "v=0",
            "o=- 1188340656180883 1 IN IP4 127.0.0.1",
            "s=Session streamed with GStreamer",
            "i=rtsp-server",
            "t=0 0",
            "a=tool:GStreamer",
            "a=type:broadcast",
            "a=control:*",
            "a=range:npt=now-",
            // 96 scene camera, h264 25 fps 1920x1080.
            "m=video 0 RTP/AVP 96",
            "c=IN IP4 0.0.0.0",
            "a=rtpmap:96 H264/90000",
            "a=framerate:25",
            "a=fmtp:96 packetization-mode=1;profile-level-id=640028;sprop-parameter-sets=U0NFTkVTUFM=,U0NFTkVQUFM=",
            "a=control:stream=0",
            // 97 microphone.
            "m=audio 0 RTP/AVP 97",
            "a=rtpmap:97 MPA/90000",
            "a=control:stream=1",
            // 98 eye cameras, h264 50 fps 1025x256.
            "m=video 0 RTP/AVP 98",
            "a=rtpmap:98 H264/90000",
            "a=framerate:50",
            "a=fmtp:98 packetization-mode=1;sprop-parameter-sets=RVlFU1BT,RVlFUFBT",
            "a=control:stream=2",
            // 99 gaze, 100 sync, 101 IMU, 102 events.
            "m=application 0 RTP/AVP 99",
            "a=rtpmap:99 x-gaze/90000",
            "a=control:stream=3",
            "m=application 0 RTP/AVP 100",
            "a=rtpmap:100 x-sync/90000",
            "a=control:stream=4",
            "m=application 0 RTP/AVP 101",
            "a=rtpmap:101 x-imu/90000",
            "a=control:stream=5",
            "m=application 0 RTP/AVP 102",
            "a=rtpmap:102 x-events/90000",
            "a=control:stream=6",
            "",
        ]
        .join("\r\n"),
        Shape::OneMedia => "v=0\r\nm=application 0 RTP/AVP 98\r\na=rtpmap:98 com.pupillabs.gaze1/200\r\na=control:*\r\n".to_string(),
    }
}

/// The payload type of the media a SETUP URL names: `stream=N` is PT 96 + N
/// on the G3 shape; the one media is PT 98.
fn pt_of(shape: Shape, url: &str) -> u8 {
    match shape {
        Shape::G3 => {
            let n: u8 = url.rsplit("stream=").next().and_then(|n| n.parse().ok()).expect("a stream=N control");
            96 + n
        }
        Shape::OneMedia => 98,
    }
}

/// A Sender Report anchoring RTP 1000 at `unix_s`.
fn sender_report(ssrc: u32, unix_s: f64) -> Vec<u8> {
    let mut sr = vec![0x80, 200, 0, 6];
    sr.extend_from_slice(&ssrc.to_be_bytes());
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let msw = (unix_s as u32).wrapping_add(2_208_988_800);
    sr.extend_from_slice(&msw.to_be_bytes());
    sr.extend_from_slice(&0u32.to_be_bytes());
    sr.extend_from_slice(&1000u32.to_be_bytes());
    sr.extend_from_slice(&[0; 8]);
    sr
}

/// RTP packet `k` of a media: sequence `100 + k`, timestamp `1000 + k × step`,
/// payload `[pt, k]` so a test can tell the media apart by content too.
fn rtp_packet(pt: u8, ssrc: u32, k: usize, step: u32) -> Vec<u8> {
    #[allow(clippy::cast_possible_truncation)]
    let (seq, k32) = ((100 + k) as u16, k as u32);
    let mut pkt = vec![0x80, pt | 0x80];
    pkt.extend_from_slice(&seq.to_be_bytes());
    pkt.extend_from_slice(&(1000 + k32 * step).to_be_bytes());
    pkt.extend_from_slice(&ssrc.to_be_bytes());
    #[allow(clippy::cast_possible_truncation)]
    pkt.extend_from_slice(&[pt, k as u8]);
    pkt
}

/// One media the client set up: its PT, the fake's own sockets for it, and
/// where the client asked to receive.
struct FakeMedia {
    pt: u8,
    rtp: UdpSocket,
    rtcp: UdpSocket,
    client_rtp: SocketAddr,
}

pub(crate) async fn fake_server(fake: Fake) -> FakeServer {
    use tokio::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        let (sock, _) = listener.accept().await.unwrap();
        let (rd, mut wr) = sock.into_split();
        let mut rd = BufReader::new(rd);
        let mut media: Vec<FakeMedia> = Vec::new();
        let base = format!("rtsp://127.0.0.1:{port}/live/all/");
        loop {
            let Ok((head, _)) = read_rtsp_message(&mut rd).await else { return };
            let line = head.lines().next().unwrap_or("").to_string();
            let mut words = line.split_whitespace();
            let (method, url) = (words.next().unwrap_or("").to_string(), words.next().unwrap_or("").to_string());
            let cseq = extract_header(&head, "CSeq").unwrap_or_default();
            log.lock().unwrap().push(Seen { method: method.clone(), url: url.clone(), head: head.clone() });
            // GStreamer's `handle_play` and `handle_teardown`: a URL naming
            // one media of an aggregate session (a path left over past the
            // mount, after one trailing '/' is stripped) is `no_aggregate`.
            let aggregate = url.strip_suffix('/').unwrap_or(&url) == base.trim_end_matches('/');
            if fake.shape == Shape::G3 && matches!(method.as_str(), "PLAY" | "TEARDOWN") && !aggregate {
                let reply = format!("RTSP/1.0 460 Only Aggregate Operation Allowed\r\nCSeq: {cseq}\r\n\r\n");
                if wr.write_all(reply.as_bytes()).await.is_err() {
                    return;
                }
                continue;
            }
            let reply = match method.as_str() {
                "DESCRIBE" => {
                    let body = sdp(fake.shape);
                    let content_base = match fake.shape {
                        Shape::G3 => format!("Content-Base: {base}\r\n"),
                        Shape::OneMedia => String::new(),
                    };
                    format!(
                        "RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\n{content_base}Content-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                }
                "SETUP" => {
                    let (a, b) = parse_transport_pair(&head, "client_port=").expect("UDP SETUP names client_port");
                    // Bound before the reply, so the ports advertised exist.
                    let rtp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
                    let rtcp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
                    let (sp, sq) = (rtp.local_addr().unwrap().port(), rtcp.local_addr().unwrap().port());
                    let sid = if media.is_empty() || !fake.later_setup_other_session {
                        FAKE_SESSION.to_string()
                    } else {
                        format!("{FAKE_SESSION}x")
                    };
                    let pt = pt_of(fake.shape, &url);
                    media.push(FakeMedia { pt, rtp, rtcp, client_rtp: SocketAddr::new("127.0.0.1".parse().unwrap(), a) });
                    let ssrc = if fake.name_ssrc { format!(";ssrc={:08X}", u32::from(pt)) } else { String::new() };
                    format!(
                        "RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nSession: {sid};timeout=60\r\nTransport: RTP/AVP;unicast;client_port={a}-{b};server_port={sp}-{sq}{ssrc}\r\n\r\n"
                    )
                }
                "PLAY" => {
                    let reply = format!("RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nSession: {FAKE_SESSION}\r\n\r\n");
                    if wr.write_all(reply.as_bytes()).await.is_err() {
                        return;
                    }
                    for m in &media {
                        let anchor = if m.pt == 96 { SCENE_ANCHOR_S } else { GAZE_ANCHOR_S };
                        let rtcp_dst = SocketAddr::new(m.client_rtp.ip(), m.client_rtp.port() + 1);
                        m.rtcp.send_to(&sender_report(u32::from(m.pt), anchor), rtcp_dst).await.unwrap();
                        if fake.stray {
                            m.rtcp.send_to(&sender_report(STRAY_SSRC, anchor + 1000.0), rtcp_dst).await.unwrap();
                            m.rtp.send_to(&rtp_packet(m.pt, STRAY_SSRC, 50, 0), m.client_rtp).await.unwrap();
                        }
                    }
                    // Scene first, as one burst, then gaze: 25 fps and 100 Hz
                    // at 90 kHz.
                    for (want_pt, count, step) in [(96u8, fake.scene_packets, 3_600u32), (0, fake.gaze_packets, 900)] {
                        for m in media.iter().filter(|m| if want_pt == 96 { m.pt == 96 } else { m.pt != 96 }) {
                            for k in 0..count {
                                m.rtp.send_to(&rtp_packet(m.pt, u32::from(m.pt), k, step), m.client_rtp).await.unwrap();
                            }
                        }
                    }
                    continue;
                }
                _ => format!("RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nSession: {FAKE_SESSION}\r\n\r\n"),
            };
            if wr.write_all(reply.as_bytes()).await.is_err() {
                return;
            }
        }
    });
    FakeServer { port, seen }
}

/// The receive buffer the OS gives a plain UDP socket, for comparison.
fn default_recv_buffer() -> usize {
    let plain = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket2::SockRef::from(&plain).recv_buffer_size().unwrap()
}

/// Open the G3 shape as `trackers::tobii::rtsp::connect` does: scene (PT 96, media 0) and gaze (PT 99, media 3) named directly.
async fn open_g3(server: &FakeServer) -> RtspSession {
    let mut s = RtspSession::connect("127.0.0.1", server.port).await.unwrap();
    s.describe_url(&server.url()).await.unwrap();
    s.setup_media(&[0, 3]).await.unwrap();
    let aggregate = s.aggregate_url().to_string();
    s.play_url(&aggregate).await.unwrap();
    s
}

/// The whole G3 shape: two SETUPs in one session, one aggregate PLAY, both
/// media anchored by their own Sender Report, 4 MiB asked for on all four
/// sockets, the keepalive naming the session, TEARDOWN at close.
#[tokio::test]
async fn two_media_share_one_session_one_play_and_one_teardown() {
    let server = fake_server(Fake::g3(3, 3)).await;
    let mut s = open_g3(&server).await;

    // Exactly two SETUPs: the scene camera and gaze, never audio, the eye
    // cameras, sync, IMU or events. Each on its own client port pair; the
    // second inside the session the first opened.
    let setups = server.seen("SETUP");
    assert_eq!(setups.len(), 2, "{setups:?}");
    let base = server.content_base();
    assert_eq!(setups[0].url, format!("{base}stream=0"));
    assert_eq!(setups[1].url, format!("{base}stream=3"));
    let ports: Vec<_> = setups.iter().map(|s| parse_transport_pair(&s.head, "client_port=").unwrap()).collect();
    assert_ne!(ports[0].0, ports[1].0, "each media has its own socket pair");
    assert_eq!(setups[0].header("Session"), None, "the first SETUP opens the session");
    assert_eq!(setups[1].header("Session").as_deref(), Some(FAKE_SESSION));
    assert_eq!(s.session_id.as_deref(), Some(FAKE_SESSION));
    assert_eq!(s.session_timeout_secs(), Some(60));

    // One PLAY, on the aggregate (the Content-Base), naming the session.
    let plays = server.seen("PLAY");
    assert_eq!(plays.len(), 1);
    assert_eq!(plays[0].url, base);
    assert_eq!(plays[0].header("Session").as_deref(), Some(FAKE_SESSION));

    // Both media anchored, each by its own report: scene 25 fps, gaze 100 Hz.
    let mut got: Vec<(usize, u16, f64, u8)> = Vec::new();
    while got.len() < 6 {
        let p = tokio::time::timeout(Duration::from_secs(2), s.next_synced_rtp())
            .await
            .expect("datagram within 2 s")
            .unwrap();
        if let Some(p) = p {
            got.push((p.pkt.media_id, p.pkt.sequence, p.unix_ts.secs(), p.pkt.payload[0]));
        }
    }
    for &(media_id, seq, t, pt) in &got {
        let k = f64::from(seq - 100);
        match media_id {
            0 => {
                assert_eq!(pt, 96, "media 0 carries PT 96");
                assert!((t - (SCENE_ANCHOR_S + 0.04 * k)).abs() < 1e-6, "scene {seq}: {t}");
            }
            3 => {
                assert_eq!(pt, 99, "media 3 carries PT 99");
                assert!((t - (GAZE_ANCHOR_S + 0.01 * k)).abs() < 1e-6, "gaze {seq}: {t}");
            }
            other => panic!("a packet on media {other}, which was never set up"),
        }
    }
    for media_id in [0, 3] {
        let link = s.media_link(media_id);
        assert_eq!((link.rtp_received, link.rtp_lost), (3, 0), "media {media_id}");
        assert!(s.media_clock(media_id).unwrap().sr_age_s.is_some(), "media {media_id} anchored");
    }

    // 4 MiB asked for on every media socket, not only the first pair.
    let default = default_recv_buffer();
    let pairs = s.udp.all();
    assert_eq!(pairs.len(), 2);
    for m in pairs {
        for sock in [&m.rtp, &m.rtcp] {
            let got = socket2::SockRef::from(sock).recv_buffer_size().unwrap();
            assert!(got > default, "media {}: SO_RCVBUF {got}, OS default {default}", m.media_id);
        }
    }

    // The keepalive, forced due: OPTIONS on the aggregate, naming the session.
    s.keepalive_due_at.set(Instant::now());
    s.poll_keepalive();
    let options = server.wait_for("OPTIONS").await.expect("keepalive sent");
    assert_eq!(options.url, base);
    assert_eq!(options.header("Session").as_deref(), Some(FAKE_SESSION));

    // TEARDOWN at close, on the aggregate, naming the session.
    drop(s);
    let teardown = server.wait_for("TEARDOWN").await.expect("TEARDOWN sent at close");
    assert_eq!(teardown.url, base);
    assert_eq!(teardown.header("Session").as_deref(), Some(FAKE_SESSION));
}

/// A keyframe burst on scene video must not hold gaze behind it: with 50
/// scene packets queued ahead of one gaze packet, gaze comes out second.
/// Without the moving start the read would drain all 50 first.
#[tokio::test]
async fn a_burst_on_one_media_does_not_hold_back_the_other() {
    let server = fake_server(Fake::g3(50, 1)).await;
    let mut s = open_g3(&server).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut order = Vec::new();
    for _ in 0..3 {
        let p = tokio::time::timeout(Duration::from_secs(2), s.next_rtp()).await.unwrap().unwrap();
        order.push(p.media_id);
    }
    assert!(order[..2].contains(&3), "gaze waited behind the scene burst: {order:?}");
}

/// A server that answers the second SETUP with another session did not
/// bundle the media, and one PLAY would start only one of them: refused.
#[tokio::test]
async fn a_second_setup_in_another_session_is_refused() {
    let server = fake_server(Fake { later_setup_other_session: true, ..Fake::g3(0, 0) }).await;
    let mut s = RtspSession::connect("127.0.0.1", server.port).await.unwrap();
    s.describe_url(&server.url()).await.unwrap();
    let err = s.setup_media(&[0, 3]).await.unwrap_err();
    assert!(matches!(&err, NetworkError::Payload(m) if m.contains("aggregate")), "{err}");
}

/// Unknown and repeated media ids are refused before anything is sent.
#[tokio::test]
async fn setup_media_refuses_unknown_and_repeated_ids() {
    let server = fake_server(Fake::g3(0, 0)).await;
    let mut s = RtspSession::connect("127.0.0.1", server.port).await.unwrap();
    s.describe_url(&server.url()).await.unwrap();
    assert!(s.setup_media(&[0, 7]).await.is_err(), "the SDP has media 0..=6");
    assert!(s.setup_media(&[3, 3]).await.is_err());
    assert!(server.seen("SETUP").is_empty(), "nothing sent for a refused list");
}

/// The Neon's wire behaviour pinned byte for byte: one media, no `Session` on the SETUP, PLAY on the URL given, the one-pair read path, plus TEARDOWN at close.
#[tokio::test]
async fn a_one_media_session_keeps_its_wire_behaviour() {
    let server = fake_server(Fake { shape: Shape::OneMedia, gaze_packets: 2, ..Fake::g3(0, 0) }).await;
    let url = server.url();
    let mut s = RtspSession::connect("127.0.0.1", server.port).await.unwrap();
    s.describe_url(&url).await.unwrap();
    s.setup_all().await.unwrap();
    s.play_url(&url).await.unwrap();
    assert!(matches!(s.udp, MediaSockets::One(_)), "one media reads through the one-pair select");

    let seen = server.all_seen();
    let methods: Vec<&str> = seen.iter().map(|r| r.method.as_str()).collect();
    assert_eq!(methods, ["DESCRIBE", "SETUP", "PLAY"]);
    let (p, _) = parse_transport_pair(&seen[1].head, "client_port=").unwrap();
    assert_eq!(seen[0].head, format!("DESCRIBE {url} RTSP/1.0\r\nCSeq: 1\r\nAccept: application/sdp\r\n"));
    assert_eq!(
        seen[1].head,
        format!("SETUP {url} RTSP/1.0\r\nCSeq: 2\r\nTransport: RTP/AVP;unicast;client_port={p}-{}\r\n", p + 1)
    );
    assert_eq!(
        seen[2].head,
        format!("PLAY {url} RTSP/1.0\r\nCSeq: 3\r\nRange: npt=0.000-\r\nSession: {FAKE_SESSION}\r\n")
    );

    let p = tokio::time::timeout(Duration::from_secs(2), s.next_synced_rtp()).await.unwrap().unwrap();
    assert_eq!(p.expect("anchored by the SR").pkt.media_id, 0);

    drop(s);
    let teardown = server.wait_for("TEARDOWN").await.expect("TEARDOWN at close");
    assert_eq!(teardown.head, format!("TEARDOWN {url} RTSP/1.0\r\nCSeq: 4\r\nSession: {FAKE_SESSION}\r\n"));
}

/// No TEARDOWN from a session that never got a `Session` id: there is
/// nothing on the server to tear down.
#[tokio::test]
async fn no_teardown_before_a_session_exists() {
    let server = fake_server(Fake::g3(0, 0)).await;
    let mut s = RtspSession::connect("127.0.0.1", server.port).await.unwrap();
    s.describe_url(&server.url()).await.unwrap();
    drop(s);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(server.seen("TEARDOWN").is_empty());
}

/// The fake's GStreamer check, as a positive control: a PLAY on one media's
/// URL inside the aggregate session is refused with 460, so a connect that
/// PLAYed there would fail against it as it would on a GStreamer server.
#[tokio::test]
async fn the_g3_fake_refuses_a_play_on_one_media() {
    let server = fake_server(Fake::g3(1, 1)).await;
    let mut s = RtspSession::connect("127.0.0.1", server.port).await.unwrap();
    s.describe_url(&server.url()).await.unwrap();
    s.setup_media(&[0, 3]).await.unwrap();
    let err = s.play_url(&format!("{}stream=0", server.content_base())).await.unwrap_err();
    assert!(matches!(&err, NetworkError::RtspStatus { line } if line.contains("460")), "{err}");
}

/// A control connection already known lost (closed, or `454`) gets no
/// TEARDOWN: there is no session left on it to end.
#[tokio::test]
async fn no_teardown_on_a_control_connection_known_lost() {
    let server = fake_server(Fake::g3(0, 0)).await;
    let s = open_g3(&server).await;
    s.control_lost.store(true, Ordering::Release);
    drop(s);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(server.seen("TEARDOWN").is_empty(), "{:?}", server.all_seen());
}

/// A keepalive cut short by a partial write is finished before the TEARDOWN,
/// so the server reads two whole requests, not one garbled one.
#[tokio::test]
async fn a_half_written_keepalive_is_finished_before_the_teardown() {
    let server = fake_server(Fake::g3(0, 0)).await;
    let s = open_g3(&server).await;
    let options = format!("OPTIONS {} RTSP/1.0\r\nCSeq: 9\r\nSession: {FAKE_SESSION}\r\n\r\n", s.aggregate_url());
    let (head, tail) = options.as_bytes().split_at(20);
    assert_eq!(s.writer.try_write(head).unwrap(), head.len());
    *s.keepalive_tail.borrow_mut() = tail.to_vec();
    drop(s);
    let teardown = server.wait_for("TEARDOWN").await.expect("TEARDOWN at close");
    let options = server.seen("OPTIONS");
    assert_eq!(options.len(), 1, "{:?}", server.all_seen());
    assert_eq!(options[0].header("CSeq").as_deref(), Some("9"));
    assert_eq!(options[0].header("Session").as_deref(), Some(FAKE_SESSION));
    let methods: Vec<String> = server.all_seen().into_iter().map(|r| r.method).collect();
    assert_eq!(methods[methods.len() - 2..], ["OPTIONS", "TEARDOWN"]);
    assert_eq!(teardown.header("CSeq").as_deref(), Some("5"), "CSeq runs on from PLAY");
}

/// `close` sends the TEARDOWN once: a second call, and the drop after it,
/// send nothing more.
#[tokio::test]
async fn close_is_idempotent() {
    let server = fake_server(Fake::g3(0, 0)).await;
    let mut s = open_g3(&server).await;
    s.close();
    s.close();
    drop(s);
    server.wait_for("TEARDOWN").await.expect("TEARDOWN at close");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(server.seen("TEARDOWN").len(), 1);
}

/// Another stream on the same ports, from the device's own address (an
/// earlier session on a reused port): its packets never reach the caller and
/// its Sender Report never re-anchors the clock. With the id named in SETUP
/// and without it, on one media (the Neon's read path) and on two.
#[tokio::test]
async fn another_streams_packets_are_dropped_by_stream_id() {
    for name_ssrc in [true, false] {
        for shape in [Shape::OneMedia, Shape::G3] {
            let server = fake_server(Fake { shape, stray: true, name_ssrc, ..Fake::g3(2, 2) }).await;
            let mut s = RtspSession::connect("127.0.0.1", server.port).await.unwrap();
            s.describe_url(&server.url()).await.unwrap();
            let media = if shape == Shape::G3 {
                s.setup_media(&[0, 3]).await.unwrap();
                let aggregate = s.aggregate_url().to_string();
                s.play_url(&aggregate).await.unwrap();
                2
            } else {
                s.setup_all().await.unwrap();
                s.play_url(&server.url()).await.unwrap();
                1
            };
            for _ in 0..2 * media {
                let p = tokio::time::timeout(Duration::from_secs(2), s.next_synced_rtp())
                    .await
                    .unwrap()
                    .unwrap()
                    .expect("anchored by the real Sender Report");
                assert!(p.pkt.payload[1] < 2, "a stray packet reached the caller: {:?}", p.pkt.payload);
                let anchor = if p.pkt.payload[0] == 96 { SCENE_ANCHOR_S } else { GAZE_ANCHOR_S };
                assert!((p.unix_ts.0 - anchor).abs() < 100.0, "re-anchored by the stray report: {}", p.unix_ts.0);
            }
            let stray: u64 = s.links.values().map(|l| l.stray).sum();
            assert_eq!(stray, 2 * media, "name_ssrc {name_ssrc}: one report and one packet per media");
        }
    }
}
