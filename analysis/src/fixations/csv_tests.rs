use super::*;
use super::super::classify::{EyeMovementType, FixationSample};

fn row(participant: &str, kind: EyeMovementType, id: Option<u32>, surface: Option<&str>) -> EventRow {
    EventRow {
        stimulus: "Session".to_string(),
        participant: participant.to_string(),
        timestamp_ms: 0.0,
        duration_ms: 5.0,
        end_ms: 5.0,
        kind,
        x_mm: None,
        y_mm: None,
        fixation_id: id,
        surface: surface.map(str::to_string),
        samples: Vec::new(),
    }
}

#[test]
fn header_is_exact() {
    let text = render_gazeplotter_csv(&[]);
    let first_line = text.lines().next().unwrap();
    assert_eq!(first_line, "stimulus,participant,timestamp,duration,eyemovementtype,AOI,X,Y,fixation_id,surface");
    let samples = render_fixation_samples_csv(&[]);
    assert_eq!(samples, "participant,fixation_id,device_ts,surface,x_mm,y_mm\n");
}

#[test]
fn golden_row_rendering() {
    let rows = vec![EventRow {
        timestamp_ms: 1240.5,
        duration_ms: 212.0,
        end_ms: 1452.5,
        x_mm: Some(143.2),
        y_mm: Some(88.7),
        ..row("Neon 1", EyeMovementType::Fixation, Some(3), Some("Screen"))
    }];
    let text = render_gazeplotter_csv(&rows);
    let mut lines = text.lines();
    assert_eq!(lines.next().unwrap(), HEADER);
    assert_eq!(lines.next().unwrap(), "Session,Neon 1,1240.5,212.0,Fixation,,143.2,88.7,3,Screen");
    assert!(lines.next().is_none());
}

#[test]
fn empty_positions_render_as_empty_fields() {
    let text = render_gazeplotter_csv(&[row("Neon 1", EyeMovementType::TrackingLoss, None, None)]);
    let row_line = text.lines().nth(1).unwrap();
    assert_eq!(row_line, "Session,Neon 1,0.0,5.0,TrackingLoss,,,,,");
}

#[test]
fn stimulus_and_participant_are_quoted_when_they_contain_a_comma() {
    let rows = vec![EventRow {
        stimulus: "Validation 1 (rejected)".to_string(),
        duration_ms: 0.0,
        end_ms: 0.0,
        ..row("Neon, 1", EyeMovementType::NotClassified, None, Some("Left, top"))
    }];
    let text = render_gazeplotter_csv(&rows);
    let row_line = text.lines().nth(1).unwrap();
    assert!(row_line.starts_with("Validation 1 (rejected),\"Neon, 1\","));
    assert!(row_line.ends_with(",,\"Left, top\""), "{row_line}");
}

#[test]
fn fixation_samples_render_one_line_per_sample_of_fixation_rows() {
    let s = |t: f64, x: f64, y: f64| FixationSample { device_ts: t, x_mm: x, y_mm: y };
    let rows = vec![
        EventRow { samples: vec![s(1_790_000_000.0051234, 1.23456, 2.0)], ..row("P", EyeMovementType::Fixation, Some(1), Some("A")) },
        row("P", EyeMovementType::SurfaceLoss, None, None),
        EventRow {
            samples: vec![s(1_790_000_001.0, 3.0, 4.0), s(1_790_000_001.005, 5.0, -0.0004)],
            ..row("P", EyeMovementType::Fixation, Some(2), Some("A"))
        },
    ];
    assert_eq!(
        render_fixation_samples_csv(&rows),
        "participant,fixation_id,device_ts,surface,x_mm,y_mm\n\
         P,1,1790000000.0051234,A,1.235,2.000\n\
         P,2,1790000001,A,3.000,4.000\n\
         P,2,1790000001.005,A,5.000,-0.000\n"
    );
}

/// A label with a comma, a quote and a newline keys one participant and survives the rewrite byte for byte.
#[test]
fn offset_fixation_ids_keys_quoted_participants_and_keeps_every_other_byte() {
    let label = "Doe, \"J\"\nSmith";
    let rows = vec![
        EventRow { x_mm: Some(1.0), y_mm: Some(2.0), ..row(label, EyeMovementType::Fixation, Some(1), Some("A")) },
        row(label, EyeMovementType::TrackingLoss, None, None),
        row("Smith, J", EyeMovementType::Fixation, Some(1), Some("A")),
        row(label, EyeMovementType::Fixation, Some(2), Some("B")),
    ];
    let text = render_gazeplotter_csv(&rows);
    let offset = HashMap::from([(label.to_string(), 5)]);
    let out = offset_fixation_ids(&text, &offset, None).unwrap();
    assert_eq!(out.header, HEADER);
    assert_eq!(out.rows, 4);
    assert_eq!(out.max_id, HashMap::from([(label.to_string(), 2), ("Smith, J".to_string(), 1)]));
    let expected = render_gazeplotter_csv(&[
        EventRow { fixation_id: Some(6), ..rows[0].clone() },
        rows[1].clone(),
        rows[2].clone(),
        EventRow { fixation_id: Some(7), ..rows[3].clone() },
    ]);
    assert_eq!(format!("{HEADER}\n{}", out.body), expected);
    let unchanged = offset_fixation_ids(&text, &HashMap::new(), None).unwrap();
    assert_eq!(format!("{HEADER}\n{}", unchanged.body), text, "no offset: byte-identical");
}

#[test]
fn offset_fixation_ids_finds_columns_by_name_and_refuses_without_them() {
    let swapped = "fixation_id,participant\n1,P\n,P\n";
    let out = offset_fixation_ids(swapped, &HashMap::from([("P".to_string(), 10)]), None).unwrap();
    assert_eq!(out.body, "11,P\n,P\n");
    let err = offset_fixation_ids("participant,id\nP,1\n", &HashMap::new(), None).err().unwrap();
    assert!(err.contains("fixation_id"), "{err}");
}

/// A recording folder with a comma or quote comes back as one field; the header stays the input's; no recording: byte-identical.
#[test]
fn offset_fixation_ids_appends_quoted_recording() {
    let text = "participant,fixation_id\n\"Doe, J\",1\nP,\n";
    let out = offset_fixation_ids(text, &HashMap::from([("P".to_string(), 3)]), Some("a,\"b\"")).unwrap();
    assert_eq!(out.header, "participant,fixation_id");
    assert_eq!(out.body, "\"Doe, J\",1,\"a,\"\"b\"\"\"\nP,,\"a,\"\"b\"\"\"\n");
    let back = records(&format!("{}\n{}", out.header, out.body));
    assert_eq!(back[1], ["Doe, J", "1", "a,\"b\""]);
    assert_eq!(back[2], ["P", "", "a,\"b\""]);
    let none = offset_fixation_ids(text, &HashMap::new(), None).unwrap();
    assert_eq!(format!("{}\n{}", none.header, none.body), text, "no recording: byte-identical");
}

/// Start 10.06 / end 20.04 then start 20.04 / end 30.0: separate rounding printed 10.1 + 10.0 = 20.1 against the next 20.0; rounded end minus rounded start tiles, and a note at the boundary prints the next row's start.
#[test]
fn printed_rows_tile_where_separate_rounding_would_not() {
    let rows = vec![
        EventRow { timestamp_ms: 10.06, duration_ms: 20.04 - 10.06, end_ms: 20.04, ..row("P", EyeMovementType::Fixation, Some(1), Some("A")) },
        EventRow { timestamp_ms: 20.04, duration_ms: 30.0 - 20.04, end_ms: 30.0, ..row("P", EyeMovementType::NotClassified, None, Some("A")) },
    ];
    let text = render_gazeplotter_csv(&rows);
    let lines: Vec<&str> = text.lines().skip(1).collect();
    assert!(lines[0].starts_with("Session,P,10.1,9.9,"), "{}", lines[0]);
    assert!(lines[1].starts_with("Session,P,20.0,10.0,"), "{}", lines[1]);
    assert_eq!(timestamp_text(0.02004, 0.0), "20.0", "note path rounds the boundary as the row start");
    assert_eq!((text_tenths("-0.0"), text_tenths("12.3"), text_tenths("12.34"), text_tenths("12")), (Some(0), Some(123), None, None));
}
