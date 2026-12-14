use super::*;

#[test]
fn gate_passes_everything_when_synced() {
    for t in 0..=31 {
        assert!(gate_allows(t, false), "type {t} must pass when synced");
    }
}

#[test]
fn gate_skips_only_predicted_slices_while_awaiting_idr() {
    for t in 1..=4 {
        assert!(!gate_allows(t, true), "slice type {t} must be withheld");
    }
    for t in [5u8, 6, 7, 8, 9] {
        assert!(gate_allows(t, true), "type {t} must pass while awaiting IDR");
    }
}

#[test]
fn annex_b_splitter_handles_both_start_code_lengths() {
    let s = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 9];
    let bodies = annex_b_nal_bodies(&s);
    assert_eq!(bodies, vec![&[0x67u8, 1, 2][..], &[0x68, 3], &[0x65, 9, 9]]);
}

/// End to end on the per-access-unit path, with the RTP marker closing every frame and with it never set (the timestamp-change rule must close frames): every picture published, ending on the per-access-unit decoder. Skips without one.
mod au_decoder {
    use crate::clock::DeviceTime;
    use std::sync::Arc;

    use openh264::encoder::{Encoder, EncoderConfig};
    use openh264::formats::YUVBuffer;
    use tokio::sync::{mpsc, watch};

    use crate::decode::SCENE_DECODER_OPENH264;
    use crate::telemetry::DeviceTelemetry;
    use crate::decode::stage::DecodeStage;
    use crate::decode::{annex_b_nal_bodies, AU_DECODER_NAME};
    use crate::decode::access_unit::AU_MARKERLESS_FRAMES;
    use crate::camera::CalibrationData;
    use crate::surface::Surface;

    fn flat_frame(i: usize, w: usize, h: usize) -> YUVBuffer {
        let mut y = vec![0u8; w * h];
        let shift = i * 4;
        for r in 0..h {
            for c in 0..w {
                let checker = (((r + shift) / 32) + ((c + shift) / 32)).is_multiple_of(2);
                y[r * w + c] = if checker { 180 } else { 60 };
            }
        }
        let mut buf = y;
        buf.extend(std::iter::repeat_n(128u8, w * h / 2));
        YUVBuffer::from_vec(buf, w, h)
    }

    fn run(mark_frames: bool) {
        const W: usize = 320;
        const H: usize = 240;
        let cfg = EncoderConfig::new().max_frame_rate(30.0).set_bitrate_bps(2_000_000);
        let mut encoder =
            Encoder::with_api_config(openh264::OpenH264API::from_source(), cfg).expect("encoder");
        let aus: Vec<Vec<u8>> =
            (0..20).map(|i| encoder.encode(&flat_frame(i, W, H)).expect("encode").to_vec()).collect();
        let pictures = aus
            .iter()
            .filter(|au| annex_b_nal_bodies(au).iter().any(|n| matches!(n[0] & 0x1F, 1..=5)))
            .count();

        let (video_tx, _video_rx) = mpsc::channel(64);
        let (raw_tx, _raw_rx) = mpsc::channel(4096);
        let (preview_tx, _preview_rx) = watch::channel(None);
        let telemetry = Arc::new(DeviceTelemetry::default());
        let log: crate::logging::DeviceLogFn = Arc::new(|_, _, _, _| {});
        let mut pipeline = DecodeStage::new(
            1,
            &CalibrationData::identity(),
            crate::vision::RegistrationSetup { surfaces: Surface::default().into(), detection: crate::vision::DetectionConfig::default() },
            video_tx,
            raw_tx,
            preview_tx,
            log,
            telemetry.clone(),
        )
        .expect("pipeline");

        for (i, au) in aus.iter().enumerate() {
            let bodies = annex_b_nal_bodies(au);
            let ts = 1_700_000_000.0 + i as f64 / 30.0;
            for (k, body) in bodies.iter().enumerate() {
                let last = k + 1 == bodies.len();
                pipeline.feed(body, DeviceTime(ts), true, mark_frames && last, std::time::Instant::now());
            }
        }
        if telemetry.scene_decoder().0 != Some(AU_DECODER_NAME) {
            eprintln!("skipping: no per-access-unit decoder on this host");
            return;
        }
        let expected = if mark_frames { pictures } else { pictures - 1 };
        assert_eq!(pipeline.frames_published() as usize, expected);
        assert_eq!(telemetry.scene_decoder(), (Some(AU_DECODER_NAME), 0));
        assert!(telemetry.scene_decoder_detail().is_some_and(|d| !d.is_empty()));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn marker_closes_every_frame() {
        run(true);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn timestamp_change_closes_frames_when_the_marker_is_lost() {
        run(false);
    }

    /// A markerless sender makes every frame a frame interval late, so after `AU_MARKERLESS_FRAMES` late closes the pipeline retires the per-access-unit decoder; frames after the verdict wait for an IDR never sent, so exactly that many publish.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_markerless_stream_retires_the_au_decoder_for_the_activation() {
        const W: usize = 320;
        const H: usize = 240;
        let cfg = EncoderConfig::new().max_frame_rate(30.0).set_bitrate_bps(2_000_000);
        let mut encoder =
            Encoder::with_api_config(openh264::OpenH264API::from_source(), cfg).expect("encoder");
        let aus: Vec<Vec<u8>> =
            (0..45).map(|i| encoder.encode(&flat_frame(i, W, H)).expect("encode").to_vec()).collect();

        let (video_tx, _video_rx) = mpsc::channel(64);
        let (raw_tx, _raw_rx) = mpsc::channel(4096);
        let (preview_tx, _preview_rx) = watch::channel(None);
        let telemetry = Arc::new(DeviceTelemetry::default());
        let log: crate::logging::DeviceLogFn = Arc::new(|_, _, _, _| {});
        let mut pipeline = DecodeStage::new(
            1,
            &CalibrationData::identity(),
            crate::vision::RegistrationSetup { surfaces: Surface::default().into(), detection: crate::vision::DetectionConfig::default() },
            video_tx,
            raw_tx,
            preview_tx,
            log,
            telemetry.clone(),
        )
        .expect("pipeline");
        for (i, au) in aus.iter().enumerate() {
            let ts = 1_700_000_000.0 + i as f64 / 30.0;
            for body in annex_b_nal_bodies(au) {
                pipeline.feed(body, DeviceTime(ts), true, false, std::time::Instant::now());
            }
        }
        let verdict = telemetry.scene_decoder();
        if verdict == (Some(SCENE_DECODER_OPENH264), 0) {
            eprintln!("skipping: no per-access-unit decoder on this host");
            return;
        }
        assert_eq!(verdict, (Some(SCENE_DECODER_OPENH264), 1));
        assert!(telemetry.scene_au_decoder_disabled(), "verdict must outlive the connection");
        assert_eq!(telemetry.scene_au_closes(), (0, AU_MARKERLESS_FRAMES));
        assert_eq!(pipeline.frames_published(), AU_MARKERLESS_FRAMES);
    }
}

/// Every splice reaches `video_index.gap_before`, every dropped NAL is counted (5.2).
mod raw_fanout {
    use crate::clock::DeviceTime;
    use std::sync::{Arc, Mutex};

    use tokio::sync::{mpsc, watch};

    use crate::camera::CalibrationData;
    use crate::decode::stage::{DecodeStage, RAW_NAL_OVERFLOW_ADVICE};
    use crate::decode::RawNal;
    use crate::telemetry::DeviceTelemetry;
    use crate::surface::Surface;

    /// A single-NAL RTP payload (SEI) with `decode_frames` off reaches only the raw fan-out.
    const SEI: [u8; 4] = [0x06, 0x05, 0x01, 0x80];

    type Seen = Arc<Mutex<Vec<String>>>;

    fn stage(raw_capacity: usize) -> (DecodeStage, mpsc::Receiver<RawNal>, Arc<DeviceTelemetry>, Seen) {
        let (video_tx, _video_rx) = mpsc::channel(4);
        let (raw_tx, raw_rx) = mpsc::channel(raw_capacity);
        let (preview_tx, _preview_rx) = watch::channel(None);
        let telemetry = Arc::new(DeviceTelemetry::default());
        let seen: Seen = Arc::default();
        let sink = seen.clone();
        let log: crate::logging::DeviceLogFn =
            Arc::new(move |_, _, msg: &str, _| sink.lock().unwrap().push(msg.to_string()));
        let stage = DecodeStage::new(
            1,
            &CalibrationData::identity(),
            crate::vision::RegistrationSetup { surfaces: Surface::default().into(), detection: crate::vision::DetectionConfig::default() },
            video_tx,
            raw_tx,
            preview_tx,
            log,
            telemetry.clone(),
        )
        .expect("pipeline");
        (stage, raw_rx, telemetry, seen)
    }

    fn feed(stage: &mut DecodeStage, ts: f64) {
        stage.feed(&SEI, DeviceTime(ts), false, true, std::time::Instant::now());
    }

    fn gap_flags(rx: &mut mpsc::Receiver<RawNal>) -> Vec<bool> {
        std::iter::from_fn(|| rx.try_recv().ok()).map(|n| n.gap_before).collect()
    }

    /// A full channel drops the newest NAL, counts each drop, tells the operator once, and flags the first NAL that fits again.
    #[tokio::test]
    async fn a_full_raw_channel_counts_each_drop_warns_once_and_flags_the_survivor() {
        let (mut stage, mut rx, telemetry, seen) = stage(2);
        for i in 0..5 {
            feed(&mut stage, 1.0 + f64::from(i));
        }
        assert_eq!(telemetry.raw_nal_drops(), 3, "every refused NAL is counted");
        assert_eq!(gap_flags(&mut rx), [true, false], "a new stage opens with a splice");
        feed(&mut stage, 9.0);
        feed(&mut stage, 10.0);
        assert_eq!(gap_flags(&mut rx), [true, false], "the survivor carries the splice, once");
        assert_eq!(seen.lock().unwrap().as_slice(), [RAW_NAL_OVERFLOW_ADVICE], "the operator is told once");
    }

    /// Network loss, a pump shed and a reassembler reset each reach the stage as a discontinuity and splice the recording: the next recorded NAL says so.
    #[tokio::test]
    async fn a_discontinuity_flags_the_next_recorded_nal() {
        let (mut stage, mut rx, telemetry, seen) = stage(64);
        feed(&mut stage, 1.0);
        stage.note_discontinuity();
        feed(&mut stage, 2.0);
        feed(&mut stage, 3.0);
        assert_eq!(gap_flags(&mut rx), [true, true, false], "a new stage opens with a splice");
        assert_eq!(telemetry.raw_nal_drops(), 0, "a splice upstream is not a dropped NAL");
        assert!(seen.lock().unwrap().is_empty());
    }

    /// A stage is built per connection attempt, so its first NAL (SDP parameter set if any, else first timed NAL) is where a reconnect resumes.
    #[tokio::test]
    async fn a_new_stage_flags_its_first_recorded_nal() {
        let (mut primed, mut rx, _, _) = stage(64);
        primed.prime_with_sprop("Z0IAHpWoLQSZ");
        feed(&mut primed, 1.0);
        let nals: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert_eq!(nals.iter().map(|n| (n.unix_ts.is_none(), n.gap_before)).collect::<Vec<_>>(), [(true, true), (false, false)]);

        let (mut bare, mut rx, _, _) = stage(64);
        feed(&mut bare, 1.0);
        feed(&mut bare, 2.0);
        assert_eq!(gap_flags(&mut rx), [true, false], "no parameter set: the first timed NAL carries it");
    }
}
