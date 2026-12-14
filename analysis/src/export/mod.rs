//! What: a finished recording rewritten per device as a glassesTools "Generic" recording, which gazeMapper imports with no GazeDeck reader.
//! In: a recording directory (`RecordedSession`, `video.h264` and its index).
//! Out: per device, `worldCamera.mp4`, `gazeData.tsv`, `frameTimestamps.tsv`,
//! `calibration.xml`, `recording_info.json`, and GazeDeck's sidecars
//! (`gazedeck_export.json`, `gaze.csv`, `battery.csv`, `notes.csv`, planes, `coding.tsv`).
//! Records: nothing into the recording's own files; the caller picks the folder.
//!
//! Video is remuxed, never re-encoded: one sample per access unit from the first keyframe, the device's own presentation times.
//! Formats follow glassesTools 1.23/1.24 and gazeMapper 1.8.4; each writer names the reader it targets.

mod avc_parameter_sets;
mod battery_csv;
mod calibration_xml;
mod coding_table;
mod device_export;
mod export_failure;
mod export_report;
mod gaze_table;
mod mp4_writer;
mod notes_csv;
mod plane_definition;
mod plane_gaze_table;
mod recording_info;
mod sample_csv;
mod scene_frames;
#[cfg(test)]
mod tests;

pub use battery_csv::BATTERY_CSV_HEADER;
pub use coding_table::{CodedEpisode, EpisodeSpan};
pub use device_export::{DeviceExport, DeviceExportRequest, SAMPLE_CSV_FILE};
pub use export_failure::ExportFailure;
pub use notes_csv::{NotesCsv, NOTES_BUNDLE_HEADER, NOTES_CSV_FILE, NOTES_CSV_HEADER};
pub use sample_csv::{SampleCsv, SampleRows, SAMPLE_CSV_HEADER};
pub use export_report::REPORT_FILE;
