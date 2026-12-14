//! `BroadcastPacket`: one `gazedeck-gaze/1` frame, a header then one record per surface, f64 LE, fields named once in `wire_fields!`.

use super::*;
use crate::surface::MAX_SURFACES;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct WireField {
    pub name: &'static str,
    pub unit: &'static str,
}

/// One declaration per wire struct: struct, hello field list and writer, so they
/// cannot drift. A new field is appended here only.
macro_rules! wire_fields {
    ($(#[$m:meta])* $name:ident { $($(#[$fm:meta])* $f:ident : $unit:literal),* $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub struct $name { $($(#[$fm])* pub $f: f64,)* }

        impl $name {
            /// The fields in wire order, as the hello lists them.
            pub const FIELDS: &'static [WireField] = &[$(WireField { name: stringify!($f), unit: $unit }),*];
            pub const BYTES: usize = 8 * Self::FIELDS.len();

            #[inline]
            pub fn write_le(&self, out: &mut BytesMut) {
                $(out.extend_from_slice(&self.$f.to_le_bytes());)*
            }
        }
    };
}

wire_fields! {
    /// Per sample, once per frame.
    WireHeader {
        device_id: "id",
        /// The raw gaze stamp on its device's clock.
        device_ts: "s",
        /// Index of the surface the gaze is on (`SurfaceRank`); −1 if none.
        gaze_surface: "index",
        /// Eye direction relative to the scene camera's optical axis, right
        /// and up positive; NaN when invalid or the lens model refused.
        eye_h_deg: "deg",
        eye_v_deg: "deg",
    }
}

wire_fields! {
    /// Per surface, in the hello's surface order.
    WireRecord {
        /// Relative to this surface, unclamped; NaN unless `status` is 1.
        x_norm: "1",
        y_norm: "1",
        /// 1 projected; ≤ 0 why not (the hello's legend).
        status: "code",
        /// Local metric at the gaze point; NaN unless `status` is 1.
        m_xx: "deg2/mm2",
        m_xy: "deg2/mm2",
        m_yy: "deg2/mm2",
    }
}

wire_fields! {
    /// What a consumer may send back after using a frame (32 bytes). Matched
    /// on `(device_id, device_ts)`; NaN for a time it did not take.
    WireEcho {
        device_id: "id",
        device_ts: "s",
        /// The consumer's own clock at receipt and when done, raw.
        recv_ms: "ms",
        done_ms: "ms",
    }
}

impl WireRecord {
    /// A surface that projected the sample.
    #[must_use]
    pub fn projected(x_norm: f64, y_norm: f64, metric: [f64; 3]) -> Self {
        Self { x_norm, y_norm, status: 1.0, m_xx: metric[0], m_xy: metric[1], m_yy: metric[2] }
    }

    /// A surface that did not: `status` ≤ 0, every other field NaN.
    #[must_use]
    pub fn refused(status: i8) -> Self {
        let nan = f64::NAN;
        Self { x_norm: nan, y_norm: nan, status: f64::from(status), m_xx: nan, m_xy: nan, m_yy: nan }
    }
}

/// Bytes of a frame for a profile with `surfaces` surfaces:
/// `8 × (H + S × surfaces)`.
#[must_use]
pub const fn frame_bytes(surfaces: usize) -> usize {
    WireHeader::BYTES + WireRecord::BYTES * surfaces
}

/// One gaze sample for WebSocket consumers: header plus every surface's record.
/// Fixed-size, so the gaze task hands it over without allocating.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BroadcastPacket {
    pub header: WireHeader,
    pub records: [WireRecord; MAX_SURFACES],
    /// How many of `records` are the profile's.
    pub surfaces: u8,
    /// The emission stamp (`host_wall_s`, same instant as the row's `wall_ts`), so a
    /// consumer's echo is timed live against what the offline report uses.
    pub emitted_wall_s: f64,
}

impl BroadcastPacket {
    /// The device id the header carries; echoes match on it.
    #[must_use]
    pub fn device_id(&self) -> u32 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let id = self.header.device_id as u32;
        id
    }

    #[must_use]
    pub fn frame_bytes(&self) -> usize {
        frame_bytes(usize::from(self.surfaces).min(MAX_SURFACES))
    }
}

/// What the fan-in queue carries: a frame, or a replaced hello with its sequence number. One queue, so the
/// hello keeps its place among frames (`Broadcaster::set_hello`); the number lets the fan-out drop a hello that a newer one overtook.
#[derive(Debug, Clone, PartialEq)]
#[expect(clippy::large_enum_variant, reason = "a frame per gaze sample: boxing it is an allocation per sample; hellos are rare")]
pub enum Outbound {
    Frame(BroadcastPacket),
    Hello(u64, tokio_tungstenite::tungstenite::Utf8Bytes),
}
