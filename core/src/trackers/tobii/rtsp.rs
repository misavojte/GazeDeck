//! `G3Media` and `connect`: the G3's combined `/live/all` session (`rtsp://<host>:8554/live/all`) on GazeDeck's own RTSP client: DESCRIBE, SETUP, SETUP, PLAY. It describes seven media (scene camera, audio, eye cameras, gaze, sync, IMU, events); only scene and gaze are set up and PLAYed on the aggregate, as `g3pylib` does.
//!
//! Own `crate::rtsp`, not `retina`: one RTSP stack, and `retina` hides its UDP sockets, which stayed at the OS receive buffer (64 KB on Windows, less than one keyframe) where GazeDeck asks for 4 MiB. Built against the Developer Guide v1.6 and `g3pylib`; untested on hardware.
//!
//! After PLAY it is the Neon's path: `RtspSession::next_synced_rtp`, an `RtpClock` per media at the SDP `a=rtpmap:` rate (90 kHz: `g3pylib` `streams.py:36`), the same Sender Report decode and plausibility gate, FU-A reassembly in `H264Reassembler`; a packet with no anchor is dropped.

use crate::error::NetworkError;
use crate::rtsp::{MediaInfo, RtspSession};

/// Payload type of the scene camera: h264 25 fps 1920x1080 (Developer Guide v1.6 §4.2.2); same table: 97 microphone, 98 eye cameras (h264, 50 fps, 1025x256), 99 gaze, 100 sync, 101 IMU, 102 events.
pub(super) const SCENE_PAYLOAD_TYPE: u8 = 96;

/// Payload type of the gaze data media (Developer Guide v1.6 §4.2.2).
pub(super) const GAZE_PAYLOAD_TYPE: u8 = 99;

/// Every payload type the same table documents, 96 to 102.
const DOCUMENTED_PAYLOAD_TYPES: std::ops::RangeInclusive<u8> = 96..=102;

/// RTP clock rate of every G3 media: `g3pylib` converts all tracks at 90 kHz whatever the SDP says (`streams.py:36`, `:209`).
const G3_RTP_CLOCK_HZ: u32 = 90_000;

/// The two media GazeDeck sets up inside `/live/all`, by `media_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct G3Media {
    pub scene: usize,
    pub gaze: usize,
}

struct Want {
    what: &'static str,
    kind: fn(&MediaInfo) -> bool,
    documented: u8,
    none: &'static str,
    /// No media of the kind carries `documented`, and the first carries a
    /// payload type the table gives another media.
    taken: &'static str,
}

const SCENE: Want = Want {
    what: "scene video",
    kind: |m| m.media_type == "video" && m.encoding.eq_ignore_ascii_case("H264"),
    documented: SCENE_PAYLOAD_TYPE,
    none: "Tobii session has no video/H264 media",
    taken: "Tobii session: no video/H264 media carries the scene camera's PT 96, and the first \
            one carries a PT the Developer Guide gives another media",
};

const GAZE: Want = Want {
    what: "gaze",
    kind: |m| m.media_type == "application",
    documented: GAZE_PAYLOAD_TYPE,
    none: "Tobii session has no application/gaze media",
    taken: "Tobii session: no application media carries the gaze PT 99, and the first one \
            carries a PT the Developer Guide gives another media",
};

/// Pick the scene camera and gaze out of the SDP by `g3pylib`'s rule (`streams.py:248-268`): scene is the first `video` media, gaze the first `application` media (the eye cameras are H.264 too, so position tells them apart). Each pick is checked against the guide's payload type (96, 99); they agree on the documented firmware.
///
/// On a disagreement the documented payload type wins when a media of the right kind carries it (the table is Tobii's published contract, the order only `g3pylib`'s code). With none carrying it, the positional pick stands only if its payload type is not in the table; one the table gives another media (eye cameras' 98, or sync's 100 because gaze lacked an `a=rtpmap:` and `parse_sdp` dropped it) is refused as `MissingMedia`: routing sync JSON as gaze would fail quietly, a refusal reaches the operator. A standing pick logs one WARN per connect (channel 3) naming both.
pub(super) fn pick_media(media: &[MediaInfo]) -> Result<G3Media, NetworkError> {
    let scene = pick(media, &SCENE)?;
    let gaze = pick(media, &GAZE)?;
    Ok(G3Media { scene, gaze })
}

fn pick(media: &[MediaInfo], want: &Want) -> Result<usize, NetworkError> {
    let Want { what, kind, documented, .. } = *want;
    let first = media.iter().find(|m| kind(m)).ok_or(NetworkError::MissingMedia(want.none))?;
    if first.payload_type == Some(documented) {
        return Ok(first.media_id);
    }
    let pt = |m: &MediaInfo| m.payload_type.map_or_else(|| "?".to_string(), |p| p.to_string());
    if let Some(m) = media.iter().find(|m| kind(m) && m.payload_type == Some(documented)) {
        log::warn!(
            "[tobii] /live/all: the first {what} media is PT {} (media {}), the guide \
             documents PT {documented}; setting up PT {documented} (media {})",
            pt(first),
            first.media_id,
            m.media_id
        );
        return Ok(m.media_id);
    }
    if first.payload_type.is_some_and(|p| DOCUMENTED_PAYLOAD_TYPES.contains(&p)) {
        return Err(NetworkError::MissingMedia(want.taken));
    }
    log::warn!(
        "[tobii] /live/all: no {what} media carries the documented PT {documented}; \
         setting up the first one, PT {} (media {})",
        pt(first),
        first.media_id
    );
    Ok(first.media_id)
}

/// Open `/live/all` at `url` on the unit at `address:port` and start it: DESCRIBE; SETUP of scene camera and gaze in SDP order, one UDP socket pair each, the second carrying the first's `Session` id; one PLAY on the aggregate URL (`g3pylib`'s order is arbitrary, the unit takes either).
///
/// Each media's `RtpClock` runs at its SDP rate. A picked media whose rtpmap names another rate than 90 kHz logs one WARN per connect: `g3pylib` would use 90 kHz there, and until the second Sender Report the clock runs at the SDP's.
pub(super) async fn connect(address: &str, port: u16, url: &str) -> Result<(RtspSession, G3Media), NetworkError> {
    let mut session = RtspSession::connect(address, port).await?;
    session.describe_url(url).await?;
    let picked = pick_media(&session.media)?;
    for (what, id) in [("scene", picked.scene), ("gaze", picked.gaze)] {
        let rate = session.media[id].clock_rate;
        if rate != G3_RTP_CLOCK_HZ {
            log::warn!(
                "[tobii] /live/all: the {what} media's rtpmap names {rate} Hz; \
                 the G3 stamps at {G3_RTP_CLOCK_HZ} Hz (g3pylib)"
            );
        }
    }
    let mut ids = [picked.scene, picked.gaze];
    ids.sort_unstable();
    session.setup_media(&ids).await?;
    let aggregate = session.aggregate_url().to_string();
    session.play_url(&aggregate).await?;
    Ok((session, picked))
}
