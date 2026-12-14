//! `EyeState`: eye measurements beside the gaze point, parser to `gazes` row. Recorded only, never a gate.

use serde::{Deserialize, Serialize};

/// Per-eye measurements, `[left, right]`, millimetres, as sent (0 and negatives included). Non-finite values are never stored (would not read back from JSON).
///
/// `eyelid_aperture_mm` is whole or absent (the Neon sends both eyes in one payload); `pupil_diameter_mm` is per eye (the G3 reports each eye alone): `[Some(3.4), None]` is written `[3.4, null]`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct EyeState {
    /// Eyelid aperture, Neon 89 and 105 B payloads. `None` when absent or either eye is non-finite.
    pub eyelid_aperture_mm: Option<[f32; 2]>,
    /// Pupil diameter, Neon 65 B and longer payloads, G3 `eyeleft`/`eyeright.pupildiameter`. `None` per missing eye.
    pub pupil_diameter_mm: [Option<f32>; 2],
}
