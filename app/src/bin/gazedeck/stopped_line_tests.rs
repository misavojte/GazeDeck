//! The `stopped` line serialises the app's `ClosedRecording` members, the
//! cause sentences included, never a hand mirror.

use gazedeck_core::recording::{DeviceIntegrity, RecordingIntegrity};

use super::protocol::stopped_line;

/// An incomplete recording: every device cause, both journal causes, lost consumer rows.
fn incomplete() -> RecordingIntegrity {
    RecordingIntegrity {
        devices: vec![
            DeviceIntegrity {
                device_id: 1, label: "Neon A".into(), complete: false, io_failures: 1240,
                truncated_streams: vec!["gazes.jsonl.zst".into()], writer_panicked: true, lost_before_writing: 4,
            },
            DeviceIntegrity {
                device_id: 2, label: "Neon B".into(), complete: true, io_failures: 0, truncated_streams: vec![],
                writer_panicked: false, lost_before_writing: 0,
            },
        ],
        journal_complete: false,
        journal_io_failures: 1,
        journal_truncated: true,
        consumer_complete: false,
    }
}

fn closed() -> gazedeck_app::ClosedRecording {
    gazedeck_app::ClosedRecording::new("C:/rec/s1".into(), incomplete(), None, None)
}

/// `stopped.problems` is the core rule's output for the closed integrity; `null`
/// when nothing closed and when the close failed.
#[test]
fn stopped_line_problems_match_the_closed_recording() {
    let closed = closed();
    let want = serde_json::to_value(closed.integrity.problems()).unwrap();
    assert_eq!(
        want,
        serde_json::json!([
            "Neon A: 1,240 disk writes failed, gaze rows cut short when closing, recording writer stopped, data lost before writing",
            "journal: 1 row not written", "journal cut short when closing", "consumer rows (notes) lost",
        ])
    );
    let line = stopped_line(Some("C:/rec/s1"), 0, None, Some(&closed));
    assert_eq!(line["stopped"]["problems"], want);

    let (ended, outcome) = crate::record::decide_end(Ok(Some("C:/rec/s1".into())), Ok(Some(closed)), 0);
    assert!(outcome.is_ok(), "an incomplete recording still exits 0");
    assert_eq!(ended.expect("stopped")["stopped"]["problems"], want);

    let complete = gazedeck_app::ClosedRecording::new(
        "C:/rec/s1".into(),
        RecordingIntegrity { devices: vec![], consumer_complete: true, journal_complete: true, journal_io_failures: 0, journal_truncated: false },
        None,
        None,
    );
    assert_eq!(stopped_line(None, 0, None, Some(&complete))["stopped"]["problems"], serde_json::json!([]));

    let (none, _) = crate::record::decide_end(Ok(Some("C:/rec/s1".into())), Ok(None), 0);
    let none = none.expect("stopped");
    assert!(none["stopped"]["problems"].is_null() && none["stopped"]["integrity"].is_null());
    let (failed, outcome) = crate::record::decide_end(Ok(Some("C:/rec/s1".into())), Err("boom".into()), 0);
    assert!(outcome.is_err(), "a failed close exits 1");
    let failed = failed.expect("stopped");
    assert!(failed["stopped"]["problems"].is_null() && failed["stopped"]["integrity"].is_null());
    assert_eq!(failed["stopped"]["error"], "boom");
}

/// Each `stopped.integrity` device has exactly the struct's keys,
/// `lost_before_writing` among them.
#[test]
fn stopped_integrity_device_keys_equal_the_struct() {
    let closed = closed();
    let line = stopped_line(Some("C:/rec/s1"), 0, None, Some(&closed));
    let keys = |v: &serde_json::Value| {
        let mut k: Vec<String> = v.as_object().expect("object").keys().cloned().collect();
        k.sort();
        k
    };
    let device = serde_json::to_value(&closed.integrity.devices[0]).unwrap();
    assert_eq!(keys(&line["stopped"]["integrity"]["devices"][0]), keys(&device));
    assert!(keys(&device).iter().any(|k| k == "lost_before_writing"));
}

/// `stopped.integrity` is the `RecordingIntegrity` alone, not
/// the flattened `ClosedRecording` with its `dir`, `validation` and `problems`.
#[test]
fn stopped_integrity_is_the_serialised_recording_integrity() {
    let closed = closed();
    let line = stopped_line(Some("C:/rec/s1"), 0, None, Some(&closed));
    let integrity = &line["stopped"]["integrity"];
    assert_eq!(integrity, &serde_json::to_value(&closed.integrity).unwrap());
    for k in ["dir", "validation", "problems"] {
        assert!(integrity.get(k).is_none(), "{k} leaked into integrity: {integrity}");
    }
    assert!(integrity["devices"].is_array());
}
