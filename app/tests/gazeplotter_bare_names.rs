//! A GazePlotter export run from inside the sessions folder with bare folder names (`gazedeck export --gazeplotter p01 p02`)
//! finds the study's exclusions beside them as with absolute paths. Sole test of its binary: it moves the process's working folder.

use std::path::PathBuf;

#[allow(dead_code)]
#[path = "../src/offline/test_recording.rs"]
mod test_recording;

#[tokio::test]
async fn gazeplotter_bundle_names_exclusions_from_bare_folder_names() {
    let root = std::env::temp_dir().join(format!("gazedeck-bare-names-{}", uuid::Uuid::new_v4()));
    let config = root.join("config");
    let p = test_recording::plain_profile("A");
    gazedeck_app::config::study_profile::ProfileStore::at(gazedeck_app::config::settings::profiles_dir(&config)).save(&p).unwrap();
    let deck = gazedeck_app::GazeDeck::at(config, gazedeck_app::null_sink());
    let sessions = deck.sessions_dir();
    let names = ["20260101-000000_p01", "20260101-000001_p02", "20260101-000002_p03"];
    for (name, label) in names.iter().zip(["P01", "P02", "P03"]) {
        let dir = sessions.join(name);
        test_recording::write_recording(&dir);
        test_recording::edit_manifest(&dir, |m| {
            m["profile"] = serde_json::json!({ "id": p.id, "name": p.name, "validation_enabled": true });
            m["label"] = label.into();
            m["session_id"] = (*name).into();
        });
        let footer = test_recording::footer(&[test_recording::device_integrity(true, 0, 0)], true);
        std::fs::write(dir.join(gazedeck_core::recording_format::FOOTER_FILE), footer.to_string()).unwrap();
        deck.compute_session_fixations(dir).await.expect("fixations computed");
    }
    deck.set_profile_excluded(&p.id, vec![names[2].into()]).await.unwrap();
    std::env::set_current_dir(&sessions).unwrap();
    let bare: Vec<PathBuf> = names[..2].iter().map(PathBuf::from).collect();
    let exported = deck.export_study_for_gazeplotter(bare, Some("study".into()), false).await;
    std::env::set_current_dir(std::env::temp_dir()).unwrap();
    let summary = exported.expect("bundle written");
    assert_eq!(summary.recordings, 2, "{summary:?}");
    let manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(PathBuf::from(&summary.dir).join("gazeplotter.json")).unwrap()).unwrap();
    assert_eq!(manifest["excluded"], serde_json::json!([{ "folder": names[2], "participants": ["P03"], "in_bundle": false }]));
    std::fs::remove_dir_all(&root).ok();
}
