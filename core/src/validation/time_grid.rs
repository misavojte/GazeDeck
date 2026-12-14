//! `TimeGrid`: received gaze rows with each hole refilled by lost rows at the nominal interval, so I2MC's sample counts measure time (glassesTools' input is a grid; rows exist only for received packets).

use std::borrow::Cow;

use super::gaze_rate::GazeRate;
use super::{Fixation, GazeSampleMm};

/// Rows at `a` then `b` (device seconds) lie in one hard segment: the step is finite and at most `max_gap_ms`. The one split for grid fill, I2MC hard segments and surface-run pieces, so each is the others' exact complement.
pub fn same_segment(a: f64, b: f64, max_gap_ms: f64) -> bool {
    let gap_ms = (b - a) * 1000.0;
    gap_ms.is_finite() && gap_ms <= max_gap_ms
}

pub(super) struct TimeGrid<'a> {
    samples: Cow<'a, [GazeSampleMm]>,
    /// Received row of each grid row; `None` for a fill row. Empty: nothing filled, grid = rows.
    row_of: Vec<Option<usize>>,
}

impl<'a> TimeGrid<'a> {
    /// Fill each step that [`GazeRate::is_hole`] and is at most `max_gap_ms` (a longer one is a hard segment boundary, never bridged) with `round(step / interval) - 1` lost rows at the interval after the row before. Fill rows carry NaN mm and no pose, like a tracker-lost row.
    pub(super) fn fill(rows: &'a [GazeSampleMm], rate: &GazeRate, max_gap_ms: f64) -> Self {
        let interval = rate.interval_s();
        let fills = |a: &GazeSampleMm, b: &GazeSampleMm| -> usize {
            let gap = b.device_ts - a.device_ts;
            if rate.is_hole(gap) && same_segment(a.device_ts.secs(), b.device_ts.secs(), max_gap_ms) {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let n = (gap / interval).round() as usize;
                n.saturating_sub(1)
            } else {
                0
            }
        };
        if rows.windows(2).all(|w| fills(&w[0], &w[1]) == 0) {
            return Self { samples: Cow::Borrowed(rows), row_of: Vec::new() };
        }
        let mut samples = Vec::with_capacity(rows.len());
        let mut row_of = Vec::with_capacity(rows.len());
        for (i, r) in rows.iter().enumerate() {
            samples.push(*r);
            row_of.push(Some(i));
            let Some(next) = rows.get(i + 1) else { break };
            for k in 1..=fills(r, next) {
                #[allow(clippy::cast_precision_loss)]
                let device_ts = crate::clock::DeviceTime(r.device_ts.secs() + k as f64 * interval);
                samples.push(GazeSampleMm {
                    device_ts,
                    x_mm: f64::NAN,
                    y_mm: f64::NAN,
                    distance_mm: f64::NAN,
                    r_obj_to_cam: [0.0; 9],
                    t_obj_to_cam: [0.0; 3],
                    lost: true,
                    surface: r.surface,
                });
                row_of.push(None);
            }
        }
        Self { samples: Cow::Owned(samples), row_of }
    }

    pub(super) fn samples(&self) -> &[GazeSampleMm] {
        &self.samples
    }

    /// Re-index fixations found on the grid onto the received rows: start to the first received row at or after, end to the last at or before (I2MC already trims lost edges, so both are received rows).
    pub(super) fn map_back(&self, fixations: &mut [Fixation]) {
        if self.row_of.is_empty() {
            return;
        }
        for f in fixations {
            f.start_idx = self.row_of[f.start_idx..].iter().find_map(|r| *r).expect("I2MC trims lost edges: a received row follows every fixation start");
            f.end_idx = self.row_of[..=f.end_idx].iter().rev().find_map(|r| *r).expect("I2MC trims lost edges: a received row precedes every fixation end");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::DeviceTime;

    fn row(t: f64) -> GazeSampleMm {
        GazeSampleMm { surface: 0, device_ts: DeviceTime(t), x_mm: 0.0, y_mm: 0.0, distance_mm: 600.0, r_obj_to_cam: [0.0; 9], t_obj_to_cam: [0.0; 3], lost: false }
    }

    /// A step of exactly `max_gap_ms` is one segment (the grid fills it); the next float above is a hard gap (never filled); NaN never joins.
    #[test]
    fn the_hard_gap_predicate_is_shared() {
        let above = f64::from_bits(0.25_f64.to_bits() + 1);
        assert!(same_segment(0.0, 0.25, 250.0));
        assert!(!same_segment(0.0, above, 250.0));
        assert!(!same_segment(0.0, f64::NAN, 250.0) && !same_segment(f64::NAN, 0.0, 250.0));
        let rate = GazeRate { hz: Some(200.0), classifier_hz: 200.0 };
        let filled = |b: f64| TimeGrid::fill(&[row(0.0), row(b)], &rate, 250.0).samples().len();
        assert_eq!(filled(0.25), 51, "filled at the bound");
        assert_eq!(filled(above), 2, "a hard gap is never filled");
    }
}
