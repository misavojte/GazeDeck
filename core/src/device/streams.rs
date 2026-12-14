//! `DeviceStreams`: the receiving ends of one device's gaze, scene and raw-NAL fan-outs.

use super::*;

/// The data streams plus a preview stream produced by a device driver. No IMU.
pub struct DeviceStreams {
    /// Bounded, oldest-evicting (`device::gaze_queue`), drained whole per wake; a full `mpsc` would refuse the freshest sample of a burst.
    pub gaze_rx: GazeReceiver,
    pub video_rx: mpsc::Receiver<Vec<SceneRegistration>>,
    /// Latest-wins single-slot watch of the newest decoded frame: the UI must never see stale frames.
    pub preview_rx: watch::Receiver<Option<Arc<GrayFrame>>>,
    pub raw_video_rx: Option<mpsc::Receiver<RawNal>>,
    pub device_stop: oneshot::Sender<()>,
    /// Resolves once every session this activation opened has been dropped (TEARDOWN written), not merely once the stop was sent. [`DriverFinished`].
    pub finished: DriverFinished,
}

impl DeviceStreams {
    #[must_use]
    pub fn new(
        gaze_rx: GazeReceiver,
        video_rx: mpsc::Receiver<Vec<SceneRegistration>>,
        preview_rx: watch::Receiver<Option<Arc<GrayFrame>>>,
        raw_video_rx: Option<mpsc::Receiver<RawNal>>,
        device_stop: oneshot::Sender<()>,
        finished: DriverFinished,
    ) -> Self {
        Self { gaze_rx, video_rx, preview_rx, raw_video_rx, device_stop, finished }
    }

    pub fn stop(&mut self) {
        let _ = std::mem::replace(&mut self.device_stop, oneshot::channel().0).send(());
    }

    /// Take the `finished` handle out, leaving a resolved placeholder: for a consumer that must keep waiting on the driver even if a panic unwinds `self`.
    #[must_use]
    pub fn take_finished(&mut self) -> DriverFinished {
        std::mem::replace(&mut self.finished, DriverFinished::pair().1)
    }

    /// Destructure into components for separate tasks.
    #[allow(clippy::type_complexity)]
    #[must_use]
    pub fn into_parts(
        self,
    ) -> (
        GazeReceiver,
        mpsc::Receiver<Vec<SceneRegistration>>,
        watch::Receiver<Option<Arc<GrayFrame>>>,
        Option<mpsc::Receiver<RawNal>>,
        oneshot::Sender<()>,
        DriverFinished,
    ) {
        (
            self.gaze_rx,
            self.video_rx,
            self.preview_rx,
            self.raw_video_rx,
            self.device_stop,
            self.finished,
        )
    }
}
