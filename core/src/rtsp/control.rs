//! The RTSP control connection: keepalive interval and `Session` header, message framing, the drain task, unsolicited replies.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::net::tcp::OwnedReadHalf;
use crate::error::NetworkError;
use super::session::*;
use super::transport::*;

/// Size of a fresh frame-buffer chunk: hundreds of gaze packets or a few video frames.
pub(super) const FRAME_BUF_CHUNK: usize = 64 * 1024;

// Keepalive: an open TCP connection and inbound RTP are not liveness (RFC 2326 App. A.2, RFC 7826 §10.5): the client must send RTCP or an RTSP request naming the session. The request carries `Session:`, which is what makes it count (a GStreamer server refreshes only on a request naming the session, or on client RTCP). Pupil Labs' client (aiortsp) keepalives at 0.9x the timeout.
// OPTIONS, not RTCP RR: RR is a subsystem (per-SSRC loss/jitter, LSR/DLSR, RFC 3550 §6.2 intervals) and one-way, so a reaped session looks like silence, while the status line separates alive from `454 Session Not Found`. SET_PARAMETER (RFC 7826) is RTSP 2.0; neither device speaks it.

/// Session timeout assumed when the server advertises none, seconds. RFC 2326 §12.37 and RFC 7826 §18.49 both default to 60 s, and every reference client hardcodes it.
pub(super) const DEFAULT_SESSION_TIMEOUT_S: f64 = 60.0;

/// Cadence at which [`RtspSession::poll_keepalive`] is polled, seconds: equals `device::supervisor::WATCHDOG_TICK_MS`, restated so transport does not depend on the device layer; if that changes, re-derive [`KEEPALIVE_MARGIN_S`].
pub(super) const KEEPALIVE_POLL_CADENCE_S: f64 = 2.0;

/// Margin subtracted from the advertised timeout before halving, seconds. RFC 7826 §10.5: do not wait to the last second, messages can be delayed by loss and TCP retransmission.
///
/// * **2 s** = [`KEEPALIVE_POLL_CADENCE_S`]: the write only happens between datagram reads, so it can be one tick late.
/// * **2 s** = one TCP retransmission (RFC 6298 §2.4: RTO floor 1 s, first retransmit doubles it).
/// * **1 s** for Companion-phone scheduler stalls (the same that drop 200 Hz gaze to ~120 Hz on an older phone).
pub(super) const KEEPALIVE_MARGIN_S: f64 = KEEPALIVE_POLL_CADENCE_S + 2.0 + 1.0;

/// Floor on the derived interval, seconds. Only reached for an advertised timeout under ~7 s, which no conformant server sends (RFC 7826 §18.49); guards against a zero or negative interval.
pub(super) const KEEPALIVE_MIN_INTERVAL_S: f64 = 1.0;

/// A derived interval below this (one poll cadence + one retransmit, 2 + 2 s) is logged once as a server quirk: it no longer holds the margin's two components, so the operator should know which server did it.
pub(super) const KEEPALIVE_QUIRK_INTERVAL_S: f64 = KEEPALIVE_POLL_CADENCE_S + 2.0;

/// Keepalive interval from the server's advertised session timeout: `I = max(1, (T - 5) / 2)`, 27.5 s at the RFC default, inside every reference client measured (retina/FFmpeg/ExoPlayer 30 s, aiortsp 54 s, GStreamer/live555 55 s).
/// The halving buys a guaranteed second attempt inside the timeout, which makes the non-blocking `try_write` in [`RtspSession::poll_keepalive`] free: a `WouldBlock` costs one slot, never the session.
pub(super) fn keepalive_interval(timeout_secs: Option<u32>) -> Duration {
    // Zero or unparseable reads as "not advertised": taking it literally would collapse the interval to the floor and hammer the phone (retina rejects it too).
    let t = match timeout_secs {
        Some(t) if t >= 1 => f64::from(t),
        _ => DEFAULT_SESSION_TIMEOUT_S,
    };
    Duration::from_secs_f64(((t - KEEPALIVE_MARGIN_S) / 2.0).max(KEEPALIVE_MIN_INTERVAL_S))
}

/// Split a `Session` header value into session id and advertised timeout (RFC 2326 §12.37, response-only, names case-insensitive). Unparseable or zero `delta-seconds` reads as "not advertised" so the RFC default applies.
pub(crate) fn parse_session_header(value: &str) -> (String, Option<u32>) {
    let mut parts = value.split(';');
    let id = parts.next().unwrap_or("").trim().to_string();
    let mut timeout = None;
    for param in parts {
        if let Some((key, val)) = param.split_once('=') {
            if key.trim().eq_ignore_ascii_case("timeout") {
                timeout = val.trim().parse::<u32>().ok().filter(|&t| t > 0);
            }
        }
    }
    (id, timeout)
}

/// Error for reading the control connection after PLAY handed it to the drain task.
pub(super) fn reader_taken() -> NetworkError {
    NetworkError::Payload(
        "RTSP control connection is owned by the session's drain task; nothing else may read it".into(),
    )
}

/// Read one complete RTSP message off `reader`: start line and headers to the blank line, then exactly `Content-Length` body bytes. A full parse, not a line skip: a response may carry a body (RFC 2326 §10.8) and a skip would parse the next message from mid-body.
pub(super) async fn read_rtsp_message(
    reader: &mut BufReader<OwnedReadHalf>,
) -> Result<(String, String), NetworkError> {
    let mut headers = String::new();
    let mut line: Vec<u8> = Vec::new();
    loop {
        reader
            .read_until(b'\n', &mut line)
            .await
            .map_err(NetworkError::io("read RTSP line"))?;
        if line.is_empty() {
            return Err(NetworkError::StreamEnded);
        }
        let text = String::from_utf8_lossy(&line);
        if text.trim().is_empty() {
            break;
        }
        headers.push_str(&text);
        if headers.len() > MAX_RTSP_HEADER_BYTES {
            return Err(NetworkError::Payload(
                "RTSP header block exceeds ceiling (framing desync?)".into(),
            ));
        }
        line.clear();
    }
    let content_length = extract_header(&headers, "Content-Length")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    if content_length > MAX_RTSP_BODY_BYTES {
        return Err(NetworkError::Payload(format!(
            "RTSP Content-Length {content_length} exceeds {MAX_RTSP_BODY_BYTES}-byte ceiling"
        )));
    }
    let mut body = String::new();
    if content_length > 0 {
        let mut buf = vec![0u8; content_length];
        reader.read_exact(&mut buf).await.map_err(NetworkError::io("read RTSP body"))?;
        body = String::from_utf8_lossy(&buf).to_string();
    }
    Ok((headers, body))
}

/// What to do with a message nobody asked to read: our keepalive's response, or a server-originated request (FFmpeg sees servers send `OPTIONS`). A response starts `RTSP/`. We never reply; consuming without desync is what matters. `454 Session Not Found` means the server reaped us: erroring reconnects now instead of waiting out the silence timeout plus a Neon GOP.
pub(crate) fn judge_unsolicited_message(headers: &str) -> Result<(), NetworkError> {
    let Some(status) = headers.lines().next().filter(|l| l.starts_with("RTSP/")) else {
        return Ok(());
    };
    let code = status.split_whitespace().nth(1).unwrap_or("");
    if code == "454" {
        return Err(NetworkError::RtspStatus { line: status.to_string() });
    }
    if !code.starts_with('2') {
        // No CSeq pairing, so the status line is the only sign the phone rejected a keepalive. Not fatal: a 501 for OPTIONS costs nothing and the server may still honour the liveness.
        log::warn!("[rtsp] unsolicited response: {status}");
    }
    Ok(())
}

/// The control-connection drain: consume every message after PLAY (mostly keepalive responses) and raise `lost` when the connection ends or the server says the session is gone.
pub(super) async fn drain_rtsp_control(mut reader: BufReader<OwnedReadHalf>, lost: Arc<AtomicBool>) {
    loop {
        match read_rtsp_message(&mut reader).await {
            Ok((headers, _)) => {
                if judge_unsolicited_message(&headers).is_err() {
                    lost.store(true, Ordering::Release);
                    return;
                }
            }
            Err(_) => {
                lost.store(true, Ordering::Release);
                return;
            }
        }
    }
}
