//! Crate-wide error taxonomy: one enum per layer.
//!
//! - [`NetworkError`] (here): RTSP/RTP sessions, device REST APIs, WebSocket servers.
//! - [`DriverError`] (`device`): wraps `NetworkError`; [`DriverError::is_transient`] is the
//!   supervisor's retry oracle.
//! - [`ProjectionError`] (`projection`): projection-stage construction.
//! - [`SurfaceError`] (`surface`): surface validation.
//! - Recording I/O stays `std::io::Error`.
//!
//! Every enum implements `From<..> for String` so the app layer's
//! `Result<_, String>` (serialised verbatim at the Tauri boundary) works with `?`:
//! nothing branches on them, they are operator-facing sentences.

pub use crate::device::DriverError;
pub use crate::projection::ProjectionError;
pub use crate::surface::SurfaceError;

// ── NetworkError ─────────────────────────────────────────────────────────────

use std::io;

/// Everything below the device drivers: RTSP client, device REST APIs, WebSocket
/// servers. Lives here, not in `rtsp`, because it spans all three.

#[derive(Debug, thiserror::Error)]
pub enum NetworkError {
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: io::Error,
    },

    #[error("RTSP error: {line}")]
    RtspStatus { line: String },

    #[error("RTSP stream ended")]
    StreamEnded,

    /// No data for the duration: peer wedged or link dead. Transient.
    #[error("stream silent: no RTP/RTCP data for {seconds} s")]
    StreamSilent { seconds: u64 },

    /// No UDP datagram after PLAY: a host firewall dropping inbound UDP. UDP is
    /// the only transport, so the message carries the remedy. Transient.
    #[error(
        "no RTP arrived over UDP within {seconds} s of PLAY; inbound UDP is blocked (host \
         firewall?): allow GazeDeck to receive UDP on all ports from the local network"
    )]
    UdpSilent { seconds: u64 },

    #[error("{context}: {source}")]
    Http {
        context: String,
        #[source]
        source: reqwest::Error,
    },

    #[error("GET {url} returned HTTP {status}")]
    HttpStatus {
        url: String,
        status: reqwest::StatusCode,
    },

    #[error("{context}: {source}")]
    Json {
        context: String,
        #[source]
        source: serde_json::Error,
    },

    #[error("{0}")]
    Payload(String),

    #[error("invalid URL {url}: {reason}")]
    InvalidUrl { url: String, reason: String },

    #[error("{0}")]
    MissingMedia(&'static str),
}

impl NetworkError {
    /// `map_err` shorthand for I/O: `.map_err(NetworkError::io("DESCRIBE send"))`.
    pub(crate) fn io(context: impl Into<String>) -> impl FnOnce(io::Error) -> Self {
        move |source| Self::Io { context: context.into(), source }
    }

    /// `map_err` shorthand for reqwest.
    pub(crate) fn http(context: impl Into<String>) -> impl FnOnce(reqwest::Error) -> Self {
        move |source| Self::Http { context: context.into(), source }
    }
}

impl From<NetworkError> for String {
    fn from(e: NetworkError) -> Self {
        e.to_string()
    }
}
