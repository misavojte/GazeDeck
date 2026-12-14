use std::path::PathBuf;

use crate::recorded_session::JournalRow;
use gazedeck_core::recording_format::Enveloped;
use gazedeck_core::clock::DeviceTime;
use gazedeck_core::recording_format::{GazeRow, JournalEvent, SurfaceSnapshot, TagLayoutSnapshot, VideoIndexRow};
use gazedeck_core::validation::NodBoundary;

use crate::export::coding_table::EpisodeSpan;
use crate::export::scene_frames::{SceneFrame, SceneFrames};
use crate::wall_to_device::WallClockSource;

pub(super) use crate::fixations::csv::records;

/// A Neon scene camera's SPS and PPS (1600x1200, Baseline), as recorded.
pub(super) const SPS: [u8; 14] = [0x67, 0x42, 0x80, 0x1f, 0xda, 0x01, 0x90, 0x09, 0x7a, 0x01, 0xb4, 0x28, 0x4d, 0x40];
pub(super) const PPS: [u8; 4] = [0x68, 0xce, 0x06, 0xf2];
/// Slice headers: `first_mb_in_slice` 0, then `slice_type` 7 (I), 0 (P), 1 (B).
pub(super) const IDR: [u8; 3] = [0x65, 0x88, 0x10];
pub(super) const P: [u8; 3] = [0x41, 0xe0, 0x10];
pub(super) const B: [u8; 3] = [0x41, 0xa8, 0x10];

pub(super) fn temp(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("gazedeck-export-{}-{name}", uuid::Uuid::new_v4()))
}

/// Write an Annex B file of access units and its index: `(nals, keyframe, gap_before)` per unit, 30 Hz from t = 1000 s.
pub(super) fn stream(units: &[(&[&[u8]], bool, bool)]) -> (PathBuf, Vec<VideoIndexRow>) {
    let units: Vec<Unit> = units.iter().map(|&(nals, k, g)| (&[][..], nals, k, g)).collect();
    let (bytes, rows) = annex_b(&units);
    let path = temp("video.h264");
    std::fs::write(&path, bytes).unwrap();
    (path, rows)
}

/// One access unit to write: `(unindexed bytes ahead of it, nals, keyframe, gap_before)`.
pub(super) type Unit<'a> = (&'a [u8], &'a [&'a [u8]], bool, bool);

/// Annex B bytes and their index: `(unindexed bytes ahead of the unit, nals, keyframe, gap_before)` per unit, 30 Hz from t = 1000 s.
pub(super) fn annex_b(units: &[Unit]) -> (Vec<u8>, Vec<VideoIndexRow>) {
    let (mut bytes, mut rows) = (Vec::new(), Vec::new());
    for (i, (junk, nals, keyframe, gap_before)) in units.iter().enumerate() {
        bytes.extend_from_slice(junk);
        let offset = bytes.len() as u64;
        for nal in *nals {
            bytes.extend_from_slice(&[0, 0, 0, 1]);
            bytes.extend_from_slice(nal);
        }
        rows.push(VideoIndexRow {
            seq: i as u64,
            device_ts: DeviceTime(1000.0 + i as f64 / 30.0),
            offset,
            len: bytes.len() as u64 - offset,
            keyframe: *keyframe,
            gap_before: *gap_before,
        });
    }
    (bytes, rows)
}

/// A slice cut short by a failed write: an IDR header, then bytes no indexed NAL holds. The index skips it.
pub(super) const HEAD_FRAGMENT: [u8; 7] = [0, 0, 0, 1, 0x65, 0xAA, 0xAB];
/// The same mid-stream, behind a P header.
pub(super) const MID_FRAGMENT: [u8; 7] = [0, 0, 0, 1, 0x41, 0xBB, 0xBC];

/// `n` units: `HEAD_FRAGMENT` before the first (SPS, PPS, IDR), `MID_FRAGMENT` before `splice` (flagged `gap_before`), IDRs at `keyframes`, P slices elsewhere. Each slice ends in its row number + 1, so no two rows hold the same bytes.
pub(super) fn fragmented(n: usize, keyframes: &[usize], splice: Option<usize>) -> (Vec<u8>, Vec<VideoIndexRow>) {
    let slices: Vec<[u8; 3]> = (0..n)
        .map(|i| {
            let last = u8::try_from(i + 1).unwrap();
            if keyframes.contains(&i) { [IDR[0], IDR[1], last] } else { [P[0], P[1], last] }
        })
        .collect();
    let nals: Vec<Vec<&[u8]>> = slices.iter().enumerate().map(|(i, s)| if i == 0 { vec![&SPS[..], &PPS[..], &s[..]] } else { vec![&s[..]] }).collect();
    let units: Vec<Unit> = nals
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let junk: &[u8] = if i == 0 { &HEAD_FRAGMENT } else if Some(i) == splice { &MID_FRAGMENT } else { &[] };
            (junk, n.as_slice(), keyframes.contains(&i), Some(i) == splice)
        })
        .collect();
    annex_b(&units)
}

/// What the mp4 must hold for `row`: its indexed NALs, each behind a 4-byte length instead of its start code.
pub(super) fn length_prefixed(video: &[u8], row: &VideoIndexRow) -> Vec<u8> {
    let unit = &video[row.offset as usize..(row.offset + row.len) as usize];
    let starts: Vec<usize> = (0..unit.len().saturating_sub(3)).filter(|&i| unit[i..i + 4] == [0, 0, 0, 1]).collect();
    assert_eq!(starts.first(), Some(&0), "row {} starts at a start code", row.seq);
    let mut out = Vec::new();
    for (k, &s) in starts.iter().enumerate() {
        let nal = &unit[s + 4..starts.get(k + 1).copied().unwrap_or(unit.len())];
        out.extend_from_slice(&u32::try_from(nal.len()).unwrap().to_be_bytes());
        out.extend_from_slice(nal);
    }
    out
}

/// The mp4's samples in file order (`stsz` + `stco`) and its `stts` runs.
pub(super) fn mp4_samples(file: &[u8]) -> (Vec<&[u8]>, Vec<(u32, u32)>) {
    let stbl = child(file, &["moov", "trak", "mdia", "minf", "stbl"]);
    let (stsz, stco, stts) = (child(stbl, &["stsz"]), child(stbl, &["stco"]), child(stbl, &["stts"]));
    let samples = (0..be32(stsz, 8) as usize)
        .map(|i| {
            let at = be32(stco, 8 + 4 * i) as usize;
            &file[at..at + be32(stsz, 12 + 4 * i) as usize]
        })
        .collect();
    let runs = (0..be32(stts, 4) as usize).map(|i| (be32(stts, 8 + 8 * i), be32(stts, 12 + 8 * i))).collect();
    (samples, runs)
}

/// No byte of either fragment's payload reaches the mp4's samples.
pub(super) fn assert_no_fragment(samples: &[&[u8]]) {
    let media = samples.concat();
    for pair in [[0x65, 0xAA], [0xAA, 0xAB], [0x41, 0xBB], [0xBB, 0xBC]] {
        assert!(!media.windows(2).any(|w| w == pair), "fragment bytes {pair:02x?} in the mp4");
    }
}

/// The recording's shape: opens mid-GOP with the parameter sets, one splice.
pub(super) fn recorded() -> (PathBuf, Vec<VideoIndexRow>) {
    stream(&[
        (&[&SPS, &PPS, &P], false, false),
        (&[&P], false, false),
        (&[&IDR], true, false),
        (&[&P], false, false),
        (&[&P], false, true),
        (&[&P], false, false),
        (&[&IDR], true, false),
        (&[&P, &P], false, false),
    ])
}

/// Top-level or child boxes of `buf`: `(fourcc, body)`; size 1 means a 64-bit `largesize` follows the fourcc.
pub(super) fn boxes(buf: &[u8]) -> Vec<(String, &[u8])> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 8 <= buf.len() {
        let (mut size, mut head) = (u32::from_be_bytes(buf[i..i + 4].try_into().unwrap()) as usize, 8);
        if size == 1 {
            size = u64::from_be_bytes(buf[i + 8..i + 16].try_into().unwrap()) as usize;
            head = 16;
        }
        let kind = String::from_utf8_lossy(&buf[i + 4..i + 8]).into_owned();
        out.push((kind, &buf[i + head..i + size]));
        i += size;
    }
    out
}

pub(super) fn child<'a>(buf: &'a [u8], path: &[&str]) -> &'a [u8] {
    let mut cur = buf;
    for p in path {
        cur = boxes(cur).into_iter().find(|(k, _)| k == p).unwrap_or_else(|| panic!("no {p} box")).1;
    }
    cur
}

pub(super) fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap())
}


/// An I P B P B stream as an encoder writes it: decode order, each B stamped one frame before the P decoded ahead of it.
pub(super) fn b_frame_units() -> Vec<(&'static [&'static [u8]], bool, f64)> {
    const HEAD: &[&[u8]] = &[&SPS, &PPS, &IDR];
    let mut units: Vec<(&'static [&'static [u8]], bool, f64)> = vec![(HEAD, true, 0.0)];
    for k in 0..4u32 {
        let p = f64::from(2 * k + 2);
        units.push((&[&P], false, p));
        units.push((&[&B], false, p - 1.0));
    }
    units
}


pub(super) fn gaze(json: &str, wall_ts: f64) -> Enveloped<GazeRow> {
    Enveloped { seq: 0, wall_ts, row: serde_json::from_str(json).unwrap() }
}

pub(super) fn frames_at(pts: &[u64], t0: f64) -> SceneFrames {
    SceneFrames {
        t0,
        frames: pts.iter().map(|&pts| SceneFrame { offset: 0, len: 0, keyframe: false, pts }).collect(),
        dropped_before_first_keyframe: 0,
        dropped_after_gaps: 0,
        dropped_after_bad_stamps: 0,
        splices: 0,
        non_increasing_stamps: 0,
    }
}


pub(super) fn surface(tags: Vec<TagLayoutSnapshot>) -> SurfaceSnapshot {
    SurfaceSnapshot { name: "Monitor".into(), width_mm: 345.0, height_mm: 188.4, tag_ids: tags.iter().map(|t| t.id).collect(), tag_layouts: tags }
}

pub(super) fn square(id: u32, x: f64, y: f64, edge: f64) -> TagLayoutSnapshot {
    TagLayoutSnapshot { id, corners_mm: [[x, y], [x + edge, y], [x + edge, y + edge], [x, y + edge]] }
}

pub(super) fn journal(rows: Vec<(f64, JournalEvent)>) -> Vec<JournalRow> {
    rows.into_iter().enumerate().map(|(i, (wall_ts, event))| JournalRow { seq: i as u64, wall_ts, row: event }).collect()
}

/// Write a device's `video.h264` and index: `(nals, keyframe, frame)` per access unit in decode order, stamped at device 1000 s + frame / 30.
pub(super) fn write_video(dev: &std::path::Path, units: &[(&[&[u8]], bool, f64)]) {
    let annex: Vec<Unit> = units.iter().map(|&(nals, keyframe, _)| (&[][..], nals, keyframe, false)).collect();
    let (bytes, mut rows) = annex_b(&annex);
    for (row, (_, _, frame)) in rows.iter_mut().zip(units) {
        row.device_ts = DeviceTime(1000.0 + frame / 30.0);
    }
    write_index(dev, &bytes, &rows);
}

/// A device's `video.h264` and its index rows as the recorder writes them.
pub(super) fn write_index(dev: &std::path::Path, bytes: &[u8], rows: &[VideoIndexRow]) {
    std::fs::write(dev.join("video.h264"), bytes).unwrap();
    let index: Vec<serde_json::Value> = rows.iter().map(|r| serde_json::to_value(r).unwrap()).collect();
    write_zst(&dev.join(gazedeck_core::recording_format::VIDEO_INDEX_FILE), &index);
}

pub(super) fn write_zst(path: &std::path::Path, rows: &[serde_json::Value]) {
    use std::io::Write as _;
    let mut enc = zstd::stream::write::Encoder::new(std::fs::File::create(path).unwrap(), 3).unwrap();
    for r in rows {
        writeln!(enc, "{r}").unwrap();
    }
    enc.finish().unwrap();
}

pub(super) fn with(mut base: serde_json::Value, extra: serde_json::Value) -> serde_json::Value {
    base.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    base
}

/// A whole recording on disk: 60 frames at 30 Hz from device 1000 s (IDR first), six gaze rows, a journal with a validation episode and a lag change, and a clock probe. Device clock = host + 0.5 s; each gaze row arrives 75 ms after capture, so the gaze pairs alone would place journal stamps 75 ms (2.25 frames) early.
pub(super) fn write_recording(dir: &std::path::Path) -> serde_json::Value {
    use serde_json::json;
    let dev = dir.join("devices").join("cam-1");
    std::fs::create_dir_all(&dev).unwrap();
    const HEAD: &[&[u8]] = &[&SPS, &PPS, &IDR];
    const SLICE: &[&[u8]] = &[&P];
    let units: Vec<(&[&[u8]], bool, f64)> = (0..60u32).map(|i| if i == 0 { (HEAD, true, 0.0) } else { (SLICE, false, f64::from(i)) }).collect();
    write_video(&dev, &units);
    write_zst(&dev.join(gazedeck_core::recording_format::POSES_FILE), &[]);
    let probe: Vec<serde_json::Value> = (0..10)
        .map(|k| {
            let send = 999.0 + f64::from(k) * 0.5;
            json!({"host_send_s": send, "host_recv_s": send + 0.002, "device_s": send + 0.001 + 0.5, "rtt_ms": 2.0})
        })
        .collect();
    write_zst(&dev.join(gazedeck_core::recording_format::CLOCK_PROBE_FILE), &probe);
    let gaze = |seq: u32, d: f64, extra: serde_json::Value| {
        let base = json!({
            "seq": seq, "wall_ts": d - 0.5 + 0.075, "device_ts": d, "x_px": 1.0, "y_px": 1.0,
            "raw_x_norm": 0.5, "raw_y_norm": 0.25, "valid": true, "dropped_by_freshness": false
        });
        with(base, extra)
    };
    // Live writer shape: every row carries `surface_status` + `surface_mm`; the chosen point is `surface_mm[0]` bitwise.
    let on_screen = |x: f64, y: f64| json!({"surface": 0, "x_mm": x, "y_mm": y, "x_norm": 0.25, "y_norm": 0.5, "surface_status": [1], "surface_mm": [[x, y]]});
    let refused = |status: i32| json!({"surface_status": [status], "surface_mm": [null]});
    let off_surface = with(
        json!({"surface": 0, "x_mm": -5.0, "y_mm": 20.0, "x_norm": -0.1, "y_norm": 0.5, "surface_status": [1], "surface_mm": [[-5.0, 20.0]]}),
        json!({"used_pose_device_ts": 1000.95}),
    );
    let bracketed = with(
        on_screen(100.0, 50.0),
        json!({"used_pose_device_ts": 1000.09, "interpolated_to_device_ts": 1000.1333, "eyelid_aperture_mm": [10.5, 11.25], "pupil_diameter_mm": [3.5, null]}),
    );
    // Guard probe for `has_gaze`, not live shape (live sends an invalid sample unprojected).
    let invalid = with(on_screen(100.0, 50.0), json!({"valid": false, "used_pose_device_ts": 1000.19}));
    // 20 ms ahead of its sample: a lead at lag 0, held at the 30 ms in force.
    let ahead = with(on_screen(10.0, 20.0), json!({"used_pose_device_ts": 1001.82}));
    write_zst(
        &dev.join(gazedeck_core::recording_format::GAZES_FILE),
        &[
            gaze(0, 999.99, refused(-2)),
            gaze(1, 1000.1, bracketed),
            gaze(2, 1000.2, invalid),
            gaze(3, 1000.3, with(refused(-3), json!({"dropped_by_freshness": true}))),
            gaze(4, 1001.0, off_surface),
            gaze(5, 1001.8, ahead),
        ],
    );
    let journal: Vec<serde_json::Value> = [
        (999.4, json!({"type": "SceneLagInForce", "device_id": 3, "lag_ms": 0.0, "episode_id": null})),
        (1000.0, json!({"type": "ValidationStart", "episode_id": "ep", "device_id": 3})),
        (1001.0, json!({"type": "ValidationComplete", "episode_id": "ep"})),
        (
            1001.1,
            json!({"type": "SceneLagApplied", "device_id": 3, "episode_id": "ep", "lag_ms": 30.0, "ci_low_ms": 25.0, "ci_high_ms": 35.0}),
        ),
        (1001.2, json!({"type": "BatteryReading", "device_id": 3, "level_pct": 41, "charging": null, "age_s": 5})),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (wall, e))| with(e, json!({"seq": i, "wall_ts": wall})))
    .collect();
    write_zst(&dir.join(gazedeck_core::recording_format::JOURNAL_FILE), &journal);
    write_zst(&dir.join(gazedeck_core::recording_format::CONSUMER_FILE), &consumer_rows());
    let manifest = json!({
        "session_id": "export-e2e",
        "schema_version": gazedeck_core::recording_format::FORMAT_VERSION,
        "profile": {"name": "Study", "validation_enabled": true},
        "devices": [{
            "device_id": 3, "label": "Cam 1", "directory": "cam-1", "device_type": "test_tracker", "hardware_id": "abc",
            "streams": [{"file": "video.h264", "format": "h264-annex-b", "kind": "video"}],
            "calibration": {
                "camera_matrix_row_major": [886.5, 0.0, 805.0, 0.0, 887.0, 603.5, 0.0, 0.0, 1.0],
                "distortion_coefficients": [-0.1, 0.1, 0.0, 0.0, 0.0, 0.2, 0.05, 0.025],
                "distortion_model": "BrownConrady",
                "scene_camera_width_px": 1600, "scene_camera_height_px": 1200,
                "rolling_shutter_readout_s": 0.025, "source": "device"
            },
            "surfaces": [{
                "id": 0, "name": "Screen", "width_mm": 345.0, "height_mm": 188.4, "tag_ids": [0, 1],
                "tag_layouts": [
                    {"id": 0, "corners_mm": [[10.0, 10.0], [40.0, 10.0], [40.0, 40.0], [10.0, 40.0]]},
                    {"id": 1, "corners_mm": [[300.0, 10.0], [330.0, 10.0], [330.0, 40.0], [300.0, 40.0]]}
                ]
            }]
        }]
    });
    std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
    manifest
}

/// A consumer note row as the recorder writes it (flat `Enveloped<ConsumerRow>`).
pub(super) fn note(seq: u64, wall_ts: f64, raw: serde_json::Value) -> serde_json::Value {
    serde_json::json!({"seq": seq, "wall_ts": wall_ts, "kind": "note", "peer": "127.0.0.1:5000", "device_id": null, "device_ts": null, "recv_ms_k": null, "done_ms_k": null, "rtt_ms": null, "raw": raw})
}

/// A consumer echo of device 3's sample at `device_ts`.
pub(super) fn echo(seq: u64, wall_ts: f64, device_ts: f64) -> serde_json::Value {
    serde_json::json!({"seq": seq, "wall_ts": wall_ts, "kind": "echo", "peer": "127.0.0.1:5000", "device_id": 3, "device_ts": device_ts, "recv_ms_k": 5.0, "done_ms_k": 6.0, "rtt_ms": null, "raw": null})
}

/// `write_recording`'s consumer file: two notes inside the probe's span (one raw with a comma and quotes) around an echo.
pub(super) fn consumer_rows() -> Vec<serde_json::Value> {
    vec![
        note(0, 1000.5, serde_json::json!({"trial": 12, "event": "onset, a \"quoted\" text"})),
        echo(1, 1000.55, 1001.0),
        note(2, 1001.25, serde_json::json!({"trial": 13, "event": "offset"})),
    ]
}

/// Export the recording's one device into `out`, its episode's nodding marked 0.5 s after the start; returns the result and the sidecar.
pub(super) fn export_to(dir: &std::path::Path, manifest: &serde_json::Value, out: &std::path::Path) -> (crate::export::DeviceExport, serde_json::Value) {
    export_with(dir, manifest, out, Some(0.5))
}

/// Export with each episode's nodding marked `nod_after` s after its start, or unsplit.
pub(super) fn export_with(
    dir: &std::path::Path,
    manifest: &serde_json::Value,
    out: &std::path::Path,
    nod_after: Option<f64>,
) -> (crate::export::DeviceExport, serde_json::Value) {
    let session = crate::recorded_session::RecordedSession::open(dir).unwrap();
    let mut episodes = EpisodeSpan::from_journal(session.journal(), 3);
    for e in &mut episodes {
        if let Some(after) = nod_after {
            e.nod_wall_ts = Some(e.start_wall_ts + after);
            e.nod_boundary = NodBoundary::Marked;
        }
    }
    let req = crate::export::DeviceExportRequest {
        session: &session,
        manifest,
        device: &session.devices()[0],
        out_dir: out,
        eye_tracker_name: "GazeDeck Test",
        episodes: &episodes,
        not_contained: &[],
        quality: None,
        notes: &crate::export::NotesCsv::read(dir),
    };
    let written = crate::export::DeviceExport::write(&req).unwrap();
    let report: serde_json::Value = serde_json::from_slice(&std::fs::read(out.join("gazedeck_export.json")).unwrap()).unwrap();
    (written, report)
}

/// The fixations' stimulus list of the recording's one device, on its own clock: what `classify_device` slices by.
pub(super) fn stimuli_of(dir: &std::path::Path) -> crate::fixations::stimuli::Stimuli {
    let session = crate::recorded_session::RecordedSession::open(dir).unwrap();
    let d = &session.devices()[0];
    crate::fixations::stimuli::Stimuli::build(session.journal(), d.device_id(), d.wall_span().unwrap(), &d.wall_to_device())
}

pub(super) fn validation_clock(dir: &std::path::Path) -> Option<WallClockSource> {
    stimuli_of(dir).stimuli()[1].window_clock()
}

pub(super) fn probe_json(from: f64, n: u32, step: f64, offset: f64) -> Vec<serde_json::Value> {
    probe_json_rtt(from, n, step, offset, 2.0)
}

/// `probe_json` with every exchange taking `rtt_ms`: `rtt_ms` matches the wall span, so the guard keeps them.
pub(super) fn probe_json_rtt(from: f64, n: u32, step: f64, offset: f64, rtt_ms: f64) -> Vec<serde_json::Value> {
    (0..n)
        .map(|k| {
            let send = from + f64::from(k) * step;
            let rtt = rtt_ms / 1000.0;
            serde_json::json!({"host_send_s": send, "host_recv_s": send + rtt, "device_s": send + rtt / 2.0 + offset, "rtt_ms": rtt_ms})
        })
        .collect()
}

pub(super) fn probe_path(dir: &std::path::Path) -> PathBuf {
    dir.join("devices").join("cam-1").join(gazedeck_core::recording_format::CLOCK_PROBE_FILE)
}

