//! `GazeTable`: the gaze samples the export keeps, on the video's clock, and `gazeData.tsv` written from them.

use std::io::Write;
use std::path::Path;

use gazedeck_core::recording_format::Enveloped;
use gazedeck_core::recording_format::GazeRow;

use super::export_failure::{io_error, ExportFailure};
use super::scene_frames::SceneFrames;

#[derive(Debug, Clone, PartialEq)]
pub struct GazeTableRow {
    pub row: usize,
    /// ms from `t0`, raw device stamp, written with four decimals.
    pub timestamp: String,
    pub frame_idx: usize,
}

/// The kept samples: from `t0` on, within one frame interval of an exported frame, one per distinct stamp, ascending.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GazeTable {
    pub rows: Vec<GazeTableRow>,
    pub before_t0: usize,
    /// Samples more than one frame interval from every exported frame (after the video ends, or in a stretch the export left out); gazeMapper would map them with the edge frame's pose.
    pub without_frame: usize,
    /// Samples whose written stamp equals the previous one's (glassesTools refuses duplicates).
    pub duplicates: usize,
    pub invalid: usize,
}

impl GazeTable {
    /// Select and stamp the samples; `gazes` sorted by `device_ts`.
    #[must_use]
    pub fn build(gazes: &[Enveloped<GazeRow>], frames: &SceneFrames) -> Self {
        let mut table = Self::default();
        let framing = frames.framing();
        for (i, g) in gazes.iter().enumerate() {
            let ms = (g.row.device_ts.secs() - frames.t0) * 1000.0;
            let Some(frame_idx) = framing.framed(ms) else {
                if !ms.is_finite() || ms < 0.0 {
                    table.before_t0 += 1;
                } else {
                    table.without_frame += 1;
                }
                continue;
            };
            let timestamp = format!("{ms:.4}");
            if table.rows.last().is_some_and(|r| r.timestamp == timestamp) {
                table.duplicates += 1;
                continue;
            }
            if !has_gaze(&g.row) {
                table.invalid += 1;
            }
            table.rows.push(GazeTableRow { row: i, frame_idx, timestamp });
        }
        table
    }

    /// `gazeData.tsv` in glassesTools' columns: `timestamp` (ms), `frame_idx`, `gaze_pos_vid_x`/`_y` (raw distorted scene-video pixels, origin top-left), `nan` where there is no gaze.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn write_gaze_data(&self, gazes: &[Enveloped<GazeRow>], width_px: f64, height_px: f64, path: &Path) -> Result<(), ExportFailure> {
        let mut out = std::io::BufWriter::new(std::fs::File::create(path).map_err(|e| io_error(path, e))?);
        let mut line = String::with_capacity(64);
        out.write_all(b"timestamp\tframe_idx\tgaze_pos_vid_x\tgaze_pos_vid_y\n").map_err(|e| io_error(path, e))?;
        for r in &self.rows {
            let g = &gazes[r.row].row;
            line.clear();
            line.push_str(&r.timestamp);
            line.push('\t');
            line.push_str(&r.frame_idx.to_string());
            if has_gaze(g) {
                line.push_str(&format!("\t{:.4}\t{:.4}\n", g.raw_x_norm * width_px, g.raw_y_norm * height_px));
            } else {
                line.push_str("\tnan\tnan\n");
            }
            out.write_all(line.as_bytes()).map_err(|e| io_error(path, e))?;
        }
        out.flush().map_err(|e| io_error(path, e))
    }
}

/// The tracker gave a usable point: not marked invalid, both raw coordinates finite.
#[must_use]
pub fn has_gaze(g: &GazeRow) -> bool {
    g.valid != Some(false) && g.raw_x_norm.is_finite() && g.raw_y_norm.is_finite()
}
