//! Every app reader of a recording's manifest goes through the core format gate
//! (`recording_format::ManifestFile`), for both clients.

use std::path::{Path, PathBuf};

use gazedeck_analysis::delivery::{DELIVERY_CSV, DELIVERY_REPORT};
use gazedeck_analysis::fixations::OfflineFixationConfig;
use gazedeck_analysis::{FIXATIONS_CSV, FIXATIONS_REPORT};
use gazedeck_core::recording_format::{FormatVersion, MANIFEST_FILE, VALIDATION_DIR};

use super::artefact_tests::exportable_recording;
use super::export::{export_for_gazemapper, DEFAULT_EXPORT_DIR};

/// The next major, as a manifest states it.
fn next_major() -> String {
    FormatVersion::next_major().to_string()
}

/// The refusal sentence for the next major, built from the gate's own words.
fn newer_major_sentence() -> String {
    gazedeck_core::recording_format::FormatRefusal::NotCurrent(FormatVersion::next_major()).to_string()
}

fn older_and_newer() -> (String, String) {
    let older = FormatVersion { major: FormatVersion::CURRENT.major - 1, ..FormatVersion::CURRENT };
    let newer = FormatVersion { minor: FormatVersion::CURRENT.minor + 1, ..FormatVersion::CURRENT };
    (older.to_string(), newer.to_string())
}

/// Rewrite the manifest's `schema_version` (`None`: drop the key).
pub(super) fn set_version(dir: &Path, version: Option<&str>) {
    let path = dir.join(MANIFEST_FILE);
    let mut manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let o = manifest.as_object_mut().unwrap();
    match version {
        Some(v) => o.insert("schema_version".into(), v.into()),
        None => o.remove("schema_version"),
    };
    std::fs::write(&path, manifest.to_string()).unwrap();
}

fn temp(what: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gazedeck-a62-{what}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Export, both clients' path: any format but the current one writes no export folder,
/// default or `--out`.
#[tokio::test]
async fn export_checks_recording_format() {
    let dir = exportable_recording();
    let name = dir.file_name().unwrap().to_owned();
    let out = temp("export-out");
    let (older, newer) = older_and_newer();
    let next = next_major();
    let cases: [(Option<&str>, String); 6] = [
        (Some(&next), newer_major_sentence()),
        (Some("7.1"), "format 7.1 and this build reads only format".into()),
        (Some(&older), format!("format {older} and this build reads only format")),
        (Some(&newer), format!("format {newer} and this build reads only format")),
        (Some("3.16"), "format 3.16".into()),
        (None, "no schema_version".into()),
    ];
    for (version, said) in &cases {
        set_version(&dir, *version);
        for to in [None, Some(out.clone())] {
            let err = export_for_gazemapper(dir.clone(), to).await.expect_err("refused");
            assert!(err.contains(said.as_str()), "{version:?}: {err}");
        }
        assert!(!dir.join(DEFAULT_EXPORT_DIR).exists(), "{version:?}: no <recording>/export");
        assert!(!out.join(&name).exists(), "{version:?}: no <out>/<name>");
    }
    set_version(&dir, Some(gazedeck_core::recording_format::FORMAT_VERSION));
    export_for_gazemapper(dir.clone(), None).await.expect("positive control: the current format exports");
    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&out).ok();
}

#[tokio::test]
async fn analysis_refuses_newer_major_recording() {
    analysis_refuses(&next_major(), &newer_major_sentence()).await;
}

/// The format before the live surface rule changed (8.0) reads its `gazes.surface` another way.
#[tokio::test]
async fn analysis_refuses_older_major_recording() {
    analysis_refuses("7.1", "format 7.1 and this build reads only format").await;
}

/// Fixations and delivery (the GUI command and CLI `analyse` share these): a recording at `version` is
/// refused with `said`, writes none of the four files, and leaves existing ones as they were.
async fn analysis_refuses(version: &str, said: &str) {
    let outputs = [FIXATIONS_CSV, FIXATIONS_REPORT, DELIVERY_CSV, DELIVERY_REPORT];
    let dir = temp("analysis");
    super::fixations_tests::write_recording(&dir);
    set_version(&dir, Some(version));
    let run_both = |dir: PathBuf| async move {
        let fixations = super::compute_fixations(dir.clone(), OfflineFixationConfig::default()).await;
        let delivery = super::compute_delivery(dir).await;
        (fixations.map(|_| ()), delivery.map(|_| ()))
    };

    let (fixations, delivery) = run_both(dir.clone()).await;
    for err in [fixations.expect_err("fixations refused"), delivery.expect_err("delivery refused")] {
        assert!(err.contains(said), "{version}: {err}");
    }
    for f in outputs {
        assert!(!dir.join(f).exists(), "{f} written for a refused recording");
    }

    for (i, f) in outputs.iter().enumerate() {
        std::fs::write(dir.join(f), format!("earlier run {i}")).unwrap();
    }
    let (fixations, delivery) = run_both(dir.clone()).await;
    assert!(fixations.is_err() && delivery.is_err());
    for (i, f) in outputs.iter().enumerate() {
        assert_eq!(std::fs::read(dir.join(f)).unwrap(), format!("earlier run {i}").into_bytes(), "{f} changed");
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// A number `schema_version` reads as the Unparseable sentence everywhere, never as Missing.
#[tokio::test]
async fn a_non_string_schema_version_is_unparseable_at_every_reader() {
    let root = temp("numeric");
    let dir = root.join("rec");
    std::fs::create_dir_all(&dir).unwrap();
    let m = serde_json::json!({ "schema_version": 7.1, "session_id": "rec", "started_at": "2026-11-08T10:00:00+01:00",
        "profile": { "id": "p1", "name": "Reading" },
        "devices": [{ "label": "Neon rec", "device_type": "neon", "hardware_id": "hw-num" }] });
    std::fs::write(dir.join(MANIFEST_FILE), m.to_string()).unwrap();
    let sentence = gazedeck_core::recording_format::FormatRefusal::Unparseable("7.1".into()).to_string();

    let gate = gazedeck_core::recording_format::ManifestFile::read(&dir).unwrap_err().to_string();
    assert_eq!(gate, sentence);
    let listed = super::listing::listed_recording(&dir, None, true).analysis_refusal.expect("refused");
    assert!(listed.starts_with(&sentence), "{listed}");
    assert_eq!(super::listing::listed_recording(&dir, Some(&[]), true).profile_restore_refusal, Some(sentence.clone()));
    assert!(crate::devices::device_labels::seeds_from_recordings(&root).is_empty());
    let config = temp("numeric-config");
    let g = crate::GazeDeck::for_tests_at(config.clone());
    assert_eq!(g.compute_session_fixations(dir.clone()).await.unwrap_err(), sentence);
    std::fs::remove_dir_all(&root).ok();
    std::fs::remove_dir_all(&config).ok();
}

/// 7.1 has the current keys (bench replay reads it) but another `gazes.surface` rule: every app
/// reader still refuses it with the NotCurrent sentence naming 7.1 and the current format.
#[tokio::test]
async fn a_same_keys_older_format_is_refused_at_every_reader() {
    use gazedeck_core::recording_format::{FormatRefusal, ManifestFile, FORMAT_VERSION};
    let sentence = FormatRefusal::NotCurrent(FormatVersion { major: 7, minor: 1 }).to_string();
    assert!(sentence.contains("format 7.1") && sentence.contains(FORMAT_VERSION), "{sentence}");
    let root = temp("same-keys");
    let (dir, other) = (root.join("rec"), root.join("other"));
    super::test_recording::write_exportable(&dir);
    super::test_recording::write_exportable(&other);
    for (d, hw) in [(&dir, "hw-prev"), (&other, "hw-now")] {
        super::test_recording::edit_manifest(d, |m| {
            m["devices"][0]["device_type"] = "neon".into();
            m["devices"][0]["hardware_id"] = hw.into();
        });
    }
    set_version(&dir, Some("7.1"));

    assert_eq!(ManifestFile::read(&dir).unwrap_err().to_string(), sentence);
    let listed = super::listing::listed_recording(&dir, None, true).analysis_refusal.expect("refused");
    assert!(listed.starts_with(&sentence), "{listed}");
    let err = export_for_gazemapper(dir.clone(), None).await.expect_err("export refused");
    assert!(err.contains(&sentence), "{err}");
    assert_eq!(super::listing::listed_recording(&dir, Some(&[]), true).profile_restore_refusal, Some(sentence.clone()));
    let seeded: Vec<String> =
        crate::devices::device_labels::seeds_from_recordings(&root).values().map(|s| s.hardware_id.clone()).collect();
    assert_eq!(seeded, ["hw-now"], "only the current recording seeds");
    let shared = super::shared_participants::shared_participants(&[dir.clone(), other.clone()]);
    assert!(format!("{shared:?}").contains(&sentence), "{shared:?}");
    let config = temp("same-keys-config");
    let g = crate::GazeDeck::for_tests_at(config.clone());
    assert_eq!(g.compute_session_fixations(dir.clone()).await.unwrap_err(), sentence);
    let fixations = super::compute_fixations(dir.clone(), OfflineFixationConfig::default()).await.map(|_| ()).unwrap_err();
    let delivery = super::compute_delivery(dir.clone()).await.map(|_| ()).unwrap_err();
    for err in [fixations, delivery] {
        assert!(err.contains(&sentence), "{err}");
    }
    std::fs::remove_dir_all(&root).ok();
    std::fs::remove_dir_all(&config).ok();

    // validation: an unreadable entry with the sentence, no episode drawn.
    let dir = temp("same-keys-validation");
    super::fixations_tests::write_recording(&dir);
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    let mut m: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join(MANIFEST_FILE)).unwrap()).unwrap();
    m["devices"][0]["surfaces"] = serde_json::json!([{ "name": "Sheet", "width_mm": 297.0, "height_mm": 210.0 }]);
    m["devices"][0]["validation_targets_norm"] = serde_json::json!([{ "x_norm": 0.5, "y_norm": 0.5, "label": "T1" }]);
    std::fs::write(dir.join(MANIFEST_FILE), m.to_string()).unwrap();
    let artefact = super::artefact_tests::artefact("ep", 7, "2026-11-08T09:00:00+01:00");
    std::fs::write(dir.join(VALIDATION_DIR).join("ep.json"), artefact.to_string()).unwrap();
    assert_eq!(super::read_validation_episodes(&dir).len(), 1, "positive control: a current manifest draws it");
    set_version(&dir, Some("7.1"));
    assert!(super::read_validation_episodes(&dir).is_empty());
    let summary = super::validation_summary(&dir).expect("listed");
    assert_eq!(summary.unreadable.len(), 1, "{:?}", summary.unreadable);
    assert!(summary.unreadable[0].line.contains(&sentence), "{:?}", summary.unreadable);
    std::fs::remove_dir_all(&dir).ok();
}

/// The app's other manifest readers: label seeds, the validation scan, the listing.
#[test]
fn manifest_gate() {
    // seeds: only a current manifest seeds; a newer major, an unversioned and an old one do not.
    let root = temp("seeds");
    let next = next_major();
    for (name, version, hw) in [
        ("a_new", Some(next.as_str()), "hw-new"),
        ("b_none", None, "hw-none"),
        ("c_old", Some("3.16"), "hw-old"),
        ("d_now", Some(gazedeck_core::recording_format::FORMAT_VERSION), "hw-now"),
        ("e_prev", Some("7.1"), "hw-prev"),
    ] {
        std::fs::create_dir_all(root.join(name)).unwrap();
        let mut m = serde_json::json!({ "session_id": name, "started_at": "2026-11-08T10:00:00+01:00",
            "devices": [{ "label": format!("Neon {name}"), "device_type": "neon", "hardware_id": hw }] });
        if let Some(v) = version {
            m["schema_version"] = v.into();
        }
        std::fs::write(root.join(name).join(MANIFEST_FILE), m.to_string()).unwrap();
    }
    let seeds = crate::devices::device_labels::seeds_from_recordings(&root);
    let mut seeded: Vec<&str> = seeds.values().map(|s| s.hardware_id.as_str()).collect();
    seeded.sort_unstable();
    assert_eq!(seeded, ["hw-now"]);

    // listing: lenient, a refused recording is still listed with its label.
    let listed = super::recorded_sessions(&root, &[]).expect("readable");
    assert_eq!(listed.len(), 5);
    assert!(listed.iter().any(|s| s.dir_name == "a_new" && s.label.is_none() && s.session_id == "a_new"));
    let prev = listed.iter().find(|s| s.dir_name == "e_prev").and_then(|s| s.analysis_refusal.clone()).expect("7.1 refused");
    assert!(prev.contains("format 7.1 and this build reads only format"), "{prev}");
    std::fs::remove_dir_all(&root).ok();

    // validation: a refused manifest is an unreadable entry with the sentence, no episode drawn.
    let dir = temp("validation");
    super::fixations_tests::write_recording(&dir);
    std::fs::create_dir_all(dir.join(VALIDATION_DIR)).unwrap();
    let mut m: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join(MANIFEST_FILE)).unwrap()).unwrap();
    m["devices"][0]["surfaces"] = serde_json::json!([{ "name": "Sheet", "width_mm": 297.0, "height_mm": 210.0 }]);
    m["devices"][0]["validation_targets_norm"] = serde_json::json!([{ "x_norm": 0.5, "y_norm": 0.5, "label": "T1" }]);
    std::fs::write(dir.join(MANIFEST_FILE), m.to_string()).unwrap();
    let artefact = super::artefact_tests::artefact("ep", 7, "2026-11-08T09:00:00+01:00");
    std::fs::write(dir.join(VALIDATION_DIR).join("ep.json"), artefact.to_string()).unwrap();
    assert_eq!(super::read_validation_episodes(&dir).len(), 1, "positive control: a current manifest draws it");
    set_version(&dir, Some(&next_major()));
    assert!(super::read_validation_episodes(&dir).is_empty());
    let summary = super::validation_summary(&dir).expect("listed");
    assert_eq!(summary.unreadable.len(), 1, "{:?}", summary.unreadable);
    assert!(summary.unreadable[0].line.starts_with("ep.json: "), "{:?}", summary.unreadable);
    assert!(summary.unreadable[0].line.contains(&newer_major_sentence()), "{:?}", summary.unreadable);
    std::fs::remove_dir_all(&dir).ok();
}

/// A row refused by format names its format and the version that recorded it (`0.<format>`), with its build when the manifest has one; never exported, its format is what Start counts.
#[test]
fn other_format_refusal_names_build() {
    let root = temp("build");
    let dir = root.join("r");
    super::test_recording::write_exportable(&dir);
    set_version(&dir, Some("7.0"));
    super::test_recording::edit_manifest(&dir, |m| m["software"] = serde_json::json!({ "version": "0.7.0", "build_commit": "abc1234" }));
    let row = |root: &Path| super::recorded_sessions(root, &[]).unwrap().remove(0);
    let listed = row(&root);
    let refusal = listed.analysis_refusal.unwrap();
    assert!(refusal.contains("format 7.0") && refusal.contains("recorded by GazeDeck 0.7.0, build abc1234"), "{refusal}");
    super::test_recording::edit_manifest(&dir, |m| m["software"] = serde_json::json!({ "version": "0.7.0" }));
    let refusal = row(&root).analysis_refusal.unwrap();
    assert!(refusal.contains("recorded by GazeDeck 0.7.0;") && !refusal.contains(", build"), "{refusal}");
    // The version follows the format: a manifest's own version is not read while its format parses.
    super::test_recording::edit_manifest(&dir, |m| m["software"] = serde_json::json!({ "version": "0.3.0", "build_commit": "abc1234" }));
    let refusal = row(&root).analysis_refusal.unwrap();
    assert!(refusal.contains("GazeDeck 0.7.0, build abc1234") && !refusal.contains("0.3.0"), "{refusal}");
    // No format: the manifest's own version stands, else the build alone.
    set_version(&dir, None);
    let refusal = row(&root).analysis_refusal.unwrap();
    assert!(refusal.contains("recorded by GazeDeck 0.3.0, build abc1234"), "{refusal}");
    super::test_recording::edit_manifest(&dir, |m| m["software"] = serde_json::json!({ "build_commit": "abc1234" }));
    let refusal = row(&root).analysis_refusal.unwrap();
    assert!(refusal.contains("recorded by GazeDeck build abc1234"), "{refusal}");
    set_version(&dir, Some("7.0"));
    assert_eq!(listed.other_format.as_deref(), Some("7.0"));
    assert!(listed.counts_at_start, "refused, never exported: Start counts it");
    let export = dir.join(super::DEFAULT_EXPORT_DIR);
    std::fs::create_dir_all(&export).unwrap();
    std::fs::write(export.join(gazedeck_analysis::export::REPORT_FILE), b"{}").unwrap();
    let after = row(&root);
    assert_eq!((after.counts_at_start, after.other_format.as_deref()), (false, Some("7.0")), "exported: still other format, no longer counted");
    let readable = temp("build-readable");
    super::test_recording::write_exportable(&readable.join("r"));
    assert!(!row(&readable).counts_at_start, "a readable recording never counts");
    std::fs::remove_dir_all(&readable).ok();
    super::test_recording::edit_manifest(&dir, |m| m["software"] = serde_json::json!({ "build_commit": null }));
    let refusal = row(&root).analysis_refusal.unwrap();
    assert!(refusal.contains("format 7.0") && refusal.contains("recorded by GazeDeck 0.7.0;") && !refusal.contains(", build"), "{refusal}");
    std::fs::remove_dir_all(&root).ok();
}

/// Another format is a software refusal, not a data verdict: quality null (not judged), refusal kept, for clean,
/// unclosed and incomplete recordings; its integrity lines stay in `problems`.
#[test]
fn other_format_recording_is_not_judged() {
    use super::test_recording::{device_integrity, footer};
    let clean = footer(&[device_integrity(true, 0, 0)], true);
    let incomplete = footer(&[device_integrity(false, 3, 0)], true);
    for version in ["5.3", "7.0"] {
        for (what, f) in [("clean", Some(clean.clone())), ("unclosed", None), ("incomplete device", Some(incomplete.clone()))] {
            let root = temp("not-judged");
            let dir = root.join("r");
            std::fs::create_dir_all(&dir).unwrap();
            let manifest = serde_json::json!({
                "schema_version": version, "session_id": "r", "devices": [{"device_id": 1, "label": "Neon A"}],
                "profile": {"id": null, "name": null, "validation_enabled": true}, "software": {"build_commit": "abc1234"},
            });
            std::fs::write(dir.join(MANIFEST_FILE), manifest.to_string()).unwrap();
            if let Some(f) = &f {
                std::fs::write(dir.join(gazedeck_core::recording_format::FOOTER_FILE), f.to_string()).unwrap();
            }
            let info = super::recorded_sessions(&root, &[]).unwrap().remove(0);
            let refusal = info.analysis_refusal.clone().unwrap();
            assert!(refusal.contains(version) && refusal.ends_with(&format!("It was recorded by GazeDeck 0.{version}, build abc1234; export it with that version.")), "{what}: {refusal}");
            assert_eq!(info.other_format.as_deref(), Some(version), "{what}");
            assert!(info.quality.is_none(), "{version} {what}: {:?}", info.quality);
            assert!(info.validation.is_none(), "{what}: {:?}", info.validation);
            match what {
                "unclosed" => assert!(info.problems.iter().any(|p| p.starts_with("footer.json missing or unreadable: the recording did not close")), "{what}: {:?}", info.problems),
                "incomplete device" => assert!(info.problems.iter().any(|p| p.starts_with("Neon A")), "{what}: {:?}", info.problems),
                _ => assert!(info.problems.is_empty(), "{what}: {:?}", info.problems),
            }
            std::fs::remove_dir_all(&root).ok();
        }
    }
}

/// Folders beside the sent ones that their profile excludes, in any format: each in the bundle's `excluded`,
/// participants by the listing's identity (one device the label base; more `<base> / <device>` from the listing's
/// device names, never from a foreign manifest read as this build's; no `schema_version` the base). A manifest
/// without `session_id` is excluded under its folder name, as the GUI stores it.
#[tokio::test]
async fn gazeplotter_bundle_names_other_format_exclusion_beside() {
    use super::auto_analysis_tests::{bundle_manifest, fixation_recording, settled, Lab};
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let p01 = fixation_recording(&deck, &a, "20260101-000000_p01", "P01", false);
    let p02 = fixation_recording(&deck, &a, "20260101-000001_p02", "P02", false);
    let p03 = fixation_recording(&deck, &a, "20260101-000002_p03", "P03", false);
    let p04 = fixation_recording(&deck, &a, "20260101-000003_p04", "P04", false);
    let p05 = fixation_recording(&deck, &a, "20260101-000004_p05", "P05", false);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    set_version(&p02, Some("7.0"));
    set_version(&p03, Some("7.0"));
    // Another format's device shape: `name`, no `label` on the first, an unknown key; the listing still names them.
    super::test_recording::edit_manifest(&p03, |m| {
        m["devices"] = serde_json::json!([
            { "device_id": 1, "device_type": "Neon", "hardware_id": "abc", "stream": 3 },
            { "device_id": 2, "label": "G3 lab" },
        ]);
    });
    set_version(&p04, None);
    super::test_recording::edit_manifest(&p05, |m| {
        m.as_object_mut().unwrap().remove("session_id");
    });
    let ids = ["20260101-000001_p02", "20260101-000002_p03", "20260101-000003_p04", "20260101-000004_p05"];
    deck.set_profile_excluded("A", ids.iter().map(|s| (*s).into()).collect()).await.unwrap();
    let summary = deck.export_study_for_gazeplotter(vec![p01], Some("study".into()), false).await.unwrap();
    let m = bundle_manifest(&summary);
    assert_eq!(
        m["excluded"],
        serde_json::json!([
            { "folder": "20260101-000001_p02", "participants": ["P02"], "in_bundle": false },
            { "folder": "20260101-000002_p03", "participants": ["P03 / Neon abc", "P03 / G3 lab"], "in_bundle": false },
            { "folder": "20260101-000003_p04", "participants": ["P04"], "in_bundle": false },
            { "folder": "20260101-000004_p05", "participants": ["P05"], "in_bundle": false },
        ]),
        "{m}"
    );
    assert_eq!(m["left_out"], serde_json::json!([]), "{m}");
    assert_eq!(m["recordings"].as_array().unwrap().len(), 1, "{m}");
}

/// A sent recording in another format that its profile excludes is refused as an exclusion, as a current one,
/// named by its listing name beside its folder; nothing written.
#[tokio::test]
async fn gazeplotter_bundle_refuses_other_format_sent_exclusion() {
    use super::auto_analysis_tests::{fixation_recording, settled, Lab};
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let p01 = fixation_recording(&deck, &a, "20260101-000000_p01", "P01", false);
    let p02 = fixation_recording(&deck, &a, "20260101-000001_p02", "P02", false);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    set_version(&p02, Some("7.0"));
    deck.set_profile_excluded("A", vec!["20260101-000001_p02".into()]).await.unwrap();
    let exports = deck.sessions_dir().parent().unwrap().join(super::study_export::EXPORTS_DIR);
    let refused = deck.export_study_for_gazeplotter(vec![p01, p02.clone()], Some("study".into()), false).await.unwrap_err();
    assert_eq!(
        refused,
        format!("Excluded from their study: P02 ({}). Tick them in Analyse, or pass --include-excluded to the CLI export, to include them; nothing was written.", p02.display())
    );
    assert!(!exports.exists() || std::fs::read_dir(&exports).unwrap().next().is_none(), "no bundle folder written");
}

/// Sent with `include_excluded`: an excluded other-format recording is left out with the listing's format clause
/// and named in `excluded` (`in_bundle` false, participants by the listing's rule).
#[tokio::test]
async fn gazeplotter_bundle_lists_other_format_sent_exclusion_left_out() {
    use super::auto_analysis_tests::{bundle_manifest, fixation_recording, settled, Lab};
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let p01 = fixation_recording(&deck, &a, "20260101-000000_p01", "P01", false);
    let p02 = fixation_recording(&deck, &a, "20260101-000001_p02", "P02", false);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    set_version(&p02, Some("7.0"));
    deck.set_profile_excluded("A", vec!["20260101-000001_p02".into()]).await.unwrap();
    let summary = deck.export_study_for_gazeplotter(vec![p01, p02.clone()], Some("study".into()), true).await.unwrap();
    assert_eq!(summary.left_out.len(), 1, "{summary:?}");
    assert_eq!(summary.left_out[0].path, p02.display().to_string());
    let reason = &summary.left_out[0].reason;
    assert!(reason.starts_with("this recording") && reason.contains("format 7.0"), "{reason}");
    let m = bundle_manifest(&summary);
    assert_eq!(m["excluded"], serde_json::json!([{ "folder": "20260101-000001_p02", "participants": ["P02"], "in_bundle": false }]), "{m}");
}

/// A sent other-format recording its study keeps (not excluded) is left out by format only: never refused, never in `excluded`.
#[tokio::test]
async fn gazeplotter_bundle_leaves_out_other_format_sent_exclusion_by_format() {
    use super::auto_analysis_tests::{bundle_manifest, fixation_recording, settled, Lab};
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let p01 = fixation_recording(&deck, &a, "20260101-000000_p01", "P01", false);
    let p02 = fixation_recording(&deck, &a, "20260101-000001_p02", "P02", false);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    set_version(&p02, Some("7.0"));
    let summary = deck.export_study_for_gazeplotter(vec![p01, p02.clone()], Some("study".into()), false).await.unwrap();
    assert_eq!(summary.left_out.len(), 1, "{summary:?}");
    assert_eq!(summary.left_out[0].path, p02.display().to_string());
    assert!(summary.left_out[0].reason.contains("format 7.0"), "{:?}", summary.left_out);
    let m = bundle_manifest(&summary);
    assert_eq!(m["excluded"], serde_json::json!([]), "{m}");
}

/// Other-format folders beside the sent ones that this study does not exclude (kept, or excluded by another profile) are never named in `excluded`.
#[tokio::test]
async fn gazeplotter_bundle_names_no_other_format_exclusion_beside() {
    use super::auto_analysis_tests::{bundle_manifest, fixation_recording, settled, Lab};
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let b = lab.profile("B");
    let p01 = fixation_recording(&deck, &a, "20260101-000000_p01", "P01", false);
    let kept = fixation_recording(&deck, &a, "20260101-000001_p02", "P02", false);
    let other = fixation_recording(&deck, &b, "20260101-000002_p03", "P03", false);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    set_version(&kept, Some("7.0"));
    set_version(&other, Some("7.0"));
    deck.set_profile_excluded("B", vec!["20260101-000002_p03".into()]).await.unwrap();
    let summary = deck.export_study_for_gazeplotter(vec![p01], Some("study".into()), false).await.unwrap();
    let m = bundle_manifest(&summary);
    assert_eq!(m["excluded"], serde_json::json!([]), "{m}");
    let text = m.to_string();
    assert!(!text.contains("P02") && !text.contains("P03"), "{text}");
}

/// Two sent folders holding one recording, one in another format: refused before writing, both folders named.
#[tokio::test]
async fn gazeplotter_bundle_refuses_mixed_format_twin() {
    use super::auto_analysis_tests::{fixation_recording, settled, Lab};
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let p01 = fixation_recording(&deck, &a, "20260101-000000_p01", "P01", false);
    let old = fixation_recording(&deck, &a, "20260101-000001_old", "P01", false);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    set_version(&old, Some("7.0"));
    super::test_recording::edit_manifest(&old, |m| m["session_id"] = "20260101-000000_p01".into());
    let exports = deck.sessions_dir().parent().unwrap().join(super::study_export::EXPORTS_DIR);
    let refused = deck.export_study_for_gazeplotter(vec![p01.clone(), old.clone()], Some("study".into()), false).await.unwrap_err();
    assert_eq!(
        refused,
        format!(
            "{} and {} hold one recording (session id 20260101-000000_p01): move one folder out of the sessions folder and export again, or the bundle carries its participant twice.",
            p01.display(),
            old.display()
        )
    );
    assert!(!exports.exists() || std::fs::read_dir(&exports).unwrap().next().is_none(), "no bundle folder written");
}

/// gazeMapper export of another format fails the recording with the gate's sentence, as the mock says it.
#[tokio::test]
async fn gazemapper_export_of_other_format_says_its_refusal() {
    let root = temp("mapper-other");
    let dir = root.join("r");
    super::test_recording::write_exportable(&dir);
    set_version(&dir, Some("7.0"));
    super::test_recording::edit_manifest(&dir, |m| m["software"] = serde_json::json!({ "version": "0.7.0", "build_commit": "abc1234" }));
    let deck = crate::GazeDeck::for_tests_at(root.join("config"));
    let summary = deck.export_recordings_for_gazemapper(vec![dir.clone()], None).await.unwrap();
    assert_eq!(summary.failed.len(), 1, "{summary:?}");
    let current = FormatVersion::CURRENT;
    // The gate's sentence only: no listing suffix (`It was recorded by ...`).
    assert_eq!(
        summary.failed[0].error,
        format!("This recording is in format 7.0 and this build reads only format {current}: GazeDeck is alpha and reads no other format.")
    );
    assert!(!dir.join(DEFAULT_EXPORT_DIR).exists());
    std::fs::remove_dir_all(&root).ok();
}

/// As [`gazeplotter_bundle_refuses_other_format_sent_exclusion`], for a newer major (a folder from a later build): an excluded folder refuses the bundle in any format, older or newer; nothing written.
#[tokio::test]
async fn gazeplotter_bundle_refuses_excluded_other_format_folder() {
    use super::auto_analysis_tests::{fixation_recording, settled, Lab};
    let lab = Lab::new();
    let deck = lab.deck();
    let a = lab.profile("A");
    let p01 = fixation_recording(&deck, &a, "20260101-000000_p01", "P01", false);
    let p02 = fixation_recording(&deck, &a, "20260101-000001_p02", "P02", false);
    deck.start_auto_analysis("A");
    settled(&deck).await;
    set_version(&p02, Some(&next_major()));
    deck.set_profile_excluded("A", vec!["20260101-000001_p02".into()]).await.unwrap();
    let exports = deck.sessions_dir().parent().unwrap().join(super::study_export::EXPORTS_DIR);
    let refused = deck.export_study_for_gazeplotter(vec![p01, p02.clone()], Some("study".into()), false).await.unwrap_err();
    assert!(refused.starts_with("Excluded from their study: P02 (") && refused.contains(&p02.display().to_string()) && refused.ends_with("nothing was written."), "{refused}");
    assert!(!exports.exists() || std::fs::read_dir(&exports).unwrap().next().is_none(), "no bundle folder written");
}
