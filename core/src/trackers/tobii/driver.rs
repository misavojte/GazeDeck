//! `TobiiDriver`, the `Tracker` for the Tobii Pro Glasses 3, with `TobiiSession`, the combined `/live/all` stream.

use super::*;

/// The live-stream URL for a unit: port and path are protocol constants (the G3 serves `/live/all` on 8554 and advertises neither).
pub(super) fn live_url(address: &str) -> String {
    format!("rtsp://{address}:{DEFAULT_RTSP_PORT}{DEFAULT_RTSP_LIVE_PATH}")
}

pub struct TobiiDriver;

impl Tracker for TobiiDriver {
    const SPEC: &'static TrackerSpec = &TOBII_SPEC;

    type Session = TobiiSession;
    /// One reconnect order per device: a reconnect waits only for this unit's previous session.
    type Setup = ReconnectOrder;
    /// Nothing to re-resolve between attempts: the address comes from mDNS, the path is fixed.
    type StreamState = ReconnectOrder;

    fn parse_gaze(
        payload: &[u8],
        frame_w: u32,
        frame_h: u32,
    ) -> Result<crate::device::RawGaze, crate::telemetry::GazeRefusal> {
        parse_gaze_payload(payload, frame_w, frame_h)
    }

    // `gaze_advice` keeps its default: a malformed `/live/all` payload is a firmware condition with no operator remedy: counted, not said.

    async fn resolve(
        cfg: &ActivationConfig,
        log: &DeviceLogFn,
    ) -> Result<ReconnectOrder, DriverError> {
        // Best-effort identification for the log; RTSP carries the data. Use the mDNS port from the blueprint, not the protocol default (`probe` reached the API on it; same port-provenance bug as the Neon path).
        if let Ok(info) = TobiiApiClient::new(&cfg.address, cfg.port).info().await {
            if let (Some(serial), Some(fw)) = (info.serial.as_ref(), info.firmware.as_ref()) {
                emit_device_log(log, cfg.dev_id, "INFO", &format!("Tobii G3 {serial} (fw {fw})"));
            }
        }
        // The one operator message about calibration, once per activation: this unit runs on datasheet intrinsics (`spec_default`). Remedy only where it helps: the app re-reads the unit at every activation outside a recording, so a new recording fixes an empty card; nothing fixes a refused block.
        if cfg.calibration.source == CalibrationSource::SpecDefault {
            emit_device_log(log, cfg.dev_id, "WARN", &calibration_warning(cfg.calibration_miss.as_ref()));
        }
        Ok(ReconnectOrder::new())
    }

    /// The G3 has exactly one stream and always offers it: nothing can be absent.
    fn stream_state(
        setup: &ReconnectOrder,
        _stream: &'static StreamSpec,
    ) -> Option<ReconnectOrder> {
        Some(setup.clone())
    }

    async fn open(
        _stream: &'static StreamSpec,
        cfg: &ActivationConfig,
        order: &ReconnectOrder,
        log: &DeviceLogFn,
    ) -> Result<TobiiSession, DriverError> {
        let dev_id = cfg.dev_id;
        let url = live_url(&cfg.address);
        emit_device_log(log, dev_id, "INFO", &format!("Connecting RTSP {url}"));

        let turn = order.wait_turn().await;
        let (session, media) = rtsp::connect(&cfg.address, DEFAULT_RTSP_PORT, &url).await?;
        let pt = |id: usize| {
            session.media.get(id).and_then(|m| m.payload_type).map_or_else(|| "?".to_string(), |p| p.to_string())
        };
        emit_device_log(
            log,
            dev_id,
            "INFO",
            &format!(
                "Tobii RTSP playing (gaze media {} PT {}, scene media {} PT {})",
                media.gaze,
                pt(media.gaze),
                media.scene,
                pt(media.scene)
            ),
        );
        Ok(TobiiSession { session, media, _turn: turn })
    }

    /// The recording unit's clock read directly (`clock_probe`): the REST client's own connection, one batch a minute, none near the RTSP socket, so racing it against stop is safe. Gives the G3 the two-way offset the Neon gets from Time Echo, which `analysis::delivery` rests `A` on (Sender-Report pairs are a lower bound). A failed batch is counted (`time_echo.failures`) and logged on channel 3; two failed attempts in a row also give one device-log WARN (`clock_probe`).
    fn spawn_aux(cfg: &Arc<ActivationConfig>, _setup: &ReconnectOrder, aux: &AuxContext) {
        let (address, port) = (cfg.address.clone(), cfg.port);
        // The battery scale (fraction 0..1, from g3pylib) is unverified on hardware: log the raw level once per activation for the human test (a percent-scale unit at 1 % would read as full). INFO when it parses as a fraction; WARN when it does not, since the tile then says "not reported" forever.
        let client = TobiiApiClient::new(&address, port);
        tokio::spawn(async move {
            match client.battery_level_text().await {
                Ok(raw) if super::http_api::parse_battery_fraction(&raw).is_none() => log::warn!(
                    "G3 {address}: raw system/battery.level = {raw}, expected a fraction 0..1; the battery shows as not reported"
                ),
                Ok(raw) => log::info!("G3 {address}: raw system/battery.level = {raw}"),
                Err(e) => log::info!("G3 {address}: system/battery.level did not read: {e}"),
            }
        });
        let address = cfg.address.clone();
        crate::device::spawn_clock_probe(aux, crate::device::ProbeCadence::DEFAULT, move || {
            let probe = crate::trackers::tobii::time_query::G3ClockProbe::new(&address, port);
            async move { Ok(probe) }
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
        // The REST shim on the recording unit, as `probe` used (client's 3 s timeout): identity and battery concurrently; only identity decides reachability.
        Box::pin(async move {
            let client = TobiiApiClient::new(&blueprint.address, blueprint.port);
            let (info, battery) = tokio::join!(client.info(), client.battery());
            info.map(|_| battery).map_err(DriverError::Unreachable)
        })
    }
}

/// Operator message for a G3 on datasheet intrinsics: its card holds no recording and no earlier copy was kept.
pub(super) const CALIBRATION_REMEDY: &str = "Make one short recording on the glasses and stop it; \
     the next session start reads this unit's camera calibration again.";

/// The operator's WARN for datasheet values: the recording remedy for an empty card or another head unit's recording (that one names both serials first); otherwise the reason without a remedy (a new recording would meet the same refusal).
pub(super) fn calibration_warning(miss: Option<&CalibrationMiss>) -> String {
    match miss {
        Some(CalibrationMiss::NothingToRead) => CALIBRATION_REMEDY.to_string(),
        Some(CalibrationMiss::OtherHeadUnit { recorded, attached }) => format!(
            "The newest recording on the card was made with head unit {recorded}; these glasses carry head unit {attached}. {CALIBRATION_REMEDY}"
        ),
        Some(CalibrationMiss::NotRead(why)) => {
            format!("Camera calibration not read from this unit ({why}); running on datasheet values.")
        }
        None => "Camera calibration not read from this unit; running on datasheet values.".to_string(),
    }
}

/// The whole calibration read at probe, head unit included: up to 21 small GETs, milliseconds when it works; the cap stops a slow unit holding a scan or activation for 3 s per request.
const CALIBRATION_READ_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

/// What the card gave: the newest recording's calibration with its head unit, an empty card, or a failure with its reason.
#[derive(Debug, Clone)]
pub(super) enum CardRead {
    Read(CalibrationData, RecordingHead),
    Empty,
    Failed(String),
}

/// The head unit a card read was made with: its serial, no serial from either REST route, or no answer before the read budget ran out (the routes may be fine).
#[derive(Debug, Clone)]
pub(super) enum RecordingHead {
    Known(String),
    Unread,
    TimedOut,
}

/// What the probe lists: the calibration, why it is the datasheet's, its head unit (`camera_unit_id`, the cache key), and a channel-3 warning naming each serial not read.
#[derive(Debug, Clone)]
pub(super) struct ProbeCalibration {
    pub calibration: CalibrationData,
    pub miss: Option<CalibrationMiss>,
    pub camera_unit_id: Option<String>,
    pub warning: Option<String>,
}

/// The attached head unit was not read (`system.head-unit-serial` gave no serial): nothing is stored and no kept copy loads. Also in a failed read's reason, so the tile says why.
pub(super) const HEAD_UNIT_UNKNOWN: &str = "head-unit serial not read; calibration cache not used";

/// The recording's head unit was not read (neither `meta/HuSerial` nor `meta-lookup` gave a serial): the card read is used unverified and never kept; the app may still prefer the attached head unit's kept copy, so this claims nothing about the cache.
pub(super) const RECORDING_HEAD_UNIT_UNKNOWN: &str =
    "recording's head unit not read (no serial from meta/HuSerial or meta-lookup); card calibration unverified, not kept";

/// The recording's head-unit lookup was cut off by `CALIBRATION_READ_BUDGET`: this names no route as failing.
pub(super) const RECORDING_HEAD_UNIT_TIMED_OUT: &str =
    "recording's head unit not read: no answer within 5 s; card calibration unverified, not kept";
const _: () = assert!(CALIBRATION_READ_BUDGET.as_secs() == 5, "RECORDING_HEAD_UNIT_TIMED_OUT names 5 s");

/// The recording's head unit from its budgeted lookup: a cut-off is not a route that gave no serial.
pub(super) fn recording_head(lookup: Result<Option<String>, tokio::time::error::Elapsed>) -> RecordingHead {
    match lookup {
        Ok(Some(head)) => RecordingHead::Known(head),
        Ok(None) => RecordingHead::Unread,
        Err(_) => RecordingHead::TimedOut,
    }
}

/// Decide the listed calibration from the card read and the attached head unit. A read is this camera's only when the recording's head unit is the attached one: then it is `device`, keyed by that head unit. Made with another head unit it is another camera's: datasheet values, `OtherHeadUnit` with both serials, keyed by the attached head unit so its own kept copy replaces them. Either serial unknown: the read is used (`device`) but keyed by nothing, so never kept, and the warning names each serial not read (attached first). An empty card or failed read is keyed by the attached head unit, so its copy loads.
pub(super) fn decide_calibration(read: CardRead, attached: Option<&str>) -> ProbeCalibration {
    let attached = attached.map(str::to_string);
    let unkeyed = |calibration, miss, warning: String| ProbeCalibration {
        calibration,
        miss,
        camera_unit_id: None,
        warning: Some(warning),
    };
    let recording_text = |head: &RecordingHead| match head {
        RecordingHead::Unread => Some(RECORDING_HEAD_UNIT_UNKNOWN),
        RecordingHead::TimedOut => Some(RECORDING_HEAD_UNIT_TIMED_OUT),
        RecordingHead::Known(_) => None,
    };
    match (read, attached) {
        (CardRead::Read(calibration, RecordingHead::Known(recorded)), Some(attached)) => {
            if same_head_unit(&recorded, &attached) {
                ProbeCalibration { calibration, miss: None, camera_unit_id: Some(attached), warning: None }
            } else {
                ProbeCalibration {
                    calibration: tobii_g3_default_calibration(),
                    miss: Some(CalibrationMiss::OtherHeadUnit { recorded, attached: attached.clone() }),
                    camera_unit_id: Some(attached),
                    warning: None,
                }
            }
        }
        (CardRead::Read(calibration, RecordingHead::Unread), Some(_)) => {
            unkeyed(calibration, None, RECORDING_HEAD_UNIT_UNKNOWN.to_string())
        }
        (CardRead::Read(calibration, RecordingHead::TimedOut), Some(_)) => {
            unkeyed(calibration, None, RECORDING_HEAD_UNIT_TIMED_OUT.to_string())
        }
        (CardRead::Read(calibration, head), None) => {
            let warning = match recording_text(&head) {
                Some(text) => format!("{HEAD_UNIT_UNKNOWN}; {text}"),
                None => HEAD_UNIT_UNKNOWN.to_string(),
            };
            unkeyed(calibration, None, warning)
        }
        (CardRead::Empty, Some(attached)) => ProbeCalibration {
            calibration: tobii_g3_default_calibration(),
            miss: Some(CalibrationMiss::NothingToRead),
            camera_unit_id: Some(attached),
            warning: None,
        },
        (CardRead::Empty, None) => unkeyed(
            tobii_g3_default_calibration(),
            Some(CalibrationMiss::NothingToRead),
            HEAD_UNIT_UNKNOWN.to_string(),
        ),
        (CardRead::Failed(why), Some(attached)) => ProbeCalibration {
            calibration: tobii_g3_default_calibration(),
            miss: Some(CalibrationMiss::NotRead(why)),
            camera_unit_id: Some(attached),
            warning: None,
        },
        (CardRead::Failed(why), None) => unkeyed(
            tobii_g3_default_calibration(),
            Some(CalibrationMiss::NotRead(format!("{why}; {HEAD_UNIT_UNKNOWN}"))),
            HEAD_UNIT_UNKNOWN.to_string(),
        ),
    }
}

pub(super) async fn probe(
    dev: &crate::device::discovery::DiscoveredDevice,
    numeric_id: u32,
    _log: DeviceLogFn,
) -> Result<DeviceBlueprint, DriverError> {
    let client = TobiiApiClient::new(&dev.ip_address, dev.port);
    let (info, attached) = tokio::join!(client.info(), client.head_unit_serial());
    let info = info.map_err(DriverError::Unreachable)?;
    // Configured gaze-frequency mode (Hz) for the manifest; `None` until the REST path is verified (`GAZE_FREQUENCY_REST_PATH` in `trackers/tobii/http_api.rs`).
    let configured_gaze_hz = info.gaze_frequency_hz;
    let serial = info
        .serial
        .or_else(|| dev.phone_id.clone())
        .unwrap_or_else(|| dev.ip_address.clone());
    let name = format!("Tobii G3 {serial}");

    // The unit's calibration from the newest recording on its card, with that recording's head unit. Never a refusal: without it the device runs on datasheet values (`spec_default`); gazedeck-app substitutes its kept copy of the attached head unit and `resolve` warns when there is neither. One budget over both reads; the head unit's read failing or running out keeps the calibration, unverified.
    let deadline = tokio::time::Instant::now() + CALIBRATION_READ_BUDGET;
    let read = match tokio::time::timeout_at(deadline, client.scene_camera_calibration()).await {
        Ok(Ok(Some(card))) => {
            let recorded = recording_head(tokio::time::timeout_at(deadline, client.recording_head_unit(&card)).await);
            CardRead::Read(card.calibration, recorded)
        }
        Ok(Ok(None)) => CardRead::Empty,
        Ok(Err(e)) => CardRead::Failed(e.to_string()),
        Err(_) => CardRead::Failed(format!("no answer within {} s", CALIBRATION_READ_BUDGET.as_secs())),
    };
    if let CardRead::Failed(why) = &read {
        log::warn!("[tobii] {name}: scene camera calibration not read ({why}); datasheet values");
    }
    let decided = decide_calibration(read, attached.as_deref());
    if let Some(warning) = &decided.warning {
        log::warn!("[tobii] {name}: {warning}");
    }

    Ok(DeviceBlueprint {
        device_type: DeviceType::TobiiG3,
        device_id_numeric: numeric_id,
        device_id_hardware: serial,
        name,
        label: String::new(),
        address: dev.ip_address.clone(),
        port: dev.port,
        calibration: decided.calibration,
        configured_gaze_hz,
        calibration_miss: decided.miss,
        camera_unit_id: decided.camera_unit_id,
        attached_unit_id: attached,
    })
}

/// The G3's combined `/live/all` session: scene video and gaze, two media in one RTSP session, told apart per packet by `media_id`.
pub struct TobiiSession {
    pub(super) session: RtspSession,
    pub(super) media: G3Media,
    /// This unit's reconnect turn, released when this session drops.
    pub(super) _turn: Option<tokio::sync::OwnedSemaphorePermit>,
}

/// The TEARDOWN is written in the drop body, before any field drops: the turn passes to the next connect only after it. `RtspSession::close` is idempotent.
impl Drop for TobiiSession {
    fn drop(&mut self) {
        self.session.close();
    }
}

impl TrackerStream for TobiiSession {
    fn next(
        &mut self,
    ) -> impl std::future::Future<Output = Result<Option<TrackerPacket>, DriverError>> + Send {
        // The Neon's path (same `next_synced_rtp`, struct literal over a refcounted `Bytes`, `host_ingress` stamped reader-side). Only the two picked media have sockets, so a non-gaze packet is scene video.
        let gaze = self.media.gaze;
        async move {
            let synced = self.session.next_synced_rtp().await.map_err(DriverError::from)?;
            Ok(synced.map(|SyncedRtpPacket { pkt, unix_ts }| TrackerPacket {
                kind: if pkt.media_id == gaze { PacketKind::Gaze } else { PacketKind::Scene },
                media_id: pkt.media_id,
                payload: pkt.payload,
                device_ts: unix_ts,
                host_ingress: std::time::Instant::now(),
                sequence: pkt.sequence,
                marker: pkt.marker,
            }))
        }
    }

    // No `sprop_parameter_sets`: the G3 sends SPS and PPS in band. `g3pylib` never reads the SDP's (`streams.py:417-425`); forwarding them would change every G3 `video.h264` (priming writes them to the raw-NAL recording). Never forward all media's: the eye cameras are H.264 too.
}

/// Media enumeration for the combined session: the whole difference between the vendors'
/// housekeeping (Neon: one RTSP session per sensor; G3: two media in one).
impl SessionClock for TobiiSession {
    fn session_epoch(&self) -> u64 {
        self.session.session_epoch()
    }

    fn drain_media_state(&self, out: &mut Vec<MediaClockView>) {
        for (media_id, name) in [(self.media.gaze, "gaze"), (self.media.scene, "video")] {
            let Some(obs) = self.session.media_clock(media_id) else { continue };
            out.push(MediaClockView {
                media_id,
                name,
                obs,
                pairs: self.session.take_clock_pairs(media_id),
                link: self.session.media_link(media_id),
            });
        }
    }

    /// The Neon's `OPTIONS` keepalive on the aggregate URL, naming the session: one per session, both media share its timer.
    fn poll_keepalive(&self) {
        self.session.poll_keepalive();
    }
}
