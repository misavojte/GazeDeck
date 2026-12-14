//! `NeonDriver` (the Neon `Tracker`) with `NeonSetup`, `SensorUrls` and `NeonSession`, the per-sensor RTSP stream.

use super::*;

/// RTSP URLs `/api/status` offered for the sensors GazeDeck streams.
#[derive(Debug, Clone, Default)]
pub struct SensorUrls {
    pub gaze: Option<String>,
    pub world: Option<String>,
}

impl SensorUrls {
    #[must_use]
    pub fn from_sensors(sensors: &[SensorInfo]) -> Self {
        let mut urls = SensorUrls::default();

        for s in sensors {
            if s.conn_type != "DIRECT" || !s.connected { continue; }
            match s.name.as_str() {
                "gaze" if urls.gaze.is_none() => urls.gaze = s.url.clone(),
                "world" if urls.world.is_none() => urls.world = s.url.clone(),
                _ => {} // "imu" intentionally ignored: the IMU is unused.
            }
        }
        urls
    }

    /// The URL for the stream the spec calls `name`.
    pub(super) fn for_stream(&self, name: &str) -> Option<String> {
        match name {
            STREAM_GAZE => self.gaze.clone(),
            STREAM_VIDEO => self.world.clone(),
            _ => None,
        }
    }
}

/// No probe this activation: the operator can update the Companion app before the session cannot be re-run.
pub(super) const PROBE_NO_PORT: &str = "No clock probe: the Companion app advertises no Time Echo port, so this tracker's gaze is timed on this computer by arrival (late by the network delay) and timing against another tracker can be off by tens of ms. Update the Companion app.";

/// What one `/api/status` round trip at activation yields.
pub struct NeonSetup {
    pub(super) urls: SensorUrls,
    /// Companion Time Echo port (`Phone.time_echo_port`); `None` on versions that do not advertise one. Feeds the footer's device-host clock offset (what offline delivery analysis rests `A` on); aux task only, never live.
    pub(super) time_echo_port: Option<u16>,
}

pub struct NeonDriver;

impl Tracker for NeonDriver {
    const SPEC: &'static TrackerSpec = &NEON_SPEC;

    type Session = NeonSession;
    type Setup = NeonSetup;
    /// The sensor's RTSP URL; re-resolvable (hence the Neon's `refresh_after`): the phone can reassign sensor ports.
    type StreamState = String;

    fn parse_gaze(
        payload: &[u8],
        frame_w: u32,
        frame_h: u32,
    ) -> Result<crate::device::RawGaze, GazeRefusal> {
        parse_gaze_payload(payload, frame_w, frame_h)
    }

    /// The Companion app's remedy for a refusal, if any; the engine owns the emit and the per-device latch.
    fn gaze_advice(reason: GazeRefusal) -> Option<&'static str> {
        match reason {
            GazeRefusal::UnsupportedVariant => Some(
                "Companion app is streaming the experimental dual-monocular gaze \
                 payload (17 bytes, left+right eye only). It carries no binocular \
                 gaze point, so these samples are dropped rather than reported as \
                 combined gaze; this device will record no gaze. Update the Neon \
                 Companion app to restore binocular streaming.",
            ),
            GazeRefusal::Unusable => None,
        }
    }

    /// Compute eye state off: the operator can turn it on before the next participant.
    fn payload_advice(payload_len: usize) -> Option<&'static str> {
        eye_state_advice(payload_len)
    }

    async fn resolve(
        cfg: &ActivationConfig,
        log: &DeviceLogFn,
    ) -> Result<NeonSetup, DriverError> {
        let dev_id = cfg.dev_id;
        emit_device_log(
            log,
            dev_id,
            "INFO",
            &format!("Querying Neon status at {}:{}...", cfg.address, cfg.port),
        );
        let client = PupilApiClient::new(&cfg.address, cfg.port);
        // No `SensorUrls::default()` fallback: it would fail activation with a "no sensors" message masking the real cause.
        let status = client.status().await.map_err(|e| {
            let err = DriverError::StatusQuery(e);
            emit_device_log(log, dev_id, "ERROR", &err.to_string());
            err
        })?;

        let summary: Vec<String> = status
            .sensors
            .iter()
            .map(|s| {
                format!(
                    "{}/{} {}: {}",
                    s.name,
                    s.conn_type,
                    if s.connected { "on" } else { "off" },
                    s.url.as_deref().unwrap_or("no url"),
                )
            })
            .collect();
        emit_device_log(log, dev_id, "INFO", &format!("Sensors: [{}]", summary.join(", ")));

        // `status.rtsp_port` is deliberately unread: per-sensor URLs carry host:port.
        Ok(NeonSetup {
            urls: SensorUrls::from_sensors(&status.sensors),
            time_echo_port: status.time_echo_port,
        })
    }

    fn stream_state(setup: &NeonSetup, stream: &'static StreamSpec) -> Option<String> {
        setup.urls.for_stream(stream.name)
    }

    async fn open(
        stream: &'static StreamSpec,
        _cfg: &ActivationConfig,
        url: &String,
        log: &DeviceLogFn,
    ) -> Result<NeonSession, DriverError> {
        // One RTSP session per sensor: the stream's single declared kind is the kind of every packet on it.
        let kind = stream.kinds[0];
        emit_device_log(log, _cfg.dev_id, "INFO", &format!("{} RTSP: {url}", stream.name));
        let session = connect_single_stream(url).await?;
        Ok(NeonSession { session, kind, name: stream.name })
    }

    /// Re-query `/api/status` for a fresh URL after several consecutive reconnect failures (ports reassigned, or the sensor re-enabled with different params).
    async fn refresh(
        cfg: &ActivationConfig,
        stream: &'static StreamSpec,
        log: &DeviceLogFn,
    ) -> Option<String> {
        let (dev_id, name) = (cfg.dev_id, stream.name);
        // Name the endpoint queried: a wrong-port bug survived because nothing said which one recovery used.
        emit_device_log(
            log,
            dev_id,
            "INFO",
            &format!(
                "Re-querying http://{}:{}/api/status for a fresh {name} URL",
                cfg.address, cfg.port
            ),
        );
        // A silent recovery failure hid a wrong port: report it and let the supervisor retry.
        let status = match PupilApiClient::new(&cfg.address, cfg.port).status().await {
            Ok(status) => status,
            Err(e) => {
                // Restates the outage banner + row already carry: Link.
                emit_link_log(
                    log,
                    dev_id,
                    "WARN",
                    &format!("{name} URL refresh failed: {e}; keeping the previous URL"),
                );
                return None;
            }
        };
        let Some(new_url) = SensorUrls::from_sensors(&status.sensors).for_stream(name) else {
            emit_device_log(
                log,
                dev_id,
                "WARN",
                &format!("{name} URL refresh: /api/status lists no connected {name} sensor"),
            );
            return None;
        };
        emit_device_log(log, dev_id, "INFO", &format!("{name} URL refreshed: {new_url}"));
        Some(new_url)
    }

    /// The Companion's Time Echo client: its own TCP connection, one batch a minute, no RTSP socket, so racing it against stop is safe. It is the device-host offset `analysis::delivery` rests `A` on (Sender-Report pairs are a lower bound, low by their transit delay), so a missing port costs the recording its measured offset: one WARN device log per activation, since the operator can act (update the Companion app) before the session cannot be re-run.
    fn spawn_aux(cfg: &Arc<ActivationConfig>, setup: &NeonSetup, aux: &AuxContext) {
        let dev_id = aux.dev_id;
        let Some(port) = setup.time_echo_port else {
            log::warn!(
                "[neon {dev_id}] /api/status advertises no time_echo_port; the offline delivery \
                 analysis will fall back to the Sender-Report lower bound for this device's clock offset"
            );
            crate::logging::emit_device_log(&aux.log, dev_id, "WARN", PROBE_NO_PORT);
            return;
        };
        let address = cfg.address.clone();
        crate::device::spawn_clock_probe(aux, crate::device::ProbeCadence::DEFAULT, move || {
            let address = address.clone();
            async move { crate::trackers::neon::time_echo::TimeEchoProbe::connect(&address, port).await }
        });
    }

    fn probe<'a>(
        dev: &'a crate::device::discovery::DiscoveredDevice,
        numeric_id: u32,
        log: DeviceLogFn,
    ) -> futures_util::future::BoxFuture<'a, Result<DeviceBlueprint, DriverError>> {
        Box::pin(probe(dev, numeric_id, log))
    }

    fn ping(
        blueprint: &DeviceBlueprint,
    ) -> futures_util::future::BoxFuture<'_, Result<Option<crate::device::Battery>, DriverError>> {
        // `/api/status` on the control port: an answer means the app is up on a reachable phone (bounded by the client's 5 s timeout); the same answer carries the battery.
        Box::pin(async move {
            PupilApiClient::new(&blueprint.address, blueprint.port)
                .info()
                .await
                .map(|info| info.battery)
                .map_err(DriverError::Unreachable)
        })
    }
}

pub(super) async fn probe(
    dev: &crate::device::discovery::DiscoveredDevice,
    numeric_id: u32,
    log: DeviceLogFn,
) -> Result<DeviceBlueprint, DriverError> {
    let client = PupilApiClient::new(&dev.ip_address, dev.port);
    let api_info = client.info().await.map_err(DriverError::Unreachable)?;

    let name = dev.phone_name.clone()
        .or(api_info.phone_name)
        .unwrap_or_else(|| format!("Neon @ {}", dev.ip_address));
    let hw_id = dev.phone_id.clone()
        .or(api_info.phone_id)
        .unwrap_or_else(|| dev.ip_address.clone());

    // No usable calibration: refuse the device; placeholder intrinsics would record silently wrong projections.
    let calib = match client.calibration().await {
        Ok(c) => c,
        Err(e) => {
            let err = DriverError::NoCalibration { name, source: e };
            emit_device_log(&log, numeric_id, "ERROR", &err.to_string());
            return Err(err);
        }
    };

    Ok(DeviceBlueprint {
        device_type: DeviceType::Neon,
        device_id_numeric: numeric_id,
        device_id_hardware: hw_id,
        name,
        label: String::new(),
        address: dev.ip_address.clone(),
        port: dev.port,
        calibration: calib,
        // The Neon streams gaze at a fixed 200 Hz: no gaze-frequency mode to read at probe time.
        configured_gaze_hz: None,
        calibration_miss: None,
        camera_unit_id: None,
        attached_unit_id: None,
    })
}

pub(super) async fn connect_single_stream(url: &str) -> Result<RtspSession, NetworkError> {
    let invalid = |reason: &str| NetworkError::InvalidUrl {
        url: url.to_string(),
        reason: reason.to_string(),
    };
    let parsed = url::Url::parse(url).map_err(|e| invalid(&e.to_string()))?;
    let host = parsed.host_str().ok_or_else(|| invalid("no host"))?;
    let host_clean = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    let port = parsed.port().ok_or_else(|| invalid("no port"))?;

    let mut session = RtspSession::connect(host_clean, port).await?;
    session.describe_url(url).await?;
    session.setup_all().await?;
    session.play_url(url).await?;
    Ok(session)
}

/// One Neon sensor's RTSP session: one connection per sensor, so it serves one kind; kind and telemetry name are handed over at `open` (the RTSP session does not know which sensor it carries).
pub struct NeonSession {
    pub(super) session: RtspSession,
    pub(super) kind: PacketKind,
    pub(super) name: &'static str,
}

impl TrackerStream for NeonSession {
    fn next(
        &mut self,
    ) -> impl std::future::Future<Output = Result<Option<TrackerPacket>, DriverError>> + Send {
        // Struct literal on the pump's statically instantiated path: `payload` is a refcounted `Bytes`, never copied.
        let kind = self.kind;
        async move {
            let synced = self.session.next_synced_rtp().await.map_err(DriverError::from)?;
            Ok(synced.map(|SyncedRtpPacket { pkt, unix_ts }| TrackerPacket {
                kind,
                media_id: pkt.media_id,
                payload: pkt.payload,
                device_ts: unix_ts,
                host_ingress: std::time::Instant::now(),
                sequence: pkt.sequence,
                marker: pkt.marker,
            }))
        }
    }

    /// SPS/PPS arrive only at stream start on this encoder, so the SDP copy is the decoder's only chance to be ready for the first keyframe.
    fn sprop_parameter_sets(&self, out: &mut Vec<String>) {
        for media in &self.session.media {
            out.extend(media.sprop_parameter_sets.iter().cloned());
        }
    }
}

impl SessionClock for NeonSession {
    fn session_epoch(&self) -> u64 {
        self.session.session_epoch()
    }

    fn drain_media_state(&self, out: &mut Vec<MediaClockView>) {
        for media_id in 0..self.session.media.len() {
            let Some(obs) = self.session.media_clock(media_id) else { continue };
            out.push(MediaClockView {
                media_id,
                name: self.name,
                obs,
                pairs: self.session.take_clock_pairs(media_id),
                link: self.session.media_link(media_id),
            });
        }
    }

    fn poll_keepalive(&self) {
        self.session.poll_keepalive();
    }
}
