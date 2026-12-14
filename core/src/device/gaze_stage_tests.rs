use crate::clock::DeviceTime;
use super::*;
use crate::device::{GazeReceiver, PacketKind};
use crate::camera::DistortionModel;
use nalgebra::Matrix3;
use std::sync::Mutex;

/// Real barrel distortion, so undistortion is observable.
fn distorting_calibration() -> CalibrationData {
    CalibrationData {
        camera_matrix: Matrix3::new(800.0, 0.0, 800.0, 0.0, 800.0, 600.0, 0.0, 0.0, 1.0),
        distortion_coefficients: vec![-0.3, 0.1, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        distortion_model: DistortionModel::BrownConrady,
        scene_camera_width_px: 1600,
        scene_camera_height_px: 1200,
        rolling_shutter_readout_s: 0.0,
        source: crate::camera::CalibrationSource::SpecDefault,
    }
}

fn no_advice(_: GazeRefusal) -> Option<&'static str> {
    None
}

fn packet(device_ts: f64) -> TrackerPacket {
    TrackerPacket {
        kind: PacketKind::Gaze,
        media_id: 0,
        payload: bytes::Bytes::new(),
        device_ts: DeviceTime(device_ts),
        host_ingress: std::time::Instant::now(),
        sequence: 0,
        marker: false,
    }
}

fn collecting_log() -> (DeviceLogFn, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    let f: DeviceLogFn = Arc::new(move |_id, _level, msg: &str, _| {
        sink.lock().unwrap().push(msg.to_string());
    });
    (f, seen)
}

fn media(
    calib: CalibrationData,
    advice: fn(GazeRefusal) -> Option<&'static str>,
) -> (GazeStage, GazeReceiver, Arc<DeviceTelemetry>, Arc<Mutex<Vec<String>>>) {
    media_with_capacity(calib, advice, 8)
}

fn media_with_capacity(
    calib: CalibrationData,
    advice: fn(GazeRefusal) -> Option<&'static str>,
    capacity: usize,
) -> (GazeStage, GazeReceiver, Arc<DeviceTelemetry>, Arc<Mutex<Vec<String>>>) {
    let (tx, rx) = crate::device::gaze_queue_with_capacity(capacity);
    let telemetry = Arc::new(DeviceTelemetry::default());
    let (log, seen) = collecting_log();
    let t = GazeStage::new(7, calib, tx, telemetry.clone(), log, advice, None);
    (t, rx, telemetry, seen)
}

/// A full queue keeps the freshest samples by device time (arrival order is not device-time order, so they are pushed shuffled), counts each eviction into the footer, leaves `source_seq` gaps where the loss fell, and tells the operator once, not per sample at 200 Hz.
#[test]
fn overflow_keeps_the_freshest_by_device_time_counts_every_eviction_and_warns_once() {
    let (mut t, mut rx, telemetry, seen) =
        media_with_capacity(CalibrationData::identity(), no_advice, 4);
    let px = RawGaze::from_pixels(10.0, 20.0, true, 1600, 1200);
    // Shuffled arrival: 30, 10, 40, 20 fill the queue; then 50 (evicts 10), 5 (older than all: dropped itself), 25 (evicts 20).
    for ms in [30u32, 10, 40, 20, 50, 5, 25] {
        t.handle(&packet(100.0 + f64::from(ms) * 0.001), Ok(px));
    }

    let mut survivors = Vec::new();
    while let Some(g) = rx.try_recv() {
        survivors.push(g);
    }
    let mut ts: Vec<u32> =
        survivors.iter().map(|g| ((g.timestamp.0 - 100.0) * 1000.0).round() as u32).collect();
    ts.sort_unstable();
    assert_eq!(ts, [25, 30, 40, 50], "the four newest by device time survive");
    let mut seqs: Vec<u64> = survivors.iter().map(|g| g.source_seq.unwrap()).collect();
    seqs.sort_unstable();
    assert_eq!(seqs, [0, 2, 4, 6], "the gaps at 1, 3 and 5 mark where the loss fell");
    assert_eq!(telemetry.gaze_queue_drops(), 3, "every eviction is counted");
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        [GAZE_QUEUE_OVERFLOW_ADVICE],
        "the operator is told once"
    );
}

/// Undistortion belongs to the engine, not a driver: `project_gaze` applies `K⁻¹` to whatever arrives, so a distorted pixel silently becomes wrong surface mm.
#[test]
fn every_tracker_gets_undistortion_without_asking_for_it() {
    let (mut t, mut rx, _, _) = media(distorting_calibration(), no_advice);
    // Well off the principal point, where a k1 of -0.3 has visible effect.
    let raw = RawGaze::from_pixels(1300.0, 1000.0, true, 1600, 1200);
    t.handle(&packet(100.0), Ok(raw));

    let got = rx.try_recv().expect("a sample was emitted");
    assert!(
        (got.x - 1300.0).abs() > 1.0 && (got.y - 1000.0).abs() > 1.0,
        "emitted pixel must be undistorted, got ({}, {})",
        got.x,
        got.y
    );
}

/// The normalised pair is a fraction of the raw frame; the emitted pixel is undistorted. Normalising after undistortion would give a fraction of a coordinate the frame never contained.
#[test]
fn normalised_coordinates_come_from_the_raw_pixel() {
    let (mut t, mut rx, _, _) = media(distorting_calibration(), no_advice);
    t.handle(&packet(1.0), Ok(RawGaze::from_pixels(1300.0, 1000.0, true, 1600, 1200)));

    let got = rx.try_recv().expect("a sample was emitted");
    assert!((got.raw_x_norm - 1300.0 / 1600.0).abs() < 1e-12);
    assert!((got.raw_y_norm - 1000.0 / 1200.0).abs() < 1e-12);
    assert!((got.x - 1300.0).abs() > 1.0, "and the pixel really was undistorted");
}

/// A parser supplies pixels and `valid` only. Timestamp, ingress instant and sequence come from the engine, so the Q1 latency figure means the same on every tracker.
#[test]
fn timestamp_ingress_and_sequence_are_the_engines_not_the_parsers() {
    let (mut t, mut rx, _, _) = media(CalibrationData::identity(), no_advice);
    let p0 = packet(1234.5);
    let ingress = p0.host_ingress;
    t.handle(&p0, Ok(RawGaze::from_pixels(10.0, 20.0, true, 1600, 1200)));
    t.handle(&packet(1234.505), Ok(RawGaze::from_pixels(10.0, 20.0, true, 1600, 1200)));

    let first = rx.try_recv().expect("first sample");
    let second = rx.try_recv().expect("second sample");
    assert!((first.timestamp - DeviceTime(1234.5)).abs() < 1e-12);
    assert_eq!(first.host_ingress, Some(ingress));
    assert_eq!(first.source_seq, Some(0));
    assert_eq!(second.source_seq, Some(1), "sequence is engine-assigned and monotone");
    assert_eq!(first.device_id_numeric, 7);
}

/// A packet shed on a gaze-only stream is a host-side loss: a `source_seq` gap at the survivor, not a `device_ts` gap with contiguous numbers (the upstream signature).
#[test]
fn a_pump_shed_leaves_a_source_seq_gap_at_the_survivor() {
    let (mut t, mut rx, _, _) = media(CalibrationData::identity(), no_advice);
    let px = RawGaze::from_pixels(10.0, 20.0, true, 1600, 1200);
    t.handle(&packet(1.000), Ok(px));
    t.note_shed();
    t.handle(&packet(1.010), Ok(px));
    let seqs: Vec<u64> = std::iter::from_fn(|| rx.try_recv()).map(|g| g.source_seq.unwrap()).collect();
    assert_eq!(seqs, [0, 2], "the shed sample's number is skipped");
}

/// Refusals are counted by reason into the footer; the vendor remedy reaches the operator once per device (a process-global `Once` silenced the second tracker).
#[test]
fn advice_is_latched_per_device_and_refusals_are_all_counted() {
    fn advise(r: GazeRefusal) -> Option<&'static str> {
        match r {
            GazeRefusal::UnsupportedVariant => Some("update the app"),
            GazeRefusal::Unusable => None,
        }
    }
    let (mut t, _rx, telemetry, seen) = media(CalibrationData::identity(), advise);
    for _ in 0..3 {
        t.handle(&packet(1.0), Err(GazeRefusal::UnsupportedVariant));
    }
    t.handle(&packet(1.0), Err(GazeRefusal::Unusable));

    let (variant, unusable) = telemetry.gaze_refusals();
    assert_eq!((variant, unusable), (3, 1), "every refusal is counted");
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        ["update the app"],
        "the remedy is told once, and a reason with no remedy says nothing"
    );

    // A second device has its own latch.
    let (mut other, _rx2, _, seen2) = media(CalibrationData::identity(), advise);
    other.handle(&packet(1.0), Err(GazeRefusal::UnsupportedVariant));
    assert_eq!(seen2.lock().unwrap().len(), 1, "a second tracker is not silenced by the first");
}

/// Eyelid aperture is carried untouched: no undistortion, no gate, `valid` unmoved.
#[test]
fn eye_state_reaches_the_sample_unchanged() {
    let (mut t, mut rx, _, _) = media(distorting_calibration(), no_advice);
    let raw = RawGaze {
        eye: crate::device::EyeState { eyelid_aperture_mm: Some([0.25, 9.75]), ..Default::default() },
        ..RawGaze::from_pixels(1300.0, 1000.0, true, 1600, 1200)
    };
    t.handle(&packet(1.0), Ok(raw));
    let got = rx.try_recv().expect("a sample was emitted");
    assert_eq!(got.eye.eyelid_aperture_mm, Some([0.25, 9.75]));
    assert_eq!(got.valid, Some(true), "a nearly closed lid does not clear valid");

    t.handle(&packet(1.005), Ok(RawGaze::from_pixels(10.0, 20.0, true, 1600, 1200)));
    let got = rx.try_recv().expect("a sample was emitted");
    assert_eq!(got.eye.eyelid_aperture_mm, None);
}

/// Eye state is never a gate: two samples differing only in `eye` give the same `valid`, pixel, projection answers and `gazedeck-gaze/1` frame bytes (projected, refused for no anchor, `valid=false`).
#[test]
fn eye_state_never_changes_the_projection_or_the_wire_record() {
    use crate::device::{DeviceBlueprint, DeviceType, EyeState};
    use crate::projection::ProjectionStage;
    use crate::surface::{Surface, SurfaceSet};

    fn wire(g: &GazeSample, stage: &ProjectionStage, surfaces: &SurfaceSet) -> (crate::projection::GazeProjection, Vec<u8>) {
        let a = stage.project_all(g);
        let f = crate::live::frame(7, g, &a, surfaces, 0.0);
        let mut buf = bytes::BytesMut::new();
        f.header.write_le(&mut buf);
        for r in &f.records[..usize::from(f.surfaces)] {
            r.write_le(&mut buf);
        }
        (a, buf.to_vec())
    }

    let blueprint = DeviceBlueprint {
        device_type: DeviceType::Neon,
        device_id_numeric: 7,
        device_id_hardware: "test".into(),
        name: "test".into(),
        label: "test".into(),
        address: "0.0.0.0".into(),
        port: 0,
        calibration: CalibrationData::identity(),
        configured_gaze_hz: None,
        calibration_miss: None,
        camera_unit_id: None,
        attached_unit_id: None,
    };
    let surfaces = SurfaceSet::new(vec![Surface::default()]);
    let eye = EyeState { eyelid_aperture_mm: Some([0.25, 9.75]), pupil_diameter_mm: [Some(3.4), None] };
    let (mut t, mut rx, _, _) = media(CalibrationData::identity(), no_advice);
    for (anchored, valid) in [(false, true), (true, true), (true, false)] {
        let mut stage = ProjectionStage::new(&blueprint).expect("identity calibration");
        if anchored {
            stage.update_spatial_truth(&crate::vision::SceneRegistration {
                surface: 0,
                device_id_numeric: 7,
                timestamp: DeviceTime(1.0),
                rvec: Some(nalgebra::Vector3::new(0.0, 0.0, 0.0)),
                tvec: Some(nalgebra::Vector3::new(0.0, 0.0, 1000.0)),
                distance_mm: 1000.0,
                width: 0,
                height: 0,
                detected_tags: Default::default(),
                source_seq: None,
                processing_duration_ms: None,
                reprojection_error_px: Some(0.3),
                pose_tag_count: 4,
                surface_overlay: None,
                timing: None,
                tracked: false,
                image_motion: None,
                forward_blurred: false,
            });
        }
        let bare = RawGaze::from_pixels(0.01, 0.02, valid, 1600, 1200);
        t.handle(&packet(1.0), Ok(bare));
        let a = rx.try_recv().expect("a sample was emitted");
        t.handle(&packet(1.0), Ok(RawGaze { eye, ..bare }));
        let mut b = rx.try_recv().expect("a sample was emitted");
        assert_eq!(b.eye, eye, "the eye state reached the sample");
        assert_eq!(a.eye, EyeState::default());
        assert_eq!((a.x, a.y, a.valid, a.lens_refused), (b.x, b.y, b.valid, b.lens_refused));
        // The engine's counter differs by construction; align it so only `eye` differs.
        b.source_seq = a.source_seq;
        let (pa, wa) = wire(&a, &stage, &surfaces);
        let (pb, wb) = wire(&b, &stage, &surfaces);
        assert_eq!(format!("{:?}", pa.chosen), format!("{:?}", pb.chosen), "anchored {anchored}, valid {valid}");
        assert_eq!(format!("{:?}", pa.surfaces()), format!("{:?}", pb.surfaces()));
        assert_eq!(wa, wb, "the wire record must not depend on eye state");
        match (anchored, valid) {
            (true, true) => assert!(pa.chosen.is_ok(), "the anchored case projects"),
            (false, _) => assert_eq!(pa.chosen.as_ref().err(), Some(&crate::projection::Refusal::NoAnchor)),
            (true, false) => assert_eq!(pa.chosen.as_ref().err(), Some(&crate::projection::Refusal::Invalid)),
        }
    }
}

/// Where payload length is the variant, every packet's length is noted, refused ones included (17 B is a variant seen); elsewhere nothing is.
#[test]
fn payload_lengths_are_noted_only_where_the_length_is_the_variant() {
    let sized = |len: usize| TrackerPacket { payload: bytes::Bytes::from(vec![0u8; len]), ..packet(1.0) };
    let (t, _rx, telemetry, _) = media(CalibrationData::identity(), no_advice);
    let mut t = t.noting_payload_len(true, |_| None);
    let px = RawGaze::from_pixels(10.0, 20.0, true, 1600, 1200);
    t.handle(&sized(89), Ok(px));
    t.handle(&sized(17), Err(GazeRefusal::UnsupportedVariant));
    t.handle(&sized(89), Ok(px));
    assert_eq!(telemetry.gaze_payload_bytes(), [17, 89]);

    let (mut off, _rx2, quiet, _) = media(CalibrationData::identity(), no_advice);
    off.handle(&sized(212), Ok(px));
    assert!(quiet.gaze_payload_bytes().is_empty());
}

fn fake_payload_advice(len: usize) -> Option<&'static str> {
    (len < 65).then_some("no eye state")
}

/// Device-log lines as `(dev_id, level, message)`.
type Lines = Arc<Mutex<Vec<(u32, String, String)>>>;

fn leveled_log() -> (DeviceLogFn, Lines) {
    let seen: Lines = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    let f: DeviceLogFn = Arc::new(move |id, level: &str, msg: &str, _| {
        sink.lock().unwrap().push((id, level.to_string(), msg.to_string()));
    });
    (f, seen)
}

/// A stage noting payload lengths with [`fake_payload_advice`]; the receiver is returned so the queue stays open.
fn media_noting(dev_id: u32, telemetry: &Arc<DeviceTelemetry>, log: &DeviceLogFn) -> (GazeStage, GazeReceiver) {
    let (tx, rx) = crate::device::gaze_queue_with_capacity(64);
    let stage = GazeStage::new(dev_id, CalibrationData::identity(), tx, telemetry.clone(), log.clone(), no_advice, None)
        .noting_payload_len(true, fake_payload_advice);
    (stage, rx)
}

fn sized(len: usize) -> TrackerPacket {
    TrackerPacket { payload: bytes::Bytes::from(vec![0u8; len]), ..packet(1.0) }
}

fn advice_lines(seen: &Lines) -> Vec<(u32, String)> {
    seen.lock().unwrap().iter().filter(|(_, _, m)| m == "no eye state").map(|(id, l, _)| (*id, l.clone())).collect()
}

/// ERROR, so the GUI keeps the toast until dismissed; once per device; triggered by an accepted packet, never a refused one.
#[test]
fn payload_advice_is_told_once_per_device_and_only_for_accepted_packets() {
    let px = Ok(RawGaze::from_pixels(10.0, 20.0, true, 1600, 1200));

    let (log, seen) = leveled_log();
    let telemetry = Arc::new(DeviceTelemetry::default());
    let (mut t, _rx) = media_noting(7, &telemetry, &log);
    for len in [9, 9, 25, 65, 9] {
        t.handle(&sized(len), px);
    }
    assert_eq!(advice_lines(&seen), [(7, "ERROR".to_string())], "one line, at the level the GUI keeps");

    // Refused packets: their own remedy only (none from `no_advice`), never this advice.
    let (log, seen) = leveled_log();
    let (mut t, _rx) = media_noting(7, &Arc::new(DeviceTelemetry::default()), &log);
    t.handle(&sized(17), Err(GazeRefusal::UnsupportedVariant));
    t.handle(&sized(5), Err(GazeRefusal::Unusable));
    assert!(advice_lines(&seen).is_empty());

    // A refused NaN 9 B packet must not spend the check the next accepted 9 B one needs.
    let (log, seen) = leveled_log();
    let (mut t, _rx) = media_noting(7, &Arc::new(DeviceTelemetry::default()), &log);
    t.handle(&sized(9), Err(GazeRefusal::Unusable));
    t.handle(&sized(9), px);
    assert_eq!(advice_lines(&seen).len(), 1);

    // Two devices, one shared log: each told once.
    let (log, seen) = leveled_log();
    let (mut a, _ra) = media_noting(1, &Arc::new(DeviceTelemetry::default()), &log);
    let (mut b, _rb) = media_noting(2, &Arc::new(DeviceTelemetry::default()), &log);
    for _ in 0..2 {
        a.handle(&sized(9), px);
        b.handle(&sized(9), px);
    }
    assert_eq!(advice_lines(&seen), [(1, "ERROR".to_string()), (2, "ERROR".to_string())]);
}

/// Compute eye state switched off mid-stream: the first short packet is told, not only the stream's first.
#[test]
fn payload_advice_follows_a_length_change_mid_stream() {
    let px = Ok(RawGaze::from_pixels(10.0, 20.0, true, 1600, 1200));
    let (log, seen) = leveled_log();
    let (mut t, _rx) = media_noting(7, &Arc::new(DeviceTelemetry::default()), &log);
    t.handle(&sized(65), px);
    t.handle(&sized(65), px);
    assert!(advice_lines(&seen).is_empty());
    t.handle(&sized(9), px);
    assert_eq!(advice_lines(&seen), [(7, "ERROR".to_string())]);
}

/// A gaze reconnect builds a new stage; the device's latch survives it, so the sticky toast is not repeated.
#[test]
fn payload_advice_is_told_once_per_device_across_stream_attempts() {
    let px = Ok(RawGaze::from_pixels(10.0, 20.0, true, 1600, 1200));
    let (log, seen) = leveled_log();
    let telemetry = Arc::new(DeviceTelemetry::default());
    for _attempt in 0..2 {
        let (mut t, _rx) = media_noting(7, &telemetry, &log);
        t.handle(&sized(9), px);
        t.handle(&sized(9), px);
    }
    assert_eq!(advice_lines(&seen).len(), 1);
}

/// A recording start re-arms the device's advice: a dismissed toast comes back for the next participant on an unchanged 9 B stream; a reconnect alone does not, and a stream that left the advised length tells nothing stale.
#[test]
fn payload_advice_is_told_again_after_a_recording_starts() {
    let px = Ok(RawGaze::from_pixels(10.0, 20.0, true, 1600, 1200));
    let (log, seen) = leveled_log();
    let telemetry = Arc::new(DeviceTelemetry::default());
    let (mut t, _rx) = media_noting(7, &telemetry, &log);
    t.handle(&sized(9), px);
    t.handle(&sized(9), px);
    assert_eq!(advice_lines(&seen).len(), 1);
    telemetry.clear_gaze_payload_bytes();
    t.handle(&sized(9), px);
    t.handle(&sized(9), px);
    assert_eq!(advice_lines(&seen).len(), 2, "told again after the recording start, once");
    let (mut t, _rx) = media_noting(7, &telemetry, &log);
    t.handle(&sized(9), px);
    assert_eq!(advice_lines(&seen).len(), 2, "a reconnect without a recording start repeats nothing");

    let (log, seen) = leveled_log();
    let telemetry = Arc::new(DeviceTelemetry::default());
    let (mut t, _rx) = media_noting(7, &telemetry, &log);
    t.handle(&sized(9), px);
    assert_eq!(advice_lines(&seen).len(), 1);
    t.handle(&sized(65), px);
    assert_eq!(advice_lines(&seen).len(), 1);
    telemetry.clear_gaze_payload_bytes();
    t.handle(&sized(65), px);
    assert_eq!(advice_lines(&seen).len(), 1, "no stale advice once the length carries none");
}
