//! `ForwardBlur`: the fallback, the carry it seeds from, and the one call the registration stage makes (`super`).

use std::collections::BTreeMap;

use crate::surface::Surface;

use super::pose_refiner::PoseRefiner;
use super::pyramid::Pyramid;
use super::template::{self, Grid};
use super::{exp_so3, log_so3, mul3, transpose3, IDENTITY};
use super::ForwardBlurConfig;

pub struct ForwardBlur {
    cfg: ForwardBlurConfig,
    grids: BTreeMap<u32, Grid>,
    pyr: Pyramid,
    refiner: PoseRefiner,
    /// Camera rotation accumulated since [`Self::carry_from`], from the frame's own image motion: the seed's whole provenance. A measurement, not a free parameter, which keeps a local fit safe against the layout's 233 px quasi-periodicity.
    carry: [[f64; 3]; 3],
    carry_from: Option<([f64; 3], [f64; 3])>,
    carried_frames: u32,
    /// Scene camera rolling-shutter readout as a fraction of this frame's interval, pushed by the registration stage (which owns the timestamps). `0.0` renders as a global shutter.
    readout: f64,
    stats: ForwardBlurStats,
}

/// What the fallback did, cumulative over the stage's life; read by bench harnesses (no recording depends on it). Every offered frame lands in exactly one bucket, and `recovered + refused_score == attempted`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ForwardBlurStats {
    pub attempted: u64,
    /// Frames that produced a pose above [`ForwardBlurConfig::min_score`].
    pub recovered: u64,
    /// Frames fitted but refused by the photometric gate: the cost of the method being wrong.
    pub refused_score: u64,
    /// Of [`Self::refused_score`], those the refiner could not score at all (fewer than three layout tags inside the frame): a fit that never happened, counted apart because the remedy differs (the seed put the surface where it could not be tested).
    pub refused_unscorable: u64,
    /// Summed best score over frames refused with a score: the mean says whether the gate shaves near misses or rejects noise.
    pub refused_score_sum: f64,
    /// Attempts by frames the seed has been carried since the last anchoring pose, bucketed `1, 2, 3, 4, 5-8, 9-16, 17-32, 33+`: is a refusal a cascade (a refused frame leaves the next seed staler)?
    pub attempts_by_age: [u64; 8],
    pub recovered_by_age: [u64; 8],
    /// Attempts by this frame's image motion: `<8, 8-16, 16-32, 32-64, 64-128, 128+` raw pixels. Control for [`Self::attempts_by_age`]: blur severity and seed age are confounded.
    pub attempts_by_motion: [u64; 6],
    pub recovered_by_motion: [u64; 6],
    /// Frames declined for want of an anchor (nothing detected yet, or the surface was swapped).
    pub skipped_no_seed: u64,
    /// Frames declined because the image was not moving (a still frame with no tags is a surface out of view).
    pub skipped_no_motion: u64,
}

/// A pose this fallback fitted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Recovered {
    pub rvec: [f64; 3],
    pub tvec: [f64; 3],
    /// Mean NCC between the blurred model and the frame's pixels: the gate it passed, standing where a detected pose has a residual. A correlation, not a distance.
    pub score: f64,
    /// Layout tags the fit was scored over, at least three (`PoseRefiner::score`); stands in for `pose_tag_count` (never the layout size, since an off-frame tag constrains nothing).
    pub tags: usize,
}

/// The solve's result, borrowed so the fallback can replace it in place (a struct because five `&mut` in a row get passed in the wrong order).
pub struct Solved<'a> {
    /// Rodrigues rotation of the frame's own solve, `None` if none; replaced on a recovery.
    pub rvec: &'a mut Option<nalgebra::Vector3<f64>>,
    pub tvec: &'a mut Option<nalgebra::Vector3<f64>>,
    pub distance_mm: &'a mut f64,
    /// RMS reprojection residual; cleared on a recovery (the new pose has no detected corners).
    pub reproj_px: &'a mut Option<f64>,
    /// Distinct layout tags constraining the pose; set to the tags the fit was scored over, keeping `projection`'s count gate meaningful.
    pub tag_count: &'a mut usize,
    /// Whether the pose came from the tracking fallback. Read, never written: a tracked pose is accepted by `projection` on one tag, but it is a prediction and never becomes a seed.
    pub tracked: bool,
}

impl ForwardBlur {
    /// Take a frame whose solve came up short and try to answer it; returns whether it did. Call on every frame: a detected frame re-anchors the carry, and a failed one still measured how far the image moved.
    #[allow(clippy::too_many_arguments)]
    pub fn apply(
        &mut self,
        solved: Solved<'_>,
        gray: &[u8],
        width: u32,
        height: u32,
        motion: Option<(f64, f64)>,
        surface: &Surface,
        camera_matrix: &nalgebra::Matrix3<f64>,
        distortion: &[f64],
        model: &crate::camera::DistortionModel,
    ) -> bool {
        // The carry takes every frame, before any branch that can return. Focal convention follows `projection::MotionCarry`, which integrates the same measurement.
        if let Some((dx, dy)) = motion {
            self.note_motion(dx, dy, 0.5 * (camera_matrix[(0, 0)] + camera_matrix[(1, 1)]));
        }
        // One condition, `projection`'s own: stand down exactly when the solve would be accepted, and re-anchor the carry on that same solve. Standing down on any pose offered the fallback 30 of 2154 frames and recovered 0 (a residual-refused or tracked solve both counted as "has a pose").
        //
        // Mirrored, not called: `vision` sits below `projection` (`layering.rs`). The four numbers are in `ForwardBlurConfig`, pinned against the gate in `projection`. A tracked pose is excluded on top: a prediction neither blocks a fit nor becomes a seed.
        let ceiling = if *solved.tag_count >= self.cfg.overdetermined_pose_tags {
            self.cfg.max_reproj_error_px_overdetermined
        } else {
            self.cfg.max_reproj_error_px
        };
        let accepted = !solved.tracked
            && *solved.tag_count >= self.cfg.min_pose_tags
            && solved.reproj_px.is_some_and(|e| e <= ceiling);
        if let (true, Some(r), Some(t)) = (accepted, solved.rvec.as_ref(), solved.tvec.as_ref()) {
            self.note_detected(&[r[0], r[1], r[2]], &[t[0], t[1], t[2]]);
            return false;
        }
        // No measurement is no evidence of blur: lands on the motion floor.
        let Some(got) = self.recover(
            gray, width, height, motion.unwrap_or((0.0, 0.0)), surface, camera_matrix,
            distortion, model,
        ) else {
            return false;
        };
        let rv = nalgebra::Vector3::new(got.rvec[0], got.rvec[1], got.rvec[2]);
        let tv = nalgebra::Vector3::new(got.tvec[0], got.tvec[1], got.tvec[2]);
        let plane = crate::camera::Pose::from_rvec_tvec(&rv, tv);
        *solved.distance_mm = plane.t.dot(&plane.plane_normal()).abs();
        *solved.rvec = Some(rv);
        *solved.tvec = Some(tv);
        // No detected corners, so no residual (the standing one belongs to the replaced solve). It passed a photometric gate instead: `projection` lets it past the residual gate on `SceneRegistration::forward_blurred`, and `poses.forward_blur` records it.
        *solved.reproj_px = None;
        *solved.tag_count = got.tags;
        true
    }

    #[must_use]
    pub fn new(cfg: ForwardBlurConfig, surface: &Surface) -> Self {
        Self {
            grids: template::grids_for(surface),
            pyr: Pyramid::new(),
            refiner: PoseRefiner::new(),
            carry: IDENTITY,
            carry_from: None,
            carried_frames: 0,
            readout: 0.0,
            stats: ForwardBlurStats::default(),
            cfg,
        }
    }

    /// This frame's rolling-shutter readout fraction ([`crate::vision::RollingShutter`]); the registration stage owns the number.
    pub fn set_rolling_shutter(&mut self, readout: f64) {
        self.readout = if readout.is_finite() { readout.max(0.0) } else { 0.0 };
    }

    #[must_use]
    pub fn config(&self) -> ForwardBlurConfig {
        self.cfg
    }

    #[must_use]
    pub fn stats(&self) -> ForwardBlurStats {
        self.stats
    }

    /// Re-resolve the tag grids for another surface; drops the carry (its anchor is a pose of the old plane).
    pub fn set_surface(&mut self, surface: &Surface) {
        self.grids = template::grids_for(surface);
        self.reset();
    }

    /// Drop the carry where the previous frame is not the previous frame in time.
    pub fn reset(&mut self) {
        self.carry = IDENTITY;
        self.carry_from = None;
        self.carried_frames = 0;
    }

    /// Fold one frame's global image motion into the carry. Call on every frame, first. `(dx, dy)` at the principal point is a camera rotation `(dy/f, -dx/f)`, as in `projection::MotionCarry`.
    pub fn note_motion(&mut self, dx: f64, dy: f64, focal_px: f64) {
        if !dx.is_finite() || !dy.is_finite() || !focal_px.is_finite() || focal_px.abs() < 1.0 {
            return;
        }
        self.carry = mul3(&self.carry, &exp_so3(&[dy / focal_px, -dx / focal_px, 0.0]));
        self.carried_frames = self.carried_frames.saturating_add(1);
    }

    /// The detector read this frame unaided: the carry re-anchors here.
    pub fn note_detected(&mut self, rvec: &[f64; 3], tvec: &[f64; 3]) {
        self.carry_from = Some((*rvec, *tvec));
        self.carry = IDENTITY;
        self.carried_frames = 0;
    }

    /// The seed: the last accepted pose carried forward by the motion since; `None` before the first.
    #[must_use]
    pub fn seed(&self) -> Option<([f64; 3], [f64; 3])> {
        let (cr, ct) = self.carry_from?;
        let ct_m = transpose3(&self.carry);
        let r = log_so3(&mul3(&ct_m, &exp_so3(&cr)));
        let t = [
            ct_m[0][0] * ct[0] + ct_m[0][1] * ct[1] + ct_m[0][2] * ct[2],
            ct_m[1][0] * ct[0] + ct_m[1][1] * ct[1] + ct_m[1][2] * ct[2],
            ct_m[2][0] * ct[0] + ct_m[2][1] * ct[1] + ct_m[2][2] * ct[2],
        ];
        Some((r, t))
    }

    /// Fit a pose to this frame (`motion` is its global image motion, raw pixels). `None` when there is no seed, too little blur, or the fit missed [`ForwardBlurConfig::min_score`]. A recovered pose re-anchors the carry: every frame fits its own pixels, so nothing compounds along a run (error rises then plateaus, hence no run cap).
    pub fn recover(
        &mut self,
        gray: &[u8],
        width: u32,
        height: u32,
        motion: (f64, f64),
        surface: &Surface,
        camera_matrix: &nalgebra::Matrix3<f64>,
        distortion: &[f64],
        model: &crate::camera::DistortionModel,
    ) -> Option<Recovered> {
        let mag = motion.0.hypot(motion.1);
        if !mag.is_finite() || mag < self.cfg.motion_floor_px {
            self.stats.skipped_no_motion += 1;
            return None;
        }
        let Some(seed) = self.seed() else {
            self.stats.skipped_no_seed += 1;
            return None;
        };
        self.stats.attempted += 1;
        let age = age_bucket(self.carried_frames);
        self.stats.attempts_by_age[age] += 1;
        let mbin = motion_bucket(mag);
        self.stats.attempts_by_motion[mbin] += 1;
        let (w, h) = (width as usize, height as usize);
        self.pyr.build(gray, w, h, self.cfg.levels);
        let dir = (motion.0 / mag, motion.1 / mag, mag);
        // The shear the detector path undoes, applied the other way: tags are rendered where a row-by-row sensor would have recorded them.
        let shutter = crate::vision::RollingShutter::new(
            self.readout,
            Some(motion),
            camera_matrix,
            height,
        );
        let out = self.refiner.refine(
            seed,
            surface,
            &self.grids,
            camera_matrix,
            distortion,
            model,
            &self.pyr,
            gray,
            w,
            h,
            dir,
            &shutter,
            &self.cfg,
        );
        match out {
            Some((rvec, tvec, score, tags)) if score >= self.cfg.min_score => {
                self.stats.recovered += 1;
                self.stats.recovered_by_age[age] += 1;
                self.stats.recovered_by_motion[mbin] += 1;
                self.note_detected(&rvec, &tvec);
                Some(Recovered { rvec, tvec, score, tags })
            }
            Some((_, _, score, _)) => {
                self.stats.refused_score += 1;
                self.stats.refused_score_sum += score;
                None
            }
            None => {
                self.stats.refused_score += 1;
                self.stats.refused_unscorable += 1;
                None
            }
        }
    }
}


/// Buckets of [`ForwardBlurStats::attempts_by_motion`].
fn motion_bucket(mag: f64) -> usize {
    match mag {
        m if m < 8.0 => 0,
        m if m < 16.0 => 1,
        m if m < 32.0 => 2,
        m if m < 64.0 => 3,
        m if m < 128.0 => 4,
        _ => 5,
    }
}

/// Buckets of [`ForwardBlurStats::attempts_by_age`].
fn age_bucket(frames: u32) -> usize {
    match frames {
        0 | 1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5..=8 => 4,
        9..=16 => 5,
        17..=32 => 6,
        _ => 7,
    }
}
