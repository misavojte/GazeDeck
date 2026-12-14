//! `ValidationEngine` / `ValidationConfig`: scores a captured episode (I2MC, Hungarian assignment, per-sample angular metrics).

use super::*;
use super::gaze_rate::GazeRate;

/// Knobs for `compute_episode_metrics`; defaults match glassesTools, the GUI exposes none. Serialized into the artefact so metrics are self-describing. `#[serde(default)]`: older artefacts read new fields as defaults.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ValidationConfig {
    pub i2mc: i2mc::I2mcConfig,
    pub matching: matching::MatchingConfig,
}

/// Facade over the validation stages (nod split, `capture_to_samples`, I2MC, Hungarian matching, nodding-step lag) owning their configuration. One episode in, one [`DeviceScore`] out.
#[must_use]
pub struct ValidationEngine {
    pub(super) config: ValidationConfig,
}

impl ValidationEngine {
    // No #[must_use]: the type is already marked (clippy::double_must_use).
    pub fn new(config: ValidationConfig) -> Self {
        Self { config }
    }

    #[must_use]
    pub fn score_episode(&self, device_id: u32, episode: CapturedEpisode) -> DeviceScore {
        compute_episode_metrics(device_id, episode, &self.config)
    }

    #[must_use]
    pub fn config(&self) -> &ValidationConfig {
        &self.config
    }
}

pub fn compute_episode_metrics(
    device_id: u32,
    episode: CapturedEpisode,
    config: &ValidationConfig,
) -> DeviceScore {
    let CapturedEpisode {
        device_label,
        targets_mm,
        gazes,
        poses,
        truncated,
        accuracy_threshold_deg,
        camera_matrix,
        surface_mm,
        nod_start,
    } = episode;

    // Points step for the targets, nodding step for the lag. Every pose goes to both: a
    // sample near the boundary may be anchored across it.
    let (points, nod, nod_boundary, lag) = split_at_nod(gazes, nod_start, &poses, camera_matrix, surface_mm, &targets_mm);
    let (points_window, nod_window) = (device_span(&points), device_span(&nod));
    let (samples, loss) = capture_to_samples(points, poses);
    let n_samples = u32::try_from(samples.len()).unwrap_or(u32::MAX);
    // One rate for the episode: loss, the classifier's grid and per-target loss all read it.
    let rate = GazeRate::of_samples(&samples);
    let n_expected = rate.expected_over(samples.iter().map(|s| s.device_ts.secs()));
    let n_valid = samples.iter().filter(|s| !s.lost).count();
    // Shares of the device-time grid; undefined (null) with no rows.
    #[allow(clippy::cast_precision_loss)]
    let pct = |count: usize| -> f64 {
        if n_expected == 0 {
            f64::NAN
        } else {
            100.0 * count as f64 / n_expected as f64
        }
    };
    let overall_data_loss_pct = pct(n_expected - n_valid);
    let loss_missing_pct = pct(n_expected - samples.len());
    let loss_of_received_pct = if samples.is_empty() { f64::NAN } else { sample_loss_pct(&samples) };
    let share = |count: u64| pct(usize::try_from(count).unwrap_or(usize::MAX));

    // The stated viewing distance: the reach check and the GUI's threshold ring use it; the
    // classifier compares angles per sample.
    let measured_distance_mm = i2mc::measured_distance_mm(&samples);
    let classifier_distance_mm = measured_distance_mm.unwrap_or(i2mc::GV_DESIGN_DISTANCE_MM);
    let fixations = i2mc::classify(&samples, &config.i2mc, &rate);
    let n_fixations = u32::try_from(fixations.len()).unwrap_or(u32::MAX);

    let layout_max_distance_mm = layout_max_distance_mm(&targets_mm);
    let layout_min_angle_deg = layout_min_angle_deg(&samples, &targets_mm);
    let outcome = matching::score(&samples, &fixations, &targets_mm, &config.matching, &rate);
    let (median_acc_deg, median_n) = super::score::accuracy_median(&outcome.targets);

    DeviceScore {
        device_id,
        device_label,
        targets: outcome.targets,
        overall_data_loss_pct,
        loss_missing_pct,
        loss_tracker_pct: share(loss.tracker),
        loss_freshness_pct: share(loss.freshness),
        loss_registration_pct: share(loss.registration),
        loss_of_received_pct,
        n_samples,
        n_expected_samples: u32::try_from(n_expected).unwrap_or(u32::MAX),
        gaze_rate_hz: rate.hz,
        classifier_rate_hz: rate.classifier_hz,
        n_fixations,
        n_eligible_fixations: u32::try_from(outcome.n_eligible_fixations).unwrap_or(u32::MAX),
        dist_lim_mm: outcome.dist_lim_mm,
        classifier_distance_mm,
        layout_max_distance_mm,
        classifier_distance_measured: measured_distance_mm.is_some(),
        layout_min_angle_deg,
        layout_needed_angle_deg: layout_min_angle_deg.map(|_| layout_needed_angle_deg(&config.i2mc)),
        accuracy_threshold_deg: Some(accuracy_threshold_deg),
        median_acc_deg,
        median_n,
        global_shift_applied: outcome.global_shift_applied,
        capture_truncated: truncated,
        lag: Some(lag),
        nod_boundary,
        points_window,
        nod_window,
    }
}

/// The nodding step's lag from its rows so far: same held point and scorer as
/// [`compute_episode_metrics`], so a step scored live and the episode at Complete agree.
#[must_use]
pub fn score_nod(
    nod_gazes: &[GazeRow],
    poses: &[PoseRow],
    camera_matrix: Option<[f64; 9]>,
    surface_mm: Option<(f64, f64)>,
    targets_mm: &[crate::surface::ValidationTargetMm],
) -> LagScore {
    let held = surface_mm.and_then(|s| held_target(targets_mm, s)).map(|t| (t.x_mm, t.y_mm));
    super::score_lag(nod_gazes, poses, camera_matrix, surface_mm, held)
}

/// The target held while nodding: nearest the surface middle in normalised units. Clients name it from the app's episode progress.
#[must_use]
pub fn held_target(targets: &[crate::surface::ValidationTargetMm], surface_mm: (f64, f64)) -> Option<&crate::surface::ValidationTargetMm> {
    let off = |t: &crate::surface::ValidationTargetMm| (t.x_mm / surface_mm.0 - 0.5).hypot(t.y_mm / surface_mm.1 - 0.5);
    targets.iter().min_by(|a, b| off(a).total_cmp(&off(b)))
}

/// [`crate::surface::max_viewing_distance_mm`] of the closest target pair;
/// infinite with fewer than two targets.
fn layout_max_distance_mm(targets: &[crate::surface::ValidationTargetMm]) -> f64 {
    min_inter_target_distance_mm(targets).map_or(f64::INFINITY, crate::surface::max_viewing_distance_mm)
}

/// The visual angle two neighbouring targets must clear, degrees: farther apart than two
/// merge radii and the interpolation gate, or two looks can become one
/// ([`crate::surface::min_target_spacing_mm`] as an angle).
pub(super) fn layout_needed_angle_deg(c: &i2mc::I2mcConfig) -> f64 {
    (2.0 * c.merge_dist_deg).max(c.max_disp_deg)
}

/// The smallest visual angle between two targets, degrees, from the episode's pose: the
/// real sample whose translation is nearest the component-wise median. On a tilted surface
/// the closest pair in mm need not be closest in angle, so every pair is measured (at most
/// 496). `None` with fewer than two targets or no usable pose.
pub(super) fn layout_min_angle_deg(samples: &[GazeSampleMm], targets: &[crate::surface::ValidationTargetMm]) -> Option<f64> {
    if targets.len() < 2 {
        return None;
    }
    let real: Vec<&GazeSampleMm> = samples.iter().filter(|s| !s.lost).collect();
    let median_t: Vec<f64> = (0..3).map(|k| nan_median(&real.iter().map(|s| s.t_obj_to_cam[k]).collect::<Vec<_>>())).collect();
    let off = |s: &GazeSampleMm| (0..3).map(|k| (s.t_obj_to_cam[k] - median_t[k]).powi(2)).sum::<f64>();
    let pose = real.into_iter().filter(|s| off(s).is_finite()).min_by(|a, b| off(a).total_cmp(&off(b)))?;
    let mut min = f64::INFINITY;
    for (i, a) in targets.iter().enumerate() {
        for b in &targets[i + 1..] {
            let d = pose.angle_deg((a.x_mm, a.y_mm), (b.x_mm, b.y_mm));
            if d.is_finite() {
                min = min.min(d);
            }
        }
    }
    min.is_finite().then_some(min)
}
