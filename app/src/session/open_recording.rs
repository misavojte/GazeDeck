//! Opening a recording at the end of a start, and throwing away one never published.

use gazedeck_core::recording::{JournalEvent, Recording};

use super::unpublished::{unremovable_folder, Unpublished};
use super::Readiness;
use super::start;
#[cfg(test)]
use super::StartPanic;
use crate::orchestrator::log;
use crate::GazeDeck;

impl GazeDeck {
    /// Opens a recording over every active device. With `generation`, publishes it only while that start has not been cancelled ([`GazeDeck::end_session`] moves it during the I/O).
    /// The broadcaster is reconciled once more here: the implicit retry of an earlier failed bind.
    ///
    /// # Errors
    ///
    /// When a session is already open, no profile is selected, no device is active, an active device is not ready ([`Readiness`]), the start was cancelled, the broadcaster's port is taken, or the session directory cannot be created.
    pub(crate) async fn open_recording(&self, label: Option<String>, generation: Option<u64>) -> Result<(), String> {
        // Phase 1: validate and snapshot under the lock, no I/O (it would stall every client).
        let (devices, base_dir, meta) = {
            let orch = self.orchestrator();
            if orch.session.evidence.is_some() {
                return Err(start::ALREADY_ACTIVE.into());
            }
            let profile = orch
                .active_profile
                .as_ref()
                .ok_or("Cannot start recording: no study profile is selected")?;
            if orch.devices.active.is_empty() {
                return Err("Cannot start recording: no devices are active".into());
            }
            // Every activated device must be delivering now: "active" only means a pipeline exists. `start_session` waits for the same rule; this guards a device that dropped in between.
            let not_ready: Vec<String> = orch
                .devices
                .active
                .values()
                .filter_map(|c| {
                    let what = Readiness::of(&c.live_state.lock()).waiting_for()?;
                    Some(format!("{} ({what})", c.blueprint.label))
                })
                .collect();
            if !not_ready.is_empty() {
                return Err(format!(
                    "Cannot start recording: {} not ready. Every activated tracker must be \
                     delivering gaze and video before a session starts.",
                    not_ready.join(", "),
                ));
            }

            // Snapshot the validation surface's targets at session start; immutable for the session, every device subdir carries the same block.
            // Profiles saved under older rules load unvalidated, so `validation_start`/`validation_complete` warn on a violated spacing floor instead of scoring unmatchable episodes.
            // Validation runs on the one surface that carries targets (`SurfaceSet::validate`); every surface is recorded so a row's `surface` index resolves.
            // Validation off: no targets are recorded and the first surface stands in as the manifest's validation surface.
            let (validation_surface, vsurf) = match profile.surfaces.validation_surface() {
                Some(found) if profile.validation_enabled => found,
                _ if !profile.validation_enabled => profile
                    .surfaces
                    .iter()
                    .next()
                    .ok_or("The study profile has no surface.")?,
                _ => return Err("The study profile has no surface with validation targets.".into()),
            };
            let (targets_norm, targets_mm) = if profile.validation_enabled {
                (vsurf.validation_targets.clone(), vsurf.validation_targets_mm())
            } else {
                (Vec::new(), Vec::new())
            };
            let accuracy_threshold_deg = vsurf.accuracy_threshold_deg();
            let surfaces: Vec<gazedeck_core::recording::SurfaceSnapshot> = profile
                .surfaces
                .as_slice()
                .iter()
                .map(gazedeck_core::recording::SurfaceSnapshot::of)
                .collect();

            let devices: Vec<gazedeck_core::recording::DeviceRegistration> = orch
                .devices
                .active
                .values()
                .map(|c| {
                    let (ext, fmt) =
                        gazedeck_core::trackers::spec_for(c.blueprint.device_type).video_format;
                    gazedeck_core::recording::DeviceRegistration {
                        device_id: c.blueprint.device_id_numeric,
                        label: c.blueprint.label.clone(),
                        device_type: c.blueprint.device_type,
                        hardware_id: c.blueprint.device_id_hardware.clone(),
                        video_ext: ext.to_string(),
                        video_format: fmt.to_string(),
                        calibration: c.blueprint.calibration.clone(),
                        configured_gaze_hz: c.blueprint.configured_gaze_hz,
                        surfaces: surfaces.clone(),
                        validation_surface,
                        validation_targets_norm: targets_norm.clone(),
                        validation_targets_mm: targets_mm.clone(),
                        validation_accuracy_threshold_deg: accuracy_threshold_deg,
                        clock: c.clock.clone(),
                        log: c.log.clone(),
                    }
                })
                .collect();

            (
                devices,
                orch.settings.sessions_dir(),
                gazedeck_core::recording::SessionPipelineMeta {
                    live: Some(gazedeck_core::recording_format::LiveConfig {
                        detection: profile.detection_config.clone(),
                        projection: gazedeck_core::projection::ProjectionConfig::for_live(&profile.detection_config),
                        decode: gazedeck_core::decode::DecodeConfig::default(),
                    }),
                    max_pose_age_ms: Some(profile.detection_config.max_pose_age_ms),
                    profile: gazedeck_core::recording_format::ManifestProfile {
                        id: Some(profile.id.clone()),
                        name: Some(profile.name.clone()),
                        validation_enabled: profile.validation_enabled,
                    },
                },
            )
        };

        let device_ids: Vec<u32> = devices.iter().map(|d| d.device_id).collect();

        // Phase 2: I/O outside the lock. A bind that failed earlier is retried here, so a still-taken port is a Start error.
        self.ensure_broadcaster().await?;

        // Filesystem work plus `git rev-parse` / host-spec subprocesses: off the async workers.
        let session_result = tokio::task::spawn_blocking(move || {
            Recording::new_in_meta(base_dir, label, devices, meta)
        })
        .await
        .map_err(|e| format!("recording task panicked: {e}"));

        // A failed open has removed its own folder (`Recording::new_in_meta`); the broadcaster is not rolled back.
        let session = session_result.and_then(|r| r.map_err(|e| e.to_string()))?;
        let first_device = device_ids.first().copied();
        // From here a panic discards the folder (`Unpublished`'s Drop) until the publish takes the recording.
        #[cfg(test)]
        let discard_fails = self.orchestrator().session.discard_fails;
        let mut unpublished = Unpublished::new(
            session,
            first_device,
            self.device_log(),
            #[cfg(test)]
            discard_fails,
        );

        // Phase 3: commit under the lock. A concurrent or cancelled start leaves the recording unpublished and its folder goes (kept, it would list as a recording of nothing). The lock is released before the discard's await.
        let published: Result<String, &'static str> = {
            let mut orch = self.orchestrator();
            let cancelled = generation.is_some_and(|g| *orch.session.start_generation.borrow() != g);
            if cancelled {
                Err(start::START_CANCELLED)
            } else if orch.session.evidence.is_some() {
                Err(start::ALREADY_ACTIVE)
            } else {
                // The lag each projection already adds, as the recording's first journal rows: lag lives per activation, so a second recording starts at the first one's value. Before publish (no earlier row) and under the lock (`set_scene_lag` cannot move it).
                for id in &device_ids {
                    let Some(d) = orch.devices.active.get(id) else { continue };
                    #[allow(clippy::cast_precision_loss)]
                    let lag_ms = d.scene_lag_us.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1000.0;
                    let row = JournalEvent::SceneLagInForce { device_id: *id, lag_ms, episode_id: d.scene_lag_episode.clone() };
                    if let Err(e) = unpublished.recording().emit_journal(row) {
                        log("WARN", format!("Journal write failed: {e}; the scene lag in force at start is not in journal.jsonl.zst"));
                    }
                    #[cfg(test)]
                    if orch.session.panic_at == Some(StartPanic::Unpublished) {
                        panic!("test seam: panic while opening, before the publish");
                    }
                }
                // The battery as last read, after every `SceneLagInForce` row, so a lost tail is explained from the first row on.
                for id in &device_ids {
                    let Some(b) = orch.devices.battery_view(*id) else { continue };
                    let reading = gazedeck_core::device::Battery { level_pct: b.level_pct, charging: b.charging };
                    crate::devices::battery_poll::journal_battery(unpublished.recording(), *id, reading, b.age_s, false);
                }
                let mut recording = unpublished.take();
                // Carried by the published value, so status cannot report an age apart from it.
                recording.restart_age();
                let session = std::sync::Arc::new(recording);
                let session_id = session.session_id.clone();
                // Publish to the shared slot so pipelines spawned at activation start feeding now. A new recording counts from zero; load-bearing with the clear at stop.
                orch.session.validation_counts.clear();
                orch.session.marks = 0;
                orch.session.evidence = Some(session.clone());
                *orch.session.evidence_slot.write() = Some(session);
                // Only on this arm: a cancelled or beaten start names no session.
                crate::broadcast::publish_hello(&orch);
                Ok(session_id)
            }
        };

        match published {
            Ok(session_id) => {
                #[cfg(test)]
                if self.orchestrator().session.panic_at == Some(StartPanic::AfterPublish) {
                    panic!("test seam: panic after the publish");
                }
                log("INFO", format!("Recording started: {session_id}"));
                Ok(())
            }
            Err(why) => {
                self.discard_unpublished(unpublished.take(), first_device).await;
                Err(why.into())
            }
        }
    }

    /// Throws away a never-published recording: writers joined, no footer, folder removed, on a blocking thread. A folder that cannot be removed is named to the operator on `first_device` (it lists as a recording); the start's own error is unchanged.
    async fn discard_unpublished(&self, recording: Recording, first_device: Option<u32>) {
        let dir = recording.session_dir.clone();
        #[cfg(test)]
        let forced = self.orchestrator().session.discard_fails;
        let removed = tokio::task::spawn_blocking(move || recording.discard())
            .await
            .unwrap_or_else(|e| Err(std::io::Error::other(format!("the discard panicked: {e}"))));
        #[cfg(test)]
        let removed = if forced { Err(std::io::Error::other("test seam: removal refused")) } else { removed };
        if let Err(e) = removed {
            let message = unremovable_folder(&e, &dir);
            match first_device {
                Some(id) => self.general_log(id, "WARN", &message),
                None => log("WARN", message),
            }
        }
    }
}
