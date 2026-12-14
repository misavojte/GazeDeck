//! Which listed recordings are "a study's": one rule for the CLI `--profile` and the automatic analysis.

use std::path::{Path, PathBuf};

use super::listing::RecordedSessionInfo;

/// What a study's recordings are selected for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudySelection {
    /// Every recording of the profile this build reads, excluded ones too: a recording ticked again is then current.
    Analyse,
    /// The profile's recordings minus its `excluded` (unless `include_excluded`). `bundle`: other formats kept, the bundle names them left out; gazeMapper drops them, as analyse.
    Export { bundle: bool, include_excluded: bool },
}

/// Why a profile's listed row is not selected.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Dropped {
    Excluded,
    OtherFormat,
}

impl StudySelection {
    fn verb(self) -> &'static str {
        match self {
            Self::Analyse => "analyse",
            Self::Export { .. } => "export",
        }
    }

    /// `None`: `row` (already the profile's) is selected.
    fn drops(self, row: &RecordedSessionInfo, excluded: &[String]) -> Option<Dropped> {
        let other_format = row.analysis_refusal.is_some();
        match self {
            Self::Analyse => other_format.then_some(Dropped::OtherFormat),
            Self::Export { bundle, include_excluded } => {
                if !include_excluded && excluded.contains(&row.session_id) {
                    Some(Dropped::Excluded)
                } else {
                    (other_format && !bundle).then_some(Dropped::OtherFormat)
                }
            }
        }
    }
}

/// Paths of `profile_id`'s listed rows `sel` keeps, in listing order (newest first, as the GUI's rows). `excluded`: the profile's session ids.
#[must_use]
pub fn study_paths(listed: &[RecordedSessionInfo], profile_id: &str, excluded: &[String], sel: StudySelection) -> Vec<PathBuf> {
    listed
        .iter()
        .filter(|r| r.profile_id.as_deref() == Some(profile_id) && sel.drops(r, excluded).is_none())
        .map(|r| PathBuf::from(&r.path))
        .collect()
}

/// [`study_paths`] for `profile`, refused when empty: the sentence names the profile, `sessions_dir` and why its rows were all dropped.
///
/// # Errors
///
/// Nothing selected.
pub fn select_study(listed: &[RecordedSessionInfo], profile: &crate::config::StudyProfile, sel: StudySelection, sessions_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let paths = study_paths(listed, &profile.id, &profile.excluded, sel);
    if !paths.is_empty() {
        return Ok(paths);
    }
    let head = format!("Profile '{}' has no recordings to {} in {}", profile.name, sel.verb(), sessions_dir.display());
    let rows: Vec<&RecordedSessionInfo> = listed.iter().filter(|r| r.profile_id.as_deref() == Some(profile.id.as_str())).collect();
    if rows.is_empty() {
        return Err(format!("{head}."));
    }
    let count = |why: Dropped| rows.iter().filter(|r| sel.drops(r, &profile.excluded) == Some(why)).count();
    let total = rows.len();
    let mut parts = Vec::new();
    match count(Dropped::Excluded) {
        0 => {}
        n => parts.push(format!("excluded from the study: {n} of {total} (pass --include-excluded to include them)")),
    }
    match count(Dropped::OtherFormat) {
        0 => {}
        n => parts.push(format!("in another format this build cannot read: {n} of {total}")),
    }
    Err(format!("{head}: {}.", parts.join(" and ")))
}
