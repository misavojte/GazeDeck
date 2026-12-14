//! `RecordingQuality`: one word for how far a finished recording can be trusted (integrity, calibration,
//! gaze data loss, scene timing, validation), and every sentence that set it. Both clients show it as given.

pub use gazedeck_analysis::recording_quality::{DeviceQuality, QualityWord, RecordingQuality};

use gazedeck_analysis::recorded_session::JournalRow;
use gazedeck_analysis::reproject::{scene_lag_for, scene_lag_in_force_at, SceneLagSource};
use gazedeck_core::device::DeviceType;
use gazedeck_core::recording_format::JournalEvent;
use gazedeck_core::validation::EpisodeVerdict;

use super::listing::RecordedSessionInfo;
use super::validation::{NewestEpisode, NewestState};

/// Also true when an episode ran but its artefact was never written: the journal is not read for it.
pub(crate) const NOT_VALIDATED: &str =
    "Not validated: no saved validation episode in this recording, so its accuracy is not measured.";

/// Share of a device's recorded gaze samples marked invalid by the tracker above which the
/// recording reads check: common participant-exclusion line (20-30%), stated in the sentence. Check, not problem: the line is
/// the lab's, and a word-filtering analyst would otherwise drop a 26% participant under a 30% criterion. Problem = nothing on a
/// surface to analyse whatever the criterion: no gaze sample, none valid, or surface never registered.
/// Lost = footer `q3_data_loss` c1 only: Neon = glasses not worn (blinks stay valid), G3 = no
/// gaze2d, blinks included; the sentence names which per tracker. c2 (NoAnchor, Stale, OffPlane: surface out of view,
/// pose refused, or gaze ray missing the plane) is behaviour in mobile eye tracking: reported, never counted. c3 (freshness drops,
/// Lead) left out, offline reprojection recovers all of it. `validity_unknown` is not loss.
pub(crate) const GAZE_LOSS_CHECK_SHARE: f64 = 0.25;

/// After `{device}: `. Mechanism, not a size: cost ~ head angular speed x lag, and lag differs by tracker and session, so no one figure holds for every device.
pub(crate) const LAG_NOT_MEASURED: &str = "this recording's journal holds no measured gaze-to-scene lag, so gaze is mapped without one. While the head turns, the uncorrected lag shifts gaze against the scene: surface error grows with head speed times the lag.";

/// After `{device}: `. `DeviceValidationSummary::timed_lag_ms` (an artefact's usable nod lag), no journal row applying it: lost tail, or
/// device gone before live applied it (`session::episodes`), so the sentence does not claim live applied it.
pub(crate) const LAG_LOST_FROM_JOURNAL: &str = "gaze is mapped without a gaze-to-scene lag: the validation file holds a usable one, but this recording's journal has no row applying it.";

/// The counts of footer `q3_data_loss` the quality word reads, by their footer names; serde skips the rest.
#[derive(Debug, Clone, Copy, serde::Deserialize)]
pub(crate) struct LossCounts {
    pub(crate) samples: u64,
    pub(crate) c1_tracker_invalid: u64,
    pub(crate) c2_registration_failed: u64,
}

/// Footer `time_echo` counts the quality word reads.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ProbeCounts {
    /// `samples`: batch summaries.
    pub(crate) batches: usize,
    /// `exchanges_recorded`: raw exchanges, warm-ups and those of failed batches included.
    pub(crate) exchanges: u64,
}

/// One recorded device's footer as the quality word reads it: gaze loss (`q3_data_loss`) and clock probe (`time_echo`).
pub(crate) struct DeviceFooter {
    /// As the datasheet sentence names it.
    pub(crate) device: String,
    /// Footer's, else manifest's; `None`: neither gives one, said to every device.
    pub(crate) device_id: Option<u32>,
    /// Matched manifest device's `device_type`; `None`: no manifest device matched or type unknown, no tracker clause said.
    pub(crate) tracker: Option<DeviceType>,
    /// `None`: footer has no counts.
    pub(crate) counts: Option<LossCounts>,
    /// `None`: footer has no `time_echo` block.
    pub(crate) probe: Option<ProbeCounts>,
}

/// `GAZE_LOSS_CHECK_SHARE` as the sentences print it.
fn loss_line() -> String {
    format!("{:.0}%", GAZE_LOSS_CHECK_SHARE * 100.0)
}

/// `num / den` in tenths of a percent, rounded up or to nearest; integer, so 30% never prints 30.1. Parts rounded: they may differ from the total by 0.1.
fn tenths(num: u64, den: u64, up: bool) -> String {
    let (n, d) = (u128::from(num) * 1000, u128::from(den));
    let t = if up { n.div_ceil(d) } else { (n + d / 2) / d };
    format!("{}.{}%", t / 10, t % 10)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Problem,
    Check,
    Note,
}

/// One sentence and the device it is about; `None`: about every device.
struct Reason {
    device: Option<u32>,
    level: Level,
    /// Said by [`push_timing_sentences`]: picks the usable sentence.
    timing: bool,
    text: String,
}

/// Every reason in push order; the fold sorts by level, stable.
#[derive(Default)]
struct Said(Vec<Reason>);

impl Said {
    fn push(&mut self, device: Option<u32>, level: Level, text: String) {
        self.0.push(Reason { device, level, timing: false, text });
    }
}

/// What c1 counts on this tracker, appended to the check sentence. Exhaustive: a new tracker must say its meaning.
fn invalid_means(tracker: Option<DeviceType>) -> &'static str {
    match tracker {
        Some(DeviceType::Neon) => " Neon marks gaze invalid only while the glasses are not worn: blinks stay valid and are not in this share.",
        Some(DeviceType::TobiiG3) => " G3 marks gaze invalid whenever it reports no gaze, blinks included, so blinks count toward this share.",
        None => "",
    }
}

fn push_gaze_loss_sentences(loss: &[DeviceFooter], said: &mut Said) {
    for l in loss {
        let (d, id) = (&l.device, l.device_id);
        match l.counts {
            None => said.push(
                id,
                Level::Check,
                format!("{d}: footer.json has no gaze data loss counts, so how many recorded gaze samples the tracker marked invalid is unknown."),
            ),
            Some(LossCounts { samples: 0, .. }) => said.push(id, Level::Problem, format!("{d}: no gaze samples recorded.")),
            Some(LossCounts { samples: n, c1_tracker_invalid: c1, .. }) if c1 >= n => said.push(
                id,
                Level::Problem,
                format!("{d}: no valid gaze sample recorded: the tracker marked every recorded gaze sample invalid.{}", invalid_means(l.tracker)),
            ),
            Some(LossCounts { samples: n, c1_tracker_invalid: c1, c2_registration_failed: c2, .. }) => {
                // Unrounded compare; the total prints rounded up, so a share over the line never reads as on it.
                if c1 as f64 > GAZE_LOSS_CHECK_SHARE * n as f64 {
                    said.push(
                        id,
                        Level::Check,
                        format!(
                            "{d}: {} of recorded gaze samples were marked invalid by the tracker, over the {} that reads check.{}",
                            tenths(c1, n, true),
                            loss_line(),
                            invalid_means(l.tracker)
                        ),
                    );
                }
                // Zero projected: setup failure (wrong profile, no tags in view), not behaviour. A recording stopped before the first pose reads it too: nothing on a surface either way.
                // c3 (freshness drops) not read: such a sample had a pose, offline reprojection recovers it, so the surface did register.
                if c1.saturating_add(c2) == n {
                    said.push(id, Level::Problem, format!("{d}: no recorded gaze sample was projected onto a surface live (surface never registered)."));
                }
                if c2 > 0 {
                    said.push(
                        id,
                        Level::Note,
                        format!(
                            "{d}: {} of recorded gaze samples had no usable surface pose live (surface out of view, its pose refused, or the gaze ray missing its plane). Time without a usable surface pose is not counted toward check; gaze that meets a surface's plane outside its bounds is projected and not in this share.",
                            tenths(c2, n, false)
                        ),
                    );
                }
            }
        }
    }
}

/// Dyad or more: a device without a probe reading has gaze timed by arrival on the host, against partners on their device clocks.
/// Proxy for the export's choice (`WallToDevice`, raw `clock_probe` rows): the listing reads no sidecar, so footer summaries and
/// `exchanges_recorded` both zero; raw exchanges without a summary may still give export a probe, then nothing said here. A probe the
/// export finds contradicted is not seen here (export warning says it). One device: no cross-stream timing to judge.
fn push_probe_sentences(footer: &[DeviceFooter], said: &mut Said) {
    if footer.len() < 2 {
        return;
    }
    for f in footer.iter().filter(|f| f.probe.is_some_and(|p| p.batches == 0 && p.exchanges == 0)) {
        said.push(
            f.device_id,
            Level::Check,
            format!("{}: no clock probe reading in this recording, so its gaze is timed on the recording computer by arrival (late by the network delay); timing against the other trackers may be off by tens of ms.", f.device),
        );
    }
}

/// Scene timing per device, from the lag re-analysis uses (`scene_lag_for` over the whole journal). Own rows beat carried ones, so the source class (own, carried, none) is the one every stimulus gets (classify.rs per stimulus); only the value varies, compared below at the recording start. `journal`: `None` when unread or unreadable, already a stated reason: nothing said. Device set = manifest devices plus validation devices (a malformed manifest still lists episodes).
/// - `None` or `Carried` with an episode in this recording: check, whatever the profile (the episode is judged regardless of it). Kept beside the newest episode's verdict sentence: the nod's NoHeadMotion (or any unusable lag) is not an episode verdict, so no verdict sentence names it; verdict = accuracy, this = timing, two consequences, both said. With the artefact's lag usable (`timed_lag_ms`), the sentence says the journal lost it and names that lag.
/// - `Carried` without an episode: note. Measured but live started at another lag: note (gaze.csv rows before the episode ran at the start lag).
/// - `None` without an episode: nothing; "Not validated" or the validation-off sentence says it.
fn push_timing_sentences(info: &RecordedSessionInfo, journal: Option<&[JournalRow]>, said: &mut Said) {
    let Some(rows) = journal else { return };
    let from = said.0.len();
    let validated = info.validation.as_ref().map_or(&[][..], |vs| vs.devices.as_slice());
    let manifest = info.devices.iter().map(|d| (d.device_id, d.label.as_str()));
    let only_validated = validated
        .iter()
        .filter(|v| !info.devices.iter().any(|d| d.device_id == v.device_id))
        .map(|v| (v.device_id, v.device.as_str()));
    for (id, d) in manifest.chain(only_validated) {
        // The device's own start row: `SceneLagInForce` is written only at recording start, whatever rows precede it.
        let start = rows.iter().find(|r| matches!(r.row, JournalEvent::SceneLagInForce { device_id, .. } if device_id == id)).map(|r| r.wall_ts);
        let est = scene_lag_for(rows, id, f64::INFINITY, f64::INFINITY);
        let episode = est.episode_id.as_deref().unwrap_or_default();
        let scored = validated.iter().find(|v| v.device_id == id && v.newest.is_some());
        match (est.source, start) {
            (SceneLagSource::Carried, _) => {
                let lag = est.lag_ms;
                let carried = format!("{d}: gaze is mapped with a scene lag of {lag:.1} ms carried from an earlier recording on this connection (episode {episode})");
                match scored.and_then(|v| v.timed_lag_ms) {
                    Some(own) => said.push(
                        Some(id),
                        Level::Check,
                        format!("{carried}: the validation file holds a usable lag of its own ({own:.1} ms), but this recording's journal has no row applying it, so re-analysis uses the carried one."),
                    ),
                    _ => {
                        let level = if scored.is_some() { Level::Check } else { Level::Note };
                        said.push(Some(id), level, format!("{carried}, not measured in this one; the headset may have been refitted since."));
                    }
                }
            }
            // No start row: the lag live started at is not journalled, nothing to compare.
            // Only the span before the first nod can differ: live and re-analysis both step at each applied row after it. A lag that varies within a stimulus must re-check this.
            (SceneLagSource::MeasuredBefore, Some(start)) => {
                let live_ms = scene_lag_in_force_at(rows, id, start) * 1000.0;
                // The lag fixations re-analysis gives a stimulus starting with the recording (classify.rs per stimulus), not the latest row.
                let re = scene_lag_for(rows, id, start, start);
                // Below print precision: the same lag.
                if (live_ms - re.lag_ms).abs() >= 0.05 {
                    // The start lag holds only until the first applied episode, not the latest.
                    let first = rows
                        .iter()
                        .find_map(|r| match &r.row {
                            JournalEvent::SceneLagApplied { device_id, episode_id, .. } if *device_id == id => Some(episode_id.as_str()),
                            _ => None,
                        })
                        .unwrap_or(episode);
                    said.push(
                        Some(id),
                        Level::Note,
                        format!(
                            "{d}: live gaze (gaze.csv) before validation episode {first} ran at a scene lag of {live_ms:.1} ms; re-analysis uses {:.1} ms there.",
                            re.lag_ms
                        ),
                    );
                }
            }
            (SceneLagSource::None, _) => {
                let Some(v) = scored else { continue };
                said.push(Some(id), Level::Check, format!("{d}: {}", if v.timed_lag_ms.is_some() { LAG_LOST_FROM_JOURNAL } else { LAG_NOT_MEASURED }));
            }
            (SceneLagSource::MeasuredBefore, None) | (SceneLagSource::FirstMeasuredLater | SceneLagSource::Given, _) => {}
        }
    }
    for r in &mut said.0[from..] {
        r.timing = true;
    }
}

/// Every recorded device by id and name, in order: manifest, validation-only, then footer-only (gaze loss of a device the manifest lacks, or a torn manifest).
/// Manifest devices always present: exporters rely on it (`every_manifest_device_has_a_quality_entry`).
fn device_set(info: &RecordedSessionInfo, loss: &[DeviceFooter]) -> Vec<(u32, String)> {
    let mut set: Vec<(u32, String)> = info.devices.iter().map(|d| (d.device_id, d.label.clone())).collect();
    let validation = info.validation.as_ref().map_or(&[][..], |vs| vs.devices.as_slice());
    for (id, name) in validation.iter().map(|v| (v.device_id, &v.device)).chain(loss.iter().filter_map(|l| Some((l.device_id?, &l.device)))) {
        if !set.iter().any(|(i, _)| *i == id) {
            set.push((id, name.clone()));
        }
    }
    set
}

/// `"{k} validation file(s) could not be read: ..."`.
fn unreadable_sentence(files: &[&str]) -> String {
    let k = files.len();
    format!("{k} validation file{} could not be read: {}.", if k == 1 { "" } else { "s" }, files.join("; "))
}

/// Analysis refusal first (unreadable manifest or unknown format; problem, every device: nothing in this build applies to it; another format is not judged), then integrity, datasheet calibration (`datasheet`: id and name of each device on it), gaze loss per device (`loss`), scene timing (`journal`, [`push_timing_sentences`]), then validation per tracker by
/// its newest episode (`NewestEpisode::usable` = `EpisodeVerdict::usable`, the one severity anchor).
/// Each reason is scoped to its device at birth; one fold gives the recording word and each device's, so a partner's fault never sets a clean wearer's word.
/// `validates`: the recording's profile had validation on (manifest `profile.validation_enabled`).
pub(crate) fn recording_quality(
    info: &RecordedSessionInfo,
    validates: bool,
    loss: &[DeviceFooter],
    datasheet: &[(Option<u32>, String)],
    journal: Option<&[JournalRow]>,
) -> RecordingQuality {
    let set = device_set(info, loss);
    let name = |id: u32| set.iter().find(|(i, _)| *i == id).map(|(_, n)| n.as_str());
    let mut said = Said::default();
    // Unclosed, or incomplete beyond its devices (journal or consumer rows lost): every device's data may be missing. Closed with completeness unknown: look before trusting.
    let devices_only = info.integrity.as_ref().is_some_and(|i| i.journal_complete && i.consumer_complete);
    let whole = if !info.closed || (info.complete == Some(false) && !devices_only) { Level::Problem } else { Level::Check };
    if let Some(r) = &info.analysis_refusal {
        said.push(None, Level::Problem, r.clone());
    }
    // An incomplete device's line, kept to that device; labelled as the listing's `problems` say it (manifest name, else footer label).
    for d in info.integrity.iter().flat_map(|i| &i.devices).filter(|d| !d.complete) {
        said.push(Some(d.device_id), Level::Problem, d.problem(&d.label));
    }
    for p in &info.wide_problems {
        said.push(None, whole, p.clone());
    }
    for (id, own_name) in datasheet {
        let n = id.and_then(name).unwrap_or(own_name);
        said.push(*id, Level::Check, format!("{n}: solved under datasheet camera values, not the unit's own calibration. The surface coordinates carry the datasheet's error."));
    }
    push_gaze_loss_sentences(loss, &mut said);
    push_probe_sentences(loss, &mut said);
    push_timing_sentences(info, journal, &mut said);
    match &info.validation {
        // A refused recording's episodes are unread, not absent.
        None if validates && info.analysis_refusal.is_none() => said.push(None, Level::Check, NOT_VALIDATED.to_string()),
        None => {}
        Some(vs) => {
            // A file tied to a device outside the set is said to every device.
            let tie = |u: &super::validation::UnreadableLine| u.device.filter(|i| name(*i).is_some());
            let files = |of: Option<u32>| -> Vec<&str> { vs.unreadable.iter().filter(|u| tie(u) == of).map(|u| u.line.as_str()).collect() };
            // One cause, one sentence: a device's newest-unreadable file is said in its newest sentence, not again as a file.
            let unreadable_newest = |id: u32| vs.devices.iter().any(|d| d.device_id == id && d.newest.as_ref().is_some_and(|e| e.state == NewestState::Unreadable));
            let in_newest = |u: &super::validation::UnreadableLine, id: u32| unreadable_newest(id) && u.newest_of.contains(&id);
            // An untied file stays with every device whose newest sentence does not name it.
            let untied: Vec<&str> = vs
                .unreadable
                .iter()
                .filter(|u| tie(u).is_none() && (set.is_empty() || !set.iter().all(|(id, _)| in_newest(u, *id))))
                .map(|u| u.line.as_str())
                .collect();
            if !untied.is_empty() {
                said.push(None, Level::Check, unreadable_sentence(&untied));
            }
            for (id, n) in &set {
                let f: Vec<&str> = vs.unreadable.iter().filter(|u| tie(u) == Some(*id) && !in_newest(u, *id)).map(|u| u.line.as_str()).collect();
                if !f.is_empty() {
                    said.push(Some(*id), Level::Check, format!("{n}: {}", unreadable_sentence(&f)));
                }
            }
            for d in &vs.devices {
                let n = name(d.device_id).unwrap_or(&d.device);
                match &d.newest {
                    Some(e) if e.state == NewestState::Unreadable => {
                        let f: Vec<&str> = vs.unreadable.iter().filter(|u| u.newest_of.contains(&d.device_id)).map(|u| u.line.as_str()).collect();
                        let s = if f.is_empty() { format!("{n}: newest validation episode unreadable.") } else { format!("{n}: newest validation episode unreadable: {}", unreadable_sentence(&f)) };
                        said.push(Some(d.device_id), Level::Check, s);
                    }
                    Some(e) => newest(d.device_id, n, e, &mut said),
                    None if validates => said.push(Some(d.device_id), Level::Check, format!("Not validated on {n}: no saved validation episode.")),
                    None => {}
                }
            }
            // A device the summary lacks (manifest unreadable: known from the footer) has no episode either, unless a file of its own was unreadable (said above).
            if validates {
                for (id, n) in set.iter().filter(|(id, _)| !vs.devices.iter().any(|d| d.device_id == *id) && files(Some(*id)).is_empty()) {
                    said.push(Some(*id), Level::Check, format!("Not validated on {n}: no saved validation episode."));
                }
            }
        }
    }
    // A reason about a device outside the set reaches every device, never none.
    for r in &mut said.0 {
        r.device = r.device.filter(|id| name(*id).is_some());
    }
    // Own episode only: a partner's validation never makes this device read validated.
    let own_validated = |id: u32| info.validation.as_ref().is_some_and(|vs| vs.devices.iter().any(|d| d.device_id == id && d.newest.is_some()));
    let all: Vec<&Reason> = said.0.iter().collect();
    // Validated only when every wearer of the full set (manifest, validation, loss) is, so the recording's usable sentence never contradicts a wearer's.
    let validated = if set.is_empty() { info.validation.is_some() } else { set.iter().all(|(id, _)| own_validated(*id)) };
    let (word, reasons) = fold(&all, validated);
    let devices = set
        .iter()
        .map(|(id, n)| {
            let mine: Vec<&Reason> = said.0.iter().filter(|r| r.device.is_none_or(|d| d == *id)).collect();
            let (word, reasons) = fold(&mine, own_validated(*id));
            DeviceQuality { device_id: *id, device: n.clone(), word, reasons }
        })
        .collect();
    RecordingQuality { word, reasons, devices }
}

/// Word and sentences: problem, check, the usable sentence when nothing set the word (`validated`: this scope has a newest episode), then notes.
fn fold(reasons: &[&Reason], validated: bool) -> (QualityWord, Vec<String>) {
    let at = |l: Level| reasons.iter().filter(move |r| r.level == l).map(|r| r.text.clone());
    let mut out: Vec<String> = at(Level::Problem).chain(at(Level::Check)).collect();
    let word = if reasons.iter().any(|r| r.level == Level::Problem) {
        QualityWord::Problem
    } else if reasons.iter().any(|r| r.level == Level::Check) {
        QualityWord::Check
    } else {
        let line = loss_line();
        out.push(if validated && reasons.iter().any(|r| r.timing) {
            format!("Closed and complete, validated, at most {line} of recorded gaze samples marked invalid by the tracker, no calibration caveat; see the scene timing note.")
        } else if validated {
            format!("Closed and complete, validated, at most {line} of recorded gaze samples marked invalid by the tracker, no calibration or validation caveat.")
        } else {
            format!("Closed and complete, at most {line} of recorded gaze samples marked invalid by the tracker, no calibration caveat. Validation was off in this recording's profile, so accuracy and scene timing are not measured.")
        });
        QualityWord::Usable
    };
    out.extend(at(Level::Note));
    (word, out)
}

/// A usable newest fails at most `some_unmatched` and `accuracy_over_threshold` (every other
/// condition is untrusted or unmeasured): each gets its own sentence. A not-usable one names
/// its cause = worst condition (`EpisodeVerdict::of`), as the live badge does.
fn newest(id: u32, device: &str, n: &NewestEpisode, said: &mut Said) {
    let (m, t) = (n.matched, n.total);
    let id = Some(id);
    match n.state {
        NewestState::NotSaved => said.push(id, Level::Check, format!("{device}: newest validation episode not saved.")),
        // Said with its files by the caller.
        NewestState::Unreadable => {}
        NewestState::Scored if !n.usable => {
            let cause = unusable_cause(n.verdict);
            said.push(id, Level::Problem, format!("{device}: newest validation episode not usable: {cause} ({m}/{t} targets matched)."));
        }
        NewestState::Scored => {
            if n.inaccurate {
                said.push(
                    id,
                    Level::Check,
                    format!("{device}: newest validation episode inaccurate: median accuracy above the study's threshold ({m}/{t} targets matched)."),
                );
            }
            if m < t {
                said.push(id, Level::Check, format!("{device}: newest validation episode matched {m} of {t} targets."));
            }
        }
    }
}

/// Why a scored newest is not usable. Holds the GUI badge word (`verdictWord`, episode-verdict.ts) so
/// Analyse and the live badge name one episode alike; analyse.spec pins the pair.
fn unusable_cause(verdict: Option<EpisodeVerdict>) -> &'static str {
    match verdict {
        Some(EpisodeVerdict::PointsStepShort) => "points step too short",
        Some(EpisodeVerdict::PointsStepTruncated) => "points step cut off at the capture cap",
        Some(EpisodeVerdict::BeyondLayoutReach) => "too far from the targets to tell them apart",
        Some(EpisodeVerdict::NoneMatched) => "no target matched",
        // Trusted verdict, not usable: no matched target has an accuracy.
        Some(EpisodeVerdict::SomeUnmatched | EpisodeVerdict::AccuracyOverThreshold | EpisodeVerdict::AllMatched) | None => {
            "no matched target has an accuracy"
        }
    }
}
