use super::*;
use super::validation::*;
use super::listing::*;
#[allow(unused_imports)]
use super::super::*;
use std::path::Path;
use gazedeck_core::validation::ValidationArtefact;

/// A sessions root that does not exist yet is an empty list (every machine before its first recording), not an error.
#[test]
fn an_absent_sessions_root_lists_nothing() {
    let missing = std::env::temp_dir().join("gazedeck-no-such-dir-4f1c9a");
    assert!(recorded_sessions(&missing, &[]).expect("not an error").is_empty());
}

/// A listing held past the bound gives Start no labels at the bound, while the read is still parked.
#[tokio::test(start_paused = true)]
async fn start_recordings_none_when_listing_held() {
    let config = std::env::temp_dir().join(format!("gazedeck-start-labels-held-{}", uuid::Uuid::new_v4()));
    let g = crate::GazeDeck::for_tests_at(config.clone());
    // Unbounded listing would return this label: without the bound the test fails, not passes on an empty listing.
    let rec = g.sessions_dir().join("20261118_180000_taken_00000000");
    std::fs::create_dir_all(&rec).unwrap();
    std::fs::write(
        rec.join(gazedeck_core::recording_format::MANIFEST_FILE),
        serde_json::json!({ "schema_version": gazedeck_core::recording_format::FORMAT_VERSION, "label": "taken" }).to_string(),
    )
    .unwrap();
    assert_eq!(g.recorded_for_start(None).await.map(|r| r.labels), Ok(vec!["taken".to_string()]), "the listing reads the seeded label");
    // Armed after the precondition read: the hold parks the next offloaded work on this thread.
    let held = crate::blocking::test_hooks::hold_next();
    let done = std::sync::atomic::AtomicBool::new(false);
    // Paused clock never auto-advances while blocking work runs: advance it by hand once the read is parked.
    // Release only once start_recordings returned, or after 50 yields (unbounded code still waits on the read: let it finish and fail).
    let (labels, ()) = tokio::join!(
        async {
            let l = g.start_recordings(None).await;
            done.store(true, std::sync::atomic::Ordering::SeqCst);
            l
        },
        async {
            held.entered().await;
            tokio::time::advance(crate::GazeDeck::FREE_DISK_BOUND).await;
            let mut i = 0;
            while !done.load(std::sync::atomic::Ordering::SeqCst) && i < 50 {
                tokio::task::yield_now().await;
                i += 1;
            }
            held.release();
        }
    );
    assert_eq!(labels, super::RecordedForStart::default());
    assert_eq!(g.recorded_for_start(None).await.map(|r| r.labels), Ok(vec!["taken".to_string()]), "the label is still there: the bound, not the listing, emptied it");
    std::fs::remove_dir_all(&config).ok();
}

/// A sessions path that is a file fails the listing; Start gets no labels.
#[tokio::test]
async fn start_recordings_none_when_listing_fails() {
    let config = std::env::temp_dir().join(format!("gazedeck-start-labels-fails-{}", uuid::Uuid::new_v4()));
    let g = crate::GazeDeck::for_tests_at(config.clone());
    let sessions = g.sessions_dir();
    // Launch made the default folder: replace it.
    std::fs::remove_dir_all(&sessions).unwrap();
    std::fs::write(&sessions, "not a folder").unwrap();
    assert!(g.recorded_for_start(None).await.is_err(), "the listing fails");
    assert_eq!(g.start_recordings(None).await, super::RecordedForStart::default());
    std::fs::remove_dir_all(&config).ok();
}

/// A recording with a missing or unparseable manifest is still listed under its directory name: an interrupted run is exactly what a scan looks for.
#[test]
fn a_recording_with_no_readable_manifest_is_still_listed() {
    let root = std::env::temp_dir().join(format!("gazedeck-archive-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("20260912_101500_run_a1b2c3d4")).unwrap();
    std::fs::create_dir_all(root.join("20260912_090000_run_00000000")).unwrap();
    std::fs::write(
        root.join("20260912_090000_run_00000000/manifest.json"),
        r#"{"session_id":"s-090000","label":"pilot","devices":[{},{}]}"#,
    )
    .unwrap();

    let listed = recorded_sessions(&root, &[]).expect("readable");
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].dir_name, "20260912_101500_run_a1b2c3d4", "newest first");
    assert_eq!(
        listed[0].session_id, "20260912_101500_run_a1b2c3d4",
        "no manifest: the directory name is the identity"
    );
    assert_eq!(listed[1].session_id, "s-090000");
    assert_eq!(listed[1].device_count, 2);
    std::fs::remove_dir_all(&root).unwrap();
}

/// The listing carries restore's own sentence, or `null` when the recording
/// can restore its profile; a corrupt manifest still lists as before.
#[tokio::test]
async fn listing_says_whether_the_profile_can_be_restored() {
    use crate::offline::test_recording::{edit_manifest, record};
    use crate::profile_transfer::tests::{study, Lab};
    let lab = Lab::new("listing");
    type Edit = Option<Box<dyn Fn(&mut serde_json::Value)>>;
    let make = |edit: Edit| {
        let dir = record(&lab.sessions(), &study(&format!("s-{}", uuid::Uuid::new_v4().simple()), "Reading"), 1);
        if let Some(edit) = edit {
            edit_manifest(&dir, edit);
        }
        dir
    };
    let current = make(None);
    let no_layouts = make(Some(Box::new(|m| {
        for s in m["devices"][0]["surfaces"].as_array_mut().unwrap() {
            s.as_object_mut().unwrap().remove("tag_layouts");
        }
    })));
    let no_profile = make(Some(Box::new(|m| {
        m.as_object_mut().unwrap().remove("profile");
    })));
    let old_format = make(Some(Box::new(|m| m["schema_version"] = "5.1".into())));
    let unsafe_id = make(Some(Box::new(|m| m["profile"]["id"] = "../x".into())));
    let corrupt = make(None);
    std::fs::write(corrupt.join("manifest.json"), "{\"session_id\":").unwrap();
    let bad_targets = make(Some(Box::new(|m| m["devices"][0]["validation_targets_norm"] = serde_json::json!([[0.5]]))));
    // A profile here under the recording's id in another letter case.
    lab.save(&study("study-a", "Reading here"));
    let case_only = record(&lab.sessions(), &study("Study-A", "Reading"), 1);
    // A profile here under the recording's exact id.
    lab.save(&study("study-x", "Reading X here"));
    let exact = record(&lab.sessions(), &study("study-x", "Reading"), 1);

    let g = lab.launch();
    let listed = recorded_sessions(&lab.sessions(), &g.profiles()).unwrap();
    let find = |d: &Path| listed.iter().find(|s| Path::new(&s.path) == d).expect("listed").clone();
    assert_eq!(find(&current).profile_restore_refusal, None);
    let expect = [
        (&no_layouts, "tag layouts"),
        (&no_profile, "names no study profile"),
        (&old_format, "format 5.1"),
        (&unsafe_id, "safe file name"),
        (&corrupt, "not valid JSON"),
        (&bad_targets, "validation targets"),
        (&case_only, "letter case"),
        (&exact, "switch to it"),
    ];
    for (dir, words) in expect {
        let refusal = find(dir).profile_restore_refusal.expect("a refusal");
        assert!(refusal.contains(words), "{refusal}");
        let restore = g.restore_profile_from_recording(dir.clone()).await.unwrap_err();
        assert_eq!(refusal, restore, "the listing and restore give one sentence");
    }
    let c = find(&corrupt);
    let name = corrupt.file_name().unwrap().to_string_lossy().to_string();
    assert_eq!((c.session_id.as_str(), c.dir_name.as_str()), (name.as_str(), name.as_str()), "listed as before");
    assert_eq!(c.path, corrupt.to_string_lossy());
    assert_eq!((c.profile_id, c.device_count), (None, 0));
    // Listed as restorable: restore agrees.
    g.restore_profile_from_recording(current).await.expect("a free id restores");
}

/// No report on disk reads as `None`, not an error.
#[test]
fn fixation_and_delivery_detail_are_none_before_either_analysis_has_run() {
    let dir = std::env::temp_dir().join(format!("gazedeck-archive-detail-missing-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    assert!(read_delivery_detail(&dir).unwrap().is_none());
    std::fs::remove_dir_all(&dir).ok();
}

/// `read_delivery_detail` maps each device's/consumer's percentiles
/// through unchanged and carries the report's flags along for display.
#[test]
fn delivery_detail_maps_percentiles_from_the_report() {
    use gazedeck_analysis::delivery::{
        ConsumerDelivery, DeliveryReport, Definitions, DeviceDelivery, OffsetSeries, OffsetSource, Percentiles,
        DELIVERY_REPORT,
    };

    let dir = std::env::temp_dir().join(format!("gazedeck-archive-delivery-detail-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();

    let a_ms = Percentiles::from_unsorted(vec![1.0, 2.0, 3.0, 4.0, 5.0]).unwrap();
    let report = DeliveryReport {
        schema_version: gazedeck_analysis::delivery::DELIVERY_SCHEMA_VERSION,
        generated_at: "2026-09-14T00:00:00+00:00".to_string(),
        analysis_revision: None,
        build_commit: None,
        recording_format: None,
        gazedeck_version: "test".to_string(),
        session_id: "s1".to_string(),
        definitions: Definitions::default(),
        devices: vec![DeviceDelivery {
            device_id: 7,
            label: "Pupil Neon 1".to_string(),
            gaze_rows: 5,
            clock_pairs: 5,
            offset: OffsetSeries::default(),
            offset_source: OffsetSource::TwoWayProbe,
            sender_report_offset: None,
            time_echo: None,
            probe_model: None,
            same_clock: None,
            a_rows: 5,
            a_negative_rows: 0,
            a_ms: Some(a_ms.clone()),
            b_ms: None,
            pose: None, anchor: None,
        }],
        consumers: vec![ConsumerDelivery {
            peer: "127.0.0.1:9000".to_string(),
            echoes: 5,
            echoes_with_times: 0,
            unmatched_echoes: 0,
            c_rt_ms: Some(a_ms.clone()),
            o_k: OffsetSeries::default(),
            c_fwd_ms: None,
            c_back_ms: None,
            d1_ms: None,
            same_clock: Some(true),
            negative_return_legs: 0,
            pongs: 0,
            ping_rtt_ms: None,
            notes: 0,
        }],
        gaze_rows_total: 5,
        echo_rows_total: 5,
        flags: vec!["a flag".to_string()],
        echo_rows: Vec::new(),
        recording_unclosed: false,
    };
    report.write(&dir.join(DELIVERY_REPORT)).unwrap();

    let detail = read_delivery_detail(&dir).unwrap().expect("report present");
    assert_eq!(detail.devices.len(), 1);
    assert_eq!(detail.devices[0].label, "Pupil Neon 1");
    assert_eq!(detail.devices[0].a_ms.as_ref().unwrap().p50, a_ms.p50);
    assert_eq!(detail.devices[0].offset_source, OffsetSource::TwoWayProbe);
    assert!(detail.devices[0].b_ms.is_none());
    assert_eq!(detail.consumers[0].same_clock, Some(true));
    assert_eq!(detail.flags, vec!["a flag".to_string()]);

    std::fs::remove_dir_all(&dir).ok();
}

fn minimal_target(label: &str, matched: bool) -> gazedeck_core::validation::TargetScore {
    gazedeck_core::validation::TargetScore {
        label: label.to_string(),
        acc_x_deg: if matched { 0.3 } else { f64::NAN },
        acc_y_deg: if matched { -0.1 } else { f64::NAN },
        acc_deg: if matched { 0.32 } else { f64::NAN },
        rms_x_deg: f64::NAN,
        rms_y_deg: f64::NAN,
        rms_deg: f64::NAN,
        std_x_deg: f64::NAN,
        std_y_deg: f64::NAN,
        std_deg: f64::NAN,
        data_loss_pct: if matched { 2.0 } else { f64::NAN },
        matched_fixation: matched,
        match_distance_mm: if matched { 4.5 } else { f64::NAN },
        fixation_duration_ms: if matched { 1200.0 } else { f64::NAN },
        offset_x_mm: if matched { 3.0 } else { f64::NAN },
        offset_y_mm: if matched { -1.0 } else { f64::NAN },
    }
}

fn minimal_device(device_id: u32, label: &str, targets: Vec<gazedeck_core::validation::TargetScore>) -> gazedeck_core::validation::DeviceScore {
    gazedeck_core::validation::DeviceScore {
        device_id,
        device_label: label.to_string(),
        targets,
        overall_data_loss_pct: 1.5,
        loss_tracker_pct: 0.5,
        loss_freshness_pct: 0.5,
        loss_registration_pct: 0.5,
        loss_missing_pct: 0.0,
        loss_of_received_pct: 1.5,
        n_samples: 1000,
        n_expected_samples: 1000,
        gaze_rate_hz: Some(200.0),
        classifier_rate_hz: 200.0,
        n_fixations: 5,
        n_eligible_fixations: 5,
        dist_lim_mm: 25.0,
        classifier_distance_mm: 600.0,
        layout_max_distance_mm: 1000.0,
        classifier_distance_measured: true,
        layout_min_angle_deg: None,
        layout_needed_angle_deg: None,
        accuracy_threshold_deg: Some(1.5),
        median_acc_deg: 0.32,
        median_n: 1,
        global_shift_applied: true,
        capture_truncated: false,
        lag: None,
        nod_boundary: gazedeck_core::validation::NodBoundary::Marked,
        points_window: None,
        nod_window: None,
    }
}

/// A session that ran no validation episode reports empty, not an error.
#[test]
fn no_validation_directory_reads_as_empty() {
    let dir = std::env::temp_dir().join(format!("gazedeck-archive-validation-none-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    assert!(read_validation_episodes(&dir).is_empty());
    assert!(validation_summary(&dir).is_none());
    std::fs::remove_dir_all(&dir).ok();
}

/// A minimal `manifest.json`: one entry per (device_id, targets) with the fields `validation_surface_from_manifest` reads (`devices[].surface.{width_mm,height_mm}`, `devices[].validation_targets_norm`).
fn write_manifest_fixture(dir: &Path, devices: &[(u32, &[&str])]) {
    let entries: Vec<serde_json::Value> = devices
        .iter()
        .map(|(device_id, labels)| {
            // Only device 1's surface is named, so both reads are covered.
            let mut surface = serde_json::json!({ "width_mm": 297.0, "height_mm": 210.0, "viewing_distance_mm": 600.0 });
            if *device_id == 1 {
                surface["name"] = serde_json::json!("Left monitor");
            }
            serde_json::json!({
                "device_id": device_id,
                "surface": surface,
                "validation_targets_norm": labels.iter().map(|l| serde_json::json!({
                    "x_norm": 0.5, "y_norm": 0.5, "label": l,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    std::fs::write(
        dir.join("manifest.json"),
        serde_json::to_string_pretty(&serde_json::json!({ "schema_version": gazedeck_core::recording_format::FORMAT_VERSION, "devices": entries })).unwrap(),
    )
    .unwrap();
}

/// Writer and reader share `ValidationArtefact`: what `validation_complete` persists is read back bit-for-bit across two episodes on two devices, oldest first regardless of filename order; the lag each put on live gaze comes from the journal.
#[test]
fn round_trips_the_typed_artefact_across_devices_oldest_first() {
    let dir = std::env::temp_dir().join(format!("gazedeck-archive-validation-rt-{}", uuid::Uuid::new_v4()));
    let validation_dir = dir.join("validation");
    std::fs::create_dir_all(&validation_dir).unwrap();
    write_manifest_fixture(&dir, &[(1, &["T1", "T2"]), (2, &["T1"])]);

    let newer = ValidationArtefact {
        episode_id: "ep-newer".to_string(),
        device_id: 2,
        completed_at: "2026-09-15T12:00:00+00:00".to_string(),
        target_count: 1,
        config: gazedeck_core::validation::ValidationConfig::default(),
        device: minimal_device(2, "Tobii G3 1", vec![minimal_target("T1", true)]),
        verdict: Some(gazedeck_core::validation::EpisodeVerdict::AllMatched),
        conditions: vec![],
    };
    let older = ValidationArtefact {
        episode_id: "ep-older".to_string(),
        device_id: 1,
        completed_at: "2026-09-15T11:00:00+00:00".to_string(),
        target_count: 2,
        config: gazedeck_core::validation::ValidationConfig::default(),
        device: minimal_device(1, "Pupil Neon 1", vec![
            minimal_target("T1", true),
            minimal_target("T2", false),
        ]),
        verdict: Some(gazedeck_core::validation::EpisodeVerdict::SomeUnmatched),
        conditions: vec![gazedeck_core::validation::EpisodeVerdict::SomeUnmatched],
    };
    // Filename order (ep-newer < ep-older) runs against completion order, so
    // a sort by filename would get this wrong.
    newer.write(&dir).unwrap();
    older.write(&dir).unwrap();
    // Only the older episode's nod gave a usable lag.
    {
        use gazedeck_core::recording::{Journal, JournalEvent, JOURNAL_FILE};
        let journal = Journal::create(&dir.join(JOURNAL_FILE)).unwrap();
        journal.emit(JournalEvent::ValidationComplete { episode_id: "ep-older".into() }).unwrap();
        journal
            .emit(JournalEvent::SceneLagApplied {
                device_id: 1,
                episode_id: "ep-older".into(),
                lag_ms: 34.8,
                ci_low_ms: 31.0,
                ci_high_ms: 38.0,
            })
            .unwrap();
        journal.emit(JournalEvent::ValidationComplete { episode_id: "ep-newer".into() }).unwrap();
        assert!(journal.finish().complete());
    }

    let episodes = read_validation_episodes(&dir);
    assert_eq!(episodes.len(), 2);
    assert_eq!(episodes[0].episode_id, "ep-older", "oldest completed_at first");
    assert_eq!(episodes[0].device_id, 1);
    assert_eq!((episodes[0].matched, episodes[0].total), (1, 2));
    assert_eq!(episodes[1].episode_id, "ep-newer");
    assert_eq!((episodes[1].matched, episodes[1].total), (1, 1));
    assert_eq!(episodes[1].device.device_label, "Tobii G3 1");
    assert_eq!(episodes[0].surface.validation_targets.len(), 2, "device 1's manifest targets");
    assert_eq!(episodes[1].surface.validation_targets.len(), 1, "device 2's manifest targets");
    assert_eq!(episodes[0].surface.width_mm, 297.0);
    assert_eq!(episodes[0].surface.name.as_deref(), Some("Left monitor"), "the manifest surface's name");
    assert_eq!(episodes[1].surface.name, None, "an unnamed manifest surface");
    assert_eq!(episodes[0].lag_applied_ms, Some(34.8), "the journal's SceneLagApplied for ep-older");
    assert_eq!(episodes[1].lag_applied_ms, None, "ep-newer applied no lag");
    assert_eq!(episodes[0].verdict_given, Some(gazedeck_core::validation::EpisodeVerdict::SomeUnmatched), "the written verdict");
    assert_eq!(episodes[0].verdict, gazedeck_core::validation::EpisodeVerdict::PointsStepShort, "today's rule: no points window");

    let summary = validation_summary(&dir).expect("two episodes recorded");
    assert_eq!(summary.episode_count, 2);
    assert_eq!(summary.device_count, 2, "one episode per device here");

    std::fs::remove_dir_all(&dir).ok();
}

/// An episode whose device has no manifest entry cannot be drawn (no target positions): skipped, counted in `unreadable`, not hidden.
#[test]
fn an_episode_with_no_manifest_surface_is_skipped_not_half_rendered() {
    let dir = std::env::temp_dir().join(format!("gazedeck-archive-validation-no-manifest-{}", uuid::Uuid::new_v4()));
    let validation_dir = dir.join("validation");
    std::fs::create_dir_all(&validation_dir).unwrap();
    // No manifest.json at all in this session directory.

    let artefact = ValidationArtefact {
        episode_id: "ep1".to_string(),
        device_id: 1,
        completed_at: "2026-09-15T11:00:00+00:00".to_string(),
        target_count: 1,
        config: gazedeck_core::validation::ValidationConfig::default(),
        device: minimal_device(1, "Pupil Neon 1", vec![minimal_target("T1", true)]),
        verdict: None,
        conditions: vec![],
    };
    std::fs::write(
        validation_dir.join("ep1.json"),
        serde_json::to_string_pretty(&artefact).unwrap(),
    )
    .unwrap();

    assert!(read_validation_episodes(&dir).is_empty());
    let summary = validation_summary(&dir).expect("the skipped episode is counted, not hidden");
    assert_eq!(summary.episode_count, 0);
    assert_eq!(summary.unreadable.len(), 1, "{:?}", summary.unreadable);
    assert!(summary.unreadable[0].line.starts_with("ep1.json: manifest.json cannot be read"), "{:?}", summary.unreadable);

    std::fs::remove_dir_all(&dir).ok();
}

/// A recording already being exported is refused, not written twice at
/// once; the entry clears when the export ends, even when it fails.
#[tokio::test]
async fn a_second_export_of_one_recording_is_refused_while_the_first_runs() {
    let dir = std::env::temp_dir().join(format!("gazedeck-export-twice-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let g = crate::GazeDeck::for_tests();
    let key = std::fs::canonicalize(&dir).unwrap();
    g.orchestrator().exports_in_flight.insert(key.clone());
    let twice = g.export_session_for_gazemapper(dir.clone(), None).await.unwrap_err();
    assert!(twice.contains("already being exported"), "{twice}");
    g.orchestrator().exports_in_flight.remove(&key);
    // No manifest: the export fails, and the entry is gone afterwards.
    assert!(g.export_session_for_gazemapper(dir.clone(), None).await.is_err());
    assert!(g.orchestrator().exports_in_flight.is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

/// The in-flight key is canonicalised on the blocking pool: a refused second export has still offloaded it.
#[tokio::test]
async fn export_canonicalises_on_the_blocking_pool() {
    let dir = std::env::temp_dir().join(format!("gazedeck-export-offload-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let g = crate::GazeDeck::for_tests();
    g.orchestrator().exports_in_flight.insert(std::fs::canonicalize(&dir).unwrap());
    let before = crate::blocking::test_hooks::offloads();
    let e = g.export_session_for_gazemapper(dir.clone(), None).await.unwrap_err();
    assert!(e.contains("already being exported"), "{e}");
    assert_eq!(crate::blocking::test_hooks::offloads(), before + 1);
    std::fs::remove_dir_all(&dir).ok();
}

/// While a session is live (evidence open, or a device streaming without one) every
/// offline job is refused before it touches disk or settings; with none, it passes
/// the check and fails later on the missing manifest.
#[tokio::test]
async fn offline_jobs_are_refused_while_a_session_is_live() {
    const SENTENCE: &str = "Not available during a session: it would slow live tracking. Stop the session first.";
    async fn errors(g: &crate::GazeDeck, dir: &std::path::Path) -> [String; 3] {
        [
            g.compute_session_fixations(dir.to_path_buf()).await.map(|_| ()).unwrap_err(),
            g.compute_session_delivery(dir.to_path_buf()).await.map(|_| ()).unwrap_err(),
            g.export_session_for_gazemapper(dir.to_path_buf(), None).await.map(|_| ()).unwrap_err(),
        ]
    }
    let base = std::env::temp_dir().join(format!("gazedeck-writing-{}", uuid::Uuid::new_v4()));
    let rec = gazedeck_core::recording::Recording::new_in(base.clone(), Some("live".into()), vec![]).unwrap();
    let dir = rec.session_dir.clone();
    let other = base.join("another-recording");
    std::fs::create_dir_all(&other).unwrap();

    // Evidence open: the recording itself and any other one.
    let (sink, seen) = crate::tests::recording_sink();
    let g = crate::GazeDeck::for_tests_with(crate::orchestrator::Orchestrator::for_tests(), sink);
    g.orchestrator().session.evidence = Some(std::sync::Arc::new(rec));
    for d in [&dir, &other] {
        for err in errors(&g, d).await {
            assert_eq!(err, SENTENCE);
        }
    }
    // The batch is refused whole: no step, nothing written.
    let batch = g.export_recordings_for_gazemapper(vec![dir.clone(), other.clone()], None).await.map(|_| ()).unwrap_err();
    assert_eq!(batch, SENTENCE);
    assert!(seen.lock().unwrap().iter().all(|e| !matches!(e, crate::AppEvent::MapperExport(_))), "no step event");
    assert!(!other.join(super::DEFAULT_EXPORT_DIR).exists());
    g.orchestrator().session.evidence = None;

    // A device streaming, no recording.
    let g = crate::GazeDeck::for_tests();
    let _guards = crate::session::tests::add_device(&g, 1, crate::session::tests::ready_state());
    assert!(g.orchestrator().session.evidence.is_none());
    for err in errors(&g, &other).await {
        assert_eq!(err, SENTENCE);
    }
    assert_eq!(g.export_recordings_for_gazemapper(vec![other.clone()], None).await.map(|_| ()).unwrap_err(), SENTENCE);

    // Neither: past the check, the missing manifest fails it.
    let g = crate::GazeDeck::for_tests();
    for err in errors(&g, &other).await {
        assert_ne!(err, SENTENCE);
    }
    std::fs::remove_dir_all(&base).ok();
}

/// Export nod boundary: a 5.2 artefact's own split (even with the journal mark missing), else the journal's mark, else start + 2 s per target when the artefact has a lag score, else none. A second mark does not move the first.
#[test]
fn the_export_takes_the_marked_nod_then_the_inferred_one_then_none() {
    use gazedeck_analysis::recorded_session::JournalRow;
    use gazedeck_core::recording_format::JournalEvent;
    use gazedeck_core::validation::NodBoundary;

    let dir = std::env::temp_dir().join(format!("gazedeck-export-nod-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join("validation")).unwrap();
    let artefact = |id: &str, lag: bool| {
        let mut device = serde_json::to_value(minimal_device(0, "d", vec![minimal_target("T1", true)])).unwrap();
        if lag {
            device["lag"] = serde_json::json!({
                "status": gazedeck_core::validation::LagStatus::Good, "lag_ms": 30.0, "ci_low_ms": 28.0,
                "ci_high_ms": 32.0, "vor_gain": 0.95, "windows": 12, "rejected": 0, "head_motion_deg": 80.0,
            });
        }
        if id == "s" {
            // 5.2: marked live, the journal row lost to a failed write.
            device["nod_boundary"] = serde_json::json!("marked");
            device["points_window"] = serde_json::json!([400.25, 405.5]);
            device["nod_window"] = serde_json::json!([405.52, 412.0]);
        }
        let v = serde_json::json!({
            "episode_id": id, "device_id": 0, "completed_at": "2026-09-28T12:00:00+00:00", "target_count": 3,
            "config": gazedeck_core::validation::ValidationConfig::default(), "device": device,
        });
        std::fs::write(dir.join("validation").join(format!("{id}.json")), v.to_string()).unwrap();
    };
    artefact("m", true);
    artefact("i", true);
    artefact("n", false);
    artefact("s", true);
    let row = |seq: u64, wall_ts: f64, event: JournalEvent| JournalRow { seq, wall_ts, row: event };
    let journal = vec![
        row(1, 100.0, JournalEvent::ValidationStart { episode_id: "m".into(), device_id: 0 }),
        row(2, 104.5, JournalEvent::ValidationNodStart { episode_id: "m".into() }),
        row(3, 106.0, JournalEvent::ValidationNodStart { episode_id: "m".into() }),
        row(4, 110.0, JournalEvent::ValidationComplete { episode_id: "m".into() }),
        row(5, 200.0, JournalEvent::ValidationStart { episode_id: "i".into(), device_id: 0 }),
        row(6, 204.5, JournalEvent::SegmentStart { kind: "i".into() }),
        row(7, 215.0, JournalEvent::ValidationComplete { episode_id: "i".into() }),
        row(8, 300.0, JournalEvent::ValidationStart { episode_id: "n".into(), device_id: 0 }),
        row(9, 305.0, JournalEvent::ValidationComplete { episode_id: "n".into() }),
        row(10, 400.0, JournalEvent::ValidationStart { episode_id: "s".into(), device_id: 0 }),
        row(11, 412.1, JournalEvent::ValidationComplete { episode_id: "s".into() }),
    ];
    let marked = nod_starts_in(&journal);
    let (eps, warnings) = episodes_with_nod(&dir, &journal, 0, &marked);
    assert!(warnings.is_empty(), "every artefact reads: {warnings:?}");
    let got: Vec<(&str, Option<f64>, NodBoundary)> = eps.iter().map(|e| (e.episode_id.as_str(), e.nod_wall_ts, e.nod_boundary)).collect();
    assert_eq!(
        got,
        [
            ("m", Some(104.5), NodBoundary::Marked),
            ("i", Some(206.0), NodBoundary::Inferred),
            ("n", None, NodBoundary::Unsplit),
            ("s", None, NodBoundary::Marked)
        ]
    );
    assert_eq!(eps.iter().map(|e| e.scored_split_s).collect::<Vec<_>>(), [None, None, None, Some([400.25, 405.52, 412.0])]);
    std::fs::remove_dir_all(&dir).ok();
}

/// One artefact JSON of device 1: `matched` of three targets matched
/// (0.32 deg each), a 10 s points step, and `verdict` as given (`None`: no key).
fn raw_artefact(id: &str, matched: usize, verdict: Option<&str>) -> serde_json::Value {
    let targets = (0..3).map(|k| minimal_target(&format!("T{}", k + 1), k < matched)).collect();
    let mut device = minimal_device(1, "Pupil Neon 1", targets);
    device.points_window = Some([gazedeck_core::clock::DeviceTime(400.0), gazedeck_core::clock::DeviceTime(410.0)]);
    let mut v = serde_json::json!({
        "episode_id": id, "device_id": 1, "completed_at": format!("2026-09-28T12:00:0{}+00:00", id.len()), "target_count": 3,
        "config": gazedeck_core::validation::ValidationConfig::default(), "device": device,
    });
    if let Some(verdict) = verdict {
        v["verdict"] = serde_json::json!(verdict);
    }
    v
}

fn put_artefact(dir: &Path, v: &serde_json::Value) {
    let id = v["episode_id"].as_str().unwrap();
    std::fs::write(dir.join("validation").join(format!("{id}.json")), v.to_string()).unwrap();
}

fn write_raw_artefact(dir: &Path, id: &str, matched: usize, verdict: Option<&str>) {
    put_artefact(dir, &raw_artefact(id, matched, verdict));
}

/// A folder with a manifest for device 1 and the artefacts `vs`, listed.
fn list_artefacts(name: &str, vs: &[serde_json::Value]) -> Vec<crate::offline::ValidationEpisodeSummary> {
    let dir = std::env::temp_dir().join(format!("gazedeck-{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join("validation")).unwrap();
    write_manifest_fixture(&dir, &[(1, &["T1", "T2", "T3"])]);
    for v in vs {
        put_artefact(&dir, v);
    }
    let eps = read_validation_episodes(&dir);
    std::fs::remove_dir_all(&dir).ok();
    eps
}

/// The listing carries core's sentence per condition, same order, judged on the same score: short step, beyond reach (layout angles); over threshold hidden (untrusted matches).
#[test]
fn recorded_episode_carries_core_condition_notes() {
    use gazedeck_core::validation::EpisodeVerdict;
    let mut v = raw_artefact("a", 3, Some("all_matched"));
    v["device"]["layout_min_angle_deg"] = serde_json::json!(1.2);
    v["device"]["layout_needed_angle_deg"] = serde_json::json!(4.8);
    v["device"]["accuracy_threshold_deg"] = serde_json::json!(0.1);
    v["device"]["points_window"] = serde_json::json!([400.0, 400.6]);
    let eps = list_artefacts("condition-notes", &[v]);
    let e = &eps[0];
    assert_eq!(
        e.conditions,
        [EpisodeVerdict::PointsStepShort, EpisodeVerdict::BeyondLayoutReach]
    );
    assert_eq!(e.condition_notes.len(), e.conditions.len());
    for (i, c) in e.conditions.iter().enumerate() {
        assert_eq!(e.condition_notes[i], c.note(&e.device).unwrap(), "note {i}");
    }
    assert!(e.condition_notes[1].contains("1.2 deg apart"), "{:?}", e.condition_notes);
}

/// A 5.7 artefact is judged at its recorded threshold; one that is not a
/// positive number reads as not recorded, never as a pass.
#[test]
fn an_unusable_recorded_threshold_is_not_judged() {
    use crate::offline::ThresholdSource;
    use gazedeck_core::validation::EpisodeVerdict;
    let at = |id: &str, t: serde_json::Value| {
        let mut v = raw_artefact(id, 3, Some("all_matched"));
        v["device"]["accuracy_threshold_deg"] = t;
        v
    };
    let eps = list_artefacts("threshold", &[at("a", serde_json::json!(0.3)), at("bb", serde_json::json!(-1.0)), at("ccc", serde_json::json!(0.0))]);
    assert_eq!((eps[0].verdict, eps[0].accuracy_threshold_source), (EpisodeVerdict::AccuracyOverThreshold, ThresholdSource::Recorded));
    assert_eq!(eps[0].accuracy_threshold_deg, 0.3);
    for e in &eps[1..] {
        assert_eq!((e.verdict, e.accuracy_threshold_source), (EpisodeVerdict::AllMatched, ThresholdSource::Default), "{}", e.episode_id);
    }
}

/// A verdict this build does not know is no verdict given; the episode is
/// judged by today's rule.
#[test]
fn an_unknown_verdict_is_given_null_and_derived() {
    use gazedeck_core::validation::EpisodeVerdict;
    let mut v = raw_artefact("a", 3, Some("future_kind"));
    v["conditions"] = serde_json::json!(["future_kind", "some_unmatched"]);
    let eps = list_artefacts("unknown-given", &[v]);
    assert_eq!(eps[0].verdict_given, None);
    assert_eq!(eps[0].verdict, EpisodeVerdict::AllMatched);
    assert_eq!(eps[0].conditions, [], "written conditions are not trusted, today's rule lists");
}

/// A verdict a newer build wrote and this one does not know: the episode still lists with the derived verdict and the export still reads its nodding split.
#[test]
fn an_unknown_verdict_lists_derived_and_keeps_the_export_split() {
    use gazedeck_core::validation::{EpisodeVerdict, NodBoundary};
    let dir = std::env::temp_dir().join(format!("gazedeck-unknown-verdict-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join("validation")).unwrap();
    write_manifest_fixture(&dir, &[(1, &["T1", "T2", "T3"])]);
    write_raw_artefact(&dir, "f", 2, Some("future_kind"));
    let eps = read_validation_episodes(&dir);
    assert_eq!(eps.len(), 1, "the episode is listed");
    assert_eq!(eps[0].verdict, EpisodeVerdict::SomeUnmatched, "derived from 2/3 matched");

    // The export: the artefact's own split (points step 400 to 410 s, no nod
    // window: not found) is read through the same type.
    let text = std::fs::read_to_string(dir.join("validation").join("f.json")).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
    v["device"]["nod_boundary"] = serde_json::json!("not_found");
    std::fs::write(dir.join("validation").join("f.json"), v.to_string()).unwrap();
    use gazedeck_analysis::recorded_session::JournalRow;
    use gazedeck_core::recording_format::JournalEvent;
    let journal = vec![
        JournalRow { seq: 1, wall_ts: 100.0, row: JournalEvent::ValidationStart { episode_id: "f".into(), device_id: 1 } },
        JournalRow { seq: 2, wall_ts: 111.0, row: JournalEvent::ValidationComplete { episode_id: "f".into() } },
    ];
    let marked = nod_starts_in(&journal);
    let (spans, warnings) = episodes_with_nod(&dir, &journal, 1, &marked);
    assert!(warnings.is_empty(), "an unknown verdict reads: {warnings:?}");
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].nod_boundary, NodBoundary::NotFound);
    assert_eq!(spans[0].scored_split_s, Some([400.0, 410.0, 410.0]), "the split the artefact scored on");
    std::fs::remove_dir_all(&dir).ok();
}

/// A sessions root with the given `(dir name, manifest text)` recordings; `None` writes no
/// manifest.
fn sessions_root(tag: &str, sessions: &[(&str, Option<&str>)]) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("gazedeck-datasheet-{tag}-{}", uuid::Uuid::new_v4()));
    for (dir, manifest) in sessions {
        std::fs::create_dir_all(root.join(dir)).unwrap();
        if let Some(text) = manifest {
            std::fs::write(root.join(dir).join("manifest.json"), text).unwrap();
        }
    }
    root
}

fn datasheet_of(root: &Path, dir: &str) -> Vec<String> {
    let listed = recorded_sessions(root, &[]).expect("readable");
    listed.into_iter().find(|s| s.dir_name == dir).expect("listed").datasheet_calibration
}

/// A 5.2+ manifest names its source: the device on `spec_default` is listed by label, one
/// on its own read or a kept copy is not; an unlabelled one is named by model and serial.
#[test]
fn a_session_on_datasheet_calibration_lists_its_device() {
    let manifest = r#"{"devices":[
        {"label":"Tobii G3 1","device_type":"tobii_g3","hardware_id":"TG03B-1","calibration":{"source":"spec_default"}},
        {"label":"Tobii G3 2","device_type":"tobii_g3","hardware_id":"TG03B-2","calibration":{"source":"cache"}},
        {"label":"Pupil Neon 1","device_type":"neon","hardware_id":"ph-1","calibration":{"source":"device"}},
        {"label":"","device_type":"tobii_g3","hardware_id":"TG03B-3","calibration":{"source":"spec_default"}}]}"#;
    let root = sessions_root("current", &[("20261107_100000_run_a", Some(manifest))]);
    assert_eq!(datasheet_of(&root, "20261107_100000_run_a"), ["Tobii G3 1", "tobii_g3 TG03B-3"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// A Neon reads its own intrinsics: no flag.
#[test]
fn a_neon_session_has_no_datasheet_calibration() {
    let neon = r#"{"devices":[{"label":"Pupil Neon 1","device_type":"neon","calibration":{"source":"device"}}]}"#;
    let root = sessions_root("neon", &[("b", Some(neon))]);
    assert!(datasheet_of(&root, "b").is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

/// An unreadable or missing manifest beside a valid G3 `spec_default` session: both listed,
/// the broken ones with no flag.
#[test]
fn an_unreadable_manifest_lists_no_datasheet_calibration_and_the_listing_continues() {
    let g3 = r#"{"devices":[{"label":"Tobii G3 1","device_type":"tobii_g3","calibration":{"source":"spec_default"}}]}"#;
    let root = sessions_root("broken", &[("a_garbled", Some("{not json")), ("b_missing", None), ("c_g3", Some(g3))]);
    let listed = recorded_sessions(&root, &[]).expect("the listing continues");
    assert_eq!(listed.len(), 3);
    assert!(datasheet_of(&root, "a_garbled").is_empty());
    assert!(datasheet_of(&root, "b_missing").is_empty());
    assert_eq!(datasheet_of(&root, "c_g3"), ["Tobii G3 1"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// The export sidecar (both clients) says pupil diameter and eyelid aperture are in gaze.csv only; with no pupil value on any row it says why, from the footer, tracker and format.
#[tokio::test]
async fn export_says_pupil_diameter_is_in_gaze_csv() {
    use gazedeck_core::recording_format::{FORMAT_VERSION, GAZES_FILE, MANIFEST_FILE};
    // (device type, schema_version, footer gaze_payload_bytes or no footer, pupil on a row, expected why-sentence)
    type Case<'a> = (&'a str, &'a str, Option<&'a [u32]>, bool, Option<&'a str>);
    let cases: [Case; 5] = [
        ("neon", FORMAT_VERSION, Some(&[105]), true, None),
        ("neon", FORMAT_VERSION, Some(&[9]), false, Some("the Neon sent gaze payloads of 9 B (footer gaze_payload_bytes), which carry no eye state. Turn on Compute eye state in the Companion app.")),
        ("neon", FORMAT_VERSION, None, false, Some("the recording did not close")),
        (gazedeck_core::device::DeviceType::TobiiG3.wire_name(), FORMAT_VERSION, Some(&[]), false, Some("the G3 sent no finite eyeleft or eyeright pupildiameter")),
        ("neon", FORMAT_VERSION, Some(&[65, 105]), false, Some("every value it sent was missing or not finite")),
    ];
    for (device_type, version, footer, with_pupil, why) in cases {
        let dir = std::env::temp_dir().join(format!("gazedeck-p30-{}", uuid::Uuid::new_v4()));
        super::test_recording::write_exportable(&dir);
        let path = dir.join(MANIFEST_FILE);
        let mut manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        manifest["devices"][0]["device_type"] = device_type.into();
        manifest["schema_version"] = version.into();
        std::fs::write(&path, manifest.to_string()).unwrap();
        if let Some(lens) = footer {
            let f = serde_json::json!({"devices": [{"device_id": 1, "gaze_payload_bytes": lens}]});
            std::fs::write(dir.join("footer.json"), f.to_string()).unwrap();
        }
        if with_pupil {
            let gazes: Vec<serde_json::Value> = (0..5)
                .map(|k| {
                    let d = 1000.0 + f64::from(k) * 0.1;
                    let mut row = serde_json::json!({
                        "seq": k, "wall_ts": d - 900.0, "device_ts": d, "x_px": 1.0, "y_px": 1.0, "raw_x_norm": 0.5,
                        "raw_y_norm": 0.25, "valid": true, "dropped_by_freshness": false,
                    });
                    if k == 2 {
                        row["pupil_diameter_mm"] = serde_json::json!([3.5, null]);
                    }
                    row
                })
                .collect();
            super::test_recording::write_zst(&dir.join("devices").join("cam-1").join(GAZES_FILE), &gazes);
        }
        let run = crate::GazeDeck::for_tests().export_session_for_gazemapper(dir.clone(), None).await.expect("export runs");
        let what = format!("{device_type} {version} {footer:?} pupil {with_pupil}");
        assert_eq!(run.devices[0].error, None, "{what}");
        let out = std::path::PathBuf::from(run.devices[0].dir.clone().unwrap());
        let sidecar: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(out.join("gazedeck_export.json")).unwrap()).unwrap();
        let said: Vec<&str> = sidecar["not_contained"].as_array().unwrap().iter().filter_map(serde_json::Value::as_str).collect();
        assert!(!said.iter().any(|s| s.contains("not recorded") && s.contains("upil")), "{what}: {said:?}");
        assert!(
            said.contains(&"Pupil diameter and eyelid aperture, when the tracker sent them, are in gaze.csv only: an empty cell where the tracker sent nothing, otherwise the value as sent, 0 included."),
            "{what}: {said:?}"
        );
        let whys: Vec<&&str> = said.iter().filter(|s| s.starts_with("No pupil diameter in this recording")).collect();
        match why {
            None => assert!(whys.is_empty(), "{what}: {said:?}"),
            Some(w) => assert!(whys.len() == 1 && whys[0].contains(w), "{what}: {said:?}"),
        }
        let gaze_csv = std::fs::read_to_string(out.join("gaze.csv")).unwrap();
        if with_pupil {
            assert!(gaze_csv.lines().any(|l| l.contains(",3.500,,")), "{gaze_csv}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}

/// Newest first by the `started_at` instant: across the DST fall-back the later folder name started earlier; an undated recording lists last though its name sorts first.
#[test]
fn listing_orders_by_started_at_across_dst_fall_back() {
    let root = std::env::temp_dir().join(format!("gazedeck-dst-{}", uuid::Uuid::new_v4()));
    let put = |name: &str, manifest: &str| {
        std::fs::create_dir_all(root.join(name)).unwrap();
        std::fs::write(root.join(name).join("manifest.json"), manifest).unwrap();
    };
    put("2026-10-25 021000", r#"{"session_id":"a","started_at":"2026-10-25T02:10:00+01:00","devices":[]}"#);
    put("2026-10-25 023000", r#"{"session_id":"b","started_at":"2026-10-25T02:30:00+02:00","devices":[]}"#);
    put("2026-10-26 000000", "not json");
    let listed = recorded_sessions(&root, &[]).unwrap();
    let order: Vec<&str> = listed.iter().map(|s| s.dir_name.as_str()).collect();
    assert_eq!(order, ["2026-10-25 021000", "2026-10-25 023000", "2026-10-26 000000"]);
    std::fs::remove_dir_all(&root).ok();
}

/// Core's writer stores each tracker's wire name, the hello `tracker` spelling, and the shared parse reads it back.
#[test]
fn recorded_device_type_parses_back_and_matches_the_hello_tracker() {
    use gazedeck_core::device::DeviceType;
    use gazedeck_core::recording_format::{manifest_device_type, MANIFEST_FILE};
    let trackers = [DeviceType::Neon, DeviceType::TobiiG3];
    let sessions = std::env::temp_dir().join(format!("gazedeck-m78-{}", uuid::Uuid::new_v4()));
    let dir = super::test_recording::record_trackers(&sessions, &super::test_recording::plain_profile("m78"), &trackers);
    let manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join(MANIFEST_FILE)).unwrap()).unwrap();
    std::fs::remove_dir_all(&sessions).ok();
    let devices = manifest["devices"].as_array().expect("devices");
    assert_eq!(devices.len(), trackers.len());
    for (d, t) in devices.iter().zip(trackers) {
        assert_eq!(d["device_type"], t.wire_name(), "{d}");
        assert_eq!(manifest_device_type(d), Some(t), "{d}");
    }
}
