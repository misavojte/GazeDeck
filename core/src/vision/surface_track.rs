//! `SurfaceTrack`: what registration remembers about one surface between frames. Detector, intrinsics, image motion and rolling shutter are the camera's and run once per frame; this is one plane's pose history (each monitor has its own search anchor, tracking prior and blur carry, else one monitor's solve is seeded from the other's pose).

use crate::surface::Surface;
use crate::vision::corner_tracker::CornerTracker;
use crate::vision::forward_blur::ForwardBlur;
use crate::vision::kinematic_prior::KinematicPrior;
use crate::vision::{SearchRegionAnchor, SearchRegionConfig};

pub(crate) struct SurfaceTrack {
    pub(crate) surface: Surface,
    pub(crate) tracker: CornerTracker,
    pub(crate) kinematic_prior: KinematicPrior,
    /// Forward-blur fallback; `None` unless the caller switched it on.
    pub(crate) forward_blur: Option<ForwardBlur>,
    /// Last pose that passed the caller's acceptance gates: the search prior. Never a tracked pose (seeding from one compounds drift).
    pub(crate) last_accepted_pose: Option<(nalgebra::Vector3<f64>, nalgebra::Vector3<f64>)>,
    pub(crate) tracked_run: u32,
    /// Single-tag frames the planar lock declined for want of run cap.
    pub(crate) lock_declined_run: u64,
    pub(crate) tracked_last_frame: bool,
    /// Where the detector is asked to look for this surface, and the pose that says so. See [`SearchRegionAnchor`].
    pub(crate) region: SearchRegionAnchor,
}

impl SurfaceTrack {
    pub(crate) fn new(surface: Surface, region: SearchRegionConfig) -> Self {
        Self {
            surface,
            tracker: CornerTracker::new(),
            kinematic_prior: KinematicPrior::new(),
            forward_blur: None,
            last_accepted_pose: None,
            tracked_run: 0,
            lock_declined_run: 0,
            tracked_last_frame: false,
            region: SearchRegionAnchor::new(region),
        }
    }
}
