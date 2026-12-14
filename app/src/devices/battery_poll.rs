//! `BatteryPoll`: the per-activation battery read every [`BATTERY_POLL`], off the packet path, and the one commit it and the discovery tick share (status, channel-2 WARN, journal row).

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use gazedeck_core::device::{Battery, BatteryBand, DeviceBlueprint, DriverError};
use gazedeck_core::telemetry::DeviceTelemetry;
use gazedeck_core::recording::{JournalEvent, Recording};
use parking_lot::Mutex;

use crate::event::{AppEvent, EventSink};
use crate::orchestrator::{log, Orchestrator};
use crate::GazeDeck;

/// How often an active device's battery is read: a UI rate. A phone or G3 loses about 1 % a minute while streaming, so 30 s resolves every band crossing.
pub(crate) const BATTERY_POLL: Duration = Duration::from_secs(30);

/// One activation's poll: reads while `devices.active` holds a `Device` whose `clock` is this activation's (`Arc::ptr_eq`), ends at the first tick where it does not. No stop channel: deactivation removes the `Device`, reactivation replaces its `clock`.
pub(crate) struct BatteryPoll {
    pub device_id: u32,
    pub blueprint: DeviceBlueprint,
    pub clock: Arc<DeviceTelemetry>,
}

impl BatteryPoll {
    fn current(&self, orch: &Orchestrator) -> bool {
        orch.devices.active.get(&self.device_id).is_some_and(|d| Arc::ptr_eq(&d.clock, &self.clock))
    }

    /// Reads at once, then every [`BATTERY_POLL`], until the activation ends. A failed ping commits nothing (the last reading ages); so does a ping in flight when its activation ends (liveness is rechecked under the commit lock).
    pub(crate) async fn run<P, F>(self, orch: Arc<Mutex<Orchestrator>>, events: EventSink, ping: P)
    where
        P: Fn(DeviceBlueprint) -> F,
        F: Future<Output = Result<Option<Battery>, DriverError>>,
    {
        let mut every = tokio::time::interval(BATTERY_POLL);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            every.tick().await;
            if !self.current(&orch.lock()) {
                return;
            }
            let Ok(Some(reading)) = ping(self.blueprint.clone()).await else { continue };
            if !commit_battery(&orch, &events, self.device_id, reading, |o| self.current(o)) {
                return;
            }
        }
    }
}

/// The abort handle of one activation's poll, kept on its `Device`: dropping the `Device` (every removal path) aborts the poll at its next await instead of leaving it stale up to [`BATTERY_POLL`]. A ping that already returned is still refused by the clock check under the commit lock.
#[derive(Default)]
pub(crate) struct PollGuard(Option<tokio::task::AbortHandle>);

impl Drop for PollGuard {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            h.abort();
        }
    }
}

impl GazeDeck {
    /// Starts `poll` on its own task and keeps its abort handle on the `Device` of its activation. When that activation already ended (deactivation or a newer activation landed while `start_driver` was awaited) the task is aborted at once, so a newer handle is never overwritten. The task holds the orchestrator's `Arc`, so it runs whether the client holds `GazeDeck` by value (Tauri) or in an `Arc` (CLI, tests).
    pub(crate) fn spawn_battery_poll<P, F>(&self, poll: BatteryPoll, ping: P) -> tokio::task::JoinHandle<()>
    where
        P: Fn(DeviceBlueprint) -> F + Send + 'static,
        F: Future<Output = Result<Option<Battery>, DriverError>> + Send + 'static,
    {
        let (device_id, clock) = (poll.device_id, poll.clock.clone());
        let task = tokio::spawn(poll.run(self.orchestrator.clone(), self.sink(), ping));
        let guard = PollGuard(Some(task.abort_handle()));
        let mut orch = self.orchestrator.lock();
        match orch.devices.active.get_mut(&device_id) {
            Some(d) if Arc::ptr_eq(&d.clock, &clock) => d.battery_poll = guard,
            _ => drop(guard),
        }
        task
    }

    /// A reading from the discovery tick's ping of an inactive device. Never journalled: an inactive device is in no recording.
    pub(crate) fn note_battery(&self, device_id: u32, reading: Battery) {
        commit_battery(&self.orchestrator, &self.events, device_id, reading, |o| {
            !o.devices.active.contains_key(&device_id)
        });
    }
}

/// Commits one reading of `device_id` when `still_current` holds under the lock: stores it, warns on channel 2 per the latch, journals it when the device is active and the published recording registers it. WARN and journal run after the lock is dropped (the sink must not block, no disk I/O under the lock). Returns `still_current`.
fn commit_battery(
    orch: &Mutex<Orchestrator>,
    events: &EventSink,
    device_id: u32,
    reading: Battery,
    still_current: impl FnOnce(&Orchestrator) -> bool,
) -> bool {
    let (warn, recording, label, device_type) = {
        let mut o = orch.lock();
        if !still_current(&o) {
            return false;
        }
        let Some(bp) = o.devices.discovered.get(&device_id).or_else(|| o.devices.active.get(&device_id).map(|d| &d.blueprint)) else {
            return false;
        };
        let (label, device_type) = (bp.label.clone(), bp.device_type);
        let recording = o
            .devices
            .active
            .contains_key(&device_id)
            .then(|| o.session.evidence.clone())
            .flatten()
            .filter(|r| r.has_device(device_id));
        #[cfg(test)]
        let recording = recording.map(|r| (r, o.session.battery_journal_fails));
        #[cfg(not(test))]
        let recording = recording.map(|r| (r, false));
        (o.devices.note_battery(device_id, reading), recording, label, device_type)
    };
    if let Some(band) = warn {
        let model = gazedeck_core::trackers::spec_for(device_type).label_prefix;
        let message = battery_warning(&label, model, reading.level_pct, band);
        log("WARN", &message);
        events(AppEvent::general(device_id, "WARN", message));
    }
    if let Some((recording, fail)) = recording {
        journal_battery(&recording, device_id, reading, 0, fail);
    }
    true
}

/// Journals one `BatteryReading` row: the one builder for start rows (`age_s` of the last reading) and poll rows (`age_s` 0). A write refused because the recording already stopped is silent (the footer is written, the row belongs to no recording); any other failure is one channel-3 WARN and the poll goes on. `fail` is the test seam.
pub(crate) fn journal_battery(recording: &Recording, device_id: u32, reading: Battery, age_s: u64, fail: bool) {
    let row = JournalEvent::BatteryReading { device_id, level_pct: reading.level_pct, charging: reading.charging, age_s };
    let written = if fail { Err(std::io::Error::other("test seam: journal write refused")) } else { recording.emit_journal(row) };
    if let Err(e) = written {
        if !fail && recording.journal_finished() {
            return;
        }
        log("WARN", format!("Journal write failed: {e}; a battery reading of device {device_id} is not in journal.jsonl.zst"));
    }
}

pub(crate) fn battery_warning(label: &str, model: &str, level_pct: u8, band: BatteryBand) -> String {
    let urgency = match band {
        BatteryBand::Critical => "critical, it may run out within minutes",
        BatteryBand::Low | BatteryBand::Ok => "low",
    };
    format!(
        "{label} ({model}): battery {level_pct} %, {urgency}. Charge or swap the battery before the \
         next participant: a recording stops when it runs out."
    )
}
