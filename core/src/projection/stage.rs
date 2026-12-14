//! `ProjectionStage`: per-device stage that installs accepted poses and projects each gaze sample against the anchor nearest its device time.

use super::*;

/// Gaze pixel → ray through `K⁻¹` → plane positioned by the video pose. No inter-frame head-motion compensation.
///
/// **Known limit**: between frames (~33 ms at 30 Hz) uncompensated head rotation costs up to ~3.3° at 100 °/s (~4.6 cm at 80 cm). Quote it in any paper using the live output.
///
/// A zero-order hold errs `|ω|·|Δt|` in either direction (two-sided gate, different numbers per side); a bracketed sample is interpolated where the bracket is admitted ([`bracket_admitted`]).
pub struct ProjectionStage {
    pub device_id: u32,

    /// Per-frame image motion carrying a held anchor through a gap ([`MotionCarry`]).
    motion: MotionCarry,
    /// Rotation path length, degrees, a carried sample may sweep before refusal. `None`: carry off.
    motion_budget_deg: Option<f64>,

    /// Accepted poses, oldest first, at most [`POSE_RING_LEN`]; only `update_spatial_truth` writes, after every gate.
    ///
    /// One ring per surface (`SceneRegistration::surface`); chosen by device time. Ascending order comes from the `OutOfOrder` guard.
    pub(super) poses: Vec<PoseRing>,

    /// Each surface's extent, ring order. Empty (one-ring harness): the only ring is the answer.
    sizes: Vec<SurfaceSize>,

    pub(super) k_inv: Matrix3<f64>,

    /// Staleness gate; set from `DetectionConfig::max_pose_age_ms` before start (session contract).
    pub(super) max_pose_age_seconds: f64,

    /// Lead gate magnitude (>= 0); same contract.
    pub(super) max_pose_lead_seconds: f64,

    /// Residual gate while the fit is weakly constrained; same contract.
    pub(super) max_reproj_error_px: f64,

    /// Residual gate once over-determined; `None`: `max_reproj_error_px` at every tag count.
    pub(super) max_reproj_error_px_overdetermined: Option<f64>,

    /// Minimum tags; 0 disables.
    pub(super) min_pose_tags: usize,

    /// Samples refused Stale (video missed frames) or Lead (no pose at or before the sample in the ring).
    ///
    /// Relaxed atomics on refusal branches only, so `project_gaze` takes `&self`; diagnostics, never control.
    pub(super) n_refused_stale: AtomicU64,
    pub(super) n_refused_lead: AtomicU64,

    /// Largest refused lead, microseconds (0 = none): 6 ms is jitter, 2 s a mapping fault. `fetch_max`.
    pub(super) worst_lead_us: AtomicU64,

    /// Samples with an interpolated anchor: provenance, not loss.
    pub(super) n_interpolated: AtomicU64,

    /// Gaze-to-scene lag added to every gaze stamp before anchor choice, microseconds; measured by `validation::LagScore`, set by the app. Atomic: set under the read lock the 200 Hz path holds; zero until applied.
    scene_lag_us: std::sync::Arc<AtomicI64>,

    /// Samples whose anchor was carried by image motion: provenance, denominator for `carried_deg`.
    pub(super) n_carried: AtomicU64,
}

impl ProjectionStage {
    /// Fails on a non-finite or singular camera matrix ([`ProjectionError`]).
    pub fn new(blueprint: &DeviceBlueprint) -> Result<Self, ProjectionError> {
        let device_id = blueprint.device_id_numeric;
        let k = blueprint.calibration.camera_matrix;
        if !k.iter().all(|v| v.is_finite()) {
            return Err(ProjectionError::NonFiniteCameraMatrix { device_id });
        }
        let k_inv = k
            .try_inverse()
            .ok_or(ProjectionError::SingularCameraMatrix { device_id })?;

        let f = 0.5 * (k[(0, 0)] + k[(1, 1)]);
        Ok(Self {
            device_id: blueprint.device_id_numeric,
            motion: MotionCarry::new(f),
            motion_budget_deg: None,
            poses: vec![PoseRing::new()],
            sizes: Vec::new(),
            k_inv,
            max_pose_age_seconds: MAX_POSE_AGE_SECONDS,
            max_pose_lead_seconds: MAX_POSE_LEAD_SECONDS,
            max_reproj_error_px: MAX_REPROJ_ERROR_PX,
            max_reproj_error_px_overdetermined: Some(MAX_REPROJ_ERROR_PX_OVERDETERMINED),
            min_pose_tags: MIN_POSE_TAGS,
            n_refused_stale: AtomicU64::new(0),
            n_refused_lead: AtomicU64::new(0),
            worst_lead_us: AtomicU64::new(0),
            n_interpolated: AtomicU64::new(0),
            n_carried: AtomicU64::new(0),
            scene_lag_us: std::sync::Arc::new(AtomicI64::new(0)),
        })
    }

    /// The stage as the live pipeline runs it: one ring per surface, the profile's gates ([`ProjectionConfig::for_live`], what the manifest records) and motion budget, the device's scene-lag handle. Pipeline and live-path benches share it; benches override after.
    ///
    /// # Errors
    ///
    /// As [`Self::new`].
    pub fn for_live(
        blueprint: &DeviceBlueprint,
        setup: &RegistrationSetup,
        scene_lag: Arc<AtomicI64>,
    ) -> Result<Self, ProjectionError> {
        Ok(Self::new(blueprint)?
            .with_surfaces(setup.surfaces.as_slice().iter().map(Surface::size).collect())
            .with_config(ProjectionConfig::for_live(&setup.detection))
            .with_motion_budget_deg(Some(setup.detection.motion_budget_deg))
            .with_scene_lag(scene_lag))
    }

    /// One ring per surface plus the extents that choose between them.
    #[must_use]
    pub fn with_surfaces(mut self, sizes: Vec<SurfaceSize>) -> Self {
        if !sizes.is_empty() {
            self.poses = sizes.iter().map(|_| PoseRing::new()).collect();
            self.sizes = sizes;
        }
        self
    }

    #[must_use]
    pub fn surface_count(&self) -> usize {
        self.poses.len()
    }

    /// Rotation path length, degrees, a held anchor may be carried across. Non-finite, zero or negative collapses to `None` (off): a zero budget would look like carry-on while refusing everything.
    #[must_use]
    pub fn with_motion_budget_deg(mut self, budget: Option<f64>) -> Self {
        self.motion_budget_deg = budget.filter(|b| b.is_finite() && *b > 0.0);
        self
    }

    /// Staleness gate; session contract, call before projecting. NaN and negatives collapse to `0.0` (strict: NaN would silently disable the gate); `INFINITY` is the offline opt-out.
    #[must_use]
    pub fn with_max_pose_age_seconds(mut self, age_seconds: f64) -> Self {
        // `f64::max` returns the non-NaN operand: NaN and negatives become 0.0.
        self.max_pose_age_seconds = age_seconds.max(0.0);
        self
    }

    /// Lead gate, a magnitude clamped to >= 0 here, off the 200 Hz path (negative would demand a minimum age). NaN collapses to `0.0` (refuse every lead); `INFINITY` is the offline opt-out.
    #[must_use]
    pub fn with_max_pose_lead_seconds(mut self, lead_seconds: f64) -> Self {
        self.max_pose_lead_seconds = lead_seconds.max(0.0);
        self
    }

    /// Non-finite or non-positive disables the residual gate.
    #[must_use]
    pub fn config(&self) -> ProjectionConfig {
        ProjectionConfig {
            max_pose_age_s: self.max_pose_age_seconds,
            max_pose_lead_s: self.max_pose_lead_seconds,
            max_reproj_error_px: self.max_reproj_error_px,
            max_reproj_error_px_overdetermined: self.max_reproj_error_px_overdetermined,
            min_pose_tags: self.min_pose_tags,
        }
    }

    #[must_use]
    pub fn with_config(self, cfg: ProjectionConfig) -> Self {
        self.with_max_pose_age_seconds(cfg.max_pose_age_s)
            .with_max_pose_lead_seconds(cfg.max_pose_lead_s)
            .with_max_reproj_error_px(cfg.max_reproj_error_px)
            .with_max_reproj_error_px_overdetermined(cfg.max_reproj_error_px_overdetermined)
            .with_min_pose_tags(cfg.min_pose_tags)
    }

    /// One ceiling for every tag count; clears the over-determined ceiling so the degeneracy tier's `INFINITY` sees the solver before *any* gate. To keep two levels follow with [`Self::with_max_reproj_error_px_overdetermined`], as [`Self::with_config`] does.
    pub fn with_max_reproj_error_px(mut self, max_px: f64) -> Self {
        self.max_reproj_error_px = max_px;
        self.max_reproj_error_px_overdetermined = None;
        self
    }

    /// `None`: one ceiling at every tag count (not 'stricter': pass `Some(self.max_reproj_error_px)`).
    #[must_use]
    pub fn with_max_reproj_error_px_overdetermined(mut self, max_px: Option<f64>) -> Self {
        self.max_reproj_error_px_overdetermined = max_px;
        self
    }

    /// `0` accepts any tag count, including single-tag poses with uninformative residual.
    #[must_use]
    pub fn with_min_pose_tags(mut self, min_tags: usize) -> Self {
        self.min_pose_tags = min_tags;
        self
    }

    #[must_use]
    pub fn min_pose_tags(&self) -> usize {
        self.min_pose_tags
    }

    /// Stale gate in force, seconds (the live pose-latency chart draws it).
    #[must_use]
    pub fn max_pose_age_seconds(&self) -> f64 {
        self.max_pose_age_seconds
    }

    // -- Writer (needs &mut self → write-lock) ----------------------------------

    /// Adopt the pose if it survives the gates ([`PoseUpdate`]); the previous anchor is untouched otherwise.
    pub fn update_spatial_truth(&mut self, video_packet: &SceneRegistration) -> PoseUpdate {
        // The motion integral takes **every** frame before any gate: frames with no pose still measured the motion a carried anchor must cross. No motion is a stream break. Its ordering guard makes duplicates (one per surface) no-ops.
        self.motion.push(video_packet.timestamp, video_packet.image_motion);

        // A surface this stage was not built for: unreachable live.
        let Some(ring) = self.poses.get(usize::from(video_packet.surface)) else {
            return PoseUpdate::NoPose;
        };

        // Out-of-order guard against the *newest* pose; keeps `PoseRing` sorted for `bracket`. A non-finite stamp passes NaN comparisons and would poison every later frame, so it is refused here.
        if !video_packet.timestamp.0.is_finite() {
            return PoseUpdate::OutOfOrder;
        }
        if let Some(pose) = ring.newest() {
            if video_packet.timestamp <= pose.device_ts {
                return PoseUpdate::OutOfOrder;
            }
        }

        let (Some(rvec), Some(tvec)) = (video_packet.rvec, video_packet.tvec) else {
            return PoseUpdate::NoPose;
        };

        // Count gate first: it decides whether the residual means anything. A 3-DoF locked pose may have one tag iff `tracked`.
        let is_tracked_single_tag = video_packet.tracked && video_packet.pose_tag_count == 1;
        if self.min_pose_tags > 0 && video_packet.pose_tag_count < self.min_pose_tags && !is_tracked_single_tag {
            return PoseUpdate::UnderdeterminedFit {
                pose_tag_count: video_packet.pose_tag_count,
            };
        }

        // Residual gate. `None` residual = a correspondence at Z ≈ 0, degenerate: rejected (`MAX_REPROJ_ERROR_PX`).
        // Ceiling depends on tag count ([`MAX_REPROJ_ERROR_PX_OVERDETERMINED`]).
        // A **forward-blurred** pose bypasses it: no detected corners, so no residual (the packet's belonged to the replaced under-determined solve). It faced a photometric gate instead; `forward_blurred` keeps the populations separable (`poses.forward_blur`, `analysis::reproject::pose_accepted`). The count gate still applies.
        let ceiling = reproj_ceiling_px(&self.config(), video_packet.pose_tag_count);
        let gate_on = ceiling.is_finite() && ceiling > 0.0 && !video_packet.forward_blurred;
        if gate_on {
            match video_packet.reprojection_error_px {
                Some(err) if err <= ceiling => {}
                other => return PoseUpdate::HighResidual { reproj_err_px: other },
            }
        }

        self.poses[usize::from(video_packet.surface)]
            .push(SurfacePose::new(rvec, tvec, video_packet.timestamp));
        PoseUpdate::Accepted
    }

    // -- Reader (needs only &self → read-lock) ----------------------------------

    /// Gaze packet to surface coordinates plus the provenance of the anchor plane.
    ///
    /// # Anchor selection: by device time, never arrival
    ///
    /// Which poses are installed when a sample arrives is a network property; Neon's bursty gaze delivery ([`MAX_POSE_LEAD_SECONDS`]) reorders them. Newest-installed selection refused 13.1 % of one session's samples. Outcomes, in order:
    ///
    /// 1. **Bracketed**: a pose at or before and another after, admitted by [`bracket_admitted`] (span <= [`MAX_BRACKET_SPAN_SECONDS`], or the sample within `max_pose_age_seconds` of either endpoint): slerp + lerp; [`Projection::interpolated_to_device_ts`] names the later endpoint. Not admitted: as if no later pose (carry or Stale).
    /// 2. **Held**: one usable pose: earlier within `max_pose_age_seconds`, or later within `max_pose_lead_seconds`.
    /// 3. **Refused**: `Err(Refusal)`; Stale and Lead are counted ([`Self::refused_stale_count`], [`Self::refused_lead_count`], [`Self::worst_refused_pose_lead_seconds`]); [`Self::anchor_device_ts`] gives the signed age.
    ///
    /// # A hold's gates and a bracket's bound differ
    ///
    /// A hold errs `|ω|·Δt`, first order in distance to the pose (~11° at 110 ms, 100 °/s). A bracket errs by the trajectory's departure from the chord, ~`|α|·S²/8` (~3.5° at 167 ms, 1000 °/s²). One budget cannot serve both: the age gate never shrinks a bracket. Over 327 085 samples the bracketing arms reach p95 0.000° vs 1.835° for the mostly-holding live path. Spans reach seconds when tags are lost (head turned away): there the chord is a guess, so only [`MAX_BRACKET_SPAN_SECONDS`] or a near endpoint admits it. The age reach on the later endpoint applies inside a bracket only; a hold on a future pose stays under `max_pose_lead_seconds`. Endpoint ages stay recorded for offline re-gating.
    ///
    /// `&self` under `RwLock::read()`: never blocks the video writer.
    ///
    /// # Several surfaces
    ///
    /// Projected on every surface's ring, one result kept (`SurfaceRank::pick`: inside and nearest, nested near-coplanar smallest, else least miss, unclamped). All refused: first non-`NoAnchor` reason, counted once. All answers: [`Self::project_all`].
    pub fn project_gaze(&self, gaze_packet: &GazeSample) -> Result<Projection, Refusal> {
        self.project_all(gaze_packet).chosen
    }

    /// [`Self::project_gaze`] plus every surface's own answer and the eye angles, computed once. The one implementation; `project_gaze` is its `chosen`, so a bench judging one judges both.
    ///
    /// A tracker-invalid sample is not projected: every surface answers [`Refusal::Invalid`], eye angles NaN, nothing counted.
    #[must_use]
    pub fn project_all(&self, gaze_packet: &GazeSample) -> GazeProjection {
        let n = self.poses.len();
        if gaze_packet.valid == Some(false) {
            let mut out = GazeProjection::new([f64::NAN; 2], n);
            for i in 0..n {
                out.set(i, Err(Refusal::Invalid));
            }
            out.chosen = Err(Refusal::Invalid);
            return out;
        }
        let eye_deg = if gaze_packet.lens_refused {
            [f64::NAN; 2]
        } else {
            eye_angles_deg(&self.k_inv, gaze_packet.x, gaze_packet.y)
        };
        let mut out = GazeProjection::new(eye_deg, n);
        let mut ranks = [None; crate::surface::MAX_SURFACES];
        let mut miss: Option<Miss> = None;
        // One lag for every surface so the rank compares planes anchored at one instant.
        let lag_s = self.scene_lag_s();
        for (i, ring) in self.poses.iter().enumerate() {
            match self.project_on(ring, gaze_packet, lag_s) {
                Ok((mut p, plane)) => {
                    // Bounded by MAX_SURFACES through SurfaceSet::validate.
                    #[allow(clippy::cast_possible_truncation)]
                    {
                        p.surface = i as u8;
                    }
                    out.set(i, Ok(p));
                    if let Some(r) = ranks.get_mut(i) {
                        *r = Some(SurfaceRank::new(self.sizes.get(i), &plane, p.x_mm, p.y_mm));
                    }
                }
                Err(m) => {
                    out.set(i, Err(m.refusal));
                    if miss.is_none_or(|k| k.refusal == Refusal::NoAnchor) {
                        miss = Some(m);
                    }
                }
            }
        }
        let chosen = SurfaceRank::pick(&ranks).and_then(|i| out.surfaces().get(i)).and_then(|a| a.as_ref().ok()).copied();
        if let Some(p) = chosen {
            if p.interpolated_to_device_ts.is_some() {
                self.n_interpolated.fetch_add(1, Ordering::Relaxed);
            }
            if p.carried_deg.is_some() {
                self.n_carried.fetch_add(1, Ordering::Relaxed);
            }
            out.chosen = Ok(p);
            return out;
        }
        let m = miss.unwrap_or(Miss { refusal: Refusal::NoAnchor, lead_us: 0 });
        match m.refusal {
            Refusal::Stale => {
                self.n_refused_stale.fetch_add(1, Ordering::Relaxed);
            }
            Refusal::Lead => {
                self.n_refused_lead.fetch_add(1, Ordering::Relaxed);
                self.worst_lead_us.fetch_max(m.lead_us, Ordering::Relaxed);
            }
            // Not temporal refusals: nothing to count against.
            Refusal::NoAnchor | Refusal::OffPlane | Refusal::Invalid => {}
        }
        out.chosen = Err(m.refusal);
        out
    }

    /// One given surface by the same anchor rules, whatever the rank would pick (validation scores a sample just past the validation surface's edge). Counts nothing.
    #[must_use]
    pub fn project_on_surface(&self, gaze_packet: &GazeSample, surface: u8) -> Option<Projection> {
        if gaze_packet.valid == Some(false) {
            return None;
        }
        let ring = self.poses.get(usize::from(surface))?;
        let (mut p, _) = self.project_on(ring, gaze_packet, self.scene_lag_s()).ok()?;
        p.surface = surface;
        Some(p)
    }

    /// Read the lag from `handle`, which the caller keeps and writes.
    #[must_use]
    pub fn with_scene_lag(mut self, handle: Arc<AtomicI64>) -> Self {
        self.scene_lag_us = handle;
        self
    }

    /// Apply a measured gaze-to-scene lag, seconds, from the next sample on. Non-finite is ignored.
    pub fn set_scene_lag_s(&self, lag_s: f64) {
        if lag_s.is_finite() {
            #[allow(clippy::cast_possible_truncation)]
            self.scene_lag_us.store((lag_s * 1e6).round() as i64, Ordering::Relaxed);
        }
    }

    #[must_use]
    pub fn scene_lag_s(&self) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let us = self.scene_lag_us.load(Ordering::Relaxed) as f64;
        us / 1e6
    }

    /// One surface's answer by the anchor rules of [`Self::project_gaze`], with the plane it was projected on (the rank measures the miss on it). Counts nothing (only the kept answer is counted). `lag_s` is [`Self::scene_lag_s`], read once per sample.
    #[inline]
    fn project_on(&self, ring: &PoseRing, gaze_packet: &GazeSample, lag_s: f64) -> Result<(Projection, SurfacePose), Miss> {
        // The sample's instant on the scene clock: stamp plus lag. Every age, lead and bracket is taken on it.
        let ts = DeviceTime(gaze_packet.timestamp.secs() + lag_s);
        let (before, after) = ring.bracket(ts);

        // The two stamps come from independently fitted per-media RTP→Unix mappings, so the sign of their difference carries information.
        // A bracket too wide, with the sample far from both ends, is a guess across unobserved motion: drop the later pose, so carry or the hold gate decides (`project_gaze` doc).
        let after = after.filter(|a| before.is_none_or(|b| bracket_admitted(b.device_ts, a.device_ts, ts, self.max_pose_age_seconds)));
        match (before, after) {
            // Admitted bracket: interpolated. The ring is strictly ascending, so `a` is after `b`.
            (Some(b), Some(a)) => {
                let anchor = b.interpolate(a, ts);
                let (x_mm, y_mm, _, metric) = anchor
                    .project_metric(&self.k_inv, gaze_packet.x, gaze_packet.y)
                    .ok_or(Miss::OFF_PLANE)?;
                Ok((
                    Projection {
                        surface: 0,
                        x_mm,
                        y_mm,
                        metric,
                        used_pose_device_ts: b.device_ts,
                        interpolated_to_device_ts: Some(a.device_ts),
                        carried_deg: None,
                    },
                    anchor,
                ))
            }
            // Not bracketed: zero-order hold on the one pose in reach; here the freshness gates bite. Earlier pose within `max_pose_age_seconds`: the ordinary case between frames.
            (Some(b), None) => {
                // The carry first: where the image says how far the head turned since this pose, that beats holding still or refusing; its budget is rotation, not the clock.
                // The image only measures up to the newest frame; past that the path is frozen (a hold), so that tail faces the hold's age gate (else a seconds-stale plane would be labelled barely carried). Too long a tail falls through to the hold below, which refuses it as Stale.
                if let Some(budget) = self.motion_budget_deg {
                    if let Some((c, path, _)) = self
                        .motion
                        .between(b.device_ts, ts)
                        .filter(|&(_, _, measured_to)| ts - measured_to <= self.max_pose_age_seconds)
                    {
                        let deg = path.to_degrees();
                        if deg <= budget {
                            return self.carry(gaze_packet, b, &c, deg);
                        }
                        // Swept too far to trust: counted as Stale (the plane is no longer where it was).
                        return Err(Miss::STALE);
                    }
                }
                if ts - b.device_ts <= self.max_pose_age_seconds {
                    return self.hold(gaze_packet, b);
                }
                Err(Miss::STALE)
            }
            // Only a future pose: holding one is limited by `max_pose_lead_seconds` (one RTP tick), not the sampling budget.
            (None, Some(a)) => {
                if a.device_ts - ts <= self.max_pose_lead_seconds {
                    return self.hold(gaze_packet, a);
                }
                Err(Miss::lead(a.device_ts - ts))
            }
            // No pose ever accepted: not a temporal refusal; counting it would inflate both figures for the whole pre-registration stretch.
            (None, None) => Err(Miss { refusal: Refusal::NoAnchor, lead_us: 0 }),
        }
    }

    /// Zero-order hold against one pose, on the plane pre-computed at build. Off the interpolating branch: no quaternion arithmetic.
    #[inline]
    fn hold(&self, gaze_packet: &GazeSample, pose: &SurfacePose) -> Result<(Projection, SurfacePose), Miss> {
        let (x_mm, y_mm, _, metric) = pose
            .project_metric(&self.k_inv, gaze_packet.x, gaze_packet.y)
            .ok_or(Miss::OFF_PLANE)?;
        Ok((
            Projection {
                surface: 0,
                x_mm,
                y_mm,
                metric,
                used_pose_device_ts: pose.device_ts,
                interpolated_to_device_ts: None,
                carried_deg: None,
            },
            *pose,
        ))
    }

    /// Hold with the plane first rotated by the image-measured camera motion `c` since the pose's frame (`R' = Cᵀ R`, `t' = Cᵀ t`). Off [`Self::hold`]: no budget, no cost.
    ///
    /// `used_pose_device_ts` still names the anchor (offline re-projection must find it); `carried_deg` says the plane was moved.
    #[inline]
    fn carry(
        &self,
        gaze_packet: &GazeSample,
        pose: &SurfacePose,
        c: &Matrix3<f64>,
        carried_deg: f64,
    ) -> Result<(Projection, SurfacePose), Miss> {
        let ct = c.transpose();
        let p = pose.pose();
        let moved = SurfacePose::from_pose(
            Pose::from_parts(ct * p.r, ct * p.t),
            pose.device_ts,
        );
        let (x_mm, y_mm, _, metric) = moved
            .project_metric(&self.k_inv, gaze_packet.x, gaze_packet.y)
            .ok_or(Miss::OFF_PLANE)?;
        Ok((
            Projection {
                surface: 0,
                x_mm,
                y_mm,
                metric,
                used_pose_device_ts: pose.device_ts,
                interpolated_to_device_ts: None,
                carried_deg: Some(carried_deg),
            },
            moved,
        ))
    }

    // -- Diagnostics (all `&self`, all off the accepting hot path) --------------

    /// Device-Unix timestamp of the newest retained pose, `None` before the first. Lets a caller record the signed age a sample was refused for (51 ms stale vs 5 s, stale vs lead). The *newest*, deliberately: an operator-facing "how far has registration got".
    #[must_use]
    pub fn anchor_device_ts(&self) -> Option<DeviceTime> {
        self.poses
            .iter()
            .filter_map(|r| r.newest().map(|p| p.device_ts))
            .max_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// Samples projected against an interpolated anchor. Monotonic.
    ///
    /// High is not bad: bursty gaze delivery gives most samples a pose on both sides.
    #[must_use]
    pub fn interpolated_count(&self) -> u64 {
        self.n_interpolated.load(Ordering::Relaxed)
    }

    /// Samples refused because the anchor was older than `max_pose_age_seconds`. Monotonic.
    #[must_use]
    pub fn refused_stale_count(&self) -> u64 {
        self.n_refused_stale.load(Ordering::Relaxed)
    }

    /// Samples refused because the only pose in reach led them by more than `max_pose_lead_seconds`. Monotonic.
    ///
    /// Should be small (bursts bracket instead). A sustained fraction with healthy `clock_sync` means the ring does not reach back far enough; ~100 % with a stationary gaze dot is the frozen-anchor failure ([`MAX_POSE_LEAD_SECONDS`]).
    #[must_use]
    pub fn refused_lead_count(&self) -> u64 {
        self.n_refused_lead.load(Ordering::Relaxed)
    }

    /// Largest lead on a refusal, seconds; `None` until one. Quantised to microseconds.
    #[must_use]
    pub fn worst_refused_pose_lead_seconds(&self) -> Option<f64> {
        if self.n_refused_lead.load(Ordering::Relaxed) == 0 {
            return None;
        }
        // Attribute on a `let`: on the tail expression it is unstable.
        #[allow(clippy::cast_precision_loss)]
        let lead_seconds = self.worst_lead_us.load(Ordering::Relaxed) as f64 * 1e-6;
        Some(lead_seconds)
    }
}

/// Why one surface could not answer, with the lead it was refused for (zero unless `Lead`), so the stage can record the worst once no surface answered.
#[derive(Clone, Copy)]
struct Miss {
    refusal: Refusal,
    lead_us: u64,
}

impl Miss {
    const OFF_PLANE: Self = Self { refusal: Refusal::OffPlane, lead_us: 0 };
    const STALE: Self = Self { refusal: Refusal::Stale, lead_us: 0 };

    #[cold]
    fn lead(lead_s: f64) -> Self {
        // `as u64` saturates and maps NaN to 0, so an absurd timestamp cannot wrap small.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let lead_us = (lead_s * 1e6) as u64;
        Self { refusal: Refusal::Lead, lead_us }
    }
}
