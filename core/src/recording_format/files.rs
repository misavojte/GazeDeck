//! One constant per file name in a recording directory.

/// `chrono` format of the local start stamp a recording folder's name begins with (`<stamp>_<label>_<id>`).
pub const FOLDER_STAMP_FORMAT: &str = "%Y%m%d_%H%M%S";

/// Session-level manifest: devices, calibration, surfaces, pipeline in force, `schema_version`.
/// Read through [`super::ManifestFile`], which checks the format first.
pub const MANIFEST_FILE: &str = "manifest.json";

/// Session-level footer, written once by `Recording::stop` (temp file, rename): totals and
/// per-device blocks (`FOOTER_PER_DEVICE_BLOCKS`), `integrity` among them. Absent until the
/// recording closes.
pub const FOOTER_FILE: &str = "footer.json";

/// Per-device gaze stream.
pub const GAZES_FILE: &str = "gazes.jsonl.zst";

/// Per-device pose stream.
pub const POSES_FILE: &str = "poses.jsonl.zst";

/// Session-level journal of episodes and segment markers.
pub const JOURNAL_FILE: &str = "journal.jsonl.zst";

/// Session-level folder of validation artefacts, `validation/{episode_id}.json` per completed
/// episode, written through [`super::write_atomically`] (`crate::validation::ValidationArtefact`).
pub const VALIDATION_DIR: &str = "validation";

/// Per-device sidecar: byte range and capture time of every access unit in `video.{ext}`.
/// Per-device byte range and capture time of every access unit in `video.{ext}`.
pub const VIDEO_INDEX_FILE: &str = "video_index.jsonl.zst";

/// Per-device `(device clock, host arrival)` pairs, one per RTCP Sender Report on every media: raw
/// material for the offline clock offset (`crate::clock::ClockPair`). Written whole at stop, never
/// on the packet path.
pub const CLOCK_PAIRS_FILE: &str = "clock_pairs.jsonl.zst";

/// Per-device raw two-way clock-probe exchanges (Neon Time Echo, G3 `system.time`), one row each,
/// so every offset estimator is an offline re-run; footer `time_echo.samples` are per-batch
/// summaries. Written whole at stop.
pub const CLOCK_PROBE_FILE: &str = "clock_probe.jsonl.zst";

/// Session-level stream of what consumers reported over the gaze WebSocket: echoes (optionally with
/// consumer clock stamps), round trips of GazeDeck's pings, JSON notes.
pub const CONSUMER_FILE: &str = "consumer.jsonl.zst";

pub const CONSUMER_PROTOCOL: &str = "gazedeck-gaze/1. outbound: one binary frame per gaze sample per \
device, refused samples included: a header [device_id, device_ts, gaze_surface, eye_h_deg, eye_v_deg], \
then one record per surface in the hello's surface order [x_norm, y_norm, status, m_xx, m_xy, m_yy], \
every field f64 LE, 8 * (5 + 6 * surfaces) bytes. gaze_surface is the index of the surface the gaze is \
on, -1 if none; eye_h_deg/eye_v_deg are the gaze direction relative to the scene camera's optical axis \
(right and up positive, NaN when the tracker marked the sample invalid or the lens model refused); \
status is 1 projected, 0 tracker marked invalid, -1 stale or swept too far, -2 no anchor, -3 lead, \
-4 ray missed; x_norm, y_norm and the metric are NaN unless status is 1; the metric is deg^2 per mm^2 \
at the gaze point, from the scene camera. hello: one JSON text frame first on every connection, naming \
the header, record and echo fields in wire order, the status legend, the active profile's surfaces \
(name, width_mm, height_mm) in record order and the validation surface's index; sent again, in order \
with the frames, whenever its text changes. Fields are only ever appended. echo: 32 bytes \
[device_id, device_ts, recv_ms, done_ms] f64 LE, the times read from the consumer's own clock, NaN when \
not taken; ping: GazeDeck pings once a second and records the pong round trip; note: any JSON text frame \
up to 4 KiB is stored verbatim. Every row is stamped on arrival with the host wall clock (wall_ts); \
consumer clocks are never compared with anything inside GazeDeck.";
