//! `SurfaceOverlay` / `ExpectedTagQuad`: the surface projected into the frame's raw pixels for the live canvas.

use serde::{Deserialize, Serialize};

use crate::camera::project::{project_outline_into, SurfaceProjector, OUTLINE_SEGMENTS};

/// Surface geometry in the frame's own raw (distorted) pixel space, the same space as [`super::DetectedTag::corners`], so expected and measured quads compare directly. Every geometric value here and on `DetectedTag` is a pixel in a frame of `SceneRegistration::width` x `height` (told to consumers as `DeviceLiveState::frame_width`/`frame_height`).
///
/// Computed where the pose is solved (`vision::registration_stage`), the one place holding the adapted intrinsics, distortion, surface and a fresh pose: one lens-model implementation, and a resolution change or scaled preview cannot desync drawing from image.
///
/// A `None` vertex was refused by the lens model (behind the camera, or outside the calibrated radius where the rational model folds). Consumers must break the polyline there: a folded vertex lands somewhere plausible-looking.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct SurfaceOverlay {
    /// The surface border as a closed polyline, exactly `4 * camera::project::OUTLINE_SEGMENTS` vertices (one per edge start plus interior subdivisions, no duplicated corner, the consumer closes the ring). Subdivided because distortion bows a straight edge; the UI indexes against the count.
    pub outline: Vec<Option<[f32; 2]>>,
    /// Where the profile's `tag_layouts` should land under this pose; beside the measured corners the offset reads a layout-versus-print mismatch directly.
    pub expected_tags: Vec<ExpectedTagQuad>,
    pub targets: Vec<Option<[f32; 2]>>,
}

/// One layout tag's four corners projected under the current pose, `[TL, TR, BR, BL]` like [`super::DetectedTag::corners`].
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct ExpectedTagQuad {
    pub tag_id: u32,
    pub corners: [Option<[f32; 2]>; 4],
}

/// Project the surface border, layout tags and validation targets into this frame's raw pixels (see [`SurfaceOverlay`]); `None` when the frame produced no pose. Cost (`benches/detection.rs`, mid-range Windows laptop): 1.07 us for the projector plus the 64-vertex border, against 8.48 ms of `detect_tags` (~0.03 %). Once per video frame, only when a pose was solved; nothing here touches the 200 Hz gaze path.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_surface_overlay(
rvec: Option<&nalgebra::Vector3<f64>>,
tvec: Option<&nalgebra::Vector3<f64>>,
surface: &crate::surface::Surface,
camera_matrix: &nalgebra::Matrix3<f64>,
distortion: &[f64],
distortion_model: &crate::camera::DistortionModel,
width: u32,
height: u32,
) -> Option<std::sync::Arc<SurfaceOverlay>> {
    let (Some(rvec), Some(tvec)) = (rvec, tvec) else {
        return None;
    };
    let proj = SurfaceProjector::new(
        &[rvec[0], rvec[1], rvec[2]],
        &[tvec[0], tvec[1], tvec[2]],
        camera_matrix,
        distortion,
        distortion_model,
        (width, height),
    );

    let mut outline = Vec::with_capacity(4 * OUTLINE_SEGMENTS);
    project_outline_into(
        &proj,
        surface.width_mm,
        surface.height_mm,
        &mut outline,
    );

    let mut expected_tags = Vec::with_capacity(surface.tag_layouts.len());
    for (&tag_id, layout) in &surface.tag_layouts {
        if layout.len() != 4 {
            continue;
        }
        let mut corners = [None; 4];
        for (slot, pt) in corners.iter_mut().zip(layout) {
            *slot = proj.project_px(f64::from(pt.x), f64::from(pt.y));
        }
        expected_tags.push(ExpectedTagQuad { tag_id, corners });
    }

    let targets = surface
        .validation_targets
        .iter()
        .map(|t| {
            proj.project_px(
                t.x_norm * surface.width_mm,
                t.y_norm * surface.height_mm,
            )
        })
        .collect();

    Some(std::sync::Arc::new(SurfaceOverlay { outline, expected_tags, targets }))
}

