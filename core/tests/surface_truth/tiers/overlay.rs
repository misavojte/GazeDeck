//! The overlay must land on the tags it was solved from.
//!
//! End-to-end: rendered frame -> real detector -> real `PnP` -> forward
//! projection. Pins the corner-for-corner correspondence between
//! `DetectedTag::corners` and a `tag_layouts` entry; a rotated or reversed order
//! (`vision::apriltag` owns the one reversal) offsets a corner by most of a tag
//! width. Round-trip tests in `camera::project` use the same points on both
//! sides and cannot catch it.

use gazedeck_core::camera::project::OUTLINE_SEGMENTS;
use gazedeck_core::clock::DeviceTime;
use gazedeck_core::vision::RegistrationStage;

use crate::render;
use crate::scene::Scene;

const DEV_ID: u32 = 11;

/// Corner agreement budget, px. Noise only; `projection::MAX_REPROJ_ERROR_PX`
/// gates poses at 2.0 px mean, so a larger gap is a convention bug.
const CORNER_TOL_PX: f32 = 3.0;

#[test]
fn the_expected_tag_quads_land_on_the_detected_ones() {
    let scene = Scene::head_on(500.0, (0.5, 0.5));
    let r = render::scene(&scene);

    let mut worker = RegistrationStage::new(&scene.intrinsics, scene.surface.clone(), gazedeck_core::vision::DetectionConfig::default());
    let pkt = worker.process_frame(
        &r.image,
        r.width as u32,
        r.height as u32,
        DeviceTime(1.0),
        DEV_ID,
        Some(0),
    ).remove(0);

    assert!(pkt.rvec.is_some(), "no pose; nothing to project");
    let ov = pkt
        .surface_overlay
        .as_ref()
        .expect("a solved pose must carry an overlay");

    let mut compared = 0;
    for tag in pkt.detected_tags.iter() {
        let Some(exp) = ov.expected_tags.iter().find(|e| e.tag_id == tag.tag_id) else {
            continue;
        };
        for (i, (measured, expected)) in tag.corners.iter().zip(&exp.corners).enumerate() {
            let e = expected.unwrap_or_else(|| {
                panic!("tag {} corner {i} did not project at all", tag.tag_id)
            });
            let (dx, dy) = (e[0] - measured.0, e[1] - measured.1);
            let err = (dx * dx + dy * dy).sqrt();
            assert!(
                err <= CORNER_TOL_PX,
                "tag {} corner {i}: expected ({:.2}, {:.2}) but the detector \
                 measured ({:.2}, {:.2}), {err:.2} px apart. At this magnitude \
                 the corner ORDER disagrees, not the pose.",
                tag.tag_id,
                e[0],
                e[1],
                measured.0,
                measured.1
            );
            compared += 1;
        }
    }
    assert!(compared >= 4, "compared only {compared} corners; fixture found no known tags");
}

#[test]
fn the_outline_spans_the_surface_in_frame_pixels() {
    let scene = Scene::head_on(500.0, (0.5, 0.5));
    let r = render::scene(&scene);

    let mut worker = RegistrationStage::new(&scene.intrinsics, scene.surface.clone(), gazedeck_core::vision::DetectionConfig::default());
    let pkt =
        worker.process_frame(&r.image, r.width as u32, r.height as u32, DeviceTime(1.0), DEV_ID, Some(0)).remove(0);
    let ov = pkt.surface_overlay.as_ref().expect("posed frame carries an overlay");

    assert_eq!(
        ov.outline.len(),
        4 * OUTLINE_SEGMENTS,
        "the outline stride is a contract the UI indexes against"
    );
    assert_eq!(
        ov.targets.len(),
        scene.surface.validation_targets.len(),
        "targets are paired with the profile positionally"
    );

    // Head-on at 500 mm every vertex must project, and tags fall inside the border.
    let pts: Vec<[f32; 2]> = ov.outline.iter().copied().map(Option::unwrap).collect();
    let min_x = pts.iter().map(|p| p[0]).fold(f32::MAX, f32::min);
    let max_x = pts.iter().map(|p| p[0]).fold(f32::MIN, f32::max);
    let min_y = pts.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
    let max_y = pts.iter().map(|p| p[1]).fold(f32::MIN, f32::max);

    for tag in pkt.detected_tags.iter() {
        for (cx, cy) in tag.corners {
            assert!(
                cx >= min_x - 1.0 && cx <= max_x + 1.0 && cy >= min_y - 1.0 && cy <= max_y + 1.0,
                "detected tag {} has a corner at ({cx:.1}, {cy:.1}) outside the \
                 projected surface bounds x[{min_x:.1}, {max_x:.1}] \
                 y[{min_y:.1}, {max_y:.1}]; the surface is drawn in the wrong place",
                tag.tag_id
            );
        }
    }
}

#[test]
fn a_frame_with_no_tags_carries_no_overlay() {
    let scene = Scene::head_on(500.0, (0.5, 0.5));
    let r = render::scene(&scene);
    let blank = vec![0u8; r.image.len()];

    let mut worker = RegistrationStage::new(&scene.intrinsics, scene.surface.clone(), gazedeck_core::vision::DetectionConfig::default());
    let pkt =
        worker.process_frame(&blank, r.width as u32, r.height as u32, DeviceTime(1.0), DEV_ID, Some(0)).remove(0);

    assert!(pkt.detected_tags.is_empty(), "a blank frame has no tags");
    assert!(
        pkt.surface_overlay.is_none(),
        "with no pose there is no plane to project, so the UI must draw no surface"
    );
}
