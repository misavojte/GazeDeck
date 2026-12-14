//! `EpisodeVerdict`: whether a scored validation episode can be used; the one rule every client and the artefact share.

use super::*;

/// Shortest points step, seconds per target, whose matches can have come from the task.
/// The GUI ticks a point after a 1 s dwell (`POINT_DWELL_MS`), so under half of that per
/// target cannot have been looked through point by point: its matches are chance.
pub const MIN_POINTS_S_PER_TARGET: f64 = 0.5;

/// One condition a scored episode can fail, with the verdict it gives when worst. Declared worst first: [`EpisodeVerdict::conditions`] lists in this order, [`EpisodeVerdict::of`] takes the first, and `Ord` is that order (worst least; a summary ranks by it, never by its own table). Decided from the `DeviceScore` alone, so an artefact read back gets the operator's live judgement. `AllMatched` is the absence of every condition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum EpisodeVerdict {
    /// No target matched a fixation (or none existed): unusable. Other conditions are left out.
    NoneMatched,
    /// The capture hit its cap before the nodding step was marked, so the points step is the
    /// whole captured prefix: its matches are chance. A cap inside the nodding step only
    /// shortens the lag's rows.
    PointsStepTruncated,
    /// The points step lasted under [`MIN_POINTS_S_PER_TARGET`] per target, or captured no
    /// row: unreliable.
    PointsStepShort,
    /// Neighbouring targets may have been scored as one look: from the episode's pose the closest pair is under the angle the classifier needs (`DeviceScore::layout_min_angle_deg`), or, on a score without it, the measured distance is beyond the layout's head-on reach (`DeviceScore::layout_max_distance_mm`).
    BeyondLayoutReach,
    /// Some targets matched no fixation: they have no metrics.
    SomeUnmatched,
    /// The median accuracy over matched targets is above the study's threshold
    /// (`DeviceScore::accuracy_threshold_deg`), or none has an accuracy. A valid measurement
    /// of poor accuracy.
    AccuracyOverThreshold,
    /// No condition: every target matched, on a usable points step, within reach and threshold.
    AllMatched,
}

impl EpisodeVerdict {
    /// The worst condition `score` fails, else [`EpisodeVerdict::AllMatched`]. Stored in fixation and export reports: a change that moves a verdict bumps `FIXATIONS_REVISION` (its golden fails) and `EXPORT_REVISION` (no golden guards it).
    #[must_use]
    pub fn of(score: &DeviceScore) -> Self {
        Self::conditions(score).first().copied().unwrap_or(Self::AllMatched)
    }

    /// Every condition `score` fails, worst first. `NoneMatched` hides all others; an untrusted
    /// condition hides the per-target ones (`SomeUnmatched`, `AccuracyOverThreshold`): their
    /// matches are chance, so their remedies would mislead. Accuracy is judged only at a
    /// recorded threshold.
    #[must_use]
    pub fn conditions(score: &DeviceScore) -> Vec<Self> {
        let total = score.targets.len();
        let matched = score.targets.iter().filter(|t| t.matched_fixation).count();
        if matched == 0 {
            return vec![Self::NoneMatched];
        }
        let mut out = Vec::new();
        if score.capture_truncated && score.nod_window.is_none() {
            out.push(Self::PointsStepTruncated);
        }
        #[allow(clippy::cast_precision_loss)]
        let min_s = MIN_POINTS_S_PER_TARGET * total as f64;
        if points_s(score) < min_s {
            out.push(Self::PointsStepShort);
        }
        if beyond_reach(score) {
            out.push(Self::BeyondLayoutReach);
        }
        if !out.is_empty() {
            return out;
        }
        if matched < total {
            out.push(Self::SomeUnmatched);
        }
        if let Some(threshold) = score.accuracy_threshold_deg {
            let (median, _) = accuracy_median(&score.targets);
            // No matched target with an accuracy is no pass.
            if median.is_nan() || median > threshold {
                out.push(Self::AccuracyOverThreshold);
            }
        }
        out
    }

    /// What the operator is told about each of [`EpisodeVerdict::conditions`], same order: the one place conditions pair with sentences.
    #[must_use]
    pub fn notes(score: &DeviceScore) -> Vec<String> {
        Self::conditions(score).iter().filter_map(|c| c.note(score)).collect()
    }

    /// Whether this verdict's matches are per-target evidence: `false` when they are chance
    /// (`PointsStepTruncated`, `PointsStepShort`) or may be merged looks (`BeyondLayoutReach`),
    /// so no target's metrics can be trusted. `NoneMatched` has no match to distrust. The one
    /// trust rule; the GUI reads it from the answer, never from a copy. Equals trust over every
    /// condition only by declaration order (`episode_verdict_untrusted_declared_before_trusted`).
    #[must_use]
    pub fn matches_trusted(self) -> bool {
        match self {
            Self::PointsStepTruncated | Self::PointsStepShort | Self::BeyondLayoutReach => false,
            Self::NoneMatched | Self::SomeUnmatched | Self::AccuracyOverThreshold | Self::AllMatched => true,
        }
    }

    /// Whether `score` is a validation at all: every condition it fails keeps its matches
    /// trusted ([`EpisodeVerdict::matches_trusted`]) and at least one matched target has a
    /// finite accuracy. A poor but measured accuracy is usable; how it reads is the verdict's
    /// job. Judged over every condition, so it does not rest on their declaration order.
    #[must_use]
    pub fn usable(score: &DeviceScore) -> bool {
        Self::conditions(score).iter().all(|c| c.matches_trusted()) && accuracy_median(&score.targets).1 > 0
    }

    /// What the operator is told about this condition on `score`; `None` for `AllMatched`.
    #[must_use]
    pub fn note(self, score: &DeviceScore) -> Option<String> {
        let total = score.targets.len();
        let matched = score.targets.iter().filter(|t| t.matched_fixation).count();
        match self {
            Self::AllMatched => None,
            Self::NoneMatched => Some(
                "No target matched a fixation, so the episode is unusable. Run another one.".into(),
            ),
            Self::PointsStepTruncated => Some(
                "The episode ran past the in-memory capture cap (about 10 min) before the nodding step, so the \
                 points were scored on everything captured and the matches are unreliable. Run another, shorter one."
                    .into(),
            ),
            Self::PointsStepShort => Some(format!(
                "The points step lasted {:.1} s for {total} targets (under {MIN_POINTS_S_PER_TARGET} s each), \
                 so the results are unreliable. Consider running another one.",
                points_s(score)
            )),
            Self::BeyondLayoutReach => Some(match (score.layout_min_angle_deg, score.layout_needed_angle_deg) {
                (Some(min), Some(needed)) => format!(
                    "From where the participant sat, the two closest targets were {min:.1} deg apart, under the \
                     {needed:.1} deg the classifier needs, so neighbouring targets may have merged into one fixation. \
                     Move closer, face the surface more squarely, or use fewer targets."
                ),
                _ => format!(
                    "The participant sat about {:.0} cm from the surface, but this target layout only holds up to \
                     about {:.0} cm, so neighbouring targets may have merged into one fixation. Move closer or use \
                     fewer targets.",
                    score.classifier_distance_mm / 10.0,
                    score.layout_max_distance_mm / 10.0
                ),
            }),
            Self::SomeUnmatched => Some(format!(
                "Only {matched}/{total} targets matched. Check the unmatched targets before continuing."
            )),
            Self::AccuracyOverThreshold => {
                let threshold = score.accuracy_threshold_deg.unwrap_or(f64::NAN);
                let (median, n) = accuracy_median(&score.targets);
                Some(if median.is_finite() {
                    format!(
                        "Median accuracy {median:.2} deg over {n} targets is above the study's {threshold:.2} deg. \
                         Consider recalibrating and running another one."
                    )
                } else {
                    format!(
                        "No matched target has an accuracy, so the study's {threshold:.2} deg cannot be met. Run another one."
                    )
                })
            }
        }
    }
}

/// The points step's length, s; 0 when it captured no row.
fn points_s(score: &DeviceScore) -> f64 {
    score.points_window.map_or(0.0, |[a, b]| (b - a).max(0.0))
}

/// Whether neighbouring targets may have merged: the smallest target-pair angle under the
/// episode's pose against the angle the classifier needs (a tilted surface brings targets
/// together along depth); a score without them (one target, no pose) by the measured distance against the layout's head-on reach.
fn beyond_reach(score: &DeviceScore) -> bool {
    match (score.layout_min_angle_deg, score.layout_needed_angle_deg) {
        (Some(min), Some(needed)) if min.is_finite() && needed.is_finite() => min < needed,
        _ => {
            score.classifier_distance_measured
                && score.layout_max_distance_mm.is_finite()
                && score.classifier_distance_mm > score.layout_max_distance_mm
        }
    }
}

#[cfg(test)]
#[path = "episode_verdict_tests.rs"]
mod tests;
