//! `SearchRegion`: the part of a scene frame the detector is asked to read.
//!
//! Detector cost is pure per-pixel (`0.075 ms + 21.8 ms/Mpx`) and a layout occupies 14-23 % of a 1600x1200 frame, so when the last detected pose says where the layout is, scan a rectangle around it. A crop is a pure translation in raw pixels (corners shifted back by [`SearchRegion::x0`]/[`SearchRegion::y0`]), so nothing downstream learns it happened: take the window from the prior, never the geometry.
//!
//! Why it cannot quietly lose the surface: the region is built from the projected layout, not from what the previous frame detected, and carried by the global image motion accumulated since the anchor (as `projection::MotionCarry`). Two rings sit around it: [`SearchRegionConfig::slack_px`], fixed (pose error, in-plane rotation, one frame of approach scale change), and [`SearchRegionConfig::motion_slack`] x the rotation path length since the anchor (the carry's own error).
//!
//! Carrying is not a refinement: it takes the detector-only arm back to the no-region accepted count (1111 to 1117 against 1117), since a symmetric growing region clips the leading-edge tags of a moved surface. The second ring accumulates, so an unrefreshed anchor grows with image motion and past [`SearchRegionConfig::max_area_share`] the stage scans the frame: a wrong anchor under a moving head costs a bounded number of frames and heals itself.
//!
//! Under a still head the ring does not grow, so a surface moved in the world is re-found only as fast as head motion grows it. A 15-frame expiry was measured and not shipped: no moved surface in the corpus, and the extra whole-frame scans gained no accepted frame and cost delivery on a slow host.
//!
//! Quantised: `apriltag::Detector` reuses one image buffer while dimensions hold, so sides round up to [`SearchRegionConfig::quantum`] (a small multiple of the tile size; extra pixels cost per-pixel time).

/// A rectangle of a scene frame in raw (lens-distorted) pixels, the space of [`super::DetectedTag::corners`]: shifting a detection back is one addition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchRegion {
    pub x0: u32,
    pub y0: u32,
    pub width: u32,
    pub height: u32,
}

/// What the region policy may assume, and when it scans the whole frame. Engine policy, not a study profile field (see [`super::FallbackConfig`]); only a bench varies these.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SearchRegionConfig {
    /// Off: every frame scanned whole.
    pub enabled: bool,
    /// Fixed ring around the projected layout, raw pixels: pose error, in-plane rotation, one frame of approach scale change (which the motion term cannot see).
    pub slack_px: f64,
    /// Multiplier on the image motion accumulated since the anchor pose. Bounds the carry's error (the carry itself is a vector, see [`SearchRegionAnchor::observe_motion`]). Default 2.0: phase correlation measures the image centre's displacement, and under rotation a pixel at offset `u` moves by `f*w*(1 + u^2/f^2)`, about twice the centre's at this sensor's edge.
    pub motion_slack: f64,
    /// Beyond this share of the frame cropping is not worth it (copy paid, saving not), and a whole-frame scan also re-acquires a stale anchor.
    pub max_area_share: f64,
    /// Sides round up to a multiple of this, so the detector's buffer is reused.
    pub quantum: u32,
    /// Smaller sides are refused: libapriltag needs room for its tile grid, and that small means a degenerate projection.
    pub min_side_px: u32,
    /// Extra fixed slack, raw pixels, when the anchor is a pose [`super::forward_blur`] fitted rather than solved from detected corners; `None` refuses a fitted pose as an anchor.
    ///
    /// Allowed because blur runs starve the region of anchors while the operator moves; a fitted pose (~8 mm, tens of px) only says where to look. It cannot run away: forward blur recovers ~93 % from a one-frame-old carry and ~0 % from two, so a drifted anchor stops being produced, slack grows and the next frame is scanned whole.
    pub fitted_slack_px: Option<f64>,
}

impl Default for SearchRegionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            slack_px: 64.0,
            motion_slack: 2.0,
            max_area_share: 0.60,
            quantum: 64,
            min_side_px: 128,
            fitted_slack_px: Some(64.0),
        }
    }
}

impl SearchRegion {
    /// The region covering `bbox` (`min_x, min_y, max_x, max_y`, raw pixels) grown by `slack`, quantised, clamped inside `frame` `(width, height)`. `None` when not worth cropping (degenerate, too small, over [`SearchRegionConfig::max_area_share`]): the whole-frame scan is cheaper and re-acquires a lost surface.
    #[must_use]
    pub fn grown(
        bbox: (f64, f64, f64, f64),
        slack: f64,
        frame: (u32, u32),
        cfg: &SearchRegionConfig,
    ) -> Option<Self> {
        let (min_x, min_y, max_x, max_y) = bbox;
        if !(min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite())
            || max_x < min_x
            || max_y < min_y
            || !slack.is_finite()
            || slack < 0.0
        {
            return None;
        }
        let (fw, fh) = (frame.0, frame.1);
        if fw < cfg.min_side_px || fh < cfg.min_side_px {
            return None;
        }

        // Grow, clamp, then quantise, so the quantum widens the region instead of being eaten by the clamp.
        let x0 = (min_x - slack).max(0.0).min(f64::from(fw)) as u32;
        let y0 = (min_y - slack).max(0.0).min(f64::from(fh)) as u32;
        let x1 = (max_x + slack).max(0.0).min(f64::from(fw)).ceil() as u32;
        let y1 = (max_y + slack).max(0.0).min(f64::from(fh)).ceil() as u32;
        let (w, h) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        if w < cfg.min_side_px || h < cfg.min_side_px {
            return None;
        }

        let q = cfg.quantum.max(1);
        let round_up = |v: u32| v.div_ceil(q) * q;
        let (mut w, mut h) = (round_up(w).min(fw), round_up(h).min(fh));
        w = w.max(cfg.min_side_px).min(fw);
        h = h.max(cfg.min_side_px).min(fh);
        // Quantising grew the sides: slide the origin back to keep the box inside rather than run off the frame.
        let x0 = x0.min(fw - w);
        let y0 = y0.min(fh - h);

        let region = Self { x0, y0, width: w, height: h };
        if region.area_share(frame) > cfg.max_area_share {
            return None;
        }
        Some(region)
    }

    #[must_use]
    pub fn intersects(&self, other: &Self) -> bool {
        self.x0 < other.x0 + other.width
            && other.x0 < self.x0 + self.width
            && self.y0 < other.y0 + other.height
            && other.y0 < self.y0 + self.height
    }

    /// The smallest region holding both (what the detector reads when two surfaces' regions overlap).
    #[must_use]
    pub fn union(&self, other: &Self) -> Self {
        let x0 = self.x0.min(other.x0);
        let y0 = self.y0.min(other.y0);
        let x1 = (self.x0 + self.width).max(other.x0 + other.width);
        let y1 = (self.y0 + self.height).max(other.y0 + other.height);
        Self { x0, y0, width: x1 - x0, height: y1 - y0 }
    }

    #[must_use]
    pub fn area_share(&self, frame: (u32, u32)) -> f64 {
        let total = f64::from(frame.0) * f64::from(frame.1);
        if total <= 0.0 {
            return 1.0;
        }
        (f64::from(self.width) * f64::from(self.height)) / total
    }
}

/// The pose the region is projected from, and what has happened since. One object because pose, staleness and slack are only correct together, and independent of the blur fallbacks: `last_accepted_pose` is written inside the tracking arm, so a region hanging off it silently stops with tracking off.
#[derive(Debug, Clone)]
pub struct SearchRegionAnchor {
    cfg: SearchRegionConfig,
    pose: Option<([f64; 3], [f64; 3])>,
    /// Whether [`Self::pose`] was fitted by `forward_blur`, not solved from detected corners.
    fitted: bool,
    /// Image motion since the pose was installed, raw pixels: the signed vector carries the region, the path length pays for the slack (an excursion out and back accumulates error all the way; see `DetectionConfig::motion_budget_deg`).
    carry: (f64, f64),
    motion_sum: f64,
    cropped: u64,
    area_sum: f64,
    /// Why a frame was scanned whole; exhaustive over the `None` answers of [`Self::region`].
    no_anchor: std::cell::Cell<u64>,
    no_projection: std::cell::Cell<u64>,
    not_worth_cropping: std::cell::Cell<u64>,
}

impl SearchRegionAnchor {
    #[must_use]
    pub fn new(cfg: SearchRegionConfig) -> Self {
        Self {
            cfg,
            pose: None,
            fitted: false,
            carry: (0.0, 0.0),
            motion_sum: 0.0,
            cropped: 0,
            area_sum: 0.0,
            no_anchor: std::cell::Cell::new(0),
            no_projection: std::cell::Cell::new(0),
            not_worth_cropping: std::cell::Cell::new(0),
        }
    }

    #[must_use]
    pub fn config(&self) -> SearchRegionConfig {
        self.cfg
    }

    pub fn set_config(&mut self, cfg: SearchRegionConfig) {
        self.cfg = cfg;
        self.forget();
    }

    /// Drop the anchor after a frame-size change or surface swap.
    pub fn forget(&mut self) {
        self.pose = None;
        self.fitted = false;
        self.carry = (0.0, 0.0);
        self.motion_sum = 0.0;
    }

    /// This frame's global image motion. Call once per frame, before [`Self::region`]: this frame's motion is part of the distance travelled since the anchor. The vector carries the region (as `projection::MotionCarry`); the path length pays for the slack.
    pub fn observe_motion(&mut self, motion: Option<(f64, f64)>) {
        let Some((dx, dy)) = motion else { return };
        if !dx.is_finite() || !dy.is_finite() {
            return;
        }
        self.carry.0 += dx;
        self.carry.1 += dy;
        self.motion_sum += dx.hypot(dy);
    }

    /// Install a pose solved from corners detected in a frame; resets slack to its floor.
    pub fn anchor_detected(&mut self, rvec: &nalgebra::Vector3<f64>, tvec: &nalgebra::Vector3<f64>) {
        self.pose = Some(([rvec[0], rvec[1], rvec[2]], [tvec[0], tvec[1], tvec[2]]));
        self.fitted = false;
        self.carry = (0.0, 0.0);
        self.motion_sum = 0.0;
    }

    /// Install a pose `forward_blur` fitted: it may say where to look and nothing else. Ignored when [`SearchRegionConfig::fitted_slack_px`] is `None`.
    pub fn anchor_fitted(&mut self, rvec: &nalgebra::Vector3<f64>, tvec: &nalgebra::Vector3<f64>) {
        if self.cfg.fitted_slack_px.is_none() {
            return;
        }
        self.pose = Some(([rvec[0], rvec[1], rvec[2]], [tvec[0], tvec[1], tvec[2]]));
        self.fitted = true;
        self.carry = (0.0, 0.0);
        self.motion_sum = 0.0;
    }

    /// The rectangle the detector reads this frame, or `None` for the whole frame. Counts its own answer. Built from the projected layout; if the layout cannot be bounded the answer is the whole frame (the region may only optimise a question it can answer completely).
    pub fn region(
        &mut self,
        layouts: &crate::surface::TagLayouts,
        camera_matrix: &nalgebra::Matrix3<f64>,
        distortion: &[f64],
        model: &crate::camera::DistortionModel,
        width: u32,
        height: u32,
    ) -> Option<SearchRegion> {
        let region = self.compute(layouts, camera_matrix, distortion, model, width, height);
        if let Some(r) = region {
            self.cropped += 1;
            self.area_sum += r.area_share((width, height));
        }
        region
    }

    fn compute(
        &self,
        layouts: &crate::surface::TagLayouts,
        camera_matrix: &nalgebra::Matrix3<f64>,
        distortion: &[f64],
        model: &crate::camera::DistortionModel,
        width: u32,
        height: u32,
    ) -> Option<SearchRegion> {
        if !self.cfg.enabled {
            return None;
        }
        let Some((rvec, tvec)) = self.pose else {
            self.no_anchor.set(self.no_anchor.get() + 1);
            return None;
        };
        let extra = if self.fitted { self.cfg.fitted_slack_px? } else { 0.0 };
        let proj = crate::camera::project::SurfaceProjector::new(
            &rvec,
            &tvec,
            camera_matrix,
            distortion,
            model,
            (width, height),
        );
        // A corner the lens model refuses (at or behind the camera, past the fold radius, non-finite) is skipped, not fatal: it cannot appear in this frame, and a whole-frame scan for it costs the saving exactly when the surface is half out of shot. Measured: 424 of the 431 whole-frame scans the shipping arm still paid for.
        // If nothing projects, the layout is wholly outside the calibrated field: whole-frame scan (re-acquisition).
        let Some(bbox) = layout_bbox(&proj, layouts, self.carry) else {
            self.no_projection.set(self.no_projection.get() + 1);
            return None;
        };
        let slack = self.cfg.slack_px + extra + self.cfg.motion_slack * self.motion_sum;
        let got = SearchRegion::grown(bbox, slack, (width, height), &self.cfg);
        if got.is_none() {
            self.not_worth_cropping.set(self.not_worth_cropping.get() + 1);
        }
        got
    }

    /// Frames cropped, scanned whole, and mean area share of the cropped ones (bench and footer).
    #[must_use]
    pub fn stats(&self) -> (u64, u64, f64) {
        let mean = if self.cropped == 0 {
            0.0
        } else {
            #[allow(clippy::cast_precision_loss)]
            let n = self.cropped as f64;
            self.area_sum / n
        };
        (self.cropped, self.full(), mean)
    }

    #[must_use]
    pub fn full(&self) -> u64 {
        self.no_anchor.get() + self.no_projection.get() + self.not_worth_cropping.get()
    }

    /// Why frames were scanned whole: no anchor, a layout the lens model would not place (surface lost), or a region grown past [`SearchRegionConfig::max_area_share`] (slack outrunning the carry).
    #[must_use]
    pub fn refusals(&self) -> (u64, u64, u64) {
        (
            self.no_anchor.get(),
            self.no_projection.get(),
            self.not_worth_cropping.get(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> SearchRegionConfig {
        SearchRegionConfig::default()
    }

    #[test]
    fn a_tight_box_becomes_a_padded_quantised_region_inside_the_frame() {
        let r = SearchRegion::grown((700.0, 500.0, 900.0, 700.0), 64.0, (1600, 1200), &cfg())
            .expect("a 200 px box with 64 px of slack is well inside the frame");
        assert_eq!((r.width, r.height), (384, 384));
        assert!(r.x0 <= 636 && r.y0 <= 436);
        assert!(r.x0 + r.width <= 1600 && r.y0 + r.height <= 1200);
    }

    #[test]
    fn the_padded_box_is_always_covered_by_the_region() {
        // Every pixel of the grown box is inside the returned region, whatever the quantum did.
        let frame = (1600, 1200);
        for (x, y) in [(0.0, 0.0), (1550.0, 1150.0), (800.0, 600.0), (40.0, 900.0)] {
            let bbox = (x, y, x + 180.0, y + 140.0);
            let slack = 64.0;
            let Some(r) = SearchRegion::grown(bbox, slack, frame, &cfg()) else {
                continue;
            };
            let want_x0 = (bbox.0 - slack).max(0.0);
            let want_y0 = (bbox.1 - slack).max(0.0);
            let want_x1 = (bbox.2 + slack).min(f64::from(frame.0));
            let want_y1 = (bbox.3 + slack).min(f64::from(frame.1));
            assert!(f64::from(r.x0) <= want_x0, "left edge {r:?} vs {want_x0}");
            assert!(f64::from(r.y0) <= want_y0, "top edge {r:?} vs {want_y0}");
            assert!(f64::from(r.x0 + r.width) >= want_x1, "right edge {r:?} vs {want_x1}");
            assert!(f64::from(r.y0 + r.height) >= want_y1, "bottom edge {r:?} vs {want_y1}");
        }
    }

    #[test]
    fn a_region_covering_most_of_the_frame_is_refused() {
        // Self-healing: slack grows with the unrefreshed anchor until the region is not worth cropping, then the frame is scanned and re-acquired.
        assert!(SearchRegion::grown(
            (100.0, 100.0, 1500.0, 1100.0),
            64.0,
            (1600, 1200),
            &cfg()
        )
        .is_none());
    }

    #[test]
    fn growing_slack_eventually_refuses() {
        let bbox = (700.0, 500.0, 900.0, 700.0);
        let mut last_share = 0.0;
        let mut refused = false;
        for step in 0..40 {
            let slack = 64.0 + 32.0 * f64::from(step);
            match SearchRegion::grown(bbox, slack, (1600, 1200), &cfg()) {
                Some(r) => {
                    let s = r.area_share((1600, 1200));
                    assert!(s + 1e-9 >= last_share, "share must not shrink as slack grows");
                    last_share = s;
                }
                None => {
                    refused = true;
                    break;
                }
            }
        }
        assert!(refused, "an ever-growing slack must end in a full-frame scan");
    }

    #[test]
    fn a_degenerate_or_tiny_box_is_refused() {
        let c = cfg();
        assert!(SearchRegion::grown((900.0, 700.0, 100.0, 500.0), 64.0, (1600, 1200), &c).is_none());
        assert!(SearchRegion::grown(
            (f64::NAN, 0.0, 10.0, 10.0),
            64.0,
            (1600, 1200),
            &c
        )
        .is_none());
        assert!(SearchRegion::grown((800.0, 600.0, 801.0, 601.0), 0.0, (1600, 1200), &c).is_none());
    }

    /// Two tags 600 mm apart under a pose turning the plane nearly edge-on: the near one in view, the far one behind the camera.
    fn edge_on_layout() -> (crate::surface::TagLayouts, nalgebra::Matrix3<f64>) {
        let k = nalgebra::Matrix3::new(800.0, 0.0, 800.0, 0.0, 800.0, 600.0, 0.0, 0.0, 1.0);
        let quad = |x: f32, y: f32| {
            vec![
                nalgebra::Point2::new(x, y),
                nalgebra::Point2::new(x + 30.0, y),
                nalgebra::Point2::new(x + 30.0, y + 30.0),
                nalgebra::Point2::new(x, y + 30.0),
            ]
        };
        let mut layouts = crate::surface::TagLayouts::new();
        layouts.insert(0, quad(0.0, 0.0));
        layouts.insert(1, quad(600.0, 0.0));
        (layouts, k)
    }

    #[test]
    fn a_layout_tag_the_lens_model_cannot_place_does_not_cost_the_whole_frame() {
        // A refused corner cannot appear, so dropping it loses nothing (424 of 431 measured whole-frame scans).
        let (layouts, k) = edge_on_layout();
        let dist = [0.0f64; 8];
        let model = crate::camera::DistortionModel::BrownConrady;
        let mut anchor = SearchRegionAnchor::new(cfg());
        anchor.anchor_detected(
            &nalgebra::Vector3::new(0.0, 1.5, 0.0),
            &nalgebra::Vector3::new(0.0, 0.0, 500.0),
        );
        let got = anchor.region(&layouts, &k, &dist, &model, 1600, 1200);
        let r = got.expect("one placeable tag is enough to crop");
        assert!(r.area_share((1600, 1200)) < 0.5, "and the crop is a real one: {r:?}");
        assert_eq!(
            anchor.refusals().1,
            0,
            "a corner behind the camera is skipped, not fatal"
        );
    }

    #[test]
    fn a_layout_with_nothing_placeable_is_scanned_whole() {
        // Re-acquisition: an anchor that cannot put one corner in the frame has no claim about where the surface is; the scan beats guessing.
        let (layouts, k) = edge_on_layout();
        let dist = [0.0f64; 8];
        let model = crate::camera::DistortionModel::BrownConrady;
        let mut anchor = SearchRegionAnchor::new(cfg());
        anchor.anchor_detected(
            &nalgebra::Vector3::zeros(),
            &nalgebra::Vector3::new(0.0, 0.0, -500.0),
        );
        assert!(anchor
            .region(&layouts, &k, &dist, &model, 1600, 1200)
            .is_none());
        assert_eq!(anchor.refusals().1, 1, "counted as a projection refusal");
    }

    #[test]
    fn the_region_follows_the_image_motion_it_is_given() {
        // Carry isolated from growth: both arms accumulate the same 120 px of path, so slack and box size match and only position differs. The control returns to nothing, which is why slack is paid by path length.
        let (layouts, k) = edge_on_layout();
        let dist = [0.0f64; 8];
        let model = crate::camera::DistortionModel::BrownConrady;
        let pose = (
            nalgebra::Vector3::new(0.0, 0.0, 0.0),
            nalgebra::Vector3::new(-140.0, -60.0, 1400.0),
        );
        let region_after = |steps: &[(f64, f64)]| {
            let mut a = SearchRegionAnchor::new(cfg());
            a.anchor_detected(&pose.0, &pose.1);
            for &m in steps {
                a.observe_motion(Some(m));
            }
            a.region(&layouts, &k, &dist, &model, 1600, 1200)
                .expect("a frontal plane places every corner")
        };
        let there_and_back =
            region_after(&[(30.0, 0.0), (-30.0, 0.0), (30.0, 0.0), (-30.0, 0.0)]);
        let rightward = region_after(&[(30.0, 0.0); 4]);

        assert_eq!(
            (there_and_back.width, there_and_back.height),
            (rightward.width, rightward.height),
            "equal path length must buy equal slack"
        );
        let shift = i64::from(rightward.x0) - i64::from(there_and_back.x0);
        assert!(
            (100..=140).contains(&shift),
            "120 px of net rightward motion must carry the region ~120 px right, got {shift}:              {there_and_back:?} -> {rightward:?}"
        );
    }

    #[test]
    fn a_frame_smaller_than_the_minimum_side_is_never_cropped() {
        assert!(SearchRegion::grown((10.0, 10.0, 40.0, 40.0), 4.0, (64, 64), &cfg()).is_none());
    }
}

/// Raw-pixel bounding box of every layout corner the projector places, shifted by the image-motion `carry`; `None` when no corner projects. A refused corner is skipped (see `compute`).
fn layout_bbox(
    proj: &crate::camera::project::SurfaceProjector,
    layouts: &crate::surface::TagLayouts,
    carry: (f64, f64),
) -> Option<(f64, f64, f64, f64)> {
    let mut bbox: Option<(f64, f64, f64, f64)> = None;
    for layout in layouts.values() {
        for pt in layout {
            let Some([u, v]) = proj.project_px(f64::from(pt.x), f64::from(pt.y)) else {
                continue;
            };
            let (u, v) = (f64::from(u), f64::from(v));
            bbox = Some(match bbox {
                None => (u, v, u, v),
                Some((x0, y0, x1, y1)) => (x0.min(u), y0.min(v), x1.max(u), y1.max(v)),
            });
        }
    }
    let (cx, cy) = carry;
    bbox.map(|(x0, y0, x1, y1)| (x0 + cx, y0 + cy, x1 + cx, y1 + cy))
}

/// The frame's search rectangles, one per surface at most, in a fixed array (no allocation).
#[derive(Default)]
pub(crate) struct SearchRegions {
    items: [Option<SearchRegion>; crate::surface::MAX_SURFACES],
    pub(crate) len: usize,
}

impl SearchRegions {
    pub(crate) fn push(&mut self, r: SearchRegion) {
        if let Some(slot) = self.items.get_mut(self.len) {
            *slot = Some(r);
            self.len += 1;
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = SearchRegion> + '_ {
        self.items[..self.len].iter().flatten().copied()
    }

    /// Where the detector reads this frame, for `tracks` (step 0c of `RegistrationStage::process_frame_timed`): each surface's own region, overlaps merged, disjoint ones separate; `true` (whole frame) as soon as any surface places none (re-acquiring is a whole-frame question) or the regions together cover more than cropping is worth.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn plan(
        tracks: &mut [crate::vision::surface_track::SurfaceTrack],
        frame_motion: Option<(f64, f64)>,
        camera_matrix: &nalgebra::Matrix3<f64>,
        distortion: &[f64],
        model: &crate::camera::DistortionModel,
        width: u32,
        height: u32,
    ) -> (Self, bool) {
        let mut boxes = Self::default();
        let mut whole_frame = false;
        for t in tracks.iter_mut() {
            t.region.observe_motion(frame_motion);
            match t.region.region(&t.surface.tag_layouts, camera_matrix, distortion, model, width, height) {
                Some(r) => boxes.push(r),
                None => whole_frame = true,
            }
        }
        boxes.merge_overlapping();
        let max_share = tracks.first().map_or(1.0, |t| t.region.config().max_area_share);
        let share: f64 = boxes.iter().map(|r| r.area_share((width, height))).sum();
        whole_frame |= boxes.len == 0 || share > max_share;
        (boxes, whole_frame)
    }

    /// Union every overlapping pair until none do, so no pixel is read twice and no tag detected twice.
    pub(crate) fn merge_overlapping(&mut self) {
        let mut merged = true;
        while merged {
            merged = false;
            'outer: for i in 0..self.len {
                for j in i + 1..self.len {
                    let (Some(a), Some(b)) = (self.items[i], self.items[j]) else { continue };
                    if a.intersects(&b) {
                        self.items[i] = Some(a.union(&b));
                        self.items[j] = self.items[self.len - 1];
                        self.items[self.len - 1] = None;
                        self.len -= 1;
                        merged = true;
                        break 'outer;
                    }
                }
            }
        }
    }
}
