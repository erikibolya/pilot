//! Windows implementation of the Pilot desktop window.
//!
//! One top-level window (fixed size, centred, Segoe UI controls). Blocking
//! update checks and installer downloads run on worker threads with a small
//! current-thread Tokio runtime; results come back to the UI thread through a
//! shared event queue plus `PostMessageW(WM_APP + 1)`. The UI thread never
//! blocks on the network or on the installer.
//!
//! All Win32 calls happen on the UI thread. Worker threads only touch
//! `Arc<Mutex<SharedState>>` and the thread-safe `PostMessageW` with the raw
//! `HWND` value.

use std::collections::VecDeque;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::thread;

use pilot_update::{ReleaseInfo, UpdateClient, UpdateError, UpdateStatus};
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, GetSysColorBrush, SetBkMode, SetTextColor, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, COLOR_BTNFACE, DEFAULT_CHARSET, FF_DONTCARE, FW_BOLD, FW_NORMAL,
    FW_SEMIBOLD, HDC, HFONT, OUT_DEFAULT_PRECIS, TRANSPARENT, VARIABLE_PITCH,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemServices::{SS_LEFT, SS_NOPREFIX};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetMessageW, GetSystemMetrics, GetWindowLongPtrW, LoadCursorW, PostMessageW, PostQuitMessage,
    RegisterClassExW, SendMessageW, SetWindowLongPtrW, SetWindowTextW, ShowWindow,
    TranslateMessage, UnregisterClassW, BN_CLICKED, BS_PUSHBUTTON, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, HMENU, IDC_ARROW, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SW_SHOWNORMAL, WM_APP,
    WM_CLOSE, WM_COMMAND, WM_CTLCOLORSTATIC, WM_DESTROY, WM_SETFONT, WNDCLASSEXW, WS_CAPTION,
    WS_CHILD, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_VISIBLE,
};

use crate::{
    configured_repo, status_for_check, status_for_install, version_label, APP_TITLE, README_URL,
    STATUS_CHECKING, STATUS_DOWNLOADING, STATUS_INITIAL, STATUS_LAUNCHING_INSTALLER, SUBTITLE,
};

const CLASS_NAME: &str = "PilotMainWindow";
const FONT_FACE: &str = "Segoe UI";
/// Posted by worker threads when an event is queued in `SharedState`.
const WM_APP_EVENT: u32 = WM_APP + 7;

const CLIENT_W: i32 = 560;
const CLIENT_H: i32 = 380;

const ID_CHECK: usize = 101;
const ID_INSTALL: usize = 102;
const ID_README: usize = 103;
const ID_CLOSE: usize = 104;
const ID_STATUS: usize = 105;
const ID_VOICE: usize = 106;

/// Text colour `#181C24` (COLORREF is `0x00BBGGRR`).
const TEXT_COLOR: u32 = 0x0024_1C18;

/// Events sent from worker threads to the UI thread.
#[derive(Debug)]
enum WorkerEvent {
    CheckDone(Result<UpdateStatus, UpdateError>),
    Stage(Stage),
    InstallDone(Result<(), UpdateError>),
    VoiceStatus(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    LaunchingInstaller,
}

#[derive(Debug)]
struct SharedState {
    events: VecDeque<WorkerEvent>,
}

// Keep the worker -> UI hand-off types `Send` at compile time.
const _: fn() = || {
    fn assert_send<T: Send>() {}
    assert_send::<WorkerEvent>();
    assert_send::<SharedState>();
};

struct AppState {
    hwnd: HWND,
    status_hwnd: HWND,
    voice_hwnd: HWND,
    check_hwnd: HWND,
    install_hwnd: HWND,
    fonts: Vec<HFONT>,
    shared: Arc<Mutex<SharedState>>,
    release: Option<ReleaseInfo>,
    busy: bool,
    repo: String,
}

impl Drop for AppState {
    fn drop(&mut self) {
        // SAFETY: `fonts` contains only HFONT handles created by `CreateFontW`
        // for this window; the window is already destroyed when the state is
        // dropped, so no control uses them anymore.
        unsafe {
            for font in self.fonts.drain(..) {
                if !font.is_null() {
                    DeleteObject(font);
                }
            }
        }
    }
}

struct UiParts {
    status_hwnd: HWND,
    voice_hwnd: HWND,
    check_hwnd: HWND,
    install_hwnd: HWND,
    fonts: Vec<HFONT>,
}

/// Open the Pilot window and run the Win32 message loop until it is closed.
pub fn run() -> Result<(), String> {
    // SAFETY: every Win32 call is made on this (UI) thread; the boxed
    // `AppState` outlives the message loop and its raw pointer is stored only
    // in the window's GWLP_USERDATA slot.
    unsafe {
        let (hwnd, mut state) = create_window()?;
        let state_ptr = &mut *state as *mut AppState as isize;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr);

        ShowWindow(hwnd, SW_SHOW);
        start_voice_assistant(&mut state);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(state);

        let class_name = to_wide_nul(CLASS_NAME);
        let hinstance = GetModuleHandleW(null());
        UnregisterClassW(class_name.as_ptr(), hinstance);
    }
    Ok(())
}

fn to_wide_nul(text: &str) -> Vec<u16> {
    let mut wide: Vec<u16> = text.encode_utf16().filter(|unit| *unit != 0).collect();
    wide.push(0);
    wide
}

// ---------------------------------------------------------------------------
// Window and control creation
// ---------------------------------------------------------------------------

unsafe fn create_window() -> Result<(HWND, Box<AppState>), String> {
    let hinstance = GetModuleHandleW(null());
    let class_name = to_wide_nul(CLASS_NAME);
    let title = to_wide_nul(APP_TITLE);

    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: null_mut(),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
        lpszMenuName: null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: null_mut(),
    };
    if RegisterClassExW(&wc) == 0 {
        let err = GetLastError();
        if err != ERROR_CLASS_ALREADY_EXISTS {
            return Err(format!("nelze registrovat třídu okna (chyba {err})"));
        }
    }

    // Fixed-size window: no WS_THICKFRAME / WS_MAXIMIZEBOX.
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: CLIENT_W,
        bottom: CLIENT_H,
    };
    AdjustWindowRectEx(&mut rc, style, 0, 0);
    let win_w = (rc.right - rc.left).max(1);
    let win_h = (rc.bottom - rc.top).max(1);
    let screen_w = GetSystemMetrics(SM_CXSCREEN).max(1);
    let screen_h = GetSystemMetrics(SM_CYSCREEN).max(1);
    let x = ((screen_w - win_w) / 2).max(0);
    let y = ((screen_h - win_h) / 2).max(0);

    let hwnd = CreateWindowExW(
        0,
        class_name.as_ptr(),
        title.as_ptr(),
        style,
        x,
        y,
        win_w,
        win_h,
        null_mut(),
        null_mut(),
        hinstance,
        null(),
    );
    if hwnd.is_null() {
        let err = GetLastError();
        UnregisterClassW(class_name.as_ptr(), hinstance);
        return Err(format!("nelze vytvořit hlavní okno (chyba {err})"));
    }

    let ui = match build_ui(hwnd, hinstance) {
        Ok(ui) => ui,
        Err(err) => {
            DestroyWindow(hwnd);
            UnregisterClassW(class_name.as_ptr(), hinstance);
            return Err(err);
        }
    };

    let state = Box::new(AppState {
        hwnd,
        status_hwnd: ui.status_hwnd,
        voice_hwnd: ui.voice_hwnd,
        check_hwnd: ui.check_hwnd,
        install_hwnd: ui.install_hwnd,
        fonts: ui.fonts,
        shared: Arc::new(Mutex::new(SharedState {
            events: VecDeque::new(),
        })),
        release: None,
        busy: false,
        repo: configured_repo(),
    });
    Ok((hwnd, state))
}

unsafe fn build_ui(parent: HWND, hinstance: HINSTANCE) -> Result<UiParts, String> {
    let static_style = WS_CHILD | WS_VISIBLE | SS_LEFT | SS_NOPREFIX;
    let button_style = WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON as u32;

    let heading = create_control(
        parent,
        hinstance,
        "STATIC",
        &version_label(),
        static_style,
        20,
        18,
        520,
        38,
        0,
    )?;
    let subtitle = create_control(
        parent,
        hinstance,
        "STATIC",
        SUBTITLE,
        static_style,
        20,
        58,
        520,
        40,
        0,
    )?;
    let status = create_control(
        parent,
        hinstance,
        "STATIC",
        STATUS_INITIAL,
        static_style,
        20,
        100,
        520,
        44,
        ID_STATUS,
    )?;
    let voice = create_control(
        parent,
        hinstance,
        "STATIC",
        "Spouštím hlasového asistenta…",
        static_style,
        20,
        148,
        520,
        116,
        ID_VOICE,
    )?;

    let check_btn = create_control(
        parent,
        hinstance,
        "BUTTON",
        "Zkontrolovat aktualizace",
        button_style,
        20,
        274,
        250,
        32,
        ID_CHECK,
    )?;
    let install_btn = create_control(
        parent,
        hinstance,
        "BUTTON",
        "Stáhnout a nainstalovat",
        button_style,
        282,
        274,
        258,
        32,
        ID_INSTALL,
    )?;
    let readme_btn = create_control(
        parent,
        hinstance,
        "BUTTON",
        "Otevřít README",
        button_style,
        20,
        318,
        160,
        30,
        ID_README,
    )?;
    let close_btn = create_control(
        parent,
        hinstance,
        "BUTTON",
        "Zavřít",
        button_style,
        430,
        318,
        110,
        30,
        ID_CLOSE,
    )?;

    let heading_font = create_ui_font(28, FW_BOLD);
    let body_font = create_ui_font(15, FW_NORMAL);
    let button_font = create_ui_font(15, FW_SEMIBOLD);

    apply_font(heading, heading_font);
    apply_font(subtitle, body_font);
    apply_font(status, body_font);
    apply_font(voice, body_font);
    apply_font(check_btn, button_font);
    apply_font(install_btn, button_font);
    apply_font(readme_btn, button_font);
    apply_font(close_btn, button_font);

    // The install button stays disabled until a newer release was found.
    EnableWindow(install_btn, 0);

    let fonts: Vec<HFONT> = [heading_font, body_font, button_font]
        .into_iter()
        .flatten()
        .collect();
    Ok(UiParts {
        status_hwnd: status,
        voice_hwnd: voice,
        check_hwnd: check_btn,
        install_hwnd: install_btn,
        fonts,
    })
}

#[allow(clippy::too_many_arguments)]
unsafe fn create_control(
    parent: HWND,
    hinstance: HINSTANCE,
    class_name: &str,
    text: &str,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    id: usize,
) -> Result<HWND, String> {
    let class_w = to_wide_nul(class_name);
    let text_w = to_wide_nul(text);
    let hwnd = CreateWindowExW(
        0,
        class_w.as_ptr(),
        text_w.as_ptr(),
        style,
        x,
        y,
        width,
        height,
        parent,
        id as HMENU,
        hinstance,
        null(),
    );
    if hwnd.is_null() {
        return Err(format!(
            "nelze vytvořit ovládací prvek {class_name} (chyba {})",
            GetLastError()
        ));
    }
    Ok(hwnd)
}

unsafe fn create_ui_font(pixel_height: i32, weight: u32) -> Option<HFONT> {
    let face = to_wide_nul(FONT_FACE);
    let font = CreateFontW(
        -pixel_height,
        0,
        0,
        0,
        weight as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_DEFAULT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        CLEARTYPE_QUALITY as u32,
        (VARIABLE_PITCH | FF_DONTCARE) as u32,
        face.as_ptr(),
    );
    if font.is_null() {
        None
    } else {
        Some(font)
    }
}

unsafe fn apply_font(hwnd: HWND, font: Option<HFONT>) {
    if let Some(font) = font {
        if !font.is_null() {
            SendMessageW(hwnd, WM_SETFONT, font as usize, 1);
        }
    }
}

// ---------------------------------------------------------------------------
// Message handling (UI thread only)
// ---------------------------------------------------------------------------

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    match msg {
        WM_APP_EVENT => {
            if !state_ptr.is_null() {
                handle_worker_events(&mut *state_ptr);
            }
            0
        }
        WM_COMMAND => {
            if !state_ptr.is_null() {
                handle_command(&mut *state_ptr, wparam);
            }
            0
        }
        WM_CTLCOLORSTATIC => {
            let hdc = wparam as HDC;
            if !hdc.is_null() {
                SetBkMode(hdc, TRANSPARENT as i32);
                SetTextColor(hdc, TEXT_COLOR);
                return GetSysColorBrush(COLOR_BTNFACE) as LRESULT;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn handle_command(state: &mut AppState, wparam: WPARAM) {
    let id = (wparam & 0xFFFF) as usize;
    let notification = ((wparam >> 16) & 0xFFFF) as u32;
    if notification != BN_CLICKED {
        return;
    }
    match id {
        ID_CHECK => start_check(state),
        ID_INSTALL => start_install(state),
        ID_README => open_url(README_URL),
        ID_CLOSE => {
            DestroyWindow(state.hwnd);
        }
        _ => {}
    }
}

unsafe fn open_url(url: &str) {
    let operation = to_wide_nul("open");
    let target = to_wide_nul(url);
    ShellExecuteW(
        null_mut(),
        operation.as_ptr(),
        target.as_ptr(),
        null(),
        null(),
        SW_SHOWNORMAL,
    );
}

unsafe fn handle_worker_events(state: &mut AppState) {
    loop {
        let event = {
            let mut guard = state
                .shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.events.pop_front()
        };
        let Some(event) = event else {
            break;
        };
        apply_event(state, event);
    }
}

unsafe fn apply_event(state: &mut AppState, event: WorkerEvent) {
    match event {
        WorkerEvent::CheckDone(result) => {
            state.busy = false;
            let (text, install_enabled) = status_for_check(&result);
            match &result {
                Ok(UpdateStatus::Available { release, .. }) => {
                    state.release = Some(release.clone());
                }
                _ => {
                    state.release = None;
                }
            }
            set_status(state, &text);
            set_enabled(state.check_hwnd, true);
            set_enabled(
                state.install_hwnd,
                install_enabled && state.release.is_some(),
            );
        }
        WorkerEvent::Stage(Stage::LaunchingInstaller) => {
            set_status(state, STATUS_LAUNCHING_INSTALLER);
        }
        WorkerEvent::InstallDone(result) => {
            state.busy = false;
            let succeeded = result.is_ok();
            let (text, install_enabled) = status_for_install(&result);
            if succeeded {
                state.release = None;
            }
            set_status(state, &text);
            set_enabled(state.check_hwnd, !succeeded);
            set_enabled(
                state.install_hwnd,
                install_enabled && state.release.is_some(),
            );
        }
        WorkerEvent::VoiceStatus(text) => {
            set_voice_status(state, &text);
        }
    }
}

unsafe fn set_status(state: &AppState, text: &str) {
    let wide = to_wide_nul(text);
    SetWindowTextW(state.status_hwnd, wide.as_ptr());
}

unsafe fn set_voice_status(state: &AppState, text: &str) {
    let wide = to_wide_nul(text);
    SetWindowTextW(state.voice_hwnd, wide.as_ptr());
}

/// Starts the hands-free voice loop: microphone -> local/cloud STT -> embedded
/// brain -> Windows executor, with status updates sent back to the window.
fn start_voice_assistant(state: &mut AppState) {
    let shared = Arc::clone(&state.shared);
    let hwnd_raw = state.hwnd as isize;
    let spawned = thread::Builder::new()
        .name("pilot-voice-loop".to_string())
        .spawn(move || {
            let emit_shared = Arc::clone(&shared);
            let emit = move |text: String| {
                post_event(hwnd_raw, &emit_shared, WorkerEvent::VoiceStatus(text));
            };
            crate::voice::run_loop(emit);
        });
    if let Err(err) = spawned {
        // SAFETY: called on the UI thread; voice label handle is live.
        unsafe {
            set_voice_status(
                state,
                &format!("Hlasový asistent se nepodařilo spustit: {err}"),
            );
        }
    }
}

unsafe fn set_enabled(hwnd: HWND, enabled: bool) {
    EnableWindow(hwnd, if enabled { 1 } else { 0 });
}

// ---------------------------------------------------------------------------
// Button actions
// ---------------------------------------------------------------------------

fn start_check(state: &mut AppState) {
    if state.busy {
        return;
    }
    state.busy = true;
    // SAFETY: called on the UI thread with live child window handles.
    unsafe {
        set_enabled(state.check_hwnd, false);
        set_enabled(state.install_hwnd, false);
        set_status(state, STATUS_CHECKING);
    }
    clear_events(state);

    let shared = Arc::clone(&state.shared);
    let hwnd_raw = state.hwnd as isize;
    let repo = state.repo.clone();
    let spawned = thread::Builder::new()
        .name("pilot-check-update".to_string())
        .spawn(move || check_worker(repo, shared, hwnd_raw));
    if let Err(err) = spawned {
        state.busy = false;
        let result: Result<UpdateStatus, UpdateError> = Err(UpdateError::Config(format!(
            "nelze spustit vlákno kontroly: {err}"
        )));
        let (text, _) = status_for_check(&result);
        // SAFETY: called on the UI thread; state handles are live.
        unsafe {
            set_status(state, &text);
            set_enabled(state.check_hwnd, true);
            set_enabled(state.install_hwnd, state.release.is_some());
        }
    }
}

fn start_install(state: &mut AppState) {
    if state.busy {
        return;
    }
    let Some(release) = state.release.clone() else {
        return;
    };
    state.busy = true;
    // SAFETY: called on the UI thread with live child window handles.
    unsafe {
        set_enabled(state.check_hwnd, false);
        set_enabled(state.install_hwnd, false);
        set_status(state, STATUS_DOWNLOADING);
    }
    clear_events(state);

    let shared = Arc::clone(&state.shared);
    let hwnd_raw = state.hwnd as isize;
    let repo = state.repo.clone();
    let spawned = thread::Builder::new()
        .name("pilot-install-update".to_string())
        .spawn(move || install_worker(repo, release, shared, hwnd_raw));
    if let Err(err) = spawned {
        state.busy = false;
        let result: Result<(), UpdateError> = Err(UpdateError::Config(format!(
            "nelze spustit vlákno instalace: {err}"
        )));
        let (text, _) = status_for_install(&result);
        // SAFETY: called on the UI thread; state handles are live.
        unsafe {
            set_status(state, &text);
            set_enabled(state.check_hwnd, true);
            set_enabled(state.install_hwnd, state.release.is_some());
        }
    }
}

fn clear_events(state: &AppState) {
    let mut guard = state
        .shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.events.clear();
}

// ---------------------------------------------------------------------------
// Worker threads
// ---------------------------------------------------------------------------

fn post_event(hwnd_raw: isize, shared: &Arc<Mutex<SharedState>>, event: WorkerEvent) {
    {
        let mut guard = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.events.push_back(event);
    }
    // SAFETY: PostMessageW is thread-safe. If the window was already closed
    // the call simply fails and the queued event is dropped with the shared
    // state once this worker exits.
    unsafe {
        PostMessageW(hwnd_raw as HWND, WM_APP_EVENT, 0, 0);
    }
}

fn check_worker(repo: String, shared: Arc<Mutex<SharedState>>, hwnd_raw: isize) {
    let result = run_check(&repo);
    post_event(hwnd_raw, &shared, WorkerEvent::CheckDone(result));
}

fn run_check(repo: &str) -> Result<UpdateStatus, UpdateError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| UpdateError::Config(format!("nelze spustit runtime: {err}")))?;
    let client = UpdateClient::new(repo.to_string());
    runtime.block_on(client.check(env!("CARGO_PKG_VERSION")))
}

fn install_worker(
    repo: String,
    release: ReleaseInfo,
    shared: Arc<Mutex<SharedState>>,
    hwnd_raw: isize,
) {
    let result = run_install(&repo, &release, &shared, hwnd_raw);
    post_event(hwnd_raw, &shared, WorkerEvent::InstallDone(result));
}

fn run_install(
    repo: &str,
    release: &ReleaseInfo,
    shared: &Arc<Mutex<SharedState>>,
    hwnd_raw: isize,
) -> Result<(), UpdateError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| UpdateError::Config(format!("nelze spustit runtime: {err}")))?;
    let client = UpdateClient::new(repo.to_string());
    let dest_dir = std::env::temp_dir().join("PilotUpdates");
    let downloaded = runtime.block_on(client.download(release, &dest_dir))?;
    drop(runtime);
    post_event(
        hwnd_raw,
        shared,
        WorkerEvent::Stage(Stage::LaunchingInstaller),
    );
    pilot_update::run_installer(&downloaded.path)
}
