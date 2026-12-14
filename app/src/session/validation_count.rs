//! `ValidationCount`: one device's scored validation episodes in the open recording.

/// Episodes one device has had scored (`completed`) and, of those, a validation at all (`usable`, `EpisodeVerdict::usable`), from the Complete answer's own `usable`. Kept on `Session` by device id, cleared at stop and publish; read by `Orchestrator::evidence_status`. A cancel or failed scoring never reaches it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, specta::Type)]
pub struct ValidationCount {
    pub completed: u32,
    pub usable: u32,
}

impl ValidationCount {
    pub fn add(&mut self, usable: bool) {
        self.completed += 1;
        if usable {
            self.usable += 1;
        }
    }
}
