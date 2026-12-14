//! Operator marks: `mark` into the journal, one instant per click.

use gazedeck_core::recording::JournalEvent;
use crate::orchestrator::log;
use crate::GazeDeck;

impl GazeDeck {
    /// Journals one operator mark, like a TTL pulse: an instant stamped by the row's `wall_ts`. Returns its number in this recording, from 1. Written under the orchestrator lock, as `emit_segment`: count and row cannot part.
    ///
    /// # Errors
    ///
    /// When no recording is open, or the journal write fails (the count is not advanced).
    pub fn mark(&self) -> Result<u32, String> {
        let mut orch = self.orchestrator();
        let ev = orch
            .session
            .evidence
            .as_ref()
            .ok_or("Cannot mark: no recording is open.")?
            .clone();
        let number = orch.session.marks + 1;
        ev.emit_journal(JournalEvent::Mark { number })
            .map_err(|e| format!("Journal write failed: {e}"))?;
        orch.session.marks = number;
        drop(orch);
        log("INFO", format!("Mark {number}"));
        Ok(number)
    }
}
