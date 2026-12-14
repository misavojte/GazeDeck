//! `surface_truth`: end-to-end validation of geometry recovery.
//!
//! Declares a known surface pose and gaze location, renders the scene with
//! independent textbook projection math (no platform code reuse), runs the real
//! `apriltag::detect` -> `pnp::solve` -> `live::spawn` chain, and asserts the
//! platform recovers the declared truth. This catches coordinate-convention bugs
//! (corner order, intrinsics, distortion sign, UV basis, `PnP` frame, ray-plane)
//! that round-trip tests share on both sides.
//!
//! Tiers (see `tiers/`):
//!   - **smoke**             one head-on cell, CI gate
//!   - **sweep**             ~80 cells in the realistic head-pose envelope
//!   - **characterization**  full envelope (2916 cells x 30 frames),
//!     JSONL + CSV; `#[ignore]`d, run on demand
mod render;
mod scene;
mod tag_patterns;
mod tiers;
