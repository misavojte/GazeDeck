//! Every rule a new profile must pass, for every client: the editor asks per edit
//! ([`check_profile`]), the CLI's `profile check` prints it, create and import refuse with its first
//! sentence. Each problem carries its field, surface and the sentence the operator reads; a client
//! formats and lays out, never re-derives a rule. Pure: no lock, no file.

use serde::Serialize;
use serde_json::Value;

use crate::config::study_profile::ProfileError;
use crate::config::StudyProfile;
use gazedeck_core::surface::{
    max_viewing_distance_mm, surface_label, Surface, SurfaceError, SurfaceSetError, MAX_SURFACES,
    MAX_VALIDATION_TARGETS, MIN_TAG_LAYOUTS, TAG36H11_CODES,
};

/// Below it the operating system reserves the port; the broadcaster may not bind.
const MIN_BCAST_PORT: u16 = 1024;

/// What a problem is about: the editor step and input showing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ProfileField {
    Name,
    Surfaces,
    Size,
    Tags,
    Targets,
    Broadcast,
    Detection,
}

/// One broken rule. `surface` = 0-based index into `profile.surfaces`, `None` for the profile or
/// the whole set.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ProfileProblem {
    pub field: ProfileField,
    pub surface: Option<u32>,
    pub sentence: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct TargetOnTag {
    pub label: String,
    pub tag_id: u32,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct QuietZoneShort {
    pub tag_id: u32,
    pub short_mm: f64,
}

/// Reported, never refused (`Surface::targets_on_tags`, `tags_without_quiet_zone`); empty while the
/// surface's size is invalid. `reach_mm`: farthest viewing distance the layout validates at, `None`
/// with fewer than two targets.
#[derive(Debug, Clone, Default, Serialize, specta::Type)]
pub struct SurfaceAdvice {
    pub targets_on_tags: Vec<TargetOnTag>,
    pub quiet_short: Vec<QuietZoneShort>,
    pub closest_pair_mm: Option<f64>,
    pub reach_mm: Option<f64>,
}

/// The bounds the editor lays out (input ranges, hidden buttons).
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ProfileLimits {
    pub max_surfaces: u32,
    pub min_tags: u32,
    pub max_tag_id: u32,
    pub max_targets: u32,
    pub min_port: u16,
    pub max_port: u16,
}

/// The answer to [`check_profile`]: `surfaces` per `profile.surfaces` (empty when the draft could
/// not be read).
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ProfileCheck {
    pub problems: Vec<ProfileProblem>,
    pub surfaces: Vec<SurfaceAdvice>,
    pub limits: ProfileLimits,
}

/// Checks a draft profile's JSON text, never failing on it: what does not read becomes a problem
/// of its field. Not import: a file without validation targets is not given the default pattern.
#[must_use]
pub fn check_profile(json: &str) -> ProfileCheck {
    let value = match serde_json::from_str::<Value>(json) {
        Ok(v) => normalized(v),
        Err(e) => return refused(vec![problem(ProfileField::Surfaces, None, format!("This is not valid JSON: {e}."))]),
    };
    let mut value = value;
    let dropped = make_readable(&mut value);
    match serde_json::from_value::<StudyProfile>(value.clone()) {
        Ok(profile) => check(&profile, &dropped),
        Err(e) => refused(unreadable(&value, &e)),
    }
}

/// A profile file brought to today's shape: an absent `id` or `is_locked` is filled (create and
/// import stamp both), a pre-multi-surface layout migrated. Idempotent.
#[must_use]
pub(crate) fn normalized(mut v: Value) -> Value {
    if let Some(obj) = v.as_object_mut() {
        obj.entry("id").or_insert_with(|| "".into());
        obj.entry("is_locked").or_insert(true.into());
    }
    StudyProfile::migrate_json(v)
}

/// Create and import: refused with the first sentence [`check_profile`] shows.
pub(crate) fn check_new_profile(profile: &StudyProfile) -> Result<(), String> {
    check(profile, &[]).problems.into_iter().next().map_or(Ok(()), |p| Err(p.sentence))
}

fn check(p: &StudyProfile, dropped: &[(usize, Vec<String>)]) -> ProfileCheck {
    let mut problems = Vec::new();
    if p.name.trim().is_empty() {
        problems.push(problem(ProfileField::Name, None, "Enter a name for the profile.".into()));
    }
    problems.extend(p.problems().into_iter().map(core_problem));
    problems.extend(family_problems(p, dropped));
    // Core compares untrimmed (saved profiles keep loading); a new one may not differ by spaces only.
    let list = p.surfaces.as_slice();
    let mut told: Vec<&str> = Vec::new();
    for (i, a) in list.iter().enumerate() {
        let n = a.name.trim();
        if n.is_empty() || told.contains(&n) {
            continue;
        }
        if list[i + 1..].iter().any(|b| n == b.name.trim() && a.name != b.name) {
            told.push(n);
            let sentence = SurfaceSetError::DuplicateName { name: n.into() }.to_string();
            problems.push(problem(ProfileField::Surfaces, None, sentence));
        }
    }
    if p.bcast_host.trim().is_empty() {
        problems.push(problem(ProfileField::Broadcast, None, "Enter a host, such as 127.0.0.1.".into()));
    }
    if p.bcast_port < MIN_BCAST_PORT {
        let sentence = format!("Port must be between {MIN_BCAST_PORT} and {}.", u16::MAX);
        problems.push(problem(ProfileField::Broadcast, None, sentence));
    }
    ProfileCheck { problems, surfaces: list.iter().map(advice).collect(), limits: limits() }
}

fn refused(problems: Vec<ProfileProblem>) -> ProfileCheck {
    ProfileCheck { problems, surfaces: Vec::new(), limits: limits() }
}

fn problem(field: ProfileField, surface: Option<usize>, sentence: String) -> ProfileProblem {
    ProfileProblem { field, surface: surface.and_then(|i| u32::try_from(i).ok()), sentence }
}

fn core_problem(e: ProfileError) -> ProfileProblem {
    use ProfileField as F;
    let (field, surface) = match &e {
        ProfileError::Surfaces(s) => match s {
            SurfaceSetError::Empty | SurfaceSetError::TooMany { .. } | SurfaceSetError::DuplicateName { .. } => {
                (F::Surfaces, None)
            }
            SurfaceSetError::EmptyName { index } => (F::Size, Some(*index)),
            SurfaceSetError::Surface { index, source, .. } => (surface_field(source), Some(*index)),
            SurfaceSetError::SharedTag { index, .. } => (F::Tags, Some(*index)),
            SurfaceSetError::NoValidationSurface => (F::Targets, None),
            SurfaceSetError::TwoValidationSurfaces { index, .. } => (F::Targets, Some(*index)),
        },
        ProfileError::InvalidMaxPoseAge { .. } | ProfileError::InvalidMotionBudget { .. } => (F::Detection, None),
    };
    problem(field, surface, e.to_string())
}

/// Exhaustive: a new core rule must pick its step, or a new surface could not leave step 2.
fn surface_field(e: &SurfaceError) -> ProfileField {
    match e {
        SurfaceError::InvalidWidth | SurfaceError::InvalidHeight => ProfileField::Size,
        SurfaceError::TooFewTagLayouts { .. }
        | SurfaceError::InvalidTagLayoutCorners { .. }
        | SurfaceError::TagLayoutNotFinite { .. } => ProfileField::Tags,
        SurfaceError::TooManyValidationTargets { .. }
        | SurfaceError::InvalidTargetX { .. }
        | SurfaceError::InvalidTargetY { .. }
        | SurfaceError::EmptyTargetLabel
        | SurfaceError::DuplicateTargetLabel { .. }
        | SurfaceError::InvalidAccuracyThreshold { .. }
        | SurfaceError::TargetsCoincide { .. } => ProfileField::Targets,
    }
}

/// One problem per surface naming every id outside Tag36h11 (`dropped`: keys that are no id at all).
fn family_problems(p: &StudyProfile, dropped: &[(usize, Vec<String>)]) -> Vec<ProfileProblem> {
    let mut by_surface: Vec<Vec<String>> = vec![Vec::new(); p.surfaces.len()];
    for (i, id) in p.tags_outside_family() {
        by_surface[usize::from(i)].push(id.to_string());
    }
    for (i, keys) in dropped {
        if let Some(ids) = by_surface.get_mut(*i) {
            ids.extend(keys.iter().cloned());
        }
    }
    let max = TAG36H11_CODES - 1;
    by_surface
        .into_iter()
        .enumerate()
        .filter(|(_, ids)| !ids.is_empty())
        .map(|(i, ids)| {
            let name = p.surfaces.as_slice().get(i).map_or("", |s| s.name.as_str());
            let what = if ids.len() == 1 {
                format!("tag {} is not a Tag36h11 ID (0 to {max}), so it can never be detected", ids[0])
            } else {
                format!("tags {} are not Tag36h11 IDs (0 to {max}), so they can never be detected", ids.join(", "))
            };
            let sentence = format!("{}: {what}. Remove it or lower the Start ID.", surface_label(name, i));
            problem(ProfileField::Tags, Some(i), sentence)
        })
        .collect()
}

/// Sets what an editor input can leave unreadable mid-edit (an emptied number, a port past u16, a
/// typed tag id) to a value the one rule owning it refuses, so that rule's sentence shows. Returns
/// the tag keys that are no u32, per surface: dropped, and named by the Tag36h11 sentence.
fn make_readable(v: &mut Value) -> Vec<(usize, Vec<String>)> {
    let mut dropped = Vec::new();
    let Some(obj) = v.as_object_mut() else { return dropped };
    if let Some(port) = obj.get_mut("bcast_port") {
        if port.as_u64().is_none_or(|p| p > u64::from(u16::MAX)) {
            *port = 0.into();
        }
    }
    let Some(surfaces) = obj.get_mut("surfaces").and_then(Value::as_array_mut) else { return dropped };
    for (i, s) in surfaces.iter_mut().enumerate() {
        let Some(s) = s.as_object_mut() else { continue };
        for key in ["width_mm", "height_mm"] {
            if let Some(x) = s.get_mut(key).filter(|x| !x.is_number()) {
                *x = 0.0.into();
            }
        }
        if let Some(tags) = s.get_mut("tag_layouts").and_then(Value::as_object_mut) {
            let bad: Vec<String> = tags.keys().filter(|k| k.parse::<u32>().is_err()).cloned().collect();
            for k in &bad {
                tags.remove(k);
            }
            if !bad.is_empty() {
                dropped.push((i, bad));
            }
        }
    }
    dropped
}

/// The field of a draft that still does not read: detection settings, one surface, else the profile.
fn unreadable(v: &Value, e: &serde_json::Error) -> Vec<ProfileProblem> {
    // The draft's detection settings on a profile that reads otherwise.
    let mut probe = serde_json::to_value(StudyProfile::default()).unwrap_or(Value::Null);
    probe["detection_config"] = v.get("detection_config").cloned().unwrap_or(Value::Null);
    if let Err(d) = serde_json::from_value::<StudyProfile>(probe) {
        let sentence = format!("Every detection setting needs a value ({d}).");
        return vec![problem(ProfileField::Detection, None, sentence)];
    }
    for (i, s) in v.get("surfaces").and_then(Value::as_array).into_iter().flatten().enumerate() {
        if let Err(e) = serde_json::from_value::<Surface>(s.clone()) {
            let name = s.get("name").and_then(Value::as_str).unwrap_or("");
            let sentence = format!("{}: this surface could not be read ({e}).", surface_label(name, i));
            return vec![problem(ProfileField::Surfaces, Some(i), sentence)];
        }
    }
    vec![problem(ProfileField::Surfaces, None, format!("This is not a GazeDeck study profile: {e}."))]
}

fn advice(s: &Surface) -> SurfaceAdvice {
    if !s.has_valid_size() {
        return SurfaceAdvice::default();
    }
    let pair = s.closest_target_pair().map(|(_, _, d)| d);
    SurfaceAdvice {
        targets_on_tags: s.targets_on_tags().into_iter().map(|(label, tag_id)| TargetOnTag { label, tag_id }).collect(),
        quiet_short: s
            .tags_without_quiet_zone()
            .into_iter()
            .map(|(tag_id, short_mm)| QuietZoneShort { tag_id, short_mm })
            .collect(),
        closest_pair_mm: pair,
        reach_mm: pair.map(max_viewing_distance_mm),
    }
}

fn limits() -> ProfileLimits {
    let n = |x: usize| u32::try_from(x).unwrap_or(u32::MAX);
    ProfileLimits {
        max_surfaces: n(MAX_SURFACES),
        min_tags: n(MIN_TAG_LAYOUTS),
        max_tag_id: TAG36H11_CODES - 1,
        max_targets: n(MAX_VALIDATION_TARGETS),
        min_port: MIN_BCAST_PORT,
        max_port: u16::MAX,
    }
}

#[cfg(test)]
#[path = "profile_check_tests.rs"]
mod tests;
