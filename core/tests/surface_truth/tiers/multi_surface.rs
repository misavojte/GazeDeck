//! Several surfaces in one frame through the real `RegistrationStage`.
//!
//! One A4 carries eight tags, split into two surfaces sharing plane and mm frame
//! (corners; edge midpoints). Each must recover the same pose from its own four
//! tags: detection runs once, the solve per surface, no leaning on the other's
//! tags. A surface with no tags in view must not move the visible surface's pose.

use gazedeck_core::clock::DeviceTime;
use gazedeck_core::surface::{Surface, SurfaceSet};
use gazedeck_core::vision::{DetectionConfig, RegistrationStage};

use crate::render;
use crate::scene::Scene;

/// Tags `ids` as their own surface; only the `validation` one keeps the targets.
fn split(surface: &Surface, ids: &[u32], validation: bool, name: &str) -> Surface {
    let mut s = surface.clone();
    s.name = name.into();
    s.tag_layouts.retain(|k, _| ids.contains(k));
    if !validation {
        s.validation_targets.clear();
    }
    s
}

#[test]
fn two_surfaces_sharing_a_frame_each_recover_the_pose_from_their_own_tags() {
    let scene = Scene::head_on_with_tags(500.0, (0.5, 0.5), 8);
    let r = render::scene(&scene);
    let corners = split(&scene.surface, &[0, 1, 2, 3], true, "Corners");
    let mids = split(&scene.surface, &[4, 5, 6, 7], false, "Midpoints");
    let set = SurfaceSet::new(vec![corners, mids]);
    set.validate().expect("disjoint tags, one validation surface");

    let mut stage = RegistrationStage::new(&scene.intrinsics, set, DetectionConfig::default());
    let regs = stage.process_frame(&r.image, r.width as u32, r.height as u32, DeviceTime(1.0), 7, Some(0));
    assert_eq!(regs.len(), 2, "one registration per surface");
    for (i, reg) in regs.iter().enumerate() {
        assert_eq!(usize::from(reg.surface), i);
        assert_eq!(reg.pose_tag_count, 4, "surface {i} solved from its own four tags");
        let t = reg.tvec.expect("pose");
        let err = (t - scene.tvec).norm();
        assert!(err < 2.0, "surface {i}: translation error {err:.3} mm");
    }
    assert_eq!(regs[0].detected_tags.len(), 8, "one detection pass, shared by both");
}

#[test]
fn a_surface_out_of_view_does_not_move_the_visible_surfaces_pose() {
    let scene = Scene::head_on(500.0, (0.5, 0.5));
    let r = render::scene(&scene);
    let mut ghost = split(&scene.surface, &[], false, "Out of view");
    for (k, id) in [500u32, 501, 502, 503].into_iter().enumerate() {
        ghost.tag_layouts.insert(id, scene.surface.tag_layouts[&(k as u32)].clone());
    }
    let mut single = RegistrationStage::new(&scene.intrinsics, scene.surface.clone(), DetectionConfig::default());
    let mut both = RegistrationStage::new(
        &scene.intrinsics,
        SurfaceSet::new(vec![scene.surface.clone(), ghost]),
        DetectionConfig::default(),
    );
    // On frame two the single stage crops to its region; the two-surface stage scans whole.
    for ts in [1.0, 1.033] {
        let a = single.process_frame(&r.image, r.width as u32, r.height as u32, DeviceTime(ts), 7, None).remove(0);
        let b = both.process_frame(&r.image, r.width as u32, r.height as u32, DeviceTime(ts), 7, None);
        assert!(b[1].rvec.is_none(), "no tag of the ghost is in view");
        let (ta, tb) = (a.tvec.expect("pose"), b[0].tvec.expect("pose"));
        assert!((ta - tb).norm() < 0.05, "at {ts}: {ta:?} vs {tb:?}");
    }
}

/// Two A4 monitors on one desk plane, 400 mm apart, each in its own mm frame;
/// `cx` is where on the plane the camera looks.
fn two_monitors_seen_from(cx: f64) -> (Scene, SurfaceSet) {
    let base = Scene::head_on(900.0, (0.5, 0.5));
    let left = split(&base.surface, &[0, 1, 2, 3], true, "Left");
    let mut right = split(&base.surface, &[], false, "Right");
    for (k, id) in [4u32, 5, 6, 7].into_iter().enumerate() {
        right.tag_layouts.insert(id, base.surface.tag_layouts[&(k as u32)].clone());
    }
    // The rendered plane carries both, the right one shifted 400 mm.
    let mut plane = left.clone();
    for (id, corners) in &right.tag_layouts {
        let shifted = corners.iter().map(|p| nalgebra::Point2::new(p.x + 400.0, p.y)).collect();
        plane.tag_layouts.insert(*id, shifted);
    }
    let scene = Scene {
        surface: plane,
        tvec: nalgebra::Vector3::new(-cx, -105.0, 900.0),
        ..base
    };
    (scene, SurfaceSet::new(vec![left, right]))
}

/// The second surface must register on the first frame its tags are readable:
/// the same frame a stage with no search region registers it (out of view means a whole-frame scan).
#[test]
fn a_surface_coming_back_into_view_is_registered_on_its_first_readable_frame() {
    let (scene0, set) = two_monitors_seen_from(348.0);
    let mut shipping = RegistrationStage::new(&scene0.intrinsics, set.clone(), DetectionConfig::default());
    let mut whole = RegistrationStage::new(&scene0.intrinsics, set, DetectionConfig::default());
    whole.set_search_region(gazedeck_core::vision::SearchRegionConfig {
        enabled: false,
        ..gazedeck_core::vision::SearchRegionConfig::default()
    });
    // Both in view, pan left 20 mm/frame (~36 deg/s at 900 mm) until the right monitor
    // is gone, then back right 10 mm/frame.
    let out = 35; // frame at cx = -352: right monitor out of view
    let path: Vec<f64> = (0..=out)
        .map(|k| 348.0 - 20.0 * k as f64)
        .chain((1..=20).map(|k| -352.0 + 10.0 * f64::from(k)))
        .collect();
    let mut first = [None::<usize>; 2];
    let mut gone = false;
    for (n, &cx) in path.iter().enumerate() {
        let (scene, _) = two_monitors_seen_from(cx);
        let r = render::scene(&scene);
        let ts = DeviceTime(1.0 + n as f64 / 30.0);
        for (k, stage) in [&mut shipping, &mut whole].into_iter().enumerate() {
            let regs = stage.process_frame(&r.image, r.width as u32, r.height as u32, ts, 7, None);
            assert!(regs[0].rvec.is_some(), "the left monitor stays in view (frame {n})");
            if n == 0 {
                assert!(regs[1].rvec.is_some(), "both seen together first");
            }
            if n == out {
                gone = regs[1].rvec.is_none();
                if k == 0 {
                    assert!(stage.last_scan_whole(), "a surface out of view is re-acquired by a whole-frame scan");
                }
            }
            if n > out && regs[1].rvec.is_some() && first[k].is_none() {
                first[k] = Some(n);
            }
        }
    }
    assert!(gone, "the right monitor left the view");
    let reference = first[1].expect("the whole-frame stage finds the right monitor again");
    assert_eq!(first[0], Some(reference), "the shipping stage is not a frame late");
}
