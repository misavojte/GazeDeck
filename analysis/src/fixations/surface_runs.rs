//! `SurfaceRuns`: one stimulus's samples cut into runs on one plane each for I2MC, seam noise kept inside a run, each fixation then put on the surface most of its samples ranked on.
//!
//! Where two monitors meet, a fixation's samples alternate between them; cutting at every change split one fixation. A stretch on another surface too short to hold a fixation (I2MC's `min_dur_ms`) does not cut: its samples are placed on the run's plane (coordinates never clamped). A stretch that cannot be placed there cuts (masking it as lost would let I2MC interpolate across a real glance), and so does one long enough to hold a fixation (3 samples at 50 Hz).

use gazedeck_core::validation::gaze_rate::GazeRate;
use std::collections::BTreeMap;
use std::ops::Range;

use gazedeck_core::validation::i2mc::I2mcConfig;
use gazedeck_core::validation::{nan_median, same_segment, Fixation, GazeSampleMm};

/// Sample `i` placed on surface `s` with that surface's anchor at the sample's time (`reproject::SurfacePlanes::sample_on`); `None` if no anchor or the ray misses. No mover: nothing is placed, every change cuts.
pub(super) type Mover<'a> = &'a dyn Fn(usize, u8) -> Option<GazeSampleMm>;

pub(super) struct SurfaceRuns {
    /// Each sample on its run's plane (a sample ranked elsewhere is placed on the run's surface); lost samples unchanged.
    samples: Vec<GazeSampleMm>,
    /// Disjoint index ranges covering every sample in order, with the run's surface; `None` when no sample is non-lost.
    runs: Vec<(Range<usize>, Option<u8>)>,
}

/// A maximal stretch of non-lost samples ranked on one surface; the lost samples after it belong to it (the first piece also takes those before).
struct Piece {
    range: Range<usize>,
    surface: u8,
    first: usize,
    last: usize,
}

impl SurfaceRuns {
    /// Cut `samples` (sorted by device time) into runs. A piece starts a new run when on another surface and lasting `min_dur_ms` or more, or when the mover cannot place a sample on the current run's surface. Earlier pieces join the first run where placeable; only short pieces: one run on the first piece's surface.
    pub(super) fn split(samples: &[GazeSampleMm], cfg: &I2mcConfig, rate: &GazeRate, mover: Option<Mover<'_>>) -> Self {
        let pieces = pieces(samples);
        let mut placed = samples.to_vec();
        if pieces.is_empty() {
            return Self { samples: placed, runs: vec![(0..samples.len(), None)] };
        }
        let join = |p: &Piece, to: u8, placed: &mut [GazeSampleMm]| -> bool {
            if p.surface == to {
                return true;
            }
            let Some(moved) = place(samples, p.first..p.last + 1, to, mover) else { return false };
            for (i, s) in moved {
                placed[i] = s;
            }
            true
        };

        let mut assigned: Vec<u8> = Vec::with_capacity(pieces.len());
        let mut current: Option<u8> = None;
        let mut leading: Vec<usize> = Vec::new();
        for (k, p) in pieces.iter().enumerate() {
            let short = piece_ms(samples, p, cfg.max_interp_gap_ms, rate) < cfg.min_dur_ms;
            let surface = match current {
                Some(c) if short && join(p, c, &mut placed) => c,
                Some(_) => p.surface,
                None if short => {
                    leading.push(k);
                    assigned.push(p.surface);
                    continue;
                }
                None => {
                    for &q in &leading {
                        if join(&pieces[q], p.surface, &mut placed) {
                            assigned[q] = p.surface;
                        }
                    }
                    leading.clear();
                    p.surface
                }
            };
            current = Some(surface);
            assigned.push(surface);
        }
        if let Some((&first, rest)) = leading.split_first() {
            let to = pieces[first].surface;
            for &q in rest {
                if join(&pieces[q], to, &mut placed) {
                    assigned[q] = to;
                }
            }
        }

        let mut runs: Vec<(Range<usize>, Option<u8>)> = Vec::new();
        for (p, &surface) in pieces.iter().zip(&assigned) {
            match runs.last_mut() {
                Some((range, Some(s))) if *s == surface => range.end = p.range.end,
                _ => runs.push((p.range.clone(), Some(surface))),
            }
        }
        Self { samples: placed, runs }
    }

    pub(super) fn samples(&self) -> &[GazeSampleMm] {
        &self.samples
    }

    pub(super) fn runs(&self) -> &[(Range<usize>, Option<u8>)] {
        &self.runs
    }

    /// Put each fixation on the surface most of its non-lost samples were ranked on (`ranked`; tie: its run's surface, then lower index). If not the run's surface, its samples are placed there and position and distance are their medians (I2MC's rule); if one cannot be placed it stays on the run's surface.
    /// Returns the classifier's view: a fixation's non-lost samples on its surface's plane, every other sample as ranked.
    pub(super) fn settle(
        mut self,
        ranked: &[GazeSampleMm],
        fixations: &mut [Fixation],
        on: &mut [Option<u8>],
        mover: Option<Mover<'_>>,
    ) -> Vec<GazeSampleMm> {
        let n = ranked.len();
        let span = |f: &Fixation| (f.start_idx..f.end_idx.saturating_add(1).min(n)).filter(move |&i| !ranked[i].lost);
        for (f, on) in fixations.iter_mut().zip(on.iter_mut()) {
            let Some(run) = *on else { continue };
            let mut count: BTreeMap<u8, usize> = BTreeMap::new();
            for i in span(f) {
                *count.entry(ranked[i].surface).or_default() += 1;
            }
            let most = count.values().copied().max().unwrap_or(0);
            let majority = if count.get(&run) == Some(&most) {
                run
            } else {
                count.iter().find(|(_, c)| **c == most).map_or(run, |(s, _)| *s)
            };
            if majority == run {
                continue;
            }
            let Some(moved) = place(ranked, f.start_idx..f.end_idx.saturating_add(1).min(n), majority, mover) else {
                continue;
            };
            for (i, s) in moved {
                self.samples[i] = s;
            }
            for i in span(f) {
                if ranked[i].surface == majority {
                    self.samples[i] = ranked[i];
                }
            }
            let (x, y, d) = {
                let samples = &self.samples;
                let median = |v: fn(&GazeSampleMm) -> f64| nan_median(&span(f).map(|i| v(&samples[i])).collect::<Vec<_>>());
                (median(|s| s.x_mm), median(|s| s.y_mm), median(|s| s.distance_mm))
            };
            f.pos_x_mm = x;
            f.pos_y_mm = y;
            f.distance_mm = d;
            *on = Some(majority);
        }

        let mut view = ranked.to_vec();
        for f in fixations.iter() {
            for i in span(f) {
                view[i] = self.samples[i];
            }
        }
        view
    }
}

/// The non-lost samples in `range` not already on `to`, placed there; `None` when there is no mover or one cannot be placed.
fn place(
    samples: &[GazeSampleMm],
    range: Range<usize>,
    to: u8,
    mover: Option<Mover<'_>>,
) -> Option<Vec<(usize, GazeSampleMm)>> {
    let mover = mover?;
    range
        .filter(|&i| !samples[i].lost && samples[i].surface != to)
        .map(|i| {
            let moved = mover(i, to);
            // The mover indexes rows by position: a filter or reorder in between would place this sample with another row's ray.
            if let Some(s) = &moved {
                assert_eq!(s.device_ts.secs().to_bits(), samples[i].device_ts.secs().to_bits(), "seam mover paired with another row than sample {i}");
            }
            moved.filter(|s| s.surface == to && !s.lost).map(|s| (i, s))
        })
        .collect()
}

/// The pieces of `samples`, covering every index in order; none when no sample is non-lost.
fn pieces(samples: &[GazeSampleMm]) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    for (i, s) in samples.iter().enumerate() {
        if s.lost {
            continue;
        }
        match out.last_mut() {
            Some(p) if p.surface == s.surface => p.last = i,
            Some(p) => {
                p.range.end = i;
                out.push(Piece { range: i..i, surface: s.surface, first: i, last: i });
            }
            None => out.push(Piece { range: 0..i, surface: s.surface, first: i, last: i }),
        }
    }
    if let Some(p) = out.last_mut() {
        p.range.end = samples.len();
    }
    out
}

/// The longest fixation a piece's samples could hold, ms: I2MC's duration rule within each hard segment (no step over `max_gap_ms`), on its time grid (a hole after the last row adds one interval; a hard gap or the end of data adds nothing: a segment's last row has no I2MC weight, so a fixation ends at it, never past), so a gap after a piece is not counted.
fn piece_ms(samples: &[GazeSampleMm], p: &Piece, max_gap_ms: f64, rate: &GazeRate) -> f64 {
    let ts = |i: usize| samples[i].device_ts.secs();
    let joined = |a: usize, b: usize| same_segment(ts(a), ts(b), max_gap_ms);
    let stretch_ms = |first: usize, last: usize| {
        let end = if last + 1 < samples.len() && joined(last, last + 1) {
            let next = ts(last + 1);
            if rate.is_hole(next - ts(last)) { ts(last) + rate.interval_s() } else { next }
        } else {
            ts(last)
        };
        (end - ts(first)) * 1000.0
    };
    let mut best = 0.0_f64;
    let mut segment: Option<(usize, usize)> = None;
    for (i, s) in samples.iter().enumerate().take(p.last + 1).skip(p.first) {
        if i > p.first && !joined(i - 1, i) {
            if let Some((f, l)) = segment.take() {
                best = best.max(stretch_ms(f, l));
            }
        }
        if !s.lost {
            segment = Some((segment.map_or(i, |(f, _)| f), i));
        }
    }
    if let Some((f, l)) = segment {
        best = best.max(stretch_ms(f, l));
    }
    best
}

/// Test mover for surfaces sharing one plane: a sample's place on any surface is its own coordinates and pose.
#[cfg(test)]
pub(super) fn coplanar(samples: &[GazeSampleMm]) -> impl Fn(usize, u8) -> Option<GazeSampleMm> + '_ {
    move |i, surface| samples.get(i).filter(|s| !s.lost).map(|s| GazeSampleMm { surface, ..*s })
}

#[cfg(test)]
#[path = "surface_runs_tests.rs"]
mod tests;
