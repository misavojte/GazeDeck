use crate::config::StudyProfile;
use gazedeck_core::surface::{Surface, SurfaceSet};
use serde_json::{json, Value};

use super::*;
use crate::offline::test_recording::plain_profile;

fn draft(p: &StudyProfile) -> Value {
    serde_json::to_value(p).unwrap()
}

fn check_value(v: &Value) -> ProfileCheck {
    check_profile(&v.to_string())
}

/// `(field, surface, sentence)` per problem.
fn listed(c: &ProfileCheck) -> Vec<(ProfileField, Option<u32>, String)> {
    c.problems.iter().map(|p| (p.field, p.surface, p.sentence.clone())).collect()
}

/// A second surface as the editor adds it: no tags, no targets.
fn new_surface(name: &str) -> Surface {
    let mut s = Surface { name: name.into(), ..Surface::default() };
    s.validation_targets.clear();
    s
}

#[test]
fn valid_draft_has_no_problems() {
    let c = check_value(&draft(&plain_profile("Reading")));
    assert!(c.problems.is_empty(), "{:?}", listed(&c));
    assert_eq!(c.surfaces.len(), 1);
    assert!(c.surfaces[0].reach_mm.is_some_and(f64::is_finite));
    assert_eq!((c.limits.max_surfaces, c.limits.min_tags, c.limits.max_tag_id), (8, 2, 586));
    assert_eq!((c.limits.max_targets, c.limits.min_port, c.limits.max_port), (32, 1024, 65535));
}

#[test]
fn check_reports_each_problem_on_its_surface_and_field() {
    let mut p = plain_profile(" ");
    let mut list = p.surfaces.as_slice().to_vec();
    let mut second = new_surface("Right");
    second.tag_layouts = list[0].tag_layouts.clone();
    second.tag_layouts.insert(600, second.tag_layouts[&1].clone());
    list.push(second);
    p.surfaces = SurfaceSet::new(list);
    p.bcast_host = " ".into();
    p.bcast_port = 1023;
    p.detection_config.max_pose_age_ms = 0;
    let c = check_value(&draft(&p));
    let got: Vec<_> = listed(&c).into_iter().map(|(f, s, _)| (f, s)).collect();
    use ProfileField as F;
    assert_eq!(
        got,
        [
            (F::Name, None),
            (F::Tags, Some(1)),
            (F::Tags, Some(1)),
            (F::Detection, None),
            (F::Tags, Some(1)),
            (F::Broadcast, None),
            (F::Broadcast, None),
        ],
        "{:?}",
        listed(&c)
    );
    let sentences: Vec<_> = c.problems.iter().map(|p| p.sentence.as_str()).collect();
    assert!(sentences[1].starts_with("Tag 0 is on both \"Surface 1\" and \"Right\""), "{}", sentences[1]);
    assert_eq!(sentences[3], "Max pose age must be 5 to 500 ms, not 0.");
    assert_eq!(sentences[4], "Right: tag 600 is not a Tag36h11 ID (0 to 586), so it can never be detected. Remove it or lower the Start ID.");
    assert_eq!(sentences[6], "Port must be between 1024 and 65535.");
    assert_eq!(c.surfaces.len(), 2);

    // A new second surface (no tags, no targets) leaves step 2 passable.
    let mut fresh = plain_profile("Two");
    let mut list = fresh.surfaces.as_slice().to_vec();
    list.push(new_surface("Surface 2"));
    fresh.surfaces = SurfaceSet::new(list);
    let c = check_value(&draft(&fresh));
    assert!(c.problems.iter().all(|p| !matches!(p.field, F::Surfaces | F::Size)), "{:?}", listed(&c));
    assert!(c.problems.iter().any(|p| p.field == F::Tags && p.surface == Some(1)));

    // Names differing by spaces only: one sentence (core's untrimmed rule does not also fire).
    let mut spaced = plain_profile("Spaced");
    let mut list = spaced.surfaces.as_slice().to_vec();
    let mut a = list[0].clone();
    a.name = "A".into();
    let mut b = new_surface(" A");
    b.tag_layouts = list[0].tag_layouts.iter().map(|(id, c)| (id + 10, c.clone())).collect();
    let mut c3 = new_surface("A ");
    c3.tag_layouts = list[0].tag_layouts.iter().map(|(id, c)| (id + 20, c.clone())).collect();
    list = vec![a, b, c3];
    spaced.surfaces = SurfaceSet::new(list);
    let c = check_value(&draft(&spaced));
    let names: Vec<_> = c.problems.iter().filter(|p| p.field == F::Surfaces).map(|p| p.sentence.clone()).collect();
    assert_eq!(names, ["Two surfaces are both called \"A\"."]);
}

#[test]
fn unreadable_draft_fields_become_problems() {
    use ProfileField as F;
    let base = draft(&plain_profile("Reading"));
    let one = |edit: &dyn Fn(&mut Value)| {
        let mut v = base.clone();
        edit(&mut v);
        listed(&check_value(&v))
    };
    let port = "Port must be between 1024 and 65535.".to_string();
    assert_eq!(one(&|v| v["bcast_port"] = json!(70000)), [(F::Broadcast, None, port.clone())]);
    assert_eq!(one(&|v| v["bcast_port"] = Value::Null), [(F::Broadcast, None, port)]);
    let size = one(&|v| v["surfaces"][0]["width_mm"] = Value::Null);
    assert_eq!(size.len(), 1, "{size:?}");
    assert_eq!((size[0].0, size[0].1), (F::Size, Some(0)));
    assert!(size[0].2.ends_with(": width must be more than 0 mm."), "{size:?}");
    let tag = one(&|v| {
        let corners = v["surfaces"][0]["tag_layouts"]["1"].clone();
        v["surfaces"][0]["tag_layouts"]["-1"] = corners;
    });
    assert_eq!(tag.len(), 1, "{tag:?}");
    assert_eq!((tag[0].0, tag[0].1), (F::Tags, Some(0)));
    assert!(tag[0].2.contains("tag -1 is not a Tag36h11 ID"), "{tag:?}");
    let threads = one(&|v| v["detection_config"]["nthreads"] = Value::Null);
    assert_eq!(threads.len(), 1, "{threads:?}");
    assert_eq!((threads[0].0, threads[0].1), (F::Detection, None));
    let junk = listed(&check_profile("{"));
    assert_eq!((junk.len(), junk[0].0), (1, F::Surfaces));
}

#[test]
fn a_file_without_id_checks_as_import_reads_it() {
    let mut v = draft(&plain_profile("Reading"));
    v.as_object_mut().unwrap().remove("id");
    v.as_object_mut().unwrap().remove("is_locked");
    let c = check_value(&v);
    assert!(c.problems.is_empty(), "{:?}", listed(&c));
}

#[tokio::test]
async fn create_refuses_with_the_first_check_sentence() {
    let g = crate::GazeDeck::for_tests();
    for broken in [
        StudyProfile { name: " ".into(), ..plain_profile("x") },
        StudyProfile { bcast_port: 1023, ..plain_profile("Reading") },
        {
            let mut p = plain_profile("Reading");
            let mut list = p.surfaces.as_slice().to_vec();
            list[0].width_mm = 0.0;
            let corners = list[0].tag_layouts[&1].clone();
            list[0].tag_layouts.insert(900, corners);
            p.surfaces = SurfaceSet::new(list);
            p
        },
    ] {
        let first = check_value(&draft(&broken)).problems[0].sentence.clone();
        let e = g.create_profile(broken).await.unwrap_err();
        assert_eq!(e, first);
    }
    assert!(g.profiles().is_empty(), "nothing written");
    let ok = plain_profile("Reading");
    assert!(check_value(&draft(&ok)).problems.is_empty());
    g.create_profile(ok).await.expect("a draft the check passes is created");
    g.stop_broadcaster();
}
