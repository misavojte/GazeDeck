//! Validation episodes: `validation_start` / `validation_nod_start` / `validation_complete` / `validation_cancel`, with `ValidationStartResult` and `ValidationCompleteResult`. The artefact each completed episode writes is core's `ValidationArtefact`.

use serde::Serialize;
use gazedeck_analysis::validation_episode::ValidationEpisode;
use gazedeck_core::recording::JournalEvent;
use gazedeck_core::validation::{EpisodeVerdict, ValidationArtefact};
use crate::devices::ActiveValidation;
use super::{EpisodeProgress, EpisodeTracker};
use crate::orchestrator::log;
use crate::GazeDeck;

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ValidationStartResult {
    pub episode_id: String,
    pub device_id: u32,
    pub target_count: u32,
    /// The episode's progress at its start (nothing seen, the cap ahead): a client shows the steps before the first `device:live_state` carries it.
    pub progress: EpisodeProgress,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ValidationCompleteResult {
    pub episode_id: String,
    pub device_id: u32,
    pub target_count: u32,
    /// "Validation N" analysis gives this episode: its position among the device's completed episodes in the journal. `None` when its Start or Complete journal row was refused (analysis cannot pair it).
    pub number: Option<u32>,
    /// The scored device's metrics, one device per episode.
    pub device: gazedeck_core::validation::DeviceScore,
    /// Whether the episode can be used: the worst of `conditions`, else `all_matched`.
    pub verdict: EpisodeVerdict,
    /// Every condition the episode failed, worst first, one sentence each in `warnings` in this order. Empty for `all_matched`.
    pub conditions: Vec<EpisodeVerdict>,
    /// One sentence per `conditions` entry, same order (`EpisodeVerdict::note`); each also in `warnings`.
    pub condition_notes: Vec<String>,
    /// Whether the matched targets' metrics are per-target evidence (`EpisodeVerdict::matches_trusted`).
    pub matches_trusted: bool,
    /// Whether the episode is a validation at all (`EpisodeVerdict::usable`); what `status` and Stop count.
    pub usable: bool,
    /// Whether the nod's lag passes `LagScore::usable`, whatever the verdict; clients word timing from it.
    pub lag_usable: bool,
    /// Where the artefact was persisted; `None` when the write failed (this result is then the only copy).
    pub artefact_path: Option<String>,
    /// Non-fatal problems the operator must see (journal or artefact write failure, capture truncation, no nodding mark).
    pub warnings: Vec<String>,
    /// Gaze-to-scene lag now applied to this device's live projection, ms, when the nodding task gave a usable one; `None` leaves the previous value.
    pub lag_applied_ms: Option<f64>,
}

/// The CLI `validation progress` answer.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ValidationProgress {
    pub progress: EpisodeProgress,
    /// The nodding step's timing so far; `None` during the points step.
    pub timing: Option<super::NodProgress>,
}

impl GazeDeck {
    /// Arms `device_id`'s capture buffer and opens a validation episode.
    ///
    /// # Errors
    ///
    /// When no recording is open, the device is not active or already has an episode in flight, the recording lost rows to failed disk writes, no profile is selected, or the session carries no validation targets for it.
    pub fn validation_start(&self, device_id: u32) -> Result<ValidationStartResult, String> {
        let mut orch = self.orchestrator();
        let ev = orch
            .session
            .evidence
            .as_ref()
            .ok_or("Cannot start validation: no recording is open.")?
            .clone();
        let label = orch
            .devices
            .active
            .get(&device_id)
            .map(|c| c.blueprint.label.clone())
            .ok_or_else(|| format!("Cannot start validation: device {device_id} is not active."))?;
        if let Some(active) = orch.session.validation.get(&device_id) {
            return Err(format!(
                "{label} already has a validation episode in flight ({}). \
                 Complete or cancel it before starting another.",
                active.episode_id
            ));
        }
        // Cumulative, journal and consumer included: a recording that lost rows is replaced, so validating it is wasted.
        let failed = ev.write_failures();
        if failed > 0 {
            return Err(format!(
                "Cannot start validation: this recording lost rows to failed disk writes ({failed}), so it cannot be \
                 validated. Stop, free disk space and start a new recording."
            ));
        }
        let profile = orch
            .active_profile
            .as_ref()
            .ok_or("Cannot start validation: no study profile is selected.")?;
        if !profile.validation_enabled {
            return Err(format!(
                "Cannot start validation: the study profile \"{}\" has validation turned off (validation_enabled).",
                profile.name
            ));
        }
        let (surface_index, surface) = profile
            .surfaces
            .validation_surface()
            .ok_or("Cannot start validation: no surface in this study has validation targets.")?;
        // Target spacing is enforced by `Surface::validate` at profile save and load.
        let target_count = u32::try_from(surface.validation_targets.len()).unwrap_or(u32::MAX);
        let (targets_mm, surface_mm) = (surface.validation_targets_mm(), (surface.width_mm, surface.height_mm));

        // Arm the capture before the journal row: a device the session cannot score must not leave a dangling Start in the journal.
        if !ev.begin_validation_capture(device_id) {
            return Err(format!(
                "Cannot start validation: {label} is not part of this recording or carries no \
                 validation targets."
            ));
        }
        let episode_id = short_uuid();
        if let Err(e) = ev.emit_journal(JournalEvent::ValidationStart {
            episode_id: episode_id.clone(),
            device_id,
        }) {
            ev.discard_validation_capture(device_id);
            return Err(format!("Journal write failed: {e}"));
        }

        orch.session.validation.insert(
            device_id,
            ActiveValidation { episode_id: episode_id.clone(), nod_started: false, warnings: Vec::new(), nod_progress: Default::default() },
        );
        let tracker = EpisodeTracker::new(
            episode_id.clone(),
            device_id,
            surface_index,
            targets_mm,
            surface_mm,
            validation_config().matching,
            std::time::Instant::now(),
        );
        let progress = tracker.snapshot(0.0);
        orch.session.episode_progress.lock().insert(device_id, tracker);
        drop(orch);
        log("INFO", format!("Validation episode started: {episode_id} ({label})"));
        Ok(ValidationStartResult { episode_id, device_id, target_count, progress })
    }

    /// Marks where `episode_id` leaves its points step for the nodding task: journals `ValidationNodStart` and splits the capture there. Accuracy, precision, data loss and target matches come from samples before the mark, the lag from those after. Without a mark the split is 2 s per target after start (`validation::NodBoundary::Inferred`).
    ///
    /// # Errors
    ///
    /// When no recording is open, no episode has that id, or its nodding step was already marked (first mark stands). A failed journal write is not an error (the split belongs to the score, which must not depend on the disk): it is a `warnings` entry of `validation_complete`.
    pub fn validation_nod_start(&self, episode_id: &str) -> Result<(), String> {
        let mut orch = self.orchestrator();
        let ev = orch
            .session
            .evidence
            .as_ref()
            .ok_or("Cannot start the nodding step: no recording is open.")?
            .clone();
        let session = &mut orch.session;
        let (device_id, active) = session
            .validation
            .iter_mut()
            .find(|(_, a)| a.episode_id == episode_id)
            .map(|(&d, a)| (d, a))
            .ok_or_else(|| format!("No validation episode '{episode_id}' is in flight."))?;
        if active.nod_started {
            return Err(format!(
                "The nodding step of validation episode '{episode_id}' already started. The first mark stands."
            ));
        }
        // The entry exists, so its capture is armed: see `validation_complete`.
        if !ev.mark_validation_nod(device_id) {
            return Err(format!("Validation episode '{episode_id}': device {device_id} had no capture armed."));
        }
        active.nod_started = true;
        if let Some(t) = session.episode_progress.lock().get_mut(&device_id) {
            t.set_nodding();
        }
        if let Err(e) = ev.emit_journal(JournalEvent::ValidationNodStart { episode_id: episode_id.to_string() }) {
            let msg = format!(
                "Journal write failed: {e}. The nodding step is marked for scoring, but \
                 journal.jsonl.zst lacks its row."
            );
            log("WARN", &msg);
            active.warnings.push(msg);
        }
        drop(orch);
        log("INFO", format!("Validation nodding step started: {episode_id} (device {device_id})"));
        Ok(())
    }

    /// Closes an episode, scores it and persists the artefact. Scoring and the write run on the blocking pool (`blocking::run`): a capture can hold 120 k rows and the write can stall on a syncing disk. A stop waits for an episode being scored ([`ScoringInFlight`](super::ScoringInFlight)).
    ///
    /// # Errors
    ///
    /// When no recording is open, no episode has that id, or the scoring panicked (the episode is gone; its device can start a new one). A failed journal or artefact write is a `warnings` entry: the result is then the only copy.
    pub async fn validation_complete(
        &self,
        episode_id: &str,
    ) -> Result<ValidationCompleteResult, String> {
        // Phase 1, under the orchestrator lock: find the device, emit the journal row (in-memory append), drain its capture, clear its entry. Nothing past the episode-id check may early-return: a journal failure must still drain and clear, or the episode becomes un-endable while the buffer grows. The scoring count is entered in the section that found the recording, so a stop waits for this episode.
        let (ev, device_id, captured, warnings, scoring, number) = {
            let mut orch = self.orchestrator();
            let ev = orch
                .session
                .evidence
                .as_ref()
                .ok_or("Cannot complete validation: no recording is open.")?
                .clone();
            let device_id = orch
                .session
                .validation
                .iter()
                .find(|(_, a)| a.episode_id == episode_id)
                .map(|(&d, _)| d)
                .ok_or_else(|| format!("No validation episode '{episode_id}' is in flight."))?;
            let scoring = self.scoring.enter(episode_id);
            // What went wrong while the episode ran comes first.
            let mut warnings: Vec<String> = orch
                .session
                .validation
                .get_mut(&device_id)
                .map(|a| std::mem::take(&mut a.warnings))
                .unwrap_or_default();
            if let Err(e) = ev.emit_journal(JournalEvent::ValidationComplete {
                episode_id: episode_id.to_string(),
            }) {
                let msg = format!(
                    "Journal write failed: {e}; episode bounds will be missing from journal.jsonl.zst"
                );
                log("WARN", &msg);
                warnings.push(msg);
            }
            // The rows the file holds, paired by analysis's rule: the number the CSV will print.
            let number = ValidationEpisode::number_of(&ev.journal_rows(), device_id, episode_id);
            let captured = ev.end_validation_capture(device_id);
            end_episode(&mut orch.session, device_id);
            (ev, device_id, captured, warnings, scoring, number)
        };
        // The entry existed, so the capture was armed at Start: a missing buffer is a programming error.
        let captured = captured.ok_or_else(|| {
            format!("Validation episode '{episode_id}': device {device_id} had no capture armed.")
        })?;

        // Phase 2, blocking pool, outside the lock: scoring and artefact I/O.
        let session_dir = ev.session_dir.clone();
        let episode = episode_id.to_string();
        let mut scored = crate::blocking::run("validation scoring", move || {
            score_and_persist(&session_dir, &episode, device_id, captured, warnings)
        })
        .await
        .map_err(|e| format!("Validation episode '{episode_id}': {e}"))?;

        // Phase 3: the lag goes into the live projection and the journal before the scoring count drops, so a waiting stop closes the journal after it; `apply_scene_lag` borrowing `scoring` makes an earlier drop a build error.
        let lag_applied_ms =
            self.apply_scene_lag(&scoring, &ev, device_id, scored.device.lag.as_ref(), &mut scored.warnings);
        // Count the episode only while its recording is still the published one: `stop_recording` takes `evidence` and clears the counts before waiting on `scoring`, so a complete scored across a Stop must not add to the next recording.
        {
            let mut orch = self.orchestrator();
            if orch.session.evidence.as_ref().is_some_and(|cur| std::sync::Arc::ptr_eq(cur, &ev)) {
                orch.session.validation_counts.entry(device_id).or_default().add(scored.usable);
            }
        }
        drop(scoring);

        log("INFO", format!("Validation episode complete: {episode_id} (device {device_id})"));
        // Not `lag_applied_ms.is_some()`: a measured lag whose device left is still usable.
        let lag_usable = scored.device.lag.as_ref().is_some_and(gazedeck_core::validation::LagScore::usable);
        Ok(ValidationCompleteResult {
            episode_id: episode_id.to_string(),
            device_id,
            target_count: scored.target_count,
            number,
            device: scored.device,
            verdict: scored.verdict,
            conditions: scored.conditions,
            condition_notes: scored.condition_notes,
            matches_trusted: scored.verdict.matches_trusted(),
            usable: scored.usable,
            lag_usable,
            artefact_path: scored.artefact_path,
            warnings: scored.warnings,
            lag_applied_ms,
        })
    }

    /// Puts a usable lag into the device's live projection and the journal. Returns what was applied.
    ///
    /// `scoring` = the episode's own guard, taken in phase 1; the journal row and live lag carry its episode id in the lock section that found the recording: a stop waits on it, so the journal row lands before the close. Never freshly `enter()` one in production: a stop already past `idle()` would not wait.
    pub(super) fn apply_scene_lag(
        &self,
        scoring: &super::scoring_in_flight::ScoringGuard<'_>,
        ev: &gazedeck_core::recording::Recording,
        device_id: u32,
        lag: Option<&gazedeck_core::validation::LagScore>,
        warnings: &mut Vec<String>,
    ) -> Option<f64> {
        let lag = lag.filter(|l| l.usable())?;
        let episode_id = scoring.episode_id();
        self.set_scene_lag(device_id, episode_id, lag.lag_ms)?;
        if let Err(e) = ev.emit_journal(JournalEvent::SceneLagApplied {
            device_id,
            episode_id: episode_id.to_string(),
            lag_ms: lag.lag_ms,
            ci_low_ms: lag.ci_low_ms,
            ci_high_ms: lag.ci_high_ms,
        }) {
            let msg = format!("Journal write failed: {e}; the applied scene lag is not in journal.jsonl.zst");
            log("WARN", &msg);
            warnings.push(msg);
        }
        log("INFO", format!("Scene lag applied to device {device_id}: {:+.1} ms", lag.lag_ms));
        Some(lag.lag_ms)
    }

    /// Stores `lag_ms` in `device_id`'s live projection and remembers the episode that measured it, together under the lock, so a later `start_recording` journals a consistent pair. `None` when the device is no longer active.
    pub(super) fn set_scene_lag(&self, device_id: u32, episode_id: &str, lag_ms: f64) -> Option<()> {
        let mut orch = self.orchestrator();
        let d = orch.devices.active.get_mut(&device_id)?;
        #[allow(clippy::cast_possible_truncation)]
        d.scene_lag_us.store((lag_ms * 1000.0).round() as i64, std::sync::atomic::Ordering::Relaxed);
        d.scene_lag_episode = Some(episode_id.to_string());
        Some(())
    }

    /// Voids an episode: journals the cancellation, discards the capture unscored (void by contract).
    ///
    /// # Errors
    ///
    /// When no recording is open or no episode has that id. A failed journal write does not leave the episode in flight.
    pub fn validation_cancel(&self, episode_id: &str, reason: &str) -> Result<(), String> {
        let mut orch = self.orchestrator();
        let ev = orch
            .session
            .evidence
            .as_ref()
            .ok_or("Cannot cancel validation: no recording is open.")?
            .clone();
        let device_id = orch
            .session
            .validation
            .iter()
            .find(|(_, a)| a.episode_id == episode_id)
            .map(|(&d, _)| d)
            .ok_or_else(|| format!("No validation episode '{episode_id}' is in flight."))?;
        // A failed journal write must not leave the episode in flight: discard and removal run regardless.
        if let Err(e) = ev.emit_journal(JournalEvent::ValidationCancel {
            episode_id: episode_id.to_string(),
            reason: reason.to_string(),
        }) {
            log("WARN", format!("Journal write failed on cancel: {e}"));
        }
        ev.discard_validation_capture(device_id);
        end_episode(&mut orch.session, device_id);
        drop(orch);
        log(
            "INFO",
            format!("Validation episode cancelled: {episode_id} (device {device_id}; {reason})"),
        );
        Ok(())
    }

    /// Live progress of `episode_id`, plus the nodding step's timing once it started (`validation_nod_progress`); the CLI's `validation progress` answer.
    ///
    /// # Errors
    ///
    /// When no episode has that id, or the timing's scoring failed.
    pub async fn validation_progress(&self, episode_id: &str) -> Result<ValidationProgress, String> {
        let (progress, nod_started) = {
            let orch = self.orchestrator();
            let (&device_id, active) = orch
                .session
                .validation
                .iter()
                .find(|(_, a)| a.episode_id == episode_id)
                .ok_or_else(|| format!("No validation episode '{episode_id}' is in flight."))?;
            let slots = orch.session.episode_progress.lock();
            let tracker = slots
                .get(&device_id)
                .ok_or_else(|| format!("No validation episode '{episode_id}' is in flight."))?;
            (tracker.snapshot(tracker.ms_at(std::time::Instant::now())), active.nod_started)
        };
        let timing = if nod_started { Some(self.validation_nod_progress(episode_id).await?) } else { None };
        Ok(ValidationProgress { progress, timing })
    }

    /// The event the device task's next emit tick would send at `now`, for tests that drive ticks explicitly.
    #[cfg(test)]
    pub(crate) fn live_state_event_at(&self, device_id: u32, now: std::time::Instant) -> crate::AppEvent {
        let (live, slots) = {
            let orch = self.orchestrator();
            let device = orch.devices.active.get(&device_id).expect("device active");
            (device.live_state.clone(), orch.session.episode_progress.clone())
        };
        super::live_state_event(device_id, &live, &slots, now)
    }

    #[must_use]
    pub fn validation_in_flight(&self) -> Vec<(u32, String)> {
        self.orchestrator()
            .session
            .validation
            .iter()
            .map(|(&d, a)| (d, a.episode_id.clone()))
            .collect()
    }
}

/// The one scoring config: Complete scores with it and live progress ticks points by its matcher radius.
pub(crate) fn validation_config() -> gazedeck_core::validation::ValidationConfig {
    gazedeck_core::validation::ValidationConfig::default()
}

/// Removes `device_id`'s episode and its live progress together: no event carries an ended episode's progress.
fn end_episode(session: &mut super::Session, device_id: u32) {
    session.validation.remove(&device_id);
    session.episode_progress.lock().remove(&device_id);
}

struct Scored {
    device: gazedeck_core::validation::DeviceScore,
    verdict: EpisodeVerdict,
    conditions: Vec<EpisodeVerdict>,
    condition_notes: Vec<String>,
    usable: bool,
    target_count: u32,
    artefact_path: Option<String>,
    warnings: Vec<String>,
}

/// Scores one episode's capture and writes `validation/<episode>.json` into `session_dir`. Blocking pool, never under the orchestrator lock. `warnings` arrive with what went wrong during the episode and leave with the split, verdict and a failed write added.
fn score_and_persist(
    session_dir: &std::path::Path,
    episode_id: &str,
    device_id: u32,
    captured: gazedeck_core::recording::CapturedEpisode,
    mut warnings: Vec<String>,
) -> Scored {
    let engine = gazedeck_core::validation::ValidationEngine::new(validation_config());
    let device = engine.score_episode(device_id, captured);

    // A cap before the nodding step is a verdict condition; one inside it leaves the points whole and only cuts the lag's rows.
    if device.capture_truncated && device.nod_window.is_some() {
        warnings.push(
            "The episode ran past the in-memory capture cap (about 10 min) during the nodding step, so the \
             timing rests on its first part only. Keep validation episodes short."
                .into(),
        );
    }
    let target_count = u32::try_from(device.targets.len()).unwrap_or(u32::MAX);
    if device.nod_boundary == gazedeck_core::validation::NodBoundary::NotFound {
        warnings.push(
            "The nodding step was never marked and no nodding was seen, so the points were scored on the \
             whole episode and the timing was not measured (CLI: \"validation nod <episode>\")."
                .into(),
        );
    }
    if device.nod_boundary == gazedeck_core::validation::NodBoundary::Inferred {
        // A controller that never marks (or a failed GUI mark): later targets can read unmatched.
        warnings.push(nod_inferred_warning(target_count));
    }

    // Verdict conditions come after what went wrong during the episode and how it was split, before the lag; the lag is applied whatever the verdict.
    let conditions = EpisodeVerdict::conditions(&device);
    let verdict = conditions.first().copied().unwrap_or(EpisodeVerdict::AllMatched);
    let usable = EpisodeVerdict::usable(&device);
    let condition_notes = EpisodeVerdict::notes(&device);
    warnings.extend(condition_notes.iter().cloned());

    // Persist into the session directory so results are a per-session artefact; the config is embedded so metrics are self-describing across algorithm versions.
    let artefact = ValidationArtefact {
        episode_id: episode_id.to_string(),
        device_id,
        completed_at: chrono::Local::now().to_rfc3339(),
        target_count,
        config: engine.config().clone(),
        device: device.clone(),
        verdict: Some(verdict),
        conditions: conditions.clone(),
    };
    let persist = artefact.write(session_dir);
    let artefact_path = match persist {
        Ok(path) => Some(path.display().to_string()),
        Err(e) => {
            // The result still carries the metrics: a failed write must be visible, not fatal.
            let msg = format!("Validation artefact write failed: {e}");
            log("WARN", &msg);
            warnings.push(msg);
            None
        }
    };
    Scored { device, verdict, conditions, condition_notes, usable, target_count, artefact_path, warnings }
}

/// The warning for an episode of `target_count` targets whose nodding step was found, not marked; GUI specs read it from wire-samples.
#[must_use]
pub fn nod_inferred_warning(target_count: u32) -> String {
    format!(
        "The nodding step was never marked (CLI: \"validation nod <episode>\"), so the points were scored \
         on the first {:.0} s only (2 s per target) and the timing on the rest.",
        gazedeck_core::validation::INFERRED_S_PER_TARGET * f64::from(target_count)
    )
}

fn short_uuid() -> String {
    uuid::Uuid::new_v4().to_string().chars().take(8).collect()
}
