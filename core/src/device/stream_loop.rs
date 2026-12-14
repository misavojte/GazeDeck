//! Stream loop: from "app activated this device" to "packets flowing", one connect-and-stream loop for every tracker.
//! The engine decides, not the vendor: silence deadline from the spec, gaze dispatches before scene decode, a stream with no gaze kind never holds the gaze channel, a packet's kind must be one its stream declared.

use std::sync::Arc;

use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::decode::stage::DecodeStage;
use crate::device::gaze_queue::{self, StopFanout, TrackerChannels};
use crate::device::gaze_stage::GazeStage;
use crate::device::housekeeping::Housekeeper;
use crate::device::scene_stage::SceneStage;
use crate::device::tracker_spec::StreamSpec;
use crate::device::rtp_pump::{PumpSource, RtpPump, PUMP_SHED_ADVICE};
use crate::device::supervisor::{supervise, SupervisorConfig};
use crate::device::sync_watchdog::SyncWatchdog;
use crate::device::tracker::{Tracker, TrackerStream};
use crate::device::{DeviceStreams, DeviceTelemetry, DriverError, FinishedGuard, GazeSender, PacketKind, TrackerPacket};
use crate::error::NetworkError;
use crate::logging::{DeviceLogFn, emit_device_log};
use crate::decode::{GrayFrame, RawNal};
use crate::camera::{CalibrationData, CalibrationMiss};
use crate::device::DeviceBlueprint;
use crate::vision::RegistrationSetup;
use crate::vision::SceneRegistration;

/// What every tracker needs to reach its device. Vendor-free.
#[derive(Debug, Clone)]
pub struct ActivationConfig {
    pub dev_id: u32,
    pub address: String,
    /// HTTP control-API port from mDNS (Neon 8080), never a streaming port.
    pub port: u16,
    pub calibration: CalibrationData,
    /// [`DeviceBlueprint::calibration_miss`]: told to the operator for a unit on datasheet values.
    pub calibration_miss: Option<CalibrationMiss>,
}

impl ActivationConfig {
    #[must_use]
    pub fn from_blueprint(blueprint: &DeviceBlueprint) -> Self {
        Self {
            dev_id: blueprint.device_id_numeric,
            address: blueprint.address.clone(),
            port: blueprint.port,
            calibration: blueprint.calibration.clone(),
            calibration_miss: blueprint.calibration_miss.clone(),
        }
    }
}

/// Silence after PLAY before concluding inbound UDP is blocked; ends with [`NetworkError::UdpSilent`], the supervisor retries.
/// Measured on the socket by the pump (first-read window), not this loop's channel (anchored only): the Neon's first Sender Report lands 3.4-4.9 s after PLAY.
pub const UDP_FIRST_PACKET_SECS: u64 = 3;

/// What a vendor side-task ([`Tracker::spawn_aux`]) is given.
pub struct AuxContext {
    pub dev_id: u32,
    pub telemetry: Arc<DeviceTelemetry>,
    /// The activation's device log (channel 2), for what the operator can act on.
    pub log: DeviceLogFn,
    stop: broadcast::Sender<()>,
}

impl AuxContext {
    /// Fires when the activation stops. One per task: subscribe once per loop.
    #[must_use]
    pub fn stop(&self) -> broadcast::Receiver<()> {
        self.stop.subscribe()
    }

    /// A context whose stop never fires.
    #[cfg(test)]
    pub(crate) fn for_tests(dev_id: u32, telemetry: Arc<DeviceTelemetry>, log: DeviceLogFn) -> Self {
        Self { dev_id, telemetry, log, stop: broadcast::channel(1).0 }
    }
}


/// Connect a tracker and start streaming: the body of every `DeviceDriver::start`.
pub(crate) async fn start<T: Tracker>(
    blueprint: &DeviceBlueprint,
    registration: RegistrationSetup,
    log: DeviceLogFn,
    telemetry: Arc<DeviceTelemetry>,
) -> Result<DeviceStreams, DriverError> {
    let cfg = Arc::new(ActivationConfig::from_blueprint(blueprint));
    let setup = T::resolve(&cfg, &log).await?;

    // A stream with no state is one this unit does not offer (Neon world sensor off): skip it; only nothing-to-open is an error.
    let mut planned = Vec::with_capacity(T::SPEC.streams.len());
    for stream in T::SPEC.streams {
        match T::stream_state(&setup, stream) {
            Some(state) => planned.push((stream, state)),
            None => emit_device_log(
                &log,
                cfg.dev_id,
                "WARN",
                &format!("no {} stream available on this device", stream.name),
            ),
        }
    }
    if planned.is_empty() {
        return Err(DriverError::NoSensors);
    }

    let (channels, streams, stop_rx) = gaze_queue::open();
    tokio::spawn(run_device::<T>(
        cfg, setup, registration, planned, channels, stop_rx, log, telemetry,
    ));
    Ok(streams)
}

#[allow(clippy::too_many_arguments)]
async fn run_device<T: Tracker>(
    cfg: Arc<ActivationConfig>,
    setup: T::Setup,
    registration: RegistrationSetup,
    planned: Vec<(&'static StreamSpec, T::StreamState)>,
    channels: TrackerChannels,
    stop_rx: oneshot::Receiver<()>,
    log: DeviceLogFn,
    telemetry: Arc<DeviceTelemetry>,
) {
    let TrackerChannels { gaze_tx, video_tx, raw_video_tx, preview_tx, finished } = channels;
    let fanout = StopFanout::new();
    let dev_id = cfg.dev_id;

    for (stream, state) in planned {
        // Only the senders a stream's declared kinds need; a spare keeps the consumer's receiver open after the producer dies.
        let ctx = StreamCtx {
            dev_id,
            calibration: cfg.calibration.clone(),
            registration: registration.clone(),
            log: log.clone(),
            telemetry: telemetry.clone(),
            gaze_tx: stream.carries(PacketKind::Gaze).then(|| gaze_tx.clone()),
            video: stream.carries(PacketKind::Scene).then(|| VideoChannels {
                video_tx: video_tx.clone(),
                raw_video_tx: raw_video_tx.clone(),
                preview_tx: preview_tx.clone(),
            }),
            finished: finished.clone(),
        };
        let cfg = Arc::clone(&cfg);
        let mut stop = fanout.subscribe();
        tokio::spawn(async move {
            let backoff = stream.backoff;
            supervise(
                SupervisorConfig {
                    dev_id,
                    name: stream.name,
                    initial_delay_ms: backoff.initial_ms,
                    max_delay_ms: backoff.max_ms,
                    refresh_after: backoff.refresh_after,
                },
                state,
                &mut stop,
                &ctx.log,
                &ctx.telemetry,
                |st| {
                    let (cfg, ctx) = (&cfg, &ctx);
                    // Catch panics: a dropped JoinHandle would leave the link `Up` and the device silent. Reaches footer counter, toast, supervisor reconnect.
                    // Unwind safe: `ctx`/`cfg` are read-only, stage state is created inside the attempt.
                    Box::pin(async move {
                        use futures_util::FutureExt;
                        let attempt = std::panic::AssertUnwindSafe(run_stream::<T>(
                            stream, cfg, st, ctx,
                        ));
                        match attempt.catch_unwind().await {
                            // Pump reader panics arrive as a returned error; count both for the footer.
                            Ok(Err(e @ DriverError::Panicked { .. })) => {
                                ctx.telemetry.note_panic();
                                Err(e)
                            }
                            Ok(result) => result,
                            Err(payload) => {
                                ctx.telemetry.note_panic();
                                Err(DriverError::Panicked {
                                    stream: stream.name,
                                    detail: panic_detail(&payload),
                                })
                            }
                        }
                    })
                },
                || {
                    let (cfg, log) = (&cfg, &ctx.log);
                    Box::pin(async move { T::refresh(cfg, stream, log).await })
                },
            )
            .await;
        });
    }
    // Last references outside the stream tasks: a kind no stream declared must see its channel close, guard original included.
    drop((gaze_tx, video_tx, raw_video_tx, preview_tx, finished));

    T::spawn_aux(
        &cfg,
        &setup,
        &AuxContext { dev_id, telemetry, log: log.clone(), stop: fanout.sender() },
    );

    fanout.run(stop_rx, &log, dev_id, T::SPEC.label_prefix).await;
}


/// Message a panic payload carries; other payload types are reported by shape.
#[must_use]
pub fn panic_detail(payload: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else if let Some(s) = payload.downcast_ref::<&'static str>() {
        (*s).to_string()
    } else {
        "panicked with a non-string payload".to_string()
    }
}

/// Scene-video channels; present only on a stream declaring [`PacketKind::Scene`].
struct VideoChannels {
    video_tx: mpsc::Sender<Vec<SceneRegistration>>,
    raw_video_tx: mpsc::Sender<RawNal>,
    preview_tx: watch::Sender<Option<Arc<GrayFrame>>>,
}

/// Per-stream state constant across connection attempts.
struct StreamCtx {
    dev_id: u32,
    calibration: CalibrationData,
    registration: RegistrationSetup,
    log: DeviceLogFn,
    telemetry: Arc<DeviceTelemetry>,
    gaze_tx: Option<GazeSender>,
    video: Option<VideoChannels>,
    /// Held for the stream task's life: dropped (TEARDOWN written) before the task returns.
    finished: FinishedGuard,
}

/// One connect-and-stream attempt; `Err` goes to [`supervise`]. Stopping drops this future (pump dropped, reader aborted, socket closed).
async fn run_stream<T: Tracker>(
    stream: &'static StreamSpec,
    cfg: &ActivationConfig,
    state: T::StreamState,
    ctx: &StreamCtx,
) -> Result<(), DriverError> {
    let session = T::open(stream, cfg, &state, &ctx.log).await?;
    // `Up` at the first anchored packet, not PLAY: until the first Sender Report (3.4-4.9 s on Neon) packets drop as unanchored.
    let mut delivering = false;

    let mut scene = match &ctx.video {
        Some(v) => {
            let decode = DecodeStage::new(
                ctx.dev_id,
                &ctx.calibration,
                ctx.registration.clone(),
                v.video_tx.clone(),
                v.raw_video_tx.clone(),
                v.preview_tx.clone(),
                ctx.log.clone(),
                ctx.telemetry.clone(),
            )?;
            let mut stage = SceneStage::new(
                decode,
                ctx.dev_id,
                ctx.log.clone(),
                stream.gap_flag_is_unambiguous(),
            );
            // Prime with SDP parameter sets: the decoder must be ready before the first keyframe.
            let mut sprops = Vec::new();
            session.sprop_parameter_sets(&mut sprops);
            for sprop in &sprops {
                stage.prime(sprop);
            }
            Some(stage)
        }
        None => None,
    };

    // `GazeStage` owns undistortion, ordering, sequencing, `host_ingress` stamp, refusal counting and advice.
    let mut gaze = ctx.gaze_tx.as_ref().map(|tx| {
        GazeStage::new(
            ctx.dev_id,
            ctx.calibration.clone(),
            tx.clone(),
            ctx.telemetry.clone(),
            ctx.log.clone(),
            T::gaze_advice,
            T::SPEC.gaze_diag_every,
        )
        .noting_payload_len(T::SPEC.gaze_variant_by_len, T::payload_advice)
    });
    let (frame_w, frame_h) = (
        ctx.calibration.scene_camera_width_px,
        ctx.calibration.scene_camera_height_px,
    );

    // Dedicated pump task reads the socket so decode + AprilTag never stall it (full kernel buffer drops datagrams). Housekeeping runs reader-side between packets.
    // First datagram has its own deadline (`UDP_FIRST_PACKET_SECS`) on the socket read; this loop sees anchored packets only.
    let mut pump = RtpPump::spawn(
        SessionPump {
            session,
            housekeeper: Housekeeper::new(
                ctx.dev_id,
                T::SPEC.clock_remedy,
                ctx.log.clone(),
                ctx.telemetry.clone(),
            ),
            finished: ctx.finished.clone(),
        },
        stream.silence_secs,
        Some(UDP_FIRST_PACKET_SECS),
        stream.name,
        ctx.telemetry.clone(),
    );
    // Shed flag names no media: on a gaze-only stream (Neon) gaze was shed and the stage skips a sequence number; on a shared stream (G3) it may be video, so only counted (`pump_shed_packets`).
    let gaze_shed_is_ours = stream.gap_flag_is_unambiguous();
    // One toast per attempt at the first shed packet.
    let mut shed_advised = false;

    let mut batch: Vec<(TrackerPacket, bool)> = Vec::new();
    let mut video_batch: Vec<(TrackerPacket, bool)> = Vec::new();

    loop {
        batch.clear();
        video_batch.clear();
        let first = match pump.recv().await {
            Ok(p) => {
                // First timestamped packet: the stream is delivering.
                if !delivering {
                    delivering = true;
                    ctx.telemetry.link_up(stream.name);
                }
                p
            }
            // Nothing on the socket for the first-read window: blocked return path; the supervisor retries.
            Err(DriverError::Network(NetworkError::StreamSilent { .. })) if !pump.wire_seen() => {
                return Err(DriverError::Network(NetworkError::UdpSilent {
                    seconds: UDP_FIRST_PACKET_SECS,
                }));
            }
            Err(e) => return Err(e),
        };
        batch.push(first);
        // The terminal error queues behind forwarded packets: take it, finish the batch (gaze at disconnect, NALs owed to the raw-evidence fan-out), then return it.
        let mut ended = None;
        while let Some(item) = pump.try_recv() {
            match item {
                Ok(packet) => batch.push(packet),
                Err(e) => {
                    ended = Some(e);
                    break;
                }
            }
        }

        // Gaze first: cheap `try_send`s before synchronous H.264 decode, so a live consumer never queues behind decode.
        for (pkt, gapped) in batch.drain(..) {
            debug_assert!(
                stream.carries(pkt.kind),
                "{} emitted a {:?} packet on stream {:?}, which declares {:?}",
                T::SPEC.label_prefix,
                pkt.kind,
                stream.name,
                stream.kinds,
            );
            if gapped && !shed_advised {
                shed_advised = true;
                emit_device_log(&ctx.log, ctx.dev_id, "WARN", PUMP_SHED_ADVICE);
            }
            match pkt.kind {
                PacketKind::Gaze => {
                    if let Some(gaze) = gaze.as_mut() {
                        if gapped && gaze_shed_is_ours {
                            gaze.note_shed();
                        }
                        gaze.handle(&pkt, T::parse_gaze(&pkt.payload, frame_w, frame_h));
                    }
                }
                // Batched: keyframe catch-up is a decision about the whole backlog.
                PacketKind::Scene => video_batch.push((pkt, gapped)),
            }
        }

        if let Some(scene) = scene.as_mut() {
            scene.feed_batch(&mut video_batch);
        }

        if let Some(e) = ended {
            return Err(e);
        }
    }
}

/// Adapts a tracker session to the pump with between-reads housekeeping; monomorphised (static `next`).
struct SessionPump<S> {
    session: S,
    housekeeper: Housekeeper,
    /// Last on purpose: fields drop in order, so the session's Drop (TEARDOWN) runs before the guard is released.
    #[allow(dead_code)]
    finished: FinishedGuard,
}

impl<S: TrackerStream> PumpSource for SessionPump<S> {
    type Packet = TrackerPacket;

    fn next(
        &mut self,
    ) -> impl std::future::Future<Output = Result<Option<TrackerPacket>, DriverError>> + Send {
        self.session.next()
    }

    fn check_sync(&self, watchdog: &mut SyncWatchdog) {
        self.housekeeper.service(watchdog, &self.session);
    }
}
