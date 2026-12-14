//! Which clock a number came from: the device's NTP-aligned clock as a type, the one host wall read, the RTP to Unix mapping and the two-way probe. `DeviceTime` on every packet; offsets and windows go to the footer via `device::telemetry`. A leaf: reaches nothing in the graph.

mod device_time;
mod host;
mod probe_exchange;
pub mod rtp_clock;

pub use device_time::DeviceTime;
pub use host::host_wall_s;
pub use probe_exchange::{ProbeExchange, ProbeExchangeRecord, ProbeReply};
pub use rtp_clock::{ClockPair, ClockWindow, MediaObservation, RtpClock};
