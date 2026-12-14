//! What: image motion, how far the scene image moved between consecutive frames.
//! In: every `GrayFrame`, in order.
//! Out: `ImageMotion` per frame, raw pixels; `None` after a stream break.
//! Records: nothing directly; `poses.image_motion_px` comes from `SceneRegistration::image_motion`.
//!
//! Read by the projection carry, rolling shutter, search region and forward blur.
//!
//! - `estimator`: phase correlation N-1 -> N over a central band.
//! - `fft`: the complex transform it correlates with.

mod estimator;
mod fft;

pub use estimator::{ImageMotionEstimator, MAX_MOTION_INTERVAL_S};

/// Inter-frame image motion, raw pixels of the full-resolution frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageMotion {
    pub dx: f64,
    pub dy: f64,
}
