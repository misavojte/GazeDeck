//! `build_manifest`, `software`: what `manifest.json` says a recording was run with.

use super::*;
use super::host_spec::host_spec;

pub(super) const Q1_SEGMENT: &str =
    "host-monotonic ms: vendor-payload parse (F1 ingress) -> surface-coordinate emission (gaze task)";

/// Pose-latency segment definition, beside [`Q1_SEGMENT`]: a percentile without its interval is not
/// reproducible.
pub(super) const POSE_LATENCY_SEGMENT: &str =
    "host-monotonic ms: scene access unit's last RTP packet off the socket -> registration received \
     by the live flow; segments queue + decode + mailbox + detect (poses.processing_ms) + handoff, \
     which sum to the total. Every received frame, superseded ones included. Transit before it \
     (capture -> host) needs the device-host probe offset and is delivery.report.json's pose.a_ms";

/// `build_commit` verbatim, `null` when the build recorded none, never an empty string.
pub(super) fn software(commit: Option<&str>) -> Value {
    serde_json::json!({
        "name": "GazeDeck Desktop (Rust/Tauri)",
        "version": env!("CARGO_PKG_VERSION"),
        "build_commit": commit,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_manifest(
    session_id: &str,
    label: Option<&str>,
    started_at: &str,
    devices: &[DeviceRegistration],
    pipeline_meta: &SessionPipelineMeta,
) -> Value {
    let device_entries: Vec<Value> = devices.iter().map(|d| {
        let label_slug = device_label_slug(&d.label);
        serde_json::json!({
            "device_id": d.device_id,
            "label": d.label,
            "device_type": d.device_type,
            "hardware_id": d.hardware_id,
            "configured_gaze_hz": d.configured_gaze_hz,
            // Intrinsics every pose row was solved with. Row-major (no nalgebra order).
            // Coefficients: OpenCV `[k1, k2, p1, p2, k3, k4, k5, k6]` Brown-Conrady, `[k1..k4]`
            // Kannala-Brandt.
            "calibration": {
                "camera_matrix_row_major": (0..3)
                    .flat_map(|r| (0..3).map(move |c| (r, c)))
                    .map(|(r, c)| d.calibration.camera_matrix[(r, c)])
                    .collect::<Vec<f64>>(),
                "distortion_coefficients": d.calibration.distortion_coefficients,
                "distortion_model": serde_json::to_value(&d.calibration.distortion_model)
                    .unwrap_or(Value::Null),
                "scene_camera_width_px": d.calibration.scene_camera_width_px,
                "scene_camera_height_px": d.calibration.scene_camera_height_px,
                // Seconds from the sensor's first row to its last (corners walked back to
                // centre-row time, `vision::RollingShutter`). `0.0`: global shutter or unmeasured.
                "rolling_shutter_readout_s": d.calibration.rolling_shutter_readout_s,
                // `device` (read now), `cache` (read earlier, kept in app data) or `spec_default`
                // (datasheet).
                "source": d.calibration.source,
            },
            "surfaces": d.surfaces,
            "validation_surface": d.validation_surface,
            // Criterion every episode is judged at, degrees, default resolved.
            "validation_accuracy_threshold_deg": d.validation_accuracy_threshold_deg,
            // Rows name a surface by its position in `surfaces`; `surfaces[i].id` is what consumers
            // got.
            "surface_key": "index",
            "directory": label_slug,
            "streams": [
                {
                    "file": POSES_FILE,
                    "kind": "pose",
                    "primary_key": ["device_ts", "surface"],
                    "row_envelope": ["seq", "wall_ts"],
                    // `wall_ts` is the live flow's receipt stamp, not the writer's: makes the
                    // offline transit segment computable.
                    "row_fields": row_fields::<PoseRow>(),
                },
                {
                    "file": GAZES_FILE,
                    "kind": "gaze",
                    "primary_key": "device_ts",
                    // Pose keys resolve against poses of the same `surface`.
                    "foreign_keys": {
                        "used_pose_device_ts": "poses.device_ts",
                        "interpolated_to_device_ts": "poses.device_ts",
                    },
                    "row_envelope": ["seq", "wall_ts"],
                    "row_fields": row_fields::<GazeRow>(),
                },
                {
                    "file": format!("video.{}", d.video_ext),
                    "kind": "video",
                    "format": d.video_format,
                    // Elementary stream carries no timing: presentation times live in the index
                    // (remuxing without it guesses a constant rate that drifts from the gaze
                    // clock).
                    "timing": VIDEO_INDEX_FILE,
                },
                {
                    "file": VIDEO_INDEX_FILE,
                    "kind": "video_index",
                    "indexes": format!("video.{}", d.video_ext),
                    "primary_key": "seq",
                    "row_fields": row_fields::<VideoIndexRow>(),
                },
                {
                    "file": CLOCK_PAIRS_FILE,
                    "kind": "clock_pairs",
                    // Written whole at stop.
                    "row_fields": row_fields::<ClockPairRow>(),
                },
                {
                    "file": CLOCK_PROBE_FILE,
                    "kind": "clock_probe",
                    // Written whole at stop. One row per two-way probe: host wall clock at send and
                    // reply, the device's reading, round trip on host monotonic. The offline offset
                    // rests on these; footer `time_echo.samples` are per-batch summaries.
                    "row_fields": row_fields::<ClockProbeRow>(),
                }
            ],
            "validation_targets_norm": d.validation_targets_norm,
            "validation_targets_mm": d.validation_targets_mm,
        })
    }).collect();

    serde_json::json!({
        "schema_version": crate::recording_format::FORMAT_VERSION,
        "session_id": session_id,
        "label": label,
        "started_at": started_at,
        "profile": pipeline_meta.profile,
        "software": software(build_commit()),
        "system": host_spec(),
        "pipeline": ManifestPipeline {
            max_pose_age_ms: pipeline_meta.max_pose_age_ms,
            q1_latency_segment: Q1_SEGMENT.into(),
            pose_latency_segment: POSE_LATENCY_SEGMENT.into(),
            live: pipeline_meta.live.clone(),
        },
        // Per-device footer blocks `stop()` will write, from the same constant, so the manifest
        // cannot advertise a block the writer omits. Names only. Lets a consumer select sessions
        // without opening every footer.
        "footer": {
            "file": "footer.json",
            "per_device_blocks": FOOTER_PER_DEVICE_BLOCKS,
        },
        "session_streams": [
            {
                "file": JOURNAL_FILE,
                "kind": "journal",
                "row_envelope": ["seq", "wall_ts"],
            },
            {
                "file": CONSUMER_FILE,
                "kind": "consumer",
                "row_envelope": ["seq", "wall_ts"],
                "wall_ts_meaning": "host wall clock at arrival of the frame, stamped before parsing",
                "row_fields": row_fields::<ConsumerRow>(),
                // An echo row answers exactly one gaze row: same device, same device timestamp,
                // bit-for-bit.
                "foreign_keys": {
                    "(device_id, device_ts)": "devices/*/gazes.jsonl.zst (device_ts)",
                },
            }
        ],
        "consumer_protocol": CONSUMER_PROTOCOL,
        "devices": device_entries,
    })
}
