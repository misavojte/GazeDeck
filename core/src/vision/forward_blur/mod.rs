//! What: a pose for a frame the detector could not read, by rendering the known tags, blurring them to match the frame, and fitting.
//! In: the grayscale frame, its global image motion, the last accepted pose.
//! Out: a pose and its photometric score, or nothing.
//! Records: nothing; `live` writes `poses.forward_blur`.

mod config;
mod pose_refiner;
mod pyramid;
mod rotation;
mod stage;
mod template;

pub use config::ForwardBlurConfig;
pub use stage::{ForwardBlur, ForwardBlurStats, Recovered, Solved};

pub(crate) use rotation::{exp_so3, log_so3, mul3, transpose3, IDENTITY};

#[cfg(test)]
mod tests;
