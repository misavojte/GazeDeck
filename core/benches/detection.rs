//! Detection cost with **real markers in the frame**.
//!
//! Run with: `cargo bench -p gazedeck-core --bench detection`
//!
//! # Why this file exists
//!
//! A benchmark fed `vec![128u8; W*H]` — a
//! uniform grey frame — measures little: a uniform image contains no quad candidates, so the
//! detector short-circuits: thresholding and segmentation run, quad *decode*
//! never does. The measured floor is ~1.2 ms/frame at 1600×1200 against a
//! real-hardware figure of ~37 ms. Tuning against that gap is guesswork, and
//! detection is the pipeline's only real bottleneck.
//!
//! This bench renders actual tag36h11 markers through the `surface_truth`
//! harness — the same renderer the validation tiers use, with committed PNG
//! fixtures from AprilRobotics — so the numbers describe the work the
//! detector actually does in a session.
//!
//! # Resolution
//!
//! `surface_truth` renders at its 1280×960 default. The Neon scene camera is
//! fixed at 1600×1200, and detector cost scales with pixel count,
//! so every scenario here overrides the intrinsics to 1600×1200. Numbers are
//! therefore directly comparable to field figures.
//!
//! # Reading it
//!
//! - `floor (no tags)` vs `4 tags` is the size of the blind spot a blank frame hides.
//! - `detect_tags` vs `process_frame` splits AprilTag's cost from GazeDeck's own
//!   (undistort → PnP → reprojection error → projecting the surface back into
//!   the frame for the live overlay). That last one is why this split is also
//!   the standing measurement of the overlay's claim to be free: it should be
//!   a fraction of a percent of `detect_tags`.
//! - The `quad_decimate` group is informational: it shows what the shipping
//!   setting of 2.0 buys against its neighbours. Changing it is a profile
//!   decision with a detection-range cost, not a free win.

use criterion::{black_box, criterion_group, criterion_main, Criterion};
use gazedeck_core::clock::DeviceTime;
use std::time::Duration;

use gazedeck_core::camera::{CalibrationData, DistortionModel};
use gazedeck_core::vision::DetectionConfig;
use gazedeck_core::vision::apriltag::Detector;
use gazedeck_core::camera::project::{project_outline_into, SurfaceProjector, OUTLINE_SEGMENTS};
use gazedeck_core::vision::RegistrationStage;

#[allow(dead_code, unused_imports)]
#[path = "../tests/surface_truth/scene.rs"]
mod scene;
#[allow(dead_code, unused_imports)]
#[path = "../tests/surface_truth/tag_patterns.rs"]
mod tag_patterns;
#[allow(dead_code, unused_imports)]
#[path = "../tests/surface_truth/render.rs"]
mod render;

use scene::Scene;

/// Neon scene-camera geometry: 1600×1200, focal length scaled from the
/// harness's 1280×960 / 800 px so the field of view is unchanged and only
/// the pixel count differs.
fn neon_res_intrinsics(distortion: Vec<f64>) -> CalibrationData {
    let scale = 1600.0 / 1280.0;
    let f = 800.0 * scale;
    CalibrationData {
        camera_matrix: nalgebra::Matrix3::new(
            f, 0.0, 800.0,
            0.0, f, 600.0,
            0.0, 0.0, 1.0,
        ),
        distortion_coefficients: distortion,
        distortion_model: DistortionModel::BrownConrady,
        scene_camera_width_px: 1600,
        scene_camera_height_px: 1200,
        rolling_shutter_readout_s: 0.0,
        source: gazedeck_core::camera::CalibrationSource::SpecDefault,
    }
}

/// A rendered frame plus the surface it came from.
struct Frame {
    image: Vec<u8>,
    width: u32,
    height: u32,
    surface: gazedeck_core::surface::Surface,
    intrinsics: CalibrationData,
}

/// Render one head-on scene at Neon resolution.
///
/// `noise_sigma` in grey levels; the Neon's scene camera is a rolling-shutter
/// sensor and a real frame is never noise-free, so the noisy variant is the
/// more honest cost estimate.
fn frame(n_tags: usize, distance_mm: f64, noise_sigma: f32, distorted: bool) -> Frame {
    let mut s = Scene::head_on_with_tags(distance_mm, (0.5, 0.5), n_tags);
    s.intrinsics = neon_res_intrinsics(if distorted {
        scene::NEON_DISTORTION.to_vec()
    } else {
        vec![0.0; 8]
    });
    s.noise_sigma = noise_sigma;
    let r = render::scene(&s);
    let mut image = r.image;
    if noise_sigma > 0.0 {
        render::apply_noise(&mut image, noise_sigma, s.rng_seed);
    }
    Frame {
        image,
        width: r.width as u32,
        height: r.height as u32,
        surface: s.surface.clone(),
        intrinsics: s.intrinsics,
    }
}

/// Guard against silently benchmarking an empty frame — the exact failure
/// this file exists to correct. A scenario that finds no tags is measuring
/// the floor again, and its number is meaningless.
fn assert_tags_found(f: &Frame, label: &str, expect: usize) {
    let mut w = RegistrationStage::new(&f.intrinsics, f.surface.clone(), gazedeck_core::vision::DetectionConfig::default());
    let pkt = w.process_frame(&f.image, f.width, f.height, DeviceTime(1.0), 1, Some(0)).remove(0);
    assert_eq!(
        pkt.detected_tags.len(),
        expect,
        "scenario '{label}' detected {} of {expect} tags; the benchmark would \
         be measuring the no-quad floor, not detection",
        pkt.detected_tags.len()
    );
    assert!(
        pkt.rvec.is_some(),
        "scenario '{label}' produced no pose; PnP must succeed for the \
         process_frame timing to include its real cost"
    );
}

// ── Detection cost: real markers against the blank floor ─────────────────────

fn bench_detect_real_vs_floor(c: &mut Criterion) {
    let mut g = c.benchmark_group("detect_tags @ 1600x1200");

    let blank = vec![128u8; 1600 * 1200];
    let mut w = Detector::new(DetectionConfig::default());
    g.bench_function("floor (no tags, what the old bench measured)", |b| {
        b.iter(|| black_box(w.detect_tags(black_box(&blank), 1600, 1200)));
    });

    for (label, n) in [("4 tags", 4usize), ("8 tags", 8), ("16 tags", 16)] {
        let f = frame(n, 500.0, 0.0, false);
        assert_tags_found(&f, label, n);
        let mut w = Detector::new(DetectionConfig::default());
        g.bench_function(label, |b| {
            b.iter(|| {
                black_box(w.detect_tags(black_box(&f.image), 1600, 1200))
            });
        });
    }

    // A real sensor frame is never clean, and noise costs the thresholder.
    let f = frame(4, 500.0, 6.0, true);
    assert_tags_found(&f, "4 tags + noise + lens distortion", 4);
    let mut w = Detector::new(DetectionConfig::default());
    g.bench_function("4 tags + sensor noise + real lens", |b| {
        b.iter(|| black_box(w.detect_tags(black_box(&f.image), 1600, 1200)));
    });

    g.finish();
}

// ── Where the frame time goes: AprilTag vs GazeDeck's own vision code ────────────

fn bench_stage_split(c: &mut Criterion) {
    let mut g = c.benchmark_group("vision stage split @ 1600x1200, 4 tags");
    let f = frame(4, 500.0, 6.0, true);
    assert_tags_found(&f, "stage split", 4);

    let mut det = Detector::new(DetectionConfig::default());
    g.bench_function("detect_tags only (AprilTag)", |b| {
        b.iter(|| black_box(det.detect_tags(black_box(&f.image), 1600, 1200)));
    });

    let mut worker = RegistrationStage::new(&f.intrinsics, f.surface.clone(), gazedeck_core::vision::DetectionConfig::default());
    g.bench_function("process_frame (detect + undistort + PnP + reproj + overlay)", |b| {
        b.iter(|| {
            black_box(worker.process_frame(
                black_box(&f.image),
                1600,
                1200,
                DeviceTime(1.0),
                1,
                Some(0),
            ).remove(0))
        });
    });

    g.finish();
}

// ── The live overlay's own cost, isolated ────────────────────────────────────

/// `bench_stage_split` cannot see this: GazeDeck's whole post-detection stage sits
/// under detection's run-to-run noise, so `process_frame` and `detect_tags`
/// measure within a couple of percent of each other. That is the useful
/// headline, but it leaves the overlay's cost as an estimate rather than a
/// number, and a doc comment in `video_worker` quotes one. This measures it.
///
/// What it covers is the bulk of `build_surface_overlay`: one
/// `SurfaceProjector` (the Rodrigues build and the fold-guard radius, both
/// once per frame) plus the 64-vertex subdivided border. The per-tag and
/// per-target projections are the same `project_px` call again, so scaling
/// from here is linear.
fn bench_overlay_projection(c: &mut Criterion) {
    let mut g = c.benchmark_group("overlay projection @ 1600x1200");
    let f = frame(4, 500.0, 6.0, true);

    let rvec = [0.05, -0.08, 0.02];
    let tvec = [-200.0, -150.0, 800.0];
    let k = f.intrinsics.camera_matrix;
    let d = f.intrinsics.distortion_coefficients.clone();
    let model = f.intrinsics.distortion_model.clone();
    let (w_mm, h_mm) = (f.surface.width_mm, f.surface.height_mm);

    let mut out = Vec::with_capacity(4 * OUTLINE_SEGMENTS);
    g.bench_function("border polyline (4 x OUTLINE_SEGMENTS verts)", |b| {
        b.iter(|| {
            let proj = SurfaceProjector::new(
                black_box(&rvec),
                black_box(&tvec),
                &k,
                &d,
                &model,
                (1600, 1200),
            );
            project_outline_into(&proj, w_mm, h_mm, &mut out);
            black_box(out.len())
        });
    });

    g.finish();
}

// ── What the shipping detection settings buy ─────────────────────────────────

/// The luma copy `detect_tags` makes into libapriltag's own image buffer.
///
/// Isolated for the same reason the overlay projection is: it sits inside a
/// number (the `detect_tags` floor) large enough to hide it, and the decision
/// to remove it turns on whether it is 1% or 15% of the frame. 1600x1200 is
/// 1.92 MB, and the pipeline pays it once here and once more in
/// `decode::gray` on the way out of the decoder.
fn bench_luma_copy(c: &mut Criterion) {
    let (w, h) = (1600usize, 1200usize);
    let src = vec![0u8; w * h];
    let mut dst = vec![0u8; w * h];
    let mut g = c.benchmark_group("luma copy @ 1600x1200 (1.92 MB)");
    g.bench_function("copy_from_slice", |b| {
        b.iter(|| {
            dst.copy_from_slice(std::hint::black_box(&src));
            std::hint::black_box(&dst);
        });
    });
    g.finish();
}

fn bench_quad_decimate(c: &mut Criterion) {
    let mut g = c.benchmark_group("quad_decimate @ 1600x1200, 4 tags + noise");
    let f = frame(4, 500.0, 6.0, true);

    for qd in [1.0_f64, 2.0, 3.0, 4.0] {
        let cfg = DetectionConfig { quad_decimate: qd, ..DetectionConfig::default() };
        let mut w = Detector::new(cfg);
        // Report detection success alongside speed: a decimation that is
        // fast because it stopped finding tags is not a speed-up.
        let found = w.detect_tags(&f.image, 1600, 1200).len();
        let label = format!("quad_decimate={qd} (finds {found}/4)");
        g.bench_function(&label, |b| {
            b.iter(|| black_box(w.detect_tags(black_box(&f.image), 1600, 1200)));
        });
    }

    g.finish();
}

fn bench_nthreads(c: &mut Criterion) {
    let mut g = c.benchmark_group("nthreads @ 1600x1200, 4 tags + noise");
    let f = frame(4, 500.0, 6.0, true);

    for n in [1u32, 2, 4, 8] {
        let cfg = DetectionConfig { nthreads: n, ..DetectionConfig::default() };
        let mut w = Detector::new(cfg);
        g.bench_function(format!("nthreads={n}"), |b| {
            b.iter(|| black_box(w.detect_tags(black_box(&f.image), 1600, 1200)));
        });
    }

    g.finish();
}

// ── Several surfaces: what a second one costs per frame ─────────────────────
//
// One 8-tag frame registered three ways: as one
// surface; split into two surfaces sharing the plane (4 + 4 tags, one
// detection pass, two solves); and as the surface plus a second one whose tags
// are not in view. The last is what a surface out of view costs: it is
// re-acquired by a whole-frame scan every frame (robust, never late).
// Each iteration processes the same frame, so after the first the one-surface
// stage runs on its cropped region — which is the steady state live.

fn bench_multi_surface(c: &mut Criterion) {
    use gazedeck_core::surface::SurfaceSet;
    let mut g = c.benchmark_group("surfaces per frame @ 1600x1200, 8 tags");
    let f = frame(8, 500.0, 6.0, true);
    assert_tags_found(&f, "multi surface", 8);
    let part = |ids: &[u32], validation: bool, name: &str| {
        let mut s = f.surface.clone();
        s.name = name.into();
        s.tag_layouts.retain(|k, _| ids.contains(k));
        if !validation {
            s.validation_targets.clear();
        }
        s
    };
    let mut ghost = part(&[], false, "out of view");
    for (k, id) in [500u32, 501, 502, 503].into_iter().enumerate() {
        ghost.tag_layouts.insert(id, f.surface.tag_layouts[&(k as u32)].clone());
    }
    let arms: [(&str, SurfaceSet); 3] = [
        ("1 surface", SurfaceSet::single(f.surface.clone())),
        ("2 surfaces in view (4 + 4 tags)", SurfaceSet::new(vec![part(&[0, 1, 2, 3], true, "a"), part(&[4, 5, 6, 7], false, "b")])),
        ("1 in view + 1 out of view", SurfaceSet::new(vec![f.surface.clone(), ghost])),
    ];
    for (label, set) in arms {
        let mut stage = RegistrationStage::new(&f.intrinsics, set, DetectionConfig::default());
        let mut ts = 1.0;
        g.bench_function(label, |b| {
            b.iter(|| {
                ts += 1.0 / 30.0;
                black_box(stage.process_frame(black_box(&f.image), f.width, f.height, DeviceTime(ts), 1, None))
            });
        });
    }

    g.finish();
}

criterion_group! {
    name = benches;
    // Detection runs in tens of milliseconds; criterion's defaults would
    // spend minutes per scenario for no extra confidence.
    config = Criterion::default()
        .warm_up_time(Duration::from_secs(2))
        .measurement_time(Duration::from_secs(8))
        .sample_size(20);
    targets =
        bench_detect_real_vs_floor,
        bench_stage_split,
        bench_overlay_projection,
        bench_quad_decimate,
        bench_luma_copy,
        bench_nthreads,
        bench_multi_surface,
}
criterion_main!(benches);
