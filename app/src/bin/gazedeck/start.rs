//! `gazedeck start check <file|->`: whether a session may start, as the app decides it for the GUI.

use super::*;

pub(crate) fn cmd_start(args: &[String], emit: &mut impl FnMut(&serde_json::Value)) -> Outcome {
    match args {
        [sub, file] if sub == "check" => check_start(file, emit),
        _ => Err(Failure::Usage("start needs a subcommand: check <file>, or - for stdin".into())),
    }
}

/// Emit `{start_check}` for the start facts in `file` (`-` = stdin); exit 1 with the app's refusal when a check blocks, 2 when the facts do not parse.
fn check_start(file: &str, emit: &mut impl FnMut(&serde_json::Value)) -> Outcome {
    // Synchronous: a tokio stdin read would hold the runtime's end.
    let text = if file == "-" {
        std::io::read_to_string(std::io::stdin()).map_err(|e| format!("cannot read the start facts from stdin: {e}"))?
    } else {
        std::fs::read_to_string(file).map_err(|e| format!("cannot read {file}: {e}"))?
    };
    let facts: gazedeck_app::start_check::StartFacts =
        serde_json::from_str(&text).map_err(|e| Failure::Usage(format!("the start facts do not parse: {e}")))?;
    let readiness = gazedeck_app::start_check::check_start(&facts);
    emit(&crate::protocol::start_check_line(&readiness));
    readiness.refusal().map_or(Ok(()), |r| Err(Failure::Failed(r)))
}

#[cfg(test)]
#[path = "start_tests.rs"]
mod tests;
