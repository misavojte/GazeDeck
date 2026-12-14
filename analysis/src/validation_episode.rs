//! `ValidationEpisode`: one completed validation episode of one device, paired from the journal by the one rule export (`coding.tsv`) and fixations (`Validation n`) share.
//!
//! An episode belongs to the device its `ValidationStart` names. A later `ValidationStart` with the same `episode_id` before a terminal row replaces the open one (a retry reusing the id). `ValidationCancel`, or no terminal row, voids it. A `ValidationRejected` after completion marks it.

use std::collections::HashMap;

use crate::recorded_session::JournalRow;
use gazedeck_core::recording_format::JournalEvent;

#[derive(Debug, Clone, PartialEq)]
pub struct ValidationEpisode {
    pub episode_id: String,
    /// Journal stamps, host wall clock.
    pub wall_start: f64,
    pub wall_end: f64,
    pub rejected: bool,
    /// "Validation N": 1-based position among the device's completed episodes, journal order.
    /// A reject keeps it; a cancelled or unpaired episode has none.
    pub number: u32,
}

impl ValidationEpisode {
    /// Every completed episode of `device_id`, in completion order (journal order of the `ValidationComplete` rows), numbered 1.. in that order. Journal order is the rule: `wall_ts` can step back with the host clock.
    #[must_use]
    pub fn completed(journal: &[JournalRow], device_id: u32) -> Vec<Self> {
        let mut open_start: HashMap<&str, f64> = HashMap::new();
        let mut completed: Vec<Self> = Vec::new();
        let mut completed_idx_by_id: HashMap<&str, usize> = HashMap::new();
        for row in journal {
            match &row.row {
                JournalEvent::ValidationStart { episode_id, device_id: d } if *d == device_id => {
                    open_start.insert(episode_id, row.wall_ts);
                }
                JournalEvent::ValidationComplete { episode_id } => {
                    if let Some(wall_start) = open_start.remove(episode_id.as_str()) {
                        completed_idx_by_id.insert(episode_id, completed.len());
                        let number = u32::try_from(completed.len() + 1).unwrap_or(u32::MAX);
                        completed.push(Self { episode_id: episode_id.clone(), wall_start, wall_end: row.wall_ts, rejected: false, number });
                    }
                }
                JournalEvent::ValidationCancel { episode_id, .. } => {
                    open_start.remove(episode_id.as_str());
                }
                JournalEvent::ValidationRejected { episode_id } => {
                    if let Some(&idx) = completed_idx_by_id.get(episode_id.as_str()) {
                        completed[idx].rejected = true;
                    }
                }
                _ => {}
            }
        }
        completed
    }

    /// `episode_id`'s number among `device_id`'s completed episodes; `None` when unpaired (its
    /// Start or Complete row absent, or cancelled). The last match, as a map keyed by id keeps.
    #[must_use]
    pub fn number_of(journal: &[JournalRow], device_id: u32, episode_id: &str) -> Option<u32> {
        Self::completed(journal, device_id).iter().rfind(|e| e.episode_id == episode_id).map(|e| e.number)
    }
}
