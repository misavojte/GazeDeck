//! `RtpPacket`, `SyncedRtpPacket`, `RtpAccounting`: one datagram, one anchored datagram, and the received/lost counters.

use crate::clock::DeviceTime;

#[derive(Debug)]
pub struct RtpPacket {
    pub media_id: usize,
    pub sequence: u16,
    /// Raw RTP timestamp (clock-rate dependent)
    pub rtp_timestamp: u32,
    /// Marker bit: end of video frame / complete sensor sample
    pub marker: bool,
    /// Payload after RTP header, CSRC and extension: a refcounted slice of the session's frame buffer, no copy.
    pub payload: bytes::Bytes,
}

/// An RTP packet with its resolved Unix timestamp, from `RtspSession::next_synced_rtp`. Existence proves the media has a valid `RtpClock` anchor.
#[derive(Debug)]
pub struct SyncedRtpPacket {
    pub pkt: RtpPacket,
    /// Device-clock Unix seconds (NTP-aligned). Never NaN, never <= 0.
    pub unix_ts: DeviceTime,
}

/// Link accounting for the footer: RTP packets arrived and lost to sequence gaps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RtpAccounting {
    pub rtp_received: u64,
    /// Sequence numbers skipped between packets (forward gaps under half the sequence space; a reorder counts as a loss then a duplicate, never negative).
    pub rtp_lost: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct LinkStats {
    pub(super) received: u64,
    pub(super) lost: u64,
    pub(super) last_seq: Option<u16>,
    /// Stream id this media is locked to: the SETUP reply's `ssrc=`, else the first packet's.
    pub(super) ssrc: Option<u32>,
    /// Datagrams dropped for the wrong source address or stream id.
    pub(super) stray: u64,
    /// A packet has matched `ssrc`; until one has, a SETUP-named id may be wrong (see [`Self::admit`]).
    pub(super) matched: bool,
}

/// Strays after which a SETUP-named stream id that never matched gives way to the arriving one. About 2 s of Neon gaze, under 1 s of video.
const RELOCK_AFTER_STRAYS: u64 = 64;

impl LinkStats {
    #[inline]
    pub(super) fn note(&mut self, seq: u16) {
        self.received += 1;
        if let Some(last) = self.last_seq {
            let gap = seq.wrapping_sub(last.wrapping_add(1));
            if gap != 0 && gap < 0x8000 {
                self.lost += u64::from(gap);
            }
        }
        self.last_seq = Some(seq);
    }

    /// Is `ssrc` this media's stream? Locks onto the first seen when SETUP named none. A SETUP-named id no packet matched after [`RELOCK_AFTER_STRAYS`] is taken as the server's mistake and the lock moves to what arrives (else the stream goes silent until the 15 s watchdog). A live stream matches, so an earlier session cannot trigger it.
    #[inline]
    pub(super) fn admit(&mut self, ssrc: u32) -> bool {
        match self.ssrc {
            Some(s) if s == ssrc => {
                self.matched = true;
                true
            }
            Some(s) if !self.matched && self.stray >= RELOCK_AFTER_STRAYS => {
                log::warn!(
                    "[rtsp] SETUP named stream id {s:08x} but {} packets carried others; following {ssrc:08x}",
                    self.stray
                );
                self.ssrc = Some(ssrc);
                self.matched = true;
                true
            }
            Some(_) => false,
            None => {
                self.ssrc = Some(ssrc);
                self.matched = true;
                true
            }
        }
    }

    /// Count one stray datagram. True on the counts worth a log line (1, 2,
    /// 4, ...): edge-triggered, with the magnitude in the line.
    #[inline]
    pub(super) fn note_stray(&mut self) -> bool {
        self.stray += 1;
        self.stray.is_power_of_two()
    }

    pub(super) fn view(&self) -> RtpAccounting {
        RtpAccounting { rtp_received: self.received, rtp_lost: self.lost }
    }
}
