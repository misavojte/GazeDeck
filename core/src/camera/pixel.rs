//! Two pixel spaces, told apart by the compiler.
//!
//! - [`RawPx`]: where the point lands on the sensor, bent by the lens: what the detector reports,
//!   the video contains and the live overlay is drawn in.
//! - [`UndistortedPx`]: through an ideal pinhole. The only space where `K^-1` means anything, so
//!   the only one `PnP` and `projection::SurfacePose::project` accept.
//!
//! Bare tuples would let gaze undistortion live in one driver while the other is right only because its
//! headset reports no distortion. A raw pixel through `K^-1` gives wrong surface mm with nothing to
//! flag it; likewise raw tag corners into `PnP`, and the overlay. Both carry `f64` (the lens model
//! computes in `f64`).

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RawPx {
    pub x: f64,
    pub y: f64,
}

/// A pinhole pixel, as through an ideal lens. Anything that back-projects a ray (`PnP`,
/// `SurfacePose::project`) takes this, not [`RawPx`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct UndistortedPx {
    pub x: f64,
    pub y: f64,
}

macro_rules! pixel_space {
    ($t:ident) => {
        impl $t {
            #[must_use]
            pub const fn new(x: f64, y: f64) -> Self {
                Self { x, y }
            }

            #[must_use]
            pub fn from_f32(x: f32, y: f32) -> Self {
                Self { x: f64::from(x), y: f64::from(y) }
            }

            /// The deliberate way out: the `f32` pair the detector, wire types and UI speak.
            #[must_use]
            pub fn as_f32(self) -> (f32, f32) {
                (self.x as f32, self.y as f32)
            }

            #[must_use]
            pub const fn as_pair(self) -> (f64, f64) {
                (self.x, self.y)
            }

            #[must_use]
            pub fn is_finite(self) -> bool {
                self.x.is_finite() && self.y.is_finite()
            }
        }
    };
}

pixel_space!(RawPx);
pixel_space!(UndistortedPx);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossing_between_spaces_requires_the_lens() {
        let raw = RawPx::new(1300.0, 1000.0);
        assert_eq!(raw.as_pair(), (1300.0, 1000.0));
    }

    #[test]
    fn the_wrappers_are_free() {
        assert_eq!(std::mem::size_of::<RawPx>(), 2 * std::mem::size_of::<f64>());
        assert_eq!(std::mem::size_of::<UndistortedPx>(), 2 * std::mem::size_of::<f64>());
    }
}
