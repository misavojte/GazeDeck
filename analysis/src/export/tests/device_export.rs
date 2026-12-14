use super::fixtures::*;

use gazedeck_core::recording_format::Enveloped;
use gazedeck_core::recording_format::{GazeRow, JournalEvent};

use crate::wall_to_device::WallToDevice;

#[test]
fn a_recording_exports_end_to_end_with_journal_stamps_placed_by_the_clock_probe() {
    let dir = temp("recording");
    let manifest = write_recording(&dir);
    let out = dir.join("out");
    let (written, report) = export_to(&dir, &manifest, &out);
    let read = |name: &str| std::fs::read_to_string(out.join(name)).unwrap();
    assert_eq!((written.frames, written.gaze_rows, written.episodes, written.planes), (60, 5, 1, 1), "{:?}", written.warnings);
    assert!(written.warnings.is_empty(), "{:?}", written.warnings);
    for f in ["worldCamera.mp4", "frameTimestamps.tsv", "calibration.xml", "recording_info.json", "planes/Screen/plane_def.json", "planes/Screen/markerPositions.csv"] {
        assert!(out.join(f).exists(), "{f}");
    }

    assert_eq!(
        read("gaze.csv"),
        format!(
            "{}\n999.99,,,,,,1,none,,,,,,,,,-2,export-e,,,999.490000\n1000.1,Screen,100.000,50.000,0.250000,0.500000,1,bracketed,,10.500,11.250,,,,,,1,export-e,3.500,,999.600000\n1000.2,,,,,,0,none,,,,,,,,,1,export-e,,,999.700000\n1000.3,,,,,,1,none,lead,,,,,,,,-3,export-e,,,999.800000\n1001,Screen,-5.000,20.000,-0.100000,0.500000,1,held,,,,,,,,,1,export-e,,,1000.500000\n1001.8,Screen,10.000,20.000,0.250000,0.500000,1,held,,,,,,,,,1,export-e,,,1001.300000\n",
            crate::export::sample_csv::SAMPLE_CSV_HEADER
        )
    );
    assert_eq!(
        read("gazeData.tsv"),
        "timestamp\tframe_idx\tgaze_pos_vid_x\tgaze_pos_vid_y\n100.0000\t3\t800.0000\t300.0000\n200.0000\t6\tnan\tnan\n300.0000\t9\t800.0000\t300.0000\n1000.0000\t30\t800.0000\t300.0000\n1800.0000\t54\t800.0000\t300.0000\n"
    );
    assert_eq!(
        read("gazedeck_planeGaze_Screen.tsv"),
        "timestamp\tframe_idx\tgazePosPlane2D_vidPos_ray_x\tgazePosPlane2D_vidPos_ray_y\n100.0000\t3\t100.0000\t50.0000\n200.0000\t6\tnan\tnan\n300.0000\t9\tnan\tnan\n1000.0000\t30\t-5.0000\t20.0000\n1800.0000\t54\t10.0000\t20.0000\n"
    );

    assert_eq!(report["planes"][0]["plane_gaze_rows_with_point"], 3);
    let note = report["gazemapper"]["planes"].as_str().unwrap();
    assert!(note.contains("projected onto that surface, not that it was looked at") && note.contains("the one surface rank chose"), "{note}");

    // Host 1000.0 / 1000.5 / 1001.0 is device 1000.5 / 1001.0 / 1001.5: 500 / 1000 / 1500 ms, frames 15 / 30 / 45.
    assert_eq!(read("coding.tsv"), "event\tstart_frame\tend_frame\nValidate\t15\t30\nSync ET Data\t30\t45\n");
    assert_eq!(report["clock"]["source"], "two_way_probe");
    let info: serde_json::Value = serde_json::from_str(&read("recording_info.json")).unwrap();
    assert_eq!(info["participant"], "export-e");
    assert_eq!(report["schema"], crate::export::export_report::EXPORT_REPORT_SCHEMA);
    assert_eq!(report["participant"], "export-e");
    let lag = &report["scene_lag"];
    let points: Vec<(f64, f64)> = lag["in_force"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| (l["from_timestamp_ms"].as_f64().unwrap(), l["lag_ms"].as_f64().unwrap()))
        .collect();
    assert_eq!(points.len(), 2);
    assert!((points[0].0 + 100.0).abs() < 1e-6 && points[0].1 == 0.0, "{points:?}");
    assert!((points[1].0 - 1600.0).abs() < 1e-6 && points[1].1 == 30.0, "{points:?}");
    assert_eq!(lag["measured"], serde_json::json!([{"episode_id": "ep", "lag_ms": 30.0, "ci_low_ms": 25.0, "ci_high_ms": 35.0}]));
    assert_eq!(report["t0_device_s"], 1000.0);
    assert_eq!(report["calibration"]["written"], true);

    // A calibration for another frame size: no calibration.xml, gaze in the video's pixels.
    let mut other = manifest.clone();
    other["devices"][0]["calibration"]["scene_camera_width_px"] = 1280.into();
    other["devices"][0]["calibration"]["scene_camera_height_px"] = 960.into();
    let out2 = dir.join("out2");
    let (written, report) = export_to(&dir, &other, &out2);
    assert!(!out2.join("calibration.xml").exists());
    assert!(written.warnings.iter().any(|w| w.contains("1600x1200 but the calibration is for 1280x960")), "{:?}", written.warnings);
    assert_eq!(report["calibration"]["written"], false);
    assert!(std::fs::read_to_string(out2.join("gazeData.tsv")).unwrap().contains("100.0000\t3\t800.0000\t300.0000\n"));

    // No probe: the gaze arrival pairs place the episode 75 ms early (425 / 925 / 1425 ms: frames 13 / 28 / 43), and the operator is told.
    std::fs::remove_file(dir.join("devices").join("cam-1").join(gazedeck_core::recording_format::CLOCK_PROBE_FILE)).unwrap();
    let out3 = dir.join("out3");
    let (written, report) = export_to(&dir, &manifest, &out3);
    assert_eq!(
        std::fs::read_to_string(out3.join("coding.tsv")).unwrap(),
        "event\tstart_frame\tend_frame\nValidate\t13\t28\nSync ET Data\t28\t43\n"
    );
    assert_eq!(report["clock"]["source"], "gaze_arrival");
    assert!(written.warnings.iter().any(|w| w.contains("no clock probe")), "{:?}", written.warnings);

    // Two surfaces whose names differ only by case: two folders on a disk that ignores case too.
    let mut twin = manifest.clone();
    let mut second = twin["devices"][0]["surfaces"][0].clone();
    second["id"] = 1.into();
    second["name"] = "screen".into();
    twin["devices"][0]["surfaces"].as_array_mut().unwrap().push(second);
    std::fs::write(dir.join("manifest.json"), twin.to_string()).unwrap();
    let out4 = dir.join("out4");
    let (written, report) = export_to(&dir, &twin, &out4);
    assert_eq!(written.planes, 2, "{:?}", written.warnings);
    let folders: Vec<&str> = report["planes"].as_array().unwrap().iter().map(|p| p["folder"].as_str().unwrap()).collect();
    assert_eq!(folders, ["Screen", "screen_1"]);
    assert!(out4.join("planes").join("screen_1").join("plane_def.json").exists());
    std::fs::remove_dir_all(dir).ok();
}

/// The device export both clients reach, over a video with an unindexed fragment at byte 0 and one before a splice.
#[test]
fn a_fragmented_recording_exports_through_the_device_path_with_its_splice_counted() {
    let dir = temp("recording");
    let manifest = write_recording(&dir);
    let dev = dir.join("devices").join("cam-1");
    let (bytes, rows) = fragmented(60, &[0, 30], Some(20));
    assert_eq!((rows[0].offset, rows[0].gap_before), (7, false));
    write_index(&dev, &bytes, &rows);

    let out = dir.join("out");
    let (written, report) = export_to(&dir, &manifest, &out);
    let kept: Vec<usize> = (0..20).chain(30..60).collect();
    assert_eq!(written.frames, kept.len());
    let file = std::fs::read(out.join("worldCamera.mp4")).unwrap();
    let (samples, _) = mp4_samples(&file);
    let want: Vec<Vec<u8>> = kept.iter().map(|&i| length_prefixed(&bytes, &rows[i])).collect();
    assert_eq!(samples, want.iter().map(Vec::as_slice).collect::<Vec<_>>(), "sample k = kept row k's indexed bytes");
    assert_no_fragment(&samples);

    let t0 = rows[0].device_ts.secs();
    let tsv: String = kept
        .iter()
        .enumerate()
        .map(|(k, &i)| format!("{k}\t{:.4}\n", (rows[i].device_ts.secs() - t0) * 1000.0))
        .collect();
    assert_eq!(std::fs::read_to_string(out.join("frameTimestamps.tsv")).unwrap(), format!("frame_idx\ttimestamp\n{tsv}"));
    let counts = &report["counts"];
    assert_eq!(
        (counts["splices"].as_u64(), counts["frames_dropped_after_gaps"].as_u64(), counts["frames_dropped_after_bad_stamps"].as_u64()),
        (Some(1), Some(10), Some(0))
    );
    assert!(
        written.warnings.iter().any(|w| w.contains("1 gap(s) from network or recording loss (10 frame(s) left out)")),
        "{:?}",
        written.warnings
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn without_an_in_force_row_the_lag_timeline_starts_at_zero_from_the_recording_start() {
    let gazes: Vec<Enveloped<GazeRow>> = (0..10)
        .map(|i| {
            let d = 100.0 + f64::from(i) * 0.1;
            gaze(&format!(r#"{{"device_ts":{d},"x_px":1.0,"y_px":1.0,"raw_x_norm":0.5,"raw_y_norm":0.5,"dropped_by_freshness":false}}"#), d + 0.5)
        })
        .collect();
    let j = journal(vec![
        (100.9, JournalEvent::SceneLagApplied { device_id: 0, episode_id: "a".into(), lag_ms: 40.0, ci_low_ms: 30.0, ci_high_ms: 50.0 }),
        (101.0, JournalEvent::SceneLagApplied { device_id: 1, episode_id: "b".into(), lag_ms: 10.0, ci_low_ms: 5.0, ci_high_ms: 15.0 }),
    ]);
    let lag = crate::export::device_export::scene_lag(&j, 0, &WallToDevice::new(&[], &gazes), 100.0);
    let points: Vec<(Option<f64>, f64)> = lag.in_force.iter().map(|l| (l.from_timestamp_ms.map(f64::round), l.lag_ms)).collect();
    assert_eq!(points, [(None, 0.0), (Some(400.0), 40.0)], "the other device's row is not this one's");
    assert_eq!(lag.measured.iter().map(|m| (m.episode_id.as_str(), m.ci_low_ms)).collect::<Vec<_>>(), [("a", Some(30.0))]);
}


/// A labelled session's participant is its label in recording_info.json, gazedeck_export.json and the last column of every gaze.csv row; the key set glassesTools loads is unchanged.
#[test]
fn export_names_the_labelled_participant() {
    let dir = temp("participant");
    let mut manifest = write_recording(&dir);
    manifest["label"] = "P14".into();
    std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
    let out = dir.join("out");
    let (_, report) = export_to(&dir, &manifest, &out);
    let info: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("recording_info.json")).unwrap()).unwrap();
    assert_eq!(info["participant"], "P14");
    assert_eq!(info.as_object().unwrap().len(), 14, "glassesTools' Recording keys only");
    assert_eq!(report["schema"], crate::export::export_report::EXPORT_REPORT_SCHEMA);
    assert_eq!(report["participant"], "P14");
    let gaze = std::fs::read_to_string(out.join("gaze.csv")).unwrap();
    assert!(gaze.lines().count() > 1);
    for fields in records(&gaze).into_iter().skip(1) {
        assert_eq!(fields[fields.len() - 4], "P14", "{fields:?}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

