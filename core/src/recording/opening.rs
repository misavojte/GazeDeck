//! A recording while it is being opened, and how an unpublished one goes: an open that fails,
//! panics or is cancelled leaves no folder.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{ConsumerWriter, DeviceWriter, Journal, Recording};

/// A failed removal waits before its one retry: a sync client or virus scanner holding a
/// just-closed file is the usual cause (OneDrive-synced `Documents`).
const REMOVE_RETRY: Duration = Duration::from_millis(250);

/// The folder an open created and its writers, until the open succeeds. Dropped early, it joins
/// every writer, then removes the folder (removing first races open handles: Windows sharing
/// violation).
pub(super) struct Opening {
    dir: Option<PathBuf>,
    pub(super) device_writers: BTreeMap<u32, DeviceWriter>,
    pub(super) journal: Option<Journal>,
    pub(super) consumer: Option<ConsumerWriter>,
}

impl Opening {
    /// `create_dir`, not `create_dir_all`: an existing folder at that name is an error, never
    /// written into or removed.
    pub(super) fn create(dir: &Path) -> std::io::Result<Self> {
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::create_dir(dir)?;
        Ok(Self {
            dir: Some(dir.to_path_buf()),
            device_writers: BTreeMap::new(),
            journal: None,
            consumer: None,
        })
    }

    /// The folder is the recording's from here.
    ///
    /// # Panics
    ///
    /// When the journal or consumer writer was never opened.
    pub(super) fn into_recording(
        mut self,
        session_id: String,
        label: Option<String>,
        started_at: String,
    ) -> Recording {
        let session_dir = self.dir.take().expect("an opening owns its folder until handed over");
        Recording {
            session_id,
            label,
            session_dir,
            started_at,
            device_writers: std::mem::take(&mut self.device_writers),
            journal: self.journal.take().expect("the open set the journal"),
            consumer: self.consumer.take().expect("the open set the consumer writer"),
            stopped: std::sync::atomic::AtomicBool::new(false),
            age_from: super::age_origin(),
        }
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        let Some(dir) = self.dir.take() else { return };
        close_streams(&self.device_writers, self.journal.as_ref(), self.consumer.as_ref());
        self.device_writers.clear();
        self.journal = None;
        self.consumer = None;
        if let Err(e) = remove_unpublished(&dir) {
            // An open that failed has no caller left to tell but its error.
            log::warn!("recording: could not remove the unpublished session folder {}: {e}", dir.display());
        }
    }
}

impl Recording {
    /// Throw away a never-published recording: join every writer, write no footer, remove the
    /// folder.
    ///
    /// # Errors
    ///
    /// The folder cannot be removed after one retry.
    pub fn discard(self) -> std::io::Result<()> {
        close_streams(&self.device_writers, Some(&self.journal), Some(&self.consumer));
        let dir = self.session_dir.clone();
        drop(self);
        remove_unpublished(&dir)
    }
}

/// After this no thread holds a file in the folder. Outcomes are dropped.
fn close_streams(writers: &BTreeMap<u32, DeviceWriter>, journal: Option<&Journal>, consumer: Option<&ConsumerWriter>) {
    for w in writers.values() {
        let _ = w.stop();
    }
    if let Some(j) = journal {
        let _ = j.finish();
    }
    if let Some(c) = consumer {
        let _ = c.stop();
    }
}

fn remove_unpublished(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => {
            std::thread::sleep(REMOVE_RETRY);
            match std::fs::remove_dir_all(dir) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static PANIC_AFTER_FIRST_WRITER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
