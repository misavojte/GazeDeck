use super::fixtures::*;

use gazedeck_core::clock::DeviceTime;

use crate::export::avc_parameter_sets::{slice_kind, AvcParameterSets};
use crate::export::export_failure::ExportFailure;
use crate::export::mp4_writer::Mp4Writer;
use crate::export::scene_frames::SceneFrames;

#[test]
fn the_mp4_holds_one_length_prefixed_sample_per_frame_with_device_times() {
    let (video, rows) = recorded();
    let frames = SceneFrames::plan(&rows).unwrap();
    let params = Mp4Writer::parameter_sets(&video, &rows, &frames).unwrap();
    assert_eq!((params.width, params.height), (1600, 1200));
    let out = temp("worldCamera.mp4");
    let summary = Mp4Writer::write(&video, &frames, &params, frames.t0, &out).unwrap();
    assert_eq!((summary.samples, summary.parameter_set_changes), (4, 0));
    let file = std::fs::read(&out).unwrap();
    assert_eq!(summary.bytes, file.len() as u64);

    let top: Vec<String> = boxes(&file).into_iter().map(|(k, _)| k).collect();
    assert_eq!(top, ["ftyp", "free", "mdat", "moov"]);
    assert_eq!(&child(&file, &["ftyp"])[..4], b"isom");
    let mvhd = child(&file, &["moov", "mvhd"]);
    assert_eq!((be32(mvhd, 12), be32(mvhd, 16)), (90_000, 18_000), "timescale, duration");
    let stbl = child(&file, &["moov", "trak", "mdia", "minf", "stbl"]);
    assert!(boxes(stbl).iter().all(|(k, _)| k != "ctts"), "no composition offsets");
    assert!(boxes(child(&file, &["moov", "trak"])).iter().all(|(k, _)| k != "edts"), "no edit list");
    let stts = child(stbl, &["stts"]);
    let runs: Vec<(u32, u32)> = (0..be32(stts, 4) as usize).map(|i| (be32(stts, 8 + 8 * i), be32(stts, 12 + 8 * i))).collect();
    assert_eq!(runs, [(1, 3000), (1, 9000), (2, 3000)]);
    let stss = child(stbl, &["stss"]);
    assert_eq!((be32(stss, 4), be32(stss, 8), be32(stss, 12)), (2, 1, 3), "the two IDRs, 1-based");

    let avc1 = child(stbl, &["stsd"]);
    let entry = &avc1[8..];
    assert_eq!(&entry[4..8], b"avc1");
    let avcc = boxes(&entry[8 + 78..]).into_iter().find(|(k, _)| k == "avcC").unwrap().1;
    assert_eq!(&avcc[..5], &[1, 0x42, 0x80, 0x1f, 0xff]);
    assert_eq!(&avcc[8..8 + SPS.len()], &SPS);

    let stsz = child(stbl, &["stsz"]);
    let stco = child(stbl, &["stco"]);
    let sizes: Vec<u32> = (0..be32(stsz, 8) as usize).map(|i| be32(stsz, 12 + 4 * i)).collect();
    let offsets: Vec<usize> = (0..be32(stco, 4) as usize).map(|i| be32(stco, 8 + 4 * i) as usize).collect();
    assert_eq!(sizes, [7, 7, 7, 14], "4-byte length + NAL, no start codes");
    assert_eq!(&file[offsets[0]..offsets[0] + 7], &[0, 0, 0, 3, 0x65, 0x88, 0x10]);
    assert_eq!(&file[offsets[3]..offsets[3] + 14], &[0, 0, 0, 3, 0x41, 0xe0, 0x10, 0, 0, 0, 3, 0x41, 0xe0, 0x10]);
    let mdat_at = offsets[0] - 8;
    assert_eq!(&file[mdat_at + 4..mdat_at + 8], b"mdat");
    assert_eq!(be32(&file, mdat_at) as usize, 8 + 35, "patched 32-bit size");

    let ft = temp("frameTimestamps.tsv");
    frames.write_frame_timestamps(&ft).unwrap();
    assert_eq!(std::fs::read_to_string(&ft).unwrap(), "frame_idx\ttimestamp\n0\t0.0000\n1\t33.3333\n2\t133.3333\n3\t166.6667\n");
    for p in [video, out, ft] {
        std::fs::remove_file(p).ok();
    }
}

#[test]
fn a_fragment_before_the_first_unit_never_reaches_the_mp4() {
    let (bytes, rows) = fragmented(4, &[0], None);
    assert_eq!((rows[0].offset, rows[0].gap_before), (7, false), "the first write failed part-way, unflagged");
    let video = temp("video.h264");
    std::fs::write(&video, &bytes).unwrap();
    let frames = SceneFrames::plan(&rows).unwrap();
    assert_eq!((frames.frames.len(), frames.dropped_before_first_keyframe, frames.splices), (4, 0, 0));
    let params = Mp4Writer::parameter_sets(&video, &rows, &frames).unwrap();
    let out = temp("worldCamera.mp4");
    Mp4Writer::write(&video, &frames, &params, frames.t0, &out).unwrap();
    let file = std::fs::read(&out).unwrap();
    let (samples, runs) = mp4_samples(&file);

    let want: Vec<Vec<u8>> = rows.iter().map(|r| length_prefixed(&bytes, r)).collect();
    assert_eq!(samples, want.iter().map(Vec::as_slice).collect::<Vec<_>>(), "sample i = row i's indexed bytes");
    let mut first = vec![0, 0, 0, 14];
    first.extend_from_slice(&SPS);
    first.extend_from_slice(&[0, 0, 0, 4]);
    first.extend_from_slice(&PPS);
    first.extend_from_slice(&[0, 0, 0, 3, 0x65, 0x88, 0x01]);
    assert_eq!(samples[0], first.as_slice(), "sample 0 = the first IDR's unit");
    assert_no_fragment(&samples);
    assert_eq!(runs, [(4, 3000)], "device_ts deltas");
    for p in [video, out] {
        std::fs::remove_file(p).ok();
    }
}

#[test]
fn a_mid_stream_fragment_is_skipped_and_later_frames_keep_their_stamps() {
    let (bytes, rows) = fragmented(7, &[0, 5], Some(3));
    assert!(rows[3].gap_before);
    assert_eq!(rows[3].offset, rows[2].offset + rows[2].len + 7, "fragment between rows 2 and 3, unindexed");
    let video = temp("video.h264");
    std::fs::write(&video, &bytes).unwrap();
    let frames = SceneFrames::plan(&rows).unwrap();
    let kept = [0, 1, 2, 5, 6];
    assert_eq!(frames.frames.iter().map(|f| f.offset).collect::<Vec<_>>(), kept.map(|i| rows[i].offset));
    assert_eq!((frames.dropped_after_gaps, frames.dropped_after_bad_stamps, frames.splices), (2, 0, 1));
    let params = Mp4Writer::parameter_sets(&video, &rows, &frames).unwrap();
    let out = temp("worldCamera.mp4");
    Mp4Writer::write(&video, &frames, &params, frames.t0, &out).unwrap();
    let file = std::fs::read(&out).unwrap();
    let (samples, runs) = mp4_samples(&file);

    let want: Vec<Vec<u8>> = kept.iter().map(|&i| length_prefixed(&bytes, &rows[i])).collect();
    assert_eq!(samples, want.iter().map(Vec::as_slice).collect::<Vec<_>>(), "sample k = kept row k's indexed bytes");
    assert_no_fragment(&samples);
    assert_eq!(runs, [(2, 3000), (1, 9000), (2, 3000)], "the splice's gap kept, no one-frame shift");
    let ft = temp("frameTimestamps.tsv");
    frames.write_frame_timestamps(&ft).unwrap();
    assert_eq!(
        std::fs::read_to_string(&ft).unwrap(),
        "frame_idx\ttimestamp\n0\t0.0000\n1\t33.3333\n2\t66.6667\n3\t166.6667\n4\t200.0000\n",
        "rows 0 1 2 5 6 at their own device_ts"
    );
    for p in [video, out, ft] {
        std::fs::remove_file(p).ok();
    }
}

/// A failed write inside the replayed SPS/PPS: the index drops the untimed unit, so the first rows carry no parameter sets. No tracker repeats them in-band, so the device is refused with the cause.
#[test]
fn parameter_sets_cut_by_a_failed_write_refuse_the_device_with_the_cause() {
    let mut junk = vec![0, 0, 0, 1];
    junk.extend_from_slice(&SPS);
    junk.extend_from_slice(&[0, 0, 0, 1, PPS[0], PPS[1]]);
    let units: Vec<Unit> =
        vec![(&junk, &[&P], false, false), (&[], &[&P], false, false), (&[], &[&IDR], true, false), (&[], &[&P], false, false)];
    let (bytes, rows) = annex_b(&units);
    let video = temp("video.h264");
    std::fs::write(&video, &bytes).unwrap();
    let frames = SceneFrames::plan(&rows).unwrap();
    match Mp4Writer::parameter_sets(&video, &rows, &frames) {
        Err(ExportFailure::Refused(why)) => assert!(why.contains("lost them at its start"), "{why}"),
        other => panic!("not refused: {other:?}"),
    }
    std::fs::remove_file(video).ok();
}


#[test]
fn b_frames_are_refused_before_anything_is_written() {
    assert_eq!(slice_kind(&IDR), Some(2));
    assert_eq!(slice_kind(&P), Some(0));
    assert_eq!(slice_kind(&B), Some(1));
    assert_eq!(slice_kind(&SPS), None);

    let dir = temp("recording-b");
    let manifest = write_recording(&dir);
    write_video(&dir.join("devices").join("cam-1"), &b_frame_units());
    let session = crate::recorded_session::RecordedSession::open(&dir).unwrap();
    let out = dir.join("out");
    let req = crate::export::DeviceExportRequest {
        session: &session,
        manifest: &manifest,
        device: &session.devices()[0],
        out_dir: &out,
        eye_tracker_name: "GazeDeck Test",
        episodes: &[],
        not_contained: &[],
        quality: None,
        notes: &crate::export::NotesCsv::default(),
    };
    match crate::export::DeviceExport::write(&req) {
        Err(ExportFailure::Refused(why)) => assert!(why.contains("has B-frames (access unit 2 is one)"), "{why}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(!out.exists());

    // The plan does not refuse the backwards stamps B-frames make (the slice scan did); after a splice the same step is loss, dropped to the next IDR.
    let (video, mut rows) = stream(&b_frame_units().iter().map(|(n, k, _)| (*n, *k, false)).collect::<Vec<_>>());
    for (r, (_, _, f)) in rows.iter_mut().zip(b_frame_units()) {
        r.device_ts = DeviceTime(1000.0 + f / 30.0);
    }
    rows[2].gap_before = true;
    let f = SceneFrames::plan(&rows[..3]).unwrap();
    assert_eq!((f.frames.len(), f.splices, f.non_increasing_stamps), (2, 1, 1));

    // The writer still refuses a B slice it is handed (stamps in decode order) and removes its partial file.
    let (video2, rows2) = stream(&[(&[&SPS, &PPS, &IDR], true, false), (&[&B], false, false)]);
    let frames = SceneFrames::plan(&rows2).unwrap();
    let params = Mp4Writer::parameter_sets(&video2, &rows2, &frames).unwrap();
    let out_mp4 = temp("b.mp4");
    assert!(matches!(Mp4Writer::write(&video2, &frames, &params, frames.t0, &out_mp4), Err(ExportFailure::Refused(_))));
    assert!(!out_mp4.exists());
    for p in [video, video2] {
        std::fs::remove_file(p).ok();
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn past_the_32_bit_limit_the_mp4_writes_a_largesize_mdat_and_co64() {
    let (video, rows) = recorded();
    let frames = SceneFrames::plan(&rows).unwrap();
    let params = Mp4Writer::parameter_sets(&video, &rows, &frames).unwrap();
    let out = temp("large.mp4");
    let summary = Mp4Writer::write_sized(&video, &frames, &params, frames.t0, &out, 0).unwrap();
    let file = std::fs::read(&out).unwrap();
    assert_eq!(summary.bytes, file.len() as u64);
    let top: Vec<String> = boxes(&file).into_iter().map(|(k, _)| k).collect();
    assert_eq!(top, ["ftyp", "mdat", "moov"], "free and mdat merged into one 16-byte header");
    let mdat_at = 32;
    assert_eq!((be32(&file, mdat_at), &file[mdat_at + 4..mdat_at + 8]), (1, &b"mdat"[..]));
    assert_eq!(u64::from_be_bytes(file[mdat_at + 8..mdat_at + 16].try_into().unwrap()), 16 + 35, "largesize");
    let stbl = child(&file, &["moov", "trak", "mdia", "minf", "stbl"]);
    assert!(boxes(stbl).iter().all(|(k, _)| k != "stco"));
    let co64 = child(stbl, &["co64"]);
    let offsets: Vec<usize> =
        (0..be32(co64, 4) as usize).map(|i| u64::from_be_bytes(co64[8 + 8 * i..16 + 8 * i].try_into().unwrap()) as usize).collect();
    assert_eq!(offsets[0], mdat_at + 16, "no sample moved");
    assert_eq!(&file[offsets[0]..offsets[0] + 7], &[0, 0, 0, 3, 0x65, 0x88, 0x10]);
    assert_eq!(&file[offsets[2]..offsets[2] + 7], &[0, 0, 0, 3, 0x65, 0x88, 0x10]);
    for p in [video, out] {
        std::fs::remove_file(p).ok();
    }
}

#[test]
fn high_profile_avcc_carries_the_chroma_fields() {
    let p = AvcParameterSets::new(&SPS, &PPS).unwrap();
    assert_eq!(p.avcc().len(), 1 + 3 + 1 + 1 + 2 + SPS.len() + 1 + 2 + PPS.len());
    // High 4:2:2 (profile_idc 122), 1280x720, 10-bit: the four trailing bytes carry chroma_format_idc 2 and both bit depths minus 8 (2), then no SPS extensions.
    let high: [u8; 11] = [0x67, 0x7a, 0x00, 0x1f, 0xb6, 0xcb, 0x40, 0x28, 0x02, 0xdc, 0x80];
    let p = AvcParameterSets::new(&high, &PPS).unwrap();
    assert_eq!((p.width, p.height), (1280, 720));
    let avcc = p.avcc();
    assert_eq!(&avcc[1..4], &[0x7a, 0x00, 0x1f]);
    assert_eq!(avcc.len(), 1 + 3 + 1 + 1 + 2 + high.len() + 1 + 2 + PPS.len() + 4);
    assert_eq!(&avcc[avcc.len() - 4..], &[0xFC | 2, 0xF8 | 2, 0xF8 | 2, 0]);
}


