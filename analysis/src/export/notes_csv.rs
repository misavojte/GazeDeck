//! `NotesCsv`: `notes.csv`, the notes a stimulus program sent over the WebSocket (`consumer.jsonl.zst` Note rows), each placed on one device's clock.

use std::fmt::Write as _;
use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

use crate::fixations::csv::{csv_field, timestamp_text};
use crate::recorded_session::read_jsonl_zst_where;
use crate::wall_to_device::{WallClockSource, WallToDevice};
use crate::AnalysisError;
use gazedeck_core::clock::DeviceTime;
use gazedeck_core::recording_format::{ConsumerRowKind, CONSUMER_FILE};

use super::export_failure::{io_error, ExportFailure};

pub const NOTES_CSV_FILE: &str = "notes.csv";

/// The header, pinned by the tests. One row per note, arrival order. `participant` as in `gaze.csv`. `time_s`: the note's arrival at GazeDeck on this device's clock, absolute device s like `gaze.csv` `time_s` (consumer-to-host latency included; for gazeMapper files ms = (time_s - t0)*1000, t0 in `gazedeck_export.json`); empty when no clock can place it. `clock`: what placed it, `two_way_probe` (error at most half the probe round trip) or `gaze_arrival` (early by the gaze delivery delay). `wall_ts`: host wall clock at arrival. `peer`: `ip:port`. `raw`: the note's JSON as stored, compact; empty when the row holds none.
pub const NOTES_CSV_HEADER: &str = "participant,time_s,clock,wall_ts,peer,raw";
/// The study bundle's: [`NOTES_CSV_HEADER`], then `recording` (the recording folder, as bundle `fixations.csv` `recording` and `gazeplotter.json` `recordings[].folder`) and `timestamp` (ms in that recording's bundle `fixations.csv` time base, printed alike; negative before the first gaze row; empty when `time_s` is or the device has no gaze rows).
pub const NOTES_BUNDLE_HEADER: &str = "participant,time_s,clock,wall_ts,peer,raw,recording,timestamp";

/// A consumer row as far as notes need it; echo fields are ignored.
#[derive(Deserialize)]
struct Line {
    wall_ts: f64,
    kind: ConsumerRowKind,
    peer: String,
    #[serde(default)]
    raw: Option<Value>,
}

struct Note {
    wall_ts: f64,
    peer: String,
    raw: String,
}

/// A recording's notes, read once per export: notes carry no device, so every device lists them all.
#[derive(Default)]
pub struct NotesCsv {
    notes: Vec<Note>,
    problem: Option<String>,
    unreadable: bool,
}

impl NotesCsv {
    /// Note rows of the session's consumer file. No file (no consumer connected): no notes, no problem.
    #[must_use]
    pub fn read(session_dir: &Path) -> Self {
        // Echo rows (200 Hz per consumer) are dropped while reading.
        match read_jsonl_zst_where::<Line>(&session_dir.join(CONSUMER_FILE), |l| l.kind == ConsumerRowKind::Note) {
            Ok((lines, complete)) => {
                let notes: Vec<Note> = lines
                    .into_iter()
                    .map(|l| Note { wall_ts: l.wall_ts, peer: l.peer, raw: l.raw.map(|v| v.to_string()).unwrap_or_default() })
                    .collect();
                let problem = (!complete).then(|| {
                    format!("The consumer notes file {CONSUMER_FILE} is cut short after {} notes; {NOTES_CSV_FILE} holds the notes before the cut.", notes.len())
                });
                Self { notes, problem, unreadable: false }
            }
            Err(AnalysisError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => Self {
                notes: Vec::new(),
                problem: Some(format!("The consumer notes file {CONSUMER_FILE} could not be read ({e}), so none of its notes are exported.")),
                unreadable: true,
            },
        }
    }

    /// One sentence when the file was cut short or could not be read.
    #[must_use]
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.notes.is_empty()
    }

    /// Per note, its device time on `clock`'s device and the clock that placed it; `None` when none can.
    pub fn clocks<'a>(&'a self, clock: &'a WallToDevice) -> impl Iterator<Item = Option<(f64, WallClockSource)>> + 'a {
        self.notes.iter().map(|n| {
            let source = clock.source_at(n.wall_ts);
            clock.device_by(source, n.wall_ts).map(|d| (d, source))
        })
    }

    /// Bundle body lines under [`NOTES_BUNDLE_HEADER`], no header: the study bundle joins several recordings under one. `origin`: the device's `time_origin_device_ts`.
    #[must_use]
    pub fn bundle_rows(&self, participant: &str, recording: &str, origin: Option<f64>, clock: &WallToDevice) -> String {
        self.body(participant, clock, Some((recording, origin)))
    }

    fn body(&self, participant: &str, clock: &WallToDevice, bundle: Option<(&str, Option<f64>)>) -> String {
        let participant = csv_field(participant);
        let bundle = bundle.map(|(recording, origin)| (csv_field(recording), origin));
        let mut out = String::with_capacity(self.notes.len() * (participant.len() + 112));
        for (n, placed) in self.notes.iter().zip(self.clocks(clock)) {
            let (time, name) = match placed {
                Some((d, s)) => (DeviceTime(d).to_string(), clock_name(s)),
                None => (String::new(), ""),
            };
            let _ = write!(out, "{participant},{time},{name},{},{},{}", n.wall_ts, csv_field(&n.peer), csv_field(&n.raw));
            if let Some((recording, origin)) = &bundle {
                // From the unrounded device time, as fixations.csv: printed values join exactly.
                let timestamp = match (placed, origin) {
                    (Some((d, _)), Some(o)) => timestamp_text(d, *o),
                    _ => String::new(),
                };
                let _ = write!(out, ",{recording},{timestamp}");
            }
            out.push('\n');
        }
        out
    }

    /// Header and rows; header alone when there are no notes. Unreadable file: no `notes.csv`, an earlier one removed, so no stale notes stay beside this export.
    ///
    /// # Errors
    ///
    /// When the file cannot be written or the stale one removed.
    pub fn write(&self, participant: &str, clock: &WallToDevice, path: &Path) -> Result<(), ExportFailure> {
        if self.unreadable {
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io_error(path, e)),
                _ => Ok(()),
            };
        }
        let text = format!("{NOTES_CSV_HEADER}\n{}", self.body(participant, clock, None));
        gazedeck_core::recording_format::write_atomically(path, text.as_bytes()).map_err(|e| io_error(path, e))
    }
}

/// `WallClockSource`'s serde name, as `coding.tsv` and `gazedeck_export.json` spell it.
fn clock_name(source: WallClockSource) -> &'static str {
    match source {
        WallClockSource::TwoWayProbe => "two_way_probe",
        WallClockSource::GazeArrival => "gaze_arrival",
    }
}
