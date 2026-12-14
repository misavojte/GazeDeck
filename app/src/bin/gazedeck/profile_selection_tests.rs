//! `--profile` on `analyse` and `export`: the app's study selection, end to end through the CLI's own paths.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::*;
use super::analyse::*;
use super::export::*;
use crate::test_recording::{device_integrity, edit_manifest, footer, plain_profile};

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_string()).collect()
}

type Lines = Arc<Mutex<Vec<Value>>>;

/// A config with profiles `study` ("Study") and `other` ("Other"); recordings go to the deck's sessions folder.
struct Lab {
    root: PathBuf,
}

impl Lab {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("gazedeck-cli-{tag}-{}", uuid::Uuid::new_v4()));
        let store = gazedeck_app::config::study_profile::ProfileStore::at(gazedeck_app::config::settings::profiles_dir(&root.join("config")));
        for (id, name) in [("study", "Study"), ("other", "Other")] {
            store.save(&gazedeck_app::config::StudyProfile { id: id.into(), ..plain_profile(name) }).unwrap();
        }
        Self { root }
    }

    fn deck(&self, sink: gazedeck_app::EventSink) -> GazeDeck {
        GazeDeck::at(self.root.join("config"), sink)
    }

    fn sessions(&self) -> PathBuf {
        self.deck(gazedeck_app::null_sink()).sessions_dir()
    }

    /// A closed recording of profile `id` in folder `name` (session id `name`), written by `write`.
    fn recording(&self, id: &str, name: &str, write: fn(&Path)) -> PathBuf {
        let dir = self.sessions().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        write(&dir);
        edit_manifest(&dir, |m| {
            m["profile"] = serde_json::json!({ "id": id, "name": id, "validation_enabled": true });
            m["label"] = name.into();
            m["session_id"] = name.into();
        });
        std::fs::write(dir.join(gazedeck_core::recording_format::FOOTER_FILE), footer(&[device_integrity(true, 0, 0)], true).to_string()).unwrap();
        dir
    }

    /// Kept `p01`, excluded `p02`, `p03` of another profile, `p04` in another format; `study` excludes `p02`.
    fn study(&self, write: fn(&Path)) -> [PathBuf; 4] {
        let made = [("study", "p01"), ("study", "p02"), ("other", "p03"), ("study", "p04")].map(|(id, name)| self.recording(id, name, write));
        edit_manifest(&made[3], |m| m["schema_version"] = "7.0".into());
        let store = gazedeck_app::config::study_profile::ProfileStore::at(gazedeck_app::config::settings::profiles_dir(&self.root.join("config")));
        let mut p = store.load("study").unwrap();
        p.excluded = vec!["p02".into()];
        store.save(&p).unwrap();
        made
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn collector() -> (Lines, impl Fn(&Value) + Send + Sync + Clone + 'static) {
    let lines: Lines = Arc::new(Mutex::new(Vec::new()));
    let seen = lines.clone();
    (lines, move |l: &Value| seen.lock().unwrap().push(l.clone()))
}

fn name(p: &str) -> String {
    Path::new(p).file_name().unwrap().to_string_lossy().into_owned()
}

/// `analyse --profile Study` on the lab: one row per analysable study recording (excluded included, other format and profile not), exit 0.
async fn analyse_study(lab: &Lab) -> Vec<String> {
    let deck = lab.deck(gazedeck_app::null_sink());
    let mut rows = Vec::new();
    let opts = parse_analyse_options(&args(&["--profile", "Study"])).unwrap_or_else(|_| panic!("parses"));
    let outcome = run_analyse(&deck, opts, &mut |l| rows.push(l.clone())).await;
    assert!(outcome.is_ok(), "{rows:?}");
    let mut sessions: Vec<String> = rows.iter().filter_map(|r| r["session"].as_str()).map(name).collect();
    sessions.sort();
    sessions
}

/// The study's recordings sit in the sessions folder beside an excluded one, another profile's and another format's:
/// `analyse --profile` rows the analysable ones, `export --gazeplotter --profile` bundles the kept one (other format left out), `export --profile` writes the kept current one only; all exit 0.
#[tokio::test]
async fn export_and_analyse_profile_select_the_study() {
    let lab = Lab::new("profile-bundle");
    let [p01, _p02, _p03, p04] = lab.study(crate::test_recording::write_recording);
    assert_eq!(analyse_study(&lab).await, ["p01", "p02"]);

    let (lines, push) = collector();
    let deck = lab.deck(study_step_sink(push.clone()));
    let opts = parse_export_options(&args(&["--gazeplotter", "--profile", "Study"])).unwrap_or_else(|_| panic!("parses"));
    let outcome = export_study(&deck, opts, &mut |l| push(l)).await;
    let lines = lines.lock().unwrap().clone();
    assert!(outcome.is_ok(), "{lines:?}");
    let summary = &lines.last().unwrap()["study_export"];
    assert_eq!(summary["recordings"], 1, "{summary}");
    assert_eq!(summary["left_out"].as_array().unwrap().iter().map(|l| l["path"].as_str().unwrap()).collect::<Vec<_>>(), [p04.display().to_string()], "{summary}");
    let bundle: Value = serde_json::from_str(&std::fs::read_to_string(Path::new(summary["dir"].as_str().unwrap()).join("gazeplotter.json")).unwrap()).unwrap();
    assert_eq!(bundle["recordings"].as_array().unwrap().iter().map(|r| r["folder"].clone()).collect::<Vec<_>>(), [Value::from("p01")], "{bundle}");
    assert!(p01.exists());

    let lab = Lab::new("profile-mapper");
    let [e01, ..] = lab.study(crate::test_recording::write_exportable);
    let (rows, push) = collector();
    let deck = lab.deck(export_sink(push));
    let opts = parse_export_options(&args(&["--profile", "Study"])).unwrap_or_else(|_| panic!("parses"));
    let outcome = export_sessions(&deck, opts).await;
    let rows = rows.lock().unwrap().clone();
    assert!(outcome.is_ok(), "{rows:?}");
    let exported: Vec<String> = rows.iter().map(|r| name(r["export"]["session"].as_str().unwrap())).collect();
    assert!(!exported.is_empty() && exported.iter().all(|s| *s == "p01"), "{rows:?}");
    assert!(rows.iter().all(|r| r["export"]["error"].is_null()), "{rows:?}");
    for other in ["p02", "p03", "p04"] {
        assert!(!lab.sessions().join(other).join("export").exists(), "{other} not exported");
    }
    assert!(e01.join("export").exists());
}

/// A bundle prints one `study_export_step` per selected recording, done 1..N of N, through the same emit, and its `study_export` line last.
#[tokio::test]
async fn study_export_prints_step_lines() {
    let lab = Lab::new("profile-steps");
    lab.study(crate::test_recording::write_recording);
    analyse_study(&lab).await;
    let (lines, push) = collector();
    let deck = lab.deck(study_step_sink(push.clone()));
    let opts = parse_export_options(&args(&["--gazeplotter", "--profile", "Study"])).unwrap_or_else(|_| panic!("parses"));
    assert!(export_study(&deck, opts, &mut |l| push(l)).await.is_ok());
    let lines = lines.lock().unwrap().clone();
    let (last, steps) = lines.split_last().unwrap();
    assert!(last.get("study_export").is_some(), "{lines:?}");
    let done: Vec<(u64, u64)> = steps.iter().map(|l| (l["study_export_step"]["done"].as_u64().unwrap(), l["study_export_step"]["total"].as_u64().unwrap())).collect();
    // Selected: p01 and the other-format p04 (named left out).
    assert_eq!(done, [(1, 2), (2, 2)], "{lines:?}");
}

/// `--profile` beside folders, without a value, or followed by a flag: usage (exit 2) for both commands, before any GazeDeck exists.
#[test]
fn profile_with_folders_is_a_usage_error() {
    for (bad, says) in [(&["--profile", "Study", "a"][..], "not both"), (&["--profile"][..], "--profile needs"), (&["--profile", "--fixations"][..], "--profile needs")] {
        for (command, parsed) in [
            ("analyse", parse_analyse_options(&args(bad)).map(|_| ())),
            ("export", parse_export_options(&args(bad)).map(|_| ())),
        ] {
            let Err(Failure::Usage(m)) = parsed else { panic!("{command} {bad:?}: usage error") };
            assert!(m.contains(says), "{command} {bad:?}: {m}");
            let (text, code) = exit_of(Err(Failure::Usage(m)));
            assert_eq!(code, 2);
            assert!(text.contains("USAGE"), "usage text on stderr");
        }
    }
    let Err(Failure::Usage(m)) = parse_export_options(&args(&["--include-excluded", "a"])) else { panic!("usage") };
    assert!(m.contains("--gazeplotter") && m.contains("--profile"), "{m}");
}

/// The OPTIONS block of `command` in the help.
fn options_block(head: &str) -> &'static str {
    let start = USAGE.find(head).unwrap_or_else(|| panic!("{head}")) + head.len();
    let rest = &USAGE[start..];
    &rest[..rest.find("\n\n").unwrap_or(rest.len())]
}

/// Every analyse and export flag is in its OPTIONS block and parses; every `--word` there parses for its command; the export entry names the exclusion refusal and the step line, the profiles entry `excluded`.
#[test]
fn help_lists_every_export_and_analyse_flag() {
    let analyse = options_block("ANALYSE OPTIONS\n");
    let export = options_block("EXPORT OPTIONS\n");
    let parses = |command: &str, flag: &str| {
        let a = args(&[flag, "v", "dir"]);
        let r = if command == "analyse" { parse_analyse_options(&a).map(|_| ()) } else { parse_export_options(&a).map(|_| ()) };
        !matches!(r, Err(Failure::Usage(m)) if m.starts_with("unknown option"))
    };
    let listed = [
        ("analyse", "--fixations"),
        ("analyse", "--delivery"),
        ("analyse", "--profile"),
        ("export", "--out"),
        ("export", "--gazeplotter"),
        ("export", "--study"),
        ("export", "--profile"),
        ("export", "--include-excluded"),
    ];
    for (command, flag) in listed {
        let block = if command == "analyse" { analyse } else { export };
        assert!(block.lines().any(|l| l.trim_start().starts_with(flag)), "{command} OPTIONS lists {flag}");
        assert!(parses(command, flag), "{command} {flag} parses");
    }
    for (command, block) in [("analyse", analyse), ("export", export)] {
        for word in block.split(|c: char| !(c.is_alphanumeric() || c == '-')).filter(|w| w.starts_with("--")) {
            assert!(parses(command, word), "{command} {word} (in its OPTIONS) parses");
        }
    }
    let include = export.lines().skip_while(|l| !l.trim_start().starts_with("--include-excluded")).collect::<Vec<_>>().join(" ");
    assert!(include.contains("needs --gazeplotter or --profile"), "{include}");

    let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let start = USAGE.find("    export <dir>...").expect("export entry");
    let entry = flat(&USAGE[start..start + USAGE[start..].find("\n    forget ").expect("next entry")]);
    assert!(entry.contains("A folder its study excludes (any format) refuses the whole bundle, nothing written, unless --include-excluded"), "{entry}");
    assert!(entry.contains("{study_export_step: {done, total}}"), "{entry}");
    let start = USAGE.find("    profiles ").expect("profiles entry");
    let profiles = flat(&USAGE[start..start + USAGE[start..].find("\n    profile restore").expect("next entry")]);
    assert!(profiles.contains("excluded"), "{profiles}");

    let Ok(o) = parse_export_options(&args(&["--profile", "X", "--include-excluded"])) else { panic!("--include-excluded with --profile, no --gazeplotter, parses") };
    assert!(o.include_excluded && !o.gazeplotter && o.profile.as_deref() == Some("X"));
}
