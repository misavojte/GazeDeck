//! What the operator authored: study profiles and application settings.
//! Adds the session lock: surface, log folder and pose-age gate are frozen between session start and end.

use serde::Serialize;

use crate::config::StudyProfile;
use gazedeck_core::surface::{ValidationTarget, validation_targets_for_surface};

use crate::orchestrator::{Orchestrator, log};
use crate::GazeDeck;

/// The saved classifier config plus the study default. Derived thresholds (`merge_dist_deg`, `max_disp_deg`) come from Rust so a client never carries a second copy; `is_reference` is decided by `OfflineFixationConfig::is_reference`.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct OfflineFixationSettings {
    pub config: gazedeck_analysis::fixations::OfflineFixationConfig,
    pub reference: gazedeck_analysis::fixations::OfflineFixationConfig,
    pub is_reference: bool,
}

/// The operator chose a profile: the active one, plus a `warning` for the client when remembering failed (next launch may not open it).
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ProfileChoice {
    pub profile: StudyProfile,
    pub warning: Option<String>,
}

impl GazeDeck {
    // Invariant: every persisted profile has `is_locked = true`; `create_profile` is the only write path and forces it. To change one, duplicate and create again.

    #[must_use]
    pub fn profiles(&self) -> Vec<StudyProfile> {
        self.profile_store().list()
    }

    /// The profile a session started now would run under.
    #[must_use]
    pub fn active_profile(&self) -> Option<StudyProfile> {
        self.orchestrator().active_profile.clone()
    }

    /// Why no profile opened at launch though one was chosen, until any profile is chosen.
    #[must_use]
    pub fn launch_profile_problem(&self) -> Option<String> {
        self.orchestrator().profile_problem.clone()
    }

    /// The operator's choice of study: remembered for the next launch of either client, stale recordings analysed, broadcaster moved to its port.
    /// A failed bind or failed remember does not fail the switch: the bind error goes to `BroadcasterStatus.error` (Start retries), the remember failure to the reply's `warning`.
    ///
    /// # Errors
    ///
    /// While a session is active, when no profile has that id, or the blocking task panicked (runtime shutting down).
    pub async fn set_active_profile(&self, id: &str) -> Result<ProfileChoice, String> {
        let store = self.profile_store();
        let wanted = id.to_owned();
        let loaded = crate::blocking::run("reading the profile", move || {
            let loaded = store.load(&wanted);
            #[cfg(test)]
            crate::blocking::test_hooks::pause(PROFILE_READ);
            loaded
        })
        .await?;
        let choice = {
            let mut orch = self.orchestrator();
            let profile = activate(&mut orch, &self.profile_store(), loaded)?;
            let warning = remember(&mut orch, &profile);
            ProfileChoice { profile, warning }
        };
        log("INFO", format!("Switched to profile: {}", choice.profile.name));
        self.start_auto_analysis(&choice.profile.id);
        if let Err(e) = self.ensure_broadcaster().await {
            log("WARN", format!("Broadcaster: {e}"));
        }
        Ok(choice)
    }

    /// The profile one run of a script uses (CLI `--profile`), by exact name or id. A name two profiles share is refused naming both ids. Not remembered.
    ///
    /// # Errors
    ///
    /// While a session is active, when no profile has that name or id, when more than one has that name, or the blocking task panicked (runtime shutting down).
    pub async fn select_profile_for_run(&self, wanted: &str) -> Result<StudyProfile, String> {
        let store = self.profile_store();
        let asked = wanted.to_owned();
        let profile = match crate::blocking::run("reading the profiles", move || find_profile(&store, &asked)).await? {
            Ok(found) => activate(&mut self.orchestrator(), &self.profile_store(), Some(found))?,
            // Session first, as `activate` says it.
            Err(_) if self.orchestrator().is_session_active() => return Err(SESSION_ACTIVE.into()),
            Err(e) => return Err(e),
        };
        log("INFO", format!("Running under profile: {}", profile.name));
        if let Err(e) = self.ensure_broadcaster().await {
            log("WARN", format!("Broadcaster: {e}"));
        }
        Ok(profile)
    }

    /// Commits a draft as a locked profile and selects it (remembered, as [`GazeDeck::set_active_profile`]).
    /// Overwrites the caller's `id` and `is_locked`: no id collision, no unlocked profile. Files from another computer go through [`GazeDeck::import_profile`].
    ///
    /// # Errors
    ///
    /// While a session is active, when the profile fails [`crate::profile_check::check_profile`] (its first sentence), or the write fails.
    pub async fn create_profile(&self, profile: StudyProfile) -> Result<ProfileChoice, String> {
        let mut profile = profile;
        profile.id = uuid::Uuid::new_v4().to_string();
        profile.is_locked = true;
        // Session ids of the template's study: none is a recording of the new id.
        profile.excluded.clear();
        crate::profile_check::check_new_profile(&profile)?;
        self.adopt_profile("create", crate::profile_transfer::AdoptFor::Gui, move |_, _| Ok((crate::profile_transfer::Adopt::Save(profile), Vec::new())))
            .await
    }

    /// Deletes a profile, clearing the active selection if it was the one.
    ///
    /// # Errors
    ///
    /// While evidence is recording, or when no profile has that id.
    pub fn delete_profile(&self, id: &str) -> Result<(), String> {
        let store = self.profile_store();
        // A write: under the lock, so a session start cannot interleave.
        let mut orch = self.orchestrator();
        // Refuse only during an in-flight recording: streaming devices captured `surface` by value at activation.
        if orch.session.evidence.is_some() {
            return Err("Cannot delete a profile while recording.".into());
        }
        let existing = store.load(id).ok_or("Profile not found")?;
        store.delete(id)?;
        let was_active = orch.active_profile.as_ref().is_some_and(|p| p.id == id);
        if was_active {
            orch.active_profile = None;
        }
        // Forget it so the next launch opens the newest. Checked against the file, not this copy: another process may have remembered another profile.
        let forget = |s: &mut crate::config::settings::AppSettings| {
            if s.active_profile_id.as_deref() == Some(id) {
                s.active_profile_id = None;
            }
        };
        if let Err(e) = orch.update_settings(forget) {
            log("WARN", format!("Could not forget the deleted profile: {e}"));
        }
        drop(orch);
        // No active profile, no owner: the broadcaster goes with it.
        if was_active {
            self.stop_broadcaster();
        }
        log("INFO", format!("Deleted profile: {}", existing.name));
        Ok(())
    }

    /// The default validation-target pattern for a surface of this size. With a tag layout, targets stay off the markers; `density` forces 1, 5 or 9 targets.
    #[must_use]
    pub fn default_validation_targets(
        width_mm: f64,
        height_mm: f64,
        tag_layouts: Option<std::collections::HashMap<u32, Vec<nalgebra::Point2<f32>>>>,
        density: Option<u8>,
    ) -> Vec<ValidationTarget> {
        let tags = tag_layouts.unwrap_or_default();
        validation_targets_for_surface(width_mm, height_mm, &tags, density)
    }


    #[must_use]
    pub fn log_folder(&self) -> std::path::PathBuf {
        self.orchestrator().settings.log_folder.clone()
    }

    /// Moves the evidence root.
    ///
    /// # Errors
    ///
    /// While a session is active (the run would split across folders) or when the settings write fails.
    pub fn set_log_folder(&self, path: &std::path::Path) -> Result<(), String> {
        let mut orch = self.orchestrator();
        orch.require_unlocked("Log folder")?;
        orch.update_settings(|s| s.log_folder = path.to_path_buf())?;
        drop(orch);
        log("INFO", format!("Log folder changed to {}", path.display()));
        Ok(())
    }

    /// Bound on a free-disk read: a stalled share blocks the OS query for tens of seconds, and `status` and a queued `stop` must not wait.
    pub const FREE_DISK_BOUND: std::time::Duration = std::time::Duration::from_secs(2);

    /// Bytes this process can write on the recordings volume (`fs2::available_space`, excluding root-reserved blocks).
    /// An open recording's own folder is measured with no walk-up: a gone folder is a failed read, never a parent volume's space. Otherwise the sessions folder, walking up to the nearest existing ancestor.
    ///
    /// # Errors
    ///
    /// When the query fails or panicked, the open recording's folder is gone, or it exceeds [`Self::FREE_DISK_BOUND`]. Runs on the blocking pool.
    pub async fn free_disk_space(&self) -> Result<u64, String> {
        self.measured_free_disk_space().await.map(|d| d.bytes)
    }

    /// [`Self::free_disk_space`] with the folder actually queried and whether the walk climbed above the log folder (an unmounted USB's mount point is gone on Unix, so the system disk answers).
    /// The walk runs inside the bound: `exists` on a stalled share blocks too.
    ///
    /// # Errors
    ///
    /// As [`Self::free_disk_space`], and when the log folder cannot be checked (permission): unknown, never "not found".
    pub async fn measured_free_disk_space(&self) -> Result<crate::start_check::FreeDisk, String> {
        let open = self.session_dir();
        let sessions = self.sessions_dir();
        // The folder the operator can act on: a stalled share's timeout must say which one.
        let folder = open.as_ref().unwrap_or(&sessions).display().to_string();
        Self::bounded_read("free disk read", async move {
            crate::blocking::run("reading the free disk space", move || {
                let (dir, log_folder_missing) = match open {
                    Some(dir) => {
                        std::fs::metadata(&dir)
                            .map_err(|e| format!("the open recording's folder {} is gone: {e}", dir.display()))?;
                        (dir, false)
                    }
                    None => {
                        let log_folder = sessions.parent().map_or_else(|| sessions.clone(), std::path::Path::to_path_buf);
                        // `exists` reads a permission error as absent: that would say "connect the drive" while it is connected.
                        // Under a file (NotADirectory): absent, as a missing parent.
                        match log_folder.try_exists() {
                            Err(e) if e.kind() != std::io::ErrorKind::NotADirectory => {
                                return Err(format!("cannot check the log folder {}: {e}", log_folder.display()));
                            }
                            _ => {}
                        }
                        let dir = nearest_existing(sessions);
                        // From the walk itself: a second look could pair a flag with another mount state.
                        let missing = !dir.starts_with(&log_folder);
                        (dir, missing)
                    }
                };
                let bytes = fs2::available_space(&dir).map_err(|e| format!("Failed to get disk space: {e}"))?;
                Ok(crate::start_check::FreeDisk { bytes, measured_dir: dir.display().to_string(), log_folder_missing })
            })
            .await?
        })
        .await
        .map_err(|e| if e.contains(&folder) { e } else { format!("{e} (for {folder})") })
    }

    /// `read` bounded by [`Self::FREE_DISK_BOUND`]; `what` names it in the timeout.
    ///
    /// # Errors
    ///
    /// `read`'s error, or the timeout.
    pub(crate) async fn bounded_read<T>(what: &str, read: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
        tokio::time::timeout(Self::FREE_DISK_BOUND, read).await.unwrap_or_else(|_| {
            Err(format!("{what} timed out after {} s", Self::FREE_DISK_BOUND.as_secs()))
        })
    }

    /// A profile's offline fixation thresholds, the study reference, and whether they agree.
    ///
    /// # Errors
    ///
    /// No profile with the id is on this machine.
    pub async fn profile_fixations(&self, profile_id: &str) -> Result<OfflineFixationSettings, String> {
        let (dir, id) = (self.config_dir.clone(), profile_id.to_owned());
        let config = crate::blocking::run("reading the thresholds", move || {
            crate::offline::profile_fixations(&dir, &id)
        })
        .await??;
        Ok(OfflineFixationSettings {
            is_reference: config.is_reference(),
            reference: gazedeck_analysis::fixations::OfflineFixationConfig::default(),
            config,
        })
    }

    /// Saves a profile's offline classifier thresholds (locked or not: analysis only, never registration) and recomputes that profile's recordings. No live equivalent: the live angles are the artefact's contract.
    ///
    /// # Errors
    ///
    /// When any threshold is not a number or not above 0 (every field named), the profile is gone, or the write fails.
    pub async fn set_profile_fixations(
        &self,
        profile_id: &str,
        config: gazedeck_analysis::fixations::OfflineFixationConfig,
    ) -> Result<(), String> {
        let i2mc = &config.i2mc;
        let fields: [(&str, f64); 5] = [
            ("threshold_n_std", i2mc.threshold_n_std),
            ("merge_gap_ms", i2mc.merge_gap_ms),
            ("merge_dist_deg", i2mc.merge_dist_deg),
            ("min_dur_ms", i2mc.min_dur_ms),
            ("max_disp_deg", i2mc.max_disp_deg),
        ];
        // Every refused field in one refusal, led by its settings key: the GUI marks a field by `<key> must `.
        let refused: Vec<String> = fields
            .iter()
            .filter_map(|&(name, value)| {
                if !value.is_finite() {
                    Some(format!("{name} must be a number; got {value}"))
                } else if value <= 0.0 {
                    Some(format!("{name} must be greater than 0; got {value}"))
                } else {
                    None
                }
            })
            .collect();
        if !refused.is_empty() {
            return Err(refused.join(". "));
        }
        // Snap on the way in: derived thresholds are irrationals and one ULP lost over IPC would flip bit-exact `is_reference` to custom and mark every fixation file outdated.
        let config = config.snapped_to_reference();
        let saved = config.clone();
        let profile = self
            .edit_profile_file("saving the thresholds", profile_id, move |p| p.fixations = saved)
            .await?;
        self.forget_failures_unlike(profile_id, &config);
        log("INFO", format!("Offline fixation thresholds of profile {} updated", profile.name));
        self.start_auto_analysis(profile_id);
        Ok(())
    }

    /// Saves which recordings (`session_id`s) a profile's study leaves out of its exports (locked or not: analysis only). Starts no analysis.
    /// Returns the set as saved (sorted, no duplicates): what a client shows as confirmed.
    ///
    /// # Errors
    ///
    /// The profile is gone, or the write fails.
    pub async fn set_profile_excluded(&self, profile_id: &str, session_ids: Vec<String>) -> Result<Vec<String>, String> {
        let mut ids = session_ids;
        ids.sort();
        ids.dedup();
        let profile = self
            .edit_profile_file("saving the excluded recordings", profile_id, move |p| p.excluded = ids)
            .await?;
        Ok(profile.excluded)
    }

    /// Load, `edit`, save of one profile file, and the same edit on the active copy, under the orchestrator lock as import's save: two edits of one file never drop each other's field.
    async fn edit_profile_file(
        &self,
        what: &'static str,
        profile_id: &str,
        edit: impl FnOnce(&mut StudyProfile) + Send + 'static,
    ) -> Result<StudyProfile, String> {
        let (store, orchestrator, id) = (self.profile_store(), self.orchestrator.clone(), profile_id.to_owned());
        crate::blocking::run(what, move || {
            let mut orch = orchestrator.lock();
            let mut profile = store.load(&id).ok_or_else(|| format!("no profile with id {id}"))?;
            edit(&mut profile);
            store.save(&profile).map_err(|e| e.to_string())?;
            if let Some(active) = orch.active_profile.as_mut().filter(|p| p.id == id) {
                active.fixations = profile.fixations.clone();
                active.excluded = profile.excluded.clone();
            }
            Ok::<_, String>(profile)
        })
        .await?
    }
}

/// Test seam (`blocking::test_hooks::pause`): [`GazeDeck::set_active_profile`]'s file read done, lock not yet taken.
#[cfg(test)]
pub(crate) const PROFILE_READ: &str = "profile switch: file read";

const SESSION_ACTIVE: &str = "Cannot switch profile while a session is active.";

/// The profile `wanted` names, by exact name or id; read only. A name two profiles share is refused naming both ids; none found is refused, never a default.
///
/// # Errors
///
/// No profile has that name or id, or more than one has that name.
pub(crate) fn find_profile(store: &crate::config::study_profile::ProfileStore, wanted: &str) -> Result<StudyProfile, String> {
    let named: Vec<String> = store.list().into_iter().filter(|p| p.name == wanted).map(|p| p.id).collect();
    if named.len() > 1 {
        return Err(format!("{} profiles are named '{wanted}' (ids {}); pass --profile <id> to choose one.", named.len(), named.join(", ")));
    }
    store.load(named.first().map_or(wanted, String::as_str)).ok_or_else(|| {
        format!("No profile has id or name '{wanted}': import the study's profile on this computer (gazedeck profile import <file>, or profile restore <recording>).")
    })
}

/// Makes `loaded` (read off the lock on the blocking pool; `None` = no profile with the id) active. Refused while a session is active, checked first.
/// The file is re-checked under the lock: a delete between the load and here must not leave an active profile with no file.
fn activate(
    orch: &mut Orchestrator,
    store: &crate::config::study_profile::ProfileStore,
    loaded: Option<StudyProfile>,
) -> Result<StudyProfile, String> {
    if orch.is_session_active() {
        return Err(SESSION_ACTIVE.into());
    }
    let profile = loaded.filter(|p| store.has_file(&p.id)).ok_or("Profile not found")?;
    orch.active_profile = Some(profile.clone());
    orch.profile_problem = None;
    Ok(profile)
}

/// Remembers `profile` for the next launch. A failure is the operator's warning, never an error.
pub(crate) fn remember(orch: &mut Orchestrator, profile: &StudyProfile) -> Option<String> {
    let id = profile.id.clone();
    let e = orch.update_settings(|s| s.active_profile_id = Some(id)).err()?;
    log("WARN", format!("Could not remember the active profile: {e}"));
    Some(format!(
        "\"{}\" is selected, but the next launch may open another profile: {e}",
        profile.name
    ))
}

/// `path`, or its nearest existing ancestor folder: Unix `statvfs` fails on a missing path, Windows needs a folder.
fn nearest_existing(mut path: std::path::PathBuf) -> std::path::PathBuf {
    while !path.is_dir() {
        match path.parent() {
            Some(parent) => path = parent.to_path_buf(),
            None => break,
        }
    }
    path
}

#[path = "study_profile_tests.rs"]
#[cfg(test)]
mod tests;
