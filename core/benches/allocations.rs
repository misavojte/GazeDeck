//! Allocation profile of the per-packet hot paths.
//!
//! Run with: `cargo bench -p gazedeck-core --bench allocations`
//!
//! # Why counting, not timing
//!
//! "This path does not allocate" is a *counting* claim, and counting is
//! deterministic where timing is not. A criterion run on these paths
//! measures tens of nanoseconds against scheduler noise and tells you
//! almost nothing; `allocs/op` tells you exactly whether the allocation is
//! still there. Timing lives in `hotpath.rs` — this file answers a
//! different question.
//!
//! # What it exercises
//!
//! The **real** public code paths, not copies of them: every scenario here
//! calls the shipping API, so it cannot drift from the code it reports on.
//!
//! # Reading the output
//!
//! `allocs/op` is the number that matters. Steady-state hot-path work
//! should read 0. A non-zero figure on a path documented as
//! allocation-free is a regression, and `bytes/op` says how big.
//!
//! Note this binary installs its own counting allocator, so the numbers are
//! `System`, not the `mimalloc` the desktop app runs. Counts are identical;
//! only the cost per allocation differs.

use std::alloc::{GlobalAlloc, Layout, System};
use gazedeck_core::camera::pixel::RawPx;
use gazedeck_core::clock::DeviceTime;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

// ── Counting allocator ───────────────────────────────────────────────────────

static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
/// Gates counting so setup and warm-up don't pollute the measurement.
static COUNTING: AtomicBool = AtomicBool::new(false);

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            ALLOCS.fetch_add(1, Ordering::Relaxed);
            BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        }
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // A grow is an allocation for our purposes — it is the thing a
        // reused buffer is supposed to stop happening.
        if COUNTING.load(Ordering::Relaxed) {
            ALLOCS.fetch_add(1, Ordering::Relaxed);
            BYTES.fetch_add(new_size.saturating_sub(layout.size()), Ordering::Relaxed);
        }
        System.realloc(ptr, layout, new_size)
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

// ── Harness ──────────────────────────────────────────────────────────────────

/// Run `op` `warmup` times untracked (so one-off buffer growth is charged to
/// setup, exactly as it is in a running session), then `iters` times with
/// counting on. Reports allocations, bytes and wall time per operation.
fn measure<F: FnMut()>(name: &str, warmup: usize, iters: usize, mut op: F) {
    for _ in 0..warmup {
        op();
    }

    ALLOCS.store(0, Ordering::Relaxed);
    BYTES.store(0, Ordering::Relaxed);
    COUNTING.store(true, Ordering::Relaxed);
    let start = Instant::now();
    for _ in 0..iters {
        op();
    }
    let elapsed = start.elapsed();
    COUNTING.store(false, Ordering::Relaxed);

    let allocs = ALLOCS.load(Ordering::Relaxed) as f64 / iters as f64;
    let bytes = BYTES.load(Ordering::Relaxed) as f64 / iters as f64;
    let ns = elapsed.as_nanos() as f64 / iters as f64;

    // Four decimals: a rare rollover (one per few hundred ops) is a real
    // and different result from true zero, and two decimals hid it.
    println!("{name:<48} {allocs:>9.4} {bytes:>11.1} {ns:>11.0}");
}

fn header(section: &str) {
    println!("\n{section}");
    println!(
        "{:<48} {:>9} {:>11} {:>11}",
        "scenario", "allocs/op", "bytes/op", "ns/op"
    );
    println!("{}", "-".repeat(82));
}

// ── Scenarios ────────────────────────────────────────────────────────────────

use gazedeck_core::rtsp::h264::H264Reassembler;

/// One 1600×1200 slice as the Neon actually sends it: an FU-A run of
/// MTU-sized fragments.
fn bench_h264_fua_frame() {
    const FRAGMENTS: usize = 30;
    const PAYLOAD: usize = 1400;

    let mut start = vec![0x7C, 0x85];
    start.extend(std::iter::repeat_n(0xAAu8, PAYLOAD));
    let mut middle = vec![0x7C, 0x05];
    middle.extend(std::iter::repeat_n(0xAAu8, PAYLOAD));
    let mut end = vec![0x7C, 0x45];
    end.extend(std::iter::repeat_n(0xAAu8, PAYLOAD));

    let mut r = H264Reassembler::new();
    let mut out = Vec::with_capacity(8);

    measure("h264::reassemble FU-A slice (30 frags, 42 KB)", 64, 2_000, || {
        out.clear();
        r.feed(&start, &mut out);
        for _ in 0..FRAGMENTS - 2 {
            r.feed(&middle, &mut out);
        }
        r.feed(&end, &mut out);
        assert_eq!(out.len(), 1);
    });
}

/// Mid-fragment packets complete nothing — the most common single event in
/// the video path. Measured inside a realistic frame cycle (the NAL is
/// completed every 30 fragments) rather than in isolation: an unterminated
/// FU-A run grows the chunk without bound, which is a property of malformed
/// input, not of the steady state this number is meant to describe.
fn bench_h264_mid_fragment() {
    let mut start = vec![0x7C, 0x85];
    start.extend(std::iter::repeat_n(0xAAu8, 1400));
    let mut middle = vec![0x7C, 0x05];
    middle.extend(std::iter::repeat_n(0xAAu8, 1400));
    let mut end = vec![0x7C, 0x45];
    end.extend(std::iter::repeat_n(0xAAu8, 1400));

    let mut r = H264Reassembler::new();
    let mut out = Vec::with_capacity(8);
    let mut n: usize = 0;

    measure("h264::reassemble mid-FU-A fragment", 256, 20_000, || {
        match n % 30 {
            0 => {
                out.clear();
                r.feed(&start, &mut out);
            }
            29 => r.feed(&end, &mut out),
            _ => r.feed(&middle, &mut out),
        }
        n += 1;
    });
}

fn bench_h264_single_nal() {
    let mut nal = vec![0x65];
    nal.extend(std::iter::repeat_n(0xAAu8, 900));

    let mut r = H264Reassembler::new();
    let mut out = Vec::with_capacity(8);

    measure("h264::reassemble single NAL (900 B)", 64, 20_000, || {
        out.clear();
        r.feed(&nal, &mut out);
    });
}

use nalgebra::Vector3;
use gazedeck_core::projection::ProjectionStage;
use gazedeck_core::camera::CalibrationData;
use gazedeck_core::device::{DeviceBlueprint, DeviceType, GazeSample};
use gazedeck_core::vision::SceneRegistration;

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

/// The 200 Hz projection itself. Documented as stack-only — this is the
/// assertion of that.
fn bench_project_all() {
    let mut engine = ProjectionStage::new(&blueprint()).expect("calibration");
    // The pose must pass the acceptance policy or this benchmarks the
    // *refusal* branch — an early return that would read as a spectacular
    // improvement in projection cost. `pose_tag_count` and a residual inside
    // `MAX_REPROJ_ERROR_PX` are both load-bearing here, and the assert below
    // is what stops a future gate change from quietly hollowing this out.
    let update = engine.update_spatial_truth(&SceneRegistration {
        surface: 0,
        device_id_numeric: 1,
        timestamp: DeviceTime(0.250),
        rvec: Some(Vector3::new(0.0, 0.0, 0.0)),
        tvec: Some(Vector3::new(0.0, 0.0, 1000.0)),
        distance_mm: 1000.0,
        width: 1600,
        height: 1200,
        detected_tags: Default::default(),
        pose_tag_count: 4,
        source_seq: None,
        processing_duration_ms: None,
        reprojection_error_px: Some(0.3),
        surface_overlay: None,
        timing: None,
        tracked: false,
        image_motion: None,
        forward_blurred: false,
    });
    assert!(
        matches!(update, gazedeck_core::projection::PoseUpdate::Accepted),
        "the anchor must be accepted, or this measures the refusal path: {update:?}"
    );
    let g = GazeSample {
        lens_refused: false,
        device_id_numeric: 1,
        timestamp: DeviceTime(0.260),
        x: 800.0,
        y: 600.0,
        valid: Some(true),
        source_seq: Some(1),
        raw_x_norm: 0.5,
        raw_y_norm: 0.5,
        eye: gazedeck_core::device::EyeState::default(),
        host_ingress: None,
    };

    measure("projection::project_all (warm pose)", 256, 200_000, || {
        let _ = std::hint::black_box(engine.project_all(std::hint::black_box(&g)));
    });
}

use gazedeck_core::camera::lens::undistort_point;

fn bench_undistort() {
    let k = nalgebra::Matrix3::new(892.17, 0.0, 829.79, 0.0, 892.17, 606.99, 0.0, 0.0, 1.0);
    // Real Neon scene-camera coefficients: eight, k4 the largest.
    let d = [-0.129, 0.108, 0.0003, -0.0002, -0.019, 0.184, 0.020, -0.041];
    let model = gazedeck_core::camera::DistortionModel::BrownConrady;

    measure("lens::brown_conrady (8 coeff, corner)", 256, 200_000, || {
        std::hint::black_box(undistort_point(RawPx::from_f32(std::hint::black_box(1500.0), std::hint::black_box(1100.0)), &k,
            &d,
            &model,
        ));
    });
}

// ── Vision stage (the 37 ms/frame path) ──────────────────────────────────────
//
// ⚠ Caveat that applies to this whole section: libapriltag and openh264
// allocate through C `malloc`, which does not route through Rust's
// `GlobalAlloc`. A 0 here means "no Rust-side allocation", not "no
// allocation". Sizing the C side needs a heap profiler (valgrind/heaptrack),
// not this harness.

use gazedeck_core::vision::DetectionConfig;
use gazedeck_core::vision::apriltag::Detector;
use gazedeck_core::vision::RegistrationStage;

/// ⚠ A uniform frame contains no quad candidates, so this measures the
/// detector's *floor* — thresholding and segmentation over an image with
/// nothing in it — not the cost of a frame with tags. The gap between this and
/// a real frame with real markers is entirely quad decode, which a blank frame
/// skips. Do not quote this as detection cost.
fn bench_apriltag_detect() {
    let mut worker = Detector::new(DetectionConfig::default());
    let gray = vec![128u8; 1600 * 1200];

    measure("apriltag::detect_tags (1600x1200, NO TAGS = floor)", 4, 40, || {
        std::hint::black_box(worker.detect_tags(std::hint::black_box(&gray), 1600, 1200));
    });
}

/// Whole vision stage: detect → undistort → PnP → packet. The workspace
/// buffers (`distorted_buf`, `surface_pts_buf`, `undistorted_buf`) are
/// documented as reused across frames; this is the check.
fn bench_video_worker_frame() {
    let mut worker = RegistrationStage::new(&CalibrationData::identity(), Surface::default(), gazedeck_core::vision::DetectionConfig::default());
    let gray = vec![128u8; 1600 * 1200];

    // Same caveat as `bench_apriltag_detect`: no tags means no PnP, no
    // undistortion, and an empty `detected_tags` Vec (which does not
    // allocate). The zero here is real but does not cover the tags-visible
    // path (`benches/detection.rs` does).
    measure("registration::process_frame (NO TAGS = floor)", 4, 40, || {
        std::hint::black_box(worker.process_frame(
            std::hint::black_box(&gray),
            1600,
            1200,
            DeviceTime(1.0),
            1,
            Some(1),
        ).remove(0));
    });
}

/// What image motion costs every frame: `observe` alone, the half that cannot be skipped
/// (correlation lives in `ImageMotionEstimator::motion`).
fn bench_image_motion_observe() {
    let mut motion = gazedeck_core::vision::ImageMotionEstimator::new(128, 4);
    let mut gray = vec![40u8; 1600 * 1200];
    for y in 0..1200usize {
        for x in 0..1600usize {
            if (x / 17 + y / 23) % 3 == 0 {
                gray[y * 1600 + x] = 210;
            }
        }
    }
    // Two frames in, so the estimator has a previous frame and does real work.
    motion.observe(&gray, 1600, 1200);
    motion.observe(&gray, 1600, 1200);

    measure("image_motion::observe (every frame, no correlation)", 8, 200, || {
        motion.observe(std::hint::black_box(&gray), 1600, 1200);
    });
}

use gazedeck_core::decode::FramePool;

/// Acquire/release cycle on the decode frame pool, which spares a fresh
/// buffer per preview frame.
fn bench_frame_pool_cycle() {
    let pool = FramePool::new(4);

    measure("yuv::FramePool acquire + release (1600x1200)", 16, 5_000, || {
        let buf = pool.acquire(4 + 1600 * 1200);
        std::hint::black_box(&buf);
    });
}

// ── Evidence: the full 200 Hz row path, end to end ───────────────────────────

use gazedeck_core::recording::{DeviceRegistration, Recording};
use gazedeck_core::surface::Surface;

/// One gaze row all the way to compressed bytes on disk: channel hand-off,
/// writer thread, `serde_json` into the reused scratch buffer, gzip.
///
/// Counted across every thread, so the writer thread's own allocations are
/// included — this is the honest per-row cost of recording, not just of
/// serialising.
fn bench_evidence_gaze_rows() {
    let dir = std::env::temp_dir().join(format!("gazedeck-alloc-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");

    let surface = Surface::default();
    let reg = DeviceRegistration {
        device_id: 1,
        label: "Bench Device".into(),
        device_type: gazedeck_core::device::DeviceType::Neon,
        hardware_id: "bench".into(),
        video_ext: "h264".into(),
        video_format: "h264-annex-b".into(),
        calibration: gazedeck_core::camera::CalibrationData::identity(),
        configured_gaze_hz: Some(200),
        surfaces: vec![gazedeck_core::recording::SurfaceSnapshot { name: "Surface 1".into(), width_mm: surface.width_mm, height_mm: surface.height_mm, tag_ids: vec![], tag_layouts: vec![] }],
        validation_surface: 0,
        validation_targets_norm: surface.validation_targets.clone(),
        validation_targets_mm: surface.validation_targets_mm(),
        validation_accuracy_threshold_deg: gazedeck_core::surface::DEFAULT_ACCURACY_THRESHOLD_DEG,
        clock: Default::default(),
        log: std::sync::Arc::new(|_: u32, _: &str, _: &str, _| {}),
    };

    const ROWS: usize = 20_000;

    let session = match Recording::new_in(
        dir.clone(),
        Some("alloc-bench".to_string()),
        vec![reg],
    ) {
        Ok(s) => s,
        Err(e) => {
            println!("evidence::gaze_row  (skipped: {e})");
            return;
        }
    };

    let row = gazedeck_core::recording::GazeRow {
        surface: None,
        surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(1_724_688_000.123),
        x_px: 640.5,
        y_px: 480.2,
        valid: Some(true),
        source_seq: Some(100),
        raw_x_norm: 0.5,
        raw_y_norm: 0.5,
        eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: Some(DeviceTime(1_724_688_000.100)),
        interpolated_to_device_ts: None,
        x_norm: Some(0.45),
        y_norm: Some(0.55),
        x_mm: Some(120.5),
        y_mm: Some(90.2),
        dropped_by_freshness: false, refusal: None,
        carried_deg: None,
        latency_ms: Some(12.4),
    };

    // Warm the writer thread's buffers before counting, mirroring a session
    // that has been running for more than a moment.
    for _ in 0..2_000 {
        session.emit_gaze(1, row.clone());
    }

    ALLOCS.store(0, Ordering::Relaxed);
    BYTES.store(0, Ordering::Relaxed);
    COUNTING.store(true, Ordering::Relaxed);
    let start = Instant::now();
    for _ in 0..ROWS {
        session.emit_gaze(1, row.clone());
    }
    session.stop().expect("footer.json is written");
    let elapsed = start.elapsed();
    COUNTING.store(false, Ordering::Relaxed);

    let allocs = ALLOCS.load(Ordering::Relaxed) as f64 / ROWS as f64;
    let bytes = BYTES.load(Ordering::Relaxed) as f64 / ROWS as f64;
    let ns = elapsed.as_nanos() as f64 / ROWS as f64;
    println!(
        "{:<48} {allocs:>9.4} {bytes:>11.1} {ns:>11.0}",
        "evidence::emit_gaze -> gz on disk (end to end)"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

// ── Legacy shapes, kept for comparison ───────────────────────────────────────
//
// These replicate naive allocating implementations so the win is visible
// in the same table. They are
// deliberately NOT the shipping code — if you change the real path, these
// stay put and the gap in the output is the regression signal.

/// Naive reassembler: `Vec<Vec<u8>>` return, a fresh 128 KB `Vec` per
/// completed NAL, and the downstream copy into `nal_buf` to prepend the
/// Annex B start code.
fn bench_h264_legacy_fua_frame() {
    const FRAGMENTS: usize = 30;
    const PAYLOAD: usize = 1400;
    let body = vec![0xAAu8; PAYLOAD];

    let mut fragment_buf: Vec<u8> = Vec::with_capacity(128 * 1024);
    let mut nal_buf: Vec<u8> = Vec::with_capacity(256 * 1024);

    measure(
        "  (legacy) h264 FU-A slice + start-code copy",
        64,
        2_000,
        || {
            fragment_buf.clear();
            fragment_buf.push(0x65);
            fragment_buf.extend_from_slice(&body);
            for _ in 0..FRAGMENTS - 1 {
                fragment_buf.extend_from_slice(&body);
            }
            // `mem::replace` with a fresh pre-allocated buffer.
            let complete =
                std::mem::replace(&mut fragment_buf, Vec::with_capacity(128 * 1024));
            let nals = vec![complete];
            for nal in &nals {
                nal_buf.clear();
                nal_buf.extend_from_slice(&[0, 0, 0, 1]);
                nal_buf.extend_from_slice(nal);
                // …and the clone into RawNal for evidence.
                std::hint::black_box(nal_buf.clone());
            }
        },
    );
}

use std::io::Write;

#[derive(serde::Serialize)]
struct LegacyEnvelope<'a, T: serde::Serialize> {
    seq: u64,
    wall_ts: f64,
    #[serde(flatten)]
    row: &'a T,
}

/// Naive evidence row write: `serde_json::to_string` into a fresh `String`,
/// then `writeln!` walks it again through the fmt machinery.
fn bench_evidence_legacy_row() {
    let row = gazedeck_core::recording::GazeRow {
        surface: None,
        surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(1_724_688_000.123),
        x_px: 640.5,
        y_px: 480.2,
        valid: Some(true),
        source_seq: Some(100),
        raw_x_norm: 0.5,
        raw_y_norm: 0.5,
        eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: Some(DeviceTime(1_724_688_000.100)),
        interpolated_to_device_ts: None,
        x_norm: Some(0.45),
        y_norm: Some(0.55),
        x_mm: Some(120.5),
        y_mm: Some(90.2),
        dropped_by_freshness: false, refusal: None,
        carried_deg: None,
        latency_ms: Some(12.4),
    };
    let mut enc = zstd::stream::write::Encoder::new(Vec::with_capacity(1 << 20), 3).unwrap();
    let mut seq = 0u64;

    measure("  (legacy) evidence row: to_string + writeln!", 256, 20_000, || {
        let env = LegacyEnvelope { seq, wall_ts: 1_724_688_000.123, row: &row };
        seq += 1;
        let line = serde_json::to_string(&env).unwrap();
        writeln!(enc, "{line}").unwrap();
    });
}

/// Current shape of the same write, for a like-for-like comparison with the
/// line above (the end-to-end figure includes the channel and writer
/// thread, so it is not directly comparable).
fn bench_evidence_current_row() {
    let row = gazedeck_core::recording::GazeRow {
        surface: None,
        surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(1_724_688_000.123),
        x_px: 640.5,
        y_px: 480.2,
        valid: Some(true),
        source_seq: Some(100),
        raw_x_norm: 0.5,
        raw_y_norm: 0.5,
        eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: Some(DeviceTime(1_724_688_000.100)),
        interpolated_to_device_ts: None,
        x_norm: Some(0.45),
        y_norm: Some(0.55),
        x_mm: Some(120.5),
        y_mm: Some(90.2),
        dropped_by_freshness: false, refusal: None,
        carried_deg: None,
        latency_ms: Some(12.4),
    };
    let mut enc = zstd::stream::write::Encoder::new(Vec::with_capacity(1 << 20), 3).unwrap();
    let mut scratch: Vec<u8> = Vec::with_capacity(1024);
    let mut seq = 0u64;

    measure("evidence row: to_writer into reused scratch", 256, 20_000, || {
        let env = LegacyEnvelope { seq, wall_ts: 1_724_688_000.123, row: &row };
        seq += 1;
        scratch.clear();
        serde_json::to_writer(&mut scratch, &env).unwrap();
        scratch.push(b'\n');
        enc.write_all(&scratch).unwrap();
    });
}

fn main() {
    println!("Allocation profile: gazedeck-core hot paths");
    println!("allocs/op of 0 on a path documented allocation-free is the pass condition.");

    header("Video path (30 Hz frames, ~400 RTP packets/s)");
    bench_h264_mid_fragment();
    bench_h264_single_nal();
    bench_h264_fua_frame();
    bench_h264_legacy_fua_frame();

    header("Vision stage (30 Hz frames): Rust-side allocations only");
    bench_frame_pool_cycle();
    bench_apriltag_detect();
    bench_video_worker_frame();
    bench_image_motion_observe();

    header("Gaze path (200 Hz)");
    bench_project_all();
    bench_undistort();
    bench_evidence_current_row();
    bench_evidence_legacy_row();
    bench_evidence_gaze_rows();

    println!("\n  (legacy) rows replicate the earlier implementations, for comparison.");
    println!();
}
