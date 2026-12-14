//! `PowerEntry`: one device's last battery reading and its warning latch (channel 2), kept in the registry per device id, never in a static.

// tokio's `Instant` is the host monotonic clock and follows a paused test clock.
use tokio::time::Instant;
use gazedeck_core::device::battery::{band_of, CRITICAL_PCT, LOW_PCT, REARM_MARGIN_PCT};
use gazedeck_core::device::{Battery, BatteryBand};
use crate::status::BatteryStatus;

/// The last reading of one device and the worst band the operator was warned about since the latch last cleared (`BatteryBand::Ok` = nothing warned).
#[derive(Debug, Clone, Copy)]
pub struct PowerEntry {
    pub reading: Battery,
    pub read_at: Instant,
    warned: BatteryBand,
}

impl PowerEntry {
    /// The first reading of a device: nothing warned yet. Feed it through [`Self::note`].
    #[must_use]
    pub fn new(reading: Battery) -> Self {
        Self { reading, read_at: Instant::now(), warned: BatteryBand::Ok }
    }

    /// Takes a new reading; returns the band to warn about, if any.
    /// - Charging (`Some(true)`): no warning, the latch clears (unlike `BatteryStatus::warns`, which warns once a charging reading is stale: the toast fires on a reading, the tile judges its age), so a band warns again when charging stops below a threshold.
    /// - A rising level lowers the latch to the band of the level: above `CRITICAL_PCT + REARM_MARGIN_PCT` (15 %) critical becomes low, above `LOW_PCT + REARM_MARGIN_PCT` (25 %) it clears. Holds with `charging: None` (every Neon), so a phone charging unseen from 9 % to 16 % is not told it is low.
    /// - Then a band worse than the latch warns once and becomes the latch; a first reading already critical warns once, as critical.
    pub fn note(&mut self, reading: Battery) -> Option<BatteryBand> {
        self.reading = reading;
        self.read_at = Instant::now();
        if reading.charging == Some(true) {
            self.warned = BatteryBand::Ok;
            return None;
        }
        let level = reading.level_pct;
        if level > LOW_PCT + REARM_MARGIN_PCT {
            self.warned = BatteryBand::Ok;
        } else if level > CRITICAL_PCT + REARM_MARGIN_PCT {
            self.warned = self.warned.min(BatteryBand::Low);
        }
        let band = band_of(level);
        (band > self.warned).then(|| {
            self.warned = band;
            band
        })
    }

    #[must_use]
    pub fn view(&self) -> BatteryStatus {
        BatteryStatus::of(self.reading, self.read_at.elapsed().as_secs())
    }
}
