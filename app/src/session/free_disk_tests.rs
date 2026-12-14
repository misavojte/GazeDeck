//! While a recording is open, the free-disk read measures
//! its folder and nothing above it.

use super::tests::gazedeck_with_a_streaming_device;

/// A recording folder that has gone (an unplugged drive, a dangling
/// junction, a removed folder) is a failed read with the reason, never the
/// free space of the volume a parent sits on.
#[tokio::test]
async fn free_disk_space_fails_when_the_open_recording_folder_is_gone() {
    let base = std::env::temp_dir().join(format!("gazedeck-free-disk-gone-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.start_recording(None).await.expect("recording starts");
    assert!(gazedeck.free_disk_space().await.is_ok(), "the open folder is measured");
    let dir = gazedeck.session_dir().expect("a recording is open");
    std::fs::remove_dir_all(&dir).expect("the folder is removed");
    let answer = gazedeck.free_disk_space().await;
    // The close fails too (no footer can be written): not what is tested here.
    let _ = gazedeck.stop_recording().await;
    let err = answer.expect_err("a gone folder is a failed read");
    assert!(!err.is_empty());
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}

/// A stalled read while a recording is open names that recording's folder: the one the operator can act on.
#[tokio::test]
async fn free_disk_space_names_the_open_recording_folder() {
    let base = std::env::temp_dir().join(format!("gazedeck-free-disk-open-{}", uuid::Uuid::new_v4()));
    let gazedeck = gazedeck_with_a_streaming_device(&base, 7);
    gazedeck.start_recording(None).await.expect("recording starts");
    let dir = gazedeck.session_dir().expect("a recording is open").display().to_string();
    let held = crate::blocking::test_hooks::hold_next();
    let answer = gazedeck.free_disk_space().await;
    held.release();
    let _ = gazedeck.stop_recording().await;
    let err = answer.expect_err("a stalled read fails");
    assert!(err.contains("timed out") && err.contains(&dir), "names {dir}: {err}");
    gazedeck.stop_broadcaster();
    std::fs::remove_dir_all(&base).ok();
}
