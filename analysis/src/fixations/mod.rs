//! What: offline fixations, the recording's gaze re-anchored by device time and classified per stimulus with the angular I2MC.
//! In: gaze and pose rows, the journal, the manifest's intrinsics.
//! Out: GazePlotter `fixations.csv` plus `fixations.report.json`.
//! Records: nothing new; the report carries the config in force.
//!
//! One product of `analysis/`; `delivery/` is the other.

pub mod classify;
pub mod csv;
pub mod report;
pub mod stimuli;
mod surface_runs;

pub use classify::*;
