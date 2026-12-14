//! The scene stage: every tracker's scene-video loop, one implementation: keyframe catch-up under backlog, RTP sequence continuity, and the discontinuity signal that resets the depacketizer. A tracker supplies packets and nothing else.

use crate::device::{TrackerPacket};
use crate::logging::{DeviceLogFn, emit_device_log};
use crate::decode::stage::DecodeStage;
use crate::rtsp::h264::{payload_is_parameter_set, payload_starts_idr};

pub(crate) struct SceneStage {
    decode: DecodeStage,
    dev_id: u32,
    log: DeviceLogFn,
    /// Last `(media_id, sequence)` seen; a media switch is a gap by definition.
    last_seq: Option<(usize, u16)>,
    /// Whether the pump's overflow flag identifies this kind's packets (it carries no media identity). Single-kind stream: a scene packet was shed, a real discontinuity. Combined stream (Tobii `/live/all`): it may have been gaze, and blanking video would re-arm the keyframe gate for nothing (a shed video packet shows as a sequence gap anyway). Derived from `StreamSpec::kinds`, never from the vendor.
    gap_flag_is_ours: bool,
}

impl SceneStage {
    pub(crate) fn new(
        decode: DecodeStage,
        dev_id: u32,
        log: DeviceLogFn,
        gap_flag_is_ours: bool,
    ) -> Self {
        Self { decode, dev_id, log, last_seq: None, gap_flag_is_ours }
    }

    /// Prime the decoder with a base64 `sprop-parameter-sets` NAL from SDP, ready before the first keyframe.
    pub(crate) fn prime(&mut self, sprop_b64: &str) {
        self.decode.prime_with_sprop(sprop_b64);
    }

    /// Feed one drained batch of scene packets (drains `batch`), in two jobs:
    ///
    /// 1. Keyframe catch-up: a batch longer than one packet exists only when decode fell behind; decoding resumes at the last keyframe, keeping parameter sets in front of it. Skipped packets are still fed (`decode_frames = false`) so their NALs reach the raw fan-out and `video.h264` stays complete.
    /// 2. Continuity: a sequence gap means the sender shed data mid-NAL; the depacketizer resets at the splice rather than joining fragments of two NALs.
    pub(crate) fn feed_batch(&mut self, batch: &mut Vec<(TrackerPacket, bool)>) {
        let decode_from = self.keyframe_catch_up(batch);

        for (i, (pkt, gapped)) in batch.drain(..).enumerate() {
            let seq_gap = match self.last_seq {
                Some((media, seq)) if media == pkt.media_id => {
                    pkt.sequence != seq.wrapping_add(1)
                }
                Some(_) => true,
                None => false,
            };
            self.last_seq = Some((pkt.media_id, pkt.sequence));

            if seq_gap || (gapped && self.gap_flag_is_ours) {
                emit_device_log(
                    &self.log,
                    self.dev_id,
                    "DEBUG",
                    &format!(
                        "video RTP seq gap at {}; resetting depacketizer, re-syncing at next keyframe",
                        pkt.sequence
                    ),
                );
                self.decode.note_discontinuity();
            }

            // `host_ingress` rides through: the pose's host-side latency chain starts at the socket read (`vision::FrameTiming`).
            self.decode.feed(
                &pkt.payload,
                pkt.device_ts,
                i >= decode_from,
                pkt.marker,
                pkt.host_ingress,
            );
        }
    }

    /// Index of the first packet in `batch` whose *decode* is worth paying for.
    fn keyframe_catch_up(&self, batch: &[(TrackerPacket, bool)]) -> usize {
        if batch.len() <= 1 {
            return 0;
        }
        let Some(mut idx) = batch.iter().rposition(|(p, _)| payload_starts_idr(&p.payload)) else {
            return 0;
        };
        while idx > 0 && payload_is_parameter_set(&batch[idx - 1].0.payload) {
            idx -= 1;
        }
        if idx > 0 {
            emit_device_log(
                &self.log,
                self.dev_id,
                "DEBUG",
                &format!(
                    "video backlog: skipping decode of {idx} packets to resume at a keyframe (still recorded)"
                ),
            );
        }
        idx
    }
}
