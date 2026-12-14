//! The module graph is a stated shape, not an emergent one.
//!
//! Complements `vendor_isolation.rs`: which module may reach which. Without it the
//! graph drifts one import at a time (one line in a 500-line file inverted
//! `network -> pipeline`).
//!
//! The table is exhaustive and every edge carries its reason. A new edge fails, and
//! so does a stale one.
//!
//! Doc comments and `#[cfg(test)]` bodies are stripped before matching. A doc link is
//! not a coupling, and a test may reach upward for a round-trip (`camera/project.rs`
//! solves back through `vision::pnp`).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Every top-level module the graph is stated over.
const MODULES: &[&str] = &[
    "analysis",
    "camera",
    "clock",
    "current",
    "decode",
    "device",
    "egress",
    "live",
    "projection",
    "recording",
    "recording_format",
    "rtsp",
    "surface",
    "telemetry",
    "trackers",
    "validation",
    "vision",
];

/// `(from, to, why)`: every edge that may exist.
const ALLOWED: &[(&str, &str, &str)] = &[
    // ── the leaves: which clock, what is current, what the disk format is ───
    ("rtsp", "clock", "every Sender Report is pushed into the media's RtpClock; every packet leaves stamped with a DeviceTime"),
    ("device", "clock", "DeviceTime on every TrackerPacket; the telemetry snapshots an RtpClock's window and pairs"),
    ("decode", "clock", "DeviceTime on every decoded frame"),
    ("vision", "clock", "DeviceTime on every registration"),
    ("live", "clock", "DeviceTime on every projected sample; host_wall_s stamps the emission"),
    ("egress", "clock", "host_wall_s stamps every inbound consumer frame on arrival"),
    ("recording", "clock", "DeviceTime in every row; host_wall_s in every envelope"),
    ("validation", "clock", "DeviceTime on the samples the classifier orders"),
    ("analysis", "clock", "DeviceTime in every row it re-reads; the probe exchange guard applied offline"),
    ("recording_format", "clock", "DeviceTime is the type of every device_ts column; ClockProbeRow is the ProbeExchangeRecord"),
    ("recording_format", "vision", "LiveConfig carries the profile's DetectionConfig verbatim (4.1); the engine's FallbackConfig went the other way in 4.12"),
    ("projection", "recording_format", "ProjectionConfig is the contract's struct; the stage runs on it and reports it (format 4.1)"),
    ("decode", "recording_format", "DecodeConfig is the contract's struct; the decoder owns its default (format 4.1)"),
    ("live", "current", "reads the current recording and the current broadcaster per gaze batch, never a spawn-time snapshot"),
    ("egress", "current", "the broadcaster reads the current recording per inbound frame"),
    ("recording", "recording_format", "the writer writes the contract's rows under the contract's file names"),
    ("analysis", "recording_format", "re-reads a finished recording through the contract alone, never through the writer"),

    // ── telemetry: what a device's stages count, below every stage that writes it ──
    ("telemetry", "clock", "snapshots an RtpClock's window and pairs; keeps the probe exchanges"),
    ("telemetry", "rtsp", "RtpAccounting: the received and lost counts of one media's session"),
    ("device", "recording_format", "DeviceType is the contract's enum (the vendor identity every manifest spells); device re-exports it beside the blueprint that carries it"),
    ("device", "telemetry", "the stream loop, pump and gaze stage count into the device's DeviceTelemetry; the supervisor writes each stream's link"),
    ("decode", "telemetry", "the decode stage counts raw-NAL drops, access-unit closes, decoder fallbacks and handoff drops, and names the decoder in use"),
    ("trackers", "telemetry", "a vendor's parse refuses a payload as a GazeRefusal; its clock query fills TimeEchoSample"),
    ("recording_format", "telemetry", "DeviceRegistration carries the DeviceTelemetry handle the footer drains"),
    ("live", "telemetry", "the device's live state shows DeviceLink; the projection task reads the probe offset"),

    // ── the domain model: optics, the surface, the packets ──────────────────
    ("vision", "camera", "the registration stage runs on the camera model: undistort corners, project the surface back"),
    ("vision", "surface", "registration pairs detected corners with the surface's tag layout and projects its outline and targets"),
    ("validation", "surface", "targets, and the surface coordinate types the scorer works in"),
    ("recording_format", "camera", "DeviceRegistration carries the CalibrationData the manifest records per device"),
    ("recording_format", "surface", "DeviceRegistration snapshots the validation targets; CapturedEpisode carries them in mm"),
    ("device", "vision", "the scene stage's channel carries SceneRegistration; the blueprint carries the camera's calibration"),
    ("decode", "camera", "the decode stage builds the registration stage from the device's calibration"),
    ("decode", "surface", "and from the surface it registers"),
    ("trackers", "camera", "a tracker publishes its scene camera's CalibrationData (the Neon reads calibration.bin; the G3 reads a recording's recording.g3)"),
    ("live", "vision", "consumes SceneRegistration and hands the overlay to the live state"),
    ("live", "surface", "projects into surface coordinates and normalises by the surface's size"),
    ("recording", "surface", "the manifest snapshots the surface's targets"),

    // ── transport and codec ─────────────────────────────────────────────────
    ("decode", "rtsp", "depacketises the RTP payloads the session yields"),
    ("decode", "vision", "hands decoded frames to the registration stage on a latest-wins worker"),

    // ── the tracker seam ────────────────────────────────────────────────────
    ("device", "rtsp", "the sessions a tracker opens are RTSP sessions"),
    ("device", "decode", "the stream loop builds one DecodeStage per scene-carrying stream"),
    ("device", "camera", "the gaze stage undistorts before emitting"),
    ("trackers", "device", "a vendor implements device::Tracker; trackers::catalogue is the one dispatch point from a DeviceType to its driver"),
    ("trackers", "rtsp", "both vendors speak RTSP"),
    ("trackers", "decode", "fuzz_target (cfg(any(test, fuzzing)) only) drives annex_b_nal_bodies on the same bytes the decode stage splits"),
    ("trackers", "vision", "start_driver hands the RegistrationSetup a device is started from to the vendor's driver"),

    // ── recording ───────────────────────────────────────────────────────────
    ("recording", "telemetry", "records per-device telemetry and the clock provenance behind every timestamp"),

    // ── projection: the gaze ray against the registered plane ───────────────
    ("projection", "clock", "DeviceTime on every pose and every sample; the anchor is chosen by device time, never arrival"),
    ("projection", "camera", "K⁻¹ on the undistorted gaze pixel; the pose it intersects is a camera pose"),
    ("projection", "device", "projects GazeSample, the gaze stage's output"),
    ("projection", "vision", "installs SceneRegistration as the anchor after the acceptance gate"),
    ("projection", "surface", "each surface's extent (SurfaceSize) decides which plane a gaze sample landed on"),
    ("live", "projection", "the per-device flow drives the projection stage per gaze batch"),
    ("analysis", "projection", "offline re-anchoring reuses SurfacePose and the gates; never a second copy of the arithmetic"),
    ("analysis", "surface", "offline re-anchoring picks the plane a sample landed on by the same SurfaceSize extents as live"),

    // ── the live flow and what leaves ───────────────────────────────────────
    ("live", "device", "consumes DeviceStreams"),
    ("live", "recording", "writes rows through the EvidenceSlot"),
    ("live", "egress", "broadcasts each projected sample"),
    ("egress", "recording", "consumer echoes and notes are evidence rows. This is the whole of output's upward reach"),
    ("egress", "surface", "a gazedeck-gaze/1 frame holds one record per surface, so its fixed record array is MAX_SURFACES long"),

    // ── offline ─────────────────────────────────────────────────────────────
    ("analysis", "vision", "RecordedSetup rebuilds, from a recording's manifest, the RegistrationSetup its devices were started from"),
    ("analysis", "camera", "RecordedLens reads the recorded lens model into the CalibrationData the benches re-run detection and projection with"),
    ("analysis", "decode", "the gazeMapper export splits the recorded Annex B stream with the decoder's own splitter"),
    ("analysis", "validation", "classifies fixations with the same I2MC the live path runs; the gazeMapper export codes the nodding step with the live score's NodBoundary; fixation and export reports carry the episode artefact's verdict"),
    ("validation", "camera", "converts visual angles to surface millimetres"),
    ("validation", "recording", "episodes are written as evidence"),
    ("validation", "projection", "the episode scores its nodding task with TargetLag, SceneLag's head turn and the live pose-acceptance rule"),
];

fn core_src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

/// The desktop shell's Rust half. Outside the graph; it consumes the crate.
fn shell_src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tauri/src")
}

/// The application layer. Outside the graph; every session action passes through here.
fn app_src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../app/src")
}

/// Workspace-relative with `/`, as the other structure scans name files.
fn rel(p: &Path) -> String {
    let core = Path::new(env!("CARGO_MANIFEST_DIR"));
    let s = if let Ok(r) = p.strip_prefix(core.join("..")) {
        r.to_string_lossy().into_owned()
    } else if let Some(r) = core.parent().and_then(|ws| p.strip_prefix(ws).ok()) {
        r.to_string_lossy().into_owned()
    } else {
        p.to_string_lossy().into_owned()
    };
    s.replace('\\', "/")
}

#[test]
fn structure_paths_are_workspace_relative() {
    assert_eq!(rel(&app_src().join("orchestrator.rs")), "app/src/orchestrator.rs");
    assert_eq!(rel(&core_src().join("lib.rs")), "core/src/lib.rs");
    assert_eq!(rel(&shell_src().join("main.rs")), "tauri/src/main.rs");
}

/// Which of this crate's modules `dir` names.
fn modules_reached(dir: &Path) -> BTreeSet<String> {
    let files = production_files(dir);
    assert!(
        !files.is_empty(),
        "{} is where this test expects sources",
        dir.display()
    );

    let candidates: Vec<&str> = MODULES
        .iter()
        .copied()
        .chain(["logging", "error"])
        .collect();
    let mut observed = BTreeSet::new();
    for file in files {
        let code = production_code(
            &rel(&file),
            &std::fs::read_to_string(&file).expect("readable"),
        );
        for m in &candidates {
            if names_module(&code, "gazedeck_core", m) {
                observed.insert((*m).to_string());
            }
        }
        // `analysis` is its own crate (`gazedeck-analysis`), still one module of the graph.
        if code.contains("gazedeck_analysis::") {
            observed.insert("analysis".to_string());
        }
    }
    observed
}

/// Compare a consumer's observed reach against its declaration; fails on new and stale edges.
fn assert_declared(who: &str, observed: &BTreeSet<String>, declared: &[(&str, &str)]) {
    let allowed: BTreeSet<String> = declared.iter().map(|(m, _)| (*m).to_string()).collect();
    let added: Vec<_> = observed.difference(&allowed).collect();
    let gone: Vec<_> = allowed.difference(observed).collect();
    assert!(
        added.is_empty(),
        "{who} reaches for module(s) it does not declare: {added:?}"
    );
    assert!(
        gone.is_empty(),
        "{who} declares module(s) it no longer uses: {gone:?}"
    );
}

/// Production code of a source file (comments and every `#[cfg(test)]` item stripped):
/// the one scanner every structure test shares, `support/production_code.rs`.
#[path = "support/production_code.rs"]
mod production_code;
use production_code::production_code;

/// Which files are production code (a module declared under `#[cfg(test)]` in its parent is
/// not): the file selection the structure scans share, `support/production_files.rs`.
#[path = "support/production_files.rs"]
mod production_files;
use production_files::production_files;

/// Whether `code` names `root::module` as a path. A substring match would let
/// `crate::recording_format` count as an edge to `recording`.
fn names_module(code: &str, root: &str, module: &str) -> bool {
    let needle = format!("{root}::{module}");
    let mut from = 0;
    while let Some(i) = code[from..].find(&needle) {
        let end = from + i + needle.len();
        let next = code[end..].chars().next();
        if !next.is_some_and(|c| c.is_alphanumeric() || c == '_') {
            return true;
        }
        from = end;
    }
    false
}

/// Every `from -> to` edge the code under `src` actually has. One walk of the whole root:
/// a `#[cfg(test)] mod t;` in `m.rs` then gates `m/t.rs`. A file's module = first path
/// component (`m.rs` or `m/...`); files outside MODULES (lib.rs) add no edge.
fn observed_edges(src: &Path) -> BTreeSet<(String, String)> {
    let mut edges = BTreeSet::new();
    for file in production_files(src) {
        let under = file.strip_prefix(src).expect("under src");
        let first = under.components().next().expect("non-empty").as_os_str().to_string_lossy();
        let first = first.strip_suffix(".rs").unwrap_or(&first);
        let Some(&m) = MODULES.iter().find(|&&m| m == first) else {
            continue;
        };
        let code = production_code(
            &rel(&file),
            &std::fs::read_to_string(&file).expect("readable"),
        );
        for &other in MODULES {
            if other != m && names_module(&code, "crate", other) {
                edges.insert((m.to_string(), other.to_string()));
            }
        }
    }
    edges
}

/// The edges of `analysis`, a crate of its own (`gazedeck-analysis`): every engine module
/// its production code names through `gazedeck_core`.
fn analysis_edges() -> BTreeSet<(String, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../analysis/src");
    let mut edges = BTreeSet::new();
    for file in production_files(&src) {
        let code = production_code(&rel(&file), &std::fs::read_to_string(&file).expect("readable"));
        for &other in MODULES {
            if other != "analysis" && names_module(&code, "gazedeck_core", other) {
                edges.insert(("analysis".to_string(), other.to_string()));
            }
        }
    }
    edges
}

#[test]
fn a_test_gated_submodule_of_a_single_file_module_adds_no_edge() {
    let (m, other) = (MODULES[0], MODULES[1]);
    let edges = |gate: &str| {
        let dir = std::env::temp_dir().join(format!(
            "gazedeck-layering-gated-{}-{}",
            gate.len(),
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(m)).unwrap();
        std::fs::write(dir.join(format!("{m}.rs")), format!("{gate}mod t;\n")).unwrap();
        std::fs::write(dir.join(m).join("t.rs"), format!("use crate::{other}::X;\n")).unwrap();
        let e = observed_edges(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        e.contains(&(m.to_string(), other.to_string()))
    };
    assert!(!edges("#[cfg(test)]\n"), "{m}/t.rs is test code: no {m} -> {other} edge");
    assert!(edges(""), "{m}/t.rs is production: {m} -> {other} edge");
}

/// The stated graph is layered: no module reaches itself through others, so
/// each can be read, tested and (one day) built without what sits above it.
#[test]
fn the_module_graph_has_no_cycle() {
    let mut left: BTreeSet<&str> = MODULES.iter().copied().collect();
    loop {
        let free: Vec<&str> =
            left.iter().copied().filter(|m| !ALLOWED.iter().any(|(from, to, _)| from == m && left.contains(to))).collect();
        if free.is_empty() {
            break;
        }
        for m in free {
            left.remove(m);
        }
    }
    assert!(
        left.is_empty(),
        "the layering table holds a cycle among {left:?}. An edge closing a cycle is not added with a reason: \
         move what the lower module needs below both, or hand it in from above."
    );
}

#[test]
fn the_module_graph_is_the_one_that_is_written_down() {
    let mut observed = observed_edges(&core_src());
    observed.extend(analysis_edges());
    let allowed: BTreeSet<(String, String)> = ALLOWED
        .iter()
        .map(|(f, t, _)| (f.to_string(), t.to_string()))
        .collect();

    let added: Vec<_> = observed.difference(&allowed).collect();
    let gone: Vec<_> = allowed.difference(&observed).collect();

    assert!(
        added.is_empty(),
        "new module edge(s) not in the layering table: {added:?}\n\
         Either the edge is wrong and the import should move, or the edge is \
         right and belongs in ALLOWED with the reason it exists. Do not add it \
         without the reason: the reason is the part a reader needs."
    );
    assert!(
        gone.is_empty(),
        "the layering table claims edge(s) the code no longer has: {gone:?}\n\
         Delete them. A stale allow-list is a false statement about the crate, \
         and it is how the list stops being read."
    );
}

/// `rtsp` is the bottom of the graph and must stay there.
#[test]
fn the_transport_layer_depends_on_nothing_above_it() {
    let upward: Vec<_> = observed_edges(&core_src())
        .into_iter()
        .filter(|(from, to)| from == "rtsp" && to != "clock")
        .collect();
    assert!(
        upward.is_empty(),
        "rtsp reaches upward: {upward:?}. It owns a socket, an SDP description \
         and a clock; anything it needs from above belongs in its caller."
    );
}

/// What the desktop shell may reach for.
///
/// Three entries, all signatures: two type names in `#[tauri::command]` parameters and
/// the stderr drain a binary installs. Session decisions live in `gazedeck-app`, not the GUI.
/// A command needing a fourth module has a body that stopped being marshalling.
const SHELL_ALLOWED: &[(&str, &str)] = &[
    (
        "analysis",
        "OfflineFixationConfig, named in set_offline_fixation_config's signature",
    ),
    (
        "logging",
        "init_stderr_logger -- channel 3's drain, installed by the binary and never by a library",
    ),
    (
        "surface",
        "ValidationTarget, named in the target-generation command's signature",
    ),
];

/// What the application layer may reach for.
///
/// The crate's real public surface. Large by nature; the point is that it is stated
/// where a GUI cannot quietly add to it.
const APP_ALLOWED: &[(&str, &str)] = &[
    ("trackers", "the one dispatch point from a DeviceType: start_driver, ping_device, probe_device, discover_devices, spec_for"),
    ("telemetry", "each activation owns its DeviceTelemetry; the status ticker reads DeviceLink from it"),
    ("vision", "config: a profile holds the one DetectionConfig its surfaces are read with and builds the RegistrationSetup a device is started from"),
    (
        "analysis",
        "recorded sessions: fixations, delivery latency, reports",
    ),
    (
        "camera",
        "the calibration cache keeps each unit's CalibrationData and says where it came from",
    ),
    (
        "clock",
        "host_wall_s stamps the moment a validation episode is scored",
    ),
    (
        "current",
        "the recording and broadcaster holders every pipeline reads per event",
    ),
    (
        "decode",
        "DecodeConfig::default, recorded into the manifest's LiveConfig",
    ),
    (
        "recording_format",
        "LiveConfig, the tunables in force, built at recording start",
    ),
    ("device", "stream loop, discovery, telemetry, live state"),
    ("recording", "session lifecycle and the journal"),
    (
        "projection",
        "the stage each activation builds, and its refusal counters",
    ),
    (
        "logging",
        "wires DeviceLogFn into the client's event sink; every stderr line goes through its queue",
    ),
    (
        "egress",
        "starts and stops the broadcaster and the frame socket",
    ),
    ("live", "spawns and stops the per-device flow"),
    (
        "surface",
        "the surface a profile is built around, and its validation targets",
    ),
    ("validation", "episode control and scoring"),
];

#[test]
fn the_shell_reaches_only_for_what_it_declares() {
    assert_declared("the shell", &modules_reached(&shell_src()), SHELL_ALLOWED);
}

#[test]
fn the_application_layer_reaches_only_for_what_it_declares() {
    assert_declared(
        "the application layer",
        &modules_reached(&app_src()),
        APP_ALLOWED,
    );
}

/// Test seams exist in core only under `test-hooks`, which the app enables for its dev builds
/// alone; the workspace gate unifies it on, so a production call would first fail at release.
/// Definitions (`fn x_for_tests`) are allowed, any other mention fails.
#[test]
fn production_code_never_calls_a_test_seam() {
    fn is_ident(c: u8) -> bool {
        c.is_ascii_alphanumeric() || c == b'_'
    }
    for dir in [core_src(), app_src(), shell_src()] {
        for file in production_files(&dir) {
            let code = production_code(
                &rel(&file),
                &std::fs::read_to_string(&file).expect("readable"),
            );
            let bytes = code.as_bytes();
            for (at, _) in code.match_indices("_for_tests") {
                let mut i = at;
                while i > 0 && is_ident(bytes[i - 1]) {
                    i -= 1;
                }
                let before = code[..i].trim_end().as_bytes();
                let definition = before.ends_with(b"fn")
                    && (before.len() == 2 || !is_ident(before[before.len() - 3]));
                assert!(definition, "{} names a `_for_tests` seam outside its definition", file.display());
            }
        }
    }
}

/// The refusal of offline jobs during a session lives on `GazeDeck`'s methods; a client
/// (desktop shell or CLI) calling the free functions would skip it.
#[test]
fn clients_reach_offline_jobs_only_through_gazedeck() {
    fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                rs_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let mut files = Vec::new();
    rs_files(&shell_src(), &mut files);
    rs_files(&app_src().join("bin"), &mut files);
    for f in files {
        let code = std::fs::read_to_string(&f).unwrap();
        // Any mention counts: a `use` makes the call bare.
        for name in [
            "compute_fixations",
            "compute_delivery",
            "export_for_gazemapper",
        ] {
            assert!(
                !code.contains(name),
                "{} names offline::{name}, skipping the session refusal",
                f.display()
            );
        }
    }
}

/// The shell is a client, and a client that can reach the engine directly will.
///
/// Stated as a count; the list is `SHELL_ALLOWED`. Ten modules is an application,
/// three is a client.
#[test]
fn the_shell_stays_smaller_than_the_application_layer_it_drives() {
    let shell = modules_reached(&shell_src());
    let app = modules_reached(&app_src());
    assert!(
        shell.len() < app.len() / 2,
        "the shell reaches {} of gazedeck-core's modules against the application layer's {}. \
         A client that reaches nearly as far as the layer it drives is not a client -- \
         application logic has moved back into the GUI. Reached: {shell:?}",
        shell.len(),
        app.len(),
    );
}

// ── The GUI's feature stores (tauri/app/lib/<feature>/) ──────────────────────
//
// One store per feature, in one order. A file of a feature (store or plain helper,
// at any depth of its folder) imports only features below it, so a lower store
// never reads a higher one's state and the singletons cannot form an import cycle
// (a cycle reads a store as `undefined` while another is constructed). A lower
// action with a consequence above it exposes a single-slot registration instead
// (`profiles.setActiveChangeReaction`). Components (`.svelte`) may import any store
// and are not scanned.

mod gui_feature_stores {
    use std::path::{Path, PathBuf};

    /// Lowest first. A feature may import only features to its left.
    const GUI_FEATURE_ORDER: &[&str] = &[
        "toasts",
        "devices",
        "profiles",
        "sessions",
        "validation",
        "recorder",
        "shell",
    ];

    /// `(from, to, why)`: every feature-to-feature import that may exist.
    #[rustfmt::skip]
    const GUI_STORE_EDGES: &[(&str, &str, &str)] = &[
        ("devices", "toasts", "a failed forget is said"),
        ("profiles", "toasts", "a switch, create, import, delete or export is said"),
        ("sessions", "toasts", "a refused folder or restore is said"),
        ("sessions", "devices", "offline work waits for a session; the recording being written is left out"),
        ("sessions", "profiles", "the list is scoped to the active profile; restore applies a profile"),
        ("validation", "toasts", "every episode outcome is said"),
        ("validation", "devices", "episodes are per device; the backend's count rides on the evidence"),
        ("validation", "profiles", "targets and the validation surface come from the active profile"),
        ("recorder", "toasts", "start, cancel, mark and stop outcomes are said"),
        ("recorder", "devices", "a start sends the listed devices; Stop reads the evidence"),
        ("recorder", "profiles", "registers the label reaction; a start re-reads the profile"),
        ("recorder", "sessions", "the label seed reads the newest recording; Stop reloads the list"),
        ("recorder", "validation", "writes busy, the clock and the held status; Stop clears the episodes"),
        ("shell", "toasts", "device:log; the test hook"),
        ("shell", "devices", "the status poll and the device events"),
        ("shell", "profiles", "boot reads the profiles first; the screen"),
        ("shell", "sessions", "boot reads the session list after the active profile"),
        ("shell", "validation", "a live state reaches validation after devices"),
        ("shell", "recorder", "the label seed at boot, warm-up events, the loss count, the screen"),
    ];

    fn gui_lib() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../tauri/app/lib")
    }

    /// Every `.ts` file (stores are `.svelte.ts`) under `dir`, at any depth.
    fn ts_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                ts_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "ts") {
                out.push(p);
            }
        }
    }

    /// The module specifiers a TypeScript file imports (`from "x"`, `import "x"`, `import("x")`).
    /// Plain text: a specifier in a comment and an `import type` both count as edges (fails safe).
    fn import_specifiers(code: &str) -> Vec<String> {
        let mut out = Vec::new();
        for marker in [
            "from \"",
            "from '",
            "import \"",
            "import '",
            "import(\"",
            "import('",
        ] {
            let quote = marker.chars().last().unwrap_or('"');
            let mut rest = code;
            while let Some(i) = rest.find(marker) {
                let after = &rest[i + marker.len()..];
                if let Some(end) = after.find(quote) {
                    out.push(after[..end].to_string());
                }
                rest = after;
            }
        }
        out
    }

    /// The feature folder a specifier imported from `file` lands in, if any.
    fn feature_of_import(lib: &Path, file: &Path, spec: &str) -> Option<String> {
        let parts: Vec<String> = if let Some(rest) = spec.strip_prefix("$lib/") {
            rest.split('/').map(str::to_string).collect()
        } else if spec.starts_with("./") || spec.starts_with("../") {
            let mut parts: Vec<String> = file
                .parent()?
                .strip_prefix(lib)
                .ok()?
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            for seg in spec.split('/') {
                match seg {
                    "." | "" => {}
                    ".." => {
                        parts.pop()?;
                    }
                    s => parts.push(s.to_string()),
                }
            }
            parts
        } else {
            return None;
        };
        // A file directly under lib/ (api, types, tone) is no feature.
        if parts.len() < 2 {
            return None;
        }
        GUI_FEATURE_ORDER
            .contains(&parts[0].as_str())
            .then(|| parts[0].clone())
    }

    /// `(from, to, file)`: each import of one feature by a file of another, the file
    /// relative to `lib` with `/`.
    fn gui_feature_imports(lib: &Path) -> Vec<(String, String, String)> {
        let mut out = Vec::new();
        for feature in GUI_FEATURE_ORDER {
            let mut files = Vec::new();
            ts_files(&lib.join(feature), &mut files);
            files.sort();
            for file in files {
                let code = std::fs::read_to_string(&file).unwrap_or_default();
                let rel = file
                    .strip_prefix(lib)
                    .unwrap_or(&file)
                    .to_string_lossy()
                    .replace('\\', "/");
                for spec in import_specifiers(&code) {
                    if let Some(to) = feature_of_import(lib, &file, &spec) {
                        if to != *feature {
                            out.push(((*feature).to_string(), to, rel.clone()));
                        }
                    }
                }
            }
        }
        out
    }

    /// Every way the tree under `lib` breaks the order or the table, one line each.
    fn gui_store_violations(lib: &Path, declared: &[(&str, &str, &str)]) -> Vec<String> {
        let rank = |f: &str| GUI_FEATURE_ORDER.iter().position(|x| *x == f);
        let mut errors = Vec::new();
        for (from, to, _) in declared {
            if !(rank(to).is_some() && rank(from) > rank(to)) {
                errors.push(format!(
                    "GUI_STORE_EDGES lists {from} -> {to}, which does not point to a lower feature"
                ));
            }
        }
        let imports = gui_feature_imports(lib);
        for (from, to, file) in &imports {
            if rank(to) > rank(from) {
                errors.push(format!(
                    "{file}: imports {to}, which is above {from} in GUI_FEATURE_ORDER"
                ));
            } else if !declared.iter().any(|(f, t, _)| f == from && t == to) {
                errors.push(format!(
                    "{file}: imports {to}, an edge {from} -> {to} missing from GUI_STORE_EDGES"
                ));
            }
        }
        for (from, to, _) in declared {
            if !imports.iter().any(|(f, t, _)| f == from && t == to) {
                errors.push(format!("GUI_STORE_EDGES lists {from} -> {to}, but no file of {from} imports {to} (stale)"));
            }
        }
        errors
    }

    #[test]
    fn gui_feature_stores_reach_only_declared_lower_features() {
        let lib = gui_lib();
        for feature in GUI_FEATURE_ORDER {
            let store = lib.join(feature).join(format!("{feature}.svelte.ts"));
            assert!(
                store.is_file(),
                "the {feature} store is missing: {}",
                store.display()
            );
        }
        let errors = gui_store_violations(&lib, GUI_STORE_EDGES);
        assert!(
            errors.is_empty(),
            "the GUI feature stores break their order:\n{}",
            errors.join("\n")
        );
    }

    /// A throwaway `lib/` with the given files, removed on drop.
    struct FakeLib(PathBuf);

    impl FakeLib {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("gazedeck-layering-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            for (path, code) in files {
                let p = dir.join(path);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, code).unwrap();
            }
            FakeLib(dir)
        }
    }

    impl Drop for FakeLib {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_upward_gui_store_import_is_refused() {
        let lib = FakeLib::new(
            "upward",
            &[(
                "profiles/profiles.svelte.ts",
                "import { recorder } from \"../recorder/recorder.svelte\";\n",
            )],
        );
        let errors = gui_store_violations(&lib.0, &[]);
        let want = "profiles/profiles.svelte.ts: imports recorder, which is above profiles in GUI_FEATURE_ORDER";
        assert_eq!(errors, [want]);
    }

    #[test]
    fn an_undeclared_gui_store_import_is_refused() {
        let lib = FakeLib::new(
            "undeclared",
            &[(
                "sessions/sessions.svelte.ts",
                "import { profiles } from \"$lib/profiles/profiles.svelte\";\n",
            )],
        );
        let errors = gui_store_violations(&lib.0, &[]);
        let want = "sessions/sessions.svelte.ts: imports profiles, an edge sessions -> profiles missing from GUI_STORE_EDGES";
        assert_eq!(errors, [want]);
        assert!(gui_store_violations(&lib.0, &[("sessions", "profiles", "test")]).is_empty());
    }

    #[test]
    fn a_stale_gui_store_edge_is_refused() {
        let lib = FakeLib::new(
            "stale",
            &[(
                "sessions/sessions.svelte.ts",
                "import * as api from \"../api\";\n",
            )],
        );
        let errors = gui_store_violations(&lib.0, &[("sessions", "profiles", "test")]);
        let want = "GUI_STORE_EDGES lists sessions -> profiles, but no file of sessions imports profiles (stale)";
        assert_eq!(errors, [want]);
    }

    #[test]
    fn an_upward_import_from_a_feature_helper_is_refused() {
        let lib = FakeLib::new(
            "helper",
            &[
                (
                    "profiles/profiles.svelte.ts",
                    "import { lookup } from \"./helper\";\n",
                ),
                (
                    "profiles/helper.ts",
                    "import { recorder } from \"$lib/recorder/recorder.svelte\";\n",
                ),
                (
                    "profiles/deep/nested.ts",
                    "import { recorder } from \"../../recorder/recorder.svelte\";\n",
                ),
            ],
        );
        let errors = gui_store_violations(&lib.0, &[]);
        assert_eq!(
        errors,
        [
            "profiles/deep/nested.ts: imports recorder, which is above profiles in GUI_FEATURE_ORDER",
            "profiles/helper.ts: imports recorder, which is above profiles in GUI_FEATURE_ORDER",
        ]
    );
    }
}

// The GUI formats and lays out; every rule is the app's (`check_profile` answers the profile
// editor). A hand copy of a Rust rule in `tauri/app/lib` drifts silently when Rust changes, so a
// const named as a Rust `pub const` of core or app, or text saying it mirrors Rust, fails here.

mod gui_rule_copies {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    use super::{app_src, core_src, production_code, production_files};

    /// `(file under tauri/app/lib, why)`: copies found when the guard came in, each filed. Shrinks only.
    const KNOWN_GUI_RULE_COPIES: &[(&str, &str)] = &[];

    /// Generated from Rust (bless), never hand-written: their doc comments may name Rust.
    const GENERATED: &[&str] = &["types.ts", "api.ts"];

    /// What a GUI line may copy from Rust.
    struct RustRules {
        /// Item-level `pub const` names (an associated or macro const is indented, and too generic).
        consts: BTreeSet<String>,
        /// `pub const fn` names holding '_' (any indent; `new`-like names too generic).
        const_fns: BTreeSet<String>,
        /// Every vendor's default control port: typed-address rule (`TypedAddress::parse`).
        ports: Vec<u16>,
    }

    fn ident(s: &str) -> String {
        s.chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect()
    }

    fn rust_rules() -> RustRules {
        let mut consts = BTreeSet::new();
        let mut const_fns = BTreeSet::new();
        for src in [core_src(), app_src()] {
            for file in production_files(&src) {
                let text = std::fs::read_to_string(&file).unwrap_or_default();
                for line in production_code(&super::rel(&file), &text).lines() {
                    if let Some(rest) = line.trim_start().strip_prefix("pub const fn ") {
                        let name = ident(rest);
                        if name.contains('_') {
                            const_fns.insert(name);
                        }
                    } else if let Some(rest) = line.strip_prefix("pub const ") {
                        consts.insert(ident(rest));
                    }
                }
            }
        }
        RustRules { consts, const_fns, ports: vendor_ports() }
    }

    fn vendor_ports() -> Vec<u16> {
        use gazedeck_core::device::DeviceType;
        const ALL: [DeviceType; 2] = [DeviceType::Neon, DeviceType::TobiiG3];
        ALL.iter()
            .map(|v| match v {
                // Exhaustive: a new vendor stops this guard building until it is added to `ALL`.
                DeviceType::Neon | DeviceType::TobiiG3 => v.default_control_port(),
            })
            .collect()
    }

    fn is_ident_char(c: char) -> bool {
        c.is_alphanumeric() || c == '_'
    }

    /// `name` in `line` as a whole identifier.
    fn names(line: &str, name: &str) -> bool {
        line.match_indices(name).any(|(i, _)| {
            !line[..i].chars().last().is_some_and(is_ident_char)
                && !line[i + name.len()..].chars().next().is_some_and(is_ident_char)
        })
    }

    /// A port word (`port` at identifier start, or `Port`) and a bare number token `port` (`w-80`, `1.80` are not).
    fn names_port(line: &str, port: u16) -> bool {
        let word = line.contains("Port")
            || line
                .match_indices("port")
                .any(|(i, _)| !line[..i].chars().last().is_some_and(is_ident_char));
        let bounded = |c: Option<char>| {
            c.is_none_or(|c| !(c.is_ascii_alphanumeric() || "_./-".contains(c)))
        };
        let num = port.to_string();
        word && line.match_indices(&num).any(|(i, _)| {
            bounded(line[..i].chars().last()) && bounded(line[i + num.len()..].chars().next())
        })
    }

    fn gui_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                gui_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "ts" || x == "svelte") {
                out.push(p);
            }
        }
    }

    /// "mirror of Rust", "mirrors `x`", "mirrored from Rust" (any case).
    fn says_it_mirrors_rust(line: &str) -> bool {
        let lower = line.to_lowercase();
        lower.match_indices("mirror").any(|(i, _)| {
            let rest = &lower[i + "mirror".len()..];
            let rest = rest
                .strip_prefix("ed")
                .or_else(|| rest.strip_prefix('s'))
                .unwrap_or(rest);
            let Some(rest) = rest.strip_prefix(' ') else {
                return false;
            };
            let rest = rest
                .strip_prefix("of ")
                .or_else(|| rest.strip_prefix("from "))
                .unwrap_or(rest);
            rest.starts_with("rust") || rest.starts_with('`')
        })
    }

    /// `file:line: what` per copy under `lib`; `lib`'s own `types.ts`, `api.ts` skipped.
    fn gui_rule_copies(lib: &Path, rules: &RustRules) -> Vec<String> {
        let mut files = Vec::new();
        gui_files(lib, &mut files);
        files.sort();
        let mut out = Vec::new();
        for file in files {
            let rel = file
                .strip_prefix(lib)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            if GENERATED.contains(&rel.as_str()) {
                continue;
            }
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            for (n, line) in text.lines().enumerate() {
                let declared = line.match_indices("const ").filter_map(|(i, _)| {
                    let before = line[..i].chars().last();
                    let name: String = line[i + 6..]
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    before
                        .is_none_or(|c| !c.is_alphanumeric() && c != '_')
                        .then_some(name)
                });
                for name in declared.filter(|n| rules.consts.contains(n)) {
                    out.push(format!(
                        "{rel}:{}: const {name} copies the Rust pub const {name}",
                        n + 1
                    ));
                }
                for name in rules.const_fns.iter().filter(|f| names(line, f)) {
                    out.push(format!("{rel}:{}: names Rust const fn {name}; ask the app", n + 1));
                }
                for port in rules.ports.iter().filter(|p| names_port(line, **p)) {
                    out.push(format!(
                        "{rel}:{}: port {port} is a vendor default control port; ask the app",
                        n + 1
                    ));
                }
                if says_it_mirrors_rust(line) {
                    out.push(format!(
                        "{rel}:{}: says it mirrors Rust: {}",
                        n + 1,
                        line.trim()
                    ));
                }
            }
        }
        out
    }

    #[test]
    fn gui_lib_copies_no_rust_rule() {
        let lib = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tauri/app/lib");
        let rules = rust_rules();
        assert!(
            rules.consts.contains("MAX_SURFACES"),
            "the Rust const scan found nothing"
        );
        assert!(
            rules.const_fns.contains("default_control_port"),
            "the Rust const fn scan found nothing"
        );
        assert!(
            rules.ports.contains(&8080) && rules.ports.contains(&80),
            "{:?}",
            rules.ports
        );
        let found = gui_rule_copies(&lib, &rules);
        let known = |f: &String| {
            KNOWN_GUI_RULE_COPIES
                .iter()
                .any(|(k, _)| f.starts_with(&format!("{k}:")))
        };
        let new: Vec<&String> = found.iter().filter(|f| !known(f)).collect();
        assert!(
            new.is_empty(),
            "the GUI copies a Rust rule; ask the app (as the profile editor asks `check_profile`):\n{}",
            new.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n")
        );
        let stale: Vec<&str> = KNOWN_GUI_RULE_COPIES
            .iter()
            .map(|(k, _)| *k)
            .filter(|k| !found.iter().any(|f| f.starts_with(&format!("{k}:"))))
            .collect();
        assert!(
            stale.is_empty(),
            "stale KNOWN_GUI_RULE_COPIES entries; delete them, the list only shrinks: {stale:?}"
        );
    }

    #[test]
    fn gui_rule_copy_scan_flags_const_and_mirror_text() {
        let dir = std::env::temp_dir().join(format!(
            "gazedeck-layering-rule-copies-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let files = [
            ("profiles/limits.ts", "/** Mirror of Rust `MAX_SURFACES`. */\nexport const MAX_SURFACES = 8;\n"),
            ("profiles/Step.svelte", "<script>\n  // mirrored from Rust SurfaceSet::validate\n  const MY_MAX_SURFACES = 8;\n</script>\n"),
            ("profiles/clean.ts", "export const FIELD_ORDER = 1;\n// a mirror image of the preview\n"),
            ("profiles/spacing.ts", "// Mirrors `min_target_spacing_mm`.\nexport const GAP = 1;\n"),
            ("types.ts", "/** Mirrors `analysis::delivery::Percentiles`. */\nexport const MAX_SURFACES = 8;\n"),
            ("devices/Form.svelte", "<script>\n  // core DeviceType::default_control_port\n  manualPort = 8080;\n</script>\n"),
            ("ui/Box.svelte", "<div class=\"w-80\"></div>\n<script>export const n = 80;</script>\n"),
        ];
        for (path, code) in files {
            let p = dir.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, code).unwrap();
        }
        let rules = RustRules {
            consts: BTreeSet::from(["MAX_SURFACES".to_string()]),
            const_fns: BTreeSet::from(["default_control_port".to_string()]),
            ports: vec![8080, 80],
        };
        let found = gui_rule_copies(&dir, &rules);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            found,
            [
                "devices/Form.svelte:2: names Rust const fn default_control_port; ask the app",
                "devices/Form.svelte:3: port 8080 is a vendor default control port; ask the app",
                "profiles/Step.svelte:2: says it mirrors Rust: // mirrored from Rust SurfaceSet::validate",
                "profiles/limits.ts:1: says it mirrors Rust: /** Mirror of Rust `MAX_SURFACES`. */",
                "profiles/limits.ts:2: const MAX_SURFACES copies the Rust pub const MAX_SURFACES",
                "profiles/spacing.ts:1: says it mirrors Rust: // Mirrors `min_target_spacing_mm`.",
            ]
        );
    }
}

/// The bench replay gate (`ManifestFile::read_for_replay`, `RecordedSession::open_for_replay`)
/// reads a same-keys older format, whose recorded `gazes.surface` means another rule: only replay
/// tools outside the production crates may call it. A user-facing reader that adopted it would
/// mix meanings in the exported `surface` column. One scan over every production crate's code,
/// comments stripped (a doc mention is not a call); test files and `#[cfg(test)]` items are not
/// production. Known gap: a `use .. as` alias call is not matched, but its `use` line is.
#[test]
fn replay_gate_is_called_only_by_core_examples() {
    let ws = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let allowed = |rel: &str| rel.starts_with("core/src/recording_format/") || rel == "analysis/src/recorded_session.rs";
    let mut scanned = 0;
    let mut offenders = Vec::new();
    for root in [core_src(), ws.join("analysis/src"), app_src(), shell_src()] {
        for file in production_files(&root) {
            scanned += 1;
            let name = rel(&file);
            let code = production_code(&name, &std::fs::read_to_string(&file).expect("readable"));
            for token in ["read_for_replay", "open_for_replay"] {
                if code.contains(token) && !allowed(&name) {
                    offenders.push(format!("{name}: {token}"));
                }
            }
        }
    }
    assert!(scanned > 100, "scan found only {scanned} files: a root moved");
    assert!(offenders.is_empty(), "replay gate called from a production crate: {offenders:?}");
}

/// Reads of a manifest's file by code outside the gate: (a) a statement naming the file that reads
/// it, (b) `let <p> = ..join(<file>)..` then a later read taking `<p>` before the next `fn`.
/// Statements = `;`-split chunks, coarse: a block naming the file in a message beside a read of
/// another file is a false positive. Known gaps: a path passed through a helper or field, and a
/// listing helper handing out its raw `Value`.
fn raw_manifest_reads(code: &str) -> Vec<String> {
    const READS: [&str; 3] = ["read_to_string(", "fs::read(", "File::open("];
    let names_file = |s: &str| s.contains("MANIFEST_FILE") || s.contains("\"manifest.json\"");
    let chunks: Vec<&str> = code.split(';').collect();
    let mut found = Vec::new();
    for (i, chunk) in chunks.iter().enumerate() {
        if names_file(chunk) && READS.iter().any(|r| chunk.contains(r)) {
            found.push(chunk.trim().to_owned());
            continue;
        }
        let Some(bound) = chunk.split("let ").nth(1).filter(|rest| names_file(rest) && rest.contains("join(")) else { continue };
        let name: String = bound.trim_start_matches("mut ").chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        if name.is_empty() {
            continue;
        }
        let takes = |s: &str| {
            READS.iter().any(|r| {
                s.match_indices(r).any(|(at, _)| {
                    let arg = s[at + r.len()..].split(')').next().unwrap_or("");
                    arg.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| w == name)
                })
            })
        };
        for later in &chunks[i + 1..] {
            if later.contains("fn ") {
                break;
            }
            if takes(later) {
                found.push(format!("{}; {}", chunk.trim(), later.trim()));
                break;
            }
        }
    }
    found
}

#[test]
fn raw_manifest_reads_matches_both_shapes() {
    assert_eq!(raw_manifest_reads("let _ = std::fs::read_to_string(dir.join(MANIFEST_FILE));").len(), 1);
    assert_eq!(raw_manifest_reads("let path = dir.join(MANIFEST_FILE); let _ = std::fs::read_to_string(&path);").len(), 1);
    assert!(raw_manifest_reads("let path = dir.join(MANIFEST_FILE); fn f() { std::fs::read(&path) }").is_empty(), "another fn");
    assert!(raw_manifest_reads("write_atomically(&dir.join(MANIFEST_FILE), &bytes); std::fs::read(&other)").is_empty());
}

/// The listing alone reads a manifest raw: it lists every format. Every other reader goes through
/// `ManifestFile::read`, so nothing parses a field of a format this build refuses.
/// Production code of every crate, comments and tests stripped.
#[test]
fn manifest_is_read_raw_only_by_the_listing() {
    const KNOWN: &[&str] = &[];
    let ws = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let allowed = |rel: &str| rel.starts_with("core/src/recording_format/") || rel == "app/src/offline/listing.rs";
    let mut scanned = 0;
    let mut offenders = Vec::new();
    for root in [core_src(), ws.join("analysis/src"), app_src(), shell_src()] {
        for file in production_files(&root) {
            scanned += 1;
            let name = rel(&file);
            if allowed(&name) {
                continue;
            }
            let code = production_code(&name, &std::fs::read_to_string(&file).expect("readable"));
            if !raw_manifest_reads(&code).is_empty() {
                offenders.push(name);
            }
        }
    }
    assert!(scanned > 100, "scan found only {scanned} files: a root moved");
    let stale: Vec<&&str> = KNOWN.iter().filter(|k| !offenders.iter().any(|o| o == *k)).collect();
    assert!(stale.is_empty(), "stale KNOWN entries: {stale:?}");
    offenders.retain(|o| !KNOWN.contains(&o.as_str()));
    assert!(offenders.is_empty(), "manifest read raw outside the listing; use ManifestFile::read: {offenders:?}");
}
