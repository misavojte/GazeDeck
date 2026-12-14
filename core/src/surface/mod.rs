//! The physical plane carrying AprilTags that gaze is projected onto: extent, tag layout,
//! validation targets. A study has one or more ([`SurfaceSet`]); the detector config is the
//! camera's and lives on the profile. Read by registration, projection, validation and the manifest
//! (which snapshots it). `Surface` and `SurfaceError` live here; the rest is one file per object.

mod coords;
mod surface_set;
mod tag_layout;
mod validation_target;
mod viewing_distance;
#[cfg(test)]
mod tests;

pub use coords::{SurfaceMm, SurfaceNorm, SurfaceSize};
pub use surface_set::{label as surface_label, SurfaceSet, SurfaceSetError, MAX_SURFACES};
pub use tag_layout::{TagLayouts, MIN_TAG_LAYOUTS, TAG36H11_CODES};
pub use viewing_distance::{deg_at_design_distance, deg_to_surface_mm, GV_DESIGN_DISTANCE_MM, GV_MAX_DISP_MM, GV_MERGE_DIST_MM};
pub use validation_target::{
    default_target_density, default_validation_targets_for, default_validation_targets_for_surface,
    max_viewing_distance_mm, min_target_spacing_mm, DEFAULT_ACCURACY_THRESHOLD_DEG, MIN_TARGET_SEPARATION_MM, validation_targets_for_surface, ValidationTarget, ValidationTargetMm,
    MAX_VALIDATION_TARGETS,
};

use serde::{Deserialize, Serialize};


use tag_layout::{point_in_keepout, tag_keepout};

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct Surface {
    /// What the operator calls it ("Left monitor"). Unique within a [`SurfaceSet`]; the
    /// manifest uses it.
    #[serde(default)]
    pub name: String,
    pub width_mm: f64,
    pub height_mm: f64,
    #[specta(type = std::collections::HashMap<u32, Vec<[f32; 2]>>)]
    pub tag_layouts: TagLayouts,
    /// Empty on every surface but the validation one ([`SurfaceSet::validate`] enforces exactly
    /// one).
    #[serde(default)]
    pub validation_targets: Vec<ValidationTarget>,
    /// Validation accuracy criterion, degrees: an episode whose median accuracy over matched
    /// targets is above it is judged `accuracy_over_threshold` (`validation::EpisodeVerdict`).
    /// Judges only, never clips or gates. Resolved at session start into the recording
    /// (`DeviceRegistration`); `None` is [`DEFAULT_ACCURACY_THRESHOLD_DEG`]. Study-specific:
    /// glassesValidator's authors decline a universal number.
    #[serde(default)]
    pub validation_accuracy_threshold_deg: Option<f64>,
}

impl Default for Surface {
    fn default() -> Self {
        let width_mm = 297.0;
        let height_mm = 210.0;
        Self {
            name: "Surface 1".into(),
            width_mm,
            height_mm,
            tag_layouts: TagLayouts::new(),
            validation_targets: default_validation_targets_for(width_mm, height_mm),
            validation_accuracy_threshold_deg: None,
        }
    }
}

impl Surface {
    /// The criterion in force: the operator's, else [`DEFAULT_ACCURACY_THRESHOLD_DEG`].
    #[must_use]
    pub fn accuracy_threshold_deg(&self) -> f64 {
        self.validation_accuracy_threshold_deg.unwrap_or(DEFAULT_ACCURACY_THRESHOLD_DEG)
    }

    #[must_use] 
    pub fn normalize_point(&self, p: SurfaceMm) -> SurfaceNorm {
        p.normalised(self.size())
    }

    #[must_use]
    pub fn size(&self) -> SurfaceSize {
        SurfaceSize::new(self.width_mm, self.height_mm)
    }

    /// Default target list for the editor and `Surface::default()`, so a fresh surface is valid.
    #[must_use] 
    pub fn default_validation_targets(&self) -> Vec<ValidationTarget> {
        default_validation_targets_for_surface(
            self.width_mm,
            self.height_mm,
            &self.tag_layouts,
        )
    }

    /// Targets on a tag or in its quiet zone, `(target label, tag id)`, sorted. Reported, never
    /// rejected: `Surface::validate` gates loading, so an error would make a saved profile vanish
    /// instead of prompting the operator to move a mark.
    #[must_use]
    pub fn targets_on_tags(&self) -> Vec<(String, u32)> {
        let mut hits: Vec<(String, u32)> = Vec::new();
        for target in &self.validation_targets {
            let x_mm = target.x_norm * self.width_mm;
            let y_mm = target.y_norm * self.height_mm;
            for (id, corners) in &self.tag_layouts {
                // Actual overlap, not the generator's clearance margin: catches what destroys a
                // tag; a merely close target is left alone.
                if point_in_keepout(corners, SurfaceMm::new(x_mm, y_mm)) {
                    hits.push((target.label.clone(), *id));
                }
            }
        }
        hits.sort();
        hits
    }

    /// Tags whose quiet zone runs off the surface edge, `(tag id, shortfall in mm)`, sorted. A
    /// tag36h11 needs a white border of one module (`side / 8`); closer to the edge it has that
    /// only if what lies beyond is light, which a profile does not say. Reported, not rejected, as
    /// [`Self::targets_on_tags`]. Silent failure: the tag never decodes and the operator sees gaze
    /// refused for a stale pose. Measured (6 generated tags, 27 mm at 1.8 mm margin vs 3.375 mm
    /// quiet zone, page inside a dark border), 268 frames: mid-edge tags (short on one side)
    /// decoded on 36 % and 90 %, corner tags (short on two) on none; not resolution (at
    /// `quad_decimate` 1.0 the mid pair reaches 90 % and corners 1.8 % of 1072); 28 % of frames
    /// produced a pose, all from one collinear pair.
    #[must_use]
    pub fn tags_without_quiet_zone(&self) -> Vec<(u32, f64)> {
        let mut hits: Vec<(u32, f64)> = Vec::new();
        for (id, corners) in &self.tag_layouts {
            let Some((x0, y0, x1, y1)) = tag_keepout(corners) else { continue };
            // Keep-out = the tag grown by one module per side: how far it pokes out is the per-edge
            // shortfall; report the worst.
            let short = (-x0).max(-y0).max(x1 - self.width_mm).max(y1 - self.height_mm);
            // A margin of exactly side / 8 leaves a float residue on the far edges.
            if short > 1e-6 {
                hits.push((*id, short));
            }
        }
        hits.sort_by_key(|h| h.0);
        hits
    }

    /// Normalized targets in surface mm, for the manifest snapshot.
    #[must_use] 
    pub fn validation_targets_mm(&self) -> Vec<ValidationTargetMm> {
        self.validation_targets
            .iter()
            .map(|t| ValidationTargetMm {
                x_mm: t.x_norm * self.width_mm,
                y_mm: t.y_norm * self.height_mm,
                label: t.label.clone(),
            })
            .collect()
    }

    /// The two closest targets and their distance in mm; `None` with fewer than two.
    #[must_use]
    pub fn closest_target_pair(&self) -> Option<(String, String, f64)> {
        let mm = self.validation_targets_mm();
        let mut best: Option<(String, String, f64)> = None;
        for i in 0..mm.len() {
            for j in (i + 1)..mm.len() {
                let d = (mm[i].x_mm - mm[j].x_mm).hypot(mm[i].y_mm - mm[j].y_mm);
                if best.as_ref().is_none_or(|b| d < b.2) {
                    best = Some((mm[i].label.clone(), mm[j].label.clone(), d));
                }
            }
        }
        best
    }

    /// Farthest eye-to-surface distance at which the layout still validates: beyond it the closest
    /// pair subtends less than the classifier's merge and bridge angles
    /// ([`max_viewing_distance_mm`]). Infinite with fewer than two targets.
    #[must_use]
    pub fn max_viewing_distance_mm(&self) -> f64 {
        self.closest_target_pair().map_or(f64::INFINITY, |(_, _, d)| max_viewing_distance_mm(d))
    }

    pub fn validate(&self) -> Result<(), SurfaceError> {
        self.validate_with(true)
    }

    /// The first of [`Self::problems`]; with `targets` false (validation off) targets and the
    /// accuracy threshold are not checked: kept ones may be invalid.
    pub fn validate_with(&self, targets: bool) -> Result<(), SurfaceError> {
        self.problems(targets).into_iter().next().map_or(Ok(()), Err)
    }

    /// Width and height finite and positive: every mm rule and advisory reads them.
    #[must_use]
    pub fn has_valid_size(&self) -> bool {
        self.width_mm.is_finite() && self.width_mm > 0.0 && self.height_mm.is_finite() && self.height_mm > 0.0
    }

    /// Every rule the surface breaks, in rule order. A bad size hides the rules computed from it:
    /// at width 0 every target pair reads as one spot.
    #[must_use]
    pub fn problems(&self, targets: bool) -> Vec<SurfaceError> {
        let mut out = Vec::new();
        if !(self.width_mm.is_finite() && self.width_mm > 0.0) {
            out.push(SurfaceError::InvalidWidth);
        }
        if !(self.height_mm.is_finite() && self.height_mm > 0.0) {
            out.push(SurfaceError::InvalidHeight);
        }
        if targets {
            self.target_problems(&mut out);
        }
        // Each layout must be four finite corners: planar PnP pairs four points per tag, and the
        // video worker silently skips a non-four layout, which can drop the pose below
        // MIN_POSE_TAGS and read as tag visibility, not a bad profile. A non-finite corner fails
        // the whole solve. Names the tag.
        let mut layouts: Vec<_> = self.tag_layouts.iter().collect();
        layouts.sort_unstable_by_key(|(id, _)| **id);
        for (&tag_id, corners) in layouts {
            if corners.len() != 4 {
                out.push(SurfaceError::InvalidTagLayoutCorners { tag_id, count: corners.len() });
            } else if corners.iter().any(|c| !c.x.is_finite() || !c.y.is_finite()) {
                out.push(SurfaceError::TagLayoutNotFinite { tag_id });
            }
        }
        // Two targets on one spot leave the matcher no acceptance radius (`dist_lim_mm` is half the
        // closest pair). Tight spacing is no error: it depends on viewing distance
        // ([`Surface::max_viewing_distance_mm`]).
        if let Some((a, b, _)) = self
            .closest_target_pair()
            .filter(|&(_, _, d)| targets && self.has_valid_size() && d < MIN_TARGET_SEPARATION_MM)
        {
            out.push(SurfaceError::TargetsCoincide { a, b });
        }
        // Fewer than MIN_TAG_LAYOUTS and no frame can resolve a pose. Last, so specific rejections
        // name themselves first.
        if self.tag_layouts.len() < MIN_TAG_LAYOUTS {
            out.push(SurfaceError::TooFewTagLayouts { count: self.tag_layouts.len(), min: MIN_TAG_LAYOUTS });
        }
        out
    }

    fn target_problems(&self, out: &mut Vec<SurfaceError>) {
        // No targets is allowed: only the validation surface has them (`SurfaceSet::validate`
        // checks "exactly one").
        if self.validation_targets.len() > MAX_VALIDATION_TARGETS {
            out.push(SurfaceError::TooManyValidationTargets {
                count: self.validation_targets.len(),
                max: MAX_VALIDATION_TARGETS,
            });
        }
        let mut seen = std::collections::HashSet::new();
        for t in &self.validation_targets {
            if !t.x_norm.is_finite() || !(0.0..=1.0).contains(&t.x_norm) {
                out.push(SurfaceError::InvalidTargetX { label: t.label.clone(), value: t.x_norm });
            }
            if !t.y_norm.is_finite() || !(0.0..=1.0).contains(&t.y_norm) {
                out.push(SurfaceError::InvalidTargetY { label: t.label.clone(), value: t.y_norm });
            }
            if t.label.is_empty() {
                out.push(SurfaceError::EmptyTargetLabel);
            } else if !seen.insert(t.label.clone()) {
                out.push(SurfaceError::DuplicateTargetLabel { label: t.label.clone() });
            }
        }
        if let Some(thr) = self.validation_accuracy_threshold_deg {
            if !thr.is_finite() || thr <= 0.0 {
                out.push(SurfaceError::InvalidAccuracyThreshold { value: thr });
            }
        }
    }
}

/// Why a [`Surface`] failed [`Surface::validate`]; shown verbatim in the profile editor after the
/// surface's name ([`SurfaceSetError::Surface`]), so each reads as the rest of a sentence.
#[derive(Debug, thiserror::Error)]
pub enum SurfaceError {
    #[error("width must be more than 0 mm.")]
    InvalidWidth,
    #[error("height must be more than 0 mm.")]
    InvalidHeight,
    #[error("too many targets ({count}). Maximum is {max}.")]
    TooManyValidationTargets { count: usize, max: usize },
    #[error("target {label} is outside the surface, left to right ({value}).")]
    InvalidTargetX { label: String, value: f64 },
    #[error("target {label} is outside the surface, top to bottom ({value}).")]
    InvalidTargetY { label: String, value: f64 },
    #[error("a validation target has no label.")]
    EmptyTargetLabel,
    #[error("two validation targets are both labelled {label}.")]
    DuplicateTargetLabel { label: String },
    #[error("the accuracy threshold must be more than 0 degrees, not {value}.")]
    InvalidAccuracyThreshold { value: f64 },
    #[error("targets {a} and {b} are on the same spot. Move one of them.")]
    TargetsCoincide { a: String, b: String },
    #[error("tag {tag_id} has {count} corners; a tag needs exactly 4.")]
    InvalidTagLayoutCorners { tag_id: u32, count: usize },
    #[error("tag {tag_id} has a corner that is not a number.")]
    TagLayoutNotFinite { tag_id: u32 },
    #[error("at least {min} tags are needed, it has {count}: fewer can never find the surface.")]
    TooFewTagLayouts { count: usize, min: usize },
}

impl From<SurfaceError> for String {
    fn from(e: SurfaceError) -> Self {
        e.to_string()
    }
}
