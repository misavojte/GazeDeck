//! `CalibrationCache`: the last scene-camera calibration each camera gave, kept in app data so a unit that cannot give it now still gets its own.
//! The Neon reads it from the phone at every probe (no camera unit in its blueprint): never stored or read here. The G3 reads it from the newest recording on its SD card, so an empty card gives nothing; the probe's datasheet fallback is then replaced by the kept copy and the manifest says `cache`.
//! Keyed by tracker model and `DeviceBlueprint::camera_unit_id`: on the G3 the head unit's serial, since the calibration belongs to the head unit's camera, not the recording unit. The key is set only when the probe knows the attached head unit (`system.head-unit-serial`), and for a card read only when the recording was made with it (`meta/HuSerial`): a recording from another head unit is datasheet values, never stored. A blueprint without the key is neither stored nor read: datasheet values with a WARN are honest, a copy that may be another camera's is not.
//! Not caught: a head unit swapped after discovery on a unit listed on its own read, before Start (only `cache` and `spec_default` units are read again at activation); which head unit a recording's calibration came from is not recorded.

use std::path::PathBuf;

use gazedeck_core::camera::{CalibrationData, CalibrationSource};
use gazedeck_core::device::{DeviceBlueprint, DeviceType};
use serde::{Deserialize, Serialize};

use crate::orchestrator::log;
use super::device_labels::is_unit_id;

/// One file per camera unit under `<config dir>/calibrations/`.
#[derive(Debug, Clone)]
pub struct CalibrationCache {
    dir: PathBuf,
}

/// What a cache file holds: the calibration and whose camera it is, checked on load (ASCII case-insensitive) so two ids sanitising to one file name cannot read each other's. Required: a pre-head-unit file has no `camera_unit_id` and does not parse.
#[derive(Debug, Serialize, Deserialize)]
struct CachedCalibration {
    device_type: DeviceType,
    camera_unit_id: String,
    calibration: CalibrationData,
}

impl CalibrationCache {
    /// A cache rooted at `dir`. No I/O until a read or write.
    #[must_use]
    pub fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// [`CalibrationCache::settle`] on the blocking pool, so file I/O never runs on a runtime worker. A panic or failed offload keeps the blueprint as probed and logs one WARN.
    pub(crate) async fn settled(&self, bp: DeviceBlueprint) -> DeviceBlueprint {
        let cache = self.clone();
        let unsettled = bp.clone();
        let name = bp.name.clone();
        let mut bp = bp;
        match crate::blocking::run("settling a camera calibration", move || {
            cache.settle(&mut bp);
            bp
        })
        .await
        {
            Ok(settled) => settled,
            Err(e) => {
                log("WARN", format!("{name}: camera calibration not settled: {e}"));
                unsettled
            }
        }
    }

    /// Settles a probed blueprint's calibration under its camera unit: a read from the unit is stored; a datasheet fallback is replaced by the stored copy (`source` `cache`); a stored copy never replaces one read now. No camera unit, nothing happens. File I/O: call outside the orchestrator lock.
    pub fn settle(&self, bp: &mut DeviceBlueprint) {
        let Some(camera) = bp.camera_unit_id.clone() else {
            self.prefer_attached_copy(bp);
            return;
        };
        match bp.calibration.source {
            CalibrationSource::Device => {
                if let Err(e) = self.store(bp.device_type, &camera, &bp.calibration) {
                    log("WARN", format!("{}: camera calibration not kept for later: {e}", bp.name));
                }
            }
            CalibrationSource::SpecDefault => {
                if let Some(cached) = self.load(bp.device_type, &camera) {
                    log(
                        "INFO",
                        format!("{}: using the camera calibration head unit {camera} gave on an earlier connection", bp.name),
                    );
                    bp.calibration = cached;
                    bp.calibration_miss = None;
                }
            }
            CalibrationSource::Cache => {}
        }
    }

    /// A read not tied to a camera unit gives way to the attached unit's kept copy (verified against this head unit; the read may be another camera's). Nothing stored. Keyed by the attached unit, `source` `cache`, so the Start re-read checks it again.
    fn prefer_attached_copy(&self, bp: &mut DeviceBlueprint) {
        if bp.calibration.source != CalibrationSource::Device {
            return;
        }
        let Some(attached) = bp.attached_unit_id.clone() else { return };
        let Some(cached) = self.load(bp.device_type, &attached) else { return };
        log(
            "INFO",
            format!(
                "{}: the card's calibration is not tied to a head unit; using the copy head unit {attached} gave on an earlier connection",
                bp.name
            ),
        );
        bp.calibration = cached;
        bp.calibration_miss = None;
        bp.camera_unit_id = Some(attached);
    }

    /// The stored calibration of this camera unit, `source` `cache`; `None` when none, unreadable, pre-head-unit, another unit's, or the id is an address.
    #[must_use]
    pub fn load(&self, device_type: DeviceType, camera_unit_id: &str) -> Option<CalibrationData> {
        if !is_unit_id(camera_unit_id) {
            return None;
        }
        let text = std::fs::read_to_string(self.path_for(device_type, camera_unit_id)).ok()?;
        let entry: CachedCalibration = serde_json::from_str(&text).ok()?;
        if entry.device_type != device_type || !entry.camera_unit_id.trim().eq_ignore_ascii_case(camera_unit_id.trim()) {
            return None;
        }
        let mut calibration = entry.calibration;
        calibration.source = CalibrationSource::Cache;
        Some(calibration)
    }

    /// Keeps `calibration` as this camera unit's, overwriting the previous copy. An address id is not stored.
    ///
    /// # Errors
    ///
    /// When the directory or the file cannot be written.
    pub fn store(
        &self,
        device_type: DeviceType,
        camera_unit_id: &str,
        calibration: &CalibrationData,
    ) -> Result<(), String> {
        if !is_unit_id(camera_unit_id) {
            return Ok(());
        }
        let entry = CachedCalibration {
            device_type,
            camera_unit_id: camera_unit_id.trim().to_string(),
            calibration: calibration.clone(),
        };
        let json = serde_json::to_string_pretty(&entry).map_err(|e| e.to_string())?;
        let path = self.path_for(device_type, camera_unit_id);
        gazedeck_core::recording_format::write_atomically(&path, json.as_bytes()).map_err(|e| e.to_string())
    }

    /// `<model>_head_<camera unit id>.json`: id trimmed, lower-cased, reduced to ASCII letters, digits and `-` (else `_`), so one unit is one file on a case-sensitive file system too and no id leaves the directory.
    fn path_for(&self, device_type: DeviceType, camera_unit_id: &str) -> PathBuf {
        let model = device_type.wire_name();
        let id: String = camera_unit_id
            .trim()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c.to_ascii_lowercase() } else { '_' })
            .collect();
        self.dir.join(format!("{model}_head_{id}.json"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::reread_tests::{Card, MockG3, H1, H2};
    use gazedeck_core::camera::CalibrationMiss;

    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("gazedeck-calcache-{tag}-{}", uuid::Uuid::new_v4()))
    }

    fn g3(serial: &str, head: Option<&str>, calibration: CalibrationData) -> DeviceBlueprint {
        DeviceBlueprint {
            device_type: DeviceType::TobiiG3,
            device_id_numeric: 3,
            device_id_hardware: serial.into(),
            name: format!("Tobii G3 {serial}"),
            label: String::new(),
            address: "192.0.2.3".into(),
            port: 80,
            calibration,
            configured_gaze_hz: None,
            calibration_miss: None,
            camera_unit_id: head.map(str::to_string),
            attached_unit_id: head.map(str::to_string),
        }
    }

    fn fallback() -> CalibrationData {
        let mut c = CalibrationData::identity();
        c.camera_matrix[(0, 0)] = 880.0;
        c.camera_matrix[(1, 1)] = 880.0;
        c
    }

    fn read_from_unit(focal: f64) -> CalibrationData {
        let mut c = CalibrationData::identity();
        c.camera_matrix[(0, 0)] = focal;
        c.camera_matrix[(1, 1)] = 916.74;
        c.distortion_coefficients = vec![-0.0511, 0.0758, -0.000331, 0.0000081, -0.0480];
        c.source = CalibrationSource::Device;
        c
    }

    fn settled_fallback(cache: &CalibrationCache, serial: &str, head: Option<&str>) -> DeviceBlueprint {
        let mut bp = g3(serial, head, fallback());
        bp.calibration_miss = Some(CalibrationMiss::NothingToRead);
        cache.settle(&mut bp);
        bp
    }

    /// A camera read once and then met with an empty card gets its own numbers back,
    /// labelled `cache`; the numbers survive the file unchanged.
    #[test]
    fn a_calibration_read_once_comes_back_for_an_empty_card() {
        let cache = CalibrationCache::at(temp_dir("roundtrip"));
        let mut first = g3("TG03B-080200004381", Some(H1), read_from_unit(917.21));
        cache.settle(&mut first);
        assert_eq!(first.calibration.source, CalibrationSource::Device, "a fresh read stays a fresh read");

        let later = settled_fallback(&cache, "TG03B-080200004381", Some(H1));
        assert_eq!(later.calibration.source, CalibrationSource::Cache);
        assert_eq!(later.calibration_miss, None, "a unit on its own copy has nothing to be told");
        assert_eq!(later.calibration.camera_matrix, first.calibration.camera_matrix);
        assert_eq!(later.calibration.distortion_coefficients, first.calibration.distortion_coefficients);
        let _ = std::fs::remove_dir_all(&cache.dir);
    }

    /// A GazeDeck on a config dir keeps calibrations in
    /// `<config dir>/calibrations`, and a second launch there finds them.
    #[test]
    fn calibration_cache_is_under_the_config_dir() {
        let config_dir = temp_dir("config-dir");
        let first = crate::GazeDeck::for_tests_at(config_dir.clone());
        first.calibrations().settle(&mut g3("TG03B-1", Some(H1), read_from_unit(917.21)));
        let files: Vec<_> = std::fs::read_dir(config_dir.join("calibrations")).unwrap().flatten().collect();
        assert_eq!(files.len(), 1, "one cache file under the config dir");
        drop(first);
        let second = crate::GazeDeck::for_tests_at(config_dir.clone());
        let later = settled_fallback(second.calibrations(), "TG03B-1", Some(H1));
        assert_eq!(later.calibration.source, CalibrationSource::Cache);
        let _ = std::fs::remove_dir_all(&config_dir);
    }

    /// H1's copy is never given to the recording unit that carried H1 once it carries H2:
    /// it stays on datasheet values, with its miss.
    #[test]
    fn a_copy_is_never_given_to_another_head_unit() {
        let cache = CalibrationCache::at(temp_dir("other-head"));
        cache.settle(&mut g3("TG03B-1", Some(H1), read_from_unit(917.21)));
        let swapped = settled_fallback(&cache, "TG03B-1", Some(H2));
        assert_eq!(swapped.calibration.source, CalibrationSource::SpecDefault);
        assert_eq!(swapped.calibration.camera_matrix[(0, 0)], 880.0);
        assert_eq!(swapped.calibration_miss, Some(CalibrationMiss::NothingToRead));
        let _ = std::fs::remove_dir_all(&cache.dir);
    }

    /// H1 moved to another recording unit takes its copy along.
    #[test]
    fn a_head_unit_keeps_its_copy_on_another_recording_unit() {
        let cache = CalibrationCache::at(temp_dir("moved-head"));
        cache.settle(&mut g3("TG03B-1", Some(H1), read_from_unit(917.21)));
        let moved = settled_fallback(&cache, "TG03B-2", Some(H1));
        assert_eq!(moved.calibration.source, CalibrationSource::Cache);
        assert_eq!(moved.calibration.camera_matrix[(0, 0)], 917.21);
        let _ = std::fs::remove_dir_all(&cache.dir);
    }

    /// No camera unit (serial unread, read unverified, a Neon): nothing stored, nothing read,
    /// even with a copy under the recording unit's serial or another head unit's.
    #[test]
    fn a_blueprint_without_a_camera_unit_is_not_cached() {
        let cache = CalibrationCache::at(temp_dir("no-camera"));
        cache.settle(&mut g3("TG03B-1", None, read_from_unit(917.21)));
        assert!(!cache.dir.exists() || std::fs::read_dir(&cache.dir).unwrap().next().is_none(), "nothing stored");

        cache.store(DeviceType::TobiiG3, H1, &read_from_unit(917.21)).unwrap();
        cache.store(DeviceType::TobiiG3, "TG03B-1", &read_from_unit(917.21)).unwrap();
        let unknown = settled_fallback(&cache, "TG03B-1", None);
        assert_eq!(unknown.calibration.source, CalibrationSource::SpecDefault);

        let mut neon = g3("phone-1", None, read_from_unit(900.0));
        neon.device_type = DeviceType::Neon;
        cache.settle(&mut neon);
        assert!(!cache.path_for(DeviceType::Neon, "phone-1").exists());
        let _ = std::fs::remove_dir_all(&cache.dir);
    }

    /// A file from before the head-unit key (`tobii_g3_<recording unit>.json`, keyed by
    /// `hardware_id`) is never read, under its own name or copied to the new one.
    #[test]
    fn a_cache_file_from_before_head_unit_keys_is_not_read() {
        let cache = CalibrationCache::at(temp_dir("old-file"));
        std::fs::create_dir_all(&cache.dir).unwrap();
        let old = serde_json::json!({
            "device_type": "tobii_g3",
            "hardware_id": H1,
            "calibration": read_from_unit(917.21),
        })
        .to_string();
        std::fs::write(cache.dir.join(format!("tobii_g3_{}.json", H1.to_lowercase())), &old).unwrap();
        std::fs::write(cache.path_for(DeviceType::TobiiG3, H1), &old).unwrap();
        assert!(cache.load(DeviceType::TobiiG3, H1).is_none());
        let bp = settled_fallback(&cache, "TG03B-1", Some(H1));
        assert_eq!(bp.calibration.source, CalibrationSource::SpecDefault);
        let _ = std::fs::remove_dir_all(&cache.dir);
    }

    /// One unit's two spellings of its head unit read its own copy; an address is never a key.
    #[test]
    fn the_id_is_read_without_case_and_an_address_is_no_key() {
        let cache = CalibrationCache::at(temp_dir("case"));
        cache.store(DeviceType::TobiiG3, H1, &read_from_unit(917.21)).unwrap();
        let copy = cache.load(DeviceType::TobiiG3, &H1.to_lowercase()).expect("same head unit, other case");
        assert_eq!(copy.source, CalibrationSource::Cache);

        cache.store(DeviceType::TobiiG3, "192.0.2.3", &read_from_unit(917.21)).unwrap();
        assert!(!cache.path_for(DeviceType::TobiiG3, "192.0.2.3").exists(), "an address is not stored");
        let by_address = settled_fallback(&cache, "TG03B-1", Some("192.0.2.3"));
        assert_eq!(by_address.calibration.source, CalibrationSource::SpecDefault);
        let _ = std::fs::remove_dir_all(&cache.dir);
    }

    /// A second store of one unit replaces the file whole: it reads back, and no temp file stays.
    #[test]
    fn storing_a_calibration_twice_leaves_one_whole_file() {
        let cache = CalibrationCache::at(temp_dir("twice"));
        cache.store(DeviceType::TobiiG3, H1, &read_from_unit(900.0)).unwrap();
        // A second name for the first file: a replace leaves it reading the old bytes, an in-place write would show the new ones.
        let path = cache.path_for(DeviceType::TobiiG3, H1);
        let link = cache.dir.join("old.link");
        std::fs::hard_link(&path, &link).unwrap();
        let old = std::fs::read(&path).unwrap();
        cache.store(DeviceType::TobiiG3, H1, &read_from_unit(917.21)).unwrap();
        assert_eq!(std::fs::read(&link).unwrap(), old, "replaced, not rewritten in place");
        assert_ne!(std::fs::read(&path).unwrap(), old);
        std::fs::remove_file(&link).unwrap();
        let names: Vec<String> = std::fs::read_dir(&cache.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 1, "{names:?}");
        assert!(!names[0].ends_with(".tmp"), "{names:?}");
        let copy = cache.load(DeviceType::TobiiG3, H1).expect("reads back");
        assert!((copy.camera_matrix[(0, 0)] - 917.21).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(&cache.dir);
    }

    /// A store that cannot write names the target once and never the temp file.
    #[test]
    fn a_failed_calibration_store_names_the_path_once() {
        let cache = CalibrationCache::at(temp_dir("failed"));
        let path = cache.path_for(DeviceType::TobiiG3, H1);
        std::fs::create_dir_all(&path).unwrap();
        let e = cache.store(DeviceType::TobiiG3, H1, &read_from_unit(917.21)).unwrap_err();
        assert_eq!(e.matches(&path.display().to_string()).count(), 1, "{e}");
        assert!(!e.contains(".tmp"), "{e}");
        let _ = std::fs::remove_dir_all(&cache.dir);
    }

    /// Calibration file I/O is offloaded: one blocking-pool run per settle, same result as `settle`.
    #[tokio::test]
    async fn settling_a_blueprint_runs_on_the_blocking_pool() {
        let cache = CalibrationCache::at(temp_dir("pool"));
        cache.store(DeviceType::TobiiG3, H1, &read_from_unit(917.21)).unwrap();
        let mut bp = g3("TG03B-1", Some(H1), fallback());
        bp.calibration_miss = Some(CalibrationMiss::NothingToRead);
        let before = crate::blocking::test_hooks::offloads();
        let settled = cache.settled(bp).await;
        assert_eq!(crate::blocking::test_hooks::offloads(), before + 1);
        assert_eq!(settled.calibration.source, CalibrationSource::Cache);
        let _ = std::fs::remove_dir_all(&cache.dir);
    }

    /// A panic in the offloaded settle keeps the blueprint as probed and logs one WARN naming the device.
    #[tokio::test]
    async fn a_panicking_settle_keeps_the_unsettled_blueprint() {
        let cache = CalibrationCache::at(temp_dir("panic"));
        cache.store(DeviceType::TobiiG3, H1, &read_from_unit(917.21)).unwrap();
        let mut bp = g3("TG03B-1", Some(H1), fallback());
        bp.calibration_miss = Some(CalibrationMiss::NothingToRead);
        let source = bp.calibration.source;
        crate::orchestrator::log_tap::start();
        crate::blocking::test_hooks::panic_next();
        let kept = cache.settled(bp).await;
        let lines = crate::orchestrator::log_tap::take();
        assert_eq!(kept.calibration.source, source, "source unchanged");
        assert_eq!(kept.device_id_hardware, "TG03B-1", "device still listed");
        let warns: Vec<&String> = lines.iter().map(|(l, _)| l).filter(|l| l.starts_with("[WARN]")).collect();
        assert_eq!(warns.len(), 1, "one WARN: {lines:?}");
        assert!(warns[0].contains("Tobii G3 TG03B-1"), "WARN names the device: {warns:?}");
        let _ = std::fs::remove_dir_all(&cache.dir);
    }

    /// A garbled file reads as no copy, never as a half-read calibration.
    #[test]
    fn a_garbled_file_reads_as_no_copy() {
        let cache = CalibrationCache::at(temp_dir("garbled"));
        std::fs::create_dir_all(&cache.dir).unwrap();
        std::fs::write(cache.path_for(DeviceType::TobiiG3, H1), "{not json").unwrap();
        assert!(cache.load(DeviceType::TobiiG3, H1).is_none());
        let _ = std::fs::remove_dir_all(&cache.dir);
    }

    /// The file prefix is the tracker's wire name, so a unit's stored calibration stays found.
    #[test]
    fn cache_file_name_starts_with_the_tracker_wire_name() {
        let cache = CalibrationCache::at(temp_dir("prefix"));
        let name = |t: DeviceType, id: &str| cache.path_for(t, id).file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name(DeviceType::TobiiG3, "AB/1"), "tobii_g3_head_ab_1.json");
        assert!(name(DeviceType::Neon, "x").starts_with("neon_head_"), "{}", name(DeviceType::Neon, "x"));
    }

    /// Any head-unit serial stays inside the cache directory and reads its own copy back; a
    /// different serial sanitising to the same file name is refused by the stored id.
    #[test]
    fn a_head_unit_serial_with_path_characters_stays_in_the_cache_dir_and_round_trips() {
        let cache = CalibrationCache::at(temp_dir("path-chars"));
        for (i, serial) in ["../../evil", "a/b\\c", "TG03H 0001", "kopf-ünit", "..", "C:\\x", " TG03H-9 "].iter().enumerate() {
            let path = cache.path_for(DeviceType::TobiiG3, serial);
            assert_eq!(path.parent(), Some(cache.dir.as_path()), "{serial:?}: {}", path.display());
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            assert!(name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)), "{name}");
            assert_eq!(name.matches('.').count(), 1, "only the suffix: {name}");
            cache.store(DeviceType::TobiiG3, serial, &read_from_unit(900.0 + i as f64)).unwrap();
            let back = cache.load(DeviceType::TobiiG3, serial).expect("its own copy");
            assert_eq!(back.camera_matrix[(0, 0)], 900.0 + i as f64, "{serial:?}");
        }
        // `AB/1`, `AB_1` and `ab:1` share `tobii_g3_head_ab_1.json`.
        cache.store(DeviceType::TobiiG3, "AB/1", &read_from_unit(917.21)).unwrap();
        assert!(cache.load(DeviceType::TobiiG3, "ab_1").is_none(), "same file, other head unit");
        assert!(cache.load(DeviceType::TobiiG3, "AB:1").is_none());
        assert!(cache.load(DeviceType::TobiiG3, "ab/1").is_some(), "the same head unit without case");
        assert!(cache.load(DeviceType::Neon, "AB/1").is_none(), "other model");
        let _ = std::fs::remove_dir_all(&cache.dir);
    }

    async fn discover(cache: &CalibrationCache, unit: MockG3) -> DeviceBlueprint {
        let port = unit.serve().await;
        let dev = gazedeck_core::device::discovery::DiscoveredDevice {
            vendor: DeviceType::TobiiG3,
            name: "tg03b".into(),
            ip_address: "127.0.0.1".into(),
            port,
            phone_name: None,
            phone_id: None,
        };
        let mut bp = gazedeck_core::trackers::probe_device(&dev, 1, std::sync::Arc::new(|_: u32, _: &str, _: &str, _| {}))
            .await
            .unwrap();
        cache.settle(&mut bp);
        bp
    }

    /// Through the probe: day 1 R1+H1 and R2+H2 each read their card; day 2
    /// heads swapped with day-1 recordings still on the cards; day 3 cards wiped, R1+H1. Every
    /// day each unit runs on its own head unit's numbers, never the other's.
    #[tokio::test]
    async fn a_head_swap_and_back_never_gives_another_heads_copy() {
        let cache = CalibrationCache::at(temp_dir("swap-trace"));
        let (k1, k2) = (917.21, 905.5);
        let focal = |bp: &DeviceBlueprint| bp.calibration.camera_matrix[(0, 0)];

        let r1 = discover(&cache, MockG3::new(Some(H1), Card::Recorded { focal: k1, head: Some(H1) })).await;
        let r2 = discover(&cache, MockG3::new(Some(H2), Card::Recorded { focal: k2, head: Some(H2) })).await;
        assert_eq!((r1.calibration.source, focal(&r1)), (CalibrationSource::Device, k1), "day 1 R1");
        assert_eq!((r2.calibration.source, focal(&r2)), (CalibrationSource::Device, k2), "day 1 R2");

        // Day 2: R1 carries H2 over a card whose newest recording is H1's, R2 the reverse.
        let r1 = discover(&cache, MockG3::new(Some(H2), Card::Recorded { focal: k1, head: Some(H1) })).await;
        let r2 = discover(&cache, MockG3::new(Some(H1), Card::Recorded { focal: k2, head: Some(H2) })).await;
        assert_eq!((r1.calibration.source, focal(&r1)), (CalibrationSource::Cache, k2), "day 2 R1+H2: H2's copy");
        assert_eq!((r2.calibration.source, focal(&r2)), (CalibrationSource::Cache, k1), "day 2 R2+H1: H1's copy");
        assert_eq!(r1.camera_unit_id.as_deref(), Some(H2));

        // Day 3: wiped cards, R1 with H1 again.
        let r1 = discover(&cache, MockG3::new(Some(H1), Card::Empty)).await;
        assert_eq!((r1.calibration.source, focal(&r1)), (CalibrationSource::Cache, k1), "day 3 R1+H1: H1's copy");
        assert_eq!(cache.load(DeviceType::TobiiG3, H2).map(|c| c.camera_matrix[(0, 0)]), Some(k2), "H2's copy is H2's");
        let _ = std::fs::remove_dir_all(&cache.dir);
    }

    /// R1 carries H2, H2 has a verified copy, the
    /// card's newest recording is H1's and its head unit cannot be read. The unverified
    /// read gives way to H2's copy (`cache`, keyed by H2, so Start re-reads it); nothing
    /// is stored. Without a copy of H2 the read stays `device`, unkeyed.
    #[tokio::test]
    async fn an_unverified_read_does_not_beat_the_attached_heads_copy() {
        let cache = CalibrationCache::at(temp_dir("unverified"));
        let (k1, k2) = (917.21, 905.5);
        let focal = |bp: &DeviceBlueprint| bp.calibration.camera_matrix[(0, 0)];

        let alone = discover(&cache, MockG3::new(Some(H2), Card::Recorded { focal: k1, head: None })).await;
        assert_eq!((alone.calibration.source, focal(&alone)), (CalibrationSource::Device, k1), "no copy of H2 yet");
        assert_eq!(alone.camera_unit_id, None);
        assert!(cache.load(DeviceType::TobiiG3, H2).is_none() && cache.load(DeviceType::TobiiG3, H1).is_none(), "an unverified read is never kept");

        let verified = discover(&cache, MockG3::new(Some(H2), Card::Recorded { focal: k2, head: Some(H2) })).await;
        assert_eq!(verified.calibration.source, CalibrationSource::Device);

        let r1 = discover(&cache, MockG3::new(Some(H2), Card::Recorded { focal: k1, head: None })).await;
        assert_eq!((r1.calibration.source, focal(&r1)), (CalibrationSource::Cache, k2), "H2's verified copy, not the card's");
        assert_eq!(r1.camera_unit_id.as_deref(), Some(H2));
        assert_eq!(r1.calibration_miss, None);
        assert_eq!(cache.load(DeviceType::TobiiG3, H2).map(|c| c.camera_matrix[(0, 0)]), Some(k2), "H2's copy unchanged");
        assert!(cache.load(DeviceType::TobiiG3, H1).is_none(), "nothing stored under H1");
        let _ = std::fs::remove_dir_all(&cache.dir);
    }
}
