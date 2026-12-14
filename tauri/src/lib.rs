pub mod app;

use gazedeck_app::GazeDeck;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Console channel only; the binary installs it, never the library.
    gazedeck_core::logging::init_stderr_logger();

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        // Built in `setup`: the event sink needs the `AppHandle`.
        .setup(|app| {
            use tauri::Manager;
            // The operator watches the live view: keep the display on.
            app.manage(GazeDeck::new(app::commands::event_sink(app.handle())).with_display_awake());
            // Broadcaster comes up with the app so a stimulus program can be
            // pre-flight-checked. `setup` is sync, binding async: spawn. A bind
            // failure shows in `BroadcasterStatus.error` and is retried at Start.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                use tauri::Manager;
                if let Err(e) = handle.state::<GazeDeck>().ensure_broadcaster().await {
                    gazedeck_app::orchestrator::log("WARN", format!("broadcaster: {e}"));
                }
            });
            Ok(())
        })
        .invoke_handler(app::commands::gazedeck_commands!(tauri::generate_handler))
        .on_window_event(|window, event| {
            use tauri::Manager;
            // Title-bar X, Alt+F4, taskbar Close: a recording is never cut short unasked.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if let Some(text) = close_prompt(window.app_handle()) {
                    api.prevent_close();
                    ask_before_closing(window.app_handle(), text);
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| match event {
            // macOS Cmd+Q and app-menu Quit skip `CloseRequested`. `code: None` = the user's
            // quit; the dialog's own `exit(0)` comes back as `Some(0)` and passes.
            tauri::RunEvent::ExitRequested { code: None, api, .. } => {
                if let Some(text) = close_prompt(app) {
                    api.prevent_exit();
                    ask_before_closing(app, text);
                }
            }
            // Closing the window mid-recording must end it as Stop does: only a
            // stop finishes streams, journal and `footer.json`. `Exit` runs on
            // the event-loop thread, not a runtime worker, so `block_on` is safe.
            tauri::RunEvent::Exit => {
                use tauri::Manager;
                if let Some(gazedeck) = app.try_state::<GazeDeck>() {
                    let _ = tauri::async_runtime::block_on(gazedeck.shutdown());
                }
            }
            _ => {}
        });
}

/// The app's sentence while a recording would be lost; `None` closes at once.
fn close_prompt(app: &tauri::AppHandle) -> Option<String> {
    use tauri::Manager;
    app.try_state::<GazeDeck>()?.close_prompt()
}

/// Set while the dialog shows: a second close click asks nothing more.
static ASKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Native dialog, so a hung or reloading WebView cannot make the window unclosable. "Stop and close" exits; `RunEvent::Exit` then stops the recording.
fn ask_before_closing(app: &tauri::AppHandle, text: String) {
    use std::sync::atomic::Ordering;
    use tauri::Manager;
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    if ASKING.swap(true, Ordering::AcqRel) {
        return;
    }
    let mut dialog = app
        .dialog()
        .message(text)
        .title("Recording in progress")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom("Stop and close".into(), "Keep recording".into()));
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.parent(&window);
    }
    let handle = app.clone();
    dialog.show(move |stop| {
        ASKING.store(false, Ordering::Release);
        if stop {
            handle.exit(0);
        }
    });
}
