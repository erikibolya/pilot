//! System tray for Pilot Desktop.
//!
//! Tray-first shell: the process lives in the notification area and the
//! Settings window starts hidden. Menu: Open Settings, Pause/Resume Listening,
//! Check for Updates, separator, Quit Pilot. Left click toggles the Settings
//! window (hide when visible and focused, otherwise show + focus).

use tauri::image::Image;
use tauri::menu::{IconMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{App, AppHandle, Manager, Wry};

use crate::state::{self, AppState};

/// Tray icon identifier registered with Tauri.
pub const TRAY_ID: &str = "pilot-tray";

/// Managed tray menu handles whose labels/icons change at runtime.
pub struct TrayHandles {
    /// "Pause Listening" / "Resume Listening" item with pause/play icon.
    pub toggle_listening: IconMenuItem<Wry>,
}

/// Label of the listening toggle menu item for the current state.
pub fn toggle_listening_label(listening: bool) -> &'static str {
    if listening {
        "Pause Listening"
    } else {
        "Resume Listening"
    }
}

/// Icon bytes for the listening toggle: pause bars while listening, play
/// triangle while paused.
pub fn toggle_listening_icon_bytes(listening: bool) -> &'static [u8] {
    if listening {
        include_bytes!("../icons/menu-pause.png")
    } else {
        include_bytes!("../icons/menu-play.png")
    }
}

fn toggle_listening_icon(listening: bool) -> tauri::Result<Image<'static>> {
    Image::from_bytes(toggle_listening_icon_bytes(listening))
}

/// Registers the Pilot tray icon and its menu.
pub fn setup_tray(app: &mut App) -> tauri::Result<()> {
    let listening = app.state::<AppState>().is_listening();

    let open_settings = MenuItem::with_id(app, "open-settings", "Open Settings", true, None::<&str>)?;
    let toggle_listening = IconMenuItem::with_id(
        app,
        "toggle-listening",
        toggle_listening_label(listening),
        true,
        Some(toggle_listening_icon(listening)?),
        None::<&str>,
    )?;
    let check_updates =
        MenuItem::with_id(app, "check-updates", "Check for Updates", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Pilot", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &open_settings,
            &toggle_listening,
            &check_updates,
            &separator,
            &quit,
        ],
    )?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Pilot")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open-settings" => show_settings_window(app),
            "toggle-listening" => toggle_listening_from_tray(app),
            "check-updates" => {
                show_settings_window(app);
                state::emit_check_updates(app);
            }
            "quit" => {
                if let Some(state) = app.try_state::<AppState>() {
                    state.request_exit();
                }
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_settings_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    builder.build(app)?;
    app.manage(TrayHandles { toggle_listening });
    Ok(())
}

/// Shows, unminimizes and focuses the Settings window.
pub fn show_settings_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Hides the Settings window when it is visible and focused, otherwise shows it.
pub fn toggle_settings_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("settings") {
        let visible = window.is_visible().unwrap_or(false);
        let focused = window.is_focused().unwrap_or(false);
        if visible && focused {
            let _ = window.hide();
        } else {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
    }
}

/// Toggles listening from the tray: updates the state, tray label and emits both
/// `pilot://status` and `pilot://toggle-listening`.
///
/// Runtime hook: the future voice loop listens for `pilot://toggle-listening`
/// (and `AppState::is_listening()`) to start/stop microphone capture.
pub fn toggle_listening_from_tray(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let enabled = !state.is_listening();
    let snapshot = state.apply_listening(enabled);
    update_tray_toggle(app, enabled);
    state::emit_status(app, &snapshot);
    state::emit_toggle_listening(app, enabled);
}

/// Keeps the tray toggle menu item text and icon in sync with the listening state.
pub fn update_tray_toggle(app: &AppHandle, listening: bool) {
    if let Some(handles) = app.try_state::<TrayHandles>() {
        let _ = handles
            .toggle_listening
            .set_text(toggle_listening_label(listening));
        if let Ok(icon) = toggle_listening_icon(listening) {
            let _ = handles.toggle_listening.set_icon(Some(icon));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_toggle_label_reflects_listening_state() {
        assert_eq!(toggle_listening_label(false), "Resume Listening");
        assert_eq!(toggle_listening_label(true), "Pause Listening");
    }
}
