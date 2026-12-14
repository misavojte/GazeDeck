//! A failed write reaches the operator (toast), the live status and the footer, and
//! `Recording::stop` hands back the footer's completeness.

use super::tests::{dummy_gaze, nal, new_session, single_device_reg, temp_base, two_device_regs};
use super::*;
use crate::logging::LogTopic;
use std::sync::atomic::AtomicU32;

type LogLines = Arc<Mutex<Vec<(u32, String, String, LogTopic)>>>;

fn capturing_log() -> (crate::logging::DeviceLogFn, LogLines) {
    let lines: LogLines = Arc::default();
    let sink = lines.clone();
    let log: crate::logging::DeviceLogFn =
        Arc::new(move |id: u32, level: &str, msg: &str, topic| sink.lock().push((id, level.to_string(), msg.to_string(), topic)));
    (log, lines)
}

fn footer_of(sess: &Recording) -> Value {
    serde_json::from_str(&std::fs::read_to_string(sess.session_dir.join("footer.json")).expect("footer.json")).unwrap()
}

/// The first failure of a device's recording is one ERROR toast naming the device and the remedy;
/// stream, folder and error go to the log line. Later ones are counted only. Each device and
/// recording gets its own.
#[test]
fn write_failure_logs_once_per_device_and_counts_every_failure() {
    let (log, lines) = capturing_log();
    let dir = std::path::Path::new("D:/rec/s1/devices/neon");
    let (a, b) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    let mut dev_a = WriteFailures::new(a.clone(), Some((1, log.clone())), "Neon A", dir, "integrity.io_failures");
    let mut dev_b = WriteFailures::new(b.clone(), Some((2, log.clone())), "Neon B", dir, "integrity.io_failures");
    let disk_full = std::io::Error::other("There is not enough space on the disk");
    let ((), warns) = crate::logging::capture_log(|| {
        dev_a.note("gazes", &disk_full);
        for _ in 0..4 {
            dev_a.note("video", &disk_full);
        }
        dev_b.note("video index", &disk_full);
        dev_b.note("poses", &disk_full);
    });
    assert_eq!(a.load(Ordering::Relaxed), 5, "every failure is counted");
    assert_eq!(b.load(Ordering::Relaxed), 2);
    {
        let got = lines.lock();
        assert_eq!(got.len(), 2, "one message per device: {got:?}");
        let (id, level, msg, topic) = &got[0];
        assert_eq!((*id, level.as_str()), (1, "ERROR"));
        assert!(got.iter().all(|l| l.3 == LogTopic::WriteFailures), "the GUI reads the topic, not the text: {topic:?}");
        assert_eq!(
            msg,
            "Neon A: disk write failed, rows are missing from this recording. Stop, free disk space, then start a new recording.",
            "device, then one order of action; no stream, folder or OS error"
        );
        assert_eq!((got[1].0, got[1].1.as_str()), (2, "ERROR"));
        assert!(got[1].2.starts_with("Neon B:"), "{}", got[1].2);
    }
    assert_eq!(warns.len(), 2, "one WARN per device: {warns:?}");
    assert!(warns.iter().all(|(level, _)| *level == log::Level::Warn), "{warns:?}");
    let line = &warns[0].1;
    assert!(line.starts_with("recording:"), "{line}");
    for needle in ["gazes", "D:/rec/s1/devices/neon", "not enough space", "integrity.io_failures"] {
        assert!(line.contains(needle), "log line keeps stream, folder, error, footer key: {needle:?} missing from {line}");
    }
    assert!(warns.iter().all(|(_, l)| !l.contains("vidence")), "retired word: {warns:?}");
    let a2 = Arc::new(AtomicU64::new(0));
    let mut dev_a_next = WriteFailures::new(a2.clone(), Some((1, log)), "Neon A", dir, "integrity.io_failures");
    dev_a_next.note("poses", &disk_full);
    dev_a_next.note("poses", &disk_full);
    assert_eq!(a2.load(Ordering::Relaxed), 2);
    let got = lines.lock();
    assert_eq!(got.len(), 3, "the new recording reports its own first failure");
    assert_eq!((got[2].0, got[2].1.as_str(), got[2].3), (1, "ERROR", LogTopic::WriteFailures));
    assert!(got[2].2.starts_with("Neon A:"));
}

/// Channel overflow is one WARN toast and one WARN log record per device per recording; the toast
/// is led by the device's name, the record names the footer key.
#[test]
fn overflow_warning_names_device_once() {
    let base = temp_base();
    let sess = new_session(&base);
    let (log, lines) = capturing_log();
    let rows = |s: &Arc<SinkState>| std::io::BufWriter::with_capacity(64, TestSink(s.clone()));
    let (poses, gz, ix, vid) =
        (Arc::new(SinkState::default()), Arc::new(SinkState::default()), Arc::new(SinkState::default()), Arc::new(SinkState::default()));
    let writer = DeviceWriter::new(
        &sess.session_dir, 7, "Neon A", Vec::new(), 0, 1.0, None, None,
        Arc::default(), log,
        |_: &Path| Ok(DeviceSinks { poses: rows(&poses), gazes: rows(&gz), index: rows(&ix), video: TestSink(vid.clone()), video_name: "video.h264".into() }),
    )
    .expect("writer");
    let ((), warns) = crate::logging::capture_log(|| {
        writer.report_overflow_once("gaze", &"full");
        writer.report_overflow_once("pose", &"full");
    });
    assert_eq!(warns.len(), 1, "one WARN per device per recording: {warns:?}");
    let (level, line) = &warns[0];
    assert_eq!(*level, log::Level::Warn);
    assert!(line.starts_with("recording:"), "{line}");
    assert!(line.contains("integrity.channel_overflow_drops"), "{line}");
    let got = lines.lock().clone();
    assert_eq!(
        got,
        [(7, "WARN".to_string(), "Neon A: the disk is not keeping up, recorded rows will have gaps. Free disk space or stop the session.".to_string(), LogTopic::General)],
        "drops, not failed writes: no persistent home, so General (toasted)"
    );
    drop(writer);
    std::fs::remove_dir_all(&base).ok();
}

struct Refusing;
impl std::io::Write for Refusing {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::StorageFull.into())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct TakesThenRefuses(Vec<u8>, usize);
impl std::io::Write for TakesThenRefuses {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let room = self.1.saturating_sub(self.0.len());
        if room == 0 {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        let n = room.min(buf.len());
        self.0.extend_from_slice(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Unserialisable;
impl Serialize for Unserialisable {
    fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom("not a row"))
    }
}

/// A failed write and a failed serialisation come back to the caller. A row taken in part is
/// committed and its tail written before the next row; rows refused meanwhile are absent whole (no
/// half line).
#[test]
fn write_row_reports_a_failed_write() {
    let mut scratch = Vec::new();
    let mut held = Vec::new();
    let row = serde_json::json!({ "seq": 1 });
    assert!(write_row(&row, &mut scratch, &mut Refusing, &mut held).is_err(), "a refused write is an error");
    assert!(held.is_empty(), "nothing was taken, so nothing is held");

    let mut sink = Vec::new();
    assert!(write_row(&Unserialisable, &mut scratch, &mut sink, &mut held).is_err(), "a serialise failure is an error");
    assert!(sink.is_empty(), "and writes nothing");
    write_row(&row, &mut scratch, &mut sink, &mut held).expect("a working sink takes the row");
    assert_eq!(sink, b"{\"seq\":1}\n");

    let mut partial = TakesThenRefuses(Vec::new(), 4);
    write_row(&row, &mut scratch, &mut partial, &mut held).expect("a row taken in part is committed");
    assert_eq!(held, b"q\":1}\n", "its tail is held");
    let second = serde_json::json!({ "seq": 2 });
    assert!(write_row(&second, &mut scratch, &mut partial, &mut held).is_err(), "the tail still fails: refused");
    partial.1 = usize::MAX;
    let third = serde_json::json!({ "seq": 3 });
    write_row(&third, &mut scratch, &mut partial, &mut held).expect("the sink recovered");
    assert!(held.is_empty());
    assert_eq!(partial.0, b"{\"seq\":1}\n{\"seq\":3}\n", "the tail first, the refused row absent, whole lines");
}

#[derive(Default)]
struct SinkState {
    fail_next: AtomicU32,
    fail_all: AtomicBool,
    sync_fails: AtomicBool,
    refused: AtomicU64,
    accepted: AtomicU64,
    bytes: Mutex<Vec<u8>>,
}

#[derive(Clone)]
struct TestSink(Arc<SinkState>);
impl std::io::Write for TestSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let s = &self.0;
        let once = s.fail_next.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok();
        if once || s.fail_all.load(Ordering::SeqCst) {
            s.refused.fetch_add(1, Ordering::SeqCst);
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        s.bytes.lock().extend_from_slice(buf);
        s.accepted.fetch_add(buf.len() as u64, Ordering::SeqCst);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if self.0.fail_all.load(Ordering::SeqCst) {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        Ok(())
    }
}

impl SyncToDisk for TestSink {
    fn sync_to_disk(&self) -> std::io::Result<()> {
        if self.0.sync_fails.load(Ordering::SeqCst) {
            return Err(std::io::ErrorKind::Other.into());
        }
        Ok(())
    }
}

impl VideoSink for TestSink {
    fn len(&self) -> std::io::Result<u64> {
        Ok(self.0.bytes.lock().len() as u64)
    }
}

#[derive(Serialize, serde::Deserialize, PartialEq, Debug)]
struct NumberedRow {
    i: u64,
    pad: String,
}

fn noisy_row(i: u64, state: &mut u64) -> NumberedRow {
    let pad = (0..24)
        .map(|_| {
            *state ^= *state << 13;
            *state ^= *state >> 7;
            *state ^= *state << 17;
            format!("{:x}", *state & 0xffff)
        })
        .collect();
    NumberedRow { i, pad }
}

/// Through the production stack over a sink that fails `k` times then recovers: every `Ok` row
/// reads back, no `Err` row does, the file is whole.
#[test]
fn rows_after_a_failed_write_read_back() {
    let state = Arc::new(SinkState::default());
    let mut enc = ZstdEncoder::new(std::io::BufWriter::with_capacity(256, TestSink(state.clone())), 3).unwrap();
    let (mut scratch, mut held, mut rng) = (Vec::new(), Vec::new(), 0x9E37_79B9_7F4A_7C15_u64);
    let (mut ok, mut failed) = (Vec::new(), 0u64);
    let (mut injected, mut i) = (0u64, 0u64);
    let mut write = |n: u64, until_met: bool| {
        let stop_at = i + n;
        while i < stop_at && !(until_met && state.fail_next.load(Ordering::SeqCst) == 0) {
            let row = noisy_row(i, &mut rng);
            match write_row(&row, &mut scratch, &mut enc, &mut held) {
                Ok(()) => ok.push(row),
                Err(_) => failed += 1,
            }
            i += 1;
        }
    };
    write(1500, false);
    for _ in 0..2 {
        state.fail_next.store(3, Ordering::SeqCst);
        injected += 3;
        write(100_000, true);
        write(500, false);
    }
    let total = i;
    assert_eq!(state.fail_next.load(Ordering::SeqCst), 0, "every injected failure was met by a row");
    assert_eq!(state.refused.load(Ordering::SeqCst), injected);
    // Each refusal fails one row, except one that met the tail of a row taken in part.
    assert!(failed > 0 && failed <= injected, "failed {failed} of {injected} refusals");
    finish_rows(enc, &mut held).expect("the disk recovered");

    let base = temp_base();
    std::fs::create_dir_all(&base).unwrap();
    let path = base.join("rows.jsonl.zst");
    std::fs::write(&path, &*state.bytes.lock()).unwrap();
    let (read, complete) = crate::recording_format::read_jsonl_zst::<NumberedRow>(&path).expect("readable");
    assert!(complete, "the stream is whole");
    assert_eq!(read.len() as u64 + failed, total);
    assert_eq!(read, ok, "exactly the rows that returned Ok, in order");
    std::fs::remove_dir_all(&base).ok();
}

fn wait_until(what: &str, cond: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !cond() {
        assert!(std::time::Instant::now() < deadline, "timed out waiting until {what}");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Real failed writes in the device writer (gazes, video, index) reach one ERROR toast, the live
/// count, `stop`'s return and the footer, all equal.
#[test]
fn device_writer_failed_writes_reach_log_status_and_footer() {
    let base = temp_base();
    let mut sess = new_session(&base);
    let (log, lines) = capturing_log();
    let (gz, vid, ix) = (Arc::new(SinkState::default()), Arc::new(SinkState::default()), Arc::new(SinkState::default()));
    gz.fail_all.store(true, Ordering::SeqCst);
    ix.fail_all.store(true, Ordering::SeqCst);
    // Small buffers so a compressed block meets the sink at once.
    let rows = |s: &Arc<SinkState>| std::io::BufWriter::with_capacity(64, TestSink(s.clone()));
    let poses = Arc::new(SinkState::default());
    let writer = DeviceWriter::new(
        &sess.session_dir, 7, "Pupil Neon 1", Vec::new(), 0, 1.0, None, None,
        Arc::default(), log,
        |_: &Path| Ok(DeviceSinks { poses: rows(&poses), gazes: rows(&gz), index: rows(&ix), video: TestSink(vid.clone()), video_name: "video.h264".into() }),
    )
    .expect("writer");
    sess.device_writers.insert(7, writer);

    // Gaze and index fail; video lands, so units close and index rows are written (the video byte
    // count says when a batch drained).
    let (mut emitted, mut ts, mut gazes, mut units) = (0u64, 1000.0, 0u64, 0u64);
    for _ in 0..60 {
        for _ in 0..200 {
            sess.emit_gaze(7, dummy_gaze(ts));
            gazes += 1;
            let n = nal(1, 40);
            emitted += n.len() as u64;
            sess.emit_video(7, n, Some(DeviceTime(ts)), false);
            units += 1;
            ts += 0.005;
        }
        wait_until("the batch is written", || vid.accepted.load(Ordering::SeqCst) == emitted);
        if gz.refused.load(Ordering::SeqCst) > 0 && ix.refused.load(Ordering::SeqCst) > 0 {
            break;
        }
    }
    assert!(gz.refused.load(Ordering::SeqCst) > 0, "gaze writes failed");
    assert!(ix.refused.load(Ordering::SeqCst) > 0, "index writes failed");
    vid.fail_all.store(true, Ordering::SeqCst);
    for _ in 0..5 {
        sess.emit_video(7, nal(1, 40), Some(DeviceTime(ts)), false);
        ts += 0.005;
    }
    wait_until("the video writes fail", || vid.refused.load(Ordering::SeqCst) == 5);
    // Two NALs of one new unit: the first closes the previous unit, the second writes no index row,
    // so once its bytes land every earlier failure is counted.
    vid.fail_all.store(false, Ordering::SeqCst);
    for _ in 0..2 {
        let n = nal(1, 40);
        emitted += n.len() as u64;
        sess.emit_video(7, n, Some(DeviceTime(ts)), false);
    }
    units += 1;
    wait_until("the writer drained", || vid.accepted.load(Ordering::SeqCst) == emitted);
    let live = sess.write_failures();

    for s in [&gz, &ix] {
        s.fail_all.store(false, Ordering::SeqCst);
    }
    let integrity = sess.stop().expect("footer.json is written");

    // Every failed write is exactly one row or NAL missing.
    let rows_in = |s: &SinkState, name: &str| {
        let path = base.join(name);
        std::fs::write(&path, &*s.bytes.lock()).unwrap();
        let (rows, complete) =
            crate::recording_format::read_jsonl_zst::<Value>(&path).expect("the stream reads back");
        assert!(complete, "{name} is whole after the disk recovered");
        rows.len() as u64
    };
    let missing = (gazes - rows_in(&gz, "gazes.jsonl.zst")) + (units - rows_in(&ix, "index.jsonl.zst")) + 5;
    assert!(missing > 5, "gaze or index rows are missing");
    assert_eq!(live, missing, "the live count is one per row or NAL that never reached the disk");
    let dev = &integrity.devices[0];
    assert_eq!(dev.io_failures, live, "stop returns the live count");
    assert!(!dev.complete);
    assert!(dev.truncated_streams.is_empty(), "the close itself succeeded");
    let footer = footer_of(&sess);
    assert_eq!(footer["devices"][0]["integrity"]["io_failures"], live, "and so does the footer");
    assert_eq!(footer["devices"][0]["integrity"]["complete"], false);

    let errors: Vec<_> = lines.lock().iter().filter(|(_, level, _, _)| level == "ERROR").cloned().collect();
    assert_eq!(errors.len(), 1, "one toast for the whole recording: {errors:?}");
    assert_eq!(errors[0].0, 7);
    std::fs::remove_dir_all(&base).ok();
}

/// The live count is the writer threads' counters summed; a new recording starts at 0.
#[test]
fn recording_write_failures_reads_the_writers_live_count() {
    let base = temp_base();
    let sess = Recording::new_in(base.clone(), Some("two".into()), two_device_regs()).expect("open");
    assert_eq!(sess.write_failures(), 0);
    let ids: Vec<u32> = sess.device_writers.keys().copied().collect();
    sess.device_writers[&ids[0]].write_failures.fetch_add(3, Ordering::Relaxed);
    sess.device_writers[&ids[1]].write_failures.fetch_add(4, Ordering::Relaxed);
    assert_eq!(sess.write_failures(), 7, "summed over devices");
    sess.stop().expect("footer.json is written");

    let next = new_session(&base);
    assert_eq!(next.write_failures(), 0, "a new recording starts at zero");
    next.stop().expect("footer.json is written");
    std::fs::remove_dir_all(&base).ok();
}

fn assert_matches_footer(integrity: &RecordingIntegrity, footer: &Value) {
    let devices = footer["devices"].as_array().unwrap();
    assert_eq!(integrity.devices.len(), devices.len());
    for (got, entry) in integrity.devices.iter().zip(devices) {
        let f = &entry["integrity"];
        assert_eq!(serde_json::json!(got.device_id), entry["device_id"]);
        assert_eq!(serde_json::json!(got.label), entry["label"]);
        assert_eq!(serde_json::json!(got.complete), f["complete"]);
        assert_eq!(serde_json::json!(got.io_failures), f["io_failures"]);
        assert_eq!(serde_json::json!(got.truncated_streams), f["truncated_streams"]);
        assert_eq!(serde_json::json!(got.writer_panicked), f["writer_panicked"]);
        let lost: u64 = ["channel_overflow_drops", "gaze_queue_drops", "pump_shed_packets", "raw_nal_drops"]
            .iter()
            .map(|k| f[k].as_u64().unwrap())
            .sum();
        assert_eq!(got.lost_before_writing, lost);
    }
    assert_eq!(serde_json::json!(integrity.journal_complete), footer["totals"]["journal_complete"]);
    assert_eq!(serde_json::json!(integrity.journal_io_failures), footer["totals"]["journal_io_failures"]);
    assert_eq!(serde_json::json!(integrity.journal_truncated), footer["totals"]["journal_truncated"]);
    assert_eq!(serde_json::json!(integrity.consumer_complete), footer["totals"]["consumer_complete"]);
}

/// `stop` returns each device's and the session streams' integrity, equal to the footer, complete
/// and incomplete.
#[test]
fn stop_returns_each_devices_footer_integrity() {
    let base = temp_base();
    let sess = new_session(&base);
    sess.emit_gaze(7, dummy_gaze(1000.0));
    let clean = sess.stop().expect("footer.json is written");
    assert_matches_footer(&clean, &footer_of(&sess));
    assert!(clean.complete() && clean.devices[0].complete && clean.devices[0].lost_before_writing == 0);
    assert_eq!((clean.journal_io_failures, clean.journal_truncated, clean.journal_complete), (0, false, true));

    let mut regs = single_device_reg();
    let telemetry = Arc::new(crate::telemetry::DeviceTelemetry::default());
    regs[0].clock = telemetry.clone();
    let lossy = Recording::new_in(base.clone(), Some("lossy".into()), regs).expect("open");
    lossy.emit_gaze(7, dummy_gaze(1000.0));
    for _ in 0..3 {
        telemetry.note_gaze_queue_drop();
    }
    let got = lossy.stop().expect("footer.json is written");
    assert_matches_footer(&got, &footer_of(&lossy));
    assert!(!got.complete() && !got.devices[0].complete);
    assert_eq!((got.devices[0].lost_before_writing, got.devices[0].io_failures), (3, 0));
    std::fs::remove_dir_all(&base).ok();
}

/// A footer that cannot be written is the stop's error, naming footer and folder; a second stop
/// writes nothing.
#[test]
fn stop_reports_a_footer_that_could_not_be_written() {
    let base = temp_base();
    let sess = new_session(&base);
    std::fs::create_dir(sess.session_dir.join("footer.json")).unwrap();
    let e = sess.stop().expect_err("the footer could not be written");
    assert!(e.contains("footer.json") && e.contains(&sess.session_dir.display().to_string()), "{e}");

    let ok = new_session(&base);
    ok.stop().expect("footer.json is written");
    std::fs::remove_file(ok.session_dir.join("footer.json")).unwrap();
    ok.stop().expect_err("a second stop is refused");
    assert!(!ok.session_dir.join("footer.json").exists(), "and does not rewrite the footer");
    std::fs::remove_dir_all(&base).ok();
}

/// Refused journal emits and a failed close reach the footer and `stop`'s return and clear
/// `journal_complete`.
#[test]
fn failed_journal_emit_clears_journal_complete() {
    let base = temp_base();
    let sess = new_session(&base);
    sess.emit_gaze(7, dummy_gaze(1000.0));
    sess.journal.count_failure_for_tests();
    sess.journal.count_failure_for_tests();
    let got = sess.stop().expect("footer.json is written");
    let footer = footer_of(&sess);
    assert_matches_footer(&got, &footer);
    assert_eq!((got.journal_io_failures, got.journal_truncated, got.journal_complete), (2, false, false));
    assert_eq!(footer["totals"]["journal_io_failures"], 2);
    assert_eq!(footer["totals"]["journal_complete"], false);
    assert!(!got.complete(), "a journal that lost rows makes the recording incomplete");
    assert!(got.devices[0].complete, "the device itself is whole");

    let cut = new_session(&base);
    cut.journal.truncate_for_tests();
    let got = cut.stop().expect("footer.json is written");
    let footer = footer_of(&cut);
    assert_matches_footer(&got, &footer);
    assert_eq!((got.journal_io_failures, got.journal_truncated, got.journal_complete), (0, true, false));
    assert_eq!(footer["totals"]["journal_truncated"], true);
    assert!(!got.complete());
    std::fs::remove_dir_all(&base).ok();
}

/// Live count = device failures + refused journal emits; after stop it equals the footer's device
/// `io_failures` sum + `totals.journal_io_failures`.
#[test]
fn journal_failures_count_in_live_write_failures() {
    let base = temp_base();
    let sess = new_session(&base);
    sess.count_write_failures_for_tests(7, 1);
    sess.journal.count_failure_for_tests();
    let live = sess.write_failures();
    assert_eq!(live, 2, "one device failure plus one journal failure");
    sess.stop().expect("footer.json is written");
    let footer = footer_of(&sess);
    let devices: u64 =
        footer["devices"].as_array().unwrap().iter().map(|d| d["integrity"]["io_failures"].as_u64().unwrap()).sum();
    assert_eq!(devices, 1);
    assert_eq!(live, devices + footer["totals"]["journal_io_failures"].as_u64().unwrap());
    std::fs::remove_dir_all(&base).ok();
}

fn read_back(sess: &Recording) -> Option<RecordingIntegrity> {
    RecordingIntegrity::from_footer(&footer_of(sess))
}

/// The footer read back is what `stop` returned, clean and with a refusing disk (io failures,
/// truncated stream, channel-overflow loss, incomplete journal).
#[test]
fn footer_integrity_reads_back_what_stop_returned() {
    let base = temp_base();
    let clean_sess = new_session(&base);
    clean_sess.emit_gaze(7, dummy_gaze(1000.0));
    let clean = clean_sess.stop().expect("footer.json is written");
    assert!(clean.complete());
    assert_eq!(read_back(&clean_sess), Some(clean));

    let mut sess = new_session(&base);
    let (log, _lines) = capturing_log();
    let (gz, vid, ix, poses) =
        (Arc::new(SinkState::default()), Arc::new(SinkState::default()), Arc::new(SinkState::default()), Arc::new(SinkState::default()));
    let rows = |s: &Arc<SinkState>| std::io::BufWriter::with_capacity(64, TestSink(s.clone()));
    let writer = DeviceWriter::new(
        &sess.session_dir, 7, "Pupil Neon 1", Vec::new(), 0, 1.0, None, None,
        Arc::default(), log,
        |_: &Path| Ok(DeviceSinks { poses: rows(&poses), gazes: rows(&gz), index: rows(&ix), video: TestSink(vid.clone()), video_name: "video.h264".into() }),
    )
    .expect("writer");
    sess.device_writers.insert(7, writer);
    gz.fail_all.store(true, Ordering::SeqCst);
    for i in 0..50 {
        sess.emit_gaze(7, dummy_gaze(1000.0 + f64::from(i) * 0.005));
    }
    sess.count_write_failures_for_tests(7, 2);
    sess.device_writers[&7].dropped_count.fetch_add(2, Ordering::Relaxed);
    sess.journal.count_failure_for_tests();
    let failing = sess.stop().expect("footer.json is written");
    let dev = &failing.devices[0];
    assert!(!failing.complete() && !dev.complete);
    assert!(dev.io_failures >= 2, "{dev:?}");
    assert!(!dev.truncated_streams.is_empty(), "the gaze close failed: {dev:?}");
    assert_eq!(dev.lost_before_writing, 2, "channel overflow counts as lost before writing");
    assert!(!failing.journal_complete && failing.journal_io_failures == 1);
    assert_eq!(read_back(&sess), Some(failing), "one formula: the footer reads back what stop returned");
    std::fs::remove_dir_all(&base).ok();
}

/// Every key the writer puts in the footer is required: a missing flag, counter, cause or `devices`
/// array reads as unknown, never complete.
#[test]
fn footer_without_integrity_keys_reads_as_unknown() {
    let footer = |device: Value, totals: Value| serde_json::json!({"totals": totals, "devices": [device]});
    let full_totals =
        serde_json::json!({"journal_complete": true, "consumer_complete": true, "journal_io_failures": 0, "journal_truncated": false});
    let device = serde_json::json!({"device_id": 3, "label": "Neon", "integrity": {
        "complete": true, "io_failures": 0, "truncated_streams": [], "writer_panicked": false,
        "channel_overflow_drops": 0, "gaze_queue_drops": 0, "pump_shed_packets": 0, "raw_nal_drops": 0}});
    let current = RecordingIntegrity::from_footer(&footer(device.clone(), full_totals.clone())).expect("a current footer reads");
    assert!(current.complete());

    let mut no_flag = device.clone();
    no_flag["integrity"].as_object_mut().unwrap().remove("complete");
    assert_eq!(RecordingIntegrity::from_footer(&footer(no_flag, full_totals.clone())), None);
    for key in ["journal_complete", "consumer_complete"] {
        let mut t = full_totals.clone();
        t.as_object_mut().unwrap().remove(key);
        assert_eq!(RecordingIntegrity::from_footer(&footer(device.clone(), t)), None, "{key}");
    }
    assert_eq!(RecordingIntegrity::from_footer(&serde_json::json!({"totals": full_totals})), None, "no devices");
    let mut no_id = device.clone();
    no_id.as_object_mut().unwrap().remove("device_id");
    assert_eq!(RecordingIntegrity::from_footer(&footer(no_id, full_totals.clone())), None, "no device_id");

    for key in ["pump_shed_packets", "raw_nal_drops", "truncated_streams", "writer_panicked"] {
        let mut d = device.clone();
        d["integrity"].as_object_mut().unwrap().remove(key);
        assert_eq!(RecordingIntegrity::from_footer(&footer(d, full_totals.clone())), None, "{key}");
    }
    for key in ["journal_io_failures", "journal_truncated"] {
        let mut t = full_totals.clone();
        t.as_object_mut().unwrap().remove(key);
        assert_eq!(RecordingIntegrity::from_footer(&footer(device.clone(), t)), None, "{key}");
    }
    let mut unlabelled = device.clone();
    unlabelled.as_object_mut().unwrap().remove("label");
    let got = RecordingIntegrity::from_footer(&footer(unlabelled, full_totals)).expect("a label is optional");
    assert_eq!(got.devices[0].label, "device 3");
}

/// A note row whose `raw` text is incompressible, so zstd hands blocks to the sink early.
fn noisy_note(i: u64, state: &mut u64) -> ConsumerRow {
    let pad: String = (0..100).map(|_| noisy_row(i, state).pad).collect();
    ConsumerRow {
        kind: ConsumerRowKind::Note,
        peer: "127.0.0.1:1".into(),
        device_id: None,
        device_ts: None,
        recv_ms_k: None,
        done_ms_k: None,
        rtt_ms: None,
        raw: Some(Value::String(pad)),
    }
}

/// Consumer writer over a test sink on `sess`, logging to a capture as device 7.
fn refusable_consumer(sess: &mut Recording) -> (Arc<SinkState>, LogLines) {
    let (log, lines) = capturing_log();
    let state = Arc::new(SinkState::default());
    let sink = state.clone();
    sess.consumer = ConsumerWriter::new(&sess.session_dir, Some((7, log)), move |_: &Path| {
        Ok(std::io::BufWriter::with_capacity(64, TestSink(sink)))
    })
    .expect("consumer writer");
    (state, lines)
}

/// A consumer stream whose sink refuses every write: one ERROR toast, live count, footer.
#[test]
fn consumer_write_failure_logs_once() {
    let base = temp_base();
    let mut sess = new_session(&base);
    let (state, lines) = refusable_consumer(&mut sess);
    state.fail_all.store(true, Ordering::SeqCst);
    let mut rng = 0x9E37_79B9_7F4A_7C15_u64;
    // One burst, under the 2048-row channel: no drops.
    for i in 0..1000 {
        sess.emit_consumer(1_772_000_000.0 + i as f64, noisy_note(i, &mut rng));
    }
    wait_until("the consumer failures are live", || sess.write_failures() > 0);
    let live = sess.write_failures();
    let got = sess.stop().expect("footer.json is written");
    let footer = footer_of(&sess);
    let totals = &footer["totals"];
    assert!(totals["consumer_io_failures"].as_u64().unwrap() >= live);
    assert_eq!(totals["consumer_drops"], 0);
    assert_eq!(totals["consumer_complete"], false);
    assert!(!got.consumer_complete && !got.complete());
    let lines = lines.lock();
    let errors: Vec<_> = lines.iter().filter(|(_, level, _, _)| level == "ERROR").collect();
    assert_eq!(errors.len(), 1, "{lines:?}");
    let (id, _, msg, topic) = errors[0];
    assert_eq!((*id, *topic), (7, LogTopic::WriteFailures));
    assert!(msg.starts_with("Consumer echoes:"), "{msg:?}");
    for needle in ["Stop, free disk space", "start a new recording"] {
        assert!(msg.contains(needle), "{needle:?} missing from {msg:?}");
    }
    assert!(!msg.contains(&sess.session_dir.display().to_string()), "folder is in the log only: {msg:?}");
    assert!(!msg.contains("Evidence") && !msg.contains("consumer rows"), "{msg:?}");
    assert!(!msg.contains("or stop"), "one order of action: {msg:?}");
    std::fs::remove_dir_all(&base).ok();
}

/// Live count = device + journal + consumer; after stop equals the footer's three totals, and the
/// footer reads the shared counter.
#[test]
fn consumer_failures_count_in_live_write_failures() {
    let base = temp_base();
    let sess = new_session(&base);
    sess.count_write_failures_for_tests(7, 1);
    sess.journal.count_failure_for_tests();
    sess.consumer.write_failures.fetch_add(1, Ordering::Relaxed);
    let live = sess.write_failures();
    assert_eq!(live, 3);
    sess.stop().expect("footer.json is written");
    let footer = footer_of(&sess);
    let devices: u64 =
        footer["devices"].as_array().unwrap().iter().map(|d| d["integrity"]["io_failures"].as_u64().unwrap()).sum();
    let t = &footer["totals"];
    assert_eq!(t["consumer_io_failures"], 1);
    assert_eq!(live, devices + t["journal_io_failures"].as_u64().unwrap() + t["consumer_io_failures"].as_u64().unwrap());
    std::fs::remove_dir_all(&base).ok();
}

/// A notes-only session never fills a zstd block: the stream fails only at close, and that still
/// counts and toasts once.
#[test]
fn consumer_close_failure_counts_and_logs_once() {
    let base = temp_base();
    let mut sess = new_session(&base);
    let (state, lines) = refusable_consumer(&mut sess);
    let mut rng = 0x9E37_79B9_7F4A_7C15_u64;
    for i in 0..5 {
        sess.emit_consumer(1_772_000_000.0 + i as f64, noisy_note(i, &mut rng));
    }
    state.fail_all.store(true, Ordering::SeqCst);
    let got = sess.stop().expect("footer.json is written");
    let footer = footer_of(&sess);
    let t = &footer["totals"];
    assert!(t["consumer_io_failures"].as_u64().unwrap() > 0);
    assert_eq!(t["consumer_drops"], 0);
    assert_eq!(t["consumer_complete"], false);
    assert!(!got.consumer_complete);
    let devices: u64 = got.devices.iter().map(|d| d.io_failures).sum();
    assert_eq!(
        sess.write_failures(),
        devices + got.journal_io_failures + t["consumer_io_failures"].as_u64().unwrap()
    );
    let lines = lines.lock();
    let errors: Vec<_> = lines.iter().filter(|(_, level, _, _)| level == "ERROR").collect();
    assert_eq!(errors.len(), 1, "{lines:?}");
    assert_eq!(errors[0].0, 7);
    assert!(errors[0].2.starts_with("Consumer echoes:"), "{}", errors[0].2);
    std::fs::remove_dir_all(&base).ok();
}

/// Session with a device writer on in-memory sinks; `setup` arms a sink before the stop.
fn stop_with_sinks(setup: impl Fn(&SinkState, &SinkState)) -> (RecordingIntegrity, Recording, PathBuf) {
    let base = temp_base();
    let mut sess = new_session(&base);
    let (log, _lines) = capturing_log();
    let (gz, vid) = (Arc::new(SinkState::default()), Arc::new(SinkState::default()));
    let rows = |s: &Arc<SinkState>| std::io::BufWriter::with_capacity(64, TestSink(s.clone()));
    let (poses, ix) = (Arc::new(SinkState::default()), Arc::new(SinkState::default()));
    let writer = DeviceWriter::new(
        &sess.session_dir, 7, "Pupil Neon 1", Vec::new(), 0, 1.0, None, None,
        Arc::default(), log,
        |_: &Path| Ok(DeviceSinks { poses: rows(&poses), gazes: rows(&gz), index: rows(&ix), video: TestSink(vid.clone()), video_name: "video.h264".into() }),
    )
    .expect("writer");
    sess.device_writers.insert(7, writer);
    setup(&gz, &vid);
    sess.emit_gaze(7, dummy_gaze(1000.0));
    sess.emit_video(7, nal(1, 40), Some(DeviceTime(1000.0)), false);
    let got = sess.stop().expect("footer.json is written");
    (got, sess, base)
}

/// A stream whose data the disk would not take at close is truncated, so the footer never says
/// complete over a lost tail.
#[test]
fn a_stream_that_cannot_reach_disk_is_reported_truncated() {
    let (got, sess, base) = stop_with_sinks(|gz, _| gz.sync_fails.store(true, Ordering::SeqCst));
    let dev = &got.devices[0];
    assert_eq!(dev.truncated_streams, [GAZES_FILE], "{dev:?}");
    assert!(!dev.complete && !got.complete());
    assert_eq!(read_back(&sess), Some(got));
    std::fs::remove_dir_all(&base).ok();
}

/// A video file that cannot be synced is named as opened; streams that synced are not listed.
#[test]
fn a_video_that_cannot_reach_disk_is_reported_truncated() {
    let (got, _sess, base) = stop_with_sinks(|_, vid| vid.sync_fails.store(true, Ordering::SeqCst));
    let dev = &got.devices[0];
    assert_eq!(dev.truncated_streams, ["video.h264"], "{dev:?}");
    assert!(!dev.complete && !got.complete());
    std::fs::remove_dir_all(&base).ok();
}

/// A directory that cannot be synced after the rename leaves the footer in place: stop does not
/// call it unwritten.
#[cfg(unix)]
#[test]
fn a_footer_whose_directory_cannot_sync_is_not_reported_absent() {
    use std::os::unix::fs::PermissionsExt;
    let base = temp_base();
    let sess = new_session(&base);
    // Writable and searchable but not readable: the rename lands, opening the directory to sync it
    // fails.
    let dir = sess.session_dir.clone();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o300)).unwrap();
    let denied = std::fs::File::open(&dir).is_err();
    let stopped = sess.stop();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(denied, "the directory cannot be opened (a superuser can: run unprivileged)");
    let got = stopped.expect("the footer is on disk, so stop does not call it unwritten");
    assert!(got.complete());
    assert_eq!(footer_of(&sess)["totals"]["journal_complete"], true);
    std::fs::remove_dir_all(&base).ok();
}

/// A stream file accepts writes, reports its length (start offset) and syncs (close) through the
/// one handle its open grants; a reopen appends.
#[test]
fn stream_file_syncs_through_its_append_handle() {
    let base = temp_base();
    std::fs::create_dir_all(&base).unwrap();
    let path = base.join("stream.bin");
    for byte in [b"a", b"b"] {
        let mut file = open_stream_file(&path).expect("open");
        file.write_all(byte).unwrap();
        file.sync_to_disk().expect("sync through the append handle");
    }
    let file = open_stream_file(&path).expect("reopen");
    assert_eq!(VideoSink::len(&file).expect("length through the append handle"), 2);
    assert_eq!(std::fs::read(&path).unwrap(), b"ab");
    drop(file);
    std::fs::remove_dir_all(&base).ok();
}
