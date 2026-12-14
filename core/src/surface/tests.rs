use std::collections::HashMap;

use nalgebra::Point2;

use super::tag_layout::{distance_to_tags, point_in_keepout, TagLayouts};
use super::validation_target::{MAX_TARGET_SPREAD, TARGET_TAG_CLEARANCE_FRAC};
use super::*;


fn hits_any_tag(
    x_mm: f64,
    y_mm: f64,
    tag_layouts: &TagLayouts,
) -> bool {
    tag_layouts.values().any(|c| point_in_keepout(c, SurfaceMm::new(x_mm, y_mm)))
}

/// Two small tags in opposite corners: clears `MIN_TAG_LAYOUTS` for tests not about tag placement.
fn two_corner_tags(w: f64, h: f64) -> TagLayouts {
    let s = 20.0f32;
    let (w, h) = (w as f32, h as f32);
    let square = |x: f32, y: f32| vec![
        Point2::new(x, y), Point2::new(x + s, y), Point2::new(x + s, y + s), Point2::new(x, y + s),
    ];
    HashMap::from([(0, square(0.0, 0.0)), (1, square(w - s, h - s))])
}

#[test]
fn surface_normalize_point_centre() {
    let s = Surface::default(); // 297 x 210 mm
    let SurfaceNorm { x: u, y: v } = s.normalize_point(SurfaceMm::new(s.width_mm / 2.0, s.height_mm / 2.0));
    assert!((u - 0.5).abs() < 1e-12);
    assert!((v - 0.5).abs() < 1e-12);
}

#[test]
fn surface_normalize_point_out_of_bounds_is_preserved() {
    let s = Surface::default();
    let SurfaceNorm { x: u, .. } = s.normalize_point(SurfaceMm::new(-s.width_mm, 0.0));
    assert!(u < 0.0, "out-of-surface gaze must remain out of range, got {u}");
}

#[test]
fn surface_roundtrips_through_json() {
    let mut s = Surface::default();
    s.tag_layouts.insert(
        7,
        vec![
            Point2::new(0.0, 0.0),
            Point2::new(100.0, 0.0),
            Point2::new(100.0, 50.0),
            Point2::new(0.0, 50.0),
        ],
    );
    let json = serde_json::to_string(&s).unwrap();
    let back: Surface = serde_json::from_str(&json).unwrap();
    assert_eq!(back.width_mm, s.width_mm);
    assert_eq!(back.height_mm, s.height_mm);
    assert_eq!(back.tag_layouts.len(), 1);
    assert_eq!(back.tag_layouts[&7].len(), 4);
    assert_eq!(back.validation_targets, s.validation_targets);
    assert!(!back.validation_targets.is_empty());
}

#[test]
fn default_targets_scale_with_surface_size() {
    // 60x50 mm: even the 5-cross's tightest pair (~31 mm) is under the 50 mm floor at 600 mm: only
    // the centre target is safe.
    let small = default_validation_targets_for(60.0, 50.0);
    assert_eq!(small.len(), 1);
    assert!((small[0].x_norm - 0.5).abs() < 1e-12);
    assert!((small[0].y_norm - 0.5).abs() < 1e-12);
    assert_eq!(small[0].label, "T1");

    // A4 at 600 mm: the 9-grid's tightest step is 84 mm (0.4 x 210), clear of the floor.
    let medium = default_validation_targets_for(297.0, 210.0);
    assert_eq!(medium.len(), 9);
    for (i, t) in medium.iter().enumerate() {
        assert_eq!(t.label, format!("T{}", i + 1));
    }

    let large = default_validation_targets_for(800.0, 600.0);
    assert_eq!(large.len(), 9);

    let labels: std::collections::HashSet<_> =
        large.iter().map(|t| t.label.clone()).collect();
    assert_eq!(labels.len(), large.len());
}

/// The spacing floor scales with viewing distance: 20 mm (`merge_dist_deg`) and 50 mm
/// (`max_disp_deg`) are exact round trips at the 600 mm design distance, so the floor is `max(40,
/// 50) = 50` there and fivefold at 3000 mm.
#[test]
fn min_target_spacing_scales_with_viewing_distance() {
    assert!((min_target_spacing_mm(600.0) - 50.0).abs() < 1e-6);
    assert!((min_target_spacing_mm(3000.0) - 250.0).abs() < 1e-6);
}

/// Layout reach is the inverse of the floor: the A4 9-grid's closest pair (84 mm) holds to 84 / 50
/// x 600 = 1008 mm. The layout validates at any distance; the report says when the measured
/// distance exceeded it.
#[test]
fn max_viewing_distance_is_the_inverse_of_the_spacing_floor() {
    let s = Surface { tag_layouts: two_corner_tags(297.0, 210.0), ..Surface::default() };
    assert_eq!(s.validation_targets.len(), 9, "fixture assumes the 9-grid");
    s.validate().expect("9-grid on A4 validates");
    assert!((s.max_viewing_distance_mm() - 1008.0).abs() < 1e-6);
    assert!((max_viewing_distance_mm(min_target_spacing_mm(3000.0)) - 3000.0).abs() < 1e-6);
    let one = Surface { validation_targets: default_validation_targets_for(60.0, 50.0), ..Surface::default() };
    assert_eq!(one.max_viewing_distance_mm(), f64::INFINITY);
}

/// Tight spacing is allowed; two targets on one spot are not.
#[test]
fn surface_validate_rejects_only_coincident_targets() {
    let t = |label: &str, x: f64| ValidationTarget { x_norm: x, y_norm: 0.5, label: label.into() };
    let tight = Surface {
        tag_layouts: two_corner_tags(297.0, 210.0),
        validation_targets: vec![t("A", 0.5), t("B", 0.55)],
        ..Surface::default()
    };
    tight.validate().expect("15 mm apart is tight, not invalid");
    let same = Surface { validation_targets: vec![t("A", 0.5), t("B", 0.5)], ..tight };
    let err = same.validate().expect_err("coincident targets must be rejected");
    assert!(matches!(err, SurfaceError::TargetsCoincide { .. }), "got {err:?}");
}

/// No hard-coded size cut-offs: density is the densest pattern whose tightest pair clears the floor
/// at 600 mm.
#[test]
fn default_target_density_is_derived_from_the_design_distance() {
    // 150x70 mm phone: the 5-cross's tightest pair is 0.8 x 70 = 56 mm, clear of the floor.
    assert_eq!(default_target_density(150.0, 70.0), 5);
    assert_eq!(default_target_density(297.0, 210.0), 9);
    assert_eq!(default_target_density(60.0, 50.0), 1);
}

/// A tag under a default target is a position the operator cannot mark: the pattern must pull in
/// off it, keep its symmetry, stay a legal surface.
#[test]
fn default_targets_pull_in_off_the_tags() {
    // 700 x 500 mm with a 200 mm tag in each corner at a 20 mm margin: the 0.25/0.75 ring lands at
    // (175, 125), inside the corner keep-out reaching (245, 245).
    let mut tag_layouts = HashMap::new();
    let (w, h, size, margin) = (700.0f32, 500.0f32, 200.0f32, 20.0f32);
    for (i, (x, y)) in [
        (margin, margin),
        (w - margin - size, margin),
        (w - margin - size, h - margin - size),
        (margin, h - margin - size),
    ]
    .into_iter()
    .enumerate()
    {
        tag_layouts.insert(
            i as u32,
            vec![
                Point2::new(x, y),
                Point2::new(x + size, y),
                Point2::new(x + size, y + size),
                Point2::new(x, y + size),
            ],
        );
    }

    let naive = default_validation_targets_for(f64::from(w), f64::from(h));
    let naive_clashes = naive.iter().any(|t| {
        hits_any_tag(t.x_norm * f64::from(w), t.y_norm * f64::from(h), &tag_layouts)
    });
    assert!(naive_clashes, "test fixture should put the old pattern on the tags");

    let fixed = default_validation_targets_for_surface(
        f64::from(w),
        f64::from(h),
        &tag_layouts,
    );
    assert_eq!(fixed.len(), naive.len(), "pattern density must not change");
    for t in &fixed {
        assert!(
            !hits_any_tag(t.x_norm * f64::from(w), t.y_norm * f64::from(h), &tag_layouts),
            "target {} still sits on a tag at ({}, {})",
            t.label, t.x_norm, t.y_norm
        );
    }
    let centre = fixed.iter().find(|t| t.label == "T5").expect("centre target");
    assert!((centre.x_norm - 0.5).abs() < 1e-9 && (centre.y_norm - 0.5).abs() < 1e-9);
    let surface = Surface {
        width_mm: f64::from(w),
        height_mm: f64::from(h),
        tag_layouts: tag_layouts.clone(),
        name: "Surface 1".into(),
        validation_targets: fixed,
        validation_accuracy_threshold_deg: None,
    };
    surface.validate().expect("pulled-in pattern is still a valid surface");
    assert!(surface.targets_on_tags().is_empty());
}

/// With nothing to avoid the pattern opens fully: validation error is worst at the edges.
#[test]
fn pattern_opens_to_the_edges_without_tags() {
    for (w, h) in [(100.0, 80.0), (297.0, 210.0), (800.0, 600.0)] {
        let plain = default_validation_targets_for(w, h);
        let with_none =
            default_validation_targets_for_surface(w, h, &HashMap::new());
        assert_eq!(plain, with_none, "an empty tag map must change nothing");
    }
    let nine = default_validation_targets_for(800.0, 600.0);
    assert_eq!(nine.len(), 9);
    let outer = 0.5 - MAX_TARGET_SPREAD / 2.0;
    assert!((nine[0].x_norm - outer).abs() < 1e-9 && (nine[0].y_norm - outer).abs() < 1e-9);
    assert!((nine[8].x_norm - (1.0 - outer)).abs() < 1e-9);
    assert!(nine.iter().all(|t| (0.0..=1.0).contains(&t.x_norm)
        && (0.0..=1.0).contains(&t.y_norm)));
}

/// Small markers must buy edge coverage: shrinking the tags moves the outer ring outward.
#[test]
fn smaller_tags_widen_the_pattern() {
    let (w, h) = (1512.0f32, 945.0f32);
    let layouts_for = |size: f32| {
        let margin = 38.0f32;
        let mut layouts = HashMap::new();
        for (i, (x, y)) in [
            (margin, margin),
            (w - margin - size, margin),
            (w - margin - size, h - margin - size),
            (margin, h - margin - size),
        ]
        .into_iter()
        .enumerate()
        {
            layouts.insert(
                i as u32,
                vec![
                    Point2::new(x, y),
                    Point2::new(x + size, y),
                    Point2::new(x + size, y + size),
                    Point2::new(x, y + size),
                ],
            );
        }
        layouts
    };
    let ring_for = |size: f32| {
        let layouts = layouts_for(size);
        let targets = validation_targets_for_surface(
            f64::from(w),
            f64::from(h),
            &layouts,
            Some(9),
        );
        // Real clearance, not merely no overlap: a point escapes a corner marker on one axis while
        // hugging its edge, leaving nowhere to draw the mark.
        let clearance = f64::from(w.min(h)) * TARGET_TAG_CLEARANCE_FRAC;
        for t in &targets {
            let gap = distance_to_tags(
                SurfaceMm::new(t.x_norm * f64::from(w), t.y_norm * f64::from(h)),
                &layouts,
            );
            assert!(
                gap >= clearance,
                "{} sits {gap:.1} from a tag, under the {clearance:.1} floor",
                t.label
            );
        }
        targets.iter().map(|t| t.x_norm).fold(f64::INFINITY, f64::min)
    };

    let big = ring_for(280.0);
    let small = ring_for(96.0);
    let widest = 0.5 - MAX_TARGET_SPREAD / 2.0;
    assert!(
        small < big,
        "small tags must open the pattern wider than large ones (small {small}, big {big})"
    );
    assert!(big > widest, "large tags must pull the pattern in, got {big}");
    assert!(
        small < widest + 0.05,
        "small tags must leave it near fully open, got {small}"
    );
}

/// A tag over the centre cannot be escaped by shrinking: the layout is left alone and
/// `targets_on_tags` reports the clash.
#[test]
fn unescapable_tag_reports_rather_than_degrades() {
    let mut tag_layouts = HashMap::new();
    tag_layouts.insert(
        0,
        vec![
            Point2::new(50.0, 50.0),
            Point2::new(550.0, 50.0),
            Point2::new(550.0, 350.0),
            Point2::new(50.0, 350.0),
        ],
    );
    let targets = default_validation_targets_for_surface(
        600.0,
        400.0,
        &tag_layouts,
    );
    assert_eq!(targets, default_validation_targets_for(600.0, 400.0));
    // A bystander tag clears the MIN_TAG_LAYOUTS floor.
    tag_layouts.insert(1, vec![
        Point2::new(585.0, 385.0), Point2::new(595.0, 385.0),
        Point2::new(595.0, 395.0), Point2::new(585.0, 395.0),
    ]);
    let surface = Surface {
        width_mm: 600.0,
        height_mm: 400.0,
        tag_layouts,
        name: "Surface 1".into(),
        validation_targets: targets,
        validation_accuracy_threshold_deg: None,
    };
    assert!(!surface.targets_on_tags().is_empty());
    surface.validate().expect("a clash must not invalidate the surface");
}

/// The keep-out is the tag plus one module: a target just outside the printable still counts as a
/// clash.
#[test]
fn keepout_includes_the_quiet_zone() {
    let mut tag_layouts = HashMap::new();
    tag_layouts.insert(
        0,
        vec![
            Point2::new(0.0, 0.0),
            Point2::new(80.0, 0.0),
            Point2::new(80.0, 80.0),
            Point2::new(0.0, 80.0),
        ],
    );
    // One module is 10 mm: 85 mm is in the quiet zone, 95 mm clear of both.
    assert!(hits_any_tag(85.0, 40.0, &tag_layouts));
    assert!(!hits_any_tag(95.0, 40.0, &tag_layouts));
}

#[test]
fn surface_validate_accepts_default_plus_two_tags() {
    let s = Surface {
        tag_layouts: two_corner_tags(297.0, 210.0),
        ..Surface::default()
    };
    s.validate().expect("default plus MIN_TAG_LAYOUTS tags is valid");
}

/// A bare `Surface::default()` has no tags and no sane default placement: it must fail now, not
/// lock a profile that can never register a frame.
#[test]
fn surface_validate_rejects_too_few_tags() {
    let err = Surface::default().validate().expect_err("no tags can never bootstrap a pose");
    assert!(
        matches!(err, SurfaceError::TooFewTagLayouts { count: 0, min: MIN_TAG_LAYOUTS }),
        "got {err:?}"
    );

    let mut one_tag = Surface::default();
    one_tag.tag_layouts.insert(0, vec![
        Point2::new(0.0, 0.0), Point2::new(50.0, 0.0), Point2::new(50.0, 50.0), Point2::new(0.0, 50.0),
    ]);
    let err = one_tag.validate().expect_err("one tag can only continue a lock, never start one");
    assert!(
        matches!(err, SurfaceError::TooFewTagLayouts { count: 1, min: MIN_TAG_LAYOUTS }),
        "got {err:?}"
    );
}

#[test]
fn surface_validate_rejects_empty_targets() {
    let mut s = Surface::default();
    s.validation_targets.clear();
    assert!(s.validate().is_err());
}

#[test]
fn surface_validate_rejects_oob_target() {
    let mut s = Surface::default();
    s.validation_targets[0].x_norm = 1.5;
    assert!(s.validate().is_err());
}

#[test]
fn surface_validate_rejects_duplicate_labels() {
    let mut s = Surface::default();
    let first_label = s.validation_targets[0].label.clone();
    s.validation_targets.push(ValidationTarget {
        x_norm: 0.1,
        y_norm: 0.1,
        label: first_label,
    });
    assert!(s.validate().is_err());
}

#[test]
fn surface_validate_rejects_too_many_targets() {
    let s = Surface {
        validation_targets: (0..=MAX_VALIDATION_TARGETS)
            .map(|i| ValidationTarget {
                x_norm: 0.5,
                y_norm: 0.5,
                label: format!("X{i}"),
            })
            .collect(),
        ..Surface::default()
    };
    assert!(s.validate().is_err());
}

#[test]
fn validation_targets_mm_projects_through_bbox() {
    let s = Surface {
        width_mm: 400.0,
        height_mm: 300.0,
        tag_layouts: HashMap::new(),
        name: "Surface 1".into(),
        validation_targets: vec![ValidationTarget {
            x_norm: 0.25,
            y_norm: 0.5,
            label: "centre-left".into(),
        }],
        validation_accuracy_threshold_deg: None,
    };
    let mm = s.validation_targets_mm();
    assert_eq!(mm.len(), 1);
    assert!((mm[0].x_mm - 100.0).abs() < 1e-9);
    assert!((mm[0].y_mm - 150.0).abs() < 1e-9);
    assert_eq!(mm[0].label, "centre-left");
}

/// A layout that cost a measured session four of six tags:
/// 1.8 mm margin under a 3.375 mm quiet zone. The report names each tag and shortfall and leaves
/// the surface valid (it depends on what lies beyond the edge, which no profile records).
#[test]
fn a_tag_whose_quiet_zone_runs_off_the_surface_is_reported_not_rejected() {
    let mut tag_layouts = HashMap::new();
    let square = |x: f32, y: f32, s: f32| {
        vec![
            Point2::new(x, y),
            Point2::new(x + s, y),
            Point2::new(x + s, y + s),
            Point2::new(x, y + s),
        ]
    };
    for (id, x, y) in [
        (0u32, 1.8, 1.8),
        (1, 159.0, 1.8),
        (2, 316.2, 1.8),
        (3, 1.8, 159.6),
        (4, 159.0, 159.6),
        (5, 316.2, 159.6),
    ] {
        tag_layouts.insert(id, square(x, y, 27.0));
    }
    let surface = Surface {
        width_mm: 345.0,
        height_mm: 188.4,
        tag_layouts,
        name: "Surface 1".into(),
        validation_targets: default_validation_targets_for(345.0, 188.4),
        validation_accuracy_threshold_deg: None,
    };

    let short = surface.tags_without_quiet_zone();
    assert_eq!(
        short.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        vec![0, 1, 2, 3, 4, 5],
        "every tag in this layout is short of its quiet zone"
    );
    for (id, mm) in &short {
        assert!(
            (mm - (27.0 / 8.0 - 1.8)).abs() < 1e-3,
            "tag {id} is short by one module minus the margin, got {mm} (f32 corners, hence the tolerance)"
        );
    }
    surface.validate().expect("a short quiet zone must not invalidate the surface");

    // Widen the margin to one module and the report clears.
    let mut roomy = surface.clone();
    roomy.tag_layouts.insert(0, square(27.0 / 8.0, 27.0 / 8.0, 27.0));
    assert!(
        !roomy.tags_without_quiet_zone().iter().any(|(id, _)| *id == 0),
        "a margin of exactly one module is enough"
    );
}

fn set_member(name: &str, first_tag: u32, targets: bool) -> Surface {
    let sq = |x: f32| vec![
        nalgebra::Point2::new(x, 0.0), nalgebra::Point2::new(x + 20.0, 0.0),
        nalgebra::Point2::new(x + 20.0, 20.0), nalgebra::Point2::new(x, 20.0),
    ];
    let mut s = Surface { name: name.into(), ..Surface::default() };
    s.tag_layouts = std::collections::HashMap::from([(first_tag, sq(0.0)), (first_tag + 1, sq(250.0))]);
    if !targets {
        s.validation_targets.clear();
    }
    s
}

#[test]
fn two_monitors_with_disjoint_tags_and_one_validation_surface_validate() {
    let set = SurfaceSet::new(vec![set_member("Left", 0, true), set_member("Right", 2, false)]);
    set.validate().expect("valid two-surface set");
    assert_eq!(set.validation_surface().map(|(i, _)| i), Some(0));
}

#[test]
fn a_tag_on_two_surfaces_is_refused_and_named() {
    let set = SurfaceSet::new(vec![set_member("Left", 0, true), set_member("Right", 1, false)]);
    let e = set.validate().unwrap_err().to_string();
    assert!(e.contains("Tag 1") && e.contains("Left") && e.contains("Right"), "{e}");
}

#[test]
fn validation_runs_on_exactly_one_surface() {
    let none = SurfaceSet::new(vec![set_member("Left", 0, false), set_member("Right", 2, false)]);
    assert!(matches!(none.validate(), Err(SurfaceSetError::NoValidationSurface)));
    let two = SurfaceSet::new(vec![set_member("Left", 0, true), set_member("Right", 2, true)]);
    assert!(matches!(two.validate(), Err(SurfaceSetError::TwoValidationSurfaces { .. })));
}

#[test]
fn surface_names_are_unique() {
    let names = SurfaceSet::new(vec![set_member("Map", 0, true), set_member("Map", 2, false)]);
    assert!(matches!(names.validate(), Err(SurfaceSetError::DuplicateName { .. })));
}

#[test]
fn problems_lists_every_rule_and_validate_refuses_with_the_first() {
    let unnamed = set_member(" ", 0, true);
    let mut one_tag = set_member("Right", 10, false);
    one_tag.tag_layouts.remove(&11);
    let mut sharing = set_member("Third", 1, true);
    sharing.tag_layouts.remove(&2);
    sharing.tag_layouts.insert(20, set_member("x", 20, false).tag_layouts[&20].clone());
    let set = SurfaceSet::new(vec![unnamed, one_tag, sharing]);
    let problems = set.problems(true);
    let kinds: Vec<_> = problems
        .iter()
        .map(|p| match p {
            SurfaceSetError::EmptyName { index } => format!("name {index}"),
            SurfaceSetError::Surface { index, source: SurfaceError::TooFewTagLayouts { .. }, .. } => format!("tags {index}"),
            SurfaceSetError::SharedTag { tag_id, index, .. } => format!("shared {tag_id} {index}"),
            SurfaceSetError::TwoValidationSurfaces { index, .. } => format!("two {index}"),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(kinds, ["name 0", "tags 1", "shared 1 2", "two 2"]);
    assert!(matches!(set.validate(), Err(SurfaceSetError::EmptyName { index: 0 })));
    assert_eq!(problems[0].to_string(), "Surface 1 needs a name.");
    assert_eq!(problems[1].to_string(), "Right: at least 2 tags are needed, it has 1: fewer can never find the surface.");
    assert!(problems[2].to_string().starts_with("Tag 1 is on both \"Surface 1\" and \"Third\""), "{}", problems[2]);
    assert!(matches!(SurfaceSet::new(Vec::new()).problems(true).as_slice(), [SurfaceSetError::Empty]));
}

#[test]
fn invalid_size_hides_size_dependent_rules() {
    let mut s = Surface { width_mm: 0.0, ..Surface::default() };
    s.tag_layouts = two_corner_tags(297.0, 210.0);
    s.validation_targets = vec![
        ValidationTarget { x_norm: 0.2, y_norm: 0.5, label: "T1".into() },
        ValidationTarget { x_norm: 0.8, y_norm: 0.5, label: "T2".into() },
    ];
    let problems = s.problems(true);
    assert!(matches!(problems.as_slice(), [SurfaceError::InvalidWidth]), "{problems:?}");
    let named = SurfaceSet::single(Surface { name: "Map".into(), ..s }).problems(true);
    assert_eq!(named.len(), 1, "{named:?}");
    assert_eq!(named[0].to_string(), "Map: width must be more than 0 mm.");
}

#[test]
fn a_margin_of_one_module_on_an_odd_width_is_no_quiet_zone_shortfall() {
    let (w, h, side) = (297.3, 210.7, 27.0f32);
    let m = side / 8.0;
    let sq = |x: f32, y: f32| vec![Point2::new(x, y), Point2::new(x + side, y), Point2::new(x + side, y + side), Point2::new(x, y + side)];
    let (x1, y1) = (w as f32 - m - side, h as f32 - m - side);
    let s = Surface {
        width_mm: w,
        height_mm: h,
        tag_layouts: HashMap::from([(0, sq(m, m)), (1, sq(x1, y1))]),
        ..Surface::default()
    };
    assert_eq!(s.tags_without_quiet_zone(), Vec::<(u32, f64)>::new());
}
