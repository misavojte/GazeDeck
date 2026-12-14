use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};

pub const APP_NAME: &str = "GazeDeck";
#[must_use]
pub fn resolve_app_dir(base: &Path) -> PathBuf {
    base.join(APP_NAME)
}

/// One definition: the app's `ProfileStore` and the tools' default read the same folder.
#[must_use]
pub fn profiles_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("profiles")
}

#[must_use]
pub fn default_profiles_dir() -> PathBuf {
    profiles_dir(&app_data_dir())
}

/// Platform app data dir (`.../GazeDeck`): macOS `~/Library/Application Support`, Linux
/// `~/.local/share`, Windows `%APPDATA%`.
#[must_use] 
pub fn app_data_dir() -> PathBuf {
    let base = dirs::data_dir().unwrap_or_else(|| {
        dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
    });
    resolve_app_dir(&base)
}

/// Default log folder, `~/Documents/GazeDeck`. Only a production launch (`GazeDeck::new`) passes it
/// to [`read_settings_at`]: tests pass a temp folder, so none writes into the operator's Documents.
#[must_use] 
pub fn default_log_folder() -> PathBuf {
    let base = dirs::document_dir().unwrap_or_else(|| {
        dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
    });
    resolve_app_dir(&base)
}

/// The operator's app-wide settings (`settings.json`). A top-level key this build does not know is
/// kept in `extra` and written back, so an older build rewriting the file does not drop a newer
/// build's keys. New field: `#[serde(default)]`. Removed field: add its name to [`RETIRED_KEYS`].
/// Top level only: keys nested in a known field are dropped by an older build.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub log_folder: PathBuf,
    // `max_pose_age_ms` now belongs to the profile's `DetectionConfig`; `RETIRED_KEYS` drops it on
    // read.
    /// Profile opened at the next launch of either client; `None`, or an id no longer on disk,
    /// opens the newest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile_id: Option<String>,
    /// Trackers typed by address (GUI form, CLI `--device neon@IP`): probed at every discovery, so
    /// a network that does not announce them needs no retyping. One entry per unit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub manual_devices: Vec<ManualAddress>,
    /// Unknown top-level keys, written back unchanged. serde consumes known fields first, so
    /// clearing a known field cannot be undone by it.
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

/// A tracker address the operator typed, with the unit that answered there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualAddress {
    pub device_type: gazedeck_core::device::DeviceType,
    pub address: String,
    pub port: u16,
    /// `None` when the unit answered with no id of its own (its address stands in).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware_id: Option<String>,
}

impl ManualAddress {
    /// Whether this entry is the one for a listed device: by unit when the entry knows it (another
    /// unit now answering the address after a lease change is not it), else by address and port.
    #[must_use]
    pub fn names(&self, hardware_id: &str, address: &str, port: u16) -> bool {
        match &self.hardware_id {
            Some(h) => h.eq_ignore_ascii_case(hardware_id),
            None => self.address == address && self.port == port,
        }
    }
}

/// Keys removed on purpose: dropped from `extra` on read, so a future field reusing the name never
/// reads a stale value.
const RETIRED_KEYS: &[&str] = &["max_pose_age_ms", "offline_fixations"];

impl AppSettings {
    /// Defaults, recordings under `log_folder`. No `Default`: the log folder is the caller's
    /// (Documents, or a temp dir in tests).
    #[must_use]
    pub fn new(log_folder: PathBuf) -> Self {
        Self {
            log_folder,
            active_profile_id: None,
            manual_devices: Vec::new(),
            extra: serde_json::Map::new(),
        }
    }

    /// Keeps `a`, dropping entries at its address and port or of its unit (a unit retyped after a
    /// DHCP lease change keeps one entry). `false` when the list already was exactly that.
    pub fn remember_manual(&mut self, a: ManualAddress) -> bool {
        let clashes = |e: &ManualAddress| {
            (e.device_type == a.device_type && e.address == a.address && e.port == a.port)
                || matches!((&e.hardware_id, &a.hardware_id), (Some(x), Some(y)) if x.eq_ignore_ascii_case(y))
        };
        if self.manual_devices.iter().filter(|e| clashes(e)).eq([&a]) {
            return false;
        }
        self.manual_devices.retain(|e| !clashes(e));
        self.manual_devices.push(a);
        true
    }

    /// Drops the entries [`ManualAddress::names`] matches; `false` when none did.
    pub fn forget_manual(&mut self, hardware_id: &str, address: &str, port: u16) -> bool {
        let before = self.manual_devices.len();
        self.manual_devices.retain(|e| !e.names(hardware_id, address, port));
        self.manual_devices.len() != before
    }

    /// `sessions/` in the log folder. One definition, so a recording is listed where it was
    /// written.
    #[must_use]
    pub fn sessions_dir(&self) -> PathBuf {
        self.log_folder.join("sessions")
    }
}

/// A missing file is the defaults (first launch) under `default_log_folder`.
///
/// # Errors
///
/// The file exists but cannot be read or does not parse: defaults standing in for unknown
/// thresholds and log folder would be a silent wrong answer. The error names the path and which of
/// the two.
pub fn read_settings_at(path: &Path, default_log_folder: &Path) -> Result<AppSettings, crate::config::ConfigError> {
    use crate::config::ConfigError;
    match std::fs::read_to_string(path) {
        Ok(data) => parse(&data)
            .map_err(ConfigError::json(format!("{} does not parse", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(AppSettings::new(default_log_folder.to_path_buf())),
        Err(e) => Err(ConfigError::io(format!("{} cannot be read", path.display()))(e)),
    }
}

/// Reference classifier thresholds are snapped to their exact values: two are derived irrationals
/// that lose a ULP through JSON, and `is_reference` is bit-exact.
fn parse(data: &str) -> Result<AppSettings, serde_json::Error> {
    let mut settings: AppSettings = serde_json::from_str(data)?;
    for key in RETIRED_KEYS {
        settings.extra.remove(*key);
    }
    Ok(settings)
}

/// `offline_fixations`, app-wide in an older build, moves into every profile file with no
/// `fixations` of its own, then leaves `settings.json`. Dropped unread, the launch's analysis would
/// recompute every recording under reference thresholds and the operator's values would exist
/// nowhere. Returns the profiles given them.
///
/// # Errors
///
/// `settings.json` exists but cannot be read or parsed, its `offline_fixations` does not parse, or a
/// profile or the settings cannot be written.
pub fn move_retired_fixations(
    settings_path: &Path,
    profiles_dir: &Path,
    default_log_folder: &Path,
) -> Result<usize, crate::config::ConfigError> {
    use crate::config::ConfigError;
    let data = match std::fs::read_to_string(settings_path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(ConfigError::io(format!("{} cannot be read", settings_path.display()))(e)),
    };
    let raw: serde_json::Value =
        serde_json::from_str(&data).map_err(ConfigError::json(format!("{} does not parse", settings_path.display())))?;
    let Some(old) = raw.get("offline_fixations") else { return Ok(0) };
    let config: gazedeck_analysis::fixations::OfflineFixationConfig = serde_json::from_value(old.clone())
        .map_err(ConfigError::json(format!("{} offline_fixations does not parse", settings_path.display())))?;
    let config = config.snapped_to_reference();
    let store = crate::config::study_profile::ProfileStore::at(profiles_dir.to_path_buf());
    let mut moved = 0;
    for entry in std::fs::read_dir(profiles_dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        let own = std::fs::read_to_string(&path)
            .ok()
            .and_then(|d| serde_json::from_str::<serde_json::Value>(&d).ok())
            .is_some_and(|v| v.get("fixations").is_some());
        // A profile that does not load stays as it is: its file is the operator's to repair.
        let Ok(mut profile) = crate::config::study_profile::load_profile_file(&path) else { continue };
        if own {
            continue;
        }
        profile.fixations = config.clone();
        store.save(&profile)?;
        moved += 1;
    }
    // The read drops the retired key, the write removes it: the move runs once.
    update_settings_at(settings_path, default_log_folder, |_| {})?;
    Ok(moved)
}

/// Read fresh, apply `change`, write back atomically; returns what was written. A missing file
/// starts from the defaults. Read-modify-write because GUI and CLI each hold a copy (saving a stale
/// whole copy reverted the other's fields); callers in one process serialise on their own lock.
///
/// # Errors
///
/// The file exists but does not parse (left untouched: defaults over it would lose log folder and
/// thresholds), or the write fails.
pub fn update_settings_at(
    path: &Path,
    default_log_folder: &Path,
    change: impl FnOnce(&mut AppSettings),
) -> Result<AppSettings, crate::config::ConfigError> {
    use crate::config::ConfigError;
    let mut settings = read_settings_at(path, default_log_folder)?;
    change(&mut settings);
    let json = serde_json::to_string_pretty(&settings)
        .map_err(ConfigError::json("serialising settings"))?;
    write_atomically(path, json.as_bytes())?;
    Ok(settings)
}

/// [`gazedeck_core::recording_format::write_atomically`] with a [`crate::config::ConfigError`]: settings and
/// device labels are written as the contract's files are, so a reader never sees one torn (it would
/// read defaults and write them back).
///
/// # Errors
///
/// Directory cannot be created or temp file written or renamed (temp removed); the error names the
/// path.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), crate::config::ConfigError> {
    gazedeck_core::recording_format::write_atomically(path, bytes).map_err(crate::config::ConfigError::io("saving atomically"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn logs() -> &'static Path {
        Path::new("/gazedeck-test-logs")
    }

    #[test]
    fn app_data_dir_ends_with_app_name() {
        let dir = app_data_dir();
        assert!(dir.ends_with(APP_NAME));
    }

    #[test]
    fn default_log_folder_is_under_documents() {
        let folder = default_log_folder();
        assert!(folder.ends_with(APP_NAME));
    }

    #[test]
    fn settings_roundtrip() {
        let settings = AppSettings {
            log_folder: PathBuf::from("/tmp/test-gazedeck-logs"),
            active_profile_id: Some("p1".into()),
            ..AppSettings::new(logs().to_path_buf())
        };
        let json = serde_json::to_string(&settings).unwrap();
        let loaded: AppSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.log_folder, settings.log_folder);
        assert_eq!(loaded.active_profile_id.as_deref(), Some("p1"));
    }

    fn typed(t: gazedeck_core::device::DeviceType, address: &str, port: u16, hw: Option<&str>) -> ManualAddress {
        ManualAddress { device_type: t, address: address.into(), port, hardware_id: hw.map(Into::into) }
    }

    /// A file from before the key loads with an empty list and both values; an empty list writes no key.
    #[test]
    fn settings_without_manual_devices_load_and_round_trip() {
        let old = r#"{"log_folder": "/data/logs", "active_profile_id": "p1"}"#;
        let mut loaded = parse(old).unwrap();
        assert!(loaded.manual_devices.is_empty());
        assert_eq!(loaded.log_folder, PathBuf::from("/data/logs"));
        assert_eq!(loaded.active_profile_id.as_deref(), Some("p1"));
        assert!(!serde_json::to_string(&loaded).unwrap().contains("manual_devices"));

        let g3 = typed(gazedeck_core::device::DeviceType::TobiiG3, "10.0.0.6", 80, Some("TG03B-1"));
        assert!(loaded.remember_manual(g3.clone()));
        let again = parse(&serde_json::to_string(&loaded).unwrap()).unwrap();
        assert_eq!(again.manual_devices, [g3]);
        assert_eq!(again.active_profile_id.as_deref(), Some("p1"));
    }

    /// One entry per unit and per address; forgetting by unit never drops another unit's entry at that address.
    #[test]
    fn manual_addresses_keep_one_entry_per_unit() {
        use gazedeck_core::device::DeviceType::{Neon, TobiiG3};
        let mut s = AppSettings::new(logs().to_path_buf());
        assert!(s.remember_manual(typed(TobiiG3, "10.0.0.5", 80, Some("TG03B-X"))));
        assert!(!s.remember_manual(typed(TobiiG3, "10.0.0.5", 80, Some("TG03B-X"))), "same entry twice");
        assert!(s.remember_manual(typed(TobiiG3, "10.0.0.9", 80, Some("tg03b-x"))), "unit moved");
        assert_eq!(s.manual_devices, [typed(TobiiG3, "10.0.0.9", 80, Some("tg03b-x"))]);
        assert!(s.remember_manual(typed(Neon, "10.0.0.7", 8080, None)));
        assert!(!s.forget_manual("TG03B-Y", "10.0.0.9", 80), "another unit at X's address");
        assert!(s.forget_manual("TG03B-X", "10.0.0.1", 80));
        assert!(s.forget_manual("10.0.0.7", "10.0.0.7", 8080), "no unit id: by address");
        assert!(s.manual_devices.is_empty());
    }

    #[test]
    fn retired_thresholds_move_into_profiles_without_their_own() {
        use gazedeck_analysis::fixations::OfflineFixationConfig;
        use crate::config::study_profile::ProfileStore;
        use crate::config::StudyProfile;
        let dir = scratch("move-fixations");
        let profiles = profiles_dir(&dir);
        let store = ProfileStore::at(profiles.clone());
        let mut custom = OfflineFixationConfig::default();
        custom.i2mc.min_dur_ms += 20.0;
        let square = |x: f32| vec![
            nalgebra::Point2::new(x, 0.0), nalgebra::Point2::new(x + 20.0, 0.0),
            nalgebra::Point2::new(x + 20.0, 20.0), nalgebra::Point2::new(x, 20.0),
        ];
        let surface = gazedeck_core::surface::Surface {
            tag_layouts: std::collections::HashMap::from([(0, square(0.0)), (1, square(200.0))]),
            ..gazedeck_core::surface::Surface::default()
        };
        let valid = |id: &str| StudyProfile {
            id: id.into(),
            surfaces: gazedeck_core::surface::SurfaceSet::single(surface.clone()),
            ..StudyProfile::default()
        };
        store.save(&valid("old")).unwrap();
        let old_file = profiles.join("old.json");
        let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&old_file).unwrap()).unwrap();
        v.as_object_mut().unwrap().remove("fixations");
        std::fs::write(&old_file, v.to_string()).unwrap();
        store.save(&valid("own")).unwrap();
        let settings = dir.join("settings.json");
        std::fs::write(&settings, serde_json::json!({ "log_folder": dir, "offline_fixations": custom }).to_string()).unwrap();
        assert_eq!(move_retired_fixations(&settings, &profiles, &dir).unwrap(), 1);
        assert!(store.load("old").unwrap().fixations.effectively_equals(&custom), "the operator's values kept");
        assert!(store.load("own").unwrap().fixations.effectively_equals(&OfflineFixationConfig::default()), "own values untouched");
        assert!(!std::fs::read_to_string(&settings).unwrap().contains("offline_fixations"));
        assert_eq!(move_retired_fixations(&settings, &profiles, &dir).unwrap(), 0, "runs once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gazedeck-settings-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Two processes: B loaded before A wrote; B's update keeps A's field.
    #[test]
    fn an_update_keeps_fields_another_writer_wrote() {
        let dir = scratch("merge");
        let path = dir.join("settings.json");
        let stale_b = read_settings_at(&path, logs()).unwrap();
        update_settings_at(&path, logs(), |s| s.log_folder = PathBuf::from("/data/a")).unwrap();
        update_settings_at(&path, logs(), |s| s.active_profile_id = Some("pilot".into())).unwrap();
        let on_disk = read_settings_at(&path, logs()).unwrap();
        assert_eq!(on_disk.log_folder, PathBuf::from("/data/a"));
        assert_eq!(on_disk.active_profile_id.as_deref(), Some("pilot"));
        assert_ne!(stale_b.log_folder, on_disk.log_folder, "B's copy was stale");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_unparseable_settings_file_is_refused() {
        let dir = scratch("refused");
        let path = dir.join("settings.json");
        std::fs::write(&path, "{\"log_folder\": \"/data/a\",}").unwrap();
        let e = read_settings_at(&path, logs()).unwrap_err().to_string();
        assert!(e.contains(&path.display().to_string()), "{e}");
        assert!(e.contains("does not parse"), "{e}");
        let unreadable = dir.join("dir.json");
        std::fs::create_dir_all(&unreadable).unwrap();
        let e = read_settings_at(&unreadable, logs()).unwrap_err().to_string();
        assert!(e.contains("cannot be read"), "{e}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_missing_settings_file_is_the_defaults() {
        let dir = scratch("missing");
        let s = read_settings_at(&dir.join("settings.json"), logs()).unwrap();
        assert_eq!(s.log_folder, logs().to_path_buf(), "the caller's default, never Documents");
        assert!(s.active_profile_id.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tools_read_profiles_where_the_app_writes_them() {
        assert_eq!(default_profiles_dir(), profiles_dir(&app_data_dir()));
        assert_eq!(profiles_dir(&app_data_dir()), app_data_dir().join("profiles"));
    }

    #[test]
    fn an_unparseable_settings_file_is_not_overwritten() {
        let dir = scratch("corrupt");
        let path = dir.join("settings.json");
        std::fs::write(&path, br#"{"log_folder": "#).unwrap();
        let before = std::fs::read(&path).unwrap();
        let r = update_settings_at(&path, logs(), |s| s.active_profile_id = Some("x".into()));
        assert!(r.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_settings_write_leaves_no_temp_file() {
        let dir = scratch("tmp");
        let path = dir.join("settings.json");
        update_settings_at(&path, logs(), |s| s.active_profile_id = Some("a".into())).unwrap();
        update_settings_at(&path, logs(), |s| s.active_profile_id = Some("b".into())).unwrap();
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["settings.json".to_string()]);
        assert_eq!(read_settings_at(&path, logs()).unwrap().active_profile_id.as_deref(), Some("b"));
        let blocked = dir.join("blocked");
        std::fs::create_dir_all(blocked.join("settings.json")).unwrap();
        let err = update_settings_at(&blocked.join("settings.json"), logs(), |s| s.active_profile_id = None).unwrap_err();
        assert!(matches!(err, crate::config::ConfigError::Io { .. }), "{err}");
        assert!(err.to_string().contains(&blocked.join("settings.json").display().to_string()), "{err}");
        assert_eq!(std::fs::read_dir(&blocked).unwrap().count(), 1);
        // The write itself (device labels call it too) fails at the rename: a ConfigError naming
        // the path, no temp file.
        let err = write_atomically(&blocked.join("settings.json"), b"{}").unwrap_err();
        assert!(matches!(err, crate::config::ConfigError::Io { .. }), "{err}");
        assert!(err.to_string().contains(&blocked.join("settings.json").display().to_string()), "{err}");
        assert_eq!(std::fs::read_dir(&blocked).unwrap().count(), 1, "no temp file beside it");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_settings_without_active_profile_id_load() {
        let written = AppSettings { log_folder: PathBuf::from("/tmp/x"), ..AppSettings::new(logs().to_path_buf()) };
        let mut v = serde_json::to_value(&written).unwrap();
        v.as_object_mut().unwrap().remove("active_profile_id");
        let json = v.to_string();
        assert!(!json.contains("active_profile_id"));
        let loaded: AppSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.log_folder, PathBuf::from("/tmp/x"));
        assert!(loaded.active_profile_id.is_none());
    }

    /// Thresholds moved to the profile: an old key in the file is dropped, never written back.
    #[test]
    fn the_retired_threshold_key_is_dropped() {
        let dir = scratch("retired");
        let path = dir.join("settings.json");
        std::fs::write(&path, r#"{"log_folder": "/data/a", "offline_fixations": {"reproject": false}}"#).unwrap();
        let again = update_settings_at(&path, logs(), |s| s.active_profile_id = Some("b".into())).unwrap();
        assert!(!again.extra.contains_key("offline_fixations"));
        assert!(!std::fs::read_to_string(&path).unwrap().contains("offline_fixations"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_settings_with_max_pose_age_key_still_load() {
        let json = r#"{"log_folder":"/tmp/x","max_pose_age_ms":75}"#;
        let loaded: AppSettings = serde_json::from_str(json).unwrap();
        assert_eq!(loaded.log_folder, PathBuf::from("/tmp/x"));
    }

    /// The file as a raw JSON object: what was dropped or kept is a fact about the file, not
    /// `AppSettings`.
    fn raw_object(path: &Path) -> serde_json::Map<String, serde_json::Value> {
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        v.as_object().expect("settings.json top level is an object").clone()
    }

    #[test]
    fn an_unknown_settings_key_survives_an_update() {
        let dir = scratch("unknown");
        let path = dir.join("settings.json");
        let foreign = r#"{"mode": "dense", "values": [1, 0.5, -1.25, "two", null], "inner": {"k": -7}}"#;
        let original = format!(r#"{{"log_folder": "/data/a", "future_key": {foreign}, "future_flag": true}}"#);
        std::fs::write(&path, &original).unwrap();
        let expected: serde_json::Value = serde_json::from_str(&original).unwrap();
        update_settings_at(&path, logs(), |s| s.active_profile_id = Some("pilot".into())).unwrap();
        update_settings_at(&path, logs(), |s| s.log_folder = PathBuf::from("/data/b")).unwrap();
        let on_disk = raw_object(&path);
        assert_eq!(on_disk.get("future_key"), expected.get("future_key"));
        assert_eq!(on_disk.get("future_flag"), Some(&serde_json::Value::Bool(true)));
        assert_eq!(on_disk.get("log_folder"), Some(&serde_json::json!("/data/b")));
        assert_eq!(on_disk.get("active_profile_id"), Some(&serde_json::json!("pilot")));
        assert!(!on_disk.contains_key("extra"), "the map is flattened, not nested");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clearing_a_known_field_is_not_resurrected() {
        let dir = scratch("forget");
        let path = dir.join("settings.json");
        std::fs::write(&path, r#"{"log_folder": "/data/a", "active_profile_id": "pilot", "future_key": 1}"#).unwrap();
        update_settings_at(&path, logs(), |s| s.active_profile_id = None).unwrap();
        let on_disk = raw_object(&path);
        assert!(!on_disk.contains_key("active_profile_id"), "{on_disk:?}");
        assert_eq!(on_disk.get("future_key"), Some(&serde_json::json!(1)));
        update_settings_at(&path, logs(), |s| s.log_folder = PathBuf::from("/data/b")).unwrap();
        assert!(!raw_object(&path).contains_key("active_profile_id"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A known key with a wrong type, or a non-object top level, is refused and the file left as it
    /// was.
    #[test]
    fn a_known_key_with_a_wrong_type_is_refused() {
        let dir = scratch("wrongtype");
        let path = dir.join("settings.json");
        for bad in [r#"{"log_folder": 5}"#, r#"{"log_folder": "/data/a", "active_profile_id": 5}"#, "[]"] {
            std::fs::write(&path, bad).unwrap();
            let r = update_settings_at(&path, logs(), |s| s.active_profile_id = Some("x".into()));
            assert!(r.is_err(), "{bad} was accepted");
            assert_eq!(std::fs::read(&path).unwrap(), bad.as_bytes(), "{bad} was rewritten");
            assert!(read_settings_at(&path, logs()).is_err(), "{bad} read as settings");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_retired_settings_key_is_dropped_on_update() {
        let dir = scratch("retired");
        let path = dir.join("settings.json");
        std::fs::write(&path, r#"{"log_folder": "/data/a", "max_pose_age_ms": 75, "future_key": 1}"#).unwrap();
        update_settings_at(&path, logs(), |s| s.active_profile_id = Some("p".into())).unwrap();
        let on_disk = raw_object(&path);
        assert!(!on_disk.contains_key("max_pose_age_ms"), "{on_disk:?}");
        assert_eq!(on_disk.get("future_key"), Some(&serde_json::json!(1)));
        assert_eq!(on_disk.get("log_folder"), Some(&serde_json::json!("/data/a")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// No retired name may be a field (it would be read into it, never reach `extra`, and the
    /// retirement would silently stop). Only serialised fields are seen: set one with
    /// `skip_serializing_if` here.
    #[test]
    fn retired_keys_are_not_field_names() {
        let all = AppSettings { active_profile_id: Some("p".into()), ..AppSettings::new(logs().to_path_buf()) };
        let v = serde_json::to_value(&all).unwrap();
        let fields = v.as_object().unwrap();
        assert!(fields.contains_key("active_profile_id"), "every field present: {fields:?}");
        for key in RETIRED_KEYS {
            assert!(!fields.contains_key(*key), "{key} is retired but is a field");
        }
    }

    #[test]
    fn default_settings_serialise_only_known_keys() {
        let v = serde_json::to_value(AppSettings::new(logs().to_path_buf())).unwrap();
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["log_folder"]);
    }
}
