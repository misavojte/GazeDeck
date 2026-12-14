//! RTSP/RTP transport both trackers speak: one TCP control connection, RTP and RTCP on a UDP socket pair per media; yields `SyncedRtpPacket`s anchored to device time by `clock::RtpClock`. `RtpAccounting` counts what UDP costs.
//! UDP only: both vendors' own clients are UDP-only. Neon: one session per sensor; G3: two media in one session. Nothing above this layer parses a packet header or SDP line.

mod control;
pub mod h264;
mod media_sockets;
mod rtp;
mod sdp;
pub mod session;
mod transport;
mod udp;

pub use rtp::{RtpAccounting, RtpPacket, SyncedRtpPacket};
pub use sdp::MediaInfo;
pub use session::RtspSession;
#[cfg(any(test, fuzzing))]
pub(crate) use {
    control::{judge_unsolicited_message, parse_session_header},
    sdp::{parse_sdp, resolve_control},
    transport::{extract_header, parse_server_ports, parse_transport_source, parse_transport_ssrc},
    udp::rtp_payload_range,
};
