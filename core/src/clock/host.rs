//! `host_wall_s`: the ONLY sanctioned host wall-clock read in the crate (`tests/hot_path.rs` holds it to this file).

use std::time::{SystemTime, UNIX_EPOCH};

/// Host wall-clock Unix seconds, microsecond resolution (millisecond is coarser than loopback WebSocket transit). Every host-side reading in the evidence bundle comes from here (`wall_ts`, journal, ack and SR pair arrivals), so they compare by construction. It meets a [`super::DeviceTime`] only offline, via an offset from two-way traffic (`analysis::delivery`).
#[must_use]
pub fn host_wall_s() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}
