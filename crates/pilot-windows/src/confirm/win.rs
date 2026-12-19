//! Windows implementation of the confirmation bar overlay.
//!
//! A dedicated UI thread owns one hidden layered popup
//! (`WS_POPUP` + `WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW |
//! WS_EX_NOACTIVATE`, intentionally *without* `WS_EX_TRANSPARENT` so the card
//! receives mouse clicks, while `WM_MOUSEACTIVATE -> MA_NOACTIVATE` and
//! `WS_EX_NOACTIVATE` keep focus on the user's application). The card is
//! custom-painted in software into a premultiplied BGRA DIB, presented with
//! `UpdateLayeredWindow(ULW_ALPHA)`, and hit-tested against the Allow/Deny
//! rectangles. While a request is pending the thread registers the global
//! hotkeys `Ctrl+Alt+Enter` (Allow) and `Ctrl+Alt+Esc` (Deny) and runs a 33 ms
//! countdown timer that resolves the request as `Timeout` on expiry.

use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle, ThreadId};
use std::time::Instant;

use pilot_protocol::RiskLevel;
use tokio::sync::oneshot;

use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, RegisterHotKey, ReleaseCapture, SetCapture, TrackMouseEvent, UnregisterHotKey,
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE, VK_RETURN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, KillTimer, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SetCursor, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    UnregisterClassW, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HTCLIENT, HTTRANSPARENT, HWND_TOPMOST,
    IDC_ARROW, IDC_HAND, IDC_SIZEALL, MA_NOACTIVATE, MSG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SW_HIDE, SW_SHOWNOACTIVATE, WM_APP, WM_CAPTURECHANGED, WM_DESTROY, WM_DISPLAYCHANGE,
    WM_ERASEBKGND, WM_HOTKEY, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_NCHITTEST, WM_PAINT, WM_SETCURSOR, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::{
    clamp_timeout_ms, confirm_hit, confirm_layout_styled, progress_fraction, remaining_ms,
    risk_color, risk_label, ConfirmDecision, ConfirmHit, ConfirmLayout, ConfirmRect,
    CONFIRM_CARD_WIDTH, CONFIRM_TICK_MS,
};
use crate::display::{cursor_screen_pos, monitor_at_cursor_or_primary};
use crate::helpers::{scale_px, to_wide_nul};
use crate::overlay::{
    default_confirm_style, drag_style_position, effective_overlay_scale, sanitize_overlay_style,
    OverlayDrag, OverlayDragSender, OverlayStyle, OverlayTarget,
};
use crate::render::{
    ease_out_cubic, mix, present_layered, render_line, render_wrapped, Canvas, MsgSender,
    TextAlign, TextMask, WEIGHT_REGULAR, WEIGHT_SEMIBOLD,
};

const CLASS_NAME: &str = "PilotConfirmBarWnd";
/// Wake-up message posted by the public handle to the UI thread.
const WM_APP_WAKE: u32 = WM_APP + 13;
/// Countdown / animation timer id.
const TIMER_TICK: usize = 1;
/// Global hotkey ids registered while a request is pending.
const HOTKEY_ALLOW_ID: i32 = 1;
const HOTKEY_DENY_ID: i32 = 2;
/// `WM_MOUSELEAVE` (lives in Win32_UI_Controls in windows-sys; kept local to
/// avoid pulling in the whole Controls feature for one constant).
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Fade-in duration in milliseconds.
const FADE_IN_MS: u32 = 140;

const TEXT_PRIMARY: [u8; 3] = [246, 247, 250];
const TEXT_MUTED: [u8; 3] = [176, 184, 204];
const TEXT_DIM: [u8; 3] = [150, 158, 178];
const CARD_BORDER: [u8; 3] = [70, 78, 96];
const INDIGO: [u8; 3] = [99, 102, 241];

enum ConfirmMsg {
    Ask(AskRequest),
    ShowPreview(PreviewRequest),
    Cancel,
    SetStyle(OverlayStyle),
    SetEditor(Option<OverlayDragSender>),
    Quit,
}

struct AskRequest {
    summary: String,
    detail: Option<String>,
    risk: RiskLevel,
    total_ms: u64,
    reply: oneshot::Sender<ConfirmDecision>,
}

struct PreviewRequest {
    summary: String,
    detail: Option<String>,
    risk: RiskLevel,
}

/// Drag gesture state owned by the UI thread.
#[derive(Debug, Clone, Copy)]
struct DragState {
    start_cursor: (i32, i32),
    start_centre: (f32, f32),
}

struct Pending {
    reply: Option<oneshot::Sender<ConfirmDecision>>,
    summary: String,
    detail: Option<String>,
    risk: RiskLevel,
    total_ms: u64,
    started_at: Instant,
    hover: Option<ConfirmHit>,
    pressed: Option<ConfirmHit>,
    tracking_leave: bool,
}

struct StaticText {
    caption: Option<TextMask>,
    caption_bounds: (i32, i32, i32, i32),
    allow: Option<TextMask>,
    deny: Option<TextMask>,
}

struct RequestText {
    summary: Option<TextMask>,
    detail: Option<TextMask>,
    hint: Option<TextMask>,
    badge: Option<TextMask>,
    badge_bounds: (i32, i32, i32, i32),
}

struct ConfirmUi {
    rx: Receiver<ConfirmMsg>,
    hwnd: HWND,
    canvas: Option<Canvas>,
    layout: ConfirmLayout,
    scale: f32,
    visible: bool,
    hotkeys: bool,
    pending: Option<Pending>,
    static_text: Option<StaticText>,
    request_text: Option<RequestText>,
    style: OverlayStyle,
    preview: bool,
    editor: Option<OverlayDragSender>,
    drag: Option<DragState>,
}

/// A handle to the confirmation bar overlay thread.
pub struct ConfirmBar {
    hwnd: isize,
    tx: MsgSender<ConfirmMsg>,
    join: Option<JoinHandle<()>>,
    thread_id: ThreadId,
}

impl ConfirmBar {
    /// Start the overlay UI thread and create the hidden confirmation window.
    pub fn spawn() -> Result<ConfirmBar, String> {
        let (tx, rx) = mpsc::channel::<ConfirmMsg>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, String>>();
        let join = thread::Builder::new()
            .name("pilot-confirm".to_string())
            .spawn(move || confirm_thread(rx, ready_tx))
            .map_err(|e| format!("nelze spustit vlákno confirm overlay: {e}"))?;
        let hwnd = match ready_rx.recv() {
            Ok(Ok(hwnd)) => hwnd,
            Ok(Err(err)) => {
                let _ = join.join();
                return Err(err);
            }
            Err(_) => {
                let _ = join.join();
                return Err("vlákno confirm overlay se neočekávaně ukončilo".to_string());
            }
        };
        let thread_id = join.thread().id();
        Ok(ConfirmBar {
            hwnd,
            tx: MsgSender::new(tx),
            join: Some(join),
            thread_id,
        })
    }

    /// Show the confirmation card and return a oneshot receiver that resolves
    /// with the user's decision, or `Timeout` when `timeout` expires, or `Deny`
    /// when `cancel` is called or a newer `ask` replaces this request.
    pub fn ask(
        &self,
        summary: &str,
        detail: Option<&str>,
        risk: RiskLevel,
        timeout: std::time::Duration,
    ) -> Result<oneshot::Receiver<ConfirmDecision>, String> {
        let (reply_tx, reply_rx) = oneshot::channel();
        let request = AskRequest {
            summary: summary.to_string(),
            detail: detail.map(str::to_string),
            risk,
            total_ms: clamp_timeout_ms(timeout),
            reply: reply_tx,
        };
        if !self.tx.send(ConfirmMsg::Ask(request)) {
            return Err("okno potvrzení není dostupné".to_string());
        }
        self.wake();
        Ok(reply_rx)
    }

    /// Cancel the pending request (resolves it as `Deny`) or hide a preview;
    /// no-op when idle.
    pub fn cancel(&self) {
        if self.tx.send(ConfirmMsg::Cancel) {
            self.wake();
        }
    }

    /// Show a sticky preview of the confirmation card with sample content:
    /// no timeout, no hotkeys registered and no real decision is ever sent.
    /// `cancel()`, `ask()` or a new preview hides/replaces it.
    pub fn show_preview(&self, summary: &str, detail: Option<&str>, risk: RiskLevel) {
        let request = PreviewRequest {
            summary: summary.to_string(),
            detail: detail.map(str::to_string),
            risk,
        };
        if self.tx.send(ConfirmMsg::ShowPreview(request)) {
            self.wake();
        }
    }

    /// Set the overlay style (position, scale, opacity). The confirmation
    /// card intentionally ignores accent overrides: risk colours stay fixed.
    pub fn set_style(&self, style: OverlayStyle) {
        if self
            .tx
            .send(ConfirmMsg::SetStyle(sanitize_overlay_style(style)))
        {
            self.wake();
        }
    }

    /// Enable editor drag mode (the whole overlay accepts mouse drags and
    /// Allow/Deny clicks are ignored) or disable it with `None`.
    pub fn set_editor(&self, sender: Option<OverlayDragSender>) {
        if self.tx.send(ConfirmMsg::SetEditor(sender)) {
            self.wake();
        }
    }

    fn wake(&self) {
        // SAFETY: `hwnd` is the confirmation window owned by the UI thread; it
        // stays valid until `Drop` sends `Quit` and joins the thread.
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_APP_WAKE, 0, 0);
        }
    }
}

impl Drop for ConfirmBar {
    fn drop(&mut self) {
        let _ = self.tx.send(ConfirmMsg::Quit);
        if thread::current().id() != self.thread_id {
            self.wake();
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }
}

// ---------------------------------------------------------------------------
// UI thread and layered window
// ---------------------------------------------------------------------------

fn confirm_thread(rx: Receiver<ConfirmMsg>, ready_tx: Sender<Result<isize, String>>) {
    crate::ensure_dpi_awareness();
    // SAFETY: called on the dedicated UI thread; the window is created and
    // only ever touched from this thread.
    let hwnd = match unsafe { create_window() } {
        Ok(hwnd) => hwnd,
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            return;
        }
    };
    let mut state = Box::new(ConfirmUi {
        rx,
        hwnd,
        canvas: None,
        layout: confirm_layout_styled((0, 0, 1, 1), 1.0, default_confirm_style()),
        scale: 1.0,
        visible: false,
        hotkeys: false,
        pending: None,
        static_text: None,
        request_text: None,
        style: default_confirm_style(),
        preview: false,
        editor: None,
        drag: None,
    });
    // SAFETY: `state` is boxed and outlives the message loop; the pointer is
    // only read from window messages on this thread.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state) as *mut ConfirmUi as isize);
    }
    if ready_tx.send(Ok(hwnd as isize)).is_err() {
        // SAFETY: the spawner disappeared before receiving the handle.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            DestroyWindow(hwnd);
        }
        return;
    }
    drop(ready_tx);

    let mut msg = MSG::default();
    // SAFETY: standard Win32 message loop on the thread that owns `hwnd`.
    unsafe {
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
    drop(state);
}

// SAFETY: registers the window class and creates the hidden layered popup on
// the calling UI thread; handles are released on failure.
unsafe fn create_window() -> Result<HWND, String> {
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
            return Err(format!(
                "nelze registrovat třídu confirm overlay (chyba {err})"
            ));
        }
    }
    // Deliberately NOT WS_EX_TRANSPARENT: the card must receive mouse clicks.
    // WS_EX_NOACTIVATE + MA_NOACTIVATE keep keyboard focus on the user's app.
    let ex_style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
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
        return Err(format!("nelze vytvořit okno confirm overlay (chyba {err})"));
    }
    crate::helpers::exclude_window_from_capture(hwnd);
    Ok(hwnd)
}

fn mouse_pos(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam & 0xFFFF) as i16 as i32;
    let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

// SAFETY: `hwnd` is a valid window created on this thread; the state pointer is
// either null or the live `ConfirmUi` box owned by `confirm_thread`.
unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ConfirmUi;
    match msg {
        WM_APP_WAKE => {
            if !state.is_null() {
                process_messages(&mut *state);
            }
            0
        }
        WM_TIMER if wparam == TIMER_TICK => {
            if !state.is_null() {
                (*state).on_tick();
            }
            0
        }
        WM_HOTKEY => {
            if !state.is_null() && (*state).pending.is_some() && !(*state).preview {
                let id = wparam as i32;
                if id == HOTKEY_ALLOW_ID {
                    (*state).resolve(ConfirmDecision::Allow);
                } else if id == HOTKEY_DENY_ID {
                    (*state).resolve(ConfirmDecision::Deny);
                }
            }
            0
        }
        WM_MOUSEMOVE => {
            if !state.is_null() {
                (*state).on_mouse_move(mouse_pos(lparam));
            }
            0
        }
        WM_MOUSELEAVE => {
            if !state.is_null() {
                (*state).on_mouse_leave();
            }
            0
        }
        WM_LBUTTONDOWN => {
            if !state.is_null() {
                (*state).on_mouse_down(mouse_pos(lparam));
            }
            0
        }
        WM_LBUTTONUP => {
            if !state.is_null() {
                (*state).on_mouse_up(mouse_pos(lparam));
            }
            0
        }
        WM_CAPTURECHANGED => {
            if !state.is_null() {
                (*state).on_capture_lost();
            }
            0
        }
        WM_SETCURSOR => {
            if !state.is_null() && (*state).visible {
                if (*state).editor.is_some() {
                    // SAFETY: IDC_SIZEALL is a shared system cursor.
                    SetCursor(LoadCursorW(null_mut(), IDC_SIZEALL));
                    return 1;
                }
                if (*state)
                    .pending
                    .as_ref()
                    .map(|p| p.hover.is_some())
                    .unwrap_or(false)
                {
                    // SAFETY: IDC_HAND is a shared system cursor.
                    SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                    return 1;
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        // Normally only the card body is clickable; the shadow/glow margin
        // and the window while idle are click-through. In editor mode the
        // whole overlay accepts drags.
        WM_NCHITTEST => {
            if !state.is_null() && (*state).visible {
                if (*state).editor.is_some() {
                    return HTCLIENT as LRESULT;
                }
                if (*state).pending.is_some() {
                    let screen_x = (lparam & 0xFFFF) as i16 as i32;
                    let screen_y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                    let layout = (*state).layout;
                    let lx = screen_x - layout.window_x;
                    let ly = screen_y - layout.window_y;
                    if layout.card.contains(lx, ly) {
                        return HTCLIENT as LRESULT;
                    }
                }
            }
            HTTRANSPARENT as LRESULT
        }
        // Clicking must never activate the card or steal focus.
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_PAINT => {
            // UpdateLayeredWindow presents the pixels; just validate the region.
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_null() {
                EndPaint(hwnd, &ps);
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE => {
            if !state.is_null() && (*state).pending.is_some() {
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
unsafe fn process_messages(state: &mut ConfirmUi) {
    let messages: Vec<ConfirmMsg> = state.rx.try_iter().collect();
    for msg in messages {
        match msg {
            ConfirmMsg::Quit => {
                state.end_drag(false);
                if state.pending.is_some() {
                    state.resolve(ConfirmDecision::Deny);
                }
                KillTimer(state.hwnd, TIMER_TICK);
                DestroyWindow(state.hwnd);
                break;
            }
            ConfirmMsg::Cancel => {
                if state.pending.is_some() {
                    state.resolve(ConfirmDecision::Deny);
                }
            }
            ConfirmMsg::Ask(request) => state.ask_now(request),
            ConfirmMsg::ShowPreview(request) => state.show_preview_now(request),
            ConfirmMsg::SetStyle(style) => state.set_style(style),
            ConfirmMsg::SetEditor(sender) => state.set_editor(sender),
        }
    }
}

impl ConfirmUi {
    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn ensure_layout(&mut self) {
        let (work, dpi_scale) = monitor_at_cursor_or_primary();
        let layout = confirm_layout_styled(work, dpi_scale, self.style);
        let scale = effective_overlay_scale(dpi_scale, self.style.scale);
        let recreate = match self.canvas.as_ref() {
            Some(canvas) => {
                canvas.width() != layout.window_width || canvas.height() != layout.window_height
            }
            None => true,
        };
        if (self.scale - scale).abs() > f32::EPSILON || recreate {
            self.scale = scale;
            self.static_text = None;
            self.request_text = None;
        }
        self.layout = layout;
        if recreate || self.canvas.is_none() {
            self.canvas = Canvas::new(layout.window_width, layout.window_height).ok();
        }
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn set_style(&mut self, style: OverlayStyle) {
        let style = sanitize_overlay_style(style);
        if self.style != style {
            self.style = style;
            if self.visible {
                relayout(self);
            }
        }
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn set_editor(&mut self, sender: Option<OverlayDragSender>) {
        if sender.is_none() && self.drag.is_some() {
            self.end_drag(true);
        }
        self.editor = sender;
        if self.editor.is_some() {
            let had_pressed = if let Some(pending) = self.pending.as_mut() {
                pending.hover = None;
                pending.pressed.take().is_some()
            } else {
                false
            };
            if had_pressed {
                self.release_capture();
            }
            if self.visible {
                self.render_frame();
            }
        }
    }

    fn ensure_static_text(&mut self) {
        if self.static_text.is_some() {
            return;
        }
        let s = self.scale;
        let caption = render_line(
            "PILOT · CONFIRM ACTION",
            scale_px(11, s),
            WEIGHT_SEMIBOLD,
            scale_px(220, s),
            TextAlign::Left,
        );
        let caption_bounds = caption
            .as_ref()
            .and_then(|m| m.tight_bounds())
            .unwrap_or((0, 0, 0, 0));
        let allow = render_line("Allow", scale_px(14, s), WEIGHT_SEMIBOLD, scale_px(90, s), TextAlign::Center);
        let deny = render_line("Deny", scale_px(14, s), WEIGHT_SEMIBOLD, scale_px(80, s), TextAlign::Center);
        self.static_text = Some(StaticText {
            caption,
            caption_bounds,
            allow,
            deny,
        });
    }

    fn ensure_request_text(&mut self) {
        if self.request_text.is_some() {
            return;
        }
        let Some(pending) = self.pending.as_ref() else {
            return;
        };
        let s = self.scale;
        let pad_x = scale_px(18, s);
        let card_w = scale_px(CONFIRM_CARD_WIDTH, s);
        let max_text_w = card_w - 2 * pad_x;
        let summary_src = if pending.summary.trim().is_empty() {
            "Pilot needs your confirmation".to_string()
        } else {
            pending.summary.trim().to_string()
        };
        let summary = render_wrapped(
            &summary_src,
            scale_px(16, s),
            WEIGHT_SEMIBOLD,
            max_text_w,
            2,
            TextAlign::Left,
        );
        let detail_src = pending
            .detail
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty());
        let detail = detail_src.and_then(|d| {
            render_wrapped(
                d,
                scale_px(12, s),
                WEIGHT_REGULAR,
                max_text_w,
                2,
                TextAlign::Left,
            )
        });
        // Width available left of the Deny button, minus a small gap.
        let hint_w = (self.layout.deny.left
            - (self.layout.card.left + pad_x)
            - scale_px(8, s))
        .max(scale_px(60, s));
        let hint = render_wrapped(
            "Ctrl+Alt+Enter · allow\nCtrl+Alt+Esc · deny",
            scale_px(10, s),
            WEIGHT_REGULAR,
            hint_w,
            2,
            TextAlign::Left,
        );
        let badge = render_line(
            risk_label(pending.risk),
            scale_px(11, s),
            WEIGHT_SEMIBOLD,
            scale_px(110, s),
            TextAlign::Left,
        );
        let badge_bounds = badge
            .as_ref()
            .and_then(|m| m.tight_bounds())
            .unwrap_or((0, 0, 0, 0));
        self.request_text = Some(RequestText {
            summary,
            detail,
            hint,
            badge,
            badge_bounds,
        });
    }

    fn register_hotkeys(&mut self) {
        self.unregister_hotkeys();
        // SAFETY: registers process-wide hotkeys bound to the current UI
        // thread's `hwnd`; failures (e.g. already taken) are non-fatal.
        unsafe {
            let mods = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
            let allow_ok = RegisterHotKey(self.hwnd, HOTKEY_ALLOW_ID, mods, VK_RETURN as u32);
            let deny_ok = RegisterHotKey(self.hwnd, HOTKEY_DENY_ID, mods, VK_ESCAPE as u32);
            self.hotkeys = allow_ok != 0 || deny_ok != 0;
        }
    }

    fn unregister_hotkeys(&mut self) {
        if self.hotkeys {
            // SAFETY: releases the hotkeys registered on this thread; both ids
            // are attempted because either registration may have failed.
            unsafe {
                UnregisterHotKey(self.hwnd, HOTKEY_ALLOW_ID);
                UnregisterHotKey(self.hwnd, HOTKEY_DENY_ID);
            }
            self.hotkeys = false;
        }
    }

    fn release_capture(&self) {
        // SAFETY: only releases mouse capture held by this window.
        unsafe {
            if GetCapture() == self.hwnd {
                ReleaseCapture();
            }
        }
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn ask_now(&mut self, request: AskRequest) {
        // A new ask cancels any previous pending request or preview as Deny.
        if self.pending.is_some() {
            self.resolve(ConfirmDecision::Deny);
        }
        self.preview = false;
        if self.drag.is_some() {
            self.end_drag(true);
        }
        self.ensure_layout();
        if self.canvas.is_none() {
            let _ = request.reply.send(ConfirmDecision::Deny);
            return;
        }
        if request.total_ms == 0 {
            let _ = request.reply.send(ConfirmDecision::Timeout);
            return;
        }
        self.pending = Some(Pending {
            reply: Some(request.reply),
            summary: request.summary,
            detail: request.detail,
            risk: request.risk,
            total_ms: request.total_ms,
            started_at: Instant::now(),
            hover: None,
            pressed: None,
            tracking_leave: false,
        });
        self.request_text = None;
        self.visible = true;
        self.register_hotkeys();
        self.render_frame();
        SetWindowPos(
            self.hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
        );
        ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        SetTimer(self.hwnd, TIMER_TICK, CONFIRM_TICK_MS, None);
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn show_preview_now(&mut self, request: PreviewRequest) {
        // A new preview replaces any previous pending ask or preview.
        if self.pending.is_some() {
            self.resolve(ConfirmDecision::Deny);
        }
        if self.drag.is_some() {
            self.end_drag(true);
        }
        self.ensure_layout();
        if self.canvas.is_none() {
            return;
        }
        self.unregister_hotkeys();
        self.preview = true;
        self.pending = Some(Pending {
            reply: None,
            summary: request.summary,
            detail: request.detail,
            risk: request.risk,
            total_ms: 0,
            started_at: Instant::now(),
            hover: None,
            pressed: None,
            tracking_leave: false,
        });
        self.request_text = None;
        self.visible = true;
        self.render_frame();
        SetWindowPos(
            self.hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
        );
        ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        SetTimer(self.hwnd, TIMER_TICK, CONFIRM_TICK_MS, None);
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn resolve(&mut self, decision: ConfirmDecision) {
        let Some(mut pending) = self.pending.take() else {
            return;
        };
        self.end_drag(true);
        self.preview = false;
        KillTimer(self.hwnd, TIMER_TICK);
        self.unregister_hotkeys();
        self.release_capture();
        if self.visible {
            self.visible = false;
            ShowWindow(self.hwnd, SW_HIDE);
        }
        self.request_text = None;
        if let Some(reply) = pending.reply.take() {
            let _ = reply.send(decision);
        }
    }

    // SAFETY: called from the UI thread timer for a live window.
    unsafe fn on_tick(&mut self) {
        if self.pending.is_none() {
            KillTimer(self.hwnd, TIMER_TICK);
            return;
        }
        if self.preview {
            // Previews never time out; only drive the fade-in briefly and
            // then stop the timer.
            let elapsed = self
                .pending
                .as_ref()
                .map(|p| p.started_at.elapsed().as_millis() as u64)
                .unwrap_or(0);
            self.render_frame();
            if elapsed >= FADE_IN_MS as u64 {
                KillTimer(self.hwnd, TIMER_TICK);
            }
            return;
        }
        let elapsed = self
            .pending
            .as_ref()
            .map(|p| p.started_at.elapsed().as_millis() as u64)
            .unwrap_or(0);
        let total_ms = self.pending.as_ref().map(|p| p.total_ms).unwrap_or(0);
        if elapsed >= total_ms {
            self.resolve(ConfirmDecision::Timeout);
            return;
        }
        self.render_frame();
    }

    fn release_capture_window(&self) {
        self.release_capture();
    }

    fn send_drag_done(&self) {
        if let Some(tx) = self.editor.as_ref() {
            let _ = tx.send(OverlayDrag {
                target: OverlayTarget::Confirm,
                x: self.style.x,
                y: self.style.y,
                done: true,
            });
        }
    }

    // SAFETY: called from the UI thread for a live window.
    unsafe fn end_drag(&mut self, send_done: bool) {
        if self.drag.take().is_none() {
            return;
        }
        self.release_capture_window();
        if send_done {
            self.send_drag_done();
        }
    }

    // SAFETY: called from the UI thread for a live window.
    unsafe fn start_drag(&mut self) {
        if self.drag.is_some() {
            return;
        }
        let Some(cursor) = cursor_screen_pos() else {
            return;
        };
        let layout = self.layout;
        let centre = (
            layout.window_x as f32 + (layout.card.left + layout.card.right) as f32 * 0.5,
            layout.window_y as f32 + (layout.card.top + layout.card.bottom) as f32 * 0.5,
        );
        if let Some(pending) = self.pending.as_mut() {
            pending.hover = None;
            pending.pressed = None;
            pending.tracking_leave = false;
        }
        self.drag = Some(DragState {
            start_cursor: cursor,
            start_centre: centre,
        });
        SetCapture(self.hwnd);
    }

    // SAFETY: called from the UI thread for a live window.
    unsafe fn update_drag(&mut self) {
        if !self.visible {
            return;
        }
        let Some(drag) = self.drag else {
            return;
        };
        let Some(cursor) = cursor_screen_pos() else {
            return;
        };
        let (work, _dpi) = monitor_at_cursor_or_primary();
        let (nx, ny) = drag_style_position(drag.start_centre, drag.start_cursor, cursor, work);
        if (self.style.x - nx).abs() > 1e-6 || (self.style.y - ny).abs() > 1e-6 {
            self.style.x = nx;
            self.style.y = ny;
            relayout(self);
            if let Some(tx) = self.editor.as_ref() {
                let _ = tx.send(OverlayDrag {
                    target: OverlayTarget::Confirm,
                    x: nx,
                    y: ny,
                    done: false,
                });
            }
        }
    }

    // SAFETY: called from the UI thread for a live window.
    unsafe fn on_mouse_move(&mut self, (x, y): (i32, i32)) {
        if self.editor.is_some() {
            self.update_drag();
            return;
        }
        if self.preview {
            return;
        }
        let layout = self.layout;
        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        let hit = confirm_hit(&layout, x, y);
        let changed = pending.hover != hit;
        pending.hover = hit;
        if !pending.tracking_leave {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            if TrackMouseEvent(&mut tme) != 0 {
                pending.tracking_leave = true;
            }
        }
        if changed {
            self.render_frame();
        }
    }

    // SAFETY: called from the UI thread for a live window.
    unsafe fn on_mouse_leave(&mut self) {
        if self.editor.is_some() {
            return;
        }
        if let Some(pending) = self.pending.as_mut() {
            pending.tracking_leave = false;
            if pending.hover.is_some() {
                pending.hover = None;
                self.render_frame();
            }
        }
    }

    // SAFETY: called from the UI thread for a live window.
    unsafe fn on_mouse_down(&mut self, (x, y): (i32, i32)) {
        if !self.visible {
            return;
        }
        if self.editor.is_some() {
            // Editor mode: any mouse-down starts a drag; buttons ignore
            // clicks.
            self.start_drag();
            return;
        }
        if self.preview {
            // Preview buttons never act as clicks.
            return;
        }
        let layout = self.layout;
        let hwnd = self.hwnd;
        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        if let Some(hit) = confirm_hit(&layout, x, y) {
            pending.pressed = Some(hit);
            pending.hover = Some(hit);
            SetCapture(hwnd);
            self.render_frame();
        }
    }

    // SAFETY: called from the UI thread for a live window.
    unsafe fn on_mouse_up(&mut self, (x, y): (i32, i32)) {
        if self.drag.is_some() || self.editor.is_some() {
            self.end_drag(true);
            return;
        }
        if self.preview {
            return;
        }
        let layout = self.layout;
        let hit = confirm_hit(&layout, x, y);
        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        let pressed = pending.pressed.take();
        self.release_capture();
        match (pressed, hit) {
            (Some(pressed), Some(released)) if pressed == released => {
                let decision = match pressed {
                    ConfirmHit::Allow => ConfirmDecision::Allow,
                    ConfirmHit::Deny => ConfirmDecision::Deny,
                };
                self.resolve(decision);
            }
            _ => self.render_frame(),
        }
    }

    // SAFETY: called from the UI thread for a live window.
    unsafe fn on_capture_lost(&mut self) {
        if self.drag.take().is_some() {
            self.send_drag_done();
            return;
        }
        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        if pending.pressed.take().is_some() {
            self.render_frame();
        }
    }

    // SAFETY: `self.hwnd` is a live layered window owned by the current thread.
    unsafe fn render_frame(&mut self) {
        self.ensure_static_text();
        self.ensure_request_text();
        let Some(canvas) = self.canvas.as_mut() else {
            return;
        };
        let (Some(st), Some(rt), Some(pending)) = (
            self.static_text.as_ref(),
            self.request_text.as_ref(),
            self.pending.as_ref(),
        ) else {
            return;
        };
        canvas.clear();

        let s = self.scale;
        let layout = self.layout;
        let rc = risk_color(pending.risk);
        let elapsed = pending.started_at.elapsed().as_millis() as u64;
        // Previews keep a full, static progress bar and never time out.
        let fraction = if self.preview {
            1.0
        } else {
            let remaining = remaining_ms(elapsed, pending.total_ms);
            progress_fraction(remaining, pending.total_ms)
        };

        // Card geometry.
        let l = layout.card.left as f32;
        let t = layout.card.top as f32;
        let r = layout.card.right as f32;
        let b = layout.card.bottom as f32;
        let radius = 16.0 * s;
        let pad_x = scale_px(18, s) as f32;
        let shadow = scale_px(super::CONFIRM_SHADOW_MARGIN, s) as f32;

        // Drop shadow + risk-tinted glow + dark glass card.
        canvas.glow_rounded_rect(l, t, r, b, radius, shadow, [0, 0, 0], 0.46, 2.1);
        canvas.glow_rounded_rect(
            l + 2.0 * s,
            t + 2.0 * s,
            r - 2.0 * s,
            b - 2.0 * s,
            radius,
            10.0 * s,
            rc,
            0.22,
            2.0,
        );
        canvas.fill_rounded_rect_v(l, t, r, b, radius, [26, 29, 39], [15, 17, 23], 0.965);
        canvas.stroke_rounded_rect(
            l + 0.8 * s,
            t + 0.8 * s,
            r - 0.8 * s,
            b - 0.8 * s,
            radius - 0.8 * s,
            1.2 * s,
            [255, 255, 255],
            0.05,
        );
        canvas.stroke_rounded_rect(
            l,
            t,
            r,
            b,
            radius,
            1.3 * s,
            mix(CARD_BORDER, rc, 0.40),
            0.92,
        );

        // ---- Top row: caption with risk dot + risk badge -------------------
        let row_center = t + 24.0 * s;
        let dot_cx = l + pad_x + 4.0 * s;
        canvas.radial_glow(dot_cx, row_center, 9.0 * s, rc, 0.30, 2.0);
        canvas.fill_circle(dot_cx, row_center, 3.5 * s, rc, 1.0);
        if let Some(caption) = st.caption.as_ref() {
            let (x0, y0, _x1, y1) = st.caption_bounds;
            let ch = (y1 - y0).max(1) as f32;
            let tx = (l + pad_x + 14.0 * s).round() as i32;
            let ty = (row_center - ch * 0.5).round() as i32;
            canvas.composite_mask(tx - x0, ty - y0, caption, TEXT_DIM, 0.92);
        }
        if let Some(badge) = rt.badge.as_ref() {
            let (x0, y0, x1, y1) = rt.badge_bounds;
            let tw = (x1 - x0).max(1) as f32;
            let th = (y1 - y0).max(1) as f32;
            let badge_h = 22.0 * s;
            let pad_bh = 9.0 * s;
            let dot_d = 6.0 * s;
            let gap = 6.0 * s;
            let badge_w = pad_bh * 2.0 + dot_d + gap + tw;
            let badge_r = r - pad_x;
            let badge_l = badge_r - badge_w;
            let badge_t = row_center - badge_h * 0.5;
            let badge_b = badge_t + badge_h;
            canvas.fill_rounded_rect(
                badge_l,
                badge_t,
                badge_r,
                badge_b,
                badge_h * 0.5,
                rc,
                0.16,
            );
            canvas.stroke_rounded_rect(
                badge_l,
                badge_t,
                badge_r,
                badge_b,
                badge_h * 0.5,
                1.0 * s,
                rc,
                0.62,
            );
            canvas.fill_circle(
                badge_l + pad_bh + dot_d * 0.5,
                row_center,
                dot_d * 0.5,
                rc,
                1.0,
            );
            let text_color = mix(rc, [255, 255, 255], 0.55);
            let tx = (badge_l + pad_bh + dot_d + gap).round() as i32;
            let ty = (row_center - th * 0.5).round() as i32;
            canvas.composite_mask(tx - x0, ty - y0, badge, text_color, 0.98);
        }

        // ---- Summary and optional detail -----------------------------------
        if let Some(summary) = rt.summary.as_ref() {
            canvas.composite_mask(
                (l + pad_x).round() as i32,
                (t + 38.0 * s).round() as i32,
                summary,
                TEXT_PRIMARY,
                0.97,
            );
        }
        if let Some(detail) = rt.detail.as_ref() {
            canvas.composite_mask(
                (l + pad_x).round() as i32,
                (t + 84.0 * s).round() as i32,
                detail,
                TEXT_MUTED,
                0.88,
            );
        }

        // ---- Keyboard hint left of the buttons -----------------------------
        if let Some(hint) = rt.hint.as_ref() {
            let btn = layout.deny;
            let hx = (l + pad_x).round() as i32;
            let hy = btn.top + (btn.height() - hint.height.max(1)) / 2;
            canvas.composite_mask(hx, hy, hint, TEXT_DIM, 0.86);
        }

        // ---- Buttons -------------------------------------------------------
        let hover = pending.hover;
        let pressed = pending.pressed;
        draw_button(
            canvas,
            layout.allow,
            s,
            true,
            hover == Some(ConfirmHit::Allow),
            pressed == Some(ConfirmHit::Allow) && hover == Some(ConfirmHit::Allow),
            st.allow.as_ref(),
            rc,
        );
        draw_button(
            canvas,
            layout.deny,
            s,
            false,
            hover == Some(ConfirmHit::Deny),
            pressed == Some(ConfirmHit::Deny) && hover == Some(ConfirmHit::Deny),
            st.deny.as_ref(),
            rc,
        );

        // ---- Countdown progress bar ----------------------------------------
        let track = layout.progress_track;
        let tl = track.left as f32;
        let tt = track.top as f32;
        let tr = track.right as f32;
        let tb = track.bottom as f32;
        let th = track.height().max(1) as f32;
        canvas.fill_rounded_rect(tl, tt, tr, tb, th * 0.5, [255, 255, 255], 0.08);
        if fraction > 0.001 && tr > tl {
            let mut fill_r = tl + (tr - tl) * fraction;
            fill_r = fill_r.max(tl + th).min(tr);
            canvas.glow_rounded_rect(tl, tt, fill_r, tb, th * 0.5, 5.0 * s, rc, 0.28, 2.0);
            canvas.fill_rounded_rect(tl, tt, fill_r, tb, th * 0.5, rc, 0.96);
        }

        // ---- Fade-in + style opacity ----------------------------------------
        let fade = (elapsed as f32 / FADE_IN_MS as f32).clamp(0.0, 1.0);
        let eased = ease_out_cubic(fade);
        let alpha = self.style.opacity * eased;
        if alpha < 1.0 {
            canvas.scale_alpha(alpha);
        }

        present_layered(self.hwnd, canvas, layout.window_x, layout.window_y);
    }
}

// SAFETY: pure drawing into the private software canvas.
unsafe fn relayout(state: &mut ConfirmUi) {
    state.ensure_layout();
    if state.pending.is_some() && state.canvas.is_some() {
        state.render_frame();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_button(
    canvas: &mut Canvas,
    rect: ConfirmRect,
    s: f32,
    is_allow: bool,
    hovered: bool,
    pressed: bool,
    label: Option<&TextMask>,
    risk: [u8; 3],
) {
    let l = rect.left as f32;
    let t = rect.top as f32;
    let r = rect.right as f32;
    let b = rect.bottom as f32;
    let radius = 10.0 * s;
    let text_color;

    if is_allow {
        let (top_c, bot_c) = if pressed {
            ([80, 84, 214], [68, 72, 196])
        } else if hovered {
            ([132, 136, 255], [102, 106, 246])
        } else {
            ([112, 116, 255], [88, 91, 232])
        };
        if hovered || pressed {
            canvas.glow_rounded_rect(
                l,
                t,
                r,
                b,
                radius,
                8.0 * s,
                INDIGO,
                if pressed { 0.20 } else { 0.34 },
                2.0,
            );
        }
        canvas.fill_rounded_rect_v(l, t, r, b, radius, top_c, bot_c, 0.98);
        canvas.stroke_rounded_rect(l, t, r, b, radius, 1.0 * s, [255, 255, 255], 0.14);
        text_color = [255, 255, 255];
    } else {
        let (fill_top, fill_bot, border, tc, border_alpha) = if pressed {
            (
                [62, 30, 35],
                [52, 26, 30],
                mix([255, 86, 64], [255, 255, 255], 0.20),
                [255, 236, 232],
                0.85,
            )
        } else if hovered {
            (
                [78, 38, 44],
                [64, 32, 38],
                mix([255, 86, 64], [255, 255, 255], 0.20),
                [255, 238, 234],
                0.85,
            )
        } else {
            ([34, 38, 50], [28, 31, 42], [78, 86, 106], [232, 236, 246], 0.90)
        };
        if hovered {
            canvas.glow_rounded_rect(l, t, r, b, radius, 7.0 * s, risk, 0.22, 2.0);
        }
        canvas.fill_rounded_rect_v(l, t, r, b, radius, fill_top, fill_bot, 0.95);
        canvas.stroke_rounded_rect(l, t, r, b, radius, 1.2 * s, border, border_alpha);
        text_color = tc;
    }

    if let Some(mask) = label {
        let x = rect.left + (rect.width() - mask.width) / 2;
        let y = rect.top + (rect.height() - mask.height) / 2;
        canvas.composite_mask(x, y, mask, text_color, 0.98);
    }
}
