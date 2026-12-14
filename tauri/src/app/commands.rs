//! The Tauri command surface: argument marshalling, and nothing else.
//!
//! Each function delegates to one [`GazeDeck`] method; decisions live in `gazedeck_app`
//! (pinned by `layering.rs`).
//!
//! Argument names are a contract with `tauri/app/lib/api.ts` (camelCase mapped onto them).
//!
//! A sync command runs on the window's main thread: in-memory work only. File I/O,
//! scoring or process waits are `async fn` (list: `core/tests/shell_commands.rs`).

use tauri::{AppHandle, Emitter};

use gazedeck_app::offline::{
    AnalysisRun, DeliveryDetail, MapperRunSummary, StudyExportSummary,
    RecordedSessionInfo, SessionAnalysisStatus, ValidationEpisodeSummary,
};
use gazedeck_app::session::{NodProgress, ValidationCompleteResult, ValidationStartResult};
use gazedeck_app::study_profile::{OfflineFixationSettings, ProfileChoice};
use gazedeck_app::{AppEvent, DeviceLiveState, DeviceStatus, EventSink, GazeDeck, SystemStatus};
use gazedeck_app::config::StudyProfile;
use gazedeck_core::surface::ValidationTarget;

/// Forwards [`AppEvent`]s under the frontend's event names; `payload()` borrows,
/// so one serialize pass. A failed emit means the window is gone.
pub fn event_sink(app: &AppHandle) -> EventSink {
    let app = app.clone();
    std::sync::Arc::new(move |event: AppEvent| {
        let _ = app.emit(event.name(), event.payload());
    })
}

// ── Discovery ────────────────────────────────────────────────────────────────

/// No duration argument: the backend bounds the scan (a caller's gap could outlast the 10 s auto-discovery interval).
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn discover_devices(state: tauri::State<'_, GazeDeck>) -> Result<Vec<DeviceStatus>, String> {
    state.discover_devices().await
}

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn connect_device_manual(
    device_type: gazedeck_app::DeviceType,
    address: String,
    state: tauri::State<'_, GazeDeck>,
) -> Result<DeviceStatus, String> {
    state.connect_device_manual(device_type, &address).await
}

/// Forgets a remembered address no listed device holds (its setup row's Remove).
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn forget_address(address: String, port: u16, state: tauri::State<'_, GazeDeck>) -> Result<(), String> {
    state.forget_address(&address, port).await
}

/// Removes an inactive device; its identity is kept, so it returns as the same row.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn forget_device(device_id: u32, state: tauri::State<'_, GazeDeck>) -> Result<(), String> {
    state.forget_device(device_id)
}

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn rename_device_label(
    device_id: u32,
    label: String,
    state: tauri::State<'_, GazeDeck>,
) -> Result<(), String> {
    state.rename_device_label(device_id, &label).await
}

// ── Profiles ─────────────────────────────────────────────────────────────────

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn get_profiles(state: tauri::State<'_, GazeDeck>) -> Result<Vec<StudyProfile>, String> {
    Ok(state.profiles())
}

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn get_active_profile(state: tauri::State<'_, GazeDeck>) -> Result<Option<StudyProfile>, String> {
    Ok(state.active_profile())
}

/// Why a remembered profile did not open at launch; null when no problem.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn get_profile_problem(state: tauri::State<'_, GazeDeck>) -> Option<String> {
    state.launch_profile_problem()
}

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn set_active_profile(
    id: String,
    state: tauri::State<'_, GazeDeck>,
) -> Result<ProfileChoice, String> {
    state.set_active_profile(&id).await
}

/// Every problem of a draft profile's JSON text, per surface and field, with the editor's
/// advisories and limits; never fails on the draft.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn check_profile(draft: String) -> gazedeck_app::profile_check::ProfileCheck {
    gazedeck_app::profile_check::check_profile(&draft)
}

/// Every pre-flight check of a start on the facts the Start screen shows; never fails.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn check_start(facts: gazedeck_app::start_check::StartFacts) -> gazedeck_app::start_check::StartReadiness {
    gazedeck_app::start_check::check_start(&facts)
}

/// The backend forces `is_locked = true` and a fresh UUID.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn create_profile(
    profile: StudyProfile,
    state: tauri::State<'_, GazeDeck>,
) -> Result<ProfileChoice, String> {
    state.create_profile(profile).await
}

/// Imports a profile file's text: migrates, keeps a free safe id, activates an existing study instead
/// of copying, and words what it did in `warning`.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn import_profile(json: String, state: tauri::State<'_, GazeDeck>) -> Result<ProfileChoice, String> {
    state.import_profile(&json).await
}

/// Rebuilds the recording's profile from its manifest under the recorded id and activates it;
/// refusal text is the listing's `profile_restore_refusal`.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn restore_profile_from_recording(
    path: String,
    state: tauri::State<'_, GazeDeck>,
) -> Result<ProfileChoice, String> {
    state.restore_profile_from_recording(std::path::PathBuf::from(path)).await
}

/// Returns the path written under the config dir.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn export_profile(id: String, state: tauri::State<'_, GazeDeck>) -> Result<String, String> {
    state.export_profile(&id).await.map(|(_, p)| p.to_string_lossy().into_owned())
}

/// Only a file in the profile-exports folder is shown.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn reveal_profile_export(path: String, state: tauri::State<'_, GazeDeck>) -> Result<(), String> {
    state.reveal_profile_export(std::path::PathBuf::from(path)).await
}

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn delete_profile(id: String, state: tauri::State<'_, GazeDeck>) -> Result<(), String> {
    state.delete_profile(&id)
}

/// Default targets for a fresh surface. Pass the tag layout so targets stay off the
/// markers (marking one destroys that tag's decode). `density` forces 1, 5 or 9; null = by size.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn compute_default_validation_targets(
    width_mm: f64,
    height_mm: f64,
    tag_layouts: Option<std::collections::HashMap<u32, Vec<[f32; 2]>>>,
    density: Option<u8>,
) -> Result<Vec<ValidationTarget>, String> {
    Ok(GazeDeck::default_validation_targets(
        width_mm,
        height_mm,
        tag_layouts.map(|m| {
            m.into_iter()
                .map(|(id, pts)| (id, pts.into_iter().map(|[x, y]| nalgebra::Point2::new(x, y)).collect()))
                .collect()
        }),
        density,
    ))
}

// ── Evidence (session boundary) ──────────────────────────────────────────────

/// Activates, waits for link, gaze and a keyframe per device, then records. A failure has
/// already ended the session; `end_session` cancels a start in flight, which then rejects.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn start_session(
    device_ids: Vec<u32>,
    label: Option<String>,
    state: tauri::State<'_, GazeDeck>,
) -> Result<(), String> {
    state.start_session(&device_ids, label, gazedeck_app::session::CONNECT_TIMEOUT).await
}

/// Closes the recording, then stops every active device: the one way a session ends. Idempotent.
/// Resolves to the closed recording (folder, footer integrity), null when none was open.
/// Rejects when the close failed (an unwritten footer.json included).
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn end_session(
    state: tauri::State<'_, GazeDeck>,
) -> Result<Option<gazedeck_app::ClosedRecording>, String> {
    state.end_session().await
}

// ── Spatial validation ───────────────────────────────────────────────────────

/// Episodes are per device: Start names the device, Complete and Cancel name the episode.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn validation_start(
    device_id: u32,
    state: tauri::State<'_, GazeDeck>,
) -> Result<ValidationStartResult, String> {
    state.validation_start(device_id)
}

/// Nodding starts now: targets score from samples before this call, lag from those after.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn validation_nod_start(
    episode_id: String,
    state: tauri::State<'_, GazeDeck>,
) -> Result<(), String> {
    state.validation_nod_start(&episode_id)
}

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn validation_nod_progress(
    episode_id: String,
    state: tauri::State<'_, GazeDeck>,
) -> Result<NodProgress, String> {
    state.validation_nod_progress(&episode_id).await
}

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn validation_complete(
    episode_id: String,
    state: tauri::State<'_, GazeDeck>,
) -> Result<ValidationCompleteResult, String> {
    state.validation_complete(&episode_id).await
}

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn validation_cancel(
    episode_id: String,
    reason: String,
    state: tauri::State<'_, GazeDeck>,
) -> Result<(), String> {
    state.validation_cancel(&episode_id, &reason)
}

// ── Operator mark ────────────────────────────────────────────────────────────

/// Journal `Mark` row stamped now; returns its number in this recording, from 1.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn mark(state: tauri::State<'_, GazeDeck>) -> Result<u32, String> {
    state.mark()
}

// ── Settings ─────────────────────────────────────────────────────────────────

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn get_log_folder(state: tauri::State<'_, GazeDeck>) -> Result<String, String> {
    Ok(state.log_folder().display().to_string())
}

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn set_log_folder(path: String, state: tauri::State<'_, GazeDeck>) -> Result<(), String> {
    state.set_log_folder(std::path::Path::new(&path))
}

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn get_profile_fixations(
    profile_id: String,
    state: tauri::State<'_, GazeDeck>,
) -> Result<OfflineFixationSettings, String> {
    state.profile_fixations(&profile_id).await
}

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn set_profile_fixations(
    profile_id: String,
    config: gazedeck_analysis::fixations::OfflineFixationConfig,
    state: tauri::State<'_, GazeDeck>,
) -> Result<(), String> {
    state.set_profile_fixations(&profile_id, config).await
}

/// Returns the set as saved.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn set_profile_excluded(
    profile_id: String,
    session_ids: Vec<String>,
    state: tauri::State<'_, GazeDeck>,
) -> Result<Vec<String>, String> {
    state.set_profile_excluded(&profile_id, session_ids).await
}

/// The automatic analysis run of the active profile as of now (the `analysis:run` event keeps it current).
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn get_analysis_run(state: tauri::State<'_, GazeDeck>) -> AnalysisRun {
    state.analysis_run()
}

/// Client launch or Analyse opening: computes what the active profile's recordings lack; a run in flight keeps going, none during a session.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn open_analysis(state: tauri::State<'_, GazeDeck>) {
    state.open_analysis();
}

// ── Offline analysis ─────────────────────────────────────────────────────────

/// glassesTools "Generic" export for gazeMapper of every path, one folder per device; `out` null = `export/` in each recording.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn export_recordings_for_gazemapper(
    paths: Vec<String>,
    out: Option<String>,
    state: tauri::State<'_, GazeDeck>,
) -> Result<MapperRunSummary, String> {
    state
        .export_recordings_for_gazemapper(
            paths.into_iter().map(std::path::PathBuf::from).collect(),
            out.map(std::path::PathBuf::from),
        )
        .await
}

/// A whole profile's recordings, one small header read each: cheap to refresh.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn get_sessions_analysis_status(
    paths: Vec<String>,
    state: tauri::State<'_, GazeDeck>,
) -> Result<Vec<SessionAnalysisStatus>, String> {
    state.sessions_analysis_status(paths).await
}

/// Null when delivery latency is not computed yet.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn get_session_delivery_detail(
    path: String,
    state: tauri::State<'_, GazeDeck>,
) -> Result<Option<DeliveryDetail>, String> {
    state.get_session_delivery_detail(std::path::PathBuf::from(path)).await
}

/// Empty, not an error, when no validation episode ran.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn get_session_validation_episodes(
    path: String,
    state: tauri::State<'_, GazeDeck>,
) -> Result<Vec<ValidationEpisodeSummary>, String> {
    state.get_session_validation_episodes(std::path::PathBuf::from(path)).await
}

// ── Status & recordings ──────────────────────────────────────────────────────

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn get_build_commit() -> Option<String> {
    gazedeck_analysis::provenance::build_commit().map(String::from)
}

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn get_system_status(state: tauri::State<'_, GazeDeck>) -> Result<SystemStatus, String> {
    Ok(state.system_status())
}

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub fn get_live_state(
    device_id: u32,
    state: tauri::State<'_, GazeDeck>,
) -> Result<DeviceLiveState, String> {
    state.live_state(device_id)
}

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn get_free_disk_space(state: tauri::State<'_, GazeDeck>) -> Result<gazedeck_app::start_check::FreeDisk, String> {
    state.measured_free_disk_space().await
}

#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn get_recorded_sessions(
    state: tauri::State<'_, GazeDeck>,
) -> Result<Vec<RecordedSessionInfo>, String> {
    state.recorded_sessions().await
}

/// Reveals one recording or export folder; the shared sessions root is never opened.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn open_session_folder(state: tauri::State<'_, GazeDeck>, path: String) -> Result<(), String> {
    state.open_recording_folder(std::path::PathBuf::from(path)).await
}

/// One GazePlotter bundle (joined `fixations.csv` + `gazeplotter.json`) for a study's recordings, named after their profile.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn export_study_for_gazeplotter(
    paths: Vec<String>,
    state: tauri::State<'_, GazeDeck>,
) -> Result<StudyExportSummary, String> {
    state
        .export_study_for_gazeplotter(paths.into_iter().map(std::path::PathBuf::from).collect(), None, false)
        .await
}

/// Reveals one study bundle folder; nothing outside the exports folder.
#[tauri::command]
#[cfg_attr(test, specta::specta)]
pub async fn open_export_folder(state: tauri::State<'_, GazeDeck>, path: String) -> Result<(), String> {
    state.open_export_folder(std::path::PathBuf::from(path)).await
}

/// The one command list, expanded by `lib.rs` (`generate_handler`) and `ts_export/roots.rs` (`collect_functions`); `crate::` paths so both resolve.
macro_rules! gazedeck_commands {
    ($($m:tt)*) => {
        $($m)*![
            crate::app::commands::discover_devices,
            crate::app::commands::connect_device_manual,
            crate::app::commands::forget_device,
            crate::app::commands::forget_address,
            crate::app::commands::rename_device_label,
            crate::app::commands::get_profiles,
            crate::app::commands::get_active_profile,
            crate::app::commands::get_profile_problem,
            crate::app::commands::set_active_profile,
            crate::app::commands::check_profile,
            crate::app::commands::check_start,
            crate::app::commands::create_profile,
            crate::app::commands::import_profile,
            crate::app::commands::restore_profile_from_recording,
            crate::app::commands::export_profile,
            crate::app::commands::reveal_profile_export,
            crate::app::commands::delete_profile,
            crate::app::commands::compute_default_validation_targets,
            crate::app::commands::start_session,
            crate::app::commands::end_session,
            crate::app::commands::validation_start,
            crate::app::commands::validation_nod_start,
            crate::app::commands::validation_nod_progress,
            crate::app::commands::validation_complete,
            crate::app::commands::validation_cancel,
            crate::app::commands::mark,
            crate::app::commands::get_log_folder,
            crate::app::commands::set_log_folder,
            crate::app::commands::get_profile_fixations,
            crate::app::commands::set_profile_fixations,
            crate::app::commands::set_profile_excluded,
            crate::app::commands::get_analysis_run,
            crate::app::commands::open_analysis,
            crate::app::commands::export_recordings_for_gazemapper,
            crate::app::commands::get_sessions_analysis_status,
            crate::app::commands::get_session_delivery_detail,
            crate::app::commands::get_session_validation_episodes,
            crate::app::commands::get_build_commit,
            crate::app::commands::get_system_status,
            crate::app::commands::get_live_state,
            crate::app::commands::get_free_disk_space,
            crate::app::commands::get_recorded_sessions,
            crate::app::commands::open_session_folder,
            crate::app::commands::export_study_for_gazeplotter,
            crate::app::commands::open_export_folder,
        ]
    };
}
pub(crate) use gazedeck_commands;
