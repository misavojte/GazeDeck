//! Optics: maps between the world, the ideal pinhole and the sensor's pixels (calibration, the two
//! pixel spaces, the lens, the rigid pose, projection). In: `CalibrationData` from a tracker;
//! points in either pixel space. Out: undistorted pixels for PnP and projection, distorted ones for
//! the overlay. Split out of `vision/` because its consumers detect nothing.
//!
//! - [`lens`]: optics alone, both directions; knows nothing of surfaces, poses or tags.
//! - [`pose`]: the rigid-body form `PnP` returns, and its matrix form.
//! - [`project`]: forward: surface mm, through `R|t` and the lens, to the raw distorted pixel.
//!
//! The inverse is `projection::SurfacePose::project`. One implementation each way: a second copy of
//! the eight-coefficient model would drift.

pub mod calibration;
pub mod lens;
pub mod pixel;
pub mod pose;
pub mod project;

pub use calibration::{CalibrationData, CalibrationMiss, CalibrationSource, DistortionModel};
pub use pixel::{RawPx, UndistortedPx};
pub use pose::Pose;
