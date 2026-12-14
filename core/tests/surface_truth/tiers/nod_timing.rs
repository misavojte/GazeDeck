//! Nod timing tier: which instant does a motion-blurred frame's pose describe?
//! The nodding step reads lag from head velocity, so a pose a few ms off its
//! stamp, only under blur, would read as lag.
//!
//! A camera nods sinusoidally; each 30 Hz frame averages sub-frames along the true
//! path across the exposure, stamped mid-exposure. Frames run in order through
//! `decode::live_registration_stage` (detector, then forward blur). Per provenance,
//! reports the time shift at which recovered poses best match truth, on the held
//! point's direction in the camera.
//!
//! `#[ignore]`d: a measurement, minutes in release.
//! `cargo test --release --test surface_truth nod_timing -- --ignored --nocapture`

use nalgebra::{Matrix3, Rotation3, Vector3};

use gazedeck_core::clock::DeviceTime;
use gazedeck_core::decode::live_registration_stage;
use gazedeck_core::surface::SurfaceSet;
use gazedeck_core::vision::DetectionConfig;

use crate::render;
use crate::scene::Scene;

const EXPOSURE_S: f64 = 0.017;
const SUB_FRAMES: usize = 9;
const FRAME_S: f64 = 1.0 / 30.0;

/// Surface-to-camera pose with the head turned (yaw, pitch) degrees about the camera centre.
fn pose_at(base: &Scene, yaw_deg: f64, pitch_deg: f64) -> (Matrix3<f64>, Vector3<f64>) {
    let head = Rotation3::from_euler_angles(pitch_deg.to_radians(), yaw_deg.to_radians(), 0.0).into_inner();
    let r0 = Rotation3::new(base.rvec).into_inner();
    (head * r0, head * base.tvec)
}

/// Held point direction in the camera, (horizontal, vertical) degrees.
fn direction(r: &Matrix3<f64>, t: &Vector3<f64>, p: &Vector3<f64>) -> [f64; 2] {
    let c = r * p + t;
    [c.x.atan2(c.z).to_degrees(), c.y.atan2(c.z).to_degrees()]
}

struct Nod {
    name: &'static str,
    amp_deg: f64,
    hz: f64,
}

fn head(n: &Nod, t: f64) -> (f64, f64) {
    let w = std::f64::consts::TAU * n.hz;
    (n.amp_deg * (w * t).sin(), 0.3 * n.amp_deg * (0.5 * w * t + 0.7).sin())
}

#[test]
#[ignore = "measurement: run with --release --ignored --nocapture"]
fn which_instant_a_blurred_pose_describes() {
    let nods = [
        Nod { name: "slow +-20 deg 0.5 Hz", amp_deg: 20.0, hz: 0.5 },
        Nod { name: "quick +-10 deg 1.4 Hz", amp_deg: 10.0, hz: 1.4 },
        Nod { name: "fast +-10 deg 2.0 Hz", amp_deg: 10.0, hz: 2.0 },
    ];
    let base = Scene { noise_sigma: 4.0, ..Scene::head_on(600.0, (0.5, 0.5)) };
    let hold = Vector3::new(base.surface.width_mm / 2.0, base.surface.height_mm / 2.0, 0.0);
    println!("\n| nod | provenance | frames | peak head deg/s | held-point error deg, at stamp p50 / p90 | best shift ms | error at best p50 |");
    println!("|---|---|---|---|---|---|---|");
    for n in &nods {
        let mut stage = live_registration_stage(&base.intrinsics, SurfaceSet::single(base.surface.clone()), DetectionConfig::default());
        // (stamp, recovered direction, class)
        let mut got: Vec<(f64, [f64; 2], &'static str)> = Vec::new();
        let mut refused = 0;
        let frames = (3.0 / FRAME_S) as usize;
        for i in 0..frames {
            let t = 0.5 + i as f64 * FRAME_S;
            let w = base.intrinsics.scene_camera_width_px as usize;
            let h = base.intrinsics.scene_camera_height_px as usize;
            let mut acc = vec![0.0_f64; w * h];
            for s in 0..SUB_FRAMES {
                let ts = t - 0.5 * EXPOSURE_S + EXPOSURE_S * (s as f64 + 0.5) / SUB_FRAMES as f64;
                let (yaw, pitch) = head(n, ts);
                let (r, tv) = pose_at(&base, yaw, pitch);
                let sub = Scene {
                    rvec: Rotation3::from_matrix(&r).scaled_axis(),
                    tvec: tv,
                    noise_sigma: base.noise_sigma,
                    rng_seed: base.rng_seed.wrapping_add((i * SUB_FRAMES + s) as u64),
                    ..Scene::head_on(600.0, (0.5, 0.5))
                };
                let img = render::scene(&sub);
                for (a, &v) in acc.iter_mut().zip(img.image.iter()) {
                    *a += f64::from(v);
                }
            }
            let gray: Vec<u8> = acc.iter().map(|a| (a / SUB_FRAMES as f64).round().clamp(0.0, 255.0) as u8).collect();
            let reg = stage.process_frame(&gray, w as u32, h as u32, DeviceTime(t), 7, Some(i as u64)).remove(0);
            let (Some(rv), Some(tv)) = (reg.rvec, reg.tvec) else {
                refused += 1;
                continue;
            };
            let class = if reg.forward_blurred {
                "forward blur"
            } else if stage.tracked_last_frame() {
                "one-tag lock"
            } else {
                "detector"
            };
            got.push((t, direction(&Rotation3::new(rv).into_inner(), &tv, &hold), class));
        }
        let peak = n.amp_deg * std::f64::consts::TAU * n.hz;
        for class in ["detector", "forward blur", "one-tag lock"] {
            let rows: Vec<&(f64, [f64; 2], &str)> = got.iter().filter(|g| g.2 == class).collect();
            if rows.len() < 5 {
                continue;
            }
            let err_at = |shift: f64| -> Vec<f64> {
                rows.iter()
                    .map(|(t, d, _)| {
                        let (yaw, pitch) = head(n, t + shift);
                        let (r, tv) = pose_at(&base, yaw, pitch);
                        let truth = direction(&r, &tv, &hold);
                        (d[0] - truth[0]).hypot(d[1] - truth[1])
                    })
                    .collect()
            };
            let pct = |mut v: Vec<f64>, p: f64| {
                v.sort_by(f64::total_cmp);
                v[((v.len() - 1) as f64 * p).round() as usize]
            };
            // Shift of least median error, 0.25 ms grid, +-25 ms.
            let (best, _) = (-100..=100)
                .map(|k| f64::from(k) * 0.00025)
                .map(|s| (s, pct(err_at(s), 0.5)))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap();
            println!(
                "| {} | {class} | {} | {peak:.0} | {:.3} / {:.3} | {:+.2} | {:.3} |",
                n.name,
                rows.len(),
                pct(err_at(0.0), 0.5),
                pct(err_at(0.0), 0.9),
                best * 1000.0,
                pct(err_at(best), 0.5)
            );
        }
        println!("| {} | refused | {refused} of {frames} | | | | |", n.name);
    }
}
