//! What the engine promises a tracker, asserted.
//!
//! Engine properties (one discontinuity per sequence gap, IDR catch-up skips decode never recording, `host_ingress` set and monotone, gaze undistorted) run once against a scripted [`FakeTracker`]; `assert_tracker_conformance` keeps the per-tracker part: spec coherence and `parse_gaze` on bytes no device would send.
//!
//! Test-only: trackers are registered by match arm in `trackers/catalogue.rs`, so there is no out-of-crate implementer.

use std::sync::{Arc, Mutex};
use crate::clock::DeviceTime;

use bytes::Bytes;
use tokio::sync::mpsc;

use crate::trackers::catalogue;
use crate::device::gaze_stream_names;
use crate::device::stream_loop::ActivationConfig;
use crate::device::tracker_spec::{Backoff, ServiceSpec, StreamSpec, TrackerSpec};
use crate::device::{DeviceLink, DeviceTelemetry, DriverError, GazeRefusal, RawGaze, SessionClock, MediaClockView, PacketKind, Tracker, TrackerPacket, TrackerStream};
use crate::logging::{DeviceLogFn};
use crate::camera::{CalibrationData, DistortionModel};
use crate::device::DeviceBlueprint;
use crate::surface::Surface;


/// Assert everything about `T` checkable without hardware; called from each tracker's test module.
///
/// `seeds` are well-formed payloads carrying hostile eye state (finite f64 but not f32, NaN in one eye, string where an object goes): byte fills never reach that path, so without seeds the eye-state check holds vacuously for the G3.
pub(crate) fn assert_tracker_conformance<T: Tracker>(seeds: &[&[u8]]) {
    assert_spec_is_coherent::<T>();
    assert_parse_gaze_is_total::<T>();
    assert_seeds_carry_only_finite_eye_state::<T>(seeds);
}

/// Every stored eye-state value must be finite: NaN/inf in a JSON array is written `null`, so the row would not read back and `gaze.csv` would carry `inf`.
fn assert_eye_state_is_finite(who: &str, what: &str, g: &RawGaze) {
    if let Some(pair) = g.eye.eyelid_aperture_mm {
        assert!(
            pair.iter().all(|v| v.is_finite()),
            "{who}: parse_gaze returned a non-finite eyelid pair {pair:?} for {what}"
        );
    }
    for p in g.eye.pupil_diameter_mm.iter().flatten() {
        assert!(p.is_finite(), "{who}: parse_gaze returned a non-finite pupil diameter {p} for {what}");
    }
}

/// Each seed parses (eye state is never a refusal), stores only finite values, and at least one yields a pupil value so the check has something to check.
fn assert_seeds_carry_only_finite_eye_state<T: Tracker>(seeds: &[&[u8]]) {
    let who = T::SPEC.label_prefix;
    assert!(!seeds.is_empty(), "{who}: no eye-state seeds; the pupil check would be vacuous");
    let mut pupils = 0usize;
    for seed in seeds {
        let what = format!("seed {:?}", String::from_utf8_lossy(seed));
        let g = T::parse_gaze(seed, 1600, 1200)
            .unwrap_or_else(|e| panic!("{who}: eye state refused the sample ({e:?}) for {what}"));
        assert_eye_state_is_finite(who, &what, &g);
        pupils += g.eye.pupil_diameter_mm.iter().flatten().count();
    }
    assert!(pupils > 0, "{who}: no seed yielded a pupil diameter; the finiteness check is vacuous");
}

/// The spec is data the engine reads: a malformed field is a tracker that quietly never connects, recovers or is discovered.
fn assert_spec_is_coherent<T: Tracker>() {
    let spec: &TrackerSpec = T::SPEC;
    let who = spec.label_prefix;

    assert!(!spec.streams.is_empty(), "{who}: a tracker with no streams can carry no data");
    assert!(!who.is_empty(), "{who:?}: label_prefix names generated device labels");
    assert!(
        !spec.clock_remedy.is_empty(),
        "{who}: clock_remedy is interpolated into the implausible-clock report, \
         which exists to tell an operator what to do"
    );
    assert!(
        !spec.video_format.0.is_empty() && !spec.video_format.1.is_empty(),
        "{who}: video_format names the recorded file's extension and its \
         evidence-manifest string"
    );
    assert_ne!(
        spec.gaze_diag_every,
        Some(0),
        "{who}: a diagnostic every 0 samples fires only on sequence 0"
    );

    // A spec filed under the wrong `DeviceType` silently returns the other tracker's label, video format and clock remedy.
    assert!(
        std::ptr::eq(catalogue::spec_for(spec.device_type), spec),
        "{who}: catalogue::spec_for({:?}) returns a different spec; the \
         DeviceType and the registry arm disagree",
        spec.device_type
    );

    for (i, stream) in spec.streams.iter().enumerate() {
        let name = stream.name;
        assert!(!name.is_empty(), "{who}: stream {i} has no name");
        assert!(
            spec.streams.iter().filter(|s| s.name == name).count() == 1,
            "{who}: two streams named {name:?}; the name keys this stream's \
             link state, so one would overwrite the other's"
        );
        assert!(
            !stream.kinds.is_empty(),
            "{who}/{name}: a stream carrying no kind builds no stage and reads \
             a socket into nothing"
        );
        assert!(
            stream.silence_secs > 0,
            "{who}/{name}: a zero silence deadline fails the attempt before the \
             first packet can arrive"
        );

        let Backoff { initial_ms, max_ms, refresh_after } = stream.backoff;
        assert!(
            initial_ms > 0,
            "{who}/{name}: a zero initial delay spins the supervisor against a \
             device that is down"
        );
        assert!(
            max_ms >= initial_ms,
            "{who}/{name}: max_ms {max_ms} < initial_ms {initial_ms}; the \
             first backoff would shrink"
        );
        assert_ne!(
            refresh_after,
            Some(0),
            "{who}/{name}: refreshing after zero failures re-resolves the \
             connection state before the first attempt has been made"
        );
    }

    // mdns-sd rejects a malformed service type at browse time: never discovered.
    let ty = spec.discovery.service_type;
    assert!(
        ty.ends_with("._tcp.local.") || ty.ends_with("._udp.local."),
        "{who}: {ty:?} is not a fully-qualified mDNS service type"
    );
}

/// `parse_gaze` runs on the stream task on device-chosen bytes: a panic kills the task silently, so every input is `Ok` or a `GazeRefusal`, and every `Ok` finite (`project_gaze` applies `K⁻¹`; NaN would reach the evidence).
fn assert_parse_gaze_is_total<T: Tracker>() {
    let who = T::SPEC.label_prefix;
    // 0xFF fills are f32/f64 NaN in both endiannesses, 0x7F is +inf's exponent, ASCII is what a JSON parser accepts furthest into.
    const FILLS: &[u8] = &[0x00, 0xFF, 0x7F, 0x80, 0x20, b'{', b'"'];
    for &fill in FILLS {
        for len in 0..=256usize {
            let payload = vec![fill; len];
            match T::parse_gaze(&payload, 1600, 1200) {
                Ok(g) => {
                    assert!(
                        g.x_px.is_finite()
                            && g.y_px.is_finite()
                            && g.x_norm.is_finite()
                            && g.y_norm.is_finite(),
                        "{who}: parse_gaze accepted a {len}-byte {fill:#04x} payload \
                         and returned a non-finite coordinate ({}, {}); K⁻¹ turns \
                         that into NaN millimetres in the recording",
                        g.x_px,
                        g.y_px,
                    );
                    assert_eye_state_is_finite(who, &format!("a {len}-byte {fill:#04x} payload"), &g);
                }
                Err(GazeRefusal::UnsupportedVariant | GazeRefusal::Unusable) => {}
            }
        }
    }
}


#[derive(Clone)]
enum Step {
    Packet { kind: PacketKind, payload: Bytes, device_ts: f64, sequence: u16, marker: bool },
    /// Dropped for want of a clock anchor; the engine must treat it as proof of life.
    Unanchored,
    /// End the attempt; `supervise` backs off and reopens.
    Fail,
    /// Panic instead of returning.
    Panic,
    /// End the attempt with a non-transient error: `supervise` gives up.
    Fatal,
    /// Hold the connection open without producing.
    Idle,
    /// A packet after `ms` of nothing, dropped as unanchored: a Neon session's first seconds (anchoring Sender Report 3-5 s away). Tokio time, so paused-clock tests cross engine deadlines instantly.
    QuietThenUnanchored { ms: u64 },
}

/// A [`TrackerStream`] replaying a script: produces on demand what hardware yields rarely (sequence gap at a chosen packet, backlog with a mid IDR, a media that never anchors).
struct FakeSession {
    script: std::vec::IntoIter<Step>,
    epoch: u64,
}

impl TrackerStream for FakeSession {
    fn next(
        &mut self,
    ) -> impl std::future::Future<Output = Result<Option<TrackerPacket>, DriverError>> + Send {
        let step = self.script.next().unwrap_or(Step::Idle);
        async move {
            match step {
                Step::QuietThenUnanchored { ms } => {
                    tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
                    Ok(None)
                }
                Step::Packet { kind, payload, device_ts, sequence, marker } => {
                    Ok(Some(TrackerPacket {
                        kind,
                        media_id: 0,
                        payload,
                        device_ts: DeviceTime(device_ts),
                        host_ingress: std::time::Instant::now(),
                        sequence,
                        marker,
                    }))
                }
                Step::Unanchored => Ok(None),
                Step::Fail => Err(DriverError::Network(
                    crate::error::NetworkError::StreamEnded,
                )),
                Step::Panic => panic!("scripted panic inside a stream attempt"),
                Step::Fatal => Err(DriverError::DecoderInit(crate::decode::DecoderInitError("scripted fatal".into()))),
                // Never resolves: the attempt stays open until dropped, like an idle healthy connection.
                Step::Idle => std::future::pending().await,
            }
        }
    }
}

impl SessionClock for FakeSession {
    fn session_epoch(&self) -> u64 {
        self.epoch
    }

    fn drain_media_state(&self, _out: &mut Vec<MediaClockView>) {}
}

/// A tracker with no hardware. One script per connection attempt, keyed by blueprint address (parallel tests, no shared lock); a reconnect past the last script idles, so a failing assertion cannot loop forever.
static SCRIPTS: Mutex<std::collections::BTreeMap<String, std::collections::VecDeque<Vec<Step>>>> =
    Mutex::new(std::collections::BTreeMap::new());

/// Gaze pixel every `FakeTracker::parse_gaze` reports: off the principal point of [`distorting_calibration`] so k1 = -0.3 moves it.
const FAKE_GAZE_PX: (f64, f64) = (1300.0, 1000.0);

/// Every fake's payload advice; names no vendor.
fn fake_payload_advice(len: usize) -> Option<&'static str> {
    (len < 65).then_some("fake: no eye state")
}

/// Fakes differ in the kinds their stream declares and in `gaze_variant_by_len`. `device_type` is the registry's first tracker: no test variant exists and this file must name no vendor (`tests/vendor_isolation.rs`).
macro_rules! fake_tracker {
    ($name:ident, $spec:ident, $streams:ident, $kinds:expr) => {
        fake_tracker!($name, $spec, $streams, $kinds, false);
    };
    ($name:ident, $spec:ident, $streams:ident, $kinds:expr, $by_len:expr) => {
        static $streams: &[StreamSpec] = &[StreamSpec {
            name: "fake",
            kinds: $kinds,
            // Reconnect fast: no human-scale backoff in tests.
            backoff: Backoff { initial_ms: 1, max_ms: 2, refresh_after: None },
            silence_secs: 30,
        }];
        static $spec: TrackerSpec = TrackerSpec {
            device_type: catalogue::TRACKERS[0],
            label_prefix: stringify!($name),
            video_format: ("h264", "h264-annex-b"),
            clock_remedy: "nothing; this device is imaginary.",
            gaze_diag_every: None,
            gaze_variant_by_len: $by_len,
            discovery: ServiceSpec {
                service_type: "_fake._tcp.local.",
                accepts: |_| false,
                identify: |_| (None, None),
            },
            streams: $streams,
        };

        struct $name;

        impl Tracker for $name {
            const SPEC: &'static TrackerSpec = &$spec;
            type Session = FakeSession;
            type Setup = String;
            type StreamState = String;

            fn parse_gaze(_: &[u8], w: u32, h: u32) -> Result<RawGaze, GazeRefusal> {
                Ok(RawGaze::from_pixels(FAKE_GAZE_PX.0, FAKE_GAZE_PX.1, true, w, h))
            }

            // Whatever `$by_len`: only the engine may decide where advice is consulted.
            fn payload_advice(len: usize) -> Option<&'static str> {
                fake_payload_advice(len)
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
                let script = SCRIPTS
                    .lock()
                    .unwrap()
                    .get_mut(key)
                    .and_then(std::collections::VecDeque::pop_front)
                    .unwrap_or_default();
                Ok(FakeSession { script: script.into_iter(), epoch: 1 })
            }

            fn probe<'a>(
                _: &'a crate::device::discovery::DiscoveredDevice,
                _: u32,
                _: DeviceLogFn,
            ) -> futures_util::future::BoxFuture<'a, Result<DeviceBlueprint, DriverError>> {
                unreachable!("the fake tracker is never discovered")
            }

            fn ping(
                _: &DeviceBlueprint,
            ) -> futures_util::future::BoxFuture<'_, Result<Option<crate::device::Battery>, DriverError>> {
                unreachable!("the fake tracker is never pinged")
            }
        }
    };
}

fake_tracker!(BothRoles, BOTH_SPEC, BOTH_STREAMS, &[PacketKind::Gaze, PacketKind::Scene]);
fake_tracker!(NoGazeRole, NOGAZE_SPEC, NOGAZE_STREAMS, &[PacketKind::Scene]);
fake_tracker!(ByLenRoles, BYLEN_SPEC, BYLEN_STREAMS, &[PacketKind::Gaze, PacketKind::Scene], true);


/// Real barrel distortion, so undistortion is observable.
fn distorting_calibration() -> CalibrationData {
    CalibrationData {
        camera_matrix: nalgebra::Matrix3::new(800.0, 0.0, 800.0, 0.0, 800.0, 600.0, 0.0, 0.0, 1.0),
        distortion_coefficients: vec![-0.3, 0.1, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        distortion_model: DistortionModel::BrownConrady,
        scene_camera_width_px: 1600,
        scene_camera_height_px: 1200,
        rolling_shutter_readout_s: 0.0,
        source: crate::camera::CalibrationSource::SpecDefault,
    }
}

fn blueprint(address: &str) -> DeviceBlueprint {
    DeviceBlueprint {
        device_type: catalogue::TRACKERS[0],
        device_id_numeric: 1,
        device_id_hardware: address.into(),
        name: "fake".into(),
        label: String::new(),
        address: address.into(),
        port: 80,
        calibration: distorting_calibration(),
        configured_gaze_hz: None,
        calibration_miss: None,
        camera_unit_id: None,
        attached_unit_id: None,
    }
}

fn gaze_step(device_ts: f64, sequence: u16) -> Step {
    Step::Packet {
        kind: PacketKind::Gaze,
        payload: Bytes::from_static(b"ignored by the fake parser"),
        device_ts,
        sequence,
        marker: true,
    }
}

/// Collects device-log lines (`SceneStage` discontinuity and catch-up reports).
fn collecting_log() -> (DeviceLogFn, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    // "<LEVEL> <message> [link]": `contains` checks still match; level checks read the prefix, topic checks the suffix.
    let f: DeviceLogFn = Arc::new(move |_id, level, msg: &str, topic| {
        let tag = if topic == crate::logging::LogTopic::Link { " [link]" } else { "" };
        sink.lock().unwrap().push(format!("{level} {msg}{tag}"));
    });
    (f, seen)
}

/// Everything the pipeline holds for one activation. Kept whole on purpose: `DeviceStreams::into_parts` yields the stop sender last and dropping it is a stop; destructuring with `..` would stop early and a closed-channel assertion would pass vacuously.
struct Activation {
    gaze_rx: crate::device::GazeReceiver,
    _video_rx: mpsc::Receiver<Vec<crate::vision::SceneRegistration>>,
    _preview_rx: tokio::sync::watch::Receiver<Option<Arc<crate::decode::GrayFrame>>>,
    _raw_rx: Option<mpsc::Receiver<crate::decode::RawNal>>,
    _stop: tokio::sync::oneshot::Sender<()>,
}

impl Activation {
    fn new(streams: crate::device::DeviceStreams) -> Self {
        let (gaze_rx, video_rx, preview_rx, raw_rx, stop, _finished) = streams.into_parts();
        Self {
            gaze_rx,
            _video_rx: video_rx,
            _preview_rx: preview_rx,
            _raw_rx: raw_rx,
            _stop: stop,
        }
    }

    /// Await one gaze sample or fail, never hang.
    async fn next_gaze(&mut self) -> crate::device::GazeSample {
        tokio::time::timeout(std::time::Duration::from_secs(5), self.gaze_rx.recv())
            .await
            .expect("a gaze sample within 5 s")
            .expect("the gaze channel is open")
    }
}

/// Start `T` against `script` through the real `session::start` (the shipping path from blueprint to channels) and return the pipeline's receiving end.
async fn run_fake<T: Tracker<StreamState = String>>(
    key: &str,
    attempts: Vec<Vec<Step>>,
) -> (Activation, Arc<Mutex<Vec<String>>>) {
    let (device, log, _telemetry) = run_fake_with_telemetry::<T>(key, attempts).await;
    (device, log)
}

/// [`run_fake`] plus the activation's telemetry (per-stream link states).
async fn run_fake_with_telemetry<T: Tracker<StreamState = String>>(
    key: &str,
    attempts: Vec<Vec<Step>>,
) -> (Activation, Arc<Mutex<Vec<String>>>, Arc<DeviceTelemetry>) {
    SCRIPTS.lock().unwrap().insert(key.to_string(), attempts.into());
    let (log, seen) = collecting_log();
    let telemetry = Arc::new(DeviceTelemetry::default());
    let streams = crate::device::stream_loop::start::<T>(
        &blueprint(key),
        crate::vision::RegistrationSetup { surfaces: Surface::default().into(), detection: crate::vision::DetectionConfig::default() },
        log,
        telemetry.clone(),
    )
    .await
    .expect("the fake activation offers a stream");
    (Activation::new(streams), seen, telemetry)
}

/// A packet with no clock anchor is dropped, never stamped with a guess. `Ok(None)` is proof the socket is alive, not a sample; a fabricated timestamp keeps gaze and video mutually consistent while every recorded timestamp is wrong.
#[tokio::test]
async fn unanchored_packets_never_reach_the_pipeline() {
    let script = vec![
        Step::Unanchored,
        Step::Unanchored,
        Step::Unanchored,
        gaze_step(100.0, 0),
    ];
    let (mut device, _log) = run_fake::<BothRoles>("unanchored", vec![script]).await;

    let got = device.next_gaze().await;
    assert!(
        (got.timestamp - DeviceTime(100.0)).abs() < 1e-12,
        "the first sample to arrive must be the anchored one, not a stamped discard"
    );
    assert_eq!(got.source_seq, Some(0), "discards must not advance the gaze sequence");
}

/// The gaze tail is the engine's and the loop uses it: `run_stream` wires `GazeStage` in (a driver emitting its own `GazeSample` would pass `stage_gaze.rs` and fail here).
#[tokio::test]
async fn the_engine_undistorts_stamps_and_sequences_every_trackers_gaze() {
    let script = vec![gaze_step(10.0, 0), gaze_step(10.005, 1), gaze_step(10.010, 2)];
    let (mut device, _log) = run_fake::<BothRoles>("gaze-tail", vec![script]).await;

    let mut last_ingress = None;
    for (i, expected_ts) in [10.0, 10.005, 10.010].into_iter().enumerate() {
        let got = device.next_gaze().await;

        assert!((got.timestamp - DeviceTime(expected_ts)).abs() < 1e-9, "device timestamp is the packet's");
        assert_eq!(got.source_seq, Some(i as u64), "the engine assigns the sequence");
        assert_eq!(got.device_id_numeric, 1);

        // Undistorted before emission, whatever the tracker returned.
        assert!(
            (got.x - FAKE_GAZE_PX.0).abs() > 1.0 && (got.y - FAKE_GAZE_PX.1).abs() > 1.0,
            "emitted pixel must be undistorted, got ({}, {})",
            got.x,
            got.y
        );
        // The normalised pair is a fraction of the raw frame.
        assert!((got.raw_x_norm - FAKE_GAZE_PX.0 / 1600.0).abs() < 1e-12);
        assert!((got.raw_y_norm - FAKE_GAZE_PX.1 / 1200.0).abs() < 1e-12);

        // Stamped on the reader for every tracker, monotone.
        let ingress = got.host_ingress.expect("host_ingress is set by the engine");
        if let Some(previous) = last_ingress {
            assert!(ingress >= previous, "host_ingress must be monotone");
        }
        last_ingress = Some(ingress);
    }
}

/// Footer `gaze_payload_bytes` says whether "Compute eye state" was on, resting on `run_stream` passing the spec's `gaze_variant_by_len` to the gaze stage; streamed end to end, since the stage's own test passes without the wiring.
#[tokio::test]
async fn the_engine_notes_gaze_payload_lengths_only_where_the_spec_asks() {
    let packet = |device_ts: f64, sequence: u16, len: usize| Step::Packet {
        kind: PacketKind::Gaze,
        payload: Bytes::from(vec![0u8; len]),
        device_ts,
        sequence,
        marker: true,
    };
    let script = || vec![packet(10.0, 0, 65), packet(10.005, 1, 9), packet(10.010, 2, 65)];
    let (mut on, _log, on_telemetry) =
        run_fake_with_telemetry::<ByLenRoles>("lengths-noted", vec![script()]).await;
    let (mut off, _log, off_telemetry) =
        run_fake_with_telemetry::<BothRoles>("lengths-not-noted", vec![script()]).await;
    for _ in 0..3 {
        on.next_gaze().await;
        off.next_gaze().await;
    }
    assert_eq!(on_telemetry.gaze_payload_bytes(), [9, 65], "distinct and ascending");
    assert!(off_telemetry.gaze_payload_bytes().is_empty(), "a length that is not a variant is noise");
}

/// `run_stream` hands the tracker's payload advice to the gaze stage, and only where the spec says length is the variant (both fakes advise).
#[tokio::test]
async fn the_engine_tells_payload_advice_once_where_the_spec_asks() {
    let packet = |device_ts: f64, sequence: u16, len: usize| Step::Packet {
        kind: PacketKind::Gaze,
        payload: Bytes::from(vec![0u8; len]),
        device_ts,
        sequence,
        marker: true,
    };
    let script = || vec![packet(10.0, 0, 65), packet(10.005, 1, 9), packet(10.010, 2, 9)];
    let (mut on, on_log, _) = run_fake_with_telemetry::<ByLenRoles>("advice-told", vec![script()]).await;
    let (mut off, off_log, _) = run_fake_with_telemetry::<BothRoles>("advice-not-told", vec![script()]).await;
    for _ in 0..3 {
        on.next_gaze().await;
        off.next_gaze().await;
    }
    let told = |log: &Arc<Mutex<Vec<String>>>| {
        log.lock().unwrap().iter().filter(|l| l.contains("fake: no eye state")).cloned().collect::<Vec<_>>()
    };
    assert_eq!(told(&on_log), ["ERROR fake: no eye state"]);
    assert!(told(&off_log).is_empty(), "advice consulted where length is no variant");
}

/// A stream gets only the senders its declared kinds need (a spare clone keeps the receiver open after the producer dies); asserts the `StreamSpec::kinds` derivation is the live one.
#[tokio::test]
async fn a_role_no_stream_declares_gets_a_closed_channel_not_a_silent_one() {
    let (mut device, _log) = run_fake::<NoGazeRole>("scene-only", vec![vec![Step::Idle]]).await;

    let closed = tokio::time::timeout(std::time::Duration::from_secs(5), device.gaze_rx.recv())
        .await
        .expect("the gaze channel must resolve, not hang");
    assert!(
        closed.is_none(),
        "a tracker whose streams declare no Gaze kind must close the gaze \
         channel, so the pipeline learns there will never be gaze rather than \
         waiting for one"
    );
}

/// A failed attempt reconnects, the activation survives, packets already off the wire are kept. Stop is cancellation, so an ending attempt must not look like one: channels stay open, the supervisor backs off and reopens, gaze resumes. The first sample is the load-bearing assertion: draining with `batch.push(item?)` drops every packet drained before a terminal error.
#[tokio::test]
async fn a_failed_attempt_reconnects_and_keeps_streaming() {
    let attempts = vec![
        vec![gaze_step(1.0, 0), Step::Fail],
        vec![gaze_step(2.0, 0)],
    ];
    let (mut device, _log) = run_fake::<BothRoles>("reconnect", attempts).await;

    let first = device.next_gaze().await;
    assert!((first.timestamp - DeviceTime(1.0)).abs() < 1e-12);
    let second = device.next_gaze().await;
    assert!(
        (second.timestamp - DeviceTime(2.0)).abs() < 1e-12,
        "the supervisor must reopen after a transient failure"
    );
}

/// First-packet window, negative half: a receiving stream (datagrams not yet anchorable) is never ended however long the first Sender Report takes (Neon: 3.4-4.9 s after PLAY). Paused clock.
#[tokio::test(start_paused = true)]
async fn a_receiving_stream_is_not_a_blocked_one() {
    let secs = crate::device::stream_loop::UDP_FIRST_PACKET_SECS;
    let mut script: Vec<Step> = (0..(secs + 1))
        .map(|_| Step::QuietThenUnanchored { ms: 1_000 })
        .collect();
    script.push(gaze_step(7.0, 0));
    let (mut device, log) = run_fake::<BothRoles>("udp-receiving", vec![script]).await;

    let got = device.next_gaze().await;
    assert!((got.timestamp - DeviceTime(7.0)).abs() < 1e-12);
    let lines = log.lock().unwrap();
    assert!(
        !lines.iter().any(|l| l.contains("stream ended")),
        "unanchored datagrams are proof the return path is open; the attempt must not end: {lines:?}"
    );
}

/// A stream is `Up` at its first delivered packet, not PLAY: until anchored every packet drops (3.4-4.9 s on the Neon), and `Up` at PLAY would toast "no gaze or video for 2 s" on every start-up. The link says `connecting` until a row can be produced.
#[tokio::test(start_paused = true)]
async fn a_stream_is_up_at_its_first_delivered_packet_not_at_play() {
    let script = vec![
        Step::QuietThenUnanchored { ms: 1_000 },
        Step::QuietThenUnanchored { ms: 1_000 },
        gaze_step(3.0, 0),
    ];
    let (mut device, _log, telemetry) =
        run_fake_with_telemetry::<BothRoles>("up-at-delivery", vec![script]).await;

    // Playing for 1.5 s, one unanchored packet read: not delivering yet.
    tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
    assert!(
        !telemetry.is_stream_up("fake"),
        "an open session that has delivered nothing is still connecting"
    );
    assert_eq!(telemetry.device_link(gaze_stream_names(BOTH_STREAMS), false, false, 0, &mut 0), DeviceLink::Connecting);

    let got = device.next_gaze().await;
    assert!((got.timestamp - DeviceTime(3.0)).abs() < 1e-12);
    assert!(telemetry.is_stream_up("fake"), "the first anchored packet marks the stream up");
    assert_eq!(telemetry.device_link(gaze_stream_names(BOTH_STREAMS), true, false, 0, &mut 0), DeviceLink::Streaming);
}

/// First-packet window, positive half: nothing on the socket within the window ends the attempt with the blocked-UDP error (remedy in the message, window named), the link carries it, the reconnect streams.
#[tokio::test(start_paused = true)]
async fn a_silent_stream_is_reported_as_blocked_udp_and_retried() {
    let attempts = vec![vec![Step::Idle], vec![gaze_step(2.0, 0)]];
    let (mut device, log) = run_fake::<BothRoles>("udp-silent", attempts).await;

    let got = device.next_gaze().await;
    assert!((got.timestamp - DeviceTime(2.0)).abs() < 1e-12);
    let secs = crate::device::stream_loop::UDP_FIRST_PACKET_SECS;
    let expected = crate::error::NetworkError::UdpSilent { seconds: secs }.to_string();
    let lines = log.lock().unwrap();
    assert!(
        lines.iter().any(|l| l.contains("stream ended") && l.contains(&expected)),
        "the attempt must end with the blocked-UDP error and its remedy, not generic silence: {lines:?}"
    );
    assert!(expected.contains(&format!("{secs} s of PLAY")), "{expected}");
}

// Driven against `SceneStage` directly: both invariants decide on a batch, which exists only when decode lags the reader, a race a test cannot stage through a live pump.

/// One RTP payload holding a single, unfragmented NAL of `nal_type`.
fn nal(nal_type: u8, len: usize) -> Bytes {
    let mut v = Vec::with_capacity(len);
    // nal_ref_idc = 3: every slice on the Neon's stream is a reference frame.
    v.push(0x60 | nal_type);
    v.resize(len, 0);
    Bytes::from(v)
}

fn scene_step(payload: Bytes, sequence: u16) -> (TrackerPacket, bool) {
    (
        TrackerPacket {
            kind: PacketKind::Scene,
            media_id: 0,
            payload,
            device_ts: DeviceTime(1000.0 + f64::from(sequence)),
            host_ingress: std::time::Instant::now(),
            sequence,
            marker: true,
        },
        false,
    )
}

/// A `SceneStage` over a real decode pipeline with every channel held open: a closed channel makes the pipeline shed, so a dropped `raw_rx` would make "every NAL was recorded" pass vacuously.
struct SceneHarness {
    media: crate::device::scene_stage::SceneStage,
    raw_rx: mpsc::Receiver<crate::decode::RawNal>,
    log: Arc<Mutex<Vec<String>>>,
    video_rx: mpsc::Receiver<Vec<crate::vision::SceneRegistration>>,
    _preview_rx: tokio::sync::watch::Receiver<Option<Arc<crate::decode::GrayFrame>>>,
}

impl SceneHarness {
    fn new(gap_flag_is_ours: bool) -> Self {
        let (log, seen) = collecting_log();
        let (video_tx, video_rx) = mpsc::channel(4);
        let (raw_tx, raw_rx) = mpsc::channel(64);
        let (preview_tx, preview_rx) = tokio::sync::watch::channel(None);
        let decode = crate::decode::stage::DecodeStage::new(
            1,
            &distorting_calibration(),
            crate::vision::RegistrationSetup { surfaces: Surface::default().into(), detection: crate::vision::DetectionConfig::default() },
            video_tx,
            raw_tx,
            preview_tx,
            log.clone(),
            Arc::new(DeviceTelemetry::default()),
        )
        .expect("openh264 constructs in-process");
        Self {
            media: crate::device::scene_stage::SceneStage::new(decode, 1, log, gap_flag_is_ours),
            raw_rx,
            log: seen,
            video_rx,
            _preview_rx: preview_rx,
        }
    }

    fn feed(&mut self, mut batch: Vec<(TrackerPacket, bool)>) {
        self.media.feed_batch(&mut batch);
    }

    fn lines(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn recorded_nals(&mut self) -> usize {
        let mut n = 0;
        while self.raw_rx.try_recv().is_ok() {
            n += 1;
        }
        n
    }

    fn registrations(&mut self) -> Vec<crate::vision::SceneRegistration> {
        let mut out = Vec::new();
        while let Ok(v) = self.video_rx.try_recv() {
            out.extend(v);
        }
        out
    }
}

/// An RTP sequence gap resets the depacketizer at the splice, else fragments either side of the hole merge into one corrupt NAL.
#[tokio::test]
async fn a_sequence_gap_resets_the_depacketizer_at_the_splice() {
    let mut h = SceneHarness::new(true);

    h.feed(vec![scene_step(nal(1, 64), 0)]);
    h.feed(vec![scene_step(nal(1, 64), 1)]);
    assert!(
        !h.lines().iter().any(|l| l.contains("seq gap")),
        "consecutive sequence numbers are not a gap"
    );

    // 2 is missing.
    h.feed(vec![scene_step(nal(1, 64), 3)]);
    let lines = h.lines();
    assert_eq!(
        lines.iter().filter(|l| l.contains("seq gap")).count(),
        1,
        "exactly one discontinuity, at the packet that follows the hole: {lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("seq gap at 3")),
        "the splice is reported at the surviving packet, not at the lost one: {lines:?}"
    );
}

/// Recording half of the above: a splice the scene stage acts on also marks the next recorded NAL `gap_before`, whether the network lost the packet or the reader shed it on a scene-only stream (on a shared stream the flag may stand for a shed gaze packet; video is then unbroken).
#[tokio::test]
async fn every_video_splice_reaches_the_recorded_gap_flag() {
    fn flags(h: &mut SceneHarness) -> Vec<bool> {
        std::iter::from_fn(|| h.raw_rx.try_recv().ok()).map(|n| n.gap_before).collect()
    }
    let shed = |seq| (scene_step(nal(1, 64), seq).0, true);

    let mut own = SceneHarness::new(true);
    own.feed(vec![scene_step(nal(1, 64), 0)]);
    own.feed(vec![scene_step(nal(1, 64), 2)]);
    own.feed(vec![shed(3)]);
    own.feed(vec![scene_step(nal(1, 64), 4)]);
    // The first flag is the new stage's own: a reconnect resumes there.
    assert_eq!(flags(&mut own), [true, true, true, false], "network loss, then a shed");

    let mut shared = SceneHarness::new(false);
    shared.feed(vec![scene_step(nal(1, 64), 0)]);
    shared.feed(vec![shed(1)]);
    shared.feed(vec![scene_step(nal(1, 64), 3)]);
    assert_eq!(flags(&mut shared), [true, false, true], "a shed that is not ours is no splice");
}

/// Keyframe catch-up skips decode, never recording: stale NALs are pure decode latency but must still reach the raw fan-out, or `video.h264` has a hole.
#[tokio::test]
async fn keyframe_catch_up_skips_decode_but_records_every_nal() {
    let mut h = SceneHarness::new(true);

    // Two stale P-frames, then parameter sets and the keyframe to resume at.
    let batch = vec![
        scene_step(nal(1, 96), 0),
        scene_step(nal(1, 96), 1),
        scene_step(nal(7, 24), 2),  // SPS
        scene_step(nal(8, 16), 3),  // PPS
        scene_step(nal(5, 128), 4), // IDR
    ];
    let fed = batch.len();
    h.feed(batch);

    let lines = h.lines();
    assert!(
        lines.iter().any(|l| l.contains("skipping decode of 2 packets")),
        "decode must resume at the keyframe, and the parameter sets in front of \
         it are kept: {lines:?}"
    );

    assert_eq!(
        h.recorded_nals(),
        fed,
        "every NAL reaches the raw fan-out, including the ones whose decode was \
         skipped; the recording is what substantiates the accuracy claims"
    );
}

/// A panicking stream attempt is reported and recovered, not swallowed (its JoinHandle is dropped, so it once stopped silently: link `Up`, no toast, no counter). One assertion per channel: footer counter (1), operator log (2), streaming resumes (transient, recording continues with a gap).
#[tokio::test]
async fn a_panicking_stream_is_counted_reported_and_reconnected() {
    let attempts = vec![
        vec![gaze_step(1.0, 0), Step::Panic],
        vec![gaze_step(2.0, 0)],
    ];
    let key = "panicking";
    SCRIPTS.lock().unwrap().insert(key.to_string(), attempts.into());
    let (log, seen) = collecting_log();
    let telemetry = Arc::new(DeviceTelemetry::default());
    let streams = crate::device::stream_loop::start::<BothRoles>(
        &blueprint(key),
        crate::vision::RegistrationSetup { surfaces: Surface::default().into(), detection: crate::vision::DetectionConfig::default() },
        log,
        telemetry.clone(),
    )
    .await
    .expect("the fake activation offers a stream");
    let mut device = Activation::new(streams);

    let first = device.next_gaze().await;
    assert!((first.timestamp - DeviceTime(1.0)).abs() < 1e-12, "the sample before the panic still lands");

    let second = device.next_gaze().await;
    assert!(
        (second.timestamp - DeviceTime(2.0)).abs() < 1e-12,
        "the supervisor must reopen after a panic, not leave the device silently dead"
    );

    assert_eq!(telemetry.stream_panics(), 1, "the footer records that it happened");
    let lines = seen.lock().unwrap().clone();
    assert!(
        lines.iter().any(|l| l.contains("panicked")),
        "the operator is told, rather than watching a connected device produce \
         nothing: {lines:?}"
    );
}

/// Which stream ends are news is decided once for every client (level), and every one is a link line (topic `Link`: the GUI row + banner carry it): a first attempt ending before delivering is start-up (DEBUG); a panic, a second failure in a row and a drop after delivering are WARN.
#[tokio::test]
async fn a_panic_before_first_delivery_is_told_a_quiet_first_end_is_not() {
    fn ends(log: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
        log.lock().unwrap().iter().filter(|l| l.contains("stream ended")).cloned().collect()
    }

    let quiet = vec![vec![Step::Fail], vec![Step::Fail], vec![gaze_step(3.0, 0)]];
    let (mut device, log) = run_fake::<BothRoles>("levels-quiet", quiet).await;
    device.next_gaze().await;
    let lines = ends(&log);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines.iter().all(|l| l.ends_with(" [link]")), "every stream end is a link line: {lines:?}");
    assert!(lines[0].starts_with("DEBUG ") && lines[0].contains("(attempt 1)"), "a quiet first end is start-up: {lines:?}");
    assert!(lines[1].starts_with("WARN ") && lines[1].contains("(attempt 2)"), "a second failure in a row is told: {lines:?}");

    let panic = vec![vec![Step::Panic], vec![gaze_step(2.0, 0)]];
    let (mut device, log) = run_fake::<BothRoles>("levels-panic", panic).await;
    device.next_gaze().await;
    let lines = ends(&log);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("WARN ") && lines[0].contains("panicked") && lines[0].contains("(attempt 1)"),
        "a panic is told on the first attempt too: {lines:?}"
    );
    assert!(lines[0].ends_with(" [link]"), "a panicked end is a link line: {lines:?}");

    let dropped = vec![vec![gaze_step(1.0, 0), Step::Fail], vec![gaze_step(2.0, 0)]];
    let (mut device, log) = run_fake::<BothRoles>("levels-dropped", dropped).await;
    device.next_gaze().await;
    device.next_gaze().await;
    let lines = ends(&log);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("WARN "), "a drop after delivery is told: {lines:?}");
    assert!(lines[0].ends_with(" [link]"), "a stream end is a link line: {lines:?}");
}

/// A fatal stream failure restates the `Failed` link the row + banner show until Stop: topic `Link`, so the GUI does not toast it on top.
#[tokio::test(start_paused = true)]
async fn a_fatal_stream_failure_is_a_link_line() {
    let (_device, log, telemetry) =
        run_fake_with_telemetry::<BothRoles>("fatal-link", vec![vec![Step::Fatal]]).await;
    for _ in 0..100 {
        if log.lock().unwrap().iter().any(|l| l.contains("not retrying")) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let lines: Vec<String> =
        log.lock().unwrap().iter().filter(|l| l.contains("not retrying")).cloned().collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("ERROR ") && lines[0].ends_with(" [link]"), "{lines:?}");
    assert!(matches!(telemetry.device_link(gaze_stream_names(BOTH_STREAMS), true, false, 0, &mut 0), DeviceLink::Failed { .. }));
}

/// A decoded frame carries the chain saying where its milliseconds went (`vision::FrameTiming`): the stage starts it at `TrackerPacket::host_ingress` (the pump's stamp), later stages continue it, the live loop's receipt closes it into the pose row's `latency_ms`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_decoded_frame_carries_the_timing_chain_from_its_packets_ingress() {
    use openh264::encoder::{Encoder, EncoderConfig};
    use openh264::formats::YUVBuffer;

    const W: usize = 320;
    const H: usize = 240;
    let cfg = EncoderConfig::new().max_frame_rate(30.0).set_bitrate_bps(2_000_000);
    let mut encoder =
        Encoder::with_api_config(openh264::OpenH264API::from_source(), cfg).expect("encoder");
    let mut y = vec![0u8; W * H];
    for (i, p) in y.iter_mut().enumerate() {
        *p = if ((i / W) / 32 + (i % W) / 32).is_multiple_of(2) { 180 } else { 60 };
    }
    y.extend(std::iter::repeat_n(128u8, W * H / 2));
    let au = encoder.encode(&YUVBuffer::from_vec(y, W, H)).expect("encode").to_vec();

    let mut h = SceneHarness::new(true);
    // One NAL per RTP payload, marker on the last: the Neon's shape.
    let bodies = crate::decode::annex_b_nal_bodies(&au);
    let ingress = std::time::Instant::now();
    let mut batch: Vec<(TrackerPacket, bool)> = bodies
        .iter()
        .enumerate()
        .map(|(i, body)| {
            (
                TrackerPacket {
                    kind: PacketKind::Scene,
                    media_id: 0,
                    payload: Bytes::copy_from_slice(body),
                    device_ts: DeviceTime(1000.0),
                    host_ingress: ingress,
                    sequence: u16::try_from(i).unwrap(),
                    marker: i + 1 == bodies.len(),
                },
                false,
            )
        })
        .collect();
    h.media.feed_batch(&mut batch);

    // The detection worker runs on its own task; give it the frame.
    let mut regs = Vec::new();
    for _ in 0..50 {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        regs = h.registrations();
        if !regs.is_empty() {
            break;
        }
    }
    assert_eq!(regs.len(), 1, "one access unit, one registration");
    let t = regs[0].timing.expect(
        "a frame decoded from real packets must carry its timing chain; \
         host_ingress is the pump's stamp and the stage must not drop it",
    );
    assert_eq!(t.host_ingress, ingress, "the chain starts at the packet's own ingress stamp");
    assert!(t.queue_ms >= 0.0 && t.decode_ms > 0.0 && t.mailbox_ms >= 0.0);
    assert!(t.picked_up_at >= ingress, "pick-up cannot precede the packet");
    assert!(t.finished_at >= t.picked_up_at, "registration cannot finish before it started");
    // `processing_duration_ms` is the detect segment, measured on the same chain, not a second stopwatch in the stage.
    let detect_ms = t.finished_at.duration_since(t.picked_up_at).as_secs_f64() * 1000.0;
    let reported = regs[0].processing_duration_ms.expect("detection cost is always reported");
    assert!(
        (detect_ms - reported).abs() < 1e-9,
        "processing_duration_ms {reported} must be finished_at − picked_up_at {detect_ms}"
    );
}
