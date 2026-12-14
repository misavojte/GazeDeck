//! `BatteryCsv`: `battery.csv`, one device's tracker battery readings from the journal, to tell a flat battery from a network drop at a recording's lost tail.

use std::fmt::Write as _;
use std::path::Path;

use crate::battery_row::BatteryRow;
use crate::wall_to_device::WallToDevice;

use super::export_failure::{io_error, ExportFailure};

pub const BATTERY_CSV_FILE: &str = "battery.csv";

/// The header, pinned by the tests. `timestamp_ms`: the reading's instant (`wall_ts - age_s`, as the recordings list's `age_at_stop_s`) on the device clock, ms from t0 like `frameTimestamps.tsv`; empty when the clock cannot place it. `wall_ts`: host wall clock when the row was written. `charging` is empty when the tracker does not say.
pub const BATTERY_CSV_HEADER: &str = "timestamp_ms,wall_ts,level_pct,charging,age_s";

pub struct BatteryCsv;

impl BatteryCsv {
    /// One row per reading, journal order; the header alone when there is none.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn write(rows: &[BatteryRow], clock: &WallToDevice, t0: f64, path: &Path) -> Result<(), ExportFailure> {
        let mut text = String::with_capacity(BATTERY_CSV_HEADER.len() + 1 + rows.len() * 48);
        text.push_str(BATTERY_CSV_HEADER);
        text.push('\n');
        for r in rows {
            let ts = clock.device_at(r.read_at()).map(|d| format!("{:.4}", (d - t0) * 1000.0)).unwrap_or_default();
            let charging = r.charging.map(|c| c.to_string()).unwrap_or_default();
            let _ = writeln!(text, "{ts},{},{},{charging},{}", r.wall_ts, r.level_pct, r.age_s);
        }
        gazedeck_core::recording_format::write_atomically(path, text.as_bytes()).map_err(|e| io_error(path, e))
    }
}
