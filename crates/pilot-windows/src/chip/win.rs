//! Windows implementation of the on-screen text chip.
//!
//! The chip is a layered, top-most, click-through, non-activating popup window
//! (`WS_POPUP` + `WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW |
//! WS_EX_NOACTIVATE | WS_EX_TRANSPARENT`) created and owned by a dedicated UI
//! thread with a classic `GetMessageW` loop. Callers only post messages to that
//! thread through a channel plus `PostMessageW(WM_APP_WAKE)`, so `show_text`
//! and `hide` never block and never touch the desktop focus.

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle, ThreadId};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect,
    GetDC, GetDeviceCaps, GetStockObject, InvalidateRect, ReleaseDC, RoundRect, SelectObject,
    SetBkMode, SetTextColor, SetWindowRgn, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_GUI_FONT, DT_CALCRECT, DT_CENTER, DT_NOPREFIX, DT_WORDBREAK, FF_DONTCARE, FW_BOLD,
    LOGPIXELSX, NULL_BRUSH, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
    VARIABLE_PITCH,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetSystemMetrics, GetWindowLongPtrW, KillTimer, LoadCursorW, PostMessageW, PostQuitMessage,
    RegisterClassExW, SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, SystemParametersInfoW, TranslateMessage, UnregisterClassW, MSG, WNDCLASSEXW,
    CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW, LWA_ALPHA,
    MA_NOACTIVATE, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA, SW_HIDE, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, WM_APP, WM_DESTROY, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_MOUSEACTIVATE,
    WM_NCHITTEST, WM_PAINT, WM_SETTINGCHANGE, WM_TIMER, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::helpers::{
    chip_duration_ms, chip_duration_secs, chip_layout, chip_text_max_width, rgb, sanitize_scale,
    scale_px, to_wide, to_wide_nul, ChipLayout, CHIP_FONT_PX,
};

const CLASS_NAME: &str = "PilotChipOverlayWnd";
const FONT_FACE: &str = "Segoe UI";
/// Wake-up message posted by `Chip::show_text` / `Chip::hide` / `Drop`.
const WM_APP_WAKE: u32 = WM_APP + 1;
/// Auto-hide timer id.
const TIMER_ID: usize = 1;
/// Overall opacity of the layered window (0..=255).
const CHIP_ALPHA: u8 = 240;

const COLOR_BACKGROUND: u32 = rgb(22, 25, 32);
const COLOR_BORDER: u32 = rgb(76, 86, 108);
const COLOR_TEXT: u32 = rgb(246, 247, 250);

/// Commands from the public handle to the UI thread.
enum ChipMsg {
    Show(String),
    Hide,
    Quit,
}

/// State owned by the UI thread and stored in `GWLP_USERDATA`.
///
/// The window is only ever touched from the thread that created it, so raw
/// access through the window's user-data slot is single-threaded.
struct UiState {
    rx: Receiver<ChipMsg>,
    hwnd: HWND,
    text: Vec<u16>,
    visible: bool,
    scale: f32,
    font_px: i32,
    pad_h: i32,
    pad_v: i32,
    radius: i32,
}

/// A handle to the speech chip overlay thread.
pub struct Chip {
    hwnd: isize,
    tx: Sender<ChipMsg>,
    join: Option<JoinHandle<()>>,
    thread_id: ThreadId,
}

impl Chip {
    /// Start the overlay thread and create the hidden overlay window.
    pub fn spawn() -> Result<Chip, String> {
        let (tx, rx) = mpsc::channel::<ChipMsg>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, String>>();
        let join = thread::Builder::new()
            .name("pilot-chip".to_string())
            .spawn(move || chip_thread(rx, ready_tx))
            .map_err(|e| format!("nelze spustit vlákno overlay: {e}"))?;
        let hwnd = match ready_rx.recv() {
            Ok(Ok(hwnd)) => hwnd,
            Ok(Err(err)) => {
                let _ = join.join();
                return Err(err);
            }
            Err(_) => {
                let _ = join.join();
                return Err("vlákno overlay se neočekávaně ukončilo".to_string());
            }
        };
        let thread_id = join.thread().id();
        Ok(Chip {
            hwnd,
            tx,
            join: Some(join),
            thread_id,
        })
    }

    /// Show `text` in the chip. Non-blocking; auto-hides after a moment.
    ///
    /// Empty or whitespace-only text hides the chip.
    pub fn show_text(&self, text: &str) {
        if self.tx.send(ChipMsg::Show(text.to_string())).is_ok() {
            self.wake();
        }
    }

    /// Hide the chip right away.
    pub fn hide(&self) {
        if self.tx.send(ChipMsg::Hide).is_ok() {
            self.wake();
        }
    }

    /// Close the overlay window, stop its thread and wait for it to exit.
    pub fn close(self) {
        drop(self);
    }

    fn wake(&self) {
        // SAFETY: `hwnd` is the overlay window created on the chip thread. The
        // handle stays valid until `Drop` sends `Quit` and joins the thread;
        // if the window is already gone PostMessageW simply fails.
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_APP_WAKE, 0, 0);
        }
    }
}

impl Drop for Chip {
    fn drop(&mut self) {
        let _ = self.tx.send(ChipMsg::Quit);
        // Never join ourselves; a chip handle is normally dropped from the
        // owning (non-UI) thread.
        if thread::current().id() != self.thread_id {
            self.wake();
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }
}

/// Show the chip with `text` for `seconds`, then hide it. Blocking helper for
/// `pilot chip "..."`.
pub fn show_chip_blocking(text: &str, seconds: f32) -> Result<(), String> {
    let chip = Chip::spawn()?;
    chip.show_text(text);
    let secs = if seconds.is_finite() {
        seconds.clamp(0.0, 300.0)
    } else {
        chip_duration_secs(text)
    };
    thread::sleep(Duration::from_secs_f32(secs));
    chip.hide();
    // Brief grace period so the hide is processed before the thread quits.
    thread::sleep(Duration::from_millis(20));
    drop(chip);
    Ok(())
}

// ---------------------------------------------------------------------------
// UI thread
// ---------------------------------------------------------------------------

fn chip_thread(rx: Receiver<ChipMsg>, ready_tx: Sender<Result<isize, String>>) {
    let hwnd = match create_window() {
        Ok(hwnd) => hwnd,
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            return;
        }
    };

    // SAFETY: `hwnd` is a valid window created on this thread. We store a
    // stable pointer to the boxed state in GWLP_USERDATA; the box lives until
    // after the message loop ends.
    let mut state = Box::new(UiState {
        rx,
        hwnd,
        text: Vec::new(),
        visible: false,
        scale: 1.0,
        font_px: scale_px(CHIP_FONT_PX, 1.0),
        pad_h: 0,
        pad_v: 0,
        radius: 0,
    });
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state) as *mut UiState as isize);
    }

    if ready_tx.send(Ok(hwnd as isize)).is_err() {
        // The spawner disappeared before receiving the handle; tear down.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            DestroyWindow(hwnd);
        }
        return;
    }
    drop(ready_tx);

    let mut msg = MSG::default();
    // SAFETY: standard Win32 message loop on the thread that owns `hwnd`.
    // GetMessageW returns 0 on WM_QUIT and -1 on error.
    unsafe {
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
    drop(state);
    // The window class is intentionally left registered for the life of the
    // process so concurrent `Chip` instances can share it without races.
}

fn create_window() -> Result<HWND, String> {
    // SAFETY: every pointer passed to Win32 points to a live local buffer for
    // the duration of the call; all handles are checked before use.
    unsafe {
        let hinstance = GetModuleHandleW(null());
        let class = to_wide_nul(CLASS_NAME);
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class.as_ptr(),
            hIconSm: null_mut(),
        };
        if RegisterClassExW(&wc) == 0 {
            let err = GetLastError();
            if err != ERROR_CLASS_ALREADY_EXISTS {
                return Err(format!("nelze registrovat třídu overlay (chyba {err})"));
            }
        }

        let ex_style = WS_EX_LAYERED
            | WS_EX_TOPMOST
            | WS_EX_TOOLWINDOW
            | WS_EX_NOACTIVATE
            | WS_EX_TRANSPARENT;
        let hwnd = CreateWindowExW(
            ex_style,
            class.as_ptr(),
            class.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );
        if hwnd.is_null() {
            let err = GetLastError();
            UnregisterClassW(class.as_ptr(), hinstance);
            return Err(format!("nelze vytvořit okno overlay (chyba {err})"));
        }

        // Alpha-blend the whole layered window (no colour key).
        if SetLayeredWindowAttributes(hwnd, 0, CHIP_ALPHA, LWA_ALPHA) == 0 {
            let err = GetLastError();
            DestroyWindow(hwnd);
            UnregisterClassW(class.as_ptr(), hinstance);
            return Err(format!(
                "nelze nastavit průhlednost overlay (chyba {err})"
            ));
        }
        Ok(hwnd)
    }
}

// SAFETY: `hwnd` is a valid window created on this thread. The pointer is
// either null (messages arriving before the state is attached) or points to
// the `UiState` box owned by `chip_thread`, which outlives the message loop.
unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut UiState;
    match msg {
        WM_APP_WAKE => {
            if !state.is_null() {
                process_messages(&mut *state);
            }
            0
        }
        WM_TIMER if wparam == TIMER_ID => {
            if !state.is_null() {
                hide_now(&mut *state);
            }
            0
        }
        WM_PAINT => {
            if state.is_null() {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                if !hdc.is_null() {
                    EndPaint(hwnd, &ps);
                }
            } else {
                paint(hwnd, &*state);
            }
            0
        }
        WM_ERASEBKGND => 1,
        // Click-through even if the layered style were ignored.
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE => {
            if !state.is_null() {
                relayout(&mut *state);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// SAFETY: `state` is the live UI-thread state for `state.hwnd`.
unsafe fn process_messages(state: &mut UiState) {
    // Coalesce whatever is queued so a burst of replies only paints the last.
    let messages: Vec<ChipMsg> = state.rx.try_iter().collect();
    for msg in messages {
        match msg {
            ChipMsg::Quit => {
                DestroyWindow(state.hwnd);
                break;
            }
            ChipMsg::Hide => hide_now(state),
            ChipMsg::Show(text) => {
                if text.trim().is_empty() {
                    hide_now(state);
                } else {
                    show_text_now(state, &text);
                }
            }
        }
    }
}

// SAFETY: `state.hwnd` is a live window owned by the current thread.
unsafe fn apply_geometry(state: &UiState, layout: &ChipLayout) {
    let hwnd = state.hwnd;
    SetWindowPos(
        hwnd,
        HWND_TOPMOST,
        layout.x,
        layout.y,
        layout.width,
        layout.height,
        SWP_NOACTIVATE,
    );
    let diameter = (layout.radius * 2).max(2);
    let rgn = CreateRoundRectRgn(
        0,
        0,
        layout.width + 1,
        layout.height + 1,
        diameter,
        diameter,
    );
    if !rgn.is_null() {
        // On success the system owns the region and frees it with the window
        // or when a new region replaces it; on failure we still own it.
        if SetWindowRgn(hwnd, rgn, 1) == 0 {
            DeleteObject(rgn);
        }
    }
}

// SAFETY: `state.hwnd` is a live window owned by the current thread.
unsafe fn show_text_now(state: &mut UiState, text: &str) {
    let wide = to_wide(text);
    if wide.is_empty() {
        hide_now(state);
        return;
    }
    let (layout, scale) = compute_layout(&wide);
    state.text = wide;
    state.scale = scale;
    state.font_px = layout.font_px;
    state.pad_h = layout.pad_h;
    state.pad_v = layout.pad_v;
    state.radius = layout.radius;

    let hwnd = state.hwnd;
    apply_geometry(state, &layout);
    KillTimer(hwnd, TIMER_ID);
    SetTimer(hwnd, TIMER_ID, chip_duration_ms(text), None);
    if !state.visible {
        state.visible = true;
        // Show without activating: never call SetForegroundWindow here.
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    InvalidateRect(hwnd, null(), 0);
}

// SAFETY: `state.hwnd` is a live window owned by the current thread.
unsafe fn hide_now(state: &mut UiState) {
    let hwnd = state.hwnd;
    KillTimer(hwnd, TIMER_ID);
    if state.visible {
        state.visible = false;
        ShowWindow(hwnd, SW_HIDE);
    }
    state.text.clear();
}

// SAFETY: `state.hwnd` is a live window owned by the current thread.
unsafe fn relayout(state: &mut UiState) {
    if !state.visible || state.text.is_empty() {
        return;
    }
    let wide = state.text.clone();
    let (layout, scale) = compute_layout(&wide);
    state.scale = scale;
    state.font_px = layout.font_px;
    state.pad_h = layout.pad_h;
    state.pad_v = layout.pad_v;
    state.radius = layout.radius;
    apply_geometry(state, &layout);
    InvalidateRect(state.hwnd, null(), 0);
}

// ---------------------------------------------------------------------------
// Layout & painting
// ---------------------------------------------------------------------------

/// Scale factor of the screen DC relative to 96 DPI. `GetDeviceCaps` is
/// DPI-virtualised for DPI-unaware callers, so it always matches the
/// coordinate space returned by `GetSystemMetrics` / `SystemParametersInfoW`.
// SAFETY: uses only the screen DC, which is released before returning.
unsafe fn screen_scale() -> f32 {
    let screen_dc = GetDC(null_mut());
    if screen_dc.is_null() {
        return 1.0;
    }
    let dpi = GetDeviceCaps(screen_dc, LOGPIXELSX as i32);
    ReleaseDC(null_mut(), screen_dc);
    let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
    sanitize_scale(scale)
}

// SAFETY: creates and deletes its own GDI objects; no message dispatch.
unsafe fn measure_text(wide: &[u16], scale: f32, max_text_w: i32) -> (i32, i32) {
    let font_px = scale_px(CHIP_FONT_PX, scale);
    if wide.is_empty() {
        return (0, 0);
    }
    let mem_dc = CreateCompatibleDC(null_mut());
    if mem_dc.is_null() {
        return (max_text_w.min(160), font_px);
    }
    let face = to_wide_nul(FONT_FACE);
    let font = CreateFontW(
        -font_px,
        0,
        0,
        0,
        FW_BOLD as i32,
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
    // GDI maps a missing face to the closest installed font; keep a stock font
    // as a hard fallback if creation itself fails.
    let created = !font.is_null();
    let font = if created {
        font
    } else {
        GetStockObject(DEFAULT_GUI_FONT)
    };
    let old = SelectObject(mem_dc, font);
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: max_text_w.max(40),
        bottom: 0,
    };
    DrawTextW(
        mem_dc,
        wide.as_ptr(),
        wide.len() as i32,
        &mut rc,
        DT_CALCRECT | DT_WORDBREAK | DT_CENTER | DT_NOPREFIX,
    );
    SelectObject(mem_dc, old);
    if created {
        DeleteObject(font);
    }
    DeleteDC(mem_dc);
    let width = (rc.right - rc.left).max(0);
    let height = (rc.bottom - rc.top).max(0);
    if height <= 0 {
        (width, font_px)
    } else {
        (width, height)
    }
}

// SAFETY: queries system metrics / work area and measures text with temporary
// GDI objects.
unsafe fn compute_layout(wide: &[u16]) -> (ChipLayout, f32) {
    let screen_w = GetSystemMetrics(SM_CXSCREEN).max(1);
    let screen_h = GetSystemMetrics(SM_CYSCREEN).max(1);
    let mut work_rc = RECT::default();
    let ok = SystemParametersInfoW(
        SPI_GETWORKAREA,
        0,
        (&mut work_rc as *mut RECT).cast::<c_void>(),
        0,
    );
    let work = if ok != 0 && work_rc.right > work_rc.left && work_rc.bottom > work_rc.top {
        (work_rc.left, work_rc.top, work_rc.right, work_rc.bottom)
    } else {
        (0, 0, screen_w, screen_h)
    };
    let scale = screen_scale();
    let max_text_w = chip_text_max_width(screen_w, scale);
    let (text_w, text_h) = measure_text(wide, scale, max_text_w);
    let layout = chip_layout(screen_w, work, text_w, text_h, scale);
    (layout, scale)
}

// SAFETY: `hwnd` is a live window; GDI handles are checked and released.
unsafe fn paint(hwnd: HWND, state: &UiState) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    if !hdc.is_null() {
        paint_client(hdc, hwnd, state);
        EndPaint(hwnd, &ps);
    }
}

// SAFETY: draws into `hdc` using a memory DC / bitmap pair that is released
// before returning.
unsafe fn paint_client(hdc: windows_sys::Win32::Graphics::Gdi::HDC, hwnd: HWND, state: &UiState) {
    let mut rc = RECT::default();
    if GetClientRect(hwnd, &mut rc) == 0 {
        return;
    }
    let width = rc.right - rc.left;
    let height = rc.bottom - rc.top;
    if width <= 0 || height <= 0 {
        return;
    }
    let mem_dc = CreateCompatibleDC(hdc);
    if mem_dc.is_null() {
        return;
    }
    let bmp = CreateCompatibleBitmap(hdc, width, height);
    if bmp.is_null() {
        DeleteDC(mem_dc);
        return;
    }
    let old_bmp = SelectObject(mem_dc, bmp);

    // Dark background.
    let bg = CreateSolidBrush(COLOR_BACKGROUND);
    if !bg.is_null() {
        FillRect(mem_dc, &rc, bg);
        DeleteObject(bg);
    }

    // Subtle rounded border (the region already clips the outer corners).
    let pen_w = (state.scale.round() as i32).max(1);
    let pen = CreatePen(PS_SOLID, pen_w, COLOR_BORDER);
    if !pen.is_null() {
        let inset = (pen_w / 2).max(1);
        let old_pen = SelectObject(mem_dc, pen);
        let null_brush = GetStockObject(NULL_BRUSH);
        let old_brush = SelectObject(mem_dc, null_brush);
        let diameter = (state.radius * 2).max(2);
        RoundRect(
            mem_dc,
            inset,
            inset,
            width - inset,
            height - inset,
            diameter,
            diameter,
        );
        SelectObject(mem_dc, old_brush);
        SelectObject(mem_dc, old_pen);
        DeleteObject(pen);
    }

    // Big white bold text, centred and word-wrapped.
    if !state.text.is_empty() {
        let face = to_wide_nul(FONT_FACE);
        let font = CreateFontW(
            -state.font_px,
            0,
            0,
            0,
            FW_BOLD as i32,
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
        let created = !font.is_null();
        let font = if created {
            font
        } else {
            GetStockObject(DEFAULT_GUI_FONT)
        };
        let old_font = SelectObject(mem_dc, font);
        SetBkMode(mem_dc, TRANSPARENT as i32);
        SetTextColor(mem_dc, COLOR_TEXT);
        let mut text_rc = RECT {
            left: state.pad_h,
            top: state.pad_v,
            right: width - state.pad_h,
            bottom: height - state.pad_v,
        };
        if text_rc.right > text_rc.left && text_rc.bottom > text_rc.top {
            DrawTextW(
                mem_dc,
                state.text.as_ptr(),
                state.text.len() as i32,
                &mut text_rc,
                DT_CENTER | DT_WORDBREAK | DT_NOPREFIX,
            );
        }
        SelectObject(mem_dc, old_font);
        if created {
            DeleteObject(font);
        }
    }

    BitBlt(hdc, 0, 0, width, height, mem_dc, 0, 0, SRCCOPY);
    SelectObject(mem_dc, old_bmp);
    DeleteObject(bmp);
    DeleteDC(mem_dc);
}
