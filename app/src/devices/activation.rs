//! Activation: `activate_device`, `rollback_activation`, `deactivate_device`, `ActivationOutcome`: connecting a discovered device and bringing its streams up.

use std::sync::Arc;
use tokio::sync::oneshot;
use gazedeck_core::camera::CalibrationSource;
use gazedeck_core::logging::DeviceLogFn;
use crate::devices::CalibrationCache;
use crate::devices::reread::{reread_replaces, same_unit};
use crate::devices::task::DeviceTask;
use crate::event::AppEvent;
use crate::devices::{Device, DeviceDone};
use crate::devices::device_done::SHUTDOWN_TEARDOWN_WAIT;
use crate::broadcast::publish_hello;
use crate::orchestrator::{DeviceLiveState, log};
use crate::{GazeDeck, Orchestrator};

/// What [`DeviceRegistry::claim_activation`](crate::devices::registry::DeviceRegistry::claim_activation) decided. An enum, not a `bool`: `Claimed` must spawn the task (its cluster has no pipeline until then) and must first await a non-`None` `previous`.
#[must_use]
pub enum ActivationOutcome {
    /// This call owns the activation and its cluster is in `active`. Await `previous`, if any, then spawn: two live pipelines for one device write rows under one `device_id`.
    Claimed { previous: Option<DeviceDone> },
    /// A pipeline already exists for this id: do not spawn; the passed cluster was dropped.
    AlreadyActive,
}
use super::device_done::TEARDOWN_WAIT;

/// Claims `device_id` for `cluster` and, when claimed, re-sends the hello listing it: under the caller's lock, before the spawn, so the hello precedes the device's first frame.
pub(crate) fn claim_and_publish(orch: &mut Orchestrator, device_id: u32, cluster: Device) -> ActivationOutcome {
    let outcome = orch.devices.claim_activation(device_id, cluster);
    if matches!(outcome, ActivationOutcome::Claimed { .. }) {
        publish_hello(orch);
    }
    outcome
}

impl GazeDeck {
    /// Connects `device_id` and spawns its pipeline. Idempotent.
    ///
    /// # Errors
    ///
    /// When a session is recording, no profile is selected, the device's calibration cannot be inverted, or the tracker cannot be reached. Every failure leaves the device inactive.
    pub async fn activate_device(&self, device_id: u32) -> Result<(), String> {
        // The `device:log` forwarder, created once so one handle lands on both the cluster (read by a later `start_recording`) and the device task (passed to the driver).
        let device_log = self.device_log();
        self.reread_calibration(device_id, &device_log, self.calibrations()).await;
        let (
            blueprint,
            broadcast_slot,
            setup,
            evidence_slot,
            live_state,
            stop_rx,
            done_tx,
            clock,
            scene_lag_us,
            previous,
        ) = {
            let mut orch = self.orchestrator();
            // Session lock: the manifest's device registrations are an immutable session snapshot.
            if orch.session.evidence.is_some() {
                return Err("Cannot activate a device while recording. \
                            Stop the recording first."
                    .into());
            }
            // Fast path only: `claim_activation` is the authority. Keeps an already-active device from being refused by an unrelated failure in the reads that follow.
            if orch.devices.active.contains_key(&device_id) {
                return Ok(());
            }
            let bp = orch
                .devices
                .discovered
                .get(&device_id)
                .cloned()
                .ok_or("Device not found")?;
            // Shared slot, not a snapshot: a device can be activated before a broadcaster is bound or across a rebind, so a cloned sender would be `None` or stale.
            let bcast_slot = orch.broadcast.slot.clone();
            let profile = orch
                .active_profile
                .as_ref()
                .ok_or("No study profile is selected. Create one to begin.")?;
            let setup = profile.registration_setup();
            // Shared slot, not a snapshot: the pipeline picks up a recording started after this activation (see EvidenceSlot).
            let ev_slot = orch.session.evidence_slot.clone();
            // Build the cluster and take the slot in this critical section, inserting before the spawn: a deactivate landing between spawn and commit would find nothing and be overwritten. `active` is the claim.
            let live_state = Arc::new(parking_lot::Mutex::new(DeviceLiveState::default()));
            let (stop_tx, stop_rx) = oneshot::channel::<()>();
            let (done_tx, done_rx) = DeviceDone::pair();
            // Created here, not returned by the driver: the recording that reads it is built later (see `DeviceDriver::start`).
            let clock = Arc::new(gazedeck_core::telemetry::DeviceTelemetry::default());
            let scene_lag_us = Arc::new(std::sync::atomic::AtomicI64::new(0));

            let cluster = Device {
                blueprint: bp.clone(),
                live_state: live_state.clone(),
                stop_tx,
                done_rx,
                clock: clock.clone(),
                log: device_log.clone(),
                scene_lag_us: scene_lag_us.clone(),
                scene_lag_episode: None,
                battery_poll: Default::default(),
            };
            match claim_and_publish(&mut orch, device_id, cluster) {
                ActivationOutcome::Claimed { previous } => (
                    bp, bcast_slot, setup, ev_slot, live_state, stop_rx, done_tx, clock,
                    scene_lag_us, previous,
                ),
                ActivationOutcome::AlreadyActive => {
                    // Unreachable while the lock is held across both checks, kept because that is an argument, not a guarantee: an edit splitting this critical section (an `.await` in the reads above) must fail closed here, and a CLI and a window can now call this concurrently.
                    drop(orch);
                    log("INFO", format!("Device {device_id} is already active; ignoring"));
                    return Ok(());
                }
            }
        };

        // Outside the lock, before the spawn: the previous incarnation of this id may still be unwinding. Waiting here puts the cost on whoever wants a fresh device, not on the stop button; the id is already claimed.
        if let Some(mut previous) = previous {
            // Bounded: a task wedged in a socket read must degrade loudly, not hang the call.
            if tokio::time::timeout(TEARDOWN_WAIT, previous.wait()).await.is_err() {
                log(
                    "WARN",
                    format!(
                        "Device {device_id}: the previous session did not finish shutting down \
                         within {}s. Starting the new one anyway; if this device records \
                         duplicate rows, that is why.",
                        TEARDOWN_WAIT.as_secs()
                    ),
                );
            }
        }

        // Connect before spawning, outside the lock, so an unreachable device fails this call and leaves `active`: a spawned-task failure would leave it active and let a session record against a tracker with no streams.

        // An unusable camera matrix is fatal for this device: refuse rather than project through a garbage K^-1.
        let projection = match gazedeck_core::projection::ProjectionStage::for_live(&blueprint, &setup, scene_lag_us) {
            Ok(engine) => Arc::new(parking_lot::RwLock::new(engine)),
            Err(e) => {
                return Err(self.rollback_activation(
                    device_id,
                    format!("{}: calibration rejected: {e}", blueprint.label),
                ));
            }
        };

        // Vendor-specific connect via core::device::start_driver. The driver already told the operator why through `device_log`; the returned string is the consequence.
        let streams = match gazedeck_core::trackers::start_driver(
            &blueprint,
            setup.clone(),
            device_log.clone(),
            clock.clone(),
        )
        .await
        {
            Ok(s) => s,
            Err(e) => {
                return Err(self.rollback_activation(
                    device_id,
                    format!("{} could not be reached: {e}", blueprint.label),
                ));
            }
        };

        // Battery read now and every 30 s, off the packet path; its abort handle goes on this activation's `Device`.
        let _poll = self.spawn_battery_poll(
            super::battery_poll::BatteryPoll { device_id, blueprint: blueprint.clone(), clock: clock.clone() },
            |bp| async move { gazedeck_core::trackers::ping_device(&bp).await },
        );
        let task = DeviceTask {
            blueprint,
            live_state,
            broadcast: broadcast_slot,
            stop_rx,
            surfaces: setup.surfaces,
            evidence: evidence_slot,
            streams,
            projection,
            clock,
            episode_progress: self.orchestrator().session.episode_progress.clone(),
        };
        tokio::spawn(task.run(self.sink(), done_tx));

        log("INFO", format!("Device {device_id} activated"));
        Ok(())
    }

    /// Reads a listed unit's calibration again when it is not its own read (`spec_default` or `cache`), taking the fresh one when better founded ([`reread_replaces`]). A G3 whose card held no recording, or another head unit's, when found may hold one now (the remedy its driver gives; the GUI pre-flight promises this re-read at Start, so no activation before Start may skip it). A unit listed on a kept copy may carry another head unit now; its fresh probe names the attached one. A unit listed on its own read is not probed again.
    ///
    /// At most one probe, bounded by the driver's calibration budget (5 s) plus identity reads (3 s, concurrent). Never fails the activation. Cancel-safe: the listed blueprint is written only after the probe, under the lock.
    pub(crate) async fn reread_calibration(
        &self,
        device_id: u32,
        device_log: &DeviceLogFn,
        cache: &CalibrationCache,
    ) {
        let listed = {
            let orch = self.orchestrator();
            if orch.session.evidence.is_some() || orch.devices.active.contains_key(&device_id) {
                return;
            }
            orch.devices
                .discovered
                .get(&device_id)
                .filter(|bp| bp.calibration.source != CalibrationSource::Device)
                .cloned()
        };
        let Some(listed) = listed else { return };
        let dev = gazedeck_core::device::discovery::DiscoveredDevice {
            vendor: listed.device_type,
            name: listed.name.clone(),
            ip_address: listed.address.clone(),
            port: listed.port,
            phone_name: None,
            phone_id: Some(listed.device_id_hardware.clone()),
        };
        let Ok(fresh) =
            gazedeck_core::trackers::probe_device(&dev, device_id, device_log.clone()).await
        else {
            return;
        };
        let fresh = cache.settled(fresh).await;
        if !reread_replaces(&listed, &fresh) {
            return;
        }
        let mut orch = self.orchestrator();
        // The lock was dropped across the probe: another Start may have claimed this unit, whose pipeline runs on the listed calibration.
        if orch.session.evidence.is_some() || orch.devices.active.contains_key(&device_id) {
            return;
        }
        if let Some(bp) = orch.devices.discovered.get_mut(&device_id) {
            // Still the unit that was probed: a scan may have replaced the entry.
            if same_unit(bp, &fresh) {
                bp.calibration = fresh.calibration;
                bp.calibration_miss = fresh.calibration_miss;
                bp.camera_unit_id = fresh.camera_unit_id;
                bp.attached_unit_id = fresh.attached_unit_id;
            }
        }
    }

    /// Undoes a claimed activation that could not be completed: `begin_deactivation` removes the cluster and parks its `done_rx`, which resolves at once. Returns `why` so an error path is `return Err(self.rollback_activation(..))`.
    pub(crate) fn rollback_activation(&self, device_id: u32, why: String) -> String {
        // One guard across both: the lock is not reentrant, and the hello must follow this removal, not a later one.
        let mut orch = self.orchestrator();
        if orch.devices.begin_deactivation(device_id) {
            publish_hello(&orch);
        }
        drop(orch);
        self.emit(AppEvent::DeviceDisconnected { device_id });
        log("WARN", format!("Device {device_id} not activated: {why}"));
        why
    }

    /// Waits (at most `SHUTDOWN_TEARDOWN_WAIT` for all together) until every device told to stop has finished (task gone, driver sessions dropped), then forgets the done handles.
    /// Waits on clones: an activation of the same id during the wait still finds its predecessor. On expiry names the ids left (channel 3: no client listens on the exit path); their handles stay parked.
    pub(crate) async fn await_device_teardown(&self) {
        let handles = self.orchestrator().devices.stopping_handles();
        let deadline = tokio::time::Instant::now() + SHUTDOWN_TEARDOWN_WAIT;
        let mut left = Vec::new();
        for (id, mut done) in handles {
            if tokio::time::timeout_at(deadline, done.wait()).await.is_err() {
                left.push(id);
            }
        }
        self.orchestrator().devices.prune_stopping();
        if !left.is_empty() {
            left.sort_unstable();
            log(
                "WARN",
                format!(
                    "Devices {left:?} did not finish shutting down within {} ms; exiting anyway. Their RTSP sessions may not have been told to end (TEARDOWN).",
                    SHUTDOWN_TEARDOWN_WAIT.as_millis()
                ),
            );
        }
    }

    /// Tells `device_id`'s pipeline to stop; returns once the signal is delivered (teardown continues, the next activation waits for it). Idempotent.
    pub fn deactivate_device(&self, device_id: u32) {
        let mut orch = self.orchestrator();
        let was_active = orch.devices.begin_deactivation(device_id);
        if was_active {
            publish_hello(&orch);
        }
        drop(orch);
        if was_active {
            log("INFO", format!("Device {device_id} deactivating"));
        } else {
            // Idempotent for a button, but say which happened: "deactivated" for nothing is how a lost stop looks from outside.
            log("INFO", format!("Device {device_id} was not active; nothing to deactivate"));
        }
    }
}
