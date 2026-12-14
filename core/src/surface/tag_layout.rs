//! `TagLayouts` (tag id to corners `[TL, TR, BR, BL]` in surface mm) and the keep-out geometry
//! around a printed tag.

use std::collections::HashMap;

use nalgebra::Point2;

use super::SurfaceMm;

/// `vision::apriltag` reverses the detector's order into `[TL, TR, BR, BL]`. A `HashMap` alias so
/// profile JSON is untouched.
pub type TagLayouts = HashMap<u32, Vec<Point2<f32>>>;

/// Floor on declared tags: `projection::MIN_POSE_TAGS`, the tags a frame must resolve at once to
/// bootstrap a pose; below it the 1-tag planar lock only continues a pose it could never start.
/// `projection` sits above `surface` (`core/tests/layering.rs`), so test
/// `the_surface_tag_floor_is_the_projection_gate` pins the two equal.
pub const MIN_TAG_LAYOUTS: usize = 2;

/// 587 Tag36h11 codes, ids 0 to 586; an id at or above this names a marker the detector can never
/// report.
pub const TAG36H11_CODES: u32 = 587;

/// Axis-aligned bounds of a tag's corners grown by a one-module quiet zone (8 modules across; the
/// vendor asks for a white border that wide): ink in the zone degrades decode like ink on the tag.
pub(crate) fn tag_keepout(corners: &[Point2<f32>]) -> Option<(f64, f64, f64, f64)> {
    let (mut x0, mut y0) = (f64::INFINITY, f64::INFINITY);
    let (mut x1, mut y1) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for c in corners {
        let (x, y) = (f64::from(c.x), f64::from(c.y));
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let quiet = (x1 - x0).max(y1 - y0) / 8.0;
    Some((x0 - quiet, y0 - quiet, x1 + quiet, y1 + quiet))
}

pub(crate) fn point_in_keepout(corners: &[Point2<f32>], p: SurfaceMm) -> bool {
    tag_keepout(corners)
        .is_some_and(|(x0, y0, x1, y1)| p.x >= x0 && p.x <= x1 && p.y >= y0 && p.y <= y1)
}

/// Zero inside one; `f64::INFINITY` with no tags.
pub(crate) fn distance_to_tags(
    p: SurfaceMm,
    tag_layouts: &TagLayouts,
) -> f64 {
    tag_layouts
        .values()
        .filter_map(|corners| tag_keepout(corners))
        .map(|(x0, y0, x1, y1)| {
            let dx = (x0 - p.x).max(p.x - x1).max(0.0);
            let dy = (y0 - p.y).max(p.y - y1).max(0.0);
            dx.hypot(dy)
        })
        .fold(f64::INFINITY, f64::min)
}
