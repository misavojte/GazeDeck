//! `SystemStatus`, `DeviceStatus`, `BroadcasterStatus`, `RecordingStatus`: what a client polls.

use serde::{Deserialize, Serialize};
use gazedeck_core::camera::{CalibrationMiss, CalibrationSource};
use gazedeck_core::device::{Battery, BatteryBand, DeviceType};
use crate::devices::battery_poll::BATTERY_POLL;

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct DeviceStatus {
    pub device_id: u32,
    pub name: String,
    pub label: String,
    /// The unit's serial (Neon: Companion phone id; G3: recording unit serial), or its address when it gave none. What `--device` takes besides the label; the key a remembered label is kept under.
    pub hardware_id: String,
    pub address: String,
    pub port: u16,
    pub active: bool,
    pub device_type: DeviceType,
    /// Answered its control API on the latest reachability check (the discovery ping for an inactive device). An active device is not pinged and reads `true`; its truthful state is `DeviceLiveState.link`.
    pub reachable: bool,
    /// Seconds since this device last answered while unreachable; `None` while reachable or never answered.
    pub unreachable_for_s: Option<u64>,
    /// Entered by address: never expired automatically, the operator removes it.
    pub manual: bool,
    /// Where the scene-camera calibration came from: `device` (read now), `cache` (its camera's kept copy) or `spec_default` (datasheet). After a Start, what its re-read settled on.
    pub calibration_source: CalibrationSource,
    /// Why it is `spec_default`, when known: `nothing_to_read` (G3 with an empty card), `{"other_head_unit": {"recorded", "attached"}}` (G3 card's newest recording made with another head unit) or `{"not_read": reason}`; `null` otherwise.
    pub calibration_miss: Option<CalibrationMiss>,
    /// The battery as last read (discovery tick while idle, every 30 s while active), `null` when never read. A failed read keeps the last reading and its `age_s` grows.
    pub battery: Option<BatteryStatus>,
}

/// One battery reading as a client shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct BatteryStatus {
    pub level_pct: u8,
    pub charging: Option<bool>,
    /// `ok` above 20 %, `low` to 11 %, `critical` at 10 % and below (`Battery::band`), same for every tracker.
    pub band: BatteryBand,
    pub age_s: u64,
    /// Reading older than 2 poll periods (60 s): clients show its age. Default on input: start check facts built before it parse.
    #[serde(default)]
    pub stale: bool,
    /// Needs the operator's care: band not `ok` and not charging on a reading that is not `stale`. A stale charging reading warns: the cable may be gone. Start check, GUI tile and CLI read this one field.
    pub warns: bool,
}

impl BatteryStatus {
    /// The one place `stale` and `warns` are decided.
    #[must_use]
    pub fn of(reading: Battery, age_s: u64) -> Self {
        let band = reading.band();
        let stale = age_s > 2 * BATTERY_POLL.as_secs();
        let charging_fresh = reading.charging == Some(true) && !stale;
        Self { level_pct: reading.level_pct, charging: reading.charging, band, age_s, stale, warns: band != BatteryBand::Ok && !charging_fresh }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct BroadcasterStatus {
    pub running: bool,
    /// Why the last bind failed; `None` while running and while no profile is active.
    pub error: Option<String>,
    pub host: String,
    pub port: u16,
    pub throughput: u64,
    pub client_count: usize,
    /// Echoes received from consumers over the broadcaster's lifetime (the active profile's, so this spans every recording made under it). The per-recording record is `consumer.jsonl.gz`.
    pub echo_count: u64,
    /// Latest ping round trip to any consumer, ms; `null` until the first pong.
    pub last_pong_rtt_ms: Option<f64>,
    /// Well-formed inbound frames dropped because no recording was open: the normal state between participants, which is why the test page repeats its probe geometry on every flip note. Not recorded elsewhere.
    pub inbound_without_session: u64,
    /// Connections that echoed a packet within five seconds. Against `client_count`: a connected consumer not here is not reporting back, so its delivery latency is not measured.
    pub echoing_clients: usize,
    /// Gaze packets consumers missed by reading too slowly, over the broadcaster's lifetime; non-zero means the experiment program is falling behind. Per recording: footer `totals.consumer_lagged`.
    pub consumer_lagged: u64,
    /// Echo round trip, emission to arrival on the host clock: the live form of the report's `C_rt`. Latest echo, then mean and max over the last complete second; `null` without a matched echo.
    pub c_rt_ms_last: Option<f64>,
    pub c_rt_ms_mean: Option<f64>,
    pub c_rt_ms_max: Option<f64>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct RecordingStatus {
    pub active: bool,
    pub session_id: Option<String>,
    pub label: Option<String>,
    pub pose_rows: u64,
    pub gaze_rows: u64,
    pub session_dir: Option<String>,
    /// Failed disk writes of this recording so far, summed over devices, the journal and the consumer stream (footer `integrity.io_failures` + `totals.journal_io_failures` + `totals.consumer_io_failures` at stop); 0 when none open.
    pub write_failures: u64,
    /// Failed disk writes of each recorded device's rows so far, one entry per device by id (zeros included), read live; empty when none open. Device rows only: the journal's and consumer's failures count in `write_failures` alone, so entries can sum below it.
    pub device_write_failures: Vec<DeviceWriteFailures>,
    /// Scored episodes of this recording, one entry per active device (zeros included), by device id; empty when none open. A device absent reads as unknown, not zero.
    pub validations: Vec<DeviceValidations>,
    /// Seconds since the open recording was published, host monotonic (a duration, clock rule 1); 0 when none open. A client that reloads counts its clock from it.
    pub elapsed_s: f64,
    /// Operator marks in the open recording (the newest mark's number); 0 when none open.
    pub marks: u32,
    /// The newest recording this process closed, set when its teardown ends; `null` before the first. A client that lost Stop's reply (a reload) names the folder and its problems from it.
    pub last_closed: Option<LastClosed>,
}

/// A closed recording's folder and how its teardown went: one value, so the folder never reaches a client without its outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct LastClosed {
    pub dir: String,
    /// `RecordingIntegrity::problems` of the closed recording (devices named as the listing names them), or the teardown error (footer not written, teardown panicked: completeness unknown). Empty = complete.
    pub problems: Vec<String>,
}

impl LastClosed {
    pub(crate) fn of(dir: &std::path::Path, teardown: &Result<gazedeck_core::recording::RecordingIntegrity, String>) -> Self {
        let problems = match teardown {
            Ok(integrity) => integrity.problems(),
            Err(e) => vec![e.clone()],
        };
        Self { dir: dir.display().to_string(), problems }
    }
}

/// One device's failed disk writes in the open recording (its rows only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct DeviceWriteFailures {
    pub device_id: u32,
    pub write_failures: u64,
}

/// One device's validation episodes in the open recording: scored (`completed`) and of those a validation at all (`usable`: verdict not `none_matched`, `points_step_short` or `points_step_truncated`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct DeviceValidations {
    pub device_id: u32,
    pub completed: u32,
    pub usable: u32,
    pub state: ValidationState,
    /// The episode in flight, null when none (`state` reads `in_progress` when the profile validates): a client that lost it (a reload) cancels it by id.
    pub episode_id: Option<String>,
}

/// What a client says of one device's validation: `unavailable` when the profile does not validate (`SystemStatus::validates`), else an episode in flight, at least one scored, or none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ValidationState {
    Unavailable,
    None,
    InProgress,
    Done,
}

/// A remembered address (`settings.json` `manual_devices`) no listed device holds, listed once a probe of it failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct RememberedAddress {
    pub device_type: DeviceType,
    pub address: String,
    pub port: u16,
    /// Why it answered and was refused, a plain sentence ending in the operator's next step; `null` when it did not answer.
    pub refused: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct SystemStatus {
    pub devices: Vec<DeviceStatus>,
    /// Remembered addresses no listed device holds whose last probe failed; not probed yet = not here.
    pub remembered: Vec<RememberedAddress>,
    pub active_device_ids: Vec<u32>,
    pub broadcaster: BroadcasterStatus,
    pub evidence: RecordingStatus,
    /// The active profile opens a recording at Start (`record_evidence`); no profile reads true.
    pub records: bool,
    /// The active profile records, has validation on and a surface with targets: validation can run.
    pub validates: bool,
    /// A start is in flight, a recording is open or a device is active (`Orchestrator::is_session_active`): profile, log folder, import, offline jobs refuse.
    pub session_locked: bool,
}
