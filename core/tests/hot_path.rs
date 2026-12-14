//! The hot path is every production file outside `COLD`, kept free of I/O and host-clock
//! reads.
//!
//! Four tests in three properties. First, clock provenance (host wall and monotonic never enter cross-stream alignment):
//! a host wall-clock read outside the one sanctioned definition is a second definition
//! of "now". `SystemTime::now` is allowed in exactly one file. `Instant::now` is fine
//! for durations, but every file reading it is listed with a reason, since a read per
//! packet is a syscall per packet.
//!
//! Second, no I/O outside `COLD`: no `std::fs`, `println!`, `print!`, `eprintln!`, `dbg!`
//! or `io::stdout` in production code. A blocking write on a pump reader arrives as
//! dropped RTP; the CLI's stdout queue exists for
//! this. A new file is guarded by default; an exemption needs a reason and fails when stale.
//!
//! Third, one writer to process stderr: in production code of core, app and the
//! GUI shell only the stderr queue's writer thread and the CLI's one-shot final texts
//! write there. Every other line goes through `logging::enqueue_stderr_line`, so a
//! controller that pipes stderr and stops reading cannot block a caller.
//!
//! The lists are exhaustive and fail on a stale entry as well as a new one.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The one file that may call `SystemTime::now`: the host wall read.
const WALL_CLOCK_FILE: &str = "clock/host.rs";

/// Files that may call `Instant::now`, each with why.
const INSTANT_ALLOWED: &[(&str, &str)] = &[
    ("clock/probe_exchange.rs", "ProbeExchange brackets a two-way exchange on the monotonic clock beside the wall read"),
    ("clock/rtp_clock.rs", "SR staleness: last_update is an Instant so sync_age_seconds is a duration"),
    ("rtsp/session.rs", "keepalive due-at and its between-reads check (invariant 1's synchronous tick)"),
    ("device/supervisor.rs", "attempt duration for the backoff"),
    ("device/sync_watchdog.rs", "the watchdog's own cadence between ticks"),
    ("device/rtp_pump.rs", "the pump's first-read deadline and stability timer"),
    ("device/discovery.rs", "the mDNS browse deadline"),
    ("logging/line_queue.rs", "the exit flush's deadline, never per line"),
    ("trackers/neon/driver.rs", "host_ingress on the Neon packet"),
    ("trackers/tobii/driver.rs", "host_ingress on the G3 packet"),
    ("vision/registration_stage.rs", "processing_ms per frame, the detection-cost telemetry"),
    ("decode/stage.rs", "decode-call brackets per frame (the queue and decode segments) and the decode-error log throttle"),
    ("decode/registration_worker.rs", "pick-up stamp: the frame's mailbox wait, and where detection's own segment starts"),
    ("live/spawn.rs", "the drained batch's receipt instant: closes the pose latency chain, and the metrics side channel's stamp"),
    ("live/projection_task.rs", "emission ring stamps for the consumer echo round trip, and one read per wake for the pose-wait deadline"),
    ("egress/broadcaster/mod.rs", "last_echo: when a consumer last echoed, for the live readout"),
    ("recording/mod.rs", "Recording::age: seconds since publish for a reloaded client's clock, read once per status"),
];

/// Production files allowed to do I/O, each with why. Match: `starts_with` on the path
/// relative to core/src. Everything else is hot path. An entry whose files do no I/O fails.
const COLD: &[(&str, &str)] = &[
    ("analysis/", "offline re-analysis and exports write files; never on the live path"),
    ("recording/clock_sidecars.rs", "clock sidecar files at session open and close"),
    ("recording/device_writer.rs", "open-time create_dir_all and file sinks on the writer thread"),
    ("recording/host_spec.rs", "host spec file written at session open"),
    ("recording/journal.rs", "session journal appended on the writer side"),
    ("recording/jsonl.rs", "JSONL file writer on the writer thread"),
    ("recording/opening.rs", "session directory creation at open"),
    ("recording_format/atomic_write.rs", "atomic file write of manifest and footer"),
    ("recording_format/footer_file.rs", "footer file read/write at session close and re-analysis"),
    ("recording_format/row_stream.rs", "row stream files are read at re-analysis and by the writer's tests, never while a device streams"),
    ("recording_format/manifest_file.rs", "manifest file read/write at session open and re-analysis"),
    ("validation/artefact.rs", "validation artefact files, per episode, operator scale"),
];

fn core_src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}


/// Production code of a source file (comments and every `#[cfg(test)]` item stripped):
/// the one scanner every structure test shares, `support/production_code.rs`.
#[path = "support/production_code.rs"]
mod production_code;
use production_code::production_code;

#[path = "support/production_files.rs"]
mod production_files;
use production_files::{engine_production_files, production_files};

fn production_sources() -> Vec<(String, String)> {
    engine_production_files(&core_src().join("../.."))
        .into_iter()
        .map(|(rel, f)| (rel.clone(), production_code(&rel, &std::fs::read_to_string(&f).unwrap())))
        .collect()
}

#[test]
fn the_host_wall_clock_is_read_in_one_file() {
    let readers: Vec<String> = production_sources()
        .into_iter()
        .filter(|(_, code)| code.contains("SystemTime::now"))
        .map(|(f, _)| f)
        .collect();
    assert_eq!(
        readers,
        vec![WALL_CLOCK_FILE.to_string()],
        "SystemTime::now is the host wall read and has one home. Everything else \
         goes through clock::host_wall_s, so that a stamp is one clock."
    );
}

#[test]
fn every_monotonic_clock_read_is_declared() {
    let observed: BTreeSet<String> = production_sources()
        .into_iter()
        .filter(|(_, code)| code.contains("Instant::now"))
        .map(|(f, _)| f)
        .collect();
    let allowed: BTreeSet<String> = INSTANT_ALLOWED.iter().map(|(f, _)| f.to_string()).collect();
    let added: Vec<_> = observed.difference(&allowed).collect();
    let gone: Vec<_> = allowed.difference(&observed).collect();
    assert!(added.is_empty(), "Instant::now in file(s) not in INSTANT_ALLOWED: {added:#?}. Add the reason or move the read.");
    assert!(gone.is_empty(), "INSTANT_ALLOWED lists file(s) that no longer read the clock: {gone:#?}");
}

/// I/O needles. `print!(` does not match `println!(`; both are listed.
const IO_NEEDLES: &[&str] =
    &["std::fs", "tokio::fs", "println!", "println! (", "print!(", "print! (", "eprintln!", "dbg!", "io::stdout"];

/// Grouped import naming `name`: `use std::{fs, path};`, `use std::io::{self, stdout};`, also across lines.
fn imports_group(code: &str, open: &str, name: &str) -> bool {
    code.match_indices(open).any(|(i, m)| {
        let rest = &code[i + m.len()..];
        let group = &rest[..rest.find(';').unwrap_or(rest.len())];
        group.split(|c: char| !c.is_alphanumeric() && c != '_').any(|t| t == name)
    })
}

fn does_io(code: &str) -> Option<&'static str> {
    IO_NEEDLES.iter().copied().find(|n| code.contains(n)).or_else(|| imports_group(code, "use std::{", "fs").then_some("use std::{fs"))
        .or_else(|| imports_group(code, "use std::io::{", "stdout").then_some("use std::io::{stdout"))
}

#[test]
fn io_only_in_cold_code() {
    let sources = production_sources();
    let is_cold = |f: &str| COLD.iter().any(|(p, _)| f.starts_with(p));
    let mut added = BTreeSet::new();
    for (f, code) in &sources {
        if let Some(n) = does_io(code) {
            if !is_cold(f) {
                added.insert(format!("{f}: {n}"));
            }
        }
    }
    let stale: Vec<_> = COLD
        .iter()
        .filter(|(p, _)| !sources.iter().any(|(f, code)| f.starts_with(p) && does_io(code).is_some()))
        .map(|(p, _)| *p)
        .collect();
    assert!(
        added.is_empty(),
        "I/O in hot-path file(s): {added:#?}. Move I/O to a cold module or add a COLD entry with reason."
    );
    assert!(stale.is_empty(), "COLD lists {stale:?}, which do no I/O; delete the entry");
}

/// Files that may write to process stderr directly, each with why. Fixed: shrinks only.
const STDERR_WRITERS: &[(&str, &str)] = &[
    ("core/src/logging/stderr_queue.rs", "the queue's writer thread, the one sink every line goes through"),
];

/// Files that catch a panic (`catch_unwind`, or `spawn_blocking` whose `JoinError` holds it), with
/// how many catches each holds and where the panic goes. A catch outside these swallows a panic
/// outside the three reporting channels. Thread joins (`std::thread::JoinHandle::join`) not scanned.
const KNOWN_CATCH_SITES: &[(&str, usize, &str)] = &[
    ("core/src/device/rtp_pump.rs", 1, "pump reader: counts into integrity.stream_panics, DriverError::Panicked"),
    ("core/src/device/stream_loop.rs", 1, "stream attempt: counts into integrity.stream_panics, DriverError::Panicked"),
    ("core/src/decode/registration_worker.rs", 1, "detection worker: counts into integrity.stream_panics, survives in place"),
    ("core/src/device/discovery.rs", 2, "mDNS browse joins: panic = no devices found this browse"),
    ("app/src/blocking.rs", 1, "every app blocking call: panic -> Err '<what> panicked'"),
    ("app/src/session/start.rs", 2, "start body: panic -> end_session + Err to client; hold_awake: panic -> WARN device log, start continues"),
    ("app/src/session/open_recording.rs", 2, "Recording::new_in_meta: panic -> start Err; discard: panic -> WARN naming the folder"),
    ("app/src/offline/fixations.rs", 1, "fixation analysis: panic -> Err to client"),
    ("app/src/offline/delivery.rs", 1, "delivery analysis: panic -> Err to client"),
    ("app/src/offline/export.rs", 1, "gazeMapper export: panic -> Err to client"),
];

fn workspace_files(crate_src: &str, out: &mut Vec<(String, PathBuf)>) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for f in production_files(&root.join(crate_src)) {
        let rel = f.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
        out.push((rel, f));
    }
}

#[test]
fn stderr_is_written_only_by_the_queue() {
    let mut files = Vec::new();
    for src in ["core/src", "analysis/src", "app/src", "tauri/src"] {
        workspace_files(src, &mut files);
    }
    let mut observed = BTreeSet::new();
    for (rel, path) in files {
        let code = production_code(&rel, &std::fs::read_to_string(&path).unwrap());
        for needle in ["eprintln!", "eprint!", "io::stderr", "io::Stderr"] {
            if code.contains(needle) {
                observed.insert(rel.clone());
            }
        }
        // Grouped import: `use std::io::{stderr, Write};`.
        if code.lines().any(|l| l.contains("io::{") && l.to_lowercase().contains("stderr")) {
            observed.insert(rel.clone());
        }
    }
    let allowed: BTreeSet<String> = STDERR_WRITERS.iter().map(|(f, _)| f.to_string()).collect();
    let added: Vec<_> = observed.difference(&allowed).collect();
    let gone: Vec<_> = allowed.difference(&observed).collect();
    assert!(
        added.is_empty(),
        "direct stderr write(s) in {added:#?}: a full, unread stderr pipe blocks them. Use gazedeck_core::logging::enqueue_stderr_line or orchestrator::log."
    );
    assert!(gone.is_empty(), "STDERR_WRITERS lists file(s) that no longer write stderr: {gone:#?}");
}

#[test]
fn every_panic_catch_is_declared() {
    let mut files = Vec::new();
    for src in ["core/src", "analysis/src", "app/src", "tauri/src"] {
        workspace_files(src, &mut files);
    }
    let mut observed = BTreeMap::new();
    for (rel, path) in files {
        let code = production_code(&rel, &std::fs::read_to_string(&path).unwrap());
        let n = code.matches("catch_unwind").count() + code.matches("spawn_blocking").count();
        if n > 0 {
            observed.insert(rel, n);
        }
    }
    let declared: BTreeMap<String, usize> = KNOWN_CATCH_SITES.iter().map(|(f, n, _)| (f.to_string(), *n)).collect();
    let differ: Vec<_> = observed
        .iter()
        .filter(|(f, n)| declared.get(*f) != Some(*n))
        .map(|(f, n)| format!("{f}: {n} catch(es), declared {:?}", declared.get(f)))
        .collect();
    assert!(
        differ.is_empty(),
        "undeclared panic catch(es): {differ:#?}. A caught panic must count into integrity.stream_panics or reach the operator as an Err; then set the KNOWN_CATCH_SITES entry with where it goes."
    );
    let stale: Vec<_> = declared.keys().filter(|f| !observed.contains_key(*f)).collect();
    assert!(stale.is_empty(), "KNOWN_CATCH_SITES lists file(s) that catch no panic: {stale:#?}; delete the entry");
}
