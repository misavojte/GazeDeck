//! `TargetScore`, `DeviceScore`: what one validation episode measured, and the NaN-as-null serde helpers.

use super::*;

/// (De)serializes an `f64` that may be `NaN`: `serde_json` writes non-finite as `null`, which every artefact with an unmatched target holds, and plain `Deserialize` rejects `null` in a non-`Option` `f64`.
pub(crate) mod nan_as_null {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
        if v.is_finite() {
            s.serialize_f64(*v)
        } else {
            s.serialize_none()
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        Ok(Option::<f64>::deserialize(d)?.unwrap_or(f64::NAN))
    }
}

/// Median over finite values; `NaN` when none. Shared by the I2MC classifier and the fixation matcher so their "median" cannot drift.
pub fn nan_median(values: &[f64]) -> f64 {
    let mut clean: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if clean.is_empty() {
        return f64::NAN;
    }
    clean.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = clean.len();
    if n.is_multiple_of(2) {
        0.5 * (clean[n / 2 - 1] + clean[n / 2])
    } else {
        clean[n / 2]
    }
}

/// Per-target accuracy / precision / data-loss summary.
///
/// `acc_x_deg` / `acc_y_deg` are **medians** of the signed per-axis angular offsets, `acc_deg` the length of that median vector (current glassesTools `compute_offsets`; not the median of per-sample distances, which holds the noise). `rms_*_deg` is RMS-S2S precision, `std_*_deg` the std of per-sample offsets (ddof = 0). All NaN for unmatched targets, including `data_loss_pct` (defined only over a matched window). `match_distance_mm` and `fixation_duration_ms` let the GUI flag suspect matches; `offset_x_mm` / `offset_y_mm` are the raw (unshifted) signed per-axis residual, for drawing target to measured (systematic vs isotropic).
///
/// `Deserialize` reads `validation/{episode_id}.json` back; every field required.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub struct TargetScore {
    pub label: String,
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub acc_x_deg: f64,
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub acc_y_deg: f64,
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub acc_deg: f64,
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub rms_x_deg: f64,
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub rms_y_deg: f64,
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub rms_deg: f64,
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub std_x_deg: f64,
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub std_y_deg: f64,
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub std_deg: f64,
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub data_loss_pct: f64,
    pub matched_fixation: bool,
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub match_distance_mm: f64,
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub fixation_duration_ms: f64,
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub offset_x_mm: f64,
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub offset_y_mm: f64,
}

/// One device's validation metrics.
///
/// Loss is over the device-time grid of the points step: `n_expected_samples` rows at `gaze_rate_hz` from first to last received row. `loss_missing_pct`, `loss_tracker_pct`, `loss_freshness_pct`, `loss_registration_pct` are exclusive (a received row: priority tracker, freshness, registration) and sum to `overall_data_loss_pct`. All null with no rows.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub struct DeviceScore {
    pub device_id: u32,
    pub device_label: String,
    pub targets: Vec<TargetScore>,
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub overall_data_loss_pct: f64,
    /// Rows absent from the device-time grid: device or link drops, refused packets, host drops (the host side is counted in the recording footer `integrity`). Edge holes before the first or after the last row are not seen.
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub loss_missing_pct: f64,
    /// Loss where the tracker was invalid: no gaze estimate, or raw gaze NaN.
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub loss_tracker_pct: f64,
    /// Loss on the lead side of the freshness gate: a pose only ahead of a valid gaze, past `max_pose_lead_seconds` (`projection::Refusal::Lead`): delivery order, not registration.
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub loss_freshness_pct: f64,
    /// Loss from registration: no pose to project against (nothing registered or within `max_pose_age`: tags undetected, PnP or acceptance refused, detection behind; `Refusal::NoAnchor`/`Stale`/`OffPlane`).
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub loss_registration_pct: f64,
    /// Lost rows over received rows (tracker, freshness, registration together): loss without transport.
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub loss_of_received_pct: f64,
    /// Received rows of the points step.
    pub n_samples: u32,
    /// Rows the device-time grid holds: max(received, round(span x `gaze_rate_hz`) + 1); received without a rate.
    pub n_expected_samples: u32,
    /// Realised gaze rate of the points step (1 / mean device-time step, holes gated out); null under two rows. Never the configured rate.
    pub gaze_rate_hz: Option<f64>,
    /// The rate I2MC's windows were sized at: `gaze_rate_hz` snapped to a known schedule, 200 without a rate.
    pub classifier_rate_hz: f64,
    pub n_fixations: u32,
    /// Fixations long enough (≥ `MatchingConfig::min_match_dur_ms`) to enter assignment. `n_fixations` far above
    /// this signals a junk-heavy episode (looks away, refixations).
    pub n_eligible_fixations: u32,
    /// With two or more targets, the assignment cutoff in force (surface mm, `max_dist_fac` × min inter-target distance). With one, display only: the gate is `single_target_dist_lim_deg` under each fixation's pose; this is its head-on equivalent at the median perpendicular distance.
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub dist_lim_mm: f64,
    /// Median perpendicular viewing distance of projected samples; `i2mc::GV_DESIGN_DISTANCE_MM` when none. For the reach check and GUI threshold ring; angular thresholds are never converted to mm at it.
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub classifier_distance_mm: f64,
    /// Farthest viewing distance at which the layout keeps neighbouring targets apart for the classifier
    /// (`surface::max_viewing_distance_mm` of the closest pair). Above it, two targets may have been scored as
    /// one look. Infinite with one target, written as `null`, reads back as NaN.
    #[serde(with = "nan_as_null")]
    #[specta(type = Option<f64>)]
    pub layout_max_distance_mm: f64,
    /// Whether `classifier_distance_mm` was measured from the pose; false when it is the design
    /// placeholder, which says nothing about reach.
    pub classifier_distance_measured: bool,
    /// Smallest visual angle between two targets, degrees, under the episode's pose (the real sample whose
    /// translation is nearest the component-wise median). Under `layout_needed_angle_deg`, two targets
    /// may have been scored as one look: the reach check, angular since a tilted surface needs it. `None`
    /// with one target or no usable pose; the distance rule then judges.
    #[serde(default)]
    pub layout_min_angle_deg: Option<f64>,
    /// The angle neighbouring targets must clear for this classifier, `max(2 × merge_dist_deg, max_disp_deg)`
    /// Set exactly when `layout_min_angle_deg` is.
    #[serde(default)]
    pub layout_needed_angle_deg: Option<f64>,
    /// The accuracy criterion this episode is judged at, degrees: the validation surface's, resolved at
    /// session start. `None` when not a positive number: accuracy is then not judged
    /// ([`super::EpisodeVerdict::conditions`]).
    #[serde(default)]
    pub accuracy_threshold_deg: Option<f64>,
    /// Median `acc_deg` over matched targets that have one; NaN (`null`) when none. Set by
    /// [`accuracy_median`] at scoring and [`DeviceScore::rederive`] on every read.
    #[serde(with = "nan_as_null", default = "nan")]
    #[specta(type = Option<f64>)]
    pub median_acc_deg: f64,
    #[serde(default)]
    pub median_n: u32,
    /// Whether the global median/mean shift was applied; false when too few eligible fixations (see `MatchingConfig`).
    pub global_shift_applied: bool,
    /// True when the capture buffer hit its size cap and the episode's tail was not scored.
    pub capture_truncated: bool,
    pub lag: Option<super::LagScore>,
    #[serde(default)]
    pub nod_boundary: super::NodBoundary,
    /// `[first, last]` device stamp, Unix s, of the gaze rows each step was scored on (points step for all but
    /// `lag`, nodding step for `lag`). `None` when the step captured no row.
    pub points_window: Option<[DeviceTime; 2]>,
    pub nod_window: Option<[DeviceTime; 2]>,
}

fn nan() -> f64 {
    f64::NAN
}

/// Median `acc_deg` over the matched targets whose accuracy is finite, and
/// how many those are; `(NaN, 0)` when none. A matched target whose every
/// sample was lost has no accuracy and is left out, not counted as zero.
#[must_use]
pub fn accuracy_median(targets: &[TargetScore]) -> (f64, u32) {
    let accs: Vec<f64> = targets
        .iter()
        .filter(|t| t.matched_fixation && t.acc_deg.is_finite())
        .map(|t| t.acc_deg)
        .collect();
    (nan_median(&accs), u32::try_from(accs.len()).unwrap_or(u32::MAX))
}

impl DeviceScore {
    /// Make a score read from disk say what this build would: the median recomputed from its targets, and a
    /// threshold that is not a positive number read as not recorded, never as a pass.
    pub fn rederive(&mut self) {
        (self.median_acc_deg, self.median_n) = accuracy_median(&self.targets);
        self.accuracy_threshold_deg = self.accuracy_threshold_deg.filter(|t| t.is_finite() && *t > 0.0);
    }
}
