//! `OutdatedCause`: why a report no longer stands, shared by fixation and delivery status.
//! Clients render the list, never recombine flags.

/// Serialised snake_case; the GUI's `outdatedPhrase` maps each literal, so a new cause fails `npm run check`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum OutdatedCause {
    Rules,
    Settings,
    /// The report stands but an output file beside it is missing (deleted, skipped by a copy); a re-run restores it.
    Files,
    /// Computed while the recording had no `footer.json`; it has one now, so streams may have grown since.
    Closed,
}

impl OutdatedCause {
    /// Mirrors `CAUSE_NAME` in `tauri/app/lib/format.ts` word for word; `outdated_phrase_matches_gui_wording` and Playwright `sessions incomplete recordings` pin one literal. `analysis`: "fixation" or "latency".
    pub(crate) fn phrase(self, analysis: &str) -> String {
        match self {
            Self::Rules => format!("GazeDeck's {analysis} rules changed"),
            Self::Settings => "the classifier settings changed".into(),
            Self::Files => format!("a {analysis} output file is missing"),
            Self::Closed => "the recording's end may have changed (it closed later)".into(),
        }
    }
}

/// Every cause in one phrase, joined as `outdatedPhrase` (format.ts) joins them; empty when none.
pub(crate) fn outdated_phrase(causes: &[OutdatedCause], analysis: &str) -> String {
    let names: Vec<String> = causes.iter().map(|c| c.phrase(analysis)).collect();
    match names.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// Display order; empty when current.
pub(crate) fn outdated_causes(rules: bool, settings: bool) -> Vec<OutdatedCause> {
    [(rules, OutdatedCause::Rules), (settings, OutdatedCause::Settings)]
        .into_iter()
        .filter_map(|(matches, cause)| (!matches).then_some(cause))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{outdated_phrase, OutdatedCause::*};

    /// One cause alone; every cause joined is the blessed `app/tests/dto-samples/outdated_phrase.json` Playwright reads (`dto_samples_are_current`).
    #[test]
    fn outdated_phrase_matches_gui_wording() {
        assert_eq!(outdated_phrase(&[Rules, Closed], "latency"), "GazeDeck's latency rules changed and the recording's end may have changed (it closed later)");
        assert_eq!(outdated_phrase(&[Settings], "fixation"), "the classifier settings changed");
    }
}
