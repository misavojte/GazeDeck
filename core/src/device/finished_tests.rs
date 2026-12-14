//! `DeviceStreams::finished` against the shipping activation: resolves after every session drop, never waits on a backoff, a connect or an aux task. Local tracker (not `conformance.rs`'s): needs sessions reporting their own drop, opens that fail or park, and an aux task ignoring stop.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::camera::{CalibrationData, DistortionModel};
use crate::device::stream_loop::{ActivationConfig, AuxContext};
use crate::trackers::catalogue;
use crate::device::tracker_spec::{Backoff, ServiceSpec, StreamSpec, TrackerSpec};
use crate::device::{
    DeviceBlueprint, DeviceStreams, DeviceTelemetry, DriverError, DriverFinished, GazeRefusal,
    MediaClockView, PacketKind, RawGaze, SessionClock, Tracker, TrackerPacket, TrackerStream,
};
use crate::logging::DeviceLogFn;
use crate::surface::Surface;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Open at once; the session idles. Its Drop sleeps 30 ms before counting, so a guard released before the drop resolves `finished` early.
    SlowDrop,
    /// Open at once; the first read panics (caught by the reader, the stream backs off).
    PanicOnRead,
    /// Every open fails: the stream sleeps in its 10 s backoff.
    FailOpen,
    /// Open never returns.
    ParkOpen,
    /// As `SlowDrop`, plus an aux task that ignores the stop and parks forever.
    AuxParks,
}

#[derive(Default)]
struct Counters {
    opens: AtomicUsize,
    reads: AtomicUsize,
    drops: AtomicUsize,
}

struct Plan {
    mode: Mode,
    counters: Arc<Counters>,
}

static PLANS: Mutex<BTreeMap<String, Plan>> = Mutex::new(BTreeMap::new());

fn plan(key: &str) -> (Mode, Arc<Counters>) {
    let plans = PLANS.lock().unwrap();
    let p = plans.get(key).expect("a plan for every key");
    (p.mode, p.counters.clone())
}

static STREAMS: &[StreamSpec] = &[
    StreamSpec {
        name: "a",
        kinds: &[PacketKind::Gaze],
        // Long enough that waiting it out would blow every bound below.
        backoff: Backoff { initial_ms: 10_000, max_ms: 10_000, refresh_after: None },
        silence_secs: 30,
    },
    StreamSpec {
        name: "b",
        kinds: &[PacketKind::Gaze],
        backoff: Backoff { initial_ms: 10_000, max_ms: 10_000, refresh_after: None },
        silence_secs: 30,
    },
];

static SPEC: TrackerSpec = TrackerSpec {
    device_type: catalogue::TRACKERS[0],
    label_prefix: "FinishedFake",
    video_format: ("h264", "h264-annex-b"),
    clock_remedy: "nothing; this device is imaginary.",
    gaze_diag_every: None,
    gaze_variant_by_len: false,
    discovery: ServiceSpec {
        service_type: "_fake._tcp.local.",
        accepts: |_| false,
        identify: |_| (None, None),
    },
    streams: STREAMS,
};

struct FakeSession {
    mode: Mode,
    counters: Arc<Counters>,
}

impl Drop for FakeSession {
    fn drop(&mut self) {
        if matches!(self.mode, Mode::SlowDrop | Mode::AuxParks) {
            // Stands in for a TEARDOWN write that takes time: a blocking sleep on whichever worker drops the session.
            std::thread::sleep(Duration::from_millis(30));
        }
        self.counters.drops.fetch_add(1, Ordering::SeqCst);
    }
}

impl TrackerStream for FakeSession {
    fn next(
        &mut self,
    ) -> impl std::future::Future<Output = Result<Option<TrackerPacket>, DriverError>> + Send {
        self.counters.reads.fetch_add(1, Ordering::SeqCst);
        let panic = self.mode == Mode::PanicOnRead;
        async move {
            assert!(!panic, "scripted panic in a session read");
            std::future::pending().await
        }
    }
}

impl SessionClock for FakeSession {
    fn session_epoch(&self) -> u64 {
        1
    }

    fn drain_media_state(&self, _out: &mut Vec<MediaClockView>) {}
}

struct FinishedFake;

impl Tracker for FinishedFake {
    const SPEC: &'static TrackerSpec = &SPEC;
    type Session = FakeSession;
    type Setup = String;
    type StreamState = String;

    fn parse_gaze(_: &[u8], w: u32, h: u32) -> Result<RawGaze, GazeRefusal> {
        Ok(RawGaze::from_pixels(1.0, 1.0, true, w, h))
    }

    async fn resolve(cfg: &ActivationConfig, _: &DeviceLogFn) -> Result<String, DriverError> {
        Ok(cfg.address.clone())
    }

    fn stream_state(key: &String, _: &'static StreamSpec) -> Option<String> {
        Some(key.clone())
    }

    async fn open(
        _: &'static StreamSpec,
        _: &ActivationConfig,
        key: &String,
        _: &DeviceLogFn,
    ) -> Result<FakeSession, DriverError> {
        let (mode, counters) = plan(key);
        counters.opens.fetch_add(1, Ordering::SeqCst);
        match mode {
            Mode::FailOpen => Err(DriverError::Network(crate::error::NetworkError::StreamEnded)),
            Mode::ParkOpen => std::future::pending().await,
            _ => Ok(FakeSession { mode, counters }),
        }
    }

    fn spawn_aux(_: &Arc<ActivationConfig>, key: &String, aux: &AuxContext) {
        if plan(key).0 == Mode::AuxParks {
            let stop = aux.stop();
            tokio::spawn(async move {
                let _ignored = stop;
                std::future::pending::<()>().await;
            });
        }
    }

    fn probe<'a>(
        _: &'a crate::device::discovery::DiscoveredDevice,
        _: u32,
        _: DeviceLogFn,
    ) -> futures_util::future::BoxFuture<'a, Result<DeviceBlueprint, DriverError>> {
        unreachable!("never discovered")
    }

    fn ping(_: &DeviceBlueprint) -> futures_util::future::BoxFuture<'_, Result<Option<crate::device::Battery>, DriverError>> {
        unreachable!("never pinged")
    }
}

fn blueprint(key: &str) -> DeviceBlueprint {
    DeviceBlueprint {
        device_type: catalogue::TRACKERS[0],
        device_id_numeric: 1,
        device_id_hardware: key.into(),
        name: "fake".into(),
        label: String::new(),
        address: key.into(),
        port: 80,
        calibration: CalibrationData {
            camera_matrix: nalgebra::Matrix3::new(800.0, 0.0, 800.0, 0.0, 800.0, 600.0, 0.0, 0.0, 1.0),
            distortion_coefficients: vec![0.0; 8],
            distortion_model: DistortionModel::BrownConrady,
            scene_camera_width_px: 1600,
            scene_camera_height_px: 1200,
            rolling_shutter_readout_s: 0.0,
            source: crate::camera::CalibrationSource::SpecDefault,
        },
        configured_gaze_hz: None,
        calibration_miss: None,
        camera_unit_id: None,
        attached_unit_id: None,
    }
}

async fn start(key: &str, mode: Mode) -> (DeviceStreams, Arc<Counters>) {
    let counters = Arc::new(Counters::default());
    PLANS
        .lock()
        .unwrap()
        .insert(key.to_string(), Plan { mode, counters: counters.clone() });
    let log: DeviceLogFn = Arc::new(|_, _, _, _| {});
    let streams = crate::device::stream_loop::start::<FinishedFake>(
        &blueprint(key),
        crate::vision::RegistrationSetup {
            surfaces: Surface::default().into(),
            detection: crate::vision::DetectionConfig::default(),
        },
        log,
        Arc::new(DeviceTelemetry::default()),
    )
    .await
    .expect("the fake offers two streams");
    (streams, counters)
}

async fn until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..1000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("{what} never happened");
}

async fn finished_within(finished: DriverFinished, bound: Duration) -> bool {
    tokio::time::timeout(bound, finished.wait()).await.is_ok()
}

/// Criterion 1: session drops run later on whichever worker cancels the reader and take 30 ms; `finished` must not resolve before both. A guard declared before `session` in `SessionPump`, or held only by the stream task, resolves too early.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn finished_resolves_after_every_stream_session_is_dropped() {
    for i in 0..50 {
        let (mut streams, counters) = start(&format!("slow-drop-{i}"), Mode::SlowDrop).await;
        until("both readers parked in next()", || counters.reads.load(Ordering::SeqCst) == 2).await;
        let finished = streams.take_finished();
        streams.stop();
        assert!(finished_within(finished, Duration::from_secs(1)).await, "round {i}: finished within 1 s");
        assert_eq!(
            counters.drops.load(Ordering::SeqCst),
            2,
            "round {i}: finished resolved before both sessions were dropped"
        );
    }
}

/// Criterion 2: no stream state waits out its backoff or its connect.
async fn assert_prompt(streams: &mut DeviceStreams) {
    let finished = streams.take_finished();
    let t0 = tokio::time::Instant::now();
    streams.stop();
    assert!(finished_within(finished, Duration::from_secs(1)).await, "finished within 1 s");
    let took = t0.elapsed();
    assert!(took < Duration::from_millis(50), "finished took {took:?} virtual after the stop");
}

#[tokio::test(start_paused = true)]
async fn finished_resolves_when_a_stream_panicked() {
    let (mut streams, counters) = start("panicked", Mode::PanicOnRead).await;
    until("both reads panicked", || counters.reads.load(Ordering::SeqCst) == 2).await;
    // Let the caught panics reach the supervisor, which then sleeps its 10 s backoff.
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(counters.drops.load(Ordering::SeqCst), 2, "both panicked sessions are gone");
    assert_prompt(&mut streams).await;
}

#[tokio::test(start_paused = true)]
async fn finished_resolves_when_a_stream_is_in_backoff() {
    let (mut streams, counters) = start("backoff", Mode::FailOpen).await;
    until("both opens failed", || counters.opens.load(Ordering::SeqCst) == 2).await;
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(counters.opens.load(Ordering::SeqCst), 2, "still in the first backoff");
    assert_prompt(&mut streams).await;
}

#[tokio::test(start_paused = true)]
async fn finished_resolves_when_a_stream_is_mid_connect() {
    let (mut streams, counters) = start("mid-connect", Mode::ParkOpen).await;
    until("both opens parked", || counters.opens.load(Ordering::SeqCst) == 2).await;
    assert_prompt(&mut streams).await;
}

/// A torn-down activation (the parts dropped, the stop never sent) still releases its sessions, and `finished` says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finished_resolves_when_the_streams_are_dropped_unstopped() {
    let (streams, counters) = start("unstopped", Mode::SlowDrop).await;
    until("both readers parked in next()", || counters.reads.load(Ordering::SeqCst) == 2).await;
    let (gaze_rx, video_rx, preview_rx, raw_rx, device_stop, finished) = streams.into_parts();
    drop((gaze_rx, video_rx, preview_rx, raw_rx, device_stop));
    assert!(finished_within(finished, Duration::from_secs(1)).await, "finished within 1 s");
    assert_eq!(counters.drops.load(Ordering::SeqCst), 2);
}

/// Criterion 3: an aux task holds no guard, so one that ignores the stop does not hold `finished`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finished_does_not_wait_for_aux_tasks() {
    let (mut streams, counters) = start("aux-parks", Mode::AuxParks).await;
    until("both readers parked in next()", || counters.reads.load(Ordering::SeqCst) == 2).await;
    let finished = streams.take_finished();
    streams.stop();
    assert!(finished_within(finished, Duration::from_secs(1)).await, "finished within 1 s");
    assert_eq!(counters.drops.load(Ordering::SeqCst), 2);
}
