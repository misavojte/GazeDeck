//! Discovery: `discover_devices`, `connect_address`, `forget_device`.

use std::sync::Arc;
use crate::config::settings::{AppSettings, ManualAddress};
use gazedeck_core::device::discovery::{DiscoveredDevice, BROWSE_DEADLINE};
use gazedeck_core::device::{DeviceBlueprint, DeviceType, DriverError};
use gazedeck_core::logging::{DeviceLogFn, LogTopic};
use crate::devices::device_labels::{is_identity, is_unit_id, Recalled, Remembered, Seeds, StoreError};
use crate::devices::{Admission, EXPIRE_AFTER_FAILED_SCANS};
use crate::devices::registry::RememberedOutcome;
use crate::orchestrator::log;
use crate::status::DeviceStatus;
use crate::GazeDeck;

impl GazeDeck {
    /// Browses for trackers, probes the ones not already listed, then re-verifies every known inactive device. No duration argument: the scan is bounded by the browse deadline `device::discovery` derives from mdns-sd's retransmission schedule.
    ///
    /// # Errors
    ///
    /// When the mDNS browse itself fails. A device that answers and is refused is not an error: logged, sent to the event sink, omitted from the list.
    pub async fn discover_devices(&self) -> Result<Vec<DeviceStatus>, String> {
        self.discover_from(async {
            gazedeck_core::trackers::discover_devices().await.map_err(|e| format!("mDNS scan failed: {e}"))
        })
        .await
    }

    /// [`Self::discover_devices`] on `browse`'s result; remembered addresses are probed while it runs, so the scan stays one browse long. Admitted first, a remembered unit the browse also found is not probed twice.
    pub(crate) async fn discover_from(
        &self,
        browse: impl std::future::Future<Output = Result<Vec<DiscoveredDevice>, String>>,
    ) -> Result<Vec<DeviceStatus>, String> {
        let (found, ()) = tokio::join!(browse, self.probe_remembered());
        let found = found?;

        // Built once per scan, cloned per probe: an `Arc` refcount bump per driver.
        let device_log = self.device_log();

        for dev in &found {
            // The pre-probe hardware key: all mDNS gives before a probe. Compared without case: a G3's mDNS name carries its serial in lower case, its REST API in capitals (Developer Guide 3.4.1); otherwise every scan re-probes listed G3s, active ones included.
            let hardware_key = dev
                .phone_id
                .clone()
                .unwrap_or_else(|| dev.ip_address.clone());
            let already = {
                let orch = self.orchestrator();
                orch.devices
                    .discovered
                    .values()
                    .any(|bp| bp.device_id_hardware.eq_ignore_ascii_case(&hardware_key))
            };
            if already {
                continue;
            }

            let numeric_id = self.orchestrator().devices.next_id();

            let bp = match gazedeck_core::trackers::probe_device(dev, numeric_id, device_log.clone()).await
            {
                Ok(bp) => bp,
                Err(e) => {
                    // The driver already emitted its reason through `device_log`; this line supplies the consequence: answered and refused, so absence from the list is a verdict, not a missing device.
                    let msg = format!(
                        "Skipping {} ({}): {e}. The device answered on the network but its \
                         probe was refused, so it will not appear in the device list.",
                        dev.name, dev.ip_address
                    );
                    self.general_log(numeric_id, "WARN", &msg);
                    continue;
                }
            };
            let bp = self.calibrations().settled(bp).await;

            // A device seen before (expired or removed) comes back under its old id and label; a unit from an earlier process under the label it was given then.
            let (name, address) = (bp.name.clone(), bp.address.clone());
            let label = self.admit_probed(bp, false).await.label;
            log("INFO", format!("Device found: {label} ({name}) @ {address}"));
        }

        // Re-verify every known device that is not streaming: `discovered` only grows, so a switched-off tracker would stay "connected" and a recording could start against it. Concurrent, bounded by each client's timeout (5 s Neon, 3 s G3). Active devices are skipped: their streams are the check.
        self.ping_inactive().await;

        Ok(self.orchestrator().system_status().devices)
    }

    /// The discovery tick's pass over every inactive device: the ping is the reachability verdict and carries its battery; a device that keeps failing leaves the list.
    pub(crate) async fn ping_inactive(&self) {
        let targets = self.orchestrator().devices.inactive_blueprints();
        if !targets.is_empty() {
            let mut checks = tokio::task::JoinSet::new();
            for bp in targets {
                checks.spawn(async move {
                    let pinged = gazedeck_core::trackers::ping_device(&bp).await;
                    (bp.device_id_numeric, bp.label, pinged.is_ok(), pinged.ok().flatten())
                });
            }
            while let Some(res) = checks.join_next().await {
                let Ok((id, label, ok, battery)) = res else { continue };
                let mut orch = self.orchestrator();
                // The device may have been activated while its ping was in flight; the verdict then belongs to the streams.
                if orch.devices.active.contains_key(&id) {
                    continue;
                }
                let was_reachable = orch.devices.is_reachable(id);
                orch.devices.note_reachability(id, ok);
                drop(orch);
                if let Some(reading) = battery {
                    self.note_battery(id, reading);
                }
                if was_reachable && !ok {
                    log("WARN", format!("Device {label} stopped answering its control API"));
                } else if !was_reachable && ok {
                    log("INFO", format!("Device {label} is answering again"));
                }
            }
            // Presence, not history: an mDNS device failing every ping for several scans leaves the list; its identity is kept.
            let expired = self.orchestrator().devices.expire_unreachable();
            for label in expired {
                log(
                    "INFO",
                    format!(
                        "Device {label} removed from the list after \
                         {EXPIRE_AFTER_FAILED_SCANS} scans without an answer"
                    ),
                );
            }
        }
    }

    /// Probes every remembered address no listed device holds. Unanswered (off, out of range) is quiet: the GUI scans every ~10 s. Answered and refused says why once per address. Each probe is bounded by the browse deadline: a slow one is caught next scan.
    async fn probe_remembered(&self) {
        let pending = unheld_remembered(&self.orchestrator());
        futures_util::future::join_all(pending.into_iter().map(|entry| self.probe_one_remembered(entry))).await;
    }

    async fn probe_one_remembered(&self, entry: ManualAddress) {
        let (addr, port) = (entry.address.as_str(), entry.port);
        let dev = manual_discovered(entry.device_type, addr, port);
        let numeric_id = self.orchestrator().devices.next_id();
        // The driver's own lines would repeat every scan for a tracker left off; the outcome is reported below.
        let silent: DeviceLogFn = Arc::new(|_: u32, _: &str, _: &str, _: LogTopic| {});
        let probed = tokio::time::timeout(BROWSE_DEADLINE, gazedeck_core::trackers::probe_device(&dev, numeric_id, silent)).await;
        let outcome = match probed {
            Ok(Ok(bp)) => Ok(bp),
            Err(_) | Ok(Err(DriverError::Unreachable(_) | DriverError::Network(_))) => Err(RememberedOutcome::Unanswered),
            Ok(Err(e)) => Err(RememberedOutcome::Refused(refusal_sentence(&e))),
        };
        let Some(bp) = self.settle_remembered(&format!("{addr}:{port}"), outcome) else { return };
        // Another unit answering the remembered address (DHCP lease change) was not typed: it expires like an mDNS find, and the entry stays for the typed unit.
        let typed_unit = entry.hardware_id.as_deref().is_none_or(|h| h.eq_ignore_ascii_case(&bp.device_id_hardware));
        let id = self.admit_by_address(bp, typed_unit).await;
        let label = self.orchestrator().devices.discovered.get(&id).map(|b| b.label.clone()).unwrap_or_default();
        log("INFO", format!("Remembered device found: {label} @ {addr}:{port}"));
    }

    /// Lists a device probed at a typed address; returns its id. Typing the address of an already-listed device must not create a second row: `admit_probed` reuses the identity by hardware id (case-insensitive). An active device is left as it is: re-inserting its blueprint would swap the address under a running pipeline.
    async fn admit_by_address(&self, bp: DeviceBlueprint, manual: bool) -> u32 {
        let bp = self.calibrations().settled(bp).await;
        let existing_active = {
            let orch = self.orchestrator();
            orch.devices
                .discovered
                .values()
                .find(|b| b.device_id_hardware.eq_ignore_ascii_case(&bp.device_id_hardware))
                .map(|b| b.device_id_numeric)
                .filter(|id| orch.devices.active.contains_key(id))
        };
        match existing_active {
            Some(id) => id,
            None => self.admit_probed(bp, manual).await.device_id,
        }
    }

    /// Probes a device the operator typed by address (read by [`TypedAddress::parse`](super::TypedAddress::parse)), and lists it.
    ///
    /// # Errors
    ///
    /// When the address is refused before any probe, or the probe fails; both name the address.
    pub async fn connect_device_manual(&self, vendor: DeviceType, address: &str) -> Result<DeviceStatus, String> {
        let t = super::TypedAddress::parse(vendor, address).map_err(|why| match address.trim() {
            "" => format!("Cannot connect: {why}"),
            typed => format!("Cannot connect to {typed}: {why}"),
        })?;
        self.connect_address(vendor, &t.host, t.port).await
    }

    /// Probes `vendor` at `ip:port`, lists it as hand-entered and remembers the address in `settings.json`, so the next process lists it without retyping. An address that cannot be saved still connects; the operator is told once.
    ///
    /// # Errors
    ///
    /// When the probe fails (the message names `ip:port`).
    pub async fn connect_address(&self, vendor: DeviceType, ip: &str, port: u16) -> Result<DeviceStatus, String> {
        let dev = manual_discovered(vendor, ip, port);
        let numeric_id = self.orchestrator().devices.next_id();
        let bp = match gazedeck_core::trackers::probe_device(&dev, numeric_id, self.device_log()).await {
            Ok(bp) => bp,
            Err(e) => {
                // The returned `Err` is what the client shows, but the driver's own reason (via `device_log`) never reached stdout on this path: a headless manual connect needs the log line.
                let msg = format!("Cannot connect to {ip}:{port}: {e}");
                log("WARN", &msg);
                return Err(msg);
            }
        };
        let final_id = self.admit_by_address(bp, true).await;
        let mut orch = self.orchestrator();
        let final_bp = orch.devices.discovered.get(&final_id).cloned().ok_or("Device left the list")?;
        let info = orch
            .system_status()
            .devices
            .into_iter()
            .find(|d| d.device_id == final_id)
            .ok_or("Device left the list")?;
        let entry = ManualAddress {
            device_type: vendor,
            address: ip.to_string(),
            port,
            hardware_id: is_unit_id(&final_bp.device_id_hardware).then(|| final_bp.device_id_hardware.clone()),
        };
        let mut copy = orch.settings.clone();
        let saved = if copy.remember_manual(entry.clone()) {
            orch.update_settings(|s| {
                s.remember_manual(entry);
            })
        } else {
            Ok(())
        };
        drop(orch);
        if let Err(e) = saved {
            let msg = format!("{} is connected, but its address was not remembered ({e}); type it again next launch", final_bp.label);
            self.general_log(final_id, "WARN", &msg);
        }

        log(
            "INFO",
            format!(
                "Manual connect: {} ({}) @ {}:{}",
                final_bp.label, final_bp.name, final_bp.address, final_bp.port
            ),
        );
        Ok(info)
    }

    /// Keeps a remembered address's probe outcome for status (its row), never a toast: a refusal repeats every scan, the row says it once. A new or changed refusal logs one WARN. The blueprint when it answered and was accepted.
    pub(crate) fn settle_remembered(&self, key: &str, outcome: Result<DeviceBlueprint, RememberedOutcome>) -> Option<DeviceBlueprint> {
        let mut orch = self.orchestrator();
        match outcome {
            Ok(bp) => {
                orch.devices.remembered_outcomes.remove(key);
                Some(bp)
            }
            Err(o) => {
                if let RememberedOutcome::Refused(why) = &o {
                    if orch.devices.remembered_outcomes.get(key) != Some(&o) {
                        log("WARN", format!("Remembered address {key} {why}"));
                    }
                } else {
                    log("INFO", format!("Remembered address {key} did not answer"));
                }
                orch.devices.remembered_outcomes.insert(key.to_string(), o);
                None
            }
        }
    }

    /// Drops a remembered address from `settings.json`; the GUI row's Remove and CLI `forget`. Read fresh from the file and from this process's copy: another client may have forgotten it already (Ok, the copy follows the file).
    ///
    /// # Errors
    ///
    /// When neither holds `address:port`, or `settings.json` cannot be written.
    pub async fn forget_address(&self, address: &str, port: u16) -> Result<(), String> {
        let (in_memory, (path, default_log_folder)) = {
            let orch = self.orchestrator();
            (orch.settings.manual_devices.iter().any(|e| e.address == address && e.port == port), orch.settings_source())
        };
        let fresh = crate::blocking::run("reading settings", move || crate::config::settings::read_settings_at(&path, &default_log_folder)).await?;
        let in_file = fresh.is_ok_and(|s| s.manual_devices.iter().any(|e| e.address == address && e.port == port));
        if !in_file && !in_memory {
            return Err(format!("No remembered address {address}:{port}"));
        }
        let mut orch = self.orchestrator();
        orch.update_settings(|s| s.manual_devices.retain(|e| !(e.address == address && e.port == port)))
            .map_err(|e| format!("{e}; {address}:{port} stays remembered"))?;
        orch.devices.remembered_outcomes.remove(&format!("{address}:{port}"));
        drop(orch);
        log("INFO", format!("Remembered address {address}:{port} forgotten"));
        Ok(())
    }

    /// Removes an inactive device from the list, whatever its provenance; the only way a hand-entered device leaves. The identity is kept, so a device found or typed again gets the same id and label.
    ///
    /// # Errors
    ///
    /// When the device is active, or not listed, or its remembered address cannot be dropped from `settings.json` (it stays listed).
    pub fn forget_device(&self, device_id: u32) -> Result<(), String> {
        let (bp, memory, (path, default_log_folder)) = {
            let orch = self.orchestrator();
            (orch.devices.discovered.get(&device_id).cloned(), orch.settings.clone(), orch.settings_source())
        };
        // Decided on the file as it is now: another process (CLI `--device neon@IP`) may have remembered this unit since launch. Read outside the lock, written under it.
        let fresh = crate::config::settings::read_settings_at(&path, &default_log_folder);
        let names = |s: &AppSettings| {
            bp.as_ref().is_some_and(|b| s.manual_devices.iter().any(|e| e.names(&b.device_id_hardware, &b.address, b.port)))
        };
        // An unreadable file blocks Remove only of a device this process knows it remembers.
        let unremember = names(&memory) || fresh.as_ref().is_ok_and(names);
        let mut orch = self.orchestrator();
        if orch.devices.active.contains_key(&device_id) {
            return Err("Cannot remove a device while it is active".into());
        }
        if let (true, Some(b)) = (unremember, &bp) {
            orch.update_settings(|s| {
                s.forget_manual(&b.device_id_hardware, &b.address, b.port);
            })
            .map_err(|e| format!("{e}; the device stays listed"))?;
        }
        if let Some(b) = &bp {
            orch.devices.remembered_outcomes.remove(&format!("{}:{}", b.address, b.port));
        }
        let label = orch.devices.forget(device_id)?;
        drop(orch);
        log("INFO", format!("Device {label} removed by the operator"));
        Ok(())
    }
}

/// Remembered addresses no listed device holds (by address and port, or by the unit the entry names): what discovery probes and status lists.
pub(crate) fn unheld_remembered(orch: &crate::Orchestrator) -> Vec<ManualAddress> {
    let listed = |e: &ManualAddress| {
        orch.devices.discovered.values().any(|bp| {
            (bp.address == e.address && bp.port == e.port)
                || e.hardware_id.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(&bp.device_id_hardware))
        })
    };
    orch.settings.manual_devices.iter().filter(|e| !listed(e)).cloned().collect()
}

/// What a remembered address's row says when it answered and was refused: plain, with the operator's next step.
fn refusal_sentence(e: &DriverError) -> String {
    format!("answers, but GazeDeck cannot use it ({e}); check the tracker type and address, or remove it")
}

/// A device typed by address, as discovery would have handed it to the probe.
fn manual_discovered(vendor: DeviceType, ip: &str, port: u16) -> DiscoveredDevice {
    DiscoveredDevice {
        vendor,
        name: format!("Manual Connection: {ip}"),
        ip_address: ip.to_string(),
        port,
        phone_name: None,
        phone_id: None,
    }
}

impl GazeDeck {
    /// Lists a probed device under the label it is remembered by (`DeviceRegistry::admit_labelled`) and keeps a first label of a unit identity in `device-labels.json`. Reads and the write run outside the orchestrator lock, the decision under it.
    pub(crate) async fn admit_probed(&self, bp: DeviceBlueprint, manual: bool) -> Admission {
        let (labels, sessions) = {
            let orch = self.orchestrator();
            (orch.labels.clone(), orch.settings.sessions_dir())
        };
        let (t, hw, unit) = (bp.device_type, bp.device_id_hardware.clone(), is_identity(&bp));
        let recalled = crate::blocking::run("reading device labels", move || labels.recall(t, &hw, unit, &sessions))
            .await
            .unwrap_or_else(|e| Recalled { store: Err(e), seeds: Seeds::new() });
        self.admit_recalled(bp, manual, recalled).await
    }

    /// [`Self::admit_probed`] on a store already read; also the seam for admitting on a snapshot another process has written past.
    pub(crate) async fn admit_recalled(&self, bp: DeviceBlueprint, manual: bool, recalled: Recalled) -> Admission {
        let device_log = |id: u32, level: &str, msg: &str| self.general_log(id, level, msg);
        let (device_type, hw) = (bp.device_type, bp.device_id_hardware.clone());
        let (labels, mut admission) = {
            let mut orch = self.orchestrator();
            let admission = orch.devices.admit_labelled(bp, manual, &recalled);
            (orch.labels.clone(), admission)
        };
        let id = admission.device_id;
        for w in &admission.warnings {
            device_log(id, "WARN", w);
        }
        if let Err(e) = &recalled.store {
            if labels.first_unusable() {
                device_log(id, "WARN", e);
            }
        }
        // Another process may have given this unit, or this label, an entry since the snapshot: adopt the first, mint again past the second. Bounded: each round avoids one more taken label.
        let mut rounds = 0;
        while admission.persist && rounds < 4 {
            rounds += 1;
            let (store, label, unit_hw) = (labels.clone(), admission.label.clone(), hw.clone());
            let outcome =
                crate::blocking::run("writing device labels", move || store.remember_first(device_type, &unit_hw, &label))
                    .await
                    .unwrap_or_else(|e| Err(StoreError::Write(e)));
            let (wanted, why, write_it) = match outcome {
                Ok(Remembered::Written) => break,
                Ok(Remembered::Adopted(other)) => {
                    let why = format!("another GazeDeck process remembered {hw} as '{other}' a moment ago");
                    (other, why, false)
                }
                Ok(Remembered::Taken { by, entries }) => {
                    let fresh = self.orchestrator().devices.mint_avoiding(device_type, &entries);
                    let why = format!("another GazeDeck process gave '{}' to {by} a moment ago", admission.label);
                    (fresh, why, true)
                }
                Err(StoreError::Unusable(e)) => {
                    if labels.first_unusable() {
                        device_log(id, "WARN", &e);
                    }
                    break;
                }
                Err(StoreError::Write(e)) => {
                    if labels.first_write_failure() {
                        device_log(id, "WARN", &format!("{e}; device labels are kept for this run only"));
                    }
                    break;
                }
            };
            let relabelled = {
                let mut orch = self.orchestrator();
                orch.session.evidence.is_none() && orch.devices.relabel_idle(id, &admission.label, &wanted)
            };
            if !relabelled {
                device_log(id, "WARN", &format!(
                    "{why}; {hw} stays '{}' for this run (in use, renamed, or the label is listed)",
                    admission.label
                ));
                break;
            }
            device_log(id, "WARN", &format!("{why}; {hw} is '{wanted}'"));
            admission.label = wanted;
            admission.persist = write_it;
        }
        admission
    }
}
