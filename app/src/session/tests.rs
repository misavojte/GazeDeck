use crate::GazeDeck;

/// Every session-scoped operation refuses before a session exists, in a sentence an operator can act on (a scripted controller must not mark segments into nothing).
#[tokio::test]
async fn session_operations_refuse_without_a_session() {
    let gazedeck = GazeDeck::for_tests();
    assert!(!gazedeck.is_session_active());
    assert!(gazedeck.session_dir().is_none());
    for err in [
        gazedeck.segment_start("calibration").unwrap_err(),
        gazedeck.segment_end("calibration").unwrap_err(),
        gazedeck.validation_start(1).unwrap_err(),
        gazedeck.validation_nod_start("abcd1234").unwrap_err(),
        gazedeck.validation_nod_progress("abcd1234").await.unwrap_err(),
        gazedeck.validation_complete("abcd1234").await.unwrap_err(),
        gazedeck.validation_cancel("abcd1234", "test").unwrap_err(),
    ] {
        assert!(
            err.contains("no recording is open."),
            "an operator must be told which condition failed: {err}"
        );
    }
    assert!(gazedeck.validation_in_flight().is_empty());
}

/// A live state that passes [`Readiness`](crate::session::Readiness): link
/// streaming, a keyframe decoded, gaze arriving.
pub(crate) fn ready_state() -> crate::orchestrator::DeviceLiveState {
    crate::orchestrator::DeviceLiveState {
        link: gazedeck_core::telemetry::DeviceLink::Streaming,
        frame_width: 1600,
        frame_height: 1200,
        gaze_throughput: 200,
        ..Default::default()
    }
}

/// A GazeDeck with one ready device on the default profile, recording
/// under `base`, broadcasting on an ephemeral port.
pub(crate) fn gazedeck_with_a_streaming_device(base: &std::path::Path, device_id: u32) -> GazeDeck {
    gazedeck_with_a_device(base, device_id, ready_state(), crate::event::null_sink())
}

/// As [`gazedeck_with_a_streaming_device`], with the device in `live` and
/// events going to `events`.
pub(super) fn gazedeck_with_a_device(
    base: &std::path::Path,
    device_id: u32,
    live: crate::orchestrator::DeviceLiveState,
    events: crate::EventSink,
) -> GazeDeck {
    let gazedeck = GazeDeck::for_tests_with(crate::Orchestrator::for_tests(), events);
    {
        let mut orch = gazedeck.orchestrator();
        orch.active_profile = Some(fixture_profile());
        orch.settings.log_folder = base.to_path_buf();
    }
    add_device(&gazedeck, device_id, live);
    gazedeck
}

/// The default profile with one tag, broadcasting on an ephemeral loopback port: passes the start's tag check.
pub(crate) fn fixture_profile() -> crate::config::StudyProfile {
    let square = vec![
        nalgebra::Point2::new(0.0, 0.0),
        nalgebra::Point2::new(20.0, 0.0),
        nalgebra::Point2::new(20.0, 20.0),
        nalgebra::Point2::new(0.0, 20.0),
    ];
    let surface = gazedeck_core::surface::Surface {
        tag_layouts: std::collections::HashMap::from([(0, square)]),
        ..Default::default()
    };
    crate::config::StudyProfile {
        bcast_host: "127.0.0.1".into(),
        bcast_port: 0,
        surfaces: gazedeck_core::surface::SurfaceSet::single(surface),
        ..crate::config::StudyProfile::default()
    }
}

/// Registers one more fake Neon labelled "Neon" as listed and active, in `live`. Returns the stop and done signal its task would hold; dropping them is a task already gone.
pub(crate) fn add_device(
    gazedeck: &GazeDeck,
    device_id: u32,
    live: crate::orchestrator::DeviceLiveState,
) -> (tokio::sync::oneshot::Receiver<()>, crate::devices::DoneSignal) {
    let blueprint = fake_blueprint(device_id, "Neon", "hw");
    let (device, stop_rx, done_tx) = fake_device(blueprint.clone(), live);
    let mut orch = gazedeck.orchestrator();
    orch.devices.discovered.insert(device_id, blueprint);
    orch.devices.active.insert(device_id, device);
    (stop_rx, done_tx)
}

/// A Neon blueprint with `label` and hardware id `hw`.
pub(crate) fn fake_blueprint(device_id: u32, label: &str, hw: &str) -> gazedeck_core::device::DeviceBlueprint {
    gazedeck_core::device::DeviceBlueprint {
        device_type: gazedeck_core::device::DeviceType::Neon,
        device_id_numeric: device_id,
        device_id_hardware: hw.into(),
        name: "Neon".into(),
        label: label.into(),
        address: "192.0.2.1".into(),
        port: 8080,
        calibration: gazedeck_core::camera::CalibrationData::identity(),
        configured_gaze_hz: Some(200),
        calibration_miss: None,
        camera_unit_id: None,
        attached_unit_id: None,
    }
}

/// The cluster `activate_device` would claim for `blueprint`, in `live`, with the stop and done signal its task would hold.
pub(crate) fn fake_device(
    blueprint: gazedeck_core::device::DeviceBlueprint,
    live: crate::orchestrator::DeviceLiveState,
) -> (crate::devices::Device, tokio::sync::oneshot::Receiver<()>, crate::devices::DoneSignal) {
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let (done_tx, done_rx) = crate::devices::DeviceDone::pair();
    let device = crate::devices::Device {
        blueprint,
        live_state: std::sync::Arc::new(parking_lot::Mutex::new(live)),
        stop_tx,
        done_rx,
        clock: Default::default(),
        log: std::sync::Arc::new(|_: u32, _: &str, _: &str, _| {}),
        scene_lag_us: Default::default(),
        scene_lag_episode: None,
        battery_poll: Default::default(),
    };
    (device, stop_rx, done_tx)
}

/// One recording, start to stop; returns its directory.
pub(super) async fn record(gazedeck: &GazeDeck, during: impl AsyncFnOnce(&GazeDeck)) -> std::path::PathBuf {
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("a session is open");
    during(gazedeck).await;
    gazedeck.stop_recording().await.expect("recording stops");
    dir
}

pub(super) fn journal_of(dir: &std::path::Path) -> Vec<gazedeck_analysis::recorded_session::JournalRow> {
    gazedeck_analysis::recorded_session::read_jsonl_zst(&dir.join(gazedeck_core::recording::JOURNAL_FILE))
        .expect("journal reads")
        .0
}

/// The lag lives per activation and outlives a recording: with a nod only in the first of two recordings on one activation, the second's journal starts with the carried lag and its episode, and reproducing from it gives the lag the live projection added.
#[tokio::test]
async fn a_second_recording_on_one_activation_starts_with_the_lag_in_force() {
    use gazedeck_analysis::reproject::{scene_lag_at, scene_lag_in_force_at};
    use gazedeck_core::recording::JournalEvent;

    let base = std::env::temp_dir().join(format!("gazedeck-lag-in-force-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let nod = gazedeck_core::validation::LagScore {
        status: gazedeck_core::validation::LagStatus::Good,
        lag_ms: 34.8,
        ci_low_ms: 31.0,
        ci_high_ms: 38.0,
        vor_gain: 1.0,
        windows: 12,
        rejected: 0,
        head_motion_deg: 40.0,
    };

    let first = record(&gazedeck, async |g| {
        let ev = g.orchestrator().session.evidence.clone().expect("open");
        // Fresh guard: no stop races this call.
        let applied = g.apply_scene_lag(&g.scoring.enter("ep1"), &ev, 7, Some(&nod), &mut Vec::new());
        assert_eq!(applied, Some(34.8));
    })
    .await;
    let second = record(&gazedeck, async |_| {}).await;

    let j1 = journal_of(&first);
    assert!(
        matches!(&j1[0].row, JournalEvent::SceneLagInForce { device_id: 7, lag_ms, episode_id: None } if *lag_ms == 0.0),
        "the first recording starts at 0, nothing measured: {:?}",
        j1[0].row
    );
    assert!(j1.iter().any(|r| matches!(&r.row, JournalEvent::SceneLagApplied { episode_id, .. } if episode_id == "ep1")));

    let j2 = journal_of(&second);
    let JournalEvent::SceneLagInForce { device_id, lag_ms, episode_id } = &j2[0].row else {
        panic!("the second journal must open with the lag in force, got {:?}", j2[0].row);
    };
    assert_eq!((*device_id, episode_id.as_deref()), (7, Some("ep1")));
    assert!((lag_ms - 34.8).abs() < 1e-9);
    assert!(!j2.iter().any(|r| matches!(r.row, JournalEvent::SceneLagApplied { .. })), "no nod in the second");

    // What the live projection was adding, and what offline reproduces.
    #[allow(clippy::cast_precision_loss)]
    let live_s = gazedeck.orchestrator().devices.active[&7]
        .scene_lag_us
        .load(std::sync::atomic::Ordering::Relaxed) as f64
        / 1e6;
    let later = j2[0].wall_ts + 1.0;
    assert!((scene_lag_in_force_at(&j2, 7, later) - live_s).abs() < 1e-9, "reproduce-live is the live lag");
    assert!((scene_lag_at(&j2, 7, later) - live_s).abs() < 1e-9, "a carried, measured value is the best estimate too");
    assert!((scene_lag_in_force_at(&j1, 7, j1[0].wall_ts) - 0.0).abs() < 1e-12, "the first ran at 0 until the nod");

    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// The nodding mark: journalled once, a second call refused with the first standing, the artefact says where the split came from; without a mark the split is the inferred timing.
#[tokio::test]
async fn the_nodding_step_is_journalled_once_and_named_in_the_artefact() {
    use gazedeck_core::recording::JournalEvent;
    use gazedeck_core::validation::NodBoundary;

    let base = std::env::temp_dir().join(format!("gazedeck-nod-start-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let mut episodes = Vec::new();
    let dir = record(&gazedeck, async |g| {
        let marked = g.validation_start(7).expect("an episode starts").episode_id;
        g.validation_nod_start(&marked).expect("the nodding step is marked");
        let again = g.validation_nod_start(&marked).unwrap_err();
        assert!(again.contains("already started"), "{again}");
        let scored = g.validation_complete(&marked).await.expect("the episode scores");
        assert_eq!(scored.device.nod_boundary, NodBoundary::Marked);
        assert!(!scored.warnings.iter().any(|w| w.contains("never marked")), "{:?}", scored.warnings);
        let after = g.validation_nod_start(&marked).unwrap_err();
        assert!(after.contains("in flight"), "a completed episode has nothing to mark: {after}");

        let unmarked = g.validation_start(7).expect("a second episode starts").episode_id;
        let scored = g.validation_complete(&unmarked).await.expect("the episode scores");
        assert_eq!(scored.device.nod_boundary, NodBoundary::Inferred);
        let told = scored.warnings.iter().find(|w| w.contains("never marked")).expect("the operator is told the split was inferred");
        assert!(told.contains(&format!("first {} s", 2 * scored.target_count)), "{told}");
        episodes.push(marked);
        episodes.push(unmarked);
    })
    .await;

    let nods: Vec<String> = journal_of(&dir)
        .into_iter()
        .filter_map(|r| match r.row {
            JournalEvent::ValidationNodStart { episode_id } => Some(episode_id),
            _ => None,
        })
        .collect();
    assert_eq!(nods, [episodes[0].clone()], "one row, for the marked episode only");
    // The export reads the same row through the recording's typed journal.
    let session = gazedeck_analysis::recorded_session::RecordedSession::open(&dir).expect("a journal with the nodding row opens");
    let marks = crate::offline::export::nod_starts_in(session.journal());
    assert_eq!(marks.keys().collect::<Vec<_>>(), [&episodes[0]], "the export sees the one mark");
    let (spans, _) = crate::offline::export::episodes_with_nod(&dir, session.journal(), 7, &marks);
    let coded: Vec<NodBoundary> = spans.iter().map(|s| s.nod_boundary).collect();
    assert_eq!(coded, [NodBoundary::Marked, NodBoundary::Inferred], "the export codes what the live score split");
    for span in &spans {
        let text = std::fs::read_to_string(dir.join("validation").join(format!("{}.json", span.episode_id))).expect("artefact");
        let a: gazedeck_core::validation::ValidationArtefact = serde_json::from_str(&text).expect("artefact parses");
        let windows = a.device.points_window.zip(a.device.nod_window);
        let expected = windows.map(|([p, _], [n, e])| [p.secs(), n.secs(), e.secs()]);
        assert_eq!(span.scored_split_s, expected, "{}: coded on the rows the score split", span.episode_id);
    }
    for (episode, boundary) in episodes.iter().zip(["marked", "inferred"]) {
        let text = std::fs::read_to_string(dir.join("validation").join(format!("{episode}.json"))).expect("artefact");
        let artefact: serde_json::Value = serde_json::from_str(&text).expect("artefact parses");
        assert_eq!(artefact["device"]["nod_boundary"], boundary, "{episode}");
        let device = artefact["device"].as_object().expect("device");
        assert!(device.contains_key("points_window") && device.contains_key("nod_window"), "{episode}: both windows recorded");
    }

    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// The nodding step scored while it runs: refused before the step starts,
/// fed only the step's rows, incrementally, and a call within `MIN_STEP_S`
/// of nodding returns the last score instead of counting it twice.
#[tokio::test]
async fn the_nodding_step_is_scored_while_it_runs() {
    use gazedeck_core::validation::nod_sim::NodSim;
    let base = std::env::temp_dir().join(format!("gazedeck-nod-progress-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let sim = NodSim { seconds: 10.0, ..NodSim::REFERENCE }.generate();
    record(&gazedeck, async |g| {
        let ev = g.orchestrator().session.evidence.clone().expect("open");
        let episode = g.validation_start(7).expect("an episode starts").episode_id;
        let refused = g.validation_nod_progress(&episode).await.unwrap_err();
        assert!(refused.contains("has not started"), "{refused}");
        // Rows up to `until` s of the simulated step, from the last cursor.
        let mut fed = (0, 0);
        let mut feed = |until: f64| {
            let t = 1000.0 + until;
            for r in sim.poses[fed.1..].iter().take_while(|r| r.device_ts.secs() < t) {
                ev.emit_pose(7, r.clone());
                fed.1 += 1;
            }
            for r in sim.gazes[fed.0..].iter().take_while(|r| r.device_ts.secs() < t) {
                ev.emit_gaze(7, r.clone());
                fed.0 += 1;
            }
        };
        feed(2.0);
        g.validation_nod_start(&episode).expect("the nodding step starts");
        feed(6.0);
        let first = g.validation_nod_progress(&episode).await.expect("a score");
        assert!((first.nod_s - 4.0).abs() < 0.05, "only the step's rows count: {} s", first.nod_s);
        let again = g.validation_nod_progress(&episode).await.expect("a score");
        assert_eq!((again.nod_s, again.good_in_a_row), (first.nod_s, first.good_in_a_row), "nothing new, the last score");
        feed(7.5);
        let later = g.validation_nod_progress(&episode).await.expect("a score");
        assert!((later.nod_s - 5.5).abs() < 0.05, "the new rows were added: {} s", later.nod_s);
        assert_eq!(later.good_needed, crate::session::GOOD_IN_A_ROW);
        assert_eq!(later.measured, later.good_in_a_row >= later.good_needed);
        g.validation_complete(&episode).await.expect("the episode completes");
        let gone = g.validation_nod_progress(&episode).await.unwrap_err();
        assert!(gone.contains("in flight"), "{gone}");
    })
    .await;
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// Stopping closes what the operator left open, in the journal, for every client: a segment open at stop is ended once, the open episode is cancelled, not scored.
#[tokio::test]
async fn stopping_closes_open_segments_and_episodes_in_the_journal() {
    use gazedeck_core::recording::JournalEvent;

    let base = std::env::temp_dir().join(format!("gazedeck-stop-closes-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let mut episode = String::new();
    let dir = record(&gazedeck, async |g| {
        g.segment_start("free_use").expect("segment starts");
        g.segment_end("free_use").expect("segment ends");
        g.segment_start("trial").expect("an outer segment starts");
        g.segment_start("calibration").expect("an inner segment starts");
        episode = g.validation_start(7).expect("an episode starts").episode_id;
    })
    .await;
    assert!(gazedeck.validation_in_flight().is_empty(), "no episode survives the stop");
    assert!(gazedeck.orchestrator().session.open_segments.is_empty(), "no segment survives the stop");

    let journal = journal_of(&dir);
    let closing: Vec<String> = journal
        .iter()
        .filter_map(|r| match &r.row {
            JournalEvent::SegmentEnd { kind } => Some(format!("end {kind}")),
            JournalEvent::ValidationCancel { episode_id, reason } => Some(format!("cancel {episode_id} {reason}")),
            JournalEvent::ValidationComplete { .. } => Some("complete".into()),
            _ => None,
        })
        .collect();
    assert_eq!(
        closing,
        ["end free_use".to_string(), format!("cancel {episode} session ended"), "end calibration".into(), "end trial".into()],
        "episodes cancelled first, then segments innermost first",
    );
    assert!(!dir.join("validation").join(format!("{episode}.json")).exists(), "an episode ended by the stop writes no artefact");
    let artefacts = std::fs::read_dir(dir.join("validation")).map(|d| d.count()).unwrap_or(0);
    assert_eq!(artefacts, 0, "the stop scores nothing anywhere");
    let kinds: Vec<String> = gazedeck_analysis::fixations::stimuli::operator_segments(&journal, f64::MAX).iter().map(|s| s.kind.clone()).collect();
    assert_eq!(kinds, ["free_use", "trial", "calibration"], "every segment reaches the analysis");

    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// Closing the GUI window mid-recording reaches only `shutdown`: it must leave a finished recording (open segment closed in a journal that decodes to the end, `footer.json` written, no device streaming, no broadcaster).
#[tokio::test]
async fn shutdown_mid_recording_leaves_a_finished_recording() {
    use gazedeck_core::recording::JournalEvent;

    let base = std::env::temp_dir().join(format!("gazedeck-shutdown-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("a session is open");
    gazedeck.segment_start("free_use").expect("a segment opens");
    assert!(!dir.join("footer.json").exists(), "only a stop writes the footer");

    gazedeck.shutdown().await.expect("shutdown closes the recording");

    assert!(gazedeck.session_dir().is_none(), "no session survives shutdown");
    assert!(dir.join("footer.json").is_file(), "the footer is written");
    let ends: Vec<String> = journal_of(&dir)
        .into_iter()
        .filter_map(|r| match r.row {
            JournalEvent::SegmentEnd { kind } => Some(kind),
            _ => None,
        })
        .collect();
    assert_eq!(ends, ["free_use"], "the open segment ends in the journal");
    assert!(gazedeck.active_device_ids().is_empty(), "every device is told to stop");
    assert!(gazedeck.orchestrator().broadcast.handle.is_none(), "the broadcaster is dropped");
    assert!(!gazedeck.orchestrator().devices.is_stopping(7), "shutdown waited for the device and forgot its handle");
    gazedeck.shutdown().await.expect("a second shutdown is a no-op");

    std::fs::remove_dir_all(&base).ok();
}

/// The GUI's Stop: one app call ends the recording, then stops every registered device, and keeps the broadcaster (a consumer stays connected across recordings).
#[tokio::test]
async fn end_session_finishes_the_recording_then_stops_every_device() {
    let base = std::env::temp_dir().join(format!("gazedeck-end-session-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("a session is open");
    gazedeck.segment_start("trial").expect("a segment opens");

    gazedeck.end_session().await.expect("end_session closes the recording");

    assert!(gazedeck.session_dir().is_none(), "no session survives end_session");
    assert!(dir.join("footer.json").is_file(), "the footer is written");
    assert!(gazedeck.active_device_ids().is_empty(), "every device is told to stop");
    assert!(gazedeck.orchestrator().broadcast.handle.is_some(), "the broadcaster stays bound to the profile");
    gazedeck.end_session().await.expect("a second end_session is a no-op");

    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A start cancelled during warm-up has no recording yet. `end_session`
/// still stops a device the client never saw as active (the GUI's list
/// was read before the activation claimed it).
#[tokio::test]
async fn end_session_without_a_recording_stops_the_devices() {
    let base = std::env::temp_dir().join(format!("gazedeck-end-warmup-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);

    gazedeck.end_session().await.expect("nothing to close is not an error");

    assert!(gazedeck.active_device_ids().is_empty(), "the device is told to stop");
    assert!(!base.exists(), "no recording is created");
}

/// A start on a ready device records, and says so per device once.
#[tokio::test]
async fn start_session_records_once_every_device_is_ready() {
    let base = std::env::temp_dir().join(format!("gazedeck-start-{}", uuid::Uuid::new_v4()));
    let (sink, seen) = crate::tests::recording_sink();
    let gazedeck = gazedeck_with_a_device(&base, 7, ready_state(), sink);

    gazedeck.start_session(&[7], Some("P01".into()), std::time::Duration::from_secs(5)).await.expect("the start records");

    let dir = gazedeck.session_dir().expect("a recording is open");
    let warmups: Vec<bool> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            crate::AppEvent::Warmup { device_id: 7, readiness, .. } => Some(readiness.ready()),
            _ => None,
        })
        .collect();
    assert_eq!(warmups, [true], "one warm-up event per change, and the device was ready");
    assert!(gazedeck.orchestrator().session.starting.is_none(), "the start is released");
    gazedeck.end_session().await.expect("stop");
    assert!(dir.join("footer.json").is_file());

    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// The manifest records the gates the device's live stage runs (offline re-projection runs them too), and the test-recording fixture writes the same `pipeline` block.
#[tokio::test]
async fn the_manifest_records_the_gates_the_live_stage_runs() {
    let base = std::env::temp_dir().join(format!("gazedeck-gates-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_device(&base, 7, ready_state(), crate::event::null_sink());
    let mut profile = fixture_profile();
    profile.detection_config.max_pose_age_ms = 120;
    gazedeck.orchestrator().active_profile = Some(profile.clone());

    gazedeck.start_session(&[7], Some("P01".into()), std::time::Duration::from_secs(5)).await.expect("the start records");
    let dir = gazedeck.session_dir().expect("a recording is open");
    let pipeline_of = |d: &std::path::Path| -> serde_json::Value {
        let m: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join("manifest.json")).unwrap()).unwrap();
        m["pipeline"].clone()
    };
    let pipeline = pipeline_of(&dir);
    let recorded: gazedeck_core::projection::ProjectionConfig =
        serde_json::from_value(pipeline["live"]["projection"].clone()).expect("live projection gates");
    let stage = gazedeck_core::projection::ProjectionStage::for_live(
        &fake_blueprint(7, "Neon", "hw"),
        &profile.registration_setup(),
        Default::default(),
    )
    .expect("an identity camera projects");
    assert_eq!(recorded, stage.config());
    assert!((recorded.max_pose_age_s - 0.12).abs() < 1e-12, "the profile's gate, not the default");
    let parsed: gazedeck_core::recording_format::ManifestPipeline = serde_json::from_value(pipeline.clone()).unwrap();
    let gates = gazedeck_analysis::reproject::ReprojectGates::from_manifest(Some(&parsed));
    assert!((gates.max_pose_age_seconds - 0.12).abs() < 1e-12, "offline runs the gate live ran");
    gazedeck.end_session().await.expect("stop");
    gazedeck.stop_broadcaster();

    let base2 = std::env::temp_dir().join(format!("gazedeck-gates-fixture-{}", uuid::Uuid::new_v4()));
    let fixture = crate::offline::test_recording::record(&base2, &profile, 1);
    assert_eq!(pipeline_of(&fixture), pipeline, "the fixture records what a session start records");
    std::fs::remove_dir_all(&base).ok();
    std::fs::remove_dir_all(&base2).ok();
}

/// A device whose link streams but which has decoded no frame is not recorded, and the failed start leaves nothing running.
#[tokio::test]
async fn a_device_without_video_times_the_start_out_and_ends_the_session() {
    let base = std::env::temp_dir().join(format!("gazedeck-start-timeout-{}", uuid::Uuid::new_v4()));
    let link_only = crate::orchestrator::DeviceLiveState {
        link: gazedeck_core::telemetry::DeviceLink::Streaming,
        ..Default::default()
    };
    let gazedeck = gazedeck_with_a_device(&base, 7, link_only, crate::event::null_sink());

    let err = gazedeck
        .start_session(&[7], Some("P01".into()), std::time::Duration::from_millis(250))
        .await
        .expect_err("no keyframe, no recording");

    assert!(err.contains("Neon (waiting for a video keyframe)"), "names the device and what it waits for: {err}");
    assert!(gazedeck.session_dir().is_none(), "no recording");
    assert!(gazedeck.active_device_ids().is_empty(), "the failed start stopped the device");
    assert!(!base.exists(), "no session directory");
    gazedeck.stop_broadcaster();
}

/// A stream that ended during warm-up: the timeout names the stream and its last error (the toast is long gone), so the reason reaches both clients.
#[tokio::test]
async fn a_start_timeout_names_the_last_stream_error() {
    let base = std::env::temp_dir().join(format!("gazedeck-start-error-{}", uuid::Uuid::new_v4()));
    let reconnecting = crate::orchestrator::DeviceLiveState {
        link: gazedeck_core::telemetry::DeviceLink::Reconnecting {
            stream: "gaze".into(),
            attempt: 2,
            error: Some("stream task panicked: boom".into()),
            gaze_flowing: false,
        },
        ..Default::default()
    };
    let gazedeck = gazedeck_with_a_device(&base, 7, reconnecting, crate::event::null_sink());

    let err = gazedeck
        .start_session(&[7], Some("P01".into()), std::time::Duration::from_millis(250))
        .await
        .expect_err("a reconnecting device is not ready");

    assert!(
        err.contains("Neon (connecting; reconnecting gaze, attempt 2: stream task panicked: boom)"),
        "names the device, what it waits for and why: {err}"
    );
    assert!(gazedeck.active_device_ids().is_empty(), "the failed start stopped the device");
    assert!(!base.exists(), "no session directory");
    gazedeck.stop_broadcaster();
}

/// Cancel during a slow connect, then Start again: `end_session` cancels the start in the app and the start unwinds before it returns, so the first start's rollback cannot stop the second's devices; no second start can begin while one is in flight.
#[tokio::test]
async fn end_session_cancels_a_start_in_flight_and_frees_the_next_one() {
    let base = std::env::temp_dir().join(format!("gazedeck-start-cancel-{}", uuid::Uuid::new_v4()));
    let connecting = crate::orchestrator::DeviceLiveState::default();
    let gazedeck = std::sync::Arc::new(gazedeck_with_a_device(&base, 7, connecting, crate::event::null_sink()));

    let first = {
        let gazedeck = gazedeck.clone();
        tokio::spawn(async move { gazedeck.start_session(&[7], Some("P01".into()), std::time::Duration::from_secs(30)).await })
    };
    while gazedeck.orchestrator().session.starting.is_none() {
        tokio::task::yield_now().await;
    }
    let second = gazedeck.start_session(&[7], Some("P01".into()), std::time::Duration::from_secs(1)).await;
    assert_eq!(second, Err("A session is already starting.".into()), "one start at a time");

    gazedeck.end_session().await.expect("cancel");
    let first = tokio::time::timeout(std::time::Duration::from_secs(2), first)
        .await
        .expect("a cancelled start returns at once, not at its timeout")
        .unwrap();

    assert_eq!(first, Err(super::start::START_CANCELLED.into()));
    assert!(gazedeck.session_dir().is_none(), "no recording");
    assert!(gazedeck.active_device_ids().is_empty(), "the device is stopped");
    assert!(gazedeck.orchestrator().session.starting.is_none(), "the next start may begin");
    assert!(!base.exists(), "no session directory");
    gazedeck.stop_broadcaster();
}

/// The CLI's cancel on a signal: `cancel_start` alone, the start future kept
/// polled. The start unwinds itself (devices stopped, start released); no
/// `end_session` from the caller hides whether it did.
#[tokio::test]
async fn cancel_start_alone_unwinds_a_start_in_flight() {
    let base = std::env::temp_dir().join(format!("gazedeck-cancel-alone-{}", uuid::Uuid::new_v4()));
    let connecting = crate::orchestrator::DeviceLiveState::default();
    let gazedeck = std::sync::Arc::new(gazedeck_with_a_device(&base, 7, connecting, crate::event::null_sink()));

    let start = {
        let gazedeck = gazedeck.clone();
        tokio::spawn(async move { gazedeck.start_session(&[7], Some("P01".into()), std::time::Duration::from_secs(30)).await })
    };
    while gazedeck.orchestrator().session.starting.is_none() {
        tokio::task::yield_now().await;
    }
    gazedeck.cancel_start();
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(2), start)
        .await
        .expect("a cancelled start returns at once, not at its timeout")
        .unwrap();

    assert_eq!(outcome, Err(super::start::START_CANCELLED.into()));
    assert!(gazedeck.session_dir().is_none(), "no recording");
    assert!(gazedeck.active_device_ids().is_empty(), "the start stopped its device itself");
    assert!(gazedeck.orchestrator().session.starting.is_none(), "the next start may begin");
    assert!(!base.exists(), "no session directory");
    gazedeck.stop_broadcaster();
}

/// A cancel after the start published its recording keeps it: the CLI
/// then ends it through teardown and reports its folder on `stopped`.
#[tokio::test]
async fn cancel_start_after_the_recording_opened_keeps_it() {
    let base = std::env::temp_dir().join(format!("gazedeck-cancel-late-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_device(&base, 7, ready_state(), crate::event::null_sink());
    gazedeck.start_session(&[7], Some("P01".into()), std::time::Duration::from_secs(5)).await.expect("the start records");

    gazedeck.cancel_start();

    let dir = gazedeck.session_dir().expect("the recording stays open");
    assert_eq!(gazedeck.active_device_ids(), vec![7], "its device still streams");
    gazedeck.end_session().await.expect("stop");
    assert!(dir.join("footer.json").is_file());
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A cancel that lands while the recording directory is being created: the recording is not published and its folder is removed (a footer over zero rows would list and be analysed by a batch). Both cancel routes: `cancel_start` alone (CLI signal) and `end_session` (GUI Cancel).
#[tokio::test]
async fn a_cancelled_generation_publishes_no_recording() {
    let base = std::env::temp_dir().join(format!("gazedeck-start-gen-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let root = gazedeck.orchestrator().settings.sessions_dir();
    for cancel in ["cancel_start", "end_session"] {
        let generation = *gazedeck.orchestrator().session.start_generation.borrow();
        if cancel == "cancel_start" {
            gazedeck.cancel_start();
        } else {
            gazedeck.end_session().await.expect("cancel");
            // In the race the open is past its checks when the cancel lands;
            // the device it checked is back for this call.
            add_device(&gazedeck, 7, ready_state());
        }

        let err = gazedeck.open_recording(None, Some(generation)).await.expect_err("cancelled");

        assert_eq!(err, super::start::START_CANCELLED, "{cancel}");
        assert!(gazedeck.session_dir().is_none(), "{cancel}: nothing is published");
        assert_eq!(folders_in(&root), Vec::<std::path::PathBuf>::new(), "{cancel}: no folder in the sessions root");
    }
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// The entries of a sessions root: what the Sessions list and a batch see.
fn folders_in(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(root).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default()
}

/// Two opens at once: both pass the checks, both make a folder, one
/// publishes. The other's folder goes; the published one is untouched.
#[tokio::test]
async fn a_start_that_loses_the_publish_race_leaves_no_folder() {
    let base = std::env::temp_dir().join(format!("gazedeck-start-race-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let root = gazedeck.orchestrator().settings.sessions_dir();

    let (a, b) = tokio::join!(gazedeck.open_recording(None, None), gazedeck.open_recording(None, None));

    let mut outcomes = [a, b];
    outcomes.sort();
    assert_eq!(outcomes, [Ok(()), Err("A recording is already active".into())]);
    let dir = gazedeck.session_dir().expect("the winner is published");
    assert_eq!(folders_in(&root), vec![dir.clone()], "only the published folder");
    assert_eq!(gazedeck.end_session().await.expect("stop").map(|c| c.dir), Some(dir.clone()));
    assert!(dir.join("footer.json").is_file(), "the published recording closes as usual");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A cancel's leftovers from earlier builds (manifest and footer, no rows) are a recording this build never removes or hides.
#[tokio::test]
async fn a_zero_row_recording_from_an_old_cancel_still_lists() {
    let base = std::env::temp_dir().join(format!("gazedeck-old-cancel-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let old = record(&gazedeck, async |_| {}).await;
    let generation = *gazedeck.orchestrator().session.start_generation.borrow();
    gazedeck.cancel_start();

    gazedeck.open_recording(None, Some(generation)).await.expect_err("cancelled");

    assert!(old.join("footer.json").is_file(), "the old folder keeps its footer");
    let listed = gazedeck.recorded_sessions().await.expect("the root reads");
    assert_eq!(listed.len(), 1, "only the old one is listed");
    assert_eq!(std::path::Path::new(&listed[0].path), old);
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// `end_session` tells its caller which recording it closed, so the GUI's
/// Cancel knows whether a start published in the instant before it.
#[tokio::test]
async fn end_session_names_the_recording_it_closed() {
    let base = std::env::temp_dir().join(format!("gazedeck-end-names-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    assert_eq!(gazedeck.end_session().await.expect("warm-up cancel").map(|c| c.dir), None, "nothing was open");

    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let generation = *gazedeck.orchestrator().session.start_generation.borrow();
    gazedeck.cancel_start();
    gazedeck.open_recording(None, Some(generation)).await.expect_err("cancelled");
    assert_eq!(gazedeck.end_session().await.expect("after a cancelled open").map(|c| c.dir), None);
    gazedeck.stop_broadcaster();

    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("a session is open");
    assert_eq!(gazedeck.end_session().await.expect("stop").map(|c| c.dir), Some(dir));
    assert_eq!(gazedeck.end_session().await.expect("second call").map(|c| c.dir), None);
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// The closed recording comes back with each device's
/// footer integrity and the session streams', equal to its footer.json.
#[tokio::test]
async fn end_session_returns_each_devices_integrity() {
    let base = std::env::temp_dir().join(format!("gazedeck-end-integrity-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("a session is open");
    assert_eq!(gazedeck.orchestrator().evidence_status().write_failures, 0, "nothing failed yet");
    let closed = gazedeck.end_session().await.expect("stop").expect("a recording closed");
    assert_eq!(closed.dir, dir);
    let footer: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("footer.json")).expect("footer")).unwrap();
    assert_eq!(closed.integrity.devices.len(), 1);
    let device = &closed.integrity.devices[0];
    let entry = &footer["devices"][0];
    assert_eq!(serde_json::json!(device.device_id), entry["device_id"]);
    assert_eq!(serde_json::json!(device.label), entry["label"]);
    assert_eq!(serde_json::json!(device.complete), entry["integrity"]["complete"]);
    assert_eq!(serde_json::json!(device.io_failures), entry["integrity"]["io_failures"]);
    assert_eq!(serde_json::json!(closed.integrity.journal_complete), footer["totals"]["journal_complete"]);
    assert_eq!(serde_json::json!(closed.integrity.journal_io_failures), footer["totals"]["journal_io_failures"]);
    assert_eq!(serde_json::json!(closed.integrity.journal_truncated), footer["totals"]["journal_truncated"]);
    assert_eq!((closed.integrity.journal_io_failures, closed.integrity.journal_truncated), (0, false));
    assert!(closed.integrity.complete(), "a clea recording is complete");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// While recording, the status reads each writer thread's
/// live count of failed writes; idle and a new recording read 0.
#[tokio::test]
async fn evidence_status_reads_the_live_write_failures() {
    let base = std::env::temp_dir().join(format!("gazedeck-status-failures-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    assert_eq!(gazedeck.orchestrator().evidence_status().write_failures, 0, "idle");
    gazedeck.start_recording(None).await.expect("recording starts");
    let recording = gazedeck.orchestrator().session.evidence.clone().expect("a recording is open");
    recording.count_write_failures_for_tests(7, 5);
    assert_eq!(gazedeck.orchestrator().evidence_status().write_failures, 5, "the writer's live count");
    recording.count_write_failures_for_tests(7, 2);
    assert_eq!(gazedeck.orchestrator().evidence_status().write_failures, 7, "read live, not latched");
    drop(recording);
    let closed = gazedeck.stop_recording().await.expect("stop").expect("a recording closed");
    assert_eq!(closed.integrity.devices[0].io_failures, 7, "the footer's total is the live count");
    let idle = gazedeck.orchestrator().evidence_status();
    assert_eq!(idle.write_failures, 0, "idle again");
    let last = idle.last_closed.expect("the closed recording is named");
    assert!(!closed.problems().is_empty(), "failed writes are a problem");
    assert_eq!(last.problems, closed.problems(), "status and Stop's reply read one source");
    gazedeck.start_recording(None).await.expect("a second recording starts");
    assert_eq!(gazedeck.orchestrator().evidence_status().write_failures, 0, "a new recording starts at 0");
    gazedeck.end_session().await.expect("stop");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// Each recorded device's own live count, zeros included, by id; the total counts the journal's failures too; idle reads none.
#[tokio::test]
async fn evidence_status_reads_write_failures_per_device() {
    let base = std::env::temp_dir().join(format!("gazedeck-status-device-failures-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let blueprint = fake_blueprint(8, "Neon B", "hw-b");
    let (device, _stop, _done) = fake_device(blueprint.clone(), ready_state());
    {
        let mut orch = gazedeck.orchestrator();
        orch.devices.discovered.insert(8, blueprint);
        orch.devices.active.insert(8, device);
    }
    assert_eq!(gazedeck.orchestrator().evidence_status().device_write_failures, vec![], "idle");
    gazedeck.start_recording(None).await.expect("recording starts");
    let recording = gazedeck.orchestrator().session.evidence.clone().expect("a recording is open");
    recording.count_write_failures_for_tests(8, 5);
    let status = gazedeck.orchestrator().evidence_status();
    let entry = |device_id, write_failures| crate::DeviceWriteFailures { device_id, write_failures };
    assert_eq!(status.device_write_failures, vec![entry(7, 0), entry(8, 5)], "one per device, its own count");
    assert_eq!(status.write_failures, 5, "the total");
    recording.refuse_next_journal_emit_for_tests();
    recording
        .emit_journal(gazedeck_core::recording::JournalEvent::ValidationRejected { episode_id: "e".into() })
        .expect_err("refused");
    let status = gazedeck.orchestrator().evidence_status();
    assert_eq!(status.write_failures, 6, "a journal failure raises the total");
    assert_eq!(status.device_write_failures, vec![entry(7, 0), entry(8, 5)], "and no device's entry");
    drop(recording);
    gazedeck.stop_recording().await.expect("stop");
    assert_eq!(gazedeck.orchestrator().evidence_status().device_write_failures, vec![], "idle again");
    gazedeck.end_session().await.expect("stop");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A client that reloads rebuilds its clock and mark count from status: the age counts from the real publish and rises, marks follow `mark`, and both read 0 once the session ends.
#[tokio::test]
async fn evidence_status_reports_age_and_marks() {
    let base = std::env::temp_dir().join(format!("gazedeck-status-age-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let idle = gazedeck.orchestrator().evidence_status();
    assert_eq!((idle.elapsed_s, idle.marks), (0.0, 0), "idle");
    gazedeck.start_session(&[7], Some("P01".into()), std::time::Duration::from_secs(5)).await.expect("the start records");
    let first = gazedeck.orchestrator().evidence_status().elapsed_s;
    assert!(first > 0.0, "counts from the publish: {first}");
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    let later = gazedeck.orchestrator().evidence_status().elapsed_s;
    assert!(later >= first + 0.02, "rises: {first} then {later}");
    gazedeck.mark().expect("mark 1");
    gazedeck.mark().expect("mark 2");
    assert_eq!(gazedeck.orchestrator().evidence_status().marks, 2);
    let dir = gazedeck.session_dir().expect("open").display().to_string();
    assert_eq!(gazedeck.orchestrator().evidence_status().last_closed, None, "none closed yet");
    gazedeck.end_session().await.expect("stop");
    let ended = gazedeck.orchestrator().evidence_status();
    assert_eq!((ended.elapsed_s, ended.marks), (0.0, 0), "after end_session");
    let closed = crate::LastClosed { dir, problems: Vec::new() };
    assert_eq!(ended.last_closed, Some(closed), "a client that lost Stop's reply names the folder; a clean close has no problems");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A reloaded client cancels the episode it lost: status names the episode in flight per device, and none once it is cancelled.
#[tokio::test]
async fn status_names_in_flight_episode_id() {
    let base = std::env::temp_dir().join(format!("gazedeck-status-episode-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.start_recording(None).await.expect("recording starts");
    let entry = |g: &GazeDeck| g.orchestrator().evidence_status().validations.into_iter().find(|v| v.device_id == 7).expect("device 7 listed");
    assert_eq!(entry(&gazedeck).episode_id, None, "none started");
    let episode = gazedeck.validation_start(7).expect("an episode starts").episode_id;
    assert_eq!(entry(&gazedeck).episode_id.as_deref(), Some(episode.as_str()));
    gazedeck.validation_cancel(&episode, "the GazeDeck window reloaded").expect("cancels");
    assert_eq!(entry(&gazedeck).episode_id, None, "cancelled");
    gazedeck.end_session().await.expect("stop");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A client's cancel reason lands verbatim in the journal on disk, read after the recording closed.
#[tokio::test]
async fn validation_cancel_journals_the_reason_sent() {
    use gazedeck_core::recording::JournalEvent;

    let base = std::env::temp_dir().join(format!("gazedeck-cancel-reason-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let mut episode = String::new();
    let dir = record(&gazedeck, async |g| {
        episode = g.validation_start(7).expect("an episode starts").episode_id;
        g.validation_cancel(&episode, "window reloaded").expect("cancels");
    })
    .await;
    let cancels: Vec<(String, String)> = journal_of(&dir)
        .into_iter()
        .filter_map(|r| match r.row {
            JournalEvent::ValidationCancel { episode_id, reason } => Some((episode_id, reason)),
            _ => None,
        })
        .collect();
    assert_eq!(cancels, vec![(episode, "window reloaded".to_string())]);
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// Closing the window asks only while a recording is published: idle, mid-start and stream-only close at once.
#[tokio::test]
async fn close_prompt_only_while_recording() {
    let base = std::env::temp_dir().join(format!("gazedeck-close-prompt-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    assert_eq!(gazedeck.close_prompt(), None, "idle");
    gazedeck.orchestrator().session.starting = Some(1);
    assert_eq!(gazedeck.close_prompt(), None, "a start in flight has recorded nothing");
    gazedeck.orchestrator().session.starting = None;
    gazedeck.start_session(&[7], Some("P07".into()), std::time::Duration::from_secs(5)).await.expect("the start records");
    let dir = gazedeck.session_dir().expect("open").display().to_string();
    let text = gazedeck.close_prompt().expect("asks while recording");
    assert!(text.contains("P07") && text.contains(&dir) && text.contains("stops it and saves it"), "{text}");
    gazedeck.end_session().await.expect("stop");
    assert_eq!(gazedeck.close_prompt(), None, "after Stop");
    gazedeck.orchestrator().active_profile.as_mut().expect("profile").record_evidence = false;
    add_device(&gazedeck, 7, ready_state());
    assert_eq!(gazedeck.close_prompt(), None, "stream-only: nothing recorded");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A footer.json that cannot be written fails the stop,
/// naming the footer and the folder; the devices are stopped anyway.
#[tokio::test]
async fn end_session_fails_when_the_footer_cannot_be_written() {
    let base = std::env::temp_dir().join(format!("gazedeck-end-nofooter-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("a session is open");
    std::fs::create_dir(dir.join("footer.json")).expect("block the footer");
    let e = gazedeck.end_session().await.expect_err("the footer could not be written");
    assert!(e.contains("footer.json") && e.contains(&dir.display().to_string()), "{e}");
    let last = gazedeck.orchestrator().evidence_status().last_closed.expect("a failed close still names its folder");
    assert_eq!((last.dir, last.problems), (dir.display().to_string(), vec![e.clone()]), "the teardown error is its problem");
    assert!(gazedeck.active_device_ids().is_empty(), "the devices are stopped either way");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A folder that cannot be removed lists as a recording until someone
/// deletes it: the operator is told which, on the device log (a GUI toast,
/// a CLI line), and the start's error stays the cancel.
#[tokio::test]
async fn a_failed_discard_names_the_folder_to_the_operator() {
    let base = std::env::temp_dir().join(format!("gazedeck-discard-fails-{}", uuid::Uuid::new_v4()));
    let (sink, seen) = crate::tests::recording_sink();
    let gazedeck = gazedeck_with_a_device(&base, 7, ready_state(), sink);
    let root = gazedeck.orchestrator().settings.sessions_dir();
    gazedeck.orchestrator().session.discard_fails = true;
    let generation = *gazedeck.orchestrator().session.start_generation.borrow();
    gazedeck.cancel_start();

    let err = gazedeck.open_recording(None, Some(generation)).await.expect_err("cancelled");

    assert_eq!(err, super::start::START_CANCELLED, "the error is unchanged");
    let warnings: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            crate::event::AppEvent::DeviceLog { device_id: 7, level, message, .. } if level == "WARN" => Some(message.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(warnings.len(), 1, "one warning: {warnings:?}");
    let under_root = format!("{}{}", root.display(), std::path::MAIN_SEPARATOR);
    let named = warnings[0].split(&under_root).nth(1).unwrap_or("");
    assert!(named.starts_with(|c: char| c.is_ascii_digit()), "names the session folder, not the root: {}", warnings[0]);
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// End to end through the start both clients use: a recording that cannot
/// open (two devices whose labels map to one directory) ends the session
/// and leaves nothing in the sessions root.
#[tokio::test]
async fn a_start_whose_recording_cannot_open_leaves_no_folder() {
    let base = std::env::temp_dir().join(format!("gazedeck-start-cannot-open-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    add_device(&gazedeck, 8, ready_state());
    let root = gazedeck.orchestrator().settings.sessions_dir();

    let err = gazedeck
        .start_session(&[7, 8], Some("P01".into()), std::time::Duration::from_secs(5))
        .await
        .expect_err("the recording cannot open");

    assert!(err.contains("both map to device folder"), "the core error: {err}");
    assert!(gazedeck.active_device_ids().is_empty(), "every device is stopped");
    assert_eq!(folders_in(&root), Vec::<std::path::PathBuf>::new(), "no folder");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A recording lands where the Sessions list reads: `AppSettings::sessions_dir` is the one definition, and both clients start through `start_session`.
#[tokio::test]
async fn a_recording_is_listed_where_it_was_written() {
    let base = std::env::temp_dir().join(format!("gazedeck-listed-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let dir = record(&gazedeck, async |_| {}).await;

    let root = gazedeck.orchestrator().settings.sessions_dir();
    assert!(root.starts_with(&base), "the root follows the operator's log folder");
    assert_eq!(dir.parent(), Some(root.as_path()), "the recording sits in the sessions root");
    let listed = gazedeck.recorded_sessions().await.expect("the root reads");
    assert!(
        listed.iter().any(|s| std::path::Path::new(&s.path) == dir),
        "the Sessions list shows the recording just written"
    );
    std::fs::remove_dir_all(&base).ok();
}

/// One episode's rows on device `id`: a still pose 600 mm away and, at
/// 200 Hz, 1 s of gaze on each validation target of the default profile,
/// from device time `t0`. Returns the device time after the last row.
fn look_at_every_target(ev: &gazedeck_core::recording::Recording, id: u32, t0: f64) -> f64 {
    look_at_every_target_from(ev, id, t0, 0.0, 600.0)
}

/// As [`look_at_every_target`], every look `off_mm` right of its target,
/// from `distance_mm` away.
pub(super) fn look_at_every_target_from(ev: &gazedeck_core::recording::Recording, id: u32, t0: f64, off_mm: f64, distance_mm: f64) -> f64 {
    look_at_the_targets_of(&crate::config::StudyProfile::default(), ev, id, t0, off_mm, distance_mm)
}

/// As [`look_at_every_target_from`], on `profile`'s validation targets.
pub(super) fn look_at_the_targets_of(profile: &crate::config::StudyProfile, ev: &gazedeck_core::recording::Recording, id: u32, t0: f64, off_mm: f64, distance_mm: f64) -> f64 {
    use gazedeck_core::clock::DeviceTime;
    use gazedeck_core::recording::{GazeRow, PoseRow};
    let (index, surface) = profile.surfaces.validation_surface().expect("the default profile has a validation surface");
    let mut t = t0;
    let mut next_pose = t0;
    for target in surface.validation_targets_mm() {
        for k in 0..200 {
            if t >= next_pose {
                ev.emit_pose(id, PoseRow {
                    surface: index,
                    device_ts: DeviceTime(next_pose),
                    rvec: Some([0.0, 0.0, 0.0]),
                    tvec: Some([0.0, 0.0, distance_mm]),
                    distance_mm,
                    detected_tag_ids: vec![],
                    reproj_err_px: None,
                    processing_ms: None,
                    latency_ms: None, queue_ms: None, decode_ms: None, mailbox_ms: None, handoff_ms: None,
                    tracked: None,
                    forward_blur: None, fit_tag_count: None, pose_tag_count: None, image_motion_px: None,
                });
                next_pose += 1.0 / 30.0;
            }
            let jitter = f64::from(k % 5) * 0.2 - 0.4;
            ev.emit_gaze(id, GazeRow {
                surface: Some(index), surface_status: None, surface_mm: None, eye_deg: None, metric: None,
                device_ts: DeviceTime(t),
                x_px: 100.0, y_px: 100.0, valid: Some(true), source_seq: None,
                raw_x_norm: 0.5, raw_y_norm: 0.5, eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
                used_pose_device_ts: Some(DeviceTime(next_pose - 1.0 / 30.0)),
                interpolated_to_device_ts: None,
                x_norm: None, y_norm: None, x_mm: Some(target.x_mm + off_mm + jitter), y_mm: Some(target.y_mm - jitter),
                dropped_by_freshness: false, refusal: None, carried_deg: None, latency_ms: None,
            });
            t += 0.005;
        }
    }
    t
}

fn artefact_verdict(dir: &std::path::Path, episode: &str) -> serde_json::Value {
    let text = std::fs::read_to_string(dir.join("validation").join(format!("{episode}.json"))).expect("artefact");
    let artefact: serde_json::Value = serde_json::from_str(&text).expect("artefact parses");
    artefact["verdict"].clone()
}

/// The verdict is decided in the app, for every client, and written with
/// the artefact: an episode on every target is `all_matched` with no
/// sentence; one with no gaze is `none_matched`, told after the nod-boundary
/// warning. A failed artefact write keeps the verdict, its conditions and
/// sentence; a cancelled episode writes no artefact.
#[tokio::test]
async fn the_validation_verdict_is_returned_and_written_with_the_artefact() {
    use gazedeck_core::validation::EpisodeVerdict;
    let base = std::env::temp_dir().join(format!("gazedeck-verdict-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let mut ids = Vec::new();
    let dir = record(&gazedeck, async |g| {
        let ev = g.orchestrator().session.evidence.clone().expect("open");
        let dir = ev.session_dir.clone();

        // The artefact cannot be written: `validation` is a file.
        std::fs::write(dir.join("validation"), b"in the way").unwrap();
        let blocked = g.validation_start(7).expect("an episode starts").episode_id;
        let t = look_at_every_target_from(&ev, 7, 1000.0, 20.0, 600.0);
        g.validation_nod_start(&blocked).expect("the nodding step is marked");
        let scored = g.validation_complete(&blocked).await.expect("the episode scores");
        assert_eq!(scored.verdict, EpisodeVerdict::AccuracyOverThreshold, "{:?}", scored.device.targets);
        assert_eq!(scored.conditions, [EpisodeVerdict::AccuracyOverThreshold]);
        assert_eq!(scored.condition_notes.len(), 1);
        assert!(scored.condition_notes[0].contains("above the study's 1.50 deg") && scored.warnings.contains(&scored.condition_notes[0]), "{:?}", scored.warnings);
        assert_eq!(scored.artefact_path, None);
        assert!(scored.warnings.iter().any(|w| w.contains("artefact write failed")), "{:?}", scored.warnings);
        std::fs::remove_file(dir.join("validation")).unwrap();

        let empty = g.validation_start(7).expect("an episode starts").episode_id;
        let scored = g.validation_complete(&empty).await.expect("the episode scores");
        assert_eq!(scored.verdict, EpisodeVerdict::NoneMatched);
        let said = scored.warnings.iter().position(|w| w.contains("unusable")).expect("the operator is told");
        let nod = scored.warnings.iter().position(|w| w.contains("never marked")).expect("an unmarked episode says so");
        assert!(nod < said, "the verdict comes after the split: {:?}", scored.warnings);

        let good = g.validation_start(7).expect("an episode starts").episode_id;
        let end = look_at_every_target(&ev, 7, t + 1.0);
        g.validation_nod_start(&good).expect("the nodding step is marked");
        let scored = g.validation_complete(&good).await.expect("the episode scores");
        assert_eq!(scored.verdict, EpisodeVerdict::AllMatched, "{:?}", scored.device.targets);
        for w in &scored.warnings {
            assert!(!w.contains("unusable") && !w.contains("unreliable") && !w.contains("targets matched"), "{w}");
        }
        assert!(end > t + 1.0);

        let cancelled = g.validation_start(7).expect("an episode starts").episode_id;
        g.validation_cancel(&cancelled, "test").expect("the episode cancels");
        assert!(!dir.join("validation").join(format!("{cancelled}.json")).exists(), "a cancelled episode writes no artefact");
        ids.extend([empty, good]);
    })
    .await;
    assert_eq!(artefact_verdict(&dir, &ids[0]), "none_matched");
    assert_eq!(artefact_verdict(&dir, &ids[1]), "all_matched");
    let listed: Vec<EpisodeVerdict> = crate::offline::read_validation_episodes(&dir).iter().map(|e| e.verdict).collect();
    assert!(listed.contains(&EpisodeVerdict::AllMatched) && listed.contains(&EpisodeVerdict::NoneMatched), "{listed:?}");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// The core judges every client's episode at the recording's threshold (the profile's when set, else the core default, snapshotted at start). Looks 20 mm off at 600 mm (about 1.9 deg) fail the default 1.5 deg and pass a 3 deg study; the same looks from 3 m are beyond the default layout's reach; a capture that hits its cap before the nodding step is never all matched; each condition is one sentence, in order, written with the verdict and the artefact.
#[tokio::test]
async fn validation_complete_judges_reach_truncation_and_accuracy_for_every_client() {
    use gazedeck_core::validation::EpisodeVerdict;
    let base = std::env::temp_dir().join(format!("gazedeck-judge-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let mut ids = Vec::new();
    let dir = record(&gazedeck, async |g| {
        let ev = g.orchestrator().session.evidence.clone().expect("open");

        let off = g.validation_start(7).expect("an episode starts").episode_id;
        let t = look_at_every_target_from(&ev, 7, 1000.0, 20.0, 600.0);
        g.validation_nod_start(&off).expect("marked");
        let scored = g.validation_complete(&off).await.expect("scores");
        assert_eq!(scored.device.accuracy_threshold_deg, Some(gazedeck_core::surface::DEFAULT_ACCURACY_THRESHOLD_DEG));
        assert_eq!(scored.verdict, EpisodeVerdict::AccuracyOverThreshold, "{:?}", scored.device.targets);
        assert_eq!(scored.conditions, [EpisodeVerdict::AccuracyOverThreshold]);
        assert!(scored.device.median_acc_deg > 1.5 && scored.device.median_n == 9, "{}", scored.device.median_acc_deg);
        assert!(scored.warnings.iter().any(|w| w.contains("above the study's 1.50 deg")), "{:?}", scored.warnings);
        assert_eq!(scored.condition_notes.len(), 1);
        assert!(scored.condition_notes[0].contains("above the study's 1.50 deg") && scored.warnings.contains(&scored.condition_notes[0]), "{:?}", scored.condition_notes);

        let far = g.validation_start(7).expect("an episode starts").episode_id;
        let t = look_at_every_target_from(&ev, 7, t + 1.0, 0.0, 3000.0);
        g.validation_nod_start(&far).expect("marked");
        let scored = g.validation_complete(&far).await.expect("scores");
        assert!(scored.device.classifier_distance_measured);
        assert_eq!(scored.verdict, EpisodeVerdict::BeyondLayoutReach, "{:?}", scored.device);
        // Reach is the closest target pair as seen against what the classifier needs (head-on from 3 m: about 1.6 deg against 4.8).
        let (min, needed) = (scored.device.layout_min_angle_deg.unwrap(), scored.device.layout_needed_angle_deg.unwrap());
        assert!(min < needed && (1.0..2.5).contains(&min), "{min} vs {needed}");
        assert!(scored.warnings.iter().any(|w| w.contains("two closest targets were")), "{:?}", scored.warnings);
        assert_eq!(scored.condition_notes.len(), scored.conditions.len(), "{:?}", scored.condition_notes);
        assert!(scored.condition_notes[0].contains("two closest targets were"), "{:?}", scored.condition_notes);

        // Past the capture cap without a mark: the inferred split (2 s per target) keeps the points whole; only the timing is cut, said once. Core's `MAX_CAPTURE_GAZE_ROWS` (120 000) is private: a cap that moves fails `capture_truncated` below.
        let unmarked = g.validation_start(7).expect("an episode starts").episode_id;
        let mut t = look_at_every_target(&ev, 7, t + 1.0);
        for _ in 0..120_000 {
            t = look_at_one_spot(&ev, 7, t);
        }
        let scored = g.validation_complete(&unmarked).await.expect("scores");
        assert!(scored.device.capture_truncated && scored.device.nod_window.is_some(), "{:?}", scored.device.nod_boundary);
        assert!(!scored.conditions.contains(&EpisodeVerdict::PointsStepTruncated), "{:?}", scored.conditions);
        assert_eq!(scored.warnings.iter().filter(|w| w.contains("during the nodding step")).count(), 1, "{:?}", scored.warnings);

        // The cap before the nodding mark: the points step is everything
        // captured.
        let long = g.validation_start(7).expect("an episode starts").episode_id;
        let mut t = look_at_every_target(&ev, 7, t + 1.0);
        for _ in 0..120_000 {
            t = look_at_one_spot(&ev, 7, t);
        }
        g.validation_nod_start(&long).expect("marked after the cap");
        let scored = g.validation_complete(&long).await.expect("scores");
        assert!(scored.device.capture_truncated);
        assert_eq!(scored.verdict, EpisodeVerdict::PointsStepTruncated, "{:?}", scored.conditions);
        let said: Vec<usize> = scored
            .conditions
            .iter()
            .map(|c| {
                let note = c.note(&scored.device).expect("a condition has a sentence");
                scored.warnings.iter().position(|w| *w == note).expect("each condition is said")
            })
            .collect();
        assert!(said.windows(2).all(|w| w[0] < w[1]), "said in order: {:?}", scored.warnings);
        let notes: Vec<String> = scored.conditions.iter().map(|c| c.note(&scored.device).unwrap()).collect();
        assert_eq!(scored.condition_notes, notes, "one core sentence per condition, same order");
        assert_eq!(scored.warnings.iter().filter(|w| w.contains("capture cap")).count(), 1, "{:?}", scored.warnings);
        ids.extend([off, far, long]);
    })
    .await;
    let written = |id: &str| -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(dir.join("validation").join(format!("{id}.json"))).unwrap()).unwrap()
    };
    assert_eq!(written(&ids[0])["verdict"], "accuracy_over_threshold");
    assert_eq!(written(&ids[0])["device"]["accuracy_threshold_deg"], 1.5);
    assert_eq!(written(&ids[1])["conditions"], serde_json::json!(["beyond_layout_reach"]));
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();

    // A study whose criterion is 3 deg passes the same looks.
    let base = std::env::temp_dir().join(format!("gazedeck-judge3-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    {
        let mut orch = gazedeck.orchestrator();
        let profile = orch.active_profile.as_mut().expect("a profile");
        let mut surfaces = profile.surfaces.as_slice().to_vec();
        for s in surfaces.iter_mut().filter(|s| !s.validation_targets.is_empty()) {
            s.validation_accuracy_threshold_deg = Some(3.0);
        }
        profile.surfaces = gazedeck_core::surface::SurfaceSet::new(surfaces);
    }
    record(&gazedeck, async |g| {
        let ev = g.orchestrator().session.evidence.clone().expect("open");
        let off = g.validation_start(7).expect("an episode starts").episode_id;
        look_at_every_target_from(&ev, 7, 1000.0, 20.0, 600.0);
        g.validation_nod_start(&off).expect("marked");
        let scored = g.validation_complete(&off).await.expect("scores");
        assert_eq!(scored.device.accuracy_threshold_deg, Some(3.0));
        assert_eq!(scored.verdict, EpisodeVerdict::AllMatched, "{:?}", scored.warnings);
    })
    .await;
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// One gaze row at the middle of the default validation surface, 5 ms after
/// `t`; returns its time.
fn look_at_one_spot(ev: &gazedeck_core::recording::Recording, id: u32, t: f64) -> f64 {
    use gazedeck_core::clock::DeviceTime;
    use gazedeck_core::recording::GazeRow;
    let t = t + 0.005;
    ev.emit_gaze(id, GazeRow {
        surface: Some(0), surface_status: None, surface_mm: None, eye_deg: None, metric: None,
        device_ts: DeviceTime(t),
        x_px: 100.0, y_px: 100.0, valid: Some(true), source_seq: None,
        raw_x_norm: 0.5, raw_y_norm: 0.5, eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
        used_pose_device_ts: None, interpolated_to_device_ts: None,
        x_norm: None, y_norm: None, x_mm: Some(148.0), y_mm: Some(105.0),
        dropped_by_freshness: false, refusal: None, carried_deg: None, latency_ms: None,
    });
    t
}

/// What `RecordingStatus.validations` says, as (device, completed, usable).
pub(super) fn counts(g: &GazeDeck) -> Vec<(u32, u32, u32)> {
    g.orchestrator().system_status().evidence.validations.iter().map(|v| (v.device_id, v.completed, v.usable)).collect()
}

/// Each device counts the scored episodes of the open recording, a
/// cancel counts nothing, every active device is listed (zeros included),
/// the list is empty without a recording and a new recording starts at zero.
#[tokio::test]
async fn completed_validations_counted_per_device() {
    let base = std::env::temp_dir().join(format!("gazedeck-counts-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let _b = add_device(&gazedeck, 8, ready_state());
    gazedeck.orchestrator().devices.active.get_mut(&8).expect("added").blueprint.label = "Neon B".into();
    assert!(counts(&gazedeck).is_empty(), "no recording, no list");
    gazedeck.start_recording(None).await.expect("recording starts");
    assert_eq!(counts(&gazedeck), [(7, 0, 0), (8, 0, 0)]);
    let ev = gazedeck.orchestrator().session.evidence.clone().expect("open");
    let a = gazedeck.validation_start(7).expect("A starts").episode_id;
    let b = gazedeck.validation_start(8).expect("B starts").episode_id;
    look_at_every_target(&ev, 7, 1000.0);
    gazedeck.validation_nod_start(&a).expect("A's nodding step");
    let scored = gazedeck.validation_complete(&a).await.expect("A scores");
    assert_eq!(scored.verdict, gazedeck_core::validation::EpisodeVerdict::AllMatched);
    gazedeck.validation_cancel(&b, "test").expect("B cancels");
    assert_eq!(counts(&gazedeck), [(7, 1, 1), (8, 0, 0)], "a complete counts its own device, a cancel nothing");
    gazedeck.stop_recording().await.expect("stops");
    assert!(counts(&gazedeck).is_empty(), "no recording, no list");
    assert!(gazedeck.orchestrator().session.validation_counts.is_empty(), "stop clears the counts");
    gazedeck.start_recording(None).await.expect("a second recording starts");
    assert_eq!(counts(&gazedeck), [(7, 0, 0), (8, 0, 0)], "a new recording starts at zero");
    gazedeck.stop_recording().await.expect("stops");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A device whose link drops (and comes back) stays listed with its
/// counts: the count is the recording's, not the link's.
#[tokio::test]
async fn completed_validations_survive_device_drop() {
    let base = std::env::temp_dir().join(format!("gazedeck-counts-drop-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let _b = add_device(&gazedeck, 8, ready_state());
    gazedeck.orchestrator().devices.active.get_mut(&8).expect("added").blueprint.label = "Neon B".into();
    record(&gazedeck, async |g| {
        let episode = g.validation_start(7).expect("an episode starts").episode_id;
        g.validation_complete(&episode).await.expect("scores");
        let set_link = |link| g.orchestrator().devices.active[&7].live_state.lock().link = link;
        set_link(gazedeck_core::telemetry::DeviceLink::Reconnecting {
            stream: "gaze".into(),
            attempt: 1,
            error: None,
            gaze_flowing: false,
        });
        assert_eq!(counts(g), [(7, 1, 0), (8, 0, 0)], "a lost link keeps its counts");
        set_link(gazedeck_core::telemetry::DeviceLink::Streaming);
        assert_eq!(counts(g), [(7, 1, 0), (8, 0, 0)], "a reconnect keeps its counts");
    })
    .await;
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// What a refused start must leave: no folder under the recording root, no recording, and the same GazeDeck starts `ids` with a label.
async fn refused_then_starts(gazedeck: &GazeDeck, base: &std::path::Path, ids: &[u32]) {
    let made = std::fs::read_dir(base).map(|d| d.count()).unwrap_or(0);
    assert_eq!(made, 0, "a refused start made a folder under {}", base.display());
    assert!(!gazedeck.orchestrator().system_status().evidence.active, "no recording open");
    gazedeck.start_session(ids, Some("P02".into()), std::time::Duration::from_secs(5)).await.expect("the next start records");
    assert!(gazedeck.orchestrator().system_status().evidence.active);
    gazedeck.end_session().await.expect("stop");
    gazedeck.stop_broadcaster();
}

/// A recording profile with a blank name is refused before anything starts, naming the session name; the same deck then starts.
#[tokio::test]
async fn start_refuses_blank_label_when_recording() {
    let base = std::env::temp_dir().join(format!("gazedeck-start-blank-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    for label in [None, Some("   ".to_string())] {
        let err = gazedeck.start_session(&[7], label, std::time::Duration::from_secs(5)).await.expect_err("refused");
        assert!(err.starts_with("Cannot start: "), "{err}");
        assert!(err.contains("session name"), "{err}");
        assert!(gazedeck.orchestrator().session.starting.is_none(), "refused before `starting`");
    }
    refused_then_starts(&gazedeck, &base, &[7]).await;
    std::fs::remove_dir_all(&base).ok();
}

/// A listed device that does not answer refuses the start, named; the gate runs under the one lock the start holds (a second would hang here).
#[tokio::test]
async fn start_refuses_unreachable_listed_device() {
    let base = std::env::temp_dir().join(format!("gazedeck-start-unreachable-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    {
        let mut orch = gazedeck.orchestrator();
        orch.devices.discovered.insert(8, fake_blueprint(8, "Window desk", "hw8"));
        orch.devices.note_reachability(8, false);
    }
    let err = gazedeck.start_session(&[7, 8], Some("P01".into()), std::time::Duration::from_secs(5)).await.expect_err("refused");
    assert!(err.starts_with("Cannot start: "), "{err}");
    assert!(err.contains("Window desk"), "{err}");
    assert!(!gazedeck.orchestrator().devices.active.contains_key(&8), "nothing activated");
    refused_then_starts(&gazedeck, &base, &[7]).await;
    std::fs::remove_dir_all(&base).ok();
}

/// A profile that only broadcasts needs no name: it starts without a label and opens no recording.
#[tokio::test]
async fn broadcast_only_start_needs_no_label() {
    let base = std::env::temp_dir().join(format!("gazedeck-start-broadcast-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.orchestrator().active_profile.as_mut().unwrap().record_evidence = false;
    gazedeck.start_session(&[7], None, std::time::Duration::from_secs(5)).await.expect("starts");
    assert!(gazedeck.session_dir().is_none(), "no recording");
    gazedeck.end_session().await.expect("end");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A broadcaster never bound (bind still pending at launch, or failed and the port freed since) is bound at Start, not refused.
#[tokio::test]
async fn start_binds_unbound_broadcaster() {
    let base = std::env::temp_dir().join(format!("gazedeck-start-unbound-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    assert!(!gazedeck.orchestrator().broadcaster_status().running, "never bound");
    gazedeck.start_session(&[7], Some("P01".into()), std::time::Duration::from_secs(5)).await.expect("starts");
    assert!(gazedeck.orchestrator().broadcaster_status().running, "bound at Start");
    gazedeck.end_session().await.expect("end");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// The episode's progress on emit ticks driven at `now`, `None` without one.
fn progress_at(g: &GazeDeck, device_id: u32, now: std::time::Instant) -> Option<crate::session::EpisodeProgress> {
    match g.live_state_event_at(device_id, now) {
        crate::AppEvent::LiveState { episode, .. } => episode.map(|e| *e),
        _ => unreachable!("a live-state event"),
    }
}

/// Every live-state event of a device in an episode carries its progress; the tick after complete, cancel or stop carries none (ticks driven after the clear, no emit in flight).
#[tokio::test]
async fn live_state_event_carries_episode_progress_until_episode_ends() {
    let base = std::env::temp_dir().join(format!("gazedeck-progress-event-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let now = std::time::Instant::now;
    record(&gazedeck, async |g| {
        assert!(progress_at(g, 7, now()).is_none(), "no episode, no progress");
        let first = g.validation_start(7).expect("starts").episode_id;
        let p = progress_at(g, 7, now()).expect("progress while in flight");
        assert_eq!((p.episode_id.as_str(), p.device_id, p.per_direction), (first.as_str(), 7, crate::session::NODS_PER_DIRECTION));
        assert!(!p.nod_due && p.nod_due_in_s > 0.0, "{p:?}");
        g.validation_complete(&first).await.expect("completes");
        assert!(progress_at(g, 7, now()).is_none(), "none after complete");
        let second = g.validation_start(7).expect("starts").episode_id;
        assert_eq!(progress_at(g, 7, now()).expect("in flight").episode_id, second);
        g.validation_cancel(&second, "test").expect("cancels");
        assert!(progress_at(g, 7, now()).is_none(), "none after cancel");
        let third = g.validation_start(7).expect("starts").episode_id;
        assert_eq!(progress_at(g, 7, now()).expect("in flight").episode_id, third);
    })
    .await;
    assert!(progress_at(&gazedeck, 7, now()).is_none(), "none after stop");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

#[tokio::test]
async fn second_device_without_episode_carries_no_progress() {
    let base = std::env::temp_dir().join(format!("gazedeck-progress-second-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    let blueprint = fake_blueprint(8, "Neon B", "hw-b");
    let (device, _stop, _done) = fake_device(blueprint.clone(), ready_state());
    {
        let mut orch = gazedeck.orchestrator();
        orch.devices.discovered.insert(8, blueprint);
        orch.devices.active.insert(8, device);
    }
    let now = std::time::Instant::now;
    record(&gazedeck, async |g| {
        assert!(progress_at(g, 8, now()).is_none());
        let episode = g.validation_start(7).expect("starts").episode_id;
        assert_eq!(progress_at(g, 7, now()).expect("in flight").episode_id, episode);
        assert!(progress_at(g, 8, now()).is_none(), "the other device carries none");
        g.validation_nod_start(&episode).expect("nodding");
        assert!(progress_at(g, 7, now()).expect("in flight").nod_due);
        assert!(progress_at(g, 8, now()).is_none(), "the other device carries none");
        g.validation_complete(&episode).await.expect("completes");
        assert!(progress_at(g, 8, now()).is_none());
    })
    .await;
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// The progress registry belongs to the session, not the activation: a device back mid-episode carries it again, nod due at the cap from the episode's own start; an episode ended meanwhile leaves none.
#[tokio::test]
async fn reactivated_device_resumes_episode_progress() {
    let base = std::env::temp_dir().join(format!("gazedeck-progress-reactivate-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    record(&gazedeck, async |g| {
        let started = g.validation_start(7).expect("starts");
        let start = std::time::Instant::now();
        g.deactivate_device(7);
        let _held = add_device(g, 7, ready_state());
        let p = progress_at(g, 7, start).expect("progress again");
        assert_eq!(p.episode_id, started.episode_id);
        assert!(!p.nod_due);
        let cap = 2.0 * gazedeck_core::validation::INFERRED_S_PER_TARGET * f64::from(started.target_count);
        let past_cap = start + std::time::Duration::from_secs_f64(cap + 1.0);
        let p = progress_at(g, 7, past_cap).expect("progress");
        assert!(p.nod_due && p.nod_due_in_s == 0.0, "{p:?}");

        g.deactivate_device(7);
        g.validation_cancel(&started.episode_id, "test").expect("cancels while inactive");
        let _again = add_device(g, 7, ready_state());
        assert!(progress_at(g, 7, std::time::Instant::now()).is_none(), "ended while inactive: none");
    })
    .await;
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// The CLI's `validation progress`: the live progress with no timing in the points step, and the nodding step's timing once marked.
#[tokio::test]
async fn validation_progress_answers_both_steps() {
    let base = std::env::temp_dir().join(format!("gazedeck-progress-cli-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    record(&gazedeck, async |g| {
        let started = g.validation_start(7).expect("starts");
        let episode = started.episode_id;
        assert_eq!((started.progress.episode_id.as_str(), started.progress.nod_due), (episode.as_str(), false), "the start answers the progress");
        let points = g.validation_progress(&episode).await.expect("an answer");
        assert_eq!(points.progress.episode_id, episode);
        assert!(points.timing.is_none(), "points step: no timing");
        g.validation_nod_start(&episode).expect("nodding");
        let nodding = g.validation_progress(&episode).await.expect("an answer");
        assert!(nodding.progress.nod_due);
        assert_eq!(nodding.timing.expect("timing while nodding").episode_id, episode);
        g.validation_complete(&episode).await.expect("completes");
        let gone = g.validation_progress(&episode).await.unwrap_err();
        assert!(gone.contains(&format!("'{episode}'")), "{gone}");
    })
    .await;
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}
