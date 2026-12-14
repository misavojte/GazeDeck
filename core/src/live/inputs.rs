//! `LiveInputs`: the streams the live flow consumes.

use super::*;

/// What the live flow consumes from a `DeviceDriver`: `DeviceStreams` minus preview (the shell forwards it).
pub struct LiveInputs {
    /// Drained whole per wake; evicts by device time when full (`device::queue`). Batch: `ProjectionTask::run`; depth: `GAZE_CAPACITY`.
    pub gaze_rx: GazeReceiver,
    pub video_rx: mpsc::Receiver<Vec<SceneRegistration>>,
    /// `Some` from real drivers (stops the device streaming); `None` in tests.
    pub device_stop: Option<oneshot::Sender<()>>,
}
