//! `DeviceType`: which tracker model a device is, as every manifest, blueprint and profile spells it.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum DeviceType {
    Neon,
    TobiiG3,
}

impl DeviceType {
    /// Serde name: the one spelling of manifest `device_type`, hello `tracker` and the calibration cache file prefix.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Neon => "neon",
            Self::TobiiG3 => "tobii_g3",
        }
    }

    /// Control API port when the operator types an address without one (GUI form, CLI `--device`).
    #[must_use]
    pub const fn default_control_port(self) -> u16 {
        match self {
            Self::Neon => 8080,
            Self::TobiiG3 => 80,
        }
    }
}
