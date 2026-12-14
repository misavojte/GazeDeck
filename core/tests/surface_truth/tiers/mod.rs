//! Tiered tests over the `Scene` parameter space.
//!
//! - `smoke`: single head-on cell, gates CI.
//! - `sweep`: small envelope sweep, gates CI.
//! - `overlay`: projected overlay lands on the detected tags.
//! - `characterization`: full envelope; `#[ignore]`d.

pub mod characterization;
pub mod degeneracy;
pub mod detection_config;
pub mod motion_blur;
pub mod multi_surface;
pub mod nod_timing;
pub mod noise_model;
pub mod overlay;
pub mod smoke;
pub mod sweep;
