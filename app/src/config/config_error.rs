//! `ConfigError`: settings, profiles, surface JSON. An operator-facing sentence; nothing branches on it.

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },

    #[error("{context}: {source}")]
    Json {
        context: String,
        #[source]
        source: serde_json::Error,
    },

    #[error(transparent)]
    InvalidSurface(#[from] gazedeck_core::surface::SurfaceError),
}

impl ConfigError {
    /// `map_err` shorthand: `.map_err(ConfigError::io("writing settings.json"))`.
    pub(super) fn io(context: impl Into<String>) -> impl FnOnce(std::io::Error) -> Self {
        move |source| Self::Io { context: context.into(), source }
    }

    /// `map_err` shorthand for serde_json.
    pub(super) fn json(context: impl Into<String>) -> impl FnOnce(serde_json::Error) -> Self {
        move |source| Self::Json { context: context.into(), source }
    }
}

impl From<ConfigError> for String {
    fn from(e: ConfigError) -> Self {
        e.to_string()
    }
}
