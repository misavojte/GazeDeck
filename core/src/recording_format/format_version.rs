//! `FormatVersion`: a recording's `schema_version` as numbers, and the gate every reader runs
//! before trusting the manifest. It reads exactly [`FormatVersion::CURRENT`] (alpha): any other
//! format, older or newer, is refused with one sentence. Replay tools have their
//! own gate, [`FormatVersion::check_manifest_for_replay`], that also reads same-keys formats.

use std::fmt;

use super::version::{FORMAT_VERSION, SAME_ROW_KEYS_AS_CURRENT};

/// `major.minor`, ordered by major then minor (5.10 is newer than 5.9; a string compare disagrees).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FormatVersion {
    pub major: u32,
    pub minor: u32,
}

/// Why a recording is not read: one sentence naming its format and the one this build reads.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FormatRefusal {
    #[error("This recording's manifest has no schema_version, so its format is unknown and this build (format {current} only) does not read it.", current = FormatVersion::CURRENT)]
    Missing,
    #[error("This recording's schema_version \"{0}\" is not a format version (major.minor), so this build (format {current} only) does not read it.", current = FormatVersion::CURRENT)]
    Unparseable(String),
    #[error("This recording is in format {0} and this build reads only format {current}: GazeDeck is alpha and reads no other format.", current = FormatVersion::CURRENT)]
    NotCurrent(FormatVersion),
}

impl FormatVersion {
    /// [`FORMAT_VERSION`] parsed at compile time, so the string stays the one literal.
    pub const CURRENT: Self = Self::parse_const(FORMAT_VERSION);

    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (major, minor) = text.split_once('.')?;
        let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
        if !digits(major) || !digits(minor) {
            return None;
        }
        Some(Self { major: major.parse().ok()?, minor: minor.parse().ok()? })
    }

    /// A malformed [`FORMAT_VERSION`] fails the build.
    const fn parse_const(text: &str) -> Self {
        let bytes = text.as_bytes();
        let (mut major, mut minor, mut seen_dot, mut i) = (0u32, 0u32, false, 0);
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'.' {
                assert!(!seen_dot, "FORMAT_VERSION has two dots");
                seen_dot = true;
            } else {
                assert!(b.is_ascii_digit(), "FORMAT_VERSION is not major.minor");
                let d = (b - b'0') as u32;
                if seen_dot {
                    minor = minor * 10 + d;
                } else {
                    major = major * 10 + d;
                }
            }
            i += 1;
        }
        assert!(seen_dot, "FORMAT_VERSION has no minor");
        Self { major, minor }
    }

    /// Whether a recording whose manifest states `schema_version` is read: only [`Self::CURRENT`].
    ///
    /// # Errors
    ///
    /// No version, not `major.minor`, or any version but [`Self::CURRENT`].
    pub fn check(schema_version: Option<&str>) -> Result<Self, FormatRefusal> {
        Self::parse_schema(schema_version)?.current()
    }

    /// The test-only next major, as a newer build would stamp it.
    #[cfg(any(test, feature = "test-hooks"))]
    #[must_use]
    pub const fn next_major() -> Self {
        Self { major: Self::CURRENT.major + 1, minor: 0 }
    }

    fn parse_schema(schema_version: Option<&str>) -> Result<Self, FormatRefusal> {
        let text = schema_version.ok_or(FormatRefusal::Missing)?;
        Self::parse(text).ok_or_else(|| FormatRefusal::Unparseable(text.to_string()))
    }

    fn current(self) -> Result<Self, FormatRefusal> {
        if self == Self::CURRENT { Ok(self) } else { Err(FormatRefusal::NotCurrent(self)) }
    }

    /// Current, or a format whose keys equal the current one's ([`SAME_ROW_KEYS_AS_CURRENT`]).
    fn replayable(self) -> bool {
        self == Self::CURRENT || SAME_ROW_KEYS_AS_CURRENT.iter().any(|v| Self::parse(v) == Some(self))
    }

    /// [`Self::check`] on a manifest's `schema_version`: absent or null is Missing, a non-string is Unparseable.
    ///
    /// # Errors
    ///
    /// As [`Self::check`].
    pub fn check_manifest(manifest: &serde_json::Value) -> Result<Self, FormatRefusal> {
        Self::schema_of(manifest)?.current()
    }

    /// The bench replay gate: as [`Self::check_manifest`], but a same-keys format also reads
    /// (its rows parse; its recorded meaning may differ, the bench re-runs the rules). Refusal
    /// keeps the [`FormatRefusal::NotCurrent`] sentence.
    ///
    /// # Errors
    ///
    /// No version, not `major.minor`, or neither current nor same-keys.
    pub fn check_manifest_for_replay(manifest: &serde_json::Value) -> Result<Self, FormatRefusal> {
        let version = Self::schema_of(manifest)?;
        if version.replayable() { Ok(version) } else { Err(FormatRefusal::NotCurrent(version)) }
    }

    fn schema_of(manifest: &serde_json::Value) -> Result<Self, FormatRefusal> {
        match manifest.get("schema_version") {
            None | Some(serde_json::Value::Null) => Self::parse_schema(None),
            Some(serde_json::Value::String(s)) => Self::parse_schema(Some(s)),
            Some(other) => Err(FormatRefusal::Unparseable(other.to_string())),
        }
    }
}

impl fmt::Display for FormatVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_parses_the_written_literal() {
        assert_eq!(FormatVersion::parse(FORMAT_VERSION), Some(FormatVersion::CURRENT));
        assert_eq!(FormatVersion::CURRENT.to_string(), FORMAT_VERSION);
    }

    #[test]
    fn minors_order_as_numbers() {
        assert!(FormatVersion::parse("5.10") > FormatVersion::parse("5.9"));
        assert!(FormatVersion::parse("6.0") > FormatVersion::parse("5.99"));
    }

    #[test]
    fn only_the_current_format_reads() {
        assert_eq!(FormatVersion::check(Some(FORMAT_VERSION)), Ok(FormatVersion::CURRENT));
        let older = FormatVersion { major: FormatVersion::CURRENT.major - 1, ..FormatVersion::CURRENT };
        let newer = FormatVersion { minor: FormatVersion::CURRENT.minor + 1, ..FormatVersion::CURRENT };
        let next_major = FormatVersion::next_major();
        for v in [older, newer, next_major, FormatVersion { major: 4, minor: 12 }] {
            let refusal = FormatVersion::check(Some(&v.to_string())).unwrap_err();
            assert_eq!(refusal, FormatRefusal::NotCurrent(v));
            let sentence = refusal.to_string();
            assert!(sentence.contains(&v.to_string()) && sentence.contains(FORMAT_VERSION), "{sentence}");
        }
        assert_eq!(FormatVersion::check(None), Err(FormatRefusal::Missing));
    }

    #[test]
    fn check_manifest_refuses_missing_null_and_non_string_versions() {
        use serde_json::json;
        assert_eq!(FormatVersion::check_manifest(&json!({})), Err(FormatRefusal::Missing));
        assert_eq!(FormatVersion::check_manifest(&json!({ "schema_version": null })), Err(FormatRefusal::Missing));
        assert_eq!(
            FormatVersion::check_manifest(&json!({ "schema_version": 7.1 })),
            Err(FormatRefusal::Unparseable("7.1".into()))
        );
        assert_eq!(FormatVersion::check_manifest(&json!({ "schema_version": FORMAT_VERSION })), Ok(FormatVersion::CURRENT));
        assert_eq!(FormatVersion::check_manifest_for_replay(&json!({})), Err(FormatRefusal::Missing));
        assert_eq!(
            FormatVersion::check_manifest_for_replay(&json!({ "schema_version": 7.1 })),
            Err(FormatRefusal::Unparseable("7.1".into()))
        );
    }

    /// A same-keys format (meaning-only major) replays in the bench, no reader reads it; any other is refused by both.
    #[test]
    fn a_same_keys_format_replays_but_is_still_not_read() {
        use serde_json::json;
        let replay = |v: &str| FormatVersion::check_manifest_for_replay(&json!({ "schema_version": v }));
        assert_eq!(replay(FORMAT_VERSION), Ok(FormatVersion::CURRENT));
        for v in SAME_ROW_KEYS_AS_CURRENT {
            let same = FormatVersion::parse(v).unwrap();
            assert_eq!(replay(v), Ok(same));
            assert_eq!(FormatVersion::check(Some(v)), Err(FormatRefusal::NotCurrent(same)));
            assert_eq!(FormatVersion::check_manifest(&json!({ "schema_version": v })), Err(FormatRefusal::NotCurrent(same)));
        }
        let newer_minor = FormatVersion { minor: FormatVersion::CURRENT.minor + 1, ..FormatVersion::CURRENT };
        let older = FormatVersion { major: 0, minor: 9 };
        for v in [older, newer_minor, FormatVersion::next_major()] {
            let refusal = replay(&v.to_string()).unwrap_err();
            assert_eq!(refusal, FormatRefusal::NotCurrent(v));
            assert!(refusal.to_string().contains(&v.to_string()), "{refusal}");
        }
    }

    #[test]
    fn only_major_dot_minor_parses() {
        for bad in ["", "5", "5.", ".9", "5.x", "abc", " 5.9", "5.9 ", "+5.9", "5.9.1", "5.-1"] {
            assert_eq!(FormatVersion::parse(bad), None, "{bad:?}");
        }
        assert_eq!(FormatVersion::parse("4.12"), Some(FormatVersion { major: 4, minor: 12 }));
    }
}
