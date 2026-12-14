//! Test-time generators for the client contract, shared by `gazedeck-app` (CLI stdout) and
//! `gazedeck-gui` (types.ts, api.ts, ui-review samples). A dev-dependency only: nothing here
//! reaches a shipped binary.
//!
//! - `golden`: committed generated file vs its fresh render; bless writes, a plain run fails.
//! - `wire_shape`: numbers as `number`, no serde `default`, no `Result` type.
//! - `blank`: the serialised value of any `specta::Type` with every field at its zero value.
//! - `overlay`: a sample = blank + the fields that matter; an unknown key panics.
//! - `typescript`: one flat TypeScript file of named types, serde-shaped.

mod blank;
mod golden;
mod overlay;
mod typescript;
mod wire_shape;

pub use blank::{blank, blank_of, blanks, serialised, type_name_of};
pub use golden::{check_current, normalise};
pub use overlay::overlay;
pub use typescript::render_types;
pub use wire_shape::{walk_numbers, wire_shape};
