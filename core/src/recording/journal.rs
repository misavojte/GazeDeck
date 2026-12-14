//! Per-session typed journal: `journal.jsonl.zst`, append-only zstd JSONL of operator-initiated
//! events (validation episode bounds and outcomes, segment markers). `wall_ts` is host wall clock,
//! never crossed with device timestamps.
//! Live scoring does not slice these rows (`validation_complete` scores the in-memory capture);
//! they are the post-hoc contract: an offline tool slices `gazes.jsonl.zst` by `device_ts` against
//! the bounds, recovering the per-device offset from gaze rows' `wall_ts` + `device_ts`. Cancelled
//! episodes are void, rejected results superseded.
//! Rows go through `jsonl::write_row`. A refused emit consumes its `seq`: the gap is the in-band
//! mark, counted in footer `totals.journal_io_failures`.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use parking_lot::Mutex;

pub use crate::recording_format::JournalEvent;
use zstd::stream::write::Encoder as ZstdEncoder;

use crate::recording_format::Enveloped;
use super::jsonl::{finish_rows, SyncToDisk, wall_now, write_held, write_row};

/// One lock guards the stream, row buffers, kept rows, next `seq` and the clock, so file order =
/// `seq` order. [`JournalSink::next_envelope`] is the one place a row gets `seq` + `wall_ts`; it needs
/// the guard. `wall_ts` non-decreasing only while the host clock does not step back.
struct JournalSink<W: Write + SyncToDisk> {
    enc: Option<ZstdEncoder<'static, W>>,
    scratch: Vec<u8>,
    held: Vec<u8>,
    next_seq: u64,
    /// Stamps `wall_ts`. In the sink so only a guard holder can stamp; injected (not a per-call
    /// `_at` stamp like `device_writer`) so tests pin it.
    wall: fn() -> f64,
    /// Every row the stream holds, in file order: what live numbering reads (the open zstd frame
    /// is unreadable mid-write). Operator rows plus one battery reading per device per poll.
    kept: Vec<Enveloped<JournalEvent>>,
}

/// Append-only writer, thread-safe. Generic over the sink so tests drive the production path over a
/// failing writer.
pub struct Journal<W: Write + SyncToDisk = BufWriter<File>> {
    sink: Mutex<JournalSink<W>>,
    rows_written: AtomicU64,
    io_failures: AtomicU64,
    truncated: AtomicBool,
    /// Refuse the next emit as a write failure (app tests cannot fill a disk).
    #[cfg(any(test, feature = "test-hooks"))]
    refuse_next: AtomicBool,
}

/// The journal's account at close, from its counters and flag only: a second `finish` reports the
/// same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JournalOutcome {
    pub rows: u64,
    pub io_failures: u64,
    pub truncated: bool,
}

impl JournalOutcome {
    pub fn complete(&self) -> bool {
        !self.truncated && self.io_failures == 0
    }
}

impl Journal {
    pub fn create(path: &Path) -> std::io::Result<Self> {
        let file = super::jsonl::open_stream_file(path)?;
        Self::over(BufWriter::with_capacity(128 * 1024, file), wall_now)
    }
}

impl<W: Write + SyncToDisk> JournalSink<W> {
    /// Numbers and stamps the next row; `&mut self` = caller holds the guard.
    fn next_envelope(&mut self) -> (u64, f64) {
        let seq = self.next_seq;
        self.next_seq += 1;
        (seq, (self.wall)())
    }
}

impl<W: Write + SyncToDisk> Journal<W> {
    /// The journal over any sink, stamping `wall_ts` from `wall`.
    fn over(w: W, wall: fn() -> f64) -> std::io::Result<Self> {
        Ok(Self {
            sink: Mutex::new(JournalSink {
                enc: Some(ZstdEncoder::new(w, 3)?),
                scratch: Vec::new(),
                held: Vec::new(),
                next_seq: 0,
                wall,
                kept: Vec::new(),
            }),
            rows_written: AtomicU64::new(0),
            io_failures: AtomicU64::new(0),
            truncated: AtomicBool::new(false),
            #[cfg(any(test, feature = "test-hooks"))]
            refuse_next: AtomicBool::new(false),
        })
    }

    /// Assigns the next `seq` and `wall_ts`. `Err` when the row is not in the stream: a refused
    /// write (counted, `seq` consumed) or an emit after `finish` (neither counted nor numbered).
    pub fn emit(&self, event: JournalEvent) -> std::io::Result<()> {
        let mut s = self.sink.lock();
        if s.enc.is_none() {
            return Err(std::io::Error::other("journal already finalised"));
        }
        let (seq, wall_ts) = s.next_envelope();
        let JournalSink { enc, scratch, held, kept, .. } = &mut *s;
        // Unreachable after the check above; an Err here avoids an unwrap panic path.
        let enc = enc.as_mut().ok_or_else(|| std::io::Error::other("journal already finalised"))?;
        let row = Enveloped { seq, wall_ts, row: &event };
        #[cfg(not(any(test, feature = "test-hooks")))]
        let written = write_row(&row, scratch, enc, held);
        #[cfg(any(test, feature = "test-hooks"))]
        let written = if self.refuse_next.swap(false, Ordering::SeqCst) {
            Err(std::io::Error::other("test seam: emit refused"))
        } else {
            write_row(&row, scratch, enc, held)
        };
        match written {
            Ok(()) => {
                self.rows_written.fetch_add(1, Ordering::SeqCst);
                kept.push(Enveloped { seq, wall_ts, row: event });
                Ok(())
            }
            Err(e) => {
                self.io_failures.fetch_add(1, Ordering::SeqCst);
                Err(e)
            }
        }
    }

    /// Every row the stream holds, in file order: refused emits and emits after `finish` absent.
    pub fn rows(&self) -> Vec<Enveloped<JournalEvent>> {
        self.sink.lock().kept.clone()
    }

    /// Refuse the next emit as a write failure: counted, `seq` consumed, row absent.
    #[cfg(any(test, feature = "test-hooks"))]
    pub(super) fn refuse_next_emit(&self) {
        self.refuse_next.store(true, Ordering::SeqCst);
    }

    /// Rows committed (footer `journal_rows`); when truncated, the last may be cut short.
    pub fn row_count(&self) -> u64 {
        self.rows_written.load(Ordering::SeqCst)
    }

    pub fn io_failures(&self) -> u64 {
        self.io_failures.load(Ordering::SeqCst)
    }

    /// `true` once [`Journal::finish`] ran. Never reverts: tells a caller whether a refused `emit`
    /// was the finish or a real failure.
    pub fn is_finished(&self) -> bool {
        self.sink.lock().enc.is_none()
    }

    /// Close: held tail, zstd frame, then the sink, flushed here (a drop would discard the error).
    /// A failed close is truncation. Idempotent.
    pub fn finish(&self) -> JournalOutcome {
        let mut s = self.sink.lock();
        let JournalSink { enc, held, .. } = &mut *s;
        if let Some(enc) = enc.take() {
            if let Err(e) = finish_rows(enc, held) {
                log::warn!("recording: journal finish failed: {e}");
                self.truncated.store(true, Ordering::SeqCst);
            }
        }
        JournalOutcome {
            rows: self.rows_written.load(Ordering::SeqCst),
            io_failures: self.io_failures.load(Ordering::SeqCst),
            truncated: self.truncated.load(Ordering::SeqCst),
        }
    }

    /// Count one refused emit without a disk (recording-level tests).
    #[cfg(test)]
    pub(super) fn count_failure_for_tests(&self) {
        self.io_failures.fetch_add(1, Ordering::SeqCst);
    }

    /// Mark the close failed (recording-level tests).
    #[cfg(test)]
    pub(super) fn truncate_for_tests(&self) {
        self.truncated.store(true, Ordering::SeqCst);
    }
}

/// Dropped without `finish` (aborted stop, panic): push what the encoder holds as a flushed block
/// so every committed row reads back; the frame stays unfinished, so a reader sees the journal
/// incomplete. Never panics.
impl<W: Write + SyncToDisk> Drop for Journal<W> {
    fn drop(&mut self) {
        let s = self.sink.get_mut();
        if let Some(enc) = s.enc.as_mut() {
            if let Err(e) = write_held(enc, &mut s.held).and_then(|()| enc.flush()) {
                log::warn!("recording: journal dropped unfinished, flush failed: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zstd::stream::read::Decoder as ZstdDecoder;
    use std::io::{BufRead, BufReader};
    use std::path::PathBuf;
    use std::sync::Arc;
    use uuid::Uuid;

    fn temp_path() -> PathBuf {
        std::env::temp_dir().join(format!("gazedeck-journal-{}.jsonl.zst", Uuid::new_v4()))
    }

    fn read_rows(path: &Path) -> Vec<serde_json::Value> {
        let f = std::fs::File::open(path).expect("open zst");
        let d = ZstdDecoder::new(f).expect("open zstd decoder");
        BufReader::new(d)
            .lines()
            .map(|l| serde_json::from_str(&l.unwrap()).unwrap())
            .collect()
    }

    #[derive(Default)]
    struct Disk {
        bytes: Vec<u8>,
        /// Total bytes the disk holds; a write past it is refused (taken in part up to it).
        room: Option<usize>,
        refuse_flush: bool,
        refused: u64,
    }

    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Disk>>);
    impl SyncToDisk for Sink {
        fn sync_to_disk(&self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let mut d = self.0.lock();
            let room = d.room.map_or(usize::MAX, |r| r.saturating_sub(d.bytes.len()));
            if room == 0 {
                d.refused += 1;
                return Err(std::io::ErrorKind::StorageFull.into());
            }
            let n = room.min(buf.len());
            d.bytes.extend_from_slice(&buf[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            if self.0.lock().refuse_flush {
                return Err(std::io::ErrorKind::StorageFull.into());
            }
            Ok(())
        }
    }

    fn noisy_cancel(i: u64, state: &mut u64) -> JournalEvent {
        let reason = (0..24)
            .map(|_| {
                *state ^= *state << 13;
                *state ^= *state >> 7;
                *state ^= *state << 17;
                format!("{:x}", *state & 0xffff)
            })
            .collect();
        JournalEvent::ValidationCancel { episode_id: format!("ep-{i}"), reason }
    }

    type Typed = crate::recording_format::Enveloped<JournalEvent>;

    fn read_typed(bytes: &[u8]) -> Result<(Vec<Typed>, bool), crate::recording_format::RowStreamError> {
        let path = temp_path();
        std::fs::write(&path, bytes).unwrap();
        let got = crate::recording_format::read_jsonl_zst::<Typed>(&path);
        std::fs::remove_file(&path).ok();
        got
    }

    /// `wall_ts` exact in binary, so bytes are the same every run (a real clock moves the disk-full
    /// boundary).
    const PINNED_WALL: f64 = 1_762_950_000.125;

    fn journal_on(disk: &Sink) -> Journal<BufWriter<Sink>> {
        Journal::over(BufWriter::with_capacity(128 * 1024, disk.clone()), || PINNED_WALL).unwrap()
    }

    type Committed = Vec<(u64, serde_json::Value)>;

    fn emit_ok(j: &Journal<BufWriter<Sink>>, n: u64, rng: &mut u64, ok: &mut Committed) {
        for _ in 0..n {
            let seq = j.sink.lock().next_seq;
            let ev = noisy_cancel(seq, rng);
            let json = serde_json::to_value(&ev).unwrap();
            j.emit(ev).expect("the disk takes the row");
            ok.push((seq, json));
        }
    }

    /// Fill the disk and emit until the encoder takes a row in part. Every emit up to it commits:
    /// rows wait in the encoder until a block meets the disk.
    fn emit_until_part_take(disk: &Sink, j: &Journal<BufWriter<Sink>>, rng: &mut u64, ok: &mut Committed) {
        {
            let mut d = disk.0.lock();
            d.room = Some(d.bytes.len());
        }
        for _ in 0..10_000 {
            emit_ok(j, 1, rng, ok);
            if !j.sink.lock().held.is_empty() {
                return;
            }
        }
        panic!("the encoder never took a row in part");
    }

    fn committed(rows: &[Typed]) -> Committed {
        rows.iter().map(|r| (r.seq, serde_json::to_value(&r.row).unwrap())).collect()
    }

    /// A row taken in part is committed with its tail held; the next emit is refused and counted;
    /// once the disk recovers the journal reads back whole, every committed row once, the refused
    /// seq absent.
    #[test]
    fn journal_emit_part_write_leaves_no_half_line() {
        let disk = Sink::default();
        let j = journal_on(&disk);
        let (mut rng, mut ok) = (0x9E37_79B9_7F4A_7C15_u64, Vec::new());
        emit_ok(&j, 1500, &mut rng, &mut ok);
        emit_until_part_take(&disk, &j, &mut rng, &mut ok);
        assert!(disk.0.lock().refused > 0, "the disk refused part of a block");

        let refused_seq = j.sink.lock().next_seq;
        let e = j.emit(noisy_cancel(refused_seq, &mut rng));
        assert!(e.is_err(), "the held tail cannot be written, so the next row is refused whole");
        assert_eq!(j.io_failures(), 1);
        assert!(!j.sink.lock().held.is_empty(), "the tail is still held");

        disk.0.lock().room = None;
        emit_ok(&j, 2, &mut rng, &mut ok);
        assert!(j.sink.lock().held.is_empty(), "the tail went first");
        let outcome = j.finish();
        assert_eq!(outcome, JournalOutcome { rows: ok.len() as u64, io_failures: 1, truncated: false });
        assert!(!outcome.complete(), "a refused emit makes the journal incomplete");

        let (rows, complete) = read_typed(&disk.0.lock().bytes).expect("no half line mid-file");
        assert!(complete, "the stream closed whole");
        assert_eq!(committed(&rows), ok, "every committed row once, in seq order, fields intact");
        assert!(rows.iter().all(|r| r.seq != refused_seq), "the refused seq is the gap");
        assert!(rows.windows(2).all(|w| w[0].wall_ts <= w[1].wall_ts));
    }

    /// `rows()` holds what the file holds: refused emits (a held tail blocking the next row, the
    /// test seam) and emits after finish are absent; the part-taken row is there.
    #[test]
    fn journal_rows_exclude_refused_emits() {
        let disk = Sink::default();
        let j = journal_on(&disk);
        let (mut rng, mut ok) = (0x9E37_79B9_7F4A_7C15_u64, Vec::new());
        emit_ok(&j, 1500, &mut rng, &mut ok);
        emit_until_part_take(&disk, &j, &mut rng, &mut ok);
        let refused_seq = j.sink.lock().next_seq;
        assert!(j.emit(noisy_cancel(refused_seq, &mut rng)).is_err(), "held tail refuses the next row");
        disk.0.lock().room = None;
        emit_ok(&j, 2, &mut rng, &mut ok);
        j.refuse_next_emit();
        let seam_seq = j.sink.lock().next_seq;
        assert!(j.emit(noisy_cancel(seam_seq, &mut rng)).is_err());
        emit_ok(&j, 1, &mut rng, &mut ok);
        assert_eq!(j.finish().rows, ok.len() as u64);
        assert!(j.emit(JournalEvent::ValidationComplete { episode_id: "late".into() }).is_err());

        let kept = j.rows();
        let (on_disk, _) = read_typed(&disk.0.lock().bytes).unwrap();
        assert_eq!(committed(&kept), ok, "every Ok emit, once, in seq order");
        assert_eq!(committed(&kept), committed(&on_disk), "kept = file");
        assert!(kept.iter().all(|r| r.seq != refused_seq && r.seq != seam_seq));
    }

    /// A refused `ValidationStart` leaves its episode unpaired in `rows()` as in the file, so
    /// the offline pairing numbers the device's next episode the same from either
    /// (`gazedeck-analysis` `validation_episode`: an unpaired complete takes no number).
    #[test]
    fn journal_rows_number_episodes_as_the_file() {
        let disk = Sink::default();
        let j = journal_on(&disk);
        let start = |id: &str| JournalEvent::ValidationStart { episode_id: id.into(), device_id: 1 };
        let complete = |id: &str| JournalEvent::ValidationComplete { episode_id: id.into() };
        j.emit(start("a")).unwrap();
        j.emit(complete("a")).unwrap();
        j.refuse_next_emit();
        assert!(j.emit(start("b")).is_err());
        assert_eq!(j.io_failures(), 1, "a refused emit is counted like a real write failure");
        j.emit(complete("b")).unwrap();
        j.emit(start("c")).unwrap();
        j.emit(complete("c")).unwrap();
        assert!(!j.finish().complete());
        let (on_disk, _) = read_typed(&disk.0.lock().bytes).unwrap();
        let events = |rows: &[Typed]| -> Vec<String> { rows.iter().map(|r| serde_json::to_string(&r.row).unwrap()).collect() };
        let kept = events(&j.rows());
        assert_eq!(kept.len(), 5, "start b is in neither: {kept:?}");
        assert!(!kept.iter().any(|e| e.contains("validation_start") && e.contains("\"b\"")), "{kept:?}");
        assert_eq!(kept, events(&on_disk));
    }

    /// Pinned clock: byte-identical disk contents, every row carries the pinned `wall_ts`.
    #[test]
    fn journal_pinned_clock_writes_same_bytes() {
        let run = || {
            let disk = Sink::default();
            let j = journal_on(&disk);
            let (mut rng, mut ok) = (0x9E37_79B9_7F4A_7C15_u64, Vec::new());
            emit_ok(&j, 1500, &mut rng, &mut ok);
            assert!(j.finish().complete());
            let bytes = std::mem::take(&mut disk.0.lock().bytes);
            bytes
        };
        let (a, b) = (run(), run());
        assert_eq!(a, b, "same events, same clock: same bytes");
        let (rows, complete) = read_typed(&a).unwrap();
        assert!(complete);
        assert_eq!(rows.len(), 1500);
        assert!(rows.iter().all(|r| r.wall_ts == PINNED_WALL), "every row carries the pinned clock");
    }

    #[test]
    fn journal_create_stamps_host_wall_clock() {
        let path = temp_path();
        let j = Journal::create(&path).unwrap();
        let before = crate::clock::host_wall_s();
        let mut rng = 7_u64;
        for i in 0..3 {
            j.emit(noisy_cancel(i, &mut rng)).unwrap();
        }
        let after = crate::clock::host_wall_s();
        assert!(j.finish().complete());
        let (rows, complete) = read_typed(&std::fs::read(&path).unwrap()).unwrap();
        std::fs::remove_file(&path).ok();
        assert!(complete);
        assert_eq!(rows.len(), 3);
        assert!(
            rows.iter().all(|r| r.wall_ts >= before && r.wall_ts <= after),
            "wall_ts within host wall bounds"
        );
    }

    /// A failed close is truncation, for a sink refusing only the flush and for one refusing every
    /// write (rows sat in the encoder).
    #[test]
    fn journal_close_failure_is_truncated() {
        for refuse_writes in [false, true] {
            let disk = Sink::default();
            {
                let mut d = disk.0.lock();
                d.refuse_flush = true;
                if refuse_writes {
                    d.room = Some(0);
                }
            }
            let j = journal_on(&disk);
            for i in 0..5 {
                j.emit(JournalEvent::ValidationComplete { episode_id: format!("ep-{i}") })
                    .expect("the row sits in the encoder");
            }
            let truncated = JournalOutcome { rows: 5, io_failures: 0, truncated: true };
            let outcome = j.finish();
            assert_eq!(outcome, truncated, "refuse_writes {refuse_writes}");
            assert!(!outcome.complete());
            assert_eq!(j.finish(), truncated, "a second finish reports the same");
            assert!(j.emit(JournalEvent::ValidationComplete { episode_id: "late".into() }).is_err());
            assert_eq!(j.io_failures(), 0, "an emit after finish is not counted");
            assert_eq!(j.sink.lock().next_seq, 5, "and takes no seq");
        }
    }

    /// Dropped without `finish` with a tail held: no panic, reads back incomplete. Disk back: drop
    /// flushes every committed row; still full: what reached the disk is a prefix.
    #[test]
    fn journal_dropped_without_finish_reads_back_incomplete() {
        for disk_back in [true, false] {
            let disk = Sink::default();
            let j = journal_on(&disk);
            let (mut rng, mut ok) = (0x9E37_79B9_7F4A_7C15_u64, Vec::new());
            emit_ok(&j, 1500, &mut rng, &mut ok);
            emit_until_part_take(&disk, &j, &mut rng, &mut ok);
            if disk_back {
                disk.0.lock().room = None;
            }
            drop(j);
            let (rows, complete) = read_typed(&disk.0.lock().bytes).expect("an unfinished journal reads");
            assert!(!complete, "the frame was never finished (disk_back {disk_back})");
            let got = committed(&rows);
            if disk_back {
                assert_eq!(got, ok, "every committed row, whole");
            } else {
                assert!(ok.starts_with(&got), "a prefix of the committed rows: {} of {}", got.len(), ok.len());
            }
        }
    }

    #[test]
    fn concurrent_journal_emits_land_in_seq_order() {
        /// Increasing per call; even ticks sleep, so a clock read outside the guard lets a later
        /// tick reach the lock first.
        fn tick() -> f64 {
            static N: AtomicU64 = AtomicU64::new(0);
            let n = N.fetch_add(1, Ordering::SeqCst);
            if n.is_multiple_of(2) {
                std::thread::sleep(std::time::Duration::from_micros(200));
            }
            n as f64
        }
        let disk = Sink::default();
        let j = Journal::over(BufWriter::new(disk.clone()), tick).unwrap();
        std::thread::scope(|s| {
            for t in 0..8 {
                let j = &j;
                s.spawn(move || {
                    for i in 0..50 {
                        j.emit(JournalEvent::ValidationComplete { episode_id: format!("t{t}-{i}") }).unwrap();
                    }
                });
            }
        });
        assert!(j.finish().complete());
        let (rows, complete) = read_typed(&disk.0.lock().bytes).unwrap();
        assert!(complete);
        let seqs: Vec<u64> = rows.iter().map(|r| r.seq).collect();
        assert_eq!(seqs, (0..400).collect::<Vec<_>>(), "file order is seq order");
        for r in &rows {
            let offset = r.wall_ts - rows[0].wall_ts;
            assert_eq!(offset, r.seq as f64, "wall_ts from seq's critical section: seq {} offset {offset}", r.seq);
        }
    }

    #[test]
    fn round_trip_three_event_types() {
        let path = temp_path();
        let j = Journal::create(&path).unwrap();
        j.emit(JournalEvent::ValidationStart {
            episode_id: "ep-1".into(),
            device_id: 7,
        }).unwrap();
        j.emit(JournalEvent::ValidationComplete {
            episode_id: "ep-1".into(),
        }).unwrap();
        j.emit(JournalEvent::ValidationCancel {
            episode_id: "ep-2".into(),
            reason: "wearer slipped".into(),
        }).unwrap();
        j.emit(JournalEvent::SegmentStart { kind: "free_use".into() }).unwrap();
        j.emit(JournalEvent::SegmentEnd { kind: "free_use".into() }).unwrap();
        assert_eq!(j.row_count(), 5);
        assert!(j.finish().complete());

        let rows = read_rows(&path);
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[3]["type"], "SegmentStart");
        assert_eq!(rows[3]["kind"], "free_use");
        assert_eq!(rows[4]["type"], "SegmentEnd");
        assert_eq!(rows[0]["seq"], 0);
        assert_eq!(rows[1]["seq"], 1);
        assert_eq!(rows[2]["seq"], 2);
        assert_eq!(rows[0]["type"], "ValidationStart");
        assert_eq!(rows[0]["device_id"], 7);
        assert_eq!(rows[1]["type"], "ValidationComplete");
        assert_eq!(rows[2]["type"], "ValidationCancel");
        assert_eq!(rows[2]["reason"], "wearer slipped");

        let t0 = rows[0]["wall_ts"].as_f64().unwrap();
        let t2 = rows[2]["wall_ts"].as_f64().unwrap();
        assert!(t2 >= t0, "wall_ts should be monotonic non-decreasing");

        std::fs::remove_file(&path).ok();
    }

    /// A journal without `BatteryReading` rows reads row for row; a battery row reads back as
    /// written.
    #[test]
    fn journal_without_battery_rows_reads_as_before() {
        let rows = [
            r#"{"seq":0,"wall_ts":1.0,"type":"SceneLagInForce","device_id":1,"lag_ms":0.0,"episode_id":null}"#,
            r#"{"seq":1,"wall_ts":2.0,"type":"SegmentStart","kind":"free_use"}"#,
            r#"{"seq":2,"wall_ts":3.0,"type":"SegmentEnd","kind":"free_use"}"#,
        ];
        for row in rows {
            let ev: JournalEvent = serde_json::from_value(serde_json::from_str(row).unwrap()).unwrap();
            assert!(!matches!(ev, JournalEvent::BatteryReading { .. }), "{row}");
        }
        let row = r#"{"seq":3,"wall_ts":4.0,"type":"BatteryReading","device_id":1,"level_pct":54,"charging":null,"age_s":3}"#;
        let ev: JournalEvent = serde_json::from_value(serde_json::from_str(row).unwrap()).unwrap();
        assert!(matches!(
            ev,
            JournalEvent::BatteryReading { device_id: 1, level_pct: 54, charging: None, age_s: 3 }
        ));
    }

    #[test]
    fn finish_is_idempotent() {
        let path = temp_path();
        let j = Journal::create(&path).unwrap();
        j.emit(JournalEvent::ValidationStart {
            episode_id: "ep".into(),
            device_id: 1,
        }).unwrap();
        assert!(j.finish().complete());
        assert!(j.finish().complete(), "second call: same outcome, no panic");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn emit_after_finish_returns_error() {
        let path = temp_path();
        let j = Journal::create(&path).unwrap();
        assert!(j.finish().complete());
        assert!(j.emit(JournalEvent::ValidationComplete {
            episode_id: "ep".into(),
        }).is_err());
        std::fs::remove_file(&path).ok();
    }
}
