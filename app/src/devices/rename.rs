//! `rename_device_label`: the operator's label for a device, kept across processes for a unit identity (`DeviceLabels`).

use gazedeck_core::recording::device_label_slug;

use super::device_labels::{is_identity, LabelEntry, StoreError, Undo};
use crate::orchestrator::log;
use crate::GazeDeck;

impl GazeDeck {
    /// Renames a device. The label is its evidence subdirectory name: frozen during a recording, must not collide with another listed device's slug. For a unit identity the label is written to `device-labels.json` first, outside the lock; only then does the shown label change. A label an absent unit held is taken from it (that unit gets a fresh label on return; INFO `DeviceLog` naming its hardware id). A device without a unit identity is renamed for this run only (INFO `DeviceLog`). A rename refused after its write takes the write back (`DeviceLabels::restore`).
    ///
    /// # Errors
    ///
    /// While evidence is recording, on an empty label, a slug collision with a listed device, another rename of the device in flight, an unlisted device, or when the label file cannot be used or written (the message names the file).
    pub async fn rename_device_label(&self, device_id: u32, label: &str) -> Result<(), String> {
        let label = label.to_string();
        let (bp, labels, _in_flight) = {
            let mut orch = self.orchestrator();
            refuse_rename(&orch, device_id, &label)?;
            let bp = orch.devices.discovered.get(&device_id).cloned().ok_or("Device not found")?;
            // One rename of a device at a time: two refused renames restored in the wrong order would leave a refused label in the file.
            if !orch.devices.renaming.insert(device_id) {
                return Err("A rename of this device is still being written".into());
            }
            (bp, orch.labels.clone(), RenameInFlight { deck: self, device_id })
        };
        let old = bp.label.clone();
        let device_log = |id: u32, level: &str, msg: &str| self.general_log(id, level, msg);

        let (entries, dropped, undo): (Vec<LabelEntry>, Vec<LabelEntry>, Option<Undo>) = if is_identity(&bp) {
            let (t, hw, l, store) = (bp.device_type, bp.device_id_hardware.clone(), label.clone(), labels.clone());
            let renamed = crate::blocking::run("writing device labels", move || store.rename(t, &hw, &l))
                .await?
                .map_err(|e| match e {
                    StoreError::Unusable(m) => format!("Label not changed: {m}"),
                    StoreError::Write(m) => format!("Label not changed: {m}"),
                })?;
            (renamed.entries, renamed.dropped, Some(renamed.undo))
        } else {
            device_log(
                device_id,
                "INFO",
                &format!(
                    "'{label}' is kept for this run only: {} gave no hardware id, so it cannot be recognised next time",
                    bp.name
                ),
            );
            (Vec::new(), Vec::new(), None)
        };

        let committed = self.commit_rename(device_id, &label, &entries);
        let moved = match committed {
            Ok(moved) => moved,
            Err(e) => {
                // Something changed while the file was written (a recording started, a device took the label): take the write back. The refusal is what the operator is told, whatever the restore does.
                if let Some(undo) = undo {
                    let restored = crate::blocking::run("writing device labels", move || labels.restore(&undo)).await;
                    let why = match restored {
                        Ok(Ok(())) => None,
                        Ok(Err(e)) => Some(e.to_string()),
                        Err(e) => Some(e),
                    };
                    if let Some(why) = why {
                        // Channel 2: the file now disagrees with what is shown; the operator can rename again or fix it.
                        device_log(
                            device_id,
                            "WARN",
                            &format!("{}: '{label}' may stay in the label file though the rename was refused: {why}", bp.name),
                        );
                    }
                }
                return Err(e);
            }
        };
        for (hw, fresh) in &moved {
            device_log(device_id, "INFO", &format!("'{label}' was the label of {hw}; it is '{fresh}' when it returns"));
        }
        for e in dropped.iter().filter(|e| !moved.iter().any(|(hw, _)| hw.eq_ignore_ascii_case(&e.hardware_id))) {
            device_log(
                device_id,
                "INFO",
                &format!("'{label}' was the label of {}; it gets a fresh label when it returns", e.hardware_id),
            );
        }
        log("INFO", format!("Device {device_id} label: '{old}' → '{label}'"));
        Ok(())
    }
}

impl GazeDeck {
    /// The rename's commit phase, under the lock, re-checking: the shown label, the active pipeline's and the identity change; unlisted units whose identity held the label get a fresh one (returned).
    fn commit_rename(&self, device_id: u32, label: &str, entries: &[LabelEntry]) -> Result<Vec<(String, String)>, String> {
        let mut orch = self.orchestrator();
        refuse_rename(&orch, device_id, label)?;
        let listed = orch.devices.discovered.get_mut(&device_id).ok_or("Device not found")?;
        listed.label = label.to_string();
        if let Some(cluster) = orch.devices.active.get_mut(&device_id) {
            cluster.blueprint.label = label.to_string();
        }
        // And in the identity the device keeps across leaving the list.
        orch.devices.remember_label(device_id, label);
        crate::broadcast::publish_hello(&orch);
        Ok(orch.devices.release_label(device_id, label, entries))
    }
}

/// A rename of one device being written; released however it ends (refused, failed, future dropped).
struct RenameInFlight<'a> {
    deck: &'a GazeDeck,
    device_id: u32,
}

impl Drop for RenameInFlight<'_> {
    fn drop(&mut self) {
        self.deck.orchestrator().devices.renaming.remove(&self.device_id);
    }
}

fn refuse_rename(orch: &crate::Orchestrator, device_id: u32, label: &str) -> Result<(), String> {
    // Labels are locked during recording: the label is the subdirectory name and is in every evidence row.
    if orch.session.evidence.is_some() {
        return Err("Cannot rename device while recording".into());
    }
    if label.trim().is_empty() {
        return Err("Device label must not be empty".into());
    }
    // The label slug is the per-device evidence directory: two devices sharing a slug would interleave streams into the same files (Recording also refuses at session start; this surfaces it where the operator can fix it).
    let new_slug = device_label_slug(label);
    if orch
        .devices
        .discovered
        .iter()
        .any(|(id, b)| *id != device_id && device_label_slug(&b.label) == new_slug)
    {
        return Err(format!(
            "Label '{label}' collides with another device's label (labels become on-disk directory names)"
        ));
    }
    if !orch.devices.discovered.contains_key(&device_id) {
        return Err("Device not found".into());
    }
    Ok(())
}
