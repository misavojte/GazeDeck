//! `CodingTable`: `coding.tsv`, the validation episodes as gazeMapper episodes (`Validate` for the points, `Sync ET Data` for the nodding), on the exported video's frame numbers.

use serde::Serialize;

use crate::recorded_session::JournalRow;
use gazedeck_core::validation::{EpisodeVerdict, NodBoundary};

use super::scene_frames::{Framing, SceneFrames};
use crate::validation_episode::ValidationEpisode;
use crate::wall_to_device::{WallClockSource, WallToDevice};

/// gazeMapper's event values (`glassesTools.annotation.Event`: member name with `_` read as a space).
pub const EVENT_VALIDATE: &str = "Validate";
pub const EVENT_SYNC_ET_DATA: &str = "Sync ET Data";

/// One completed validation episode of one device, on the host wall clock. `nod_boundary` is the live score's word for the split: `Marked` (a `ValidationNodStart` row), `Inferred` (no row, episode ran the nodding step: start + 2 s per target), `NotFound` (no row, score saw no nodding: whole episode is one `Validate`), `Unsplit` (no nodding step known: same).
#[derive(Debug, Clone, PartialEq)]
pub struct EpisodeSpan {
    pub episode_id: String,
    pub start_wall_ts: f64,
    pub end_wall_ts: f64,
    pub nod_wall_ts: Option<f64>,
    pub nod_boundary: NodBoundary,
    /// From the artefact: device seconds `[first points sample, first nodding sample, last nodding sample]` (`NotFound`: `[first, last, last]` points sample). When set the episode is placed from these with no clock crossing and the journal stamps are unused.
    pub scored_split_s: Option<[f64; 3]>,
    /// The episode artefact's verdict by this build's rule; `None` when the artefact is missing or unreadable.
    pub verdict: Option<EpisodeVerdict>,
}

impl EpisodeSpan {
    /// Every completed episode of `device_id`, paired by [`ValidationEpisode::completed`] (the rule fixations use), in start order, no nod boundary yet.
    #[must_use]
    pub fn from_journal(journal: &[JournalRow], device_id: u32) -> Vec<Self> {
        let mut out: Vec<Self> = ValidationEpisode::completed(journal, device_id)
            .into_iter()
            .map(|ep| Self {
                episode_id: ep.episode_id,
                start_wall_ts: ep.wall_start,
                end_wall_ts: ep.wall_end,
                nod_wall_ts: None,
                nod_boundary: NodBoundary::Unsplit,
                scored_split_s: None,
                verdict: None,
            })
            .collect();
        out.sort_by(|a, b| a.start_wall_ts.total_cmp(&b.start_wall_ts));
        out
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CodedEpisode {
    pub episode_id: String,
    pub nod_boundary: NodBoundary,
    pub validate_frames: [usize; 2],
    pub sync_et_data_frames: Option<[usize; 2]>,
    /// Clock that placed the journal stamps; null for a scored split (device time already). `gaze_arrival` under a held probe = an offset step near the episode.
    pub clock: Option<WallClockSource>,
    /// The episode artefact's verdict by this build's rule; null when missing or unreadable. gazeMapper scores every coded episode itself; this lets a script filter.
    pub verdict: Option<EpisodeVerdict>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CodingTable {
    pub episodes: Vec<CodedEpisode>,
    pub skipped: Vec<String>,
    /// Coded episodes with a scene gap inside: gazeMapper scores only the framed part.
    pub gaps: Vec<String>,
    pub placed_by_clock: usize,
}

impl CodingTable {
    /// Place each episode on the video: a scored split is device time already; journal stamps are host wall clock, carried onto device time by `clock`. The nearest exported frame gives the number. An episode whose first or last bound has no frame (`Framing::framed`, the gaze table's rule too) is refused, never clamped: gazeMapper would score other targets than the artefact.
    #[must_use]
    pub fn build(episodes: &[EpisodeSpan], clock: &WallToDevice, frames: &SceneFrames) -> Self {
        let last_ms = frames.frames.len().checked_sub(1).map(|i| frames.time_ms(i));
        let mut table = Self::default();
        let framing = frames.framing();
        let frame = |ms: f64| frames.nearest(ms);
        for ep in episodes {
            if let Some([points, nod, end]) = ep.scored_split_s.map(|s| s.map(|d| (d - frames.t0) * 1000.0)) {
                let [first, last] = match place(&ep.episode_id, points, end, &framing, last_ms) {
                    Ok(bounds) => bounds,
                    Err(why) => {
                        table.skipped.push(why);
                        continue;
                    }
                };
                table.gaps.extend(gap_inside(&ep.episode_id, points, end, &framing));
                let (validate_frames, sync_et_data_frames) = if ep.nod_boundary == NodBoundary::NotFound {
                    ([first, last], None)
                } else {
                    ([first, frame(nod)], Some([frame(nod), last]))
                };
                table.episodes.push(CodedEpisode {
                    episode_id: ep.episode_id.clone(),
                    nod_boundary: ep.nod_boundary,
                    validate_frames,
                    sync_et_data_frames,
                    clock: None,
                    verdict: ep.verdict,
                });
                continue;
            }
            // The span's one clock places the nod too, so all three bounds agree with fixations' `Validation n`.
            let Some((start, end, source)) = clock.span(ep.start_wall_ts, ep.end_wall_ts) else {
                table.skipped.push(format!("episode {}: no clock probe and no gaze rows to place it in device time", ep.episode_id));
                continue;
            };
            let to_ms = |d: f64| (d - frames.t0) * 1000.0;
            let (start, end) = (to_ms(start), to_ms(end));
            let [first, last] = match place(&ep.episode_id, start, end, &framing, last_ms) {
                Ok(bounds) => bounds,
                Err(why) => {
                    table.skipped.push(why);
                    continue;
                }
            };
            table.gaps.extend(gap_inside(&ep.episode_id, start, end, &framing));
            table.placed_by_clock += 1;
            let nod = ep.nod_wall_ts.and_then(|w| clock.device_by(source, w)).map(to_ms).filter(|n| *n > start && *n < end);
            let (validate_frames, sync_et_data_frames, nod_boundary) = match nod {
                Some(n) => ([first, frame(n)], Some([frame(n), last]), ep.nod_boundary),
                None => ([first, last], None, NodBoundary::Unsplit),
            };
            table.episodes.push(CodedEpisode {
                episode_id: ep.episode_id.clone(),
                nod_boundary,
                validate_frames,
                sync_et_data_frames,
                clock: Some(source),
                verdict: ep.verdict,
            });
        }
        table
    }

    /// `coding.tsv` in the columns gazeMapper 1.8.4 reads (`event`, `start_frame`, `end_frame`). Newer gazeMapper reads this form too, mapping each type onto the one event of that type in the study's coding setup.
    #[must_use]
    pub fn to_tsv(&self) -> String {
        let mut rows: Vec<(usize, &str, usize)> = Vec::new();
        for e in &self.episodes {
            rows.push((e.validate_frames[0], EVENT_VALIDATE, e.validate_frames[1]));
            if let Some([s, f]) = e.sync_et_data_frames {
                rows.push((s, EVENT_SYNC_ET_DATA, f));
            }
        }
        rows.sort_by_key(|r| r.0);
        let mut out = String::from("event\tstart_frame\tend_frame\n");
        for (start, event, end) in rows {
            out.push_str(&format!("{event}\t{start}\t{end}\n"));
        }
        out
    }
}

/// The frames of an episode with bounds `a`..`b` (ms from `t0`), or why it cannot be coded. Both bounds framed decides first. Otherwise a start before `t0` or an end past the last frame is a cut; a bound inside the video without a frame lies in a scene gap.
fn place(id: &str, a: f64, b: f64, framing: &Framing, last_ms: Option<f64>) -> Result<[usize; 2], String> {
    let (fa, fb) = (framing.framed(a), framing.framed(b));
    if let (Some(fa), Some(fb)) = (fa, fb) {
        return Ok([fa, fb]);
    }
    let outside = || format!("episode {id}: outside the exported video");
    let last_ms = last_ms.ok_or_else(outside)?;
    if !a.is_finite() || !b.is_finite() || b < 0.0 || a > last_ms {
        return Err(outside());
    }
    if a < 0.0 || (fb.is_none() && b > last_ms) {
        let cut_s = ((-a).max(0.0) + (b - last_ms).max(0.0)) / 1000.0;
        return Err(format!("episode {id}: {cut_s:.2} of its {:.2} s outside the exported video", (b - a) / 1000.0));
    }
    let side = if fa.is_none() { "start" } else { "end" };
    Err(format!("episode {id}: its {side} lies in a scene gap of the exported video"))
}

/// The episode's seconds without scene frames, as a warning; `None` when there are none. Unframed = over one frame interval from both neighbouring frames (`Framing`'s rule), so stamp jitter of a tick counts nothing.
fn gap_inside(id: &str, a: f64, b: f64, framing: &Framing) -> Option<String> {
    let gap_ms = framing.unframed_ms(a, b);
    (gap_ms > 0.0).then(|| format!("episode {id}: {:.2} s inside the episode without scene frames", gap_ms / 1000.0))
}
