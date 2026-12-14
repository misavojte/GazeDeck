#![cfg(test)]
//! Generates the GUI's three committed TypeScript files from Rust and fails
//! when one is stale. Test-only: nothing here ships.
//!
//! - `roots`: the one command list collected with `collect_commands`, plus the event payload types.
//! - `command_wrappers`: `app/lib/api.ts`, one wrapper per command; `AppCommandMap` in types.ts.
//! - `event_map`: `AppEventMap` and the per-variant payload samples.
//! - `types_ts`: `app/lib/types.ts`.
//! - `wire_samples`: `ui-review/wire-samples.ts`.
//! - `blanks`: `ui-review/wire-blanks.ts`, every type at its zero value for fixtures to spread.
//! - `session_samples`: the app's DTO samples, which `ui-review/session-samples.ts` reads, for the key checks.
//! - `staleness`: the bless command and the "is current" tests.
//! - `key_checks`: declared keys against emitted keys, wrapper keys against Tauri's rule.

mod blanks;
mod command_wrappers;
mod event_map;
mod key_checks;
mod roots;
mod session_samples;
mod staleness;
mod types_ts;
mod wire_samples;
