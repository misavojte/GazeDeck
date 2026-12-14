//! `FuzzTarget`: every parser that reads bytes a device, or anything else on the LAN, sends.
//! One entry per cargo-fuzz bin in `fuzz/` (operator-run, nightly); the gate replays every committed seed in `fuzz/seeds/` through the same `run`, so a crash input copied there stays a regression test.
//! Compiled for tests and `--cfg fuzzing` only: a normal build carries none of it.

use crate::decode::annex_b_nal_bodies;
use crate::rtsp::h264::{payload_is_parameter_set, payload_starts_idr, H264Reassembler};
use crate::rtsp::{
    extract_header, judge_unsolicited_message, parse_sdp, parse_server_ports, parse_session_header,
    parse_transport_source, parse_transport_ssrc, resolve_control, rtp_payload_range,
};
use crate::trackers::neon::http_api::{NEON_SCENE_HEIGHT_PX, NEON_SCENE_WIDTH_PX};
use crate::trackers::tobii::http_api::{SCENE_CAM_HEIGHT_PX, SCENE_CAM_WIDTH_PX};

/// One network parser entry point taking `&[u8]`. `name()` = fuzz bin name = seed folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FuzzTarget {
    /// RTP datagrams (u16 BE length prefix each) through payload range, IDR / parameter-set sniffing, one reassembler, NAL split.
    RtpH264,
    /// An Annex B byte string split into NAL bodies.
    AnnexB,
    /// An SDP body and each media's control URI.
    Sdp,
    /// An RTSP reply's headers: Session, Transport, unsolicited-status judgement.
    RtspHeaders,
    /// A Neon gaze RTP payload.
    NeonGaze,
    /// A G3 gaze RTP payload (JSON).
    TobiiGaze,
    /// Neon `calibration.bin` blob, read once at connect.
    NeonCalibration,
}

impl FuzzTarget {
    pub const ALL: [Self; 7] = [Self::RtpH264, Self::AnnexB, Self::Sdp, Self::RtspHeaders, Self::NeonGaze, Self::TobiiGaze, Self::NeonCalibration];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::RtpH264 => "rtp_h264",
            Self::AnnexB => "annex_b",
            Self::Sdp => "sdp",
            Self::RtspHeaders => "rtsp_headers",
            Self::NeonGaze => "neon_gaze",
            Self::TobiiGaze => "tobii_gaze",
            Self::NeonCalibration => "neon_calibration",
        }
    }

    /// Feed `data` to the parser. `true` = it accepted something (a NAL, a media, server ports, a gaze sample); seeds not named `reject_*` must.
    pub fn run(self, data: &[u8]) -> bool {
        match self {
            Self::RtpH264 => rtp_h264(data),
            Self::AnnexB => !annex_b_nal_bodies(data).is_empty(),
            Self::Sdp => {
                let parsed = parse_sdp(&String::from_utf8_lossy(data));
                for m in &parsed.media {
                    std::hint::black_box(resolve_control("rtsp://192.0.2.1:8086/", &m.control));
                }
                !parsed.media.is_empty()
            }
            Self::RtspHeaders => {
                let text = String::from_utf8_lossy(data);
                std::hint::black_box(extract_header(&text, "Content-Length"));
                if let Some(session) = extract_header(&text, "Session") {
                    std::hint::black_box(parse_session_header(&session));
                }
                std::hint::black_box(parse_transport_source(&text));
                std::hint::black_box(parse_transport_ssrc(&text));
                let accepted = judge_unsolicited_message(&text).is_ok();
                parse_server_ports(&text).is_some() && accepted
            }
            Self::NeonGaze => crate::trackers::neon::payloads::parse_gaze_payload(data, NEON_SCENE_WIDTH_PX, NEON_SCENE_HEIGHT_PX).is_ok(),
            Self::TobiiGaze => crate::trackers::tobii::payloads::parse_gaze_payload(data, SCENE_CAM_WIDTH_PX, SCENE_CAM_HEIGHT_PX).is_ok(),
            Self::NeonCalibration => crate::trackers::neon::http_api::parse_binary_calibration(data).is_ok(),
        }
    }
}

fn rtp_h264(data: &[u8]) -> bool {
    let mut reassembler = H264Reassembler::new();
    let mut nals = Vec::new();
    for d in datagrams(data) {
        let Some(range) = rtp_payload_range(d) else { continue };
        // The session's own header reads after `Some`, unchecked there: a `Some` for a runt must panic here too.
        let header = (
            u16::from_be_bytes([d[2], d[3]]),
            u32::from_be_bytes([d[4], d[5], d[6], d[7]]),
            u32::from_be_bytes([d[8], d[9], d[10], d[11]]),
            (d[1] & 0x80) != 0,
        );
        std::hint::black_box(header);
        let payload = &d[range];
        std::hint::black_box((payload_starts_idr(payload), payload_is_parameter_set(payload)));
        reassembler.feed(payload, &mut nals);
    }
    for nal in &nals {
        std::hint::black_box(annex_b_nal_bodies(nal));
    }
    !nals.is_empty()
}

/// Split fuzz input into datagrams, each prefixed by its u16 BE length; the last takes what remains.
fn datagrams(mut data: &[u8]) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        if data.len() < 2 {
            return None;
        }
        let len = usize::from(u16::from_be_bytes([data[0], data[1]]));
        let rest = &data[2..];
        let (d, tail) = rest.split_at(len.min(rest.len()));
        data = tail;
        Some(d)
    })
}

#[cfg(test)]
#[path = "fuzz_target_tests.rs"]
mod tests;
