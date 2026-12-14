#![cfg(test)]
//! `AppEventMap`: each event name to its payload type, from real events.

use gazedeck_app::session::Readiness;
use gazedeck_app::AppEvent;

use super::key_checks::declared_keys;
use super::wire_samples::Sample;

pub(super) fn sample_events() -> Vec<AppEvent> {
    vec![
        AppEvent::DeviceLog { device_id: 1, level: "WARN".into(), message: "m".into(), topic: gazedeck_core::logging::LogTopic::General },
        AppEvent::DeviceConnected { device_id: 1 },
        AppEvent::DeviceDisconnected { device_id: 1 },
        AppEvent::FrameServer { device_id: 1, port: 9000 },
        AppEvent::LiveState { device_id: 1, state: Box::default(), episode: None },
        AppEvent::Window {
            device_id: 1,
            gaze: Vec::new(),
            pose: Vec::new(),
            max_reproj_err_px: 2.0,
            max_pose_age_ms: 50.0,
            probe: None,
        },
        AppEvent::Warmup {
            device_id: 1,
            readiness: Readiness { link: true, gaze: false, video: false },
            timeout_s: 30.0,
        },
        AppEvent::ConsumerLeft { peer: "10.0.0.5:51234".into(), remaining: 0, close_code: None },
        AppEvent::AnalysisRun(gazedeck_app::offline::AnalysisRun {
            profile_id: "p1".into(),
            total: 3,
            done: 1,
            computing: Some("C:/sessions/a".into()),
            failures: Vec::new(),
            finished: false,
            waiting_for: None,
            set_aside: vec![gazedeck_app::offline::SetAside { path: "C:/sessions/a".into(), revision: 20 }],
        }),
        AppEvent::MapperExport(gazedeck_app::offline::MapperExportStep {
            done: 1,
            total: 2,
            session: "C:/sessions/a".into(),
            devices: Vec::new(),
            error: Some("manifest.json cannot be read".into()),
        }),
        AppEvent::StudyExport(gazedeck_app::offline::StudyExportStep { done: 2, total: 5 }),
    ]
}

/// (sample const name, payload type). One row per variant, never shared.
const PAYLOADS: [(&str, &str); 11] = [
    ("eventDeviceLog", "DeviceLogPayload"),
    ("eventDeviceConnected", "DevicePayload"),
    ("eventDeviceDisconnected", "DevicePayload"),
    ("eventFrameServer", "FrameServerPayload"),
    ("eventLiveState", "LiveStatePayload"),
    ("eventWindow", "WindowPayload"),
    ("eventWarmup", "WarmupPayload"),
    ("eventConsumerLeft", "ConsumerLeftPayload"),
    ("eventAnalysisRun", "AnalysisRun"),
    ("eventMapperExport", "MapperExportStep"),
    ("eventStudyExport", "StudyExportStep"),
];

/// No `_` arm: a new variant fails to compile here. Constant indices: an arm past an ungrown
/// `PAYLOADS` fails to compile too (`unconditional_panic`).
fn payload_type(ev: &AppEvent) -> (&'static str, &'static str) {
    match ev {
        AppEvent::DeviceLog { .. } => PAYLOADS[0],
        AppEvent::DeviceConnected { .. } => PAYLOADS[1],
        AppEvent::DeviceDisconnected { .. } => PAYLOADS[2],
        AppEvent::FrameServer { .. } => PAYLOADS[3],
        AppEvent::LiveState { .. } => PAYLOADS[4],
        AppEvent::Window { .. } => PAYLOADS[5],
        AppEvent::Warmup { .. } => PAYLOADS[6],
        AppEvent::ConsumerLeft { .. } => PAYLOADS[7],
        AppEvent::AnalysisRun(_) => PAYLOADS[8],
        AppEvent::MapperExport(_) => PAYLOADS[9],
        AppEvent::StudyExport(_) => PAYLOADS[10],
    }
}

/// Both sides of `AppEventMap` read `sample_events()`: a variant without a sample would vanish unnoticed.
#[test]
fn every_app_event_has_one_sample() {
    let names: std::collections::BTreeSet<&str> = PAYLOADS.iter().map(|p| p.0).collect();
    assert_eq!(names.len(), PAYLOADS.len(), "two PAYLOADS rows share an event name");
    let mut count = [0usize; PAYLOADS.len()];
    for ev in sample_events() {
        let row = payload_type(&ev);
        count[PAYLOADS.iter().position(|p| *p == row).unwrap()] += 1;
    }
    let bad: Vec<String> = PAYLOADS
        .iter()
        .zip(count)
        .filter(|(_, n)| *n != 1)
        .map(|((name, _), n)| format!("{name}: {n} samples"))
        .collect();
    assert!(bad.is_empty(), "each AppEvent variant needs one sample and its own PAYLOADS row: {}", bad.join(", "));
}

pub(super) fn event_samples() -> Vec<Sample> {
    sample_events()
        .iter()
        .map(|ev| {
            let (name, ty) = payload_type(ev);
            Sample { name, ty, json: serde_json::to_value(ev.payload()).unwrap() }
        })
        .collect()
}

pub(super) fn render_event_map() -> String {
    let mut out = String::from("\nexport type AppEventMap = {\n");
    for ev in sample_events() {
        out.push_str(&format!("\t\"{}\": {};\n", ev.name(), payload_type(&ev).1));
    }
    out.push_str("};\n");
    out
}

#[test]
fn event_payload_keys_are_declared() {
    let committed =
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("app/lib/types.ts"))
            .unwrap();
    let map: Vec<(String, String)> = committed
        .lines()
        .skip_while(|l| !l.starts_with("export type AppEventMap"))
        .skip(1)
        .take_while(|l| l.starts_with('\t'))
        .filter_map(|l| {
            let (n, t) = l.trim().trim_end_matches(';').split_once("\": ")?;
            Some((n.trim_start_matches('"').to_string(), t.to_string()))
        })
        .collect();
    let events = sample_events();
    let mut want: Vec<&str> = events.iter().map(AppEvent::name).collect();
    want.sort_unstable();
    let mut got: Vec<&str> = map.iter().map(|(n, _)| n.as_str()).collect();
    got.sort_unstable();
    assert_eq!(got, want, "AppEventMap in the committed types.ts names every event");
    for ev in &events {
        let ty = &map.iter().find(|(n, _)| n == ev.name()).unwrap().1;
        let json = serde_json::to_value(ev.payload()).unwrap();
        let obj = json.as_object().unwrap();
        let (req, opt) = declared_keys(&committed, ty);
        for k in obj.keys() {
            assert!(req.contains(k) || opt.contains(k), "{k} emitted by {} but not declared on {ty}", ev.name());
        }
        for k in &req {
            assert!(obj.contains_key(k), "{k} declared required on {ty} but not emitted by {}", ev.name());
        }
    }
}
