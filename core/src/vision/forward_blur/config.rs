//! `ForwardBlurConfig`: what the forward-blur fallback may spend, and its one gate.

/// Tuning for [`super::ForwardBlur`], deliberately small: three more gates (held-out tag, constellation-movement cap, run cap) measured nothing, because the optimiser is local, its seed is a measurement, and every frame fits its own pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ForwardBlurConfig {
    /// Photometric score a fit must reach to be believed. 0.45, not ESM-Blur's 0.8 (Park, Lepetit & Woo 2009): that came from sharp frames, while on the frames this fallback serves the score at the bracketed truth is p50 0.309 (NCC falls with blur whatever the pose), so 0.8 is unreachable.
    ///
    /// 3308 frames, fitted poses vs bracketing detected poses: gate 0.80 registers 82.0 %, 0.60 89.5 %, 0.45 91.9 %, 0.35 92.2 %. The error median does not move (5.6 mm at every gate); a lower gate admits more of the same pose on frames that had none, only the tail widens (p90 22.7 to 30.9 mm, partly the interpolated answer key). Without a fit these frames get a held plane at 18.98 deg p50 or a carried one at 5.01 deg; a fitted pose is 1.6 deg.
    pub min_score: f64,
    /// Gauss-Newton iterations per pyramid level: a ceiling; [`Self::min_score_gain`] usually ends a level. Accuracy is flat from 30 down to 3 while cost is linear (19.2 ms to 3.7 ms); cheapen via the gain test, not by lowering this.
    pub max_iterations: u32,
    /// Stop a level once an accepted step improves the score by less than this (0.01; `0.0` runs the full budget). Accuracy is flat from 30 iterations down to 2, so later iterations re-decide a converged pose.
    ///
    /// 3308 frames: a fixed cut gives up frames that needed the third step (1 iteration: 2999 accepted vs 3044 at 3), while a convergence test takes time from frames that had finished (gain 0.01: 3049 accepted, 2.69 ms mean, 5.88 ms p95, vs 3044, 3.39, 7.39 at 0). Five sessions: +4 accepted net, -4 to -21 % of the registration stage and -13 to -27 % of its p95, accuracy unchanged (err p50 2.2 to 2.3 mm). 0.05 is past the knee (-9 frames for 0.24 ms).
    ///
    /// Not in the manifest, like [`Self::min_score`]: a convergence test inside a fallback, not a policy about what counts as data.
    pub min_score_gain: f64,
    /// Tags that must project into the frame before a pose is scored. 3, against the detector path's `MIN_POSE_TAGS` of 2: one pose must explain the constellation and two tags do not constrain that claim.
    ///
    /// Measured: 2 looks like free yield (+41 frames, +2.3 pp on one session) and bracketed accuracy does not move, but that measurement is blind here (a frame with under three tags rarely has accepted poses either side; one of the 41 entered the sample). On what the consumer receives (`bench_yeet`, `live`, fixated centre, head moving): no-projection 7.89 % to 6.67 %, but jump p99 43.82 to 53.12 (+10-21 % across three sessions), off-surface 19.8 to 20.9 %, err p50 83.2 to 84.3. A two-tag photometric fit is under-constrained and it shows on delivery, not accuracy.
    pub min_score_tags: usize,
    /// Pyramid levels, coarsest first. The tag is ~50 px, so L2 (~12 px) is as coarse as still discriminates: the peak survives further, the drop away from it that a search needs does not.
    pub levels: u32,
    /// Fraction of the frame interval the shutter is open (ESM-Blur's `a`); scales the template's Jacobian and is the whole blur correction. Exposure measures ~17 ms of a 33 ms frame, so 0.5 (not derived from the recording).
    pub exposure: f64,
    /// Below this inter-frame image motion the stage does not run (a still frame with no tags is a surface out of view).
    pub motion_floor_px: f64,
    /// Distinct layout tags a detected solve needs before it may re-anchor the carry (the caller's `MIN_POSE_TAGS`). Gates what the fit may start from: the anchor must be a pose the acceptance policy admitted, the population the bench measured.
    pub min_pose_tags: usize,
    /// Tag count at or above which [`Self::max_reproj_error_px_overdetermined`] applies (the caller's `OVERDETERMINED_POSE_TAGS`).
    pub overdetermined_pose_tags: usize,
    /// Residual ceiling for an over-determined solve (the caller's `MAX_REPROJ_ERROR_PX_OVERDETERMINED`).
    ///
    /// All four mirror the acceptance policy because the fallback must answer as `projection` would: will this frame have an accepted anchor without me? Too strict replaces a good pose with an ~8 mm fit; too loose stands down on frames `projection` refuses. Mirroring only the 2.0 px ceiling offered the fallback 30 of 2154 frames and the path delivered nothing.
    pub max_reproj_error_px_overdetermined: f64,
    /// Residual at or under which a solve below [`Self::overdetermined_pose_tags`] is accepted (the caller's `MAX_REPROJ_ERROR_PX`). Passed in because `projection` sits above `vision` (`layering.rs`) and a `projection` test pins them.
    pub max_reproj_error_px: f64,
}

impl Default for ForwardBlurConfig {
    fn default() -> Self {
        Self {
            min_score: 0.45,
            max_iterations: 3,
            min_score_gain: 0.01,
            min_score_tags: 3,
            levels: 3,
            exposure: 0.5,
            motion_floor_px: 4.0,
            min_pose_tags: 2,
            overdetermined_pose_tags: 4,
            max_reproj_error_px: 2.0,
            max_reproj_error_px_overdetermined: 6.0,
        }
    }
}
