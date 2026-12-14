//! `StudyProfile`: the study's surfaces, detector config and gaze broadcast address, plus its
//! on-disk store under the app data dir.

use std::path::{Path, PathBuf};
use std::time::SystemTime;
use crate::config::ConfigError;
use serde::{Deserialize, Serialize};

use gazedeck_core::surface::{Surface, SurfaceSet, SurfaceSetError};
use gazedeck_core::vision::{DetectionConfig, MAX_MAX_POSE_AGE_MS, MAX_MOTION_BUDGET_DEG, MIN_MAX_POSE_AGE_MS};

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct StudyProfile {
    pub id: String,
    pub name: String,
    /// One or more planes; a surface's index names it in the engine, rows and wire records.
    pub surfaces: SurfaceSet,
    /// One detector per device whatever the number of surfaces.
    pub detection_config: DetectionConfig,
    pub bcast_host: String,
    pub bcast_port: u16,
    /// `false`: a session activates devices and broadcasts gaze but opens no recording; the CLI's
    /// `record` refuses it. Missing key loads `true`.
    #[serde(default = "yes")]
    pub record_evidence: bool,
    /// `false`: no validation; the app refuses validation commands, the manifest says so
    /// (`profile.validation_enabled`) and `validate` neither requires nor checks targets. Missing
    /// key loads `true`.
    #[serde(default = "yes")]
    pub validation_enabled: bool,
    /// Offline fixation thresholds of this study's recordings. Missing key loads the reference
    /// values; a locked profile still saves them (analysis only, never registration).
    #[serde(default)]
    pub fixations: gazedeck_analysis::fixations::OfflineFixationConfig,
    /// `session_id`s of the recordings this study leaves out of its exports (Analyse rows unticked); a GazePlotter bundle refuses them. Sorted, no duplicates.
    /// Analysis only, like `fixations`: kept on this machine, never taken from an imported file.
    #[serde(default)]
    pub excluded: Vec<String>,
    pub is_locked: bool,
}

/// serde default of the two switches above: on, as every earlier profile ran.
fn yes() -> bool {
    true
}

impl Default for StudyProfile {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name: "Default Study".into(),
            surfaces: SurfaceSet::single(Surface::default()),
            detection_config: DetectionConfig::default(),
            bcast_host: "127.0.0.1".into(),
            bcast_port: 8888,
            record_evidence: true,
            validation_enabled: true,
            fixations: gazedeck_analysis::fixations::OfflineFixationConfig::default(),
            excluded: Vec::new(),
            is_locked: false,
        }
    }
}

impl StudyProfile {
    #[must_use]
    pub fn registration_setup(&self) -> gazedeck_core::vision::RegistrationSetup {
        gazedeck_core::vision::RegistrationSetup {
            surfaces: self.surfaces.clone(),
            detection: self.detection_config.clone(),
        }
    }

    /// The first of [`Self::problems`]; gates loading, so a new rule can make a saved profile vanish.
    pub fn validate(&self) -> Result<(), ProfileError> {
        self.problems().into_iter().next().map_or(Ok(()), Err)
    }

    /// Every rule the profile breaks, in rule order: surfaces, then detection.
    #[must_use]
    pub fn problems(&self) -> Vec<ProfileError> {
        // Validation off: its targets are neither required nor checked.
        let mut out: Vec<ProfileError> =
            self.surfaces.problems(self.validation_enabled).into_iter().map(ProfileError::Surfaces).collect();
        let age = self.detection_config.max_pose_age_ms;
        if !(MIN_MAX_POSE_AGE_MS..=MAX_MAX_POSE_AGE_MS).contains(&age) {
            out.push(ProfileError::InvalidMaxPoseAge {
                value: age,
                min: MIN_MAX_POSE_AGE_MS,
                max: MAX_MAX_POSE_AGE_MS,
            });
        }
        // 0 switches the carry off; NaN fails the range too.
        let budget = self.detection_config.motion_budget_deg;
        if !(0.0..=MAX_MOTION_BUDGET_DEG).contains(&budget) {
            out.push(ProfileError::InvalidMotionBudget { value: budget, max: MAX_MOTION_BUDGET_DEG });
        }
        out
    }

    /// Tag ids outside Tag36h11, with their surface's index, sorted by surface then id. Checked at
    /// creation, not by `validate`: an older profile with one still loads.
    #[must_use]
    pub fn tags_outside_family(&self) -> Vec<(u8, u32)> {
        let mut out: Vec<(u8, u32)> = self
            .surfaces
            .iter()
            .flat_map(|(i, s)| {
                s.tag_layouts.keys().filter(|&&id| id >= gazedeck_core::surface::TAG36H11_CODES).map(move |&id| (i, id))
            })
            .collect();
        out.sort_unstable();
        out
    }

    /// Bring a pre-multi-surface profile to today's shape: `surfaces: [surface]`,
    /// `detection_config` lifted; a surface's wire-only `id` is dropped, order kept. Idempotent.
    #[must_use]
    pub fn migrate_json(mut v: serde_json::Value) -> serde_json::Value {
        let Some(obj) = v.as_object_mut() else { return v };
        if let Some(mut surface) = obj.remove("surface") {
            if let Some(s) = surface.as_object_mut() {
                if let Some(det) = s.remove("detection_config") {
                    obj.entry("detection_config").or_insert(det);
                }
                let unnamed = s.get("name").and_then(|n| n.as_str()).is_none_or(|n| n.trim().is_empty());
                if unnamed {
                    s.insert("name".into(), "Surface 1".into());
                }
            }
            obj.entry("surfaces").or_insert_with(|| serde_json::Value::Array(vec![surface]));
        }
        if let Some(surfaces) = obj.get_mut("surfaces").and_then(serde_json::Value::as_array_mut) {
            for s in surfaces.iter_mut().filter_map(serde_json::Value::as_object_mut) {
                s.remove("id");
            }
        }
        obj.entry("detection_config")
            .or_insert_with(|| serde_json::to_value(DetectionConfig::default()).unwrap_or_default());
        v
    }
}

/// Why a [`StudyProfile`] failed [`StudyProfile::validate`]; shown verbatim in the editor.
#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error(transparent)]
    Surfaces(#[from] SurfaceSetError),
    #[error("Max pose age must be {min} to {max} ms, not {value}.")]
    InvalidMaxPoseAge { value: u32, min: u32, max: u32 },
    #[error("Motion budget must be 0 to {max} degrees, not {value}.")]
    InvalidMotionBudget { value: f64, max: f64 },
}

impl From<ProfileError> for String {
    fn from(e: ProfileError) -> Self {
        e.to_string()
    }
}

/// Profile persistence rooted at an explicit directory (app: `settings::profiles_dir(config dir)`;
/// tests: a temp dir).
pub struct ProfileStore {
    dir: PathBuf,
}

impl ProfileStore {
    #[must_use]
    pub fn at(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        Self { dir }
    }

    /// Newest-first by mtime. [`ProfileStore::save`] keeps the mtime of the file it replaces, so
    /// mtime is creation time, the picker's ordering.
    #[must_use]
    pub fn list(&self) -> Vec<StudyProfile> {
        let mut entries: Vec<(PathBuf, SystemTime)> = Vec::new();

        if let Ok(read_dir) = std::fs::read_dir(&self.dir) {
            for entry in read_dir.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|ext| ext != "json") {
                    continue;
                }
                let mtime = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                entries.push((path, mtime));
            }
        }

        entries.sort_by_key(|e| std::cmp::Reverse(e.1));
        entries
            .into_iter()
            .filter_map(|(p, _)| load_profile_from_path(&p))
            .collect()
    }

    /// The profile file for `id`, read strictly: `Ok(None)` when absent, `Err` naming path and why
    /// when it does not load or loads as another id (a copied export); [`ProfileStore::list`] skips
    /// such a file silently.
    ///
    /// # Errors
    ///
    /// As above.
    pub fn open(&self, id: &str) -> Result<Option<StudyProfile>, String> {
        let path = self.path_for(id);
        if !path.exists() {
            return Ok(None);
        }
        let profile = load_profile_file(&path)?;
        if profile.id != id {
            return Err(format!("profile {}: holds id {}, not {id}", path.display(), profile.id));
        }
        Ok(Some(profile))
    }

    #[must_use]
    pub fn load(&self, id: &str) -> Option<StudyProfile> {
        load_profile_from_path(&self.path_for(id))
    }

    /// Write `<id>.json` atomically; a replaced file keeps its mtime (set on the temp file before
    /// the rename), so the picker order never changes on a rewrite.
    ///
    /// # Errors
    ///
    /// The profile cannot be serialised or the file written (the old file is then untouched).
    pub fn save(&self, profile: &StudyProfile) -> Result<(), ConfigError> {
        let json = serde_json::to_string_pretty(profile)
            .map_err(ConfigError::json("serialising profile"))?;
        let path = self.path_for(&profile.id);
        let created = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        gazedeck_core::recording_format::write_atomically_dated(&path, json.as_bytes(), created)
            .map_err(ConfigError::io(format!("writing {}", path.display())))
    }

    /// Whether a file for `id` exists whether or not it loads: a file failing validation still
    /// holds the operator's profile, and a save under its id would replace it.
    #[must_use]
    pub fn has_file(&self, id: &str) -> bool {
        self.path_for(id).exists()
    }

    pub fn delete(&self, id: &str) -> Result<(), ConfigError> {
        let path = self.path_for(id);
        if path.exists() {
            std::fs::remove_file(&path)
                .map_err(ConfigError::io(format!("deleting {}", path.display())))?;
        }
        Ok(())
    }

    fn path_for(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }
}

/// Migrated ([`StudyProfile::migrate_json`]) and validated; the error names path and why.
pub fn load_profile_file(path: &Path) -> Result<StudyProfile, String> {
    let data = std::fs::read_to_string(path).map_err(|e| format!("profile {}: {e}", path.display()))?;
    let value: serde_json::Value =
        serde_json::from_str(&data).map_err(|e| format!("profile {}: not JSON: {e}", path.display()))?;
    let mut profile: StudyProfile = serde_json::from_value(StudyProfile::migrate_json(value))
        .map_err(|e| format!("profile {}: not a study profile: {e}", path.display()))?;
    // A reference threshold can lose a ULP through JSON; `is_reference` is bit-exact.
    profile.fixations = profile.fixations.snapped_to_reference();
    profile.validate().map_err(|e| format!("profile {}: invalid: {e}", path.display()))?;
    Ok(profile)
}

/// A profile failing `StudyProfile::validate` is not surfaced (as `surface_io`). A missing file is
/// a plain `None`; any other reason is logged.
fn load_profile_from_path(path: &Path) -> Option<StudyProfile> {
    if !path.exists() {
        return None;
    }
    load_profile_file(path).map_err(|e| log::warn!("{e}: skipped")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (ProfileStore, PathBuf) {
        let dir = std::env::temp_dir()
            .join(format!("gazedeck-profile-io-test-{}", uuid::Uuid::new_v4()));
        (ProfileStore::at(dir.clone()), dir)
    }

    #[test]
    fn save_and_load_profile_in_injected_dir() {
        let (store, dir) = temp_store();

        // `load` goes through `Surface::validate`, which needs `surface::MIN_TAG_LAYOUTS` tags.
        let square = |x: f32, y: f32| vec![
            nalgebra::Point2::new(x, y), nalgebra::Point2::new(x + 20.0, y),
            nalgebra::Point2::new(x + 20.0, y + 20.0), nalgebra::Point2::new(x, y + 20.0),
        ];
        let surface = Surface {
            tag_layouts: std::collections::HashMap::from([(0, square(0.0, 0.0)), (1, square(200.0, 150.0))]),
            ..Surface::default()
        };
        let profile = StudyProfile {
            name: "Test Profile".into(),
            surfaces: SurfaceSet::single(surface),
            ..StudyProfile::default()
        };

        store.save(&profile).expect("save");
        let loaded = store.load(&profile.id).expect("load");

        assert_eq!(loaded.name, "Test Profile");
        assert_eq!(loaded.id, profile.id);
        assert_eq!(store.list().len(), 1);

        store.delete(&profile.id).expect("delete");
        assert!(store.load(&profile.id).is_none());

        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_single_surface_profile_migrates_to_a_set() {
        let legacy = serde_json::json!({
            "id": "x", "name": "Old", "bcast_host": "127.0.0.1", "bcast_port": 8888, "is_locked": true,
            "surface": {
                "width_mm": 297.0, "height_mm": 210.0, "viewing_distance_mm": 600.0,
                "tag_layouts": {}, "validation_targets": [],
                "detection_config": { "quad_decimate": 2.0, "decode_sharpening": 0.25, "nthreads": 1, "max_pose_age_ms": 75 }
            }
        });
        let p: StudyProfile = serde_json::from_value(StudyProfile::migrate_json(legacy)).expect("migrates");
        assert_eq!(p.surfaces.len(), 1);
        assert_eq!(p.surfaces.as_slice()[0].name, "Surface 1");
        assert_eq!(p.detection_config.max_pose_age_ms, 75);
    }

    /// A surface is its index, never an id: migration drops a stored id and keeps the order.
    #[test]
    fn a_surface_id_is_dropped_and_the_order_kept() {
        let mut v = serde_json::to_value(StudyProfile::default()).unwrap();
        let one = v["surfaces"][0].clone();
        let mut a = one.clone();
        a["id"] = 7.into();
        a["name"] = "Left".into();
        let mut b = one;
        b["id"] = 3.into();
        b["name"] = "Right".into();
        v["surfaces"] = serde_json::json!([a, b]);
        let m = StudyProfile::migrate_json(v);
        assert!(m["surfaces"].as_array().unwrap().iter().all(|s| s.get("id").is_none()));
        assert_eq!((m["surfaces"][0]["name"].as_str(), m["surfaces"][1]["name"].as_str()), (Some("Left"), Some("Right")));
    }

    /// The GUI never edits the motion budget, so an imported file is the only way in: the gate
    /// holds the carry's bound.
    #[test]
    fn the_motion_budget_is_bounded_by_the_carry_limit() {
        let square = |x: f32, y: f32| vec![
            nalgebra::Point2::new(x, y), nalgebra::Point2::new(x + 20.0, y),
            nalgebra::Point2::new(x + 20.0, y + 20.0), nalgebra::Point2::new(x, y + 20.0),
        ];
        let surface = Surface {
            tag_layouts: std::collections::HashMap::from([(0, square(0.0, 0.0)), (1, square(200.0, 150.0))]),
            ..Surface::default()
        };
        let with_budget = |deg: f64| {
            let mut p = StudyProfile { surfaces: SurfaceSet::single(surface.clone()), ..StudyProfile::default() };
            p.detection_config.motion_budget_deg = deg;
            p.validate()
        };
        for ok in [0.0, DetectionConfig::default().motion_budget_deg, MAX_MOTION_BUDGET_DEG] {
            assert!(with_budget(ok).is_ok(), "{ok} deg is inside the bound");
        }
        for bad in [-1.0, MAX_MOTION_BUDGET_DEG + 0.5, f64::NAN, f64::INFINITY] {
            assert!(
                matches!(with_budget(bad), Err(ProfileError::InvalidMotionBudget { .. })),
                "{bad} deg must be refused"
            );
        }
    }

    #[test]
    fn a_current_profile_is_untouched_by_migration() {
        let p = StudyProfile::default();
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(StudyProfile::migrate_json(v.clone()), v);
    }

    #[test]
    fn tag_ids_outside_tag36h11_are_reported_not_refused_on_load() {
        let square = |x: f32| vec![
            nalgebra::Point2::new(x, 0.0), nalgebra::Point2::new(x + 20.0, 0.0),
            nalgebra::Point2::new(x + 20.0, 20.0), nalgebra::Point2::new(x, 20.0),
        ];
        let mut surface = Surface { name: "Map".into(), ..Surface::default() };
        surface.tag_layouts = std::collections::HashMap::from([(586, square(0.0)), (587, square(100.0)), (900, square(200.0))]);
        let p = StudyProfile { surfaces: SurfaceSet::single(surface), ..StudyProfile::default() };
        assert!(p.validate().is_ok());
        assert_eq!(p.tags_outside_family(), vec![(0, 587), (0, 900)]);
    }

    /// A rewrite (import applying an address) keeps the picker order: the mtime is set on the temp
    /// file before the rename.
    #[test]
    fn atomic_write_keeps_the_given_mtime() {
        let dir = std::env::temp_dir().join(format!("gazedeck-atomic-mtime-{}", uuid::Uuid::new_v4()));
        let path = dir.join("a.json");
        let then = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        gazedeck_core::recording_format::write_atomically_dated(&path, b"first", None).unwrap();
        gazedeck_core::recording_format::write_atomically_dated(&path, b"second", Some(then)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), then);
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, ["a.json"], "no temp file left");

        let store = ProfileStore::at(dir.clone());
        let p = StudyProfile { id: "keep".into(), ..StudyProfile::default() };
        store.save(&p).unwrap();
        let file = dir.join("keep.json");
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(then).unwrap();
        store.save(&StudyProfile { bcast_port: 9999, ..p }).unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), then);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The picker and the no-remembered-id activation take the first entry: newest file first.
    #[test]
    fn list_is_newest_first_by_mtime() {
        let (store, dir) = temp_store();
        let square = |x: f32, y: f32| vec![
            nalgebra::Point2::new(x, y), nalgebra::Point2::new(x + 20.0, y),
            nalgebra::Point2::new(x + 20.0, y + 20.0), nalgebra::Point2::new(x, y + 20.0),
        ];
        let base = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        // Saved in an order matching neither mtime order nor id order.
        let mut ids = Vec::new();
        for (name, age_s) in [("middle", 100u64), ("newest", 0), ("oldest", 200)] {
            let profile = StudyProfile {
                name: name.into(),
                surfaces: SurfaceSet::single(Surface {
                    tag_layouts: std::collections::HashMap::from([(0, square(0.0, 0.0)), (1, square(200.0, 150.0))]),
                    ..Surface::default()
                }),
                ..StudyProfile::default()
            };
            store.save(&profile).expect("save");
            let f = std::fs::File::options().write(true).open(store.path_for(&profile.id)).expect("open");
            f.set_modified(base - std::time::Duration::from_secs(age_s)).expect("set mtime");
            ids.push((name, profile.id));
        }
        let id_of = |n: &str| ids.iter().find(|(name, _)| *name == n).unwrap().1.clone();
        let listed: Vec<String> = store.list().into_iter().map(|p| p.id).collect();
        assert_eq!(listed, [id_of("newest"), id_of("middle"), id_of("oldest")]);
        std::fs::remove_dir_all(dir).ok();
    }
}
