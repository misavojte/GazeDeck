//! `Projection`: one projected gaze sample, and `Refusal`, why a sample was not.

use super::*;

/// Why [`ProjectionStage::project_gaze`] produced no surface point. Per sample:
/// the reasons diagnose differently (`Stale` run = registration behind gaze,
/// sustained `Lead` = gaze and video clock mappings disagree). Only `Stale` and
/// `Lead` are session-counted ([`ProjectionStage::refused_stale_count`],
/// [`ProjectionStage::refused_lead_count`]); the rest are not pose refusals.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// Ring empty: pre-registration, or every frame refused.
    NoAnchor,
    /// Nearest usable pose older than `max_pose_age_seconds`.
    Stale,
    /// Only pose in reach is the sample's future, beyond [`MAX_POSE_LEAD_SECONDS`].
    Lead,
    /// Ray parallel to or pointing away from the plane, or coordinate non-finite.
    OffPlane,
    /// Tracker marked the sample invalid (Neon not worn; G3 no `gaze2d`, blinks included).
    Invalid,
}

impl Refusal {
    /// Wire `status` of a non-projected record (`gazedeck-gaze/1`); projected is `1`.
    #[must_use]
    pub const fn wire_status(self) -> i8 {
        match self {
            Self::Invalid => 0,
            Self::Stale => -1,
            Self::NoAnchor => -2,
            Self::Lead => -3,
            Self::OffPlane => -4,
        }
    }
}

/// A successfully projected gaze sample.
///
/// `used_pose_device_ts` is the foreign key to `poses.jsonl` (accepted poses only).
/// When bracketed it is the *earlier* endpoint, not the nearer: keeps the key
/// resolvable and recorded pose age non-negative.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Projection {
    /// Index in the profile's `SurfaceSet`.
    pub surface: u8,
    pub x_mm: f64,
    pub y_mm: f64,
    /// Local metric at the gaze point, deg² per mm², `[m_xx, m_xy, m_yy]`: step
    /// `(dx, dy)` mm subtends `sqrt(m_xx·dx² + 2·m_xy·dx·dy + m_yy·dy²)` degrees.
    /// Unbounded as the plane turns edge-on. See [`SurfacePose::metric_at`].
    pub metric: [f64; 3],
    pub used_pose_device_ts: DeviceTime,
    /// Later pose's device timestamp when interpolated; `None` for a zero-order hold.
    pub interpolated_to_device_ts: Option<DeviceTime>,
    /// Rotation path length, degrees, the plane was carried across (`MotionCarry`);
    /// `None` when used as measured. Recorded so analysts can split carried from measured.
    pub carried_deg: Option<f64>,
}
