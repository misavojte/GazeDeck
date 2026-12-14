//! `Battery`: a tracker's power source as last read, vendor-free, plus the shared band rule (`BatteryBand`).

use serde::{Deserialize, Serialize};

/// A level at or below this is [`BatteryBand::Low`].
pub const LOW_PCT: u8 = 20;
/// A level at or below this is [`BatteryBand::Critical`].
pub const CRITICAL_PCT: u8 = 10;
/// How far above a band's threshold the level must rise before a warning about that band re-arms.
pub const REARM_MARGIN_PCT: u8 = 5;

/// One battery reading. Neon: the Companion phone's `battery_level`, no charging state. G3: the
/// recording unit's `system/battery.level` and `.charging`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Battery {
    /// Whole percent, 0..=100.
    pub level_pct: u8,
    /// `None` when the tracker does not report it (every Neon) or the read failed.
    pub charging: Option<bool>,
}

/// Our classification, same for every tracker (vendor states undocumented). Ordered: `Ok < Low < Critical`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum BatteryBand {
    Ok,
    Low,
    Critical,
}

impl Battery {
    /// Rounded percent; `None` outside 0..=100 or non-finite (Android reports -1 for unknown).
    #[must_use]
    pub fn from_pct(level: f64, charging: Option<bool>) -> Option<Self> {
        if !level.is_finite() || !(0.0..=100.0).contains(&level) {
            return None;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let level_pct = level.round() as u8;
        Some(Self { level_pct, charging })
    }

    /// Ok above [`LOW_PCT`], low from it down to above [`CRITICAL_PCT`], critical at and below it.
    #[must_use]
    pub fn band(&self) -> BatteryBand {
        band_of(self.level_pct)
    }
}

#[must_use]
pub fn band_of(level_pct: u8) -> BatteryBand {
    if level_pct <= CRITICAL_PCT {
        BatteryBand::Critical
    } else if level_pct <= LOW_PCT {
        BatteryBand::Low
    } else {
        BatteryBand::Ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_band_edges() {
        let band = |pct| Battery { level_pct: pct, charging: None }.band();
        assert_eq!(band(100), BatteryBand::Ok);
        assert_eq!(band(21), BatteryBand::Ok);
        assert_eq!(band(20), BatteryBand::Low);
        assert_eq!(band(11), BatteryBand::Low);
        assert_eq!(band(10), BatteryBand::Critical);
        assert_eq!(band(0), BatteryBand::Critical);
    }

    #[test]
    fn battery_from_pct_rounds_and_refuses_out_of_range() {
        assert_eq!(Battery::from_pct(54.5, None).map(|b| b.level_pct), Some(55));
        assert_eq!(Battery::from_pct(100.0, Some(true)).map(|b| b.level_pct), Some(100));
        for bad in [-1.0, 100.5, f64::NAN, f64::INFINITY] {
            assert_eq!(Battery::from_pct(bad, None), None, "{bad}");
        }
    }
}
