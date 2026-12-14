/// Surface registration: one scene frame in, each surface's pose out.
///
/// Pipeline: detect `AprilTags`, undistort corners, planar `PnP`, project the surface back into the frame's pixels (overlay).
/// Runs at video rate (~30 Hz); `SceneRegistration` feeds `ProjectionStage::update_spatial_truth`. Buffers are pre-allocated and reused: no per-frame heap allocation.
use std::time::Instant;
use crate::clock::DeviceTime;

use crate::camera::{CalibrationData, DistortionModel};
use crate::surface::SurfaceSet;
use crate::vision::{DetectedTag, DetectionConfig, FrameTiming, SceneRegistration};
use crate::vision::surface_track::SurfaceTrack;
pub use crate::vision::tracking_config::{TrackingConfig, TrackingMethod};
use crate::vision::apriltag::Detector;
use crate::vision::forward_blur::{ForwardBlur, Solved};
use crate::vision::hypothesis::{quad_area2, solve_best_hypothesis};
use crate::vision::pnp::{solve_pnp_planar_3dof, solve_pnp_planar_fit, PlanarPose};
use crate::camera::pixel::{RawPx, UndistortedPx};
use crate::camera::lens::undistort_points_into;
use crate::vision::calibration_mismatch::CalibrationMismatch;

/// Cap on `PnP` solves per frame for repeated layout tag IDs. 16 covers four doubled IDs or three tripled; past that a whole second copy of the surface is in view, which no residual can disambiguate, so the reduction pins each group to its nearest candidate.
const MAX_POSE_HYPOTHESES: usize = 16;

pub struct RegistrationStage {
    detector: Detector,
    /// One per surface, in [`SurfaceSet`] order: a registration's `surface` is its index here.
    tracks: Vec<SurfaceTrack>,
    /// Intrinsics as published, defined on `calib_dims`. Never mutated.
    base_camera_matrix: nalgebra::Matrix3<f64>,
    /// Resolution the published intrinsics are defined on.
    calib_dims: (u32, u32),
    /// Intrinsics scaled to the decoded resolution.
    camera_matrix: nalgebra::Matrix3<f64>,
    /// Frame size `camera_matrix` is valid for; `None` until the first frame.
    active_dims: Option<(u32, u32)>,
    /// Decoded size disagrees with the calibration size. Latched, not logged: this worker has no device context, and it reaches both `device:log` and `footer.json` (three channels).
    calibration_mismatch: Option<CalibrationMismatch>,
    distortion: Vec<f64>,
    distortion_model: DistortionModel,
    // Workspace buffers, reused across frames and surfaces.
    distorted_buf: Vec<RawPx>,
    surface_pts_buf: Vec<(f32, f32)>,
    undistorted_buf: Vec<UndistortedPx>,
    /// Tag ID per matched detection, in `distorted_buf` slot order (slot `i` owns corners `4i..4i+4`).
    matched_ids: Vec<u32>,
    /// Scratch for the repeated-ID branch only; empty until the first duplicate.
    group_slots: Vec<u16>,
    group_spans: Vec<(u16, u16)>,
    odometer: Vec<u16>,
    hyp_obj_buf: Vec<(f32, f32)>,
    hyp_img_buf: Vec<UndistortedPx>,
    /// The tracking fallback, on by default (`planar_lock(2, 2.0, 1)`); only a caller measuring without it calls `disable_tracking`.
    ///
    /// [`TrackingMethod::Corner`] re-locates corners along edge normals (not the default). [`TrackingMethod::PlanarLock`] answers a frame with exactly one layout tag by freezing normal and depth to the prior and solving in-plane translation and yaw (`solve_pnp_planar_3dof`). Such a pose has `pose_tag_count == 1`, is admitted by `projection` only because flagged `tracked`, is bounded by `run_cap` (1), and may never become a search prior or forward-blur seed. A bench judging by tag count alone is blind to it.
    tracking: Option<TrackingConfig>,
    tracked_buf: Vec<crate::vision::corner_tracker::TrackedTag>,
    /// Global image motion, measured every frame: the carry, rolling shutter, search region and forward blur read it.
    motion: crate::vision::ImageMotionEstimator,
    /// Scene camera rolling-shutter readout, seconds. `0.0` = global shutter or unmeasured. See [`crate::vision::RollingShutter`].
    rolling_shutter_readout_s: f64,
    /// Device timestamp of the previous frame: the readout is a fraction of the interval this frame's motion was measured over (a dropped frame doubles both).
    prev_frame_ts: Option<DeviceTime>,
    /// Whether the frame just processed was scanned whole. Measurement only.
    last_scan_whole: bool,
}




/// One surface's answer to one frame, before the frame-wide fields are known.
struct SurfaceFit {
    rvec: Option<nalgebra::Vector3<f64>>,
    tvec: Option<nalgebra::Vector3<f64>>,
    distance_mm: f64,
    reprojection_error_px: Option<f64>,
    pose_tag_count: usize,
    surface_overlay: Option<std::sync::Arc<crate::vision::SurfaceOverlay>>,
    tracked: bool,
    forward_blurred: bool,
}

impl RegistrationStage {
    /// Set libapriltag's `quad_sigma`: measurement hook for sweeping the knob offline. See [`Detector::set_quad_sigma`].
    pub fn set_quad_sigma(&mut self, sigma: f32) {
        self.detector.set_quad_sigma(sigma);
    }

    /// Take the latched resolution mismatch; consuming, so it is reported once per occurrence.
    pub fn take_calibration_mismatch(&mut self) -> Option<CalibrationMismatch> {
        self.calibration_mismatch.take()
    }

    /// Build the stage for `surfaces`, one detector from `detection`. Bench and live pipeline both come through here (`decode::live_registration_stage`).
    #[must_use]
    pub fn new(
        calibration: &CalibrationData,
        surfaces: impl Into<SurfaceSet>,
        detection: DetectionConfig,
    ) -> Self {
        let region = crate::vision::SearchRegionConfig::default();
        Self {
            detector: Detector::new(detection),
            tracks: surfaces
                .into()
                .as_slice()
                .iter()
                .map(|s| SurfaceTrack::new(s.clone(), region))
                .collect(),
            base_camera_matrix: calibration.camera_matrix,
            calib_dims: (
                calibration.scene_camera_width_px,
                calibration.scene_camera_height_px,
            ),
            camera_matrix: calibration.camera_matrix,
            active_dims: None,
            calibration_mismatch: None,
            distortion: calibration.distortion_coefficients.clone(),
            distortion_model: calibration.distortion_model.clone(),
            distorted_buf: Vec::with_capacity(64),
            surface_pts_buf: Vec::with_capacity(64),
            undistorted_buf: Vec::with_capacity(64),
            matched_ids: Vec::with_capacity(16),
            group_slots: Vec::new(),
            group_spans: Vec::new(),
            odometer: Vec::new(),
            hyp_obj_buf: Vec::new(),
            hyp_img_buf: Vec::new(),
            tracking: Some(TrackingConfig::default()),
            motion: crate::vision::ImageMotionEstimator::new(128, 4),
            tracked_buf: Vec::new(),
            rolling_shutter_readout_s: 0.0,
            prev_frame_ts: None,
            last_scan_whole: true,
        }
    }

    /// Whether the last frame was scanned whole, not cropped to a search region. Measurement hook: "found" vs "found by paying for the whole frame".
    #[must_use]
    pub fn last_scan_whole(&self) -> bool {
        self.last_scan_whole
    }

    #[must_use]
    pub fn surface_count(&self) -> usize {
        self.tracks.len()
    }

    /// The first surface's track; measurement hooks only (every bench runs one surface).
    fn first(&self) -> &SurfaceTrack {
        &self.tracks[0]
    }

    /// Where the detector looks. See [`crate::vision::SearchRegionConfig`]; `enabled: false` restores the whole-frame scan.
    pub fn set_search_region(&mut self, cfg: crate::vision::SearchRegionConfig) {
        for t in &mut self.tracks {
            t.region.set_config(cfg);
        }
    }

    /// Declare the scene camera's rolling-shutter readout (seconds), enabling shear correction. A camera property: 0.025 for Neon.
    pub fn set_rolling_shutter(&mut self, readout_s: f64) {
        self.rolling_shutter_readout_s =
            if readout_s.is_finite() { readout_s.max(0.0) } else { 0.0 };
    }

    /// Readout as a fraction of the interval this frame's motion was measured over. `None` on the first frame, a non-monotonic clock, or a gap too wide for neighbouring frames.
    fn readout_fraction(&self, dt_s: Option<f64>) -> f64 {
        if self.rolling_shutter_readout_s <= 0.0 {
            return 0.0;
        }
        match dt_s {
            Some(dt) if dt.is_finite() && (0.001..=0.5).contains(&dt) => {
                self.rolling_shutter_readout_s / dt
            }
            _ => 0.0,
        }
    }

    /// Switch on the forward-blur fallback (`vision::forward_blur`).
    pub fn enable_forward_blur(&mut self, cfg: crate::vision::ForwardBlurConfig) {
        for t in &mut self.tracks {
            t.forward_blur = Some(ForwardBlur::new(cfg, &t.surface));
        }
    }

    pub fn enable_planar_lock(&mut self, mut cfg: TrackingConfig) {
        cfg.method = TrackingMethod::PlanarLock;
        self.tracking = Some(cfg);
    }

    #[must_use]
    pub fn kinematic_prior(&self) -> &crate::vision::kinematic_prior::KinematicPrior {
        &self.first().kinematic_prior
    }

    #[must_use]
    pub fn tracked_last_frame(&self) -> bool {
        self.first().tracked_last_frame
    }

    /// Match intrinsics to the decoded resolution. Unscaled Neon calibration (1600x1200) at another size gives a pose wrong by exactly that ratio, never flagged. Distortion is in normalised coordinates, resolution-invariant. Cold path.
    fn adapt_to_frame_size(&mut self, width: u32, height: u32) {
        if self.active_dims == Some((width, height)) {
            return;
        }
        self.active_dims = Some((width, height));
        // A region in the old frame's pixels means nothing at a new size; drop it, the next pose rebuilds one.
        for t in &mut self.tracks {
            t.region.forget();
        }

        let (cw, ch) = self.calib_dims;
        if cw == 0 || ch == 0 || width == 0 || height == 0 {
            return;
        }
        if (cw, ch) == (width, height) {
            self.camera_matrix = self.base_camera_matrix;
            return;
        }

        let sx = f64::from(width) / f64::from(cw);
        let sy = f64::from(height) / f64::from(ch);

        // Scale anyway and latch the mismatch for the caller to report and record.
        self.calibration_mismatch = Some(CalibrationMismatch {
            stream: (width, height),
            calibrated_for: (cw, ch),
            scale_x: sx,
            scale_y: sy,
        });

        let mut k = self.base_camera_matrix;
        k[(0, 0)] *= sx; // fx
        k[(0, 2)] *= sx; // cx
        k[(1, 1)] *= sy; // fy
        k[(1, 2)] *= sy; // cy
        self.camera_matrix = k;
    }

    /// Process one frame with no upstream timing (benches, `surface_truth` harness); no [`FrameTiming`] on the packet.
    pub fn process_frame(
        &mut self,
        gray: &[u8],
        width: u32,
        height: u32,
        timestamp: DeviceTime,
        device_id: u32,
        source_seq: Option<u64>,
    ) -> Vec<SceneRegistration> {
        self.process_frame_timed(gray, width, height, timestamp, device_id, source_seq, None)
    }

    /// Process one grayscale frame: one `SceneRegistration` per surface, in surface order. Motion and detection run once; solve and fallbacks per surface.
    ///
    /// With `timing`, detection's segment starts at the worker's pick-up instant, so `latency = queue + decode + mailbox + processing + handoff` is an identity (`vision::FrameTiming`).
    #[allow(clippy::too_many_arguments)]
    pub fn process_frame_timed(
        &mut self,
        gray: &[u8],
        width: u32,
        height: u32,
        timestamp: DeviceTime,
        device_id: u32,
        source_seq: Option<u64>,
        timing: Option<FrameTiming>,
    ) -> Vec<SceneRegistration> {
        let start = timing.map_or_else(Instant::now, |t| t.picked_up_at);

        self.adapt_to_frame_size(width, height);

        // Image motion, measured every frame (estimator needs frame N-1 to be the frame before N); feeds the projection carry, the search region, forward blur and the rolling-shutter interval below.
        let frame_dt_s = self.prev_frame_ts.map(|p| timestamp.0 - p.0);
        self.prev_frame_ts = Some(timestamp);
        // A stream break (freeze, reconnect, clock step) can alias correlation into a wrong step: forget the previous frame so motion is `None` and the carry breaks here.
        let stream_break = frame_dt_s
            .is_some_and(|dt| !(dt > 0.0 && dt <= crate::vision::image_motion::MAX_MOTION_INTERVAL_S));
        if stream_break {
            self.motion.reset();
        }
        self.motion.observe(gray, width, height);
        let frame_motion = self.motion.motion().map(|m| (m.dx, m.dy));
        // Moved out so each surface's state and the camera scratch borrow apart; `take` on a `Vec` does not allocate.
        let mut tracks = std::mem::take(&mut self.tracks);

        // 0c. Where to look: layout is 14-23 % of a scene frame, so a whole-frame scan is the largest avoidable cost. Slack rides on motion since the anchor, added before the region is built (`crate::vision::SearchRegion`).
        // A surface not held (out of view or lost) costs the whole frame every frame until found: nothing predicted, nothing late. Predicting it from a learned layout saved 4.5 ms and could miss a moved monitor for a second.
        let (boxes, whole_frame) = crate::vision::search_region::SearchRegions::plan(
            &mut tracks,
            frame_motion,
            &self.camera_matrix,
            &self.distortion,
            &self.distortion_model,
            width,
            height,
        );
        self.last_scan_whole = whole_frame;

        // 1. Detect tags. Every detection goes in the packet, layout tag or not, shared by every surface.
        let mut detected_tags: Vec<DetectedTag> = if whole_frame {
            self.detector.detect_tags_in(gray, width as usize, height as usize, None)
        } else {
            let mut all = Vec::new();
            for r in boxes.iter() {
                all.extend(self.detector.detect_tags_in(gray, width as usize, height as usize, Some(r)));
            }
            all
        };
        let shutter_fraction = self.readout_fraction(frame_dt_s);

        // 2-5, once per surface, on the detections its own layout names.
        let fits: Vec<SurfaceFit> = tracks
            .iter_mut()
            .map(|t| {
                self.register_surface(
                    t, gray, width, height, timestamp, frame_motion, shutter_fraction,
                    &mut detected_tags,
                )
            })
            .collect();
        self.tracks = tracks;

        // One read closes the detect segment and the chain; after every surface, so a pose's latency includes the solves before it.
        let finished_at = Instant::now();
        let duration_ms = finished_at.saturating_duration_since(start).as_secs_f64() * 1000.0;
        let detected_tags: std::sync::Arc<[DetectedTag]> = detected_tags.into();

        fits.into_iter()
            .enumerate()
            .map(|(i, f)| SceneRegistration {
                device_id_numeric: device_id,
                #[allow(clippy::cast_possible_truncation)]
                surface: i as u8,
                timestamp,
                rvec: f.rvec,
                tvec: f.tvec,
                distance_mm: f.distance_mm,
                width,
                height,
                detected_tags: std::sync::Arc::clone(&detected_tags),
                source_seq,
                processing_duration_ms: Some(duration_ms),
                reprojection_error_px: f.reprojection_error_px,
                // Distinct layout tags that constrained the solve, not detections: two detections of one ID are two claims about the same four points, and counting them let one duplicated tag clear `projection::MIN_POSE_TAGS`.
                pose_tag_count: f.pose_tag_count,
                surface_overlay: f.surface_overlay,
                timing: timing.map(|t| FrameTiming { finished_at, ..t }),
                tracked: f.tracked,
                image_motion: frame_motion,
                forward_blurred: f.forward_blurred,
            })
            .collect()
    }

    /// Steps 2-5 of [`Self::process_frame_timed`] for one surface. Reads only the surface's own state or the camera's scratch.
    #[allow(clippy::too_many_arguments)]
    fn register_surface(
        &mut self,
        track: &mut SurfaceTrack,
        gray: &[u8],
        width: u32,
        height: u32,
        timestamp: DeviceTime,
        frame_motion: Option<(f64, f64)>,
        shutter_fraction: f64,
        detected_tags: &mut [DetectedTag],
    ) -> SurfaceFit {

        // No early exit on empty detections: such a frame is what corner tracking may still answer.

        // 2. Collect image points and matching surface points.
        self.distorted_buf.clear();
        self.surface_pts_buf.clear();
        self.matched_ids.clear();
        let mut duplicate_ids = false;

        for det in detected_tags.iter() {
            if let Some(layout) = track.surface.tag_layouts.get(&det.tag_id) {
                if layout.len() == 4 {
                    for &corner in &det.corners {
                        self.distorted_buf.push(RawPx::from_f32(corner.0, corner.1));
                    }
                    for pt in layout {
                        self.surface_pts_buf.push((pt.x, pt.y));
                    }
                    duplicate_ids |= self.matched_ids.contains(&det.tag_id);
                    self.matched_ids.push(det.tag_id);
                }
            }
        }

        // 2b. Corner tracking when the detector came up short and a recent detected pose can seed it; appends to the same buffers.
        track.tracked_last_frame = false;
        let detected_layout_count = self.matched_ids.len();
        if let Some(cfg) = self.tracking {
            let short = self.matched_ids.len() < cfg.min_pose_tags;
            let within_cap = track.tracked_run < cfg.run_cap;
            if short && within_cap && cfg.method == TrackingMethod::Corner {
                let predicted_pose = track
                    .kinematic_prior
                    .predict(timestamp, track.tracked_run)
                    .or_else(|| {
                        track.last_accepted_pose
                            .map(|(rvec, tvec)| crate::vision::corner_tracker::as_arrays(&rvec, &tvec))
                    });
                if let Some((r, t)) = predicted_pose {
                    // What the detector did read anchors the prior to the present (`corner_tracker::track`).
                    let anchors: Vec<(u32, [RawPx; 4])> = self
                        .matched_ids
                        .iter()
                        .enumerate()
                        .filter_map(|(i, &id)| {
                            let c = self.distorted_buf.get(i * 4..i * 4 + 4)?;
                            Some((id, [c[0], c[1], c[2], c[3]]))
                        })
                        .collect();
                    self.tracked_buf.clear();
                    let found = track.tracker.track(
                        gray,
                        width,
                        height,
                        &r,
                        &t,
                        &track.surface.tag_layouts,
                        &self.camera_matrix,
                        &self.distortion,
                        &self.distortion_model,
                        &self.matched_ids,
                        &anchors,
                        &mut self.tracked_buf,
                    );
                    if found > 0 {
                        track.tracked_last_frame = true;
                        for tag in &self.tracked_buf {
                            let Some(layout) = track.surface.tag_layouts.get(&tag.id) else {
                                continue;
                            };
                            for &corner in &tag.corners {
                                self.distorted_buf.push(corner);
                            }
                            for pt in layout {
                                self.surface_pts_buf.push((pt.x, pt.y));
                            }
                            duplicate_ids |= self.matched_ids.contains(&tag.id);
                            self.matched_ids.push(tag.id);
                        }
                    }
                }
            }
        }

        let tracked_tag_count = self.matched_ids.len() - detected_layout_count;


        // 3. Undistort corners.
        undistort_points_into(
            &self.distorted_buf,
            &self.camera_matrix,
            &self.distortion,
            &self.distortion_model,
            &mut self.undistorted_buf,
        );

        // 3b. De-shear: rows are read one at a time, so walk each corner back to the centre-row instant using the motion from step 0b. `crate::vision::RollingShutter`; `0.0` readout is the identity.
        let shutter = crate::vision::RollingShutter::new(
            shutter_fraction,
            frame_motion,
            &self.camera_matrix,
            height,
        );
        if !shutter.is_identity() {
            // Readout order is a raw-sensor property: position from `undistorted_buf`, timing from `distorted_buf`.
            for (u, r) in self.undistorted_buf.iter_mut().zip(self.distorted_buf.iter()) {
                let (x, y) = shutter.undo(u.x, u.y, r.y);
                *u = crate::camera::UndistortedPx { x, y };
            }
        }

        // 4. Solve PnP (planar, Z=0); the solver returns its residual, so no second pass.
        //
        // The `else` is the ordinary single solve. The branch runs when a layout tag was detected twice (second print, reflection, Hamming-corrected phantom quad): every copy claims the same surface mm, so one solve lands between copies and the residual gate refuses a frame where one copy was good. Instead solve one candidate per ID and keep the lowest residual (same point count, so residuals rank fairly).
        //
        // No early return on an empty buffer: such frames are what `vision::forward_blur` answers (303 of 503 frames in its motivating window detect zero tags; the return offered it 34 of 2154 frames, measured).
        let (pnp_result, mut pose_tag_count) = if self.distorted_buf.is_empty() {
            (None, 0)
        } else if duplicate_ids {
            let n_groups = self.group_by_tag_id();
            let best = solve_best_hypothesis(
                &self.surface_pts_buf,
                &self.undistorted_buf,
                &self.group_slots,
                &self.group_spans,
                &self.camera_matrix,
                &mut self.odometer,
                &mut self.hyp_obj_buf,
                &mut self.hyp_img_buf,
            );
            (best, n_groups)
        } else if tracked_tag_count > 0 {
            let min_tags = self.tracking.map_or(2, |c| c.min_pose_tags);
            let max_err = self.tracking.map_or(2.0, |c| c.max_reproj_error_px);
            crate::vision::subset_elimination::solve_with_subset_elimination(
                &self.surface_pts_buf,
                &self.undistorted_buf,
                &self.camera_matrix,
                detected_layout_count,
                tracked_tag_count,
                min_tags,
                max_err,
                MAX_POSE_HYPOTHESES,
                &mut self.hyp_obj_buf,
                &mut self.hyp_img_buf,
            )
        } else if detected_layout_count == 1 {
            // 1-tag 3-DoF planar lock: lock normal and depth to the verified prior, solve in-plane translation and yaw. Counted, because a fallback held back by its own bound and one never offered frames look identical in a yield column.
            let lock_candidate = self.tracking.filter(|cfg| {
                cfg.method == TrackingMethod::PlanarLock
                    && detected_layout_count < cfg.min_pose_tags
            });
            let lock_candidate = match lock_candidate {
                Some(cfg) if track.tracked_run >= cfg.run_cap => {
                    track.lock_declined_run += 1;
                    None
                }
                other => other,
            };
            if let Some(cfg) = lock_candidate {
                let predicted_pose = track
                    .kinematic_prior
                    .predict(timestamp, track.tracked_run)
                    .map(|(r, t)| {
                        (
                            nalgebra::Vector3::new(r[0], r[1], r[2]),
                            nalgebra::Vector3::new(t[0], t[1], t[2]),
                        )
                    })
                    .or(track.last_accepted_pose);

                if let Some((prior_rvec, prior_tvec)) = predicted_pose {
                    if let Some(fit3dof) = solve_pnp_planar_3dof(
                        &self.surface_pts_buf[..4],
                        &self.undistorted_buf[..4],
                        &self.camera_matrix,
                        &prior_rvec,
                        &prior_tvec,
                    ) {
                        if fit3dof.rmse_px <= cfg.max_reproj_error_px {
                            track.tracked_last_frame = true;
                            (Some(PlanarPose::from(fit3dof)), 1)
                        } else {
                            (None, 1)
                        }
                    } else {
                        (None, 1)
                    }
                } else {
                    (None, 1)
                }
            } else if self
                .tracking
                .is_some_and(|cfg| detected_layout_count < cfg.min_pose_tags)
            {
                (None, 1)
            } else {
                (
                    solve_pnp_planar_fit(
                        &self.surface_pts_buf,
                        &self.undistorted_buf,
                        &self.camera_matrix,
                    ),
                    1,
                )
            }
        } else {
            (
                solve_pnp_planar_fit(
                    &self.surface_pts_buf,
                    &self.undistorted_buf,
                    &self.camera_matrix,
                ),
                self.distorted_buf.len() / 4,
            )
        };

        let (mut rvec, mut tvec, mut distance_mm, mut reprojection_error_px) = match pnp_result {
            Some(fit) => (
                Some(fit.rvec),
                Some(fit.tvec),
                fit.orthogonal_distance_mm(),
                Some(fit.mean_reproj_px),
            ),
            None => (None, None, 0.0, None),
        };

        // 4b. Tracking run bookkeeping. The search prior is only ever a detected pose (seeding from a tracked one compounds per-corner bias into drift), bounded by `run_cap`. A detected pose becomes the prior under `projection`'s two-level rule (`TrackingConfig::ceiling_px`).
        if let Some(cfg) = self.tracking {
            if track.tracked_last_frame {
                track.tracked_run = track.tracked_run.saturating_add(1);
            } else {
                track.tracked_run = 0;
                if pose_tag_count >= cfg.min_pose_tags
                    && reprojection_error_px.is_some_and(|e| e <= cfg.ceiling_px(pose_tag_count))
                {
                    if let (Some(r), Some(t)) = (rvec, tvec) {
                        track.last_accepted_pose = Some((r, t));
                        let (ra, ta) = crate::vision::corner_tracker::as_arrays(&r, &t);
                        track.kinematic_prior.push_detected(&ra, &ta, timestamp);
                    }
                }
            }
        }

        // 4c2. The search region's own anchor, not `last_accepted_pose`: that is written inside the tracking arm, so with tracking off the region would silently stop. Only a pose solved from corners this frame's detector measured, never a `forward_blur` fit nor a tracked pose, and only one `projection` accepts (4b's gate).
        {
            let gate = self.tracking.unwrap_or_default();
            if !track.tracked_last_frame
                && pose_tag_count >= gate.min_pose_tags
                && reprojection_error_px.is_some_and(|e| e <= gate.ceiling_px(pose_tag_count))
            {
                if let (Some(r), Some(t)) = (rvec.as_ref(), tvec.as_ref()) {
                    track.region.anchor_detected(r, t);
                }
            }
        }

        // 4d. Forward blur, the last resort and the only fallback returning a pose rather than tags (answers frames where smear erased the payload). Logic is on `ForwardBlur::apply`; it runs unconditionally (a frame without motion still re-anchors the carry).
        let mut forward_blurred = false;
        if let Some(fb) = track.forward_blur.as_mut() {
            // Readout fraction, so the template's shear uses the same interval as the solve.
            fb.set_rolling_shutter(shutter_fraction);
            let solved = Solved {
                rvec: &mut rvec, tvec: &mut tvec, distance_mm: &mut distance_mm,
                reproj_px: &mut reprojection_error_px, tag_count: &mut pose_tag_count,
                tracked: track.tracked_last_frame,
            };
            forward_blurred = fb.apply(
                solved, gray, width, height, frame_motion, &track.surface,
                &self.camera_matrix, &self.distortion, &self.distortion_model,
            );
        }

        // 4e. A fitted pose may refresh where to look and nothing else: blur runs starve the region of detector anchors. Own extra ring; never near `last_accepted_pose`, the tracking prior or the forward-blur seed.
        if forward_blurred {
            if let (Some(r), Some(t)) = (rvec.as_ref(), tvec.as_ref()) {
                track.region.anchor_fitted(r, t);
            }
        }

        // 5. Overlay: project the surface back into this frame's pixels (only place holding adapted intrinsics, distortion, surface and a fresh pose).
        let surface_overlay = crate::vision::overlay::build_surface_overlay(
            rvec.as_ref(), tvec.as_ref(), &track.surface, &self.camera_matrix,
            &self.distortion, &self.distortion_model, width, height,
        );

        SurfaceFit {
            rvec,
            tvec,
            distance_mm,
            reprojection_error_px,
            pose_tag_count,
            surface_overlay,
            tracked: track.tracked_last_frame,
            forward_blurred,
        }
    }

    /// Group matched detections by tag ID for hypothesis enumeration: fills `group_slots` and `group_spans` (`(start, len)`, first-detected order); returns the group count. Candidates order by quad area descending (ties by slot), so the first hypothesis is all-nearest and equal geometry picks equally. Cold.
    fn group_by_tag_id(&mut self) -> usize {
        self.group_slots.clear();
        self.group_spans.clear();

        for (slot, &id) in self.matched_ids.iter().enumerate() {
            if self.matched_ids[..slot].contains(&id) {
                continue; // already collected under an earlier group
            }
            let start = self.group_slots.len();
            for (other, &other_id) in self.matched_ids.iter().enumerate() {
                if other_id == id {
                    // u16 suffices for a detection slot index.
                    self.group_slots.push(u16::try_from(other).unwrap_or(u16::MAX));
                }
            }
            let group = &mut self.group_slots[start..];
            if group.len() > 1 {
                let corners = &self.undistorted_buf;
                group.sort_unstable_by(|&a, &b| {
                    let (area_a, area_b) = (quad_area2(corners, a), quad_area2(corners, b));
                    area_b
                        .partial_cmp(&area_a)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then(a.cmp(&b))
                });
            }
            let len = u16::try_from(self.group_slots.len() - start).unwrap_or(u16::MAX);
            let start = u16::try_from(start).unwrap_or(u16::MAX);
            self.group_spans.push((start, len));
        }

        // Keep combinations within `MAX_POSE_HYPOTHESES` by pinning the widest group to its nearest candidate: only reachable with a whole second copy of the surface in view, which no residual can resolve.
        loop {
            let mut product: usize = 1;
            for &(_, len) in &self.group_spans {
                product = product.saturating_mul(usize::from(len));
            }
            if product <= MAX_POSE_HYPOTHESES {
                break;
            }
            let Some(widest) = self.group_spans.iter_mut().max_by_key(|&&mut (_, l)| l) else {
                break;
            };
            if widest.1 <= 1 {
                break;
            }
            widest.1 = 1;
        }

        self.group_spans.len()
    }

}

#[cfg(test)]
mod tests {
    impl RegistrationStage {
        /// Test shim for [`crate::vision::subset_elimination`].
        fn solve_with_subset_elimination(
            &mut self,
            detected_count: usize,
            tracked_count: usize,
            min_pose_tags: usize,
            max_reproj_error_px: f64,
        ) -> (Option<PlanarPose>, usize) {
            crate::vision::subset_elimination::solve_with_subset_elimination(
                &self.surface_pts_buf,
                &self.undistorted_buf,
                &self.camera_matrix,
                detected_count,
                tracked_count,
                min_pose_tags,
                max_reproj_error_px,
                MAX_POSE_HYPOTHESES,
                &mut self.hyp_obj_buf,
                &mut self.hyp_img_buf,
            )
        }
    }

    use super::*;
    use crate::surface::Surface;
    use nalgebra::Matrix3;

    #[test]
    fn process_frame_no_detections_returns_empty_packet() {
        let mut w = RegistrationStage::new(&CalibrationData::identity(), Surface::default(), crate::vision::DetectionConfig::default());
        let gray = vec![128u8; 64 * 64];
        let pkt = w.process_frame(&gray, 64, 64, DeviceTime(1.234), 7, Some(42)).remove(0);
        assert!(pkt.rvec.is_none());
        assert!(pkt.tvec.is_none());
        assert_eq!(pkt.distance_mm, 0.0);
        assert_eq!(pkt.device_id_numeric, 7);
        assert_eq!(pkt.timestamp, DeviceTime(1.234));
        assert_eq!(pkt.source_seq, Some(42));
        assert!(pkt.detected_tags.is_empty());
        assert!(pkt.processing_duration_ms.is_some());
        // Frame dimensions are echoed even with no detections: consumers must never see them flip to zero.
        assert_eq!(pkt.width, 64);
        assert_eq!(pkt.height, 64);
    }


    fn calib_at(width: u32, height: u32, fx: f64, cx: f64, cy: f64) -> CalibrationData {
        CalibrationData {
            camera_matrix: Matrix3::new(fx, 0.0, cx, 0.0, fx, cy, 0.0, 0.0, 1.0),
            distortion_coefficients: vec![0.0; 8],
            distortion_model: crate::camera::DistortionModel::BrownConrady,
            scene_camera_width_px: width,
            scene_camera_height_px: height,
            rolling_shutter_readout_s: 0.0,
            source: crate::camera::CalibrationSource::SpecDefault,
        }
    }


    /// Readout is a time; the correction works in fractions of the frame interval. The middle two cases are why it is not stored as a fraction.
    #[test]
    fn the_readout_is_scaled_by_this_frames_own_interval() {
        let calib = calib_at(1600, 1200, 892.17, 829.79, 606.99);
        let mut w = RegistrationStage::new(&calib, Surface::default(), crate::vision::DetectionConfig::default());
        w.set_rolling_shutter(0.025);

        // 30 fps: 25 ms of 33.3 ms is 0.75.
        let at30 = w.readout_fraction(Some(1.0 / 30.0));
        assert!((at30 - 0.75).abs() < 1e-3, "{at30}");

        // 11.74 fps (long exposure, measured): the same 25 ms is a much smaller share; a stored 0.75 would over-correct 2.5x.
        let at12 = w.readout_fraction(Some(0.0851));
        assert!((at12 - 0.294).abs() < 1e-3, "{at12}");

        // No previous frame, or a gap too wide for neighbours.
        assert_eq!(w.readout_fraction(None), 0.0);
        assert_eq!(w.readout_fraction(Some(2.0)), 0.0);
        assert_eq!(w.readout_fraction(Some(0.0)), 0.0);
    }

    /// An undeclared readout (G3) leaves the geometry as it was.
    #[test]
    fn an_undeclared_readout_is_the_identity() {
        let calib = calib_at(1600, 1200, 892.17, 829.79, 606.99);
        let w = RegistrationStage::new(&calib, Surface::default(), crate::vision::DetectionConfig::default());
        assert_eq!(w.readout_fraction(Some(1.0 / 30.0)), 0.0);
        assert!(crate::vision::RollingShutter::new(
            w.readout_fraction(Some(1.0 / 30.0)),
            Some((40.0, 0.0)),
            &w.camera_matrix,
            1200,
        )
        .is_identity());
    }

    /// A nonsense readout is refused: a negative one would shear corners the wrong way.
    #[test]
    fn a_nonsense_readout_is_refused() {
        let calib = calib_at(1600, 1200, 892.17, 829.79, 606.99);
        let mut w = RegistrationStage::new(&calib, Surface::default(), crate::vision::DetectionConfig::default());
        w.set_rolling_shutter(-0.01);
        assert_eq!(w.readout_fraction(Some(1.0 / 30.0)), 0.0);
        w.set_rolling_shutter(f64::NAN);
        assert_eq!(w.readout_fraction(Some(1.0 / 30.0)), 0.0);
    }

    #[test]
    fn matching_frame_size_leaves_intrinsics_untouched() {
        let calib = calib_at(1600, 1200, 892.17, 829.79, 606.99);
        let mut w = RegistrationStage::new(&calib, Surface::default(), crate::vision::DetectionConfig::default());
        w.adapt_to_frame_size(1600, 1200);
        assert_eq!(w.camera_matrix, calib.camera_matrix);
    }

    /// A stream at half the calibrated size must halve fx, fy, cx, cy, or `PnP` reports a surface twice as far with no error.
    #[test]
    fn smaller_frame_scales_intrinsics_proportionally() {
        let calib = calib_at(1600, 1200, 892.17, 829.79, 606.99);
        let mut w = RegistrationStage::new(&calib, Surface::default(), crate::vision::DetectionConfig::default());
        w.adapt_to_frame_size(800, 600);
        assert!((w.camera_matrix[(0, 0)] - 446.085).abs() < 1e-6);
        assert!((w.camera_matrix[(1, 1)] - 446.085).abs() < 1e-6);
        assert!((w.camera_matrix[(0, 2)] - 414.895).abs() < 1e-6);
        assert!((w.camera_matrix[(1, 2)] - 303.495).abs() < 1e-6);
        assert_eq!(w.distortion.len(), 8);
    }

    /// Scaling derives from the base intrinsics each time, so a mid-session resolution change does not compound.
    #[test]
    fn repeated_resizes_do_not_compound_scaling() {
        let calib = calib_at(1600, 1200, 892.17, 829.79, 606.99);
        let mut w = RegistrationStage::new(&calib, Surface::default(), crate::vision::DetectionConfig::default());
        w.adapt_to_frame_size(800, 600);
        w.adapt_to_frame_size(400, 300);
        w.adapt_to_frame_size(1600, 1200);
        assert_eq!(w.camera_matrix, calib.camera_matrix);
    }

    #[test]
    fn adapt_ignores_degenerate_frame_sizes() {
        let calib = calib_at(1600, 1200, 892.17, 829.79, 606.99);
        let mut w = RegistrationStage::new(&calib, Surface::default(), crate::vision::DetectionConfig::default());
        w.adapt_to_frame_size(0, 0);
        assert_eq!(w.camera_matrix, calib.camera_matrix);
    }


    /// Head-on pinhole projection (mm, origin top-left of a 300 x 200 surface) centred on the optical axis at `Z` mm; independent of `camera::project` so the assertion shares no code with the code under test.
    fn project_mm(x_mm: f64, y_mm: f64) -> (f32, f32) {
        const FX: f64 = 800.0;
        const CX: f64 = 640.0;
        const CY: f64 = 480.0;
        const Z: f64 = 600.0;
        #[allow(clippy::cast_possible_truncation)]
        (
            (FX * (x_mm - 150.0) / Z + CX) as f32,
            (FX * (y_mm - 100.0) / Z + CY) as f32,
        )
    }

    fn test_k() -> Matrix3<f64> {
        Matrix3::new(800.0, 0.0, 640.0, 0.0, 800.0, 480.0, 0.0, 0.0, 1.0)
    }

    /// Four corners of a 30 mm tag with top-left at (`x`, `y`) mm, `[TL, TR, BR, BL]`.
    fn tag_mm(x: f64, y: f64) -> [(f64, f64); 4] {
        const S: f64 = 30.0;
        [(x, y), (x + S, y), (x + S, y + S), (x, y + S)]
    }

    /// Push one candidate: four surface points (mm) and the four image points claiming to observe them.
    fn push_candidate(
        w: &mut RegistrationStage,
        tag_id: u32,
        surface: [(f64, f64); 4],
        image: [(f32, f32); 4],
    ) {
        for &(x, y) in &surface {
            #[allow(clippy::cast_possible_truncation)]
            w.surface_pts_buf.push((x as f32, y as f32));
        }
        for &pt in &image {
            w.undistorted_buf.push(UndistortedPx::from_f32(pt.0, pt.1));
        }
        w.matched_ids.push(tag_id);
    }

    /// Four corner tags cleanly observed plus an impostor tag 0 (150 px away, 1.4x larger) so the nearest-first prior picks it and only the residual can reject it.
    fn worker_with_an_impostor_of_tag_0() -> RegistrationStage {
        let mut w = RegistrationStage::new(&CalibrationData::identity(), Surface::default(), crate::vision::DetectionConfig::default());
        w.camera_matrix = test_k();

        for (id, (x, y)) in [(0, (10.0, 10.0)), (1, (260.0, 10.0)), (2, (260.0, 160.0)), (3, (10.0, 160.0))] {
            let surface = tag_mm(x, y);
            let image = surface.map(|(sx, sy)| project_mm(sx, sy));
            push_candidate(&mut w, id, surface, image);
        }

        // The impostor: tag 0's quad inflated and shifted sideways.
        let surface = tag_mm(10.0, 10.0);
        let clean = surface.map(|(sx, sy)| project_mm(sx, sy));
        let cx = clean.iter().map(|p| p.0).sum::<f32>() / 4.0;
        let cy = clean.iter().map(|p| p.1).sum::<f32>() / 4.0;
        let impostor = clean.map(|(x, y)| (cx + (x - cx) * 1.4 + 150.0, cy + (y - cy) * 1.4));
        push_candidate(&mut w, 0, surface, impostor);

        w
    }

    /// One solve over both detections lands between them, blows `projection::MAX_REPROJ_ERROR_PX` and refuses a frame with four perfectly seen tags.
    #[test]
    fn feeding_a_duplicated_tag_id_to_one_solve_wrecks_the_fit() {
        let w = worker_with_an_impostor_of_tag_0();
        let naive = solve_pnp_planar_fit(&w.surface_pts_buf, &w.undistorted_buf, &w.camera_matrix)
            .expect("the naive solve does return a pose; that is the problem");
        assert!(
            naive.mean_reproj_px > 2.0,
            "expected the contradictory fit to breach the 2.0 px gate, got {:.3} px",
            naive.mean_reproj_px
        );
    }

    /// One solve per combination, lowest residual wins: the impostor is excluded and the pose returns to truth.
    #[test]
    fn a_duplicated_tag_id_is_resolved_by_the_lower_residual() {
        let mut w = worker_with_an_impostor_of_tag_0();

        let groups = w.group_by_tag_id();
        assert_eq!(groups, 4, "five detections, four distinct IDs");
        assert_eq!(w.group_slots.len(), 5, "every candidate stays available");
        assert_eq!(w.group_spans[0], (0, 2));
        assert_eq!(w.group_slots[0], 4, "the inflated impostor sorts first");

        let best = solve_best_hypothesis(
            &w.surface_pts_buf,
            &w.undistorted_buf,
            &w.group_slots,
            &w.group_spans,
            &w.camera_matrix,
            &mut w.odometer,
            &mut w.hyp_obj_buf,
            &mut w.hyp_img_buf,
        )
        .expect("both hypotheses are solvable");

        assert_eq!(best.n_points, 16, "four groups, four corners each");
        assert!(
            best.mean_reproj_px < 0.05,
            "the clean combination should fit to noise-free precision, got {:.4} px",
            best.mean_reproj_px
        );
        assert!((best.tvec[0] - -150.0).abs() < 0.5, "tvec.x {}", best.tvec[0]);
        assert!((best.tvec[1] - -100.0).abs() < 0.5, "tvec.y {}", best.tvec[1]);
        assert!((best.tvec[2] - 600.0).abs() < 0.5, "tvec.z {}", best.tvec[2]);
    }

    /// Two detections of one ID are not two constraints: the count is distinct IDs (else one duplicated tag clears `projection::MIN_POSE_TAGS`).
    #[test]
    fn the_pose_tag_count_is_distinct_ids_not_detections() {
        let mut w = RegistrationStage::new(&CalibrationData::identity(), Surface::default(), crate::vision::DetectionConfig::default());
        w.undistorted_buf = vec![UndistortedPx::default(); 8];
        w.matched_ids = vec![7, 7];
        assert_eq!(w.group_by_tag_id(), 1);
    }

    /// Five doubled IDs is 32 combinations: pinning the widest group to its nearest candidate keeps the worst case bounded and deterministic.
    #[test]
    fn the_combination_count_is_capped() {
        let mut w = RegistrationStage::new(&CalibrationData::identity(), Surface::default(), crate::vision::DetectionConfig::default());
        w.undistorted_buf = vec![UndistortedPx::default(); 40];
        w.matched_ids = vec![0, 0, 1, 1, 2, 2, 3, 3, 4, 4];

        let groups = w.group_by_tag_id();
        assert_eq!(groups, 5);
        let product: usize = w.group_spans.iter().map(|&(_, l)| usize::from(l)).product();
        assert!(product <= MAX_POSE_HYPOTHESES, "product {product}");
        assert_eq!(product, 16, "exactly one group pinned, not more");
    }

    /// `distance_mm` is the orthogonal distance to the plane, not `tvec[2]` (corner depth).
    #[test]
    fn registration_reports_orthogonal_distance_not_corner_depth() {
        let mut w = RegistrationStage::new(&CalibrationData::identity(), Surface::default(), crate::vision::DetectionConfig::default());
        let k = test_k();
        w.camera_matrix = k;

        // Tilted 30 deg about Y, 300x200 mm, centre on the optical axis at 600 mm.
        let angle = 30.0_f64.to_radians();
        let rot = nalgebra::Matrix3::new(
            angle.cos(), 0.0, angle.sin(),
            0.0,         1.0, 0.0,
            -angle.sin(), 0.0, angle.cos(),
        );
        let center_cam = nalgebra::Vector3::new(0.0, 0.0, 600.0);
        let corner_offset = nalgebra::Vector3::new(150.0, 100.0, 0.0);
        let t_true = center_cam - rot * corner_offset;

        let expected_orthogonal = rot.column(2).dot(&t_true).abs();

        for (id, (x, y)) in [(0, (10.0, 10.0)), (1, (260.0, 10.0)), (2, (260.0, 160.0)), (3, (10.0, 160.0))] {
            let surface = tag_mm(x, y);
            let image = surface.map(|(sx, sy)| {
                let p_obj = nalgebra::Vector3::new(sx, sy, 0.0);
                let p_cam = rot * p_obj + t_true;
                let u = k[(0, 0)] * (p_cam[0] / p_cam[2]) + k[(0, 2)];
                let v = k[(1, 1)] * (p_cam[1] / p_cam[2]) + k[(1, 2)];
                (u as f32, v as f32)
            });
            push_candidate(&mut w, id, surface, image);
        }

        let fit = solve_pnp_planar_fit(&w.surface_pts_buf, &w.undistorted_buf, &w.camera_matrix)
            .expect("solve");

        let corner_depth = fit.tvec[2].abs();
        assert!(
            (corner_depth - fit.orthogonal_distance_mm).abs() > 50.0,
            "corner depth {corner_depth} must differ from orthogonal distance {}",
            fit.orthogonal_distance_mm
        );
        assert!(
            (fit.orthogonal_distance_mm - expected_orthogonal).abs() < 1.0,
            "orthogonal_distance_mm was {}, expected {}",
            fit.orthogonal_distance_mm,
            expected_orthogonal
        );
    }

    /// A detected solve at 2 to 6 px on 4 tags becomes the lock's prior (4b) and the region's anchor (4c2); the same residual on 3 tags is refused by both (`projection/tests.rs` pins the rule).
    #[test]
    fn a_pose_projection_accepts_on_four_tags_anchors_the_prior_and_the_region() {
        let all = [(0u32, (10.0, 10.0)), (1, (260.0, 10.0)), (2, (260.0, 160.0)), (3, (10.0, 160.0))];
        for (tags, installs) in [(4usize, true), (3, false)] {
            let mut surface = Surface { width_mm: 300.0, height_mm: 200.0, ..Surface::default() };
            let mut detected = Vec::new();
            for &(id, (x, y)) in &all[..tags] {
                let mm = tag_mm(x, y);
                #[allow(clippy::cast_possible_truncation)]
                let layout = mm.iter().map(|&(sx, sy)| nalgebra::Point2::new(sx as f32, sy as f32)).collect();
                surface.tag_layouts.insert(id, layout);
                // Each tag 3 px too large about its own centre: a per-tag scale no rigid pose absorbs.
                let px = mm.map(|(sx, sy)| project_mm(sx, sy));
                let c = (px.iter().map(|p| p.0).sum::<f32>() / 4.0, px.iter().map(|p| p.1).sum::<f32>() / 4.0);
                let corners = px.map(|(u, v)| (u + 3.0 * (u - c.0).signum(), v + 3.0 * (v - c.1).signum()));
                detected.push(DetectedTag { tag_id: id, corners, center: c });
            }
            let mut w = RegistrationStage::new(&CalibrationData::identity(), surface, DetectionConfig::default());
            w.camera_matrix = test_k();
            let mut tracks = std::mem::take(&mut w.tracks);
            let gray = vec![128u8; 1280 * 960];
            let fit = w.register_surface(&mut tracks[0], &gray, 1280, 960, DeviceTime(0.0), None, 0.0, &mut detected);
            let e = fit.reprojection_error_px.expect("the solve has a residual");
            assert_eq!(fit.pose_tag_count, tags);
            assert!(e > 2.0 && e <= 6.0, "the case needs a residual only the 4-tag ceiling admits, got {e:.2} px");
            let t = &mut tracks[0];
            let region = t.region.region(&t.surface.tag_layouts, &w.camera_matrix, &w.distortion, &w.distortion_model, 1280, 960);
            assert_eq!(t.last_accepted_pose.is_some(), installs, "{tags} tags at {e:.2} px: the lock's prior");
            assert_eq!(region.is_some(), installs, "{tags} tags at {e:.2} px: the region's anchor");
        }
    }

    #[test]
    fn subset_elimination_drops_outlier_tracked_tag_and_recovers_pose() {
        let mut w = RegistrationStage::new(&CalibrationData::identity(), Surface::default(), crate::vision::DetectionConfig::default());
        let k = test_k();
        w.camera_matrix = k;

        let rot = nalgebra::Matrix3::identity();
        let t_true = nalgebra::Vector3::new(-150.0, -100.0, 600.0);

        let s0 = tag_mm(10.0, 10.0);
        let img0 = s0.map(|(sx, sy)| {
            let p_cam = rot * nalgebra::Vector3::new(sx, sy, 0.0) + t_true;
            let u = k[(0, 0)] * (p_cam[0] / p_cam[2]) + k[(0, 2)];
            let v = k[(1, 1)] * (p_cam[1] / p_cam[2]) + k[(1, 2)];
            (u as f32, v as f32)
        });
        push_candidate(&mut w, 0, s0, img0);

        let s1 = tag_mm(260.0, 10.0);
        let img1 = s1.map(|(sx, sy)| {
            let p_cam = rot * nalgebra::Vector3::new(sx, sy, 0.0) + t_true;
            let u = k[(0, 0)] * (p_cam[0] / p_cam[2]) + k[(0, 2)];
            let v = k[(1, 1)] * (p_cam[1] / p_cam[2]) + k[(1, 2)];
            (u as f32, v as f32)
        });
        push_candidate(&mut w, 1, s1, img1);

        let s2 = tag_mm(260.0, 160.0);
        let img2 = s2.map(|(sx, sy)| {
            let p_cam = rot * nalgebra::Vector3::new(sx, sy, 0.0) + t_true;
            let u = k[(0, 0)] * (p_cam[0] / p_cam[2]) + k[(0, 2)] + 25.0;
            let v = k[(1, 1)] * (p_cam[1] / p_cam[2]) + k[(1, 2)] + 25.0;
            (u as f32, v as f32)
        });
        push_candidate(&mut w, 2, s2, img2);

        let naive = solve_pnp_planar_fit(&w.surface_pts_buf, &w.undistorted_buf, &w.camera_matrix).unwrap();
        assert!(naive.mean_reproj_px > 2.0, "naive solve should fail residual gate: {:.2} px", naive.mean_reproj_px);

        let (fit, count) = w.solve_with_subset_elimination(1, 2, 2, 2.0);
        let fit = fit.expect("should find valid subset");
        assert_eq!(count, 2, "should eliminate the bad tracked tag and keep 2 tags");
        assert!(fit.mean_reproj_px < 0.05, "clean subset residual should be tiny: {:.4} px", fit.mean_reproj_px);
        assert!((fit.tvec[2] - 600.0).abs() < 0.5, "recovered distance should be ~600 mm");
    }

    #[test]
    fn test_synthetic_tracking_accuracy_in_degrees() {
        use nalgebra::{Matrix3, Point2, Vector3};
        use crate::surface::TagLayouts;

        fn synth_neon_calib() -> CalibrationData {
            CalibrationData {
                camera_matrix: Matrix3::new(
                    892.1746, 0.0, 829.7903,
                    0.0, 891.4721, 606.9966,
                    0.0, 0.0, 1.0,
                ),
                distortion_coefficients: vec![0.0; 8],
                distortion_model: DistortionModel::BrownConrady,
                scene_camera_width_px: 1600,
                scene_camera_height_px: 1200,
                rolling_shutter_readout_s: 0.0,
                source: crate::camera::CalibrationSource::SpecDefault,
            }
        }

        fn synth_surface() -> Surface {
            let mut layouts = TagLayouts::new();
            let tag_w = 45.0f32;
            let positions = [
                (0, 10.0f32, 10.0f32),
                (1, 150.0f32, 10.0f32),
                (2, 290.0f32, 10.0f32),
                (3, 10.0f32, 133.0f32),
                (4, 150.0f32, 133.0f32),
                (5, 290.0f32, 133.0f32),
            ];
            for (id, x, y) in positions {
                layouts.insert(
                    id,
                    vec![
                        Point2::new(x, y),
                        Point2::new(x + tag_w, y),
                        Point2::new(x + tag_w, y + tag_w),
                        Point2::new(x, y + tag_w),
                    ],
                );
            }
            Surface {
                width_mm: 345.0,
                height_mm: 188.0,
                name: "Surface 1".into(),
                tag_layouts: layouts,
                validation_targets: Default::default(),
                validation_accuracy_threshold_deg: None,
            }
        }

        fn rot_from_ypr(yaw_deg: f64, pitch_deg: f64, roll_deg: f64) -> Matrix3<f64> {
            let ry = Matrix3::new(
                yaw_deg.to_radians().cos(), 0.0, yaw_deg.to_radians().sin(),
                0.0, 1.0, 0.0,
                -yaw_deg.to_radians().sin(), 0.0, yaw_deg.to_radians().cos(),
            );
            let rx = Matrix3::new(
                1.0, 0.0, 0.0,
                0.0, pitch_deg.to_radians().cos(), -pitch_deg.to_radians().sin(),
                0.0, pitch_deg.to_radians().sin(), pitch_deg.to_radians().cos(),
            );
            let rz = Matrix3::new(
                roll_deg.to_radians().cos(), -roll_deg.to_radians().sin(), 0.0,
                roll_deg.to_radians().sin(), roll_deg.to_radians().cos(), 0.0,
                0.0, 0.0, 1.0,
            );
            ry * rx * rz
        }

        fn rot_err_deg(a: &Matrix3<f64>, b: &Matrix3<f64>) -> f64 {
            let d = a.transpose() * b;
            (((d.trace() - 1.0) / 2.0).clamp(-1.0, 1.0)).acos().to_degrees()
        }

        fn rodrigues_to_rot(rvec: &Vector3<f64>) -> Matrix3<f64> {
            let theta = rvec.norm();
            if theta < 1e-12 {
                return Matrix3::identity();
            }
            let k = rvec / theta;
            let kx = Matrix3::new(0.0, -k[2], k[1], k[2], 0.0, -k[0], -k[1], k[0], 0.0);
            Matrix3::identity() + theta.sin() * kx + (1.0 - theta.cos()) * (kx * kx)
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

        struct Lcg(u64);
        impl Lcg {
            fn new(seed: u64) -> Self {
                Self(seed)
            }
            fn next_f64(&mut self) -> f64 {
                self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
                (self.0 >> 11) as f64 / (1u64 << 53) as f64
            }
            fn next_gaussian(&mut self, mean: f64, sigma: f64) -> f64 {
                let u1 = self.next_f64().max(1e-10);
                let u2 = self.next_f64();
                let z = (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos();
                mean + z * sigma
            }
        }

        #[derive(Default)]
        struct ArmStats {
            name: &'static str,
            offered: usize,
            accepted: usize,
            rot_errs: Vec<f64>,
            tvec_errs: Vec<f64>,
            gaze_errs: Vec<f64>,
            residuals: Vec<f64>,
        }

        impl ArmStats {
            fn new(name: &'static str) -> Self {
                Self { name, ..Default::default() }
            }
            fn record(
                &mut self,
                accepted: bool,
                rot_err: f64,
                tvec_err: f64,
                gaze_err: f64,
                resid: f64,
            ) {
                self.offered += 1;
                if accepted {
                    self.accepted += 1;
                    self.rot_errs.push(rot_err);
                    self.tvec_errs.push(tvec_err);
                    self.gaze_errs.push(gaze_err);
                    self.residuals.push(resid);
                }
            }
            fn print_row(&self) {
                let mut rot = self.rot_errs.clone();
                let mut tvec = self.tvec_errs.clone();
                let mut gaze = self.gaze_errs.clone();
                let mut res = self.residuals.clone();
                rot.sort_by(f64::total_cmp);
                tvec.sort_by(f64::total_cmp);
                gaze.sort_by(f64::total_cmp);
                res.sort_by(f64::total_cmp);

                let q = |v: &[f64], frac: f64| -> f64 {
                    if v.is_empty() { return f64::NAN; }
                    let idx = ((v.len() as f64 * frac) as usize).min(v.len() - 1);
                    v[idx]
                };

                let rot_gt_1deg = rot.iter().filter(|&&e| e > 1.0).count();
                let acc_pct = 100.0 * self.accepted as f64 / self.offered.max(1) as f64;

                println!(
                    "| {:<42} | {:>4}/{:<4} ({:>5.1}%) | {:>6.3}° | {:>6.3}° | {:>6.3}° | {:>6.2} mm | {:>6.3}° | {:>6.3}° | {:>6.3} px | {:>4} |",
                    self.name,
                    self.accepted,
                    self.offered,
                    acc_pct,
                    q(&rot, 0.50),
                    q(&rot, 0.90),
                    q(&rot, 0.99),
                    q(&tvec, 0.50),
                    q(&gaze, 0.50),
                    q(&gaze, 0.90),
                    q(&res, 0.50),
                    rot_gt_1deg,
                );
            }
        }

        let calib = synth_neon_calib();
        let k = calib.camera_matrix;
        let surface = synth_surface();

        let distances = [450.0, 600.0, 800.0, 1100.0];
        let yaws = [-30.0, -15.0, 0.0, 15.0, 30.0];
        let pitches = [-20.0, 0.0, 20.0];
        let rolls = [-10.0, 0.0, 10.0];

        let mut arm_gt2 = ArmStats::new("1. Control: 2-Tag Detector (0.25 px)");
        let mut arm_1d_1t = ArmStats::new("2. 1-Det + 1-Tracked (Clean 0.75 px)");
        let mut arm_sub_std = ArmStats::new("3. 1-Det + 2-Tracked (Std Gate 2.0 px)");
        let mut arm_sub_dof = ArmStats::new("4. 1-Det + 2-Tracked (DoF-Adj Gate 1.6 px)");
        let mut arm_sub_anchor = ArmStats::new("5. 1-Det + 2-Tracked (Anchor-Consistent)");

        let mut prng = Lcg::new(42);

        for &dist in &distances {
            for &yaw in &yaws {
                for &pitch in &pitches {
                    for &roll in &rolls {
                        let r_gt = rot_from_ypr(yaw, pitch, roll);
                        let center_obj = Vector3::new(surface.width_mm / 2.0, surface.height_mm / 2.0, 0.0);
                        let t_gt = Vector3::new(0.0, 0.0, dist) - r_gt * center_obj;

                        type TagCorners = (u32, Vec<(f32, f32)>, Vec<Point2<f64>>);
                        let mut tag_corners: Vec<TagCorners> = Vec::new();
                        for (&id, layout) in &surface.tag_layouts {
                            let mut img_pts = Vec::new();
                            let mut obj_pts = Vec::new();
                            let mut on_screen = true;
                            for p in layout {
                                let p_obj = Vector3::new(f64::from(p.x), f64::from(p.y), 0.0);
                                let p_cam = r_gt * p_obj + t_gt;
                                if p_cam[2] <= 50.0 {
                                    on_screen = false;
                                    break;
                                }
                                let u = k[(0, 0)] * (p_cam[0] / p_cam[2]) + k[(0, 2)];
                                let v = k[(1, 1)] * (p_cam[1] / p_cam[2]) + k[(1, 2)];
                                if !(20.0..=1580.0).contains(&u) || !(20.0..=1180.0).contains(&v) {
                                    on_screen = false;
                                    break;
                                }
                                obj_pts.push((p.x, p.y));
                                img_pts.push(Point2::new(u, v));
                            }
                            if on_screen && img_pts.len() == 4 {
                                tag_corners.push((id, obj_pts, img_pts));
                            }
                        }

                        if tag_corners.len() < 3 {
                            continue;
                        }

                        let truth_gaze_mm = (surface.width_mm / 2.0, surface.height_mm / 2.0);
                        let p_gaze_cam = r_gt * Vector3::new(truth_gaze_mm.0, truth_gaze_mm.1, 0.0) + t_gt;
                        let gaze_u = k[(0, 0)] * (p_gaze_cam[0] / p_gaze_cam[2]) + k[(0, 2)];
                        let gaze_v = k[(1, 1)] * (p_gaze_cam[1] / p_gaze_cam[2]) + k[(1, 2)];

                        let tag0 = &tag_corners[0];
                        let tag1 = &tag_corners[1];
                        let tag2 = &tag_corners[2];

                        let eval_pose = |rvec: &Vector3<f64>, tvec: &Vector3<f64>| -> (f64, f64, f64) {
                            let r_fit = rodrigues_to_rot(rvec);
                            let rot_err = rot_err_deg(&r_gt, &r_fit);
                            let tvec_err = (t_gt - tvec).norm();
                            let g_rec = project_pixel_to_surface(gaze_u, gaze_v, &k, &r_fit, tvec);
                            let gaze_err = g_rec.map_or(99.0, |rec| gaze_err_deg(&r_gt, &t_gt, truth_gaze_mm, rec));
                            (rot_err, tvec_err, gaze_err)
                        };

                        // --- ARM 1: Control (2 Detected Tags, 0.25 px noise) ---
                        {
                            let mut obj = Vec::new();
                            let mut img = Vec::new();
                            for t in [tag0, tag1] {
                                for (p_obj, p_img) in t.1.iter().zip(t.2.iter()) {
                                    obj.push(*p_obj);
                                    img.push(UndistortedPx::new(
                                        prng.next_gaussian(p_img.x, 0.25),
                                        prng.next_gaussian(p_img.y, 0.25),
                                    ));
                                }
                            }
                            if let Some(fit) = solve_pnp_planar_fit(&obj, &img, &k) {
                                let ok = fit.mean_reproj_px <= 2.0;
                                let (rot_err, tvec_err, gaze_err) = eval_pose(&fit.rvec, &fit.tvec);
                                arm_gt2.record(ok, rot_err, tvec_err, gaze_err, fit.mean_reproj_px);
                            }
                        }

                        // --- ARM 2: 1-Det + 1-Tracked (0.25 px + 0.75 px) ---
                        {
                            let mut obj = Vec::new();
                            let mut img = Vec::new();
                            for (p_obj, p_img) in tag0.1.iter().zip(tag0.2.iter()) {
                                obj.push(*p_obj);
                                img.push(UndistortedPx::new(
                                    prng.next_gaussian(p_img.x, 0.25),
                                    prng.next_gaussian(p_img.y, 0.25),
                                ));
                            }
                            for (p_obj, p_img) in tag1.1.iter().zip(tag1.2.iter()) {
                                obj.push(*p_obj);
                                img.push(UndistortedPx::new(
                                    prng.next_gaussian(p_img.x, 0.75),
                                    prng.next_gaussian(p_img.y, 0.75),
                                ));
                            }
                            if let Some(fit) = solve_pnp_planar_fit(&obj, &img, &k) {
                                let ok = fit.mean_reproj_px <= 2.0;
                                let (rot_err, tvec_err, gaze_err) = eval_pose(&fit.rvec, &fit.tvec);
                                arm_1d_1t.record(ok, rot_err, tvec_err, gaze_err, fit.mean_reproj_px);
                            }
                        }

                        let mut stage = RegistrationStage::new(&calib, surface.clone(), crate::vision::DetectionConfig::default());
                        for (p_obj, p_img) in tag0.1.iter().zip(tag0.2.iter()) {
                            let nx = prng.next_gaussian(p_img.x, 0.25);
                            let ny = prng.next_gaussian(p_img.y, 0.25);
                            stage.surface_pts_buf.push(*p_obj);
                            stage.undistorted_buf.push(UndistortedPx::new(nx, ny));
                            stage.distorted_buf.push(RawPx::new(nx, ny));
                        }
                        stage.matched_ids.push(tag0.0);

                        for (p_obj, p_img) in tag1.1.iter().zip(tag1.2.iter()) {
                            let nx = prng.next_gaussian(p_img.x, 0.75);
                            let ny = prng.next_gaussian(p_img.y, 0.75);
                            stage.surface_pts_buf.push(*p_obj);
                            stage.undistorted_buf.push(UndistortedPx::new(nx, ny));
                            stage.distorted_buf.push(RawPx::new(nx, ny));
                        }
                        stage.matched_ids.push(tag1.0);

                        for (p_obj, p_img) in tag2.1.iter().zip(tag2.2.iter()) {
                            let nx = prng.next_gaussian(p_img.x + 4.0, 0.75);
                            let ny = prng.next_gaussian(p_img.y + 4.0, 0.75);
                            stage.surface_pts_buf.push(*p_obj);
                            stage.undistorted_buf.push(UndistortedPx::new(nx, ny));
                            stage.distorted_buf.push(RawPx::new(nx, ny));
                        }
                        stage.matched_ids.push(tag2.0);

                        let _anchor_fit = solve_pnp_planar_fit(
                            &stage.surface_pts_buf[..4],
                            &stage.undistorted_buf[..4],
                            &k,
                        );

                        // --- ARM 3: Standard Subset Elimination (Gate 2.0 px) ---
                        {
                            let (fit, count) = stage.solve_with_subset_elimination(1, 2, 2, 2.0);
                            if let Some(fit) = fit {
                                let ok = count >= 2 && fit.mean_reproj_px <= 2.0;
                                let (rot_err, tvec_err, gaze_err) = eval_pose(&fit.rvec, &fit.tvec);
                                arm_sub_std.record(ok, rot_err, tvec_err, gaze_err, fit.mean_reproj_px);
                            }
                        }

                        // --- ARM 4: DoF-Adjusted Gate (tightened to 1.6 px for 2 tags) ---
                        {
                            let (fit, count) = stage.solve_with_subset_elimination(1, 2, 2, 1.6);
                            if let Some(fit) = fit {
                                let ok = count >= 2 && fit.mean_reproj_px <= 1.6;
                                let (rot_err, tvec_err, gaze_err) = eval_pose(&fit.rvec, &fit.tvec);
                                arm_sub_dof.record(ok, rot_err, tvec_err, gaze_err, fit.mean_reproj_px);
                            }
                        }

                        // --- ARM 5: Anchor Cross-Validation (Eliminating Outliers by Anchor Residual) ---
                        {
                            let mut best_arm5_fit = None;
                            let mut lowest_anchor_err = f64::INFINITY;

                            // Candidate A: All 3 tags (tag0, tag1, tag2)
                            let cands: [&[usize]; 3] = [
                                &[0, 1, 2], // 3 tags
                                &[0, 1],    // drop tag 2 (outlier)
                                &[0, 2],    // drop tag 1 (good)
                            ];

                            for &subset in &cands {
                                let mut obj = Vec::with_capacity(subset.len() * 4);
                                let mut img = Vec::with_capacity(subset.len() * 4);
                                for &t_idx in subset {
                                    let base = t_idx * 4;
                                    obj.extend_from_slice(&stage.surface_pts_buf[base..base + 4]);
                                    img.extend_from_slice(&stage.undistorted_buf[base..base + 4]);
                                }

                                if let Some(fit) = solve_pnp_planar_fit(&obj, &img, &k) {
                                    if fit.mean_reproj_px <= 2.0 {
                                        let r_fit = rodrigues_to_rot(&fit.rvec);
                                        let mut anchor_err_sum = 0.0;
                                        for (p_obj, p_img) in stage.surface_pts_buf[..4].iter().zip(stage.undistorted_buf[..4].iter()) {
                                            let p_cam = r_fit * Vector3::new(f64::from(p_obj.0), f64::from(p_obj.1), 0.0) + fit.tvec;
                                            let u = k[(0, 0)] * (p_cam[0] / p_cam[2]) + k[(0, 2)];
                                            let v = k[(1, 1)] * (p_cam[1] / p_cam[2]) + k[(1, 2)];
                                            anchor_err_sum += (u - p_img.x).hypot(v - p_img.y);
                                        }
                                        let anchor_mean = anchor_err_sum / 4.0;
                                        if anchor_mean < lowest_anchor_err {
                                            lowest_anchor_err = anchor_mean;
                                            best_arm5_fit = Some((fit, anchor_mean));
                                        }
                                    }
                                }
                            }

                            if let Some((fit, anchor_err)) = best_arm5_fit {
                                let ok = anchor_err <= 0.85 && fit.mean_reproj_px <= 2.0;
                                let (rot_err, tvec_err, gaze_err) = eval_pose(&fit.rvec, &fit.tvec);
                                arm_sub_anchor.record(ok, rot_err, tvec_err, gaze_err, fit.mean_reproj_px);
                            }
                        }
                    }
                }
            }
        }

        println!("\n# Synthetic Ground-Truth Evaluation: Corner Tracking & Subset Elimination\n");
        println!("Evaluated across 180 3D ground-truth poses (Distances 450-1100 mm, Yaw +/-30 deg, Pitch +/-20 deg, Roll +/-10 deg)");
        println!("Neon reference pinhole (1600x1200), subpixel detector noise (0.25 px) vs edge tracking noise (0.75 px)\n");
        println!("| {:<42} | {:<16} | {:>7} | {:>7} | {:>7} | {:>9} | {:>7} | {:>7} | {:>9} | {:>4} |",
            "Regime", "Accepted / Total", "p50 Rot", "p90 Rot", "p99 Rot", "p50 Trans", "p50 Gaze", "p90 Gaze", "p50 Resid", "> 1°");
        println!("|{:-<44}|{:-<18}|{:-<9}|{:-<9}|{:-<9}|{:-<11}|{:-<9}|{:-<9}|{:-<11}|{:-<6}|",
            "", "", "", "", "", "", "", "", "", "");

        arm_gt2.print_row();
        arm_1d_1t.print_row();
        arm_sub_std.print_row();
        arm_sub_dof.print_row();
        arm_sub_anchor.print_row();

        assert!(arm_gt2.accepted > 150, "control arm must accept most valid poses");
        assert!(arm_1d_1t.accepted > 150, "clean 1d+1t arm must accept most valid poses");
        assert!(arm_sub_std.accepted > 150, "subset elimination must recover valid poses");
        assert!(arm_sub_anchor.accepted > 150, "anchor-consistent arm must recover valid poses");

        let mut r_control = arm_gt2.rot_errs.clone();
        r_control.sort_by(f64::total_cmp);
        let p50_ctrl = r_control[r_control.len() / 2];
        assert!(p50_ctrl < 0.50, "control p50 rot error should be < 0.50°, got {:.3}°", p50_ctrl);

        let mut r_anchor = arm_sub_anchor.rot_errs.clone();
        r_anchor.sort_by(f64::total_cmp);
        let p50_anchor = r_anchor[r_anchor.len() / 2];
        assert!(p50_anchor < 1.25, "anchor-consistent p50 rot error should be < 1.25°, got {:.3}°", p50_anchor);
    }
}

