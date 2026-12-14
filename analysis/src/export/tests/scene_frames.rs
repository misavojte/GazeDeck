use super::fixtures::*;

use gazedeck_core::clock::DeviceTime;
use gazedeck_core::recording_format::VideoIndexRow;

use crate::export::export_failure::ExportFailure;
use crate::export::scene_frames::{SceneFrame, SceneFrames};

#[test]
fn the_plan_starts_at_the_first_idr_and_skips_a_splice_to_the_next() {
    let (path, rows) = recorded();
    let f = SceneFrames::plan(&rows).unwrap();
    assert_eq!(f.t0, rows[2].device_ts.secs());
    assert_eq!(f.frames.iter().map(|x| x.offset).collect::<Vec<_>>(), [rows[2].offset, rows[3].offset, rows[6].offset, rows[7].offset]);
    assert_eq!((f.dropped_before_first_keyframe, f.dropped_after_gaps, f.dropped_after_bad_stamps, f.splices), (2, 2, 0, 1));
    assert_eq!(f.frames.iter().map(|x| x.pts).collect::<Vec<_>>(), [0, 3000, 12000, 15000], "90 kHz, the gap kept");
    assert_eq!(f.durations(), [3000, 9000, 3000, 3000]);
    std::fs::remove_file(path).ok();

    let no_idr = [VideoIndexRow { seq: 0, device_ts: DeviceTime(1.0), offset: 0, len: 4, keyframe: false, gap_before: false }];
    assert!(matches!(SceneFrames::plan(&no_idr), Err(ExportFailure::Refused(_))));
}

#[test]
fn nearest_frame_follows_glasstools_with_ties_to_the_later_frame() {
    let f = SceneFrames {
        t0: 0.0,
        frames: [0u64, 3000, 6000].iter().map(|&pts| SceneFrame { offset: 0, len: 0, keyframe: false, pts }).collect(),
        dropped_before_first_keyframe: 0,
        dropped_after_gaps: 0,
        dropped_after_bad_stamps: 0,
        splices: 0,
        non_increasing_stamps: 0,
    };
    let half = 1000.0 / 60.0;
    assert_eq!(f.nearest(-5.0), 0);
    assert_eq!(f.nearest(half - 0.01), 0);
    assert_eq!(f.nearest(half), 1, "a tie goes to the later frame (numpy searchsorted rule)");
    assert_eq!(f.nearest(1e9), 2);
}

/// One rule for "has a scene frame": from t0 on, within one frame interval of the nearest frame (ties later); gap seconds beyond one interval of both neighbours.
#[test]
fn framed_is_within_one_frame_interval_of_its_nearest_frame_from_t0_on() {
    let at = |pts: &[u64]| SceneFrames {
        t0: 0.0,
        frames: pts.iter().map(|&pts| SceneFrame { offset: 0, len: 0, keyframe: false, pts }).collect(),
        dropped_before_first_keyframe: 0,
        dropped_after_gaps: 0,
        dropped_after_bad_stamps: 0,
        splices: 0,
        non_increasing_stamps: 0,
    };
    let f = at(&[0, 2700, 5400]);
    let framing = f.framing();
    assert_eq!(framing.framed(60.0), Some(2));
    assert_eq!(framing.framed(15.0), Some(1), "tie goes to the later frame");
    assert_eq!(framing.framed(90.0), Some(2), "exactly one interval past the last frame");
    assert_eq!(framing.framed(90.5), None);
    assert_eq!(framing.framed(-0.5), None);
    assert_eq!(framing.framed(f64::NAN), None);
    let g = at(&[0, 2700, 5400, 16200]);
    let framing = g.framing();
    assert_eq!(framing.unframed_ms(0.0, 180.0), 60.0);
    assert_eq!(framing.unframed_ms(100.0, 120.0), 20.0);
}

/// One bad stamp costs the frames up to the next IDR, not the device, in either direction: a stamp too low is dropped; too high is taken back when the next row shows the stream carried on below it.
#[test]
fn one_bad_stamp_drops_to_the_next_keyframe() {
    let rows = |bad: Option<(usize, f64)>| -> Vec<VideoIndexRow> {
        (0..7u64)
            .map(|i| VideoIndexRow {
                seq: i,
                device_ts: DeviceTime(match bad {
                    Some((k, ts)) if k as u64 == i => ts,
                    _ => 1000.0 + i as f64 / 30.0,
                }),
                offset: i,
                len: 1,
                keyframe: i == 0 || i == 4,
                gap_before: false,
            })
            .collect()
    };
    let kept = |f: &SceneFrames| f.frames.iter().map(|x| x.offset).collect::<Vec<_>>();
    for (bad, want) in [
        ((2, 999.0), vec![0, 1, 4, 5, 6]),
        ((2, 1005.0), vec![0, 1, 4, 5, 6]),
        ((6, 999.0), vec![0, 1, 2, 3, 4, 5]),
    ] {
        let f = SceneFrames::plan(&rows(Some(bad))).unwrap_or_else(|e| panic!("{bad:?} refused: {e:?}"));
        assert_eq!(kept(&f), want, "bad stamp {bad:?}");
        assert_eq!(f.non_increasing_stamps, 1, "{bad:?}");
        assert_eq!((f.dropped_after_gaps, f.dropped_after_bad_stamps), (0, 7 - want.len()), "{bad:?}");
        assert!(f.frames.windows(2).all(|w| w[0].pts < w[1].pts), "{bad:?}: presentation times increase");
    }
    assert_eq!(kept(&SceneFrames::plan(&rows(None)).unwrap()), [0, 1, 2, 3, 4, 5, 6]);
}

/// Index rows `(frame, keyframe, gap_before)`, stamped at device 1000 s + frame / 30.
fn index(rows: &[(f64, bool, bool)]) -> Vec<VideoIndexRow> {
    rows.iter()
        .enumerate()
        .map(|(i, &(frame, keyframe, gap_before))| VideoIndexRow {
            seq: i as u64,
            device_ts: DeviceTime(1000.0 + frame / 30.0),
            offset: i as u64,
            len: 1,
            keyframe,
            gap_before,
        })
        .collect()
}

/// Frames lost to the network and frames lost to the tracker's clock are counted apart; a splice whose first stamp repeats the last is the network's. Each pair sums to the one count the plan gave before the split (hard-coded).
#[test]
fn export_counts_drops_per_cause() {
    let (i, p, gap) = ((true, false), (false, false), (false, true));
    let row = |f: f64, (k, g): (bool, bool)| (f, k, g);
    // (name, index rows, (gaps, bad stamps), dropped after splices before the split)
    type Case = (&'static str, Vec<(f64, bool, bool)>, (usize, usize), usize);
    let cases: [Case; 4] = [
        ("one gap", vec![row(0.0, i), row(1.0, p), row(2.0, gap), row(3.0, p), row(4.0, p), row(5.0, i), row(6.0, p)], (3, 0), 3),
        ("pop-back", vec![row(0.0, i), row(1.0, p), row(5.0, p), row(6.0, p), row(2.0, p), row(3.0, i)], (0, 3), 3),
        ("repeat stamp", vec![row(0.0, i), row(1.0, p), row(1.0, p), row(2.0, i)], (0, 1), 1),
        ("gap repeating the last stamp", vec![row(0.0, i), row(1.0, p), row(1.0, gap), row(2.0, p), row(3.0, p), row(4.0, i)], (3, 0), 3),
    ];
    for (name, rows, want, before_split) in cases {
        let f = SceneFrames::plan(&index(&rows)).unwrap();
        assert_eq!((f.dropped_after_gaps, f.dropped_after_bad_stamps), want, "{name}");
        assert_eq!(f.dropped_after_gaps + f.dropped_after_bad_stamps, before_split, "{name}");
    }

    // Through the device export: a gap at row 10 (IDR at 30) and a repeated stamp at row 50 (no IDR after).
    let dir = temp("drops-per-cause");
    let manifest = write_recording(&dir);
    let dev = dir.join("devices").join("cam-1");
    const HEAD: &[&[u8]] = &[&SPS, &PPS, &IDR];
    const SLICE: &[&[u8]] = &[&P];
    let units: Vec<Unit> = (0..60).map(|k| if k == 0 || k == 30 { (&[][..], HEAD, true, false) } else { (&[][..], SLICE, false, k == 10) }).collect();
    let (bytes, mut rows) = annex_b(&units);
    rows[50].device_ts = rows[49].device_ts;
    write_index(&dev, &bytes, &rows);
    let (written, report) = export_to(&dir, &manifest, &dir.join("out"));
    let counts = &report["counts"];
    assert_eq!((counts["frames_dropped_after_gaps"].as_u64(), counts["frames_dropped_after_bad_stamps"].as_u64()), (Some(20), Some(10)));
    assert!(counts.get("frames_dropped_after_splices").is_none());
    assert!(
        written.warnings.iter().any(|w| w.contains("1 gap(s) from network or recording loss (20 frame(s) left out)")
            && w.contains("1 frame stamp(s) out of order (10 frame(s) left out)")),
        "{:?}",
        written.warnings
    );
    std::fs::remove_dir_all(&dir).ok();
}
