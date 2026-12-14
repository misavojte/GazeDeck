use std::path::Path;

use serde_json::json;

use super::fixtures::*;
use crate::export::{DeviceExport, DeviceExportRequest, NotesCsv, NOTES_BUNDLE_HEADER, NOTES_CSV_FILE, NOTES_CSV_HEADER};
use crate::recorded_session::RecordedSession;
use crate::wall_to_device::WallToDevice;
use gazedeck_core::clock::DeviceTime;
use gazedeck_core::recording_format::{CLOCK_PROBE_FILE, CONSUMER_FILE};

fn notes_of(out: &Path) -> Vec<Vec<String>> {
    let text = std::fs::read_to_string(out.join(NOTES_CSV_FILE)).unwrap();
    assert_eq!(text.lines().next(), Some(NOTES_CSV_HEADER));
    records(&text)[1..].to_vec()
}

/// Lines written as given, compressed: a cut-short tail or a corrupt row as the recorder can leave them.
fn write_lines(path: &Path, lines: &[String]) {
    use std::io::Write as _;
    let mut enc = zstd::stream::write::Encoder::new(std::fs::File::create(path).unwrap(), 3).unwrap();
    for l in lines {
        writeln!(enc, "{l}").unwrap();
    }
    enc.finish().unwrap();
}

/// `write_recording` with a second device (id 4, `cam-2`), a copy of the first.
fn two_devices(dir: &Path) -> serde_json::Value {
    let mut manifest = write_recording(dir);
    let (cam1, cam2) = (dir.join("devices").join("cam-1"), dir.join("devices").join("cam-2"));
    std::fs::create_dir_all(&cam2).unwrap();
    for f in std::fs::read_dir(&cam1).unwrap() {
        let f = f.unwrap();
        std::fs::copy(f.path(), cam2.join(f.file_name())).unwrap();
    }
    let mut entry = manifest["devices"][0].clone();
    entry["device_id"] = 4.into();
    entry["label"] = "Cam 4".into();
    entry["directory"] = "cam-2".into();
    manifest["devices"].as_array_mut().unwrap().push(entry);
    std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
    manifest
}

/// Every device exported into `out/<device>`, the notes read once as the app does; all warnings in device order.
fn export_all(dir: &Path, manifest: &serde_json::Value, out: &Path) -> Vec<String> {
    let session = RecordedSession::open(dir).unwrap();
    let notes = NotesCsv::read(dir);
    let mut warnings = Vec::new();
    for device in session.devices() {
        let req = DeviceExportRequest {
            session: &session,
            manifest,
            device,
            out_dir: &out.join(device.directory()),
            eye_tracker_name: "GazeDeck Test",
            episodes: &[],
            not_contained: &[],
            quality: None,
            notes: &notes,
        };
        warnings.extend(DeviceExport::write(&req).unwrap().warnings);
    }
    warnings
}

/// time_s = `WallToDevice::device_at(wall_ts)` on the device's clock, `clock` names what placed it; a note no clock places is listed with empty time and clock; a row without raw is listed with raw empty. Without a probe the notes are placed by gaze arrival and one clock sentence names them.
#[test]
fn notes_csv_places_each_note_on_the_device_clock() {
    let dir = temp("notes-clock");
    let manifest = write_recording(&dir);
    let stored = [json!({"trial": 12, "event": "onset, a \"quoted\" text"}), serde_json::Value::Null, json!({"trial": 13})];
    let rows = vec![
        note(0, 1000.5, stored[0].clone()),
        echo(1, 1000.55, 1001.0),
        note(2, 1000.75, stored[1].clone()),
        json!({"seq": 3, "wall_ts": 1000.8, "kind": "pong", "peer": "127.0.0.1:5000", "device_id": null, "device_ts": null, "recv_ms_k": null, "done_ms_k": null, "rtt_ms": 3.0, "raw": null}),
        note(4, 1001.25, stored[2].clone()),
    ];
    write_zst(&dir.join(CONSUMER_FILE), &rows);
    let notes = NotesCsv::read(&dir);
    assert_eq!(notes.problem(), None, "the fixture reads as written");
    assert!(!notes.is_empty());
    let walls = [1000.5, 1000.75, 1001.25];

    for (with_probe, source) in [(true, "two_way_probe"), (false, "gaze_arrival")] {
        if !with_probe {
            std::fs::remove_file(dir.join("devices").join("cam-1").join(CLOCK_PROBE_FILE)).unwrap();
        }
        let out = dir.join(format!("out-{with_probe}"));
        let (written, _) = export_to(&dir, &manifest, &out);
        let session = RecordedSession::open(&dir).unwrap();
        let clock = session.devices()[0].wall_to_device();
        let got = notes_of(&out);
        assert_eq!(got.len(), 3, "notes only, echo and pong skipped: {got:?}");
        let gaze = records(&std::fs::read_to_string(out.join("gaze.csv")).unwrap());
        let participant = &gaze[1][gaze[0].iter().position(|h| h == "participant").unwrap()];
        let placed: Vec<(f64, _)> = notes.clocks(&clock).map(Option::unwrap).collect();
        for (((row, wall), raw), (d, _)) in got.iter().zip(walls).zip(&stored).zip(&placed) {
            assert_eq!(*d, clock.device_at(wall).unwrap(), "clocks yields the device time");
            assert_eq!(&row[0], participant);
            assert_eq!(row[1], DeviceTime(clock.device_at(wall).unwrap()).to_string(), "{row:?}");
            assert_eq!(row[2], source, "{row:?}");
            assert_eq!(row[3], wall.to_string());
            assert_eq!(row[4], "127.0.0.1:5000");
            if raw.is_null() {
                assert_eq!(row[5], "", "no raw: listed, raw empty");
            } else {
                assert_eq!(&serde_json::from_str::<serde_json::Value>(&row[5]).unwrap(), raw);
            }
        }
        if with_probe {
            assert!((got[0][1].parse::<f64>().unwrap() - 1001.0).abs() < 1e-3, "probe offset 0.5 s: {:?}", got[0]);
            assert!(!written.warnings.iter().any(|w| w.contains("notes")), "{:?}", written.warnings);
        } else {
            let clock_sentences: Vec<&String> = written.warnings.iter().filter(|w| w.contains("arrival times")).collect();
            assert_eq!(clock_sentences.len(), 1, "{:?}", written.warnings);
            assert!(clock_sentences[0].contains("notes"), "{}", clock_sentences[0]);
        }
    }

    std::fs::remove_dir_all(&dir).ok();
}

/// Bundle rows: no clock places a note (no probe, no gaze rows) -> empty time_s and timestamp even with an origin; placed but origin `None` (device without gaze rows) -> time_s kept, timestamp empty; recording always filled; placed with origin -> the fixations.csv expression.
#[test]
fn bundle_rows_without_origin_leave_timestamp_empty() {
    let dir = temp("notes-bundle-rows");
    write_recording(&dir);
    write_zst(&dir.join(CONSUMER_FILE), &[note(0, 1000.5, json!({"trial": 1})), note(1, 1001.25, json!({"trial": 2}))]);
    let notes = NotesCsv::read(&dir);
    let parse = |body: String| {
        let recs = records(&format!("{NOTES_BUNDLE_HEADER}\n{body}"));
        assert_eq!(recs.len(), 3, "{recs:?}");
        assert!(recs[1..].iter().all(|r| r.len() == 8), "{recs:?}");
        (body, recs)
    };

    let (body, unplaced) = parse(notes.bundle_rows("P01", "r", Some(1000.0), &WallToDevice::new(&[], &[])));
    for row in &unplaced[1..] {
        assert_eq!((row[0].as_str(), row[1].as_str(), row[2].as_str(), row[6].as_str(), row[7].as_str()), ("P01", "", "", "r", ""), "{row:?}");
    }
    assert!(body.lines().all(|l| l.ends_with(",r,")), "{body}");

    let session = RecordedSession::open(&dir).unwrap();
    let clock = session.devices()[0].wall_to_device();
    let (body, no_origin) = parse(notes.bundle_rows("P01", "r", None, &clock));
    for row in &no_origin[1..] {
        assert!(!row[1].is_empty(), "placed: {row:?}");
        assert_eq!((row[6].as_str(), row[7].as_str()), ("r", ""), "{row:?}");
    }
    assert!(body.lines().all(|l| l.ends_with(",r,")), "{body}");

    let (_, based) = parse(notes.bundle_rows("P01", "r", Some(1000.0), &clock));
    for row in &based[1..] {
        let d: f64 = row[1].parse().unwrap();
        assert_eq!(row[7], format!("{:.1}", (d - 1000.0) * 1000.0), "{row:?}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// No consumer file or no notes: header only, no warning. Cut short: notes before the cut plus one warning counting kept notes. Corrupt: no notes.csv (an earlier one removed), one warning, rest exported. One warning per export over two devices.
#[test]
fn notes_csv_cut_short_or_unreadable_warns() {
    let dir = temp("notes-cut");
    let manifest = two_devices(&dir);
    let consumer = dir.join(CONSUMER_FILE);
    let devices = ["cam-1", "cam-2"];
    let notes_warnings = |w: &[String]| w.iter().filter(|s| s.contains(CONSUMER_FILE) || s.contains(NOTES_CSV_FILE)).cloned().collect::<Vec<_>>();

    std::fs::remove_file(&consumer).unwrap();
    let out = dir.join("none");
    let warnings = export_all(&dir, &manifest, &out);
    assert!(warnings.is_empty(), "{warnings:?}");
    for d in devices {
        assert!(notes_of(&out.join(d)).is_empty());
    }

    write_zst(&consumer, &[echo(0, 1000.5, 1001.0), echo(1, 1000.6, 1001.1)]);
    let out = dir.join("echoes");
    let warnings = export_all(&dir, &manifest, &out);
    assert!(warnings.is_empty(), "{warnings:?}");
    for d in devices {
        assert!(notes_of(&out.join(d)).is_empty());
    }

    // 2 notes kept among 5 rows, then a final row cut mid-write.
    let rows: Vec<String> = [note(0, 1000.5, json!({"trial": 1})), echo(1, 1000.55, 1001.0), echo(2, 1000.6, 1001.1), note(3, 1000.7, json!({"trial": 2})), echo(4, 1000.8, 1001.3)]
        .iter()
        .map(ToString::to_string)
        .chain(std::iter::once("{\"seq\":5,\"wall_ts\":1000.9,\"kind\":\"no".to_string()))
        .collect();
    write_lines(&consumer, &rows);
    let out = dir.join("cut");
    let warnings = notes_warnings(&export_all(&dir, &manifest, &out));
    assert_eq!(warnings.len(), 1, "once per export: {warnings:?}");
    assert!(warnings[0].contains(CONSUMER_FILE) && warnings[0].contains("after 2 notes"), "{}", warnings[0]);
    for d in devices {
        let got = notes_of(&out.join(d));
        assert_eq!(got.iter().map(|r| r[5].as_str()).collect::<Vec<_>>(), ["{\"trial\":1}", "{\"trial\":2}"], "{d}");
    }

    // A corrupt row with valid rows after it; exported over the cut export's folders.
    write_lines(&consumer, &[note(0, 1000.5, json!({"trial": 1})).to_string(), "{not json".into(), note(2, 1000.7, json!({"trial": 2})).to_string()]);
    let warnings = notes_warnings(&export_all(&dir, &manifest, &out));
    assert_eq!(warnings.len(), 1, "once per export: {warnings:?}");
    assert!(warnings[0].contains("none of its notes are exported"), "{}", warnings[0]);
    for d in devices {
        assert!(!out.join(d).join(NOTES_CSV_FILE).exists(), "{d}: no stale notes.csv");
        assert!(out.join(d).join("gaze.csv").exists(), "{d}: rest exported");
    }
    std::fs::remove_dir_all(&dir).ok();
}
