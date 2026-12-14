//! The eye trackers GazeDeck supports, one folder per vendor: everything vendor-shaped (wire formats, control APIs) lives here and nowhere else.
//! The engine reaches a tracker through [`crate::device::Tracker`] and reads facts from [`crate::device::TrackerSpec`]; `core/tests/vendor_isolation.rs` enforces it, with `device/catalogue.rs` and `DeviceType`'s variants the only exceptions.

pub mod catalogue;
pub mod neon;
pub mod tobii;
#[cfg(any(test, fuzzing))]
pub mod fuzz_target;
#[cfg(test)]
pub(crate) mod mock_http;

pub use catalogue::{discover_devices, driver_for, payload_carries_pupil, ping_device, probe_device, spec_for, start_driver, TRACKERS};
