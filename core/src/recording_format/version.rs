//! `FORMAT_VERSION`: the manifest's `schema_version`.
//!
//! Changing any row struct, file name or manifest field changes the format: bump in the same
//! commit. The fingerprint test pins every row struct's field list beside the version. A rename,
//! removal or change of meaning bumps the major; a minor only adds keys. A change to a live rule
//! deciding a row value (surface choice, projection, refusal) is a meaning change: major.
//!
//! `FormatVersion::check` refuses any version but this one. Replay tools (re-running the pipeline
//! over recordings, never a user-facing reader) also read [`SAME_ROW_KEYS_AS_CURRENT`]: on a meaning-only major append the previous version(s); on any key change empty it.

pub const FORMAT_VERSION: &str = "1.0";

/// Formats whose manifest, row and journal keys equal the current one (meaning-only majors). Replay
/// tools re-run the pipeline, so they read these; every other reader refuses them.
pub const SAME_ROW_KEYS_AS_CURRENT: &[&str] = &[];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording_format::*;

    fn keys<T: serde::Serialize>(v: &T) -> Vec<String> {
        let json = serde_json::to_value(v).unwrap();
        let mut k: Vec<String> = json.as_object().expect("a struct serialises to an object").keys().cloned().collect();
        k.sort();
        k
    }

    #[test]
    fn release_version_is_format_version() {
        assert_eq!(env!("CARGO_PKG_VERSION"), format!("0.{FORMAT_VERSION}"), "bump workspace version in root Cargo.toml with FORMAT_VERSION");
    }

    /// Every row kind's keys, in written order, beside the version they were pinned at: change a
    /// key, change the version, update the pin in one commit.
    #[test]
    fn row_fields_are_pinned_beside_the_format_version() {
        // A rename, removal or change of meaning is a new major (2.0), not 1.1.
        assert_eq!(FORMAT_VERSION, "1.0", "bump the pins below with the version");
        assert!(SAME_ROW_KEYS_AS_CURRENT.is_empty(), "a key change empties the replay list; a meaning-only major appends the old version");
        assert_eq!(row_fields::<GazeRow>(), [
            "device_ts", "surface", "surface_status", "surface_mm", "x_px", "y_px", "valid", "source_seq", "raw_x_norm",
            "raw_y_norm", "eyelid_aperture_mm", "pupil_diameter_mm", "used_pose_device_ts",
            "interpolated_to_device_ts", "x_norm", "y_norm", "x_mm", "y_mm", "dropped_by_freshness", "refusal",
            "latency_ms", "carried_deg", "eye_deg", "metric",
        ]);
        assert_eq!(row_fields::<PoseRow>(), [
            "device_ts", "surface", "rvec", "tvec", "distance_mm", "detected_tag_ids", "reproj_err_px",
            "processing_ms", "latency_ms", "queue_ms", "decode_ms", "mailbox_ms", "handoff_ms", "tracked",
            "forward_blur", "fit_tag_count", "pose_tag_count", "image_motion_px",
        ]);
        assert_eq!(row_fields::<VideoIndexRow>(), ["seq", "device_ts", "offset", "len", "keyframe", "gap_before"]);
        assert_eq!(row_fields::<ClockPairRow>(), ["stream", "media", "device_s", "host_s"]);
        assert_eq!(row_fields::<ClockProbeRow>(), ["host_send_s", "host_recv_s", "device_s", "rtt_ms"]);
        assert_eq!(
            row_fields::<ConsumerRow>(),
            ["kind", "peer", "device_id", "device_ts", "recv_ms_k", "done_ms_k", "rtt_ms", "raw"]
        );
        assert_eq!(serde_json::to_value(SurfaceStatuses::new([1, -1])).unwrap(), serde_json::json!([1, -1]));
        assert_eq!(
            serde_json::to_value(SurfacePoints::new([Some([1.5, 2.0]), None])).unwrap(),
            serde_json::json!([[1.5, 2.0], null])
        );
        let e = || "e".to_string();
        let journal = [
            JournalEvent::ValidationStart { episode_id: e(), device_id: 1 },
            JournalEvent::ValidationComplete { episode_id: e() },
            JournalEvent::ValidationNodStart { episode_id: e() },
            JournalEvent::ValidationCancel { episode_id: e(), reason: e() },
            JournalEvent::ValidationRejected { episode_id: e() },
            JournalEvent::SegmentStart { kind: e() },
            JournalEvent::SegmentEnd { kind: e() },
            JournalEvent::SceneLagApplied { device_id: 1, episode_id: e(), lag_ms: 0.0, ci_low_ms: 0.0, ci_high_ms: 0.0 },
            JournalEvent::SceneLagInForce { device_id: 1, lag_ms: 0.0, episode_id: None },
            JournalEvent::BatteryReading { device_id: 1, level_pct: 54, charging: None, age_s: 0 },
            JournalEvent::Mark { number: 1 },
            JournalEvent::ConsumerConnected { peer: e(), connected_wall_ts: 1.5 },
            JournalEvent::ConsumerDisconnected { peer: e(), close_code: Some(1000) },
        ];
        assert_eq!(journal.map(|j| serde_json::to_string(&j).unwrap()), [
            r#"{"type":"ValidationStart","episode_id":"e","device_id":1}"#,
            r#"{"type":"ValidationComplete","episode_id":"e"}"#,
            r#"{"type":"ValidationNodStart","episode_id":"e"}"#,
            r#"{"type":"ValidationCancel","episode_id":"e","reason":"e"}"#,
            r#"{"type":"ValidationRejected","episode_id":"e"}"#,
            r#"{"type":"SegmentStart","kind":"e"}"#,
            r#"{"type":"SegmentEnd","kind":"e"}"#,
            r#"{"type":"SceneLagApplied","device_id":1,"episode_id":"e","lag_ms":0.0,"ci_low_ms":0.0,"ci_high_ms":0.0}"#,
            r#"{"type":"SceneLagInForce","device_id":1,"lag_ms":0.0,"episode_id":null}"#,
            r#"{"type":"BatteryReading","device_id":1,"level_pct":54,"charging":null,"age_s":0}"#,
            r#"{"type":"Mark","number":1}"#,
            r#"{"type":"ConsumerConnected","peer":"e","connected_wall_ts":1.5}"#,
            r#"{"type":"ConsumerDisconnected","peer":"e","close_code":1000}"#,
        ]);
        // Manifest blocks written from structs.
        assert_eq!(row_fields::<SurfaceSnapshot>(), ["name", "width_mm", "height_mm", "tag_ids", "tag_layouts"]);
        assert_eq!(row_fields::<TagLayoutSnapshot>(), ["id", "corners_mm"]);
        assert_eq!(row_fields::<LiveConfig>(), ["detection", "projection", "decode"]);
        assert_eq!(
            row_fields::<ProjectionConfig>(),
            ["max_pose_age_s", "max_pose_lead_s", "max_reproj_error_px", "max_reproj_error_px_overdetermined", "min_pose_tags"]
        );
        assert_eq!(row_fields::<DecodeConfig>(), ["au_markerless_frames"]);
        assert_eq!(
            row_fields::<crate::vision::DetectionConfig>(),
            ["quad_decimate", "decode_sharpening", "nthreads", "max_pose_age_ms", "motion_budget_deg"]
        );
        // The closed value sets as written: `gazes.refusal`, `devices[].calibration.source`,
        // validation artefact `device.lag.status` and `device.nod_boundary`.
        let written = |v: serde_json::Value| v.as_str().expect("a unit variant is a string").to_string();
        let refusals = [GazeRefusalReason::Stale, GazeRefusalReason::Lead, GazeRefusalReason::NoAnchor, GazeRefusalReason::OffPlane];
        assert_eq!(
            refusals.map(|r| written(serde_json::to_value(r).unwrap())),
            ["stale", "lead", "no_anchor", "off_plane"]
        );
        use crate::camera::CalibrationSource;
        let sources = [CalibrationSource::Device, CalibrationSource::Cache, CalibrationSource::SpecDefault];
        assert_eq!(sources.map(|s| written(serde_json::to_value(s).unwrap())), ["device", "cache", "spec_default"]);
        assert_eq!(written(serde_json::to_value(crate::validation::LagStatus::OutOfRange).unwrap()), "out_of_range");
        use crate::validation::NodBoundary;
        let boundaries = [NodBoundary::Marked, NodBoundary::Inferred, NodBoundary::NotFound, NodBoundary::Unsplit];
        assert_eq!(boundaries.map(|b| written(serde_json::to_value(b).unwrap())), ["marked", "inferred", "not_found", "none"]);
        assert!(CONSUMER_PROTOCOL.starts_with(crate::egress::broadcaster::PROTOCOL));
    }

    /// The validation artefact (`validation/{episode_id}.json`) is part of the format: a key added
    /// or renamed without a bump is undetectable by readers.
    #[test]
    fn validation_artefact_keys_are_pinned_beside_the_format_version() {
        assert_eq!(FORMAT_VERSION, "1.0", "bump the artefact pin below with the version");
        let written = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/validation_artefact.json"));
        let artefact = crate::validation::ValidationArtefact::parse(written).expect("the fixture artefact parses");
        assert_eq!(
            keys(&artefact),
            ["completed_at", "conditions", "config", "device", "device_id", "episode_id", "target_count", "verdict"]
        );
        assert_eq!(
            keys(&artefact.device),
            [
                "accuracy_threshold_deg", "capture_truncated", "classifier_distance_measured", "classifier_distance_mm",
                "classifier_rate_hz", "device_id", "device_label", "dist_lim_mm", "gaze_rate_hz", "global_shift_applied",
                "lag", "layout_max_distance_mm", "layout_min_angle_deg", "layout_needed_angle_deg", "loss_freshness_pct",
                "loss_missing_pct", "loss_of_received_pct", "loss_registration_pct", "loss_tracker_pct", "median_acc_deg",
                "median_n", "n_eligible_fixations", "n_expected_samples", "n_fixations", "n_samples", "nod_boundary", "nod_window", "overall_data_loss_pct", "points_window", "targets",
            ]
        );
    }
}
