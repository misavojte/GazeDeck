//! fixations.csv `participant` is the session's participant
//! (`RecordedSession::participant`), and the report joins on it.

use super::*;

fn one_device(label: &str) -> RecordedSession {
    let t = plain_trace(T0);
    session_of(vec![RecordedDevice::synthetic("Neon A", t.gazes.clone(), t.poses.clone())], Vec::new())
        .with_label(label)
}

fn two_devices(label: &str) -> RecordedSession {
    let (a, b) = (plain_trace(T0), plain_trace(T0 + 0.05));
    session_of(
        vec![
            RecordedDevice::synthetic("Neon A", a.gazes.clone(), a.poses.clone()).with_device_id(1),
            RecordedDevice::synthetic("Neon B", b.gazes.clone(), b.poses.clone()).with_device_id(2),
        ],
        Vec::new(),
    )
    .with_label(label)
}

fn participants(rows: &[Vec<String>]) -> BTreeSet<String> {
    rows.iter().map(|r| r[PARTICIPANT].clone()).collect()
}

/// Two sessions on one device label stay two participants; a two-device session names each device apart; a comma in the label is one quoted field.
#[test]
fn fixations_participant() {
    let (p14, _) = files_of(&one_device("P14"));
    let (p15, _) = files_of(&one_device("P15"));
    assert!(!p14.is_empty() && !p15.is_empty());
    assert_eq!(participants(&p14), BTreeSet::from(["P14".to_string()]));
    assert_eq!(participants(&p15), BTreeSet::from(["P15".to_string()]));

    let (two, _) = files_of(&two_devices("P14"));
    assert_eq!(participants(&two), BTreeSet::from(["P14 / Neon A".to_string(), "P14 / Neon B".to_string()]));

    let (smith, _) = files_of(&one_device("Smith, J"));
    assert!(!smith.is_empty());
    for row in &smith {
        assert_eq!(row.len(), 10);
        assert_eq!(row[PARTICIPANT], "Smith, J");
    }
}

/// Every row resolves to one `source[]` and one `results[]` entry via (participant, csv_stimulus); the device route gives the same entry, and the row's device time lies inside its bounds.
#[test]
fn classify_surface_join_by_participant() {
    let (rows, json) = files_of(&two_devices("P14"));
    assert!(!rows.is_empty());
    let source = json["source"].as_array().unwrap();
    let results = json["results"].as_array().unwrap();
    let mut seen = BTreeSet::new();
    for row in &rows {
        let p = row[PARTICIPANT].as_str();
        seen.insert(p.to_string());
        let src: Vec<_> = source.iter().filter(|s| s["participant"] == p).collect();
        assert_eq!(src.len(), 1, "{row:?} names one source");
        let on = |r: &&serde_json::Value| {
            r["surfaces"].as_array().unwrap().iter().any(|s| s["csv_stimulus"] == row[STIMULUS].as_str())
                || (row[X].is_empty() && r["stimulus"] == row[STIMULUS].as_str())
        };
        let by_participant: Vec<_> = results.iter().filter(|r| r["participant"] == p).filter(on).collect();
        assert_eq!(by_participant.len(), 1, "{row:?} names one result");
        let by_device: Vec<_> = results.iter().filter(|r| r["device"] == src[0]["device"]).filter(on).collect();
        assert_eq!(by_device, by_participant, "the device route reaches the same result");
        let result = by_participant[0];
        let abs = src[0]["time_origin_device_ts"].as_f64().unwrap() + row[TIMESTAMP].parse::<f64>().unwrap() / 1000.0;
        let (lo, hi) = (result["device_start"].as_f64().unwrap(), result["device_end"].as_f64().unwrap());
        assert!(abs >= lo - 0.05e-3 && abs <= hi + DT + 0.05e-3, "row {row:?} at {abs} outside [{lo}, {hi}]");
    }
    assert_eq!(seen.len(), 2, "both devices' rows are present");
}
