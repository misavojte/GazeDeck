//! `MediaSockets`: the UDP socket pairs one RTSP session reads, none before SETUP, one media, or several read in turn.

use std::task::Poll;

use crate::error::NetworkError;
use super::udp::*;

/// Every socket pair a session has set up. One media (Neon per-sensor) keeps its two-arm `select!`, so per-packet cost is unchanged; several (G3 `/live/all`) go through [`recv_any`]. The `Vec` is allocated once, at the second SETUP.
pub(super) enum MediaSockets {
    Unset,
    One(UdpMedia),
    Several(Vec<UdpMedia>),
}

impl MediaSockets {
    pub(super) fn push(&mut self, media: UdpMedia) {
        *self = match std::mem::replace(self, MediaSockets::Unset) {
            MediaSockets::Unset => MediaSockets::One(media),
            MediaSockets::One(first) => MediaSockets::Several(vec![first, media]),
            MediaSockets::Several(mut all) => {
                all.push(media);
                MediaSockets::Several(all)
            }
        };
    }

    /// Every pair, in SETUP order. For the warm-up datagrams, never per packet.
    pub(super) fn all(&self) -> &[UdpMedia] {
        match self {
            MediaSockets::Unset => &[],
            MediaSockets::One(media) => std::slice::from_ref(media),
            MediaSockets::Several(all) => all,
        }
    }

    pub(super) fn has(&self, media_id: usize) -> bool {
        self.all().iter().any(|m| m.media_id == media_id)
    }
}

/// One datagram from whichever socket of `media` is ready. `Ok(None)` is a wake with nothing to read (stale readiness, or a refused warm-up surfaced as a reset); the caller reads again.
/// Readiness first, then one `try_recv_from`, so two buffers serve any number of sockets. RTCP is polled before RTP (rare, anchors the clock). Media are polled from `start`, which the caller moves every read, so a scene keyframe burst cannot hold gaze behind it. No allocation, no lock.
pub(super) async fn recv_any(
    media: &[UdpMedia],
    start: usize,
    rtp_buf: &mut [u8],
    rtcp_buf: &mut [u8],
) -> Result<Option<(usize, UdpRead)>, NetworkError> {
    let n = media.len();
    let (m, is_rtcp) = std::future::poll_fn(|cx| {
        for is_rtcp in [true, false] {
            for k in 0..n {
                let m = &media[(start + k) % n];
                let socket = if is_rtcp { &m.rtcp } else { &m.rtp };
                match socket.poll_recv_ready(cx) {
                    Poll::Ready(Ok(())) => return Poll::Ready(Ok((m, is_rtcp))),
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                    Poll::Pending => {}
                }
            }
        }
        Poll::Pending
    })
    .await
    .map_err(NetworkError::io("wait for an RTP or RTCP datagram"))?;

    let read = if is_rtcp {
        m.rtcp.try_recv_from(rtcp_buf).map(|(n, from)| UdpRead::from(UdpRead::Rtcp(n), from, m.server_rtcp))
    } else {
        m.rtp.try_recv_from(rtp_buf).map(|(n, from)| UdpRead::from(UdpRead::Rtp(n), from, m.server_rtp))
    };
    match read {
        Ok(r) => Ok(Some((m.media_id, r))),
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || is_udp_reset(&e) => Ok(None),
        Err(e) if is_rtcp => Err(NetworkError::io("read RTCP datagram")(e)),
        Err(e) => Err(NetworkError::io("read RTP datagram")(e)),
    }
}
