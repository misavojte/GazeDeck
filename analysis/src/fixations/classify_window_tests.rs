//! `Validation n` takes gaze by `device_ts` inside the journal episode carried onto device time by the device's own `WallToDevice`; `Session` takes every row.

use super::*;
use crate::recorded_session::JournalRow;
use crate::tests::probe_row;
use crate::wall_to_device::WallClockSource;

const DELAY_S: f64 = 0.08;

/// 200 Hz gaze from device `from_ms` to `to_ms` (exclusive), on one surface; integer ms keep the stamps exact.
fn device(label: &str, id: u32, from_ms: u32, to_ms: u32) -> RecordedDevice {
    let gazes: Vec<GazeRow> =
        (from_ms..to_ms).step_by(5).map(|ms| f64::from(ms) / 1000.0).map(|t| gaze(t, 0, Some((100.0, 100.0)), t)).collect();
    RecordedDevice::synthetic(label, gazes, vec![pose(0.0, 0, 600.0)]).with_device_id(id)
}

/// Probe exchanges every 0.5 s over host 0..30 s reading `offset` (device minus host).
fn probe(offset: f64) -> Vec<gazedeck_core::recording_format::ClockProbeRow> {
    (0..60).map(|k| probe_row(f64::from(k) * 0.5, offset)).collect()
}

fn episode(id: &str, device_id: u32, start: f64, end: f64) -> Vec<JournalRow> {
    vec![
        JournalRow { seq: 0, wall_ts: start, row: JournalEvent::ValidationStart { episode_id: id.into(), device_id } },
        JournalRow { seq: 1, wall_ts: end, row: JournalEvent::ValidationComplete { episode_id: id.into() } },
    ]
}

fn result<'a>(c: &'a SessionFixations, device: &str, stimulus: &str) -> &'a StimulusResult {
    c.results().iter().find(|r| r.device == device && r.stimulus == stimulus).expect("result present")
}

/// Probe offset 0, gaze arriving 80 ms after capture, episode at wall 10.0 / 12.0: device 9.95 (arrives 10.03) out, 10.00 and 11.95 in, 12.00 out. Without the probe, gaze arrival places it 80 ms early and says so.
#[test]
fn validation_window_cut_on_device_time() {
    let with_probe = device("Neon", 0, 9000, 13000).with_gaze_wall(|d| d + DELAY_S).with_clock_probe(probe(0.0));
    let session = RecordedSession::synthetic(vec![with_probe], episode("ep", 0, 10.0, 12.0));
    let c = classify_session(&session, &OfflineFixationConfig::default());
    let v = result(&c, "Neon", "Validation 1");
    assert_eq!((v.device_start, v.device_end), (Some(10.0), Some(11.995)), "9.95 and 12.00 out, 10.00 and 11.95 in");
    assert_eq!(v.n_samples, 400);
    assert_eq!(v.window_clock, Some(WallClockSource::TwoWayProbe));

    let without = device("Neon", 0, 9000, 13000).with_gaze_wall(|d| d + DELAY_S);
    let session = RecordedSession::synthetic(vec![without], episode("ep", 0, 10.0, 12.0));
    let c = classify_session(&session, &OfflineFixationConfig::default());
    let v = result(&c, "Neon", "Validation 1");
    assert_eq!(v.window_clock, Some(WallClockSource::GazeArrival));
    assert_eq!((v.device_start, v.device_end), (Some(9.92), Some(11.915)), "arrival places the window 80 ms early");
}

/// The half-open wall bound used to drop the final row from `Session`.
#[test]
fn session_takes_every_gaze_row() {
    let d = device("Neon", 0, 1000, 1500).with_gaze_wall(|t| t + DELAY_S);
    assert_eq!(d.gazes().len(), 100);
    let session = RecordedSession::synthetic(vec![d], Vec::new());
    let c = classify_session(&session, &OfflineFixationConfig::default());
    assert_eq!(result(&c, "Neon", "Session").n_samples, 100);
}

#[test]
fn window_clock_states_the_clock() {
    let probed = device("Neon", 0, 9000, 13000).with_gaze_wall(|d| d + DELAY_S).with_clock_probe(probe(0.0));
    let bare = device("Neon", 0, 9000, 13000).with_gaze_wall(|d| d + DELAY_S);
    for (d, want) in [(probed, WallClockSource::TwoWayProbe), (bare, WallClockSource::GazeArrival)] {
        let session = RecordedSession::synthetic(vec![d], episode("ep", 0, 10.0, 12.0));
        let c = classify_session(&session, &OfflineFixationConfig::default());
        assert_eq!(result(&c, "Neon", "Validation 1").window_clock, Some(want));
        assert_eq!(result(&c, "Neon", "Session").window_clock, None, "Session is every row, no clock");
    }
}

/// A probe offset 0, B +0.5 s: each device's window sits on its own clock, the same wall stamps 0.5 s apart in device time.
#[test]
fn validation_window_uses_each_devices_clock() {
    let a = device("A", 0, 9000, 13000).with_gaze_wall(|d| d + DELAY_S).with_clock_probe(probe(0.0));
    let b = device("B", 1, 9000, 14000).with_gaze_wall(|d| d - 0.5 + DELAY_S).with_clock_probe(probe(0.5));
    let mut journal = episode("a", 0, 10.0, 12.0);
    journal.extend(episode("b", 1, 10.0, 12.0));
    let session = RecordedSession::synthetic(vec![a, b], journal);
    let c = classify_session(&session, &OfflineFixationConfig::default());
    let a = result(&c, "A", "Validation 1");
    assert_eq!((a.device_start, a.device_end), (Some(10.0), Some(11.995)), "A takes 10.00, not 12.00");
    let b = result(&c, "B", "Validation 1");
    assert_eq!((b.device_start, b.device_end), (Some(10.5), Some(12.495)), "B takes 10.50 and 12.45, not 10.45 or 12.50");
    for r in [a, b] {
        assert_eq!(r.window_clock, Some(WallClockSource::TwoWayProbe));
    }
}

/// Probe reading 250 ms behind the gaze stamp clock: under it gaze would arrive 170 ms before capture. Rejected: gaze arrival places the window.
#[test]
fn contradicting_probe_falls_back_to_gaze_arrival() {
    let d = device("Neon", 0, 9000, 13000).with_gaze_wall(|t| t + DELAY_S).with_clock_probe(probe(-0.25));
    assert!(d.wall_to_device().probe_contradicted());
    let session = RecordedSession::synthetic(vec![d], episode("ep", 0, 10.0, 12.0));
    let c = classify_session(&session, &OfflineFixationConfig::default());
    let v = result(&c, "Neon", "Validation 1");
    assert_eq!(v.window_clock, Some(WallClockSource::GazeArrival));
    assert_eq!((v.device_start, v.device_end), (Some(9.92), Some(11.915)), "arrival-based bounds");
}
