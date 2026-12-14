//! `AnchorDelivery`: how old each delivered sample's anchor was, and why the rest had none, per device, from the recorded gaze rows alone.

use super::*;

use crate::recorded_session::JournalRow;
use crate::reproject::scene_lag_in_force_at;
use gazedeck_core::recording_format::{GazeRefusalReason, GazeRow, JournalEvent};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub struct CauseShare {
    pub n: usize,
    /// `n / rows`; 0 without rows.
    pub share: f64,
}

/// Why a gaze row reached no consumer as a surface point. Every row lands in exactly one field, `projected` included, so shares sum to 1.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct NoProjection {
    pub projected: CauseShare,
    pub tracker_invalid: CauseShare,
    pub stale: CauseShare,
    /// Only a pose ahead of the sample, past `max_pose_lead`.
    pub lead: CauseShare,
    pub no_anchor: CauseShare,
    pub off_plane: CauseShare,
    /// A tracker-valid row neither projected nor carrying `gazes.refusal`; the writer states every refusal, so non-zero is a writer fault.
    pub unattributed: CauseShare,
}

/// Where each delivered sample's anchor sat in time: the distributions behind "how old a pose may be".
///
/// Ages are on the gates' clock: gaze stamp plus the scene lag in force for the row (`scene_lag_in_force_at`). Tracker-valid projected rows only.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct AnchorDelivery {
    /// Bracketed: `interpolated_to_device_ts - used_pose_device_ts`, ms. No gate bounds it.
    pub bracket_span_ms: Option<Percentiles>,
    /// Held, measured plane: `device_ts + lag - used_pose_device_ts`, ms; negative for a hold on a pose ahead of the sample.
    pub hold_age_ms: Option<Percentiles>,
    /// Carried (`carried_deg` present): the same age, ms; bounded by the rotation budget, not `max_pose_age`.
    pub carry_age_ms: Option<Percentiles>,
    /// Rotation those samples were carried across, degrees.
    pub carried_deg: Option<Percentiles>,
    /// Every distinct lag the ages were shifted by, ms.
    pub scene_lag_ms: Vec<f64>,
    pub no_projection: NoProjection,
}

impl AnchorDelivery {
    /// One device's block from its gaze rows (with `wall_ts`) and the session journal.
    pub(super) fn build(
        device_id: u32,
        gazes: &[Enveloped<GazeRow>],
        journal: &[JournalRow],
    ) -> Self {
        // Only this device's lag rows can match.
        let lag_rows: Vec<JournalRow> = journal
            .iter()
            .filter(|r| {
                matches!(&r.row,
                    JournalEvent::SceneLagApplied { device_id: d, .. }
                    | JournalEvent::SceneLagInForce { device_id: d, .. } if *d == device_id)
            })
            .cloned()
            .collect();
        let (mut span, mut hold, mut carry, mut deg) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut lags: Vec<f64> = Vec::new();
        let mut counts = [0usize; 7];
        for g in gazes {
            let r = &g.row;
            let invalid = r.tracker_invalid();
            let projected = r.x_mm.is_some() && r.y_mm.is_some();
            let cause = if invalid {
                1
            } else if projected {
                0
            } else if let Some(reason) = r.refusal {
                match reason {
                    GazeRefusalReason::Stale => 2,
                    GazeRefusalReason::Lead => 3,
                    GazeRefusalReason::NoAnchor => 4,
                    GazeRefusalReason::OffPlane => 5,
                }
            } else {
                6
            };
            counts[cause] += 1;
            if cause != 0 {
                continue;
            }
            let Some(used) = r.used_pose_device_ts else { continue };
            if let Some(to) = r.interpolated_to_device_ts {
                span.push((to - used) * 1000.0);
                continue;
            }
            let lag_s = scene_lag_in_force_at(&lag_rows, device_id, g.wall_ts);
            let lag_ms = lag_s * 1000.0;
            if !lags.iter().any(|l| (l - lag_ms).abs() < 1e-9) {
                lags.push(lag_ms);
            }
            let age_ms = (r.device_ts.secs() + lag_s - used.secs()) * 1000.0;
            match r.carried_deg {
                Some(d) => {
                    carry.push(age_ms);
                    deg.push(d);
                }
                None => hold.push(age_ms),
            }
        }
        #[allow(clippy::cast_precision_loss)]
        let share = |n: usize| CauseShare {
            n,
            share: if gazes.is_empty() { 0.0 } else { n as f64 / gazes.len() as f64 },
        };
        Self {
            bracket_span_ms: Percentiles::from_unsorted(span),
            hold_age_ms: Percentiles::from_unsorted(hold),
            carry_age_ms: Percentiles::from_unsorted(carry),
            carried_deg: Percentiles::from_unsorted(deg),
            scene_lag_ms: lags,
            no_projection: NoProjection {
                projected: share(counts[0]),
                tracker_invalid: share(counts[1]),
                stale: share(counts[2]),
                lead: share(counts[3]),
                no_anchor: share(counts[4]),
                off_plane: share(counts[5]),
                unattributed: share(counts[6]),
            },
        }
    }
}
