//! The nodding step scored while it runs: `validation_nod_progress`, `NodProgress`. A client polls about once a second and ends the step once the timing is measured, so the wearer nods only as long as the data needs (early stop: median 8 s for quick nods).

use std::sync::Arc;

use parking_lot::Mutex;
use serde::Serialize;

use gazedeck_core::recording::{GazeRow, PoseRow};
use gazedeck_core::validation::{score_nod, LagScore, LagStatus};

use crate::GazeDeck;

/// Good scores in a row, at least `MIN_STEP_S` of nodding apart, that make the timing measured. Measured: "first good" gave one confidently wrong answer in 60 simulated quick nods, "good twice in a row" none, at a median of 8 s instead of 7.
pub const GOOD_IN_A_ROW: u32 = 2;
/// Nodding added since the last score below which a call returns that score again: faster polling must not count one stretch twice.
pub const MIN_STEP_S: f64 = 0.9;

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct NodProgress {
    pub episode_id: String,
    pub device_id: u32,
    /// The lag of the nodding step so far, as `validation_complete` would score it now.
    pub lag: LagScore,
    pub nod_s: f64,
    pub good_in_a_row: u32,
    /// Good scores in a row that end the step, [`GOOD_IN_A_ROW`]; a client counts to it.
    pub good_needed: u32,
    /// `good_in_a_row` reached [`GOOD_IN_A_ROW`]: the step can end.
    pub measured: bool,
}

/// What one episode's nodding step gathered so far, beside its `ActiveValidation`.
#[derive(Debug, Default)]
pub struct NodProgressState {
    gazes: Vec<GazeRow>,
    poses: Vec<PoseRow>,
    gaze_next: usize,
    pose_next: usize,
    last: Option<NodProgress>,
}

/// Shared between the episode's entry and a running poll.
pub type SharedNodProgress = Arc<Mutex<NodProgressState>>;

/// Test seam (`blocking::test_hooks::pause`): a poll holding its episode's progress lock, capture tail appended, before scoring.
#[cfg(test)]
pub(crate) const TAIL_READ: &str = "nod progress: tail read";

impl GazeDeck {
    /// Scores the nodding step of `episode_id` on the rows captured so far, on the blocking pool (`blocking::run`; tens of ms, once a second).
    ///
    /// # Errors
    ///
    /// When no recording is open, no episode has that id (also when a complete drained it during this call), its nodding step has not started, or the scoring panicked.
    pub async fn validation_nod_progress(&self, episode_id: &str) -> Result<NodProgress, String> {
        // Under the orchestrator lock only the look-up: scoring takes tens of ms and the lock is shared with every call.
        let (ev, device_id, state) = {
            let orch = self.orchestrator();
            let ev = orch
                .session
                .evidence
                .as_ref()
                .ok_or("Cannot score the nodding step: no recording is open.")?
                .clone();
            let (&device_id, active) = orch
                .session
                .validation
                .iter()
                .find(|(_, a)| a.episode_id == episode_id)
                .ok_or_else(|| format!("No validation episode '{episode_id}' is in flight."))?;
            if !active.nod_started {
                return Err(format!("The nodding step of validation episode '{episode_id}' has not started."));
            }
            (ev, device_id, active.nod_progress.clone())
        };
        let episode = episode_id.to_string();
        crate::blocking::run("nodding-step scoring", move || score_progress(&ev, device_id, &episode, &state))
            .await
            .map_err(|e| format!("Validation episode '{episode_id}': {e}"))?
    }
}

/// Adds the rows captured since the last call to `state` and scores the nodding step on all of them. Blocking pool.
fn score_progress(
    ev: &gazedeck_core::recording::Recording,
    device_id: u32,
    episode_id: &str,
    state: &SharedNodProgress,
) -> Result<NodProgress, String> {
    let mut st = state.lock();
    let tail = ev
        .validation_capture_tail(device_id, st.gaze_next, st.pose_next)
        .ok_or_else(|| format!("Validation episode '{episode_id}': device {device_id} had no capture armed."))?;
    st.gazes.extend(tail.gazes);
    st.poses.extend(tail.poses);
    st.gaze_next = tail.gaze_next;
    st.pose_next = tail.pose_next;
    #[cfg(test)]
    crate::blocking::test_hooks::pause(TAIL_READ);
    let span = |g: &[GazeRow]| match (g.first(), g.last()) {
        (Some(a), Some(b)) => b.device_ts.secs() - a.device_ts.secs(),
        _ => 0.0,
    };
    let nod_s = span(&st.gazes);
    if let Some(last) = st.last.as_ref().filter(|l| nod_s - l.nod_s < MIN_STEP_S) {
        return Ok(last.clone());
    }
    let lag = score_nod(&st.gazes, &st.poses, tail.camera_matrix, tail.surface_mm, &tail.targets_mm);
    let previous = st.last.as_ref().map_or(0, |l| l.good_in_a_row);
    let good_in_a_row = if lag.status == LagStatus::Good { previous + 1 } else { 0 };
    let progress = NodProgress {
        episode_id: episode_id.to_string(),
        device_id,
        lag,
        nod_s,
        good_in_a_row,
        good_needed: GOOD_IN_A_ROW,
        measured: good_in_a_row >= GOOD_IN_A_ROW,
    };
    st.last = Some(progress.clone());
    Ok(progress)
}
