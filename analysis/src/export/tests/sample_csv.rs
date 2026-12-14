use super::fixtures::*;

use gazedeck_core::recording_format::Enveloped;

use crate::export::sample_csv::{Anchor, SampleCsv, SampleRows, SAMPLE_CSV_HEADER};
use crate::wall_to_device::{HostClock, HostPlacement, WallToDevice};
use gazedeck_core::clock::DeviceTime;
use gazedeck_core::recording_format::{ClockProbeRow, GazeRefusalReason, GazeRow, SurfaceSnapshot, SurfaceStatuses};

/// Every `Anchor::word` in `tests/fixtures/anchor_words.txt`, which the vocabulary check (`tests/code_layout.rs`) reads as `gaze.csv`'s anchor values. A new variant fails to compile in `listed` until added here; a changed word fails the equality until the fixture is updated.
#[test]
fn anchor_words_fixture_is_every_anchor_word() {
    fn listed(a: Anchor) -> usize {
        match a {
            Anchor::Bracketed => 0,
            Anchor::Held => 1,
            Anchor::Carried => 2,
            Anchor::Lead => 3,
            Anchor::None => 4,
        }
    }
    let every = [Anchor::Bracketed, Anchor::Held, Anchor::Carried, Anchor::Lead, Anchor::None];
    assert!(every.iter().enumerate().all(|(i, a)| listed(*a) == i), "each variant once, in order");
    let fixture = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/anchor_words.txt"));
    let pinned: Vec<&str> = fixture.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    assert_eq!(every.map(Anchor::word).to_vec(), pinned);
}


/// gaze.csv's header has `participant` before the two pupil columns; a label with a comma, quote, newline or lone CR is one quoted field, a zero-padded one stays its text.
#[test]
fn sample_csv_participant_column() {
    let header = crate::export::sample_csv::SAMPLE_CSV_HEADER;
    assert!(header.ends_with(",surface_status,participant,pupil_diameter_left_mm,pupil_diameter_right_mm,host_s"), "{header}");
    let columns = records(header)[0].len();
    let dir = temp("sample-csv");
    std::fs::create_dir_all(&dir).unwrap();
    let gazes: Vec<_> = [1.0, 1.005]
        .into_iter()
        .enumerate()
        .map(|(i, t)| Enveloped {
            seq: i as u64,
            wall_ts: t,
            row: crate::tests::gaze_row(t, 10.0, 20.0),
        })
        .collect();
    let path = dir.join("gaze.csv");
    for label in ["Smith, J", "014", "say \"hi\"", "Doe, \"J\"\nsecond\rthird", "first\nsecond", "lone\rcr"] {
        write(&gazes, label, &path);
        let text = std::fs::read_to_string(&path).unwrap();
        let mut recs = records(&text).into_iter();
        assert_eq!(recs.next().map(|h| h.join(",")).as_deref(), Some(header));
        let rows: Vec<Vec<String>> = recs.collect();
        assert_eq!(rows.len(), 2, "{text}");
        for fields in rows {
            assert_eq!(fields.len(), columns, "{fields:?}");
            assert_eq!(fields[columns - 4], label, "{fields:?}");
        }
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// gaze.csv ends in `pupil_diameter_left_mm,pupil_diameter_right_mm` after `participant`: empty per missing eye, the value as sent otherwise (0 included); a row without the key exports both empty without failing.
#[test]
fn gaze_csv_appends_pupil_diameters() {
    let header = crate::export::sample_csv::SAMPLE_CSV_HEADER;
    let names = records(header).remove(0);
    let n = names.len();
    assert_eq!(&names[n - 4..], ["participant", "pupil_diameter_left_mm", "pupil_diameter_right_mm", "host_s"]);
    let dir = temp("sample-csv-pupil");
    std::fs::create_dir_all(&dir).unwrap();
    let pupils = [[Some(3.25), Some(0.0)], [Some(3.5), None], [None, Some(-1.5)], [None, None]];
    let mut gazes: Vec<_> = pupils
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut row = crate::tests::gaze_row(1.0 + i as f64 * 0.005, 10.0, 20.0);
            row.pupil_diameter_mm = *p;
            Enveloped { seq: i as u64, wall_ts: 1.0, row }
        })
        .collect();
    let old: gazedeck_core::recording_format::GazeRow = serde_json::from_str(
        r#"{"device_ts":1.02,"x_px":2.0,"y_px":3.0,"valid":true,"raw_x_norm":0.5,"raw_y_norm":0.5,"dropped_by_freshness":false}"#,
    )
    .expect("5.10 row decodes");
    gazes.push(Enveloped { seq: 4, wall_ts: 1.0, row: old });
    let path = dir.join("gaze.csv");
    write(&gazes, "P1", &path);
    let text = std::fs::read_to_string(&path).unwrap();
    let rows: Vec<Vec<String>> = records(&text).into_iter().skip(1).collect();
    let tails: Vec<[&str; 2]> = rows.iter().map(|f| [f[n - 3].as_str(), f[n - 2].as_str()]).collect();
    assert_eq!(tails, [["3.250", "0.000"], ["3.500", ""], ["", "-1.500"], ["", ""], ["", ""]]);
    for f in &rows {
        assert_eq!(f.len(), n, "{f:?}");
        assert_eq!(f[n - 4], "P1");
    }
    std::fs::remove_dir_all(&dir).ok();
}


/// `gaze.csv` of `gazes`, one device, no surfaces or journal, placed by its own gaze rows.
fn write(gazes: &[Enveloped<GazeRow>], participant: &str, path: &std::path::Path) -> HostClock {
    let clock = WallToDevice::new(&[], gazes);
    let rows = SampleRows { gazes, surfaces: &[], journal: &[], device_id: 0, participant, clock: &clock };
    SampleCsv::write(&rows, path).unwrap().clock
}

/// The data rows of one device's `gaze.csv`, in memory, and the clock that placed `host_s`.
fn rows_text(gazes: &[Enveloped<GazeRow>], surfaces: &[SurfaceSnapshot], probe: &[ClockProbeRow], participant: &str) -> (String, HostClock) {
    let clock = WallToDevice::new(probe, gazes);
    let rows = SampleRows { gazes, surfaces, journal: &[], device_id: 0, participant, clock: &clock };
    let mut out = Vec::new();
    let host = SampleCsv::write_rows(&mut out, &rows, |_, _| {}).unwrap();
    (String::from_utf8(out).unwrap(), host.clock)
}

/// One device's `gaze.csv` rows, how `host_s` was placed, and the export's `host_s` sentences.
fn rows_placed(gazes: &[Enveloped<GazeRow>], probe: &[ClockProbeRow]) -> (String, HostPlacement, Vec<String>) {
    let clock = WallToDevice::new(probe, gazes);
    let rows = SampleRows { gazes, surfaces: &[], journal: &[], device_id: 0, participant: "P01", clock: &clock };
    let mut out = Vec::new();
    let placed = SampleCsv::write_rows(&mut out, &rows, |_, _| {}).unwrap();
    let warnings = SampleCsv::warnings(None, &placed, &clock);
    (String::from_utf8(out).unwrap(), placed, warnings)
}

fn column(name: &str) -> usize {
    records(SAMPLE_CSV_HEADER)[0].iter().position(|c| c == name).unwrap_or_else(|| panic!("{name}"))
}

const T_DEVICE: f64 = 1_764_000_000.123_456_7;

/// Floats at fixed decimals (mm, deg, pupil 3; norm 6; metric 8); `time_s` stays the device stamp's shortest text; a row without a surface point keeps its x/y cells empty.
#[test]
#[allow(clippy::approx_constant)] // 3.14159: the contract's value, not pi.
fn gaze_csv_writes_fixed_decimals() {
    let mut full = crate::tests::gaze_row(T_DEVICE, 123.456_789_123, 45.0);
    full.surface = Some(0);
    full.x_norm = Some(0.123_456_789);
    full.eye_deg = Some([12.345_678_9, -3.0]);
    full.metric = Some([0.000_912_345_678, 0.0, 1.0]);
    full.pupil_diameter_mm = [Some(3.14159_f32), None];
    full.eyelid_aperture_mm = Some([10.123_45, 9.0]);
    let mut bare = crate::tests::gaze_row(T_DEVICE + 0.005, 1.0, 2.0);
    bare.x_mm = None;
    let gazes = vec![Enveloped { seq: 0, wall_ts: 100.0, row: full }, Enveloped { seq: 1, wall_ts: 100.005, row: bare }];
    let (text, _) = rows_text(&gazes, &[], &[], "P1");
    let rows = records(&text);
    let cell = |r: usize, name: &str| rows[r][column(name)].clone();
    assert_eq!(cell(0, "time_s"), DeviceTime(T_DEVICE).to_string());
    assert_eq!(cell(0, "x_mm"), "123.457");
    assert_eq!(cell(0, "y_mm"), "45.000");
    assert_eq!(cell(0, "x_norm"), "0.123457");
    assert_eq!(cell(0, "y_norm"), "0.500000");
    assert_eq!(cell(0, "eye_h_deg"), "12.346");
    assert_eq!(cell(0, "eye_v_deg"), "-3.000");
    assert_eq!(cell(0, "m_xx"), "0.00091235");
    assert_eq!(cell(0, "m_xy"), "0.00000000");
    assert_eq!(cell(0, "m_yy"), "1.00000000");
    assert_eq!(cell(0, "eyelid_aperture_left_mm"), "10.123");
    assert_eq!(cell(0, "eyelid_aperture_right_mm"), "9.000");
    assert_eq!(cell(0, "pupil_diameter_left_mm"), "3.142");
    assert_eq!(cell(0, "pupil_diameter_right_mm"), "");
    assert_eq!(cell(1, "time_s"), DeviceTime(T_DEVICE + 0.005).to_string());
    for name in ["x_mm", "y_mm", "x_norm", "y_norm", "eye_h_deg", "m_xx"] {
        assert_eq!(cell(1, name), "", "{name}");
    }
}

/// A fully filled row (8-char surface, 3-char participant, two surfaces' status) averages at most 190 bytes with `host_s`, and every value reads back within half its last written decimal.
#[test]
fn gaze_csv_row_bytes_halved() {
    let offset = -0.0727;
    let probe: Vec<_> = (0..20).map(|k| crate::tests::probe_row(1_764_000_000.0 + f64::from(k), offset)).collect();
    let mut screen = surface(vec![]);
    screen.name = "Screen01".into();
    let surfaces = vec![screen.clone(), screen];
    let gazes: Vec<Enveloped<GazeRow>> = (0..1000)
        .map(|i| {
            let (a, b) = crate::tests::jitter(i, 1.0);
            let capture = 1_764_000_001.0 + i as f64 * 0.005 + a * 1e-4;
            let mut r = crate::tests::gaze_row(capture + offset, 250.0 + a * 300.0, 150.0 + b * 200.0);
            r.surface = Some(0);
            r.surface_status = Some(SurfaceStatuses::new([1, -1]));
            r.x_norm = Some(0.5 + a * 0.987_654_321);
            r.y_norm = Some(0.5 + b * 0.987_654_321);
            r.valid = Some(true);
            r.interpolated_to_device_ts = Some(DeviceTime(capture + offset));
            r.refusal = Some(GazeRefusalReason::NoAnchor);
            r.eyelid_aperture_mm = Some([10.0 + a as f32 * 3.33, 10.0 + b as f32 * 3.33]);
            r.eye_deg = Some([a * 40.0 + 0.123_456_789, b * 30.0 + 0.987_654_321]);
            r.metric = Some([0.009 + a * 1e-3, b * 1e-3, 0.009 + b * 1e-3]);
            r.pupil_diameter_mm = [Some(3.0 + a as f32), Some(3.0 + b as f32)];
            Enveloped { seq: i as u64, wall_ts: capture + 0.04 + a * 0.02, row: r }
        })
        .collect();
    let (text, _) = rows_text(&gazes, &surfaces, &probe, "P01");
    let rows = records(&text);
    assert_eq!(rows.len(), 1000);
    assert!(rows.iter().flatten().all(|c| !c.is_empty()), "every field filled");
    let mean = text.len() as f64 / 1000.0;
    assert!(mean <= 190.0, "mean row {mean} B");
    // The bundle's tail: a recorder folder name, a stimulus, no segment.
    let clock = WallToDevice::new(&probe, &gazes);
    let tail_rows = SampleRows { gazes: &gazes, surfaces: &surfaces, journal: &[], device_id: 0, participant: "P01", clock: &clock };
    let mut bundle = Vec::new();
    SampleCsv::write_rows(&mut bundle, &tail_rows, |_, s| s.push_str(",20261128_140322_P01a1b2c3d4,Validation 1,")).unwrap();
    let bundle_mean = bundle.len() as f64 / 1000.0;
    assert!(bundle_mean <= 230.0, "mean bundle row {bundle_mean} B");
    let back = |r: &Vec<String>, name: &str| r[column(name)].parse::<f64>().unwrap();
    for (r, g) in rows.iter().zip(&gazes) {
        let g = &g.row;
        let within = |name: &str, v: f64, half: f64| assert!((back(r, name) - v).abs() <= half * 1.000_001, "{name} {} vs {v}", back(r, name));
        within("x_mm", g.x_mm.unwrap(), 0.5e-3);
        within("y_mm", g.y_mm.unwrap(), 0.5e-3);
        within("x_norm", g.x_norm.unwrap(), 0.5e-6);
        within("y_norm", g.y_norm.unwrap(), 0.5e-6);
        let [h, v] = g.eye_deg.unwrap();
        within("eye_h_deg", h, 0.5e-3);
        within("eye_v_deg", v, 0.5e-3);
        let [xx, xy, yy] = g.metric.unwrap();
        within("m_xx", xx, 0.5e-8);
        within("m_xy", xy, 0.5e-8);
        within("m_yy", yy, 0.5e-8);
        let [l, rr] = g.eyelid_aperture_mm.unwrap();
        within("eyelid_aperture_left_mm", f64::from(l), 0.5e-3);
        within("eyelid_aperture_right_mm", f64::from(rr), 0.5e-3);
        within("pupil_diameter_left_mm", f64::from(g.pupil_diameter_mm[0].unwrap()), 0.5e-3);
        within("pupil_diameter_right_mm", f64::from(g.pupil_diameter_mm[1].unwrap()), 0.5e-3);
    }
}

/// Device minus host of the two trackers, s: one Neon before and after a 235 ms phone NTP step.
const OFFSETS: [f64; 2] = [-0.0727, -0.3503];
const HOST_0: f64 = 1_764_000_000.0;

/// 30 s of 200 Hz rows captured at host `HOST_0 + 1 + k * 5 ms` on a device `offset` ahead, arriving `delay(k)` later.
fn captured(offset: f64, delay: impl Fn(usize) -> f64) -> Vec<Enveloped<GazeRow>> {
    (0..6000)
        .map(|k| {
            let capture = HOST_0 + 1.0 + k as f64 * 0.005;
            Enveloped { seq: k as u64, wall_ts: capture + delay(k), row: crate::tests::gaze_row(capture + offset, 10.0, 20.0) }
        })
        .collect()
}

fn host_s(text: &str) -> Vec<f64> {
    records(text).iter().map(|r| r[column("host_s")].parse().unwrap()).collect()
}

/// Two trackers on clocks 277.6 ms apart, each with its own jittered arrival: `host_s` agrees within 1 ms per sample while `time_s` keeps the clocks' difference, and `host_s` follows the probe, not the arrival.
#[test]
fn gaze_csv_host_s_aligns_two_trackers() {
    let out = two_probed_trackers();
    let ((ha, ta, ga), (hb, tb, _)) = (&out[0], &out[1]);
    assert_eq!(ha.len(), 6000);
    for k in 0..ha.len() {
        assert!((ha[k] - hb[k]).abs() < 0.001, "row {k}: host_s {} vs {}", ha[k], hb[k]);
        assert!((ta[k] - tb[k] - 0.2776).abs() < 0.001, "row {k}: time_s {} vs {}", ta[k], tb[k]);
    }
    assert!(ha.iter().zip(ga).any(|(h, g)| (h - g.wall_ts).abs() > 0.01), "host_s is no arrival stamp");
}

/// One tracker's `host_s`, `time_s` and rows.
type Tracker = (Vec<f64>, Vec<f64>, Vec<Enveloped<GazeRow>>);

/// Per tracker of [`OFFSETS`] (each probed, own jittered arrival).
fn two_probed_trackers() -> Vec<Tracker> {
    let mut out = Vec::new();
    for (n, offset) in OFFSETS.into_iter().enumerate() {
        let probe: Vec<_> = (0..34).map(|k| crate::tests::probe_row(HOST_0 + f64::from(k), offset)).collect();
        let gazes = captured(offset, |k| 0.040 + 0.020 * ((k + n * 7777) as f64 * 12.9898).sin());
        let (text, clock) = rows_text(&gazes, &[], &probe, "P01");
        assert_eq!(clock, HostClock::TwoWayProbe);
        let times: Vec<f64> = records(&text).iter().map(|r| r[column("time_s")].parse().unwrap()).collect();
        out.push((host_s(&text), times, gazes));
    }
    out
}

/// `time_s` stays each tracker's own clock: same capture instants, `time_s_a - time_s_b` is the 277.6 ms between the clocks, so only `host_s` aligns them.
#[test]
fn gaze_csv_time_s_a_minus_time_s_b_is_the_clock_difference() {
    let out = two_probed_trackers();
    let (time_s_a, time_s_b) = (&out[0].1, &out[1].1);
    assert_eq!(time_s_a.len(), 6000);
    for (k, (a, b)) in time_s_a.iter().zip(time_s_b).enumerate() {
        assert!((a - b - (OFFSETS[0] - OFFSETS[1])).abs() < 1e-6, "row {k}: time_s {a} vs {b}");
    }
}

/// No probe, a constant 40 ms delivery delay: `host_s` is the capture instant plus that delay, the median arrival offset over a second either side.
#[test]
fn gaze_csv_host_s_falls_back_to_gaze_arrival() {
    let gazes = captured(OFFSETS[0], |_| 0.040);
    let gazes = &gazes[..1000];
    let (text, clock) = rows_text(gazes, &[], &[], "P01");
    assert_eq!(clock, HostClock::GazeArrival);
    for (k, (h, g)) in host_s(&text).into_iter().zip(gazes).enumerate() {
        let capture = HOST_0 + 1.0 + k as f64 * 0.005;
        assert!((h - (capture + 0.040)).abs() < 0.001, "row {k}: {h} vs capture {capture}");
        let mut near: Vec<f64> = gazes.iter().filter(|o| (o.wall_ts - g.wall_ts).abs() <= 1.0).map(|o| o.wall_ts - o.row.device_ts.secs()).collect();
        near.sort_by(f64::total_cmp);
        assert!((h - (g.row.device_ts.secs() + near[near.len() / 2])).abs() < 0.001, "row {k}");
    }
}

/// Each row's `host_s` cell: `None` when empty.
fn host_cells(text: &str) -> Vec<Option<f64>> {
    records(text).iter().map(|r| (!r[column("host_s")].is_empty()).then(|| r[column("host_s")].parse().unwrap())).collect()
}

/// Every non-empty cell within 1 ms of its row's true host capture instant and non-decreasing over the file.
fn assert_probe_placed(cells: &[Option<f64>], capture: impl Fn(usize) -> f64) {
    let mut last = f64::NEG_INFINITY;
    for (k, h) in cells.iter().enumerate() {
        let Some(h) = *h else { continue };
        assert!((h - capture(k)).abs() < 0.001, "row {k}: host_s {h} vs capture {}", capture(k));
        assert!(h >= last, "row {k}: host_s {h} steps back from {last}");
        last = h;
    }
}

/// A 235 ms probe step mid-recording: rows near it get an empty `host_s` (arrival would be late), every other row the probe's, so the device is `two_way_probe_partial`; every other column and the row count stay.
#[test]
fn gaze_csv_host_s_empty_near_a_probe_step() {
    let offset = |host: f64| if host < HOST_0 + 20.0 { OFFSETS[0] } else { OFFSETS[1] };
    let probe: Vec<_> = (0..34).map(|k| crate::tests::probe_row(HOST_0 + f64::from(k), offset(HOST_0 + f64::from(k)))).collect();
    let mut gazes = captured(0.0, |_| 0.040);
    for g in &mut gazes {
        g.row.device_ts = DeviceTime(g.row.device_ts.secs() + offset(g.row.device_ts.secs()));
    }
    let (text, clock) = rows_text(&gazes, &[], &probe, "P01");
    assert_eq!(clock, HostClock::TwoWayProbePartial);
    let cells = host_cells(&text);
    assert_eq!(cells.len(), 6000);
    let empty = cells.iter().filter(|c| c.is_none()).count();
    assert!(empty > 0 && empty < 6000, "{empty} empty");
    assert_probe_placed(&cells, |k| HOST_0 + 1.0 + k as f64 * 0.005);
    let (unstepped, _) = rows_text(&gazes, &[], &[], "P01");
    let other = |text: &str| records(text).into_iter().map(|mut r| { r.remove(column("host_s")); r }).collect::<Vec<_>>();
    assert_eq!(other(&text), other(&unstepped), "only host_s moves");
}

/// A long probe silence while gaze streams, offset drifting 4.5 ppm: 12 min drift (3.3 ms) passes the 3 ms step flag, so the gap's rows are empty (drift and step cannot be told apart there); rows outside the zone stay probe-placed.
#[test]
fn gaze_csv_host_s_empty_across_a_long_probe_gap() {
    let offset = |host: f64| OFFSETS[0] + 4.5e-6 * (host - HOST_0);
    let probe: Vec<_> = (0..30).chain(750..780).map(|k| crate::tests::probe_row(HOST_0 + f64::from(k), offset(HOST_0 + f64::from(k)))).collect();
    let capture = |k: usize| HOST_0 + k as f64 * 0.1;
    let gazes: Vec<Enveloped<GazeRow>> =
        (0..7800).map(|k| Enveloped { seq: k as u64, wall_ts: capture(k) + 0.040, row: crate::tests::gaze_row(capture(k) + offset(capture(k)), 10.0, 20.0) }).collect();
    let (text, clock) = rows_text(&gazes, &[], &probe, "P01");
    assert_eq!(clock, HostClock::TwoWayProbePartial);
    let cells = host_cells(&text);
    let series = crate::delivery::OffsetSeries::from_probe_rows(&probe, crate::delivery::PROBE_WINDOW_S).unwrap();
    let centre = |i: usize| (series.windows[i].host_s_start + series.windows[i].host_s_end) / 2.0;
    let k = (0..series.windows.len() - 1).find(|&k| (series.windows[k + 1].offset_s - series.windows[k].offset_s).abs() > 0.003).expect("gap read as step");
    for (i, g) in gazes.iter().enumerate() {
        if g.wall_ts > centre(k - 1) + 0.5 && g.wall_ts < centre(k + 2) - 0.5 {
            assert!(cells[i].is_none(), "row {i} in the gap: {:?}", cells[i]);
        } else if g.wall_ts < centre(k - 1) - 0.5 || g.wall_ts > centre(k + 2) + 0.5 {
            assert!(cells[i].is_some(), "row {i} outside the zone empty");
        }
    }
    assert!(cells.iter().filter(|c| c.is_some()).count() > 200);
    assert_probe_placed(&cells, capture);
}

/// A probe that stops 10 s into a 30 s recording, no step: rows past its last window keep the probe, offset held flat.
#[test]
fn gaze_csv_host_s_past_a_truncated_probe() {
    let probe: Vec<_> = (0..20).map(|k| crate::tests::probe_row(HOST_0 + f64::from(k), OFFSETS[0])).collect();
    let gazes = captured(OFFSETS[0], |_| 0.040);
    let (text, clock) = rows_text(&gazes, &[], &probe, "P01");
    assert_eq!(clock, HostClock::TwoWayProbe);
    let cells = host_cells(&text);
    assert!(cells.iter().all(Option::is_some));
    assert_probe_placed(&cells, |k| HOST_0 + 1.0 + k as f64 * 0.005);
}

/// 1 Hz probe, 10 s windows, a 50 ms step between windows 2 and 3: the zone is `[centre(1), centre(4))` read off the fitted windows. 0.1 s inside either edge: gaze arrival for `source_at` and a span bound, `host_s` empty; 0.1 s outside: the probe, `host_s` within 1 ms.
#[test]
fn probe_step_zone_edges_pin_where_the_probe_resumes() {
    use crate::wall_to_device::WallClockSource;
    let offset = |host: f64| if host < HOST_0 + 30.0 { OFFSETS[0] } else { OFFSETS[0] + 0.050 };
    let probe: Vec<_> = (0..60).map(|k| crate::tests::probe_row(HOST_0 + f64::from(k), offset(HOST_0 + f64::from(k)))).collect();
    let series = crate::delivery::OffsetSeries::from_probe_rows(&probe, crate::delivery::PROBE_WINDOW_S).unwrap();
    let w = &series.windows;
    let steps: Vec<usize> = (0..w.len() - 1).filter(|&k| (w[k + 1].offset_s - w[k].offset_s).abs() > 0.003).collect();
    assert_eq!(steps, [2], "one step, between windows 2 and 3");
    let centre = |i: usize| (w[i].host_s_start + w[i].host_s_end) / 2.0;
    let (lo, hi) = (centre(1), centre(4));
    let walls = [(lo - 0.1, false), (lo + 0.1, true), (hi - 0.1, true), (hi + 0.1, false)];
    // Each row arrives at its wall, captured 40 ms earlier.
    let gazes: Vec<Enveloped<GazeRow>> = walls
        .iter()
        .enumerate()
        .map(|(k, &(wall, _))| Enveloped { seq: k as u64, wall_ts: wall, row: crate::tests::gaze_row(wall - 0.040 + offset(wall - 0.040), 10.0, 20.0) })
        .collect();
    let clock = WallToDevice::new(&probe, &gazes);
    let (text, host) = rows_text(&gazes, &[], &probe, "P01");
    assert_eq!(host, HostClock::TwoWayProbePartial);
    let cells = host_cells(&text);
    for (k, &(wall, inside)) in walls.iter().enumerate() {
        let want = if inside { WallClockSource::GazeArrival } else { WallClockSource::TwoWayProbe };
        assert_eq!(clock.source_at(wall), want, "wall {:.1} s rel", wall - HOST_0);
        assert_eq!(clock.span(wall, wall).map(|s| s.2), Some(want), "span bound {:.1} s rel", wall - HOST_0);
        match cells[k] {
            None => assert!(inside, "row at {:.1} s rel empty", wall - HOST_0),
            Some(h) => assert!(!inside && (h - (wall - 0.040)).abs() < 0.001, "row at {:.1} s rel: host_s {h}", wall - HOST_0),
        }
    }
}

/// How `gaze.csv` of the recording's one device places `host_s`.
fn placement_of(dir: &std::path::Path) -> HostPlacement {
    let session = crate::recorded_session::RecordedSession::open(dir).unwrap();
    let d = &session.devices()[0];
    let clock = d.wall_to_device();
    let rows = SampleRows { gazes: d.gazes(), surfaces: d.surfaces(), journal: session.journal(), device_id: d.device_id(), participant: "P", clock: &clock };
    SampleCsv::write_rows(&mut Vec::new(), &rows, |_, _| {}).unwrap()
}

fn host_clock_of(dir: &std::path::Path) -> HostClock {
    placement_of(dir).clock
}

/// The exported `gaze.csv`'s records, header first.
fn exported_gaze(out: &std::path::Path) -> Vec<Vec<String>> {
    records(&std::fs::read_to_string(out.join(crate::export::device_export::SAMPLE_CSV_FILE)).unwrap())
}

const EMPTY_HOST_S: &str = "gaze.csv host_s is empty on";

/// A short recording wholly inside one step's zone (3 windows, step between the first two): every `host_s` empty, the device still `two_way_probe_partial` (its probe holds), the export says why; every other column as without the step.
#[test]
fn gaze_csv_host_s_empty_when_every_row_is_near_a_probe_step() {
    let dir = temp("all-near-step");
    let manifest = write_recording(&dir);
    let (_, _) = export_to(&dir, &manifest, &dir.join("plain"));
    let plain = exported_gaze(&dir.join("plain"));
    let mut probe = probe_json(980.0, 20, 0.5, 0.5);
    probe.extend(probe_json(990.0, 40, 0.5, 0.49));
    write_zst(&probe_path(&dir), &probe);
    let (written, _) = export_to(&dir, &manifest, &dir.join("out"));
    let stepped = exported_gaze(&dir.join("out"));
    assert_eq!(stepped.len(), 7, "header and six rows");
    let h = column("host_s");
    assert!(stepped[1..].iter().all(|r| r[h].is_empty()), "{stepped:?}");
    let other = |rows: &[Vec<String>]| rows.iter().map(|r| { let mut r = r.clone(); r.remove(h); r }).collect::<Vec<_>>();
    assert_eq!(other(&stepped), other(&plain));
    assert_eq!(host_clock_of(&dir), HostClock::TwoWayProbePartial);
    assert_eq!(written.warnings.iter().filter(|w| w.contains(EMPTY_HOST_S)).count(), 1, "{:?}", written.warnings);
    std::fs::remove_dir_all(dir).ok();
}

/// The long probe gap through the export: the rows inside it empty and the export says so.
#[test]
fn gaze_csv_host_s_empty_across_a_long_probe_gap_is_stated_in_export() {
    let dir = temp("long-gap");
    let manifest = write_recording(&dir);
    write_zst(&probe_path(&dir), &long_gap_probe());
    let (written, _) = export_to(&dir, &manifest, &dir.join("out"));
    assert!(exported_gaze(&dir.join("out"))[1..].iter().all(|r| r[column("host_s")].is_empty()));
    assert_eq!(host_clock_of(&dir), HostClock::TwoWayProbePartial);
    assert!(written.warnings.iter().any(|w| w.contains(EMPTY_HOST_S)), "{:?}", written.warnings);
    std::fs::remove_dir_all(dir).ok();
}

/// A clean probe ending about 21 s before the last gaze arrival: every `host_s` probe-placed (flat past the end), the export warns that the probe stops early.
#[test]
fn gaze_csv_host_s_past_a_truncated_probe_is_warned_in_export() {
    let dir = temp("short-probe-host-s");
    let manifest = write_recording(&dir);
    write_zst(&probe_path(&dir), &probe_json(900.0, 160, 0.5, 0.5));
    let (written, _) = export_to(&dir, &manifest, &dir.join("out"));
    assert_eq!(written.warnings.iter().filter(|w| w.contains(PROBE_STOPS)).count(), 1, "{:?}", written.warnings);
    assert!(!written.warnings.iter().any(|w| w.contains(EMPTY_HOST_S) || w.contains("could not be read") || is_starts_late(w)), "{:?}", written.warnings);
    assert_eq!(host_clock_of(&dir), HostClock::TwoWayProbe);
    let rows = exported_gaze(&dir.join("out"));
    let (h, t) = (column("host_s"), column("time_s"));
    for r in &rows[1..] {
        let (host, time): (f64, f64) = (r[h].parse().unwrap(), r[t].parse().unwrap());
        assert!((host - (time - 0.5)).abs() < 0.001, "{r:?}");
    }
    std::fs::remove_dir_all(dir).ok();
}

const PROBE_STOPS: &str = "before the gaze ends: gaze.csv host_s after it holds the last offset";

/// A probe file cut mid-write whose readable part still spans every gaze row: `host_s` probe-placed, the export warns of the unreadable file only.
#[test]
fn gaze_csv_host_s_past_a_truncated_probe_in_export() {
    let dir = temp("cut-probe-host-s");
    let manifest = write_recording(&dir);
    write_zst(&probe_path(&dir), &probe_json(999.0, 20_000, 0.0005, 0.5));
    let full = std::fs::read(probe_path(&dir)).unwrap();
    std::fs::write(probe_path(&dir), &full[..full.len() / 2]).unwrap();
    let (written, _) = export_to(&dir, &manifest, &dir.join("out"));
    assert!(written.warnings.iter().any(|w| w.contains("The clock probe file could not be read")), "{:?}", written.warnings);
    assert!(!written.warnings.iter().any(|w| w.contains(EMPTY_HOST_S) || w.contains(PROBE_STOPS)), "{:?}", written.warnings);
    assert_eq!(host_clock_of(&dir), HostClock::TwoWayProbe);
    let rows = exported_gaze(&dir.join("out"));
    let (h, t) = (column("host_s"), column("time_s"));
    for r in &rows[1..] {
        let (host, time): (f64, f64) = (r[h].parse().unwrap(), r[t].parse().unwrap());
        // Device clock = host + 0.5 s in the fixture.
        assert!((host - (time - 0.5)).abs() < 0.001, "{r:?}");
    }
    std::fs::remove_dir_all(dir).ok();
}

/// Probe windows 960 to 990 s and 1700 to 1720 s, offset drifting 4.5 ppm: 3.24 ms across a 720 s silence, over the 3 ms flag, every fixture row inside its zone.
fn long_gap_probe() -> Vec<serde_json::Value> {
    let drift = |t: f64| 0.5 + 4.5e-6 * (t - 960.0);
    let mut probe: Vec<serde_json::Value> = [960.0, 970.0, 980.0].iter().flat_map(|&t| probe_json(t, 20, 0.5, drift(t))).collect();
    probe.extend([1700.0, 1710.0].iter().flat_map(|&t| probe_json(t, 20, 0.5, drift(t))));
    probe
}

fn empty_cells(text: &str) -> usize {
    host_cells(text).iter().filter(|c| c.is_none()).count()
}

fn is_starts_late(w: &str) -> bool {
    w.contains("starts") && w.contains("after the gaze begins")
}

/// Every arm that writes no `host_s` is counted; only rows left empty beside a holding probe's step make the device partial.
#[test]
fn write_rows_counts_empty_host_s_cells() {
    let dir = temp("count-long-gap");
    let manifest = write_recording(&dir);
    write_zst(&probe_path(&dir), &long_gap_probe());
    export_to(&dir, &manifest, &dir.join("out"));
    let p = placement_of(&dir);
    let exported = exported_gaze(&dir.join("out"));
    assert_eq!((p.rows, p.empty_rows), (6, 6));
    assert_eq!(exported[1..].iter().filter(|r| r[column("host_s")].is_empty()).count(), 6);
    std::fs::remove_dir_all(dir).ok();

    let offset = |host: f64| if host < HOST_0 + 20.0 { OFFSETS[0] } else { OFFSETS[1] };
    let stepping: Vec<_> = (0..34).map(|k| crate::tests::probe_row(HOST_0 + f64::from(k), offset(HOST_0 + f64::from(k)))).collect();
    let mut gazes = captured(0.0, |_| 0.040);
    for g in &mut gazes {
        g.row.device_ts = DeviceTime(g.row.device_ts.secs() + offset(g.row.device_ts.secs()));
    }
    let (text, p, _) = rows_placed(&gazes, &stepping);
    assert_eq!(p.rows, 6000);
    assert_eq!(p.empty_rows, empty_cells(&text));
    assert!(p.empty_rows > 0 && p.empty_rows < 6000, "{p:?}");

    let clean: Vec<_> = (0..34).map(|k| crate::tests::probe_row(HOST_0 + f64::from(k), OFFSETS[0])).collect();
    let mut gazes = captured(OFFSETS[0], |_| 0.040);
    let (_, p, _) = rows_placed(&gazes, &clean);
    assert_eq!((p.rows, p.empty_rows, p.clock), (6000, 0, HostClock::TwoWayProbe));

    gazes[100].wall_ts = f64::NAN;
    let (text, p, warnings) = rows_placed(&gazes, &clean);
    assert_eq!((p.empty_rows, p.step_rows, p.clock), (1, 0, HostClock::TwoWayProbe));
    assert_eq!(empty_cells(&text), 1);
    assert!(!warnings.iter().any(|w| w.contains("steps by more than 3 ms") || w.contains(EMPTY_HOST_S)), "{warnings:?}");
}

/// A stepping probe and one row whose wall_ts no clock can place: the sentence counts every empty cell and names that row, with the step between windows 0 and 1 (the pair `source_at(NaN)` reads) or 1 and 2.
#[test]
fn stepping_warning_counts_unplaceable_rows_too() {
    for step_at in [10.0, 20.0] {
        let offset = |host: f64| if host < HOST_0 + step_at { OFFSETS[0] } else { OFFSETS[1] };
        let stepping: Vec<_> = (0..34).map(|k| crate::tests::probe_row(HOST_0 + f64::from(k), offset(HOST_0 + f64::from(k)))).collect();
        let mut gazes = captured(0.0, |_| 0.040);
        for g in &mut gazes {
            g.row.device_ts = DeviceTime(g.row.device_ts.secs() + offset(g.row.device_ts.secs()));
        }
        gazes[100].wall_ts = f64::NAN;
        let (text, p, warnings) = rows_placed(&gazes, &stepping);
        assert_eq!(p.clock, HostClock::TwoWayProbePartial, "step at {step_at} s: {p:?}");
        assert_eq!(p.empty_rows, empty_cells(&text), "step at {step_at} s");
        assert_eq!(p.empty_rows, p.step_rows + 1, "step at {step_at} s: the NaN row is unplaceable, never blanked");
        let w: Vec<&String> = warnings.iter().filter(|w| w.contains(EMPTY_HOST_S)).collect();
        assert_eq!(w.len(), 1, "step at {step_at} s: {warnings:?}");
        let n = p.empty_rows;
        assert!(w[0].contains(&format!("empty on {n} of 6000 rows")), "{}", w[0]);
        assert!(w[0].contains(&format!(" 1 of these {n} rows have no arrival time either clock can place.")), "{}", w[0]);
    }
}

/// 200 Hz rows across both zone edges, each edge inside a 0.1 s wall bucket: a row's `host_s` is empty exactly where its own wall goes to gaze arrival, never by its bucket's first row; filled cells within 1 ms of capture.
#[test]
fn host_s_emptiness_follows_source_at_row_by_row() {
    use crate::wall_to_device::WallClockSource;
    // Probe 50 ms off the whole second, so zone edges fall mid-bucket, not on a bucket boundary.
    let step = HOST_0 + 30.05;
    let offset = |host: f64| if host < step { OFFSETS[0] } else { OFFSETS[0] + 0.050 };
    let probe: Vec<_> = (0..60).map(|k| HOST_0 + f64::from(k) + 0.05).map(|h| crate::tests::probe_row(h, offset(h))).collect();
    let series = crate::delivery::OffsetSeries::from_probe_rows(&probe, crate::delivery::PROBE_WINDOW_S).unwrap();
    let w = &series.windows;
    let centre = |i: usize| (w[i].host_s_start + w[i].host_s_end) / 2.0;
    let (lo, hi) = (centre(1), centre(4));
    for edge in [lo, hi] {
        let f = (edge * 10.0).fract();
        assert!((0.2..0.8).contains(&f), "edge {:.3} s rel sits on a bucket boundary", edge - HOST_0);
    }
    let walls: Vec<f64> = (0..8000).map(|k| HOST_0 + 10.0 + f64::from(k) * 0.005).collect();
    // Each row arrives at its wall, captured 40 ms earlier.
    let gazes: Vec<Enveloped<GazeRow>> = walls
        .iter()
        .enumerate()
        .map(|(k, &wall)| Enveloped { seq: k as u64, wall_ts: wall, row: crate::tests::gaze_row(wall - 0.040 + offset(wall - 0.040), 10.0, 20.0) })
        .collect();
    let clock = WallToDevice::new(&probe, &gazes);
    let (text, host) = rows_text(&gazes, &[], &probe, "P01");
    assert_eq!(host, HostClock::TwoWayProbePartial);
    let cells = host_cells(&text);
    #[allow(clippy::cast_possible_truncation)]
    let bucket = |wall: f64| (wall * 10.0).floor() as i64;
    let arrival = |wall: f64| clock.source_at(wall) == WallClockSource::GazeArrival;
    let mut mixed = [false; 2];
    for (k, &wall) in walls.iter().enumerate() {
        match cells[k] {
            None => assert!(arrival(wall), "row at {:.4} s rel empty", wall - HOST_0),
            Some(h) => assert!(!arrival(wall) && (h - (wall - 0.040)).abs() < 0.001, "row at {:.4} s rel: host_s {h}", wall - HOST_0),
        }
        if k > 0 && bucket(walls[k - 1]) == bucket(wall) && arrival(walls[k - 1]) != arrival(wall) {
            for (e, edge) in [lo, hi].into_iter().enumerate() {
                mixed[e] |= (wall - edge).abs() < 0.1;
            }
        }
    }
    assert_eq!(mixed, [true, true], "a bucket holds rows of both decisions at each edge (lo {:.3}, hi {:.3} s rel)", lo - HOST_0, hi - HOST_0);
}

/// The long probe gap: the warning names the silence on the 10 s window grid and the rows a join drops, and calls no step.
#[test]
fn long_probe_gap_warning_names_silence_and_rows() {
    let dir = temp("long-gap-words");
    let manifest = write_recording(&dir);
    write_zst(&probe_path(&dir), &long_gap_probe());
    let (written, _) = export_to(&dir, &manifest, &dir.join("out"));
    let w: Vec<&String> = written.warnings.iter().filter(|w| w.contains(EMPTY_HOST_S)).collect();
    assert_eq!(w.len(), 1, "{:?}", written.warnings);
    let w = w[0];
    let g: f64 = w.split("silent for about ").nth(1).and_then(|s| s.split(" s").next()).and_then(|s| s.parse().ok()).unwrap_or_else(|| panic!("{w}"));
    assert!((g - 720.0).abs() <= 20.0, "{w}");
    assert!(w.contains("empty on 6 of 6 rows") && w.contains("drift and a step cannot be told apart"), "{w}");
    assert!(!w.contains("steps"), "{w}");
    std::fs::remove_dir_all(dir).ok();
}

/// A jump drift cannot make across its silence is a step, whatever the silence; a drift-fitting silence whose zone holds no gaze adds no sentence.
#[test]
fn probe_jump_beyond_drift_across_silence_is_called_a_step() {
    // 15 s silence, 4 ms (drift at 100 ppm: 1.5 ms); 40 s silence, 235 ms; a 10 ms step at the gaze plus a 380 s silence 3.5 ms past it, after the gaze.
    let mut short = probe_json(970.0, 20, 0.5, 0.5);
    short.extend(probe_json(995.0, 20, 0.5, 0.504));
    let mut long = probe_json(950.0, 20, 0.5, 0.5);
    long.extend(probe_json(999.5, 40, 0.5, 0.735));
    let mut far = probe_json(980.0, 20, 0.5, 0.5);
    far.extend(probe_json(990.0, 60, 0.5, 0.49));
    far.extend(probe_json(1400.0, 20, 0.5, 0.4935));
    for (name, probe) in [("short", short), ("long", long), ("far", far)] {
        let dir = temp(&format!("jump-{name}"));
        let manifest = write_recording(&dir);
        write_zst(&probe_path(&dir), &probe);
        let (written, _) = export_to(&dir, &manifest, &dir.join("out"));
        let w: Vec<&String> = written.warnings.iter().filter(|w| w.contains(EMPTY_HOST_S)).collect();
        assert_eq!(w.len(), 1, "{name}: {:?}", written.warnings);
        assert!(w[0].contains("steps by more than 3 ms"), "{name}: {}", w[0]);
        assert!(!w[0].contains("cannot be told apart") && !w[0].contains("silent for"), "{name}: {}", w[0]);
        std::fs::remove_dir_all(dir).ok();
    }
}

/// 40 min at 10 Hz: a 10 ms step at 300 s and a drift-fitting silence from 980 to 1700 s. One warning names both, and its row count is every empty cell.
#[test]
fn silence_and_step_both_named_with_rows() {
    let offset = |host: f64| OFFSETS[0] + 4.5e-6 * (host - HOST_0) + if host >= HOST_0 + 300.0 { 0.010 } else { 0.0 };
    let probe: Vec<_> = (0..980).chain(1700..2400).map(|k| crate::tests::probe_row(HOST_0 + f64::from(k), offset(HOST_0 + f64::from(k)))).collect();
    let capture = |k: usize| HOST_0 + k as f64 * 0.1;
    let gazes: Vec<Enveloped<GazeRow>> =
        (0..24_000).map(|k| Enveloped { seq: k as u64, wall_ts: capture(k) + 0.040, row: crate::tests::gaze_row(capture(k) + offset(capture(k)), 10.0, 20.0) }).collect();
    let jumps = WallToDevice::new(&probe, &gazes).probe_jumps();
    assert!(jumps.step && jumps.silence_s.is_some_and(|g| (g - 720.0).abs() <= 20.0), "{jumps:?}");
    let (text, p, warnings) = rows_placed(&gazes, &probe);
    assert_eq!(p.clock, HostClock::TwoWayProbePartial);
    assert_eq!(p.empty_rows, empty_cells(&text));
    let w: Vec<&String> = warnings.iter().filter(|w| w.contains(EMPTY_HOST_S)).collect();
    assert_eq!(w.len(), 1, "{warnings:?}");
    assert!(w[0].contains("steps by more than 3 ms") && w[0].contains("silent for about"), "{}", w[0]);
    assert!(w[0].contains(&format!("empty on {} of 24000 rows across both", p.empty_rows)), "{}", w[0]);
}

/// A probe starting 20 s after the first gaze arrival: one warning, `host_s` still probe-placed (first offset held).
#[test]
fn late_starting_probe_is_warned_in_export() {
    let dir = temp("late-probe");
    let manifest = write_recording(&dir);
    // First gaze arrival: device 999.99 less 0.425.
    write_zst(&probe_path(&dir), &probe_json(999.565 + 20.0, 20, 0.5, 0.5));
    let (written, _) = export_to(&dir, &manifest, &dir.join("out"));
    let late: Vec<&String> = written.warnings.iter().filter(|w| is_starts_late(w)).collect();
    assert_eq!(late.len(), 1, "{:?}", written.warnings);
    assert!(late[0].contains("starts 20 s after the gaze begins") && late[0].contains("holds the first offset, uncorrected for clock drift"), "{}", late[0]);
    assert!(!written.warnings.iter().any(|w| w.contains(PROBE_STOPS)), "{:?}", written.warnings);
    assert_eq!(host_clock_of(&dir), HostClock::TwoWayProbe);
    let rows = exported_gaze(&dir.join("out"));
    let (h, t) = (column("host_s"), column("time_s"));
    for r in &rows[1..] {
        let (host, time): (f64, f64) = (r[h].parse().unwrap(), r[t].parse().unwrap());
        assert!((host - (time - 0.5)).abs() < 0.001, "{r:?}");
    }
    std::fs::remove_dir_all(dir).ok();
}

/// A probe spanning every gaze arrival: no coverage warning at either end.
#[test]
fn covering_probe_has_no_coverage_warning() {
    let dir = temp("covering-probe");
    let manifest = write_recording(&dir);
    write_zst(&probe_path(&dir), &probe_json(990.0, 60, 0.5, 0.5));
    let (written, _) = export_to(&dir, &manifest, &dir.join("out"));
    assert!(!written.warnings.iter().any(|w| is_starts_late(w) || w.contains(PROBE_STOPS)), "{:?}", written.warnings);
    std::fs::remove_dir_all(dir).ok();
}
