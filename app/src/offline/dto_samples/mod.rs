//! DTO samples (test-only): a catalogue of recordings written to temp folders and read by the
//! real readers; the result is committed as app/tests/dto-samples/*.json, which tauri's
//! ui-review/session-samples.ts reads. Tests fail when the samples are stale.
//! - `catalogue`: session folders and the two study profiles.
//! - `report_inputs`: fixation and delivery report files. `episode_inputs`: validation artefacts.
//! - `golden`: runs the readers, renders, the bless check and its tests.
pub(crate) mod catalogue;
mod episode_inputs;
mod golden;
mod report_inputs;
pub(crate) use super::test_recording;
