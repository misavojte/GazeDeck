//! `ConsumerWriter`: the session-level writer for consumer echoes, pongs and notes.

use super::*;


pub(super) enum ConsumerEvent {
    Row(u64, f64, ConsumerRow),
    Stop,
}

#[derive(Debug, Default)]
pub(super) struct ConsumerOutcome {
    pub(super) truncated: bool,
}

/// Writer for [`CONSUMER_FILE`]: own OS thread behind a bounded channel, so a 200 Hz echo stream
/// costs one `try_send` and a slow disk drops counted rows instead of stalling a socket.
pub(super) struct ConsumerWriter {
    /// Operator-log handle lent by the first device, so overflow onset reaches the toast (channel
    /// 2). `None` only with no devices.
    pub(super) log: Option<(u32, crate::logging::DeviceLogFn)>,
    pub(super) sender: SyncSender<ConsumerEvent>,
    pub(super) thread_handle: Mutex<Option<JoinHandle<ConsumerOutcome>>>,
    pub(super) seq: AtomicU64,
    pub(super) echo_rows: AtomicU64,
    pub(super) pong_rows: AtomicU64,
    pub(super) note_rows: AtomicU64,
    /// Inbound frames that were neither a well-formed echo nor JSON. Counted, never stored.
    pub(super) malformed: AtomicU64,
    pub(super) dropped: AtomicU64,
    pub(super) lagged: AtomicU64,
    pub(super) overflow_reported: AtomicBool,
    /// Failed writes: read live and at stop (footer `totals.consumer_io_failures`).
    pub(super) write_failures: Arc<AtomicU64>,
}

impl ConsumerWriter {
    /// `open_sink` supplies the (buffered) sink, so a test can refuse writes.
    pub(super) fn new<W: Write + SyncToDisk + Send + 'static>(
        session_dir: &Path,
        log: Option<(u32, crate::logging::DeviceLogFn)>,
        open_sink: impl FnOnce(&Path) -> std::io::Result<W>,
    ) -> std::io::Result<Self> {
        let mut enc = ZstdEncoder::new(open_sink(session_dir)?, 3)?;
        let (tx, rx) = mpsc::sync_channel::<ConsumerEvent>(2048);
        let write_failures = Arc::new(AtomicU64::new(0));
        let mut failures = WriteFailures::new(write_failures.clone(), log.clone(), "Consumer echoes", session_dir, "totals.consumer_io_failures");
        let thread_handle = thread::spawn(move || {
            let mut scratch = Vec::with_capacity(512);
            let mut held = Vec::new();
            while let Ok(ev) = rx.recv() {
                match ev {
                    ConsumerEvent::Row(seq, wall_ts, row) => {
                        let env = Enveloped { seq, wall_ts, row: &row };
                        if let Err(e) = write_row(&env, &mut scratch, &mut enc, &mut held) {
                            failures.note("consumer rows (echoes, notes)", &e);
                        }
                    }
                    ConsumerEvent::Stop => break,
                }
            }
            let truncated = match finish_rows(enc, &mut held) {
                Ok(()) => false,
                Err(e) => {
                    // Typical marker study never fills a zstd block: the close is where it fails.
                    failures.note("consumer rows (echoes, notes)", &e);
                    true
                }
            };
            ConsumerOutcome { truncated }
        });
        Ok(Self {
            log,
            sender: tx,
            thread_handle: Mutex::new(Some(thread_handle)),
            seq: AtomicU64::new(0),
            echo_rows: AtomicU64::new(0),
            pong_rows: AtomicU64::new(0),
            note_rows: AtomicU64::new(0),
            malformed: AtomicU64::new(0),
            lagged: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            overflow_reported: AtomicBool::new(false),
            write_failures,
        })
    }

    pub(super) fn emit(&self, arrival_wall_s: f64, row: ConsumerRow) {
        let kind = row.kind;
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        match self.sender.try_send(ConsumerEvent::Row(seq, arrival_wall_s, row)) {
            Ok(()) => {
                let counter = match kind {
                    ConsumerRowKind::Echo => &self.echo_rows,
                    ConsumerRowKind::Pong => &self.pong_rows,
                    ConsumerRowKind::Note => &self.note_rows,
                };
                counter.fetch_add(1, Ordering::Relaxed);
            }
            Err(e) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                // Edge-triggered: a line per drop would feed the overload. Also reaches the
                // operator toast (channel 2).
                if !self.overflow_reported.swap(true, Ordering::Relaxed) {
                    log::warn!(
                        "recording: consumer row dropped; the writer channel is full ({e:?}). \
                         Further drops are counted in footer totals.consumer_drops."
                    );
                    if let Some((dev_id, log)) = &self.log {
                        crate::logging::emit_device_log(
                            log,
                            *dev_id,
                            "WARN",
                            "Consumer echoes are being dropped; the disk is not keeping up. The \
                             consumer record will have gaps; free disk space or stop the session.",
                        );
                    }
                }
            }
        }
    }

    pub(super) fn note_malformed(&self) {
        self.malformed.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn stop(&self) -> (ConsumerOutcome, bool) {
        let _ = self.sender.send(ConsumerEvent::Stop);
        let Some(handle) = self.thread_handle.lock().take() else {
            return (ConsumerOutcome::default(), false);
        };
        match handle.join() {
            Ok(outcome) => (outcome, false),
            Err(e) => {
                log::error!("recording: consumer writer thread panicked: {e:?}");
                (ConsumerOutcome::default(), true)
            }
        }
    }
}
