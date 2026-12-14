//! `BatteryRow`: one tracker battery reading from the journal, as the recordings list and the export read it.

use serde::Serialize;

use crate::recorded_session::JournalRow;
use gazedeck_core::recording_format::JournalEvent;

/// One `BatteryReading` journal row of one device.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct BatteryRow {
    /// Host wall clock when the row was written, Unix seconds.
    pub wall_ts: f64,
    pub level_pct: u8,
    /// `None` when the tracker does not say (every Neon).
    pub charging: Option<bool>,
    /// Age of the reading when the row was written, s.
    pub age_s: u64,
}

impl BatteryRow {
    /// `device_id`'s readings, in journal order.
    #[must_use]
    pub fn of_device(journal: &[JournalRow], device_id: u32) -> Vec<Self> {
        journal
            .iter()
            .filter_map(|r| match r.row {
                JournalEvent::BatteryReading { device_id: d, level_pct, charging, age_s } if d == device_id => {
                    Some(Self { wall_ts: r.wall_ts, level_pct, charging, age_s })
                }
                _ => None,
            })
            .collect()
    }

    /// When the tracker gave the reading, host wall clock: a start row carries the age of the last poll, so its write time can be 30 s or more later.
    #[must_use]
    pub fn read_at(&self) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let age = self.age_s as f64;
        self.wall_ts - age
    }
}
