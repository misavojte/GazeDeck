use super::fixtures::*;
use crate::export::battery_csv::BATTERY_CSV_HEADER;
use crate::export::{DeviceExport, DeviceExportRequest};
use crate::recorded_session::RecordedSession;
use serde_json::json;

/// Each device folder's battery.csv holds that device's `BatteryReading` rows in journal order, placed at the reading's instant; `gazedeck_export.json` names the last. A device without a reading gets the header alone and `last_battery` null.
#[test]
fn export_writes_battery_csv_from_journal() {
    let dir = temp("battery");
    let mut manifest = write_recording(&dir);
    let cam1 = dir.join("devices").join("cam-1");
    let first = manifest["devices"][0].clone();
    for (id, name) in [(4, "cam-2"), (5, "cam-3")] {
        let dev = dir.join("devices").join(name);
        std::fs::create_dir_all(&dev).unwrap();
        for f in std::fs::read_dir(&cam1).unwrap() {
            let f = f.unwrap();
            std::fs::copy(f.path(), dev.join(f.file_name())).unwrap();
        }
        let mut entry = first.clone();
        entry["device_id"] = id.into();
        entry["label"] = format!("Cam {id}").into();
        entry["directory"] = name.into();
        manifest["devices"].as_array_mut().unwrap().push(entry);
    }
    std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
    let battery = |device_id: u32, level: u8, charging: Option<bool>, age: u64| {
        json!({"type": "BatteryReading", "device_id": device_id, "level_pct": level, "charging": charging, "age_s": age})
    };
    // Neon (3) says nothing about charging; the other (4) charges. The first row was read 20 s before it was written.
    let journal: Vec<serde_json::Value> = [
        (1021.0, battery(3, 80, None, 20)),
        (1001.1, battery(4, 60, Some(true), 0)),
        (1001.5, battery(3, 79, None, 0)),
        (1002.0, battery(4, 61, Some(true), 0)),
        (1002.5, battery(3, 78, None, 0)),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (wall, e))| with(e, json!({"seq": i, "wall_ts": wall})))
    .collect();
    write_zst(&dir.join(gazedeck_core::recording_format::JOURNAL_FILE), &journal);

    let session = RecordedSession::open(&dir).unwrap();
    assert_eq!(session.devices().len(), 3);
    for device in session.devices() {
        let out = dir.join("out").join(device.directory());
        let req = DeviceExportRequest {
            session: &session,
            manifest: &manifest,
            device,
            out_dir: &out,
            eye_tracker_name: "GazeDeck Test",
            episodes: &[],
            not_contained: &[],
            quality: None,
            notes: &crate::export::NotesCsv::default(),
        };
        DeviceExport::write(&req).unwrap();
        let report: serde_json::Value = serde_json::from_slice(&std::fs::read(out.join("gazedeck_export.json")).unwrap()).unwrap();
        let path = out.join("battery.csv");
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().next(), Some(BATTERY_CSV_HEADER));
        let rows: Vec<Vec<String>> = records(&std::fs::read_to_string(&path).unwrap()).into_iter().skip(1).collect();
        let cells = |r: &Vec<String>| r[1..].to_vec();
        let t0 = report["t0_device_s"].as_f64().unwrap();
        match device.device_id() {
            3 => {
                assert_eq!(
                    rows.iter().map(cells).collect::<Vec<_>>(),
                    [["1021", "80", "", "20"], ["1001.5", "79", "", "0"], ["1002.5", "78", "", "0"]],
                    "own rows only, journal order, charging empty when the tracker does not say"
                );
                let want = (device.wall_to_device().device_at(1021.0 - 20.0).unwrap() - t0) * 1000.0;
                let got: f64 = rows[0][0].parse().unwrap();
                assert!((got - want).abs() < 1.0, "reading instant, not write time: {got} vs {want}");
                assert_eq!(report["last_battery"], json!({"wall_ts": 1002.5, "level_pct": 78, "charging": null, "age_s": 0}));
            }
            4 => {
                assert_eq!(rows.iter().map(cells).collect::<Vec<_>>(), [["1001.1", "60", "true", "0"], ["1002", "61", "true", "0"]]);
                assert_eq!(report["last_battery"], json!({"wall_ts": 1002.0, "level_pct": 61, "charging": true, "age_s": 0}));
            }
            _ => {
                assert!(rows.is_empty(), "{rows:?}");
                assert!(report["last_battery"].is_null());
            }
        }
    }
    std::fs::remove_dir_all(&dir).ok();
}
