//! The on-disk contract of a recording: one serde struct per row type (writer and reader both; `row_fields` reads its keys), one constant per file name, the
//! manifest's inputs, the format version. Data definitions only; `recording/` writes them,
//! `analysis/` and `tools/` Python read them (readers and writers share only this).
//! Changing anything here changes the format: bump `FORMAT_VERSION` (`version.rs`), same commit.

mod atomic_write;
mod build_commit;
mod device_type;
mod files;
mod footer_file;
mod format_version;
mod manifest;
mod manifest_file;
mod row_stream;
mod rows;
mod version;

pub use atomic_write::{write_atomically, write_atomically_dated};
pub(crate) use atomic_write::sync_to_disk;
pub use build_commit::{build_commit, build_commit_source, commit_for, BuildCommitSource};
pub use device_type::DeviceType;
pub use files::*;
pub use footer_file::{FooterFile, FooterTimeEcho, FooterTimeEchoSample, GazePayloadBytes};
pub use format_version::{FormatRefusal, FormatVersion};
pub use manifest::*;
pub use manifest_file::{ManifestFile, ManifestFileError};
pub use row_stream::{read_jsonl_zst, read_jsonl_zst_where, RowStreamError};
pub use rows::*;
pub use version::{FORMAT_VERSION, SAME_ROW_KEYS_AS_CURRENT};
