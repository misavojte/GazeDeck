//! `RtspSession`: the RTSP client both trackers use: connect, DESCRIBE, SETUP of one or more media, PLAY, TEARDOWN, a UDP socket pair per media, the read loop, RTCP into `clock::RtpClock`. A task of its own drains the control connection after PLAY, so no socket is read from two places.

use std::cell::{Cell, RefCell};
use crate::clock::DeviceTime;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;

use crate::error::NetworkError;
use crate::clock::rtp_clock::{
    ntp_to_unix, sr_ntp_to_unix, ClockPair, RtpClock, MediaObservation, SrRejects,
};

#[path = "session_tests.rs"]
#[cfg(test)]
mod tests;

#[path = "session_multi_tests.rs"]
#[cfg(test)]
pub(crate) mod multi_tests;

use super::sdp::*;
use super::rtp::*;
use super::udp::*;
use super::media_sockets::*;
use super::control::*;
use super::transport::*;

/// Ceiling on an RTSP message body from a peer `Content-Length`: real bodies are hundreds of bytes, more is a desynced or hostile peer, and honouring it could abort the process on allocation failure. Refused as a payload error so the supervisor reconnects.
pub(super) const MAX_RTSP_BODY_BYTES: usize = 1 << 20;

/// Ceiling on the accumulated RTSP header block. A newline-free byte stream
/// (framing desync) would otherwise grow the header buffer without bound.
pub(super) const MAX_RTSP_HEADER_BYTES: usize = 64 * 1024;

/// Process-unique id per RTSP session, so a consumer can tell one connection's clock window from its successor's after a reconnect.
pub(super) static NEXT_SESSION_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Claim the next session epoch (one sequence for both trackers).
fn next_session_epoch() -> u64 {
    NEXT_SESSION_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

pub struct RtspSession {
    epoch: u64,
    /// Control read half. `None` once handed to the drain task ([`drain_rtsp_control`]) at PLAY; a second reader would tear the message framing.
    reader: Option<BufReader<OwnedReadHalf>>,
    /// Write half, split owned (not `tokio::io::split`) so the keepalive can `try_write` from `&self`.
    writer: OwnedWriteHalf,
    /// Server address and local interface of the control connection: where UDP media sockets bind and warm up towards.
    peer_ip: IpAddr,
    local_ip: IpAddr,
    /// One UDP socket pair per media inside one RTSP session (one `Session` id, one aggregate PLAY): Neon one media, G3 `/live/all` two. See [`MediaSockets`].
    udp: MediaSockets,
    /// Where [`recv_any`] starts its scan on the next read; moved every read so no media waits behind another.
    next_first: usize,
    /// Set by the drain task when the control connection is lost or answers `454`, so the read loop (which never touches TCP) learns the session is dead.
    control_lost: Arc<AtomicBool>,
    drain: Option<tokio::task::JoinHandle<()>>,
    links: HashMap<usize, LinkStats>,
    /// RTSP request sequence number; a `Cell` because the keepalive runs from `&self` (RFC 7826 §18.20: every request advances the same counter).
    cseq: Cell<u32>,
    session_id: Option<String>,
    /// Session timeout from the SETUP response's `Session` header, seconds; `None` if none (see `keepalive_interval()`).
    session_timeout_secs: Option<u32>,
    keepalive_interval: Duration,
    /// Earliest instant [`RtspSession::poll_keepalive`] does any work; the fast path is one `Instant` read and a compare, a partial or skipped write re-arms it a poll cadence out.
    keepalive_due_at: Cell<Instant>,
    /// Unwritten tail of a keepalive request: a truncated request would make the server parse our next bytes as its rest, so a partial write is finished, never abandoned.
    keepalive_tail: RefCell<Vec<u8>>,
    /// URL the keepalive and closing TEARDOWN address: the PLAY URL (Neon per-sensor, G3 aggregate).
    keepalive_url: String,
    base_url: String,
    pub media: Vec<MediaInfo>,
    /// `media_id` → per-media clock sync state built from RTCP Sender Reports.
    clock_sync: HashMap<usize, RtpClock>,
    /// `media_id` → Sender Reports refused by the NTP plausibility gate.
    sr_rejects: HashMap<usize, SrRejects>,
    /// Datagrams are copied into it once; RTP payloads are carved off with `split_to(..).freeze()` (refcount bump): one allocation per `FRAME_BUF_CHUNK`, not per packet.
    frame_buf: bytes::BytesMut,
}

impl RtspSession {
    pub async fn connect(address: &str, port: u16) -> Result<Self, NetworkError> {
        let addr = format!("{address}:{port}");
        let tcp = TcpStream::connect(&addr)
            .await
            .map_err(NetworkError::io(format!("RTSP connect to {addr}")))?;
        // Disable Nagle's algorithm: send immediately
        tcp.set_nodelay(true).ok();
        let peer_ip = tcp.peer_addr().map_err(NetworkError::io("RTSP peer address"))?.ip();
        let local_ip = tcp.local_addr().map_err(NetworkError::io("RTSP local address"))?.ip();
        let (rd, wr) = tcp.into_split();

        let interval = keepalive_interval(None);
        Ok(Self {
            epoch: next_session_epoch(),
            // RTSP messages only: the default 8 KiB is plenty.
            reader: Some(BufReader::new(rd)),
            writer: wr,
            peer_ip,
            local_ip,
            udp: MediaSockets::Unset,
            next_first: 0,
            control_lost: Arc::new(AtomicBool::new(false)),
            drain: None,
            links: HashMap::new(),
            cseq: Cell::new(0),
            session_id: None,
            session_timeout_secs: None,
            keepalive_interval: interval,
            keepalive_due_at: Cell::new(Instant::now() + interval),
            keepalive_tail: RefCell::new(Vec::new()),
            keepalive_url: String::new(),
            // Placeholder: `describe_url` replaces it with the base URI the server declared (RFC 7826 App. D.1.1); `rtsp://host:port` dropped the Neon's `/?params` query from relative controls. Survives only for SETUP without DESCRIBE.
            base_url: format!("rtsp://{address}:{port}"),
            media: Vec::new(),
            clock_sync: HashMap::new(),
            sr_rejects: HashMap::new(),
            frame_buf: bytes::BytesMut::with_capacity(FRAME_BUF_CHUNK),
        })
    }

    /// Send DESCRIBE, resolve the session's base URI, parse the SDP for available media. Explicit URL: the Neon has one endpoint per sensor.
    /// Errors with [`NetworkError::MissingMedia`] when the SDP describes nothing this client would SETUP (else frames hit `next_rtp`'s unknown-channel arm and the 15 s guard blames the network with `StreamSilent`).
    pub async fn describe_url(&mut self, url: &str) -> Result<(), NetworkError> {
        let cseq = self.next_cseq();
        let req = format!(
            "DESCRIBE {url} RTSP/1.0\r\nCSeq: {cseq}\r\nAccept: application/sdp\r\n\r\n"
        );
        self.writer
            .write_all(req.as_bytes())
            .await
            .map_err(NetworkError::io("DESCRIBE send"))?;

        let (headers, body) = self.read_response().await?;
        let parsed = parse_sdp(&body);
        self.base_url = resolve_session_base(&headers, url, parsed.session_control.as_deref());

        // No media surviving `setup_all`'s audio skip, not "zero media": an audio-only SDP is as empty as none.
        if !parsed.media.iter().any(|t| is_streamable_media(&t.media_type)) {
            return Err(NetworkError::MissingMedia(
                "SDP described no streamable (non-audio) media",
            ));
        }
        self.media = parsed.media;
        Ok(())
    }

    /// SETUP the session's one streamable media over a fresh UDP socket pair (audio skipped). Exactly one, or refused: a server describing more needs the caller to choose by name with [`Self::setup_media`].
    pub async fn setup_all(&mut self) -> Result<(), NetworkError> {
        let streamable: Vec<usize> = (0..self.media.len())
            .filter(|&i| is_streamable_media(&self.media[i].media_type))
            .collect();
        let [i] = streamable[..] else {
            return Err(NetworkError::Payload(format!(
                "SDP describes {} streamable media; setup_all sets up exactly one per session",
                streamable.len()
            )));
        };
        self.setup_one(i).await
    }

    /// SETUP exactly the listed media, in order, inside one RTSP session: the first SETUP gets the `Session` id, later ones carry it, one PLAY on [`Self::aggregate_url`] starts all (RFC 2326 §10.4). Each media gets its own UDP socket pair. An unknown or repeated id is refused before anything is sent.
    pub async fn setup_media(&mut self, media_ids: &[usize]) -> Result<(), NetworkError> {
        for (k, &id) in media_ids.iter().enumerate() {
            if id >= self.media.len() || media_ids[..k].contains(&id) || self.udp.has(id) {
                return Err(NetworkError::Payload(format!(
                    "SETUP of media {id} refused: the SDP describes {} media and ids must be distinct",
                    self.media.len()
                )));
            }
        }
        for &id in media_ids {
            self.setup_one(id).await?;
        }
        Ok(())
    }

    async fn setup_one(&mut self, i: usize) -> Result<(), NetworkError> {
        let control = resolve_control(&self.base_url, &self.media[i].control);

        let (rtp, rtcp, rtp_port) = bind_udp_pair(self.local_ip)
            .await
            .map_err(NetworkError::io("bind UDP socket pair for RTP/RTCP"))?;
        let cseq = self.next_cseq();
        let mut req = format!(
            "SETUP {control} RTSP/1.0\r\nCSeq: {cseq}\r\nTransport: RTP/AVP;unicast;client_port={rtp_port}-{}\r\n",
            rtp_port + 1
        );
        if let Some(ref sid) = self.session_id {
            req.push_str(&format!("Session: {sid}\r\n"));
        }
        req.push_str("\r\n");
        self.writer
            .write_all(req.as_bytes())
            .await
            .map_err(NetworkError::io("SETUP send"))?;

        // `461 Unsupported Transport` ends the attempt as an `RtspStatus`: the supervisor retries and the status line reaches the operator.
        let (headers, _) = self.read_response().await?;
        self.note_setup_session(&headers)?;

        // Where the server sends from. RFC 2326 §12.39 requires `server_port` in the reply (`source` is optional); without it the warm-up has nowhere to aim and a stateful firewall has no return path: refuse.
        let (srv_rtp, srv_rtcp) = parse_server_ports(&headers).ok_or_else(|| NetworkError::Payload(
            "UDP SETUP reply carries no server_port; cannot open the return path".into(),
        ))?;
        let source = parse_transport_source(&headers).unwrap_or(self.peer_ip);
        let udp = UdpMedia {
            media_id: i,
            rtp,
            rtcp,
            server_rtp: SocketAddr::new(source, srv_rtp),
            server_rtcp: SocketAddr::new(source, srv_rtcp),
        };
        // Warm-up before PLAY so the firewall's flow entry exists when the first datagram arrives. Best effort: a failure shows as no RTP in the engine's window.
        let _ = udp.rtp.try_send_to(&[0u8; 1], udp.server_rtp);
        let _ = udp.rtcp.try_send_to(&[0u8; 1], udp.server_rtcp);
        self.udp.push(udp);
        // Stream id to accept when the server names it, else the first packet's (`LinkStats::admit`).
        self.links.entry(i).or_default().ssrc = parse_transport_ssrc(&headers);
        // Create the media's `RtpClock` now, empty, not lazily at the first plausible SR: a phone with no time source never produces one, and lazy left `clock_window` `None` for the media whose provenance most needs recording. An empty window anchors nothing. Rate is the SDP `a=rtpmap:` clock (`parse_sdp` reads missing as 90 kHz, also the G3's rate).
        let nominal_rate = f64::from(self.media[i].clock_rate);
        self.clock_sync.entry(i).or_insert_with(|| RtpClock::new(nominal_rate));
        Ok(())
    }

    /// Extract the session id and timeout from the first SETUP response (the timeout is the only defensible input to the keepalive interval). A later SETUP must answer the same id: a different one means the server did not bundle the media (RFC 2326 §10.4, `459`), so one PLAY would start only some: refused. A reply with no `Session` header keeps the held id.
    fn note_setup_session(&mut self, headers: &str) -> Result<(), NetworkError> {
        let Some(raw) = extract_header(headers, "Session") else {
            return Ok(());
        };
        let (sid, timeout) = parse_session_header(&raw);
        if sid.is_empty() {
            return Ok(());
        }
        if let Some(ref held) = self.session_id {
            if *held != sid {
                return Err(NetworkError::Payload(format!(
                    "SETUP answered Session {sid}, not the session {held} it was sent in: \
                     the server did not aggregate the media into one session"
                )));
            }
            return Ok(());
        }
        self.session_timeout_secs = timeout;
        self.keepalive_interval = keepalive_interval(timeout);
        if self.keepalive_interval.as_secs_f64() < KEEPALIVE_QUIRK_INTERVAL_S {
            log::warn!(
                "[rtsp] server advertised Session timeout={timeout:?} s: \
                 keepalives every {:.1} s, below the {KEEPALIVE_QUIRK_INTERVAL_S:.0} s \
                 that leaves room for one poll tick plus one TCP retransmit \
                 (RFC 7826 §18.49 discourages timeouts under 30 s)",
                self.keepalive_interval.as_secs_f64()
            );
        }
        self.session_id = Some(sid);
        Ok(())
    }

    /// URL for requests on the whole session (PLAY, keepalive, TEARDOWN) with several media: the base `describe_url` resolved (RFC 7826 App. D.1.1); a GStreamer-style server answers `a=control:*` and a `Content-Base` of the request URL plus `/`.
    #[must_use]
    pub fn aggregate_url(&self) -> &str {
        &self.base_url
    }

    /// Send PLAY for all media on the given URL (the per-sensor URL, or [`Self::aggregate_url`]).
    pub async fn play_url(&mut self, url: &str) -> Result<(), NetworkError> {
        let cseq = self.next_cseq();
        let mut req = format!("PLAY {url} RTSP/1.0\r\nCSeq: {cseq}\r\nRange: npt=0.000-\r\n");
        if let Some(ref sid) = self.session_id {
            req.push_str(&format!("Session: {sid}\r\n"));
        }
        req.push_str("\r\n");

        self.writer
            .write_all(req.as_bytes())
            .await
            .map_err(NetworkError::io("PLAY send"))?;

        let _ = self.read_response().await?;

        // Arm the keepalive here, not at SETUP: PLAY just refreshed the server's timer, after which the client goes write-silent.
        self.keepalive_url = url.to_string();
        self.keepalive_due_at
            .set(Instant::now() + self.keepalive_interval);

        // Media are read from their socket pairs from here; a task of its own consumes the control connection (keepalive responses, server volunteers) so its buffer never fills and a `454` still ends the session.
        let pairs = self.udp.all();
        for udp in pairs {
            let _ = udp.rtp.try_send_to(&[0u8; 1], udp.server_rtp);
            let _ = udp.rtcp.try_send_to(&[0u8; 1], udp.server_rtcp);
        }
        if !pairs.is_empty() {
            if let Some(reader) = self.reader.take() {
                self.drain = Some(tokio::spawn(drain_rtsp_control(reader, self.control_lost.clone())));
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn media_link(&self, media_id: usize) -> RtpAccounting {
        self.links.get(&media_id).map(LinkStats::view).unwrap_or_default()
    }

    /// Throttled, synchronous, non-blocking keepalive, called from the housekeeping pass between datagram reads. Never awaits: it runs on the pump's reader task and a parked write would hold up the socket read. Not due: one `Instant::now()` and a compare; due: one ~120-byte `try_write`, once per derived interval (~27 s at the RFC default). Fire-and-forget (as FFmpeg): the drain task consumes the response and a `454` there ends the session so the supervisor reconnects at once.
    pub fn poll_keepalive(&self) {
        let now = Instant::now();
        if now < self.keepalive_due_at.get() {
            return;
        }

        let Some(ref sid) = self.session_id else {
            // Nothing to keep alive before SETUP, and a request without `Session:` is not liveness (RFC 7826 §10.5).
            self.keepalive_due_at.set(now + self.keepalive_interval);
            return;
        };

        let mut tail = self.keepalive_tail.borrow_mut();
        if tail.is_empty() {
            let cseq = self.next_cseq();
            *tail = format!(
                "OPTIONS {} RTSP/1.0\r\nCSeq: {cseq}\r\nSession: {sid}\r\n\r\n",
                self.keepalive_url
            )
            .into_bytes();
        }

        // A UDP media's return path through a stateful firewall is a flow entry created by outbound traffic; refresh it at the same cadence, one datagram per media, non-blocking.
        for udp in self.udp.all() {
            let _ = udp.rtp.try_send_to(&[0u8; 1], udp.server_rtp);
            let _ = udp.rtcp.try_send_to(&[0u8; 1], udp.server_rtcp);
        }

        // Hoisted so the shared borrow of `tail` ends before the arms mutate it.
        let written = self.writer.try_write(tail.as_slice());
        let retry_soon = Duration::from_secs_f64(KEEPALIVE_POLL_CADENCE_S);
        match written {
            Ok(n) if n >= tail.len() => {
                tail.clear();
                self.keepalive_due_at.set(now + self.keepalive_interval);
            }
            Ok(n) => {
                // Partial write: retain the remainder and finish next tick, else the server parses our next bytes as the rest of this request.
                tail.drain(..n);
                self.keepalive_due_at.set(now + retry_soon);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                // Socket buffer full: retry next tick (the halving in `keepalive_interval` makes this free).
                self.keepalive_due_at.set(now + retry_soon);
            }
            Err(e) => {
                // Socket broken: the read side surfaces it and the supervisor reconnects. Drop the request.
                log::warn!("[rtsp] keepalive write failed: {e}");
                tail.clear();
                self.keepalive_due_at.set(now + self.keepalive_interval);
            }
        }
    }

    /// Session timeout the server advertised, seconds; `None` if none (RFC default 60 s applies). Recorded in the evidence manifest: how long this server tolerates a silent client.
    #[must_use]
    pub fn session_timeout_secs(&self) -> Option<u32> {
        self.session_timeout_secs
    }

    /// Read the next RTP packet. One media: one `select!` over its RTP and RTCP sockets (cancel-safe: a datagram is received whole or not at all). Several media: `recv_any`, scan start moved every call. RTCP SRs feed the clock of the media they arrived on and are not returned; RTP is copied once (~100 B gaze, ~1.2 KB video) into the frame buffer and carved as a refcounted slice.
    /// Errors before SETUP has bound a socket pair.
    pub async fn next_rtp(&mut self) -> Result<RtpPacket, NetworkError> {
        let mut rtp_buf = [0u8; UDP_DATAGRAM_MAX];
        let mut rtcp_buf = [0u8; UDP_DATAGRAM_MAX];
        loop {
            if self.control_lost.load(Ordering::Acquire) {
                return Err(NetworkError::RtspStatus {
                    line: "RTSP control connection lost (server closed it or answered 454)".into(),
                });
            }
            let (media_id, received) = match &self.udp {
                MediaSockets::One(udp) => {
                    let received = tokio::select! {
                        biased;
                        r = udp.rtcp.recv_from(&mut rtcp_buf) => match r {
                            Ok((n, from)) => UdpRead::from(UdpRead::Rtcp(n), from, udp.server_rtcp),
                            Err(e) if is_udp_reset(&e) => continue,
                            Err(e) => return Err(NetworkError::io("read RTCP datagram")(e)),
                        },
                        r = udp.rtp.recv_from(&mut rtp_buf) => match r {
                            Ok((n, from)) => UdpRead::from(UdpRead::Rtp(n), from, udp.server_rtp),
                            Err(e) if is_udp_reset(&e) => continue,
                            Err(e) => return Err(NetworkError::io("read RTP datagram")(e)),
                        },
                    };
                    (udp.media_id, received)
                }
                MediaSockets::Several(all) => {
                    let start = self.next_first;
                    self.next_first = (start + 1) % all.len();
                    match recv_any(all, start, &mut rtp_buf, &mut rtcp_buf).await? {
                        Some(read) => read,
                        None => continue,
                    }
                }
                MediaSockets::Unset => {
                    return Err(NetworkError::Payload(
                        "next_rtp before SETUP: no media socket pair".into(),
                    ));
                }
            };
            match received {
                UdpRead::Stray(from) => self.note_stray(media_id, &format_args!("from {from}")),
                UdpRead::Rtcp(n) => {
                    self.handle_rtcp(media_id, &rtcp_buf[..n]);
                }
                UdpRead::Rtp(n) => {
                    let data = &rtp_buf[..n];
                    let Some(range) = rtp_payload_range(data) else { continue };
                    let sequence = u16::from_be_bytes([data[2], data[3]]);
                    let rtp_timestamp = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
                    let ssrc = u32::from_be_bytes([data[8], data[9], data[10], data[11]]);
                    let marker = (data[1] & 0x80) != 0;
                    // An earlier session's stream on a reused port comes from
                    // the device's own address; only its stream id tells it
                    // apart. Checked before `note`, so it cannot count as loss.
                    let link = self.links.entry(media_id).or_default();
                    if !link.admit(ssrc) {
                        self.note_stray(media_id, &format_args!("stream id {ssrc:08x}"));
                        continue;
                    }
                    link.note(sequence);
                    if self.frame_buf.capacity() < n {
                        self.frame_buf = bytes::BytesMut::with_capacity(FRAME_BUF_CHUNK.max(n));
                    }
                    self.frame_buf.clear();
                    self.frame_buf.extend_from_slice(data);
                    let payload = self.frame_buf.split_to(n).freeze().slice(range);
                    return Ok(RtpPacket { media_id, sequence, rtp_timestamp, marker, payload });
                }
            }
        }
    }

    /// Convert an RTP timestamp to Unix seconds via RTCP SR sync. `None` until the first SR for `media_id`: the caller MUST drop un-synced packets, never fabricate a timestamp.
    #[must_use] 
    pub fn rtp_to_unix(&self, media_id: usize, rtp_ts: u32) -> Option<DeviceTime> {
        self.clock_sync.get(&media_id)?.rtp_to_unix(rtp_ts)
    }

    /// Like `next_rtp()` but resolves the device timestamp: `Ok(None)` means the media has no valid `RtpClock` anchor and the packet was discarded (a fabricated timestamp would corrupt cross-stream alignment).
    /// **One packet per call, deliberately**: looping until something returns never yields when nothing anchors (a phone with no time source refuses every SR), so the callers' between-packets checks (SR-staleness watchdog, clock warning, keepalive) would never run in exactly the failure they report.
    pub async fn next_synced_rtp(&mut self) -> Result<Option<SyncedRtpPacket>, NetworkError> {
        let pkt = self.next_rtp().await?;
        Ok(self
            .rtp_to_unix(pkt.media_id, pkt.rtp_timestamp)
            .map(|unix_ts| SyncedRtpPacket { pkt, unix_ts }))
    }

    /// Seconds since the last SR on `media_id`. Watchdog input: a climbing value means the phone stopped emitting RTCP.
    #[must_use]
    pub fn sync_age_seconds(&self, media_id: usize) -> Option<f64> {
        self.clock_sync.get(&media_id)?.sync_age_seconds()
    }

    #[must_use]
    pub fn session_epoch(&self) -> u64 {
        self.epoch
    }

    /// Everything recorded about `media_id`'s clock in one lookup: the window, the plausibility gate's refusals, the arrival age. `None` for a media never set up.
    /// `sr_rejected > 0` with `sr_age_s == None` is the signature of a device with no time source: the media never anchors and every packet is dropped. The SR-staleness watchdog reads a `None` age as startup, so a driver wanting a diagnosable failure reads this.
    #[must_use]
    pub fn media_clock(&self, media_id: usize) -> Option<MediaObservation> {
        let clock = self.clock_sync.get(&media_id)?;
        let rejects = self.sr_rejects.get(&media_id);
        Some(MediaObservation {
            window: clock.window(),
            sr_rejected: rejects.map_or(0, |r| r.count),
            first_rejected_ntp: rejects.map(|r| r.first_ntp_unix),
            sr_age_s: clock.sync_age_seconds(),
        })
    }

    /// Drain `media_id`'s [`ClockPair`]s since the last call (empty for an unknown media). Watchdog cadence only, see [`RtpClock::take_clock_pairs`].
    #[must_use]
    pub fn take_clock_pairs(&self, media_id: usize) -> Vec<ClockPair> {
        self.clock_sync
            .get(&media_id)
            .map(RtpClock::take_clock_pairs)
            .unwrap_or_default()
    }

    // ── Internal helpers ─────────────────────────────────────────────────────

    fn reader(&mut self) -> Result<&mut BufReader<OwnedReadHalf>, NetworkError> {
        self.reader.as_mut().ok_or_else(reader_taken)
    }

    /// Post-increment the shared RTSP request counter (RFC 7826 §18.20).
    fn next_cseq(&self) -> u32 {
        let next = self.cseq.get().wrapping_add(1);
        self.cseq.set(next);
        next
    }

    /// Count a datagram dropped as not the device's stream; log on the counts [`LinkStats::note_stray`] picks.
    #[cold]
    fn note_stray(&mut self, media_id: usize, what: &std::fmt::Arguments<'_>) {
        let link = self.links.entry(media_id).or_default();
        if link.note_stray() {
            log::warn!(
                "[rtsp] media {media_id}: dropped a datagram {what}, not this session's stream ({} so far)",
                link.stray
            );
        }
    }

    fn handle_rtcp(&mut self, media_id: usize, data: &[u8]) {
        // Minimum RTCP SR: 8-byte header + 20-byte sender info = 28 bytes
        if data.len() < 28 {
            return;
        }
        let pt = data[1];
        if pt != 200 {
            return; // Not a Sender Report
        }
        // A report from another stream would anchor this media's clock to
        // it. Same lock as the RTP.
        let ssrc = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
        if !self.links.entry(media_id).or_default().admit(ssrc) {
            self.note_stray(media_id, &format_args!("Sender Report stream id {ssrc:08x}"));
            return;
        }

        let ntp_msw = u32::from_be_bytes([data[8], data[9], data[10], data[11]]);
        let ntp_lsw = u32::from_be_bytes([data[12], data[13], data[14], data[15]]);
        let rtp_ts = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);

        // Plausibility gate, upstream of `RtpClock` (see [`SrRejects`] for why it cannot live in `push_sr`). The monotonicity guard already refuses a mid-session `NTP = 0`; this closes a bootstrap-only hole: the first SR is accepted unguarded and becomes the permanent anchor. With no anchor `next_synced_rtp` discards every packet; a later plausible SR lets the media recover.
        let Some(ntp_unix) = sr_ntp_to_unix(ntp_msw, ntp_lsw) else {
            let decoded = ntp_to_unix(ntp_msw, ntp_lsw);
            let rec = self.sr_rejects.entry(media_id).or_default();
            rec.count = rec.count.saturating_add(1);
            if !rec.warned {
                rec.warned = true;
                rec.first_ntp_unix = decoded;
                log::warn!(
                    "[clock_sync] media {media_id}: RTCP Sender Report NTP implausible \
                     (msw={ntp_msw}, lsw={ntp_lsw} → {decoded:.3} Unix s); report refused, \
                     the media stays unanchored and its packets are dropped; the sender \
                     has no time source"
                );
            }
            return;
        };
        // A plausible report ends the episode and re-arms the one-shot WARN.
        self.sr_rejects.remove(&media_id);

        let nominal_rate = self
            .media
            .get(media_id)
            .map_or(90_000.0, |t| f64::from(t.clock_rate));

        self.clock_sync
            .entry(media_id)
            .or_insert_with(|| RtpClock::new(nominal_rate))
            .push_sr(ntp_unix, rtp_ts);
    }

    async fn read_response(&mut self) -> Result<(String, String), NetworkError> {
        let (headers, body) = read_rtsp_message(self.reader()?).await?;

        // Status code is the second whitespace-separated token ("RTSP/1.0 200 OK"); a substring match would accept "200" anywhere.
        if let Some(first_line) = headers.lines().next() {
            if first_line.split_whitespace().nth(1) != Some("200") {
                return Err(NetworkError::RtspStatus { line: first_line.to_string() });
            }
        }

        Ok((headers, body))
    }
}

impl Drop for RtspSession {
    fn drop(&mut self) {
        self.close();
    }
}

impl RtspSession {
    /// Close now: abort the drain task (it holds the control read half) and write a best-effort TEARDOWN. Idempotent; the drop calls it.
    /// TEARDOWN makes the server stop sending to sockets about to close instead of waiting out the session timeout. One `try_write` like the keepalive: never awaited, reply never read. Only for a session with a `Session` id whose control connection is not known lost. A half-written keepalive goes first so the server does not read our TEARDOWN as its rest.
    pub fn close(&mut self) {
        if let Some(drain) = self.drain.take() {
            drain.abort();
        }
        let Some(sid) = self.session_id.take() else { return };
        if self.control_lost.load(Ordering::Acquire) {
            return;
        }
        let url = if self.keepalive_url.is_empty() { &self.base_url } else { &self.keepalive_url };
        let mut req = std::mem::take(&mut *self.keepalive_tail.borrow_mut());
        let cseq = self.next_cseq();
        req.extend_from_slice(
            format!("TEARDOWN {url} RTSP/1.0\r\nCSeq: {cseq}\r\nSession: {sid}\r\n\r\n").as_bytes(),
        );
        let _ = self.writer.try_write(&req);
    }
}

