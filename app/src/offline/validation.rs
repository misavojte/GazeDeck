//! What a finished recording says about its validation episodes.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use serde::Serialize;
use gazedeck_analysis::recorded_session::{read_jsonl_zst, JournalRow};
use gazedeck_analysis::validation_episode::ValidationEpisode;
use gazedeck_core::recording::{JournalEvent, JOURNAL_FILE};
use gazedeck_core::validation::ValidationArtefact;
use gazedeck_core::recording_format::{ManifestFile, ManifestFileError, MANIFEST_FILE};

/// Episodes are scored live and the artefact exists at close: nothing to compute, so no
/// "outdated" concept (the artefact embeds its `ValidationConfig`, never re-scored in place).
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ValidationSummary {
    pub episode_count: usize,
    /// Distinct devices with at least one scored episode.
    pub device_count: usize,
    /// Files in `validation/` the modal cannot show, `<file>: <reason>` (not JSON, not an
    /// artefact, no validation surface in the manifest). Never in `episode_count`. Serialised as the lines only.
    #[serde(serialize_with = "unreadable_lines")]
    #[specta(type = Vec<String>)]
    pub unreadable: Vec<UnreadableLine>,
    /// Every manifest device by id, zeros included. Empty when the manifest is unreadable or
    /// refused (every artefact is then in `unreadable`).
    pub devices: Vec<DeviceValidationSummary>,
    /// Worst device `newest` ([`NewestEpisode::rank`]); `None` when none has one.
    pub worst: Option<NewestEpisode>,
}

/// One unreadable file and its device, together: no parallel list to fall out of step.
#[derive(Debug, Clone)]
pub struct UnreadableLine {
    /// `<file>: <reason>`.
    pub line: String,
    /// Artefact's device, else the journal's; `None` tied to none. Quality scopes the sentence by it.
    pub(crate) device: Option<u32>,
    /// Devices whose newest episode is (or may be) this file: quality names it in that device's newest sentence only.
    pub(crate) newest_of: Vec<u32>,
}

fn unreadable_lines<S: serde::Serializer>(files: &[UnreadableLine], s: S) -> Result<S::Ok, S::Error> {
    s.collect_seq(files.iter().map(|f| &f.line))
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct DeviceValidationSummary {
    pub device_id: u32,
    /// `listing::manifest_device_name`.
    pub device: String,
    /// Counted by the live Stop count's `ValidationCount::add`; a journal-completed episode
    /// with a missing or unreadable artefact counts completed, not usable.
    #[serde(flatten)]
    pub count: crate::session::ValidationCount,
    /// Latest episode that measured a usable lag, its lag in ms: `lag_applied_ms`, else its artefact's usable nod lag (`lag_usable`; applied live unless the device left first). A later episode without one never clears it. `None`: no episode measured one.
    pub timed_lag_ms: Option<f64>,
    pub newest: Option<NewestEpisode>,
}

/// A device's latest episode, or why that cannot be said.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct NewestEpisode {
    pub device_id: u32,
    pub state: NewestState,
    /// `None` unless `state` is `scored`.
    pub verdict: Option<gazedeck_core::validation::EpisodeVerdict>,
    pub matched: usize,
    pub total: usize,
    /// `EpisodeVerdict::usable`; `false` unless `state` is `scored`.
    pub usable: bool,
    /// Its conditions hold `accuracy_over_threshold`, also when a worse one is `verdict`.
    pub inaccurate: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum NewestState {
    /// Journal completed it, no artefact written (failed write, scoring panic).
    NotSaved,
    /// Its artefact, or a file that may be it, is unreadable: no older episode stands in.
    Unreadable,
    Scored,
}

impl NewestEpisode {
    fn unsettled(device_id: u32, state: NewestState) -> Self {
        Self { device_id, state, verdict: None, matched: 0, total: 0, usable: false, inaccurate: false }
    }

    /// Worst least: not usable, then no verdict, then `EpisodeVerdict` declaration order.
    /// The one severity order; clients keep no table.
    fn rank(&self) -> (bool, Option<gazedeck_core::validation::EpisodeVerdict>, NewestState) {
        (self.usable, self.verdict, self.state)
    }
}

/// `None` when `validation/` holds nothing; `Some` with `episode_count` 0 when it holds only
/// files the modal cannot show. Built on the same scan as the modal, so the counts agree.
///
/// The one answer to "is this recording validated" (Sessions row, `ClosedRecording`, CLI
/// `stopped`). A device's newest is its last listed (journal number, else `completed_at`), never an
/// older episode standing in for an unreadable one: the journal's last `ValidationComplete`
/// without a readable artefact makes it `not_saved` or `unreadable`; an unreadable file tied
/// to no device makes every device's newest `unreadable`.
pub(crate) fn validation_summary(session_dir: &Path) -> Option<ValidationSummary> {
    summary_of(session_dir, || journal_facts(session_dir))
}

/// [`validation_summary`] on a journal the caller already decoded (`None`: unreadable), so the
/// listing decodes each journal once.
pub(crate) fn validation_summary_with_journal(session_dir: &Path, journal: Option<&[JournalRow]>) -> Option<ValidationSummary> {
    summary_of(session_dir, || journal.map(facts_of).unwrap_or_default())
}

fn summary_of(session_dir: &Path, journal: impl FnOnce() -> JournalFacts) -> Option<ValidationSummary> {
    let scan = scan_validation_episodes(session_dir, journal);
    if scan.episodes.is_empty() && scan.unreadable_files.is_empty() {
        return None;
    }
    let device_count = scan
        .episodes
        .iter()
        .map(|e| e.device_id)
        .collect::<std::collections::HashSet<_>>()
        .len();
    let journal = &scan.journal;
    let readable: HashSet<&str> = scan.episodes.iter().map(|e| e.episode_id.as_str()).collect();
    let in_journal: HashSet<&str> = journal.completed.iter().map(String::as_str).collect();
    let mut unreadable_of: HashMap<&str, u32> = HashMap::new();
    let mut untied = false;
    let mut unreadable = Vec::with_capacity(scan.unreadable_files.len());
    for u in &scan.unreadable_files {
        let tie = u.device_id.or_else(|| journal.device_of.get(&u.episode_id).copied());
        match tie {
            Some(d) => {
                unreadable_of.insert(u.episode_id.as_str(), d);
            }
            None => untied = true,
        }
        unreadable.push(UnreadableLine { line: u.line.clone(), device: tie, newest_of: Vec::new() });
    }
    // (line index, device): the file a device's newest Unreadable rests on.
    let mut newest_marks: Vec<(usize, u32)> = Vec::new();
    let devices: Vec<DeviceValidationSummary> = manifest_devices(session_dir)
        .into_iter()
        .map(|(device_id, device)| {
            let mut count = crate::session::ValidationCount::default();
            let mut timed_lag_ms = None;
            let mut newest = None;
            for e in scan.episodes.iter().filter(|e| e.device_id == device_id) {
                count.add(e.usable);
                // A usable nod lag is applied live (`session::episodes`) unless the device left first: artefact stands in for a lost journal row.
                // `lag_ms` is NaN unless usable.
                let nod = e.device.lag.as_ref().filter(|_| e.lag_usable).map(|l| l.lag_ms);
                timed_lag_ms = e.lag_applied_ms.or(nod).or(timed_lag_ms);
                newest = Some(NewestEpisode {
                    device_id,
                    state: NewestState::Scored,
                    verdict: Some(e.verdict),
                    matched: e.matched,
                    total: e.total,
                    usable: e.usable,
                    inaccurate: e.conditions.contains(&gazedeck_core::validation::EpisodeVerdict::AccuracyOverThreshold),
                });
            }
            // Journal completes with no artefact; `last_missing` = the device's last complete is one.
            let mut last_missing = None;
            for id in journal.completed.iter().filter(|id| journal.device_of.get(*id) == Some(&device_id)) {
                if readable.contains(id.as_str()) {
                    last_missing = None;
                } else {
                    count.add(false);
                    last_missing = Some(id.as_str());
                }
            }
            let own_unreadable = unreadable_of.iter().any(|(id, d)| *d == device_id && !in_journal.contains(id));
            let lines = scan.unreadable_files.iter().enumerate();
            newest = match last_missing {
                Some(id) if unreadable_of.contains_key(id) => {
                    newest_marks.extend(lines.filter(|(_, u)| u.episode_id == id).map(|(i, _)| (i, device_id)));
                    Some(NewestEpisode::unsettled(device_id, NewestState::Unreadable))
                }
                Some(_) => Some(NewestEpisode::unsettled(device_id, NewestState::NotSaved)),
                None if untied || own_unreadable => {
                    // Own files first; an untied one may be the newest only when none is own.
                    let own = |u: &UnreadableFile| unreadable_of.get(u.episode_id.as_str()) == Some(&device_id) && !in_journal.contains(u.episode_id.as_str());
                    let untied_file = |u: &UnreadableFile| !unreadable_of.contains_key(u.episode_id.as_str());
                    let pick: &dyn Fn(&UnreadableFile) -> bool = if own_unreadable { &own } else { &untied_file };
                    newest_marks.extend(lines.filter(|(_, u)| pick(u)).map(|(i, _)| (i, device_id)));
                    Some(NewestEpisode::unsettled(device_id, NewestState::Unreadable))
                }
                None => newest,
            };
            DeviceValidationSummary { device_id, device, count, timed_lag_ms, newest }
        })
        .collect();
    for (i, d) in newest_marks {
        unreadable[i].newest_of.push(d);
    }
    let worst = devices.iter().filter_map(|d| d.newest.clone()).min_by_key(NewestEpisode::rank);
    Some(ValidationSummary { episode_count: scan.episodes.len(), device_count, unreadable, devices, worst })
}

/// Manifest devices (id, name) by id; none when unreadable or refused.
fn manifest_devices(session_dir: &Path) -> Vec<(u32, String)> {
    let Ok(manifest) = ManifestFile::read(session_dir) else {
        return Vec::new();
    };
    let Some(devices) = manifest.value.get("devices").and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    devices
        .iter()
        .filter_map(|d| {
            let id = u32::try_from(d.get("device_id")?.as_u64()?).ok()?;
            Some((id, super::listing::manifest_device_name(d)))
        })
        .collect::<std::collections::BTreeMap<_, _>>()
        .into_iter()
        .collect()
}

/// Target layout an episode was scored against, from the manifest snapshot at session start,
/// never the current profile (it may be edited later). Shaped for `ValidationDetailModal`'s
/// `surface` prop.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ValidationSurfaceSnapshot {
    /// `None` when the manifest has none or it is empty.
    pub name: Option<String>,
    pub width_mm: f64,
    pub height_mm: f64,
    pub validation_targets: Vec<gazedeck_core::surface::ValidationTarget>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ThresholdSource {
    /// Written with the score: the episode is judged at it.
    Recorded,
    /// Core default, for the rings only; accuracy is not judged.
    Default,
}

/// One episode read back from `validation/{episode_id}.json`. Same shape as the live
/// `ValidationCompleteResult` (minus write-time fields) plus the surface snapshot, so
/// `ValidationDetailModal` renders both identically.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ValidationEpisodeSummary {
    pub episode_id: String,
    pub device_id: u32,
    pub completed_at: String,
    pub matched: usize,
    pub total: usize,
    pub device: gazedeck_core::validation::DeviceScore,
    /// By this build's rule, at the recorded accuracy threshold (none: accuracy not judged).
    pub verdict: gazedeck_core::validation::EpisodeVerdict,
    /// The verdict given at completion, as written; `None` when this build does not know it.
    /// Differs from `verdict` when the rule changed.
    pub verdict_given: Option<gazedeck_core::validation::EpisodeVerdict>,
    /// Every condition by this build's rule, worst first; `verdict` is the first.
    pub conditions: Vec<gazedeck_core::validation::EpisodeVerdict>,
    /// One sentence per `conditions` entry, same order (`EpisodeVerdict::note`).
    pub condition_notes: Vec<String>,
    /// Matched targets' metrics are per-target evidence: `EpisodeVerdict::matches_trusted`.
    pub matches_trusted: bool,
    /// Is a validation at all: `EpisodeVerdict::usable` of the rederived `device`.
    pub usable: bool,
    /// The nod's lag passes `LagScore::usable`, rejudged on read, whatever the verdict.
    pub lag_usable: bool,
    /// Degrees the per-target rings are drawn at: recorded, else core default (judging nothing).
    pub accuracy_threshold_deg: f64,
    pub accuracy_threshold_source: ThresholdSource,
    pub surface: ValidationSurfaceSnapshot,
    /// "Validation N" analysis gives this episode (`ValidationEpisode::completed` over the journal).
    /// `None` when the journal does not pair it or cannot be read: never an artefact count.
    pub number: Option<u32>,
    /// Lag (ms) this episode put on its device's live gaze: the journal's `SceneLagApplied`
    /// row. `None` when the nod gave no usable lag, or the journal is unreadable.
    pub lag_applied_ms: Option<f64>,
}

/// Every episode, oldest `completed_at` first; one device's numbered episodes in number order.
/// What cannot be shown is counted in [`ValidationSummary::unreadable`]. No `validation/`
/// returns empty.
#[must_use]
pub fn read_validation_episodes(session_dir: &Path) -> Vec<ValidationEpisodeSummary> {
    scan_validation_episodes(session_dir, || journal_facts(session_dir)).episodes
}

struct EpisodeScan {
    /// Oldest `completed_at` first, as instants; one device's numbered episodes in number order.
    episodes: Vec<ValidationEpisodeSummary>,
    unreadable_files: Vec<UnreadableFile>,
    journal: JournalFacts,
}

/// A `validation/` file that is not an episode: episode id from its name or artefact, device
/// from the artefact when it parsed.
struct UnreadableFile {
    episode_id: String,
    device_id: Option<u32>,
    /// `<file>: <reason>`: in one record with its tie, so a line never shifts to another device.
    line: String,
}

/// Episodes plus every file the modal cannot show (unreadable artefact, or no surface snapshot
/// in the manifest to draw targets at). One bad file is never fatal and never silent. The
/// journal is read only when `validation/` holds anything.
fn scan_validation_episodes(session_dir: &Path, journal: impl FnOnce() -> JournalFacts) -> EpisodeScan {
    let scan = ValidationArtefact::read_all(session_dir);
    let mut unreadable_files: Vec<UnreadableFile> = scan
        .unreadable
        .iter()
        .map(|u| UnreadableFile {
            episode_id: u.file.strip_suffix(".json").unwrap_or(&u.file).to_string(),
            device_id: None,
            line: format!("{}: {}", u.file, u.reason),
        })
        .collect();
    if scan.artefacts.is_empty() {
        let journal = if unreadable_files.is_empty() { JournalFacts::default() } else { journal() };
        return EpisodeScan { episodes: Vec::new(), unreadable_files, journal };
    }
    // One manifest read for all episodes, through the format gate.
    let manifest = ManifestFile::read(session_dir);
    let mut out = Vec::with_capacity(scan.artefacts.len());
    for (file, artefact) in scan.artefacts {
        let reason = match &manifest {
            Ok(m) => match validation_surface_from_manifest(&m.value, artefact.device_id) {
                Some(surface) => Ok(surface),
                None => Err(format!("no validation surface for device {} in the manifest", artefact.device_id)),
            },
            Err(ManifestFileError::Format(refusal)) => Err(refusal.to_string()),
            Err(_) => Err(format!("{MANIFEST_FILE} cannot be read, so the targets cannot be drawn")),
        };
        let surface = match reason {
            Ok(surface) => surface,
            Err(reason) => {
                unreadable_files.push(UnreadableFile {
                    episode_id: artefact.episode_id,
                    device_id: Some(artefact.device_id),
                    line: format!("{file}: {reason}"),
                });
                continue;
            }
        };
        let matched = artefact.device.targets.iter().filter(|t| t.matched_fixation).count();
        let total = artefact.device.targets.len();
        let verdict = artefact.verdict();
        let conditions = artefact.conditions();
        let condition_notes = artefact.notes();
        let usable = gazedeck_core::validation::EpisodeVerdict::usable(&artefact.device);
        let lag_usable = artefact.device.lag.as_ref().is_some_and(gazedeck_core::validation::LagScore::usable);
        let (accuracy_threshold_deg, accuracy_threshold_source) = match artefact.device.accuracy_threshold_deg {
            Some(t) => (t, ThresholdSource::Recorded),
            None => (gazedeck_core::surface::DEFAULT_ACCURACY_THRESHOLD_DEG, ThresholdSource::Default),
        };
        out.push(ValidationEpisodeSummary {
            episode_id: artefact.episode_id,
            device_id: artefact.device_id,
            completed_at: artefact.completed_at,
            matched,
            total,
            device: artefact.device,
            verdict,
            verdict_given: artefact.verdict,
            conditions,
            condition_notes,
            matches_trusted: verdict.matches_trusted(),
            usable,
            lag_usable,
            accuracy_threshold_deg,
            accuracy_threshold_source,
            surface,
            number: None,
            lag_applied_ms: None,
        });
    }
    let journal = journal();
    for e in &mut out {
        e.lag_applied_ms = journal.lags.get(&e.episode_id).copied();
        e.number = journal.numbers.get(&e.episode_id).filter(|(d, _)| *d == e.device_id).map(|&(_, n)| n);
    }
    order_by_number(&mut out);
    EpisodeScan { episodes: out, unreadable_files, journal }
}

/// A device's numbered episodes take the slots they hold, in number order: an earlier episode
/// whose artefact was written late never lists below a later one. Unnumbered ones stay put.
fn order_by_number(episodes: &mut [ValidationEpisodeSummary]) {
    let devices: HashSet<u32> = episodes.iter().map(|e| e.device_id).collect();
    for d in devices {
        let slots: Vec<usize> =
            (0..episodes.len()).filter(|&i| episodes[i].device_id == d && episodes[i].number.is_some()).collect();
        let mut taken: Vec<ValidationEpisodeSummary> = slots.iter().map(|&i| episodes[i].clone()).collect();
        taken.sort_by_key(|e| e.number);
        for (i, e) in slots.into_iter().zip(taken) {
            episodes[i] = e;
        }
    }
}

/// Empty when the journal is unreadable: the detail then cannot say a lag was applied, the
/// summary cannot see an episode whose artefact was never written, and no episode is numbered.
#[derive(Default)]
struct JournalFacts {
    /// `SceneLagApplied` rows: ms put on the device's live gaze, by episode id.
    lags: HashMap<String, f64>,
    /// From `ValidationStart`.
    device_of: HashMap<String, u32>,
    /// Completed episodes (`ValidationEpisode::completed`), each device's in journal order.
    completed: Vec<String>,
    /// Device and "Validation N" by episode id; a repeated id keeps its last.
    numbers: HashMap<String, (u32, u32)>,
}

fn journal_facts(session_dir: &Path) -> JournalFacts {
    read_jsonl_zst::<JournalRow>(&session_dir.join(JOURNAL_FILE)).map(|(rows, _)| facts_of(&rows)).unwrap_or_default()
}

fn facts_of(rows: &[JournalRow]) -> JournalFacts {
    let mut facts = JournalFacts::default();
    for r in rows {
        match &r.row {
            JournalEvent::SceneLagApplied { episode_id, lag_ms, .. } => {
                facts.lags.insert(episode_id.clone(), *lag_ms);
            }
            JournalEvent::ValidationStart { episode_id, device_id: d } => {
                facts.device_of.insert(episode_id.clone(), *d);
            }
            _ => {}
        }
    }
    let devices: std::collections::BTreeSet<u32> = facts.device_of.values().copied().collect();
    for d in devices {
        for e in ValidationEpisode::completed(rows, d) {
            facts.numbers.insert(e.episode_id.clone(), (d, e.number));
            facts.completed.push(e.episode_id);
        }
    }
    facts
}

/// One device's surface snapshot from a parsed `manifest.json`. Loose `Value` navigation on
/// purpose: a typed `Deserialize` would have to track every manifest shape change.
pub(crate) fn validation_surface_from_manifest(
    manifest: &serde_json::Value,
    device_id: u32,
) -> Option<ValidationSurfaceSnapshot> {
    let device = manifest
        .get("devices")?
        .as_array()?
        .iter()
        .find(|d| d.get("device_id").and_then(serde_json::Value::as_u64) == Some(u64::from(device_id)))?;
    // The validation surface out of `surfaces`, else the single `surface` block.
    let surface = match device.get("surfaces").and_then(serde_json::Value::as_array) {
        Some(list) => {
            let i = device.get("validation_surface").and_then(serde_json::Value::as_u64).unwrap_or(0);
            list.get(usize::try_from(i).ok()?)?
        }
        None => device.get("surface")?,
    };
    let validation_targets = serde_json::from_value(device.get("validation_targets_norm")?.clone()).ok()?;
    Some(ValidationSurfaceSnapshot {
        name: surface
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(String::from),
        width_mm: surface.get("width_mm")?.as_f64()?,
        height_mm: surface.get("height_mm")?.as_f64()?,
        validation_targets,
    })
}
