//! `UdpMedia`, bind helpers, `rtp_payload_range`: the RTP/RTCP socket pair and its receive buffer.

use std::net::{IpAddr, SocketAddr};
use tokio::net::UdpSocket;

/// The UDP socket pair one media was set up on.
pub(super) struct UdpMedia {
    pub(super) media_id: usize,
    pub(super) rtp: UdpSocket,
    pub(super) rtcp: UdpSocket,
    /// Server address (`server_port`, `source`) for warm-up datagrams that open a stateful firewall's return path.
    pub(super) server_rtp: SocketAddr,
    pub(super) server_rtcp: SocketAddr,
}

/// Largest datagram read off a UDP media socket (gaze ~100 B, video FU-A ~1.4 KB, at most MTU).
pub(super) const UDP_DATAGRAM_MAX: usize = 4096;

/// Kernel receive buffer asked for per UDP media socket. A 100–200 KB keyframe is ~100 datagrams in a few ms
/// and the Windows default `SO_RCVBUF` (64 KB) is smaller, so a late reader loses fragments and re-arms the
/// keyframe gate for a GOP. Sized for ~10 frames at the Neon bitrate; a kernel cap is fine (`rtp_lost` checks).
pub(super) const UDP_RECV_BUFFER_BYTES: usize = 4 * 1024 * 1024;

/// Attempts to find a free consecutive port pair before giving up.
pub(super) const UDP_BIND_ATTEMPTS: usize = 16;

/// One datagram read in [`RtspSession::next_rtp`].
pub(super) enum UdpRead {
    Rtp(usize),
    Rtcp(usize),
    /// A datagram from an address other than the device's, dropped unread.
    Stray(SocketAddr),
}

impl UdpRead {
    /// `read` if from `server`'s address, else [`UdpRead::Stray`]. Address only, not port: RFC 2326 does not
    /// bind the sender to `server_port`, and a reused local port can receive an earlier session's stream.
    #[inline]
    pub(super) fn from(read: Self, from: SocketAddr, server: SocketAddr) -> Self {
        if from.ip().to_canonical() == server.ip().to_canonical() { read } else { Self::Stray(from) }
    }
}

/// A UDP receive error meaning a datagram we sent was refused, not that the socket is broken. Windows reports
/// ICMP port-unreachable as `WSAECONNRESET` on the next `recv_from`, Linux as `ECONNREFUSED`. It follows a
/// warm-up datagram to a port not yet bound: keep reading.
pub(super) fn is_udp_reset(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionRefused)
}

/// Bind a UDP socket pair on `local_ip` with consecutive ports, RTP on the even one (RFC 3550 §11; many
/// servers assume RTCP = RTP + 1). Returns `(rtp, rtcp, rtp_port)`.
pub(super) async fn bind_udp_pair(local_ip: IpAddr) -> std::io::Result<(UdpSocket, UdpSocket, u16)> {
    let mut last_err = None;
    for _ in 0..UDP_BIND_ATTEMPTS {
        // Let the OS pick a free port, then take its even neighbour pair.
        let probe = UdpSocket::bind(SocketAddr::new(local_ip, 0)).await?;
        let p = probe.local_addr()?.port();
        let rtp_port = if p % 2 == 0 { p } else { p.saturating_sub(1) };
        if rtp_port == 0 {
            continue;
        }
        let rtcp_port = rtp_port + 1;
        // The probe holds one of the two; rebind both explicitly.
        drop(probe);
        match (
            bind_udp_media_socket(SocketAddr::new(local_ip, rtp_port)),
            bind_udp_media_socket(SocketAddr::new(local_ip, rtcp_port)),
        ) {
            (Ok(rtp), Ok(rtcp)) => return Ok((rtp, rtcp, rtp_port)),
            (Err(e), _) | (_, Err(e)) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::AddrInUse, "no free UDP port pair")))
}

/// Bind one media socket with [`UDP_RECV_BUFFER_BYTES`] set before the bind (the only point it reliably
/// takes), then hand it to tokio, which has no buffer setter, hence `socket2`.
pub(super) fn bind_udp_media_socket(addr: SocketAddr) -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let domain = if addr.is_ipv4() { Domain::IPV4 } else { Domain::IPV6 };
    let socket = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
    // Best effort: a capped request (Linux `rmem_max`) still gets the maximum; `rtp_lost` shows if enough.
    let _ = socket.set_recv_buffer_size(UDP_RECV_BUFFER_BYTES);
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    UdpSocket::from_std(socket.into())
}

/// Byte range of the RTP payload in one datagram: skips the 12-byte header, CSRC list and extension (X bit),
/// strips padding (P bit, RFC 3550 §5.1). `None` for runt or malformed packets, including an extension that
/// doesn't fit.
pub(crate) fn rtp_payload_range(data: &[u8]) -> Option<std::ops::Range<usize>> {
    if data.len() < 12 {
        return None;
    }
    let cc = (data[0] & 0x0F) as usize;
    let mut offset = 12 + cc * 4;

    if (data[0] & 0x10) != 0 {
        if offset + 4 > data.len() {
            return None;
        }
        let ext_len = u16::from_be_bytes([data[offset + 2], data[offset + 3]]) as usize;
        offset += 4 + ext_len * 4;
    }

    let mut end = data.len();
    if (data[0] & 0x20) != 0 {
        let pad = *data.last()? as usize;
        if pad == 0 || pad > end.saturating_sub(offset) {
            return None;
        }
        end -= pad;
    }

    (offset < end).then_some(offset..end)
}
