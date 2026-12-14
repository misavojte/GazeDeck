//! `LiveSinks`: every fan-out the live flow writes into.

use super::*;

/// Wire only what is needed (production: broadcast + evidence; tests: metrics). Session-scoped sinks are empty slots, `metrics_tx` is `None`.
pub struct LiveSinks {
    /// Projected samples to the `Broadcaster`'s `data_tx`. Swappable slot read per gaze batch (see [`Current`]), not a spawn-time snapshot.
    pub broadcast: Current<mpsc::Sender<Outbound>>,
    /// Tier-1 latency side-channel. Always `None` in production.
    pub metrics_tx: Option<mpsc::Sender<MetricsEvent>>,
    /// Swappable evidence-session slot, read per event (see [`Current`]).
    pub evidence: Current<Arc<Recording>>,
    /// Shared UI state; `parking_lot::Mutex` keeps the hot path panic-free.
    pub live_state: Arc<Mutex<DeviceLiveState>>,
    /// Per-second device-time bins for the strip charts, read at 1 Hz.
    pub bins: Arc<Mutex<SecondBins>>,
    /// Newest two-way probe batch, read once per gaze burst for the live `A`; a never-written cell leaves `A` blank.
    pub probe_offset: Arc<crate::telemetry::ProbeOffsetCell>,
}
