//! `DeviceRegistry`: every device discovered this process, with `DeviceIdentity` and `Reachability`.

use std::collections::{HashMap, HashSet};
use gazedeck_core::device::{Battery, BatteryBand, DeviceBlueprint, DeviceType};
use gazedeck_core::recording::device_label_slug;
use super::activation::ActivationOutcome;
use super::device_labels::{self, LabelEntry, Recalled};
use super::{Device, DeviceDone};
use super::power_entry::PowerEntry;
use crate::status::BatteryStatus;

/// Discovered and active devices, plus the identities they keep in this process.
///
/// # The invariant
///
/// A device id is in `active` or it is not: no third "activating" state. A state whose only purpose is to be raced (a `deactivate_device` arriving between claim and insert would find nothing, say it succeeded, then be overwritten) is left out, not guarded.
/// `stopping` is not a device state: it holds no cluster, gates no command, appears in no status; a graveyard of completion handles read once by the next activation of the same id.
pub struct DeviceRegistry {
    pub discovered: HashMap<u32, DeviceBlueprint>,
    pub active: HashMap<u32, Device>,
    /// Devices told to stop whose task may not have finished. Deactivation is not synchronous (the button must return at once), so re-activating that id at once would run two pipelines writing rows under one `device_id` through the shared `EvidenceSlot`; the next activation waits on the predecessor's handle.
    pub(crate) stopping: HashMap<u32, DeviceDone>,
    /// Last reachability verdict per discovered device (discovery ping for inactive devices, successful probe); read into `DeviceStatus`. A presence list: an mDNS device failing [`EXPIRE_AFTER_FAILED_SCANS`] pings leaves `discovered` ([`Self::expire_unreachable`]).
    pub(crate) reachability: HashMap<u32, Reachability>,
    /// Devices entered by address: never expire (mDNS could not find them), removed only by [`Self::forget`]. Whoever asserted the entry retracts it.
    pub(crate) manual: std::collections::HashSet<u32>,
    /// Lower-case hardware id to the numeric id and label first given this process, kept after leaving `discovered`. Labels are the evidence manifest's per-device subdirectory names: a tracker that drops and returns must not split one study across two folders. Across processes `DeviceLabels` keeps them.
    pub(crate) identities: HashMap<String, DeviceIdentity>,
    pub(crate) id_counter: u32,
    /// Devices whose rename is being written (`rename_device_label`): one at a time per device.
    pub(crate) renaming: std::collections::HashSet<u32>,
    /// Last battery reading and warning latch per device id ([`PowerEntry`]), kept across activation and expiry; a failed read keeps the last reading (its age grows).
    pub(crate) power: HashMap<u32, PowerEntry>,
    /// Last failed probe of each remembered `address:port` no listed device holds (cleared when one answers or is forgotten). No entry = not probed yet or answered: no row in status.
    pub(crate) remembered_outcomes: HashMap<String, RememberedOutcome>,
}

/// How the last probe of a remembered address failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RememberedOutcome {
    Unanswered,
    /// Answered, and refused: the sentence a client shows.
    Refused(String),
}

/// What [`DeviceRegistry::admit_labelled`] decided.
#[derive(Debug, Clone)]
pub struct Admission {
    pub device_id: u32,
    pub label: String,
    /// Write the label to the store: the store has no entry for this unit (first sight, or its entry was taken by a rename).
    pub persist: bool,
    /// Operator warnings raised (a remembered or recorded label another unit holds).
    pub warnings: Vec<String>,
}

/// The identity a device keeps across leaving and re-entering the list.
#[derive(Debug, Clone)]
pub struct DeviceIdentity {
    pub device_id: u32,
    pub label: String,
    pub device_type: DeviceType,
    /// As the device spells it when last admitted (the map key is lower-cased): what messages name.
    pub hardware_id: String,
}

/// Consecutive failed discovery pings before an mDNS device is dropped (about half a minute at one scan per 10 s): one Wi-Fi blip does not remove a tracker, a switched-off one does not linger.
pub const EXPIRE_AFTER_FAILED_SCANS: u32 = 3;

#[derive(Debug, Clone, Copy)]
pub struct Reachability {
    pub reachable: bool,
    /// When the device last answered; `None` if no verdict has been positive.
    pub last_seen: Option<std::time::Instant>,
    pub consecutive_failures: u32,
}

impl DeviceRegistry {
    pub(crate) fn new() -> Self {
        Self {
            discovered: HashMap::new(),
            active: HashMap::new(),
            stopping: HashMap::new(),
            reachability: HashMap::new(),
            manual: std::collections::HashSet::new(),
            identities: HashMap::new(),
            id_counter: 0,
            renaming: std::collections::HashSet::new(),
            power: HashMap::new(),
            remembered_outcomes: HashMap::new(),
        }
    }

    /// Takes a battery reading; returns the band the operator is to be warned about, if any ([`PowerEntry::note`]).
    pub fn note_battery(&mut self, device_id: u32, reading: Battery) -> Option<BatteryBand> {
        self.power.entry(device_id).or_insert_with(|| PowerEntry::new(reading)).note(reading)
    }

    /// `DeviceStatus.battery`: the last reading, `None` when never read.
    #[must_use]
    pub(crate) fn battery_view(&self, device_id: u32) -> Option<BatteryStatus> {
        self.power.get(&device_id).map(PowerEntry::view)
    }

    pub fn note_reachability(&mut self, device_id: u32, reachable: bool) {
        let now = std::time::Instant::now();
        let entry = self.reachability.entry(device_id).or_insert(Reachability {
            reachable,
            last_seen: None,
            consecutive_failures: 0,
        });
        entry.reachable = reachable;
        if reachable {
            entry.last_seen = Some(now);
            entry.consecutive_failures = 0;
        } else {
            entry.consecutive_failures += 1;
        }
    }

    /// [`Self::admit_labelled`] with nothing remembered, for tests of the registry alone.
    pub fn admit(&mut self, bp: DeviceBlueprint, manual: bool) -> u32 {
        self.admit_labelled(bp, manual, &Recalled::nothing()).device_id
    }

    /// Inserts a probed device under the identity it had before, or a fresh id and label; marks it reachable (it just answered the probe).
    ///
    /// Label, first that applies: this process's identity of the unit; the store's entry; the newest recording's label (`recalled.seeds`); the smallest free `<prefix> n`. A label whose slug another listed device holds is never taken (shared evidence folder); a fresh one is minted avoiding every slug held by a listed device, another unit's identity, store entry or recording.
    /// The id `bp` arrived with is discarded when a remembered one exists: the frontend keys rows by numeric id, a returning device must be the same row.
    pub fn admit_labelled(&mut self, mut bp: DeviceBlueprint, manual: bool, recalled: &Recalled) -> Admission {
        let (t, hw) = (bp.device_type, bp.device_id_hardware.clone());
        let key = hw.to_ascii_lowercase();
        let unit = device_labels::is_identity(&bp);
        let entries: &[LabelEntry] = recalled.store.as_deref().unwrap_or(&[]);
        let own_entry = entries.iter().find(|e| e.is_unit(t, &hw)).cloned();
        let slugs = |labels: Vec<&String>| -> HashSet<String> { labels.into_iter().map(|l| device_label_slug(l)).collect() };
        let listed = slugs(
            self.discovered.values().filter(|b| !b.device_id_hardware.eq_ignore_ascii_case(&hw)).map(|b| &b.label).collect(),
        );
        let identities = slugs(self.identities.iter().filter(|(k, _)| **k != key).map(|(_, i)| &i.label).collect());
        let stored = slugs(entries.iter().filter(|e| !e.is_unit(t, &hw)).map(|e| &e.label).collect());
        // Recorded labels of units nothing remembers yet are reserved, so an upgrade-day mint does not hand one unit another's label.
        let seeded = slugs(
            recalled
                .seeds
                .iter()
                .filter(|((st, k), _)| {
                    *k != key && !self.identities.contains_key(k) && !entries.iter().any(|e| e.is_unit(*st, k))
                })
                .map(|(_, s)| &s.label)
                .collect(),
        );
        let taken: HashSet<String> = listed.iter().chain(&identities).chain(&stored).chain(&seeded).cloned().collect();
        let free_of = |label: &str, sets: &[&HashSet<String>]| {
            let slug = device_label_slug(label);
            !sets.iter().any(|s| s.contains(&slug))
        };
        let mut warnings = Vec::new();
        let mut minted_instead = |wanted: &str, holder: String, what: &str| {
            let fresh = device_labels::mint(t, &taken);
            warnings.push(format!("{hw}: {what} '{wanted}' is held by {holder}; it is listed as '{fresh}'"));
            fresh
        };

        let known = self.identities.get(&key).cloned();
        let label = if let Some(known) = &known {
            bp.device_id_numeric = known.device_id;
            if free_of(&known.label, &[&listed]) {
                known.label.clone()
            } else {
                minted_instead(&known.label, self.holder_of(&known.label, &hw, entries), "its label")
            }
        } else if let Some(entry) = &own_entry {
            if free_of(&entry.label, &[&listed, &identities]) {
                entry.label.clone()
            } else {
                minted_instead(&entry.label, self.holder_of(&entry.label, &hw, entries), "its remembered label")
            }
        } else if let Some(seed) = recalled.seeds.get(&(t, key.clone())).filter(|_| unit) {
            let slug = device_label_slug(&seed.label);
            let newer_rival = recalled
                .seeds
                .iter()
                .find(|((rt, k), s)| {
                    *k != key
                        && !self.identities.contains_key(k)
                        && !entries.iter().any(|e| e.is_unit(*rt, k))
                        && device_label_slug(&s.label) == slug
                        && s.started > seed.started
                });
            if let Some((_, rival)) = newer_rival {
                minted_instead(
                    &seed.label,
                    format!("{}, whose recording with it is newer", rival.hardware_id),
                    "the label of its newest recording",
                )
            } else if free_of(&seed.label, &[&listed, &identities, &stored]) {
                seed.label.clone()
            } else {
                minted_instead(&seed.label, self.holder_of(&seed.label, &hw, entries), "the label of its newest recording")
            }
        } else {
            device_labels::mint(t, &taken)
        };
        bp.label = label.clone();
        self.identities
            .insert(key, DeviceIdentity { device_id: bp.device_id_numeric, label: label.clone(), device_type: t, hardware_id: hw.clone() });
        let persist = unit && recalled.store.is_ok() && own_entry.is_none();
        let id = bp.device_id_numeric;
        if manual {
            self.manual.insert(id);
        }
        self.note_reachability(id, true);
        self.discovered.insert(id, bp);
        Admission { device_id: id, label, persist, warnings }
    }

    /// Who holds `label`'s slug besides `hw`, for a warning: a listed device, an identity of this process, or a store entry.
    fn holder_of(&self, label: &str, hw: &str, entries: &[LabelEntry]) -> String {
        let slug = device_label_slug(label);
        let other = |id: &str| !id.eq_ignore_ascii_case(hw);
        self.discovered
            .values()
            .find(|b| other(&b.device_id_hardware) && device_label_slug(&b.label) == slug)
            .map(|b| format!("listed device {}", b.device_id_hardware))
            .or_else(|| {
                self.identities
                    .iter()
                    .find(|(k, i)| other(k) && device_label_slug(&i.label) == slug)
                    .map(|(_, i)| i.hardware_id.clone())
            })
            .or_else(|| {
                entries
                    .iter()
                    .find(|e| other(&e.hardware_id) && device_label_slug(&e.label) == slug)
                    .map(|e| e.hardware_id.clone())
            })
            .unwrap_or_else(|| "another device".into())
    }

    /// Changes an inactive device's label after the store answered for it. `false`, changing nothing, when the device left the list, is active, was renamed since (`expected` differs) or another listed device holds `label`'s slug.
    pub fn relabel_idle(&mut self, device_id: u32, expected: &str, label: &str) -> bool {
        if self.active.contains_key(&device_id) {
            return false;
        }
        let slug = device_label_slug(label);
        if self.discovered.iter().any(|(id, b)| *id != device_id && device_label_slug(&b.label) == slug) {
            return false;
        }
        let Some(bp) = self.discovered.get_mut(&device_id) else { return false };
        if bp.label != expected {
            return false;
        }
        bp.label = label.to_string();
        self.remember_label(device_id, label);
        true
    }

    /// A fresh label for `device_type` avoiding every listed device, identity of this process and `entries`.
    #[must_use]
    pub fn mint_avoiding(&self, device_type: DeviceType, entries: &[LabelEntry]) -> String {
        let taken: HashSet<String> = self
            .discovered
            .values()
            .map(|b| &b.label)
            .chain(self.identities.values().map(|i| &i.label))
            .chain(entries.iter().map(|e| &e.label))
            .map(|l| device_label_slug(l))
            .collect();
        device_labels::mint(device_type, &taken)
    }

    /// The operator gave `device_id` a label another unit held: every unlisted unit holding that slug gets a fresh label (avoiding `entries`) so it cannot return under it. Returns the hardware ids moved and their new labels.
    pub fn release_label(&mut self, device_id: u32, label: &str, entries: &[LabelEntry]) -> Vec<(String, String)> {
        let slug = device_label_slug(label);
        let holders: Vec<(String, String, DeviceType)> = self
            .identities
            .iter()
            .filter(|(_, i)| i.device_id != device_id && !self.discovered.contains_key(&i.device_id))
            .filter(|(_, i)| device_label_slug(&i.label) == slug)
            .map(|(k, i)| (k.clone(), i.hardware_id.clone(), i.device_type))
            .collect();
        let mut moved = Vec::new();
        for (key, hw, device_type) in holders {
            let fresh = self.mint_avoiding(device_type, entries);
            if let Some(i) = self.identities.get_mut(&key) {
                i.label = fresh.clone();
            }
            moved.push((hw, fresh));
        }
        moved
    }

    /// Keeps the remembered identity in step with a rename.
    pub fn remember_label(&mut self, device_id: u32, label: &str) {
        if let Some(known) = self.identities.values_mut().find(|k| k.device_id == device_id) {
            known.label = label.to_string();
        }
    }

    /// Drops every inactive mDNS device that failed [`EXPIRE_AFTER_FAILED_SCANS`] pings; manual entries stay. Returns the labels removed, for the log.
    pub fn expire_unreachable(&mut self) -> Vec<String> {
        let expired: Vec<u32> = self
            .reachability
            .iter()
            .filter(|(id, r)| {
                r.consecutive_failures >= EXPIRE_AFTER_FAILED_SCANS
                    && !self.manual.contains(id)
                    && !self.active.contains_key(id)
            })
            .map(|(id, _)| *id)
            .collect();
        expired
            .into_iter()
            .filter_map(|id| self.remove_entry(id).map(|bp| bp.label))
            .collect()
    }

    /// Operator removal of an inactive device, any provenance. The identity is kept: re-found, it gets the same id and label.
    pub fn forget(&mut self, device_id: u32) -> Result<String, String> {
        if self.active.contains_key(&device_id) {
            return Err("Cannot remove a device while it is active".into());
        }
        self.remove_entry(device_id)
            .map(|bp| bp.label)
            .ok_or_else(|| "Device not found".to_string())
    }

    pub(crate) fn remove_entry(&mut self, device_id: u32) -> Option<DeviceBlueprint> {
        self.reachability.remove(&device_id);
        self.manual.remove(&device_id);
        self.discovered.remove(&device_id)
    }

    #[must_use]
    pub fn is_manual(&self, device_id: u32) -> bool {
        self.manual.contains(&device_id)
    }

    /// Blueprints of discovered inactive devices, the set the discovery tick pings (active streams are the check).
    #[must_use]
    pub fn inactive_blueprints(&self) -> Vec<DeviceBlueprint> {
        self.discovered
            .values()
            .filter(|bp| !self.active.contains_key(&bp.device_id_numeric))
            .cloned()
            .collect()
    }

    #[must_use]
    pub fn is_reachable(&self, device_id: u32) -> bool {
        self.reachability_view(device_id).0
    }

    /// `(reachable, seconds since last answered if not)` for `DeviceStatus`. No verdict yet counts reachable: every discovered entry got there through a probe.
    pub(crate) fn reachability_view(&self, device_id: u32) -> (bool, Option<u64>) {
        match self.reachability.get(&device_id) {
            None => (true, None),
            Some(r) if r.reachable => (true, None),
            Some(r) => (false, r.last_seen.map(|t| t.elapsed().as_secs())),
        }
    }

    /// Takes ownership of `device_id`'s activation, inserting `cluster` under the same lock that checked the id was free: `active` is the claim, no separate "activating" state (such a state lets a deactivate race the insert and the device run on after the operator stopped it).
    /// On [`ActivationOutcome::AlreadyActive`] `cluster` is dropped: it owns only fresh channels, no task exists yet.
    pub fn claim_activation(
        &mut self,
        device_id: u32,
        cluster: Device,
    ) -> ActivationOutcome {
        if self.active.contains_key(&device_id) {
            return ActivationOutcome::AlreadyActive;
        }
        let previous = self.stopping.remove(&device_id);
        self.active.insert(device_id, cluster);
        ActivationOutcome::Claimed { previous }
    }

    /// Removes `device_id`'s pipeline and tells it to stop, parking its completion handle for the next activation of the same id.
    /// Returns `false` when nothing was active (reported as success: idempotent, but not as having deactivated something).
    /// The send is fire-and-forget: `oneshot` buffers, so a task parked in `start_driver` sees the stop at its select loop, and an `Err` means the task already exited.
    pub fn begin_deactivation(&mut self, device_id: u32) -> bool {
        let Some(cluster) = self.active.remove(&device_id) else {
            return false;
        };
        let _ = cluster.stop_tx.send(());
        // At most one predecessor per id: an older entry was consumed by `claim_activation`.
        self.stopping.insert(device_id, cluster.done_rx);
        true
    }

    /// `true` while a previous incarnation of `device_id` may still be unwinding. Test seam.
    #[must_use]
    pub fn is_stopping(&self, device_id: u32) -> bool {
        self.stopping.contains_key(&device_id)
    }

    /// Clones of every parked completion handle, for shutdown to wait on. Removes nothing: an activation of the same id still finds its predecessor here.
    #[must_use]
    pub(crate) fn stopping_handles(&self) -> Vec<(u32, DeviceDone)> {
        self.stopping.iter().map(|(id, done)| (*id, done.clone())).collect()
    }

    /// Drops every parked handle whose task is gone. Judges the entry in the map now, not a waiter's clone: an id re-activated and stopped again during the wait has a new handle, which stays.
    pub(crate) fn prune_stopping(&mut self) {
        self.stopping.retain(|_, done| !done.is_done());
    }

    pub fn next_id(&mut self) -> u32 {
        let id = self.id_counter;
        self.id_counter += 1;
        id
    }
}
