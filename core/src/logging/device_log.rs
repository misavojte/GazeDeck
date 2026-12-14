//! `DeviceLogFn`: reporting channel 2's transport, from a driver or stage to the operator.

use std::sync::Arc;

/// `(device_id, level, message, topic)`, wired by the host: `GazeDeck::device_log` sends it to the
/// client's event sink (GUI `device:log` toast, CLI stdout line) and the stderr queue. Anything an
/// operator can act on now goes here. Lives beside channel 3, not in `device`: it is a reporting
/// channel, and placing it in `device` would make `decode` depend on `device` to speak to an operator.
/// One-shot latches belong on the emitting device or stage, never in a `static` (a process-global
/// `Once` in a parser silences the second device). The sink must not block or panic: it also runs
/// from `Unpublished`'s Drop during an unwind, where a second panic aborts the process.
pub type DeviceLogFn = Arc<dyn Fn(u32, &str, &str, LogTopic) + Send + Sync>;

/// What a device line is about, so a client can tell link lines from the rest without matching text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum LogTopic {
    /// Anything else: battery, calibration, disk not keeping up, sensor missing.
    General,
    /// The line restates the device's `DeviceLink` (stream ended or failed, link silent, device unreachable on
    /// URL refresh). A client that shows link state (GUI row + live banner) may skip it; the CLI
    /// prints it. `/api/status` listing no sensor stays General: it names another remedy.
    Link,
    /// First failed disk write per device (or consumer stream) of a recording: restates `Recording::write_failures`,
    /// which a client shows as count + advice (GUI pill + Stop line; status `evidence.write_failures`). CLI prints it.
    WriteFailures,
}

/// `log(dev_id, level, msg, General)`, shared so no driver grows its own one-liner.
pub fn emit_device_log(log: &DeviceLogFn, dev_id: u32, level: &str, msg: &str) {
    log(dev_id, level, msg, LogTopic::General);
}

/// `log(dev_id, level, msg, Link)`: the line restates link state the client already shows.
pub fn emit_link_log(log: &DeviceLogFn, dev_id: u32, level: &str, msg: &str) {
    log(dev_id, level, msg, LogTopic::Link);
}
