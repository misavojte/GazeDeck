//! `RecordingIntegrity`: what `Recording::stop` returns once footer.json is on disk, and what
//! `from_footer` reads back.

use serde::Serialize;
use serde_json::Value;

use super::device_integrity::{group_digits, lost_before_writing, plural};
use super::DeviceIntegrity;

/// The closed recording's completeness, each value the one footer.json holds. Complete when every
/// device and both session streams are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct RecordingIntegrity {
    pub devices: Vec<DeviceIntegrity>,
    /// Footer `totals.journal_complete`: the journal closed whole with every emit in it.
    pub journal_complete: bool,
    /// Footer `totals.journal_io_failures`: emits refused by the disk.
    pub journal_io_failures: u64,
    /// Footer `totals.journal_truncated`: close failed, end cut short.
    pub journal_truncated: bool,
    /// Footer `totals.consumer_complete`: every consumer frame (incl. `note` trial markers) is in
    /// `consumer.jsonl.zst`.
    pub consumer_complete: bool,
}

const DEVICE_COUNTERS: [&str; 5] =
    ["channel_overflow_drops", "gaze_queue_drops", "pump_shed_packets", "raw_nal_drops", "io_failures"];

impl RecordingIntegrity {
    pub fn complete(&self) -> bool {
        self.journal_complete && self.consumer_complete && self.devices.iter().all(|d| d.complete)
    }

    /// One sentence per incomplete part: per device `{label}: {causes}`, then journal causes, then
    /// lost consumer rows. Empty exactly when [`Self::complete`]. Clients show these, never
    /// re-derive.
    pub fn problems(&self) -> Vec<String> {
        let mut lines = self.device_problems();
        lines.extend(self.recording_problems());
        lines
    }

    /// The per-device part of [`Self::problems`]: `{label}: {causes}` per incomplete device.
    pub fn device_problems(&self) -> Vec<String> {
        self.devices.iter().filter(|d| !d.complete).map(|d| d.problem(&d.label)).collect()
    }

    /// The recording-wide part of [`Self::problems`]: journal causes, then lost consumer rows.
    pub fn recording_problems(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if !self.journal_complete {
            let before = lines.len();
            let n = self.journal_io_failures;
            if n > 0 {
                lines.push(format!("journal: {} row{} not written", group_digits(n), plural(n)));
            }
            if self.journal_truncated {
                lines.push("journal cut short when closing".to_string());
            }
            if lines.len() == before {
                lines.push("journal incomplete (see footer.json)".to_string());
            }
        }
        if !self.consumer_complete {
            lines.push("consumer rows (notes) lost".to_string());
        }
        lines
    }

    /// Every key the writer puts there is required: a footer missing one reads as unknown (`None`),
    /// never complete (`device_id` too: a guessed id would pin a line on the wrong wearer). Missing `label` is `device <id>`.
    pub fn from_footer(footer: &Value) -> Option<Self> {
        let totals = footer.get("totals")?;
        let journal_complete = totals.get("journal_complete")?.as_bool()?;
        let consumer_complete = totals.get("consumer_complete")?.as_bool()?;
        let mut devices = Vec::new();
        for entry in footer.get("devices")?.as_array()? {
            let integrity = entry.get("integrity")?;
            let complete = integrity.get("complete")?.as_bool()?;
            let count = |key: &str| integrity.get(key).and_then(Value::as_u64);
            let [overflow, gaze_queue, pump_shed, raw_nal, io_failures] = [
                count(DEVICE_COUNTERS[0])?,
                count(DEVICE_COUNTERS[1])?,
                count(DEVICE_COUNTERS[2])?,
                count(DEVICE_COUNTERS[3])?,
                count(DEVICE_COUNTERS[4])?,
            ];
            let truncated_streams = integrity
                .get("truncated_streams")?
                .as_array()?
                .iter()
                .filter_map(|s| s.as_str().map(String::from))
                .collect();
            let writer_panicked = integrity.get("writer_panicked")?.as_bool()?;
            let device_id = entry.get("device_id").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok())?;
            let label = entry
                .get("label")
                .and_then(Value::as_str)
                .filter(|l| !l.trim().is_empty())
                .map_or_else(|| format!("device {device_id}"), String::from);
            devices.push(DeviceIntegrity {
                device_id,
                label,
                complete,
                io_failures,
                truncated_streams,
                writer_panicked,
                lost_before_writing: lost_before_writing(overflow, gaze_queue, pump_shed, raw_nal),
            });
        }
        let journal_io_failures = totals.get("journal_io_failures")?.as_u64()?;
        let journal_truncated = totals.get("journal_truncated")?.as_bool()?;
        Some(Self { devices, journal_complete, journal_io_failures, journal_truncated, consumer_complete })
    }
}
