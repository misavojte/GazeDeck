//! `RecordedSetup`: the registration setup a recording was made with (surfaces with tag layouts,
//! detector), for tools that re-read one (benches, re-detection). A manifest without them is
//! refused, never filled from today's profile.

use crate::recorded_session::{Manifest, ManifestDevice};
use gazedeck_core::surface::Surface;
use gazedeck_core::surface::SurfaceSet;
use gazedeck_core::vision::RegistrationSetup;

#[derive(Clone, Debug)]
pub struct RecordedSetup {
    pub setup: RegistrationSetup,
}

impl RecordedSetup {
    /// Reads no profile, creates nothing.
    ///
    /// # Errors
    ///
    /// The manifest records no surfaces with tag layouts, or no detector config.
    pub fn of(manifest: &Manifest, device: &ManifestDevice) -> Result<Self, String> {
        let surfaces = device
            .recorded_surfaces()
            .ok_or("the manifest records no surfaces with tag layouts for this device")?;
        let detection = manifest
            .pipeline
            .as_ref()
            .and_then(|p| p.live.as_ref())
            .map(|l| l.detection.clone())
            .ok_or("the manifest records no detector config (pipeline.live.detection)")?;
        Ok(Self { setup: RegistrationSetup { surfaces, detection } })
    }

    #[must_use]
    pub fn surfaces(&self) -> &SurfaceSet {
        &self.setup.surfaces
    }

    /// Surface `n`, or an error naming `n` and the count: a bench measuring one plane checks its
    /// index here, before any replay or decode.
    pub fn plane(&self, n: usize) -> Result<&Surface, String> {
        let count = self.setup.surfaces.len();
        self.setup
            .surfaces
            .as_slice()
            .get(n)
            .ok_or_else(|| format!("surface {n} does not exist: the recording has {count} surface(s), 0 to {}", count.saturating_sub(1)))
    }

    pub fn plane_line(&self, n: usize) -> Result<String, String> {
        let s = self.plane(n)?;
        Ok(format!("surface {n} \"{}\" of {}", s.name, self.setup.surfaces.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gazedeck_core::recording_format::{LiveConfig, ManifestPipeline};
    use gazedeck_core::surface::ValidationTarget;
    use gazedeck_core::vision::DetectionConfig;
    use serde_json::{json, Value};

    fn square(x: f32, y: f32) -> Vec<nalgebra::Point2<f32>> {
        vec![
            nalgebra::Point2::new(x, y),
            nalgebra::Point2::new(x + 20.0, y),
            nalgebra::Point2::new(x + 20.0, y + 20.0),
            nalgebra::Point2::new(x, y + 20.0),
        ]
    }

    fn surface(name: &str, w: f64, h: f64, ids: [u32; 2], targets: bool) -> Surface {
        Surface {
            name: name.into(),
            width_mm: w,
            height_mm: h,
            tag_layouts: [(ids[0], square(0.0, 0.0)), (ids[1], square(100.0, 80.0))].into_iter().collect(),
            validation_targets: if targets {
                vec![ValidationTarget { x_norm: 0.5, y_norm: 0.5, label: "C".into() }]
            } else {
                Vec::new()
            },
            validation_accuracy_threshold_deg: None,
        }
    }

    fn left() -> Surface {
        surface("Left", 500.0, 300.0, [0, 1], true)
    }

    fn right() -> Surface {
        surface("Right", 400.0, 250.0, [4, 5], false)
    }

    fn snapshot(s: &Surface, with_layouts: bool) -> Value {
        let mut ids: Vec<u32> = s.tag_layouts.keys().copied().collect();
        ids.sort_unstable();
        let mut v = json!({ "name": s.name, "width_mm": s.width_mm, "height_mm": s.height_mm, "tag_ids": ids });
        if with_layouts {
            let layouts: Vec<Value> = ids
                .iter()
                .map(|id| {
                    let c: Vec<[f64; 2]> = s.tag_layouts[id].iter().map(|p| [f64::from(p.x), f64::from(p.y)]).collect();
                    json!({ "id": id, "corners_mm": c })
                })
                .collect();
            v["tag_layouts"] = Value::Array(layouts);
        }
        v
    }

    fn recorded_detection() -> DetectionConfig {
        DetectionConfig { quad_decimate: 3.0, max_pose_age_ms: 90, ..DetectionConfig::default() }
    }

    fn manifest(surfaces: Vec<Value>, detection: bool) -> (Manifest, ManifestDevice) {
        let dev = json!({ "device_id": 1, "label": "neon", "directory": "neon", "surfaces": surfaces });
        let mut m = json!({ "session_id": "s", "devices": [dev] });
        if detection {
            m["pipeline"] = json!(ManifestPipeline {
                live: Some(LiveConfig { detection: recorded_detection(), ..LiveConfig::default() }),
                ..ManifestPipeline::default()
            });
        }
        let m: Manifest = serde_json::from_value(m).expect("manifest parses");
        let d = m.devices[0].clone();
        (m, d)
    }

    fn names(set: &SurfaceSet) -> Vec<&str> {
        set.as_slice().iter().map(|s| s.name.as_str()).collect()
    }

    #[test]
    fn recorded_two_surface_manifest_gives_both_surfaces_in_order() {
        let (m, d) = manifest(vec![snapshot(&left(), true), snapshot(&right(), true)], true);
        let r = RecordedSetup::of(&m, &d).expect("recorded setup");
        assert_eq!(names(r.surfaces()), ["Left", "Right"]);
        for (got, want) in r.surfaces().as_slice().iter().zip([left(), right()]) {
            assert_eq!((got.width_mm, got.height_mm), (want.width_mm, want.height_mm));
            assert_eq!(got.tag_layouts, want.tag_layouts, "{}", want.name);
        }
        assert_eq!(r.setup.detection, recorded_detection());
    }

    /// No layouts or no detector: refused, never filled from a profile.
    #[test]
    fn a_manifest_missing_a_part_is_refused() {
        let (m, d) = manifest(vec![snapshot(&left(), false)], true);
        assert!(RecordedSetup::of(&m, &d).unwrap_err().contains("tag layouts"));
        let (m, d) = manifest(vec![snapshot(&left(), true)], false);
        assert!(RecordedSetup::of(&m, &d).unwrap_err().contains("detector"));
        let (m, d) = manifest(Vec::new(), true);
        assert!(RecordedSetup::of(&m, &d).is_err());
    }

    #[test]
    fn surface_index_out_of_range_is_refused() {
        let (m, d) = manifest(vec![snapshot(&left(), true), snapshot(&right(), true)], true);
        let r = RecordedSetup::of(&m, &d).expect("recorded");
        assert_eq!(r.plane(1).expect("in range").name, "Right");
        assert_eq!(r.plane_line(0).unwrap(), "surface 0 \"Left\" of 2");
        let e = r.plane(2).unwrap_err();
        assert!(e.contains("surface 2") && e.contains("has 2 surface(s)"), "{e}");
        assert!(r.plane_line(7).unwrap_err().contains("surface 7"));
    }
}
