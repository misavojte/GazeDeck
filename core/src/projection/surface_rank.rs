//! `SurfaceRank`: which of several surfaces a gaze sample landed on.
//!
//! One rule for live and offline (`analysis::reproject`), a choice over the set ([`SurfaceRank::pick`]), not a pairwise fold: a tolerance in a pairwise compare is not transitive, so the winner would follow list order.
//! - Inside several extents: nearest along the ray (occlusion), unless others lie within [`NEAR_COPLANAR`] of that depth: then least extent area among those (the nested surface: poster on wall, document on desk mat); equal area by depth; equal both: first listed.
//! - Inside none: least miss in **visual angle** at the camera centre, hit vs the least-angle point on the extent border (exact, per edge on its great-circle arc), so a wall, a monitor and a desk document seen at a grazing angle compare on the scale gaze error lives on; tie by depth, then first listed.
//! - Unknown extent (`!SurfaceSize::is_known`, or `None`) ranks after every known point; unknown extents compare by depth.
//! - Non-finite x, y or depth ranks last; two tie, first surface listed wins.

use super::*;
use crate::surface::SurfaceMm;

/// Inside hits within this fraction of the nearest inside depth count as one layer. Noise: rotation x lever arm (real-frame rot p50 1.03-1.30 deg; 1 deg at 1500 mm lever puts a wall 2.48 % head-on, 3.62 % at 45 deg incidence nearer than its 2 mm poster) plus depth 0.59 % per pose. Cost: a larger surface nearer than a smaller one by < 5 % (50 mm at 1 m, 500 mm at 10 m) loses their overlap to the smaller.
const NEAR_COPLANAR: f64 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceRank {
    /// Miss as visual angle, radians, between the camera-frame hit and the extent border; `0.0` inside; infinite for unknown extent or non-finite point.
    outside: f64,
    depth: f64,
    /// Extent area, mm²; finite inside only.
    area_mm2: f64,
}

impl SurfaceRank {
    /// `(x_mm, y_mm)` is the hit on `plane`, the pose it was projected on.
    #[must_use]
    pub fn new(size: Option<&SurfaceSize>, plane: &SurfacePose, x_mm: f64, y_mm: f64) -> Self {
        // Inside needs camera-Z only.
        let depth = plane.camera_z(x_mm, y_mm);
        if !(x_mm.is_finite() && y_mm.is_finite() && depth.is_finite()) {
            return Self { outside: f64::INFINITY, depth: f64::INFINITY, area_mm2: f64::INFINITY };
        }
        let (outside, area_mm2) = match size {
            Some(s) if s.is_known() => {
                if s.contains(SurfaceMm::new(x_mm, y_mm)) {
                    (0.0, s.width_mm * s.height_mm)
                } else {
                    let hit = plane.to_camera(x_mm, y_mm);
                    let (w, h) = (s.width_mm, s.height_mm);
                    let corners =
                        [plane.to_camera(0.0, 0.0), plane.to_camera(w, 0.0), plane.to_camera(w, h), plane.to_camera(0.0, h)];
                    // atan2, not acos: exact at tiny angles. A tiny miss must not round to inside.
                    let a = least_angle_to_border(&hit, &corners).max(f64::MIN_POSITIVE);
                    (if a.is_finite() { a } else { f64::INFINITY }, f64::INFINITY)
                }
            }
            _ => (f64::INFINITY, f64::INFINITY),
        };
        Self { outside, depth, area_mm2 }
    }

    /// Index of the chosen surface in `ranks` (`None` = that surface gave no hit); `None` if none did. Rule: module doc.
    #[must_use]
    pub fn pick(ranks: &[Option<Self>]) -> Option<usize> {
        // A set minimum: independent of list order.
        let nearest_inside = ranks.iter().flatten().filter(|r| r.outside == 0.0).map(|r| r.depth).reduce(f64::min);
        let mut best: Option<(usize, &Self)> = None;
        for (i, r) in ranks.iter().enumerate() {
            let Some(r) = r else { continue };
            let better = match (nearest_inside, best) {
                (Some(d0), _) if !(r.outside == 0.0 && r.depth <= d0 * (1.0 + NEAR_COPLANAR)) => false,
                (_, None) => true,
                (Some(_), Some((_, b))) => (r.area_mm2, r.depth) < (b.area_mm2, b.depth),
                (None, Some((_, b))) => (r.outside, r.depth) < (b.outside, b.depth),
            };
            if better {
                best = Some((i, r));
            }
        }
        best.map(|(i, _)| i)
    }
}

/// Least angle at the camera centre from `hit` to the quad border. The plane misses the centre, so directions to its points biject onto a hemisphere and an outside hit's nearest extent point is on the border; each edge sweeps the minor great-circle arc between its corner directions, no clipping. A non-finite candidate never wins; a NaN result becomes INFINITY at the caller.
fn least_angle_to_border(hit: &Vector3<f64>, corners: &[Vector3<f64>; 4]) -> f64 {
    // (sin, cos) up to a common positive scale, sin >= 0: angle order = `s1 * c2 < s2 * c1`, one atan2 on the winner.
    let mut best = (f64::NAN, 1.0);
    let mut take = |c: (f64, f64)| {
        // Skipped, not compared: a NaN seed would stick (every later compare false), order-dependent.
        if !(c.0.is_finite() && c.1.is_finite()) {
            return;
        }
        if best.0.is_nan() || c.0 * best.1 < best.0 * c.1 {
            best = c;
        }
    };
    // Per edge: its arc foot if inside, else its first corner; the second corner is the next edge's.
    for i in 0..4 {
        let (a, b) = (&corners[i], &corners[(i + 1) % 4]);
        // (a x hit).(a x b) and (hit x b).(a x b) by Lagrange's identity: dots only.
        let (da, db, e) = (hit.dot(a), hit.dot(b), a.dot(b));
        if a.norm_squared() * db - da * e > 0.0 && da * b.norm_squared() - db * e > 0.0 {
            let n = a.cross(b);
            take((hit.dot(&n).abs(), hit.cross(&n).norm()));
        } else {
            take((hit.cross(a).norm(), hit.dot(a)));
        }
    }
    best.0.atan2(best.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NON_FINITE: [f64; 3] = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

    fn known() -> SurfaceSize {
        SurfaceSize::new(500.0, 300.0)
    }

    /// Head-on plane, origin on the axis at `d` mm.
    fn at(d: f64) -> SurfacePose {
        SurfacePose::new(Vector3::zeros(), Vector3::new(0.0, 0.0, d), DeviceTime(0.0))
    }

    /// A bad corner at index 0 or 2 leaves the angle to the nearest corner (index 1) from the
    /// finite candidates; all NaN gives NaN. The overflow corner lies along `hit`: its cross is
    /// finite (sin ~0) but its dot overflows (cos inf), so unskipped it wins in any order (angle 0).
    #[test]
    fn a_non_finite_candidate_never_wins_in_any_edge_order() {
        let quad = [
            Vector3::new(-1.0, -1.0, 10.0),
            Vector3::new(1.0, -1.0, 10.0),
            Vector3::new(1.0, 1.0, 10.0),
            Vector3::new(-1.0, 1.0, 10.0),
        ];
        let hit = Vector3::new(3.0, -3.0, 10.0);
        let clean = least_angle_to_border(&hit, &quad);
        assert!(clean.is_finite() && clean > 0.01, "{clean}");
        let nan = Vector3::new(f64::NAN, f64::NAN, f64::NAN);
        // Power of two: every cross product exact (0); 30k finite, 100k overflows.
        let overflow = hit * 2f64.powi(1019);
        assert!(hit.dot(&overflow).is_infinite() && hit.cross(&overflow).norm().is_finite());
        for bad in [nan, overflow] {
            for i in [0, 2] {
                let mut q = quad;
                q[i] = bad;
                let a = least_angle_to_border(&hit, &q);
                assert!((a - clean).abs() < 1e-12, "bad corner {bad:?} at {i}: {a} vs {clean}");
            }
        }
        assert!(least_angle_to_border(&hit, &[nan; 4]).is_nan());
    }

    fn finite_points() -> Vec<SurfaceRank> {
        let size = known();
        vec![
            SurfaceRank::new(Some(&size), &at(600.0), 250.0, 150.0),
            SurfaceRank::new(Some(&size), &at(1e6), 5000.0, 5000.0),
            SurfaceRank::new(Some(&SurfaceSize::new(0.0, 0.0)), &at(1e6), 1.0, 1.0),
            SurfaceRank::new(None, &at(1e6), 1.0, 1.0),
        ]
    }

    /// Non-finite x, y or depth ranks after every finite point; two tie.
    #[test]
    fn a_non_finite_point_ranks_last() {
        let size = known();
        let mut checked = 0;
        for bad in NON_FINITE {
            for extent in [Some(&size), Some(&SurfaceSize::new(0.0, 0.0)), None] {
                for (x, y, depth) in [(bad, 150.0, 600.0), (250.0, bad, 600.0), (250.0, 150.0, bad)] {
                    let r = SurfaceRank::new(extent, &at(depth), x, y);
                    for f in finite_points() {
                        assert!(wins(f, r), "{f:?} must win over ({x}, {y}, {depth})");
                    }
                    let other = SurfaceRank::new(Some(&size), &at(f64::NAN), f64::NAN, f64::NAN);
                    assert!(ties(r, other), "two non-finite points tie");
                    checked += 1;
                }
            }
        }
        assert_eq!(checked, 3 * 3 * 3);
    }

    /// Unknown extent loses to a known inside and a known far miss; unknown vs unknown by depth.
    #[test]
    fn an_unknown_extent_ranks_after_every_known_point() {
        let size = known();
        let inside = SurfaceRank::new(Some(&size), &at(2000.0), 250.0, 150.0);
        let far_miss = SurfaceRank::new(Some(&size), &at(2000.0), 5000.0, 5000.0);
        for bad in [
            SurfaceSize::new(0.0, 0.0),
            SurfaceSize::new(-1.0, 300.0),
            SurfaceSize::new(f64::NAN, 300.0),
            SurfaceSize::new(f64::INFINITY, 300.0),
        ] {
            let u = SurfaceRank::new(Some(&bad), &at(600.0), 250.0, 150.0);
            for k in [inside, far_miss] {
                assert!(wins(k, u), "{bad:?}: known {k:?} must win over {u:?}");
            }
            let near = SurfaceRank::new(Some(&bad), &at(600.0), 10.0, 10.0);
            let far = SurfaceRank::new(Some(&SurfaceSize::new(0.0, 0.0)), &at(900.0), 10.0, 10.0);
            assert!(wins(near, far), "{bad:?}: unknown vs unknown is decided by depth");
        }
        let near = SurfaceRank::new(None, &at(600.0), 10.0, 10.0);
        let far = SurfaceRank::new(None, &at(900.0), -9000.0, 10.0);
        assert!(wins(near, far), "None vs None is decided by depth");
    }

    use super::super::fixture::{self, ties, wins, Fixture, DESK_DOCUMENT as DOCUMENT};

    const MONITOR: SurfaceSize = fixture::MONITOR.size;

    fn monitor() -> SurfacePose {
        fixture::MONITOR.surface_pose()
    }

    fn desk_document(askew_deg: f64) -> SurfacePose {
        Fixture::desk_document(askew_deg).surface_pose()
    }

    /// Head-on `w` x `h` plane at depth `d`, hit at its centre.
    fn inside(w: f64, h: f64, d: f64) -> SurfaceRank {
        SurfaceRank::new(Some(&SurfaceSize::new(w, h)), &at(d), w / 2.0, h / 2.0)
    }

    /// Gaze `az_deg` right, `el_deg` down (identity camera: pixel = ray), ranked on `plane`.
    fn rank_of(size: SurfaceSize, plane: &SurfacePose, az_deg: f64, el_deg: f64) -> SurfaceRank {
        let (x, y) = plane
            .project(&Matrix3::identity(), az_deg.to_radians().tan(), el_deg.to_radians().tan())
            .expect("the ray meets the plane");
        SurfaceRank::new(Some(&size), plane, x, y)
    }

    fn angle_deg(a: &Vector3<f64>, b: &Vector3<f64>) -> f64 {
        a.cross(b).norm().atan2(a.dot(b)).to_degrees()
    }

    /// Least angle from camera-frame `hit` to the extent's border: per edge, best 0.5 mm sample, then ternary search within +-0.5 mm of it (angle along a segment is unimodal there). Accuracy < 1e-6 deg; an unrefined sample errs up to ~0.024 deg at 600 mm for small misses.
    fn border_minimum_deg(size: SurfaceSize, plane: &SurfacePose, hit: &Vector3<f64>) -> f64 {
        let p = plane.pose();
        let (w, h) = (size.width_mm, size.height_mm);
        let edges = [((0.0, 0.0), (w, 0.0)), ((w, 0.0), (w, h)), ((w, h), (0.0, h)), ((0.0, h), (0.0, 0.0))];
        edges
            .iter()
            .map(|&((x0, y0), (x1, y1))| {
                let len = (x1 - x0).hypot(y1 - y0);
                let on = |s: f64| {
                    let k = s / len;
                    angle_deg(hit, &(p.r * Vector3::new(x0 + (x1 - x0) * k, y0 + (y1 - y0) * k, 0.0) + p.t))
                };
                let n = (len * 2.0) as usize;
                let best = (0..=n).map(|i| i as f64 * 0.5).min_by(|a, b| on(*a).total_cmp(&on(*b))).expect("samples");
                let (mut lo, mut hi) = ((best - 0.5).max(0.0), (best + 0.5).min(len));
                for _ in 0..60 {
                    let (m1, m2) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
                    if on(m1) < on(m2) {
                        hi = m2;
                    } else {
                        lo = m1;
                    }
                }
                on((lo + hi) / 2.0)
            })
            .fold(f64::INFINITY, f64::min)
    }

    /// A grazing desk document beside a monitor: the angle at the camera, not mm over camera-Z (13.08° vs 7.62° at 21° down, the document wrongly losing).
    #[test]
    fn a_miss_on_a_tilted_plane_is_ranked_by_true_visual_angle() {
        let (m, d) = (monitor(), desk_document(0.0));
        for (el, want_m, want_d, document_wins) in [(21.0, 6.964, 5.565, true), (20.0, 5.964, 6.565, false)] {
            let (rm, rd) = (rank_of(MONITOR, &m, 0.0, el), rank_of(DOCUMENT, &d, 0.0, el));
            assert!((rm.outside.to_degrees() - want_m).abs() < 1e-3, "{el}° monitor {}", rm.outside.to_degrees());
            assert!((rd.outside.to_degrees() - want_d).abs() < 1e-3, "{el}° document {}", rd.outside.to_degrees());
            assert_eq!(wins(rd, rm), document_wins, "{el}°");
            assert_eq!(wins(rm, rd), !document_wins, "{el}°");
        }
        // 25 mm past the document's side: the exact border angle.
        let hit = Vector3::new(-130.0, 300.0, 450.0);
        let side = SurfaceRank::new(Some(&DOCUMENT), &d, -25.0, 150.0).outside.to_degrees();
        let least = border_minimum_deg(DOCUMENT, &d, &hit);
        assert!((side - least).abs() < 1e-3, "side miss {side} vs border minimum {least}");
        assert!((least - 2.431).abs() < 1e-3, "border minimum {least}");
    }

    /// Every miss ranks as the least border angle, over askew, azimuth and elevation, document and monitor; small misses included.
    #[test]
    fn a_miss_rank_is_the_least_angle_to_the_border() {
        let (m, mut checked, mut smallest) = (monitor(), 0, f64::INFINITY);
        let mut check = |size: SurfaceSize, plane: &SurfacePose, az: f64, el: f64| {
            let Some((x, y)) = plane.project(&Matrix3::identity(), az.to_radians().tan(), el.to_radians().tan()) else { return };
            let ranked = SurfaceRank::new(Some(&size), plane, x, y).outside.to_degrees();
            if ranked == 0.0 {
                return;
            }
            let hit = plane.pose().r * Vector3::new(x, y, 0.0) + plane.pose().t;
            let least = border_minimum_deg(size, plane, &hit);
            assert!((ranked - least).abs() < 1e-3, "az {az} el {el}: rank {ranked} vs border {least}");
            checked += 1;
            smallest = smallest.min(ranked);
        };
        for az in (0..=10).step_by(2) {
            for el in (10..=30).step_by(2) {
                check(MONITOR, &m, f64::from(az), f64::from(el));
                for askew in (0..=45).step_by(5) {
                    check(DOCUMENT, &desk_document(f64::from(askew)), f64::from(az), f64::from(el));
                }
            }
        }
        assert!(checked > 300, "only {checked} misses checked");
        assert!(smallest < 0.3, "no small miss in the sweep: {smallest}");
    }

    /// Paper askew on the desk (30° in its plane), gaze 5° right, 20.5° down: the document's true miss is 6.17°, the monitor's 6.44°, so the document takes the sample.
    #[test]
    fn an_askew_desk_document_miss_goes_to_the_truly_nearer_surface() {
        let (m, d) = (monitor(), desk_document(30.0));
        let (az, el) = (5.0_f64, 20.5_f64);
        let (rm, rd) = (rank_of(MONITOR, &m, az, el), rank_of(DOCUMENT, &d, az, el));
        let (x, y) = d.project(&Matrix3::identity(), az.to_radians().tan(), el.to_radians().tan()).expect("hits");
        let hit = d.pose().r * Vector3::new(x, y, 0.0) + d.pose().t;
        let least = border_minimum_deg(DOCUMENT, &d, &hit);
        let ranked = rd.outside.to_degrees();
        assert!((ranked - least).abs() < 1e-3, "rank {ranked} vs border minimum {least}");
        let rm_deg = rm.outside.to_degrees();
        assert!((least - 6.17).abs() < 5e-3, "true document miss {least}");
        assert!((rm_deg - 6.44).abs() < 5e-3, "monitor miss {rm_deg}");
        assert!(rm.outside.to_degrees() > ranked, "monitor {rm:?} must be farther than {rd:?}");
        assert!(wins(rd, rm), "the document is truly nearer");
    }

    /// The live rank decides `gazes.surface`: another outcome here means recorded rows of one format read two ways. Major only: a minor adds keys, no rule.
    #[test]
    fn the_live_surface_rule_is_pinned_beside_the_format_version() {
        let bump = "the live surface rule changed what gazes.surface means: bump the format major in recording_format/version.rs, then this pin and the version.rs pins; if no key changed, append the old version to SAME_ROW_KEYS_AS_CURRENT";
        assert_eq!(crate::recording_format::FormatVersion::CURRENT.major, 1, "{bump}");
        let (m, d) = (monitor(), desk_document(30.0));
        let (rm, rd) = (rank_of(MONITOR, &m, 5.0, 20.5), rank_of(DOCUMENT, &d, 5.0, 20.5));
        assert!(wins(rd, rm), "{bump}: askew document miss vs monitor miss");
        let near = SurfaceRank::new(Some(&known()), &at(600.0), 250.0, 150.0);
        let far = SurfaceRank::new(Some(&known()), &at(900.0), 250.0, 150.0);
        assert!(wins(near, far), "{bump}: inside two planes, the nearer");
        let (px, py) = fixture::NESTED_GAZE_PX;
        let ranked = |f: Fixture| rank_of(f.size, &f.surface_pose(), px.atan().to_degrees(), py.atan().to_degrees());
        let (poster, wall) = (ranked(fixture::POSTER.shifted_z(7.0)), ranked(fixture::WALL.shifted_z(-7.0)));
        assert!(wins(poster, wall), "{bump}: nested poster within the near-coplanar band, though 12 mm farther");
        let miss = SurfaceRank::new(Some(&known()), &at(2000.0), 5000.0, 5000.0);
        let unknown = SurfaceRank::new(None, &at(600.0), 250.0, 150.0);
        assert!(wins(miss, unknown), "{bump}: unknown extent after a known miss");
    }

    /// Inside both, the nearer by more than the band occludes even when larger; inside the band the smaller takes it. The band scales with distance (a documented limit).
    #[test]
    fn a_larger_surface_nearer_than_the_band_still_occludes_a_smaller_one() {
        let tv = inside(1200.0, 700.0, 1000.0);
        let picture = inside(300.0, 200.0, 1100.0);
        assert!(wins(tv, picture), "TV 10 % nearer occludes the picture");
        let pack = |d: f64| inside(100.0, 60.0, d);
        let box_face = inside(400.0, 300.0, 1000.0);
        assert!(wins(pack(1040.0), box_face), "pack 40 mm (4 %) behind the box: inside the band, smaller wins (limit)");
        assert!(wins(box_face, pack(1060.0)), "pack 60 mm (6 %) behind: the box occludes");
        let banner = inside(3000.0, 1000.0, 10_000.0);
        let poster = inside(600.0, 900.0, 10_300.0);
        assert!(wins(poster, banner), "banner 300 mm (3 %) in front at 10 m: poster takes the overlap (limit)");
    }

    /// Three nested hits (large 1000 mm, medium 1040, small 1080): band from the nearest reaches medium only, in every list order. Equal area: nearer. Equal both: first listed.
    #[test]
    fn the_nested_choice_does_not_depend_on_surface_order() {
        let set = [inside(4000.0, 3000.0, 1000.0), inside(600.0, 900.0, 1040.0), inside(100.0, 60.0, 1080.0)];
        for order in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
            let ranks = order.map(|i| Some(set[i]));
            let chosen = SurfaceRank::pick(&ranks).map(|k| order[k]);
            assert_eq!(chosen, Some(1), "order {order:?}");
        }
        let (a, b) = (inside(600.0, 340.0, 700.0), inside(600.0, 340.0, 720.0));
        assert!(wins(a, b), "identical toed-in monitors at the seam: the nearer");
        assert!(ties(a, a), "equal area and depth: first listed");
        assert_eq!(SurfaceRank::pick(&[None, Some(b), None, Some(a)]), Some(3), "a refused surface is skipped");
        assert_eq!(SurfaceRank::pick(&[None, None]), None);
    }
}
