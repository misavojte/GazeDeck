//! One struct per row type: one line of each JSONL stream.

use serde::Serialize;
use crate::clock::DeviceTime;
use serde_json::Value;

/// A row struct's keys in declaration order, read off its `Deserialize` derive: the manifest's
/// `row_fields`, never listed by hand.
#[must_use]
pub fn row_fields<T: serde::de::DeserializeOwned>() -> &'static [&'static str] {
    use serde::de::{Error, Visitor};
    struct Probe<'a>(&'a std::cell::Cell<&'static [&'static str]>);
    impl<'de> serde::Deserializer<'de> for Probe<'_> {
        type Error = serde::de::value::Error;
        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
            Err(Error::custom("not a struct"))
        }
        fn deserialize_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            fields: &'static [&'static str],
            _: V,
        ) -> Result<V::Value, Self::Error> {
            self.0.set(fields);
            Err(Error::custom("fields read"))
        }
        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
            option unit unit_struct newtype_struct seq tuple tuple_struct map enum identifier
            ignored_any
        }
    }
    let fields = std::cell::Cell::new(&[][..]);
    let _ = T::deserialize(Probe(&fields));
    fields.get()
}

/// One line of an enveloped `.jsonl.zst` stream: `{ seq, wall_ts, ...row }`. The writer passes
/// `T = &Row`, so a row is never copied.
#[derive(Serialize, serde::Deserialize, Clone, Debug)]
pub struct Enveloped<T> {
    pub seq: u64,
    pub wall_ts: f64,
    #[serde(flatten)]
    pub row: T,
}

fn no_pupil(p: &[Option<f32>; 2]) -> bool {
    p.iter().all(Option::is_none)
}

/// One pose-recovery attempt, 1:1 with a `SceneRegistration`.
#[derive(Serialize, serde::Deserialize, Clone, Debug)]
pub struct PoseRow {
    /// Device-Unix-seconds (NTP-anchored). Primary key with `surface` (one row per surface per
    /// frame).
    pub device_ts: DeviceTime,
    /// Index in the manifest's `surfaces`.
    pub surface: u8,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub rvec: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tvec: Option<[f64; 3]>,
    pub distance_mm: f64,
    pub detected_tag_ids: Vec<u32>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub reproj_err_px: Option<f64>,
    /// AprilTag + PnP, worker pick-up to registration returned, ms: the detect segment of
    /// [`Self::latency_ms`], on the same instant chain as the four columns below.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub processing_ms: Option<f64>,
    /// Host-side pose latency, ms, host-monotonic: the access unit's last RTP packet off the socket
    /// to this registration reaching the live flow. Equals `queue_ms + decode_ms + mailbox_ms +
    /// processing_ms + handoff_ms` within float noise (`vision::FrameTiming`). The transit before
    /// it (capture to host arrival) needs the probe offset: offline report `pose.a_ms`, as gaze
    /// `A`. `None` on a synthetic or re-fed frame.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub latency_ms: Option<f64>,
    /// Segment 1: socket to decoder call (pump queue, batch drain, depacketise). About a frame
    /// interval when the next frame closed the access unit instead of the RTP marker (footer
    /// `scene_au_closed_by_next_frame`).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub queue_ms: Option<f64>,
    /// Segment 2: inside the decoder call(s). Decoder is footer
    /// `scene_decoder`/`scene_decoder_detail`; not comparable across them.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub decode_ms: Option<f64>,
    /// Segment 3: publication into the latest-wins detection mailbox to the worker's pick-up. Large
    /// only while detection is busy with an older frame.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub mailbox_ms: Option<f64>,
    /// Segment 5: registration returned to the live flow receiving it, including the `video_tx`
    /// wait (a frame superseded in a drained batch carries the drain wait here: true, and the
    /// point).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub handoff_ms: Option<f64>,
    /// From the tracking fallback, not direct detection. `Some(true)` when tracked; omitted on
    /// primary detections.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tracked: Option<bool>,
    /// This pose was fitted through a blurred forward model rather than solved from detected
    /// corners: no `reproj_err_px`, a photometric gate instead. Measured ~8 mm on the surface at
    /// p50 against a detected pose's sub-millimetre. Any accuracy or residual statistic not split
    /// on this column mixes two populations.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub forward_blur: Option<bool>,
    /// Distinct layout tags the pose was scored over when that is not [`Self::detected_tag_ids`]'s
    /// length: present exactly when [`Self::forward_blur`] is. A fitted pose records
    /// `detected_tag_ids: []`, so a reader rebuilding `pose_tag_count` from the length gets `0` and
    /// refuses the pose on `MIN_POSE_TAGS`, which live did not (replay control: anchor
    /// agreement 46.8 % without, 98 % with). `analysis::reproject::pose_accepted` counts on
    /// `pose_tag_count`, as live does.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub fit_tag_count: Option<usize>,
    /// Tag count the live acceptance gate used for this surface's pose
    /// (`SceneRegistration::pose_tag_count`), on every row. `detected_tag_ids` lists the whole
    /// frame, so on a multi-surface frame it counts other surfaces' tags and picks the wrong
    /// minimum and residual ceiling. Read by `analysis::reproject::pose_tag_count`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub pose_tag_count: Option<u32>,
    /// Global image motion against the previous frame, raw pixels `[dx, dy]`
    /// (`SceneRegistration::image_motion`): the increment the live motion carry integrated, so a
    /// carried sample can be audited offline. `None` on the first frame after a discontinuity.
    /// Every surface's row of a frame carries the same value.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub image_motion_px: Option<[f64; 2]>,
}

/// Why the live projection refused a gaze sample (`projection::Refusal`).
#[derive(Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GazeRefusalReason {
    Stale,
    /// The only pose within reach was ahead of the sample by more than `max_pose_lead`. The one
    /// reason `dropped_by_freshness` also marks.
    Lead,
    NoAnchor,
    OffPlane,
}

/// Every surface's wire `status` for one gaze sample, in the manifest's surface order: 1 projected,
/// 0 tracker-invalid, -1 stale, -2 no anchor, -3 lead, -4 ray missed (the hello's legend). Written
/// as a JSON array of the profile's length; fixed-size, so a row allocates nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfaceStatuses {
    len: u8,
    codes: [i8; crate::surface::MAX_SURFACES],
}

impl SurfaceStatuses {
    #[must_use]
    pub fn new(codes: impl IntoIterator<Item = i8>) -> Self {
        let mut out = Self { len: 0, codes: [0; crate::surface::MAX_SURFACES] };
        for (slot, c) in out.codes.iter_mut().zip(codes) {
            *slot = c;
            out.len += 1;
        }
        out
    }

    #[must_use]
    pub fn as_slice(&self) -> &[i8] {
        &self.codes[..usize::from(self.len)]
    }
}

impl Serialize for SurfaceStatuses {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.as_slice().serialize(s)
    }
}

impl<'de> serde::Deserialize<'de> for SurfaceStatuses {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self::new(Vec::<i8>::deserialize(d)?))
    }
}

/// Every surface's plane point `[x_mm, y_mm]` for one gaze sample, in the manifest's surface
/// order: the mm behind each wire record's 0-1 `x,y` (normalise with that surface's manifest size).
/// `null` = refused (see [`SurfaceStatuses`]) or projected to a non-finite point (status 1, wire
/// sent NaN). NaN sentinel inside, not `Option`: a row stays small and allocation-free.
#[derive(Clone, Copy, Debug)]
pub struct SurfacePoints {
    len: u8,
    mm: [[f64; 2]; crate::surface::MAX_SURFACES],
}

impl SurfacePoints {
    #[must_use]
    pub fn new(points: impl IntoIterator<Item = Option<[f64; 2]>>) -> Self {
        let mut out = Self { len: 0, mm: [[f64::NAN; 2]; crate::surface::MAX_SURFACES] };
        for (slot, p) in out.mm.iter_mut().zip(points) {
            // serde_json writes NaN as null and cannot read null back as f64: one null, whole pair.
            if let Some(p) = p.filter(|p| p.iter().all(|v| v.is_finite())) {
                *slot = p;
            }
            out.len += 1;
        }
        out
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = Option<[f64; 2]>> + '_ {
        self.mm[..usize::from(self.len)].iter().map(|p| p.iter().all(|v| v.is_finite()).then_some(*p))
    }

    #[must_use]
    pub fn get(&self, surface: usize) -> Option<[f64; 2]> {
        self.iter().nth(surface).flatten()
    }
}

impl PartialEq for SurfacePoints {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

impl Serialize for SurfacePoints {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.iter())
    }
}

impl<'de> serde::Deserialize<'de> for SurfacePoints {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self::new(Vec::<Option<[f64; 2]>>::deserialize(d)?))
    }
}

#[derive(Serialize, serde::Deserialize, Clone, Debug)]
pub struct GazeRow {
    pub device_ts: DeviceTime,
    /// Surface the sample landed on (index into the manifest's `surfaces`), hence the plane
    /// `x_mm`/`x_norm` and the pose keys refer to. `None` when no projection happened.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub surface: Option<u8>,
    /// Every surface's wire `status` for this sample, as the wire frame carried it (or would have,
    /// with no consumer or a full fan-in) ([`SurfaceStatuses`]). Status 1 on one surface only means
    /// the only candidate (say the monitor in front of a wall lost its pose), not a choice among
    /// several. Live rows always write it.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub surface_status: Option<SurfaceStatuses>,
    /// Every surface's `[x_mm, y_mm]` as the wire frame carried it (or would have)
    /// ([`SurfacePoints`]); same length and order as `surface_status`. `null` beside status 1 =
    /// projected, non-finite (wire sent NaN). Live evidence only: re-analysis re-solves
    /// `surface`/`x_mm`/`x_norm` and leaves this key, so after it `surface_mm[surface]` may differ
    /// from `[x_mm, y_mm]`. Offline per-surface coordinates come from reproject, not this key.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub surface_mm: Option<SurfacePoints>,
    pub x_px: f64,
    pub y_px: f64,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub valid: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub source_seq: Option<u64>,
    pub raw_x_norm: f64,
    pub raw_y_norm: f64,
    /// Eyelid aperture per eye, `[left, right]`, mm: where a Neon blink shows (`valid` there is
    /// wear detection and stays true). Neon 89 and 105 B payloads only (footer
    /// `gaze_payload_bytes`; "Compute eye state" on in the Companion app); G3 reports none. Absent
    /// when either eye is missing or not finite.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub eyelid_aperture_mm: Option<[f32; 2]>,
    /// Pupil diameter per eye, `[left, right]`, mm, as the tracker sent it (0 and negative
    /// included). Neon payloads of 65 B and longer ("Compute eye state" on), G3
    /// `eyeleft`/`eyeright.pupildiameter`. A missing eye is `null` (`[3.4, null]`); the key is
    /// omitted when both are missing and reads back as `[None, None]`. Recorded only, never a gate.
    #[serde(skip_serializing_if = "no_pupil", default)]
    pub pupil_diameter_mm: [Option<f32>; 2],
    /// FK to `poses.device_ts`; `None` when no projection happened. With
    /// `interpolated_to_device_ts` set this is the earlier pose of the two, so the key resolves and
    /// the signed pose age stays non-negative.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub used_pose_device_ts: Option<DeviceTime>,
    /// FK to `poses.device_ts` for the later of two bracketing poses, set only when the anchor was
    /// interpolated. `None` = one measured pose held zero-order (not recoverable from other
    /// columns).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub interpolated_to_device_ts: Option<DeviceTime>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub x_norm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub y_norm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub x_mm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub y_mm: Option<f64>,
    /// Refused on the lead side of the freshness gate (`projection::Refusal::Lead`): a usable pose
    /// existed, but only ahead of the sample and further than `max_pose_lead_seconds` (bursty gaze
    /// delivery, or the two media clocks disagreeing). Counted as `c3_dropped_by_freshness`.
    /// `false` with `used_pose_device_ts == None` is a registration failure
    /// (`c2_registration_failed`): `NoAnchor`, `Stale` or `OffPlane`.
    pub dropped_by_freshness: bool,
    /// Why the live projection refused this sample; `None` when projected. Splits what
    /// `dropped_by_freshness == false` lumps: `stale`, `no_anchor`, `off_plane`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub refusal: Option<GazeRefusalReason>,
    /// Q1 platform-pipeline latency: host-monotonic ms from vendor-payload parse (F1 ingress) to
    /// surface-coordinate emission in the gaze task. `None` for drained samples and packets without
    /// an ingress stamp (synthetic injections).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub latency_ms: Option<f64>,
    /// Rotation path length, degrees, the anchor plane was carried across before projecting
    /// (`projection::MotionCarry`: rotated by the motion the video reported since the anchor's
    /// frame, the one signal inside a registration gap). Absent when used as measured: interpolated
    /// samples, ordinary holds, carry off. A carried coordinate is derived, not measured; this
    /// separates the two.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub carried_deg: Option<f64>,
    /// Eye direction relative to the scene camera's optical axis, degrees, `[h, v]`, right and up
    /// positive, as the frame carried it. Absent when the tracker marked the sample invalid or the
    /// lens model refused its pixel.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub eye_deg: Option<[f64; 2]>,
    /// Local metric at the gaze point on `surface`, deg^2 per mm^2, `[m_xx, m_xy, m_yy]`: a step
    /// `(dx, dy)` mm subtends `sqrt(m_xx*dx^2 + 2*m_xy*dx*dy + m_yy*dy^2)` degrees from the scene
    /// camera. Recorded, not re-derived (a carried sample's plane is not in `poses`). Absent when
    /// not projected.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub metric: Option<[f64; 3]>,
}

impl GazeRow {
    /// The tracker flagged the sample: `valid` false, or raw gaze x or y NaN. Tracking loss wherever read, never projected.
    #[must_use]
    pub fn tracker_invalid(&self) -> bool {
        matches!(self.valid, Some(false)) || self.raw_x_norm.is_nan() || self.raw_y_norm.is_nan()
    }
}

/// One thing a WebSocket consumer sent back, or one ping GazeDeck timed. Rows of `CONSUMER_FILE`;
/// the envelope's `wall_ts` is host wall clock at arrival, stamped before parsing.
#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq)]
pub struct ConsumerRow {
    pub kind: ConsumerRowKind,
    /// Peer address (`ip:port`); tells consumers of one stream apart.
    pub peer: std::sync::Arc<str>,
    /// Echo: the echoed packet's device id and device timestamp, matched exactly (`f64` copied
    /// bit-for-bit).
    pub device_id: Option<u32>,
    pub device_ts: Option<f64>,
    /// Echo with the optional suffix: the consumer's own clock at receipt and at done, ms. Raw:
    /// GazeDeck never compares them; offline analysis does, after estimating the consumer-host
    /// offset (minimum forward and return delay).
    pub recv_ms_k: Option<f64>,
    pub done_ms_k: Option<f64>,
    pub rtt_ms: Option<f64>,
    /// Note: the consumer's JSON, verbatim, never interpreted.
    pub raw: Option<Value>,
}

#[derive(Debug, Clone, Copy, Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConsumerRowKind {
    Echo,
    Pong,
    Note,
}

/// One access unit (coded frame) in `video.{ext}`: where it sits and when it was captured. The
/// elementary stream carries no timing, so this is the only record of video presentation time: with
/// it a consumer remuxes to MP4 with true per-frame PTS, without it only a constant-rate guess
/// remains, drifting against the gaze clock. Read by the export (`analysis::export`,
/// `worldCamera.mp4`), which reads only these byte ranges: the raw file may hold unindexed fragments.
#[derive(Serialize, serde::Deserialize, Clone, Debug)]
pub struct VideoIndexRow {
    pub seq: u64,
    /// Device-Unix-seconds (NTP-anchored), the frame's presentation time. Equals `poses.device_ts`
    /// for frames that reached the detector; frames the latest-wins detector skipped appear only
    /// here.
    pub device_ts: DeviceTime,
    pub offset: u64,
    pub len: u64,
    /// IDR slice: a valid seek/splice point.
    pub keyframe: bool,
    /// The bitstream is spliced just before this unit: bytes the device sent are missing here, and
    /// decoding resumes cleanly only at the next keyframe. Set when a recording hop dropped a NAL
    /// (raw fan-out or writer channel full, failed write), after RTP loss, a packet the socket
    /// reader shed, the partial NAL the depacketizer discards at either, and a reconnect. Not set
    /// by the depacketizer's own resets without a sequence gap (interrupted FU-A, oversize NAL),
    /// never on the first row. In-band because an out-of-band tally cannot say where, and
    /// misattributes it by the full queue depth.
    pub gap_before: bool,
}

/// One row of [`CLOCK_PAIRS_FILE`](crate::recording_format::CLOCK_PAIRS_FILE): one Sender Report,
/// `device_s` its NTP field (device clock), `host_s` host wall clock at arrival. Their difference is
/// one-way delay minus offset, so the window minimum estimates the offset.
#[derive(Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct ClockPairRow {
    pub stream: String,
    pub media: usize,
    pub device_s: f64,
    pub host_s: f64,
}

/// One row of [`CLOCK_PROBE_FILE`](crate::recording_format::CLOCK_PROBE_FILE): host wall clock
/// either side of one exchange, the device's reading, round trip on the host monotonic clock
/// (`host_send_s`, `host_recv_s`, `device_s`, `rtt_ms`). An alias on purpose: the engine's record
/// is the row, so the live guard (`ProbeExchangeRecord::offset`: refuses a host wall clock that
/// moved during the exchange) is the offline one. A `rtt_ms` disagreeing with `host_recv_s -
/// host_send_s` flags such a row for readers without this crate.
pub type ClockProbeRow = crate::clock::ProbeExchangeRecord;

/// One row in `journal.jsonl.zst`. Not `#[non_exhaustive]`: additions are intentionally breaking.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum JournalEvent {
    /// Episodes carry no role: numbered by completion order (`analysis::stimuli`). One device's;
    /// `Complete`/`Cancel` pair with it by `episode_id`.
    ValidationStart {
        episode_id: String,
        device_id: u32,
    },
    ValidationComplete {
        episode_id: String,
    },
    /// The episode left its points step for the nodding task: gaze rows before the mark scored
    /// accuracy, precision, data loss and target matches, those from it the lag
    /// (`validation::NodBoundary`). Gaze `wall_ts` agrees with the split to within one gaze batch.
    /// At most one per episode; without it the episode splits 2 s per target after its start.
    ValidationNodStart {
        episode_id: String,
    },
    ValidationCancel {
        episode_id: String,
        /// Operator-supplied reason, required (empty string when declined).
        reason: String,
    },
    /// The operator rejected a completed episode; `analysis::stimuli` suffixes its name. No client
    /// emits it yet.
    ValidationRejected {
        episode_id: String,
    },
    /// Operator-marked segment (Tier-2: `calibration`, `free_use`; any other kind allowed for
    /// ad-hoc annotation). Open intervals bounded by `wall_ts` of Start/End rows.
    SegmentStart {
        kind: String,
    },
    SegmentEnd {
        kind: String,
    },
    /// A validation nodding task measured the gaze-to-scene lag and the live projection adds it to
    /// every gaze stamp from this row on (`validation::LagScore`). Offline
    /// applies it to the whole device from recording start until the next such row
    /// (`analysis::reproject::scene_lag_at`); reproducing live reads it from this row on
    /// (`scene_lag_in_force_at`).
    SceneLagApplied {
        device_id: u32,
        episode_id: String,
        lag_ms: f64,
        ci_low_ms: f64,
        ci_high_ms: f64,
    },
    /// The lag live projection of `device_id` was already adding when this recording started: one
    /// row per active device, `0.0` included, first in the journal. The lag lives per activation,
    /// so a second recording on one activation starts with the first's value. `episode_id` names
    /// the measuring episode, `None` if none this activation.
    SceneLagInForce {
        device_id: u32,
        lag_ms: f64,
        episode_id: Option<String>,
    },
    /// Tracker battery: one row per active device with a reading at start (after every
    /// `SceneLagInForce`), then one per poll (gazedeck-app, every 30 s); the discharge curve
    /// explains a lost tail. `age_s`: age of the reading when written (host monotonic; a duration).
    /// `charging` is `None` when the tracker does not say (every Neon). Record-only.
    BatteryReading {
        device_id: u32,
        level_pct: u8,
        charging: Option<bool>,
        age_s: u64,
    },
    /// Operator mark: one instant like a TTL pulse (GUI "Mark", CLI stdin `mark`). The row's
    /// `wall_ts` is its stamp; `number` counts marks in this recording from 1. Not analysed yet.
    /// Future: software marks from stimulus software over the WebSocket (inbound JSON notes), read
    /// as marks offline.
    Mark {
        number: u32,
    },
    /// A consumer (stimulus program) receiving gaze over the broadcaster while this recording is
    /// open, `peer` its `ip:port`. Record-only. Reading presence intervals:
    /// - pair with `ConsumerDisconnected` by `peer`; no `ConsumerDisconnected` = present to the end;
    /// - a consumer connected before Start gets this row up to 1 s after the start rows (1 Hz
    ///   check): its `connected_wall_ts` (host wall at handshake) precedes the row's `wall_ts` then,
    ///   and says it was present from the start;
    /// - `wall_ts` to device time through `RecordedDevice::wall_to_device`, as marks.
    ConsumerConnected {
        peer: String,
        connected_wall_ts: f64,
    },
    /// The consumer's connection closed. `wall_ts` = when GazeDeck saw the close, not when gaze
    /// stopped reaching it: a peer lost without FIN/RST (power cut, Wi-Fi drop, sleep) shows up
    /// only at the OS retransmission timeout (Windows ~20 s, Linux ~15 min). `close_code`: the
    /// WebSocket close code the program sent (1000/1001 = closed on purpose), `None` = no Close
    /// frame (crash, kill, link loss). A close after Stop writes nothing.
    ConsumerDisconnected {
        peer: String,
        close_code: Option<u16>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `valid` false or either raw gaze coordinate NaN; a missing `valid` flag is not invalid.
    #[test]
    fn tracker_invalid_reads_valid_flag_and_nan_raw_gaze() {
        let row: GazeRow = serde_json::from_str(r#"{"device_ts":1.0,"x_px":2.0,"y_px":3.0,"valid":true,
            "raw_x_norm":0.5,"raw_y_norm":0.5,"dropped_by_freshness":false}"#).expect("row decodes");
        assert!(!row.tracker_invalid());
        assert!(!GazeRow { valid: None, ..row.clone() }.tracker_invalid(), "no flag is not invalid");
        assert!(GazeRow { valid: Some(false), ..row.clone() }.tracker_invalid());
        assert!(GazeRow { raw_x_norm: f64::NAN, ..row.clone() }.tracker_invalid());
        assert!(GazeRow { raw_y_norm: f64::NAN, ..row }.tracker_invalid());
    }

    /// Per-surface mm writes a refused and a non-finite entry as `null`, so the gazes line stays
    /// readable, and reads back equal.
    #[test]
    fn surface_mm_round_trips_with_null_for_refused_and_non_finite() {
        let pre = r#"{"device_ts":1.0,"x_px":2.0,"y_px":3.0,"valid":true,
            "raw_x_norm":0.5,"raw_y_norm":0.5,"dropped_by_freshness":false}"#;
        let mut row: GazeRow = serde_json::from_str(pre).expect("row decodes");
        row.surface_status = Some(SurfaceStatuses::new([1, -2, 1, 1]));
        row.surface_mm = Some(SurfacePoints::new([Some([120.5, -3.25]), None, Some([f64::NAN, 4.0]), Some([5.0, f64::NAN])]));
        let out = serde_json::to_string(&row).expect("serialise");
        assert!(out.contains(r#""surface_mm":[[120.5,-3.25],null,null,null]"#), "{out}");
        assert!(out.contains(r#""surface_status":[1,-2,1,1]"#), "{out}");
        let back: GazeRow = serde_json::from_str(&out).expect("gazes line stays readable");
        assert_eq!(back.surface_mm, row.surface_mm);
        assert_eq!(back.surface_status, row.surface_status);
        let mm = back.surface_mm.expect("written");
        assert_eq!(mm.iter().collect::<Vec<_>>(), [Some([120.5, -3.25]), None, None, None]);
        assert_eq!(serde_json::to_string(&back).expect("serialise"), out);
    }

    /// A row lives inline in validation capture (`MAX_CAPTURE_GAZE_ROWS` per device) and in every
    /// offline copy, so its size is bounded.
    #[test]
    fn gaze_row_size_stays_within_bound() {
        assert!(std::mem::size_of::<GazeRow>() <= 432, "{}", std::mem::size_of::<GazeRow>());
    }

    /// The eye column is written only when the tracker sent it; a row without it reads back as
    /// `None`, with it `[left, right]` round-trips exactly.
    #[test]
    fn eye_column_is_omitted_when_absent_and_round_trips_when_present() {
        let pre_5_2 = r#"{"device_ts":1.0,"x_px":2.0,"y_px":3.0,"valid":true,
            "raw_x_norm":0.5,"raw_y_norm":0.5,"dropped_by_freshness":false}"#;
        let mut row: GazeRow = serde_json::from_str(pre_5_2).expect("5.1 row decodes");
        assert_eq!(row.eyelid_aperture_mm, None);
        let out = serde_json::to_string(&row).expect("serialise");
        assert!(!out.contains("eyelid"), "{out}");

        row.eyelid_aperture_mm = Some([9.75, 0.0]);
        let out = serde_json::to_string(&row).expect("serialise");
        assert!(out.contains(r#""eyelid_aperture_mm":[9.75,0.0]"#), "{out}");
        let back: GazeRow = serde_json::from_str(&out).expect("5.2 row decodes");
        assert_eq!(back.eyelid_aperture_mm, Some([9.75, 0.0]));
    }

    /// Pupil diameter is `[left, right]` with `null` for a missing eye, omitted when both are
    /// missing; a row without the key reads as both missing.
    #[test]
    fn pupil_diameter_round_trips_and_old_rows_read_none() {
        let pre_5_11 = r#"{"device_ts":1.0,"x_px":2.0,"y_px":3.0,"valid":true,
            "raw_x_norm":0.5,"raw_y_norm":0.5,"eyelid_aperture_mm":[9.0,9.5],"dropped_by_freshness":false}"#;
        let mut row: GazeRow = serde_json::from_str(pre_5_11).expect("5.10 row decodes");
        assert_eq!(row.pupil_diameter_mm, [None, None]);
        let out = serde_json::to_string(&row).expect("serialise");
        assert!(!out.contains("pupil"), "{out}");

        for (pupil, text) in [
            ([Some(3.25), Some(0.0)], r#""pupil_diameter_mm":[3.25,0.0]"#),
            ([Some(3.5), None], r#""pupil_diameter_mm":[3.5,null]"#),
            ([None, Some(-1.5)], r#""pupil_diameter_mm":[null,-1.5]"#),
        ] {
            row.pupil_diameter_mm = pupil;
            let out = serde_json::to_string(&row).expect("serialise");
            assert!(out.contains(text), "{out}");
            let back: GazeRow = serde_json::from_str(&out).expect("5.11 row decodes");
            assert_eq!(back.pupil_diameter_mm, pupil);
            assert_eq!(back.eyelid_aperture_mm, Some([9.0, 9.5]));
        }
    }
}
