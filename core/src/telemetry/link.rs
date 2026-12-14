//! `DeviceLink` / `StreamLink`: a device's and each stream's state as the client sees it.

use serde::Serialize;

/// One supervised stream's connection state, written at connection events only. The supervisor owns every transition except `Up`, which the stream loop marks at the first packet it can hand on.
///
/// `Up` means delivering, not playing: nothing can be timestamped before the first Sender Report (3.4-4.9 s after PLAY on the Neon); `Up` at PLAY read `streaming`, then `no data for 2 s`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StreamLink {
    /// A connect attempt is in flight (RTSP negotiating, or playing and waiting for the first clock report). `attempt` 1 is the first try; higher means reconnecting, `last_error` says why.
    Connecting { attempt: u32, last_error: Option<String> },
    /// At least one timestamped packet reached the engine on this attempt.
    Up,
    /// Transient error; the supervisor is backing off.
    Down { attempt: u32, error: String },
    /// Fatal: the supervisor gave up on this stream.
    Failed { error: String },
}

/// Roll-up of a device's [`StreamLink`]s and the activation ticker's data-flow evidence. The supervisor sees a socket close but not a dead Wi-Fi link (silence, 15 s timeout); per-second packet counts see it within 1 s but not why. Only [`DeviceTelemetry::device_link`] combines them.
#[derive(Debug, Clone, PartialEq, Serialize, Default, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DeviceLink {
    /// Some stream has not delivered a timestamped packet yet. Start-up, not a fault: no warning.
    #[default]
    Connecting,
    /// Every supervised stream is up and data arrived in the last window.
    Streaming,
    /// Every stream nominally up, but neither gaze nor video for `seconds` consecutive seconds.
    Silent { seconds: u32 },
    /// At least one stream lost its session and the supervisor is retrying. `gaze_flowing`: gaze still recorded (unmapped: no pose) while another stream is lost. True only after [`GAZE_FLOWING_AFTER_WINDOWS`] consecutive windows with gaze and every gaze-carrying stream up; one empty window or one gaze stream not up clears it, so a marginal link cannot flip the operator's headline every second.
    Reconnecting { stream: String, attempt: u32, error: Option<String>, gaze_flowing: bool },
    /// A stream failed fatally. `gaze_flowing`: as on `Reconnecting`.
    Failed { stream: String, error: String, gaze_flowing: bool },
}

impl DeviceLink {
    /// `true` only for [`DeviceLink::Streaming`]: the one state in which a recording started now captures data.
    #[must_use]
    pub fn is_streaming(&self) -> bool {
        matches!(self, DeviceLink::Streaming)
    }
}

impl std::fmt::Display for DeviceLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DeviceLink::Connecting => f.write_str("connecting"),
            DeviceLink::Streaming => f.write_str("streaming"),
            DeviceLink::Silent { seconds } => write!(f, "no data for {seconds} s"),
            DeviceLink::Reconnecting { stream, attempt, error: Some(error), .. } => {
                write!(f, "reconnecting {stream}, attempt {attempt}: {error}")
            }
            DeviceLink::Reconnecting { stream, attempt, error: None, .. } => {
                write!(f, "reconnecting {stream}, attempt {attempt}")
            }
            DeviceLink::Failed { stream, error, .. } => write!(f, "{stream} failed: {error}"),
        }
    }
}

/// Consecutive empty 1 s windows before an all-up device reads [`DeviceLink::Silent`]: one is grace for the first partial second, two at 200 Hz gaze is not jitter.
pub const SILENT_AFTER_SECS: u32 = 2;

/// Consecutive windows with gaze (and every gaze stream up) before a lost link reads `gaze_flowing`: Wi-Fi gaps of over 1 s give alternate empty windows, and each flip would re-announce the screen-reader alert.
pub(crate) const GAZE_FLOWING_AFTER_WINDOWS: u32 = 2;
