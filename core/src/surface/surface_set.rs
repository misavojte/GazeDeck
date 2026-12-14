//! `SurfaceSet`: every plane a study projects onto, and the cross-plane rules: tag ids never
//! repeat, exactly one surface carries validation targets, names are unique. A surface is named by
//! its `u8` index (rows, overlay, pose rings, wire records, hello); profiles are locked at creation
//! so the index is stable for a profile's life; across profiles the stable handle is the name.

use serde::{Deserialize, Serialize};

use super::{Surface, SurfaceError};

/// Each surface costs a solve per frame and a projection per gaze sample.
pub const MAX_SURFACES: usize = 8;

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct SurfaceSet(Vec<Surface>);

impl SurfaceSet {
    #[must_use]
    pub fn single(surface: Surface) -> Self {
        Self(vec![surface])
    }

    #[must_use]
    pub fn new(surfaces: Vec<Surface>) -> Self {
        Self(surfaces)
    }

    #[must_use]
    pub fn as_slice(&self) -> &[Surface] {
        &self.0
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[must_use]
    pub fn get(&self, index: u8) -> Option<&Surface> {
        self.0.get(usize::from(index))
    }

    pub fn iter(&self) -> impl Iterator<Item = (u8, &Surface)> {
        #[allow(clippy::cast_possible_truncation)]
        self.0.iter().enumerate().map(|(i, s)| (i as u8, s))
    }

    /// The surface carrying the validation targets: exactly one once validated; an unvalidated set
    /// answers with the first that has any.
    #[must_use]
    pub fn validation_surface(&self) -> Option<(u8, &Surface)> {
        self.iter().find(|(_, s)| !s.validation_targets.is_empty())
    }

    pub fn validate(&self) -> Result<(), SurfaceSetError> {
        self.validate_with(true)
    }

    /// The first of [`Self::problems`]; with `targets` false (`StudyProfile::validation_enabled`
    /// off) validation targets are not checked: none required, kept ones may be invalid.
    pub fn validate_with(&self, targets: bool) -> Result<(), SurfaceSetError> {
        self.problems(targets).into_iter().next().map_or(Ok(()), Err)
    }

    /// Every rule the set breaks, in rule order: the editor shows each on its surface.
    #[must_use]
    pub fn problems(&self, targets: bool) -> Vec<SurfaceSetError> {
        let mut out = Vec::new();
        if self.0.is_empty() {
            out.push(SurfaceSetError::Empty);
            return out;
        }
        if self.0.len() > MAX_SURFACES {
            out.push(SurfaceSetError::TooMany { count: self.0.len(), max: MAX_SURFACES });
        }
        for (index, s) in self.0.iter().enumerate() {
            if s.name.trim().is_empty() {
                out.push(SurfaceSetError::EmptyName { index });
            }
            out.extend(s.problems(targets).into_iter().map(|source| SurfaceSetError::Surface {
                index,
                name: s.name.clone(),
                source,
            }));
        }
        for (i, a) in self.0.iter().enumerate() {
            for (j, b) in self.0.iter().enumerate().skip(i + 1) {
                // Untrimmed: a saved profile with " A" and "A" keeps loading.
                if a.name == b.name && !a.name.trim().is_empty() {
                    out.push(SurfaceSetError::DuplicateName { name: a.name.clone() });
                }
                let mut shared: Vec<u32> =
                    a.tag_layouts.keys().filter(|id| b.tag_layouts.contains_key(id)).copied().collect();
                shared.sort_unstable();
                out.extend(shared.into_iter().map(|tag_id| SurfaceSetError::SharedTag {
                    tag_id,
                    a: label(&a.name, i),
                    b: label(&b.name, j),
                    index: j,
                }));
            }
        }
        if !targets {
            return out;
        }
        let mut with_targets = self.0.iter().enumerate().filter(|(_, s)| !s.validation_targets.is_empty());
        match (with_targets.next(), with_targets.next()) {
            (None, _) => out.push(SurfaceSetError::NoValidationSurface),
            (Some(_), None) => {}
            (Some((i, a)), Some((j, b))) => out.push(SurfaceSetError::TwoValidationSurfaces {
                a: label(&a.name, i),
                b: label(&b.name, j),
                index: j,
            }),
        }
        out
    }
}

/// What the operator reads for surface `index`: its name, or "Surface 2" while unnamed.
#[must_use]
pub fn label(name: &str, index: usize) -> String {
    match name.trim() {
        "" => format!("Surface {}", index + 1),
        n => n.to_string(),
    }
}

impl From<Surface> for SurfaceSet {
    fn from(surface: Surface) -> Self {
        Self::single(surface)
    }
}

/// Why a [`SurfaceSet`] failed [`SurfaceSet::validate`]; shown verbatim in the profile editor, so
/// messages name the surface to fix. `index` = 0-based surface the editor shows it on (for a pair,
/// the later).
#[derive(Debug, thiserror::Error)]
pub enum SurfaceSetError {
    #[error("A study needs at least one surface.")]
    Empty,
    #[error("A study has {count} surfaces; the most is {max}.")]
    TooMany { count: usize, max: usize },
    #[error("Surface {} needs a name.", .index + 1)]
    EmptyName { index: usize },
    #[error("Two surfaces are both called \"{name}\".")]
    DuplicateName { name: String },
    #[error("{}: {source}", label(.name, *.index))]
    Surface { index: usize, name: String, source: SurfaceError },
    #[error(
        "Tag {tag_id} is on both \"{a}\" and \"{b}\". Each printed tag may belong to one surface only, \
         or the camera cannot tell which surface it is looking at."
    )]
    SharedTag { tag_id: u32, a: String, b: String, index: usize },
    #[error("Choose one surface to validate on and give it validation targets.")]
    NoValidationSurface,
    #[error("Validation runs on one surface only, but \"{a}\" and \"{b}\" both have targets.")]
    TwoValidationSurfaces { a: String, b: String, index: usize },
}

impl From<SurfaceSetError> for String {
    fn from(e: SurfaceSetError) -> Self {
        e.to_string()
    }
}
