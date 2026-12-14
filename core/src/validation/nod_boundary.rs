//! `NodBoundary`: where a validation episode's points step ends and its nodding task starts, and the capture split there.

use super::*;

/// Seconds per target after which the GUI starts the nodding step; used when an episode has no mark.
pub const INFERRED_S_PER_TARGET: f64 = 2.0;

/// How an episode's capture was split between its two steps. Accuracy, precision, loss, fixations and matches use the samples before the boundary, the lag those from it: the nodding task holds the middle point ~10 s while the head turns, and the matcher's cost is distance only, so scored with the points that fixation could win the middle target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum NodBoundary {
    /// The client marked it (`JournalEvent::ValidationNodStart`): rows before the mark, and from it.
    Marked,
    /// No mark: 2 s per target after the first sample (device time), where the GUI starts nodding.
    Inferred,
    /// No mark and no nodding after the inferred split (`LagStatus::NoHeadMotion`): the whole capture is the points step (a CLI client that never nods).
    NotFound,
    /// No split: every sample fed both scores.
    #[default]
    #[serde(rename = "none")]
    Unsplit,
}

/// The episode's gaze rows as `(points, nod)`, how they were split, and the nod rows' lag ([`score_nod`]); `nod_start` is the index of the first row captured after the mark. An unmarked episode whose inferred nodding step shows no head motion never had one: every row is points ([`NodBoundary::NotFound`]). A marked step is never second-guessed.
#[must_use]
pub fn split_at_nod(
    mut gazes: Vec<GazeRow>,
    nod_start: Option<usize>,
    poses: &[PoseRow],
    camera_matrix: Option<[f64; 9]>,
    surface_mm: Option<(f64, f64)>,
    targets_mm: &[crate::surface::ValidationTargetMm],
) -> (Vec<GazeRow>, Vec<GazeRow>, NodBoundary, LagScore) {
    let (mut points, mut nod, boundary) = if let Some(i) = nod_start {
        let nod = gazes.split_off(i.min(gazes.len()));
        (gazes, nod, NodBoundary::Marked)
    } else {
        let first = gazes.iter().map(|g| g.device_ts.secs()).fold(f64::INFINITY, f64::min);
        #[allow(clippy::cast_precision_loss)]
        let at = first + INFERRED_S_PER_TARGET * targets_mm.len() as f64;
        let (points, nod) = gazes.into_iter().partition(|g| g.device_ts.secs() < at);
        (points, nod, NodBoundary::Inferred)
    };
    let lag = score_nod(&nod, poses, camera_matrix, surface_mm, targets_mm);
    if boundary == NodBoundary::Inferred && lag.status == LagStatus::NoHeadMotion {
        points.append(&mut nod);
        return (points, nod, NodBoundary::NotFound, lag);
    }
    (points, nod, boundary, lag)
}

/// `[first, last]` device stamp of `gazes`; `None` when there are none.
pub(super) fn device_span(gazes: &[GazeRow]) -> Option<[DeviceTime; 2]> {
    let mut ts = gazes.iter().map(|g| g.device_ts.secs());
    let first = ts.next()?;
    let (lo, hi) = ts.fold((first, first), |(lo, hi), t| (lo.min(t), hi.max(t)));
    Some([DeviceTime(lo), DeviceTime(hi)])
}
