//! The vendor-neutral packet every tracker produces, so the stream loops are written once. Built inside `PumpSource::next` on the reader task: a struct literal, no allocation (payloads are refcounted `Bytes`).

use bytes::Bytes;
use crate::clock::DeviceTime;
use std::time::Instant;

/// Which pipeline stage a packet feeds; streams declare theirs (`StreamSpec::kinds`) and the engine dispatches on this alone. Kind belongs to the packet, not the connection (Neon: one per RTSP session, Tobii: both on one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketKind {
    /// Vendor gaze payload, parsed by `Tracker::parse_gaze`.
    Gaze,
    /// Scene-camera H.264, fed to the decode pipeline.
    Scene,
}

/// One packet off a tracker's wire, already time-anchored: `device_ts` is `f64`, not `Option`, as type-level proof (inherited from [`SyncedRtpPacket`](crate::rtsp::SyncedRtpPacket)). An unstampable packet is dropped by the session (`Ok(None)`).
#[derive(Debug)]
pub struct TrackerPacket {
    pub kind: PacketKind,
    /// Media index within the session, for per-media continuity and clock bookkeeping.
    pub media_id: usize,
    /// RTP body for an RTSP tracker, one complete unit for a framed one; refcounted, handing it on is a bump.
    pub payload: Bytes,
    /// The device's own clock, typed: a host reading cannot arrive here.
    pub device_ts: DeviceTime,
    /// Host-monotonic instant the packet left the socket, stamped on the reader for every tracker: stamping at parse time would exclude the pump-queue residency the Q1 latency figure exists to reveal.
    pub host_ingress: Instant,
    /// 16-bit wire sequence number for continuity checks; a framed source without one supplies a monotone counter (the gap test never fires: it cannot lose part of a unit).
    pub sequence: u16,
    /// End of access unit. A framed source sets this on every packet.
    pub marker: bool,
}
