//! `TrackingConfig` / `TrackingMethod`: what a caller supplies to switch the registration stage's tracking fallback on, and which one.

/// Which tracking strategy to deploy when detection comes up short under motion blur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum TrackingMethod {
    /// 1-tag 3-DoF planar lock (normal and depth locked from the prior).
    #[default]
    PlanarLock,
    Corner,
}

/// What a caller must supply to switch tracking on: the gates it judges the pose by and how far a run may go before waiting for a real detection.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TrackingConfig {
    /// Below this many distinct layout tags the frame is a candidate for tracking (the caller's `MIN_POSE_TAGS`).
    pub min_pose_tags: usize,
    /// Residual at or under which a pose below [`Self::OVERDETERMINED_POSE_TAGS`] tags may become the next search prior; also the 1-tag lock's own gate (the caller's `MAX_REPROJ_ERROR_PX`).
    pub max_reproj_error_px: f64,
    /// Consecutive tracked frames allowed before tracking waits for a real detection; bounds systematic drift that grows with run depth. One: three was the corner tracker's knee on pose-gap p99, a column `vision::forward_blur` closes.
    ///
    /// On the delivery axis the cap is inert between 1 and 90 on one session: no-projection samples 4.69 / 4.68 / 4.67 / 4.68 / 4.68 % at caps 1 / 2 / 3 / 5 / 90 vs 9.82 % with the lock off (frame 1 of a run is 5.13 of the 5.15 pp). Where run depth is visible, each extra frame widens the tail: jump p99 54.13 / 60.58 / 61.74 mm and samples past 100 mm 0.120 / 0.258 / 0.267 % at caps 0 / 1 / 3. A lock pose is the one class `projection` admits on a flag rather than a gate that could see its error, so the smallest cap that keeps the benefit wins (159 ungated poses, not 239).
    ///
    /// Bounding the run by accumulated image motion was measured and rejected: 64 px of path length is stricter than three frames (the frames the lock answers are the ones the head moves through), cost 36 of 239 poses and moved no accuracy column.
    pub run_cap: u32,
    /// The tracking algorithm to deploy for fallback recovery.
    pub method: TrackingMethod,
}

impl TrackingConfig {
    /// Distinct layout tags from which [`Self::ceiling_px`] is [`Self::MAX_REPROJ_ERROR_PX_OVERDETERMINED`] (the caller's `OVERDETERMINED_POSE_TAGS`).
    pub const OVERDETERMINED_POSE_TAGS: usize = 4;
    /// The caller's `MAX_REPROJ_ERROR_PX_OVERDETERMINED`.
    pub const MAX_REPROJ_ERROR_PX_OVERDETERMINED: f64 = 6.0;

    /// Residual ceiling a solve of `pose_tag_count` distinct tags must meet to become the next search prior or the region anchor: [`Self::max_reproj_error_px`] below [`Self::OVERDETERMINED_POSE_TAGS`], 6.0 px from there.
    ///
    /// Mirrors `projection::reproj_ceiling_px` (`vision` sits below `projection`, `layering.rs`), pinned by the same test as `ForwardBlurConfig`; one rule for the lock prior, kinematic prior and region anchor. Otherwise a 4-tag pose at 2 to 6 px is accepted by `projection` and stands forward blur down, yet refreshes neither prior nor region. On the Neon (shear modelled) that is a no-op (22 such poses of 17 074 over seven sessions); where readout is not modelled (G3), 2 to 6 px at 4 tags is the head-motion population.
    #[must_use]
    pub fn ceiling_px(&self, pose_tag_count: usize) -> f64 {
        if pose_tag_count >= Self::OVERDETERMINED_POSE_TAGS {
            Self::MAX_REPROJ_ERROR_PX_OVERDETERMINED
        } else {
            self.max_reproj_error_px
        }
    }

    /// Tracking configuration using the 1-tag 3-DoF planar lock.
    #[must_use]
    pub fn planar_lock(min_pose_tags: usize, max_reproj_error_px: f64, run_cap: u32) -> Self {
        Self {
            min_pose_tags,
            max_reproj_error_px,
            run_cap,
            method: TrackingMethod::PlanarLock,
        }
    }

    /// Tracking configuration using edge-normal corner tracking.
    #[must_use]
    pub fn corner(min_pose_tags: usize, max_reproj_error_px: f64, run_cap: u32) -> Self {
        Self {
            min_pose_tags,
            max_reproj_error_px,
            run_cap,
            method: TrackingMethod::Corner,
        }
    }
}

impl Default for TrackingConfig {
    fn default() -> Self {
        Self::planar_lock(2, 2.0, 1)
    }
}
