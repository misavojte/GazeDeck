//! `gazedeck export`: finished recordings as glassesTools "Generic" recordings for gazeMapper, one row per device;
//! with `--gazeplotter`, one GazePlotter study bundle over all of them, one `study_export` line.

use std::path::PathBuf;
use gazedeck_app::offline;
use super::*;
use super::stdout_queue::*;

/// `export <dir>... [--out DIR]`, or `export --gazeplotter <dir>... [--study NAME] [--include-excluded]`; `--profile <id|name>` instead of the dirs.
pub(crate) struct ExportOptions {
    pub dirs: Vec<PathBuf>,
    /// The study whose recordings are exported (minus its excluded), instead of `dirs`.
    pub profile: Option<String>,
    pub out: Option<PathBuf>,
    /// One GazePlotter bundle, not gazeMapper folders.
    pub gazeplotter: bool,
    /// The bundle's study name; `None`: the recordings' profile name.
    pub study: Option<String>,
    /// Bundle recordings their profile excludes too, instead of refusing.
    pub include_excluded: bool,
}

pub(crate) fn parse_export_options(args: &[String]) -> Result<ExportOptions, Failure> {
    let mut opts = ExportOptions { dirs: Vec::new(), profile: None, out: None, gazeplotter: false, study: None, include_excluded: false };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--gazeplotter" => opts.gazeplotter = true,
            "--include-excluded" => opts.include_excluded = true,
            "--profile" => opts.profile = Some(profile_value(it.next())?),
            "--study" => {
                let Some(name) = it.next() else {
                    return Err(Failure::Usage("--study needs a name".into()));
                };
                opts.study = Some(name.clone());
            }
            "--out" => {
                let Some(dir) = it.next() else {
                    return Err(Failure::Usage("--out needs a directory".into()));
                };
                opts.out = Some(PathBuf::from(dir));
            }
            other if other.starts_with("--") => {
                return Err(Failure::Usage(format!("unknown option for export: {other}")))
            }
            path => opts.dirs.push(PathBuf::from(path)),
        }
    }
    study_or_folders("export", &opts.dirs, opts.profile.as_ref())?;
    match (opts.gazeplotter, &opts.study, &opts.out) {
        (true, _, Some(_)) => return Err(Failure::Usage("--out is for gazeMapper folders; a GazePlotter bundle goes under the log folder's exports/".into())),
        (false, Some(_), _) => return Err(Failure::Usage("--study needs --gazeplotter".into())),
        (false, _, _) if opts.include_excluded && opts.profile.is_none() => {
            return Err(Failure::Usage("--include-excluded needs --gazeplotter or --profile: only a bundle or a study's selection honours its exclusions".into()))
        }
        _ => {}
    }
    Ok(opts)
}

pub(crate) async fn cmd_export(args: &[String]) -> Outcome {
    let opts = parse_export_options(args)?;
    // Through `GazeDeck` as the GUI does: saved thresholds judge which fixations are current, settings name the log folder.
    if opts.gazeplotter {
        return export_study(&GazeDeck::new(study_step_sink(emit)), opts, &mut emit).await;
    }
    export_sessions(&GazeDeck::new(export_sink(emit)), opts).await
}

/// The bundle's sink: one `study_export_step` line per recording handled, through the same `emit` as the `study_export` line after them.
pub(crate) fn study_step_sink(emit: impl Fn(&serde_json::Value) + Send + Sync + 'static) -> gazedeck_app::EventSink {
    std::sync::Arc::new(move |event: gazedeck_app::AppEvent| {
        if let gazedeck_app::AppEvent::StudyExport(step) = event {
            emit(&crate::protocol::study_export_step_line(&step));
        }
    })
}

/// One bundle of `opts`' folders or its study's recordings (other formats kept: the bundle names them left out).
pub(crate) async fn export_study(gazedeck: &GazeDeck, opts: ExportOptions, emit: &mut impl FnMut(&serde_json::Value)) -> Outcome {
    let sel = offline::StudySelection::Export { bundle: true, include_excluded: opts.include_excluded };
    let dirs = study_dirs(gazedeck, opts.dirs, opts.profile, sel).await?;
    study_export_outcome(gazedeck.export_study_for_gazeplotter(dirs, opts.study, opts.include_excluded).await, emit)
}

/// The gazeMapper batch's sink: each recording's step becomes its `export` rows as it finishes.
pub(crate) fn export_sink(emit: impl Fn(&serde_json::Value) + Send + Sync + 'static) -> gazedeck_app::EventSink {
    std::sync::Arc::new(move |event: gazedeck_app::AppEvent| {
        let gazedeck_app::AppEvent::MapperExport(step) = event else { return };
        match &step.error {
            Some(e) => emit(&crate::protocol::export_error_line(&step.session, e)),
            None => {
                for d in &step.devices {
                    emit(&crate::protocol::export_line(&step.session, d));
                }
            }
        }
    })
}

/// One `study_export` line (`StudyExportSummary` as serialised); a refused bundle is a failure (exit 1), nothing written.
pub(crate) fn study_export_outcome(result: Result<offline::StudyExportSummary, String>, emit: &mut impl FnMut(&serde_json::Value)) -> Outcome {
    let summary = result?;
    emit(&crate::protocol::study_export_line(&summary));
    Ok(())
}

/// Export every session of `opts` through the app's batch; its sink ([`export_sink`]) prints the rows.
/// With `--profile`: its recordings this build reads, minus its excluded unless `--include-excluded`.
pub(crate) async fn export_sessions(gazedeck: &GazeDeck, opts: ExportOptions) -> Outcome {
    let sel = offline::StudySelection::Export { bundle: false, include_excluded: opts.include_excluded };
    let dirs = study_dirs(gazedeck, opts.dirs, opts.profile, sel).await?;
    let summary = gazedeck.export_recordings_for_gazemapper(dirs, opts.out).await?;
    let failed = summary.failed.len();
    if failed > 0 {
        return Err(Failure::Failed(format!("{failed} export(s) failed; see the rows above")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::ExportRow;

    fn result() -> offline::ExportDeviceResult {
        offline::ExportDeviceResult {
            device: "Neon A".into(),
            eye_tracker_name: "GazeDeck Neon A".into(),
            dir: Some("C:/rec/s1/export/Neon A".into()),
            frames: 3,
            gaze_rows: 30,
            episodes: 1,
            planes: 2,
            warnings: vec!["w".into()],
            error: None,
        }
    }

    #[test]
    fn export_row_carries_every_device_result_key() {
        let r = result();
        let row = serde_json::to_value(ExportRow { session: "C:/rec/s1", result: &r }).unwrap();
        let mut want = serde_json::to_value(&r).unwrap();
        want.as_object_mut().unwrap().insert("session".into(), "C:/rec/s1".into());
        assert_eq!(row, want);
        let mut keys: Vec<_> = row.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            ["device", "dir", "episodes", "error", "eye_tracker_name", "frames", "gaze_rows", "planes", "session", "warnings"]
        );
    }

    /// Struct order, `session` first, so an insertion-ordered map writes the contract's order.
    #[test]
    fn export_row_keeps_key_order() {
        let r = result();
        let text = serde_json::to_string(&ExportRow { session: "C:/rec/s1", result: &r }).unwrap();
        let order = [
            "session", "device", "eye_tracker_name", "dir", "frames", "gaze_rows", "episodes", "planes", "warnings", "error",
        ];
        let at: Vec<usize> = order.iter().map(|k| text.find(&format!("\"{k}\":")).unwrap_or_else(|| panic!("{k} in {text}"))).collect();
        assert!(at.windows(2).all(|w| w[0] < w[1]), "{text}");
    }

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_string()).collect()
    }

    /// A folder listed twice (`d`, `d/.`) is one recording: one error row, one failure, existing or not.
    #[tokio::test]
    async fn cli_export_lists_a_folder_twice_once() {
        let root = std::env::temp_dir().join(format!("gazedeck-cli-twice-{}", uuid::Uuid::new_v4()));
        let existing = root.join("d");
        std::fs::create_dir_all(&existing).unwrap();
        for dir in [existing, root.join("m")] {
            let rows = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let seen = rows.clone();
            let gazedeck = GazeDeck::at(root.join("config"), export_sink(move |r| seen.lock().unwrap().push(r.clone())));
            let opts = ExportOptions { dirs: vec![dir.clone(), dir.join(".")], profile: None, out: None, gazeplotter: false, study: None, include_excluded: false };
            let outcome = export_sessions(&gazedeck, opts).await;
            let rows = rows.lock().unwrap().clone();
            assert_eq!(rows.len(), 1, "{}: {rows:?}", dir.display());
            assert_eq!(rows[0]["export"]["session"], serde_json::json!(dir.display().to_string()));
            assert!(rows[0]["export"]["error"].is_string(), "{rows:?}");
            assert!(matches!(&outcome, Err(Failure::Failed(m)) if m.starts_with("1 export(s) failed")), "{}", dir.display());
        }
        std::fs::remove_dir_all(&root).ok();
    }

    /// A crash before the first gaze sample: the export line carries the device's refusal, the run exits 1.
    #[tokio::test]
    async fn cli_export_without_gaze_prints_the_device_error_and_exits_1() {
        let root = std::env::temp_dir().join(format!("gazedeck-cli-no-gaze-{}", uuid::Uuid::new_v4()));
        let dir = root.join("rec");
        crate::test_recording::write_exportable(&dir);
        crate::test_recording::write_zst(&dir.join("devices").join("cam-1").join(gazedeck_core::recording_format::GAZES_FILE), &[]);
        let rows = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = rows.clone();
        let gazedeck = GazeDeck::at(root.join("config"), export_sink(move |r| seen.lock().unwrap().push(r.clone())));
        let opts = ExportOptions { dirs: vec![dir], profile: None, out: None, gazeplotter: false, study: None, include_excluded: false };
        let outcome = export_sessions(&gazedeck, opts).await;
        let rows = rows.lock().unwrap().clone();
        assert_eq!(rows.len(), 1, "{rows:?}");
        let error = rows[0]["export"]["error"].as_str().unwrap_or_default();
        assert!(error.starts_with("No gaze was recorded"), "{rows:?}");
        assert!(matches!(&outcome, Err(Failure::Failed(_))), "exit 1");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn gazeplotter_options_parse_and_refuse_mixtures() {
        let Ok(o) = parse_export_options(&args(&["--gazeplotter", "a", "b", "--study", "Reading"])) else { panic!("parses") };
        assert!(o.gazeplotter);
        assert_eq!(o.study.as_deref(), Some("Reading"));
        assert_eq!(o.dirs.len(), 2);
        assert!(matches!(parse_export_options(&args(&["a"])), Ok(o) if !o.gazeplotter));
        for bad in [&["--gazeplotter", "a", "--out", "o"][..], &["a", "--study", "s"][..], &["--gazeplotter", "a", "--study"][..]] {
            assert!(matches!(parse_export_options(&args(bad)), Err(Failure::Usage(_))), "{bad:?}");
        }
    }

    /// No `--study`: the app names the bundle after the recordings' profile, as for the GUI.
    #[test]
    fn export_study_defaults_to_profile_name() {
        let Ok(o) = parse_export_options(&args(&["--gazeplotter", "a"])) else { panic!("parses") };
        assert!(o.gazeplotter);
        assert_eq!(o.study, None);
    }

    /// The help's export entry names every key of the result line, so a field added without help text fails here.
    #[test]
    fn help_lists_every_study_export_summary_key() {
        let summary = offline::StudyExportSummary { dir: String::new(), recordings: 0, rows: 0, gaze_rows: 0, left_out: Vec::new(), warnings: Vec::new() };
        let start = crate::USAGE.find("    export <dir>...").expect("export entry");
        let entry = &crate::USAGE[start..start + crate::USAGE[start..].find("\n    recordings ").expect("next entry")];
        // Only the result line: `dir`, `rows` also occur elsewhere in the entry.
        let open = "{study_export: {";
        let from = entry.find(open).expect("result line") + open.len();
        let line = &entry[from..from + entry[from..].find("}}").expect("result line end")];
        let shown: Vec<&str> = line.split(',').map(str::trim).collect();
        for key in serde_json::to_value(&summary).unwrap().as_object().unwrap().keys() {
            assert!(shown.contains(&key.as_str()), "help result line {shown:?} lacks {key}");
        }
    }

    #[test]
    fn study_export_line_is_the_summary_and_a_refusal_fails() {
        let summary = offline::StudyExportSummary {
            dir: "D:/GazeDeck/exports/gazeplotter/Reading 2026-11-15 101500".into(),
            recordings: 2,
            rows: 40,
            gaze_rows: 900,
            left_out: vec![offline::LeftOutRecording { path: "D:/s/c".into(), reason: "no fixations computed yet".into() }],
            warnings: vec!["P01 and P01 share the folder name".into()],
        };
        let mut lines = Vec::new();
        assert!(study_export_outcome(Ok(summary.clone()), &mut |l| lines.push(l.clone())).is_ok());
        assert_eq!(lines, vec![serde_json::json!({ "study_export": serde_json::to_value(&summary).unwrap() })]);
        let mut keys: Vec<_> = lines[0]["study_export"].as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["dir", "gaze_rows", "left_out", "recordings", "rows", "warnings"]);
        let mut none = Vec::new();
        assert!(matches!(study_export_outcome(Err("Nothing to export".into()), &mut |l| none.push(l.clone())), Err(Failure::Failed(_))));
        assert!(none.is_empty());
    }
}
