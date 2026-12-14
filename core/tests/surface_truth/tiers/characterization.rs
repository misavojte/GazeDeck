//! Characterization tier: the full envelope sweep.
//!
//! Does not assert recovery; registration failures are data. Every (cell, frame, sample) goes through the real chain (`render` → `RegistrationStage::process_frame` → `live::spawn` → `ProjectionStage`) and is exported for charts S1-S4:
//! - `tier1_samples.jsonl`: one row per (cell, frame, sample).
//! - `tier1_cells.csv`: per-cell aggregates (pose error mean/max, gaze error mean, latency p50/p95/p99, registration success fraction).
//!
//! Grid: yaw {0, 15, 30, 45}° × pitch {0, 15, 30}° × roll {−15, 0, 15}° × markers {4, 8, 16} × image noise σ {1, 5, 20} gray levels × 9 gaze positions = 2916 cells, 30 frames each, one gaze sample per frame. Distance is fixed at 800 mm (the sweep tier owns distance). Gaze positions are the (1/4, 1/2, 3/4)² grid, the platform's 9-grid validation pattern (`types::default_validation_targets_for`).
//! Pose: `R = R_y(yaw) · R_x(pitch) · R_z(roll)`.
//!
//! Measurements:
//! - Pose reprojection error (deg): see [`reproj_px_to_deg`].
//! - Gaze recovery error (deg): see [`gaze_error_deg`].
//! - Latency (ms): `host_ingress` stamped at packet creation, joined by `source_seq` to `F2GazeEgress.t`.
//! - Registration success: `F2PoseEgress.pose_valid` and `F2GazeEgress.ok`, recorded, never asserted.
//!
//! Determinism: noise seed is `frame_seed(cell_seed(idx), frame)`, so runs are bit-reproducible. Geometry is rendered once per cell and re-noised per frame. Frames run in lockstep against the metrics channel with no sleeps and one packet in flight, so latency measures the pipeline hop, not queue depth.
//!
//! ```bash
//! cargo test --release --test surface_truth -- --ignored characterization
//! ```
//!
//! Env knobs:
//! - `TIER1_OUT`     output directory (default: `<workspace>/target/tier1`)
//! - `TIER1_SUBSET=1` ~20 stride-sampled cells, written to `*.subset.*` (quick pre-flight)
//! - `TIER1_THREADS` worker threads (default: available parallelism)
//!
//! Cells spread over worker threads (own current-thread tokio runtime each); rows are ordered by cell index. CPU contention can inflate latency tails; p50 is robust, quote tails from a single-threaded run.

use std::io::Write as _;
use gazedeck_core::clock::DeviceTime;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use nalgebra::{Matrix3, Vector3};
use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use tokio::sync::mpsc;

use gazedeck_core::projection::ProjectionStage;
use gazedeck_core::live::metrics::MetricsEvent;
use gazedeck_core::live::{self, DeviceLiveState, LiveInputs, LiveSinks};
use gazedeck_core::device::{DeviceBlueprint, DeviceType, GazeSample};
use gazedeck_core::vision::SceneRegistration;
use gazedeck_core::vision::RegistrationStage;

use crate::render;
use crate::scene::Scene;

const DEV_ID: u32 = 7;

// ── Sweep grid ───────────────────────────────────────────────────────────────

const YAW_DEG: [f64; 4] = [0.0, 15.0, 30.0, 45.0];
const PITCH_DEG: [f64; 3] = [0.0, 15.0, 30.0];
const ROLL_DEG: [f64; 3] = [-15.0, 0.0, 15.0];
const MARKER_COUNTS: [usize; 3] = [4, 8, 16];
const NOISE_SIGMA: [f32; 3] = [1.0, 5.0, 20.0];
/// Platform 9-grid validation pattern, row-major.
const GAZE_UV: [(f64, f64); 9] = [
    (0.25, 0.25), (0.5, 0.25), (0.75, 0.25),
    (0.25, 0.5),  (0.5, 0.5),  (0.75, 0.5),
    (0.25, 0.75), (0.5, 0.75), (0.75, 0.75),
];

const DISTANCE_MM: f64 = 800.0;
const FRAMES_PER_CELL: usize = 30;
/// Nominal 30 Hz scene-camera cadence.
const VIDEO_DT_S: f64 = 1.0 / 30.0;
/// Gaze 20 ms after its video frame: inside the 50 ms staleness gate when the frame
/// registered, outside it (53.3 ms to the previous frame) when not, so a failure gives
/// a failed sample, not a stale projection.
const GAZE_LAG_S: f64 = 0.020;

// ── Cell ─────────────────────────────────────────────────────────────────────

/// A point in the grid.
#[derive(Clone, Copy)]
struct Cell {
    idx: usize,
    yaw_deg: f64,
    pitch_deg: f64,
    roll_deg: f64,
    n_markers: usize,
    noise_sigma: f32,
    gaze_idx: usize,
    gaze_uv: (f64, f64),
}

impl Cell {
    /// Ground-truth rotation: `R = R_y(yaw) · R_x(pitch) · R_z(roll)`.
    fn rotation(&self) -> Matrix3<f64> {
        rot_y(self.yaw_deg.to_radians())
            * rot_x(self.pitch_deg.to_radians())
            * rot_z(self.roll_deg.to_radians())
    }

    /// Scene for the cell's geometry. `noise_sigma` stays 0: the base frame is rendered
    /// clean once and noised per frame via `render::apply_noise`.
    fn to_scene(self) -> Scene {
        let mut s =
            Scene::head_on_with_tags(DISTANCE_MM, self.gaze_uv, self.n_markers);
        s.rvec = rot_to_rodrigues(&self.rotation());
        s
    }

    fn seed(&self) -> u64 {
        // Golden-ratio stride over the cell index: distinct deterministic streams.
        0xC0FF_EE00_0000_0000 ^ (self.idx as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
    }
}

/// Per-frame noise seed within a cell.
fn frame_seed(cell_seed: u64, frame: usize) -> u64 {
    cell_seed ^ ((frame as u64 + 1).wrapping_mul(0xD1B5_4A32_D192_ED03))
}

/// Full grid, nested yaw → pitch → roll → markers → noise → gaze; `Cell.idx` is
/// the position.
fn build_cells() -> Vec<Cell> {
    let mut cells = Vec::with_capacity(2916);
    let mut idx = 0;
    for &yaw_deg in &YAW_DEG {
        for &pitch_deg in &PITCH_DEG {
            for &roll_deg in &ROLL_DEG {
                for &n_markers in &MARKER_COUNTS {
                    for &noise_sigma in &NOISE_SIGMA {
                        for (gaze_idx, &gaze_uv) in GAZE_UV.iter().enumerate() {
                            cells.push(Cell {
                                idx,
                                yaw_deg,
                                pitch_deg,
                                roll_deg,
                                n_markers,
                                noise_sigma,
                                gaze_idx,
                                gaze_uv,
                            });
                            idx += 1;
                        }
                    }
                }
            }
        }
    }
    cells
}

// ── Rotation helpers ─────────────────────────────────────────────────────────
//
// Textbook, local to the tier (sweep.rs has its own); the harness never borrows platform math.

fn rot_x(a: f64) -> Matrix3<f64> {
    let (s, c) = (a.sin(), a.cos());
    Matrix3::new(
        1.0, 0.0, 0.0,
        0.0,   c,  -s,
        0.0,   s,   c,
    )
}

fn rot_y(a: f64) -> Matrix3<f64> {
    let (s, c) = (a.sin(), a.cos());
    Matrix3::new(
          c, 0.0,   s,
        0.0, 1.0, 0.0,
         -s, 0.0,   c,
    )
}

fn rot_z(a: f64) -> Matrix3<f64> {
    let (s, c) = (a.sin(), a.cos());
    Matrix3::new(
          c,  -s, 0.0,
          s,   c, 0.0,
        0.0, 0.0, 1.0,
    )
}

fn rot_to_rodrigues(r: &Matrix3<f64>) -> Vector3<f64> {
    let cos_angle = ((r.trace() - 1.0) / 2.0).clamp(-1.0, 1.0);
    let angle = cos_angle.acos();
    if angle < 1e-9 {
        return Vector3::zeros();
    }
    let factor = angle / (2.0 * angle.sin());
    Vector3::new(
        (r[(2, 1)] - r[(1, 2)]) * factor,
        (r[(0, 2)] - r[(2, 0)]) * factor,
        (r[(1, 0)] - r[(0, 1)]) * factor,
    )
}

// ── Angular conversions ──────────────────────────────────────────────────────

/// Pose reprojection error, pixels → degrees: `atan(e / f)`, the pinhole relation
/// inverted at the optical axis.
///
/// Applied axially to the mean corner error wherever corners sit. Off-axis the same
/// offset subtends less (factor cos²θ: ≈0.83–0.9 for this sweep's corners, ≲25°
/// off-axis; 0.61 at frame-edge midpoint, 0.5 at corner, unreached), so the figure is
/// a mild upper bound. For `e` ≪ `f` = 800 px, `atan(e/f) ≈ e/f`.
fn reproj_px_to_deg(err_px: f64, focal_px: f64) -> f64 {
    (err_px / focal_px).atan().to_degrees()
}

/// Gaze recovery error in degrees: angle between the camera rays to the declared and
/// recovered surface points, both mapped through the ground-truth pose `(R_gt, t_gt)`:
///
/// ```text
/// a = R_gt · (x_true, y_true, 0)ᵀ + t_gt
/// b = R_gt · (x_rec,  y_rec,  0)ᵀ + t_gt
/// err = acos(â · b̂)
/// ```
///
/// Expresses end-to-end surface-coordinate error as the visual angle at the scene camera.
fn gaze_error_deg(
    r_gt: &Matrix3<f64>,
    t_gt: &Vector3<f64>,
    truth_mm: (f64, f64),
    recovered_mm: (f64, f64),
) -> f64 {
    let a = r_gt * Vector3::new(truth_mm.0, truth_mm.1, 0.0) + t_gt;
    let b = r_gt * Vector3::new(recovered_mm.0, recovered_mm.1, 0.0) + t_gt;
    let cos = (a.dot(&b) / (a.norm() * b.norm())).clamp(-1.0, 1.0);
    cos.acos().to_degrees()
}

// ── Per-sample export row ────────────────────────────────────────────────────

/// One JSONL row per (cell, frame, sample); `frame` doubles as the sample index.
#[derive(Serialize, Clone)]
struct SampleRow {
    cell: usize,
    yaw_deg: f64,
    pitch_deg: f64,
    roll_deg: f64,
    n_markers: usize,
    noise_sigma: f32,
    gaze_idx: usize,
    gaze_u: f64,
    gaze_v: f64,
    distance_mm: f64,
    frame: usize,
    /// Tags the detector reported (incl. IDs outside the surface layout).
    n_tags_detected: usize,
    /// Registration (`PnP` pose) succeeded for this frame.
    reg_ok: bool,
    reproj_err_px: Option<f64>,
    /// [`reproj_px_to_deg`] of `reproj_err_px`.
    pose_err_deg: Option<f64>,
    /// Gaze sample was projected (registration fresh enough).
    gaze_ok: bool,
    /// [`gaze_error_deg`], `None` when the sample was not projected.
    gaze_err_deg: Option<f64>,
    /// `host_ingress` → `F2GazeEgress` pipeline latency.
    latency_ms: f64,
}

// ── Pipeline driving ─────────────────────────────────────────────────────────

/// Everything a cell needs to push packets through one pipeline instance.
struct CellPipeline {
    handle: live::LiveHandle,
    g_tx: gazedeck_core::device::GazeSender,
    v_tx: mpsc::Sender<Vec<SceneRegistration>>,
    metrics_rx: mpsc::Receiver<MetricsEvent>,
}

fn spawn_cell_pipeline(scene: &Scene) -> CellPipeline {
    let blueprint = DeviceBlueprint {
        device_type: DeviceType::Neon,
        device_id_numeric: DEV_ID,
        device_id_hardware: "synthetic".into(),
        name: "synthetic-characterization".into(),
        label: "synthetic-characterization".into(),
        address: "127.0.0.1".into(),
        port: 0,
        calibration: scene.intrinsics.clone(),
        configured_gaze_hz: None,
        calibration_miss: None,
        camera_unit_id: None,
        attached_unit_id: None,
    };
    let projection = Arc::new(RwLock::new(ProjectionStage::new(&blueprint).expect("valid calibration")));
    let live_state = Arc::new(Mutex::new(DeviceLiveState::default()));

    let (g_tx, g_rx) = gazedeck_core::device::gaze_queue_with_capacity(8);
    let (v_tx, v_rx) = mpsc::channel::<Vec<SceneRegistration>>(8);
    // Lockstep keeps ≤ 2 events buffered; 64 is slack for `try_send`.
    let (metrics_tx, metrics_rx) = mpsc::channel::<MetricsEvent>(64);

    let handle = live::spawn(
        DEV_ID,
        blueprint.label.clone(),
        scene.surface.clone().into(),
        LiveInputs {
            gaze_rx: g_rx,
            video_rx: v_rx,
            device_stop: None,
        },
        projection,
        LiveSinks {
            broadcast: gazedeck_core::current::current(None),
            metrics_tx: Some(metrics_tx),
            evidence: gazedeck_core::current::current(None),
            live_state,
            bins: gazedeck_core::live::telemetry_bins(),
            probe_offset: Default::default(),
        },
    );

    CellPipeline {
        handle,
        g_tx,
        v_tx,
        metrics_rx,
    }
}

/// Next metrics event with a hang guard. Lockstep fixes event order, so a timeout is a
/// harness bug: panic.
async fn next_metrics_event(
    rx: &mut mpsc::Receiver<MetricsEvent>,
    waiting_for: &str,
) -> MetricsEvent {
    tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv())
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {waiting_for}"))
        .expect("metrics channel closed while pipeline should be running")
}

/// Run one cell: 30 frames, one gaze sample each, no sleeps.
async fn run_cell(cell: &Cell) -> Vec<SampleRow> {
    let scene = cell.to_scene();
    let r_gt = cell.rotation();
    let truth_mm = scene.gaze_surface_mm();
    let cell_seed = cell.seed();

    // Geometry is identical across frames: render once, re-noise a copy per frame.
    let base = render::scene(&scene);
    let fx = scene.intrinsics.camera_matrix[(0, 0)];

    let mut worker = RegistrationStage::new(&scene.intrinsics, scene.surface.clone(), gazedeck_core::vision::DetectionConfig::default());
    let CellPipeline {
        mut handle,
        g_tx,
        v_tx,
        mut metrics_rx,
    } = spawn_cell_pipeline(&scene);

    let mut frame_buf = vec![0u8; base.image.len()];
    let mut rows = Vec::with_capacity(FRAMES_PER_CELL);

    for frame in 0..FRAMES_PER_CELL {
        frame_buf.copy_from_slice(&base.image);
        render::apply_noise(
            &mut frame_buf,
            cell.noise_sigma,
            frame_seed(cell_seed, frame),
        );

        // Video: real vision stack, then through the pipeline's video loop.
        let ts_video = 1.0 + frame as f64 * VIDEO_DT_S;
        let video_pkt = worker.process_frame(
            &frame_buf,
            base.width as u32,
            base.height as u32,
            DeviceTime(ts_video),
            DEV_ID,
            Some(frame as u64),
        ).remove(0);
        v_tx.send(vec![video_pkt]).await.expect("send video");

        let (reg_ok, reproj_err_px, n_tags_detected) =
            match next_metrics_event(&mut metrics_rx, "F2PoseEgress").await {
                MetricsEvent::F2PoseEgress {
                    seq,
                    pose_valid,
                    reproj_err_px,
                    n_tags,
                    ..
                } => {
                    assert_eq!(seq, frame as u64, "pose event out of lockstep");
                    (pose_valid, reproj_err_px, n_tags)
                }
                other => panic!("expected F2PoseEgress, got {other:?}"),
            };

        // Declared gaze pixel (noise never moves truth), stamped host_ingress at creation:
        // the F1 latency anchor.
        let ingress = Instant::now();
        let gaze_pkt = GazeSample {
            lens_refused: false,
            device_id_numeric: DEV_ID,
            timestamp: DeviceTime(ts_video + GAZE_LAG_S),
            x: base.gaze_pixel.0,
            y: base.gaze_pixel.1,
            valid: Some(true),
            source_seq: Some(frame as u64),
            raw_x_norm: 0.5,
            raw_y_norm: 0.5,
            eye: gazedeck_core::device::EyeState::default(),
            host_ingress: Some(ingress),
        };
        g_tx.push(gaze_pkt);

        let (gaze_ok, x_mm, y_mm, t_egress) =
            match next_metrics_event(&mut metrics_rx, "F2GazeEgress").await {
                MetricsEvent::F2GazeEgress {
                    seq, t, x_mm, y_mm, ok, ..
                } => {
                    assert_eq!(seq, frame as u64, "gaze event out of lockstep");
                    (ok, x_mm, y_mm, t)
                }
                other => panic!("expected F2GazeEgress, got {other:?}"),
            };

        let latency_ms =
            t_egress.duration_since(ingress).as_secs_f64() * 1000.0;
        let gaze_err_deg = gaze_ok
            .then(|| gaze_error_deg(&r_gt, &scene.tvec, truth_mm, (x_mm, y_mm)));

        rows.push(SampleRow {
            cell: cell.idx,
            yaw_deg: cell.yaw_deg,
            pitch_deg: cell.pitch_deg,
            roll_deg: cell.roll_deg,
            n_markers: cell.n_markers,
            noise_sigma: cell.noise_sigma,
            gaze_idx: cell.gaze_idx,
            gaze_u: cell.gaze_uv.0,
            gaze_v: cell.gaze_uv.1,
            distance_mm: DISTANCE_MM,
            frame,
            n_tags_detected,
            reg_ok,
            reproj_err_px,
            pose_err_deg: reproj_err_px.map(|e| reproj_px_to_deg(e, fx)),
            gaze_ok,
            gaze_err_deg,
            latency_ms,
        });
    }

    handle.stop();
    drop(g_tx);
    drop(v_tx);
    handle.join().await;

    rows
}

// ── Aggregation ──────────────────────────────────────────────────────────────

/// Nearest-rank percentile (q in 0–100) over an unsorted slice.
fn percentile(values: &[f64], q: f64) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).expect("no NaN latencies"));
    let rank = ((q / 100.0) * sorted.len() as f64).ceil().max(1.0) as usize;
    sorted[rank.min(sorted.len()) - 1]
}

fn mean(values: &[f64]) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    values.iter().sum::<f64>() / values.len() as f64
}

/// CSV field for a possibly-NaN aggregate: empty when undefined.
fn csv_num(v: f64) -> String {
    if v.is_finite() {
        format!("{v:.6}")
    } else {
        String::new()
    }
}

/// Per-cell CSV line, columns per [`CELL_CSV_HEADER`]: coordinates, pose error mean/max
/// (registered frames), gaze error mean (projected samples), latency percentiles (all
/// samples), success fractions.
fn cell_csv_line(cell: &Cell, rows: &[SampleRow]) -> String {
    let pose_errs: Vec<f64> = rows.iter().filter_map(|r| r.pose_err_deg).collect();
    let gaze_errs: Vec<f64> = rows.iter().filter_map(|r| r.gaze_err_deg).collect();
    let latencies: Vec<f64> = rows.iter().map(|r| r.latency_ms).collect();
    let n = rows.len() as f64;
    let reg_frac = rows.iter().filter(|r| r.reg_ok).count() as f64 / n;
    let gaze_frac = rows.iter().filter(|r| r.gaze_ok).count() as f64 / n;
    let pose_max = pose_errs.iter().copied().fold(f64::NAN, f64::max);

    format!(
        "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{:.6},{:.6}",
        cell.idx,
        cell.yaw_deg,
        cell.pitch_deg,
        cell.roll_deg,
        cell.n_markers,
        cell.noise_sigma,
        cell.gaze_idx,
        cell.gaze_uv.0,
        cell.gaze_uv.1,
        rows.len(),
        csv_num(mean(&pose_errs)),
        csv_num(pose_max),
        csv_num(mean(&gaze_errs)),
        csv_num(percentile(&latencies, 50.0)),
        csv_num(percentile(&latencies, 95.0)),
        csv_num(percentile(&latencies, 99.0)),
        reg_frac,
        gaze_frac,
    )
}

const CELL_CSV_HEADER: &str = "cell,yaw_deg,pitch_deg,roll_deg,n_markers,\
noise_sigma,gaze_idx,gaze_u,gaze_v,frames,pose_err_deg_mean,pose_err_deg_max,\
gaze_err_deg_mean,latency_ms_p50,latency_ms_p95,latency_ms_p99,\
reg_success_frac,gaze_ok_frac";

// ── Output ───────────────────────────────────────────────────────────────────

fn out_dir() -> PathBuf {
    std::env::var_os("TIER1_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/tier1")
        })
}

// ── The test ─────────────────────────────────────────────────────────────────

/// Full sweep (~2916 cells × 30 frames). `#[ignore]`d: a measurement run, not a gate;
/// assert-all-pass lives in smoke/sweep.
#[test]
#[ignore = "characterization run: cargo test --release --test surface_truth -- --ignored characterization"]
fn characterization() {
    let all = build_cells();
    assert_eq!(all.len(), 2916, "protocol §2.2 grid size");

    let subset = std::env::var("TIER1_SUBSET").is_ok_and(|v| v == "1");
    let cells: Vec<Cell> = if subset {
        // ~20 cells, stride-sampled so every axis' levels appear.
        all.iter().copied().step_by(145).collect()
    } else {
        all
    };

    let n_threads = std::env::var("TIER1_THREADS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or_else(|| {
            std::thread::available_parallelism().map_or(4, |n| n.get())
        })
        .clamp(1, cells.len().max(1));

    eprintln!(
        "characterization: {} cells × {FRAMES_PER_CELL} frames on {n_threads} threads",
        cells.len()
    );
    let started = Instant::now();

    // Work-stealing over cells; results keyed by position for deterministic output order.
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<Vec<SampleRow>>>> =
        Mutex::new(vec![None; cells.len()]);

    std::thread::scope(|s| {
        for _ in 0..n_threads {
            s.spawn(|| {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .build()
                    .expect("build worker runtime");
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= cells.len() {
                        break;
                    }
                    let rows = rt.block_on(run_cell(&cells[i]));
                    results.lock()[i] = Some(rows);
                    let d = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if d.is_multiple_of(100) || d == cells.len() {
                        eprintln!(
                            "  {d}/{} cells ({:.1} s elapsed)",
                            cells.len(),
                            started.elapsed().as_secs_f64()
                        );
                    }
                }
            });
        }
    });

    let results = results.into_inner();

    // Export.
    let dir = out_dir();
    std::fs::create_dir_all(&dir).expect("create TIER1_OUT dir");
    let suffix = if subset { ".subset" } else { "" };
    let jsonl_path = dir.join(format!("tier1_samples{suffix}.jsonl"));
    let csv_path = dir.join(format!("tier1_cells{suffix}.csv"));

    let mut jsonl = std::io::BufWriter::new(
        std::fs::File::create(&jsonl_path).expect("create samples jsonl"),
    );
    let mut csv = std::io::BufWriter::new(
        std::fs::File::create(&csv_path).expect("create cells csv"),
    );
    writeln!(csv, "{CELL_CSV_HEADER}").expect("write csv header");

    let mut all_rows: Vec<SampleRow> = Vec::with_capacity(cells.len() * FRAMES_PER_CELL);
    for (cell, rows) in cells.iter().zip(&results) {
        let rows = rows.as_ref().expect("every cell produced rows");
        assert_eq!(rows.len(), FRAMES_PER_CELL);
        for row in rows {
            serde_json::to_writer(&mut jsonl, row).expect("write jsonl row");
            jsonl.write_all(b"\n").expect("write jsonl newline");
        }
        writeln!(csv, "{}", cell_csv_line(cell, rows)).expect("write csv row");
        all_rows.extend(rows.iter().cloned());
    }
    drop((jsonl, csv));

    eprintln!(
        "characterization: wrote {} sample rows → {}",
        all_rows.len(),
        jsonl_path.display()
    );
    eprintln!("characterization: wrote cell aggregates → {}", csv_path.display());
    print_headline(&all_rows);
    eprintln!(
        "characterization: total {:.1} s",
        started.elapsed().as_secs_f64()
    );
}

/// Console sanity readout; paper numbers are recomputed from the exported files.
fn print_headline(rows: &[SampleRow]) {
    let gaze_errs = |f: &dyn Fn(&&SampleRow) -> bool| -> Vec<f64> {
        rows.iter()
            .filter(f)
            .filter_map(|r| r.gaze_err_deg)
            .collect()
    };

    let frontal_low = gaze_errs(&|r| {
        r.yaw_deg == 0.0 && r.pitch_deg == 0.0 && r.roll_deg == 0.0 && r.noise_sigma == 1.0
    });
    let oblique_noisy = gaze_errs(&|r| r.yaw_deg == 45.0 && r.noise_sigma == 20.0);
    let latencies: Vec<f64> = rows.iter().map(|r| r.latency_ms).collect();

    let frac = |pred: &dyn Fn(&&SampleRow) -> bool| -> (f64, usize) {
        let sub: Vec<&SampleRow> = rows.iter().filter(pred).collect();
        if sub.is_empty() {
            return (f64::NAN, 0);
        }
        (
            sub.iter().filter(|r| r.reg_ok).count() as f64 / sub.len() as f64,
            sub.len(),
        )
    };

    eprintln!("── headline ─────────────────────────────────────────────");
    if frontal_low.is_empty() {
        eprintln!("  gaze err (frontal, σ=1):  n/a in this subset (no frontal σ=1 cell)");
    } else {
        eprintln!(
            "  gaze err (frontal, σ=1):  mean {:.4}° over {} samples",
            mean(&frontal_low),
            frontal_low.len()
        );
    }
    eprintln!(
        "  gaze err (yaw 45°, σ=20): mean {:.4}° over {} samples",
        mean(&oblique_noisy),
        oblique_noisy.len()
    );
    eprintln!(
        "  latency: p50 {:.3} ms, p95 {:.3} ms, p99 {:.3} ms",
        percentile(&latencies, 50.0),
        percentile(&latencies, 95.0),
        percentile(&latencies, 99.0)
    );
    for (label, pred) in [
        ("yaw 45°", &(|r: &&SampleRow| r.yaw_deg == 45.0) as &dyn Fn(&&SampleRow) -> bool),
        ("pitch 30°", &|r: &&SampleRow| r.pitch_deg == 30.0),
        ("roll ±15°", &|r: &&SampleRow| r.roll_deg != 0.0),
        ("σ=20", &|r: &&SampleRow| r.noise_sigma == 20.0),
        ("4 markers", &|r: &&SampleRow| r.n_markers == 4),
        ("16 markers", &|r: &&SampleRow| r.n_markers == 16),
        ("all", &|_: &&SampleRow| true),
    ] {
        let (f, n) = frac(pred);
        eprintln!("  registration success ({label}): {f:.4} over {n} frames");
    }
}

// ── Fast local tests (not ignored, these gate CI) ────────

#[cfg(test)]
mod local_tests {
    use super::*;

    #[test]
    fn grid_is_2916_cells_with_unique_indices() {
        let cells = build_cells();
        assert_eq!(cells.len(), 2916);
        for (i, c) in cells.iter().enumerate() {
            assert_eq!(c.idx, i);
        }
    }

    #[test]
    fn pitch_only_rvec_lies_on_x_axis() {
        let cell = Cell {
            idx: 0,
            yaw_deg: 0.0,
            pitch_deg: 15.0,
            roll_deg: 0.0,
            n_markers: 4,
            noise_sigma: 1.0,
            gaze_idx: 4,
            gaze_uv: (0.5, 0.5),
        };
        let r = rot_to_rodrigues(&cell.rotation());
        assert!((r.x - 15.0_f64.to_radians()).abs() < 1e-12);
        assert!(r.y.abs() < 1e-12);
        assert!(r.z.abs() < 1e-12);
    }

    #[test]
    fn reproj_conversion_matches_hand_computation() {
        // 1 px at f = 800 px → atan(1/800) = 0.0716°.
        let deg = reproj_px_to_deg(1.0, 800.0);
        assert!((deg - 0.071_619).abs() < 1e-5, "{deg}");
    }

    #[test]
    fn gaze_error_is_zero_for_identical_points_and_grows_with_offset() {
        let r = Matrix3::identity();
        let t = Vector3::new(0.0, 0.0, 800.0);
        assert!(gaze_error_deg(&r, &t, (100.0, 50.0), (100.0, 50.0)) < 1e-12);
        // 7 mm offset at ~806 mm range ≈ atan(7/806) ≈ 0.50°.
        let e = gaze_error_deg(&r, &t, (0.0, 0.0), (7.0, 0.0));
        assert!((e - 0.497).abs() < 0.01, "{e}");
    }

    #[test]
    fn percentile_nearest_rank_endpoints() {
        let v = [5.0, 1.0, 3.0, 2.0, 4.0];
        assert_eq!(percentile(&v, 50.0), 3.0);
        assert_eq!(percentile(&v, 99.0), 5.0);
        assert_eq!(percentile(&v, 1.0), 1.0);
        assert!(percentile(&[], 50.0).is_nan());
    }

    #[test]
    fn frame_seeds_are_distinct_within_a_cell() {
        let cell_seed = 0xABCD_EF01_2345_6789;
        let seeds: std::collections::HashSet<u64> =
            (0..FRAMES_PER_CELL).map(|f| frame_seed(cell_seed, f)).collect();
        assert_eq!(seeds.len(), FRAMES_PER_CELL);
    }

    /// One full cell through the real pipeline: 30 rows, all registered on a benign frontal
    /// cell, sane latencies. Regression gate for this machinery (the sweep never runs in CI).
    #[tokio::test]
    async fn single_benign_cell_produces_thirty_registered_rows() {
        let cell = Cell {
            idx: 0,
            yaw_deg: 0.0,
            pitch_deg: 0.0,
            roll_deg: 0.0,
            n_markers: 4,
            noise_sigma: 1.0,
            gaze_idx: 4,
            gaze_uv: (0.5, 0.5),
        };
        let rows = run_cell(&cell).await;
        assert_eq!(rows.len(), FRAMES_PER_CELL);
        for r in &rows {
            assert!(r.reg_ok, "frontal σ=1 frame failed registration");
            assert!(r.gaze_ok, "frontal σ=1 sample failed projection");
            let e = r.gaze_err_deg.expect("projected sample carries error");
            assert!(e < 0.5, "gaze error {e:.4}° above the 0.5° tracker floor");
            assert!(
                r.latency_ms > 0.0 && r.latency_ms < 100.0,
                "implausible latency {} ms",
                r.latency_ms
            );
        }
    }
}
