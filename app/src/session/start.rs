//! `start_session`: activate the devices, wait until every one is
//! [`Readiness::ready`], open the recording. Cancelled by `end_session`.

use std::panic::AssertUnwindSafe;
use std::time::Duration;

use futures_util::FutureExt as _;
use gazedeck_core::device::stream_loop::panic_detail;
use gazedeck_core::telemetry::DeviceLink;

use crate::event::AppEvent;
use crate::session::{keep_awake_refused, Awake, Readiness};
use crate::GazeDeck;

/// How long a start waits for every device to become ready; one value for every client (the longer of the old GUI 15 s and CLI 30 s). Cancel ends a wait at any time.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// The error a cancelled start returns.
pub const START_CANCELLED: &str = "session start cancelled";

/// The error a start returns while a recording is open; both checks (before and at publish) say the same.
pub(crate) const ALREADY_ACTIVE: &str = "A recording is already active";

/// How often the wait reads the live states: 100 ms keeps the wait under a frame of the last device becoming ready, at one lock per device per tick.
const POLL: Duration = Duration::from_millis(100);

impl GazeDeck {
    /// The pre-flight checks of a start on `device_ids` under `label`, as [`Self::start_session`] decides them, with what only a client gathers (this profile's recorded labels and other-format recordings, free disk reading) for its warnings. One lock.
    pub fn start_readiness(
        &self,
        device_ids: &[u32],
        label: &str,
        recorded: crate::offline::RecordedForStart,
        free_disk: Option<crate::start_check::FreeDisk>,
    ) -> crate::start_check::StartReadiness {
        crate::start_check::check_start(&self.orchestrator().start_facts(device_ids, label, recorded.labels, recorded.other_format, free_disk))
    }

    /// Starts a session on `device_ids`: activates each, waits up to `timeout` until every one is ready, opens the recording under `label`. Sends [`AppEvent::Warmup`] per device on each readiness change.
    ///
    /// One start at a time. [`GazeDeck::end_session`] cancels a start in flight at any step. Any failure ends the session (every device stopped, no recording), so a client never rolls back, and a later start is refused until this one has returned. A start that does not publish (cancelled, failed, beaten) leaves no folder.
    /// A panic anywhere in the start is caught onto the same failure path, naming the recording's folder when one was already published (closed with its footer and kept). `starting` is released by a guard, also when the caller drops this future; a dropped start does not stop its devices (no await in Drop): the next start or `end_session` takes them back.
    ///
    /// # Errors
    ///
    /// When another start is in flight, a recording is open, a pre-flight check blocks ([`crate::start_check::check_start`]: `Cannot start: ` and each block's sentence), a device cannot be activated or is not ready by `timeout` (named, with what it waits for and its last stream error), the recording cannot be opened, the start was cancelled ([`START_CANCELLED`]), or it panicked.
    pub async fn start_session(
        &self,
        device_ids: &[u32],
        label: Option<String>,
        timeout: Duration,
    ) -> Result<(), String> {
        let busy = |orch: &crate::Orchestrator| -> Result<(), String> {
            if orch.session.starting.is_some() {
                return Err("A session is already starting.".into());
            }
            if orch.session.evidence.is_some() {
                return Err("A recording is already running.".into());
            }
            Ok(())
        };
        busy(&self.orchestrator())?;
        // A bind that failed earlier is retried here, so the check reads the port as it is now; a still-taken port's error lands in the broadcaster status and blocks below.
        let _ = self.ensure_broadcaster().await;
        let (generation, mut cancelled) = {
            let mut orch = self.orchestrator();
            busy(&orch)?;
            // Decided under this lock (no second one: not reentrant). Blocks never read recorded labels or disk.
            let facts = orch.start_facts(device_ids, label.as_deref().unwrap_or(""), Vec::new(), Vec::new(), None);
            if let Some(refusal) = crate::start_check::check_start(&facts).refusal() {
                return Err(refusal);
            }
            let generation = *orch.session.start_generation.borrow();
            orch.session.starting = Some(generation);
            (generation, orch.session.start_generation.subscribe())
        };

        let starting = StartingFlag { gazedeck: self, generation };

        let started = async {
            self.hold_awake(generation, device_ids).await;
            for &id in device_ids {
                self.activate_device(id).await?;
            }
            #[cfg(test)]
            if self.orchestrator().session.panic_at == Some(StartPanic::AfterActivation) {
                panic!("test seam: panic after activation");
            }
            self.await_ready(device_ids, timeout).await
        };
        // Activation and the wait are dropped on a cancel (nothing they hold outlives the device, which is stopped below). Opening the recording is not raced: it commits only while `generation` is current.
        let body = async {
            let outcome = tokio::select! {
                biased;
                _ = cancelled.wait_for(|g| *g != generation) => Err(START_CANCELLED.to_string()),
                r = started => r,
            };
            match outcome {
                Ok(()) if self.orchestrator().records() => self.open_recording(label, Some(generation)).await,
                Ok(()) => self.open_broadcast_only(generation).await,
                Err(e) => Err(e),
            }
        };
        // Unwind safety: the `parking_lot` mutex does not poison, and `end_session` resets what the panic left behind.
        let outcome = match AssertUnwindSafe(body).catch_unwind().await {
            Ok(outcome) => {
                if outcome.is_err() {
                    // Also after a cancel: the canceller's `end_session` may have listed the devices before the dropped activation claimed one.
                    let _ = self.end_session().await;
                }
                outcome
            }
            Err(payload) => Err(self.end_after_panic(&panic_detail(&payload)).await),
        };
        drop(starting);
        outcome
    }

    /// The end of a start whose profile does not record: devices stream and the broadcaster sends gaze, nothing is written. The broadcaster is reconciled as `open_recording` does, so a taken port fails the start the same way. `end_session` ends it and returns `None`.
    ///
    /// # Errors
    ///
    /// When the broadcaster cannot bind, or the start was cancelled during the bind.
    async fn open_broadcast_only(&self, generation: u64) -> Result<(), String> {
        self.ensure_broadcaster().await?;
        if *self.orchestrator().session.start_generation.borrow() != generation {
            return Err(START_CANCELLED.into());
        }
        crate::orchestrator::log("INFO", "Session started without a recording: the profile does not record");
        Ok(())
    }

    /// The failure path of a start that panicked: ends the session, then says what happened, naming the recording's folder when the panic came after the publish. Runs outside the catch, so it must not panic: no `eprintln!`, `unwrap` or `expect`.
    async fn end_after_panic(&self, detail: &str) -> String {
        let ended = self.end_session().await;
        let message = match ended {
            Ok(Some(closed)) => format!(
                "The session start failed: {detail}. The recording it had opened is closed and kept: {}",
                closed.dir.display()
            ),
            Ok(None) => format!("The session start failed: {detail}."),
            Err(e) => format!("The session start failed: {detail}. Closing its recording failed too: {e}"),
        };
        crate::orchestrator::log("ERROR", message.clone());
        message
    }

    /// Takes the session's keep-awake request and stores it while `generation` is current. On a cancel the blocking acquisition still finishes and its request drops with the abandoned task. A refusal does not stop the start; the operator is told (a sleep would cut the recording).
    pub(super) async fn hold_awake(&self, generation: u64, device_ids: &[u32]) {
        let Awake { scope, backend } = self.awake.clone();
        let refusal = match tokio::task::spawn_blocking(move || backend(scope)).await {
            Ok(Ok(request)) => {
                // Under the lock only the swap; the leftover request drops after it.
                let left_over = {
                    let mut orch = self.orchestrator();
                    if *orch.session.start_generation.borrow() == generation {
                        orch.session.keep_awake.replace(request)
                    } else {
                        Some(request)
                    }
                };
                drop(left_over);
                return;
            }
            Ok(Err(e)) => e,
            Err(e) => format!("the request panicked: {e}"),
        };
        if let Some(&id) = device_ids.first() {
            self.general_log(id, "WARN", &keep_awake_refused(&refusal));
        }
    }

    /// Waits until every device in `device_ids` is ready, sending [`AppEvent::Warmup`] on each change.
    async fn await_ready(&self, device_ids: &[u32], timeout: Duration) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut last: Vec<Option<Readiness>> = vec![None; device_ids.len()];
        loop {
            let now: Vec<Option<(String, Readiness, Option<String>)>> = {
                let orch = self.orchestrator();
                device_ids
                    .iter()
                    .map(|id| {
                        let d = orch.devices.active.get(id)?;
                        let live = d.live_state.lock();
                        Some((d.blueprint.label.clone(), Readiness::of(&live), link_error(&live.link)))
                    })
                    .collect()
            };
            let mut pending = Vec::new();
            for ((id, seen), state) in device_ids.iter().zip(last.iter_mut()).zip(&now) {
                let Some((label, readiness, error)) = state else {
                    return Err(format!("Device {id} stopped before it was ready."));
                };
                if *seen != Some(*readiness) {
                    *seen = Some(*readiness);
                    self.emit(AppEvent::Warmup {
                        device_id: *id,
                        readiness: *readiness,
                        timeout_s: timeout.as_secs_f64(),
                    });
                }
                if let Some(what) = readiness.waiting_for() {
                    pending.push(match error {
                        Some(e) => format!("{label} ({what}; {e})"),
                        None => format!("{label} ({what})"),
                    });
                }
            }
            if pending.is_empty() {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "Timed out after {} s waiting for: {}",
                    timeout.as_secs(),
                    pending.join(", ")
                ));
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// Cancels a [`GazeDeck::start_session`] in flight: the start ends the session itself, removes any folder, returns [`START_CANCELLED`]. A start whose recording is already open returns Ok and keeps it. Called by `end_session` first, so a stop always wins; the CLI calls it alone on a signal. No-op without a start in flight.
    pub fn cancel_start(&self) {
        self.orchestrator().session.start_generation.send_modify(|g| *g += 1);
    }
}

/// Holds `Session::starting` for one start: released on return, unwind, or caller drop. Clears it only while it still names this start's generation.
struct StartingFlag<'a> {
    gazedeck: &'a GazeDeck,
    generation: u64,
}

impl Drop for StartingFlag<'_> {
    fn drop(&mut self) {
        let mut orch = self.gazedeck.orchestrator();
        if orch.session.starting == Some(self.generation) {
            orch.session.starting = None;
        }
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StartPanic {
    AfterActivation,
    Unpublished,
    AfterPublish,
}

/// Why a device's link is not streaming, for the timeout error: a warm-up toast is gone in 4 s and the timeout comes 30 s later, so the reason outlives it. `None` on the first connect and while streaming.
fn link_error(link: &DeviceLink) -> Option<String> {
    matches!(link, DeviceLink::Reconnecting { error: Some(_), .. } | DeviceLink::Failed { .. })
        .then(|| link.to_string())
}
