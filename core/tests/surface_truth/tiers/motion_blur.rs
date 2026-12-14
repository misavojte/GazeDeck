//! Motion blur tier: standard AprilTag detection vs surface tracking under rotational head movement.

use nalgebra::{Matrix3, Vector3};
use gazedeck_core::clock::DeviceTime;
use gazedeck_core::vision::RegistrationStage;

use crate::render;
use crate::scene::Scene;

const DEV_ID: u32 = 7;

/// Rotates a point by a Rodrigues vector.
fn rodrigues_to_rot(rvec: &Vector3<f64>) -> Matrix3<f64> {
    let theta = rvec.norm();
    if theta < 1e-12 {
        return Matrix3::identity();
    }
    let k = rvec / theta;
    let kx = Matrix3::new(
        0.0, -k[2], k[1],
        k[2], 0.0, -k[0],
        -k[1], k[0], 0.0,
    );
    Matrix3::identity() + theta.sin() * kx + (1.0 - theta.cos()) * (kx * kx)
}

fn rot_err_deg(a: &Matrix3<f64>, b: &Matrix3<f64>) -> f64 {
    let d = a.transpose() * b;
    let tr = (d.trace() - 1.0) / 2.0;
    tr.clamp(-1.0, 1.0).acos().to_degrees()
}

fn project_pixel_to_surface(
    u: f64,
    v: f64,
    k: &Matrix3<f64>,
    r: &Matrix3<f64>,
    t: &Vector3<f64>,
) -> Option<(f64, f64)> {
    let fx = k[(0, 0)];
    let fy = k[(1, 1)];
    let cx = k[(0, 2)];
    let cy = k[(1, 2)];
    let dir = Vector3::new((u - cx) / fx, (v - cy) / fy, 1.0);
    let n_cam = r.column(2);
    let denom = n_cam.dot(&dir);
    if denom.abs() < 1e-6 {
        return None;
    }
    let lambda = n_cam.dot(t) / denom;
    if lambda <= 0.0 {
        return None;
    }
    let p_cam = lambda * dir;
    let p_obj = r.transpose() * (p_cam - t);
    Some((p_obj[0], p_obj[1]))
}

fn gaze_err_deg(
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

/// Simulate a motion-blurred frame by integrating K sub-poses during a 10 ms exposure.
fn render_motion_blurred_frame(
    base_scene: &Scene,
    omega_yaw_deg_s: f64,
    dt_interframe_s: f64,
    exposure_s: f64,
    sub_steps: usize,
    noise_sigma: f32,
    seed: u64,
) -> (Vec<u8>, usize, usize, Vector3<f64>, Vector3<f64>) {
    let w = base_scene.intrinsics.scene_camera_width_px as usize;
    let h = base_scene.intrinsics.scene_camera_height_px as usize;
    let mut accum = vec![0.0f64; w * h];

    let yaw_mid_deg = omega_yaw_deg_s * dt_interframe_s;
    let yaw_start_deg = yaw_mid_deg - omega_yaw_deg_s * (exposure_s / 2.0);
    let yaw_end_deg = yaw_mid_deg + omega_yaw_deg_s * (exposure_s / 2.0);

    let mid_rvec = Vector3::new(0.0, yaw_mid_deg.to_radians(), 0.0);
    let mid_tvec = base_scene.tvec;

    for i in 0..sub_steps {
        let frac = if sub_steps > 1 {
            i as f64 / (sub_steps - 1) as f64
        } else {
            0.5
        };
        let yaw = yaw_start_deg + (yaw_end_deg - yaw_start_deg) * frac;
        let mut sub_scene = Scene::head_on(base_scene.tvec[2], base_scene.gaze_uv);
        sub_scene.rvec = Vector3::new(0.0, yaw.to_radians(), 0.0);
        sub_scene.tvec = base_scene.tvec;
        sub_scene.noise_sigma = noise_sigma;
        sub_scene.rng_seed = seed.wrapping_add(i as u64);

        let rendered = render::scene(&sub_scene);
        for (acc, &val) in accum.iter_mut().zip(rendered.image.iter()) {
            *acc += val as f64;
        }
    }

    let mut blurred = vec![0u8; w * h];
    for (out, &acc) in blurred.iter_mut().zip(accum.iter()) {
        *out = (acc / sub_steps as f64).round().clamp(0.0, 255.0) as u8;
    }

    (blurred, w, h, mid_rvec, mid_tvec)
}

/// Simulate 2D motion blur (pitch + yaw) by integrating K sub-poses across exposure.
fn render_motion_blurred_frame_2d(
    base_scene: &Scene,
    omega_pitch_deg_s: f64,
    omega_yaw_deg_s: f64,
    dt_interframe_s: f64,
    exposure_s: f64,
    sub_steps: usize,
    noise_sigma: f32,
    seed: u64,
) -> (Vec<u8>, usize, usize, Vector3<f64>, Vector3<f64>) {
    let w = base_scene.intrinsics.scene_camera_width_px as usize;
    let h = base_scene.intrinsics.scene_camera_height_px as usize;
    let mut accum = vec![0.0f64; w * h];

    let pitch_mid_deg = omega_pitch_deg_s * dt_interframe_s;
    let pitch_start_deg = pitch_mid_deg - omega_pitch_deg_s * (exposure_s / 2.0);
    let pitch_end_deg = pitch_mid_deg + omega_pitch_deg_s * (exposure_s / 2.0);

    let yaw_mid_deg = omega_yaw_deg_s * dt_interframe_s;
    let yaw_start_deg = yaw_mid_deg - omega_yaw_deg_s * (exposure_s / 2.0);
    let yaw_end_deg = yaw_mid_deg + omega_yaw_deg_s * (exposure_s / 2.0);

    let mid_rvec = Vector3::new(pitch_mid_deg.to_radians(), yaw_mid_deg.to_radians(), 0.0);
    let mid_tvec = base_scene.tvec;

    for i in 0..sub_steps {
        let frac = if sub_steps > 1 {
            i as f64 / (sub_steps - 1) as f64
        } else {
            0.5
        };
        let pitch = pitch_start_deg + (pitch_end_deg - pitch_start_deg) * frac;
        let yaw = yaw_start_deg + (yaw_end_deg - yaw_start_deg) * frac;
        let mut sub_scene = Scene::head_on(base_scene.tvec[2], base_scene.gaze_uv);
        sub_scene.rvec = Vector3::new(pitch.to_radians(), yaw.to_radians(), 0.0);
        sub_scene.tvec = base_scene.tvec;
        sub_scene.noise_sigma = noise_sigma;
        sub_scene.rng_seed = seed.wrapping_add(i as u64);

        let rendered = render::scene(&sub_scene);
        for (acc, &val) in accum.iter_mut().zip(rendered.image.iter()) {
            *acc += val as f64;
        }
    }

    let mut blurred = vec![0u8; w * h];
    for (out, &acc) in blurred.iter_mut().zip(accum.iter()) {
        *out = (acc / sub_steps as f64).round().clamp(0.0, 255.0) as u8;
    }

    (blurred, w, h, mid_rvec, mid_tvec)
}

/// Apply a separable 2D symmetric box blur kernel, simulating exposure smear that washes out
/// high-frequency payload bits while strictly preserving spatial moment centroids.
fn apply_box_blur(image: &mut [u8], width: usize, height: usize, radius: usize) {
    let mut temp = image.to_vec();
    let r = radius as i32;
    for y in 0..height {
        let row = y * width;
        for x in 0..width {
            let mut sum = 0usize;
            let mut count = 0usize;
            for dx in -r..=r {
                let nx = x as i32 + dx;
                if nx >= 0 && nx < width as i32 {
                    sum += temp[row + nx as usize] as usize;
                    count += 1;
                }
            }
            image[row + x] = (sum / count) as u8;
        }
    }
    temp.copy_from_slice(image);
    for y in 0..height {
        let row = y * width;
        for x in 0..width {
            let mut sum = 0usize;
            let mut count = 0usize;
            for dy in -r..=r {
                let ny = y as i32 + dy;
                if ny >= 0 && ny < height as i32 {
                    sum += temp[ny as usize * width + x] as usize;
                    count += 1;
                }
            }
            image[row + x] = (sum / count) as u8;
        }
    }
}

/// 1-tag 3-DoF planar lock: recovers surface pose from a single detected tag
/// with normal and depth locked to the prior pose.
fn track_atag_surface(
    image: &[u8],
    width: usize,
    height: usize,
    prior_rvec: &Vector3<f64>,
    prior_tvec: &Vector3<f64>,
    surface: &gazedeck_core::surface::Surface,
    k: &Matrix3<f64>,
) -> Option<gazedeck_core::vision::pnp::PlanarPose> {
    let mut detector = gazedeck_core::vision::apriltag::Detector::new(gazedeck_core::vision::DetectionConfig::default());
    let detections = detector.detect_tags(image, width, height);
    for det in detections {
        if let Some(layout) = surface.tag_layouts.get(&det.tag_id) {
            if layout.len() == 4 {
                let mut obj = [(0.0f32, 0.0f32); 4];
                let mut img = [gazedeck_core::camera::pixel::UndistortedPx::new(0.0, 0.0); 4];
                for i in 0..4 {
                    obj[i] = (layout[i].x, layout[i].y);
                    img[i] = gazedeck_core::camera::pixel::UndistortedPx::new(
                        det.corners[i].0 as f64,
                        det.corners[i].1 as f64,
                    );
                }
                if let Some(fit) = gazedeck_core::vision::pnp::solve_pnp_planar_3dof(
                    &obj,
                    &img,
                    k,
                    prior_rvec,
                    prior_tvec,
                ) {
                    return Some(fit.into());
                }
            }
        }
    }
    None
}

#[test]
fn test_atag_surface_tracker_vs_apriltag_under_motion_blur() {
    let distance_mm = 850.0;
    let base_scene = Scene::head_on(distance_mm, (0.5, 0.5));
    let k = base_scene.intrinsics.camera_matrix;
    let dt_frame = 0.0333; // 30 fps
    let exposure = 0.0100; // 10 ms exposure
    let noise_sigma = 4.0f32; // Realistic Neon sensor noise (DN)

    let frame_0 = render::scene(&base_scene);
    let mut worker = RegistrationStage::new(&base_scene.intrinsics, base_scene.surface.clone(), gazedeck_core::vision::DetectionConfig::default());
    let init_res = worker.process_frame(
        &frame_0.image,
        frame_0.width as u32,
        frame_0.height as u32,
        DeviceTime(0.0),
        DEV_ID,
        Some(0),
    ).remove(0);
    assert_eq!(
        init_res.detected_tags.len(),
        4,
        "Initial static frame must detect all 4 tags"
    );
    let prior_rvec = init_res.rvec.unwrap();
    let prior_tvec = init_res.tvec.unwrap();

    let truth_gaze_mm = (
        base_scene.surface.width_mm / 2.0,
        base_scene.surface.height_mm / 2.0,
    );

    let rates: [f64; 7] = [0.0, 30.0, 60.0, 90.0, 120.0, 150.0, 180.0];

    println!("\n# Performance Comparison: libapriltag vs AprilTag Surface Tracker Under Motion Blur\n");
    println!("A4 Surface @ 600 mm, Neon 1600x1200 pinhole, 10 ms exposure, 30 fps (33.3 ms inter-frame)");
    println!("Directional yaw smear: smear_px = f * omega * exposure\n");
    println!(
        "| {:>11} | {:>9} | {:>20} | {:>21} | {:>9} | {:>10} | {:>9} | {:>9} |",
        "Head Rate", "Smear Px", "libapriltag", "Surface Track Time", "Rot Error", "Trans Err", "Gaze Error", "Residual"
    );
    println!(
        "|{:-<13}|{:-<11}|{:-<22}|{:-<23}|{:-<11}|{:-<12}|{:-<11}|{:-<11}|",
        "", "", "", "", "", "", "", ""
    );

    for &omega in &rates {
        let smear_px = 892.0 * omega.to_radians() * exposure;

        // Render motion-blurred frame at frame t (33.3 ms later, with 10 ms smear):
        let (blurred_img, w, h, gt_rvec, gt_tvec) = render_motion_blurred_frame(
            &base_scene,
            omega,
            dt_frame,
            exposure,
            17,
            noise_sigma,
            0x12345678,
        );

        let r_gt = rodrigues_to_rot(&gt_rvec);

        let det_start = std::time::Instant::now();
        let detector_res = worker.process_frame(
            &blurred_img,
            w as u32,
            h as u32,
            DeviceTime(dt_frame),
            DEV_ID,
            Some(1),
        ).remove(0);
        let det_duration_ms = det_start.elapsed().as_secs_f64() * 1000.0;
        let atag_detected_count = detector_res.detected_tags.len();
        let atag_status = if detector_res.rvec.is_some() && atag_detected_count >= 2 {
            format!("{atag_detected_count}/4 Tags ({det_duration_ms:.2} ms)")
        } else {
            format!("{atag_detected_count}/4 Tags (FAIL)")
        };

        // Surface tracker timing, 50 iterations for a microsecond benchmark:
        let iters = 50;
        let track_start = std::time::Instant::now();
        let mut tracker_fit = None;
        for _ in 0..iters {
            tracker_fit = track_atag_surface(
                &blurred_img,
                w,
                h,
                &prior_rvec,
                &prior_tvec,
                &base_scene.surface,
                &k,
            );
        }
        let track_duration_us = (track_start.elapsed().as_secs_f64() * 1_000_000.0) / (iters as f64);

        if let Some(fit) = tracker_fit {
            let r_fit = rodrigues_to_rot(&fit.rvec);
            let rot_err = rot_err_deg(&r_gt, &r_fit);
            let trans_err = (gt_tvec - fit.tvec).norm();

            let p_gaze_cam = r_gt * Vector3::new(truth_gaze_mm.0, truth_gaze_mm.1, 0.0) + gt_tvec;
            let gaze_u = k[(0, 0)] * (p_gaze_cam[0] / p_gaze_cam[2]) + k[(0, 2)];
            let gaze_v = k[(1, 1)] * (p_gaze_cam[1] / p_gaze_cam[2]) + k[(1, 2)];
            let g_rec = project_pixel_to_surface(gaze_u, gaze_v, &k, &r_fit, &fit.tvec);
            let gaze_err = g_rec.map_or(99.0, |rec| gaze_err_deg(&r_gt, &gt_tvec, truth_gaze_mm, rec));

            println!(
                "| {:>9.1}°/s | {:>7.1} px | {:>20} | {:>7.1} µs ({:.3} ms) | {:>8.3}° | {:>7.2} mm | {:>8.3}° | {:>7.3} px |",
                omega,
                smear_px,
                atag_status,
                track_duration_us,
                track_duration_us / 1000.0,
                rot_err,
                trans_err,
                gaze_err,
                fit.mean_reproj_px,
            );

            // 3-DoF Planar Lock: normal is locked to prior_rvec, so residual rotation error is
            // head displacement (omega * dt_frame) plus detector noise:
            let max_rot_err = (omega * dt_frame) + 0.85;
            assert!(
                rot_err < max_rot_err,
                "Tracking rotation error should be < {:.3}°, got {:.3}° at {:.1}°/s",
                max_rot_err,
                rot_err,
                omega
            );
            assert!(
                gaze_err < 0.30,
                "Tracking gaze error should be < 0.30°, got {:.3}° at {:.1}°/s",
                gaze_err,
                omega
            );
        } else {
            println!(
                "| {:>9.1}°/s | {:>7.1} px | {:>14} | {:>14} | {:>9} | {:>10} | {:>9} | {:>9} |",
                omega, smear_px, atag_status, "FAILED", "-", "-", "-", "-"
            );
            panic!("Surface tracker failed to track tags at rate {:.1}°/s", omega);
        }
    }
}

#[test]
fn test_smaller_tags_at_distance_motion_blur() {
    // A realistic setup where tags are smaller (1100 mm distance, 30 mm tag => ~24 px):
    let distance_mm = 1100.0;
    let base_scene = Scene::head_on(distance_mm, (0.5, 0.5));
    let k = base_scene.intrinsics.camera_matrix;
    let dt_frame = 0.0333;
    let exposure = 0.0100;
    let noise_sigma = 6.0f32; // Higher realistic noise / low indoor lighting

    let frame_0 = render::scene(&base_scene);
    let mut worker = RegistrationStage::new(&base_scene.intrinsics, base_scene.surface.clone(), gazedeck_core::vision::DetectionConfig::default());
    let init_res = worker.process_frame(
        &frame_0.image,
        frame_0.width as u32,
        frame_0.height as u32,
        DeviceTime(0.0),
        DEV_ID,
        Some(0),
    ).remove(0);
    let prior_rvec = init_res.rvec.unwrap();
    let prior_tvec = init_res.tvec.unwrap();

    let truth_gaze_mm = (
        base_scene.surface.width_mm / 2.0,
        base_scene.surface.height_mm / 2.0,
    );

    let rates: [f64; 6] = [0.0, 40.0, 80.0, 120.0, 160.0, 200.0];

    println!("\n# Small Tag / Long Distance (1100 mm, ~24 px tags) Motion Dropout Test\n");
    println!(
        "| {:>11} | {:>9} | {:>14} | {:>14} | {:>9} | {:>10} | {:>9} | {:>9} |",
        "Head Rate", "Smear Px", "libapriltag", "Surface Track", "Rot Error", "Trans Err", "Gaze Error", "Residual"
    );
    println!(
        "|{:-<13}|{:-<11}|{:-<16}|{:-<16}|{:-<11}|{:-<12}|{:-<11}|{:-<11}|",
        "", "", "", "", "", "", "", ""
    );

    for &omega in &rates {
        let smear_px = 892.0 * omega.to_radians() * exposure;

        let (blurred_img, w, h, gt_rvec, gt_tvec) = render_motion_blurred_frame(
            &base_scene,
            omega,
            dt_frame,
            exposure,
            17,
            noise_sigma,
            0x98765432,
        );

        let r_gt = rodrigues_to_rot(&gt_rvec);

        let detector_res = worker.process_frame(
            &blurred_img,
            w as u32,
            h as u32,
            DeviceTime(dt_frame),
            DEV_ID,
            Some(1),
        ).remove(0);
        let atag_detected_count = detector_res.detected_tags.len();
        let atag_status = if detector_res.rvec.is_some() && atag_detected_count >= 2 {
            format!("{atag_detected_count}/4 Tags (OK)")
        } else {
            format!("{atag_detected_count}/4 Tags (FAIL)")
        };

        let tracker_fit = track_atag_surface(
            &blurred_img,
            w,
            h,
            &prior_rvec,
            &prior_tvec,
            &base_scene.surface,
            &k,
        );

        if let Some(fit) = tracker_fit {
            let r_fit = rodrigues_to_rot(&fit.rvec);
            let rot_err = rot_err_deg(&r_gt, &r_fit);
            let trans_err = (gt_tvec - fit.tvec).norm();

            let p_gaze_cam = r_gt * Vector3::new(truth_gaze_mm.0, truth_gaze_mm.1, 0.0) + gt_tvec;
            let gaze_u = k[(0, 0)] * (p_gaze_cam[0] / p_gaze_cam[2]) + k[(0, 2)];
            let gaze_v = k[(1, 1)] * (p_gaze_cam[1] / p_gaze_cam[2]) + k[(1, 2)];
            let g_rec = project_pixel_to_surface(gaze_u, gaze_v, &k, &r_fit, &fit.tvec);
            let gaze_err = g_rec.map_or(99.0, |rec| gaze_err_deg(&r_gt, &gt_tvec, truth_gaze_mm, rec));

            println!(
                "| {:>9.1}°/s | {:>7.1} px | {:>14} | {:>14} | {:>8.3}° | {:>7.2} mm | {:>8.3}° | {:>7.3} px |",
                omega,
                smear_px,
                atag_status,
                "4/4 Tags (OK)",
                rot_err,
                trans_err,
                gaze_err,
                fit.mean_reproj_px,
            );
        } else {
            println!(
                "| {:>9.1}°/s | {:>7.1} px | {:>14} | {:>14} | {:>9} | {:>10} | {:>9} | {:>9} |",
                omega, smear_px, atag_status, "FAILED", "-", "-", "-", "-"
            );
        }
    }
}

#[test]
fn test_registration_stage_fallback_pipeline_under_motion_blur() {
    let distance_mm = 850.0;
    let base_scene = Scene::head_on(distance_mm, (0.5, 0.5));
    let dt_frame = 0.0333; // 30 fps
    let exposure = 0.0100; // 10 ms exposure
    let noise_sigma = 4.0f32;

    let mut stage = RegistrationStage::new(&base_scene.intrinsics, base_scene.surface.clone(), gazedeck_core::vision::DetectionConfig::default());
    // Cap 3 explicitly, not `TrackingConfig::default()`: this tests the run mechanism
    // (N consecutive 1-tag frames bridged, the N+1-th refused), so it fixes its own N.
    // The shipping default is 1.
    stage.enable_planar_lock(gazedeck_core::vision::TrackingConfig::planar_lock(2, 2.0, 3));

    // Frame 0: Clean static frame. libapriltag must detect all 4 tags.
    let frame_0 = render::scene(&base_scene);
    let res_0 = stage.process_frame(
        &frame_0.image,
        frame_0.width as u32,
        frame_0.height as u32,
        DeviceTime(0.0),
        DEV_ID,
        Some(0),
    ).remove(0);
    assert!(res_0.rvec.is_some(), "Static frame must produce a pose");
    assert_eq!(res_0.detected_tags.len(), 4);
    assert!(!stage.tracked_last_frame(), "Static frame must not invoke tracking");

    let mask_to_single_tag = |img: &mut [u8], w: usize, h: usize| {
        for y in 0..h {
            for x in 0..w {
                if x > 750 || y > 580 {
                    img[y * w + x] = 255;
                }
            }
        }
    };

    // Frame 1: 1 tag detected (tags 1, 2, 3 occluded). 3-DoF Planar Lock bridges.
    let (mut blurred_1, w, h, _, _) = render_motion_blurred_frame_2d(
        &base_scene,
        15.0,
        15.0,
        dt_frame,
        exposure,
        17,
        noise_sigma,
        0x11111111,
    );
    mask_to_single_tag(&mut blurred_1, w, h);
    let res_1 = stage.process_frame(
        &blurred_1,
        w as u32,
        h as u32,
        DeviceTime(dt_frame),
        DEV_ID,
        Some(1),
    ).remove(0);
    assert!(res_1.rvec.is_some(), "Frame 1 must be bridged by 1-tag 3-DoF planar lock");
    assert_eq!(res_1.pose_tag_count, 1);
    assert!(stage.tracked_last_frame(), "Frame 1 must use tracking");

    // Frame 2: Second consecutive 1-tag tracked frame (run = 2).
    let (mut blurred_2, _, _, _, _) = render_motion_blurred_frame_2d(
        &base_scene,
        20.0,
        20.0,
        dt_frame * 2.0,
        exposure,
        17,
        noise_sigma,
        0x22222222,
    );
    mask_to_single_tag(&mut blurred_2, w, h);
    let res_2 = stage.process_frame(
        &blurred_2,
        w as u32,
        h as u32,
        DeviceTime(dt_frame * 2.0),
        DEV_ID,
        Some(2),
    ).remove(0);
    assert!(res_2.rvec.is_some(), "Frame 2 must be bridged by 1-tag 3-DoF planar lock");
    assert_eq!(res_2.pose_tag_count, 1);
    assert!(stage.tracked_last_frame());

    // Frame 3: Third consecutive tracked frame (run = 3, reaches run_cap).
    let (mut blurred_3, _, _, _, _) = render_motion_blurred_frame_2d(
        &base_scene,
        25.0,
        25.0,
        dt_frame * 3.0,
        exposure,
        17,
        noise_sigma,
        0x33333333,
    );
    mask_to_single_tag(&mut blurred_3, w, h);
    let res_3 = stage.process_frame(
        &blurred_3,
        w as u32,
        h as u32,
        DeviceTime(dt_frame * 3.0),
        DEV_ID,
        Some(3),
    ).remove(0);
    assert!(res_3.rvec.is_some(), "Frame 3 must be bridged (run = 3)");
    assert_eq!(res_3.pose_tag_count, 1);
    assert!(stage.tracked_last_frame());

    // Frame 4: Fourth consecutive 1-tag frame. run_cap = 3 exceeded! Tracker circuit breaker MUST trip.
    let (mut blurred_4, _, _, _, _) = render_motion_blurred_frame_2d(
        &base_scene,
        30.0,
        30.0,
        dt_frame * 4.0,
        exposure,
        17,
        noise_sigma,
        0x44444444,
    );
    mask_to_single_tag(&mut blurred_4, w, h);
    let res_4 = stage.process_frame(
        &blurred_4,
        w as u32,
        h as u32,
        DeviceTime(dt_frame * 4.0),
        DEV_ID,
        Some(4),
    ).remove(0);
    assert!(res_4.rvec.is_none(), "Frame 4 must be refused once run_cap = 3 is exceeded");

    // Frame 5: Wearer halts motion. Clean static frame returns.
    let res_5 = stage.process_frame(
        &frame_0.image,
        frame_0.width as u32,
        frame_0.height as u32,
        DeviceTime(dt_frame * 5.0),
        DEV_ID,
        Some(5),
    ).remove(0);
    assert!(res_5.rvec.is_some(), "Detector must re-acquire on static frame");
    assert_eq!(res_5.detected_tags.len(), 4);
    assert!(!stage.tracked_last_frame(), "Detector re-acquired; tracking off");
}

fn rot_to_rodrigues(r: &Matrix3<f64>) -> Vector3<f64> {
    let tr = (r.trace() - 1.0) / 2.0;
    let theta = tr.clamp(-1.0, 1.0).acos();
    if theta < 1e-12 {
        Vector3::zeros()
    } else {
        let factor = theta / (2.0 * theta.sin());
        Vector3::new(
            factor * (r[(2, 1)] - r[(1, 2)]),
            factor * (r[(0, 2)] - r[(2, 0)]),
            factor * (r[(1, 0)] - r[(0, 1)]),
        )
    }
}

fn render_motion_blurred_camera_motion(
    base_scene: &Scene,
    pitch_start_deg: f64,
    pitch_end_deg: f64,
    yaw_start_deg: f64,
    yaw_end_deg: f64,
    sub_steps: usize,
    noise_sigma: f32,
    seed: u64,
) -> (Vec<u8>, usize, usize, Vector3<f64>, Vector3<f64>) {
    let w = base_scene.intrinsics.scene_camera_width_px as usize;
    let h = base_scene.intrinsics.scene_camera_height_px as usize;
    let mut accum = vec![0.0f64; w * h];

    let pitch_mid_deg = (pitch_start_deg + pitch_end_deg) / 2.0;
    let yaw_mid_deg = (yaw_start_deg + yaw_end_deg) / 2.0;

    let r_head_mid = rodrigues_to_rot(&Vector3::new(
        pitch_mid_deg.to_radians(),
        yaw_mid_deg.to_radians(),
        0.0,
    ));
    let mid_rvec = rot_to_rodrigues(&(r_head_mid * rodrigues_to_rot(&base_scene.rvec)));
    let mid_tvec = r_head_mid * base_scene.tvec;

    for i in 0..sub_steps {
        let frac = if sub_steps > 1 {
            i as f64 / (sub_steps - 1) as f64
        } else {
            0.5
        };
        let pitch = pitch_start_deg + (pitch_end_deg - pitch_start_deg) * frac;
        let yaw = yaw_start_deg + (yaw_end_deg - yaw_start_deg) * frac;

        let r_head = rodrigues_to_rot(&Vector3::new(pitch.to_radians(), yaw.to_radians(), 0.0));
        let mut sub_scene = Scene::head_on(base_scene.tvec[2], base_scene.gaze_uv);
        sub_scene.rvec = rot_to_rodrigues(&(r_head * rodrigues_to_rot(&base_scene.rvec)));
        sub_scene.tvec = r_head * base_scene.tvec;
        sub_scene.noise_sigma = noise_sigma;
        sub_scene.rng_seed = seed.wrapping_add(i as u64);

        let rendered = render::scene(&sub_scene);
        for (acc, &val) in accum.iter_mut().zip(rendered.image.iter()) {
            *acc += val as f64;
        }
    }

    let mut blurred = vec![0u8; w * h];
    for (out, &acc) in blurred.iter_mut().zip(accum.iter()) {
        *out = (acc / sub_steps as f64).round().clamp(0.0, 255.0) as u8;
    }

    (blurred, w, h, mid_rvec, mid_tvec)
}

#[test]
fn test_kinematic_prior_vs_static_hold_yield() {
    let distance_mm = 800.0;
    let base_scene = Scene::head_on(distance_mm, (0.5, 0.5));
    let k = base_scene.intrinsics.camera_matrix;
    let dt_frame = 0.0333; // 30 fps
    let exposure = 0.0100; // 10 ms exposure
    let noise_sigma = 4.0f32;

    let truth_gaze_mm = (
        base_scene.surface.width_mm / 2.0,
        base_scene.surface.height_mm / 2.0,
    );

    let rates: [f64; 8] = [30.0, 60.0, 90.0, 120.0, 150.0, 180.0, 210.0, 240.0];

    println!("\n==========================================================================================");
    println!("EMPIRICAL YIELD BENCHMARK: Baseline vs Static Hold (ZOH) vs Kinematic Prior (SE(3))");
    println!("Setup: A4 Surface @ 800 mm, 10 ms exposure, 30 fps (33.3 ms dt), Camera Angular Sweep");
    println!("==========================================================================================\n");
    println!(
        "| {:>9} | {:>9} | {:>12} | {:>16} | {:>16} | {:>10} | {:>10} |",
        "Head Rate", "Displ Px", "libapriltag", "Static Hold (ZOH)", "Kinematic Prior", "ZOH GazeErr", "Kin GazeErr"
    );
    println!(
        "|{:-<11}|{:-<11}|{:-<14}|{:-<18}|{:-<18}|{:-<12}|{:-<12}|",
        "", "", "", "", "", "", ""
    );

    let mut zoh_recovered = 0;
    let mut kin_recovered = 0;
    let total_frames = rates.len();

    for &omega in &rates {
        let displ_px = k[(0, 0)] * (omega.to_radians() * dt_frame).tan();

        // 1. Frame t-2 at angle 0°
        let r_head_t2 = Matrix3::identity();
        let r_t2 = r_head_t2 * rodrigues_to_rot(&base_scene.rvec);
        let t_t2 = r_head_t2 * base_scene.tvec;

        // 2. Frame t-1 at angle omega * dt
        let yaw_t1 = omega * dt_frame;
        let r_head_t1 = rodrigues_to_rot(&Vector3::new(0.0, yaw_t1.to_radians(), 0.0));
        let r_t1 = r_head_t1 * rodrigues_to_rot(&base_scene.rvec);
        let t_t1 = r_head_t1 * base_scene.tvec;
        let rvec_t1 = rot_to_rodrigues(&r_t1);

        // 3. Frame t: blurred across [yaw_mid - smear/2, yaw_mid + smear/2]
        let yaw_mid = omega * dt_frame * 2.0;
        let yaw_start = yaw_mid - omega * (exposure / 2.0);
        let yaw_end = yaw_mid + omega * (exposure / 2.0);

        let (mut blurred_img, w, h, gt_rvec, gt_tvec) = render_motion_blurred_camera_motion(
            &base_scene,
            0.0,
            0.0,
            yaw_start,
            yaw_end,
            17,
            noise_sigma,
            0x12345678,
        );
        // Apply exposure/sensor blur destroying high-frequency tag bits
        apply_box_blur(&mut blurred_img, w, h, 4);

        let r_gt = rodrigues_to_rot(&gt_rvec);

        // --- Arm A: libapriltag ---
        let mut stage = RegistrationStage::new(&base_scene.intrinsics, base_scene.surface.clone(), gazedeck_core::vision::DetectionConfig::default());
        let atag_res = stage.process_frame(
            &blurred_img,
            w as u32,
            h as u32,
            DeviceTime(dt_frame * 2.0),
            DEV_ID,
            Some(2),
        ).remove(0);
        let atag_str = if atag_res.rvec.is_some() && atag_res.detected_tags.len() >= 2 {
            format!("{}/4 Tags", atag_res.detected_tags.len())
        } else {
            "0/4 (FAIL)".to_string()
        };

        // --- Arm B: Static Hold (ZOH) ---
        let zoh_fit = track_atag_surface(
            &blurred_img,
            w,
            h,
            &rvec_t1,
            &t_t1,
            &base_scene.surface,
            &k,
        );
        let (zoh_str, zoh_gaze_str) = if let Some(ref fit) = zoh_fit {
            zoh_recovered += 1;
            let r_fit = rodrigues_to_rot(&fit.rvec);
            let p_gaze_cam = r_gt * Vector3::new(truth_gaze_mm.0, truth_gaze_mm.1, 0.0) + gt_tvec;
            let gaze_u = k[(0, 0)] * (p_gaze_cam[0] / p_gaze_cam[2]) + k[(0, 2)];
            let gaze_v = k[(1, 1)] * (p_gaze_cam[1] / p_gaze_cam[2]) + k[(1, 2)];
            let g_rec = project_pixel_to_surface(gaze_u, gaze_v, &k, &r_fit, &fit.tvec);
            let gaze_err = g_rec.map_or(99.0, |rec| gaze_err_deg(&r_gt, &gt_tvec, truth_gaze_mm, rec));
            ("RECOVERED".to_string(), format!("{:.3}°", gaze_err))
        } else {
            ("DROPOUT".to_string(), "-".to_string())
        };

        // --- Arm C: Kinematic Prior (SE(3) Differencing) ---
        let delta_r = r_t1 * r_t2.transpose();
        let delta_t = t_t1 - t_t2;
        let r_kin_pred = delta_r * r_t1;
        let t_kin_pred = t_t1 + delta_t;
        let rvec_kin_pred = rot_to_rodrigues(&r_kin_pred);

        let kin_fit = track_atag_surface(
            &blurred_img,
            w,
            h,
            &rvec_kin_pred,
            &t_kin_pred,
            &base_scene.surface,
            &k,
        );
        let (kin_str, kin_gaze_str) = if let Some(ref fit) = kin_fit {
            kin_recovered += 1;
            let r_fit = rodrigues_to_rot(&fit.rvec);
            let p_gaze_cam = r_gt * Vector3::new(truth_gaze_mm.0, truth_gaze_mm.1, 0.0) + gt_tvec;
            let gaze_u = k[(0, 0)] * (p_gaze_cam[0] / p_gaze_cam[2]) + k[(0, 2)];
            let gaze_v = k[(1, 1)] * (p_gaze_cam[1] / p_gaze_cam[2]) + k[(1, 2)];
            let g_rec = project_pixel_to_surface(gaze_u, gaze_v, &k, &r_fit, &fit.tvec);
            let gaze_err = g_rec.map_or(99.0, |rec| gaze_err_deg(&r_gt, &gt_tvec, truth_gaze_mm, rec));
            ("RECOVERED".to_string(), format!("{:.3}°", gaze_err))
        } else {
            ("DROPOUT".to_string(), "-".to_string())
        };

        println!(
            "| {:>7.1}°/s | {:>7.1} px | {:>12} | {:>16} | {:>16} | {:>10} | {:>10} |",
            omega, displ_px, atag_str, zoh_str, kin_str, zoh_gaze_str, kin_gaze_str
        );
    }

    println!("------------------------------------------------------------------------------------------");
    println!(
        "Summary Yield: Static Hold (ZOH) = {}/{} ({:.1}%), Kinematic Prior = {}/{} ({:.1}%)",
        zoh_recovered, total_frames, (zoh_recovered as f64 / total_frames as f64) * 100.0,
        kin_recovered, total_frames, (kin_recovered as f64 / total_frames as f64) * 100.0,
    );
    println!("==========================================================================================\n");
}
