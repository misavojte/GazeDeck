#![cfg(test)]
//! The app's DTO samples (`app/tests/dto-samples/*.json`, the real readers run over a catalogue of
//! recordings), which `ui-review/session-samples.ts` reads as the GUI's wire types.

use serde_json::Value;

/// (element type, contents). Each file is an object keyed by case name; a case of
/// `validation_episodes` is an array of the element type.
const FILES: [(&str, &str); 7] = [
    ("StudyProfile", include_str!("../../../../app/tests/dto-samples/profiles.json")),
    ("RecordedSessionInfo", include_str!("../../../../app/tests/dto-samples/recordings.json")),
    ("RecordedSessionInfo", include_str!("../../../../app/tests/dto-samples/listed.json")),
    ("SessionAnalysisStatus", include_str!("../../../../app/tests/dto-samples/analysis.json")),
    ("ValidationEpisodeSummary", include_str!("../../../../app/tests/dto-samples/validation_episodes.json")),
    ("ValidationSummary", include_str!("../../../../app/tests/dto-samples/validation_summary.json")),
    ("DeliveryDetail", include_str!("../../../../app/tests/dto-samples/delivery_detail.json")),
];

/// Every case value with its wire type (array cases flattened), for the key checks.
pub(super) fn cases() -> Vec<(&'static str, Value)> {
    let mut out = Vec::new();
    for (ty, text) in FILES {
        let file: Value = serde_json::from_str(text).unwrap();
        for case in file.as_object().unwrap().values() {
            match case {
                Value::Array(a) => out.extend(a.iter().map(|v| (ty, v.clone()))),
                v => out.push((ty, v.clone())),
            }
        }
    }
    out
}
