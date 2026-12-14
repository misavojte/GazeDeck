//! `SceneFrames`: which recorded access units become frames of the exported video, and when each is shown. The one source of frame numbers for every export file.

use std::io::Write;
use std::path::Path;

use gazedeck_core::recording_format::VideoIndexRow;

use super::export_failure::{io_error, ExportFailure};

/// The mp4 timescale: the RTP video clock, so a device stamp keeps 11 us precision.
pub const TIMESCALE: u64 = 90_000;

#[derive(Debug, Clone, Copy)]
enum Cause {
    Gap,
    BadStamp,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SceneFrame {
    pub offset: u64,
    pub len: u64,
    pub keyframe: bool,
    pub pts: u64,
}

/// The exported frames of one device, and what was left out.
///
/// A recording opens mid-GOP (parameter sets are replayed before the first timed slice), so everything before the first IDR is dropped and the first IDR is `t0`. After a splice (`gap_before`) the decoder has lost its reference, so access units up to the next IDR are dropped too. Frame numbers stay contiguous; presentation times keep the real gap. A backwards stamp with no splice is a bad stamp, not reordering (B-frames are refused earlier by `Mp4Writer::refuse_b_frames`); it is treated as a splice, so one bad stamp costs the frames up to the next IDR, not the device.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneFrames {
    pub t0: f64,
    pub frames: Vec<SceneFrame>,
    /// Index rows before the first IDR (row `dropped_before_first_keyframe`); the writer reads the parameter sets out of these.
    pub dropped_before_first_keyframe: usize,
    /// Index rows between a splice (`gap_before`) and the next IDR, the splice row included whatever its stamp.
    pub dropped_after_gaps: usize,
    /// Index rows between a bad stamp (backwards or not advancing, no splice) and the next IDR, kept frames taken back included.
    pub dropped_after_bad_stamps: usize,
    pub splices: usize,
    /// Rows whose stamp did not advance past the previous kept frame's on the 90 kHz clock (repeat, one behind after a splice, or a bad stamp either side of a backwards step); treated as a splice.
    pub non_increasing_stamps: usize,
}

impl SceneFrames {
    /// Plan the export from the video index, in `seq` order.
    ///
    /// # Errors
    ///
    /// When the index holds no IDR: nothing can be decoded.
    pub fn plan(rows: &[VideoIndexRow]) -> Result<Self, ExportFailure> {
        let Some(first) = rows.iter().position(|r| r.keyframe) else {
            return Err(ExportFailure::Refused("the scene video holds no keyframe, so no frame of it can be decoded".into()));
        };
        let t0 = rows[first].device_ts.secs();
        let mut frames: Vec<SceneFrame> = Vec::with_capacity(rows.len() - first);
        let (mut after_gaps, mut after_bad, mut splices, mut non_increasing) = (0usize, 0usize, 0usize, 0usize);
        // The cause the drops up to the next IDR are counted under; the latest wins.
        let mut awaiting: Option<Cause> = None;
        let mut count = |cause: Cause| match cause {
            Cause::Gap => after_gaps += 1,
            Cause::BadStamp => after_bad += 1,
        };
        let mut previous_ts: Option<f64> = None;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
        let pts_of = |ts: f64| ((ts - t0) * TIMESCALE as f64).round().max(0.0) as u64;
        for (k, r) in rows.iter().enumerate().skip(first) {
            let ts = r.device_ts.secs();
            // A backwards step with no splice: this stamp is too low or the previous ones too high. If the next row carries on from this one, the previous kept frames were the outliers: take them back, else every later frame would sit behind them. Either way this row then waits for an IDR.
            if let Some(prev) = previous_ts.filter(|&p| !r.gap_before && ts < p) {
                let next_follows_this = rows.get(k + 1).is_some_and(|n| n.device_ts.secs() <= prev);
                if next_follows_this {
                    let pts = pts_of(ts);
                    let kept = frames.len();
                    while frames.len() > 1 && frames.last().is_some_and(|f| f.pts >= pts) {
                        frames.pop();
                        count(Cause::BadStamp);
                    }
                    if frames.len() < kept {
                        non_increasing += 1;
                        awaiting = Some(Cause::BadStamp);
                    }
                }
            }
            previous_ts = Some(ts);
            if r.gap_before {
                splices += 1;
                awaiting = Some(Cause::Gap);
            }
            let pts = pts_of(ts);
            if frames.last().is_some_and(|f| pts <= f.pts) {
                non_increasing += 1;
                // A splice's first stamp often repeats the last: the network, not the clock, lost those frames.
                let cause = if r.gap_before { Cause::Gap } else { Cause::BadStamp };
                awaiting = Some(cause);
                count(cause);
                continue;
            }
            if let Some(cause) = awaiting.filter(|_| !r.keyframe) {
                count(cause);
                continue;
            }
            awaiting = None;
            frames.push(SceneFrame { offset: r.offset, len: r.len, keyframe: r.keyframe, pts });
        }
        Ok(Self {
            t0,
            frames,
            dropped_before_first_keyframe: first,
            dropped_after_gaps: after_gaps,
            dropped_after_bad_stamps: after_bad,
            splices,
            non_increasing_stamps: non_increasing,
        })
    }

    #[must_use]
    pub fn time_ms(&self, i: usize) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let ms = self.frames[i].pts as f64 * 1000.0 / TIMESCALE as f64;
        ms
    }

    /// Every frame's duration on [`TIMESCALE`]: the gap to the next frame; the last takes the previous frame's.
    #[must_use]
    pub fn durations(&self) -> Vec<u64> {
        let mut d: Vec<u64> = self.frames.windows(2).map(|w| w[1].pts - w[0].pts).collect();
        let last = d.last().copied().unwrap_or(TIMESCALE / 30);
        d.push(last);
        d
    }

    /// The frame a time (ms from `t0`) belongs to by glassesTools' rule (`video_utils.timestamps_to_frame_number`, `nearest`): the nearer of the two frames around it, the later on a tie; clamped at both ends.
    #[must_use]
    pub fn nearest(&self, ts_ms: f64) -> usize {
        let n = self.frames.len();
        if n < 2 {
            return 0;
        }
        let idx = self.frames.partition_point(|f| {
            #[allow(clippy::cast_precision_loss)]
            let t = f.pts as f64 * 1000.0 / TIMESCALE as f64;
            t < ts_ms
        });
        let idx = idx.clamp(1, n - 1);
        if ts_ms - self.time_ms(idx - 1) < self.time_ms(idx) - ts_ms {
            idx - 1
        } else {
            idx
        }
    }

    /// `frameTimestamps.tsv`: `frame_idx`, `timestamp` (ms from `t0`), one row per exported frame.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn write_frame_timestamps(&self, path: &Path) -> Result<(), ExportFailure> {
        let mut out = std::io::BufWriter::new(std::fs::File::create(path).map_err(|e| io_error(path, e))?);
        let mut body = String::with_capacity(self.frames.len() * 20 + 24);
        body.push_str("frame_idx\ttimestamp\n");
        for i in 0..self.frames.len() {
            body.push_str(&format!("{i}\t{:.4}\n", self.time_ms(i)));
        }
        out.write_all(body.as_bytes()).and_then(|()| out.flush()).map_err(|e| io_error(path, e))
    }
}

/// The one rule for "this instant has a scene frame": finite, at or after `t0`, at most one frame interval from its nearest exported frame. `gazeData.tsv` rows, `coding.tsv` bounds and the scene-gap warning all read it, so they cannot disagree. The interval is the median frame gap (one 30 Hz frame when there is one frame), computed once per view.
#[derive(Debug, Clone, Copy)]
pub struct Framing<'a> {
    frames: &'a SceneFrames,
    reach_ms: f64,
}

impl SceneFrames {
    /// View for the framing rule; median computed once.
    #[must_use]
    pub fn framing(&self) -> Framing<'_> {
        let mut gaps: Vec<u64> = self.frames.windows(2).map(|w| w[1].pts - w[0].pts).collect();
        let reach_ms = if gaps.is_empty() {
            1000.0 / 30.0
        } else {
            let mid = gaps.len() / 2;
            let (_, median, _) = gaps.select_nth_unstable(mid);
            #[allow(clippy::cast_precision_loss)]
            let ms = *median as f64 * 1000.0 / TIMESCALE as f64;
            ms
        };
        Framing { frames: self, reach_ms }
    }
}

impl Framing<'_> {
    /// The frame of `ms` (from `t0`), `None` before `t0`, not a number, or over one frame interval from the nearest frame. Callers label the `None` by the `ms < 0.0` bound (`before_t0` vs `without_frame`).
    #[must_use]
    pub fn framed(&self, ms: f64) -> Option<usize> {
        if !ms.is_finite() || ms < 0.0 || self.frames.frames.is_empty() {
            return None;
        }
        let i = self.frames.nearest(ms);
        ((ms - self.frames.time_ms(i)).abs() <= self.reach_ms).then_some(i)
    }

    /// Milliseconds of `a..b` farther than one frame interval from both neighbouring frames.
    #[must_use]
    pub fn unframed_ms(&self, a: f64, b: f64) -> f64 {
        (1..self.frames.frames.len())
            .map(|i| (self.frames.time_ms(i - 1), self.frames.time_ms(i)))
            .map(|(s, e)| ((e - self.reach_ms).min(b) - (s + self.reach_ms).max(a)).max(0.0))
            .sum()
    }
}
