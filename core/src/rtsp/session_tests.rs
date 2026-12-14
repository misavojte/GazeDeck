use super::*;
use tokio::net::UdpSocket;
use super::super::{control::*, rtp::*, sdp::*, transport::*, udp::*};

// -- header / transport parsers -------------------------------------------

#[test]
fn extract_header_is_case_insensitive_and_trims() {
    let h = "HTTP/1.1 200 OK\r\n\
             Content-Length:   42\r\n\
             Session: abc;timeout=60\r\n";
    assert_eq!(extract_header(h, "Content-Length").as_deref(), Some("42"));
    assert_eq!(extract_header(h, "session").as_deref(), Some("abc;timeout=60"));
    assert_eq!(extract_header(h, "Missing"), None);
}

#[test]
fn extract_header_skips_line_with_multibyte_at_name_boundary() {
    let h = "Sessioné: x\r\nSession: abc;timeout=60\r\n";
    assert_eq!(extract_header(h, "Session").as_deref(), Some("abc;timeout=60"));
    assert_eq!(extract_header("Content-Lengthé: 1\r\n", "Content-Length"), None);
    assert_eq!(extract_header("Session:\r\n", "Session"), None);
}

/// A SETUP reply: the server's port pair, a lone port read as a pair, an optional `source=` overriding the control
/// peer. Malformed numbers or no parameter read as `None`.
#[test]
fn parse_transport_reply_fields() {
    let h = "Transport: RTP/AVP;unicast;client_port=5000-5001;server_port=6970-6971;source=192.168.1.7\r\n";
    assert_eq!(parse_server_ports(h), Some((6970, 6971)));
    assert_eq!(parse_transport_source(h), Some("192.168.1.7".parse().unwrap()));
    assert_eq!(parse_server_ports("Transport: RTP/AVP;unicast;server_port=6970\r\n"), Some((6970, 6971)));
    assert_eq!(parse_server_ports("Transport: RTP/AVP;unicast;client_port=0-1\r\n"), None);
    assert_eq!(parse_server_ports("Transport: server_port=foo-bar\r\n"), None);
    assert_eq!(parse_server_ports(""), None);
    assert_eq!(parse_transport_source("Transport: RTP/AVP;server_port=1-2\r\n"), None);
}

/// Sequence accounting: forward gaps count as loss, a wrap is a gap of one, a reordered late packet is never negative loss.
#[test]
fn link_stats_count_forward_gaps_only() {
    let mut s = LinkStats::default();
    for seq in [10u16, 11, 12, 15, 65535, 0, 1, 0] {
        s.note(seq);
    }
    assert_eq!(s.received, 8);
    // 12→15 skips 13,14 (2); 15→65535 is 65519 ≥ 0x8000 so it reads as a reorder, not loss. 65535→0 wraps cleanly;
    // 1→0 is a late duplicate.
    assert_eq!(s.lost, 2, "{s:?}");
}

/// The bound pair is consecutive with RTP on the even port.
#[tokio::test]
async fn udp_pair_is_consecutive_and_even_first() {
    let (rtp, rtcp, port) = bind_udp_pair("127.0.0.1".parse().unwrap()).await.unwrap();
    assert_eq!(port % 2, 0);
    assert_eq!(rtp.local_addr().unwrap().port(), port);
    assert_eq!(rtcp.local_addr().unwrap().port(), port + 1);
}

// -- session against a scripted RTSP server ---------------------------------

/// A minimal loopback RTSP server: DESCRIBE one gaze media, answer SETUP as `mode` says, after PLAY send
/// `rtp_packets` RTP datagrams (plus one Sender Report) to the client's UDP ports.
async fn scripted_server(mode: ServerMode, rtp_packets: usize) -> u16 {
    use tokio::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (sock, _) = listener.accept().await.unwrap();
        let (rd, mut wr) = sock.into_split();
        let mut rd = BufReader::new(rd);
        let mut client_rtp: Option<SocketAddr> = None;
        // The server's own RTP/RTCP sockets, bound before SETUP is answered so the advertised ports exist and warm-up
        // datagrams land somewhere.
        let srv_rtp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let srv_rtcp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let (srv_rtp_port, srv_rtcp_port) =
            (srv_rtp.local_addr().unwrap().port(), srv_rtcp.local_addr().unwrap().port());
        loop {
            let (headers, _) = match read_rtsp_message(&mut rd).await {
                Ok(m) => m,
                Err(_) => return,
            };
            let line = headers.lines().next().unwrap_or("").to_string();
            let cseq = extract_header(&headers, "CSeq").unwrap_or_default();
            let method = line.split_whitespace().next().unwrap_or("");
            let reply = match method {
                "DESCRIBE" => {
                    let sdp = "v=0\r\nm=application 0 RTP/AVP 98\r\na=rtpmap:98 com.pupillabs.gaze1/200\r\na=control:*\r\n";
                    format!(
                        "RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nContent-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{sdp}",
                        sdp.len()
                    )
                }
                "SETUP" => match mode {
                    ServerMode::RefuseUdp => {
                        format!("RTSP/1.0 461 Unsupported Transport\r\nCSeq: {cseq}\r\n\r\n")
                    }
                    ServerMode::Udp => {
                        let (a, _) = parse_transport_pair(&headers, "client_port=")
                            .expect("the client asks for UDP with client_port");
                        client_rtp = Some(SocketAddr::new("127.0.0.1".parse().unwrap(), a));
                        format!(
                            "RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nSession: s1;timeout=60\r\nTransport: RTP/AVP;unicast;client_port={a}-{};server_port={srv_rtp_port}-{srv_rtcp_port}\r\n\r\n",
                            a + 1
                        )
                    }
                },
                "PLAY" => {
                    let reply = format!("RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nSession: s1\r\n\r\n");
                    wr.write_all(reply.as_bytes()).await.unwrap();
                    if let Some(dst) = client_rtp {
                        let (sock, rtcp_sock) = (&srv_rtp, &srv_rtcp);
                        // One Sender Report anchoring RTP 1000 at a plausible NTP time.
                        let mut sr = vec![0x80, 200, 0, 6];
                        sr.extend_from_slice(&[0, 0, 0, 1]); // SSRC
                        let ntp_msw: u32 = 1_772_000_000u32.wrapping_add(2_208_988_800);
                        sr.extend_from_slice(&ntp_msw.to_be_bytes());
                        sr.extend_from_slice(&0u32.to_be_bytes());
                        sr.extend_from_slice(&1000u32.to_be_bytes());
                        sr.extend_from_slice(&[0; 8]);
                        let rtcp_dst = SocketAddr::new(dst.ip(), dst.port() + 1);
                        rtcp_sock.send_to(&sr, rtcp_dst).await.unwrap();
                        for k in 0..rtp_packets {
                            #[allow(clippy::cast_possible_truncation)]
                            let seq = (100 + k) as u16;
                            let mut pkt = vec![0x80, 98 | 0x80];
                            pkt.extend_from_slice(&seq.to_be_bytes());
                            pkt.extend_from_slice(&(1000 + k as u32).to_be_bytes());
                            pkt.extend_from_slice(&[0, 0, 0, 1]);
                            pkt.extend_from_slice(&[0xAA; 9]);
                            sock.send_to(&pkt, dst).await.unwrap();
                        }
                    }
                    continue;
                }
                _ => format!("RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\n\r\n"),
            };
            if wr.write_all(reply.as_bytes()).await.is_err() {
                return;
            }
        }
    });
    port
}

#[derive(Clone, Copy)]
enum ServerMode {
    Udp,
    RefuseUdp,
}

/// The full path: SETUP with `client_port`, RTP and RTCP land on the pair, the Sender Report anchors the media,
/// packets come out timestamped and counted.
#[tokio::test]
async fn a_session_receives_anchored_packets_on_its_socket_pair() {
    let port = scripted_server(ServerMode::Udp, 3).await;
    let url = format!("rtsp://127.0.0.1:{port}/gaze");
    let mut s = RtspSession::connect("127.0.0.1", port).await.unwrap();
    s.describe_url(&url).await.unwrap();
    s.setup_all().await.unwrap();
    s.play_url(&url).await.unwrap();

    let mut got = Vec::new();
    for _ in 0..3 {
        let p = tokio::time::timeout(Duration::from_secs(2), s.next_synced_rtp()).await.expect("datagram within 2 s").unwrap();
        if let Some(p) = p {
            got.push((p.pkt.sequence, p.unix_ts.secs()));
        }
    }
    assert_eq!(got.iter().map(|g| g.0).collect::<Vec<_>>(), vec![100, 101, 102]);
    assert!((got[0].1 - 1_772_000_000.0).abs() < 1e-6, "anchored by the SR: {}", got[0].1);
    assert!((got[1].1 - got[0].1 - 0.005).abs() < 1e-6, "200 Hz clock: one tick is 5 ms");
    let link = s.media_link(0);
    assert_eq!((link.rtp_received, link.rtp_lost), (3, 0));
}

/// A server that refuses the transport ends the attempt with its status line: nothing to switch to, and the
/// supervisor's retry carries the line to the operator.
#[tokio::test]
async fn a_server_refusing_udp_fails_the_attempt_with_its_status_line() {
    let port = scripted_server(ServerMode::RefuseUdp, 0).await;
    let url = format!("rtsp://127.0.0.1:{port}/gaze");
    let mut s = RtspSession::connect("127.0.0.1", port).await.unwrap();
    s.describe_url(&url).await.unwrap();
    let err = s.setup_all().await.unwrap_err();
    assert!(
        matches!(&err, NetworkError::RtspStatus { line } if line.contains("461")),
        "{err}"
    );
}

// -- RTP payload range ------------------------------------------------------

/// Minimal RTP packet: version 2, given flags byte, no CSRC, `payload`.
fn rtp(first_byte: u8, payload: &[u8]) -> Vec<u8> {
    let mut pkt = vec![first_byte, 96, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3];
    pkt.extend_from_slice(payload);
    pkt
}

#[test]
fn rtp_payload_range_plain_packet() {
    let pkt = rtp(0x80, &[0xAA, 0xBB]);
    assert_eq!(rtp_payload_range(&pkt), Some(12..14));
}

#[test]
fn rtp_payload_range_rejects_runt() {
    assert_eq!(rtp_payload_range(&[0x80; 11]), None);
    // Header-only packet: no payload left.
    assert_eq!(rtp_payload_range(&rtp(0x80, &[])), None);
}

#[test]
fn rtp_payload_range_strips_padding() {
    // P bit set; two padding bytes, count in the last byte.
    let pkt = rtp(0xA0, &[0xAA, 0xBB, 0x00, 0x02]);
    assert_eq!(rtp_payload_range(&pkt), Some(12..14));
}

#[test]
fn rtp_payload_range_rejects_bogus_padding() {
    // Pad count of zero is malformed; count larger than payload too.
    assert_eq!(rtp_payload_range(&rtp(0xA0, &[0xAA, 0x00])), None);
    assert_eq!(rtp_payload_range(&rtp(0xA0, &[0xAA, 0xFF])), None);
}

#[test]
fn rtp_payload_range_skips_extension() {
    // X bit set; extension: 2-byte profile, length=1 word, 4 ext bytes.
    let mut ext = vec![0xDE, 0xAD, 0x00, 0x01, 1, 2, 3, 4];
    ext.extend_from_slice(&[0xAA]);
    let pkt = rtp(0x90, &ext);
    assert_eq!(rtp_payload_range(&pkt), Some(20..21));
}

#[test]
fn rtp_payload_range_rejects_truncated_extension() {
    // X bit set but too few bytes for the extension header: the extension bytes once leaked into the payload.
    let pkt = rtp(0x90, &[0xDE, 0xAD]);
    assert_eq!(rtp_payload_range(&pkt), None);
}

// -- SDP parser -----------------------------------------------------------

#[test]
fn parse_sdp_extracts_video_track_with_sprop() {
    let sdp = "\
v=0\r\n\
m=video 0 RTP/AVP 96\r\n\
a=rtpmap:96 H264/90000\r\n\
a=fmtp:96 packetization-mode=1;sprop-parameter-sets=AAAA,BBBB\r\n\
a=control:streamid=0\r\n";
    let media = parse_sdp(sdp).media;
    assert_eq!(media.len(), 1);
    let t = &media[0];
    assert_eq!(t.media_type, "video");
    assert_eq!(t.encoding, "H264");
    assert_eq!(t.clock_rate, 90_000);
    assert_eq!(t.control, "streamid=0");
    assert_eq!(t.sprop_parameter_sets, vec!["AAAA".to_string(), "BBBB".to_string()]);
}

#[test]
fn parse_sdp_handles_multiple_tracks_with_distinct_rates() {
    let sdp = "\
m=video 0 RTP/AVP 96\r\n\
a=rtpmap:96 H264/90000\r\n\
a=control:stream=0\r\n\
m=application 0 RTP/AVP 98\r\n\
a=rtpmap:98 com.pupillabs.gaze1/200\r\n\
a=control:stream=1\r\n";
    let media = parse_sdp(sdp).media;
    assert_eq!(media.len(), 2);
    assert_eq!(media[0].encoding, "H264");
    assert_eq!(media[0].clock_rate, 90_000);
    assert_eq!(media[1].encoding, "com.pupillabs.gaze1");
    assert_eq!(media[1].clock_rate, 200);
}

/// A missing media-level `a=control:` must leave the field *empty*, not synthesise `stream={id}` (a fabricated control URL): RFC 2326 §C.3 / RFC 7826 D.1.1 say the base URI applies.
#[test]
fn parse_sdp_leaves_control_empty_when_absent_rather_than_fabricating_one() {
    let sdp = "\
m=video 0 RTP/AVP 96\r\n\
a=rtpmap:96 H264/90000\r\n";
    let media = parse_sdp(sdp).media;
    assert_eq!(media.len(), 1);
    assert_eq!(media[0].control, "");
    // …and an empty control resolves to the base, verbatim.
    assert_eq!(
        resolve_control("rtsp://h:8086/?camera=world", &media[0].control),
        "rtsp://h:8086/?camera=world"
    );
}

#[test]
fn parse_sdp_skips_tracks_with_no_rtpmap() {
    let sdp = "\
m=video 0 RTP/AVP 96\r\n\
a=control:streamid=0\r\n";
    let media = parse_sdp(sdp).media;
    assert!(media.is_empty(), "media without encoding must be dropped");
}

#[test]
fn parse_sdp_captures_session_level_control_separately_from_media_level() {
    let sdp = "\
v=0\r\n\
a=control:rtsp://example.com/movie/\r\n\
m=video 0 RTP/AVP 96\r\n\
a=rtpmap:96 H264/90000\r\n\
a=control:trackID=1\r\n";
    let parsed = parse_sdp(sdp);
    assert_eq!(parsed.session_control.as_deref(), Some("rtsp://example.com/movie/"));
    assert_eq!(parsed.media[0].control, "trackID=1");
    // RFC 2326 §C.3's own worked example.
    assert_eq!(
        resolve_control("rtsp://example.com/movie/", &parsed.media[0].control),
        "rtsp://example.com/movie/trackID=1"
    );
}

// -- a=fmtp tokenisation ---------------------------------------------------

/// The discriminating pair: both forms carry the same parameters, but splitting at every whitespace dropped `sprop-parameter-sets` from the `"; "`-separated one, the commoner shape (RFC 6184 §8.1).
#[test]
fn parse_sdp_reads_sprop_from_both_space_and_no_space_fmtp_forms() {
    let spaced = "\
m=video 0 RTP/AVP 105\r\n\
a=rtpmap:105 H264/90000\r\n\
a=fmtp:105 profile-level-id=4d4032; packetization-mode=1; \
sprop-parameter-sets=Z01AMpWgCoAwfiZuAgICgAAB9AAAdTBC,aO48gA==\r\n";
    let dense = "\
m=video 0 RTP/AVP 105\r\n\
a=rtpmap:105 H264/90000\r\n\
a=fmtp:105 profile-level-id=4d4032;packetization-mode=1;\
sprop-parameter-sets=Z01AMpWgCoAwfiZuAgICgAAB9AAAdTBC,aO48gA==\r\n";
    let expected = vec![
        "Z01AMpWgCoAwfiZuAgICgAAB9AAAdTBC".to_string(),
        "aO48gA==".to_string(),
    ];
    for sdp in [spaced, dense] {
        let media = parse_sdp(sdp).media;
        assert_eq!(media[0].sprop_parameter_sets, expected, "sdp: {sdp}");
    }
}

/// `sprop` need not be the last parameter, its value legally contains `=`
/// padding, and a following parameter must not be swallowed into it.
#[test]
fn parse_sdp_keeps_base64_padding_and_a_trailing_parameter_intact() {
    let sdp = "\
m=video 0 RTP/AVP 96\r\n\
a=rtpmap:96 H264/90000\r\n\
a=fmtp:96 packetization-mode=1; \
sprop-parameter-sets=Z2QADazZQUGfnwEQAAADABAAAAMDwPFCmWA=,aOvjyyLA; \
profile-level-id=64000D\r\n";
    let media = parse_sdp(sdp).media;
    assert_eq!(
        media[0].sprop_parameter_sets,
        vec![
            "Z2QADazZQUGfnwEQAAADABAAAAMDwPFCmWA=".to_string(),
            "aOvjyyLA".to_string(),
        ]
    );
}

/// `<SPS>, <PPS>` occurs on real hardware; FFmpeg and retina do not trim around the comma, so the leading space reaches the base64 decoder, which rejects it and drops the PPS.
#[test]
fn parse_sdp_trims_whitespace_around_the_sprop_comma() {
    let sdp = "\
m=video 0 RTP/AVP 96\r\n\
a=rtpmap:96 H264/90000\r\n\
a=fmtp:96 sprop-parameter-sets=AAAA, BBBB,\r\n";
    let media = parse_sdp(sdp).media;
    assert_eq!(
        media[0].sprop_parameter_sets,
        vec!["AAAA".to_string(), "BBBB".to_string()],
        "each NAL must be trimmed and the trailing empty segment dropped"
    );
}

/// Parameter names are case-insensitive (RFC 4855 §3 / RFC 2045 §5.1); hardware ships `SizeLength`, `DecoderTag`.
/// Segments with no `=` are skipped, not errors: a trailing `;` produces one.
#[test]
fn parse_sdp_matches_fmtp_keys_case_insensitively_and_tolerates_odd_segments() {
    let sdp = "\
m=video 0 RTP/AVP 96\r\n\
a=rtpmap:96 H264/90000\r\n\
a=fmtp:96 SPROP-Parameter-Sets=AAAA; nonsense; ;\r\n";
    let media = parse_sdp(sdp).media;
    assert_eq!(media[0].sprop_parameter_sets, vec!["AAAA".to_string()]);
}

/// `a=fmtp:<pt>` with no parameters is real (Ubiquiti cameras), and an fmtp naming another format is not ours
/// (RFC 4566 §6). Neither may panic or clobber.
#[test]
fn parse_sdp_ignores_a_bare_fmtp_and_one_for_another_payload_type() {
    let bare = "\
m=video 0 RTP/AVP 96\r\n\
a=rtpmap:96 H264/90000\r\n\
a=fmtp:96\r\n";
    assert!(parse_sdp(bare).media[0].sprop_parameter_sets.is_empty());

    let wrong_pt = "\
m=video 0 RTP/AVP 96\r\n\
a=rtpmap:96 H264/90000\r\n\
a=fmtp:97 sprop-parameter-sets=AAAA\r\n";
    assert!(parse_sdp(wrong_pt).media[0].sprop_parameter_sets.is_empty());
}

// -- control-URI resolution ------------------------------------------------

/// A base carrying a query string, the Neon's shape; the RFC 3986 result (`url::Url::join`) destroys the sensor selection.
#[test]
fn resolve_control_concatenates_onto_a_query_bearing_base() {
    let base = "rtsp://192.168.1.110:5050/H264?channel=1&subtype=0&proto=Onvif";
    assert_eq!(
        resolve_control(base, "video"),
        "rtsp://192.168.1.110:5050/H264?channel=1&subtype=0&proto=Onvif/video"
    );
    assert_ne!(
        resolve_control(base, "video"),
        "rtsp://192.168.1.110:5050/video",
        "RFC 3986 resolution would drop the query; that is why this concatenates"
    );
}

#[test]
fn resolve_control_handles_star_absolute_and_trailing_slash() {
    // `*` inherits the entire base (RFC 7826 D.1.1).
    assert_eq!(resolve_control("rtsp://h:8086/?c=world", "*"), "rtsp://h:8086/?c=world");
    // Absolute wins verbatim, including schemes `starts_with("rtsp://")` missed.
    assert_eq!(
        resolve_control("rtsp://h:8086", "rtsps://other/twister.3gp"),
        "rtsps://other/twister.3gp"
    );
    // Exactly one separator, whichever side supplies it.
    assert_eq!(resolve_control("rtsp://h/a/", "b"), "rtsp://h/a/b");
    assert_eq!(resolve_control("rtsp://h/a", "/b"), "rtsp://h/a/b");
    assert_eq!(resolve_control("rtsp://h/a", "b"), "rtsp://h/a/b");
}

#[test]
fn resolve_session_base_follows_the_rfc_7826_d_1_1_precedence() {
    let request = "rtsp://h:8086/?camera=world";
    // 1. Content-Base.
    let both = "RTSP/1.0 200 OK\r\n\
                Content-Base: rtsp://h:8086/base/\r\n\
                Content-Location: rtsp://h:8086/loc/\r\n";
    assert_eq!(resolve_session_base(both, request, None), "rtsp://h:8086/base/");
    // 2. Content-Location when Content-Base is absent.
    let loc = "RTSP/1.0 200 OK\r\nContent-Location: rtsp://h:8086/loc/\r\n";
    assert_eq!(resolve_session_base(loc, request, None), "rtsp://h:8086/loc/");
    // 3. The request URI when neither is present, query intact.
    assert_eq!(resolve_session_base("RTSP/1.0 200 OK\r\n", request, None), request);
    // A relative Content-Base is unusable as a base (RFC 7826 §18.14 makes Content-Location absolute; resolving a
    // relative one needs the RFC 3986 processing this code refuses).
    let rel = "RTSP/1.0 200 OK\r\nContent-Base: base/\r\n";
    assert_eq!(resolve_session_base(rel, request, None), request);
    // An absolute session-level a=control outranks all three; `*` does not.
    assert_eq!(
        resolve_session_base(both, request, Some("rtsp://h:8086/agg/")),
        "rtsp://h:8086/agg/"
    );
    assert_eq!(resolve_session_base(both, request, Some("*")), "rtsp://h:8086/base/");
}

#[test]
fn is_absolute_uri_requires_a_colon_before_any_slash() {
    assert!(is_absolute_uri("rtsp://h/a"));
    assert!(is_absolute_uri("rtsps://h/a"));
    assert!(is_absolute_uri("RTSP://h/a")); // schemes are case-insensitive
    assert!(!is_absolute_uri("trackID=1"));
    assert!(!is_absolute_uri("/a/b:c"));
    assert!(!is_absolute_uri(""));
}

// -- Session header / keepalive interval -----------------------------------

#[test]
fn parse_session_header_keeps_the_timeout_parameter() {
    assert_eq!(parse_session_header("abc;timeout=60"), ("abc".into(), Some(60)));
    // Case-insensitive parameter name, whitespace, extra parameters.
    assert_eq!(
        parse_session_header(" abc123 ; TIMEOUT = 45 ; foo=bar"),
        ("abc123".into(), Some(45))
    );
    // No parameters at all: the RFC default applies downstream.
    assert_eq!(parse_session_header("abc"), ("abc".into(), None));
    // `timeout=0` and garbage read as "not advertised" (taken literally they would collapse the interval to its floor).
    assert_eq!(parse_session_header("abc;timeout=0").1, None);
    assert_eq!(parse_session_header("abc;timeout=x").1, None);
}

#[test]
fn keepalive_interval_is_derived_from_the_advertised_timeout() {
    // RFC default when the server advertises nothing: (60 − 5) / 2.
    assert!((keepalive_interval(None).as_secs_f64() - 27.5).abs() < 1e-9);
    assert!((keepalive_interval(Some(0)).as_secs_f64() - 27.5).abs() < 1e-9);
    // Advertised value drives it.
    assert!((keepalive_interval(Some(30)).as_secs_f64() - 12.5).abs() < 1e-9);
    // ...and wherever the derivation is non-degenerate it leaves the full margin: one poll tick plus one TCP
    // retransmit plus a scheduler stall inside the timeout, with a second slot to spare.
    for t in [8u32, 30, 60, 3_600] {
        let i = keepalive_interval(Some(t)).as_secs_f64();
        assert!(
            i + KEEPALIVE_MARGIN_S <= f64::from(t),
            "timeout {t} gave {i}, which does not leave the margin"
        );
    }
    // Below ~7 s the floor takes over: the derivation would go non-positive, and no conformant server sends such a
    // timeout (RFC 7826 §18.49 discourages under 30 s). SETUP logs it.
    assert!(
        (keepalive_interval(Some(1)).as_secs_f64() - KEEPALIVE_MIN_INTERVAL_S).abs() < 1e-9
    );
    assert!(keepalive_interval(Some(5)).as_secs_f64() < KEEPALIVE_QUIRK_INTERVAL_S);
}

// -- Stream id and source address -----------------------------------------

#[test]
fn transport_ssrc_is_read_as_hex() {
    let h = "RTSP/1.0 200 OK\r\nTransport: RTP/AVP;unicast;client_port=5000-5001;ssrc=0A1B2C3D;mode=play\r\n";
    assert_eq!(parse_transport_ssrc(h), Some(0x0A1B_2C3D));
    assert_eq!(parse_transport_ssrc("RTSP/1.0 200 OK\r\nTransport: RTP/AVP;unicast\r\n"), None);
}

/// A datagram from any address but the device's is stray, whatever port.
#[test]
fn only_the_devices_address_is_read() {
    let server: SocketAddr = "192.168.1.20:6970".parse().unwrap();
    let ok = |from: &str| matches!(UdpRead::from(UdpRead::Rtp(1), from.parse().unwrap(), server), UdpRead::Rtp(1));
    assert!(ok("192.168.1.20:6970"));
    assert!(ok("192.168.1.20:40000"), "the port is not bound by RFC 2326");
    assert!(ok("[::ffff:192.168.1.20]:6970"), "an IPv4-mapped address is the same device");
    assert!(!ok("192.168.1.21:6970"));
}

/// Locks to the first id when SETUP named none; a named id holds against
/// strays while the device's stream matches it.
#[test]
fn the_stream_id_locks() {
    let mut l = LinkStats::default();
    assert!(l.admit(7));
    assert!(!l.admit(8));
    let mut named = LinkStats { ssrc: Some(7), ..LinkStats::default() };
    assert!(named.admit(7));
    for _ in 0..200 {
        assert!(!named.admit(8));
        named.note_stray();
    }
    assert!(named.admit(7));
}

/// A named id no packet ever matched gives way to the one arriving: a server
/// naming the wrong id must not silence the media.
#[test]
fn a_named_id_that_never_matches_gives_way() {
    let mut l = LinkStats { ssrc: Some(7), ..LinkStats::default() };
    let mut admitted = None;
    for k in 0..100 {
        if l.admit(8) {
            admitted = Some(k);
            break;
        }
        l.note_stray();
    }
    assert_eq!(admitted, Some(64));
    assert!(l.admit(8));
    assert!(!l.admit(7));
}
