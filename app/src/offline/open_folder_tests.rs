//! `GazeDeck::open_recording_folder` and `open_export_folder`: each shared root and anything outside it are refused by the app, each refusal naming its own root; a recording, its export folders and a linked-in recording open; nothing missing is created. The `cfg(test)` launcher records into `LAUNCHED`.

use super::listing::LAUNCHED;
use crate::GazeDeck;
use std::path::{Path, PathBuf};

/// A fresh temp base and a process whose log folder is `<base>/logs`, so its
/// sessions folder is `<base>/logs/sessions` (created).
fn deck(name: &str) -> (PathBuf, GazeDeck, PathBuf) {
    let base = std::env::temp_dir().join(format!("gazedeck-open-{name}-{}", uuid::Uuid::new_v4()));
    let g = GazeDeck::for_tests();
    g.orchestrator().settings.log_folder = base.join("logs");
    let root = g.sessions_dir();
    std::fs::create_dir_all(&root).unwrap();
    (base, g, root)
}

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|e| panic!("{} canonicalises: {e}", p.display()))
}

/// No launched entry is `p`, or resolves to the same folder as `p`.
fn never_launched(p: &Path) {
    let want = std::fs::canonicalize(p).ok();
    let launched = LAUNCHED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for l in launched.iter() {
        assert!(l != p, "{} was launched", p.display());
        if let Some(w) = &want {
            assert!(std::fs::canonicalize(l).ok().as_ref() != Some(w), "{} was launched as {}", p.display(), l.display());
        }
    }
}

/// The refusal names the sessions folder as settings show it and the target
/// as passed; on Windows it never shows a `\\?\` verbatim spelling.
fn names_root_and_target(err: &str, root: &Path, target: &Path) {
    assert!(err.contains(&root.display().to_string()), "names the root {}: {err}", root.display());
    assert!(err.contains(&target.display().to_string()), "names the target {}: {err}", target.display());
    if cfg!(windows) {
        assert!(!err.contains(r"\\?\"), "no verbatim path in the sentence: {err}");
    }
}

/// The shared root, however spelled, is refused before any launch, with the
/// sentence that says why.
#[tokio::test]
async fn opening_the_sessions_root_is_refused() {
    let (base, g, root) = deck("root");
    std::fs::create_dir_all(root.join("x")).unwrap();
    let mut spellings = vec![
        root.clone(),
        PathBuf::from(format!("{}{}", root.display(), std::path::MAIN_SEPARATOR)),
        root.join("."),
        root.join("x").join(".."),
    ];
    // A link inside the root to its parent: lexically inside, yet it holds the root.
    link_dir(&base.join("logs"), &root.join("up"));
    spellings.push(root.join("up"));
    if cfg!(windows) {
        spellings.push(PathBuf::from(root.display().to_string().to_uppercase()));
        spellings.push(PathBuf::from(root.display().to_string().to_lowercase()));
    }
    for target in spellings {
        let err = g.open_recording_folder(target.clone()).await.expect_err("the sessions root is refused");
        assert!(err.contains("never the sessions folder"), "{}: {err}", target.display());
        assert!(err.contains("holds every profile's recordings"), "{}: {err}", target.display());
        assert!(err.contains(&root.display().to_string()), "names the sessions folder: {err}");
        if cfg!(windows) {
            assert!(!err.contains(r"\\?\"), "no verbatim path in the sentence: {err}");
        }
        never_launched(&target);
    }
    std::fs::remove_dir_all(&base).ok();
}

/// The sessions folder itself a link to another disk: a link inside it to its spelled parent, or to the other disk's parent, still holds it, and is refused.
#[cfg(unix)]
#[tokio::test]
async fn opening_the_sessions_root_is_refused_when_the_root_is_a_link() {
    let (base, g, root) = deck("root-link");
    let ext = base.join("ext").join("sessions");
    std::fs::create_dir_all(&ext).unwrap();
    std::fs::remove_dir(&root).unwrap();
    link_dir(&ext, &root);
    link_dir(&base.join("logs"), &root.join("up"));
    link_dir(&base.join("ext"), &root.join("ext-up"));
    for up in [root.join("up"), root.join("ext-up")] {
        let err = g.open_recording_folder(up.clone()).await.expect_err("an ancestor of the root is refused");
        assert!(err.contains("never the sessions folder"), "{}: {err}", up.display());
        never_launched(&up);
    }
    std::fs::remove_dir_all(&base).ok();
}

/// An existing folder outside the root is refused as outside, not gone: a sibling, an escape through `..`, a recording under a moved log folder's sessions folder.
#[tokio::test]
async fn opening_a_folder_outside_the_sessions_root_is_refused() {
    let (base, g, root) = deck("outside");
    let sibling = base.join("sibling");
    std::fs::create_dir_all(&sibling).unwrap();
    std::fs::create_dir_all(root.join("rec")).unwrap();
    let escape = root.join("rec").join("..").join("..").join("..").join("sibling");
    assert_eq!(canonical(&escape), canonical(&sibling), "the escape reaches the sibling");
    let old_recording = root.join("rec");
    g.orchestrator().settings.log_folder = base.join("moved");
    let new_root = g.sessions_dir();
    std::fs::create_dir_all(&new_root).unwrap();
    for target in [sibling.clone(), escape, old_recording] {
        let err = g.open_recording_folder(target.clone()).await.expect_err("outside the sessions folder is refused");
        assert!(err.contains("is not inside the sessions folder"), "{}: {err}", target.display());
        assert!(!err.contains("is gone"), "the folder exists: {err}");
        names_root_and_target(&err, &new_root, &target);
        never_launched(&target);
    }
    std::fs::remove_dir_all(&base).ok();
}

/// Links `link` to the folder `to`: a symlink on unix, on Windows a symlink
/// where allowed, else a junction (no privilege needed on NTFS).
fn link_dir(to: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, link).unwrap();
    #[cfg(windows)]
    if std::os::windows::fs::symlink_dir(to, link).is_err() {
        let out = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(to)
            .output()
            .expect("cmd runs");
        assert!(out.status.success(), "neither a symlink nor a junction could be made: {out:?}");
    }
}

/// What the GUI opens still opens, as requested: a recording, its export folder, and a recording linked in from another disk.
#[tokio::test]
async fn a_recording_and_its_export_folder_are_opened() {
    let (base, g, root) = deck("open");
    let rec = root.join("2026-11-09_10-00-00_P03");
    let export = rec.join("export").join("Neon_1");
    std::fs::create_dir_all(&export).unwrap();
    let archived = base.join("archive").join("2026-11-01_P03");
    std::fs::create_dir_all(&archived).unwrap();
    let linked = root.join("2026-11-01_P03");
    link_dir(&archived, &linked);
    for target in [rec, export, linked] {
        g.open_recording_folder(target.clone()).await.unwrap_or_else(|e| panic!("{} opens: {e}", target.display()));
        let want = canonical(&target);
        let launched = LAUNCHED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let ours: Vec<&PathBuf> =
            launched.iter().filter(|l| std::fs::canonicalize(l).ok().as_ref() == Some(&want)).collect();
        assert!(!ours.is_empty(), "{} reached the launcher", target.display());
        for l in ours {
            assert!(!l.display().to_string().starts_with(r"\\?\"), "launched as a verbatim path: {}", l.display());
        }
    }
    // A refusal here names the folders as given too.
    let outside = base.join("archive");
    let err = g.open_recording_folder(outside.clone()).await.expect_err("outside is refused");
    names_root_and_target(&err, &root, &outside);
    std::fs::remove_dir_all(&base).ok();
}

/// A recording deleted outside GazeDeck is refused, never recreated (an empty folder would list as a session); so are an empty path, a file, and every path while the sessions folder is missing.
#[tokio::test]
async fn opening_a_missing_folder_refuses_and_creates_nothing() {
    let (base, g, root) = deck("missing");
    let gone_inside = root.join("2026-11-01_P01");
    let gone_outside = base.join("gone-elsewhere");
    for gone in [gone_inside, gone_outside] {
        let err = g.open_recording_folder(gone.clone()).await.expect_err("a missing folder is refused");
        assert!(err.contains("is gone; it was moved or deleted outside GazeDeck"), "{err}");
        assert!(err.contains(&gone.display().to_string()), "the refusal names the folder: {err}");
        assert!(!gone.exists(), "nothing is created");
        never_launched(&gone);
    }
    assert!(g.open_recording_folder(PathBuf::new()).await.is_err(), "an empty path is refused");
    let file = root.join("notes.txt");
    std::fs::write(&file, "x").unwrap();
    let err = g.open_recording_folder(file.clone()).await.expect_err("a file is refused");
    assert!(err.contains("is a file"), "{err}");
    never_launched(&file);

    let elsewhere = base.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    g.orchestrator().settings.log_folder = base.join("never-made");
    let missing_root = g.sessions_dir();
    let err = g.open_recording_folder(elsewhere.clone()).await.expect_err("no sessions folder, no opening");
    assert!(err.contains(&missing_root.display().to_string()), "names the sessions folder: {err}");
    assert!(err.contains("sessions folder"), "says which root: {err}");
    assert!(!missing_root.exists(), "the sessions folder is not created");
    never_launched(&elsewhere);
    std::fs::remove_dir_all(&base).ok();
}

/// The export opener refuses the exports folder itself, anything outside it (the sessions folder beside it too), a missing folder and a file, naming the exports folder, never the sessions folder; one study bundle opens.
#[tokio::test]
async fn open_export_folder_opens_only_folders_inside_exports() {
    let (base, g, root) = deck("exports");
    let exports = base.join("logs").join(super::study_export::EXPORTS_DIR);
    let study = exports.join("study-a");
    std::fs::create_dir_all(&study).unwrap();
    std::fs::create_dir_all(root.join("rec")).unwrap();
    let refusal = |target: PathBuf| {
        let g = &g;
        async move {
            let err = g.open_export_folder(target.clone()).await.expect_err("refused");
            assert!(!err.contains("sessions folder"), "{}: names the wrong root: {err}", target.display());
            never_launched(&target);
            err
        }
    };
    for target in [exports.clone(), PathBuf::from(format!("{}{}", exports.display(), std::path::MAIN_SEPARATOR)), study.join("..")] {
        let err = refusal(target.clone()).await;
        assert!(err.contains("never the exports folder"), "{}: {err}", target.display());
        assert!(err.contains("holds every study export"), "{}: {err}", target.display());
        assert!(err.contains(&exports.display().to_string()), "names the exports folder: {err}");
    }
    let escape = study.join("..").join("..").join("sessions");
    assert_eq!(canonical(&escape), canonical(&root), "the escape reaches the sessions folder");
    for target in [root.clone(), root.join("rec"), escape] {
        let err = refusal(target.clone()).await;
        assert!(err.contains("is not inside the exports folder"), "{}: {err}", target.display());
        assert!(!err.contains("is gone"), "the folder exists: {err}");
        names_root_and_target(&err, &exports, &target);
    }
    let gone = exports.join("gone-study");
    let err = refusal(gone.clone()).await;
    assert!(err.contains("is gone"), "{err}");
    assert!(!gone.exists(), "nothing is created");
    let file = exports.join("bundle.zip");
    std::fs::write(&file, "x").unwrap();
    assert!(refusal(file).await.contains("is a file"));

    g.open_export_folder(study.clone()).await.unwrap_or_else(|e| panic!("{} opens: {e}", study.display()));
    let want = canonical(&study);
    let launched = LAUNCHED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    assert!(launched.iter().any(|l| std::fs::canonicalize(l).ok().as_ref() == Some(&want)), "the study bundle reached the launcher");
    drop(launched);
    std::fs::remove_dir_all(&base).ok();
}

/// No exports folder yet (nothing exported, or deleted outside GazeDeck): every folder is refused naming the exports folder, which is not created.
#[tokio::test]
async fn open_export_folder_refuses_while_exports_folder_missing() {
    let (base, g, root) = deck("no-exports");
    let exports = base.join("logs").join(super::study_export::EXPORTS_DIR);
    let err = g.open_export_folder(root.clone()).await.expect_err("no exports folder, no opening");
    assert!(err.contains("exports folder"), "{err}");
    assert!(err.contains(&exports.display().to_string()), "names the exports folder: {err}");
    assert!(!err.contains("sessions folder"), "names the wrong root: {err}");
    assert!(!exports.exists(), "the exports folder is not created");
    never_launched(&root);
    std::fs::remove_dir_all(&base).ok();
}
