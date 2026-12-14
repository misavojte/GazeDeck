//! What: the study session in progress: the recording being written, the episodes and segments the operator marks. The broadcaster is not here (its lifetime is the active profile, `broadcast.rs`).
//! In: `start_recording` / `stop_recording` and the operator's marks.
//! Out: `RecordingStatus`; the journal.
//! Records: the recording itself, through `recording::Recording`.

mod closed_recording;
mod episode_progress;
mod episodes;
mod keep_awake;
mod marks;
mod nod_progress;
mod open_recording;
mod readiness;
mod scoring_in_flight;
mod segments;
mod start;
mod unpublished;
mod validation_count;
#[cfg(test)]
mod start_panic_tests;
#[cfg(test)]
mod keep_awake_tests;
#[cfg(test)]
mod free_disk_tests;
#[cfg(test)]
mod scoring_tests;
#[cfg(test)]
mod episode_progress_tests;
#[cfg(test)]
mod closed_recording_tests;
#[cfg(test)]
mod shutdown_tests;
#[cfg(test)]
mod battery_tests;
#[cfg(test)]
pub(crate) mod tests;

pub(crate) use keep_awake::{refused_message as keep_awake_refused, Awake, AwakeScope};
pub use closed_recording::ClosedRecording;
pub use keep_awake::KeepAwake;
pub use episodes::{nod_inferred_warning, ValidationCompleteResult, ValidationProgress, ValidationStartResult};
pub use episode_progress::{EpisodeProgress, EpisodeProgressSlots, EpisodeTracker, NodHint, NODS_PER_DIRECTION};
pub(crate) use episode_progress::live_state_event;
pub use validation_count::ValidationCount;
pub use nod_progress::{NodProgress, NodProgressState, SharedNodProgress, GOOD_IN_A_ROW, MIN_STEP_S};
pub use readiness::Readiness;
pub use scoring_in_flight::ScoringInFlight;
pub use start::CONNECT_TIMEOUT;
pub use start::START_CANCELLED;
#[cfg(test)]
pub(crate) use start::StartPanic;


use gazedeck_core::recording::JournalEvent;

use crate::devices::ActiveValidation;
use crate::orchestrator::log;
use crate::GazeDeck;

impl GazeDeck {

    /// Opens a recording over every active device, for tests. Clients use [`GazeDeck::start_session`].
    #[cfg(test)]
    pub(crate) async fn start_recording(&self, label: Option<String>) -> Result<(), String> {
        self.open_recording(label, None).await
    }

    /// Closes the recording; succeeds when none is open (idempotent). The broadcaster stays up: a consumer keeps its connection across recordings.
    /// Returns the closed recording, `None` when none was open.
    ///
    /// # Errors
    ///
    /// When the teardown task panics or footer.json could not be written (completeness unknown). Writers' own I/O failures are integrity, returned in the `Ok`.
    pub async fn stop_recording(&self) -> Result<Option<ClosedRecording>, String> {
        // Phase 1: detach under the lock, no I/O. Clearing the slot stops row writing at once; `validation` and `open_segments` are drained so neither survives into the next session.
        let (evidence, episodes, segments) = {
            let mut orch = self.orchestrator();
            *orch.session.evidence_slot.write() = None;
            let mut episodes: Vec<String> = orch.session.validation.drain().map(|(_, a)| a.episode_id).collect();
            orch.session.episode_progress.lock().clear();
            episodes.sort_unstable();
            // The counts belong to the recording being detached; a complete still being scored adds nothing (`validation_complete` phase 3).
            orch.session.validation_counts.clear();
            let evidence = orch.session.evidence.take();
            // After the take: `hello_for` reads `evidence`, and a hello naming the closed recording would be what a reconnecting consumer gets.
            crate::broadcast::publish_hello(&orch);
            (evidence, episodes, std::mem::take(&mut orch.session.open_segments))
        };

        // Phase 2: blocking teardown outside the lock (`ev.stop()` joins writer threads while gzip streams flush).
        let Some(ev) = evidence else { return Ok(None) };
        // An episode being scored finishes first: its artefact, lag and lag journal row belong to this recording, and a closing GUI must not exit under the artefact write.
        self.scoring.idle().await;
        // Close what the operator left open, in the journal, so GUI and CLI recordings end with the same rows. An episode open at stop is void by contract; a segment open at stop ends here.
        for episode_id in episodes {
            let event = JournalEvent::ValidationCancel { episode_id, reason: "session ended".into() };
            if let Err(e) = ev.emit_journal(event) {
                log("WARN", format!("Journal write failed closing an episode at stop: {e}"));
            }
        }
        for kind in segments.into_iter().rev() {
            if let Err(e) = ev.emit_journal(JournalEvent::SegmentEnd { kind }) {
                log("WARN", format!("Journal write failed closing a segment at stop: {e}"));
            }
        }
        let dir = ev.session_dir.clone();
        let named = dir.clone();
        let teardown = crate::blocking::run("recording teardown", move || {
            // Drop every in-flight capture so no buffer holds gaze rows for nothing.
            ev.discard_all_validation_captures();
            // Devices named as the listing names them: `stopped`, Stop reply and `last_closed` say one fault as `recordings` does.
            ev.stop().map(|mut i| {
                crate::offline::name_as_manifest_in(&mut i, &named);
                i
            })
        })
        .await
        .and_then(|t| t);
        // Whatever the teardown returned, the folder exists. Before `end_session` deactivates devices: a client that lost this reply reads it once they stop.
        self.orchestrator().session.last_closed = Some(crate::status::LastClosed::of(&dir, &teardown));
        let integrity = teardown?;
        log("INFO", "Recording stopped");
        let (validation, quality) = ClosedRecording::read_listed(&dir).await;
        Ok(Some(ClosedRecording::new(dir, integrity, validation, quality)))
    }

    /// `true` while any device is streaming or evidence is recording.
    #[must_use]
    pub fn is_session_active(&self) -> bool {
        self.orchestrator().is_session_active()
    }

    #[must_use]
    pub fn session_dir(&self) -> Option<std::path::PathBuf> {
        self.orchestrator()
            .session
            .evidence
            .as_ref()
            .map(|ev| ev.session_dir.clone())
    }

    // Segment markers: tier-2 protocol segments (`calibration`, `free_use`) plus ad-hoc kinds. Journal-only open intervals over the journal's wall_ts, sliced against gaze device_ts at analysis. Session-wide: a protocol phase is shared by every wearer.

}

/// Everything bound to one recording. The broadcaster is not one of them (`broadcast.rs`).
pub struct Session {
    pub evidence: Option<std::sync::Arc<gazedeck_core::recording::Recording>>,
    /// Shared slot the pipelines read per event: `start_recording` fills it, `stop_recording` clears it. Keep in lock-step with `evidence` (single writer).
    pub evidence_slot: gazedeck_core::current::Current<std::sync::Arc<gazedeck_core::recording::Recording>>,
    /// Validation episodes in flight by `device_id`, one per device at most. Entries removed by `validation_complete`/`validation_cancel`, map cleared by `stop_recording`.
    pub validation: std::collections::HashMap<u32, ActiveValidation>,
    /// Live progress of each episode in `validation`, same keys: inserted and removed with it.
    pub episode_progress: EpisodeProgressSlots,
    /// Scored episodes of the open recording by `device_id`. Incremented by `validation_complete` only while its recording is still the published one; cleared at stop and publish. A device that drops its link keeps its entry.
    pub validation_counts: std::collections::HashMap<u32, ValidationCount>,
    /// Segment kinds started and not ended, oldest first. `stop_recording` journals a `SegmentEnd` for each: the offline stimulus parser voids a start with no end.
    pub open_segments: Vec<String>,
    /// Operator marks journalled in the open recording (`marks.rs`); zeroed at publish.
    pub marks: u32,
    /// The newest recording this process closed, set when its teardown ends ([`crate::RecordingStatus::last_closed`]).
    pub last_closed: Option<crate::status::LastClosed>,
    /// Bumped by every `end_session`: a `start_session` in flight unwinds when it moves, and `start_recording` refuses to publish a cancelled start.
    pub start_generation: tokio::sync::watch::Sender<u64>,
    /// Generation of the `start_session` in flight. One at a time, so a first start's rollback cannot stop a second's devices.
    pub starting: Option<u64>,
    /// The OS keep-awake request (`keep_awake.rs`). Dropped outside the lock: a Unix request reaps a child process.
    pub keep_awake: Option<KeepAwake>,
    /// Test seam: unpublished-recording folder removal reports a failure after the real removal.
    #[cfg(test)]
    pub(crate) discard_fails: bool,
    /// Test seam: where `start_session` panics.
    #[cfg(test)]
    pub(crate) panic_at: Option<StartPanic>,
    /// Test seam: every `BatteryReading` journal write reports a failure.
    #[cfg(test)]
    pub(crate) battery_journal_fails: bool,
}

impl Session {
    pub(crate) fn new() -> Self {
        Self {
            evidence: None,
            evidence_slot: gazedeck_core::current::current(None),
            validation: std::collections::HashMap::new(),
            episode_progress: EpisodeProgressSlots::default(),
            validation_counts: std::collections::HashMap::new(),
            open_segments: Vec::new(),
            marks: 0,
            last_closed: None,
            start_generation: tokio::sync::watch::Sender::new(0),
            starting: None,
            keep_awake: None,
            #[cfg(test)]
            discard_fails: false,
            #[cfg(test)]
            panic_at: None,
            #[cfg(test)]
            battery_journal_fails: false,
        }
    }
}
