//! `FallbackConfig`: which blur fallback a build runs, as data. Not in the study profile: which fallback answers a blurred frame is engine policy settled by measurement, and in a profile every saved profile would keep the policy it was saved with (a default that cannot reach the installed base is not a default). Not a wire type either: `poses.forward_blur` carries the per-pose truth. A struct so each default's measured argument sits beside the switch.

/// Which fallbacks `decode::live_registration_stage` switches on. Defaults are the measured policy; benches call `enable_forward_blur` on the stage instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FallbackConfig {
    /// `vision::forward_blur`: render the known tags, blur them to match the frame, refine the pose (ESM-Blur); answers frames where smear erased the payload.
    ///
    /// On: +21 to +27 pp registered frames for +1.4 to +3.3 ms a frame (5.6-9.6 ms on frames it runs on). No detected corners, so it faces a photometric gate and is recorded as `poses.forward_blur`; ~8 mm on the surface vs sub-millimetre for a detected pose, vs no pose at all on those frames.
    pub forward_blur: bool,
}

impl Default for FallbackConfig {
    fn default() -> Self {
        Self { forward_blur: true }
    }
}
