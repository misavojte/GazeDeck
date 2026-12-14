//! A partial video write, or a sink whose length cannot be read, never shifts the video index:
//! every row names exactly the bytes of the NALs it groups.

use super::tests::{nal, new_session, temp_base};
use super::*;
use std::sync::atomic::AtomicU32;

/// Marks a NAL the sink takes in part: first body byte (index 5).
const POISON: u8 = 0xBB;
const PARTIAL: usize = 7;

fn poison(body_len: usize) -> bytes::Bytes {
    let mut v = vec![0x00, 0x00, 0x00, 0x01, 0x61];
    v.extend(std::iter::repeat_n(POISON, body_len));
    bytes::Bytes::from(v)
}

#[derive(Default)]
struct VideoState {
    bytes: Mutex<Vec<u8>>,
    refuse_next: AtomicBool,
    len_fails: AtomicU32,
    len_fails_after_poison: AtomicU32,
    len_queries: AtomicU64,
    write_calls: AtomicU64,
}

#[derive(Clone)]
struct VideoTestSink(Arc<VideoState>);
impl std::io::Write for VideoTestSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let s = &self.0;
        s.write_calls.fetch_add(1, Ordering::SeqCst);
        if s.refuse_next.swap(false, Ordering::SeqCst) {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        let n = if buf.get(5) == Some(&POISON) {
            s.refuse_next.store(true, Ordering::SeqCst);
            s.len_fails.store(s.len_fails_after_poison.load(Ordering::SeqCst), Ordering::SeqCst);
            PARTIAL.min(buf.len())
        } else {
            buf.len()
        };
        s.bytes.lock().extend_from_slice(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl SyncToDisk for VideoTestSink {
    fn sync_to_disk(&self) -> std::io::Result<()> {
        Ok(())
    }
}
impl VideoSink for VideoTestSink {
    fn len(&self) -> std::io::Result<u64> {
        let s = &self.0;
        s.len_queries.fetch_add(1, Ordering::SeqCst);
        let failing = s.len_fails.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| match n {
            0 => None,
            u32::MAX => Some(u32::MAX),
            n => Some(n - 1),
        });
        if failing.is_ok() {
            return Err(std::io::Error::other("the handle is gone"));
        }
        Ok(s.bytes.lock().len() as u64)
    }
}

#[derive(Clone, Default)]
struct SharedRows(Arc<Mutex<Vec<u8>>>);
impl SyncToDisk for SharedRows {
    fn sync_to_disk(&self) -> std::io::Result<()> {
        Ok(())
    }
}
impl std::io::Write for SharedRows {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn session_with(base: &Path, video: &Arc<VideoState>) -> (Recording, SharedRows) {
    let mut sess = new_session(base);
    let index = SharedRows::default();
    let ix = index.clone();
    let v = VideoTestSink(video.clone());
    let writer = DeviceWriter::new(
        &sess.session_dir, 7, "Pupil Neon 1", Vec::new(), 0, 1.0, None, None,
        Arc::default(), Arc::new(|_: u32, _: &str, _: &str, _| {}),
        move |_: &Path| Ok(DeviceSinks { poses: SharedRows::default(), gazes: SharedRows::default(), index: ix, video: v, video_name: "video.h264".into() }),
    )
    .expect("writer");
    sess.device_writers.insert(7, writer);
    (sess, index)
}

#[derive(serde::Deserialize, Debug)]
struct IndexRow {
    device_ts: Option<f64>,
    offset: u64,
    len: u64,
    gap_before: bool,
}

fn index_rows(base: &Path, index: &SharedRows) -> Vec<IndexRow> {
    let path = base.join("video_index.jsonl.zst");
    std::fs::write(&path, &*index.0.lock()).unwrap();
    let (rows, complete) = crate::recording_format::read_jsonl_zst::<IndexRow>(&path).expect("index reads back");
    assert!(complete, "the index is whole");
    rows
}

struct Expect(Option<f64>, Vec<bytes::Bytes>, bool);

fn assert_rows(rows: &[IndexRow], expect: &[Expect], video: &[u8]) {
    assert_eq!(rows.len(), expect.len(), "one row per expected unit: {rows:?}");
    for (i, (row, Expect(ts, nals, gap))) in rows.iter().zip(expect).enumerate() {
        let want: Vec<u8> = nals.iter().flat_map(|n| n.iter().copied()).collect();
        let end = row.offset + row.len;
        assert!(end <= video.len() as u64, "row {i} {row:?} ends beyond the video ({} bytes)", video.len());
        let got = &video[row.offset as usize..end as usize];
        assert_eq!(got, &want[..], "row {i} {row:?} names the bytes of its NALs");
        assert!(got.starts_with(&[0, 0, 0, 1]), "row {i} starts with a start code");
        assert!(!got.contains(&POISON), "row {i} holds no partial bytes");
        assert_eq!(row.device_ts, *ts, "row {i}");
        assert_eq!(row.gap_before, *gap, "row {i} gap_before");
    }
}

fn integrity_counts(sess: &Recording) -> (u64, u64) {
    let integrity = sess.stop().expect("footer.json is written");
    let footer: Value =
        serde_json::from_str(&std::fs::read_to_string(sess.session_dir.join("footer.json")).unwrap()).unwrap();
    let from_footer = footer["devices"][0]["integrity"]["io_failures"].as_u64().unwrap();
    (integrity.devices[0].io_failures, from_footer)
}

fn wait_until(what: &str, cond: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !cond() {
        assert!(std::time::Instant::now() < deadline, "timed out waiting until {what}");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// A NAL taken in part as a unit's first (a) and middle (b), and with an upstream splice on the
/// next NAL (double latch).
#[test]
fn video_index_offsets_survive_a_partial_video_write() {
    let base = temp_base();
    let video = Arc::new(VideoState::default());
    let (sess, _) = session_with(&base, &video);
    for i in 0..20 {
        sess.emit_video(7, nal(1, 40), Some(DeviceTime(1000.0 + f64::from(i) * 0.033)), false);
    }
    sess.stop().expect("stop");
    assert_eq!(video.len_queries.load(Ordering::SeqCst), 1, "whole writes query the length once, at start");
    std::fs::remove_dir_all(&base).ok();

    let base = temp_base();
    let video = Arc::new(VideoState::default());
    let (sess, index) = session_with(&base, &video);
    let mut expect = Vec::new();
    let emit = |n: &bytes::Bytes, ts: Option<f64>, gap: bool| sess.emit_video(7, n.clone(), ts.map(DeviceTime), gap);

    let (sps, idr, s1) = (nal(7, 8), nal(5, 100), nal(1, 40));
    emit(&sps, None, false);
    emit(&idr, Some(1.0), false);
    emit(&s1, Some(1.033), false);
    expect.push(Expect(Some(1.0), vec![sps, idr], false));
    expect.push(Expect(Some(1.033), vec![s1], false));

    emit(&poison(60), Some(1.066), false);
    let (s3, s4a, s4b) = (nal(1, 30), nal(1, 20), nal(1, 25));
    emit(&s3, Some(1.1), false);
    emit(&s4a, Some(1.133), false);
    emit(&s4b, Some(1.133), false);
    expect.push(Expect(Some(1.1), vec![s3], true));
    expect.push(Expect(Some(1.133), vec![s4a, s4b], false));

    let (a, c, s6) = (nal(1, 33), nal(1, 44), nal(1, 15));
    emit(&a, Some(1.2), false);
    emit(&poison(80), Some(1.2), false);
    emit(&c, Some(1.2), false);
    emit(&s6, Some(1.233), false);
    expect.push(Expect(Some(1.2), vec![a], false));
    expect.push(Expect(Some(1.2), vec![c], true));
    expect.push(Expect(Some(1.233), vec![s6], false));

    // Double latch: failed write then a NAL with an upstream splice: one spliced row, one failure.
    emit(&poison(10), Some(1.3), false);
    let (p, s8) = (nal(7, 8), nal(5, 50));
    emit(&p, None, true);
    emit(&s8, Some(1.333), false);
    expect.push(Expect(Some(1.333), vec![p, s8], true));

    wait_until("the writer counted three failures", || sess.write_failures() == 3);
    let live = sess.write_failures();
    let (stopped, footer) = integrity_counts(&sess);
    assert_eq!((live, stopped, footer), (3, 3, 3), "each partial write is one failure, everywhere");

    let bytes = video.bytes.lock().clone();
    assert_eq!(bytes.iter().filter(|&&b| b == POISON).count(), 3 * (PARTIAL - 5), "the partial bytes are in the sink");
    assert_rows(&index_rows(&base, &index), &expect, &bytes);
    assert_eq!(video.len_queries.load(Ordering::SeqCst), 1 + 3, "one query at start, one per partial write");
    std::fs::remove_dir_all(&base).ok();
}

/// After a failed write whose length read fails too, no NAL is written until the length reads again
/// (each dropped NAL is one failure). Stopping meanwhile flushes the pending unit of whole NALs;
/// live count, `stop` and footer agree.
#[test]
fn video_writes_wait_for_a_known_offset_after_a_failed_length_read() {
    let base = temp_base();
    let video = Arc::new(VideoState::default());
    video.len_fails_after_poison.store(1 + 3, Ordering::SeqCst);
    let (sess, index) = session_with(&base, &video);
    let mut expect = Vec::new();
    let emit = |n: &bytes::Bytes, ts: f64, gap: bool| sess.emit_video(7, n.clone(), Some(DeviceTime(ts)), gap);

    let s0 = nal(5, 60);
    emit(&s0, 2.0, false);
    expect.push(Expect(Some(2.0), vec![s0], false));
    emit(&poison(40), 2.033, false);
    let dropped: Vec<_> = (0..3).map(|i| nal(1, 70 + i)).collect();
    for (i, d) in dropped.iter().enumerate() {
        emit(d, 2.066 + i as f64 * 0.033, false);
    }
    let (r1, r2) = (nal(1, 21), nal(1, 22));
    emit(&r1, 2.2, false);
    emit(&r2, 2.233, false);
    expect.push(Expect(Some(2.2), vec![r1], true));
    expect.push(Expect(Some(2.233), vec![r2], false));
    wait_until("the writer resumed", || video.bytes.lock().len() == 65 + PARTIAL + 26 + 27);
    assert_eq!(sess.write_failures(), 1 + 3, "the partial write and each dropped NAL");

    video.len_fails_after_poison.store(u32::MAX, Ordering::SeqCst);
    let a = nal(1, 31);
    emit(&a, 2.3, false);
    emit(&poison(50), 2.3, false);
    emit(&nal(1, 32), 2.3, false);
    emit(&nal(1, 33), 2.333, false);
    expect.push(Expect(Some(2.3), vec![a], false));
    wait_until("the writer counted every failure", || sess.write_failures() == 4 + 3);
    let live = sess.write_failures();
    let (stopped, footer) = integrity_counts(&sess);
    assert_eq!((live, stopped, footer), (7, 7, 7), "live, stop and footer agree");
    assert_eq!(video.len_fails.load(Ordering::SeqCst), u32::MAX, "stopped while the offset was unknown");

    let bytes = video.bytes.lock().clone();
    for d in &dropped {
        assert!(!bytes.windows(d.len()).any(|w| w == &d[..]), "a NAL dropped while the offset was unknown is not in the sink");
    }
    let rows = index_rows(&base, &index);
    let max_end = rows.iter().map(|r| r.offset + r.len).max().unwrap();
    assert!(max_end <= bytes.len() as u64, "no row reaches beyond the video");
    assert_rows(&rows, &expect, &bytes);
    std::fs::remove_dir_all(&base).ok();
}

/// A sink whose length cannot be read at start refuses the recording.
#[test]
fn recording_start_refuses_when_the_video_length_cannot_be_read() {
    let base = temp_base();
    let sess = new_session(&base);
    let video = Arc::new(VideoState::default());
    video.len_fails.store(u32::MAX, Ordering::SeqCst);
    let v = VideoTestSink(video.clone());
    let refused = DeviceWriter::new(
        &sess.session_dir, 7, "Pupil Neon 1", Vec::new(), 0, 1.0, None, None,
        Arc::default(), Arc::new(|_: u32, _: &str, _: &str, _| {}),
        move |_: &Path| Ok(DeviceSinks { poses: SharedRows::default(), gazes: SharedRows::default(), index: SharedRows::default(), video: v, video_name: "video.h264".into() }),
    );
    let Err(e) = refused else { panic!("the writer started with no video offset") };
    let msg = e.to_string();
    assert!(msg.contains("Pupil Neon 1") && msg.contains("video.h264"), "names the device and the video file: {msg}");
    let device_dirs = sess.session_dir.join("devices").display().to_string();
    assert!(!msg.contains(&device_dirs), "names no folder Opening deletes on this error: {msg}");
    assert!(msg.contains("the handle is gone"), "carries the cause: {msg}");
    assert_eq!(video.write_calls.load(Ordering::SeqCst), 0, "no write reached the sink");
    sess.stop().ok();
    std::fs::remove_dir_all(&base).ok();
}

/// The production sink's length is the bytes on disk after writes through the same append handle
/// (Windows too).
#[test]
fn file_video_sink_length_is_the_bytes_on_disk() {
    let base = temp_base();
    std::fs::create_dir_all(&base).unwrap();
    let mut sinks = DeviceSinks::open(&base, "h264").expect("open");
    assert_eq!(sinks.video.len().expect("length of a new file"), 0);
    let (a, b) = (nal(5, 100), nal(1, 40));
    sinks.video.write_all(&a).unwrap();
    assert_eq!(sinks.video.len().unwrap(), a.len() as u64);
    sinks.video.write_all(&b).unwrap();
    let on_disk = std::fs::metadata(base.join("video.h264")).unwrap().len();
    assert_eq!(on_disk, (a.len() + b.len()) as u64);
    assert_eq!(sinks.video.len().unwrap(), on_disk);
    drop(sinks);
    std::fs::remove_dir_all(&base).ok();
}
