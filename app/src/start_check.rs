//! Whether a session may start, for every client: each pre-flight check's level (ok, warn, block) and
//! the fact behind it ([`check_start`]). The GUI words and lays the checks out as tiles, the CLI's
//! `record` and `start check` print them, [`GazeDeck::start_session`](crate::GazeDeck::start_session)
//! refuses what blocks. Pure: no lock, no file; the caller gathers [`StartFacts`].

use std::collections::HashSet;
use std::fmt;

use gazedeck_core::camera::{CalibrationMiss, CalibrationSource};
use crate::config::StudyProfile;
use gazedeck_core::device::BatteryBand;
use serde::{Deserialize, Serialize};

use crate::status::{BroadcasterStatus, DeviceStatus};

/// Under this much free space on the recordings drive the disk check warns `low`.
pub const LOW_DISK_BYTES: u64 = 10 * 1024 * 1024 * 1024;
/// Under this much it warns `critical`: a long recording may run out.
pub const CRITICAL_DISK_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// What a start is decided on. A client sends what it shows (status rows of the listed devices, the active profile, the name field, its recordings list, its free disk read); the app's own gate fills the same from its state.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct StartFacts {
    pub profile: Option<StudyProfile>,
    /// Status rows of the trackers the start would use: the tracker count is their count.
    pub devices: Vec<DeviceStatus>,
    pub broadcaster: BroadcasterStatus,
    /// `SystemStatus::records`.
    pub records: bool,
    /// `SystemStatus::validates`.
    pub validates: bool,
    /// The session name as typed.
    pub label: String,
    /// Labels of the active profile's recordings.
    pub recorded_labels: Vec<String>,
    /// Format of each active-profile recording this build refuses by format and that was never exported (listing `other_format` where `counts_at_start`); absent: none.
    #[serde(default)]
    pub other_format: Vec<String>,
    /// `null` when free space could not be read.
    pub free_disk: Option<FreeDisk>,
}

/// One free-disk reading: bytes this process can write where recordings go, and the folder queried.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct FreeDisk {
    pub bytes: u64,
    /// The folder queried: the open recording's, else the nearest existing ancestor of the sessions folder.
    pub measured_dir: String,
    /// No recording open and the walk climbed above the log folder (log folder absent): `bytes` belong to whatever volume holds `measured_dir`, on Unix the system disk under an unmounted drive's mount point. A removed Windows drive letter is a failed read instead.
    pub log_folder_missing: bool,
}

/// `block` refuses the start; `warn` never does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum StartLevel {
    Ok,
    Warn,
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum DiskBand {
    Normal,
    /// Under [`LOW_DISK_BYTES`].
    Low,
    /// Under [`CRITICAL_DISK_BYTES`].
    Critical,
}

/// The fact a check stands on, with what a client words it from. Device labels are the label, else the name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum StartFact {
    /// No profile, or its surfaces hold no tag.
    NoProfileTags,
    Tags { count: u32 },
    NoTracker,
    Trackers { count: u32 },
    /// Every listed tracker that does not answer: never record with a silently reduced set.
    Unreachable { labels: Vec<String> },
    /// One tracker on datasheet camera values (`spec_default`), with why when known.
    Datasheet { label: String, miss: Option<CalibrationMiss> },
    /// One tracker whose battery is low or critical and not charging.
    Battery { label: String, level_pct: u8, band: BatteryBand },
    /// The profile only broadcasts: no name or disk check follows.
    NotRecording,
    ValidationOff,
    NoName,
    NameSet,
    /// The trimmed label already names a recording of this profile; `retake` is [`retake_id`].
    NameTaken { label: String, retake: Option<String> },
    /// Earlier recordings of this profile in a format this build refuses, never exported; `formats`: distinct, sorted.
    OtherFormat { count: u32, formats: Vec<String> },
    DiskUnknown,
    Disk { free_bytes: u64, band: DiskBand },
    /// The log folder is absent, so free space was read on `measured_dir`, maybe another volume: no band, the number would mislead.
    DiskFolderMissing { measured_dir: String },
    /// The broadcaster is not listening; `error` is the OS's, `null` before the first bind.
    PortUnavailable { host: String, port: u16, error: Option<String> },
    NoConsumer { host: String, port: u16 },
    Consumers { count: u32, echoing: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct StartCheck {
    pub level: StartLevel,
    pub fact: StartFact,
}

/// Every check: blocks, then warns, then passes; within a level the fixed order (tags, trackers, datasheet, battery, recording, name, format, disk, consumer). Clients keep this order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct StartReadiness {
    pub checks: Vec<StartCheck>,
    /// A check blocks: the start is refused.
    pub blocked: bool,
}

impl StartReadiness {
    /// `Cannot start: ` and each block's sentence; `None` when nothing blocks.
    pub fn refusal(&self) -> Option<String> {
        let blocks: Vec<String> =
            self.checks.iter().filter(|c| c.level == StartLevel::Block).map(|c| c.fact.to_string()).collect();
        (!blocks.is_empty()).then(|| format!("Cannot start: {}", blocks.join("; ")))
    }
}

/// The operator's sentence for a fact; a block's says what to do.
impl fmt::Display for StartFact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoProfileTags => f.write_str("add tags to this study profile"),
            Self::Tags { count } => write!(f, "{count} tags configured"),
            Self::NoTracker => f.write_str("connect an eye tracker"),
            Self::Trackers { count } => write!(f, "{count} trackers reachable"),
            // Twin: GUI `preflight.ts` unreachable `reason` repeats this sentence.
            Self::Unreachable { labels } => {
                let it = if labels.len() == 1 { "it" } else { "them" };
                write!(f, "reconnect {} or remove {it} from the list", labels.join(", "))
            }
            Self::Datasheet { label, .. } => write!(f, "{label} uses datasheet camera calibration"),
            Self::Battery { label, level_pct, .. } => write!(f, "{label} battery at {level_pct} %"),
            Self::NotRecording => f.write_str("this profile only broadcasts gaze"),
            Self::ValidationOff => f.write_str("validation is off in this profile"),
            Self::NoName => f.write_str("enter a session name"),
            Self::NameSet => f.write_str("session name set"),
            Self::NameTaken { label, .. } => write!(f, "{label} already recorded"),
            Self::OtherFormat { count, formats } => {
                let (are, them) = if *count == 1 { ("recording of this profile is", "it") } else { ("recordings of this profile are", "them") };
                write!(
                    f,
                    "{count} earlier {are} format {} and this build cannot analyse or export {them}: export {them} into each recording's own folder (without --out) with the GazeDeck version that recorded {them} (`gazedeck recordings` names it per recording); an exported recording stops counting here",
                    formats.join(" and ")
                )
            }
            Self::DiskUnknown => f.write_str("free disk space unknown"),
            Self::Disk { free_bytes, .. } => write!(f, "{free_bytes} bytes free"),
            Self::DiskFolderMissing { measured_dir } => write!(f, "recordings folder not found; free space read on {measured_dir}"),
            Self::PortUnavailable { host, port, error } => match error {
                Some(e) => write!(f, "free ws://{host}:{port} ({e}) or choose the profile again"),
                None => write!(f, "ws://{host}:{port} is not listening yet; choose the profile again"),
            },
            Self::NoConsumer { host, port } => write!(f, "no consumer on ws://{host}:{port}"),
            Self::Consumers { count, echoing } => write!(f, "{count} consumers connected, {echoing} echoing"),
        }
    }
}

fn device_label(d: &DeviceStatus) -> String {
    if d.label.is_empty() { d.name.clone() } else { d.label.clone() }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Every pre-flight check of a start on `facts`.
pub fn check_start(facts: &StartFacts) -> StartReadiness {
    use StartLevel::{Block, Ok, Warn};
    let mut checks = Vec::new();
    let mut push = |level, fact| checks.push(StartCheck { level, fact });

    let tags: usize = facts
        .profile
        .as_ref()
        .map_or(0, |p| p.surfaces.iter().map(|(_, s)| s.tag_layouts.len()).sum());
    if tags == 0 {
        push(Block, StartFact::NoProfileTags);
    } else {
        push(Ok, StartFact::Tags { count: count(tags) });
    }

    let unreachable: Vec<String> = facts.devices.iter().filter(|d| !d.reachable).map(device_label).collect();
    if facts.devices.is_empty() {
        push(Block, StartFact::NoTracker);
    } else if !unreachable.is_empty() {
        push(Block, StartFact::Unreachable { labels: unreachable });
    } else {
        push(Ok, StartFact::Trackers { count: count(facts.devices.len()) });
    }

    // Datasheet camera values never block (G3 records on them, manifest `spec_default`).
    for d in facts.devices.iter().filter(|d| d.calibration_source == CalibrationSource::SpecDefault) {
        push(Warn, StartFact::Datasheet { label: device_label(d), miss: d.calibration_miss.clone() });
    }

    // Low battery warns, never blocks (a short task fits on 15 %); `warns` exempts only a fresh charging reading.
    for d in &facts.devices {
        if let Some(b) = d.battery.filter(|b| b.warns) {
            push(Warn, StartFact::Battery { label: device_label(d), level_pct: b.level_pct, band: b.band });
        }
    }

    // Not recording or not validating is the study's choice: never blocks. Warn here = not ok; each client picks its tone.
    if !facts.records {
        push(Warn, StartFact::NotRecording);
    } else if !facts.validates {
        push(Warn, StartFact::ValidationOff);
    }

    if facts.records {
        // A taken label warns: re-recording is legitimate and each recording has its own directory.
        let label = facts.label.trim();
        let taken = taken_set(&facts.recorded_labels);
        if label.is_empty() {
            push(Block, StartFact::NoName);
        } else if taken.contains(&label.to_lowercase()) {
            push(Warn, StartFact::NameTaken { label: label.to_owned(), retake: retake_from(label, &taken) });
        } else {
            push(Ok, StartFact::NameSet);
        }
        // Warns, never blocks: a lab may keep recording and export the old ones later.
        if !facts.other_format.is_empty() {
            let mut formats = facts.other_format.clone();
            formats.sort();
            formats.dedup();
            push(Warn, StartFact::OtherFormat { count: count(facts.other_format.len()), formats });
        }

        // Low disk never blocks: a full disk cuts a recording short, not loses it.
        match &facts.free_disk {
            None => push(Warn, StartFact::DiskUnknown),
            Some(d) if d.log_folder_missing => push(Warn, StartFact::DiskFolderMissing { measured_dir: d.measured_dir.clone() }),
            Some(d) => {
                let band = disk_band(d.bytes);
                let level = if band == DiskBand::Normal { Ok } else { Warn };
                push(level, StartFact::Disk { free_bytes: d.bytes, band });
            }
        }
    }

    let b = &facts.broadcaster;
    if !b.running {
        push(Block, StartFact::PortUnavailable { host: b.host.clone(), port: b.port, error: b.error.clone() });
    } else if b.client_count == 0 {
        push(Warn, StartFact::NoConsumer { host: b.host.clone(), port: b.port });
    } else {
        push(Ok, StartFact::Consumers { count: count(b.client_count), echoing: count(b.echoing_clients) });
    }

    // Stable: the fixed order holds within a level.
    checks.sort_by_key(|c| rank(c.level));
    let blocked = checks.iter().any(|c| c.level == Block);
    StartReadiness { checks, blocked }
}

/// Blocks lead: the eye meets every reason Start is refused before any warn.
fn rank(level: StartLevel) -> u8 {
    match level {
        StartLevel::Block => 0,
        StartLevel::Warn => 1,
        StartLevel::Ok => 2,
    }
}

fn disk_band(free_bytes: u64) -> DiskBand {
    if free_bytes < CRITICAL_DISK_BYTES {
        DiskBand::Critical
    } else if free_bytes < LOW_DISK_BYTES {
        DiskBand::Low
    } else {
        DiskBand::Normal
    }
}

/// One trimmed, lower-cased set: the taken check and the retake id never disagree.
fn taken_set(labels: &[String]) -> HashSet<String> {
    labels.iter().map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect()
}

/// The next free participant id for a retake of `label` among `taken` labels: `label` plus b, c, ... (typed case kept). A typed retake (a taken stem ending in a digit, plus one letter b to z) continues from its stem, so P14b with P14 taken gives P14c, not P14bb; a name is not a retake of its prefix, so Bob with Bo taken gives Bobb. `None` when b to z are all taken.
pub fn retake_id(label: &str, taken: &[String]) -> Option<String> {
    retake_from(label, &taken_set(taken))
}

fn retake_from(label: &str, taken: &HashSet<String>) -> Option<String> {
    let stem = retake_stem(label, taken);
    ('b'..='z').map(|c| format!("{stem}{c}")).find(|id| !taken.contains(&id.to_lowercase()))
}

/// The taken stem a typed retake continues from (P14b with P14 taken -> P14), else `label`.
fn retake_stem<'a>(label: &'a str, taken: &HashSet<String>) -> &'a str {
    retake_letter_stem(label).filter(|stem| taken.contains(&stem.to_lowercase())).unwrap_or(label)
}

/// `label` without one retake letter b to z after a digit (P14b -> P14); retakes start at b, so P14a has none.
fn retake_letter_stem(label: &str) -> Option<&str> {
    let (i, c) = label.char_indices().last()?;
    let stem = &label[..i];
    (('b'..='z').contains(&c.to_ascii_lowercase()) && stem.chars().last().is_some_and(|d| d.is_ascii_digit())).then_some(stem)
}

/// The label offered for the participant after `previous`: its trailing number, after one retake letter b to z after a digit, plus one, zero padding kept (P14b -> P15 whether or not P14 is taken, S09 -> S10, P099 -> P100), bumped again while taken (same trimmed, case-insensitive set as the taken check, so the offer never warns). `None` when no trailing number there (S01_pre, Bob, P14a).
pub(crate) fn next_label(previous: &str, taken: &[String]) -> Option<String> {
    let taken = taken_set(taken);
    let previous = previous.trim();
    let mut next = bump_number(retake_letter_stem(previous).unwrap_or(previous))?;
    while taken.contains(&next.to_lowercase()) {
        next = bump_number(&next)?;
    }
    Some(next)
}

/// Trailing ASCII digits plus one as a decimal string: width kept, carry grows it (99 -> 100), no integer overflow.
fn bump_number(label: &str) -> Option<String> {
    let digits = label.bytes().rev().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let (head, number) = label.split_at(label.len() - digits);
    let mut out = number.as_bytes().to_vec();
    let mut carry = true;
    for d in out.iter_mut().rev() {
        if *d == b'9' {
            *d = b'0';
        } else {
            *d += 1;
            carry = false;
            break;
        }
    }
    if carry {
        out.insert(0, b'1');
    }
    Some(format!("{head}{}", String::from_utf8(out).ok()?))
}

#[cfg(test)]
#[path = "start_check_tests.rs"]
mod tests;
