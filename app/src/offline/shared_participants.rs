//! Recordings of one batch whose exports name the same participant: GazePlotter would
//! interleave their timelines (each from 0) in one scarf plot. Read from manifests alone
//! (`Manifest::participants`).

use std::collections::BTreeMap;
use std::path::PathBuf;

use gazedeck_analysis::recorded_session::Manifest;

/// What comparing one batch's participants found. Both may be set: a collision among the
/// readable recordings stands even when another recording's participant is unknown.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SharedParticipants {
    /// One sentence naming each participant two or more readable recordings share.
    pub shared: Option<String>,
    /// One sentence naming every recording whose manifest is missing, unreadable or of a
    /// format this build refuses: its participant is unknown, so it was not compared.
    pub not_compared: Option<String>,
}

pub(crate) fn shared_participants(paths: &[PathBuf]) -> SharedParticipants {
    // One recording shares with nothing; its own row already reports an unreadable manifest.
    if paths.len() < 2 {
        return SharedParticipants::default();
    }
    let mut by_participant: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut unread: Vec<String> = Vec::new();
    for path in paths {
        let read = gazedeck_core::recording_format::ManifestFile::read(path)
            .map_err(|e| e.to_string())
            .and_then(|m| serde_json::from_value::<Manifest>(m.value).map_err(|e| e.to_string()));
        let manifest = match read {
            Ok(m) => m,
            Err(e) => {
                unread.push(e);
                continue;
            }
        };
        let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        let mut participants = manifest.participants();
        participants.dedup();
        for p in participants {
            let names = by_participant.entry(p).or_default();
            if !names.contains(&name) {
                names.push(name.clone());
            }
        }
    }
    let shared: Vec<String> = by_participant
        .into_iter()
        .filter(|(_, names)| names.len() > 1)
        .map(|(p, names)| format!("{p} in {}", names.join(", ")))
        .collect();
    SharedParticipants {
        shared: (!shared.is_empty()).then(|| {
            format!(
                "Recordings share a participant ({}): GazePlotter pools them as one person. Label a retake distinctly (P14b) or leave one out.",
                shared.join("; ")
            )
        }),
        not_compared: (!unread.is_empty())
            .then(|| format!("Could not compare these recordings' participants with the others: {}", unread.join("; "))),
    }
}
