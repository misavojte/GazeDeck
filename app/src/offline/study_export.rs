//! GazePlotter study bundle: the included recordings' `fixations.csv` and `fixation_samples.csv`,
//! each joined under one header with `fixation_id` renumbered per participant across recordings,
//! their consumer notes joined in `notes.csv` (each on its device's clock), every gaze row joined in
//! `gaze.csv` (the per-recording gaze.csv columns plus `recording`, `stimulus` and `segment`),
//! plus `gazeplotter.json` (surfaces in mm, participants, stimuli, quality). One new folder per
//! export under `<log folder>/exports/gazeplotter/`, never inside the sessions folder (every
//! folder there lists as a recording).

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize as _, Serialize};
use serde_json::{json, Value};

use gazedeck_analysis::export::{NotesCsv, SampleCsv, SampleRows, NOTES_BUNDLE_HEADER, NOTES_CSV_FILE, SAMPLE_CSV_FILE, SAMPLE_CSV_HEADER};
use gazedeck_analysis::fixations::csv::csv_field;
use gazedeck_analysis::fixations::stimuli::{operator_segments, OperatorSegment, SESSION_STIMULUS};
use gazedeck_analysis::fixations::StimulusResult;
use gazedeck_analysis::fixations::csv::{offset_fixation_ids, Renumbered, HEADER, SAMPLES_HEADER};
use gazedeck_analysis::recorded_session::RecordedSession;
use gazedeck_analysis::fixations::report::Report;
use gazedeck_analysis::fixations::OfflineFixationConfig;
use gazedeck_analysis::wall_to_device::{HostPlacement, WallToDevice};
use gazedeck_analysis::{provenance, FIXATIONS_CSV, FIXATION_SAMPLES_CSV};
use gazedeck_core::recording::SurfaceSnapshot;

use super::fixations::read_fixations_status;
use super::listing::{listed_recording, manifest_device_name, RecordedSessionInfo};
use super::recording_quality::{DeviceQuality, RecordingQuality};

/// Under the log folder; `GazeDeck::open_export_folder` opens only folders inside it.
pub const EXPORTS_DIR: &str = "exports";
/// Under [`EXPORTS_DIR`]: one folder per study export.
pub const GAZEPLOTTER_EXPORT_DIR: &str = "gazeplotter";
/// The bundle's manifest, beside its `fixations.csv`.
pub const GAZEPLOTTER_MANIFEST: &str = "gazeplotter.json";
/// `gazeplotter.json` layout; raised on a rename or removal.
const BUNDLE_VERSION: u32 = 1;
/// Highest ` (n)` suffix tried for a bundle folder: that many taken names is a broken folder, not a busy one.
const MAX_FOLDER_SUFFIX: u32 = 1000;

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct StudyExportSummary {
    /// The new bundle folder.
    pub dir: String,
    /// Recordings whose fixations are in the bundle.
    pub recordings: usize,
    /// `fixations.csv` rows, header excluded.
    pub rows: usize,
    /// `gaze.csv` rows, header excluded.
    pub gaze_rows: usize,
    pub left_out: Vec<LeftOutRecording>,
    /// `gazeplotter.json` `warnings`, same list: what the folder's reader must know beyond `left_out`. Action sentences first (recordings sharing a participant, folders sharing a name), then per recording notes and `host_s` sentences.
    pub warnings: Vec<String>,
}

/// `done` of `total` selected recordings handled (joined, left out or listed twice alike).
#[derive(Debug, Clone, Default, Serialize, specta::Type)]
pub struct StudyExportStep {
    pub done: u32,
    pub total: u32,
}

/// A recording not in the bundle, and why.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct LeftOutRecording {
    pub path: String,
    pub reason: String,
}

/// A recording its profile excludes: the study's decision, not a loss. Sent on request (path as given) or found beside the sent folders.
#[derive(Debug, Clone)]
pub struct ExcludedRecording {
    pub path: PathBuf,
    /// One per device, as `recordings[].participants[].name`.
    pub participants: Vec<String>,
    /// The profile whose list names it: only the bundle's own study reports it.
    pub profile_id: String,
}

/// Write one bundle for `paths` into a new folder under `exports_root`. A recording without
/// current fixations (none, outdated, unreadable, a file missing) is left out and named; none left: refused.
///
/// # Errors
///
/// No recording has current fixations, two included recordings are not one study ([`same_study`]),
/// or the bundle folder or a file in it cannot be written; then the new folder is removed, so no partial file stays.
/// `study` `None`: named after the included recordings' profile. `on_step(k)` once per path after the `k`th, in order; a refusal stops it.
/// `excluded`: listed under `gazeplotter.json` `excluded` when of the bundle's profile, `in_bundle` when its path is a joined one.
pub fn export_study_for_gazeplotter(
    paths: &[PathBuf],
    excluded: &[ExcludedRecording],
    study: Option<&str>,
    exports_root: &Path,
    config_for: &dyn Fn(&Path) -> Option<OfflineFixationConfig>,
    on_step: &dyn Fn(u32),
) -> Result<StudyExportSummary, String> {
    export_at(paths, excluded, study, exports_root, chrono::Local::now(), config_for, on_step)
}

/// [`export_study_for_gazeplotter`] stamped `written_at`.
pub(super) fn export_at(
    paths: &[PathBuf],
    excluded: &[ExcludedRecording],
    study: Option<&str>,
    exports_root: &Path,
    written_at: chrono::DateTime<chrono::Local>,
    config_for: &dyn Fn(&Path) -> Option<OfflineFixationConfig>,
    on_step: &dyn Fn(u32),
) -> Result<StudyExportSummary, String> {
    // Made by this export only, so removing it on failure never touches another export's files.
    let mut made = None;
    let written = write_bundle(paths, excluded, study, &exports_root.join(GAZEPLOTTER_EXPORT_DIR), &mut made, written_at, config_for, on_step);
    match (written, made) {
        (Err(e), Some(dest)) => match std::fs::remove_dir_all(&dest) {
            Ok(()) => Err(e),
            Err(r) => Err(format!("{e} {} could not be removed: {r}", dest.display())),
        },
        (written, _) => written,
    }
}

/// A new folder `<name>`, else `<name> (2)` up to [`MAX_FOLDER_SUFFIX`]: two exports in one second never share one.
fn new_folder(parent: &Path, name: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(parent).map_err(|e| format!("{} could not be created: {e}", parent.display()))?;
    for n in 1..=MAX_FOLDER_SUFFIX {
        let dest = if n == 1 { parent.join(name) } else { parent.join(format!("{name} ({n})")) };
        match std::fs::create_dir(&dest) {
            Ok(()) => return Ok(dest),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("{} could not be created: {e}", dest.display())),
        }
    }
    Err(format!("{} could not be created: it and every name up to ({MAX_FOLDER_SUFFIX}) are taken", parent.join(name).display()))
}

/// A bundle file streamed one recording at a time (a study's samples run to gigabytes), renamed into place when complete.
struct Joined {
    tmp: PathBuf,
    path: PathBuf,
    out: std::io::BufWriter<std::fs::File>,
}

impl Joined {
    fn create(dest: &Path, name: &str, header: &str) -> Result<Self, String> {
        let (path, tmp) = (dest.join(name), dest.join(format!(".{name}.partial")));
        // A fresh name in a fresh folder: create_new, never a truncate of someone's file.
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| format!("{} could not be written: {e}", path.display()))?;
        let mut joined = Self { tmp, path, out: std::io::BufWriter::new(file) };
        joined.push(&format!("{header}\n"))?;
        Ok(joined)
    }

    fn push(&mut self, text: &str) -> Result<(), String> {
        self.out.write_all(text.as_bytes()).map_err(|e| format!("{} could not be written: {e}", self.path.display()))
    }

    /// Rows written straight to the file: a recording's gaze is never held as one string.
    fn rows<T>(&mut self, f: impl FnOnce(&mut std::io::BufWriter<std::fs::File>) -> std::io::Result<T>) -> Result<T, String> {
        f(&mut self.out).map_err(|e| format!("{} could not be written: {e}", self.path.display()))
    }

    fn finish(self) -> Result<(), String> {
        let fail = |e: std::io::Error| format!("{} could not be written: {e}", self.path.display());
        let file = self.out.into_inner().map_err(|e| fail(e.into_error()))?;
        file.sync_all().map_err(fail)?;
        std::fs::rename(&self.tmp, &self.path).map_err(fail)
    }
}

/// One recording's two files renumbered past the participant's ids so far, fixations rows ending in `folder` (the `recording` column), or why it is left out.
/// Reads and checks everything before anything is joined, so a left-out recording leaves no row and advances no id.
fn renumbered(dir: &Path, used: &HashMap<String, u32>, folder: &str) -> Result<(Renumbered, Renumbered), String> {
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).map_err(|e| format!("{name} cannot be read: {e}"));
    let check = |name: &str, header: &str, text: &str, recording: Option<&str>| match offset_fixation_ids(text, used, recording) {
        Ok(r) if r.header == header => Ok(r),
        Ok(r) => Err(format!("{name} has columns {}, not {header}", r.header)),
        Err(e) => Err(format!("{name} cannot be read: {e}")),
    };
    let fixations = check(FIXATIONS_CSV, HEADER, &read(FIXATIONS_CSV)?, Some(folder))?;
    let samples = check(FIXATION_SAMPLES_CSV, SAMPLES_HEADER, &read(FIXATION_SAMPLES_CSV)?, Some(folder))?;
    let named = |p: &String, id: &u32| fixations.ids.get(p).is_some_and(|f| f.contains(id));
    if let Some((p, id)) = samples.ids.iter().find_map(|(p, ids)| ids.iter().find(|id| !named(p, id)).map(|id| (p, id))) {
        return Err(format!("{FIXATION_SAMPLES_CSV} names fixation {id} of {p:?}, which {FIXATIONS_CSV} lacks"));
    }
    Ok((fixations, samples))
}

/// The first included recording's study: what every device of every included recording must match.
struct Study {
    /// Position in `paths` of the recording that seeded it.
    index: usize,
    folder: String,
    profile: Profile,
    /// Each surface name's first snapshot, the position in `paths` and folder of its recording.
    /// Position, not folder: two recordings may share a folder name under different parents.
    surfaces: Vec<(SurfaceSnapshot, usize, String)>,
}

/// A recording's profile as one value: id and name never travel as two adjacent arguments.
#[derive(Clone)]
struct Profile {
    id: Option<String>,
    name: Option<String>,
}

impl Profile {
    fn of(listed: &RecordedSessionInfo) -> Self {
        Self { id: listed.profile_id.clone(), name: listed.profile_name.clone() }
    }

    /// By id; only when neither has one, by name.
    fn same(&self, other: &Profile) -> bool {
        match (self.id.as_deref(), other.id.as_deref()) {
            (None, None) => self.name == other.name,
            (a, b) => a == b,
        }
    }
}

fn profile_words(name: Option<&str>) -> String {
    name.map_or_else(|| "no profile".into(), |n| format!("profile {n:?}"))
}

fn size_words(s: &SurfaceSnapshot) -> String {
    format!("{} x {} mm", s.width_mm, s.height_mm)
}

impl Study {
    /// One study = one profile (its id; no id: its name) and one manifest snapshot per surface name (size and tags) across every device of every included recording, the first included one too: fixations.csv X/Y are surface mm and the bundle holds one extent per surface, so another size or tag set would put areas of interest on other content.
    fn admit(&mut self, index: usize, folder: &str, profile: &Profile, surfaces: Vec<SurfaceSnapshot>) -> Result<(), String> {
        // Judged against the recording the profile sentence names, not every surface held so far.
        let named: std::collections::BTreeSet<String> = self.surfaces.iter().filter(|(_, from, _)| *from == self.index).map(|(s, _, _)| s.name.clone()).collect();
        let incoming: std::collections::BTreeSet<String> = surfaces.iter().map(|s| s.name.clone()).collect();
        let same_names = named == incoming;
        let shared = incoming.iter().any(|n| named.contains(n));
        for s in surfaces {
            let Some((held, from, from_folder)) = self.surfaces.iter().find(|(k, _, _)| k.name == s.name) else {
                self.surfaces.push((s, index, folder.to_string()));
                continue;
            };
            if *held == s {
                continue;
            }
            let name = &s.name;
            let same_size = held.width_mm == s.width_mm && held.height_mm == s.height_mm;
            return Err(match (*from == index, same_size) {
                (true, true) => format!("Not one study: surface {name:?} has different tags on two devices of {folder}. Export them separately."),
                (true, false) => format!(
                    "Not one study: surface {name:?} is {} on one device of {folder} but {} on another, so areas of interest in mm would land on different content. Export them separately.",
                    size_words(held),
                    size_words(&s)
                ),
                (false, true) => format!("Not one study: surface {name:?} has different tags in {from_folder} and {folder}. Export them separately."),
                (false, false) => format!(
                    "Not one study: surface {name:?} is {} in {from_folder} but {} in {folder}, so areas of interest in mm would land on different content. Export them separately.",
                    size_words(held),
                    size_words(&s)
                ),
            });
        }
        if self.profile.same(profile) {
            return Ok(());
        }
        let (a, b) = (self.profile.name.as_deref(), profile.name.as_deref());
        let mut why = format!("Not one study: {} ran {} and {folder} ran {}", self.folder, profile_words(a), profile_words(b));
        if a == b {
            why.push_str(" (another profile with the same name)");
        }
        if same_names {
            why.push_str(": the same surfaces, but another profile");
        } else if shared {
            why.push_str(": the surfaces both hold are equal, but another profile");
        }
        why.push_str(". A profile is one study by its id, so a duplicated or edited copy is another. Export each profile's recordings separately.");
        Err(why)
    }
}

fn write_bundle(
    paths: &[PathBuf],
    excluded: &[ExcludedRecording],
    study: Option<&str>,
    parent: &Path,
    made: &mut Option<PathBuf>,
    written_at: chrono::DateTime<chrono::Local>,
    config_for: &dyn Fn(&Path) -> Option<OfflineFixationConfig>,
    on_step: &dyn Fn(u32),
) -> Result<StudyExportSummary, String> {
    // Folder made with the first included recording: a refused export makes none.
    let mut out: Option<(Joined, Joined, Joined, Joined)> = None;
    // What the folder's reader must know beyond `left_out`. Twin folders apart: an action sentence, listed before the per-recording ones.
    let mut warnings: Vec<String> = Vec::new();
    let mut twins: Vec<String> = Vec::new();
    // Highest bundle id per participant so far: two recordings of one participant never share an id.
    let mut used: HashMap<String, u32> = HashMap::new();
    let mut rows = 0usize;
    let mut gaze_rows = 0usize;
    let mut recordings = Vec::new();
    let mut first: Option<Study> = None;
    let mut left_out = Vec::new();
    // Only what the bundle holds: a left-out retake interleaves nothing.
    let mut joined: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for (index, dir) in paths.iter().enumerate() {
        // At the top: every path counts, whichever `continue` ended the one before.
        if index > 0 {
            on_step(u32::try_from(index).unwrap_or(u32::MAX));
        }
        // Before any `leave`: one folder listed twice is one recording, joined or left out once.
        if !seen.insert(std::fs::canonicalize(dir).unwrap_or_else(|_| dir.clone())) {
            continue;
        }
        let path = dir.display().to_string();
        let mut leave = |reason: String| left_out.push(LeftOutRecording { path: path.clone(), reason });
        let listed = listed_recording(dir, None, true);
        // Before the fixations status: a report can be current under rules this build cannot apply to its format, and re-analysis is refused.
        // Before the manifest read too: a missing, torn or other-format manifest is left out with the row's own sentence.
        if let Some(refusal) = &listed.analysis_refusal {
            leave(clause(refusal));
            continue;
        }
        // Only a manifest changed since the listing read it reaches the `else`.
        let Ok(manifest) = gazedeck_core::recording_format::ManifestFile::read(dir).map(|m| m.value) else { leave("its manifest cannot be read".into()); continue; };
        match read_fixations_status(dir, config_for(dir).as_ref()) {
            Ok(Some(s)) if s.current => {}
            Ok(Some(s)) => {
                leave(format!("its fixations are outdated: {}; analyse it again", super::outdated_cause::outdated_phrase(&s.outdated_causes, "fixation")));
                continue;
            }
            Ok(None) => { leave("it has no fixations yet".into()); continue; }
            Err(e) => { leave(format!("its fixations report cannot be read: {e}")); continue; }
        }
        let report = match Report::read(dir) {
            Ok(Some(r)) => r,
            Ok(None) => { leave("it has no fixations yet".into()); continue; }
            Err(e) => { leave(format!("its fixations report cannot be read: {e}")); continue; }
        };
        // Per device in the manifest, in report order.
        let devices = manifest.get("devices").and_then(|d| d.as_array().cloned()).unwrap_or_default();
        // Before any row is joined: a participant would otherwise appear in the CSVs with no device name to join.
        if devices.len() != report.source.len() {
            leave("its fixations report and manifest list different devices; analyse it again".into());
            continue;
        }
        // Every device's snapshots: a two-wearer recording may differ in its second. Parsed before
        // the recording can seed the study, so an unreadable one is left out, never weighed.
        let parsed: Result<Vec<Vec<SurfaceSnapshot>>, _> = devices.iter().map(|d| d.get("surfaces").map_or(Ok(Vec::new()), Vec::<SurfaceSnapshot>::deserialize)).collect();
        let Ok(snapshots) = parsed else { leave("its manifest cannot be read".into()); continue; };
        let profile = Profile::of(&listed);
        let quality = listed.quality;
        let folder = folder_name(dir);
        let (fixations, samples) = match renumbered(dir, &used, &folder) {
            Ok(both) => both,
            Err(e) => { leave(e); continue; }
        };
        // Opened before the recording can seed the study or advance an id: its gaze is joined whole or not at all.
        let session = match RecordedSession::open(dir) {
            Ok(s) => s,
            Err(e) => { leave(unopened(dir, &e)); continue; }
        };
        // A second manifest read: zip would drop a device silently if it disagreed with the report.
        if session.devices().len() != report.source.len() {
            leave("its fixations report and recording list different devices; analyse it again".into());
            continue;
        }
        // A stream cut after analysis still opens (partial rows are readable): its fixations would cover gaze the bundle lacks.
        // The report's own read count, not a classifier sample count, which may count other than one per row.
        if let Some((d, read, analysed)) = session.devices().iter().zip(&report.source).map(|(d, s)| (d, d.gazes().len(), s.gazes_rows)).find(|(_, read, analysed)| read != analysed) {
            // Label and folder: a two-wearer operator recopies the one device folder on disk.
            leave(format!("its gaze rows cannot be read: {} ({}) has {read} of {analysed} rows the analysis read; copy the recording again", d.label(), d.directory()));
            continue;
        }
        // Typed session id: a manifest device without one never opened above.
        let own: Vec<Option<&DeviceQuality>> = session.devices().iter().map(|d| quality.as_ref()?.device(d.device_id())).collect();
        // Included recordings only: one left out above never refuses the export.
        let study_of = first.get_or_insert_with(|| Study { index, folder: folder.clone(), profile: profile.clone(), surfaces: Vec::new() });
        study_of.admit(index, &folder, &profile, snapshots.into_iter().flatten().collect())?;
        for (p, n) in fixations.max_id {
            *used.entry(p).or_default() += n;
        }
        let (fixations_out, samples_out, notes_out, gaze_out) = match &mut out {
            Some(o) => o,
            None => {
                let name = study.or(study_of.profile.name.as_deref()).unwrap_or("study");
                let dest = made.insert(new_folder(parent, &format!("{} {}", folder_safe(name), written_at.format("%Y-%m-%d %H%M%S")))?);
                out.insert((
                    Joined::create(dest, FIXATIONS_CSV, &format!("{HEADER},recording"))?,
                    Joined::create(dest, FIXATION_SAMPLES_CSV, &format!("{SAMPLES_HEADER},recording"))?,
                    Joined::create(dest, NOTES_CSV_FILE, NOTES_BUNDLE_HEADER)?,
                    Joined::create(dest, SAMPLE_CSV_FILE, &format!("{SAMPLE_CSV_HEADER},recording,stimulus,segment"))?,
                ))
            }
        };
        fixations_out.push(&fixations.body)?;
        samples_out.push(&samples.body)?;
        let notes = NotesCsv::read(dir);
        if let Some(p) = notes.problem() {
            warnings.push(format!("{folder}: {p}"));
        }
        let recording = csv_field(&folder);
        // Open-ended here: an unclosed segment ends at each device's own last row, never the first device's.
        let segments = operator_segments(session.journal(), f64::INFINITY);
        // Position pairs device and report source (report built in device order); the report's
        // name and origin are the ones this wearer's fixations.csv rows carry, so notes join them on `timestamp`.
        let mut host_clocks = Vec::with_capacity(report.source.len());
        for (d, source) in session.devices().iter().zip(&report.source) {
            let clock = d.wall_to_device();
            if !notes.is_empty() {
                notes_out.push(&notes.bundle_rows(&source.participant, &folder, source.time_origin_device_ts, &clock))?;
            }
            let stimulus = StimulusSpans::new(&report.results, &source.participant);
            let segment = SegmentSpans::new(&segments, &clock);
            let rows = SampleRows { gazes: d.gazes(), surfaces: d.surfaces(), journal: session.journal(), device_id: d.device_id(), participant: &source.participant, clock: &clock };
            let placement = gaze_out.rows(|w| {
                SampleCsv::write_rows(w, &rows, |row, s| {
                    let t = row.device_ts.secs();
                    s.push(',');
                    s.push_str(&recording);
                    s.push(',');
                    s.push_str(stimulus.at(t));
                    s.push(',');
                    s.push_str(segment.at(t));
                })
            })?;
            gaze_rows += placement.rows;
            for w in SampleCsv::warnings(d.clock_probe_error(), &placement, &clock) {
                warnings.push(format!("{folder} ({}): {w}", source.participant));
            }
            // Null coverage keys need a reason in band: a contradicted probe read fine yet places nothing.
            let probe_error = d.clock_probe_error().map(str::to_owned).or_else(|| clock.probe_contradicted().then(|| PROBE_CONTRADICTED.to_owned()));
            host_clocks.push((placement, probe_error));
        }
        rows += fixations.rows;
        recordings.push(recording_entry(dir, &report, &manifest["software"]["build_commit"], &devices, quality.as_ref(), &own, &host_clocks));
        if let Some(twin) = joined.iter().find(|j| folder_name(j) == folder) {
            twins.push(format!(
                "{} and {} share the folder name {folder}, so the bundle's recording column cannot tell them apart; rename one folder and export again.",
                shown_path(twin),
                shown_path(dir)
            ));
        }
        joined.push(dir.clone());
    }
    // Before the finishing writes: they read manifests only, short beside the gaze.
    on_step(u32::try_from(paths.len()).unwrap_or(u32::MAX));
    let (Some((fixations_out, samples_out, notes_out, gaze_out)), Some(dest), Some(study_of)) = (out, made.clone(), first) else {
        let why: Vec<String> = left_out.iter().map(|l| format!("{}: {}", folder_name(Path::new(&l.path)), l.reason)).collect();
        return Err(format!("Nothing to export: no recording has current fixations ({}).", why.join("; ")));
    };
    fixations_out.finish()?;
    samples_out.finish()?;
    notes_out.finish()?;
    gaze_out.finish()?;
    let shared = super::shared_participants::shared_participants(&joined).shared;
    let sent = sent_exclusion_warnings(excluded, &joined, study_of.profile.id.as_deref());
    let warnings: Vec<String> = shared.into_iter().chain(twins).chain(sent).chain(warnings).collect();
    // One entry per surface name across the study (every snapshot equal: `Study::admit`).
    let surfaces: Vec<Value> = study_of
        .surfaces
        .iter()
        .map(|(s, _, _)| json!({ "name": s.name, "width_mm": s.width_mm, "height_mm": s.height_mm }))
        .collect();
    let manifest = json!({
        "gazedeck_bundle": BUNDLE_VERSION,
        "study": study.or(study_of.profile.name.as_deref()).unwrap_or("study"),
        "written_at": written_at.to_rfc3339(),
        "fixations_revision": provenance::FIXATIONS_REVISION,
        "surfaces": surfaces,
        "recordings": recordings,
        "left_out": left_out.iter().map(|l| json!({ "folder": folder_name(Path::new(&l.path)), "reason": l.reason })).collect::<Vec<_>>(),
        // The study's own decision, so a co-author can report it: another profile's never (a left-out recording may be of one).
        "excluded": excluded
            .iter()
            .filter(|e| study_of.profile.id.as_deref() == Some(e.profile_id.as_str()))
            .map(|e| json!({ "folder": folder_name(&e.path), "participants": e.participants, "in_bundle": joined.contains(&e.path) }))
            .collect::<Vec<_>>(),
        // The folder often reaches an analyst who never saw the result card.
        "warnings": &warnings,
    });
    let path = dest.join(GAZEPLOTTER_MANIFEST);
    gazedeck_core::recording_format::write_atomically(&path, serde_json::to_string_pretty(&manifest).unwrap_or_default().as_bytes())
        .map_err(|e| format!("{} could not be written: {e}", path.display()))?;
    Ok(StudyExportSummary { dir: dest.display().to_string(), recordings: recordings.len(), rows, gaze_rows, left_out, warnings })
}

/// One recording in `gazeplotter.json`: quality as the listing gives it, participants and stimuli
/// copied from its fixations report (never re-derived). `build_commit`: the manifest's `software.build_commit` verbatim (null if absent), the live rules its gaze rows were delivered under. `devices`: the manifest's, in report order, one per report source (caller checked); `own`: each one's quality entry by session device id; `None` only when the listing did not judge (`every_manifest_device_has_a_quality_entry`); `host_clocks`: how each one's gaze.csv `host_s` was placed, and why its probe placed none (unreadable, contradicted).
fn recording_entry(dir: &Path, report: &Report, build_commit: &Value, devices: &[Value], quality: Option<&RecordingQuality>, own: &[Option<&DeviceQuality>], host_clocks: &[(HostPlacement, Option<String>)]) -> Value {
    // The listing's device name (label, else type and serial), as its quality entry names it.
    let participants: Vec<Value> = report
        .source
        .iter()
        .zip(devices)
        .zip(own)
        .zip(host_clocks)
        .map(|(((s, d), q), (c, probe_error))| {
            json!({
                "name": s.participant, "device": manifest_device_name(d), "time_origin_device_ts": s.time_origin_device_ts, "quality": q,
                "host_clock": c.clock, "host_s_empty_rows": c.empty_rows, "gaze_rows": c.rows,
                "probe_starts_late_s": c.probe_starts_late_s, "probe_stops_early_s": c.probe_stops_early_s, "clock_probe_error": probe_error,
            })
        })
        .collect();
    let stimuli: Vec<Value> = report
        .results
        .iter()
        .flat_map(|r| {
            r.surfaces.iter().map(move |s| {
                json!({
                    "csv_stimulus": s.csv_stimulus, "stimulus": r.stimulus, "surface": s.name,
                    "participant": r.participant, "device_start": r.device_start, "device_end": r.device_end,
                })
            })
        })
        .collect();
    json!({
        "folder": folder_name(dir),
        "session_id": report.session_id,
        "build_commit": build_commit,
        "quality": quality,
        "participants": participants,
        "stimuli": stimuli,
    })
}

/// `participants[].clock_probe_error` of a probe that read fine but some gaze row would arrive before capture under it.
const PROBE_CONTRADICTED: &str = "the clock probe disagrees with the gaze timestamps (samples would arrive before they were captured), so gaze arrival places host_s";

/// Sentences for the study's exclusions the bundle holds (sent on request), of its own profile: which rows to drop for the study's own sample.
/// A folder name another bundled recording shares gets no drop clause: the recording column cannot tell them apart (the twins sentence asks for a rename).
fn sent_exclusion_warnings(excluded: &[ExcludedRecording], joined: &[PathBuf], profile_id: Option<&str>) -> Vec<String> {
    let named = |e: &ExcludedRecording| format!("{} ({})", folder_name(&e.path), e.participants.join(", "));
    let held = excluded.iter().filter(|e| profile_id == Some(e.profile_id.as_str()) && joined.contains(&e.path));
    let (twinned, droppable): (Vec<&ExcludedRecording>, Vec<&ExcludedRecording>) =
        held.partition(|e| joined.iter().filter(|j| folder_name(j) == folder_name(&e.path)).count() > 1);
    let mut out = Vec::new();
    if !droppable.is_empty() {
        out.push(format!(
            "Exported on request although the study excludes them: {}. To report the study's own sample, drop their rows by the recording column in fixations.csv, fixation_samples.csv, notes.csv and gaze.csv.",
            droppable.iter().map(|e| named(e)).collect::<Vec<_>>().join(", ")
        ));
    }
    if !twinned.is_empty() {
        out.push(format!(
            "Exported on request although the study excludes them: {}. Another bundled recording shares each folder name, so their rows cannot be told apart by the recording column; rename the folder and export again to drop them.",
            twinned.iter().map(|e| named(e)).collect::<Vec<_>>().join(", ")
        ));
    }
    out
}

/// Under one gaze period (Neon 5 ms, G3 10-20 ms): span bounds come back from the report's JSON, whose parse may land 1 ULP off the row's stamp.
const SPAN_SLACK_S: f64 = 1e-6;

/// One device's gaze.csv `stimulus` text, CSV-quoted once per result, not per row.
struct StimulusSpans {
    /// `(start, end, text)` with slack applied, latest result first: an overlap reads the later result.
    spans: Vec<(f64, f64, String)>,
    session: String,
}

impl StimulusSpans {
    fn new(results: &[StimulusResult], participant: &str) -> Self {
        let spans = results
            .iter()
            .rev()
            .filter(|r| r.participant == participant && !r.is_whole_session())
            .filter_map(|r| Some((r.device_start? - SPAN_SLACK_S, r.device_end? + SPAN_SLACK_S, csv_field(&r.stimulus))))
            .collect();
        Self { spans, session: csv_field(SESSION_STIMULUS) }
    }

    /// The fixations.csv stimulus (surface suffix aside) at device time `t`: the validation whose sample span holds it, else `Session`. One device's validation windows never overlap.
    fn at(&self, t: f64) -> &str {
        self.spans.iter().find(|(start, end, _)| *start <= t && t <= *end).map_or(&self.session, |s| &s.2)
    }
}

/// One device's gaze.csv `segment` text per elementary interval: a row looks up, never joins.
struct SegmentSpans {
    /// Every finite segment bound on the device clock, sorted, distinct.
    bounds: Vec<f64>,
    /// `texts[i]` holds over `[bounds[i - 1], bounds[i])`; `texts[0]` before the first bound.
    texts: Vec<String>,
}

impl SegmentSpans {
    /// `segments` in start order, journal order on ties (`operator_segments`). Untoleranced bounds: computed here, never reparsed.
    fn new(segments: &[OperatorSegment], clock: &WallToDevice) -> Self {
        // Each journal stamp mapped alone, never as a `span` pair: back-to-back segments share one stamp and must share its device time, though a probe step near another bound would move a pair to gaze arrival.
        let mut spans: Vec<(f64, f64, &str)> = segments
            .iter()
            .filter_map(|s| {
                let start = clock.device_at(s.wall_start)?;
                let end = if s.wall_end.is_finite() { clock.device_at(s.wall_end)? } else { f64::INFINITY };
                Some((start, end, s.kind.as_str()))
            })
            .collect();
        // Stable: tied starts keep journal order.
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut bounds: Vec<f64> = spans.iter().flat_map(|s| [s.0, s.1]).filter(|b| b.is_finite()).collect();
        bounds.sort_by(f64::total_cmp);
        bounds.dedup();
        let texts = std::iter::once(String::new())
            .chain(bounds.iter().map(|&b| {
                let mut kinds: Vec<&str> = Vec::new();
                // A kind nested in itself reads once.
                for &(start, end, kind) in &spans {
                    if start <= b && b < end && !kinds.contains(&kind) {
                        kinds.push(kind);
                    }
                }
                csv_field(&kinds.join("|"))
            }))
            .collect();
        Self { bounds, texts }
    }

    /// Kinds of the segments holding device time `t`, `|` between, in start order; empty outside every segment.
    fn at(&self, t: f64) -> &str {
        &self.texts[self.bounds.partition_point(|&b| b <= t)]
    }
}

/// Why a recording with current fixations does not open: its gaze, else what failed, as [`shown_error`](super::shown_error::shown_error): a bundle is shared.
fn unopened(dir: &Path, e: &gazedeck_analysis::AnalysisError) -> String {
    use gazedeck_analysis::AnalysisError;
    let gaze = matches!(e, AnalysisError::Io { path, .. } | AnalysisError::Json { path, .. } if path.file_name().is_some_and(|n| n == gazedeck_core::recording_format::GAZES_FILE));
    let what = if gaze { "its gaze rows" } else { "its recording" };
    format!("{what} cannot be read: {}", super::shown_error::shown_error(dir, e))
}

/// A refusal sentence as a left-out reason: after "Left out: <label>, ", so lowercase first letter, and no full stop (the GUI adds it).
fn clause(sentence: &str) -> String {
    let s = sentence.trim_end_matches('.');
    let mut c = s.chars();
    c.next().map(|f| f.to_lowercase().chain(c).collect()).unwrap_or_default()
}

/// `parent/folder`: tells apart two recordings of one folder name without an absolute path in a shareable bundle.
fn shown_path(dir: &Path) -> String {
    match dir.parent().map(folder_name).filter(|p| !p.is_empty()) {
        Some(parent) => format!("{parent}/{}", folder_name(dir)),
        None => folder_name(dir),
    }
}

fn folder_name(dir: &Path) -> String {
    let name = |d: &Path| d.file_name().map(|n| n.to_string_lossy().into_owned());
    // `..` has no file name; resolve it so no absolute path reaches a shareable bundle.
    name(dir).or_else(|| std::fs::canonicalize(dir).ok().and_then(|d| name(&d))).unwrap_or_else(|| dir.display().to_string())
}

/// The study name as a folder name on every OS: letters, digits, space, `-`, `_`, `.`; others `_`.
fn folder_safe(study: &str) -> String {
    let s: String = study
        .trim()
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.') { c } else { '_' })
        .collect();
    let s = s.trim_matches(|c| c == '.' || c == ' ').to_string();
    if s.is_empty() { "study".into() } else { s }
}

#[cfg(test)]
mod unopened_tests {
    use gazedeck_analysis::recorded_session::RecordedSession;
    use gazedeck_core::recording_format::MANIFEST_FILE;

    /// A bundle is shared: a torn or missing manifest is named relative to its recording, never by host path.
    #[test]
    fn unopened_names_the_manifest_relative_to_its_recording() {
        let root = std::env::temp_dir().join(format!("unopened-manifest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let reason = |name: &str, manifest: Option<&str>| {
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            if let Some(text) = manifest {
                std::fs::write(dir.join(MANIFEST_FILE), text).unwrap();
            }
            let e = RecordedSession::open(&dir).err().expect("refused");
            (super::unopened(&dir, &e), dir.display().to_string())
        };
        let (torn, dir) = reason("torn", Some("{\"session_id\": "));
        assert!(torn.starts_with("its recording cannot be read: manifest.json: "), "{torn}");
        assert!(!torn.contains(&dir) && !torn.contains(&root.display().to_string()), "{torn}");
        let (missing, _) = reason("missing", None);
        assert_eq!(missing, "its recording cannot be read: manifest.json: not found");
        let (format, dir) = reason("format", Some(r#"{"schema_version": "0.9", "session_id": "x", "devices": []}"#));
        assert!(format.starts_with("its recording cannot be read: ") && format.contains("0.9"), "{format}");
        assert!(!format.contains(&dir), "{format}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
