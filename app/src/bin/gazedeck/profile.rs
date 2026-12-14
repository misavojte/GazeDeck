//! `gazedeck profile restore <recording dir>`: rebuild the study profile from a recording's own files.
//! `gazedeck profile check <file|->`: every rule a new profile breaks, as the editor shows them.
//! `gazedeck profile import <file>`: a profile file from another computer, keeping its id; never remembered.
//! `gazedeck profile export <id>`: the profile to `<config>/profile-exports/`.

use std::path::PathBuf;

use super::*;
use super::stdout_queue::*;

pub(crate) async fn cmd_profile(args: &[String]) -> Outcome {
    let gazedeck = || GazeDeck::new(gazedeck_app::null_sink());
    run_profile(gazedeck, args, &mut emit).await
}

/// `cmd_profile` on the GazeDeck `open` gives (the CLI's own config dir; a test's temp dir),
/// each line to `emit`.
pub(crate) async fn run_profile(
    open: impl FnOnce() -> GazeDeck,
    args: &[String],
    emit: &mut impl FnMut(&serde_json::Value),
) -> Outcome {
    match args {
        // Never `open`: a check reads no config dir.
        [sub, file] if sub == "check" => check_profile(file, emit),
        [sub, ..] if sub == "check" => Err(Failure::Usage("profile check needs one file, or - for stdin".into())),
        [sub, dir] if sub == "restore" => restore_profile(&open(), PathBuf::from(dir), emit).await,
        [sub, ..] if sub == "restore" => Err(Failure::Usage("profile restore needs one recording directory".into())),
        [sub, file] if sub == "import" => import_profile(&open(), file, emit).await,
        [sub, ..] if sub == "import" => Err(Failure::Usage("profile import needs one profile file".into())),
        [sub, id] if sub == "export" => export_profile(&open(), id, emit).await,
        [sub, ..] if sub == "export" => Err(Failure::Usage("profile export needs one profile id".into())),
        _ => Err(Failure::Usage(
            "profile needs a subcommand: restore <recording dir>, check <file>, import <file>, export <id>".into(),
        )),
    }
}

/// Emit `{profile_check}` for the draft in `file` (`-` = stdin); exit 1 with the first sentence when
/// it lists a problem, or one sentence when the file does not read.
fn check_profile(file: &str, emit: &mut impl FnMut(&serde_json::Value)) -> Outcome {
    // Synchronous: a tokio stdin read would hold the runtime's end.
    let text = if file == "-" {
        std::io::read_to_string(std::io::stdin()).map_err(|e| format!("cannot read the draft from stdin: {e}"))?
    } else {
        read_file(file)?
    };
    let text = without_bom(&text);
    let check = gazedeck_app::profile_check::check_profile(text);
    emit(&crate::protocol::profile_check_line(&check));
    match check.problems.first() {
        Some(p) => Err(Failure::Failed(p.sentence.clone())),
        None => Ok(()),
    }
}

/// Restore the profile `dir` names and emit `{profile: {id, name}, restored_from, warning}`.
/// Never remembered (as `--profile`). A refusal is an exit-1 failure with its sentence; nothing is written.
async fn restore_profile(
    gazedeck: &GazeDeck,
    dir: PathBuf,
    emit: &mut impl FnMut(&serde_json::Value),
) -> Outcome {
    let restored_from = dir.display().to_string();
    let choice = gazedeck.restore_profile_for_run(dir).await?;
    emit(&crate::protocol::restored_line(&choice, &restored_from));
    Ok(())
}

/// Import the profile in `file` and emit `{profile: {id, name}, imported_from, warning}`.
/// Never remembered (as restore). A refusal is an exit-1 failure with its sentence; nothing is written.
async fn import_profile(gazedeck: &GazeDeck, file: &str, emit: &mut impl FnMut(&serde_json::Value)) -> Outcome {
    let text = read_file(file)?;
    let choice = gazedeck.import_profile_for_run(without_bom(&text)).await?;
    emit(&crate::protocol::imported_line(&choice, file));
    Ok(())
}

/// Export the profile `id` and emit `{profile: {id, name}, path}`; an unknown id exits 1, nothing written.
async fn export_profile(gazedeck: &GazeDeck, id: &str, emit: &mut impl FnMut(&serde_json::Value)) -> Outcome {
    let (profile, path) = gazedeck.export_profile(id).await?;
    emit(&crate::protocol::exported_line(&profile.id, &profile.name, &path.display().to_string()));
    Ok(())
}

// Synchronous: as the stdin read, nothing else runs meanwhile.
fn read_file(file: &str) -> Result<String, String> {
    std::fs::read_to_string(file).map_err(|e| format!("cannot read {file}: {e}"))
}

/// PowerShell 5's `Out-File -Encoding utf8` writes a BOM; JSON parsers refuse it at column 1.
fn without_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}
