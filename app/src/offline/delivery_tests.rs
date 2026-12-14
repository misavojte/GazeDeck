//! A delivery report's rules revision and build in the listing status and the detail.

use std::path::{Path, PathBuf};

use gazedeck_analysis::delivery::{DELIVERY_CSV, DELIVERY_REPORT};
use gazedeck_analysis::fixations::OfflineFixationConfig;
use gazedeck_analysis::provenance::{build_commit, DELIVERY_REVISION};

use super::fixations_tests::{edit_report, temp_dir, write_recording};
use super::*;

/// A recording with a computed delivery report, then edited by `edit`.
async fn delivered_then(what: &str, edit: impl FnOnce(&mut serde_json::Value)) -> PathBuf {
    let dir = temp_dir(what);
    write_recording(&dir);
    compute_delivery(dir.clone()).await.expect("delivery runs on the recording");
    edit_report(&dir.join(DELIVERY_REPORT), edit);
    dir
}

fn status_of(dir: &Path) -> DeliveryStatus {
    let listed = analysis_status(vec![dir.display().to_string()], &|_| Some(OfflineFixationConfig::default()));
    listed.into_iter().next().unwrap().delivery.expect("the delivery report lists")
}

fn without_provenance(v: &mut serde_json::Value) {
    let o = v.as_object_mut().unwrap();
    o.remove("analysis_revision");
    o.remove("build_commit");
}

#[tokio::test]
async fn a_delivery_report_of_an_older_revision_is_outdated() {
    let dir = delivered_then("delivery-older", |v| v["analysis_revision"] = (DELIVERY_REVISION - 1).into()).await;
    let status = status_of(&dir);
    assert!(!status.rules_match_current && !status.current);
    assert_eq!(status.outdated_causes, [OutdatedCause::Rules]);
    assert_eq!(status.analysis_revision, Some(DELIVERY_REVISION - 1));
    std::fs::remove_dir_all(&dir).ok();
}

/// A report without a revision reads outdated, no provenance invented.
#[tokio::test]
async fn a_delivery_report_without_provenance_is_outdated() {
    let dir = delivered_then("delivery-no-provenance", without_provenance).await;
    let status = status_of(&dir);
    assert!(!status.rules_match_current && !status.current);
    assert_eq!(status.outdated_causes, [OutdatedCause::Rules]);
    assert_eq!((status.analysis_revision, status.build_commit), (None, None));
    let detail = read_delivery_detail(&dir).unwrap().unwrap();
    assert_eq!((detail.analysis_revision, detail.build_commit), (None, None));
    assert!(!detail.rules_match_current);
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn a_newer_delivery_revision_reads_current() {
    let dir = delivered_then("delivery-newer", |v| v["analysis_revision"] = (DELIVERY_REVISION + 1).into()).await;
    assert!(status_of(&dir).current);
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn a_fresh_delivery_report_is_current_and_names_this_build() {
    let dir = delivered_then("delivery-fresh", |v| v["analysis_revision"] = (DELIVERY_REVISION - 1).into()).await;
    assert!(!status_of(&dir).current, "outdated before the recompute");
    compute_delivery(dir.clone()).await.unwrap();
    let status = status_of(&dir);
    assert!(status.rules_match_current && status.current);
    assert_eq!(status.analysis_revision, Some(DELIVERY_REVISION));
    assert_eq!(status.build_commit.as_deref(), build_commit());
    let detail = read_delivery_detail(&dir).unwrap().unwrap();
    assert_eq!(detail.analysis_revision, Some(DELIVERY_REVISION));
    assert_eq!(detail.build_commit.as_deref(), build_commit());
    assert_eq!(detail.gazedeck_version, env!("CARGO_PKG_VERSION"));
    std::fs::remove_dir_all(&dir).ok();
}

/// A failed delivery run writes nothing: both files stay byte for byte and a report without a revision still reads outdated.
#[tokio::test]
async fn a_failed_delivery_recompute_leaves_the_outdated_report_outdated() {
    let dir = delivered_then("delivery-failed", without_provenance).await;
    let (report_path, csv_path) = (dir.join(DELIVERY_REPORT), dir.join(DELIVERY_CSV));
    let before = (std::fs::read(&report_path).unwrap(), std::fs::read(&csv_path).unwrap());
    std::fs::write(dir.join("manifest.json"), "{ not json").unwrap();
    assert!(compute_delivery(dir.clone()).await.is_err());
    assert_eq!((std::fs::read(&report_path).unwrap(), std::fs::read(&csv_path).unwrap()), before);
    assert!(!status_of(&dir).rules_match_current);
    std::fs::remove_dir_all(&dir).ok();
}

/// A corrupt manifest: the error names it relative to the recording, never the folder.
#[tokio::test]
async fn delivery_failure_names_the_file_not_the_folder() {
    let dir = temp_dir("delivery-corrupt");
    write_recording(&dir);
    std::fs::write(dir.join("manifest.json"), "{ not json").unwrap();
    let err = compute_delivery(dir.clone()).await.expect_err("unreadable");
    assert!(err.starts_with("manifest.json: "), "{err}");
    assert!(!err.contains(&dir.display().to_string()), "{err}");
    std::fs::remove_dir_all(&dir).ok();
}
