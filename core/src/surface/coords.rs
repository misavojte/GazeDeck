//! `SurfaceMm`, `SurfaceNorm`, `SurfaceSize`: the surface's two coordinate spaces and extent.

use serde::{Deserialize, Serialize};

// Point types so `x` and `y` cannot be swapped: on a non-square surface a swap lands somewhere
// plausible that no bounds check rejects (A4 is 297 x 210, so `(210, 297)` is inside the sheet).
// Like `camera::RawPx`; here, not in `camera/`, because they are the surface's spaces.

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct SurfaceMm {
    pub x: f64,
    pub y: f64,
}

/// A fraction of the extent: `(0, 0)` top-left, `(1, 1)` bottom-right. Outside `[0, 1]` =
/// off-surface, not clamped: an off-surface look is data.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct SurfaceNorm {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct SurfaceSize {
    pub width_mm: f64,
    pub height_mm: f64,
}

impl SurfaceMm {
    #[must_use]
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    /// The one crossing between the two spaces.
    #[must_use]
    pub fn normalised(self, size: SurfaceSize) -> SurfaceNorm {
        SurfaceNorm { x: self.x / size.width_mm, y: self.y / size.height_mm }
    }

    #[must_use]
    pub const fn as_pair(self) -> (f64, f64) {
        (self.x, self.y)
    }
}

impl SurfaceNorm {
    #[must_use]
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    #[must_use]
    pub fn millimetres(self, size: SurfaceSize) -> SurfaceMm {
        SurfaceMm { x: self.x * size.width_mm, y: self.y * size.height_mm }
    }

    #[must_use]
    pub const fn as_pair(self) -> (f64, f64) {
        (self.x, self.y)
    }
}

impl SurfaceSize {
    #[must_use]
    pub const fn new(width_mm: f64, height_mm: f64) -> Self {
        Self { width_mm, height_mm }
    }

    /// Both sides finite and positive. A manifest with no size, or a corrupt one, is not.
    #[must_use]
    pub fn is_known(self) -> bool {
        self.width_mm.is_finite() && self.height_mm.is_finite() && self.width_mm > 0.0 && self.height_mm > 0.0
    }

    /// `p` inside `[0, width] x [0, height]` mm, edges included, no margin (offline fixation
    /// counts). "On a surface" is the rank's choice (`projection::SurfaceRank`), which also picks a
    /// surface it misses; the rank's inside is this test. NaN or infinite is never inside; the rank
    /// puts such a point last.
    #[must_use]
    pub fn contains(self, p: SurfaceMm) -> bool {
        (0.0..=self.width_mm).contains(&p.x) && (0.0..=self.height_mm).contains(&p.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The round trip is exact; the crossing takes a size, not a square.
    #[test]
    fn millimetres_and_normalised_round_trip_through_the_size() {
        let a4 = SurfaceSize::new(297.0, 210.0);
        let p = SurfaceMm::new(148.5, 105.0);
        assert_eq!(p.normalised(a4), SurfaceNorm::new(0.5, 0.5));
        assert_eq!(SurfaceNorm::new(0.5, 0.5).millimetres(a4), p);
    }

    #[test]
    fn a_nan_point_is_never_inside_the_extent() {
        let wall = SurfaceSize::new(500.0, 300.0);
        for p in [(f64::NAN, 100.0), (100.0, f64::NAN), (f64::NAN, f64::NAN)] {
            assert!(!wall.contains(SurfaceMm::new(p.0, p.1)), "{p:?}");
        }
        assert!(wall.contains(SurfaceMm::new(0.0, 300.0)), "a corner is inside");
        assert!(wall.is_known());
        for (w, h) in [(f64::NAN, 300.0), (0.0, 300.0), (500.0, -1.0), (f64::INFINITY, 300.0)] {
            assert!(!SurfaceSize::new(w, h).is_known(), "{w} x {h}");
        }
    }

    /// On a non-square surface a swapped pair is still inside the sheet, so nothing downstream
    /// rejects it.
    #[test]
    fn a_swapped_surface_pair_would_have_been_plausible() {
        let a4 = SurfaceSize::new(297.0, 210.0);
        let swapped = SurfaceMm::new(105.0, 148.5).normalised(a4);
        assert!((0.0..=1.0).contains(&swapped.x) && (0.0..=1.0).contains(&swapped.y));
    }
}
