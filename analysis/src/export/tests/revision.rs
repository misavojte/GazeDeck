use super::fixtures::*;

/// Each device folder's gazedeck_export.json names the export rules that wrote it.
#[test]
fn export_report_carries_the_export_revision() {
    let dir = temp("revision");
    let manifest = write_recording(&dir);
    let out = dir.join("out");
    let (_, report) = export_to(&dir, &manifest, &out);
    assert_eq!(report["analysis_revision"], crate::provenance::EXPORT_REVISION);
    assert_eq!(report["analysis_revision"], 1);
    assert_eq!(report["schema"], crate::export::export_report::EXPORT_REPORT_SCHEMA);
    assert_eq!(report["schema"], 1);
    // Shares `WallToDevice` with the export: its `Validation n` windows move together.
    assert_eq!(crate::provenance::FIXATIONS_REVISION, 1);
    std::fs::remove_dir_all(&dir).ok();
}

/// Data files gazeMapper and scripts read (tables, plane files, `coding.tsv`, `calibration.xml`, the numbers in `gazedeck_export.json`) are pinned beside the export revision: a change to their columns, rows or values must edit this tuple and bump `EXPORT_REVISION`. Sidecar prose (notes, reasons, warnings, `not_contained`), the `quality` snapshot, stamps and paths, and the mp4 are not pinned.
#[test]
fn the_export_data_files_move_with_the_export_revision() {
    let dir = temp("revision-pin");
    let manifest = write_recording(&dir);
    let out = dir.join("out");
    export_to(&dir, &manifest, &out);
    let name = dir.file_name().unwrap().to_string_lossy().to_string();
    let read = |file: &str| {
        let text = std::fs::read_to_string(out.join(file)).unwrap();
        // recording_info writes source_directory with forward slashes on every OS; without
        // that spelling the Windows temp path (user name and all) entered the hash.
        text.replace(&dir.display().to_string(), "<DIR>")
            .replace(&dir.display().to_string().replace('\\', "\\\\"), "<DIR>")
            .replace(&dir.display().to_string().replace('\\', "/"), "<DIR>")
            .replace(&name, "<NAME>")
            .replace("\r\n", "\n")
    };
    let header = |file: &str| read(file).lines().next().unwrap_or("").to_string();
    let info: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&read(crate::export::device_export::RECORDING_INFO_FILE)).unwrap();
    let mut keys: Vec<&str> = info.keys().map(String::as_str).collect();
    keys.sort_unstable();
    // The build's version moves with every release, not with the rules.
    let info_values: Vec<String> = keys.iter().filter(|k| **k != "recording_software_version").map(|k| format!("{k}={}", info[*k])).collect();
    let mut bytes = Vec::new();
    let mut plane_files: Vec<String> = std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).filter(|n| n.starts_with("gazedeck_planeGaze_") && n.ends_with(".tsv")).collect();
    plane_files.sort_unstable();
    assert_eq!(plane_files, ["gazedeck_planeGaze_Screen.tsv"]);
    let mut files: Vec<&str> = vec![crate::export::NOTES_CSV_FILE, crate::export::battery_csv::BATTERY_CSV_FILE, crate::export::device_export::SAMPLE_CSV_FILE, crate::export::device_export::GAZE_DATA_FILE, crate::export::device_export::FRAME_TIMESTAMPS_FILE];
    files.extend(plane_files.iter().map(String::as_str));
    let plane_def = "planes/Screen/plane_def.json".to_string();
    let markers = format!("planes/Screen/{}", crate::export::plane_definition::MARKER_FILE);
    files.extend([crate::export::device_export::CODING_FILE, crate::export::device_export::CALIBRATION_FILE, plane_def.as_str(), markers.as_str()]);
    for file in files {
        bytes.extend(read(file).into_bytes());
    }
    bytes.extend(info_values.join("\n").into_bytes());
    let report: serde_json::Value = serde_json::from_str(&read(crate::export::REPORT_FILE)).unwrap();
    for key in ["counts", "planes", "episodes", "scene_lag", "calibration", "clock"] {
        bytes.extend(data_values(&report[key]).to_string().into_bytes());
    }
    let hash = format!("{:016x}", bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)));
    assert_eq!(
        (crate::provenance::EXPORT_REVISION, header(crate::export::NOTES_CSV_FILE), header(crate::export::battery_csv::BATTERY_CSV_FILE), header(crate::export::device_export::SAMPLE_CSV_FILE), header(crate::export::device_export::GAZE_DATA_FILE), keys.join(","), hash),
        (
            1,
            "participant,time_s,clock,wall_ts,peer,raw".to_string(),
            "timestamp_ms,wall_ts,level_pct,charging,age_s".to_string(),
            "time_s,surface,x_mm,y_mm,x_norm,y_norm,valid,anchor,refusal,eyelid_aperture_left_mm,eyelid_aperture_right_mm,eye_h_deg,eye_v_deg,m_xx,m_xy,m_yy,surface_status,participant,pupil_diameter_left_mm,pupil_diameter_right_mm,host_s".to_string(),
            "timestamp	frame_idx	gaze_pos_vid_x	gaze_pos_vid_y".to_string(),
            "duration,eye_tracker,eye_tracker_name,firmware_version,glasses_serial,name,participant,project,recording_software_version,recording_unit_serial,scene_camera_serial,scene_video_file,source_directory,start_time".to_string(),
            "26d10e0053d84d95".to_string(),
        ),
        "an export data file moved: bump EXPORT_REVISION (provenance.rs), then update this tuple"
    );
    // After the hash: a legitimate clock rename fails on the hash first, then updates this guard too.
    let notes = read(crate::export::NOTES_CSV_FILE);
    assert!(notes.lines().count() == 3 && notes.contains(",two_way_probe,") && notes.contains("\"\""), "the pin covers probe-placed, quoted note rows: {notes}");
    std::fs::remove_dir_all(&dir).ok();
}

/// `v` without its prose keys (`note`, `reason`): a wording change is no rule change.
fn data_values(v: &serde_json::Value) -> serde_json::Value {
    match v {
        serde_json::Value::Object(o) => o.iter().filter(|(k, _)| *k != "note" && *k != "reason").map(|(k, x)| (k.clone(), data_values(x))).collect(),
        serde_json::Value::Array(a) => a.iter().map(data_values).collect(),
        other => other.clone(),
    }
}

