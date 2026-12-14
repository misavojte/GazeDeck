//! `Unpublished`: a recording on disk not yet in the session, held from `Recording::new_in_meta` until published or handed to `discard_unpublished`. Dropped while still holding it (a panic on the way) it discards the recording itself, so the folder does not list as a recording of nothing. Not covered: a start future dropped while `Recording::new_in_meta` still runs on the blocking pool drops that Recording without discard (no production caller drops a start there).

use gazedeck_core::logging::DeviceLogFn;
use gazedeck_core::recording::Recording;

pub(super) struct Unpublished {
    recording: Option<Recording>,
    first_device: Option<u32>,
    device_log: DeviceLogFn,
    /// `Session::discard_fails` when the open began: read here, not in Drop, which may run while the orchestrator lock is held further up.
    #[cfg(test)]
    discard_fails: bool,
}

impl Unpublished {
    pub(super) fn new(
        recording: Recording,
        first_device: Option<u32>,
        device_log: DeviceLogFn,
        #[cfg(test)] discard_fails: bool,
    ) -> Self {
        Self {
            recording: Some(recording),
            first_device,
            device_log,
            #[cfg(test)]
            discard_fails,
        }
    }

    pub(super) fn recording(&self) -> &Recording {
        self.recording.as_ref().expect("held until taken")
    }

    /// Gives the recording up (to the publish or `discard_unpublished`). Nothing fallible may sit between this and where it goes.
    pub(super) fn take(&mut self) -> Recording {
        self.recording.take().expect("taken once")
    }
}

impl Drop for Unpublished {
    /// Only on an unwind: every normal path has taken the recording. Blocks the worker while writers join (acceptable on a panic). Must not panic itself (a panic during an unwind aborts): `device_log` writes stderr through `orchestrator::log`, which does not.
    fn drop(&mut self) {
        let Some(recording) = self.recording.take() else { return };
        let dir = recording.session_dir.clone();
        let removed = recording.discard();
        #[cfg(test)]
        let removed = if self.discard_fails { Err(std::io::Error::other("test seam: removal refused")) } else { removed };
        if let Err(e) = removed {
            let message = unremovable_folder(&e, &dir);
            match self.first_device {
                Some(id) => gazedeck_core::logging::emit_device_log(&self.device_log, id, "WARN", &message),
                None => crate::orchestrator::log("WARN", message),
            }
        }
    }
}

/// The operator's sentence for an unpublished folder that could not be removed: it lists as a recording until deleted.
pub(super) fn unremovable_folder(e: &std::io::Error, dir: &std::path::Path) -> String {
    format!(
        "A start that never recorded left a folder that could not be removed ({e}). It holds no recording; delete it: {}",
        dir.display()
    )
}
