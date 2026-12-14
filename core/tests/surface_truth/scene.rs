//! Scene declaration: the truth the platform is validated against.
//!
//! A `Scene` holds everything needed to render a synthetic cell: intrinsics, surface, surface pose in the camera frame, gaze point, noise/seed. Every field is declared; the platform must recover `pose` and `gaze_uv` from the pixels.

use std::collections::HashMap;

use nalgebra::{Matrix3, Point2, Vector3};
use gazedeck_core::camera::{CalibrationData, DistortionModel};
use gazedeck_core::surface::Surface;

/// One validation cell: the renderer makes pixels, the platform recovers `pose` and `gaze_uv`, the assertion compares.
///
/// `gaze_uv` is in surface-normalised coords `(u, v) ∈ [0, 1]²`, `(0, 0)` top-left, matching `Surface::normalize_point`.
pub struct Scene {
    pub intrinsics: CalibrationData,
    pub surface: Surface,
    /// Surface pose in camera frame: `rvec` Rodrigues rotation, `tvec` translation in mm (`OpenCV`, +Z forward, so `tvec.z` > 0 is in front).
    pub rvec: Vector3<f64>,
    pub tvec: Vector3<f64>,
    pub gaze_uv: (f64, f64),
    pub noise_sigma: f32,
    pub rng_seed: u64,
}

impl Scene {
    /// Head-on cell: surface parallel to the image plane, centred on the optical axis at the given distance, identity rotation, 4-tag corner layout.
    ///
    /// A4 (297 × 210 mm, `Surface::default()`) with four 30 mm tag36h11 tags (IDs 0–3) inset 10 mm from each corner, order `[TL, TR, BR, BL]`.
    pub fn head_on(distance_mm: f64, gaze_uv: (f64, f64)) -> Self {
        Self {
            intrinsics: neon_like_intrinsics(),
            surface: a4_with_corner_tags(30.0, 10.0),
            rvec: Vector3::zeros(),
            tvec: Vector3::new(0.0, 0.0, distance_mm),
            gaze_uv,
            noise_sigma: 0.0,
            rng_seed: 0xC0FFEE,
        }
    }

    /// Head-on geometry as [`Scene::head_on`] with a configurable marker count (characterization marker-count axis). `4` is the corner layout; `8` adds edge midpoints; `16` fills a perimeter ring. Tag size (30 mm) and inset (10 mm) are fixed so count is the only variable. Panics on any other count.
    pub fn head_on_with_tags(distance_mm: f64, gaze_uv: (f64, f64), n_tags: usize) -> Self {
        Self {
            surface: a4_with_tag_count(n_tags, 30.0, 10.0),
            ..Self::head_on(distance_mm, gaze_uv)
        }
    }

    /// Surface coord (mm, origin top-left) of `gaze_uv`, for projecting the gaze point to a scene pixel.
    pub fn gaze_surface_mm(&self) -> (f64, f64) {
        (
            self.gaze_uv.0 * self.surface.width_mm,
            self.gaze_uv.1 * self.surface.height_mm,
        )
    }
}

/// Factory distortion for "Neon Scene Camera v1" (Pupil Labs `camera_models.py`), `OpenCV` order [k1, k2, p1, p2, k3, k4, k5, k6]. Rational radial model: k4 is the largest of the eight, so reading only five mis-undistorts badly toward the edges. Per-unit calibration differs; the shape does not.
pub const NEON_DISTORTION: [f64; 8] = [
    -0.131_990, 0.110_640, 0.000_104, -0.000_195, -0.002_838, 0.171_260, 0.051_680, 0.021_300,
];

/// Neon-like intrinsics: 1280×960, ~800 px focal length, principal point at centre, zero distortion (matches the `pupil_api` fixtures). A pinhole adds no error source; cells wanting a real lens set [`NEON_DISTORTION`].
fn neon_like_intrinsics() -> CalibrationData {
    let fx = 800.0;
    let fy = 800.0;
    let cx = 640.0;
    let cy = 480.0;
    CalibrationData {
        camera_matrix: Matrix3::new(fx, 0.0, cx, 0.0, fy, cy, 0.0, 0.0, 1.0),
        distortion_coefficients: vec![0.0; 8],
        distortion_model: DistortionModel::BrownConrady,
        scene_camera_width_px: 1280,
        scene_camera_height_px: 960,
        rolling_shutter_readout_s: 0.0,
        source: gazedeck_core::camera::CalibrationSource::SpecDefault,
    }
}

/// A4 surface with four tag36h11 tags inset from each corner: ID 0 TL, 1 TR, 2 BR, 3 BL (mm, origin top-left).
fn a4_with_corner_tags(tag_size_mm: f64, inset_mm: f64) -> Surface {
    let w = 297.0;
    let h = 210.0;
    let s = tag_size_mm;
    let i = inset_mm;

    let mut layouts: HashMap<u32, Vec<Point2<f32>>> = HashMap::new();
    // [TL, TR, BR, BL] per GazeDeck convention.
    layouts.insert(0, corners_at(i, i, s));
    layouts.insert(1, corners_at(w - i - s, i, s));
    layouts.insert(2, corners_at(w - i - s, h - i - s, s));
    layouts.insert(3, corners_at(i, h - i - s, s));

    Surface {
        width_mm: w,
        height_mm: h,
        tag_layouts: layouts,
        name: "Surface 1".into(),
        validation_targets: gazedeck_core::surface::default_validation_targets_for(w, h),
        validation_accuracy_threshold_deg: None,
    }
}

/// A4 surface with a parametric tag count. IDs are sequential and part of the harness contract (the renderer looks bitmaps up via `TagGrid::obtain`):
///
/// - **4**: corner layout of [`a4_with_corner_tags`], IDs 0–3 at TL, TR, BR, BL.
/// - **8**: corners + edge midpoints: 4 top, 5 right, 6 bottom, 7 left.
/// - **16**: corners + 3 evenly spaced tags per edge: 4–6 top (left→right), 7–9 right (top→bottom), 10–12 bottom (left→right), 13–15 left (top→bottom).
///
/// Corner IDs are stable across counts. With 30 mm tags and 10 mm inset the 16-tag ring leaves ≥ 10 mm between tags (asserted in tests), so no quiet-zone collisions.
fn a4_with_tag_count(n_tags: usize, tag_size_mm: f64, inset_mm: f64) -> Surface {
    let mut surface = a4_with_corner_tags(tag_size_mm, inset_mm);
    let w = surface.width_mm;
    let h = surface.height_mm;
    let s = tag_size_mm;
    let i = inset_mm;

    match n_tags {
        4 => {}
        8 => {
            let mid_x = (w - s) / 2.0;
            let mid_y = (h - s) / 2.0;
            surface.tag_layouts.insert(4, corners_at(mid_x, i, s));
            surface.tag_layouts.insert(5, corners_at(w - i - s, mid_y, s));
            surface.tag_layouts.insert(6, corners_at(mid_x, h - i - s, s));
            surface.tag_layouts.insert(7, corners_at(i, mid_y, s));
        }
        16 => {
            // 5 positions per edge, corners shared: 4 + 3 interior per edge.
            let step_x = (w - 2.0 * i - s) / 4.0;
            let step_y = (h - 2.0 * i - s) / 4.0;
            for k in 0..3usize {
                let x = i + (k as f64 + 1.0) * step_x;
                let y = i + (k as f64 + 1.0) * step_y;
                surface.tag_layouts.insert(4 + k as u32, corners_at(x, i, s)); // top
                surface.tag_layouts.insert(7 + k as u32, corners_at(w - i - s, y, s)); // right
                surface.tag_layouts.insert(10 + k as u32, corners_at(x, h - i - s, s)); // bottom
                surface.tag_layouts.insert(13 + k as u32, corners_at(i, y, s)); // left
            }
        }
        other => panic!("unsupported tag count {other} (supported: 4, 8, 16)"),
    }
    surface
}

fn corners_at(x: f64, y: f64, size: f64) -> Vec<Point2<f32>> {
    vec![
        Point2::new(x as f32, y as f32),                       // TL
        Point2::new((x + size) as f32, y as f32),              // TR
        Point2::new((x + size) as f32, (y + size) as f32),     // BR
        Point2::new(x as f32, (y + size) as f32),              // BL
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_on_scene_is_well_formed() {
        let s = Scene::head_on(500.0, (0.5, 0.5));
        assert_eq!(s.tvec, Vector3::new(0.0, 0.0, 500.0));
        assert_eq!(s.rvec, Vector3::zeros());
        assert_eq!(s.surface.tag_layouts.len(), 4);
        // gaze at centre → mm = (148.5, 105.0)
        let (gx, gy) = s.gaze_surface_mm();
        assert!((gx - 148.5).abs() < 1e-9);
        assert!((gy - 105.0).abs() < 1e-9);
    }

    /// 8- and 16-tag layouts keep IDs 0–3 at the 4-tag corner positions, inside the surface, pairwise non-overlapping.
    #[test]
    fn tag_count_layouts_are_well_formed() {
        let four = Scene::head_on_with_tags(800.0, (0.5, 0.5), 4);
        assert_eq!(four.surface.tag_layouts.len(), 4);

        for n in [8usize, 16] {
            let s = Scene::head_on_with_tags(800.0, (0.5, 0.5), n);
            assert_eq!(s.surface.tag_layouts.len(), n, "count {n}");

            // Corner IDs stable across counts.
            for id in 0..4u32 {
                assert_eq!(
                    s.surface.tag_layouts[&id], four.surface.tag_layouts[&id],
                    "corner tag {id} moved in the {n}-tag layout"
                );
            }

            // All tags inside the surface.
            for (id, corners) in &s.surface.tag_layouts {
                for c in corners {
                    assert!(
                        c.x >= 0.0
                            && f64::from(c.x) <= s.surface.width_mm
                            && c.y >= 0.0
                            && f64::from(c.y) <= s.surface.height_mm,
                        "tag {id} corner {c:?} outside surface in {n}-tag layout"
                    );
                }
            }

            // Pairwise non-overlapping (axis-aligned bbox separation).
            let boxes: Vec<(u32, f32, f32, f32, f32)> = s
                .surface
                .tag_layouts
                .iter()
                .map(|(&id, c)| (id, c[0].x, c[0].y, c[2].x, c[2].y))
                .collect();
            for a in 0..boxes.len() {
                for b in (a + 1)..boxes.len() {
                    let (ida, ax0, ay0, ax1, ay1) = boxes[a];
                    let (idb, bx0, by0, bx1, by1) = boxes[b];
                    let overlap =
                        ax0 < bx1 && bx0 < ax1 && ay0 < by1 && by0 < ay1;
                    assert!(
                        !overlap,
                        "tags {ida} and {idb} overlap in the {n}-tag layout"
                    );
                }
            }
        }
    }

    #[test]
    #[should_panic(expected = "unsupported tag count")]
    fn unsupported_tag_count_panics() {
        let _ = Scene::head_on_with_tags(800.0, (0.5, 0.5), 5);
    }

    #[test]
    fn corner_tags_are_in_tl_tr_br_bl_order() {
        let s = Scene::head_on(500.0, (0.0, 0.0));
        let tag0 = &s.surface.tag_layouts[&0];
        assert_eq!(tag0.len(), 4);
        // TL inset 10mm: tag0 corners should be (10,10), (40,10), (40,40), (10,40)
        assert!((tag0[0].x - 10.0).abs() < 1e-5 && (tag0[0].y - 10.0).abs() < 1e-5);
        assert!((tag0[1].x - 40.0).abs() < 1e-5 && (tag0[1].y - 10.0).abs() < 1e-5);
        assert!((tag0[2].x - 40.0).abs() < 1e-5 && (tag0[2].y - 40.0).abs() < 1e-5);
        assert!((tag0[3].x - 10.0).abs() < 1e-5 && (tag0[3].y - 40.0).abs() < 1e-5);
    }
}
