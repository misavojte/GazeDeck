//! What the operator authored, kept as JSON under the app data dir: study profiles (with surfaces),
//! settings. Out: `StudyProfile`, `AppSettings`. A recording's own record of its
//! configuration is `recording_format`, a contract not a store.

mod config_error;
pub mod settings;
pub mod study_profile;

pub use config_error::ConfigError;
pub use settings::APP_NAME;
pub use study_profile::StudyProfile;
