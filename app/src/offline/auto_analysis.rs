//! `AutoAnalysis`: the one policy that computes fixations and delivery latency for every recording of a profile, no client action.
//! Triggered by the app layer (session close, profile switch, launch or Analyse opening, threshold save); never runs during a session, this process or another, nor over a folder still being copied in.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gazedeck_analysis::fixations::OfflineFixationConfig;
use serde::Serialize;

use super::delivery::{compute_delivery, DeliveryRunSummary};
use super::fixations::{compute_fixations, read_fixations_status, FixationsRunSummary};
use crate::orchestrator::Orchestrator;
use crate::{AppEvent, EventSink, GazeDeck};

/// A recording whose files were written or created this recently is being written by another process or copied in.
/// Shorter under lib tests: their waits sleep real time. Prod values run only in the bin `record_end_*` tests (lib built without cfg(test)).
pub(super) const GROWING: Duration = if cfg!(test) { Duration::from_millis(1500) } else { Duration::from_secs(5) };
/// Poll of the other process's recording while a run waits for it.
pub(super) const FOREIGN_POLL: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_millis(1500) };
// A growing folder stays young across the polls that compare its writes, a missed append included.
const _: () = assert!(GROWING.as_millis() > 3 * FOREIGN_POLL.as_millis());

/// What a client shows: the run of the active profile only.
#[derive(Debug, Clone, Default, Serialize, specta::Type)]
pub struct AnalysisRun {
    pub profile_id: String,
    /// Recordings this run computes (stale, not a known failure).
    pub total: usize,
    pub done: usize,
    /// The recording in flight.
    pub computing: Option<String>,
    /// Kept until the profile's thresholds change or the process ends.
    pub failures: Vec<RunFailure>,
    /// No step is running or queued behind a session: the run returned.
    pub finished: bool,
    /// Folder of another process's recording in progress that this run waits for to stop.
    pub waiting_for: Option<String>,
    /// One per recording whose fixations were recomputed under this build's rules, the earlier kept as `fixations.rev<N>.csv`. Kept across runs of the profile until the process ends: a later run finds those current.
    pub set_aside: Vec<SetAside>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct SetAside {
    /// The recording folder as listed.
    pub path: String,
    /// Rules revision of the earlier fixations.
    pub revision: u32,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct RunFailure {
    pub path: String,
    /// `fixations` or `delivery`.
    pub kind: String,
    pub error: String,
}

/// One recording a run computed, the shape of a CLI `analyse` row.
#[derive(Debug, Clone)]
pub struct AnalysedRecording {
    pub path: PathBuf,
    pub fixations: Option<Result<FixationsRunSummary, String>>,
    pub delivery: Option<Result<DeliveryRunSummary, String>>,
}

struct KnownFailure {
    profile_id: String,
    config: OfflineFixationConfig,
    kind: &'static str,
    error: String,
    /// The folder's [`newest_write`] when it failed: a folder written since (a copy that finished) is planned again.
    wrote: Option<SystemTime>,
}

pub struct AutoAnalysis {
    generation: AtomicU64,
    /// Highest generation whose run has exited; `settled` waits on it.
    finished: tokio::sync::watch::Sender<u64>,
    /// One run at a time: no two writers of one recording in this process.
    run_lock: tokio::sync::Mutex<()>,
    /// Tagged with the generation owning it: a superseded run never writes into a newer run's state.
    /// Written only by `send_modify`/`send_if_modified`: `send` stores nothing while no one subscribes.
    state: tokio::sync::watch::Sender<(u64, AnalysisRun)>,
    /// Held across change and emit: events reach the client in the order the state changed.
    emit: parking_lot::Mutex<()>,
    /// Held across a start's idle check and generation bump: two opens back to back start one run.
    start: parking_lot::Mutex<()>,
    failed: parking_lot::Mutex<HashMap<PathBuf, KnownFailure>>,
    computed: parking_lot::Mutex<(u64, Vec<AnalysedRecording>)>,
}

impl Default for AutoAnalysis {
    fn default() -> Self {
        Self {
            generation: AtomicU64::new(0),
            finished: tokio::sync::watch::channel(0).0,
            run_lock: tokio::sync::Mutex::new(()),
            state: tokio::sync::watch::channel((0, AnalysisRun { finished: true, ..AnalysisRun::default() })).0,
            emit: parking_lot::Mutex::new(()),
            start: parking_lot::Mutex::new(()),
            failed: parking_lot::Mutex::new(HashMap::new()),
            computed: parking_lot::Mutex::new((0, Vec::new())),
        }
    }
}

/// What a spawned run needs, without `GazeDeck` (not `Arc`-held by every client).
#[derive(Clone)]
struct Ctx {
    orchestrator: Arc<parking_lot::Mutex<Orchestrator>>,
    events: EventSink,
    config_dir: PathBuf,
    auto: Arc<AutoAnalysis>,
}

impl Ctx {
    fn superseded(&self, generation: u64) -> bool {
        self.auto.generation.load(Ordering::SeqCst) != generation
    }

    /// Applies only while `generation` owns the state, checked under its lock.
    fn publish(&self, generation: u64, change: impl FnOnce(&mut AnalysisRun)) {
        self.auto.apply(&self.events, |state| {
            if state.0 != generation {
                return false;
            }
            change(&mut state.1);
            true
        });
    }
}

/// Publishes the final state on every exit of a run (return, supersede, panic).
struct Exit {
    ctx: Ctx,
    generation: u64,
}

impl Drop for Exit {
    fn drop(&mut self) {
        self.ctx.publish(self.generation, |s| {
            s.computing = None;
            s.waiting_for = None;
            s.finished = true;
        });
        let generation = self.generation;
        self.ctx.auto.finished.send_if_modified(|g| {
            let newer = generation > *g;
            if newer {
                *g = generation;
            }
            newer
        });
    }
}

impl AutoAnalysis {
    /// Shown whichever run owns the state (a superseded run's set-aside too: the next run finds it current), never under another profile; `None`: any.
    /// A folder set aside again replaces its entry; `path` in the listing's form (`Path` equality ignores a trailing separator).
    pub(super) fn note_set_aside(&self, events: &EventSink, profile_id: Option<&str>, path: &Path, revision: u32) {
        self.apply(events, |state| {
            if profile_id.is_some_and(|id| id != state.1.profile_id) {
                return false;
            }
            let entry = SetAside { path: path.display().to_string(), revision };
            match state.1.set_aside.iter_mut().find(|s| Path::new(&s.path) == path) {
                Some(s) => *s = entry,
                None => state.1.set_aside.push(entry),
            }
            true
        });
    }

    /// `change` returns whether it changed the state; only then the new state is emitted, in change order.
    /// The sink runs under `emit`: it must not block or re-enter `AutoAnalysis` (deadlock).
    fn apply(&self, events: &EventSink, change: impl FnOnce(&mut (u64, AnalysisRun)) -> bool) {
        let _order = self.emit.lock();
        let mut snapshot = None;
        self.state.send_if_modified(|state| {
            let changed = change(state);
            if changed {
                snapshot = Some(state.1.clone());
            }
            changed
        });
        if let Some(s) = snapshot {
            events(AppEvent::AnalysisRun(s));
        }
    }
}

/// A profile's thresholds from its file.
///
/// # Errors
///
/// No profile with the id is on this machine.
pub fn profile_fixations(config_dir: &Path, profile_id: &str) -> Result<OfflineFixationConfig, String> {
    crate::profile_store_at(config_dir)
        .load(profile_id)
        .map(|p| p.fixations)
        .ok_or_else(|| format!("profile {profile_id} is not on this machine, so its fixation thresholds are unknown"))
}

impl GazeDeck {
    fn auto_ctx(&self) -> Ctx {
        Ctx {
            orchestrator: self.orchestrator.clone(),
            events: self.events.clone(),
            config_dir: self.config_dir.clone(),
            auto: self.auto_analysis.clone(),
        }
    }

    /// The run state a client shows now.
    #[must_use]
    pub fn analysis_run(&self) -> AnalysisRun {
        self.auto_analysis.state.borrow().1.clone()
    }

    /// A threshold save: failures of the profile under other thresholds are no longer known, so no client shows them while the run retries.
    pub(crate) fn forget_failures_unlike(&self, profile_id: &str, config: &OfflineFixationConfig) {
        self.auto_analysis.failed.lock().retain(|_, k| k.profile_id != profile_id || k.config.effectively_equals(config));
    }

    /// Client launch or Analyse opening: computes what the active profile's recordings lack, recordings copied in since included.
    /// A run of that profile in flight keeps going (no replan). None during a session: its Stop starts the run.
    pub fn open_analysis(&self) {
        let id = {
            let orch = self.orchestrator();
            if orch.is_session_active() {
                return;
            }
            orch.active_profile.as_ref().map(|p| p.id.clone())
        };
        if let Some(id) = id {
            self.start_run(&id, true);
        }
    }

    /// Latest wins: a run in flight finishes its recording, then yields to this one. Needs a Tokio runtime; none, no run.
    pub(crate) fn start_auto_analysis(&self, profile_id: &str) {
        self.start_run(profile_id, false);
    }

    /// `only_if_idle`: no new run while one of the profile is unfinished.
    fn start_run(&self, profile_id: &str, only_if_idle: bool) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else { return };
        let auto = self.auto_analysis.clone();
        let _start = auto.start.lock();
        let ctx = self.auto_ctx();
        if only_if_idle {
            let state = ctx.auto.state.borrow();
            if state.1.profile_id == profile_id && !state.1.finished {
                return;
            }
        }
        let generation = ctx.auto.generation.fetch_add(1, Ordering::SeqCst) + 1;
        {
            let mut computed = ctx.auto.computed.lock();
            if generation > computed.0 {
                *computed = (generation, Vec::new());
            }
        }
        // Under unchanged thresholds a known failure is skipped by `plan`: shown from the start, also while this run queues.
        let known = known_failures(&ctx.auto, profile_id, None);
        // Two triggers racing: the older never takes the state back. Generation and reset in one change: no subscriber sees the new generation with the old run's `waiting_for`.
        ctx.auto.apply(&ctx.events, |state| {
            let newer = generation > state.0;
            if newer {
                let set_aside = if state.1.profile_id == profile_id { std::mem::take(&mut state.1.set_aside) } else { Vec::new() };
                *state = (generation, AnalysisRun { profile_id: profile_id.to_owned(), failures: known, set_aside, ..AnalysisRun::default() });
            }
            newer
        });
        let id = profile_id.to_owned();
        handle.spawn(async move {
            run(ctx, id, generation).await;
        });
    }

    #[cfg(test)]
    pub(crate) fn analysis_generation(&self) -> u64 {
        self.auto_analysis.generation.load(Ordering::SeqCst)
    }

    /// Rows of the recordings computed so far by the latest run.
    #[must_use]
    pub fn analysis_rows_so_far(&self) -> Vec<AnalysedRecording> {
        self.auto_analysis.computed.lock().1.clone()
    }

    /// Waits until the latest triggered run has exited (finished, or yielded to a session).
    pub async fn analysis_settled(&self) -> Vec<AnalysedRecording> {
        let target = self.auto_analysis.generation.load(Ordering::SeqCst);
        let mut rx = self.auto_analysis.finished.subscribe();
        let _ = rx.wait_for(|g| *g >= target).await;
        self.analysis_rows_so_far()
    }

    /// Resolves with the folder once the current run waits for another process's recording in progress to stop; pending while it never does.
    /// Never an older run's wait: the generation bump resets `waiting_for` in the same change, and `publish` drops a superseded run's writes.
    pub async fn analysis_waiting_for(&self) -> String {
        let auto = &self.auto_analysis;
        let mut rx = auto.state.subscribe();
        let waiting = rx
            .wait_for(|(_, r)| r.waiting_for.is_some())
            .await
            .ok()
            .and_then(|s| s.1.waiting_for.clone());
        match waiting {
            Some(folder) => folder,
            None => std::future::pending().await,
        }
    }
}

/// The profile's failures; with `config`, only those under the same thresholds (what `plan` skips).
fn known_failures(auto: &AutoAnalysis, profile_id: &str, config: Option<&OfflineFixationConfig>) -> Vec<RunFailure> {
    let mut rows: Vec<RunFailure> = auto
        .failed
        .lock()
        .iter()
        .filter(|(_, k)| k.profile_id == profile_id && config.is_none_or(|c| k.config.effectively_equals(c)))
        .map(|(p, k)| RunFailure { path: p.display().to_string(), kind: k.kind.into(), error: k.error.clone() })
        .collect();
    rows.sort_by(|a, b| a.path.cmp(&b.path));
    rows
}

/// A recording folder written within [`GROWING`], with its newest write: another process (CLI `record`) writing it, or a copy into the sessions folder in progress.
/// Footer-closed ones too: a copy can land `footer.json` before the streams.
/// `own`: folder name of this process's last closed recording; a failed footer write leaves it unclosed and fresh, yet nobody writes it.
fn growing_unclosed(sessions_dir: &Path, own: Option<&std::ffi::OsStr>) -> Option<(PathBuf, SystemTime)> {
    let entries = std::fs::read_dir(sessions_dir).ok()?;
    let now = SystemTime::now();
    entries.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).find_map(|dir| {
        if dir.file_name() == own {
            return None;
        }
        let wrote = newest_write(&dir)?;
        now.duration_since(wrote).ok().is_some_and(|age| age < GROWING).then_some((dir, wrote))
    })
}

/// Newest write or creation of what a recorder or a copy writes: the session files, and two folder levels of `devices/` (streams grow under `devices/<label>/`) and `validation/`.
/// Analysis outputs (reports, `export/`) are not read: computing one recording must not make it look written.
fn newest_write(dir: &Path) -> Option<SystemTime> {
    use gazedeck_core::recording_format::{CONSUMER_FILE, FOOTER_FILE, JOURNAL_FILE, MANIFEST_FILE, VALIDATION_DIR};
    const SESSION_FILES: [&str; 4] = [MANIFEST_FILE, FOOTER_FILE, JOURNAL_FILE, CONSUMER_FILE];
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| {
        let name = e.file_name();
        let name = name.to_str()?;
        match e.file_type() {
            Ok(t) if t.is_dir() => (name == "devices" || name == VALIDATION_DIR).then(|| tree_write(&e.path(), 1)).flatten(),
            Ok(_) => SESSION_FILES.contains(&name).then(|| file_write(&e.path())).flatten(),
            Err(_) => None,
        }
    });
    entries.max().max(created(dir))
}

fn tree_write(dir: &Path, depth: u8) -> Option<SystemTime> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| match e.file_type() {
        Ok(t) if t.is_dir() => (depth > 0).then(|| tree_write(&e.path(), depth - 1)).flatten(),
        Ok(_) => file_write(&e.path()),
        Err(_) => None,
    });
    entries.max().max(created(dir))
}

/// A file's mtime or creation, the later: Explorer, robocopy and `cp -p` keep source mtimes, yet create the file now.
/// From the path, not the directory entry: on Windows the entry lags a file held open.
fn file_write(path: &Path) -> Option<SystemTime> {
    let meta = std::fs::metadata(path).ok()?;
    let changed = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            u64::try_from(meta.ctime()).ok().map(|s| SystemTime::UNIX_EPOCH + Duration::new(s, u32::try_from(meta.ctime_nsec()).unwrap_or(0)))
        }
        #[cfg(not(unix))]
        {
            None
        }
    };
    meta.modified().ok().max(meta.created().ok()).max(changed)
}

/// A folder's creation only: its mtime and Unix ctime change when an analysis adds a report.
fn created(dir: &Path) -> Option<SystemTime> {
    std::fs::metadata(dir).and_then(|m| m.created()).ok()
}

struct Item {
    path: PathBuf,
    fixations: bool,
    delivery: bool,
}

/// Recordings of the profile this build can analyse that lack a current report, minus known failures under the same thresholds.
/// Not-closed ones included: a crashed recording is analysed like the CLI does; one another process still writes is waited out per item ([`wait_for_idle`]).
fn plan(ctx: &Ctx, profile_id: &str, config: &OfflineFixationConfig) -> Vec<Item> {
    let store = crate::profile_store_at(&ctx.config_dir);
    let dir = ctx.orchestrator.lock().settings.sessions_dir();
    let Ok(listed) = super::listing::recorded_sessions_without_journals(&dir, &store.list()) else { return Vec::new() };
    let failed = ctx.auto.failed.lock();
    super::study_paths(&listed, profile_id, &[], super::StudySelection::Analyse)
        .into_iter()
        .filter_map(|path| {
            if failed.get(&path).is_some_and(|k| k.config.effectively_equals(config) && k.wrote == newest_write(&path)) {
                return None;
            }
            let fixations = !matches!(read_fixations_status(&path, Some(config)), Ok(Some(s)) if s.current);
            let delivery = !gazedeck_analysis::delivery::DeliveryReport::read(&path)
                .ok()
                .flatten()
                .is_some_and(|report| super::DeliveryStatus::of(&path, report).current);
            (fixations || delivery).then_some(Item { path, fixations, delivery })
        })
        .collect()
}

async fn run(ctx: Ctx, profile_id: String, generation: u64) {
    let _exit = Exit { ctx: ctx.clone(), generation };
    let _one_writer = ctx.auto.run_lock.lock().await;
    if ctx.superseded(generation) {
        return;
    }
    // A profile with no file has no recordings to analyse here.
    let Ok(config) = profile_fixations(&ctx.config_dir, &profile_id) else { return };
    // Before planning: a planning error still leaves what the row shows (backstop for a profile file another process changed).
    let known = known_failures(&ctx.auto, &profile_id, Some(&config));
    ctx.publish(generation, |s| s.failures = known);
    let planned = {
        let ctx = ctx.clone();
        let id = profile_id.clone();
        let config = config.clone();
        crate::blocking::run("planning the analysis", move || plan(&ctx, &id, &config)).await
    };
    let Ok(items) = planned else { return };
    ctx.publish(generation, |s| s.total = items.len());
    for item in items {
        if !wait_for_idle(&ctx, generation).await {
            return;
        }
        ctx.publish(generation, |s| s.computing = Some(item.path.display().to_string()));
        compute_item(&ctx, generation, &profile_id, &config, &item).await;
        ctx.publish(generation, |s| {
            s.computing = None;
            s.done += 1;
        });
    }
}

/// `false`: superseded, or this process's own session is live (the next trigger is its Stop). Another process's growing recording is waited out.
/// Published as `waiting_for` once a poll sees the same folder's newest write later than the previous poll did: a killed process's last write never grows again, so it ages out unnamed.
/// Once shown, a poll without growth keeps it (coarse mtimes, a stalled stream); only another folder or none clears it.
async fn wait_for_idle(ctx: &Ctx, generation: u64) -> bool {
    let mut seen: Option<(PathBuf, SystemTime)> = None;
    let mut shown = false;
    loop {
        if ctx.superseded(generation) {
            return false;
        }
        let (live, dir, own) = {
            let orch = ctx.orchestrator.lock();
            let own = orch.session.last_closed.as_ref().and_then(|c| Path::new(&c.dir).file_name().map(std::ffi::OsStr::to_owned));
            (orch.is_session_active(), orch.settings.sessions_dir(), own)
        };
        if live {
            return false;
        }
        let foreign = crate::blocking::run("looking for a recording in progress", move || growing_unclosed(&dir, own.as_deref()))
            .await
            .ok()
            .flatten();
        let Some((folder, wrote)) = foreign else {
            if shown {
                ctx.publish(generation, |s| s.waiting_for = None);
            }
            return true;
        };
        match &seen {
            Some((path, before)) if *path == folder => {
                if !shown && wrote > *before {
                    let name = folder.display().to_string();
                    ctx.publish(generation, |s| s.waiting_for = Some(name));
                    shown = true;
                }
            }
            // Another folder: shown again only once it too grows between polls.
            _ => {
                if shown {
                    ctx.publish(generation, |s| s.waiting_for = None);
                }
                shown = false;
            }
        }
        seen = Some((folder, wrote));
        tokio::time::sleep(FOREIGN_POLL).await;
    }
}

async fn compute_item(ctx: &Ctx, generation: u64, profile_id: &str, config: &OfflineFixationConfig, item: &Item) {
    let mut row = AnalysedRecording { path: item.path.clone(), fixations: None, delivery: None };
    let mut failure: Option<(&'static str, String)> = None;
    if item.fixations {
        let result = compute_fixations(item.path.clone(), config.clone()).await;
        if let Err(e) = &result {
            failure = Some(("fixations", e.clone()));
        }
        if let Ok(FixationsRunSummary { set_aside_revision: Some(revision), .. }) = &result {
            ctx.auto.note_set_aside(&ctx.events, Some(profile_id), &item.path, *revision);
        }
        row.fixations = Some(result);
    }
    if item.delivery {
        let result = compute_delivery(item.path.clone()).await;
        if let (Err(e), None) = (&result, &failure) {
            failure = Some(("delivery", e.clone()));
        }
        row.delivery = Some(result);
    }
    {
        let mut computed = ctx.auto.computed.lock();
        if computed.0 == generation {
            computed.1.push(row);
        }
    }
    let wrote = match failure {
        Some(_) => {
            let path = item.path.clone();
            crate::blocking::run("reading the folder's writes", move || newest_write(&path)).await.ok().flatten()
        }
        None => None,
    };
    let mut failed = ctx.auto.failed.lock();
    match failure {
        Some((kind, error)) => {
            failed.insert(
                item.path.clone(),
                KnownFailure { profile_id: profile_id.to_owned(), config: config.clone(), kind, error, wrote },
            );
        }
        None => {
            failed.remove(&item.path);
        }
    }
    drop(failed);
    let known = known_failures(&ctx.auto, profile_id, Some(config));
    ctx.publish(generation, |s| s.failures = known);
}

/// Test hook: a path listed here panics inside its fixations compute.
#[cfg(test)]
pub(crate) static PANIC_ON: parking_lot::Mutex<Vec<PathBuf>> = parking_lot::Mutex::new(Vec::new());
