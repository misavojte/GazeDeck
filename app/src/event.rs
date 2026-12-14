//! What the application tells a client, as data: every client (desktop shell, CLI) gets the same stream.
//! An enum, not `(name, json)` pairs: the compiler flags a client when the set grows, and the CLI reads it without a JSON parse. [`AppEvent::name`] and [`AppEvent::payload`] reproduce the desktop shell's wire shape exactly.
//! Not a fourth reporting channel: the transport for channel 2 (operator can act now), filled by [`GazeDeck::device_log`](crate::GazeDeck::device_log) and, session-wide, `GazeDeck::consumer_left`. Channels 1 and 3 never travel here.

use std::sync::Arc;

use serde::Serialize;

use gazedeck_core::live::{DeviceLiveState, GazeBinOut, PoseBinOut, ProbeStatusOut};
use gazedeck_core::logging::LogTopic;

use crate::session::Readiness;

#[derive(Debug, Clone)]
pub enum AppEvent {
    /// Operator-facing device message (channel 2). Levels are the `log` facade's spellings, as `gazedeck-core`'s `DeviceLogFn` delivers them.
    /// `topic` `Link`: the line restates the device's link state (row + live banner show it); `WriteFailures`: it restates
    /// `evidence.write_failures` (GUI pill + Stop line show it).
    DeviceLog { device_id: u32, level: String, message: String, topic: LogTopic },
    /// A device's pipeline has started, not "the tracker is streaming": `LiveState.link` answers that.
    DeviceConnected { device_id: u32 },
    /// A device's pipeline has finished unwinding (stop, failure or panic).
    DeviceDisconnected { device_id: u32 },
    /// The per-device raw-frame WebSocket is listening on `port`; the CLI ignores it.
    FrameServer { device_id: u32, port: u16 },
    /// 30 Hz snapshot: gaze dot, detected tags, surface overlay, link state. Boxed: `DeviceLiveState` is by far the largest variant and would size `AppEvent` for the 1 Hz and one-shot paths.
    /// `episode` = progress of the device's validation episode in flight, `None` without one.
    LiveState { device_id: u32, state: Box<DeviceLiveState>, episode: Option<Box<crate::session::EpisodeProgress>> },
    /// 1 Hz strip-chart window: the newest three device-time bins of each ring, re-sent while filling; the client upserts by `t`.
    Window {
        device_id: u32,
        gaze: Vec<GazeBinOut>,
        pose: Vec<PoseBinOut>,
        /// The residual gate in force, so a chart draws the limit, not a client constant.
        max_reproj_err_px: f64,
        /// The stale side of the freshness gate in force, ms (`ProjectionStage::max_pose_age_seconds`), a profile setting the pose latency chart draws.
        max_pose_age_ms: f64,
        /// The newest two-way clock-probe batch the live `A` rests on; `None` until the first lands.
        probe: Option<ProbeStatusOut>,
    },
    /// What a device starting a session has delivered so far ([`Readiness`]), sent by [`GazeDeck::start_session`](crate::GazeDeck::start_session) on each change; the start fails after `timeout_s`.
    Warmup { device_id: u32, readiness: Readiness, timeout_s: f64 },
    /// A consumer (stimulus program) left while a recording is open: `peer` its `ip:port`, `remaining` consumers still receiving gaze, `close_code` the WebSocket close code it sent (`None`: no Close frame, a crash or lost link). Session-wide: the GUI toasts it, the CLI prints it. Not sent with no recording open.
    ConsumerLeft { peer: String, remaining: u32, close_code: Option<u16> },
    /// The automatic analysis run of a profile changed step or ended; one per recording step, never blocking.
    AnalysisRun(crate::offline::AnalysisRun),
    /// One recording of a gazeMapper batch done ([`GazeDeck::export_recordings_for_gazemapper`](crate::GazeDeck::export_recordings_for_gazemapper)).
    MapperExport(crate::offline::MapperExportStep),
    /// One selected recording of a GazePlotter bundle handled ([`GazeDeck::export_study_for_gazeplotter`](crate::GazeDeck::export_study_for_gazeplotter)).
    StudyExport(crate::offline::StudyExportStep),
}

impl AppEvent {
    /// The one builder of a channel-2 line ([`GazeDeck::device_log`](crate::GazeDeck::device_log) uses it too).
    pub(crate) fn device_log(device_id: u32, level: &str, message: impl Into<String>, topic: LogTopic) -> Self {
        AppEvent::DeviceLog { device_id, level: level.to_string(), message: message.into(), topic }
    }

    /// A channel-2 line no persistent screen element restates (toasted by level).
    pub(crate) fn general(device_id: u32, level: &str, message: impl Into<String>) -> Self {
        Self::device_log(device_id, level, message, LogTopic::General)
    }

    /// The event name on the desktop shell's bus. A contract with `tauri/app/lib/shell/shell.svelte.ts`, pinned by `event::tests::the_wire_names_are_the_ones_the_frontend_listens_for`.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::DeviceLog { .. } => "device:log",
            Self::DeviceConnected { .. } => "device:connected",
            Self::DeviceDisconnected { .. } => "device:disconnected",
            Self::FrameServer { .. } => "device:frame_server",
            Self::LiveState { .. } => "device:live_state",
            Self::Window { .. } => "device:window",
            Self::Warmup { .. } => "device:warmup",
            Self::ConsumerLeft { .. } => "consumer:left",
            Self::AnalysisRun(_) => "analysis:run",
            Self::MapperExport(_) => "export:gazemapper",
            Self::StudyExport(_) => "export:gazeplotter",
        }
    }

    /// The device this is about; `None` for a session-wide event (`ConsumerLeft`), which a client shows without routing.
    #[must_use]
    pub fn device_id(&self) -> Option<u32> {
        match self {
            Self::DeviceLog { device_id, .. }
            | Self::DeviceConnected { device_id }
            | Self::DeviceDisconnected { device_id }
            | Self::FrameServer { device_id, .. }
            | Self::LiveState { device_id, .. }
            | Self::Window { device_id, .. }
            | Self::Warmup { device_id, .. } => Some(*device_id),
            Self::ConsumerLeft { .. } | Self::AnalysisRun(_) | Self::MapperExport(_) | Self::StudyExport(_) => None,
        }
    }

    /// The typed body, in the shape the frontend destructures.
    #[must_use]
    pub fn payload(&self) -> EventPayload<'_> {
        match self {
            Self::DeviceLog { device_id, level, message, topic } => {
                EventPayload::Log(DeviceLogPayload { device_id: *device_id, level, message, topic: *topic })
            }
            Self::DeviceConnected { device_id } | Self::DeviceDisconnected { device_id } => {
                EventPayload::Device(DevicePayload { device_id: *device_id })
            }
            Self::FrameServer { device_id, port } => {
                EventPayload::FrameServer(FrameServerPayload { device_id: *device_id, port: *port })
            }
            Self::LiveState { device_id, state, episode } => {
                EventPayload::LiveState(LiveStatePayload { device_id: *device_id, state, episode: episode.as_deref() })
            }
            Self::Window { device_id, gaze, pose, max_reproj_err_px, max_pose_age_ms, probe } => {
                EventPayload::Window(WindowPayload {
                    device_id: *device_id,
                    gaze,
                    pose,
                    max_reproj_err_px: *max_reproj_err_px,
                    max_pose_age_ms: *max_pose_age_ms,
                    probe,
                })
            }
            Self::Warmup { device_id, readiness, timeout_s } => EventPayload::Warmup(WarmupPayload {
                device_id: *device_id,
                link: readiness.link,
                gaze: readiness.gaze,
                video: readiness.video,
                timeout_s: *timeout_s,
            }),
            Self::ConsumerLeft { peer, remaining, close_code } => EventPayload::ConsumerLeft(ConsumerLeftPayload {
                peer,
                remaining: *remaining,
                close_code: *close_code,
            }),
            Self::AnalysisRun(run) => EventPayload::Analysis(run),
            Self::MapperExport(step) => EventPayload::MapperExport(step),
            Self::StudyExport(step) => EventPayload::StudyExport(step),
        }
    }
}

#[derive(Clone, Serialize, specta::Type)]
pub struct DeviceLogPayload<'a> {
    pub device_id: u32,
    pub level: &'a str,
    pub message: &'a str,
    pub topic: LogTopic,
}

#[derive(Clone, Serialize, specta::Type)]
pub struct ConsumerLeftPayload<'a> {
    pub peer: &'a str,
    pub remaining: u32,
    pub close_code: Option<u16>,
}

#[derive(Clone, Serialize, specta::Type)]
pub struct DevicePayload {
    pub device_id: u32,
}

#[derive(Clone, Serialize, specta::Type)]
pub struct FrameServerPayload {
    pub device_id: u32,
    pub port: u16,
}

#[derive(Clone, Serialize, specta::Type)]
pub struct LiveStatePayload<'a> {
    pub device_id: u32,
    pub state: &'a DeviceLiveState,
    pub episode: Option<&'a crate::session::EpisodeProgress>,
}

#[derive(Clone, Serialize, specta::Type)]
pub struct WindowPayload<'a> {
    pub device_id: u32,
    pub gaze: &'a [GazeBinOut],
    pub pose: &'a [PoseBinOut],
    pub max_reproj_err_px: f64,
    pub max_pose_age_ms: f64,
    pub probe: &'a Option<ProbeStatusOut>,
}

#[derive(Clone, Serialize, specta::Type)]
pub struct WarmupPayload {
    pub device_id: u32,
    pub link: bool,
    pub gaze: bool,
    pub video: bool,
    pub timeout_s: f64,
}

/// One event's body. Untagged: the wire shape is the struct itself.
#[derive(Clone, Serialize)]
#[serde(untagged)]
pub enum EventPayload<'a> {
    Log(DeviceLogPayload<'a>),
    Device(DevicePayload),
    FrameServer(FrameServerPayload),
    LiveState(LiveStatePayload<'a>),
    Window(WindowPayload<'a>),
    Warmup(WarmupPayload),
    ConsumerLeft(ConsumerLeftPayload<'a>),
    Analysis(&'a crate::offline::AnalysisRun),
    MapperExport(&'a crate::offline::MapperExportStep),
    StudyExport(&'a crate::offline::StudyExportStep),
}

/// Where a client receives [`AppEvent`]s. `Arc<dyn Fn>`, not a channel: the shell's emit is synchronous, and a channel would queue a 30 Hz latest-value stream. A client that wants a queue builds one in its own sink.
/// The sink must not block: it is called from the per-device select loop and from `DeviceLogFn` call sites between packets on a driver's read path.
pub type EventSink = Arc<dyn Fn(AppEvent) + Send + Sync>;

/// A sink that discards everything, for tests and polling clients.
#[must_use]
pub fn null_sink() -> EventSink {
    Arc::new(|_| {})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_variants() -> Vec<AppEvent> {
        vec![
            AppEvent::DeviceLog { device_id: 1, level: "WARN".into(), message: "m".into(), topic: LogTopic::Link },
            AppEvent::DeviceConnected { device_id: 1 },
            AppEvent::DeviceDisconnected { device_id: 1 },
            AppEvent::FrameServer { device_id: 1, port: 9000 },
            AppEvent::LiveState { device_id: 1, state: Box::default(), episode: None },
            AppEvent::Window {
                device_id: 1,
                gaze: Vec::new(),
                pose: Vec::new(),
                max_reproj_err_px: 2.0,
                max_pose_age_ms: 50.0,
                probe: None,
            },
            AppEvent::Warmup {
                device_id: 1,
                readiness: Readiness { link: true, gaze: false, video: false },
                timeout_s: 30.0,
            },
            AppEvent::ConsumerLeft { peer: "10.0.0.5:51234".into(), remaining: 1, close_code: None },
            AppEvent::AnalysisRun(crate::offline::AnalysisRun::default()),
            AppEvent::MapperExport(crate::offline::MapperExportStep::default()),
            AppEvent::StudyExport(crate::offline::StudyExportStep::default()),
        ]
    }

    /// Names are a contract with the frontend's listeners, spelled out, not derived: a rename without `tauri/app/lib/shell/shell.svelte.ts` freezes a panel silently.
    #[test]
    fn the_wire_names_are_the_ones_the_frontend_listens_for() {
        let names: Vec<&str> = all_variants().iter().map(AppEvent::name).collect();
        assert_eq!(
            names,
            [
                "device:log",
                "device:connected",
                "device:disconnected",
                "device:frame_server",
                "device:live_state",
                "device:window",
                "device:warmup",
                "consumer:left",
                "analysis:run",
                "export:gazemapper",
                "export:gazeplotter",
            ]
        );
    }

    /// The boxing is invisible on the wire: the canvas destructures `state` directly, and a `Box` shown as a wrapper object would blank the overlay silently.
    #[test]
    fn boxing_the_live_state_does_not_change_the_payload() {
        let state = DeviceLiveState::default();
        let event = AppEvent::LiveState { device_id: 2, state: Box::new(state.clone()), episode: None };
        assert_eq!(
            serde_json::to_value(event.payload()).unwrap(),
            serde_json::json!({ "device_id": 2, "state": state, "episode": null }),
            "the canvas reads `state` as the struct, not as a wrapper"
        );
    }

    /// A device's payload carries `device_id` at the top level: clients route by it. A session-wide one has none.
    #[test]
    fn every_payload_names_its_device() {
        for ev in all_variants() {
            let payload = serde_json::to_value(ev.payload()).unwrap();
            assert_eq!(
                payload.get("device_id").and_then(serde_json::Value::as_u64),
                ev.device_id().map(u64::from),
                "{} device_id",
                ev.name()
            );
        }
    }

    /// The toast and the CLI line name the program by `peer` and say how many still receive gaze.
    #[test]
    fn consumer_left_payload_carries_peer() {
        let ev = AppEvent::ConsumerLeft { peer: "10.0.0.5:51234".into(), remaining: 0, close_code: Some(1001) };
        assert_eq!(
            serde_json::to_value(ev.payload()).unwrap(),
            serde_json::json!({ "peer": "10.0.0.5:51234", "remaining": 0, "close_code": 1001 })
        );
        assert_eq!(ev.name(), "consumer:left");
    }

    fn old_payload(ev: &AppEvent) -> serde_json::Value {
        match ev {
            AppEvent::DeviceLog { device_id, level, message, topic } => serde_json::json!({
                "device_id": device_id, "level": level, "message": message, "topic": topic,
            }),
            AppEvent::DeviceConnected { device_id } | AppEvent::DeviceDisconnected { device_id } => {
                serde_json::json!({ "device_id": device_id })
            }
            AppEvent::FrameServer { device_id, port } => {
                serde_json::json!({ "device_id": device_id, "port": port })
            }
            AppEvent::LiveState { device_id, state, episode } => serde_json::json!({
                "device_id": device_id, "state": state, "episode": episode,
            }),
            AppEvent::Window { device_id, gaze, pose, max_reproj_err_px, max_pose_age_ms, probe } => serde_json::json!({
                "device_id": device_id,
                "gaze": gaze,
                "pose": pose,
                "max_reproj_err_px": max_reproj_err_px,
                "max_pose_age_ms": max_pose_age_ms,
                "probe": probe,
            }),
            AppEvent::Warmup { device_id, readiness, timeout_s } => serde_json::json!({
                "device_id": device_id,
                "link": readiness.link,
                "gaze": readiness.gaze,
                "video": readiness.video,
                "timeout_s": timeout_s,
            }),
            AppEvent::ConsumerLeft { peer, remaining, close_code } => serde_json::json!({
                "peer": peer, "remaining": remaining, "close_code": close_code,
            }),
            AppEvent::AnalysisRun(run) => serde_json::to_value(run).unwrap(),
            AppEvent::MapperExport(step) => serde_json::to_value(step).unwrap(),
            AppEvent::StudyExport(step) => serde_json::to_value(step).unwrap(),
        }
    }

    #[test]
    fn payloads_parse_equal_to_the_old_json_shape() {
        for ev in all_variants() {
            assert_eq!(serde_json::to_value(ev.payload()).unwrap(), old_payload(&ev), "{}", ev.name());
        }
    }
}
