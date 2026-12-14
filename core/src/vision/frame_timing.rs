//! `FrameTiming`: the host-side stages one scene frame passed through, as one chain of monotonic instants. `processing_ms` (AprilTag + PnP) is one segment of six and not the largest: a pose reaches projection ~54 ms behind capture against a 50 ms freshness gate, so every segment is kept.
//!
//! `latency_ms = queue_ms + decode_ms + mailbox_ms + processing_ms + handoff_ms` holds only because every boundary is read exactly once and each segment starts where the previous ended (`live/tests.rs` pins it).
//!
//! Lives in `vision` because `decode -> vision` and `live -> vision` are layering edges and `vision -> decode` is not (`core/tests/layering.rs`): `decode` fills the first three fields, `vision::RegistrationStage` closes `finished_at`, `live` reads it all. `Copy`, 48 bytes, no allocation; rides on `SceneRegistration` through a `watch` mailbox at 30 Hz.

use std::time::Instant;

/// Where one decoded frame's milliseconds went, host-side, on the host monotonic clock. The transit segment (capture to host arrival) needs the device/host probe offset and is not here.
#[derive(Debug, Clone, Copy)]
pub struct FrameTiming {
    /// Instant the access unit's last RTP packet came off the socket (`TrackerPacket::host_ingress`): zero of every segment below.
    pub host_ingress: Instant,
    /// `host_ingress` to decoder call start: pump queue, batch drain, depacketisation. For an access unit closed by the next frame instead of the RTP marker this is ~a frame interval (footer `scene_au_closed_by_next_frame`).
    pub queue_ms: f64,
    /// Inside the decoder call(s) that produced this frame.
    pub decode_ms: f64,
    /// Publication into the latest-wins detection mailbox to worker pick-up; non-trivial only when detection is busy with an older frame.
    pub mailbox_ms: f64,
    /// Worker pick-up instant; `RegistrationStage::process_frame_timed` uses it as its `start`, so the detect segment butts up against the mailbox wait.
    pub picked_up_at: Instant,
    /// Registration returned. `processing_duration_ms` is `finished_at - picked_up_at`; the live loop's receipt instant minus this is the handoff.
    pub finished_at: Instant,
}
