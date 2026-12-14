//! `Readiness`: whether one device may be recorded now; the one rule every client starts a recording under.

use serde::Serialize;

use crate::orchestrator::DeviceLiveState;

/// What one active device has delivered so far. A recording opened before all three hold has a device folder with no video or no gaze at its start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
pub struct Readiness {
    /// Every stream has delivered a timestamped packet (`DeviceLink::Streaming`).
    pub link: bool,
    pub gaze: bool,
    pub video: bool,
}

impl Readiness {
    #[must_use]
    pub fn of(state: &DeviceLiveState) -> Self {
        Self {
            link: state.link.is_streaming(),
            gaze: state.gaze_raw_norm.is_some() || state.gaze_px.is_some() || state.gaze_throughput > 0,
            video: state.frame_width > 0 && state.frame_height > 0,
        }
    }

    #[must_use]
    pub fn ready(self) -> bool {
        self.link && self.gaze && self.video
    }

    /// What the device still waits for, in arrival order, for an error that names it. `None` when ready.
    #[must_use]
    pub fn waiting_for(self) -> Option<&'static str> {
        if !self.link {
            Some("connecting")
        } else if !self.video {
            Some("waiting for a video keyframe")
        } else if !self.gaze {
            Some("waiting for gaze")
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gazedeck_core::telemetry::DeviceLink;

    #[test]
    fn a_streaming_link_alone_is_not_ready() {
        let link_only = DeviceLiveState { link: DeviceLink::Streaming, ..Default::default() };
        let r = Readiness::of(&link_only);
        assert!(r.link && !r.ready());
        assert_eq!(r.waiting_for(), Some("waiting for a video keyframe"));

        let all = DeviceLiveState {
            link: DeviceLink::Streaming,
            frame_width: 1600,
            frame_height: 1200,
            gaze_throughput: 200,
            ..Default::default()
        };
        assert!(Readiness::of(&all).ready());
        assert_eq!(Readiness::of(&all).waiting_for(), None);
    }

    #[test]
    fn nothing_counts_before_the_link() {
        let r = Readiness::of(&DeviceLiveState::default());
        assert_eq!(r, Readiness { link: false, gaze: false, video: false });
        assert_eq!(r.waiting_for(), Some("connecting"));
    }
}
