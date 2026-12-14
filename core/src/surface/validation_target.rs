//! `ValidationTarget` / `ValidationTargetMm`, the spacing floor the live classifier imposes on
//! them, and the default pattern pulled in off the tags.

use serde::{Deserialize, Serialize};

use super::tag_layout::{distance_to_tags, TagLayouts};
use super::viewing_distance::{deg_at_design_distance, deg_to_surface_mm, GV_DESIGN_DISTANCE_MM, GV_MAX_DISP_MM, GV_MERGE_DIST_MM};
use super::SurfaceMm;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, specta::Type)]
pub struct ValidationTarget {
    pub x_norm: f64,
    pub y_norm: f64,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ValidationTargetMm {
    pub x_mm: f64,
    pub y_mm: f64,
    pub label: String,
}

/// Above it the I2MC matcher's nearest-target search is ambiguous (targets crowd within fixation
/// dispersion).
pub const MAX_VALIDATION_TARGETS: usize = 32;

/// Minimum pairwise spacing at `distance_mm`: the live classifier merges fixations closer than
/// `merge_dist_deg` and bridges gaps closer than `max_disp_deg`, so targets sit further apart than
/// both.
#[must_use]
pub fn min_target_spacing_mm(distance_mm: f64) -> f64 {
    // The classifier's default `merge_dist_deg` and `max_disp_deg` (`validation::i2mc::I2mcConfig`).
    (2.0 * deg_to_surface_mm(deg_at_design_distance(GV_MERGE_DIST_MM), distance_mm))
        .max(deg_to_surface_mm(deg_at_design_distance(GV_MAX_DISP_MM), distance_mm))
}

/// Farthest distance at which two targets `spacing_mm` apart stay two looks: inverse of
/// [`min_target_spacing_mm`] (linear). Shown in the editor, compared with the measured distance in
/// the report.
#[must_use]
pub fn max_viewing_distance_mm(spacing_mm: f64) -> f64 {
    spacing_mm / min_target_spacing_mm(1.0)
}

/// Closer, two targets are one spot (matcher radius is half the closest pair). The only spacing
/// `Surface::validate` rejects.
pub const MIN_TARGET_SEPARATION_MM: f64 = 1.0;

/// Clear surface a target needs around it, share of the shorter side. Not overlapping a tag is not
/// enough: a point escapes a corner marker's keep-out once it clears one axis, so the search parks
/// the target against the marker's edge with no room for a mark.
pub(crate) const TARGET_TAG_CLEARANCE_FRAC: f64 = 0.03;

/// The densest of 9, 5, 1 whose pattern (opened to `MAX_TARGET_SPREAD`) keeps every pair beyond
/// [`min_target_spacing_mm`] at glassesValidator's design distance ([`GV_DESIGN_DISTANCE_MM`], 60
/// cm); `1` always qualifies. The real distance is measured by the pose.
#[must_use]
pub fn default_target_density(width_mm: f64, height_mm: f64) -> u8 {
    let floor = min_target_spacing_mm(GV_DESIGN_DISTANCE_MM);
    for density in [9u8, 5] {
        let points = target_pattern(density, MAX_TARGET_SPREAD);
        if pattern_min_spacing_mm(&points, width_mm, height_mm) >= floor {
            return density;
        }
    }
    1
}

/// Points for a density and spread about the centre; `spread` 0.5 gives 0.25 / 0.5 / 0.75.
/// Unrecognised density falls back to the 9-grid.
fn target_pattern(density: u8, spread: f64) -> Vec<(f64, f64)> {
    let lo = 0.5 - spread / 2.0;
    let mid = 0.5;
    let hi = 0.5 + spread / 2.0;
    match density {
        1 => vec![(mid, mid)],
        5 => vec![(mid, mid), (lo, lo), (hi, lo), (lo, hi), (hi, hi)],
        _ => vec![
            (lo, lo), (mid, lo), (hi, lo),
            (lo, mid), (mid, mid), (hi, mid),
            (lo, hi), (mid, hi), (hi, hi),
        ],
    }
}

fn pattern_min_spacing_mm(points: &[(f64, f64)], width_mm: f64, height_mm: f64) -> f64 {
    let mut min = f64::INFINITY;
    for i in 0..points.len() {
        for j in (i + 1)..points.len() {
            let dx = (points[i].0 - points[j].0) * width_mm;
            let dy = (points[i].1 - points[j].1) * height_mm;
            min = min.min(dx.hypot(dy));
        }
    }
    min
}

/// Default pattern from the surface's mm bounding box, density from [`default_target_density`];
/// researchers override in the editor. Prefer [`default_validation_targets_for_surface`] when the
/// layout is known: marking a target on a marker destroys that tag's decode for the session.
#[must_use]
pub fn default_validation_targets_for(
    width_mm: f64,
    height_mm: f64,
) -> Vec<ValidationTarget> {
    default_validation_targets_for_surface(width_mm, height_mm, &TagLayouts::new())
}

/// As [`default_validation_targets_for`], pulled in off the tags: the pattern keeps shape and
/// centre symmetry, opens to `MAX_TARGET_SPREAD` and closes by the least that clears every tag and
/// quiet zone (small markers buy edge coverage). The search stops where the closest pair would
/// breach [`min_target_spacing_mm`] at the design distance. If nothing clears the tags the widest
/// pattern is returned and the editor flags the clash
/// ([`Surface::targets_on_tags`](crate::surface::Surface::targets_on_tags)).
#[must_use]
pub fn default_validation_targets_for_surface(
    width_mm: f64,
    height_mm: f64,
    tag_layouts: &TagLayouts,
) -> Vec<ValidationTarget> {
    validation_targets_for_surface(width_mm, height_mm, tag_layouts, None)
}

/// As [`default_validation_targets_for_surface`] with the operator's density (`None` from the
/// surface size, `Some(1 | 5 | 9)` forced). Every editor preset comes through here: the pattern is
/// defined once (a frontend copy would let presets ignore the tags).
#[must_use]
pub fn validation_targets_for_surface(
    width_mm: f64,
    height_mm: f64,
    tag_layouts: &TagLayouts,
    density: Option<u8>,
) -> Vec<ValidationTarget> {
    let usable = width_mm.is_finite() && width_mm > 0.0 && height_mm.is_finite() && height_mm > 0.0;
    // No usable bbox: one centre target keeps the "at least one" invariant.
    let density = density.unwrap_or_else(|| {
        if usable { default_target_density(width_mm, height_mm) } else { 1 }
    });
    let base = label_targets(target_pattern(density, MAX_TARGET_SPREAD));
    if !usable || tag_layouts.is_empty() {
        return base;
    }

    // Widest first, so markers close the pattern only as far as they must.
    let clearance = width_mm.min(height_mm) * TARGET_TAG_CLEARANCE_FRAC;
    let min_spacing = min_target_spacing_mm(GV_DESIGN_DISTANCE_MM);
    let mut spread = MAX_TARGET_SPREAD;
    while spread > 0.0 {
        let points = target_pattern(density, spread);
        let clear = points
            .iter()
            .all(|(x, y)| distance_to_tags(SurfaceMm::new(x * width_mm, y * height_mm), tag_layouts) >= clearance);
        if clear {
            return label_targets(points);
        }
        if points.len() > 1
            && pattern_min_spacing_mm(&points, width_mm, height_mm) <= min_spacing
        {
            break;
        }
        spread -= TARGET_SPREAD_STEP;
    }
    base
}

/// Widest the pattern may open: `0.8` puts the outer ring at 0.1 and 0.9 (validation accuracy is
/// worst at the edges; closes only as far as the tags force).
pub(crate) const MAX_TARGET_SPREAD: f64 = 0.8;
const TARGET_SPREAD_STEP: f64 = 0.02;

fn label_targets(points: Vec<(f64, f64)>) -> Vec<ValidationTarget> {
    points
        .into_iter()
        .enumerate()
        .map(|(i, (x_norm, y_norm))| ValidationTarget {
            x_norm,
            y_norm,
            label: format!("T{}", i + 1),
        })
        .collect()
}

/// Accuracy criterion when the surface sets none, degrees. The one definition: clients read it from
/// the score (`DeviceScore::accuracy_threshold_deg`).
pub const DEFAULT_ACCURACY_THRESHOLD_DEG: f64 = 1.5;
