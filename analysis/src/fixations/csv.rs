//! `fixations.csv`, GazePlotter's "Segmented Duration" custom CSV (Format 3): its eight columns, numbers pinned to one decimal, then `fixation_id,surface`;
//! and `fixation_samples.csv`, each `Fixation` row's samples the inside rule counts. Only operator strings (`stimulus`, `participant`, `surface`) need quoting.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;

use super::classify::EventRow;
use crate::AnalysisError;
use gazedeck_core::clock::DeviceTime;

/// `fixations.csv` header: GazePlotter's eight, then GazeDeck's two.
pub const HEADER: &str = "stimulus,participant,timestamp,duration,eyemovementtype,AOI,X,Y,fixation_id,surface";
/// `fixation_samples.csv` header.
pub const SAMPLES_HEADER: &str = "participant,fixation_id,device_ts,surface,x_mm,y_mm";

/// One CSV field, quoted when it holds a comma, quote, newline or CR: every CSV GazeDeck writes.
pub fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn one_decimal(v: f64) -> String {
    format!("{v:.1}")
}

/// `fixations.csv` `timestamp` of device time `t`: ms from the device's `time_origin_device_ts`.
pub(crate) fn timestamp_ms(t: f64, origin: f64) -> f64 {
    (t - origin) * 1000.0
}

/// [`timestamp_ms`] as `fixations.csv` prints it, so another file's column joins on it exactly.
pub(crate) fn timestamp_text(t: f64, origin: f64) -> String {
    one_decimal(timestamp_ms(t, origin))
}

/// Integer tenths of a one-decimal text (`-0.0` reads 0); `None` on any other text.
pub(crate) fn text_tenths(text: &str) -> Option<i64> {
    let (int, frac) = text.split_once('.')?;
    (frac.len() == 1).then(|| format!("{int}{frac}").parse().ok()).flatten()
}

/// Tenths of `ms` as printed: derived from the printed text, so a row start, a row end and a note round by one rule.
fn tenths(ms: f64) -> i64 {
    debug_assert!(ms.is_finite(), "row instants come from finite device_ts");
    text_tenths(&one_decimal(ms)).unwrap_or(0)
}

fn tenths_text(t: i64) -> String {
    let sign = if t < 0 { "-" } else { "" };
    let a = t.unsigned_abs();
    format!("{sign}{}.{}", a / 10, a % 10)
}

#[must_use]
pub fn render_gazeplotter_csv(rows: &[EventRow]) -> String {
    let mut out = String::with_capacity(HEADER.len() + 1 + rows.len() * 48);
    out.push_str(HEADER);
    out.push('\n');
    for row in rows {
        out.push_str(&csv_field(&row.stimulus));
        out.push(',');
        out.push_str(&csv_field(&row.participant));
        out.push(',');
        out.push_str(&one_decimal(row.timestamp_ms));
        out.push(',');
        // Printed end minus printed start: rows tile as printed (separate rounding leaves 0.1 ms gaps and overlaps).
        out.push_str(&tenths_text(tenths(row.end_ms) - tenths(row.timestamp_ms)));
        out.push(',');
        out.push_str(row.kind.as_str());
        out.push(',');
        // Format 3's area-of-interest column: always empty; edited in GazePlotter.
        out.push(',');
        if let Some(x) = row.x_mm {
            out.push_str(&one_decimal(x));
        }
        out.push(',');
        if let Some(y) = row.y_mm {
            out.push_str(&one_decimal(y));
        }
        out.push(',');
        if let Some(id) = row.fixation_id {
            let _ = write!(out, "{id}");
        }
        out.push(',');
        out.push_str(&csv_field(row.surface.as_deref().unwrap_or_default()));
        out.push('\n');
    }
    out
}

pub fn write_gazeplotter_csv(path: &Path, rows: &[EventRow]) -> Result<(), AnalysisError> {
    write(path, &render_gazeplotter_csv(rows))
}

/// One line per sample of each `Fixation` row, rows in `fixations.csv` order: device time as gaze.csv `time_s` (`DeviceTime` Display), mm 3.
#[must_use]
pub fn render_fixation_samples_csv(rows: &[EventRow]) -> String {
    let n: usize = rows.iter().map(|r| r.samples.len()).sum();
    let mut out = String::with_capacity(SAMPLES_HEADER.len() + 1 + n * 56);
    out.push_str(SAMPLES_HEADER);
    out.push('\n');
    for row in rows {
        let Some(id) = row.fixation_id else { continue };
        let participant = csv_field(&row.participant);
        let surface = csv_field(row.surface.as_deref().unwrap_or_default());
        for s in &row.samples {
            let _ = writeln!(out, "{participant},{id},{},{surface},{:.3},{:.3}", DeviceTime(s.device_ts), s.x_mm, s.y_mm);
        }
    }
    out
}

pub fn write_fixation_samples_csv(path: &Path, rows: &[EventRow]) -> Result<(), AnalysisError> {
    write(path, &render_fixation_samples_csv(rows))
}

fn write(path: &Path, content: &str) -> Result<(), AnalysisError> {
    gazedeck_core::recording_format::write_atomically(path, content.as_bytes())
        .map_err(|e| AnalysisError::Io { path: path.to_path_buf(), source: e })
}

/// Records of a CSV written here, fields unquoted: a quoted field may hold `,`, `""` and newlines, so records are not lines.
/// A bare `\r` outside quotes ends the record, as in R, pandas and the `csv` crate: a writer leaving it unquoted shows here too.
pub(crate) fn records(text: &str) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let (mut quoted, mut started) = (false, false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' => (quoted, started) = (true, true),
            ',' => {
                record.push(std::mem::take(&mut field));
                started = true;
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                if started {
                    record.push(std::mem::take(&mut field));
                    out.push(std::mem::take(&mut record));
                }
                started = false;
            }
            _ => {
                field.push(c);
                started = true;
            }
        }
    }
    if started {
        record.push(field);
        out.push(record);
    }
    out
}

fn render_record(fields: &[String], out: &mut String) {
    for (i, f) in fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&csv_field(f));
    }
    out.push('\n');
}

/// A `fixations.csv` or `fixation_samples.csv` with every `fixation_id` raised by its participant's offset.
pub struct Renumbered {
    /// The file's header line, no newline.
    pub header: String,
    /// Data records re-rendered, each ending in a newline; byte-identical to the input but for the ids.
    pub body: String,
    pub rows: usize,
    /// Highest `fixation_id` per participant before the offset.
    pub max_id: HashMap<String, u32>,
    /// Every `fixation_id` per participant before the offset.
    pub ids: HashMap<String, HashSet<u32>>,
}

/// Raise each record's `fixation_id` by `offset[participant]` (0 when absent), so a study bundle joining several recordings of one participant keeps ids unique. Columns found by header name; quote-aware, so a participant label with a comma, quote or newline keys and renders exactly.
/// `recording`: appended to every record as one more field (the bundle's `recording` column); `header` stays the input's.
///
/// # Errors
///
/// No header, no `participant` or `fixation_id` column, a record of another width, an id that is not a whole number, or an id overflowing `u32`.
pub fn offset_fixation_ids(text: &str, offset: &HashMap<String, u32>, recording: Option<&str>) -> Result<Renumbered, String> {
    let mut recs = records(text).into_iter();
    let header = recs.next().ok_or("it is empty")?;
    let col = |name: &str| header.iter().position(|h| h == name).ok_or_else(|| format!("its header has no {name} column"));
    let (p, id) = (col("participant")?, col("fixation_id")?);
    let mut body = String::with_capacity(text.len() + text.len() / 32);
    let mut max_id: HashMap<String, u32> = HashMap::new();
    let mut ids: HashMap<String, HashSet<u32>> = HashMap::new();
    let mut rows = 0usize;
    for (n, mut r) in recs.enumerate() {
        if r.len() != header.len() {
            return Err(format!("record {} has {} fields, its header {}", n + 1, r.len(), header.len()));
        }
        if !r[id].is_empty() {
            let v: u32 = r[id].parse().map_err(|_| format!("record {}: fixation_id {:?} is not a whole number", n + 1, r[id]))?;
            match max_id.get_mut(&r[p]) {
                Some(m) => *m = (*m).max(v),
                None => {
                    max_id.insert(r[p].clone(), v);
                }
            }
            match ids.get_mut(&r[p]) {
                Some(s) => {
                    s.insert(v);
                }
                None => {
                    ids.insert(r[p].clone(), HashSet::from([v]));
                }
            }
            let raised = v
                .checked_add(offset.get(&r[p]).copied().unwrap_or(0))
                .ok_or_else(|| format!("record {}: fixation_id overflows", n + 1))?;
            r[id] = raised.to_string();
        }
        if let Some(rec) = recording {
            r.push(rec.to_string());
        }
        render_record(&r, &mut body);
        rows += 1;
    }
    Ok(Renumbered { header: header.join(","), body, rows, max_id, ids })
}

#[cfg(test)]
#[path = "csv_tests.rs"]
mod tests;
