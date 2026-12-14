//! `DeviceTime`: a reading of the device's clock, in the type system. Clock-model invariant: every timestamp the projection stage or broadcaster sees is the device's NTP-aligned Unix clock, so host readings (plain `f64` from [`host_wall_s`]) cannot be passed where a `DeviceTime` is wanted.
//! The inner `f64` is public on purpose (serialisation, offline analysis); `.secs()` makes escaping explicit and greppable.

use serde::{Deserialize, Serialize};

/// A reading of the **device's** clock: NTP-aligned Unix seconds, anchored from RTCP SRs by
/// [`super::RtpClock`]. Never NaN or <= 0 on a packet: unanchored packets are dropped, so a
/// `DeviceTime` there proves a clock anchor.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Serialize, Deserialize, Default, specta::Type)]
#[serde(transparent)]
pub struct DeviceTime(pub f64);

impl DeviceTime {
    #[must_use]
    pub const fn secs(self) -> f64 {
        self.0
    }
}

/// `a - b` is the interval between two readings, in seconds. There is no impl for host
/// minus device; that absence is the invariant.
impl std::ops::Sub for DeviceTime {
    type Output = f64;
    fn sub(self, earlier: Self) -> f64 {
        self.0 - earlier.0
    }
}

// Deliberately no `Add<f64>` / `Sub<f64>`: `(t - 1.0).abs()` would yield a `DeviceTime` (a shift) instead of an interval. Shift explicitly: `DeviceTime(t.secs() + dt)`.

/// Shortest round-trip text, lossless vs the analysed value (recorded JSON may read 1 ulp off the file text): the text of every exported absolute device time (`gaze.csv`, `fixation_samples.csv`), so exact key joins match.
impl std::fmt::Display for DeviceTime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `#[repr(transparent)]` guarantees the layout of the `f64`; a second field would grow every
    /// packet on a 200 Hz path.
    #[test]
    fn the_wrapper_is_free() {
        assert_eq!(std::mem::size_of::<DeviceTime>(), std::mem::size_of::<f64>());
        assert_eq!(std::mem::align_of::<DeviceTime>(), std::mem::align_of::<f64>());
    }

    /// `serde(transparent)`: recorded JSON stays byte-identical to a bare `f64` (`analysis/` and
    /// `tools/` read it).
    #[test]
    fn the_recorded_form_is_still_a_bare_number() {
        let json = serde_json::to_string(&DeviceTime(1_772_000_000.125)).unwrap();
        assert_eq!(json, "1772000000.125");
        let back: DeviceTime = serde_json::from_str("1772000000.125").unwrap();
        assert_eq!(back, DeviceTime(1_772_000_000.125));
    }

    #[test]
    fn display_is_shortest_round_trip() {
        assert_eq!(DeviceTime(1_772_000_000.125).to_string(), "1772000000.125");
        let t = DeviceTime(1_790_000_000.0051234);
        assert_eq!(t.to_string(), "1790000000.0051234");
        assert_eq!(t.to_string().parse::<f64>().unwrap().to_bits(), t.secs().to_bits());
    }
}
