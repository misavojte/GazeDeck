//! Engine half of a two-way clock probe: loop, cadence, recording. A tracker supplies only the exchange ([`ClockProbe`]); Neon Time Echo and G3 `system.time` share footer block, raw sidecar and offline analysis.
//!
//! Cadence: [`ProbeCadence::DEFAULT`] = ten exchanges every five seconds, not one burst a minute: a 2 Hz series catches a clock step within seconds and leaves a last reading near stop. Each batch's smallest-RTT exchange is the footer summary; every exchange is recorded raw.
//!
//! Connection: one per probe, reopened after a failed exchange. The first exchange after (re)connect is a warm-up: recorded raw, not summarised. A failure counts once in the footer and retries after the period. Two failed attempts in a row while every stream is up: one WARN device log (toast, CLI line) + one stderr line; while a stream is down the link state already says it, nothing. First answered batch after it: one INFO, re-armed. Latch in the probe task, per activation.
//!
//! Off every packet path: own task and connection, one short lock per batch.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::broadcast;

use crate::device::stream_loop::AuxContext;
use crate::device::{DeviceTelemetry, ProbeExchangeRecord, TimeEchoSample};
use crate::error::NetworkError;
use crate::logging::{emit_device_log, DeviceLogFn};

/// Failed attempts in a row before the operator is told: one period apart, so ~5 s after activation, and a single dropped exchange never toasts.
const WARN_AFTER_FAILURES: u32 = 2;

/// Connect or exchange failed on the network: the operator can check it.
pub(crate) const PROBE_SILENT: &str = "Clock probe not answering: this tracker's gaze is timed on this computer by arrival (late by the network delay), so timing against another tracker can be off by tens of ms until it answers. Check the tracker's network or firewall.";
/// The tracker answered in a form GazeDeck does not read: no network fix helps.
pub(crate) const PROBE_NOT_UNDERSTOOD: &str = "Clock probe reply not understood: this tracker's gaze is timed on this computer by arrival (late by the network delay), so timing against another tracker can be off by tens of ms. The tracker's firmware may answer in a form this GazeDeck does not read; note its firmware version.";
pub(crate) const PROBE_BACK: &str = "Clock probe answering again.";

/// Edge-triggered outage report; footer `time_echo.failures` counts magnitude.
#[derive(Default)]
struct Outage {
    failed_in_row: u32,
    warned: bool,
}

impl Outage {
    fn failed(&mut self, dev_id: u32, log: &DeviceLogFn, telemetry: &DeviceTelemetry, e: &NetworkError) {
        self.failed_in_row = self.failed_in_row.saturating_add(1);
        // Link down: the link state says it; warned once later if the probe still fails with every stream up.
        if self.warned || self.failed_in_row < WARN_AFTER_FAILURES || !telemetry.links_settled() {
            log::debug!("[probe {dev_id}] clock probe attempt failed: {e}");
            return;
        }
        self.warned = true;
        let sentence = match e {
            NetworkError::Payload(_) | NetworkError::Json { .. } | NetworkError::HttpStatus { .. } => PROBE_NOT_UNDERSTOOD,
            _ => PROBE_SILENT,
        };
        emit_device_log(log, dev_id, "WARN", sentence);
        log::warn!("[probe {dev_id}] clock probe failed {} attempts in a row: {e}", self.failed_in_row);
    }

    /// The tracker answered (a batch summarised, or every exchange guarded out).
    fn answered(&mut self, dev_id: u32, log: &DeviceLogFn) {
        self.failed_in_row = 0;
        if std::mem::take(&mut self.warned) {
            emit_device_log(log, dev_id, "INFO", PROBE_BACK);
            log::info!("[probe {dev_id}] clock probe answering again");
        }
    }
}

/// A tracker's two-way clock exchange; the engine never learns the protocol.
pub trait ClockProbe: Send {
    /// Footer `time_echo.method`: protocol and device stamp resolution.
    const METHOD: &'static str;

    /// One exchange via [`crate::device::ProbeExchange`]; `Err` ends this connection, reconnect after the next period.
    fn exchange(&mut self) -> impl Future<Output = Result<ProbeExchangeRecord, NetworkError>> + Send;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeCadence {
    /// Exchanges per batch, after the warm-up on a fresh connection.
    pub exchanges: u32,
    pub period: Duration,
}

impl ProbeCadence {
    /// Ten exchanges every five seconds.
    pub const DEFAULT: Self = Self { exchanges: 10, period: Duration::from_secs(5) };
}

/// Spawn the probe task; `connect` is called at start and after every failure.
pub fn spawn_clock_probe<P, F, Fut>(aux: &AuxContext, cadence: ProbeCadence, connect: F)
where
    P: ClockProbe + 'static,
    F: Fn() -> Fut + Send + 'static,
    Fut: Future<Output = Result<P, NetworkError>> + Send + 'static,
{
    let dev_id = aux.dev_id;
    let telemetry = aux.telemetry.clone();
    let stop = aux.stop();
    tokio::spawn(run_probe(dev_id, telemetry, aux.log.clone(), stop, cadence, connect));
}

/// The loop behind [`spawn_clock_probe`], separate so a test can script probe and stop.
pub(crate) async fn run_probe<P, F, Fut>(
    dev_id: u32,
    telemetry: Arc<DeviceTelemetry>,
    log: DeviceLogFn,
    mut stop: broadcast::Receiver<()>,
    cadence: ProbeCadence,
    connect: F,
) where
    P: ClockProbe,
    F: Fn() -> Fut,
    Fut: Future<Output = Result<P, NetworkError>>,
{
    let mut probe: Option<P> = None;
    let mut outage = Outage::default();
    loop {
        if probe.is_none() {
            let connected = tokio::select! {
                _ = stop.recv() => return,
                r = connect() => r,
            };
            match connected {
                Ok(p) => probe = Some(p),
                Err(e) => {
                    telemetry.note_time_echo_failure();
                    outage.failed(dev_id, &log, &telemetry, &e);
                    tokio::select! {
                        _ = stop.recv() => return,
                        () = tokio::time::sleep(cadence.period) => {}
                    }
                    continue;
                }
            }
            // A fresh connection: the first exchange is the warm-up.
            let Some(p) = probe.as_mut() else { continue };
            let outcome = tokio::select! {
                _ = stop.recv() => return,
                r = run_batch(p, cadence.exchanges, true, Some(&telemetry)) => r,
            };
            finish_batch(dev_id, &telemetry, &log, &mut outage, outcome, &mut probe);
        } else if let Some(p) = probe.as_mut() {
            let outcome = tokio::select! {
                _ = stop.recv() => return,
                r = run_batch(p, cadence.exchanges, false, Some(&telemetry)) => r,
            };
            finish_batch(dev_id, &telemetry, &log, &mut outage, outcome, &mut probe);
        }
        tokio::select! {
            _ = stop.recv() => return,
            () = tokio::time::sleep(cadence.period) => {}
        }
    }
}

fn finish_batch<P>(
    dev_id: u32,
    telemetry: &DeviceTelemetry,
    log: &DeviceLogFn,
    outage: &mut Outage,
    outcome: Result<Option<TimeEchoSample>, NetworkError>,
    probe: &mut Option<P>,
) {
    match outcome {
        Ok(Some(sample)) => {
            telemetry.record_time_echo(sample);
            outage.answered(dev_id, log);
        }
        // Every exchange was guarded out (host wall clock moved): nothing to summarise, link fine.
        Ok(None) => outage.answered(dev_id, log),
        Err(e) => {
            telemetry.note_time_echo_failure();
            outage.failed(dev_id, log, telemetry, &e);
            *probe = None;
        }
    }
}

/// One batch: `exchanges` (plus a discarded warm-up when `discard_first`), each recorded raw; the summary uses those the guard admits, `Ok(None)` if none. An error ends the batch; earlier exchanges stay recorded.
pub async fn run_batch<P: ClockProbe>(
    probe: &mut P,
    exchanges: u32,
    discard_first: bool,
    telemetry: Option<&DeviceTelemetry>,
) -> Result<Option<TimeEchoSample>, NetworkError> {
    let total = exchanges + u32::from(discard_first);
    let mut results: Vec<(f64, f64)> = Vec::with_capacity(exchanges as usize);
    for i in 0..total {
        let record = probe.exchange().await?;
        if let Some(t) = telemetry {
            t.record_probe_exchange(record);
        }
        if i == 0 && discard_first {
            continue;
        }
        if let Some(r) = record.offset() {
            results.push(r);
        }
    }
    Ok(TimeEchoSample::from_exchanges(P::METHOD, &results))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn quiet_log() -> DeviceLogFn {
        Arc::new(|_, _, _, _| {})
    }

    type Lines = Arc<parking_lot::Mutex<Vec<(String, String)>>>;

    /// A log recording `(level, message)` of each device line, all General.
    fn captured() -> (DeviceLogFn, Lines) {
        let lines = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let l = lines.clone();
        let log: DeviceLogFn = Arc::new(move |_, level: &str, msg: &str, topic| {
            assert_eq!(topic, crate::logging::LogTopic::General);
            l.lock().push((level.to_string(), msg.to_string()));
        });
        (log, lines)
    }

    fn timed_out() -> NetworkError {
        NetworkError::Io { context: "connect".into(), source: std::io::Error::new(std::io::ErrorKind::TimedOut, "timed out") }
    }

    /// Runs the loop until `secs`: connection k fails with `fail(k)` (`None`: connects, its exchanges failing at `exchange_fail`).
    async fn run_script(
        telemetry: Arc<DeviceTelemetry>,
        log: DeviceLogFn,
        secs: u64,
        fail: impl Fn(u32) -> Option<NetworkError> + Send + Sync + 'static,
        exchange_fail: Vec<u32>,
    ) {
        let (stop_tx, stop_rx) = broadcast::channel::<()>(1);
        let connects = Arc::new(AtomicU32::new(0));
        let fail = Arc::new(fail);
        let connect = move || {
            let k = connects.fetch_add(1, Ordering::SeqCst);
            let outcome = fail(k);
            let fail_at = exchange_fail.clone();
            async move {
                match outcome {
                    Some(e) => Err(e),
                    None => Ok(Scripted { offset_ms: 0.0, n: 0, fail_at }),
                }
            }
        };
        let cadence = ProbeCadence { exchanges: 2, period: Duration::from_secs(5) };
        let handle = tokio::spawn(run_probe(1, telemetry, log, stop_rx, cadence, connect));
        tokio::time::sleep(Duration::from_millis(secs * 1000 + 500)).await;
        stop_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(1), handle).await.expect("stops on signal").unwrap();
    }

    fn up() -> Arc<DeviceTelemetry> {
        let t = Arc::new(DeviceTelemetry::default());
        t.link_up("gaze");
        t
    }

    /// Connects fail at t=0, 5, 10: one WARN at the 2nd; t=15 answers: one INFO. Connection 3's 2nd batch (t=20) fails, connect fails at t=25: re-armed, a 2nd WARN; t=30 answers: a 2nd INFO.
    #[tokio::test(start_paused = true)]
    async fn an_outage_warns_once_and_recovery_once() {
        let (log, lines) = captured();
        run_script(up(), log, 30, |k| [0, 1, 2, 4].contains(&k).then(timed_out), vec![3]).await;
        let warn = ("WARN".to_string(), PROBE_SILENT.to_string());
        let back = ("INFO".to_string(), PROBE_BACK.to_string());
        assert_eq!(*lines.lock(), vec![warn.clone(), back.clone(), warn, back]);
        assert!(PROBE_SILENT.contains("timed on this computer by arrival"));
    }

    /// A single failed attempt, then answers: no device line.
    #[tokio::test(start_paused = true)]
    async fn one_failed_attempt_does_not_warn() {
        let (log, lines) = captured();
        run_script(up(), log, 12, |k| (k == 0).then(timed_out), vec![]).await;
        assert!(lines.lock().is_empty(), "{:?}", lines.lock());
    }

    /// A reply GazeDeck cannot read names no network remedy; while a stream is down the link state speaks, the probe says nothing.
    #[tokio::test(start_paused = true)]
    async fn the_outage_sentence_names_its_cause_and_waits_for_the_link() {
        let (log, lines) = captured();
        run_script(up(), log, 7, |_| Some(NetworkError::Payload("not RFC 3339".into())), vec![]).await;
        assert_eq!(*lines.lock(), vec![("WARN".to_string(), PROBE_NOT_UNDERSTOOD.to_string())]);

        for t in [Arc::new(DeviceTelemetry::default()), with_video(|t| t.link_down("video", 2, "timed out".into()))] {
            let (log, lines) = captured();
            run_script(t, log, 22, |_| Some(timed_out()), vec![]).await;
            assert!(lines.lock().is_empty(), "{:?}", lines.lock());
        }

        // A permanently failed video stream never comes back: gaze is still up, so the dead probe is news.
        let (log, lines) = captured();
        run_script(with_video(|t| t.link_failed("video", "decoder".into())), log, 7, |_| Some(timed_out()), vec![]).await;
        assert_eq!(*lines.lock(), vec![("WARN".to_string(), PROBE_SILENT.to_string())]);
    }

    fn with_video(set: impl Fn(&DeviceTelemetry)) -> Arc<DeviceTelemetry> {
        let t = up();
        set(&t);
        t
    }

    /// Device clock `offset_ms` ahead, 4 ms round trip; fails each exchange index in `fail_at` once.
    struct Scripted {
        offset_ms: f64,
        n: u32,
        fail_at: Vec<u32>,
    }

    impl ClockProbe for Scripted {
        const METHOD: &'static str = "scripted";
        async fn exchange(&mut self) -> Result<ProbeExchangeRecord, NetworkError> {
            let i = self.n;
            self.n += 1;
            if self.fail_at.contains(&i) {
                return Err(NetworkError::Payload(format!("scripted failure at {i}")));
            }
            let t1 = 1_772_000_000.0 + f64::from(i) * 0.5;
            let rtt_ms = 4.0 + f64::from(i % 3);
            let t2 = t1 + rtt_ms / 1000.0;
            Ok(ProbeExchangeRecord {
                host_send_s: t1,
                host_recv_s: t2,
                device_s: (t1 + t2) / 2.0 + self.offset_ms / 1000.0,
                rtt_ms,
            })
        }
    }

    /// One batch: the warm-up is recorded raw but not summarised; the summary is the smallest round trip's offset.
    #[tokio::test]
    async fn a_batch_records_every_exchange_raw_and_summarises_all_but_the_warm_up() {
        let t = DeviceTelemetry::default();
        let mut p = Scripted { offset_ms: 250.0, n: 0, fail_at: vec![] };
        let s = run_batch(&mut p, 6, true, Some(&t)).await.unwrap().unwrap();
        assert_eq!(s.n, 6, "six counted, the warm-up not among them");
        assert_eq!(s.method, "scripted");
        assert!((s.offset_ms_min_rtt - 250.0).abs() < 1e-9);
        assert!((s.rtt_ms_min - 4.0).abs() < 1e-9);
        let (raw, dropped) = t.take_probe_exchanges();
        assert_eq!((raw.len(), dropped), (7, 0), "the warm-up is raw evidence too");
        assert!((raw[0].host_send_s - 1_772_000_000.0).abs() < 1e-9);
    }

    /// A failing exchange ends the batch with earlier exchanges already recorded.
    #[tokio::test]
    async fn a_failed_exchange_ends_the_batch_but_keeps_what_completed() {
        let t = DeviceTelemetry::default();
        let mut p = Scripted { offset_ms: 0.0, n: 0, fail_at: vec![3] };
        let err = run_batch(&mut p, 6, false, Some(&t)).await.unwrap_err();
        assert!(err.to_string().contains("failure at 3"), "{err}");
        assert_eq!(t.take_probe_exchanges().0.len(), 3);
    }

    /// Connects, runs batches, records a summary per batch, reconnects after a failed batch (counted once), ends on stop. Time is paused: deterministic.
    #[tokio::test(start_paused = true)]
    async fn the_loop_reconnects_after_a_failure_and_stops_on_signal() {
        let telemetry = Arc::new(DeviceTelemetry::default());
        let (stop_tx, stop_rx) = broadcast::channel::<()>(1);
        let connects = Arc::new(AtomicU32::new(0));
        let c = connects.clone();
        let connect = move || {
            let k = c.fetch_add(1, Ordering::SeqCst);
            async move {
                // First connection dies at its exchange 7 (warm-up + 5, then 1 into the next batch); later ones live.
                Ok(Scripted { offset_ms: -116.0, n: 0, fail_at: if k == 0 { vec![7] } else { vec![] } })
            }
        };
        let cadence = ProbeCadence { exchanges: 5, period: Duration::from_secs(5) };
        let handle = tokio::spawn(run_probe(7, telemetry.clone(), quiet_log(), stop_rx, cadence, connect));

        // Batch 1 at t=0; batch 2 fails at its 2nd exchange and reconnects; batch 3 at t=10; batch 4 at t=15.
        tokio::time::sleep(Duration::from_millis(15_500)).await;
        stop_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(1), handle).await.expect("stops on signal").unwrap();

        assert_eq!(connects.load(Ordering::SeqCst), 2, "one reconnect after the failed batch");
        let (samples, failures) = telemetry.take_time_echo();
        assert_eq!(failures, 1);
        assert_eq!(samples.len(), 3, "batches 1, 3 and 4 summarised; the failed one not");
        // Stamps near 1.77e9 s: a difference of two is exact to ~2.4e-4 ms.
        assert!(
            samples.iter().all(|s| (s.offset_ms_min_rtt + 116.0).abs() < 1e-3 && s.n == 5),
            "{samples:?}"
        );
        let (raw, dropped) = telemetry.take_probe_exchanges();
        // 6 + 1 (before the failure) + 6 + 5.
        assert_eq!((raw.len(), dropped), (18, 0));
    }
}
