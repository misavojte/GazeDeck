//! Microbenchmarks for the hot paths inside gazedeck-core.
//!
//! Run with: `cargo bench -p gazedeck-core`
//!
//! These exist so any latency claim about the gaze pipeline can be verified
//! with numbers instead of arguments.  Keep them lean — no I/O, no async,
//! no allocations beyond setup.

use criterion::{black_box, criterion_group, criterion_main, Criterion};
use gazedeck_core::camera::pixel::{RawPx, UndistortedPx};
use gazedeck_core::clock::DeviceTime;
use std::time::Duration;
use std::sync::atomic::AtomicI64;
use std::sync::Arc;

use nalgebra::{Matrix3, Vector3};
use gazedeck_core::projection::ProjectionStage;
use gazedeck_core::surface::{Surface, SurfaceMm, SurfaceSet};
use gazedeck_core::vision::{DetectionConfig, RegistrationSetup};
use gazedeck_core::camera::{CalibrationData, DistortionModel};
use gazedeck_core::device::{DeviceBlueprint, DeviceType, GazeSample};
use gazedeck_core::vision::SceneRegistration;
use gazedeck_core::camera::lens::undistort_point;

// -- helpers ----------------------------------------------------------------

fn blueprint() -> DeviceBlueprint {
    DeviceBlueprint {
        device_type: DeviceType::Neon,
        device_id_numeric: 1,
        device_id_hardware: "bench".into(),
        name: "bench".into(),
        label: "bench".into(),
        address: "0.0.0.0".into(),
        port: 0,
        calibration: CalibrationData::identity(),
        configured_gaze_hz: None,
        calibration_miss: None,
        camera_unit_id: None,
        attached_unit_id: None,
    }
}

fn video(ts: f64, surface: u8, tvec: Vector3<f64>) -> SceneRegistration {
    SceneRegistration {
        surface,
        device_id_numeric: 1,
        timestamp: DeviceTime(ts),
        rvec: Some(Vector3::new(0.0, 0.0, 0.0)),
        tvec: Some(tvec),
        distance_mm: tvec.z,
        width: 0,
        height: 0,
        detected_tags: Default::default(),
        source_seq: None,
        processing_duration_ms: None,
        // A pose the projection stage will actually accept. Left as `None`/0 this would
        // trip the residual and correspondence-count gates, and the bench
        // would time the rejection path instead of the projection it exists
        // to measure.
        reprojection_error_px: Some(0.3),
        pose_tag_count: 4,
        surface_overlay: None,
        timing: None,
        tracked: false,
        image_motion: None,
        forward_blurred: false,
    }
}

fn gaze(ts: f64, x: f64, y: f64) -> GazeSample {
    GazeSample {
        lens_refused: false,
        device_id_numeric: 1,
        timestamp: DeviceTime(ts),
        x,
        y,
        valid: None,
        source_seq: None,
        raw_x_norm: 0.0,
        raw_y_norm: 0.0,
        eye: gazedeck_core::device::EyeState::default(),
        host_ingress: None,
    }
}

/// Live-built stage (`for_live`, known extents) with one fresh pose per surface:
/// 0 far (gaze lands inside), 1 near (gaze misses). Both rank branches run.
fn warm_engine() -> ProjectionStage {
    let surfaces = SurfaceSet::new(vec![Surface::default(), Surface::default()]);
    let setup = RegistrationSetup { surfaces, detection: DetectionConfig::default() };
    let mut engine = ProjectionStage::for_live(&blueprint(), &setup, Arc::new(AtomicI64::new(0))).expect("valid calibration");
    engine.update_spatial_truth(&video(0.250, 0, Vector3::new(0.0, 0.0, 1000.0)));
    engine.update_spatial_truth(&video(0.250, 1, Vector3::new(200.0, 0.0, 600.0)));
    engine
}

// -- benches ----------------------------------------------------------------

fn bench_project_all(c: &mut Criterion) {
    let engine = warm_engine();
    let g = gaze(0.270, 0.01, 0.02);
    // A wrong setup would time a refusal or miss + miss, not the live path.
    assert_eq!(engine.surface_count(), 2);
    let all = engine.project_all(&g);
    let [s0, s1] = all.surfaces() else { panic!("two surfaces") };
    let (p0, p1) = (s0.as_ref().expect("surface 0 projects"), s1.as_ref().expect("surface 1 projects"));
    let extent = Surface::default().size();
    assert!(extent.contains(SurfaceMm::new(p0.x_mm, p0.y_mm)), "surface 0 must be inside");
    assert!(!extent.contains(SurfaceMm::new(p1.x_mm, p1.y_mm)), "surface 1 must miss");
    assert_eq!(all.chosen.as_ref().expect("a surface is chosen").surface, 0);
    c.bench_function("projection::project_all (warm, 2 known surfaces, inside + miss)", |b| {
        b.iter(|| {
            let r = engine.project_all(black_box(&g));
            black_box(r)
        });
    });
}

fn bench_undistort_zero(c: &mut Criterion) {
    let k = Matrix3::new(
        1000.0, 0.0,    640.0,
        0.0,    1000.0, 480.0,
        0.0,    0.0,    1.0,
    );
    let dist = vec![0.0_f64; 5];
    c.bench_function("undistort_point (Brown-Conrady, zero distortion)", |b| {
        b.iter(|| {
            let p = undistort_point(RawPx::from_f32(black_box(720.0_f32), black_box(540.0_f32)), &k,
                &dist,
                &DistortionModel::BrownConrady,
            );
            black_box(p)
        });
    });
}

fn bench_undistort_real(c: &mut Criterion) {
    // Realistic Pupil Neon-style coefficients (radial + tangential)
    let k = Matrix3::new(
        1000.0, 0.0,    640.0,
        0.0,    1000.0, 480.0,
        0.0,    0.0,    1.0,
    );
    let dist = vec![-0.21_f64, 0.07, -0.001, 0.002, -0.013];
    c.bench_function("undistort_point (Brown-Conrady, real coefs)", |b| {
        b.iter(|| {
            let p = undistort_point(RawPx::from_f32(black_box(720.0_f32), black_box(540.0_f32)), &k,
                &dist,
                &DistortionModel::BrownConrady,
            );
            black_box(p)
        });
    });
}

fn bench_undistort_kb(c: &mut Criterion) {
    let k = Matrix3::new(
        1000.0, 0.0,    640.0,
        0.0,    1000.0, 480.0,
        0.0,    0.0,    1.0,
    );
    let dist = vec![0.05_f64, 0.01, -0.002, 0.001];
    c.bench_function("undistort_point (Kannala-Brandt, real coefs)", |b| {
        b.iter(|| {
            let p = undistort_point(RawPx::from_f32(black_box(720.0_f32), black_box(540.0_f32)), &k,
                &dist,
                &DistortionModel::KannalaBrandt,
            );
            black_box(p)
        });
    });
}

use gazedeck_core::recording::GazeRow;
use gazedeck_core::vision::apriltag::Detector;
use serde::Serialize;
use std::io::Write;

/// ⚠ These feed a uniform grey frame, which contains no quad candidates —
/// the detector short-circuits before quad decode. They measure the *floor*,
/// not detection. Measured gap: 1.24 ms floor vs 4.53 ms for a rendered
/// 4-tag frame with sensor noise at 1600×1200. Do not quote these as
/// detection cost; `benches/detection.rs` is the authoritative measurement.
fn bench_apriltag_detect_1080p(c: &mut Criterion) {
    let mut worker = Detector::new(DetectionConfig::default());
    let gray_frame = vec![128u8; 1920 * 1080];
    c.bench_function("apriltag::detect_tags (1080p, NO TAGS = floor, nthreads=2)", |b| {
        b.iter(|| {
            let tags = worker.detect_tags(black_box(&gray_frame), 1920, 1080);
            black_box(tags)
        });
    });

    let config_4 = DetectionConfig { nthreads: 4, ..DetectionConfig::default() };
    let mut worker_4 = Detector::new(config_4);
    c.bench_function("apriltag::detect_tags (1080p, NO TAGS = floor, nthreads=4)", |b| {
        b.iter(|| {
            let tags = worker_4.detect_tags(black_box(&gray_frame), 1920, 1080);
            black_box(tags)
        });
    });
}


#[derive(Serialize)]
struct Envelope<'a, T: Serialize> {
    seq: u64,
    wall_ts: f64,
    #[serde(flatten)]
    row: &'a T,
}

fn sample_gaze_row() -> GazeRow {
    GazeRow {
        surface: None,
        surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(1724688000.123),
        x_px: 640.5,
        y_px: 480.2,
        valid: Some(true),
        source_seq: Some(100),
        raw_x_norm: 0.5,
        raw_y_norm: 0.5,
        eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: Some(DeviceTime(1724688000.100)),
        interpolated_to_device_ts: None,
        x_norm: Some(0.45),
        y_norm: Some(0.55),
        x_mm: Some(120.5),
        y_mm: Some(90.2),
        dropped_by_freshness: false, refusal: None,
        carried_deg: None,
        latency_ms: Some(12.4),
    }
}

fn bench_evidence_gaze_logging_1000_rows(c: &mut Criterion) {
    let row = sample_gaze_row();
    c.bench_function("evidence::gaze_logging_1000_rows", |b| {
        b.iter(|| {
            let sink = Vec::with_capacity(128 * 1024);
            let buf_writer = std::io::BufWriter::with_capacity(128 * 1024, sink);
            let mut encoder = zstd::stream::write::Encoder::new(buf_writer, 3).unwrap();
            for seq in 0..1000 {
                let env = Envelope { seq, wall_ts: 1724688000.123, row: &row };
                let line = serde_json::to_string(&env).unwrap();
                writeln!(encoder, "{line}").unwrap();
            }
            let _ = encoder.finish().unwrap();
        });
    });
}

fn bench_rtp_frame_buf_1000_packets(c: &mut Criterion) {
    let packet_data = vec![0xAAu8; 1400];
    c.bench_function("sensor_stream::rtp_frame_buf_1000_packets", |b| {
        b.iter(|| {
            let mut frame_buf = bytes::BytesMut::with_capacity(64 * 1024);
            for _ in 0..1000 {
                let len = packet_data.len();
                if frame_buf.capacity() < len {
                    frame_buf = bytes::BytesMut::with_capacity((64 * 1024).max(len));
                }
                frame_buf.clear();
                frame_buf.reserve(len);
                unsafe {
                    let dst = frame_buf.spare_capacity_mut();
                    std::ptr::copy_nonoverlapping(packet_data.as_ptr(), dst.as_mut_ptr().cast(), len);
                    frame_buf.set_len(len);
                }
                let _payload = frame_buf.split_to(len).freeze();
            }
        });
    });
}

use openh264::encoder::{Encoder, EncoderConfig};
use openh264::formats::YUVBuffer;

/// One frame of a textured, moving 1600×1200 scene: pseudo-random texture
/// under a drifting checkerboard, so every P-frame carries real residual and
/// motion: a *blank* keyframe decoded over and over measures entropy-decoding
/// nothing. This stream is pessimistic
/// instead: the texture is re-randomised per frame, so P-frames cost nearly
/// what keyframes do; real scene video, with temporal coherence, decodes
/// cheaper. Ratios between decoder builds hold either way.
fn textured_frame(i: usize, w: usize, h: usize) -> YUVBuffer {
    let mut y = vec![0u8; w * h];
    let mut s: u32 = 0x9E37_79B9 ^ i as u32;
    let shift = (i * 6) % 512;
    for r in 0..h {
        for c in 0..w {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            let checker = (((r + shift) / 64) + ((c + shift) / 64)).is_multiple_of(2);
            let base = if checker { 170u8 } else { 70u8 };
            y[r * w + c] = base.wrapping_add((s & 31) as u8);
        }
    }
    let mut buf = y;
    buf.extend(std::iter::repeat_n(128u8, w * h / 2));
    YUVBuffer::from_vec(buf, w, h)
}

/// Software H.264 decode, per frame, on a 60-frame textured 1600×1200 stream
/// at 8 Mbps (Neon scene-camera geometry; one keyframe then P-frames, as the
/// phone sends). The reported time is **per frame**: `iter_custom` decodes
/// the whole stream and divides, so keyframe and P-frame cost are averaged
/// in their natural 1:59 proportion.
///
/// Reference (Apple M5): ~6.5 ms with the crates.io crate, which
/// assembles no SIMD on aarch64; ~3.6 ms with upstream's NEON kernels
/// assembled — a patched build; VideoToolbox beats both.
fn bench_openh264_decode_textured_stream(c: &mut Criterion) {
    const W: usize = 1600;
    const H: usize = 1200;
    const FRAMES: usize = 60;
    let cfg = EncoderConfig::new().max_frame_rate(30.0).set_bitrate_bps(8_000_000);
    let mut encoder =
        Encoder::with_api_config(openh264::OpenH264API::from_source(), cfg).expect("encoder");
    let access_units: Vec<Vec<u8>> = (0..FRAMES)
        .map(|i| encoder.encode(&textured_frame(i, W, H)).expect("encode").to_vec())
        .collect();

    c.bench_function("openh264::decode (1600x1200 textured 8 Mbps stream, per frame)", |b| {
        b.iter_custom(|iters| {
            let mut total = Duration::ZERO;
            for _ in 0..iters {
                let mut decoder = openh264::decoder::Decoder::new().expect("decoder");
                let start = std::time::Instant::now();
                for au in &access_units {
                    let res = decoder.decode(black_box(au)).ok().flatten();
                    black_box(res.is_some());
                }
                total += start.elapsed();
            }
            total / FRAMES as u32
        });
    });
}




fn bench_frame_ws_encode_1080p(c: &mut Criterion) {
    let pixels = vec![128u8; 1920 * 1080];
    c.bench_function("frame_ws::encode (1080p allocation)", |b| {
        b.iter(|| {
            let mut buf = Vec::with_capacity(4 + pixels.len());
            buf.extend_from_slice(&(1920u16).to_le_bytes());
            buf.extend_from_slice(&(1080u16).to_le_bytes());
            buf.extend_from_slice(black_box(&pixels));
            let bytes = bytes::Bytes::from(buf);
            black_box(bytes)
        });
    });
}

fn bench_frame_ws_encode_zero_copy(c: &mut Criterion) {
    let mut buf = vec![0u8; 4 + 1920 * 1080];
    buf[0..2].copy_from_slice(&(1920u16).to_le_bytes());
    buf[2..4].copy_from_slice(&(1080u16).to_le_bytes());
    let bytes = bytes::Bytes::from(buf);

    c.bench_function("frame_ws::encode (zero copy refcount)", |b| {
        b.iter(|| {
            let clone = bytes.clone();
            black_box(clone)
        });
    });
}

use gazedeck_core::vision::pnp::solve_pnp_planar;


fn bench_solve_pnp_planar_16_points(c: &mut Criterion) {
    let k = Matrix3::new(
        1000.0, 0.0, 500.0,
        0.0, 1000.0, 500.0,
        0.0, 0.0, 1.0,
    );
    let obj: Vec<(f32, f32)> = vec![
        (0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0),
        (200.0, 0.0), (300.0, 0.0), (300.0, 100.0), (200.0, 100.0),
        (0.0, 200.0), (100.0, 200.0), (100.0, 300.0), (0.0, 300.0),
        (200.0, 200.0), (300.0, 200.0), (300.0, 300.0), (200.0, 300.0),
    ];
    let img: Vec<UndistortedPx> = obj
        .iter()
        .map(|&(x, y)| UndistortedPx::from_f32(500.0 + x * 0.8, 500.0 + y * 0.8))
        .collect();

    c.bench_function("pnp::solve_pnp_planar (16 points)", |b| {
        b.iter(|| {
            let res = solve_pnp_planar(black_box(&obj), black_box(&img), &k);
            black_box(res)
        });
    });
}

/// The same stream through the platform's per-access-unit decoder —
/// VideoToolbox on macOS, libavcodec on Windows/Linux when its libraries are
/// found (skips otherwise) — decode plus the pooled luma copy the live path
/// makes. Decoder creation (~120 ms for a VideoToolbox session, once per
/// connection) is outside the timed region, as it is outside any frame's
/// latency.
///
/// Reference (Apple M5, same run): VideoToolbox 1.20 ms per frame
/// against 1.75 ms for `bench_openh264_decode_textured_stream` — which does
/// not copy the luma, this one does. Per-frame medians from a per-call
/// harness: P 0.93 vs 1.89 ms, IDR 1.27 vs 4.04 ms on a quiet
/// host; P 1.14 vs 3.71 ms, IDR 1.55 vs 7.95 ms under CPU contention. Software decode moved 2× between those runs, hardware 1.2× —
/// compare within one run. Output bit-exact with openh264 on both platforms
/// (`devices::videotoolbox::tests`, `devices::libav::tests`).
fn bench_au_decoder_textured_stream(c: &mut Criterion) {
    use gazedeck_core::decode::{annex_b_nal_bodies, AuDecoder, AuOutcome, AU_DECODER_NAME};
    use gazedeck_core::decode::FramePool;

    const W: usize = 1600;
    const H: usize = 1200;
    const FRAMES: usize = 60;
    let cfg = EncoderConfig::new().max_frame_rate(30.0).set_bitrate_bps(8_000_000);
    let mut encoder =
        Encoder::with_api_config(openh264::OpenH264API::from_source(), cfg).expect("encoder");
    let access_units: Vec<Vec<u8>> = (0..FRAMES)
        .map(|i| encoder.encode(&textured_frame(i, W, H)).expect("encode").to_vec())
        .collect();
    let first = annex_b_nal_bodies(&access_units[0]);
    let sps = first.iter().find(|n| n[0] & 0x1F == 7).expect("SPS").to_vec();
    let pps = first.iter().find(|n| n[0] & 0x1F == 8).expect("PPS").to_vec();
    let pool = FramePool::new(4);
    match AuDecoder::new(&sps, &pps, pool.clone()) {
        Ok(d) => eprintln!("{AU_DECODER_NAME}: {}", d.describe()),
        Err(e) => {
            eprintln!("{AU_DECODER_NAME} bench skipped: {e}");
            return;
        }
    }

    c.bench_function(
        &format!("{AU_DECODER_NAME}::decode (1600x1200 textured 8 Mbps stream, per frame)"),
        |b| {
            b.iter_custom(|iters| {
                let mut total = Duration::ZERO;
                for _ in 0..iters {
                    let mut decoder = AuDecoder::new(&sps, &pps, pool.clone()).expect("decoder");
                    let start = std::time::Instant::now();
                    for au in &access_units {
                        for body in annex_b_nal_bodies(au) {
                            if matches!(body[0] & 0x1F, 1..=5) {
                                decoder.push_nal(body);
                            }
                        }
                        let out = decoder.decode_pending().expect("decode");
                        black_box(matches!(out, AuOutcome::Frame(..)));
                    }
                    total += start.elapsed();
                }
                total / FRAMES as u32
            });
        },
    );
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(3))
        .sample_size(30);
    targets =
        bench_project_all,
        bench_undistort_zero,
        bench_undistort_real,
        bench_undistort_kb,
        bench_apriltag_detect_1080p,
        bench_evidence_gaze_logging_1000_rows,
        bench_rtp_frame_buf_1000_packets,
        bench_openh264_decode_textured_stream,
        bench_au_decoder_textured_stream,
        bench_frame_ws_encode_1080p,
        bench_frame_ws_encode_zero_copy,
        bench_solve_pnp_planar_16_points,
}
criterion_main!(benches);







