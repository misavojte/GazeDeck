//! `ListedDevice`: one device of a listed recording with its last tracker battery reading, so a lost tail can be told from a flat battery without opening the journal.


use serde::Serialize;
use serde_json::Value;

use gazedeck_analysis::battery_row::BatteryRow;
use gazedeck_analysis::recorded_session::JournalRow;
use gazedeck_analysis::AnalysisError;

use super::listing::manifest_device_name;

/// A journal that does not parse: no reading can be told apart from a lost one.
pub(crate) const JOURNAL_UNREADABLE: &str = "journal.jsonl.zst is unreadable: battery readings unknown.";

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ListedDevice {
    pub device_id: u32,
    /// The device's one name (label, else model and hardware id).
    pub label: String,
    /// The device's last `BatteryReading` journal row. `None` when the journal holds none
    /// (`journal_complete` false: lost with the journal's tail), when the journal is unreadable
    /// (named in `problems`) or when the format is refused (journal not read).
    pub last_battery: Option<LastBattery>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct LastBattery {
    #[serde(flatten)]
    pub reading: BatteryRow,
    /// Footer `stopped_at` minus the reading's instant (`wall_ts - age_s`), seconds; `None` when not closed.
    pub age_at_stop_s: Option<f64>,
}

/// What the journal says of a recording's devices.
pub(crate) struct ListedDevices {
    pub devices: Vec<ListedDevice>,
    /// `read_jsonl_zst`'s `complete`; `None` when the journal was not read or is unreadable.
    pub journal_complete: Option<bool>,
    /// [`JOURNAL_UNREADABLE`] and the read error when it is.
    pub problem: Option<String>,
}

impl ListedDevice {
    /// `manifest_devices`: the manifest's `devices`. `journal`: decoded by the listing; `None` when not read (refused format). `stopped_at`: footer, Unix seconds.
    pub(crate) fn of_recording(
        manifest_devices: &[Value],
        journal: Option<&Result<(Vec<JournalRow>, bool), AnalysisError>>,
        stopped_at: Option<f64>,
    ) -> ListedDevices {
        let mut devices: Vec<Self> = manifest_devices
            .iter()
            .filter_map(|d| {
                let device_id = manifest_device_id(d)?;
                Some(Self { device_id, label: manifest_device_name(d), last_battery: None })
            })
            .collect();
        let Some(journal) = journal else {
            return ListedDevices { devices, journal_complete: None, problem: None };
        };
        match journal {
            Ok((journal, complete)) => {
                for d in &mut devices {
                    d.last_battery = BatteryRow::of_device(journal, d.device_id)
                        .pop()
                        .map(|r| LastBattery { age_at_stop_s: stopped_at.map(|s| s - r.read_at()), reading: r });
                }
                ListedDevices { devices, journal_complete: Some(*complete), problem: None }
            }
            Err(e) => {
                // The cause alone: the sentence names the file, and a path makes the listing machine-specific.
                let cause = std::error::Error::source(e).map_or_else(|| e.to_string(), ToString::to_string);
                ListedDevices { devices, journal_complete: None, problem: Some(format!("{JOURNAL_UNREADABLE} {cause}")) }
            }
        }
    }
}

/// A manifest device's u32 id; `None` when absent or out of range. The one parse listing and study export share.
pub(crate) fn manifest_device_id(d: &Value) -> Option<u32> {
    u32::try_from(d.get("device_id")?.as_u64()?).ok()
}
