//! What a device's stages count and observe while it streams, drained into the
//! recording's footer: `DeviceTelemetry`, its clock records, and the link state
//! derived from it. Below every stage that writes into it (`decode`, `device`)
//! and the contract that carries its handle (`recording_format`).

mod clock_telemetry;
mod device_telemetry;
mod link;

pub use clock_telemetry::{ClockPairRecord, ProbeOffsetCell, ProbeReading, TimeEchoSample, MAX_CLOCK_PAIRS, MAX_PROBE_EXCHANGES, MAX_TIME_ECHO_SAMPLES};
pub use device_telemetry::{DeviceTelemetry, GazeRefusal, RtpClockSnapshot, SCENE_DECODER_OPENH264, SCENE_DECODER_OPENH264_DETAIL};
pub use link::{DeviceLink, StreamLink, SILENT_AFTER_SECS};
