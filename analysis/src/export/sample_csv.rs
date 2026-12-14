//! `SampleCsv`: `gaze.csv`, every recorded gaze sample as the live consumer received it, one plain row each, for readers without glassesTools.

use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;

use crate::fixations::csv::csv_field;
use crate::recorded_session::JournalRow;
use gazedeck_core::recording_format::Enveloped;
use crate::reproject::scene_lag_in_force_at;
use crate::wall_to_device::{HostClock, HostPlacement, WallClockSource, WallToDevice};
use gazedeck_core::recording_format::{GazeRefusalReason, GazeRow, SurfaceSnapshot};

use super::export_failure::{io_error, ExportFailure};
use super::gaze_table::has_gaze;

/// The header, pinned by the tests. Floats carry fixed decimals: mm and degrees 3, `x_norm`/`y_norm` 6, `m_*` 8 (deg^2 per mm^2 is about 1e-4 at 5 m), `host_s` 6; `time_s` is the device stamp's shortest text, as `fixation_samples.csv` `device_ts`, so the two join on it. The last six before `participant`: eye angles, the delivered surface's metric (deg^2 per mm^2) and every surface's wire status, `;`-separated in manifest surface order; empty on a row that has none. `participant` is `RecordedSession::participant` on every row, CSV-quoted. Pupil diameters are appended after it so earlier positional columns keep their place: per eye, mm, as sent (0 included), empty for an unreported eye. `host_s` last: host wall Unix seconds of `time_s`, through the device's [`WallToDevice`] offset at the row's arrival, so rows of two trackers compare on it. Probe-placed: error at most half the probe round trip per device (Neon about 2 to 3 ms) inside the probe's span. Empty up to about 20 s either side of a probe step over 3 ms, and across a probe silence its offset moves over 3 ms: gaze arrival would place those rows late by the delivery delay, so a join drops them; `gazedeck_export.json` `clock.host_s_empty_rows` and `gazeplotter.json` `participants[].host_s_empty_rows` count them. Placed by gaze arrival only when the device has no trusted probe ([`HostClock`] `gaze_arrival`): late by the delivery delay (measured p50 19 to 75 ms, drifting), so never compare those across trackers.
pub const SAMPLE_CSV_HEADER: &str = "time_s,surface,x_mm,y_mm,x_norm,y_norm,valid,anchor,refusal,eyelid_aperture_left_mm,eyelid_aperture_right_mm,eye_h_deg,eye_v_deg,m_xx,m_xy,m_yy,surface_status,participant,pupil_diameter_left_mm,pupil_diameter_right_mm,host_s";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    Bracketed,
    Held,
    /// One pose, rotated by the measured image motion since its frame.
    Carried,
    /// A pose from after the sample (within `max_pose_lead`).
    Lead,
    None,
}

impl Anchor {
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Bracketed => "bracketed",
            Self::Held => "held",
            Self::Carried => "carried",
            Self::Lead => "lead",
            Self::None => "none",
        }
    }

    /// The anchor of a recorded row; `lag_s` is the scene lag live was adding: the anchor sits at `device_ts + lag_s`.
    #[must_use]
    pub fn of(g: &GazeRow, lag_s: f64) -> Self {
        if !has_gaze(g) || g.x_mm.is_none() || g.y_mm.is_none() {
            return Self::None;
        }
        if g.interpolated_to_device_ts.is_some() {
            return Self::Bracketed;
        }
        if g.carried_deg.is_some() {
            return Self::Carried;
        }
        match g.used_pose_device_ts {
            Some(p) if p.secs() > g.device_ts.secs() + lag_s => Self::Lead,
            _ => Self::Held,
        }
    }
}

/// One device's rows and what places them.
pub struct SampleRows<'a> {
    pub gazes: &'a [Enveloped<GazeRow>],
    pub surfaces: &'a [SurfaceSnapshot],
    pub journal: &'a [JournalRow],
    pub device_id: u32,
    pub participant: &'a str,
    pub clock: &'a WallToDevice,
}

pub struct SampleCsv;

impl SampleCsv {
    /// Write every row under [`SAMPLE_CSV_HEADER`]. `x`/`y` are empty where the live packet carried NaN (not valid, or no surface point delivered); `refusal` is the recorded reason. Returns how `host_s` was placed.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn write(rows: &SampleRows, path: &Path) -> Result<HostPlacement, ExportFailure> {
        let mut out = std::io::BufWriter::new(std::fs::File::create(path).map_err(|e| io_error(path, e))?);
        out.write_all(SAMPLE_CSV_HEADER.as_bytes()).and_then(|()| out.write_all(b"\n")).map_err(|e| io_error(path, e))?;
        let clock = Self::write_rows(&mut out, rows, |_, _| {}).map_err(|e| io_error(path, e))?;
        out.flush().map_err(|e| io_error(path, e))?;
        Ok(clock)
    }

    /// The rows of [`Self::write`], no header; `tail` appends trailing fields (with their leading comma) to each row before its newline. Returns how `host_s` was placed.
    ///
    /// # Errors
    ///
    /// When `out` fails.
    pub fn write_rows<W: Write>(out: &mut W, rows: &SampleRows, mut tail: impl FnMut(&GazeRow, &mut String)) -> std::io::Result<HostPlacement> {
        let SampleRows { gazes, surfaces, journal, device_id, participant, clock } = *rows;
        let participant = csv_field(participant);
        let (mut blanked, mut empty) = (0usize, 0usize);
        let probe_holds = clock.source() == WallClockSource::TwoWayProbe;
        let lag_rows: Vec<JournalRow> = journal
            .iter()
            .filter(|r| {
                use gazedeck_core::recording_format::JournalEvent;
                matches!(&r.row,
                    JournalEvent::SceneLagApplied { device_id: d, .. }
                    | JournalEvent::SceneLagInForce { device_id: d, .. } if *d == device_id)
            })
            .cloned()
            .collect();
        let names: Vec<String> = surfaces.iter().map(|s| csv_field(&s.name)).collect();
        let mut body = String::with_capacity(160);
        // Offset per 0.1 s of arrival and clock: it moves far under 1 ms in that time, and the gaze-arrival median sorts ~400 rows per call (150k rows: 2.2 s uncached). The clock is each row's own, so emptiness never takes a neighbour's.
        type Offset = Option<(f64, WallClockSource)>;
        let mut placed: Option<(i64, WallClockSource, Offset)> = None;
        for g in gazes {
            let r = &g.row;
            let lag_s = if lag_rows.is_empty() { 0.0 } else { scene_lag_in_force_at(&lag_rows, device_id, g.wall_ts) };
            let anchor = Anchor::of(r, lag_s);
            body.clear();
            let _ = write!(body, "{}", r.device_ts);
            body.push(',');
            if anchor != Anchor::None {
                let s = usize::from(r.surface.unwrap_or(0));
                body.push_str(names.get(s).map_or("", String::as_str));
                for v in [r.x_mm, r.y_mm] {
                    body.push(',');
                    if let Some(v) = v {
                        let _ = write!(body, "{v:.3}");
                    }
                }
                for v in [r.x_norm, r.y_norm] {
                    body.push(',');
                    if let Some(v) = v {
                        let _ = write!(body, "{v:.6}");
                    }
                }
            } else {
                body.push_str(",,,,");
            }
            body.push(',');
            body.push_str(match r.valid {
                Some(true) => "1",
                Some(false) => "0",
                None => "",
            });
            body.push(',');
            body.push_str(anchor.word());
            body.push(',');
            let refusal = r.refusal.or((anchor == Anchor::None && r.dropped_by_freshness).then_some(GazeRefusalReason::Lead));
            body.push_str(match refusal {
                Some(GazeRefusalReason::Stale) => "stale",
                Some(GazeRefusalReason::Lead) => "lead",
                Some(GazeRefusalReason::NoAnchor) => "no_anchor",
                Some(GazeRefusalReason::OffPlane) => "off_plane",
                None => "",
            });
            match r.eyelid_aperture_mm {
                Some([l, rr]) => { let _ = write!(body, ",{l:.3},{rr:.3}"); }
                None => body.push_str(",,"),
            }
            match r.eye_deg {
                Some([h, v]) => { let _ = write!(body, ",{h:.3},{v:.3}"); }
                None => body.push_str(",,"),
            }
            match r.metric.filter(|_| anchor != Anchor::None) {
                Some([xx, xy, yy]) => { let _ = write!(body, ",{xx:.8},{xy:.8},{yy:.8}"); }
                None => body.push_str(",,,"),
            }
            body.push(',');
            if let Some(st) = &r.surface_status {
                let codes: Vec<String> = st.as_slice().iter().map(i8::to_string).collect();
                body.push_str(&codes.join(";"));
            }
            body.push(',');
            body.push_str(&participant);
            for eye in r.pupil_diameter_mm {
                body.push(',');
                if let Some(mm) = eye {
                    let _ = write!(body, "{mm:.3}");
                }
            }
            body.push(',');
            // Offset at arrival, not inverted at capture: it moves under 2 ms across a 75 ms delay even at a 235 ms step.
            let at = if !g.wall_ts.is_finite() {
                // Before any source decision: `source_at(NaN)` reads the first windows and could blank it as a step row.
                None
            } else {
                let source = clock.source_at(g.wall_ts);
                #[allow(clippy::cast_possible_truncation)]
                let bucket = (g.wall_ts * 10.0).floor() as i64;
                match placed {
                    Some((b, s, at)) if b == bucket && s == source => at,
                    _ => {
                        let at = clock.device_by(source, g.wall_ts).map(|d| (d - g.wall_ts, source));
                        placed = Some((bucket, source, at));
                        at
                    }
                }
            };
            match at {
                // Near a step of a holding probe: arrival would be late by the delivery delay and step back where the probe resumes.
                Some((_, WallClockSource::GazeArrival)) if probe_holds => {
                    blanked += 1;
                    empty += 1;
                }
                Some((offset, _)) => { let _ = write!(body, "{:.6}", r.device_ts.secs() - offset); }
                None => empty += 1,
            }
            tail(r, &mut body);
            body.push('\n');
            out.write_all(body.as_bytes())?;
        }
        Ok(HostPlacement::of(gazes.len(), empty, blanked, clock))
    }

    /// The export's sentences on `host_s`: an unreadable probe file, probe coverage at both ends, then the rows left empty and why. Every export target says these, so one builder.
    #[must_use]
    pub fn warnings(probe_error: Option<&str>, placement: &HostPlacement, clock: &WallToDevice) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(e) = probe_error {
            out.push(format!("The clock probe file could not be read ({e})."));
        }
        if let Some(gap) = placement.probe_starts_late_s {
            out.push(format!("The clock probe starts {gap:.0} s after the gaze begins: gaze.csv host_s before it holds the first offset, uncorrected for clock drift."));
        }
        if let Some(gap) = placement.probe_stops_early_s {
            out.push(format!("The clock probe stops {gap:.0} s before the gaze ends: gaze.csv host_s after it holds the last offset, uncorrected for clock drift."));
        }
        if placement.clock == HostClock::TwoWayProbePartial {
            let (n, total) = (placement.empty_rows, placement.rows);
            let why = "gaze arrival would place them late by the delivery delay";
            let jumps = clock.probe_jumps();
            let mut sentence = match jumps.silence_s {
                Some(g) if jumps.step => format!("The clock probe steps by more than 3 ms during the recording, and it is silent for about {g:.0} s while its offset moves by more than 3 ms across the silence (drift and a step cannot be told apart there), so gaze.csv host_s is empty on {n} of {total} rows across both, within about 20 s of each step and of the silence: {why}."),
                Some(g) => format!("The clock probe is silent for about {g:.0} s and its offset moves by more than 3 ms across the silence (drift and a step cannot be told apart there), so gaze.csv host_s is empty on {n} of {total} rows, across the silence and about 20 s either side: {why}."),
                None => format!("The clock probe steps by more than 3 ms during the recording, so gaze.csv host_s is empty on {n} of {total} rows, within about 20 s of each step: {why}."),
            };
            // Unplaceable only via a non-finite wall_ts: reachable in memory, never from disk (JSON holds no NaN).
            let k = placement.empty_rows.saturating_sub(placement.step_rows);
            if k > 0 {
                let _ = write!(sentence, " {k} of these {n} rows have no arrival time either clock can place.");
            }
            out.push(sentence);
        }
        out
    }
}
