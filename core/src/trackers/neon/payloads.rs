//! Pupil Neon RTSP payload parsers: pure functions, raw wire bytes in, typed packet with raw scene-camera pixels out (undistortion is the engine's stage).
//!
//! Gaze (`com.pupillabs.gaze1`, ~200 Hz): payload length selects the variant (vendor `data_class_by_raw_len`):
//!
//! | bytes | class | struct | bytes 0–7 |
//! |-------|-------|--------|-----------|
//! | 9   | `GazeData`                       | `!ffB`   | gaze point |
//! | 17  | `DualMonocularGazeData`          | `!ffBff` | **left eye only** |
//! | 25  | `BinoAndDualMonoGazeData`        | `!ffBffff` | gaze point |
//! | 65  | `EyestateGazeData`               | `!ffB…`  | gaze point |
//! | 89  | `EyestateEyelidGazeData`         | `!ffB…`  | gaze point |
//! | 105 | `EyestateEyelidDualMonoGazeData` | `!ffB…`  | gaze point |
//!
//! Every variant puts `worn` at byte 8, so that read is safe at any length. The 17-byte variant (`left.x, left.y, worn, right.x, right.y`) carries no binocular gaze point: see `parse_gaze_payload`.
//!
//! Eye state (65 B and longer, "Compute eye state" on): big-endian f32, unaligned. 65 B: seven f32 per eye (left 9..37, right 37..65), each starting with pupil diameter (mm), read at 9 and 37 one eye at a time (a NaN in one eye keeps the other); the other six (eyeball centre, optical axis) are not read. 89 B appends per eye top and bottom eyelid angles (rad) and aperture (mm), left 65..77, right 77..89; 105 B appends the two monocular gaze points at 89..105. We read and record the apertures (73, 85).
//!
//! `worn` is the vendor's wear detection and stays a Neon word here; what crosses the seam is [`RawGaze::valid`]. For the Neon they coincide (NeonNet emits a coordinate whenever worn), so a blink is `valid` with a lid-degraded estimate (`device/gaze_stage.rs`). IMU payloads are not parsed.

use crate::device::{EyeState, RawGaze};
use crate::telemetry::GazeRefusal;

/// The experimental dual-monocular payload `!ffBff`: left eye in bytes 0-7, right in 9-16, no combined estimate.
const DUAL_MONOCULAR_LEN: usize = 17;

/// Shortest payload carrying eye state (`EyestateGazeData`, 65 B) and its pupil diameters, left and right (first f32 of each eye's seven).
const EYE_STATE_LEN: usize = 65;

/// Shortest parseable payload: `!ffB`, gaze point and `worn`.
const GAZE_PREFIX_LEN: usize = 9;

/// Whether a gaze payload of `payload_len` bytes (footer `gaze_payload_bytes`) carries eye state, so pupil diameter.
#[must_use]
pub fn carries_eye_state(payload_len: u32) -> bool {
    usize::try_from(payload_len).is_ok_and(carries)
}

/// The one eye-state threshold: the live advice and the export sidecar (`carries_eye_state`) cannot disagree on a recording.
fn carries(len: usize) -> bool {
    len >= EYE_STATE_LEN
}

/// Told once per device when an accepted gaze payload carries no eye state.
const EYE_STATE_OFF_ADVICE: &str = "This Neon is streaming gaze without eye state, so its recordings will have no pupil diameter or eyelid aperture. Turn on Compute eye state in the Neon Companion app.";

/// Advice for a payload length the parser accepts but that carries no eye state; `None` for refused lengths (runts, 17 B), which have their own remedy.
pub(crate) fn eye_state_advice(len: usize) -> Option<&'static str> {
    (len >= GAZE_PREFIX_LEN && len != DUAL_MONOCULAR_LEN && !carries(len)).then_some(EYE_STATE_OFF_ADVICE)
}
const PUPIL_DIAMETER_AT: [usize; 2] = [9, 37];

/// Shortest payload carrying eyelids (89 B; 105 B too) and its eyelid apertures, left and right.
const EYELID_LEN: usize = 89;
const EYELID_APERTURE_AT: [usize; 2] = [73, 85];

/// Parse a gaze RTP payload into a packet with raw pixel coordinates; `Err` for runt payloads, non-finite values and the 17-byte variant. The reason is returned, not logged: a pure 200 Hz function with no device context, so the caller counts it into the footer and tells this device's operator (a process-global `Once` latch reported only the first of two Neons).
///
/// Why 17 bytes is refused: bytes 0-7 there are the left eye's monocular gaze, not the binocular estimate; reading them uniformly silently substitutes one eye, biased and unmarked, and a midpoint would be GazeDeck's own estimator under the vendor's label. A visible gap beats a quietly wrong coordinate: dropped, counted into `footer.json`, operator told once with the remedy.
///
/// Undistortion, ordering, timestamping and sequencing are the engine's ([`crate::device::gaze_stage::GazeStage`]).
pub(crate) fn parse_gaze_payload(
    data: &[u8],
    scene_w_px: u32,
    scene_h_px: u32,
) -> Result<RawGaze, GazeRefusal> {
    if data.len() < GAZE_PREFIX_LEN {
        return Err(GazeRefusal::Unusable);
    }

    if data.len() == DUAL_MONOCULAR_LEN {
        return Err(GazeRefusal::UnsupportedVariant);
    }

    // Every other known variant is `!ffB`-prefixed (binocular point in bytes 0-7, `worn` at byte 8); unknown lengths are read the same way on purpose: the vendor only ever appended.
    let raw_x = f32::from_be_bytes([data[0], data[1], data[2], data[3]]);
    let raw_y = f32::from_be_bytes([data[4], data[5], data[6], data[7]]);
    let worn = data[8] != 0;

    if !raw_x.is_finite() || !raw_y.is_finite() {
        return Err(GazeRefusal::Unusable);
    }

    // Eye state is recorded, never a gate. Eyelid aperture: `None` below 89 B or when either eye is not finite. Pupil
    // diameter: per eye, `None` below 65 B or for a non-finite eye only; 0 and negative values are kept as sent.
    let eye = EyeState {
        eyelid_aperture_mm: if data.len() >= EYELID_LEN { eye_pair(data, EYELID_APERTURE_AT) } else { None },
        pupil_diameter_mm: if data.len() >= EYE_STATE_LEN {
            PUPIL_DIAMETER_AT.map(|at| eye_value(data, at))
        } else {
            [None, None]
        },
    };

    // Raw scene-image pixels, unconditionally: a per-sample sniff rescaling when both coords fell in [0, 1.5] turned a genuine top-left gaze into a jump to (1600, 1200).
    Ok(RawGaze {
        eye,
        ..RawGaze::from_pixels(
            f64::from(raw_x),
            f64::from(raw_y),
            // Wear detection is this tracker's whole answer to "usable estimate": no other signal, none inferred. Eyelids are recorded, not a gate.
            worn,
            scene_w_px,
            scene_h_px,
        )
    })
}

/// One f32 per eye at `[left, right]` offsets, big-endian; `None` if either is out of range or not finite (a NaN in a JSON array is written `null` and would not read back).
fn eye_pair(data: &[u8], at: [usize; 2]) -> Option<[f32; 2]> {
    let pair = [read_be_f32(data, at[0])?, read_be_f32(data, at[1])?];
    pair.iter().all(|v| v.is_finite()).then_some(pair)
}

/// One eye's f32 at byte `at`, big-endian; `None` if out of range or not finite. Never [`eye_pair`]: one eye's NaN must not drop the other.
fn eye_value(data: &[u8], at: usize) -> Option<f32> {
    read_be_f32(data, at).filter(|v| v.is_finite())
}

fn read_be_f32(data: &[u8], at: usize) -> Option<f32> {
    let bytes: [u8; 4] = data.get(at..at + 4)?.try_into().ok()?;
    Some(f32::from_be_bytes(bytes))
}

#[cfg(test)]
#[path = "payloads_tests.rs"]
mod tests;
