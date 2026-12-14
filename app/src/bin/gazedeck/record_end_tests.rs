//! How a record run ends: the close's error reaches `stopped` and the exit code on every outcome.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use super::*;
use super::record::*;
use super::stdout_queue::*;
use super::protocol::{stop_reason, stopping_line};

/// Sets its flag when dropped: stands in for the [`StopSignal`] guard.
struct Guard(Arc<AtomicBool>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

const FOOTER: &str = "footer.json, clock probe or journal tail may be missing";

/// Through `end_run`, a failed close yields one `stopped` with folder and error after the run's lines, a Failed outcome; the guard outlives the close.
#[tokio::test]
async fn a_failed_close_reaches_stdout_and_the_exit_code() {
    for stopping_first in [false, true] {
        let out = StdoutQueue::capturing();
        if stopping_first {
            out.send(&stopping_line(stop_reason::INTERRUPTED, None));
        }
        let dropped = Arc::new(AtomicBool::new(false));
        let seen = dropped.clone();
        let close = async move {
            assert!(!seen.load(Ordering::SeqCst), "the signal guard was dropped before the close returned");
            Err::<Option<gazedeck_app::ClosedRecording>, String>("boom".into())
        };
        let outcome = end_run(&out, Ok(Some("C:/rec/s1".into())), close, Guard(dropped.clone())).await;
        assert!(dropped.load(Ordering::SeqCst), "the guard is dropped once the close returned");
        match outcome {
            Err(Failure::Failed(m)) => assert!(m.contains("boom") && m.contains("C:/rec/s1"), "{m}"),
            _ => panic!("a failed close must exit 1"),
        }
        let lines = out.captured();
        assert_eq!(lines.len(), if stopping_first { 2 } else { 1 });
        if stopping_first {
            assert_eq!(lines[0]["stopping"], "interrupted", "stopping first, as sent");
        }
        let stopped = &lines.last().unwrap()["stopped"];
        assert_eq!(stopped["session_dir"], "C:/rec/s1");
        assert_eq!(stopped["error"], "boom");
        assert!(stopped["stderr_dropped"].is_u64(), "stderr_dropped is still carried");
    }
}

/// The whole `stopped` value; the error text names the folder and the close without repeating shutdown's WARN.
#[test]
fn failed_close_after_a_recording_reports_stopped_with_error_and_fails() {
    let (line, outcome) = decide_end(Ok(Some("C:/rec/s1".into())), Err("recording teardown panicked".into()), 7);
    assert_eq!(
        line,
        Some(serde_json::json!({ "stopped": {
            "session_dir": "C:/rec/s1", "stderr_dropped": 7, "error": "recording teardown panicked", "integrity": null, "validation": null, "problems": null, "quality": null
        } }))
    );
    match outcome {
        Err(Failure::Failed(m)) => {
            assert!(m.contains("recording teardown panicked"), "{m}");
            assert!(m.contains("closing the recording C:/rec/s1 failed"), "{m}");
            assert!(m.contains(FOOTER), "{m}");
            assert!(!m.contains("stopping the recording"), "repeats shutdown's WARN line: {m}");
        }
        _ => panic!("a failed close must exit 1"),
    }
}

/// A clean close changes nothing but the new `null` member.
#[tokio::test]
async fn clean_close_reports_stopped_with_null_error() {
    let (line, outcome) = decide_end(Ok(Some("C:/rec/s1".into())), Ok(None), 0);
    assert_eq!(
        line,
        Some(serde_json::json!({ "stopped": { "session_dir": "C:/rec/s1", "stderr_dropped": 0, "error": null, "integrity": null, "validation": null, "problems": null, "quality": null } }))
    );
    assert!(outcome.is_ok());
    let out = StdoutQueue::capturing();
    let outcome = end_run(&out, Ok(Some("C:/rec/s1".into())), async { Ok(None) }, ()).await;
    assert!(outcome.is_ok(), "a clean close exits 0");
    let lines = out.captured();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["stopped"]["error"], serde_json::Value::Null);
}

/// A failed run that also fails to close reports both, start error first, no `stopped`.
#[test]
fn failed_start_and_failed_close_report_both_errors() {
    let (line, outcome) = decide_end(Err(Failure::Failed("no device ready".into())), Err("boom".into()), 0);
    assert_eq!(line, None);
    match outcome {
        Err(Failure::Failed(m)) => {
            let (start, close) = (m.find("no device ready"), m.find("boom"));
            assert!(start.is_some() && close.is_some() && start < close, "{m}");
        }
        _ => panic!("exit 1"),
    }
}

/// A usage error stays exit 2 and still carries the close error.
#[test]
fn failed_usage_and_failed_close_keep_exit_2_and_both_texts() {
    let (line, outcome) = decide_end(Err(Failure::Usage("unknown --device".into())), Err("boom".into()), 0);
    assert_eq!(line, None);
    match outcome {
        Err(Failure::Usage(m)) => assert!(m.contains("unknown --device") && m.contains("boom"), "{m}"),
        _ => panic!("a usage error stays exit 2"),
    }
}

/// Without a folder the close error is still in band and fails.
#[test]
fn failed_close_without_a_session_dir_still_reports_stopped_and_fails() {
    let (line, outcome) = decide_end(Ok(None), Err("boom".into()), 2);
    assert_eq!(
        line,
        Some(serde_json::json!({ "stopped": { "session_dir": null, "stderr_dropped": 2, "error": "boom", "integrity": null, "validation": null, "problems": null, "quality": null } }))
    );
    match outcome {
        Err(Failure::Failed(m)) => assert!(m.contains("boom") && m.contains(FOOTER), "{m}"),
        _ => panic!("a failed close must exit 1"),
    }
}

/// A clean close leaves a failed run exactly as it was.
#[test]
fn failed_start_with_clean_close_is_unchanged() {
    let (line, outcome) = decide_end(Err(Failure::Failed("no device ready".into())), Ok(None), 0);
    assert_eq!(line, None);
    assert!(matches!(outcome, Err(Failure::Failed(m)) if m == "no device ready"));
    let (line, outcome) = decide_end(Err(Failure::Usage("bad".into())), Ok(None), 0);
    assert_eq!(line, None);
    assert!(matches!(outcome, Err(Failure::Usage(m)) if m == "bad"));
}

/// `end_run` cannot see what `record_session` hands it, so the wiring is pinned in the source: the real close goes to `end_run`, and `teardown` returns `shutdown`'s result.
#[test]
fn record_session_reports_the_close() {
    let src = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/bin/gazedeck/record.rs"),
    )
    .unwrap();
    for banned in ["let _ = teardown", "let _ = gazedeck.shutdown", "shutdown().await.ok()", "teardown(gazedeck).await;"] {
        assert!(!src.contains(banned), "record.rs drops the close result: `{banned}`");
    }
    assert!(src.contains("end_run(out, outcome, teardown(gazedeck), ()).await"), "record_session must end through end_run with the real close");
    let start = src.find("pub(crate) async fn teardown(").expect("teardown");
    let body = &src[start..];
    let body = &body[body.find('{').unwrap() + 1..body.find("\n}").unwrap()];
    let body: String = body.split_whitespace().collect();
    assert_eq!(body, "gazedeck.shutdown().await", "teardown returns shutdown's result unchanged");
}

fn analysis_lab() -> (std::path::PathBuf, GazeDeck, gazedeck_app::config::StudyProfile) {
    let root = std::env::temp_dir().join(format!("gazedeck-cli-end-{}", uuid::Uuid::new_v4()));
    let config = root.join("config");
    let p = crate::test_recording::plain_profile("A");
    let store = gazedeck_app::config::study_profile::ProfileStore::at(gazedeck_app::config::settings::profiles_dir(&config));
    store.save(&p).unwrap();
    let deck = GazeDeck::at(config, gazedeck_app::null_sink());
    (root, deck, p)
}

/// An unclosed folder whose stream file was last written `age` ago.
fn unclosed_folder(sessions: &std::path::Path, name: &str, age: std::time::Duration) -> std::path::PathBuf {
    let dir = sessions.join(name);
    let stream = dir.join("devices").join("neon");
    std::fs::create_dir_all(&stream).unwrap();
    let file = std::fs::File::create(stream.join("gazes.part")).unwrap();
    file.set_modified(std::time::SystemTime::now() - age).unwrap();
    dir
}

fn no_waiting_line(lines: &[serde_json::Value]) {
    assert!(lines.iter().all(|l| l.get("analysis_waiting").is_none()), "{lines:?}");
}

/// After `stopped`, the app's run is awaited and each recording it computed is one `analysed` row.
#[tokio::test]
async fn record_end_runs_auto_analysis() {
    let (root, deck, p) = analysis_lab();
    let dir = crate::test_recording::record(&deck.sessions_dir(), &p, 1);
    // A crashed recording, no longer growing: no wait.
    unclosed_folder(&deck.sessions_dir(), "20260101-000000_dead", std::time::Duration::from_secs(30));
    deck.set_active_profile(&p.id).await.unwrap();
    let out = StdoutQueue::capturing();
    await_analysis(&deck, &out, std::future::pending()).await;
    let lines = out.captured();
    no_waiting_line(&lines);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["analysed"], dir.display().to_string());
    assert!(lines[0]["fixations"]["csv"].is_string() && lines[0]["delivery"]["csv"].is_string(), "{lines:?}");
    // A second wait finds nothing stale: no row.
    deck.open_analysis();
    await_analysis(&deck, &out, std::future::pending()).await;
    assert!(out.captured().is_empty());
    deck.stop_broadcaster();
    std::fs::remove_dir_all(&root).ok();
}

/// A recording recomputed under this build's rules: its `analysed` row names the earlier revision, the app run keeps it, the earlier csv stays beside.
#[tokio::test]
async fn record_end_row_names_the_set_aside_revision() {
    let (root, deck, p) = analysis_lab();
    let dir = crate::test_recording::record(&deck.sessions_dir(), &p, 1);
    deck.set_active_profile(&p.id).await.unwrap();
    let out = StdoutQueue::capturing();
    await_analysis(&deck, &out, std::future::pending()).await;
    assert_eq!(out.captured().len(), 1);
    let report = dir.join(gazedeck_analysis::FIXATIONS_REPORT);
    let mut json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&report).unwrap()).unwrap();
    json["analysis_revision"] = 0.into();
    std::fs::write(&report, json.to_string()).unwrap();
    deck.open_analysis();
    await_analysis(&deck, &out, std::future::pending()).await;
    let lines = out.captured();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["fixations"]["set_aside_revision"], 0, "{lines:?}");
    let set_aside: Vec<(String, u32)> = deck.analysis_run().set_aside.into_iter().map(|s| (s.path, s.revision)).collect();
    assert_eq!(set_aside, [(dir.display().to_string(), 0)]);
    assert!(dir.join("fixations.rev0.csv").is_file());
    deck.stop_broadcaster();
    std::fs::remove_dir_all(&root).ok();
}

/// A second signal during the wait returns with the rows done so far.
#[tokio::test]
async fn record_end_second_signal_exits_with_rows_so_far() {
    let (root, deck, p) = analysis_lab();
    crate::test_recording::record(&deck.sessions_dir(), &p, 1);
    // Another process's recording still growing keeps the run waiting.
    let growing = deck.sessions_dir().join("20260101-000000_live");
    std::fs::create_dir_all(&growing).unwrap();
    std::fs::write(growing.join("gazes.part"), b"x").unwrap();
    deck.set_active_profile(&p.id).await.unwrap();
    let out = StdoutQueue::capturing();
    let signal = std::future::ready("interrupted");
    tokio::time::timeout(std::time::Duration::from_secs(5), await_analysis(&deck, &out, signal)).await.expect("the signal ends the wait");
    assert!(out.captured().is_empty(), "nothing was done yet, no analysis_waiting");
    assert!(!deck.analysis_run().finished, "the run is still waiting");
    deck.stop_broadcaster();
    std::fs::remove_dir_all(&root).ok();
}

/// Behind another process's growing recording, record prints one `analysis_waiting` line naming it and returns.
#[tokio::test]
async fn record_end_returns_when_analysis_waits_on_another_recording() {
    let (root, deck, p) = analysis_lab();
    crate::test_recording::record(&deck.sessions_dir(), &p, 1);
    let (growing, _) = crate::test_recording::growing_folder(&deck.sessions_dir(), "20260101-000000_live");
    deck.set_active_profile(&p.id).await.unwrap();
    let out = StdoutQueue::capturing();
    tokio::time::timeout(std::time::Duration::from_secs(5), await_analysis(&deck, &out, std::future::pending()))
        .await
        .expect("record returns instead of hanging");
    let lines = out.captured();
    assert_eq!(lines, vec![serde_json::json!({ "analysis_waiting": growing.display().to_string() })]);
    deck.stop_broadcaster();
    std::fs::remove_dir_all(&root).ok();
}

/// A killed recorder's folder, written just now and never again, is no wait: the recording is analysed.
#[tokio::test]
async fn record_end_transient_growth_still_analyses() {
    let (root, deck, p) = analysis_lab();
    let dir = crate::test_recording::record(&deck.sessions_dir(), &p, 1);
    unclosed_folder(&deck.sessions_dir(), "20260101-000000_killed", std::time::Duration::ZERO);
    deck.set_active_profile(&p.id).await.unwrap();
    let out = StdoutQueue::capturing();
    await_analysis(&deck, &out, std::future::pending()).await;
    let lines = out.captured();
    no_waiting_line(&lines);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["analysed"], dir.display().to_string());
    deck.stop_broadcaster();
    std::fs::remove_dir_all(&root).ok();
}

/// Only a cancelled start reads as the signal; a start failing for its own reason keeps that error.
#[test]
fn a_signal_during_a_failed_start_keeps_the_real_error() {
    let cancelled = gazedeck_app::session::START_CANCELLED.to_string();
    assert_eq!(start_failure(Some("interrupted"), cancelled), (Some("interrupted"), "interrupted before the recording started".into()));
    let not_ready = "device Pupil Neon 1 not ready".to_string();
    assert_eq!(start_failure(Some("interrupted"), not_ready.clone()), (None, not_ready.clone()));
    assert_eq!(start_failure(None, not_ready.clone()), (None, not_ready));
}
