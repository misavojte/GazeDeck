#![cfg(test)]
//! wire-samples.ts: serde_json samples of real values, checked by `ui:check`.

use std::collections::BTreeSet;
use std::sync::Arc;

use gazedeck_app::{DeviceLiveState, DeviceStatus, SystemStatus};
use gazedeck_app::session::ValidationCompleteResult;
use gazedeck_analysis::delivery::OffsetSource;
use gazedeck_core::telemetry::DeviceLink;
use gazedeck_core::validation::LagScore;

use super::event_map::event_samples;
use super::staleness::{normalise, BLESS};

pub(super) struct Sample {
    pub(super) name: &'static str,
    pub(super) ty: &'static str,
    pub(super) json: serde_json::Value,
}

pub(super) fn sample<T: serde::Serialize>(name: &'static str, ty: &'static str, v: &T) -> Sample {
    Sample { name, ty, json: serde_json::to_value(v).unwrap() }
}

/// A sample of a plain DTO: its zero value with `over` written on it, so a field added in Rust
/// needs no edit here. A type whose serde shape differs from its declaration (NaN as null,
/// flatten, tags) is sampled from a real value instead, which is what checks that difference.
fn shaped<T: specta::Type>(name: &'static str, over: serde_json::Value) -> Sample {
    let ty = Box::leak(gazedeck_contract::type_name_of::<T>().into_boxed_str());
    Sample { name, ty, json: gazedeck_contract::overlay(gazedeck_contract::blank_of::<T>(), over) }
}

fn target_json(label: &str) -> serde_json::Value {
    let mut o = serde_json::Map::new();
    o.insert("label".into(), label.into());
    for k in [
        "acc_x_deg", "acc_y_deg", "acc_deg", "rms_x_deg", "rms_y_deg", "rms_deg", "std_x_deg", "std_y_deg",
        "std_deg", "data_loss_pct", "match_distance_mm", "fixation_duration_ms", "offset_x_mm", "offset_y_mm",
    ] {
        o.insert(k.into(), serde_json::Value::Null);
    }
    o.insert("matched_fixation".into(), false.into());
    o.into()
}

fn device_score() -> gazedeck_core::validation::DeviceScore {
    let mut o = serde_json::Map::new();
    o.insert("device_id".into(), 1.into());
    o.insert("device_label".into(), "Neon".into());
    o.insert("targets".into(), serde_json::json!([target_json("A")]));
    for k in [
        "overall_data_loss_pct", "loss_missing_pct", "loss_tracker_pct", "loss_freshness_pct", "loss_registration_pct",
        "loss_of_received_pct", "dist_lim_mm", "classifier_distance_mm", "layout_max_distance_mm",
    ] {
        o.insert(k.into(), 0.0.into());
    }
    o.insert("classifier_rate_hz".into(), 200.0.into());
    o.insert("gaze_rate_hz".into(), serde_json::Value::Null);
    for k in ["n_samples", "n_expected_samples", "n_fixations", "n_eligible_fixations"] {
        o.insert(k.into(), 0.into());
    }
    for k in ["global_shift_applied", "capture_truncated"] {
        o.insert(k.into(), false.into());
    }
    o.insert("classifier_distance_measured".into(), true.into());
    o.insert("lag".into(), serde_json::Value::Null);
    o.insert("points_window".into(), serde_json::Value::Null);
    o.insert("nod_window".into(), serde_json::Value::Null);
    serde_json::from_value(o.into()).expect("DeviceScore sample")
}

fn integrity() -> gazedeck_core::recording::RecordingIntegrity {
    gazedeck_core::recording::RecordingIntegrity {
        devices: vec![],
        journal_complete: true,
        journal_io_failures: 0,
        journal_truncated: false,
        consumer_complete: true,
    }
}

/// A recording whose journal lost two rows: `problems` non-empty in the `ClosedRecording` sample.
pub(super) fn journal_short() -> gazedeck_core::recording::RecordingIntegrity {
    gazedeck_core::recording::RecordingIntegrity { journal_complete: false, journal_io_failures: 2, ..integrity() }
}

/// `LagScore::usable` per status, so the GUI mock never restates the rule.
fn lag_usable_by_status(lag: &LagScore) -> serde_json::Map<String, serde_json::Value> {
    use gazedeck_core::validation::LagStatus::*;
    [Good, Fair, Imprecise, OutOfRange, NoHeadMotion, NoStillGaze, Unavailable]
        .into_iter()
        .map(|status| {
            let key = serde_json::to_value(status).unwrap().as_str().unwrap().to_string();
            (key, serde_json::Value::Bool(LagScore { status, ..lag.clone() }.usable()))
        })
        .collect()
}

pub(super) fn samples() -> Vec<Sample> {
    use gazedeck_app::offline::OutdatedCause;
    use gazedeck_app::offline::{DeliveryStatus, DeviceDeliveryDetail, DeviceValidationSummary, FixationsStatus};
    use gazedeck_core::vision::{DetectedTag, ExpectedTagQuad, SurfaceOverlay};
    let live = DeviceLiveState {
        detected_tags: Arc::from(vec![DetectedTag {
            tag_id: 3,
            corners: [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)],
            center: (0.5, 0.5),
        }]),
        surfaces: Arc::from(vec![gazedeck_core::live::SurfaceLiveState {
            surface_overlay: Some(Arc::new(SurfaceOverlay {
                outline: vec![Some([1.0, 2.0]), None],
                expected_tags: vec![ExpectedTagQuad {
                    tag_id: 0,
                    corners: [Some([0.0, 0.0]), None, Some([1.0, 0.0]), Some([1.0, 1.0])],
                }],
                targets: vec![None],
            })),
            ..Default::default()
        }]),
        ..Default::default()
    };
    let lag = LagScore {
        status: gazedeck_core::validation::LagStatus::Good,
        lag_ms: 31.0,
        ci_low_ms: 24.0,
        ci_high_ms: 38.0,
        vor_gain: 1.0,
        windows: 1,
        rejected: 0,
        head_motion_deg: 1.0,
    };
    let verdict = gazedeck_core::validation::EpisodeVerdict::NoneMatched;
    let causes = vec![OutdatedCause::Rules, OutdatedCause::Settings];
    let count = gazedeck_app::session::ValidationCount { completed: 1, usable: 1 };
    let mut v = vec![
        sample("deviceLiveState", "DeviceLiveState", &live),
        shaped::<SystemStatus>(
            "systemStatus",
            serde_json::json!({
                "devices": [gazedeck_contract::overlay(gazedeck_contract::blank_of::<DeviceStatus>(), serde_json::json!({
                    "device_id": 1, "name": "Neon", "label": "Neon 1", "hardware_id": "hw", "address": "10.0.0.2",
                    "port": 8080, "active": true, "device_type": "neon", "reachable": true,
                }))],
                "active_device_ids": [1],
                "broadcaster": { "running": true, "host": "0.0.0.0", "port": 9000 },
                "records": true,
                "validates": true,
            }),
        ),
        sample("linkConnecting", "DeviceLink", &DeviceLink::Connecting),
        sample("linkStreaming", "DeviceLink", &DeviceLink::Streaming),
        sample("linkSilent", "DeviceLink", &DeviceLink::Silent { seconds: 3 }),
        sample(
            "linkReconnecting",
            "DeviceLink",
            &DeviceLink::Reconnecting { stream: "gaze".into(), attempt: 2, error: None, gaze_flowing: false },
        ),
        sample("linkFailed", "DeviceLink", &DeviceLink::Failed { stream: "gaze".into(), error: "x".into(), gaze_flowing: false }),
        sample(
            "closedRecording",
            "ClosedRecording",
            &gazedeck_app::ClosedRecording::new("C:/rec/s1".into(), journal_short(), None, None),
        ),
        sample(
            "deviceValidationSummary",
            "DeviceValidationSummary",
            &DeviceValidationSummary { device_id: 1, device: "Neon".into(), count, timed_lag_ms: Some(31.0), newest: None },
        ),
        sample("lagScore", "LagScore", &lag),
        sample(
            "nodProgress",
            "NodProgress",
            &gazedeck_app::session::NodProgress {
                episode_id: "e1".into(),
                device_id: 1,
                lag: lag.clone(),
                nod_s: 6.0,
                good_in_a_row: 1,
                good_needed: gazedeck_app::session::GOOD_IN_A_ROW,
                measured: false,
            },
        ),
        sample("lagUsable", "Record<LagStatus, boolean>", &lag_usable_by_status(&lag)),
        sample(
            "validationCompleteResult",
            "ValidationCompleteResult",
            &ValidationCompleteResult {
                episode_id: "e1".into(),
                device_id: 1,
                target_count: 1,
                number: Some(1),
                device: device_score(),
                verdict,
                conditions: vec![],
                condition_notes: vec![],
                matches_trusted: true,
                usable: false,
                lag_usable: lag.usable(),
                artefact_path: None,
                warnings: vec![],
                lag_applied_ms: None,
            },
        ),
        shaped::<DeliveryStatus>(
            "deliveryStatus",
            serde_json::json!({ "generated_at": "t", "n_devices": 1, "n_consumers": 1, "n_echoes": 1, "outdated_causes": causes }),
        ),
        shaped::<FixationsStatus>(
            "fixationsStatus",
            serde_json::json!({ "generated_at": "t", "n_fixations": 1, "outdated_causes": causes }),
        ),
        sample(
            "deviceDeliveryDetail",
            "DeviceDeliveryDetail",
            &DeviceDeliveryDetail {
                label: "Neon".into(),
                a_ms: None,
                offset_source: OffsetSource::TwoWayProbe,
                b_ms: None,
                pose: None,
            },
        ),
    ];
    v.push(sample("nodInferred5Targets", "string", &gazedeck_app::session::nod_inferred_warning(5)));
    v.extend(event_samples());
    v
}

/// wire-samples.ts: each sample as `export const <name> = <json> satisfies
/// <Type>;`; `npm run ui:check` type-checks it against types.ts, so tsc checks
/// each `kind` literal, flattened keys and missing required keys.
pub(super) fn render_samples() -> String {
    let all = samples();
    // Identifiers of each type expression (`Record<LagStatus, boolean>` imports `LagStatus`), TS built-ins left out.
    let types: BTreeSet<&str> = all
        .iter()
        .flat_map(|s| s.ty.split(|c: char| !c.is_ascii_alphanumeric() && c != '_'))
        .filter(|t| !t.is_empty() && !matches!(*t, "string" | "boolean" | "number" | "Record"))
        .collect();
    let mut out = String::from("// Generated by tauri/src/app/ts_export/ from serde_json samples. Do not edit. Bless: ");
    out.push_str(BLESS);
    out.push_str("\nimport type { ");
    out.push_str(&types.into_iter().collect::<Vec<_>>().join(", "));
    out.push_str(" } from \"../app/lib/types\";\n");
    for s in &all {
        out.push_str(&format!(
            "\nexport const {} = {} satisfies {};\n",
            s.name,
            serde_json::to_string_pretty(&s.json).unwrap(),
            s.ty
        ));
    }
    normalise(&out)
}
