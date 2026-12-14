//! The offline DTO samples, compiled into the CLI's tests. A file of its
//! own, not an inline module: `#[path]` inside an inline module resolves
//! through a `dto_samples/` directory that does not exist, which Linux
//! refuses (Windows resolves `..` as text).
#[path = "../../offline/dto_samples/catalogue.rs"]
pub(crate) mod catalogue;
#[path = "../../offline/dto_samples/episode_inputs.rs"]
mod episode_inputs;
#[path = "../../offline/dto_samples/report_inputs.rs"]
mod report_inputs;
use super::test_recording;
