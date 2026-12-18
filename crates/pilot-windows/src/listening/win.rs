//! Windows implementation of the listening / voice assistant overlay.
//!
//! A dedicated UI thread owns one hidden, top-most, non-activating layered
//! popup (`WS_POPUP` + `WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW |
//! WS_EX_NOACTIVATE`, deliberately *without* `WS_EX_TRANSPARENT`). The pill
//! stays click-through everywhere except its round control buttons: Mute,
//! Pause/Play and Stop in the listening and paused modes, and Mute alone (in
//! the pill's right control slot) while Pilot is working (Transcribing,
//! Thinking, Acting). `WM_NCHITTEST` returns `HTCLIENT` only when the cursor
//! is over a visible button and `HTTRANSPARENT` everywhere else, and
//! `WM_MOUSEACTIVATE -> MA_NOACTIVATE` keeps focus on the user's application.
//! Every animation frame is rasterised
//! in software into a premultiplied BGRA DIB and presented with
//! `UpdateLayeredWindow(ULW_ALPHA)`; a 33 ms `SetTimer` drives the animations
//! while the overlay is visible. Button clicks are delivered to the app through
//! a `tokio::sync::mpsc::unbounded_channel` as [`ListeningAction`] values.

use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;
use std::thread::{self, JoinHandle, ThreadId};
use std::time::Instant;

use tokio::sync::mpsc as tokio_mpsc;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, KillTimer, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SetCursor, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    UnregisterClassW, CS_HREDRAW, CS_VREDRAW, GWL_EXSTYLE, GWLP_USERDATA, HTCLIENT,
    HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDC_SIZEALL, MA_NOACTIVATE, MSG,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE,
    SW_SHOWNOACTIVATE, WM_APP, WM_CAPTURECHANGED, WM_DESTROY, WM_DISPLAYCHANGE, WM_ERASEBKGND,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST,
    WM_PAINT, WM_SETCURSOR, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use super::{
    frame_phase, hit_listening_control, listening_controls, listening_layout_styled,
    listening_wants_click_through, staggered_phase, truncate_partial, waveform_bar,
    ListeningAction, ListeningControl, ListeningLayout, ListeningMode, ListeningRect,
    ListeningState, LISTENING_ACCENT_AMBER, LISTENING_ACCENT_INDIGO, LISTENING_BORDER,
    LISTENING_MUTED_TEXT, LISTENING_TEXT, LISTENING_TICK_MS,
};
use crate::display::{cursor_screen_pos, monitor_at_cursor_or_primary};
use crate::helpers::{scale_px, to_wide_nul};
use crate::overlay::{
    default_listening_style, drag_style_position, effective_overlay_scale, sanitize_overlay_style,
    OverlayDrag, OverlayDragSender, OverlayStyle, OverlayTarget,
};
use crate::render::{
    ease_out_cubic, mix, present_layered, render_line, render_wrapped, Canvas, MsgSender,
    TextAlign, TextMask, WEIGHT_REGULAR, WEIGHT_SEMIBOLD,
};

const CLASS_NAME: &str = "PilotListeningOverlayWnd";
/// Wake-up message posted by the public handle to the UI thread.
const WM_APP_WAKE: u32 = WM_APP + 11;
/// Animation timer id.
const TIMER_TICK: usize = 1;
/// `WM_MOUSELEAVE` (lives in Win32_UI_Controls in windows-sys; kept local to
/// avoid pulling in the whole Controls feature for one constant).
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Fade-in duration in milliseconds.
const FADE_IN_MS: u32 = 160;

const TAU: f32 = std::f32::consts::TAU;

enum ListeningMsg {
    Show(ListeningState),
    ShowPaused,
    Partial(String),
    Hide,
    SetMuted(bool),
    SetStyle(OverlayStyle),
    SetEditor(Option<OverlayDragSender>),
    Quit,
}

/// Drag gesture state owned by the UI thread.
#[derive(Debug, Clone, Copy)]
struct DragState {
    start_cursor: (i32, i32),
    start_centre: (f32, f32),
}

struct CachedCaption {
    mask: TextMask,
    bounds: (i32, i32, i32, i32),
}

struct ListeningUi {
    rx: Receiver<ListeningMsg>,
    hwnd: HWND,
    canvas: Option<Canvas>,
    layout: ListeningLayout,
    scale: f32,
    visible: bool,
    mode: ListeningMode,
    muted: bool,
    partial: String,
    shown_at: Instant,
    mode_at: Instant,
    title: Option<TextMask>,
    subtitle: Option<TextMask>,
    caption: Option<CachedCaption>,
    caption_dirty: bool,
    action_tx: UnboundedSender<ListeningAction>,
    hover: Option<ListeningControl>,
    pressed: Option<ListeningControl>,
    tracking_leave: bool,
    style: OverlayStyle,
    editor: Option<OverlayDragSender>,
    drag: Option<DragState>,
    /// Current WS_EX_TRANSPARENT state; true everywhere except over buttons.
    click_through: bool,
}

/// A handle to the listening overlay thread.
pub struct ListeningOverlay {
    hwnd: isize,
    tx: MsgSender<ListeningMsg>,
    actions: Mutex<Option<UnboundedReceiver<ListeningAction>>>,
    join: Option<JoinHandle<()>>,
    thread_id: ThreadId,
}

impl ListeningOverlay {
    /// Start the overlay UI thread and create the hidden layered window.
    pub fn spawn() -> Result<ListeningOverlay, String> {
        let (tx, rx) = mpsc::channel::<ListeningMsg>();
        let (action_tx, action_rx) = tokio_mpsc::unbounded_channel::<ListeningAction>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, String>>();
        let join = thread::Builder::new()
            .name("pilot-listening".to_string())
            .spawn(move || listening_thread(rx, ready_tx, action_tx))
            .map_err(|e| format!("nelze spustit vlákno listening overlay: {e}"))?;
        let hwnd = match ready_rx.recv() {
            Ok(Ok(hwnd)) => hwnd,
            Ok(Err(err)) => {
                let _ = join.join();
                return Err(err);
            }
            Err(_) => {
                let _ = join.join();
                return Err("vlákno listening overlay se neočekávaně ukončilo".to_string());
            }
        };
        let thread_id = join.thread().id();
        Ok(ListeningOverlay {
            hwnd,
            tx: MsgSender::new(tx),
            actions: Mutex::new(Some(action_rx)),
            join: Some(join),
            thread_id,
        })
    }

    /// Show the animated listening visualizer (pulsing gradient orb + bars).
    pub fn show_listening(&self) {
        self.post(ListeningMsg::Show(ListeningState::Listening));
    }

    /// Show the transcribing / shimmer state.
    pub fn show_transcribing(&self) {
        self.post(ListeningMsg::Show(ListeningState::Transcribing));
    }

    /// Show the thinking spinner state.
    pub fn show_thinking(&self) {
        self.post(ListeningMsg::Show(ListeningState::Thinking));
    }

    /// Show the acting pulse / progress state.
    pub fn show_acting(&self) {
        self.post(ListeningMsg::Show(ListeningState::Acting));
    }

    /// Show the compact paused state: title "Paused", subtitle "Click play to
    /// resume", a play/resume button instead of pause, and the partial caption
    /// cleared/hidden. Remains visible until hidden or another state is shown.
    pub fn show_paused(&self) {
        self.post(ListeningMsg::ShowPaused);
    }

    /// Set the live partial transcript shown in the caption bubble above the
    /// pill. Text is whitespace-normalised and capped to ~2 lines / 120 chars;
    /// an empty string clears the caption.
    pub fn set_partial(&self, text: &str) {
        self.post(ListeningMsg::Partial(text.to_string()));
    }

    /// Hide the overlay immediately and clear any partial transcript.
    pub fn hide(&self) {
        self.post(ListeningMsg::Hide);
    }

    /// Show or hide the muted state of the microphone button. Thread-safe;
    /// persists across mode changes and hide/show, and a visible overlay
    /// redraws immediately.
    pub fn set_muted(&self, muted: bool) {
        self.post(ListeningMsg::SetMuted(muted));
    }

    /// Returns a receiver of user actions from the overlay controls (only the
    /// first call returns `Some`).
    pub fn take_action_receiver(&self) -> Option<UnboundedReceiver<ListeningAction>> {
        self.actions.lock().unwrap_or_else(|p| p.into_inner()).take()
    }

    /// Set the overlay style (position, scale, opacity, accent). Thread-safe;
    /// a visible overlay is relaid out and re-rendered immediately.
    pub fn set_style(&self, style: OverlayStyle) {
        self.post(ListeningMsg::SetStyle(sanitize_overlay_style(style)));
    }

    /// Enable editor drag mode (the whole overlay accepts mouse drags and
    /// control buttons ignore clicks) or disable it with `None`.
    pub fn set_editor(&self, sender: Option<OverlayDragSender>) {
        self.post(ListeningMsg::SetEditor(sender));
    }

    fn post(&self, msg: ListeningMsg) {
        if self.tx.send(msg) {
            self.wake();
        }
    }

    fn wake(&self) {
        // SAFETY: `hwnd` is the overlay window owned by the UI thread; it stays
        // valid until `Drop` sends `Quit` and joins the thread. Posting to a
        // destroyed window simply fails harmlessly.
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_APP_WAKE, 0, 0);
        }
    }
}

impl Drop for ListeningOverlay {
    fn drop(&mut self) {
        let _ = self.tx.send(ListeningMsg::Quit);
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

fn listening_thread(
    rx: Receiver<ListeningMsg>,
    ready_tx: Sender<Result<isize, String>>,
    action_tx: UnboundedSender<ListeningAction>,
) {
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
    let mut state = Box::new(ListeningUi {
        rx,
        hwnd,
        canvas: None,
        layout: listening_layout_styled((0, 0, 1, 1), 1.0, default_listening_style()),
        scale: 1.0,
        visible: false,
        mode: ListeningMode::Listening,
        muted: false,
        partial: String::new(),
        shown_at: Instant::now(),
        mode_at: Instant::now(),
        title: None,
        subtitle: None,
        caption: None,
        caption_dirty: false,
        action_tx,
        hover: None,
        pressed: None,
        tracking_leave: false,
        style: default_listening_style(),
        editor: None,
        drag: None,
        click_through: true,
    });
    // SAFETY: `state` is boxed and outlives the message loop; the pointer is
    // only read from window messages on this thread.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state) as *mut ListeningUi as isize);
    }
    if ready_tx.send(Ok(hwnd as isize)).is_err() {
        // SAFETY: the spawner disappeared before receiving the handle; tear
        // down the window created on this thread.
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

// SAFETY: creates and registers the window class and creates the hidden
// layered popup on the calling UI thread; handles are released on failure.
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
                "nelze registrovat třídu listening overlay (chyba {err})"
            ));
        }
    }
    // Starts fully click-through (WS_EX_TRANSPARENT). The UI timer removes the
    // flag only while the cursor is over a visible control button, so opaque
    // pill/caption pixels never swallow clicks aimed at apps underneath
    // (WM_NCHITTEST returning HTTRANSPARENT is not reliable across processes).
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
        return Err(format!(
            "nelze vytvořit okno listening overlay (chyba {err})"
        ));
    }
    crate::helpers::exclude_window_from_capture(hwnd);
    Ok(hwnd)
}

/// Decode the signed 16-bit x/y pair packed into a mouse-message `lParam`
/// (client coordinates for `WM_MOUSEMOVE` / `WM_LBUTTON*`, screen coordinates
/// for `WM_NCHITTEST`).
fn mouse_pos(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam & 0xFFFF) as i16 as i32;
    let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

// SAFETY: `hwnd` is a valid window created on this thread; the state pointer is
// either null or the live `ListeningUi` box owned by `listening_thread`.
unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ListeningUi;
    match msg {
        WM_APP_WAKE => {
            if !state.is_null() {
                process_messages(&mut *state);
            }
            0
        }
        WM_TIMER if wparam == TIMER_TICK => {
            if !state.is_null() && (*state).visible {
                (*state).poll_pointer();
                (*state).render_frame();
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
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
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
                if (*state).hover.is_some() {
                    // SAFETY: IDC_HAND is a shared system cursor.
                    SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                    return 1;
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        // Normally only the visible control buttons (Mute in every mode, plus
        // Pause/Stop in the listening/paused modes) grab the mouse; the pill
        // body, glow margins and caption bubble stay click-through. In editor
        // mode the whole overlay accepts drags.
        WM_NCHITTEST => {
            if !state.is_null() && (*state).visible {
                if (*state).editor.is_some() {
                    return HTCLIENT as LRESULT;
                }
                let (screen_x, screen_y) = mouse_pos(lparam);
                let lx = screen_x - (*state).layout.window_x;
                let ly = screen_y - (*state).layout.window_y;
                if hit_listening_control(&(*state).layout, (*state).scale, (*state).mode, lx, ly)
                    .is_some()
                {
                    return HTCLIENT as LRESULT;
                }
            }
            HTTRANSPARENT as LRESULT
        }
        // Clicking must never activate the overlay or steal focus.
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
            if !state.is_null() && (*state).visible {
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
unsafe fn process_messages(state: &mut ListeningUi) {
    let messages: Vec<ListeningMsg> = state.rx.try_iter().collect();
    for msg in messages {
        match msg {
            ListeningMsg::Quit => {
                state.end_drag(false);
                KillTimer(state.hwnd, TIMER_TICK);
                DestroyWindow(state.hwnd);
                break;
            }
            ListeningMsg::Hide => state.hide_now(),
            ListeningMsg::Partial(text) => state.set_partial_now(&text),
            ListeningMsg::Show(mode) => state.show_mode(mode.into()),
            ListeningMsg::ShowPaused => state.show_mode(ListeningMode::Paused),
            ListeningMsg::SetMuted(muted) => state.set_muted_now(muted),
            ListeningMsg::SetStyle(style) => state.set_style(style),
            ListeningMsg::SetEditor(sender) => state.set_editor(sender),
        }
    }
}

impl ListeningUi {
    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn ensure_layout(&mut self) {
        let (work, dpi_scale) = monitor_at_cursor_or_primary();
        let layout = listening_layout_styled(work, dpi_scale, self.style);
        let scale = effective_overlay_scale(dpi_scale, self.style.scale);
        let recreate = match self.canvas.as_ref() {
            Some(canvas) => {
                canvas.width() != layout.window_width || canvas.height() != layout.window_height
            }
            None => true,
        };
        if (self.scale - scale).abs() > f32::EPSILON || recreate {
            self.scale = scale;
            self.title = None;
            self.subtitle = None;
            self.caption_dirty = true;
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
    unsafe fn set_muted_now(&mut self, muted: bool) {
        if self.muted != muted {
            self.muted = muted;
            if self.visible {
                self.render_frame();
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
            self.hover = None;
            self.tracking_leave = false;
            if self.pressed.take().is_some() {
                self.release_capture();
            }
        }
        if self.visible {
            self.poll_pointer();
            self.render_frame();
        }
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn set_click_through(&mut self, click_through: bool) {
        if self.click_through == click_through {
            return;
        }
        let ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
        let flag = WS_EX_TRANSPARENT as isize;
        let has_flag = (ex & flag) != 0;
        if has_flag != click_through {
            let new_ex = if click_through { ex | flag } else { ex & !flag };
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, new_ex);
            SetWindowPos(
                self.hwnd,
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        self.click_through = click_through;
    }

    /// Poll the cursor position (mouse messages do not arrive while the window
    /// is WS_EX_TRANSPARENT) and toggle click-through: only visible control
    /// buttons accept the mouse; the pill body, caption and margins stay
    /// transparent to clicks for user apps underneath.
    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn poll_pointer(&mut self) {
        if !self.visible {
            return;
        }
        let cursor = cursor_screen_pos();
        let click_through = listening_wants_click_through(
            self.visible,
            self.editor.is_some(),
            self.pressed.is_some(),
            cursor,
            &self.layout,
            self.scale,
            self.mode,
        );
        self.set_click_through(click_through);
        if self.editor.is_some() {
            return;
        }
        if self.pressed.is_some() {
            return;
        }
        let hit = if click_through {
            None
        } else {
            cursor.and_then(|(sx, sy)| {
                self.hit_test(sx - self.layout.window_x, sy - self.layout.window_y)
            })
        };
        if self.hover != hit {
            self.hover = hit;
            self.tracking_leave = false;
        }
    }

    fn ensure_masks(&mut self) {
        // The listening/paused modes reserve the right side of the pill for
        // three round buttons (Mute, Pause/Play, Stop) plus the waveform bars
        // between the text and the leftmost button, so the title/subtitle
        // block is capped at 170 logical px. The working modes only show the
        // mute button in the stop slot, leaving room for 250 logical px.
        let (logical_max, right_reserved) = if self.mode.has_controls() {
            (170, 136)
        } else {
            (250, 50)
        };
        let available = (self.layout.pill_width
            - scale_px(100, self.scale)
            - scale_px(right_reserved, self.scale))
        .max(scale_px(80, self.scale));
        let max_width = scale_px(logical_max, self.scale).min(available);
        if self.title.is_none() {
            self.title = render_line(
                self.mode.label(),
                scale_px(20, self.scale),
                WEIGHT_SEMIBOLD,
                max_width,
                TextAlign::Left,
            );
        }
        if self.subtitle.is_none() {
            self.subtitle = render_line(
                self.mode.subtitle(),
                scale_px(13, self.scale),
                WEIGHT_REGULAR,
                max_width,
                TextAlign::Left,
            );
        }
        if self.caption_dirty {
            self.caption = build_caption(&self.partial, self.scale);
            self.caption_dirty = false;
        }
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn show_mode(&mut self, mode: ListeningMode) {
        self.ensure_layout();
        if self.canvas.is_none() {
            return;
        }
        self.mode = mode;
        self.title = None;
        self.subtitle = None;
        self.mode_at = Instant::now();
        if mode == ListeningMode::Paused {
            // The paused state is compact: no partial transcript caption.
            self.partial.clear();
            self.caption = None;
            self.caption_dirty = false;
        }
        self.hover = None;
        self.tracking_leave = false;
        if self.pressed.take().is_some() {
            self.release_capture();
        }
        if !self.visible {
            self.visible = true;
            self.shown_at = Instant::now();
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
            SetTimer(self.hwnd, TIMER_TICK, LISTENING_TICK_MS, None);
        }
        self.poll_pointer();
        self.render_frame();
    }

    fn set_partial_now(&mut self, text: &str) {
        if self.mode == ListeningMode::Paused {
            // The partial caption stays cleared and hidden while paused.
            let had_caption = self.caption.is_some() || !self.partial.is_empty();
            self.partial.clear();
            self.caption = None;
            self.caption_dirty = false;
            if self.visible && had_caption {
                // SAFETY: `self.hwnd` is owned by the current (UI) thread.
                unsafe {
                    self.render_frame();
                }
            }
            return;
        }
        self.partial = truncate_partial(text);
        self.caption_dirty = true;
        if self.visible {
            // SAFETY: `self.hwnd` is owned by the current (UI) thread.
            unsafe {
                self.render_frame();
            }
        }
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn hide_now(&mut self) {
        self.end_drag(true);
        KillTimer(self.hwnd, TIMER_TICK);
        self.hover = None;
        self.tracking_leave = false;
        if self.pressed.take().is_some() {
            self.release_capture();
        }
        if self.visible {
            self.visible = false;
            ShowWindow(self.hwnd, SW_HIDE);
        }
        self.set_click_through(true);
        self.partial.clear();
        self.caption = None;
        self.caption_dirty = false;
    }

    fn release_capture(&self) {
        // SAFETY: only releases mouse capture held by this window.
        unsafe {
            if GetCapture() == self.hwnd {
                ReleaseCapture();
            }
        }
    }

    fn hit_test(&self, x: i32, y: i32) -> Option<ListeningControl> {
        if !self.visible {
            return None;
        }
        hit_listening_control(&self.layout, self.scale, self.mode, x, y)
    }

    fn send_drag_done(&self) {
        if let Some(tx) = self.editor.as_ref() {
            let _ = tx.send(OverlayDrag {
                target: OverlayTarget::Listening,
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
        self.release_capture();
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
            layout.window_x as f32
                + layout.pill_left as f32
                + layout.pill_width as f32 * 0.5,
            layout.window_y as f32
                + layout.pill_top as f32
                + layout.pill_height as f32 * 0.5,
        );
        self.pressed = None;
        self.hover = None;
        self.tracking_leave = false;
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
                    target: OverlayTarget::Listening,
                    x: nx,
                    y: ny,
                    done: false,
                });
            }
        }
    }

    // SAFETY: called from the UI thread for a live window.
    unsafe fn on_mouse_move(&mut self, (x, y): (i32, i32)) {
        if !self.visible {
            return;
        }
        if self.editor.is_some() {
            self.update_drag();
            return;
        }
        let hit = self.hit_test(x, y);
        let changed = self.hover != hit;
        self.hover = hit;
        if !self.tracking_leave {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            if TrackMouseEvent(&mut tme) != 0 {
                self.tracking_leave = true;
            }
        }
        if changed {
            self.render_frame();
        }
    }

    // SAFETY: called from the UI thread for a live window.
    unsafe fn on_mouse_leave(&mut self) {
        self.tracking_leave = false;
        if self.editor.is_some() {
            return;
        }
        if self.hover.take().is_some() && self.visible {
            self.render_frame();
        }
    }

    // SAFETY: called from the UI thread for a live window.
    unsafe fn on_mouse_down(&mut self, (x, y): (i32, i32)) {
        if !self.visible {
            return;
        }
        if self.editor.is_some() {
            // Editor mode: any mouse-down simply starts a drag; control
            // buttons never receive clicks.
            self.start_drag();
            return;
        }
        let Some(control) = self.hit_test(x, y) else {
            return;
        };
        self.pressed = Some(control);
        self.hover = Some(control);
        SetCapture(self.hwnd);
        self.render_frame();
    }

    // SAFETY: called from the UI thread for a live window.
    unsafe fn on_mouse_up(&mut self, (x, y): (i32, i32)) {
        if self.drag.is_some() || self.editor.is_some() {
            self.end_drag(true);
            return;
        }
        let hit = self.hit_test(x, y);
        let pressed = self.pressed.take();
        self.release_capture();
        self.hover = hit;
        if let (Some(pressed), Some(released)) = (pressed, hit) {
            if pressed == released {
                let _ = self.action_tx.send(pressed.action());
            }
        }
        if self.visible {
            self.render_frame();
        }
    }

    // SAFETY: called from the UI thread for a live window.
    unsafe fn on_capture_lost(&mut self) {
        if self.drag.take().is_some() {
            self.send_drag_done();
            return;
        }
        if self.pressed.take().is_some() && self.visible {
            self.render_frame();
        }
    }

    // SAFETY: `self.hwnd` is a live layered window owned by the current thread.
    unsafe fn render_frame(&mut self) {
        self.ensure_masks();
        let Some(canvas) = self.canvas.as_mut() else {
            return;
        };
        canvas.clear();

        let s = self.scale;
        let layout = self.layout;
        let l = layout.pill_left as f32;
        let t = layout.pill_top as f32;
        let w = layout.pill_width as f32;
        let h = layout.pill_height as f32;
        let r = l + w;
        let b = t + h;
        let radius = h * 0.5;

        let elapsed_ms = self.mode_at.elapsed().as_millis() as u64;
        let palette = ListeningPalette::from_style(self.style);
        let accent = palette.mode_accent(self.mode);
        let breathe = 0.5 - 0.5 * (frame_phase(elapsed_ms, 1800) * TAU).cos();
        let breathe_amp = if self.mode == ListeningMode::Paused {
            0.35
        } else {
            1.0
        };
        let controls = listening_controls(&layout, s, self.mode);
        // Leftmost control button: Mute in every mode, so waveform bars,
        // dots and the acting progress stay left of it.
        let controls_left = controls
            .first()
            .map(|(_, rect)| rect.left as f32)
            .unwrap_or(r);

        // Soft drop shadow + accent glow behind the glass pill.
        canvas.glow_rounded_rect(l, t, r, b, radius, 22.0 * s, [0, 0, 0], 0.42, 2.0);
        canvas.glow_rounded_rect(
            l,
            t,
            r,
            b,
            radius,
            26.0 * s,
            accent,
            0.20 + 0.10 * breathe * breathe_amp,
            2.0,
        );

        // Dark glass surface with a subtle vertical gradient and hairline border.
        canvas.fill_rounded_rect_v(
            l,
            t,
            r,
            b,
            radius,
            [26, 29, 39],
            [15, 17, 24],
            238.0 / 255.0,
        );
        canvas.stroke_rounded_rect(
            l + 0.8 * s,
            t + 0.8 * s,
            r - 0.8 * s,
            b - 0.8 * s,
            radius - 0.8 * s,
            1.2 * s,
            [255, 255, 255],
            0.06,
        );
        canvas.stroke_rounded_rect(l, t, r, b, radius, 1.3 * s, LISTENING_BORDER, 0.92);

        let iy = t + h * 0.5;
        let ix = l + 56.0 * s;
        match self.mode {
            ListeningMode::Listening => {
                let phase = frame_phase(elapsed_ms, 900);
                draw_listening_icon(canvas, ix, iy, s, phase, &palette);
                // Keep the waveform between the text block and the leftmost
                // control (Mute when all three buttons are visible).
                if let Some((_, first)) = controls.first() {
                    draw_listening_bars(canvas, first.left as f32 - 14.0 * s, iy, s, phase, &palette);
                }
            }
            ListeningMode::Paused => {
                draw_paused_icon(canvas, ix, iy, s, &palette);
            }
            ListeningMode::Transcribing => {
                let phase = frame_phase(elapsed_ms, 1200);
                draw_transcribing_icon(canvas, ix, iy, s, phase, &palette);
                draw_dots(canvas, controls_left - 20.0 * s, iy, s, phase, true, &palette);
            }
            ListeningMode::Thinking => {
                let phase = frame_phase(elapsed_ms, 1100);
                draw_thinking_icon(canvas, ix, iy, s, phase, &palette);
                draw_dots(canvas, controls_left - 20.0 * s, iy, s, phase, false, &palette);
            }
            ListeningMode::Acting => {
                let phase = frame_phase(elapsed_ms, 900);
                let fast = frame_phase(elapsed_ms, 700);
                draw_acting_icon(canvas, ix, iy, s, phase, fast, &palette);
                draw_acting_progress(canvas, controls_left - 16.0 * s, iy, s, fast, &palette);
            }
        }

        // Title + subtitle block beside the icon; `ensure_masks` caps the mask
        // width so the text stays clear of the control buttons (three in the
        // listening/paused modes, only Mute in the working modes).
        if let (Some(title), Some(subtitle)) = (self.title.as_ref(), self.subtitle.as_ref()) {
            let gap = 2.0 * s;
            let total = title.height as f32 + gap + subtitle.height as f32;
            let top = iy - total * 0.5;
            let text_x = (l + 100.0 * s).round() as i32;
            canvas.composite_mask(text_x, top.round() as i32, title, LISTENING_TEXT, 0.97);
            canvas.composite_mask(
                text_x,
                (top + title.height as f32 + gap).round() as i32,
                subtitle,
                LISTENING_MUTED_TEXT,
                0.88,
            );
        }

        // Round ghost control buttons on the right of the pill.
        for (control, rect) in controls {
            let hovered = self.hover == Some(control);
            let pressed = hovered && self.pressed == Some(control);
            draw_control_button(
                canvas,
                rect,
                control,
                self.mode,
                s,
                hovered,
                pressed,
                self.muted,
            );
        }

        // Caption bubble with the live partial transcript above the pill.
        if let Some(cap) = self.caption.as_ref() {
            let (bx0, by0, bx1, by1) = cap.bounds;
            let text_w = (bx1 - bx0).max(1);
            let text_h = (by1 - by0).max(1);
            let pad_h = scale_px(18, s);
            let pad_v = scale_px(9, s);
            let bubble_w = (text_w + 2 * pad_h).min(layout.pill_width);
            let bubble_h = text_h + 2 * pad_v;
            let cx = layout.window_width as f32 * 0.5;
            let bl = cx - bubble_w as f32 * 0.5;
            let br = cx + bubble_w as f32 * 0.5;
            let bb = layout.caption_bottom as f32;
            let bt = bb - bubble_h as f32;
            let b_radius = (bubble_h as f32 * 0.32).clamp(10.0 * s, 18.0 * s);
            canvas.glow_rounded_rect(bl, bt, br, bb, b_radius, 14.0 * s, [0, 0, 0], 0.32, 2.0);
            canvas.fill_rounded_rect_v(
                bl,
                bt,
                br,
                bb,
                b_radius,
                [27, 30, 41],
                [19, 21, 30],
                0.90,
            );
            canvas.stroke_rounded_rect(bl, bt, br, bb, b_radius, 1.2 * s, LISTENING_BORDER, 0.85);
            let tx = (bl + (bubble_w - text_w) as f32 * 0.5).round() as i32 - bx0;
            let ty = (bt + (bubble_h - text_h) as f32 * 0.5).round() as i32 - by0;
            canvas.composite_mask(tx, ty, &cap.mask, LISTENING_TEXT, 0.96);
        }

        // Short fade-in so the overlay appears smoothly; the style opacity
        // multiplies the eased fade alpha.
        let fade = (self.shown_at.elapsed().as_millis() as f32 / FADE_IN_MS as f32).clamp(0.0, 1.0);
        let eased = ease_out_cubic(fade);
        let alpha = self.style.opacity * eased;
        if alpha < 1.0 {
            canvas.scale_alpha(alpha);
        }

        present_layered(self.hwnd, canvas, layout.window_x, layout.window_y);
    }
}

fn build_caption(text: &str, scale: f32) -> Option<CachedCaption> {
    if text.is_empty() {
        return None;
    }
    let font_px = scale_px(15, scale);
    let max_w = scale_px(410, scale);
    let mask = render_wrapped(text, font_px, WEIGHT_REGULAR, max_w, 2, TextAlign::Center)?;
    let bounds = mask.tight_bounds()?;
    Some(CachedCaption { mask, bounds })
}

// SAFETY: pure drawing into the private software canvas.
unsafe fn relayout(state: &mut ListeningUi) {
    state.ensure_layout();
    if state.visible && state.canvas.is_some() {
        state.render_frame();
    }
}

/// Accent palette of the listening overlay. With default styling it is the
/// amber/indigo pair; with a custom accent override the custom colour becomes
/// primary and secondary is derived from it (mixed with indigo 35 %).
#[derive(Debug, Clone, Copy)]
struct ListeningPalette {
    primary: [u8; 3],
    secondary: [u8; 3],
    custom: bool,
}

impl ListeningPalette {
    fn from_style(style: OverlayStyle) -> Self {
        match style.accent {
            Some(c) => Self {
                primary: c,
                secondary: mix(c, LISTENING_ACCENT_INDIGO, 0.35),
                custom: true,
            },
            None => Self {
                primary: LISTENING_ACCENT_AMBER,
                secondary: LISTENING_ACCENT_INDIGO,
                custom: false,
            },
        }
    }

    fn mode_accent(&self, mode: ListeningMode) -> [u8; 3] {
        if self.custom || mode == ListeningMode::Acting {
            self.primary
        } else {
            self.secondary
        }
    }

    fn orb_hi(&self) -> [u8; 3] {
        if self.custom {
            mix(self.primary, [255, 255, 255], 0.42)
        } else {
            [255, 222, 150]
        }
    }

    fn orb_lo(&self) -> [u8; 3] {
        if self.custom {
            self.primary
        } else {
            [244, 146, 24]
        }
    }

    fn acting_hi(&self) -> [u8; 3] {
        if self.custom {
            mix(self.primary, [255, 255, 255], 0.42)
        } else {
            [255, 224, 150]
        }
    }

    fn acting_lo(&self) -> [u8; 3] {
        if self.custom {
            self.primary
        } else {
            [245, 142, 20]
        }
    }
}

fn draw_listening_icon(
    canvas: &mut Canvas,
    ix: f32,
    iy: f32,
    s: f32,
    phase: f32,
    palette: &ListeningPalette,
) {
    let pulse = 0.5 + 0.5 * (phase * TAU).sin();
    canvas.radial_glow(ix, iy, 42.0 * s, palette.primary, 0.20 + 0.12 * pulse, 2.0);
    for k in 0..2 {
        let p = (phase + k as f32 * 0.5).rem_euclid(1.0);
        let radius = (17.0 + 15.0 * p) * s;
        let alpha = (1.0 - p) * 0.55;
        let color = mix(palette.primary, palette.secondary, p);
        canvas.ring_circle(ix, iy, radius, 1.4 * s, color, alpha);
    }
    let core = (16.5 + 1.5 * pulse) * s;
    canvas.ring_circle(ix, iy, core + 2.0 * s, 1.2 * s, palette.secondary, 0.6);
    canvas.fill_circle_gradient(ix, iy, core, palette.orb_hi(), palette.orb_lo(), 1.0);
    canvas.fill_circle(ix - 5.0 * s, iy - 5.0 * s, 4.0 * s, [255, 255, 255], 0.32);
}

/// Waveform bars right-aligned so their right edge sits at `right_x`.
fn draw_listening_bars(
    canvas: &mut Canvas,
    right_x: f32,
    cy: f32,
    s: f32,
    phase: f32,
    palette: &ListeningPalette,
) {
    let bar_count = 5usize;
    let bar_w = 5.5 * s;
    let gap = 6.5 * s;
    let total = bar_count as f32 * bar_w + (bar_count - 1) as f32 * gap;
    let start_x = right_x - total;
    let max_h = 44.0 * s;
    let min_h = 8.0 * s;
    for i in 0..bar_count {
        let level = waveform_bar(i, bar_count, phase, 1.0);
        let shaped = level.powf(0.75);
        let bh = min_h + (max_h - min_h) * shaped;
        let x = start_x + i as f32 * (bar_w + gap);
        let color = mix(
            palette.primary,
            palette.secondary,
            i as f32 / (bar_count - 1) as f32,
        );
        canvas.fill_rounded_rect(
            x - 1.5 * s,
            cy - bh * 0.5 - 1.5 * s,
            x + bar_w + 1.5 * s,
            cy + bh * 0.5 + 1.5 * s,
            bar_w * 0.5 + 1.5 * s,
            color,
            0.14,
        );
        canvas.fill_rounded_rect(
            x,
            cy - bh * 0.5,
            x + bar_w,
            cy + bh * 0.5,
            bar_w * 0.5,
            color,
            0.96,
        );
    }
}

fn draw_transcribing_icon(
    canvas: &mut Canvas,
    ix: f32,
    iy: f32,
    s: f32,
    phase: f32,
    palette: &ListeningPalette,
) {
    let line_h = 4.5 * s;
    let gap = 5.5 * s;
    let total = 3.0 * line_h + 2.0 * gap;
    let top = iy - total * 0.5;
    let x0 = ix - 17.0 * s;
    let max_w = 34.0 * s;
    for i in 0..3 {
        let sp = staggered_phase(phase, i, 3);
        let wave = 0.5 - 0.5 * (sp * TAU).cos();
        let y0 = top + i as f32 * (line_h + gap);
        let color = mix(palette.secondary, palette.primary, wave);
        canvas.fill_rounded_rect(
            x0,
            y0,
            x0 + max_w,
            y0 + line_h,
            line_h * 0.5,
            [255, 255, 255],
            0.08,
        );
        let fill_w = (max_w * (0.45 + 0.45 * wave)).max(line_h);
        canvas.fill_rounded_rect(
            x0,
            y0,
            x0 + fill_w,
            y0 + line_h,
            line_h * 0.5,
            color,
            0.55 + 0.42 * wave,
        );
    }
}

fn draw_thinking_icon(
    canvas: &mut Canvas,
    ix: f32,
    iy: f32,
    s: f32,
    phase: f32,
    palette: &ListeningPalette,
) {
    let pulse = 0.5 + 0.5 * (phase * TAU).sin();
    canvas.radial_glow(ix, iy, 36.0 * s, palette.secondary, 0.16 + 0.08 * pulse, 2.0);
    let radius = 19.0 * s;
    canvas.ring_circle(ix, iy, radius, 2.6 * s, palette.secondary, 0.18);
    let start = phase * TAU;
    canvas.arc(ix, iy, radius, 2.6 * s, start, 1.9, palette.secondary, 0.95);
    canvas.arc(
        ix,
        iy,
        radius,
        2.6 * s,
        start + 1.9,
        0.8,
        palette.primary,
        0.95,
    );
    canvas.arc(
        ix,
        iy,
        12.5 * s,
        1.2 * s,
        -start * 1.5,
        1.3,
        mix(palette.secondary, palette.primary, 0.5),
        0.55,
    );
    canvas.fill_circle(ix, iy, (3.2 + 0.8 * pulse) * s, LISTENING_TEXT, 0.9);
}

/// Three animated dots right-aligned so the last dot's centre sits at `right_x`.
fn draw_dots(
    canvas: &mut Canvas,
    right_x: f32,
    cy: f32,
    s: f32,
    phase: f32,
    bounce: bool,
    palette: &ListeningPalette,
) {
    let spacing = 12.0 * s;
    let start_x = right_x - 2.0 * spacing;
    for i in 0..3 {
        let sp = staggered_phase(phase, i, 3);
        let wave = if bounce {
            0.5 - 0.5 * (sp * TAU).cos()
        } else {
            0.5 + 0.5 * (sp * TAU).sin()
        };
        let cx = start_x + i as f32 * spacing;
        let dy = if bounce { -5.0 * s * wave } else { 0.0 };
        let color = mix(palette.secondary, palette.primary, wave * 0.85);
        canvas.radial_glow(cx, cy + dy, 10.0 * s, color, 0.08 + 0.22 * wave, 2.0);
        let radius = if bounce {
            (3.0 + 0.9 * wave) * s
        } else {
            3.4 * s
        };
        canvas.fill_circle(cx, cy + dy, radius, color, 0.45 + 0.5 * wave);
    }
}

fn draw_acting_icon(
    canvas: &mut Canvas,
    ix: f32,
    iy: f32,
    s: f32,
    phase: f32,
    fast: f32,
    palette: &ListeningPalette,
) {
    let pulse = 0.5 + 0.5 * (phase * TAU).sin();
    canvas.radial_glow(ix, iy, 42.0 * s, palette.primary, 0.22 + 0.12 * pulse, 2.0);
    for k in 0..2 {
        let p = (fast + k as f32 * 0.5).rem_euclid(1.0);
        let radius = (15.0 + 16.0 * p) * s;
        canvas.ring_circle(ix, iy, radius, 1.5 * s, palette.primary, (1.0 - p) * 0.6);
    }
    let core = (14.5 + 1.5 * pulse) * s;
    canvas.fill_circle_gradient(ix, iy, core, palette.acting_hi(), palette.acting_lo(), 1.0);
    canvas.fill_circle(ix - 4.5 * s, iy - 4.5 * s, 3.5 * s, [255, 255, 255], 0.34);
}

/// Animated acting progress track right-aligned so its right edge sits at
/// `right_x` (left of the mute button).
fn draw_acting_progress(
    canvas: &mut Canvas,
    right_x: f32,
    cy: f32,
    s: f32,
    fast: f32,
    palette: &ListeningPalette,
) {
    let track_w = 62.0 * s;
    let track_h = 4.5 * s;
    let track_x = right_x - track_w;
    let track_y = cy - track_h * 0.5;
    canvas.fill_rounded_rect(
        track_x,
        track_y,
        track_x + track_w,
        track_y + track_h,
        track_h * 0.5,
        [255, 255, 255],
        0.10,
    );
    let seg_w = 28.0 * s;
    let seg_x = track_x + fast * (track_w - seg_w);
    canvas.radial_glow(seg_x + seg_w * 0.5, cy, 22.0 * s, palette.primary, 0.22, 2.0);
    canvas.fill_rounded_rect(
        seg_x,
        track_y,
        seg_x + seg_w,
        track_y + track_h,
        track_h * 0.5,
        palette.primary,
        0.96,
    );
}

// ---------------------------------------------------------------------------
// Paused-state icon and pill control buttons
// ---------------------------------------------------------------------------

/// Calm paused indicator on the left of the pill: a dim indigo orb containing
/// two pause bars, in place of the animated listening orb.
fn draw_paused_icon(
    canvas: &mut Canvas,
    ix: f32,
    iy: f32,
    s: f32,
    palette: &ListeningPalette,
) {
    canvas.radial_glow(ix, iy, 38.0 * s, palette.secondary, 0.16, 2.0);
    let radius = 17.0 * s;
    canvas.ring_circle(ix, iy, radius, 2.0 * s, palette.secondary, 0.55);
    canvas.fill_circle(ix, iy, 12.5 * s, palette.secondary, 0.20);
    let bar_w = 4.4 * s;
    let bar_h = 13.0 * s;
    let gap = 4.0 * s;
    let total = 2.0 * bar_w + gap;
    let left = ix - total * 0.5;
    let top = iy - bar_h * 0.5;
    let color = mix(palette.secondary, palette.primary, 0.35);
    canvas.fill_rounded_rect(
        left,
        top,
        left + bar_w,
        top + bar_h,
        bar_w * 0.5,
        color,
        0.95,
    );
    canvas.fill_rounded_rect(
        left + bar_w + gap,
        top,
        left + total,
        top + bar_h,
        bar_w * 0.5,
        color,
        0.95,
    );
}

/// A round ghost button with hover/pressed highlight and a mute, pause, play
/// or stop glyph. An active (muted) microphone button uses the amber warning
/// accent for its fill, ring and slashed microphone glyph.
#[allow(clippy::too_many_arguments)]
fn draw_control_button(
    canvas: &mut Canvas,
    rect: ListeningRect,
    control: ListeningControl,
    mode: ListeningMode,
    s: f32,
    hovered: bool,
    pressed: bool,
    muted: bool,
) {
    let left = rect.left as f32;
    let top = rect.top as f32;
    let right = rect.right as f32;
    let bottom = rect.bottom as f32;
    let cx = (left + right) * 0.5;
    let cy = (top + bottom) * 0.5;
    let radius = (right - left) * 0.5;
    let stop_danger = control == ListeningControl::Stop && (hovered || pressed);
    let mute_active = control == ListeningControl::Mute && muted;
    let (fill_color, fill_alpha, ring_color, ring_alpha) = if stop_danger {
        (
            [255, 86, 64],
            if pressed { 0.26 } else { 0.18 },
            [255, 130, 118],
            0.42,
        )
    } else if mute_active {
        (
            LISTENING_ACCENT_AMBER,
            if pressed { 0.34 } else if hovered { 0.26 } else { 0.18 },
            LISTENING_ACCENT_AMBER,
            if hovered || pressed { 0.88 } else { 0.62 },
        )
    } else if pressed {
        ([255, 255, 255], 0.20, [255, 255, 255], 0.30)
    } else if hovered {
        ([255, 255, 255], 0.14, [255, 255, 255], 0.24)
    } else {
        ([255, 255, 255], 0.065, [255, 255, 255], 0.10)
    };
    canvas.fill_circle(cx, cy, radius, fill_color, fill_alpha);
    canvas.stroke_rounded_rect(
        left + 0.5 * s,
        top + 0.5 * s,
        right - 0.5 * s,
        bottom - 0.5 * s,
        radius - 0.5 * s,
        1.0 * s,
        ring_color,
        ring_alpha,
    );

    let icon_alpha = if hovered || pressed { 1.0 } else { 0.92 };
    let icon_color = if mute_active {
        mix(
            LISTENING_ACCENT_AMBER,
            [255, 255, 255],
            if hovered || pressed { 0.35 } else { 0.18 },
        )
    } else if stop_danger {
        [255, 176, 166]
    } else if hovered || pressed {
        [255, 255, 255]
    } else {
        [236, 239, 247]
    };
    match (control, mode) {
        (ListeningControl::Mute, _) => {
            draw_mic_icon(canvas, cx, cy, s, icon_color, icon_alpha, muted);
        }
        (ListeningControl::TogglePause, ListeningMode::Paused) => {
            draw_play_icon(canvas, cx, cy, s, icon_color, icon_alpha);
        }
        (ListeningControl::TogglePause, _) => {
            draw_pause_icon(canvas, cx, cy, s, icon_color, icon_alpha);
        }
        (ListeningControl::Stop, _) => {
            draw_stop_icon(canvas, cx, cy, s, icon_color, icon_alpha);
        }
    }
}

/// Microphone glyph: a rounded capsule body inside a U-shaped cradle with a
/// stem and base bar. When `muted`, a diagonal slash crosses the glyph.
fn draw_mic_icon(
    canvas: &mut Canvas,
    cx: f32,
    cy: f32,
    s: f32,
    color: [u8; 3],
    alpha: f32,
    muted: bool,
) {
    // Capsule body.
    let body_half_w = 3.4 * s;
    canvas.fill_rounded_rect(
        cx - body_half_w,
        cy - 10.4 * s,
        cx + body_half_w,
        cy + 2.2 * s,
        body_half_w,
        color,
        alpha,
    );
    // U-shaped cradle around the lower half of the capsule (angles run
    // clockwise on screen: 0 = right, PI/2 = down, PI = left).
    canvas.arc(
        cx,
        cy - 2.4 * s,
        8.6 * s,
        1.35 * s,
        0.0,
        std::f32::consts::PI,
        color,
        alpha * 0.95,
    );
    // Stem and base bar.
    canvas.fill_rounded_rect(
        cx - 1.05 * s,
        cy + 5.8 * s,
        cx + 1.05 * s,
        cy + 10.4 * s,
        1.05 * s,
        color,
        alpha * 0.95,
    );
    canvas.fill_rounded_rect(
        cx - 4.8 * s,
        cy + 9.0 * s,
        cx + 4.8 * s,
        cy + 11.2 * s,
        1.1 * s,
        color,
        alpha * 0.95,
    );
    if muted {
        // Diagonal slash from top-left to bottom-right across the glyph.
        draw_line_segment(
            canvas,
            cx - 8.6 * s,
            cy - 9.4 * s,
            cx + 8.6 * s,
            cy + 9.4 * s,
            2.1 * s,
            color,
            alpha,
        );
    }
}

/// Blend an anti-aliased finite line segment (a capsule of `thickness`) into
/// the software canvas, keeping the alpha channel premultiplied-correct.
#[allow(clippy::too_many_arguments)]
fn draw_line_segment(
    canvas: &mut Canvas,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    color: [u8; 3],
    alpha: f32,
) {
    let half = thickness * 0.5;
    if !(half > 0.0) || alpha <= 0.0 {
        return;
    }
    let vx = x1 - x0;
    let vy = y1 - y0;
    let len2 = vx * vx + vy * vy;
    if len2 < 1e-6 {
        canvas.fill_circle(x0, y0, half, color, alpha);
        return;
    }
    let min_x = ((x0.min(x1) - half - 1.0).floor() as i32).max(0);
    let min_y = ((y0.min(y1) - half - 1.0).floor() as i32).max(0);
    let max_x = ((x0.max(x1) + half + 1.0).ceil() as i32).min(canvas.width());
    let max_y = ((y0.max(y1) + half + 1.0).ceil() as i32).min(canvas.height());
    for y in min_y..max_y {
        for x in min_x..max_x {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let t = (((px - x0) * vx + (py - y0) * vy) / len2).clamp(0.0, 1.0);
            let dx = px - (x0 + vx * t);
            let dy = py - (y0 + vy * t);
            let d = (dx * dx + dy * dy).sqrt();
            let cov = (half - d + 0.5).clamp(0.0, 1.0);
            if cov > 0.0 {
                canvas.blend(x, y, color, alpha * cov);
            }
        }
    }
}

fn draw_pause_icon(canvas: &mut Canvas, cx: f32, cy: f32, s: f32, color: [u8; 3], alpha: f32) {
    let bar_w = 4.6 * s;
    let bar_h = 15.0 * s;
    let gap = 4.4 * s;
    let total = 2.0 * bar_w + gap;
    let left = cx - total * 0.5;
    let top = cy - bar_h * 0.5;
    let radius = bar_w * 0.5;
    canvas.fill_rounded_rect(
        left,
        top,
        left + bar_w,
        top + bar_h,
        radius,
        color,
        alpha,
    );
    canvas.fill_rounded_rect(
        left + bar_w + gap,
        top,
        left + total,
        top + bar_h,
        radius,
        color,
        alpha,
    );
}

fn draw_play_icon(canvas: &mut Canvas, cx: f32, cy: f32, s: f32, color: [u8; 3], alpha: f32) {
    // Shifted slightly right of the geometric centre for optical balance.
    let left = cx - 3.6 * s;
    let right = cx + 7.4 * s;
    let half_h = 6.8 * s;
    fill_triangle(
        canvas,
        (left, cy - half_h),
        (left, cy + half_h),
        (right, cy),
        color,
        alpha,
    );
}

fn draw_stop_icon(canvas: &mut Canvas, cx: f32, cy: f32, s: f32, color: [u8; 3], alpha: f32) {
    let half = 5.8 * s;
    canvas.fill_rounded_rect(
        cx - half,
        cy - half,
        cx + half,
        cy + half,
        2.7 * s,
        color,
        alpha,
    );
}

/// Fill an anti-aliased triangle into the software canvas using signed edge
/// distances, so the alpha channel stays premultiplied-correct.
fn fill_triangle(
    canvas: &mut Canvas,
    a: (f32, f32),
    b: (f32, f32),
    c: (f32, f32),
    color: [u8; 3],
    alpha: f32,
) {
    let edge = |p: (f32, f32), q: (f32, f32), r: (f32, f32)| -> f32 {
        (q.0 - p.0) * (r.1 - p.1) - (q.1 - p.1) * (r.0 - p.0)
    };
    let area = edge(a, b, c);
    if area.abs() < 1e-6 {
        return;
    }
    let sign = if area > 0.0 { 1.0 } else { -1.0 };
    let len_ab = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt().max(1e-6);
    let len_bc = ((c.0 - b.0).powi(2) + (c.1 - b.1).powi(2)).sqrt().max(1e-6);
    let len_ca = ((a.0 - c.0).powi(2) + (a.1 - c.1).powi(2)).sqrt().max(1e-6);
    let min_x = (a.0.min(b.0).min(c.0).floor() as i32 - 1).max(0);
    let max_x = (a.0.max(b.0).max(c.0).ceil() as i32 + 1).min(canvas.width());
    let min_y = (a.1.min(b.1).min(c.1).floor() as i32 - 1).max(0);
    let max_y = (a.1.max(b.1).max(c.1).ceil() as i32 + 1).min(canvas.height());
    for y in min_y..max_y {
        for x in min_x..max_x {
            let p = (x as f32 + 0.5, y as f32 + 0.5);
            let d0 = sign * edge(a, b, p) / len_ab;
            let d1 = sign * edge(b, c, p) / len_bc;
            let d2 = sign * edge(c, a, p) / len_ca;
            let inside = d0.min(d1).min(d2);
            let cov = (inside + 0.5).clamp(0.0, 1.0);
            if cov > 0.0 {
                canvas.blend(x, y, color, alpha * cov);
            }
        }
    }
}
