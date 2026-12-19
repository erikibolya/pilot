//! Pilot Desktop Tauri v2 shell.
//!
//! Separate Cargo workspace (`[workspace]` in `Cargo.toml`) so the root
//! `cargo test --workspace` never needs WebView2/Tauri build dependencies.
//! The shell is tray-first: the Settings window starts hidden and is opened
//! from the tray, with `--settings`, with `PILOT_SHOW_SETTINGS=1`, or on the
//! very first run when no config file exists yet.
//!
//! Modules:
//! - [`state`]: shared config/status/secret-store state and event helpers.
//! - [`tray`]: tray icon, menu (Open Settings, Pause/Resume Listening,
//!   Check for Updates, Quit Pilot) and left-click toggle.
//! - [`commands`]: Tauri command surface consumed by the React frontend
//!   (`apps/desktop/src/lib/backend.ts`).

pub mod commands;
pub mod mcp_registry;
pub mod state;
pub mod trace;
pub mod tray;
pub mod voice_runtime;

use tauri::{Manager, WindowEvent};

use crate::state::AppState;

/// Name of the Settings window configured in `tauri.conf.json`.
pub const SETTINGS_WINDOW: &str = "settings";

/// Decides whether Settings should be shown at startup (pure, testable).
pub fn should_show(
    first_run: bool,
    show_env: Option<&str>,
    args: &[String],
) -> bool {
    first_run
        || matches!(show_env.map(str::trim), Some("1" | "true" | "yes"))
        || args.iter().any(|arg| arg == "--settings")
}

fn should_show_on_startup(first_run: bool) -> bool {
    let show_env = std::env::var("PILOT_SHOW_SETTINGS").ok();
    let args: Vec<String> = std::env::args().skip(1).collect();
    should_show(first_run, show_env.as_deref(), &args)
}

/// Builds and runs the Pilot Desktop application.
pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            // A second launch focuses the existing instance's Settings window.
            tray::show_settings_window(app);
        }))
        .plugin(tauri_plugin_autostart::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            commands::get_config,
            commands::save_config,
            commands::get_knowledge,
            commands::search_knowledge,
            commands::get_knowledge_categories,
            commands::add_knowledge_entry,
            commands::delete_knowledge_entry,
            commands::clear_knowledge,
            commands::get_automations,
            commands::add_automation,
            commands::set_automation_enabled,
            commands::delete_automation,
            commands::run_automation_now,
            commands::list_mcp_catalog,
            commands::install_mcp_catalog_entry,
            commands::remove_mcp_catalog_entry,
            commands::set_secret,
            commands::secret_exists,
            commands::delete_secret,
            commands::check_update,
            commands::install_update,
            commands::get_status,
            commands::set_listening,
            commands::test_brain,
            commands::get_stt_test,
            commands::start_stt_test,
            commands::stop_stt_test,
            commands::get_overlay_editor,
            commands::start_overlay_editor,
            commands::stop_overlay_editor,
            commands::update_overlay_preview,
            commands::list_debug_traces,
            commands::get_debug_report,
            commands::open_debug_folder,
            commands::list_microphones,
            commands::get_app_info,
            commands::open_config_folder,
            commands::open_url,
            commands::diagnostics,
            commands::get_audit_log,
        ])
        .setup(|app| {
            let (state, first_run) = AppState::load();
            let start_with_windows = state.config().general.start_with_windows;
            app.manage(state);
            tray::setup_tray(app)?;
            // Best effort: keep the Windows autostart registration in sync with config.
            commands::apply_autostart(app.handle(), start_with_windows);
            voice_runtime::start(app.handle().clone());
            if should_show_on_startup(first_run) {
                if let Some(window) = app.get_webview_window(SETTINGS_WINDOW) {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                let Some(state) = app.try_state::<AppState>() else {
                    return;
                };
                if state.is_exiting() {
                    return;
                }
                if state.config().general.close_to_tray {
                    // Leaving Settings while the overlay editor is open would
                    // otherwise leave preview overlays on screen indefinitely.
                    state.set_overlay_editor(false);
                    let _ = window.hide();
                    api.prevent_close();
                } else {
                    // "Close window to tray" is disabled: closing Settings quits Pilot.
                    state.request_exit();
                    app.exit(0);
                }
            }
        });

    let app = builder
        .build(tauri::generate_context!())
        .expect("error while building Pilot Desktop");

    app.run(|app_handle, event| match event {
        tauri::RunEvent::ExitRequested { api, .. } => {
            let exiting = app_handle
                .try_state::<AppState>()
                .is_some_and(|state| state.is_exiting());
            if !exiting {
                // Hiding the Settings window / closing it keeps the tray resident.
                api.prevent_exit();
            }
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_visibility_rules() {
        let no_args: Vec<String> = Vec::new();
        let settings_arg = vec!["--settings".to_string()];
        let other_arg = vec!["--from-autostart".to_string()];

        assert!(should_show(true, None, &no_args), "first run opens Settings");
        assert!(should_show(false, Some("1"), &no_args));
        assert!(should_show(false, Some(" true "), &no_args));
        assert!(should_show(false, None, &settings_arg));
        assert!(!should_show(false, None, &no_args));
        assert!(!should_show(false, Some("0"), &no_args));
        assert!(!should_show(false, Some("no"), &other_arg));
    }

    #[test]
    fn settings_window_label_matches_tauri_config() {
        assert_eq!(SETTINGS_WINDOW, "settings");
    }
}
