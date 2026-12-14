//! What a tracker is, as data: every tunable (reconnect backoff, silence deadline, the operator sentence for a bad device clock) is one struct literal per tracker, readable by the engine, which is how the stream loops are generic.

use crate::device::PacketKind;
use crate::device::DeviceType;

#[derive(Debug, Clone, Copy)]
pub struct Backoff {
    pub initial_ms: u64,
    pub max_ms: u64,
    /// Re-resolve the connection state after this many consecutive failures (the Neon re-queries `/api/status` in case the phone reassigned ports); `None` disables.
    pub refresh_after: Option<u32>,
}

#[derive(Debug, Clone, Copy)]
pub struct StreamSpec {
    /// Telemetry and log key, also the `DeviceTelemetry` link name.
    pub name: &'static str,
    /// Packet kinds on this connection: the Neon opens one stream per kind, the Tobii carries both on `/live/all`.
    pub kinds: &'static [PacketKind],
    pub backoff: Backoff,
    /// Silence on the wire that ends the attempt, so the supervisor reconnects.
    pub silence_secs: u64,
}

impl StreamSpec {
    /// Whether this stream carries `kind`: decides which stages to build at connect, and per packet in a `debug_assert` catching a vendor mapping a packet to a kind its stream never declared.
    #[must_use]
    pub fn carries(&self, kind: PacketKind) -> bool {
        self.kinds.contains(&kind)
    }

    /// Whether the reader's overflow flag identifies this stream's packets (it carries no media identity). Single-kind stream: a genuine discontinuity; combined stream: the shed packet may be the other kind, and a video gap would re-arm the keyframe gate for a GOP over a lost gaze sample. Derived here so no driver decides it.
    #[must_use]
    pub const fn gap_flag_is_unambiguous(&self) -> bool {
        self.kinds.len() == 1
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TrackerSpec {
    pub device_type: DeviceType,
    /// Human-facing name prefix for generated device labels ("Pupil Neon 1").
    pub label_prefix: &'static str,
    /// Recorded-video file extension and the manifest `video_format` string.
    pub video_format: (&'static str, &'static str),
    /// What an operator does about a device with no usable time source: the only vendor-specific sentence in the implausible-clock report.
    pub clock_remedy: &'static str,
    /// Emit one DEBUG gaze dump every N accepted samples, or never.
    pub gaze_diag_every: Option<u64>,
    /// Whether the gaze payload's length selects its wire variant, so a session's distinct lengths say which variants it got (footer `gaze_payload_bytes`); false for self-describing payloads such as JSON.
    pub gaze_variant_by_len: bool,
    pub discovery: ServiceSpec,
    pub streams: &'static [StreamSpec],
}

impl TrackerSpec {
    /// The stream this tracker calls `name`: linear scan at connect; panics on an unknown name (compile-time literals, a miss is a typo).
    #[must_use]
    pub fn stream(&self, name: &str) -> &StreamSpec {
        self.streams
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("{} declares no stream named {name:?}", self.label_prefix))
    }
}

/// How one tracker announces itself on the network. The mDNS browse, IPv4 selection and dedup key are the engine's; a tracker supplies its service type and identity parsing. Plain `fn` pointers keep the spec a compile-time `static`.
#[derive(Debug, Clone, Copy)]
pub struct ServiceSpec {
    /// mDNS service type to browse, fully qualified.
    pub service_type: &'static str,
    /// Whether this resolved service name is ours: service types are not exclusive (the Neon advertises on the shared `_http._tcp`, beside printers and NAS); a private service type accepts everything.
    pub accepts: fn(&str) -> bool,
    /// Service name to (display name, hardware id), both optional: a name with neither still yields a reachable device.
    pub identify: fn(&str) -> (Option<String>, Option<String>),
}

/// Names of the streams carrying gaze: what `DeviceTelemetry::device_link` reads the gaze path from.
pub fn gaze_stream_names(streams: &'static [StreamSpec]) -> impl Iterator<Item = &'static str> {
    streams.iter().filter(|s| s.carries(PacketKind::Gaze)).map(|s| s.name)
}
