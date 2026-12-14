//! `PlaneGazeTable`: GazeDeck's live projection of every sample onto one surface in glassesTools' `gaze_worldref` column names; gazeMapper's `planeGaze_<plane>.tsv` joins it on `timestamp` and `frame_idx`.

use std::io::Write;
use std::path::Path;

use gazedeck_core::recording_format::Enveloped;
use gazedeck_core::recording_format::GazeRow;

use super::export_failure::{io_error, ExportFailure};
use super::gaze_table::{has_gaze, GazeTable};

pub struct PlaneGazeTable;

impl PlaneGazeTable {
    /// One row per row of `gazeData.tsv` (same `timestamp`/`frame_idx`: raw gaze stamp, pose taken at that stamp plus the scene lag). Rows carry the live mm (`surface_mm`) every tracker-valid sample projected onto `surface`, whichever surface rank chose, off-surface included (origin top-left, gazeMapper plane coordinates once `origin` applies); `nan` where that surface refused, projected non-finite, or the sample is tracker-invalid.
    /// Returns how many rows carry a point.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn write(table: &GazeTable, gazes: &[Enveloped<GazeRow>], surface: u8, path: &Path) -> Result<usize, ExportFailure> {
        let mut out = std::io::BufWriter::new(std::fs::File::create(path).map_err(|e| io_error(path, e))?);
        out.write_all(b"timestamp\tframe_idx\tgazePosPlane2D_vidPos_ray_x\tgazePosPlane2D_vidPos_ray_y\n")
            .map_err(|e| io_error(path, e))?;
        let mut with_point = 0usize;
        let mut line = String::with_capacity(64);
        for r in &table.rows {
            let g = &gazes[r.row].row;
            line.clear();
            line.push_str(&r.timestamp);
            line.push('\t');
            line.push_str(&r.frame_idx.to_string());
            match projected_on(g, surface) {
                Some((x, y)) => {
                    with_point += 1;
                    line.push_str(&format!("\t{x:.4}\t{y:.4}\n"));
                }
                None => line.push_str("\tnan\tnan\n"),
            }
            out.write_all(line.as_bytes()).map_err(|e| io_error(path, e))?;
        }
        out.flush().map_err(|e| io_error(path, e))?;
        Ok(with_point)
    }
}

/// The live mm of a tracker-valid sample on `surface`, whichever surface rank chose, off-surface included; `None` when that surface refused, projected non-finite, or has no entry.
#[must_use]
pub(super) fn projected_on(g: &GazeRow, surface: u8) -> Option<(f64, f64)> {
    if !has_gaze(g) {
        return None;
    }
    g.surface_mm.as_ref()?.get(usize::from(surface)).map(|[x, y]| (x, y))
}
