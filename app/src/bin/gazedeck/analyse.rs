//! `gazedeck analyse`: fixations and delivery over finished recordings, one JSON row each.

use std::path::PathBuf;
use super::*;
use super::stdout_queue::*;
use crate::protocol::{analysis_part, analysis_row};

/// `analyse <dir>... [--fixations] [--delivery]`, or `analyse --profile <id|name> ...`.
pub(crate) struct AnalyseOptions {
    pub dirs: Vec<PathBuf>,
    /// The study whose recordings are analysed, instead of `dirs`.
    pub profile: Option<String>,
    pub fixations: bool,
    pub delivery: bool,
}

pub(crate) fn parse_analyse_options(args: &[String]) -> Result<AnalyseOptions, Failure> {
    let mut opts = AnalyseOptions { dirs: Vec::new(), profile: None, fixations: false, delivery: false };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--fixations" => opts.fixations = true,
            "--delivery" => opts.delivery = true,
            "--profile" => opts.profile = Some(profile_value(it.next())?),
            other if other.starts_with("--") => {
                return Err(Failure::Usage(format!("unknown option for analyse: {other}")))
            }
            path => opts.dirs.push(PathBuf::from(path)),
        }
    }
    study_or_folders("analyse", &opts.dirs, opts.profile.as_ref())?;
    // Neither flag means both (what a CI job wants).
    if !opts.fixations && !opts.delivery {
        opts.fixations = true;
        opts.delivery = true;
    }
    Ok(opts)
}

/// `--profile`'s value: a following `--flag` is a missing value, never a profile name.
pub(crate) fn profile_value(next: Option<&String>) -> Result<String, Failure> {
    match next {
        Some(v) if !v.starts_with("--") => Ok(v.clone()),
        _ => Err(Failure::Usage("--profile needs an id or name".into())),
    }
}

/// Exactly one of `--profile` and folder arguments.
pub(crate) fn study_or_folders(command: &str, dirs: &[PathBuf], profile: Option<&String>) -> Result<(), Failure> {
    match (dirs.is_empty(), profile) {
        (false, Some(_)) => Err(Failure::Usage("pass --profile or session folders, not both".into())),
        (true, None) => Err(Failure::Usage(format!("{command} needs at least one session directory, or --profile <id|name>"))),
        _ => Ok(()),
    }
}

/// `dirs`, or the recordings of the study `profile` names that `sel` keeps (the app's selection, as the GUI's rows).
pub(crate) async fn study_dirs(gazedeck: &GazeDeck, dirs: Vec<PathBuf>, profile: Option<String>, sel: gazedeck_app::offline::StudySelection) -> Result<Vec<PathBuf>, Failure> {
    match profile {
        Some(wanted) => Ok(gazedeck.study_recordings(wanted, sel).await?),
        None => Ok(dirs),
    }
}

pub(crate) async fn cmd_analyse(args: &[String]) -> Outcome {
    let opts = parse_analyse_options(args)?;
    // Thresholds come from the recording's own profile, never flags: a command-line threshold would make a run
    // unreproducible from the session alone. Through `GazeDeck` as the GUI does, so a profile missing here is a row error, not a reference run. A device log is a line, as `record` prints events.
    let sink: gazedeck_app::EventSink = std::sync::Arc::new(|event: gazedeck_app::AppEvent| {
        if matches!(event, gazedeck_app::AppEvent::DeviceLog { .. }) {
            emit(&crate::protocol::event_line(&event));
        }
    });
    let gazedeck = GazeDeck::new(sink);
    run_analyse(&gazedeck, opts, &mut emit).await
}

/// `opts` on `gazedeck`: the study's recordings (`--profile`) or the folders given, through [`analyse_sessions`].
pub(crate) async fn run_analyse(gazedeck: &GazeDeck, opts: AnalyseOptions, emit: &mut impl FnMut(&serde_json::Value)) -> Outcome {
    let dirs = study_dirs(gazedeck, opts.dirs, opts.profile, gazedeck_app::offline::StudySelection::Analyse).await?;
    analyse_sessions(gazedeck, dirs, (opts.fixations, opts.delivery), emit).await
}

/// Run the wanted analyses `(fixations, delivery)` over every dir, one line each to `out`; a
/// refused session is a line with its error and the next still runs.
pub(crate) async fn analyse_sessions(
    gazedeck: &GazeDeck,
    dirs: Vec<PathBuf>,
    (want_fixations, want_delivery): (bool, bool),
    emit: &mut impl FnMut(&serde_json::Value),
) -> Outcome {
    let mut failed = 0usize;
    let reached = dirs.clone();
    for dir in dirs {
        let path = dir.display().to_string();
        let mut fixations = None;
        if want_fixations {
            let r = gazedeck.compute_session_fixations(dir.clone()).await;
            failed += usize::from(r.is_err());
            fixations = Some(analysis_part(&r));
        }
        let mut delivery = None;
        if want_delivery {
            let r = gazedeck.compute_session_delivery(dir).await;
            failed += usize::from(r.is_err());
            delivery = Some(analysis_part(&r));
        }
        emit(&analysis_row("session", &path, fixations, delivery));
    }
    if want_fixations {
        let compared = gazedeck.name_shared_participants(reached).await;
        if let Some(sentence) = compared.shared {
            emit(&crate::protocol::shared_participants_line(&sentence));
        }
        if let Some(sentence) = compared.not_compared {
            emit(&crate::protocol::participants_not_compared_line(&sentence));
        }
    }

    // Every session is attempted before anything fails: a CI job learns every problem in one run.
    if failed > 0 {
        return Err(Failure::Failed(format!("{failed} analysis run(s) failed; see the rows above")));
    }
    Ok(())
}

/// One recording the app's run computed: the `analyse` row with `analysed` for `session`.
pub(crate) fn analysed_row(r: &gazedeck_app::offline::AnalysedRecording) -> serde_json::Value {
    let fixations = r.fixations.as_ref().map(analysis_part);
    let delivery = r.delivery.as_ref().map(analysis_part);
    analysis_row("analysed", &r.path.display().to_string(), fixations, delivery)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gazedeck_app::offline;

    fn summary(inside: Option<usize>) -> offline::FixationsRunSummary {
        offline::FixationsRunSummary {
            csv_path: "fixations.csv".into(),
            samples_csv: "fixation_samples.csv".into(),
            report_path: "fixations.report.json".into(),
            n_rows: 10,
            n_fixations: 7,
            n_fixations_inside: inside,
            stimuli: vec!["Session".into()],
            is_reference: true,
            analysis_revision: gazedeck_analysis::provenance::FIXATIONS_REVISION,
            build_commit: gazedeck_analysis::provenance::build_commit(),
            set_aside_revision: None,
        }
    }

    /// Total and inside count; an unknown inside count is null, never a number.
    #[test]
    fn the_analyse_row_carries_the_total_and_the_inside_count() {
        let row = analysis_part(&Ok::<_, String>(summary(Some(5))));
        assert_eq!((row["n_fixations"].as_u64(), row["n_fixations_inside"].as_u64()), (Some(7), Some(5)));
        let unknown = analysis_part(&Ok::<_, String>(summary(None)));
        assert!(unknown.get("n_fixations_inside").is_some_and(serde_json::Value::is_null));
        assert_eq!(unknown["n_fixations"], 7);
        // Rules and build, null exactly when not recorded.
        assert_eq!(row["analysis_revision"], gazedeck_analysis::provenance::FIXATIONS_REVISION);
        match gazedeck_analysis::provenance::build_commit() {
            Some(c) => assert_eq!(row["build_commit"], c),
            None => assert!(row.get("build_commit").is_some_and(serde_json::Value::is_null)),
        }
    }

    /// Each object is the serialised summary: `csv` kept by serde rename, `report_path` added.
    #[test]
    fn analyse_objects_are_the_serialised_summaries() {
        let keys = |v: &serde_json::Value| {
            let mut k = v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
            k.sort();
            k
        };
        let s = summary(Some(3));
        let row = analysis_part(&Ok::<_, String>(s.clone()));
        assert_eq!(row, serde_json::to_value(&s).unwrap());
        assert_eq!(
            keys(&row),
            [
                "analysis_revision", "build_commit", "csv", "is_reference", "n_fixations", "n_fixations_inside",
                "n_rows", "report_path", "samples_csv", "set_aside_revision", "stimuli",
            ]
        );
        assert_eq!((row["csv"].as_str(), row["report_path"].as_str()), (Some("fixations.csv"), Some("fixations.report.json")));
        assert_eq!(row["samples_csv"].as_str(), Some("fixation_samples.csv"), "protocol 42");
        let d = offline::DeliveryRunSummary {
            csv_path: "delivery.csv".into(),
            report_path: "delivery.report.json".into(),
            n_devices: 1,
            n_consumers: 0,
            n_echoes: 2,
            analysis_revision: gazedeck_analysis::provenance::DELIVERY_REVISION,
            build_commit: None,
        };
        let row = analysis_part(&Ok::<_, String>(d.clone()));
        assert_eq!(row, serde_json::to_value(&d).unwrap());
        assert_eq!(
            keys(&row),
            ["analysis_revision", "build_commit", "csv", "n_consumers", "n_devices", "n_echoes", "report_path"]
        );
        assert_eq!(row["csv"], "delivery.csv");
    }

    /// The delivery object states rules and build; no commit gives null, never a missing key.
    #[test]
    fn the_analyse_delivery_object_carries_the_revision_and_the_build() {
        let summary = |build_commit| offline::DeliveryRunSummary {
            csv_path: "delivery.csv".into(),
            report_path: "delivery.report.json".into(),
            n_devices: 1,
            n_consumers: 0,
            n_echoes: 2,
            analysis_revision: gazedeck_analysis::provenance::DELIVERY_REVISION,
            build_commit,
        };
        let row = analysis_part(&Ok::<_, String>(summary(Some("7eb2a19bd051ab10fe105e50323815f794eab68d-dirty"))));
        assert_eq!(row["analysis_revision"], gazedeck_analysis::provenance::DELIVERY_REVISION);
        assert_eq!(row["build_commit"], "7eb2a19bd051ab10fe105e50323815f794eab68d-dirty");
        assert_eq!(row["n_echoes"], 2);
        let unrecorded = analysis_part(&Ok::<_, String>(summary(None)));
        assert!(unrecorded.get("build_commit").is_some_and(serde_json::Value::is_null));
    }

    fn save_profile(config_dir: &std::path::Path, p: &gazedeck_app::config::StudyProfile) {
        let dir = gazedeck_app::config::settings::profiles_dir(config_dir);
        gazedeck_app::config::study_profile::ProfileStore::at(dir).save(p).unwrap();
    }

    /// A crash seconds in (no gaze row, no footer): the `analyse` line carries the readable no-gaze sentence, no folder path.
    #[tokio::test]
    async fn analyse_line_names_no_gaze_crash() {
        let root = std::env::temp_dir().join(format!("gazedeck-cli-no-gaze-{}", uuid::Uuid::new_v4()));
        let config_dir = root.join("config");
        let p = crate::test_recording::plain_profile("A");
        save_profile(&config_dir, &p);
        let session = crate::test_recording::record(&root.join("sessions"), &p, 1);
        std::fs::remove_file(session.join(gazedeck_core::recording_format::FOOTER_FILE)).unwrap();
        // Writer killed before its first flush: no stream files at all.
        for dev in std::fs::read_dir(session.join("devices")).unwrap() {
            let dev = dev.unwrap().path();
            for f in [gazedeck_core::recording_format::GAZES_FILE, gazedeck_core::recording_format::POSES_FILE] {
                std::fs::remove_file(dev.join(f)).unwrap();
            }
        }
        let gazedeck = GazeDeck::at(config_dir, gazedeck_app::null_sink());
        let mut rows = Vec::new();
        let outcome = analyse_sessions(&gazedeck, vec![session.clone()], (true, false), &mut |r| rows.push(r.clone())).await;
        assert!(matches!(outcome, Err(Failure::Failed(_))), "exit 1");
        let err = rows[0]["fixations"]["error"].as_str().unwrap_or_else(|| panic!("{rows:?}"));
        assert!(err.starts_with("No gaze was recorded"), "{err}");
        assert!(!err.contains(&session.display().to_string()) && !err.contains("jsonl"), "{err}");
        std::fs::remove_dir_all(&root).ok();
    }

    /// Row thresholds are the recording's own profile's.
    #[tokio::test]
    async fn cli_analyse_uses_the_recordings_profile_thresholds() {
        let root = std::env::temp_dir().join(format!("gazedeck-cli-profile-{}", uuid::Uuid::new_v4()));
        let config_dir = root.join("config");
        let mut p = crate::test_recording::plain_profile("A");
        p.fixations.i2mc.min_dur_ms += 20.0;
        save_profile(&config_dir, &p);
        let session = crate::test_recording::record(&root.join("sessions"), &p, 1);
        let gazedeck = GazeDeck::at(config_dir, gazedeck_app::null_sink());
        let mut rows = Vec::new();
        let outcome = analyse_sessions(&gazedeck, vec![session], (true, false), &mut |r| rows.push(r.clone())).await;
        assert!(outcome.is_ok(), "{rows:?}");
        assert_eq!(rows[0]["fixations"]["is_reference"], false, "{rows:?}");
        std::fs::remove_dir_all(&root).ok();
    }

    /// A profile not on this machine: `fixations.error` naming its id, exit 1, never a reference run; delivery still runs.
    #[tokio::test]
    async fn cli_analyse_refuses_recording_without_local_profile() {
        let root = std::env::temp_dir().join(format!("gazedeck-cli-orphan-{}", uuid::Uuid::new_v4()));
        let p = crate::test_recording::plain_profile("Elsewhere");
        let session = crate::test_recording::record(&root.join("sessions"), &p, 1);
        let gazedeck = GazeDeck::at(root.join("config"), gazedeck_app::null_sink());
        let mut rows = Vec::new();
        let outcome = analyse_sessions(&gazedeck, vec![session.clone()], (true, true), &mut |r| rows.push(r.clone())).await;
        assert!(matches!(outcome, Err(Failure::Failed(_))), "exit 1");
        let err = rows[0]["fixations"]["error"].as_str().unwrap_or_else(|| panic!("{rows:?}"));
        assert!(err.contains(&p.id), "{err}");
        assert!(rows[0]["delivery"].get("error").is_none(), "{rows:?}");
        assert!(!session.join(gazedeck_analysis::FIXATIONS_CSV).exists());
        std::fs::remove_dir_all(&root).ok();
    }

    /// A gaze file corrupt mid-stream (a bad tail reads as a truncated recording): the row names it relative to the recording, never the folder the row already names.
    #[tokio::test]
    async fn cli_analyse_failure_names_the_file_not_the_folder() {
        let root = std::env::temp_dir().join(format!("gazedeck-cli-corrupt-{}", uuid::Uuid::new_v4()));
        let config_dir = root.join("config");
        let p = crate::test_recording::plain_profile("A");
        save_profile(&config_dir, &p);
        let session = crate::test_recording::record(&root.join("sessions"), &p, 1);
        for dev in std::fs::read_dir(session.join("devices")).unwrap() {
            let gazes = dev.unwrap().path().join(gazedeck_core::recording_format::GAZES_FILE);
            std::fs::write(&gazes, zstd::encode_all(&b"not json\nnot json\n"[..], 3).unwrap()).unwrap();
        }
        let gazedeck = GazeDeck::at(config_dir, gazedeck_app::null_sink());
        let mut rows = Vec::new();
        let outcome = analyse_sessions(&gazedeck, vec![session.clone()], (true, false), &mut |r| rows.push(r.clone())).await;
        assert!(matches!(outcome, Err(Failure::Failed(_))), "exit 1");
        let err = rows[0]["fixations"]["error"].as_str().unwrap_or_else(|| panic!("{rows:?}"));
        assert!(err.contains(gazedeck_core::recording_format::GAZES_FILE), "{err}");
        assert!(!err.contains(&session.display().to_string()), "{err}");
        std::fs::remove_dir_all(&root).ok();
    }

    /// A truncated manifest: the row says the manifest is unreadable (not "names no profile") and holds no folder.
    #[tokio::test]
    async fn cli_analyse_unreadable_manifest_names_no_folder() {
        let root = std::env::temp_dir().join(format!("gazedeck-cli-manifest-{}", uuid::Uuid::new_v4()));
        let config_dir = root.join("config");
        let p = crate::test_recording::plain_profile("A");
        save_profile(&config_dir, &p);
        let session = crate::test_recording::record(&root.join("sessions"), &p, 1);
        let manifest = session.join(gazedeck_core::recording_format::MANIFEST_FILE);
        let text = std::fs::read(&manifest).unwrap();
        std::fs::write(&manifest, &text[..text.len() / 2]).unwrap();
        let gazedeck = GazeDeck::at(config_dir, gazedeck_app::null_sink());
        let mut rows = Vec::new();
        let outcome = analyse_sessions(&gazedeck, vec![session.clone()], (true, false), &mut |r| rows.push(r.clone())).await;
        assert!(matches!(outcome, Err(Failure::Failed(_))), "exit 1");
        let err = rows[0]["fixations"]["error"].as_str().unwrap_or_else(|| panic!("{rows:?}"));
        assert!(err.contains("manifest.json cannot be read") && !err.contains("names no profile"), "{err}");
        assert!(!err.contains(&session.display().to_string()), "{err}");
        std::fs::remove_dir_all(&root).ok();
    }

    /// Recordings sharing a participant end in one `shared_participants` line, never a device log; an unreadable manifest adds one `participants_not_compared` line and never hides the readable ones' collision.
    #[tokio::test]
    async fn analyse_names_shared_participants_in_own_line() {
        let root = std::env::temp_dir().join(format!("gazedeck-cli-shared-{}", uuid::Uuid::new_v4()));
        let config_dir = root.join("config");
        let p = crate::test_recording::plain_profile("A");
        save_profile(&config_dir, &p);
        let labelled = |label: &str| {
            let s = crate::test_recording::record(&root.join("sessions").join(label).join(uuid::Uuid::new_v4().to_string()), &p, 1);
            crate::test_recording::edit_manifest(&s, |m| m["label"] = label.into());
            s
        };
        let (a, b, c) = (labelled("P14"), labelled("P14"), labelled("P15"));
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink_seen = seen.clone();
        let gazedeck = GazeDeck::at(config_dir, std::sync::Arc::new(move |e| sink_seen.lock().unwrap().push(e)));
        let run = |dirs: Vec<PathBuf>| {
            let gazedeck = &gazedeck;
            async move {
                let mut rows = Vec::new();
                let _ = analyse_sessions(gazedeck, dirs, (true, false), &mut |r| rows.push(r.clone())).await;
                rows
            }
        };
        let key = |rows: &[serde_json::Value], k: &str| rows.iter().filter_map(|r| r.get(k).and_then(|v| v.as_str()).map(str::to_string)).collect::<Vec<_>>();
        let no_device_log = |_: &[serde_json::Value]| !seen.lock().unwrap().iter().any(|e| matches!(e, gazedeck_app::AppEvent::DeviceLog { .. }));

        let rows = run(vec![a.clone(), b.clone(), c.clone()]).await;
        let shared = key(&rows, "shared_participants");
        assert_eq!(shared.len(), 1, "{rows:?}");
        let name = |d: &PathBuf| d.file_name().unwrap().to_string_lossy().into_owned();
        assert!(shared[0].contains("P14") && shared[0].contains(&name(&a)) && shared[0].contains(&name(&b)), "{rows:?}");
        assert!(no_device_log(&rows) && key(&rows, "participants_not_compared").is_empty(), "{rows:?}");

        let rows = run(vec![a.clone(), c.clone()]).await;
        assert!(key(&rows, "shared_participants").is_empty() && key(&rows, "participants_not_compared").is_empty(), "{rows:?}");

        let rows = run(vec![a.clone(), b.clone(), root.join("no-such-recording")]).await;
        let failed = key(&rows, "participants_not_compared");
        assert_eq!(failed.len(), 1, "{rows:?}");
        assert!(failed[0].contains("no-such-recording"), "{rows:?}");
        let shared = key(&rows, "shared_participants");
        assert_eq!(shared.len(), 1, "the readable P14s still collide: {rows:?}");
        assert!(shared[0].contains(&name(&a)) && shared[0].contains(&name(&b)) && !shared[0].contains("no-such-recording"), "{rows:?}");
        assert!(no_device_log(&rows), "{rows:?}");
        std::fs::remove_dir_all(&root).ok();
    }
}
