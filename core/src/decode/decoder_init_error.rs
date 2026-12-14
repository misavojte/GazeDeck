//! `DecoderInitError`: the H.264 decoder could not be constructed.

/// A host-environment problem, not a network one: fatal to the stream (`device::DriverError::DecoderInit`), since a retry fails identically.
#[derive(Debug, thiserror::Error)]
#[error("H.264 decoder init: {0}")]
pub struct DecoderInitError(pub String);
