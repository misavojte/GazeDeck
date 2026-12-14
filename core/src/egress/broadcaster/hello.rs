//! `Hello`, the text frame a consumer receives first and again on change: the schema of every binary frame (header and record fields by name, in wire order), the status legend, the surfaces in record order, and what may be sent back.

use serde::Serialize;

use super::packet::{WireEcho, WireField, WireHeader, WireRecord};

/// The protocol string a consumer checks. `/1`: one frame per gaze sample, refused ones included, a header and one record per surface, the hello naming every field. Changes only when an existing field's meaning or position changes; an appended field does not.
pub const PROTOCOL: &str = "gazedeck-gaze/1";

/// The meaning of every record `status`, the one definition. `≤ 0` may gain
/// codes. [`crate::projection::Refusal::wire_status`] maps onto it.
pub const STATUS_LEGEND: [(i8, &str); 6] = [
    (1, "projected"),
    (0, "the tracker marked the sample invalid (glasses not worn, or no gaze estimate; on some trackers a blink); not a blink signal"),
    (-1, "stale: no pose recent enough, or the head swept too far since it"),
    (-2, "no anchor: this surface has no accepted pose yet"),
    (-3, "lead: the only pose in reach is too far in the sample's future"),
    (-4, "ray missed: parallel to the plane, behind the camera, or non-finite"),
];

/// One surface as the hello names it, in record order. The index is the
/// record's position; the name is the stable handle across profiles.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HelloSurface {
    pub name: String,
    pub width_mm: f64,
    pub height_mm: f64,
}

/// The open recording as the hello names it, so a consumer's log joins it without retyping the participant.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HelloSession {
    /// As in the recording's `manifest.json`.
    pub session_id: String,
    pub label: Option<String>,
    /// The recording's directory name, not its path: the path would tell the LAN the host's folders.
    pub folder: String,
}

/// One active device. `device_id` is the frame header's `device_id`; `hardware_id` and `label` are the manifest's, so a frame reaches its device directory through `manifest.json` alone.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HelloDevice {
    pub device_id: u32,
    pub label: String,
    pub hardware_id: String,
    /// The tracker model's serde name (`neon`, `tobii_g3`), filled by the app: egress knows no tracker.
    pub tracker: String,
}

/// What the hello says: the active profile's surfaces, the open recording, the active devices. The app builds it from its state after every change of these (profile, Start, Stop, activation, deactivation, rename); it is re-sent only if its text differs. The broadcaster serialises and delivers it in order with the frames.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hello {
    pub surfaces: Vec<HelloSurface>,
    /// The index of the surface validation runs on.
    pub validation_surface: Option<u8>,
    /// `None` outside a recording.
    pub session: Option<HelloSession>,
    /// Sorted by `device_id`.
    pub devices: Vec<HelloDevice>,
}

/// The frame as written. A struct rather than `json!` so the keys keep this
/// order on the wire, `type` first.
#[derive(Serialize)]
struct Frame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    protocol: &'static str,
    header: &'static [WireField],
    record: &'static [WireField],
    echo: &'static [WireField],
    status: serde_json::Map<String, serde_json::Value>,
    surfaces: &'a [HelloSurface],
    validation_surface: Option<u8>,
    session: Option<&'a HelloSession>,
    devices: &'a [HelloDevice],
    notes: &'static str,
}

const NOTES: &str = "one binary frame per gaze sample per device, refused samples included: the header fields, then \
one record per surface in the order of surfaces, every field f64 little-endian; frame bytes = 8 * (header.length + \
record.length * surfaces.length); take every offset from this hello by name, never a literal; ignore a frame whose \
length differs; branch on a record's status first; gaze_surface is -1 when the gaze is on no surface; \
mm = x_norm * width_mm and y_norm * height_mm of that record's surface; \
device_ts is the gaze sample's own stamp on its device's clock, and devices' clocks differ; \
eye_h_deg and eye_v_deg and the metric are from the scene camera, not the eye (Fick angles on the ray K^-1 [u, v, 1]: \
h = atan2(x, z), v = atan2(-y, sqrt(x^2 + z^2))); the metric is local to the gaze point: a step (dx, dy) mm subtends \
sqrt(m_xx dx^2 + 2 m_xy dx dy + m_yy dy^2) degrees, and it degrades as the plane turns edge-on; \
session is null outside a recording, else the recording the following frames are written to (session_id as in its \
manifest.json, folder its directory name); a frame stamped just before Start or Stop may sit on either side of the hello; \
devices lists every active device, device_id being the frame header device_id and label and hardware_id those of its \
manifest.json entry; a frame of a device may still follow the hello that drops it; \
fields are only ever appended; this hello is sent again, in order with the frames, whenever its text changes; \
echo: send the echo fields back as 32 bytes after using a frame, NaN for a time not taken; \
any JSON text frame sent back, up to 4 KiB, is stored verbatim in the session";

impl Hello {
    #[must_use]
    pub fn to_json(&self) -> String {
        let status = STATUS_LEGEND.iter().map(|(k, v)| (k.to_string(), serde_json::Value::from(*v))).collect();
        let frame = Frame {
            kind: "hello",
            protocol: PROTOCOL,
            header: WireHeader::FIELDS,
            record: WireRecord::FIELDS,
            echo: WireEcho::FIELDS,
            status,
            surfaces: &self.surfaces,
            validation_surface: self.validation_surface,
            session: self.session.as_ref(),
            devices: &self.devices,
            notes: NOTES,
        };
        // Strings, integers and floats only: serde_json cannot fail on them
        // (a non-finite extent would be written as null).
        serde_json::to_string(&frame).expect("the hello is plain data")
    }
}
