//! `GazeDeck` methods over finished recordings: this folder's free functions bound to settings.

use std::path::PathBuf;
use gazedeck_core::recording_format::{ManifestFile, ManifestFileError};
use crate::GazeDeck;
use super::*;
use super::listing::*;

/// A missing folder keys by its raw path: `Path` equality and hash skip `.` components, so `m` and `m/.` still match.
fn canonical(p: &std::path::Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// `path` as the sessions listing names it (a CLI path may be relative, differ in case or carry `\\?\`); outside the sessions folder as given.
fn listing_form(sessions: &std::path::Path, path: &std::path::Path) -> PathBuf {
    let real = canonical(path);
    let listed = real.file_name().map(|n| sessions.join(n));
    listed.filter(|l| canonical(l) == real).unwrap_or_else(|| path.to_path_buf())
}

/// Before a bundle writes anything: the study's exclusions it must name, sent ([`sent_exclusions`], which refuses) and beside ([`exclusions_beside`]).
fn study_exclusions(config_dir: &std::path::Path, paths: &[PathBuf], include_excluded: bool) -> Result<Vec<ExcludedRecording>, String> {
    let sent = sent_exclusions(config_dir, paths, include_excluded)?;
    let beside = exclusions_beside(paths, &sent.sessions, &sent.profiles);
    Ok(sent.excluded.into_iter().chain(beside).collect())
}

/// The sent recordings as [`sent_exclusions`] read them.
struct SentRecordings {
    /// Session ids of the sent folders.
    sessions: std::collections::HashSet<String>,
    /// Profile id -> that profile from this machine's store (`None`: not here, excludes nothing).
    profiles: std::collections::HashMap<String, Option<crate::config::StudyProfile>>,
    /// Sent recordings their profile excludes (only with `include_excluded`; else refused).
    excluded: Vec<ExcludedRecording>,
}

/// Refuses two folders holding one recording (one `session_id`, both folders named), and, unless `include_excluded`, every sent recording its profile excludes, each named as given beside its participant; with it, returns those as the study's exclusions, path as given.
/// Profiles resolve as [`recording_fixations`] does: by the manifest's id from this machine's store; a profile not here excludes nothing. An unreadable manifest is the export's to refuse.
fn sent_exclusions(config_dir: &std::path::Path, paths: &[PathBuf], include_excluded: bool) -> Result<SentRecordings, String> {
    let store = crate::profile_store_at(config_dir);
    let mut seen: std::collections::HashMap<String, (PathBuf, &PathBuf)> = std::collections::HashMap::new();
    let mut profiles: std::collections::HashMap<String, Option<crate::config::StudyProfile>> = std::collections::HashMap::new();
    let mut refused = Vec::new();
    let mut sent = Vec::new();
    for dir in paths {
        // Any format: the exclusion is the listing's decision.
        let Some(identity) = listed_identity(dir) else { continue };
        let session = identity.session_id.as_str();
        let key = canonical(dir);
        match seen.get(session) {
            Some((other, given)) if *other != key => {
                return Err(format!(
                    "{} and {} hold one recording (session id {session}): move one folder out of the sessions folder and export again, or the bundle carries its participant twice.",
                    given.display(),
                    dir.display()
                ));
            }
            Some(_) => continue,
            None => {
                seen.insert(session.to_owned(), (key, dir));
            }
        }
        let Some(id) = identity.profile_id.as_deref() else { continue };
        let profile = profiles.entry(id.to_owned()).or_insert_with(|| store.load(id));
        if profile.as_ref().is_some_and(|p| p.excluded.iter().any(|s| s == session)) {
            if include_excluded {
                sent.push(excluded_entry(dir.clone(), &identity, id));
            } else {
                refused.push(format!("{} ({})", identity.name, dir.display()));
            }
        }
    }
    if !refused.is_empty() {
        return Err(format!(
            "Excluded from their study: {}. Tick them in Analyse, or pass --include-excluded to the CLI export, to include them; nothing was written.",
            refused.join(", ")
        ));
    }
    Ok(SentRecordings { sessions: seen.into_keys().collect(), profiles, excluded: sent })
}

/// The unsent recordings a sent recording's profile excludes, found one level inside each sent folder's parent (the sessions folder), under that profile: the bundle names its own study's. An excluded id with no folder there (deleted, or never beside) is not listed; of several folders holding it, the one the recorder named wins over a copy.
fn exclusions_beside(
    paths: &[PathBuf],
    sent: &std::collections::HashSet<String>,
    profiles: &std::collections::HashMap<String, Option<crate::config::StudyProfile>>,
) -> Vec<ExcludedRecording> {
    // Session id -> ids of the profiles excluding it.
    let mut wanted: std::collections::HashMap<&str, Vec<&str>> = std::collections::HashMap::new();
    for (id, profile) in profiles {
        for s in profile.iter().flat_map(|p| &p.excluded).filter(|s| !sent.contains(s.as_str())) {
            wanted.entry(s.as_str()).or_default().push(id.as_str());
        }
    }
    if wanted.is_empty() {
        return Vec::new();
    }
    // Every given path, an unreadable one too: its sessions folder may hold the exclusions. Canonical first: a bare folder name has an empty parent.
    let parents: std::collections::BTreeSet<PathBuf> = paths.iter().filter_map(|p| canonical(p).parent().map(std::path::Path::to_path_buf)).collect();
    let mut found: Vec<(bool, String, ExcludedRecording, String)> = Vec::new();
    for entry in parents.iter().filter_map(|p| std::fs::read_dir(p).ok()).flatten().flatten() {
        let dir = entry.path();
        // Any format: the exclusion is the listing's decision.
        let Some(identity) = listed_identity(&dir) else { continue };
        let session = identity.session_id.as_str();
        let Some(owners) = wanted.get(session) else { continue };
        // A copy under another profile is not that profile's exclusion.
        let Some(id) = identity.profile_id.as_deref().filter(|id| owners.contains(id)) else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        // The recorder ends a folder name with the session id's first 8 characters; a backup copy's name rarely keeps that end.
        let copy = !(name == session || session.get(..8).is_some_and(|s| name.ends_with(s)));
        found.push((copy, name, excluded_entry(dir, &identity, id), session.to_owned()));
    }
    found.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)).then_with(|| a.2.path.cmp(&b.2.path)));
    let mut listed = std::collections::HashSet::new();
    found.into_iter().filter(|(_, _, e, s)| listed.insert((s.clone(), e.profile_id.clone()))).map(|(_, _, e, _)| e).collect()
}

/// One exclusion entry, participants as the listing identity names them.
fn excluded_entry(path: PathBuf, identity: &ListedIdentity, profile_id: &str) -> ExcludedRecording {
    ExcludedRecording { path, participants: identity.participants.clone(), profile_id: profile_id.to_owned() }
}

/// The id and thresholds of the profile a recording was made under.
fn recording_fixations(config_dir: &std::path::Path, dir: &std::path::Path) -> Result<(String, gazedeck_analysis::fixations::OfflineFixationConfig), String> {
    let manifest = match ManifestFile::read(dir) {
        Ok(m) => m.value,
        // The format refusal first: it is the recording's real answer, whatever its profile.
        Err(ManifestFileError::Format(r)) => return Err(r.to_string()),
        // Folder-free: the CLI row and the GUI row already name it.
        Err(_) => return Err("its manifest.json cannot be read, so its fixation thresholds are unknown".into()),
    };
    let id = manifest_profile_id(&manifest)
        .map(String::from)
        .ok_or("the recording names no profile, so its fixation thresholds are unknown")?;
    let config = super::auto_analysis::profile_fixations(config_dir, &id)?;
    Ok((id, config))
}

/// A profile's recordings as the start check reads them: `StartFacts::recorded_labels` and `other_format`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecordedForStart {
    pub labels: Vec<String>,
    pub other_format: Vec<String>,
}

/// Shown verbatim by the GUI's toasts.
const LIVE_SESSION_REFUSAL: &str = "Not available during a session: it would slow live tracking. Stop the session first.";

impl GazeDeck {
    #[must_use]
    pub fn sessions_dir(&self) -> PathBuf {
        self.orchestrator().settings.sessions_dir()
    }

    /// Every recording, newest first.
    ///
    /// # Errors
    ///
    /// The sessions directory exists but cannot be read, or the read panicked.
    pub async fn recorded_sessions(&self) -> Result<Vec<RecordedSessionInfo>, String> {
        let dir = self.sessions_dir();
        let store = self.profile_store();
        crate::blocking::run("reading the recordings", move || recorded_sessions(&dir, &store.list())).await?
    }

    /// What the CLI start check reads of `profile_id`'s recordings (taken-name and other-format warnings); none when the listing fails or outlasts [`Self::FREE_DISK_BOUND`].
    /// A listing never blocks Start: losing it drops only those warnings.
    /// GUI does not call this: it passes `check_start` the same from its own listing (same [`Self::recorded_sessions`], same `profile_id` filter).
    pub async fn start_recordings(&self, profile_id: Option<String>) -> RecordedForStart {
        Self::bounded_read("recordings listing", self.recorded_for_start(profile_id)).await.unwrap_or_default()
    }

    /// Labels and other-format recordings of `profile_id`. Reads no journal: one stalled journal would hold [`Self::start_recordings`] to its bound.
    ///
    /// # Errors
    ///
    /// The sessions directory exists but cannot be read, or the read panicked.
    pub(crate) async fn recorded_for_start(&self, profile_id: Option<String>) -> Result<RecordedForStart, String> {
        let dir = self.sessions_dir();
        let store = self.profile_store();
        let listed = crate::blocking::run("reading the recordings", move || recorded_sessions_without_journals(&dir, &store.list())).await??;
        let mine: Vec<_> = listed.into_iter().filter(|s| s.profile_id == profile_id).collect();
        Ok(RecordedForStart {
            other_format: mine.iter().filter(|s| s.counts_at_start).filter_map(|s| s.other_format.clone()).collect(),
            labels: mine.into_iter().filter_map(|s| s.label).collect(),
        })
    }

    /// Show one recording's folder, or a folder inside it, in the file manager. Refuses the
    /// shared sessions folder, anything outside it, and a missing folder (never created:
    /// it would be listed as a recording). Blocking pool: canonicalising a synced folder can stall.
    ///
    /// Tests: only unit tests in `app/src` may call this on an existing folder (their
    /// launcher records); elsewhere it would start a file manager.
    ///
    /// # Errors
    ///
    /// Path empty, missing, a file or unreadable; the sessions folder or outside it;
    /// sessions folder unreadable; file manager launch failed.
    pub async fn open_recording_folder(&self, path: PathBuf) -> Result<(), String> {
        let root = self.sessions_dir();
        let check_and_launch = move || {
            checked_folder(&root, &path, &SESSIONS_ROOT)?;
            launch(&path)
        };
        crate::blocking::run("opening the folder", check_and_launch).await?
    }

    /// Classify fixations with the operator's saved thresholds.
    ///
    /// # Errors
    ///
    /// A session is live, the recording is unreadable, or the task panicked.
    pub async fn compute_session_fixations(
        &self,
        path: PathBuf,
    ) -> Result<FixationsRunSummary, String> {
        self.refuse_while_live()?;
        // The recording's own profile: a missing one refuses, a reference run would silently stand in.
        let (profile_id, config) = recording_fixations(&self.config_dir, &path)?;
        let summary = compute_fixations(path.clone(), config).await?;
        if let Some(revision) = summary.set_aside_revision {
            let sessions = self.sessions_dir();
            // Fixations are written: a panic here must not turn success into Err.
            let fallback = path.clone();
            let listed = crate::blocking::run("reading the recording path", move || listing_form(&sessions, &path))
                .await
                .unwrap_or(fallback);
            // Another profile's recording is not in the current run's line.
            self.auto_analysis.note_set_aside(&self.events, Some(&profile_id), &listed, revision);
        }
        Ok(summary)
    }

    /// Decompose delivery latency.
    ///
    /// # Errors
    ///
    /// A session is live, the recording is unreadable, or the task panicked.
    pub async fn compute_session_delivery(
        &self,
        path: PathBuf,
    ) -> Result<DeliveryRunSummary, String> {
        self.refuse_while_live()?;
        compute_delivery(path).await
    }

    /// Write glassesTools "Generic" recordings, one folder per device, for gazeMapper.
    /// `out` defaults to `export/` inside the recording.
    ///
    /// # Errors
    ///
    /// A session is live, the recording is already being exported or unreadable, or the task panicked.
    pub(crate) async fn export_session_for_gazemapper(
        &self,
        path: PathBuf,
        out: Option<PathBuf>,
    ) -> Result<ExportRunSummary, String> {
        self.refuse_while_live()?;
        let key = crate::blocking::run("reading the recording path", {
            let p = path.clone();
            move || canonical(&p)
        })
        .await?;
        if !self.orchestrator().exports_in_flight.insert(key.clone()) {
            return Err("This recording is already being exported.".into());
        }
        struct InFlight<'a>(&'a GazeDeck, PathBuf);
        impl Drop for InFlight<'_> {
            fn drop(&mut self) {
                self.0.orchestrator().exports_in_flight.remove(&self.1);
            }
        }
        let _in_flight = InFlight(self, key);
        export_for_gazemapper(path, out).await
    }

    /// gazeMapper export of several recordings, tallied once for every client: a folder listed
    /// twice (same canonical path) is exported once; one `export:gazemapper` event per recording.
    ///
    /// # Errors
    ///
    /// A session is live (nothing written), or the task panicked.
    pub async fn export_recordings_for_gazemapper(
        &self,
        paths: Vec<PathBuf>,
        out: Option<PathBuf>,
    ) -> Result<MapperRunSummary, String> {
        self.refuse_while_live()?;
        let distinct = crate::blocking::run("reading the recording paths", move || {
            let mut seen = std::collections::HashSet::new();
            paths.into_iter().filter(|p| seen.insert(canonical(p))).collect::<Vec<_>>()
        })
        .await?;
        let total = u32::try_from(distinct.len()).unwrap_or(u32::MAX);
        let mut summary = MapperRunSummary { total, ..MapperRunSummary::default() };
        for (done, path) in (1..).zip(distinct) {
            let session = path.display().to_string();
            let result = self.export_session_for_gazemapper(path, out.clone()).await;
            summary.add(&session, &result);
            let (devices, error) = match result {
                Ok(run) => (run.devices, None),
                Err(e) => (Vec::new(), Some(e)),
            };
            self.emit(crate::AppEvent::MapperExport(MapperExportStep { done, total, session, devices, error }));
        }
        Ok(summary)
    }

    /// The recordings of the profile `wanted` names (id or exact name) that `sel` keeps, from the sessions folder's listing ([`select_study`]).
    /// Read only: activates nothing, remembers nothing, binds nothing.
    ///
    /// # Errors
    ///
    /// No such profile, a name two profiles share, an unreadable sessions folder, nothing selected, or the task panicked.
    pub async fn study_recordings(&self, wanted: String, sel: StudySelection) -> Result<Vec<PathBuf>, String> {
        let store = self.profile_store();
        let dir = self.sessions_dir();
        crate::blocking::run("selecting the study's recordings", move || {
            let profile = crate::study_profile::find_profile(&store, &wanted)?;
            // A missing sessions folder lists nothing: the empty refusal names it.
            let listed = if dir.exists() { recorded_sessions_without_journals(&dir, &store.list())? } else { Vec::new() };
            select_study(&listed, &profile, sel, &dir)
        })
        .await?
    }

    /// `<log folder>/`[`EXPORTS_DIR`]: study bundles go here, outside the sessions folder.
    fn exports_root(&self) -> PathBuf {
        self.orchestrator().settings.log_folder.join(EXPORTS_DIR)
    }

    /// One GazePlotter bundle for a study's recordings, judged against the saved thresholds. `study` `None`: named after their profile.
    /// `include_excluded` (CLI `--include-excluded` only): recordings their profile excludes are exported too, else refused.
    ///
    /// # Errors
    ///
    /// A session is live, a recording is excluded or given twice under two folders, no recording has current fixations, the bundle cannot be written, or the task panicked.
    pub async fn export_study_for_gazeplotter(&self, paths: Vec<PathBuf>, study: Option<String>, include_excluded: bool) -> Result<StudyExportSummary, String> {
        self.refuse_while_live()?;
        let config_dir = self.config_dir.clone();
        let root = self.exports_root();
        let sink = self.sink();
        let total = u32::try_from(paths.len()).unwrap_or(u32::MAX);
        crate::blocking::run("exporting the study", move || {
            let excluded = study_exclusions(&config_dir, &paths, include_excluded)?;
            export_study_for_gazeplotter(&paths, &excluded, study.as_deref(), &root, &|dir| recording_fixations(&config_dir, dir).ok().map(|(_, c)| c), &|done| {
                sink(crate::AppEvent::StudyExport(StudyExportStep { done, total }));
            })
        })
        .await?
    }

    /// Show a study bundle in the file manager: only a folder inside [`EXPORTS_DIR`]. Refuses
    /// the exports folder itself, anything outside it, and a missing folder (never created).
    ///
    /// Tests: only unit tests in `app/src` may call this on an existing folder (their
    /// launcher records); elsewhere it would start a file manager.
    ///
    /// # Errors
    ///
    /// Path empty, missing, a file or unreadable; the exports folder or outside it;
    /// exports folder missing or unreadable; file manager launch failed.
    pub async fn open_export_folder(&self, path: PathBuf) -> Result<(), String> {
        let root = self.exports_root();
        crate::blocking::run("opening the folder", move || {
            checked_folder(&root, &path, &EXPORTS_ROOT)?;
            launch(&path)
        })
        .await?
    }

    /// Offline jobs compete with live detection for CPU: none starts while a session is live
    /// (a job already running at Start finishes).
    fn refuse_while_live(&self) -> Result<(), String> {
        if self.orchestrator().is_session_active() {
            return Err(LIVE_SESSION_REFUSAL.into());
        }
        Ok(())
    }

    /// After a batch over the `paths` it reached: which readable recordings share a
    /// participant, and which could not be compared (a panicked read compares none).
    pub async fn name_shared_participants(&self, paths: Vec<PathBuf>) -> super::SharedParticipants {
        crate::blocking::run("comparing the participants", move || super::shared_participants::shared_participants(&paths))
            .await
            .unwrap_or_else(|e| super::SharedParticipants {
                shared: None,
                not_compared: Some(format!("Could not compare the recordings' participants: {e}")),
            })
    }

    /// Existing analysis reports judged against current thresholds; with unreadable
    /// settings.json none is judged.
    ///
    /// # Errors
    ///
    /// The read panicked.
    pub async fn sessions_analysis_status(&self, paths: Vec<String>) -> Result<Vec<SessionAnalysisStatus>, String> {
        let config_dir = self.config_dir.clone();
        crate::blocking::run("reading the analysis status", move || {
            analysis_status(paths, &|dir| recording_fixations(&config_dir, dir).ok().map(|(_, c)| c))
        })
        .await
    }

    /// Latency percentiles.
    ///
    /// # Errors
    ///
    /// The report exists but cannot be parsed.
    pub async fn get_session_delivery_detail(&self, path: PathBuf) -> Result<Option<DeliveryDetail>, String> {
        crate::blocking::run("reading the delivery report", move || read_delivery_detail(&path)).await?
    }

    /// Every validation episode scored; empty when the session ran none.
    ///
    /// # Errors
    ///
    /// The read panicked.
    pub async fn get_session_validation_episodes(&self, path: PathBuf) -> Result<Vec<ValidationEpisodeSummary>, String> {
        crate::blocking::run("reading the validation episodes", move || read_validation_episodes(&path)).await
    }
}
