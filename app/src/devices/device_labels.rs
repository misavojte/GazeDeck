//! `DeviceLabels`: the label each unit was given, in `<config dir>/device-labels.json`, so a unit keeps its label across processes whatever order discovery finds it in.
//! Keyed by tracker model and hardware id, compared without case (a G3 answers its serial in capitals over REST, lower case over mDNS). Only a unit identity is kept ([`is_identity`]). A file that does not parse or has an unknown version is never written; labels are then minted for this process only.
//! Every write re-reads the file under one per-process lock and merges into it, so a GUI and a CLI on one config dir do not drop each other's entries.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use gazedeck_core::device::{DeviceBlueprint, DeviceType};
use gazedeck_core::recording::device_label_slug;
use serde::{Deserialize, Serialize};

pub const FILE_NAME: &str = "device-labels.json";
const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelEntry {
    pub device_type: DeviceType,
    pub hardware_id: String,
    pub label: String,
}

impl LabelEntry {
    #[must_use]
    pub fn is_unit(&self, device_type: DeviceType, hardware_id: &str) -> bool {
        self.device_type == device_type && self.hardware_id.eq_ignore_ascii_case(hardware_id)
    }
}

#[derive(Serialize, Deserialize)]
struct LabelFile {
    version: u32,
    labels: Vec<LabelEntry>,
}

/// The file as read: its entries, or why it cannot be used. A missing file is an empty store.
pub type Snapshot = Result<Vec<LabelEntry>, String>;

/// Why a write did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// The file does not parse or has an unknown version: left untouched.
    Unusable(String),
    /// The write itself failed (read-only dir, full disk).
    Write(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unusable(m) | Self::Write(m) => f.write_str(m),
        }
    }
}

/// What a first write found in the file as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Remembered {
    Written,
    /// Another process wrote this unit's entry since the snapshot: its label is the unit's, nothing written.
    Adopted(String),
    /// Another unit's entry holds the label's slug: nothing written; mint again against `entries`.
    Taken { by: String, entries: Vec<LabelEntry> },
}

#[derive(Debug, Clone)]
pub struct Renamed {
    /// Other units' entries that held the new label's slug, now dropped.
    pub dropped: Vec<LabelEntry>,
    pub entries: Vec<LabelEntry>,
    /// What [`DeviceLabels::restore`] needs to take the rename back.
    pub undo: Undo,
}

/// One rename as written, kept so a rename refused after its write can be taken back ([`DeviceLabels::restore`]).
#[derive(Debug, Clone)]
pub struct Undo {
    /// The file's bytes the rename read (`None`: no file).
    read: Option<Vec<u8>>,
    before: Vec<LabelEntry>,
    written: Vec<u8>,
    device_type: DeviceType,
    hardware_id: String,
    label: String,
}

impl Undo {
    /// `current` with this rename taken back where no other writer has spoken since.
    fn merge(&self, current: &[LabelEntry]) -> Vec<LabelEntry> {
        let slug = |e: &LabelEntry| device_label_slug(&e.label);
        let (t, hw) = (self.device_type, self.hardware_id.as_str());
        let new_slug = device_label_slug(&self.label);
        let mut entries = current.to_vec();
        // Exact text, not slug: a case-only rename by another writer is its word.
        let ours = entries.iter().position(|e| e.is_unit(t, hw) && e.label == self.label);
        if let Some(i) = ours {
            entries.remove(i);
        }
        for (at, e) in self.before.iter().enumerate() {
            let give_back = if e.is_unit(t, hw) {
                // Ours still stands, or another writer's rename of a different unit to our label dropped it (caused by our refused write): the old label comes back.
                ours.is_some() || !entries.iter().any(|x| x.is_unit(t, hw))
            } else {
                slug(e) == new_slug && !entries.iter().any(|x| x.is_unit(e.device_type, &e.hardware_id))
            };
            // Never a slug twice: an old label another writer took stays theirs.
            if give_back && !entries.iter().any(|x| slug(x) == slug(e)) {
                entries.insert(at.min(entries.len()), e.clone());
            }
        }
        entries
    }
}

/// The label store of one config dir. Cheap to clone; clones share the write lock and the once-per-process warning latches.
#[derive(Clone)]
pub struct DeviceLabels {
    path: PathBuf,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    /// Held across every read-merge-write of this process.
    write: parking_lot::Mutex<()>,
    said_unusable: AtomicBool,
    said_write_failed: AtomicBool,
    /// Last seed scan, so a unit seen again (read-only config dir: never stored) does not re-read every manifest.
    last_scan: parking_lot::Mutex<Option<SeedScan>>,
    /// Runs between a scan and its store: a recording landing mid-scan.
    #[cfg(test)]
    after_scan: parking_lot::Mutex<Option<Box<dyn FnMut() + Send>>>,
}

/// One [`seeds_from_recordings`] result and the key it holds for: sessions folder, its recording folder names.
struct SeedScan {
    dir: PathBuf,
    names: Vec<std::ffi::OsString>,
    seeds: Seeds,
}

/// Sorted names of `sessions_dir`'s entries holding a manifest: a stat each, no content read (an online-only file is not downloaded). The manifest is renamed into place whole, so present = complete; a folder still opening joins the key once its manifest lands.
fn recording_names(sessions_dir: &Path) -> Vec<std::ffi::OsString> {
    let Ok(dirs) = std::fs::read_dir(sessions_dir) else { return Vec::new() };
    let mut names: Vec<_> = dirs
        .flatten()
        .filter(|d| d.path().join(gazedeck_core::recording_format::MANIFEST_FILE).exists())
        .map(|d| d.file_name())
        .collect();
    names.sort_unstable();
    names
}

impl DeviceLabels {
    #[must_use]
    pub fn at(config_dir: &Path) -> Self {
        Self { path: config_dir.join(FILE_NAME), shared: Arc::default() }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads the file. Blocking I/O: call outside the orchestrator lock.
    pub fn load(&self) -> Snapshot {
        self.parse(self.read_raw()?.as_deref())
    }

    fn read_raw(&self) -> Result<Option<Vec<u8>>, String> {
        match std::fs::read(&self.path) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(self.unusable(&e.to_string())),
        }
    }

    fn parse(&self, bytes: Option<&[u8]>) -> Snapshot {
        let Some(bytes) = bytes else { return Ok(Vec::new()) };
        match serde_json::from_slice::<LabelFile>(bytes) {
            // A hand-edited blank label would become the device label and an empty evidence folder slug.
            Ok(f) if f.version == VERSION => Ok(f.labels.into_iter().filter(|e| !e.label.trim().is_empty()).collect()),
            Ok(f) => Err(self.unusable(&format!("version {} is not {VERSION}", f.version))),
            Err(e) => Err(self.unusable(&e.to_string())),
        }
    }

    fn unusable(&self, why: &str) -> String {
        format!("{} cannot be used ({why}); device labels are kept for this run only", self.path.display())
    }

    /// What the decision for one unit needs: the file and, when it has no entry for a unit identity, the newest label each unit carried in the recordings under `sessions_dir` (read only).
    #[must_use]
    pub fn recall(&self, device_type: DeviceType, hardware_id: &str, unit: bool, sessions_dir: &Path) -> Recalled {
        let store = self.load();
        let needs_seed = unit
            && store.as_ref().is_ok_and(|e| !e.iter().any(|x| x.is_unit(device_type, hardware_id)));
        let seeds = if needs_seed { self.seeds_of(sessions_dir) } else { Seeds::new() };
        Recalled { store, seeds }
    }

    /// [`seeds_from_recordings`], scanned again only when the sessions folder or its recording names changed. A label edited inside an existing manifest is seen next process.
    fn seeds_of(&self, sessions_dir: &Path) -> Seeds {
        // Before the scan, stored with it: a recording landing mid-scan changes the next key instead of hiding behind it.
        let names = recording_names(sessions_dir);
        if let Some(last) = &*self.shared.last_scan.lock() {
            if last.dir == sessions_dir && last.names == names {
                return last.seeds.clone();
            }
        }
        // Outside the lock: two concurrent misses both scan, either store is right for its names.
        let seeds = seeds_from_recordings(sessions_dir);
        self.after_scan_hook();
        *self.shared.last_scan.lock() = Some(SeedScan { dir: sessions_dir.to_path_buf(), names, seeds: seeds.clone() });
        seeds
    }

    #[cfg(test)]
    pub(crate) fn after_scan(&self, f: impl FnMut() + Send + 'static) {
        *self.shared.after_scan.lock() = Some(Box::new(f));
    }

    #[cfg(test)]
    fn after_scan_hook(&self) {
        if let Some(f) = self.shared.after_scan.lock().as_mut() {
            f();
        }
    }

    #[cfg(not(test))]
    #[allow(clippy::unused_self)]
    fn after_scan_hook(&self) {}

    /// Keeps a unit's first label. Re-reads under the write lock: another process's entry for this unit is adopted, a label another unit's entry holds is not written twice.
    ///
    /// # Errors
    ///
    /// When the file is unusable (left untouched) or the write fails.
    pub fn remember_first(&self, device_type: DeviceType, hardware_id: &str, label: &str) -> Result<Remembered, StoreError> {
        let _held = self.shared.write.lock();
        let mut entries = self.load().map_err(StoreError::Unusable)?;
        if let Some(e) = entries.iter().find(|e| e.is_unit(device_type, hardware_id)) {
            return Ok(if e.label == label { Remembered::Written } else { Remembered::Adopted(e.label.clone()) });
        }
        let slug = device_label_slug(label);
        if let Some(other) = entries.iter().find(|e| device_label_slug(&e.label) == slug) {
            return Ok(Remembered::Taken { by: other.hardware_id.clone(), entries });
        }
        entries.push(LabelEntry { device_type, hardware_id: hardware_id.to_string(), label: label.to_string() });
        self.write(&entries)?;
        Ok(Remembered::Written)
    }

    /// Gives a unit the operator's label. Other units' entries holding its slug are dropped (a label is the operator's word, reused across days).
    ///
    /// # Errors
    ///
    /// When the file is unusable (left untouched) or the write fails.
    pub fn rename(&self, device_type: DeviceType, hardware_id: &str, label: &str) -> Result<Renamed, StoreError> {
        let _held = self.shared.write.lock();
        // One read, parsed: the undo's bytes are the state `before` is.
        let read = self.read_raw().map_err(StoreError::Unusable)?;
        let before = self.parse(read.as_deref()).map_err(StoreError::Unusable)?;
        let slug = device_label_slug(label);
        let (dropped, mut kept): (Vec<_>, Vec<_>) = before
            .iter()
            .filter(|e| !e.is_unit(device_type, hardware_id))
            .cloned()
            .partition(|e| device_label_slug(&e.label) == slug);
        kept.push(LabelEntry { device_type, hardware_id: hardware_id.to_string(), label: label.to_string() });
        let written = self.write(&kept)?;
        let undo = Undo {
            read,
            before,
            written,
            device_type,
            hardware_id: hardware_id.to_string(),
            label: label.to_string(),
        };
        Ok(Renamed { dropped, entries: kept, undo })
    }

    /// Takes back a rename refused after its write. When no write came in since, the bytes it read go back (no file then: removed). Otherwise it merges into the file as it is now: this unit's entry returns only while it still holds the rename's label exactly (another writer's word wins), and only when no other entry holds the old label's slug now; each dropped entry comes back at its old place when no entry has its unit or slug. A file removed since stays removed.
    ///
    /// Known residual: an absent unit whose entry the rename dropped, found again inside the write window (under 1 ms), gets a fresh label and an entry, so the dropped one is not given back. Another process writing exactly this rename's bytes inside the window reads as no write since, so the byte path takes that write back too.
    ///
    /// # Errors
    ///
    /// When the file is unusable now (left untouched) or the write fails.
    pub fn restore(&self, undo: &Undo) -> Result<(), StoreError> {
        let _held = self.shared.write.lock();
        let Some(now) = self.read_raw().map_err(StoreError::Unusable)? else {
            return Ok(());
        };
        let current = self.parse(Some(&now)).map_err(StoreError::Unusable)?;
        if now == undo.written {
            return match &undo.read {
                Some(bytes) => self.write_bytes(bytes),
                None => match std::fs::remove_file(&self.path) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        Err(StoreError::Write(format!("{} not removed: {e}", self.path.display())))
                    }
                    _ => Ok(()),
                },
            };
        }
        let merged = undo.merge(&current);
        if merged != current {
            self.write(&merged)?;
        }
        Ok(())
    }

    fn write(&self, entries: &[LabelEntry]) -> Result<Vec<u8>, StoreError> {
        let file = LabelFile { version: VERSION, labels: entries.to_vec() };
        let json = serde_json::to_string_pretty(&file).map_err(|e| StoreError::Write(e.to_string()))?;
        self.write_bytes(json.as_bytes())?;
        Ok(json.into_bytes())
    }

    fn write_bytes(&self, bytes: &[u8]) -> Result<(), StoreError> {
        crate::config::settings::write_atomically(&self.path, bytes)
            .map_err(|e| StoreError::Write(format!("{} not written: {e}", self.path.display())))
    }

    pub fn first_unusable(&self) -> bool {
        !self.shared.said_unusable.swap(true, Ordering::Relaxed)
    }

    pub fn first_write_failure(&self) -> bool {
        !self.shared.said_write_failed.swap(true, Ordering::Relaxed)
    }
}

/// The newest label a unit carried in a recording.
#[derive(Debug, Clone)]
pub struct Seed {
    pub label: String,
    pub hardware_id: String,
    /// The manifest's `started_at`, parsed; recordings without one lose.
    pub started: Option<chrono::DateTime<chrono::FixedOffset>>,
}

/// Seeds by `(model, lower-case hardware id)`.
pub type Seeds = HashMap<(DeviceType, String), Seed>;

/// What a label decision reads from disk, outside the lock.
#[derive(Debug, Clone)]
pub struct Recalled {
    pub store: Snapshot,
    pub seeds: Seeds,
}

impl Recalled {
    #[must_use]
    pub fn nothing() -> Self {
        Self { store: Ok(Vec::new()), seeds: Seeds::new() }
    }
}

/// The newest manifest label of every unit identity in the recordings under `sessions_dir`. A missing root, unparsable manifest or unreadable format contributes nothing. Reads only.
#[must_use]
pub fn seeds_from_recordings(sessions_dir: &Path) -> Seeds {
    let mut seeds = Seeds::new();
    let Ok(dirs) = std::fs::read_dir(sessions_dir) else { return seeds };
    for dir in dirs.flatten() {
        let Ok(file) = gazedeck_core::recording_format::ManifestFile::read(&dir.path()) else { continue };
        let manifest = file.value;
        let started = manifest
            .get("started_at")
            .and_then(|v| v.as_str())
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok());
        let Some(devices) = manifest.get("devices").and_then(|v| v.as_array()) else { continue };
        for d in devices {
            let field = |k: &str| d.get(k).and_then(|v| v.as_str()).map(str::to_string);
            let (Some(label), Some(hardware_id)) = (field("label"), field("hardware_id")) else { continue };
            let Some(device_type) = gazedeck_core::recording_format::manifest_device_type(d) else {
                continue;
            };
            if label.trim().is_empty() || !is_unit_id(&hardware_id) {
                continue;
            }
            let key = (device_type, hardware_id.to_ascii_lowercase());
            let newer = seeds.get(&key).is_none_or(|s| started > s.started);
            if newer {
                seeds.insert(key, Seed { label, hardware_id, started });
            }
        }
    }
    seeds
}

/// Whether `hardware_id` names a unit: a probe falls back to the address when the unit gave no serial and discovery no mDNS name, and an address is not a unit. Shared with `CalibrationCache`.
#[must_use]
pub fn is_unit_id(hardware_id: &str) -> bool {
    !hardware_id.is_empty() && hardware_id.parse::<std::net::IpAddr>().is_err()
}

/// Whether a probed device carries a unit identity: [`is_unit_id`], and not its own address.
#[must_use]
pub fn is_identity(bp: &DeviceBlueprint) -> bool {
    is_unit_id(&bp.device_id_hardware) && !bp.device_id_hardware.eq_ignore_ascii_case(&bp.address)
}

#[must_use]
pub fn mint(device_type: DeviceType, taken: &HashSet<String>) -> String {
    let prefix = gazedeck_core::trackers::spec_for(device_type).label_prefix;
    (1u32..)
        .map(|n| format!("{prefix} {n}"))
        .find(|l| !taken.contains(&device_label_slug(l)))
        .expect("finitely many labels are taken")
}
