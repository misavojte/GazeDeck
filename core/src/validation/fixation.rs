//! `Fixation`: one classified fixation on the surface.

use super::GazeSampleMm;

/// A single fixation discovered by I2MC. Positions are the **median** over non-lost
/// samples (gV parity: the reference reports median positions and matches against them).
/// `duration_ms` includes the reference's one-sample end-time extension.
#[derive(Clone, Debug)]
pub struct Fixation {
    pub start_idx: usize,
    pub end_idx: usize,
    pub start_ts: f64,
    pub end_ts: f64,
    pub duration_ms: f64,
    pub pos_x_mm: f64,
    pub pos_y_mm: f64,
    pub distance_mm: f64,
}

impl Fixation {
    /// Visual angle in degrees from this fixation's position to `point` (surface mm), under
    /// the pose of its middle real sample in `samples` (non-lost, nearest
    /// `(start_idx + end_idx) / 2`, lower index on a tie). NaN with no position or sample.
    #[must_use]
    pub fn angle_deg_to(&self, samples: &[GazeSampleMm], point: (f64, f64)) -> f64 {
        let mid = (self.start_idx + self.end_idx) / 2;
        (self.start_idx..=self.end_idx)
            .filter_map(|k| samples.get(k).filter(|s| !s.lost).map(|s| (k, s)))
            .min_by_key(|&(k, _)| (k.abs_diff(mid), k))
            .map_or(f64::NAN, |(_, s)| s.angle_deg((self.pos_x_mm, self.pos_y_mm), point))
    }
}
