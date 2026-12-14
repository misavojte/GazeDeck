//! `DetectionConfig` must reach libapriltag. Asserts on detection outcome: the
//! same scene keeps all four tags at decimation 1 and loses them at 16
//! (30 mm tags at 500 mm are ~53 px; /16 is ~3 px, below the quad floor).

use gazedeck_core::vision::DetectionConfig;
use gazedeck_core::vision::apriltag::Detector;

use crate::render;
use crate::scene::Scene;

#[test]
fn quad_decimate_reaches_the_detector() {
    let scene = Scene::head_on(500.0, (0.5, 0.5));
    let r = render::scene(&scene);

    let mut fine = Detector::new(DetectionConfig {
        quad_decimate: 1.0,
        ..DetectionConfig::default()
    });
    let found_fine = fine.detect_tags(&r.image, r.width, r.height);
    assert_eq!(
        found_fine.len(),
        4,
        "decimation 1.0 must find all four corner tags, found {}",
        found_fine.len()
    );

    let mut coarse = Detector::new(DetectionConfig {
        quad_decimate: 16.0,
        ..DetectionConfig::default()
    });
    let found_coarse = coarse.detect_tags(&r.image, r.width, r.height);
    assert!(
        found_coarse.is_empty(),
        "decimation 16.0 shrinks 53 px tags to ~3 px; detection must fail; \
         finding {} tag(s) means quad_decimate never reached libapriltag",
        found_coarse.len()
    );
}
