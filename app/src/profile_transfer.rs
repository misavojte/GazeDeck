//! Moving a study between computers: import of a profile file (keeps its id), restore from a recording's own files, export to a named file.
//! A study's identity is its profile id (every manifest names it): kept on import when no profile here has it, on restore always (or refused). One rule ([`restore_refusal`]) decides whether a recording can restore; the listing carries its sentence, so no client offers a restore that refuses.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::config::StudyProfile;
use crate::config::study_profile::ProfileStore;
use gazedeck_core::recording_format::{FormatVersion, MANIFEST_FILE};
use gazedeck_core::surface::SurfaceSet;

use crate::offline::ManifestUnread;
use crate::orchestrator::log;
use crate::study_profile::ProfileChoice;
use crate::GazeDeck;

/// Longest id kept as a file name.
const MAX_ID_LEN: usize = 64;

const EXPORTS_DIR: &str = "profile-exports";

/// Whether `id` is safe as `<profiles dir>/<id>.json`: ASCII letters, digits, `-` or `_`, 1 to 64 characters; anything else could write outside the profiles dir.
pub(crate) fn is_portable_id(id: &str) -> bool {
    (1..=MAX_ID_LEN).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// What a study is, for "same study": everything but the id, the lock and the broadcast address (not recorded), each surface's accuracy threshold resolved. The one equality rule for import's "already here" and restore's "devices agree".
fn study_content(p: &StudyProfile) -> Value {
    let mut v = serde_json::to_value(p).unwrap_or(Value::Null);
    if let Some(obj) = v.as_object_mut() {
        // `fixations` tunes the offline analysis only: no recording depends on it.
        for key in ["id", "is_locked", "bcast_host", "bcast_port", "fixations", "excluded"] {
            obj.remove(key);
        }
    }
    if let Some(surfaces) = v.get_mut("surfaces").and_then(Value::as_array_mut) {
        for (s, surface) in surfaces.iter_mut().zip(p.surfaces.as_slice()) {
            if let Some(obj) = s.as_object_mut() {
                obj.insert("validation_accuracy_threshold_deg".into(), surface.accuracy_threshold_deg().into());
            }
        }
    }
    v
}

/// The fields in which `file` differs from `here`, naming both values where short.
fn differences(file: &StudyProfile, here: &StudyProfile) -> Vec<String> {
    let mut out = Vec::new();
    if file.name != here.name {
        out.push(format!("name '{}' in the file, '{}' here", file.name, here.name));
    }
    let (fs, hs) = (file.surfaces.as_slice(), here.surfaces.as_slice());
    if fs.len() != hs.len() {
        out.push(format!("{} surfaces in the file, {} here", fs.len(), hs.len()));
    }
    for (i, (a, b)) in fs.iter().zip(hs).enumerate() {
        let n = i + 1;
        if a.name != b.name || a.width_mm != b.width_mm || a.height_mm != b.height_mm {
            out.push(format!(
                "surface {n} '{}' {} x {} mm in the file, '{}' {} x {} mm here",
                a.name, a.width_mm, a.height_mm, b.name, b.width_mm, b.height_mm
            ));
        }
        if serde_json::to_value(&a.tag_layouts).ok() != serde_json::to_value(&b.tag_layouts).ok() {
            out.push(format!("surface {n} tag layout"));
        }
        if a.validation_targets != b.validation_targets {
            out.push(format!("surface {n} validation targets"));
        }
        if a.accuracy_threshold_deg() != b.accuracy_threshold_deg() {
            out.push(format!(
                "accuracy threshold {} deg in the file, {} deg here",
                a.accuracy_threshold_deg(),
                b.accuracy_threshold_deg()
            ));
        }
    }
    if serde_json::to_value(&file.detection_config).ok() != serde_json::to_value(&here.detection_config).ok() {
        out.push("detection settings".into());
    }
    out
}

enum Taken {
    Same(StudyProfile),
    /// A profile here has this id in another letter case only: on NTFS and APFS a save would replace its file, and the Sessions list (exact ids) never puts one's recordings under the other.
    CaseOnly(StudyProfile),
    /// A file named for the id is there but does not load as a profile with it (invalid, newer rules, hand-edited).
    Unreadable,
}

/// The one rule listing and restore classify a taken id by: the exact id wins over a letter-case variant.
fn classify(candidates: &[StudyProfile], id: &str) -> Option<Taken> {
    if let Some(p) = candidates.iter().find(|p| p.id == id) {
        return Some(Taken::Same(p.clone()));
    }
    candidates.iter().find(|p| p.id.eq_ignore_ascii_case(id)).map(|p| Taken::CaseOnly(p.clone()))
}

/// Whether `id` is taken here. `store.load(id)` is read fresh (a save by another import is seen); `listed` was taken before the lock, for a profile whose file has another name (a copied export). Both are classified together: on NTFS and APFS the fresh load may open a case variant's file, which must not hide an exact id listed elsewhere.
fn taken(store: &ProfileStore, listed: &[StudyProfile], id: &str) -> Option<Taken> {
    let fresh = store.load(id).filter(|p| p.id.eq_ignore_ascii_case(id));
    let candidates: Vec<StudyProfile> = fresh.into_iter().chain(listed.iter().cloned()).collect();
    classify(&candidates, id).or_else(|| store.has_file(id).then_some(Taken::Unreadable))
}

/// The sentence restore refuses with when `id` is taken: one rule, also carried by the listing ([`restore_refusal`]).
fn taken_refusal(id: &str, taken: &Taken) -> String {
    match taken {
        Taken::Same(here) => format!(
            "The profile '{}' here already has this recording's id {}, so its recordings list under it; switch to it.",
            here.name,
            short(id)
        ),
        Taken::CaseOnly(here) => format!(
            "The profile '{}' here has this recording's id {} in another letter case ({}); ids that differ only in letter case cannot both be saved, and its recordings do not list under it; to restore it, edit the id inside one of the two profile files, and recordings of the edited id then list under neither profile.",
            here.name,
            short(id),
            here.id
        ),
        Taken::Unreadable => format!(
            "A profile file {id}.json is already in the profiles folder but does not load; move it away to restore this profile."
        ),
    }
}

fn short(id: &str) -> String {
    id.chars().take(8).collect()
}

/// A warning naming another profile here with the same name as `p` (trimmed, any case), other than the ids in `skip`.
fn same_name_warning(listed: &[StudyProfile], p: &StudyProfile, skip: &[&str]) -> Option<String> {
    let key = p.name.trim().to_lowercase();
    let other = listed
        .iter()
        .find(|o| o.id != p.id && !skip.contains(&o.id.as_str()) && o.name.trim().to_lowercase() == key)?;
    Some(format!(
        "Another profile here is also named '{}' (id {}): the two are separate studies whose recordings list separately; record each study under one of them.",
        other.name,
        short(&other.id)
    ))
}

/// Restore's sentence for an unread manifest.
fn unrestorable(e: &ManifestUnread) -> String {
    format!("{e}, so its study profile cannot be restored.")
}

/// The listing's `profile_restore_refusal`: `None` when the recording can restore, else the sentence [`GazeDeck::restore_profile_from_recording`] returns, the id checked against `profiles`. Restore also refuses a `<id>.json` that does not load; the listing does not open files.
pub(crate) fn restore_refusal(manifest: &Result<Value, ManifestUnread>, profiles: &[StudyProfile]) -> Option<String> {
    let id = match manifest {
        Ok(v) => match restorable(v) {
            Ok(p) => p.id,
            Err(e) => return Some(e),
        },
        Err(e) => return Some(unrestorable(e)),
    };
    classify(profiles, &id).map(|t| taken_refusal(&id, &t))
}

/// The one rule for "can this recording restore its profile", in fixed order so each gets one sentence: unreadable format or manifest, no profile id or name, unsafe id, no device, unreadable targets, missing tag layouts, detection settings or accuracy threshold, validation surface not recorded, disagreeing devices, then today's profile rules. Runs on every listed recording: never panics, never indexes unchecked.
fn restorable(manifest: &Value) -> Result<StudyProfile, String> {
    FormatVersion::check_manifest(manifest).map_err(|e| e.to_string())?;
    let typed: gazedeck_analysis::recorded_session::Manifest = serde_json::from_value(manifest.clone())
        .map_err(|e| {
            format!("This recording's {MANIFEST_FILE} is not a readable GazeDeck manifest ({e}), so its study profile cannot be restored.")
        })?;
    let profile = typed.profile.as_ref();
    let id = profile.and_then(|p| p.id.as_deref()).map(str::trim).unwrap_or("");
    let name = profile.and_then(|p| p.name.as_deref()).map(str::trim).unwrap_or("");
    if id.is_empty() {
        return Err("This recording names no study profile, so its profile cannot be restored.".into());
    }
    if name.is_empty() {
        return Err("This recording's profile has a blank name, so it names no study and its profile cannot be restored.".into());
    }
    if !is_portable_id(id) {
        return Err(format!(
            "This recording's profile id \"{id}\" is not a safe file name (ASCII letters, digits, '-' or '_', 1 to {MAX_ID_LEN} characters), so its profile cannot be restored."
        ));
    }
    if typed.devices.is_empty() {
        return Err("This recording lists no device, so it records no surfaces to restore a profile from.".into());
    }
    if typed.devices.iter().any(|d| d.validation_targets_norm.is_none()) {
        return Err("This recording's recorded validation targets cannot be read (devices[].validation_targets_norm is malformed), so its profile cannot be restored without dropping them.".into());
    }
    let detection = typed.pipeline.as_ref().and_then(|p| p.live.as_ref()).map(|l| l.detection.clone());
    let mut built: Vec<StudyProfile> = Vec::with_capacity(typed.devices.len());
    for device in &typed.devices {
        let Some(surfaces) = device.recorded_surfaces() else {
            return Err("This recording does not record its surfaces' tag layouts, so its profile cannot be restored.".into());
        };
        let Some(detection) = detection.clone() else {
            return Err("This recording does not record its detection settings, so its profile cannot be restored.".into());
        };
        if device.validation_accuracy_threshold_deg.is_none() {
            return Err("This recording does not record its validation accuracy threshold, so its profile cannot be restored.".into());
        }
        // `recorded_surfaces` put the recorded targets and threshold on the validation surface.
        let count = surfaces.as_slice().len();
        let index = usize::from(device.validation_surface);
        if index >= count {
            return Err(format!(
                "The recorded validation surface {} is not one of this recording's {count} surfaces, so its profile cannot be restored.",
                index + 1
            ));
        }
        built.push(StudyProfile {
            id: id.to_string(),
            name: name.to_string(),
            surfaces,
            detection_config: detection,
            validation_enabled: profile.is_none_or(|p| p.validation_enabled),
            is_locked: true,
            ..StudyProfile::default()
        });
    }
    let first = study_content(&built[0]);
    if built.iter().any(|p| study_content(p) != first) {
        return Err("This recording's devices recorded different surfaces or validation setups, so it is not clear which profile to restore.".into());
    }
    let profile = built.swap_remove(0);
    profile.validate().map_err(|e| {
        format!("The study profile this recording names does not pass today's profile rules ({e}), so it cannot be restored.")
    })?;
    Ok(profile)
}

/// The profile `dir` restores, with what restore must say about it. Blocking.
fn restore_from_dir(dir: &Path) -> Result<(StudyProfile, Vec<String>), String> {
    let manifest = gazedeck_core::recording_format::ManifestFile::read(dir).map_err(|e| match ManifestUnread::of(e) {
        Ok(unread) => unrestorable(&unread),
        Err(format) => format.to_string(),
    })?;
    let profile = restorable(&manifest.value)?;
    let defaults = StudyProfile::default();
    let warnings = vec![format!(
        "The broadcast address is not recorded, so it is set to {}:{}.",
        defaults.bcast_host, defaults.bcast_port
    )];
    Ok((profile, warnings))
}

/// What an import of `profile` writes, under the orchestrator lock. A free filename-safe id is kept. A taken id: the same study (`study_content`) under exactly that id is activated, not duplicated ([`same_study`]); a different study, an id here only in another letter case, or a file that does not load gets a new id, and the warning says why and where the file's recordings list. A second import of the same file re-decides from the profile now on disk.
fn decide_import(store: &ProfileStore, listed: &[StudyProfile], mut profile: StudyProfile) -> Result<(Adopt, Vec<String>), String> {
    let mut warnings = Vec::new();
    let mut skip = Vec::new();
    // Which recordings a study leaves out is decided on each machine; same study keeps the local set (`same_study`).
    profile.excluded.clear();
    if !is_portable_id(&profile.id) {
        profile.id = uuid::Uuid::new_v4().to_string();
    } else {
        match taken(store, listed, &profile.id) {
            None => {}
            Some(Taken::Unreadable) => {
                warnings.push(format!(
                    "A profile file for the id {} is already in the profiles folder but does not load, so the file was added as a new profile.",
                    short(&profile.id)
                ));
                profile.id = uuid::Uuid::new_v4().to_string();
            }
            Some(Taken::CaseOnly(here)) => {
                warnings.push(format!(
                    "The profile '{}' here has the file's id {} in another letter case ({}); ids that differ only in letter case cannot both be saved, so the file was added as a new profile and its recordings list under neither.",
                    here.name, profile.id, here.id
                ));
                skip.push(here.id);
                profile.id = uuid::Uuid::new_v4().to_string();
            }
            Some(Taken::Same(here)) if study_content(&here) == study_content(&profile) => {
                return same_study(store, listed, here, profile);
            }
            Some(Taken::Same(here)) => {
                warnings.push(format!(
                    "The profile '{}' here already has this file's id {}, and its recordings stay with it; the file was added as a new profile. It differs in: {}.",
                    here.name,
                    short(&profile.id),
                    differences(&profile, &here).join("; ")
                ));
                skip.push(here.id);
                profile.id = uuid::Uuid::new_v4().to_string();
            }
        }
    }
    let skip: Vec<&str> = skip.iter().map(String::as_str).collect();
    warnings.extend(same_name_warning(listed, &profile, &skip));
    Ok((Adopt::Save(profile), warnings))
}

/// [`decide_import`] of the same study as `here`, which has the file's id exactly. Its `<id>.json` gets the file's broadcast address and fixation thresholds only when that file loads as the profile with that id. When no file is named for the id (an export copied in by hand) the profile is saved as `<id>.json`, overwriting nothing. When `<id>.json` exists but does not load as it: Err, nothing changes.
fn same_study(store: &ProfileStore, listed: &[StudyProfile], mut here: StudyProfile, file: StudyProfile) -> Result<(Adopt, Vec<String>), String> {
    let address = |p: &StudyProfile| format!("{}:{}", p.bcast_host, p.bcast_port);
    let mut warnings = vec![format!("'{}' was already here; it is now the active profile.", here.name)];
    warnings.extend(same_name_warning(listed, &here, &[]));
    // `activate` resolves ids through `load`: only this file is what a restart finds.
    if store.load(&here.id).is_some_and(|p| p.id == here.id) {
        let mut changed = false;
        // Neither is recorded, so applying the file's changes no recording: a restored profile takes the lab's address and thresholds and keeps the study id. `save` rewrites atomically and keeps the mtime (picker order).
        if address(&here) != address(&file) {
            warnings.push(format!("The file's broadcast address {} was applied (it was {}).", address(&file), address(&here)));
            here.bcast_host = file.bcast_host;
            here.bcast_port = file.bcast_port;
            changed = true;
        }
        if !here.fixations.effectively_equals(&file.fixations) {
            warnings.push(format!("The file's fixation thresholds were applied, replacing the ones here ({:?}); the offline analysis now uses them.", here.fixations));
            here.fixations = file.fixations;
            changed = true;
        }
        return Ok((if changed { Adopt::Save(here) } else { Adopt::Existing(here) }, warnings));
    }
    if !store.has_file(&here.id) {
        warnings.push(format!(
            "It was here only under another file name, so it was saved as {}.json (with the file's broadcast address {} and fixation thresholds) to be found after a restart.",
            here.id,
            address(&file)
        ));
        return Ok((Adopt::Save(file), warnings));
    }
    Err(format!(
        "The profile file {id}.json in the profiles folder does not load as this study, so the file's broadcast address {} and fixation thresholds were not applied and nothing changed; move {id}.json away and import again.",
        address(&file),
        id = here.id
    ))
}

pub(crate) enum Adopt {
    Save(StudyProfile),
    /// Already here: activated as it is.
    Existing(StudyProfile),
}

/// Which client a profile is adopted for: the choice of broadcaster and of remembering is one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AdoptFor {
    /// The operator's choice (GUI create, import, restore): remembered for the next launch, analysis started, broadcaster ensured on the profile's address.
    Gui,
    /// This process only (CLI `profile import`, `profile restore`): never remembered, nothing bound (`record` starts the broadcaster), no analysis (`record` analyses at `end_session`).
    Run,
}

impl GazeDeck {
    /// The one tail of create, import and restore. The profile listing runs first on the blocking pool, outside the lock. Then under one lock: refused while a session is active, `decide` picks what to write from a fresh `load` and that listing, one small save, the profile becomes active and, for [`AdoptFor::Gui`], remembered. Then, for Gui, the profile's stale recordings are analysed. A session start racing an import either refuses it before anything is written or starts after the swap, never between.
    pub(crate) async fn adopt_profile(
        &self,
        verb: &str,
        adopt_for: AdoptFor,
        decide: impl FnOnce(&ProfileStore, &[StudyProfile]) -> Result<(Adopt, Vec<String>), String>,
    ) -> Result<ProfileChoice, String> {
        let store = self.profile_store();
        let listed = crate::blocking::run("listing the profiles", move || store.list()).await?;
        let store = self.profile_store();
        let choice = {
            let mut orch = self.orchestrator();
            if orch.is_session_active() {
                return Err(format!("Cannot {verb} a profile while a session is active."));
            }
            let (adopt, mut warnings) = decide(&store, &listed)?;
            let profile = match adopt {
                Adopt::Save(p) => {
                    store.save(&p)?;
                    p
                }
                Adopt::Existing(p) => p,
            };
            orch.active_profile = Some(profile.clone());
            orch.profile_problem = None;
            if adopt_for == AdoptFor::Gui {
                warnings.extend(crate::study_profile::remember(&mut orch, &profile));
            }
            ProfileChoice { warning: (!warnings.is_empty()).then(|| warnings.join(" ")), profile }
        };
        log("INFO", format!("Profile {verb}: {}", choice.profile.name));
        if adopt_for == AdoptFor::Gui {
            self.start_auto_analysis(&choice.profile.id);
            // A taken port is reported, not a reason to refuse the profile.
            if let Err(e) = self.ensure_broadcaster().await {
                log("WARN", format!("Broadcaster: {e}"));
            }
        }
        Ok(choice)
    }

    /// Imports a profile file's text (the GUI's JSON import), keeping its id when it is a safe file name no profile here has, so recordings made under it elsewhere list under it here. Migrated to today's shape; when no surface carries validation targets, the first gets the tag-aware default pattern. A taken id: see [`decide_import`]. Becomes the active profile, remembered (as [`GazeDeck::create_profile`]).
    ///
    /// # Errors
    ///
    /// While a session is active (nothing written), when the text is not a study profile, fails [`crate::profile_check::check_profile`] (its first sentence; nothing written), when the same study is here only under a copied file while `<id>.json` does not load as it (nothing written), or the write fails.
    pub async fn import_profile(&self, json: &str) -> Result<ProfileChoice, String> {
        self.import(json, AdoptFor::Gui).await
    }

    /// [`GazeDeck::import_profile`] for a script (CLI `profile import`): saved and active for this process, never remembered.
    ///
    /// # Errors
    ///
    /// As [`GazeDeck::import_profile`].
    pub async fn import_profile_for_run(&self, json: &str) -> Result<ProfileChoice, String> {
        self.import(json, AdoptFor::Run).await
    }

    async fn import(&self, json: &str, adopt_for: AdoptFor) -> Result<ProfileChoice, String> {
        let value: Value = serde_json::from_str(json).map_err(|e| format!("The file is not valid JSON: {e}"))?;
        let mut profile: StudyProfile = serde_json::from_value(crate::profile_check::normalized(value.clone()))
            .map_err(|_| crate::profile_check::check_profile(json).problems[0].sentence.clone())?;
        profile.is_locked = true;
        if profile.validation_enabled && profile.surfaces.validation_surface().is_none() {
            let mut list = profile.surfaces.as_slice().to_vec();
            if let Some(first) = list.first_mut() {
                first.validation_targets = Self::default_validation_targets(
                    first.width_mm,
                    first.height_mm,
                    Some(first.tag_layouts.clone()),
                    None,
                );
            }
            profile.surfaces = SurfaceSet::new(list);
        }
        crate::profile_check::check_new_profile(&profile)?;
        self.adopt_profile("import", adopt_for, move |store, listed| decide_import(store, listed, profile)).await
    }

    /// Rebuilds the study profile a recording ran under from its own files (the GUI's "Restore profile"), saves it under the recorded id, makes it active, remembered. See [`restorable`]; the warning says what took a default and names a same-name profile of another id.
    ///
    /// # Errors
    ///
    /// The refusal sentence the listing carries, a profile here with the id (any letter case), a session in progress, or a failed write. A refusal writes nothing.
    pub async fn restore_profile_from_recording(&self, dir: PathBuf) -> Result<ProfileChoice, String> {
        self.restore_profile(dir, AdoptFor::Gui).await
    }

    /// [`GazeDeck::restore_profile_from_recording`] for a script (CLI `profile restore`): saved and active for this process, never remembered.
    ///
    /// # Errors
    ///
    /// As [`GazeDeck::restore_profile_from_recording`].
    pub async fn restore_profile_for_run(&self, dir: PathBuf) -> Result<ProfileChoice, String> {
        self.restore_profile(dir, AdoptFor::Run).await
    }

    async fn restore_profile(&self, dir: PathBuf, adopt_for: AdoptFor) -> Result<ProfileChoice, String> {
        if self.orchestrator().is_session_active() {
            return Err("Cannot restore a profile while a session is active.".into());
        }
        let (profile, mut warnings) =
            crate::blocking::run("reading the recording's profile", move || restore_from_dir(&dir)).await??;
        self.adopt_profile("restore", adopt_for, move |store, listed| {
            if let Some(t) = taken(store, listed, &profile.id) {
                return Err(taken_refusal(&profile.id, &t));
            }
            warnings.extend(same_name_warning(listed, &profile, &[]));
            Ok((Adopt::Save(profile), warnings))
        })
        .await
    }

    /// Writes the profile with this id to `<config dir>/profile-exports/<name slug>-<first 8 of id>.json` (full id when that file holds another profile) and returns the profile and the path. The file is the profile as stored; [`GazeDeck::import_profile`] of it elsewhere keeps the id.
    ///
    /// # Errors
    ///
    /// When no profile has the id (nothing written), or the write fails.
    pub async fn export_profile(&self, id: &str) -> Result<(StudyProfile, PathBuf), String> {
        // A read: no orchestrator lock, so a session start or profile save in progress does not hold it up.
        let (store, dir, id) = (self.profile_store(), self.config_dir().join(EXPORTS_DIR), id.to_string());
        crate::blocking::run("exporting the profile", move || {
            let profile = store.load(&id).ok_or_else(|| format!("No profile has the id {id}."))?;
            let slug = |s: &str| gazedeck_core::recording_format::device_label_slug(s);
            let name = match slug(profile.name.trim()) {
                s if s.trim_matches(|c: char| c == '-' || c == '.').is_empty() => "profile".to_string(),
                s => s,
            };
            let json = serde_json::to_string_pretty(&profile).map_err(|e| format!("Cannot write the profile: {e}"))?;
            std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
            let mut path = dir.join(format!("{name}-{}.json", slug(&short(&profile.id))));
            let holds_other = |p: &Path| {
                std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_some_and(|v| {
                    v.get("id").and_then(Value::as_str) != Some(profile.id.as_str())
                })
            };
            if holds_other(&path) {
                path = dir.join(format!("{name}-{}.json", slug(&profile.id)));
            }
            gazedeck_core::recording_format::write_atomically(&path, json.as_bytes())
                .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
            Ok((profile, path))
        })
        .await?
    }

    /// Selects an exported profile file in the host's file manager. Only a file directly in `<config dir>/profile-exports` is shown (the sessions folder rule is not widened). Canonicalised and launched on the blocking pool.
    ///
    /// # Errors
    ///
    /// When `path` is not an existing file whose canonical parent is the exports folder (nothing launched), or the file manager cannot be launched.
    pub async fn reveal_profile_export(&self, path: PathBuf) -> Result<(), String> {
        let exports = self.config_dir().join(EXPORTS_DIR);
        crate::blocking::run("showing the exported profile", move || {
            let refused = || format!("{} is not an exported profile file, so it is not shown.", path.display());
            let file = std::fs::canonicalize(&path).map_err(|_| refused())?;
            let folder = std::fs::canonicalize(&exports).map_err(|_| refused())?;
            if !file.is_file() || file.parent() != Some(folder.as_path()) {
                return Err(refused());
            }
            // The caller's spelling, not the verbatim canonical form explorer misreads.
            crate::offline::reveal_file(&path)
        })
        .await?
    }
}

#[path = "profile_transfer_tests.rs"]
#[cfg(test)]
pub(crate) mod tests;
