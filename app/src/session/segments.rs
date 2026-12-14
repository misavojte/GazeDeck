//! Segment markers: `segment_start` / `segment_end` into the journal.

use gazedeck_core::recording::JournalEvent;
use crate::orchestrator::log;
use crate::GazeDeck;

impl GazeDeck {
    /// Marks the start of a protocol segment.
    ///
    /// # Errors
    ///
    /// When no recording is open, or the journal write fails.
    pub fn segment_start(&self, kind: &str) -> Result<(), String> {
        self.emit_segment(JournalEvent::SegmentStart { kind: kind.to_string() })?;
        log("INFO", format!("Segment started: {kind}"));
        Ok(())
    }

    /// Marks the end of a protocol segment.
    ///
    /// # Errors
    ///
    /// When no recording is open, or the journal write fails.
    pub fn segment_end(&self, kind: &str) -> Result<(), String> {
        self.emit_segment(JournalEvent::SegmentEnd { kind: kind.to_string() })?;
        log("INFO", format!("Segment ended: {kind}"));
        Ok(())
    }

    /// Journals `event` and keeps `Session::open_segments` in step, so `stop_recording` can end what is still open. Paired by kind, latest start first, as the offline parser pairs them. Written under the orchestrator lock, as `validation_cancel` writes: a stop cannot slip between the row and the list.
    fn emit_segment(&self, event: JournalEvent) -> Result<(), String> {
        let mut orch = self.orchestrator();
        let ev = orch
            .session
            .evidence
            .as_ref()
            .ok_or("Cannot mark a segment: no recording is open.")?
            .clone();
        let mark = event.clone();
        ev.emit_journal(event)
            .map_err(|e| format!("Journal write failed: {e}"))?;
        let open = &mut orch.session.open_segments;
        match mark {
            JournalEvent::SegmentStart { kind } => open.push(kind),
            JournalEvent::SegmentEnd { kind } => {
                if let Some(i) = open.iter().rposition(|k| *k == kind) {
                    open.remove(i);
                }
            }
            _ => {}
        }
        Ok(())
    }

    // Spatial validation: an episode belongs to one device (a per-wearer procedure; a redo on one wearer must not number or score an interval on another). `validation_start(device_id)` opens that device's in-memory capture buffer; `validation_complete(episode_id)` drains and scores it synchronously (I2MC + Hungarian matcher in `gazedeck_core::validation`) so the operator can redo a bad episode on the spot. The journal's ValidationStart/Complete rows are the post-hoc contract: offline tools re-score by slicing that device's `gazes.jsonl.zst` between them. No per-target timing from the consumer app is needed.
}
