//! `FooterFile`: footer.json's per-device blocks as analysis reads them. Each field is read on its own: a malformed entry, field or sample leaves the rest readable.

use std::path::Path;

use serde_json::Value;

use super::FOOTER_FILE;

/// footer.json's `devices[]`, entries kept raw so one bad entry voids nothing else.
pub struct FooterFile {
    devices: Vec<Value>,
}

/// A device's footer `gaze_payload_bytes`: the distinct gaze payload lengths received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GazePayloadBytes {
    /// No footer.json, or not JSON: the recording did not close.
    NoFooter,
    /// footer.json has no entry for the device, or its entry lacks a readable `gaze_payload_bytes`.
    NotInFooter,
    Sent(Vec<u32>),
}

/// A device's footer `time_echo` block: two-way clock-probe batches.
#[derive(Debug, Clone, PartialEq)]
pub struct FooterTimeEcho {
    pub method: Option<String>,
    pub samples: Vec<FooterTimeEchoSample>,
}

/// One batch; a field of the wrong type reads `None`, the others stand.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FooterTimeEchoSample {
    pub host_s: Option<f64>,
    pub offset_ms_min_rtt: Option<f64>,
    pub rtt_ms_min: Option<f64>,
    pub n: Option<u64>,
}

impl FooterFile {
    /// `None`: no footer.json, unreadable or not JSON. A footer without `devices` reads as one with none.
    #[must_use]
    pub fn read(dir: &Path) -> Option<Self> {
        let bytes = std::fs::read(dir.join(FOOTER_FILE)).ok()?;
        let v: Value = serde_json::from_slice(&bytes).ok()?;
        let devices = v.get("devices").and_then(Value::as_array).cloned().unwrap_or_default();
        Some(Self { devices })
    }

    fn entry(&self, device_id: u32) -> Option<&Value> {
        self.devices.iter().find(|d| d.get("device_id").and_then(Value::as_u64) == Some(u64::from(device_id)))
    }

    /// `footer`: [`Self::read`]'s answer, so a missing footer and a missing device read apart.
    #[must_use]
    pub fn gaze_payload_bytes(footer: Option<&Self>, device_id: u32) -> GazePayloadBytes {
        let Some(footer) = footer else { return GazePayloadBytes::NoFooter };
        footer
            .entry(device_id)
            .and_then(|d| d.get("gaze_payload_bytes")?.as_array()?.iter().map(|v| v.as_u64().and_then(|n| u32::try_from(n).ok())).collect())
            .map_or(GazePayloadBytes::NotInFooter, GazePayloadBytes::Sent)
    }

    /// `None` when the device or its `time_echo.samples` array is absent.
    #[must_use]
    pub fn time_echo(&self, device_id: u32) -> Option<FooterTimeEcho> {
        let block = self.entry(device_id)?.get("time_echo")?;
        let samples = block
            .get("samples")?
            .as_array()?
            .iter()
            .map(|s| FooterTimeEchoSample {
                host_s: s.get("host_s").and_then(Value::as_f64),
                offset_ms_min_rtt: s.get("offset_ms_min_rtt").and_then(Value::as_f64),
                rtt_ms_min: s.get("rtt_ms_min").and_then(Value::as_f64),
                n: s.get("n").and_then(Value::as_u64),
            })
            .collect();
        Some(FooterTimeEcho { method: block.get("method").and_then(Value::as_str).map(str::to_owned), samples })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn footer(v: &Value) -> (std::path::PathBuf, Option<FooterFile>) {
        let dir = std::env::temp_dir().join(format!("gazedeck-footer-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FOOTER_FILE), v.to_string()).unwrap();
        let f = FooterFile::read(&dir);
        (dir, f)
    }

    #[test]
    fn a_malformed_footer_device_entry_leaves_the_others_readable() {
        let (dir, f) = footer(&json!({"devices": [
            "not an object",
            {"device_id": "one", "gaze_payload_bytes": [1]},
            {"device_id": 1, "gaze_payload_bytes": [9, 65], "time_echo": {"method": "time_echo", "samples": [
                {"host_s": 10.0, "offset_ms_min_rtt": 2.0, "rtt_ms_min": 3.0, "n": 4},
                {"host_s": 11.0, "offset_ms_min_rtt": 2.5, "rtt_ms_min": 3.0, "n": "four"},
                {"host_s": "bad", "offset_ms_min_rtt": 1.0},
            ]}},
            {"device_id": 2, "gaze_payload_bytes": "garbage", "time_echo": {"samples": [{"host_s": 5.0, "offset_ms_min_rtt": 1.0}]}},
        ]}));
        let f = f.expect("footer reads");
        assert_eq!(FooterFile::gaze_payload_bytes(Some(&f), 1), GazePayloadBytes::Sent(vec![9, 65]), "bad sample and bad entries void nothing");
        let echo = f.time_echo(1).expect("device 1 time_echo");
        assert_eq!(echo.method.as_deref(), Some("time_echo"));
        assert_eq!(echo.samples.len(), 3);
        assert_eq!(echo.samples[0], FooterTimeEchoSample { host_s: Some(10.0), offset_ms_min_rtt: Some(2.0), rtt_ms_min: Some(3.0), n: Some(4) });
        assert_eq!(echo.samples[1].n, None, "a wrong-typed n voids only n");
        assert_eq!(echo.samples[1].offset_ms_min_rtt, Some(2.5));
        assert_eq!(echo.samples[2].host_s, None);
        assert_eq!(FooterFile::gaze_payload_bytes(Some(&f), 2), GazePayloadBytes::NotInFooter, "unreadable key");
        assert_eq!(f.time_echo(2).expect("device 2 time_echo stands beside a bad gaze_payload_bytes").samples.len(), 1);
        assert_eq!(FooterFile::gaze_payload_bytes(Some(&f), 7), GazePayloadBytes::NotInFooter, "device not listed");
        assert_eq!(FooterFile::gaze_payload_bytes(None, 1), GazePayloadBytes::NoFooter);
        std::fs::remove_file(dir.join(FOOTER_FILE)).unwrap();
        assert!(FooterFile::read(&dir).is_none(), "no footer.json");
        std::fs::remove_dir_all(&dir).ok();
    }
}
