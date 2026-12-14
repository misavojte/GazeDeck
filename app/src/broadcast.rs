//! Broadcaster lifetime: the active profile, not the recording.
//! Bound to the recording, a consumer (the stimulus program) could not be pre-flight-checked, a taken port would fail late instead of as a red tile on the ready screen, and every Stop would disconnect every consumer. The port is a profile property (`bcast_host`/`bcast_port`) and the profile is frozen during a session, so it is bound when a profile becomes active, rebound on a host/port change, dropped when the active profile is deleted. [`Broadcaster::start`] reads the recording through a `Current<Arc<Recording>>` per frame, so a broadcaster outliving a recording sees `None`.
//! Consumers receive gaze during warm-up, before a recording is open (the operator sees the dot while fitting the glasses). No "recording" flag in the frame: only fields a consumer cannot derive go on the wire.
//! The hello (`gazedeck-gaze/1`) describes the active profile's surfaces in record order, the open recording and the active devices; [`publish_hello`] re-sends it under the lock after each change of these, so a consumer's log joins the recording without retyping the participant. A switch that keeps host and port keeps the socket and its consumers and hands the broadcaster the new hello, which the fan-out task puts ahead of the next frame if its text changed: a rebind would disconnect every consumer and race the old listener for the port.

use gazedeck_core::current::{current, Current};
use gazedeck_core::egress::broadcaster::{Broadcaster, Hello, HelloDevice, HelloSession, HelloSurface, Outbound};

use crate::orchestrator::log;
use crate::{GazeDeck, Orchestrator};

/// The broadcaster as the orchestrator holds it: handle, the sender slot every gaze task reads per sample, and the last bind failure.
pub struct Broadcast {
    pub handle: Option<Broadcaster>,
    /// Shared slot the gaze tasks read per sample, in lock-step with `handle` (single writer: [`GazeDeck::ensure_broadcaster`] / [`GazeDeck::stop_broadcaster`]): devices activate before a profile switch may rebind, so a sender captured at activation is the wrong one.
    pub slot: Current<tokio::sync::mpsc::Sender<Outbound>>,
    /// The last failed bind's message, for the pre-flight tile; cleared on the next successful bind.
    pub bind_error: Option<String>,
}

impl Broadcast {
    pub(crate) fn new() -> Self {
        Self { handle: None, slot: current(None), bind_error: None }
    }
}

/// What the hello tells a consumer, `None` without an active profile: every surface in record order, by name, with the extent that turns `x_norm`/`y_norm` into millimetres, the index of the validation surface, the open recording and the active devices.
/// Devices from the active clusters' blueprints, not `discovered`: the copy the frame header `device_id` and the manifest come from, which a re-announce cannot touch.
pub(crate) fn hello_for(orch: &Orchestrator) -> Option<Hello> {
    let profile = orch.active_profile.as_ref()?;
    let session = orch.session.evidence.as_ref().map(|r| HelloSession {
        session_id: r.session_id.clone(),
        label: r.label.clone(),
        folder: r.session_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
    });
    let mut devices: Vec<HelloDevice> = orch
        .devices
        .active
        .values()
        .map(|d| HelloDevice {
            device_id: d.blueprint.device_id_numeric,
            label: d.blueprint.label.clone(),
            hardware_id: d.blueprint.device_id_hardware.clone(),
            tracker: d.blueprint.device_type.wire_name().to_owned(),
        })
        .collect();
    devices.sort_unstable_by_key(|d| d.device_id);
    Some(Hello {
        surfaces: profile
            .surfaces
            .as_slice()
            .iter()
            .map(|s| HelloSurface { name: s.name.clone(), width_mm: s.width_mm, height_mm: s.height_mm })
            .collect(),
        // No validation surface to name when validation is off.
        validation_surface: profile
            .surfaces
            .validation_surface()
            .filter(|_| profile.validation_enabled)
            .map(|(i, _)| i),
        session,
        devices,
    })
}

/// Hands the bound broadcaster the hello of `orch` as it is now; the caller holds the lock across the change and this call, so hellos go out in the order of the changes. Sends nothing when the text is unchanged.
pub(crate) fn publish_hello(orch: &Orchestrator) {
    if let (Some(h), Some(hello)) = (orch.broadcast.handle.as_ref(), hello_for(orch)) {
        h.set_hello(&hello);
    }
}

/// Test builds bind the fixtures' port ephemerally: parallel tests never contend for it, and a
/// fixture still passes the 1024 floor create and import enforce.
#[cfg(test)]
fn bind_port(port: u16) -> u16 {
    if port == crate::offline::test_recording::TEST_BCAST_PORT { 0 } else { port }
}

#[cfg(not(test))]
fn bind_port(port: u16) -> u16 {
    port
}

impl GazeDeck {
    /// Brings the broadcaster in line with the active profile. Idempotent: a handle already bound to that host/port keeps its socket and is handed the profile's hello, which reaches consumers only if it changed. Three-phase like `start_recording` (binding is I/O).
    ///
    /// # Errors
    ///
    /// When the port cannot be bound. The message is also stored on `BroadcasterStatus.error` for the pre-flight tile; the next call (profile switch, Start) retries.
    /// While recording, a move to another address: dropping the consumers would journal each as disconnected, a loss GazeDeck caused (handle, slot and `bind_error` untouched).
    pub async fn ensure_broadcaster(&self) -> Result<(), String> {
        // Phase 1: decide under the lock, no I/O.
        let (old, target, evidence_slot) = {
            let mut orch = self.orchestrator();
            let target = orch
                .active_profile
                .as_ref()
                .map(|p| (p.bcast_host.clone(), bind_port(p.bcast_port)))
                .zip(hello_for(&orch))
                .map(|((host, port), hello)| (host, port, hello));
            if let (Some(h), Some((host, port, hello))) = (orch.broadcast.handle.as_ref(), target.as_ref())
            {
                // A requested port of 0 binds ephemerally: compare against the request, not the bound port.
                if &h.host == host && (*port == 0 || h.port == *port) {
                    // Same socket, perhaps another profile: consumers stay connected and get the new hello.
                    h.set_hello(hello);
                    return Ok(());
                }
            }
            // Before the slot is cleared: a refused rebind must leave consumers fed.
            if orch.session.evidence.is_some() && orch.broadcast.handle.is_some() {
                return Err("The broadcaster cannot move to another address while recording; stop the recording first.".into());
            }
            *orch.broadcast.slot.write() = None;
            let old = orch.broadcast.handle.take();
            let evidence_slot = orch.session.evidence_slot.clone();
            (old, target, evidence_slot)
        };

        // Phase 2: the I/O, outside the lock.
        if let Some(mut b) = old {
            b.stop();
        }
        let Some((host, port, hello)) = target else {
            return Ok(());
        };
        let started = Broadcaster::start(&host, port, &hello, evidence_slot, self.consumer_left()).await;

        // Phase 3: commit under the lock, re-checking what phase 1 assumed.
        let mut orch = self.orchestrator();
        match started {
            Ok(b) => {
                // The profile may have changed while binding; whichever handle stays describes the active one.
                let hello = hello_for(&orch);
                if let Some(h) = orch.broadcast.handle.as_ref() {
                    // Another reconcile won the race; ours is surplus.
                    if let Some(hello) = &hello {
                        h.set_hello(hello);
                    }
                    drop(orch);
                    let mut b = b;
                    b.stop();
                    return Ok(());
                }
                if let Some(hello) = &hello {
                    b.set_hello(hello);
                }
                let (h, p) = (b.host.clone(), b.port);
                *orch.broadcast.slot.write() = Some(b.data_tx.clone());
                orch.broadcast.handle = Some(b);
                orch.broadcast.bind_error = None;
                drop(orch);
                log("INFO", format!("Broadcaster listening ws://{h}:{p}"));
                Ok(())
            }
            Err(e) => {
                let msg = e.to_string();
                orch.broadcast.bind_error = Some(msg.clone());
                drop(orch);
                Err(msg)
            }
        }
    }

    /// Drops the broadcaster (active profile gone, or teardown); consumers see a closed socket. Idempotent. Callers keep recording closed: a drop mid-recording journals every consumer as disconnected.
    pub fn stop_broadcaster(&self) {
        let handle = {
            let mut orch = self.orchestrator();
            *orch.broadcast.slot.write() = None;
            orch.broadcast.handle.take()
        };
        if let Some(mut b) = handle {
            b.stop();
            log("INFO", "Broadcaster stopped");
        }
    }
}

#[path = "broadcast_tests.rs"]
#[cfg(test)]
mod tests;
