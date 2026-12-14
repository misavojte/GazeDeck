use super::fixtures::*;

use gazedeck_core::recording_format::Enveloped;
use gazedeck_core::recording_format::{GazeRow, JournalEvent, TagLayoutSnapshot};
use gazedeck_core::validation::{EpisodeVerdict, NodBoundary};

use crate::export::calibration_xml::CalibrationXml;
use crate::export::coding_table::{CodingTable, EpisodeSpan};
use crate::export::gaze_table::GazeTable;
use crate::export::plane_definition::PlaneDefinition;
use crate::export::recording_info::RecordingInfo;
use crate::export::sample_csv::Anchor;
use crate::export::scene_frames::{SceneFrame, SceneFrames, TIMESCALE};
use crate::wall_to_device::WallToDevice;

#[test]
fn gaze_data_is_raw_video_pixels_from_t0_unique_and_nan_when_invalid() {
    let base = r#""x_px":1.0,"y_px":1.0,"dropped_by_freshness":false"#;
    let gazes = vec![
        gaze(&format!(r#"{{"device_ts":9.999,"raw_x_norm":0.5,"raw_y_norm":0.5,{base}}}"#), 0.0),
        gaze(&format!(r#"{{"device_ts":10.0,"raw_x_norm":0.5,"raw_y_norm":0.25,"valid":true,{base}}}"#), 0.0),
        gaze(&format!(r#"{{"device_ts":10.0,"raw_x_norm":0.5,"raw_y_norm":0.25,"valid":true,{base}}}"#), 0.0),
        gaze(&format!(r#"{{"device_ts":10.02,"raw_x_norm":0.1,"raw_y_norm":0.1,"valid":false,{base}}}"#), 0.0),
        gaze(&format!(r#"{{"device_ts":10.07,"raw_x_norm":0.5,"raw_y_norm":0.5,{base}}}"#), 0.0),
    ];
    let frames = frames_at(&[0, 3000], 10.0);
    let table = GazeTable::build(&gazes, &frames);
    assert_eq!((table.rows.len(), table.before_t0, table.duplicates, table.invalid, table.without_frame), (2, 1, 1, 1, 1));

    // Inside a stretch the export left out (frames 1 to 3 dropped after a splice): no row there, the gap edges keep theirs.
    let frames = frames_at(&[0, 3000, 15000, 18000], 10.0);
    let at = |ms: f64| gaze(&format!(r#"{{"device_ts":{},"raw_x_norm":0.5,"raw_y_norm":0.5,{base}}}"#, 10.0 + ms / 1000.0), 0.0);
    let gap = GazeTable::build(&[at(60.0), at(100.0), at(140.0), at(150.0)], &frames);
    assert_eq!((gap.rows.iter().map(|r| r.frame_idx).collect::<Vec<_>>(), gap.without_frame), (vec![1, 2, 2], 1));
    let path = temp("gazeData.tsv");
    table.write_gaze_data(&gazes, 1600.0, 1200.0, &path).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "timestamp\tframe_idx\tgaze_pos_vid_x\tgaze_pos_vid_y\n0.0000\t0\t800.0000\t300.0000\n20.0000\t1\tnan\tnan\n"
    );
    std::fs::remove_file(path).ok();
}

#[test]
fn the_anchor_word_says_how_the_plane_was_obtained() {
    let row = |extra: &str| -> GazeRow {
        serde_json::from_str(&format!(
            r#"{{"device_ts":10.0,"x_px":1.0,"y_px":1.0,"raw_x_norm":0.5,"raw_y_norm":0.5,"dropped_by_freshness":false{extra}}}"#
        ))
        .unwrap()
    };
    let mm = r#","x_mm":1.0,"y_mm":2.0"#;
    assert_eq!(Anchor::of(&row(""), 0.0), Anchor::None);
    assert_eq!(Anchor::of(&row(&format!(r#"{mm},"used_pose_device_ts":9.98,"interpolated_to_device_ts":10.01"#)), 0.0), Anchor::Bracketed);
    assert_eq!(Anchor::of(&row(&format!(r#"{mm},"used_pose_device_ts":9.9,"carried_deg":1.5"#)), 0.0), Anchor::Carried);
    assert_eq!(Anchor::of(&row(&format!(r#"{mm},"used_pose_device_ts":9.98"#)), 0.0), Anchor::Held);
    assert_eq!(Anchor::of(&row(&format!(r#"{mm},"used_pose_device_ts":10.003"#)), 0.0), Anchor::Lead);
    assert_eq!(Anchor::of(&row(&format!(r#"{mm},"used_pose_device_ts":10.003"#)), 0.005), Anchor::Held, "on the lagged clock");
    assert_eq!(Anchor::of(&row(&format!(r#"{mm},"valid":false,"used_pose_device_ts":9.98"#)), 0.0), Anchor::None);
}

#[test]
fn calibration_xml_is_opencv_filestorage_with_integer_resolution() {
    let c = CalibrationXml {
        camera_matrix_row_major: vec![886.5, 0.0, 805.0, 0.0, 887.0, 603.5, 0.0, 0.0, 1.0],
        distortion_coefficients: vec![-0.1, 0.1, 0.0, 0.0, 0.0, 0.2, 0.05, 0.025],
        distortion_model: Some("BrownConrady".into()),
        scene_camera_width_px: 1600,
        scene_camera_height_px: 1200,
        rolling_shutter_readout_s: 0.025,
        source: None,
    };
    assert_eq!(c.unsupported(), None);
    let xml = c.to_xml();
    assert!(xml.starts_with("<?xml version=\"1.0\"?>\n<opencv_storage>\n<resolution type_id=\"opencv-matrix\">"), "{xml}");
    assert!(xml.contains("<dt>i</dt>\n  <data>\n    1600 1200</data></resolution>"), "{xml}");
    assert!(xml.contains("<cameraMatrix type_id=\"opencv-matrix\">\n  <rows>3</rows>\n  <cols>3</cols>\n  <dt>d</dt>"), "{xml}");
    assert!(xml.contains("<distCoeff type_id=\"opencv-matrix\">\n  <rows>1</rows>\n  <cols>8</cols>"), "{xml}");
    assert!(xml.contains("8.865e2 0e0 8.05e2"), "{xml}");
    let fisheye = CalibrationXml { distortion_model: Some("KannalaBrandt".into()), ..c };
    assert!(fisheye.unsupported().is_some());
}

#[test]
fn recording_info_holds_exactly_the_glasstools_recording_fields() {
    let info = RecordingInfo {
        name: "pupil-neon-1".into(),
        source_directory: "C:\\x\\pupil-neon-1".into(),
        start_time: 1_790_081_441,
        duration_ms: 194_661,
        eye_tracker_name: "GazeDeck Tracker".into(),
        project: String::new(),
        participant: "P14".into(),
        glasses_serial: "ff68".into(),
    };
    let v = info.to_json();
    let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "duration", "eye_tracker", "eye_tracker_name", "firmware_version", "glasses_serial", "name", "participant",
            "project", "recording_software_version", "recording_unit_serial", "scene_camera_serial", "scene_video_file",
            "source_directory", "start_time",
        ]
    );
    assert_eq!(v["eye_tracker"]["__enum.EyeTracker__"], "EyeTracker.Generic");
    assert_eq!(v["start_time"]["__Timestamp__"], 1_790_081_441);
    assert_eq!(v["source_directory"]["pathlib.Path"], "C:/x/pupil-neon-1");
    assert_eq!(v["duration"], 194_661);
    assert_eq!(v["participant"], "P14");
}


#[test]
fn a_plane_definition_carries_centres_the_half_turn_and_one_marker_size() {
    let s = surface(vec![square(0, 7.6, 7.6, 30.5), square(1, 157.25, 7.6, 30.5)]);
    let d = PlaneDefinition::of(&s, 2).unwrap();
    assert_eq!(d.marker_csv(), "ID,x,y,rotation_angle\n0,22.85,22.85,180\n1,172.5,22.85,180\n");
    let j = d.to_json();
    assert_eq!(j["type"]["__enum.plane.Type__"], "Type.Plane_2D");
    assert_eq!((j["marker_size"].as_f64(), j["min_num_markers"].as_u64(), j["marker_border_bits"].as_u64()), (Some(30.5), Some(2), Some(1)));
    assert_eq!(j["aruco_dict"], "DICT_APRILTAG_36H11");
    assert_eq!(j["plane_size"], serde_json::json!([345.0, 188.4]));
    assert_eq!(j["origin"], serde_json::json!([0.0, 0.0]));

    let turned = TagLayoutSnapshot { id: 2, corners_mm: [[50.0, 50.0], [50.0, 60.0], [40.0, 60.0], [40.0, 50.0]] };
    let d = PlaneDefinition::of(&surface(vec![turned]), 2).unwrap();
    assert_eq!((d.markers[0].x, d.markers[0].y, d.markers[0].rotation_deg), (45.0, 55.0, -90.0));
}

#[test]
fn bezel_tags_off_the_surface_widen_the_plane_and_the_origin_brings_them_back() {
    // Four 30.5 mm tags centred 20 mm outside each corner of a 345 x 188.4 surface (monitor bezel).
    let s = surface(vec![
        square(0, -35.25, -35.25, 30.5),
        square(1, 349.75, -35.25, 30.5),
        square(2, 349.75, 193.15, 30.5),
        square(3, -35.25, 193.15, 30.5),
    ]);
    let d = PlaneDefinition::of(&s, 2).unwrap();
    let j = d.to_json();
    assert_eq!(j["origin"], serde_json::json!([35.25, 35.25]), "the surface's top-left on the widened plane");
    assert_eq!(j["plane_size"], serde_json::json!([415.5, 258.9]), "the surface and every tag");
    assert_eq!(d.marker_csv(), "ID,x,y,rotation_angle\n0,15.25,15.25,180\n1,400.25,15.25,180\n2,400.25,243.65,180\n3,15.25,243.65,180\n");
    // glassesTools' `set_origin` subtracts the origin: tag 0 is back at (-20, -20) surface mm, every corner in [0, plane_size].
    let m0 = &d.markers[0];
    assert!(((m0.x - d.origin[0]) + 20.0).abs() < 1e-9 && ((m0.y - d.origin[1]) + 20.0).abs() < 1e-9);
    for m in &d.markers {
        let h = d.marker_size / 2.0;
        assert!(m.x - h >= -1e-9 && m.x + h <= d.plane_size[0] + 1e-9 && m.y - h >= -1e-9 && m.y + h <= d.plane_size[1] + 1e-9, "{m:?}");
    }
    // One tag past the right edge only: the plane grows right, the origin stays at zero.
    let d = PlaneDefinition::of(&surface(vec![square(0, 330.0, 10.0, 30.5)]), 2).unwrap();
    assert_eq!((d.origin, d.plane_size), ([0.0, 0.0], [360.5, 188.4]));
}

#[test]
fn a_plane_gazemapper_cannot_hold_is_refused_with_the_reason() {
    assert!(PlaneDefinition::of(&surface(Vec::new()), 2).unwrap_err().contains("holds no tag layout"));
    let mixed = surface(vec![square(0, 0.0, 0.0, 30.5), square(1, 100.0, 0.0, 40.0)]);
    assert!(PlaneDefinition::of(&mixed, 2).unwrap_err().contains("one size"));
    let skew = TagLayoutSnapshot { id: 3, corners_mm: [[0.0, 0.0], [30.0, 0.0], [35.0, 30.0], [5.0, 30.0]] };
    assert!(PlaneDefinition::of(&surface(vec![skew]), 2).unwrap_err().contains("not a square"));
}

#[test]
fn surface_folders_avoid_windows_device_names() {
    use crate::export::device_export::folder_name_for;
    assert_eq!(folder_name_for("Left/Right: \"A\", 2", 0), "Left_Right_ _A__ 2");
    assert_eq!(folder_name_for(" . ", 3), "surface_4");
    for (name, folder) in [("CON", "CON_"), ("nul.txt", "nul.txt_"), ("Com1", "Com1_"), ("COM0", "COM0"), ("Console", "Console")] {
        assert_eq!(folder_name_for(name, 0), folder, "{name}");
    }
}


#[test]
fn episodes_pair_start_with_complete_for_their_device_only() {
    let j = journal(vec![
        (100.0, JournalEvent::ValidationStart { episode_id: "a".into(), device_id: 0 }),
        (101.0, JournalEvent::ValidationStart { episode_id: "b".into(), device_id: 1 }),
        (105.0, JournalEvent::ValidationComplete { episode_id: "a".into() }),
        (106.0, JournalEvent::ValidationComplete { episode_id: "b".into() }),
        (110.0, JournalEvent::ValidationStart { episode_id: "c".into(), device_id: 0 }),
        (111.0, JournalEvent::ValidationCancel { episode_id: "c".into(), reason: String::new() }),
        (120.0, JournalEvent::ValidationStart { episode_id: "d".into(), device_id: 0 }),
        (130.0, JournalEvent::ValidationComplete { episode_id: "d".into() }),
    ]);
    let eps = EpisodeSpan::from_journal(&j, 0);
    assert_eq!(eps.iter().map(|e| (e.episode_id.as_str(), e.start_wall_ts, e.end_wall_ts)).collect::<Vec<_>>(), [("a", 100.0, 105.0), ("d", 120.0, 130.0)]);
}

#[test]
fn coding_splits_an_episode_at_its_nod_start_in_gazemapper_1_8_columns() {
    let base = r#""x_px":1.0,"y_px":1.0,"raw_x_norm":0.5,"raw_y_norm":0.5,"dropped_by_freshness":false"#;
    let gazes: Vec<Enveloped<GazeRow>> = (0..3000)
        .map(|i| {
            let d = 100.0 + f64::from(i) * 0.005;
            gaze(&format!(r#"{{"device_ts":{d},{base}}}"#), d + 0.5)
        })
        .collect();
    let frames = frames_at(&(0..450).map(|i| i * 3000).collect::<Vec<u64>>(), 100.0);
    let span = |id: &str, start: f64, end: f64, nod: Option<f64>, b: NodBoundary| EpisodeSpan {
        episode_id: id.into(),
        start_wall_ts: start,
        end_wall_ts: end,
        nod_wall_ts: nod,
        nod_boundary: b,
        scored_split_s: None,
        verdict: None,
    };
    let marked = span("a", 101.5, 111.5, Some(106.5), NodBoundary::Marked);
    let whole = span("b", 112.5, 113.5, None, NodBoundary::Unsplit);
    let outside = span("c", 50.0, 60.0, None, NodBoundary::Unsplit);
    // An artefact's split is device time: placed as is, whatever the journal stamps say.
    let scored = EpisodeSpan { scored_split_s: Some([111.0, 111.9, 113.0]), ..span("d", 0.0, 1.0, Some(0.5), NodBoundary::Inferred) };
    let t = CodingTable::build(&[marked, whole, outside, scored], &WallToDevice::new(&[], &gazes), &frames);
    assert_eq!(t.episodes[0].validate_frames, [30, 180]);
    assert_eq!(t.episodes[0].sync_et_data_frames, Some([180, 330]));
    assert_eq!(t.episodes[1].sync_et_data_frames, None);
    assert_eq!((t.episodes[2].validate_frames, t.episodes[2].sync_et_data_frames), ([330, 357], Some([357, 390])));
    assert_eq!(t.episodes[2].nod_boundary, NodBoundary::Inferred);
    assert_eq!((t.skipped.len(), t.placed_by_clock), (1, 2), "{:?}", t.skipped);
    assert_eq!(
        t.to_tsv(),
        "event\tstart_frame\tend_frame\nValidate\t30\t180\nSync ET Data\t180\t330\nValidate\t330\t357\nSync ET Data\t357\t390\nValidate\t360\t390\n"
    );
}

fn scored(id: &str, split: [f64; 3]) -> EpisodeSpan {
    EpisodeSpan {
        episode_id: id.into(),
        start_wall_ts: 0.0,
        end_wall_ts: 1.0,
        nod_wall_ts: None,
        nod_boundary: NodBoundary::Inferred,
        scored_split_s: Some(split),
        verdict: None,
    }
}

/// 450 frames at 30 Hz from device 100.0 s, frames 200..260 missing: a 2.03 s hole from 106.63 s to 108.67 s.
fn frames_with_hole() -> SceneFrames {
    frames_at(&(0..450u64).filter(|i| !(200..260).contains(i)).map(|i| i * 3000).collect::<Vec<u64>>(), 100.0)
}

/// A bound without a frame (before t0, over one frame interval past the last frame or from any frame, not a number) refuses the episode, never clamps it: gazeMapper would score other targets than the artefact.
#[test]
fn coding_refuses_an_episode_partly_outside_the_video() {
    let base = r#""x_px":1.0,"y_px":1.0,"raw_x_norm":0.5,"raw_y_norm":0.5,"dropped_by_freshness":false"#;
    let gazes: Vec<Enveloped<GazeRow>> = (0..4000)
        .map(|i| {
            let d = 100.0 + f64::from(i) * 0.005;
            gaze(&format!(r#"{{"device_ts":{d},{base}}}"#), d + 0.5)
        })
        .collect();
    let frames = frames_at(&(0..450).map(|i| i * 3000).collect::<Vec<u64>>(), 100.0);
    let last_s = 100.0 + frames.time_ms(449) / 1000.0;
    let reach_s = 3000.0 / f64::from(u32::try_from(TIMESCALE).unwrap());
    let clock_span = EpisodeSpan { start_wall_ts: 114.0, end_wall_ts: 116.0, scored_split_s: None, nod_boundary: NodBoundary::Unsplit, ..scored("k", [0.0; 3]) };
    let eps = [
        scored("s", [99.0, 101.0, 102.0]),
        scored("e", [113.0, 114.0, last_s + 1.5 * reach_s]),
        clock_span,
        scored("n", [f64::NAN, 112.0, 113.0]),
        scored("ok", [112.0, 113.0, last_s + 0.5 * reach_s]),
        scored("z", [last_s + 0.005, last_s + 0.01, last_s + 0.02]),
    ];
    let t = CodingTable::build(&eps, &WallToDevice::new(&[], &gazes), &frames);
    assert_eq!(
        t.skipped,
        [
            "episode s: 1.00 of its 3.00 s outside the exported video",
            "episode e: 0.05 of its 2.02 s outside the exported video",
            "episode k: 0.53 of its 2.00 s outside the exported video",
            "episode n: outside the exported video",
        ]
    );
    assert_eq!(t.episodes.iter().map(|e| e.episode_id.as_str()).collect::<Vec<_>>(), ["ok", "z"]);
    assert_eq!((t.episodes[0].validate_frames, t.episodes[0].sync_et_data_frames), ([360, 390], Some([390, 449])));
    // After the video's end but within one frame interval of it: framed like its gaze rows, so coded on the last frame.
    assert_eq!(t.episodes[1].validate_frames, [449, 449]);
    assert!(t.skipped.iter().all(|s| !s.contains("episode z")));
    assert_eq!(t.to_tsv(), "event\tstart_frame\tend_frame\nValidate\t360\t390\nSync ET Data\t390\t449\nValidate\t449\t449\nSync ET Data\t449\t449\n");

    let gap = CodingTable::build(&[scored("g", [105.0, 106.0, 107.5])], &WallToDevice::new(&[], &[]), &frames_with_hole());
    assert_eq!(gap.skipped, ["episode g: its end lies in a scene gap of the exported video"]);
    assert!(gap.episodes.is_empty());
    assert_eq!(gap.to_tsv(), "event\tstart_frame\tend_frame\n");
}

/// A scene gap between two framed bounds keeps the episode coded and says how much of it has no frames.
#[test]
fn coding_warns_of_a_scene_gap_inside_an_episode() {
    let eps = [scored("g", [105.0, 106.0, 110.0]), scored("h", [101.0, 102.0, 104.0])];
    let t = CodingTable::build(&eps, &WallToDevice::new(&[], &[]), &frames_with_hole());
    assert!(t.skipped.is_empty(), "{:?}", t.skipped);
    assert_eq!(t.episodes.iter().map(|e| e.episode_id.as_str()).collect::<Vec<_>>(), ["g", "h"]);
    assert_eq!((t.episodes[0].validate_frames, t.episodes[0].sync_et_data_frames), ([150, 180], Some([180, 240])));
    assert_eq!(t.gaps, ["episode g: 1.97 s inside the episode without scene frames"]);
    assert!(t.to_tsv().contains("Sync ET Data\t180\t240\n"));
}

#[test]
fn coding_carries_each_episode_verdict() {
    let frames = frames_at(&(0..450).map(|i| i * 3000).collect::<Vec<u64>>(), 100.0);
    let judged = EpisodeSpan { verdict: Some(EpisodeVerdict::NoneMatched), ..scored("a", [101.0, 102.0, 103.0]) };
    let t = CodingTable::build(&[judged, scored("b", [104.0, 105.0, 106.0])], &WallToDevice::new(&[], &[]), &frames);
    assert_eq!(t.episodes.iter().map(|e| e.verdict).collect::<Vec<_>>(), [Some(EpisodeVerdict::NoneMatched), None]);
    assert_eq!(serde_json::to_value(&t.episodes[0]).unwrap()["verdict"], "none_matched");
    assert!(serde_json::to_value(&t.episodes[1]).unwrap()["verdict"].is_null());
}

/// A `not_found` artefact (no mark, no nodding seen) is one `Validate` over its points window, with no `Sync ET Data`.
#[test]
fn an_episode_without_a_nodding_step_is_one_validate() {
    let frames = SceneFrames {
        t0: 100.0,
        frames: (0..400u64).map(|i| SceneFrame { offset: i, len: 1, keyframe: i == 0, pts: i * 3000 }).collect(),
        dropped_before_first_keyframe: 0,
        dropped_after_gaps: 0,
        dropped_after_bad_stamps: 0,
        splices: 0,
        non_increasing_stamps: 0,
    };
    let ep = EpisodeSpan {
        episode_id: "e".into(),
        start_wall_ts: 0.0,
        end_wall_ts: 1.0,
        nod_wall_ts: None,
        nod_boundary: NodBoundary::NotFound,
        scored_split_s: Some([102.0, 108.0, 108.0]),
        verdict: None,
    };
    let t = CodingTable::build(&[ep], &WallToDevice::new(&[], &[]), &frames);
    assert_eq!(t.episodes[0].validate_frames, [60, 240]);
    assert_eq!(t.episodes[0].sync_et_data_frames, None);
    assert_eq!(t.episodes[0].nod_boundary, NodBoundary::NotFound);
    assert_eq!(t.to_tsv(), "event\tstart_frame\tend_frame\nValidate\t60\t240\n");
}

#[test]
fn plane_gaze_carries_each_surface_the_live_frame_projected() {
    use crate::export::plane_gaze_table::projected_on;
    use gazedeck_core::recording_format::SurfacePoints;
    let row = |valid: bool, extra: &str| {
        gaze(&format!(r#"{{"device_ts":10.0,"raw_x_norm":0.5,"raw_y_norm":0.5,"x_px":1.0,"y_px":1.0,"dropped_by_freshness":false,"valid":{valid}{extra}}}"#), 0.0).row
    };
    // Rank chose 0; surface 1 (a wall behind) still gets its own point.
    let two = row(true, r#","surface":0,"surface_status":[1,1],"surface_mm":[[120.5,-3.25],[800.0,300.0]]"#);
    assert_eq!((projected_on(&two, 0), projected_on(&two, 1)), (Some((120.5, -3.25)), Some((800.0, 300.0))));
    assert_eq!(projected_on(&two, 2), None, "index past len");
    // Projected off the surface: kept, not clipped.
    let off = row(true, r#","surface_status":[1],"surface_mm":[[-5.0,20.0]]"#);
    assert_eq!(projected_on(&off, 0), Some((-5.0, 20.0)));
    // Refused.
    assert_eq!(projected_on(&row(true, r#","surface_status":[-2],"surface_mm":[null]"#), 0), None);
    // Tracker-invalid sample keeps its finite surface_mm but is not exported.
    assert_eq!(projected_on(&row(false, r#","surface_status":[1],"surface_mm":[[1.0,2.0]]"#), 0), None);
    // Non-finite entry.
    let mut nan = row(true, "");
    nan.surface_mm = Some(SurfacePoints::new([Some([f64::NAN, 1.0])]));
    assert_eq!(projected_on(&nan, 0), None);
    assert_eq!(projected_on(&row(true, ""), 0), None, "no surface_mm");
}

/// A scene gap inside the recording's validation episode reaches the device export's warnings, not only `CodingTable::gaps`.
#[test]
fn device_export_warns_of_a_scene_gap_inside_an_episode() {
    let dir = temp("gap-in-episode");
    let manifest = write_recording(&dir);
    const HEAD: &[&[u8]] = &[&SPS, &PPS, &IDR];
    const SLICE: &[&[u8]] = &[&P];
    // Frames 20 to 39 (device 1000.67 to 1001.30 s) missing inside the episode's 1000.5 to 1001.5 s.
    let units: Vec<(&[&[u8]], bool, f64)> =
        (0..20u32).chain(40..60).map(|i| if i == 0 { (HEAD, true, 0.0) } else { (SLICE, false, f64::from(i)) }).collect();
    write_video(&dir.join("devices").join("cam-1"), &units);
    let (written, _) = export_with(&dir, &manifest, &dir.join("out"), None);
    assert!(
        written.warnings.iter().any(|w| w.starts_with("Validation episode ep: ") && w.contains("s inside the episode without scene frames")),
        "{:?}",
        written.warnings
    );
    std::fs::remove_dir_all(dir).ok();
}
