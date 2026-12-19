//! Windows implementation of the on-screen text chip.
//!
//! The chip is a layered, top-most, click-through, non-activating popup window
//! (`WS_POPUP` + `WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW |
//! WS_EX_NOACTIVATE | WS_EX_TRANSPARENT`) created and owned by a dedicated UI
//! thread with a classic `GetMessageW` loop. Callers only post messages to that
//! thread through a channel plus `PostMessageW(WM_APP_WAKE)`, so `show_text`
//! and `hide` never block and never touch the desktop focus.
//!
//! Visuals are rendered in software into a premultiplied BGRA DIB and
//! presented with `UpdateLayeredWindow(ULW_ALPHA)`: a dark-glass rounded card
//! with a subtle vertical gradient, 1 px hairline border, soft shadow/amber
//! glow, an amber accent bar on the left and 30 px semibold Segoe UI text.
//! Fade-in / fade-out animations run on a 16 ms timer; the auto-hide duration
//! (`chip_duration_ms`) is unchanged and starts the fade-out.

use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle, ThreadId};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, KillTimer, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SetCursor, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    UnregisterClassW, CS_HREDRAW, CS_VREDRAW, GWL_EXSTYLE, GWLP_USERDATA, HTCLIENT, HTTRANSPARENT,
    HWND_TOPMOST, IDC_ARROW, IDC_SIZEALL, MA_NOACTIVATE, MSG, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, WM_APP, WM_CAPTURECHANGED, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_NCHITTEST, WM_PAINT, WM_SETCURSOR, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP,
};

use super::{chip_style_for_position, chip_window_pos_styled, ChipPosition};
use crate::display::{cursor_screen_pos, monitor_at_cursor_or_primary};
use crate::helpers::{chip_duration_ms, chip_duration_secs, scale_px, to_wide_nul};
use crate::overlay::{
    accent_bar_gradient, default_chip_style, drag_style_position, effective_overlay_scale,
    sanitize_overlay_style, OverlayDrag, OverlayDragSender, OverlayStyle, OverlayTarget,
};
use crate::render::{
    ease_out_cubic, measure_wrapped, present_layered, render_wrapped_exact, Canvas, MsgSender,
    TextAlign, TextMask, WEIGHT_SEMIBOLD,
};

const CLASS_NAME: &str = "PilotChipOverlayWnd";
/// Wake-up message posted by `Chip::show_text` / `Chip::hide` / `Drop`.
const WM_APP_WAKE: u32 = WM_APP + 1;
/// Auto-hide timer id.
const TIMER_ID: usize = 1;
/// Fade animation timer id (~60 fps).
const TIMER_ANIM: usize = 2;
const ANIM_INTERVAL_MS: u32 = 16;

// ---- Visual metrics (logical pixels at 96 DPI) -----------------------------
/// Chip text size (Segoe UI semibold).
const TEXT_PX: i32 = 30;
/// Corner radius of the glass card.
const RADIUS: i32 = 22;
/// Vertical padding inside the card.
const PAD_V: i32 = 20;
/// Right padding after the text.
const PAD_RIGHT: i32 = 34;
/// Distance from the card's left edge to the amber accent bar.
const ACCENT_LEFT: i32 = 20;
/// Width of the amber accent bar.
const ACCENT_WIDTH: i32 = 4;
/// Gap between the accent bar and the text.
const ACCENT_GAP: i32 = 14;
/// Minimum card height (keeps the accent bar and single-line text balanced).
const MIN_CARD_HEIGHT: i32 = 40;
/// Narrowest card width.
const MIN_CARD_WIDTH: i32 = 240;
/// Maximum card width as a fraction of the monitor work-area width.
const MAX_CARD_FRACTION: f32 = 0.62;
/// Shadow / glow margin around the card inside the layered window.
const GLOW_MARGIN: i32 = 22;
/// Fade-in and fade-out durations in milliseconds.
const FADE_IN_MS: f32 = 150.0;
const FADE_OUT_MS: f32 = 120.0;

const SURFACE_TOP: [u8; 3] = [25, 28, 37];
const SURFACE_BOTTOM: [u8; 3] = [16, 18, 25];
/// Dark glass opacity (~238/255).
const SURFACE_ALPHA: f32 = 238.0 / 255.0;
const BORDER_COLOR: [u8; 3] = [70, 78, 96];
const TEXT_COLOR: [u8; 3] = [246, 247, 250];
const ACCENT_COLOR: [u8; 3] = [255, 176, 32];

/// Auto-hide timing for a normal chip show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShowTiming {
    /// Legacy duration derived from text length (`chip_duration_ms`).
    Auto,
    /// Sticky until replaced/hidden.
    Sticky,
    /// Hide after this many milliseconds.
    After(u64),
}

/// Commands from the public handle to the UI thread.
enum ChipMsg {
    Show { text: String, timing: ShowTiming },
    ShowPreview(String),
    Hide,
    SetPosition(ChipPosition),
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

#[derive(Debug, Clone, Copy, PartialEq)]
enum Fade {
    None,
    In { from: f32 },
    Out { from: f32 },
}

struct ChipVisual {
    window_x: i32,
    window_y: i32,
    window_width: i32,
    window_height: i32,
    card_left: i32,
    card_top: i32,
    card_width: i32,
    card_height: i32,
    text_x: i32,
    text_y: i32,
    glow: i32,
    scale: f32,
}

/// State owned by the UI thread and stored in `GWLP_USERDATA`.
///
/// The window is only ever touched from the thread that created it, so raw
/// access through the window's user-data slot is single-threaded.
struct UiState {
    rx: Receiver<ChipMsg>,
    hwnd: HWND,
    canvas: Option<Canvas>,
    text: String,
    layout: Option<ChipVisual>,
    mask: Option<TextMask>,
    visible: bool,
    alpha: f32,
    fading: Fade,
    fade_started: Instant,
    style: OverlayStyle,
    preview: bool,
    editor: Option<OverlayDragSender>,
    drag: Option<DragState>,
}

/// A handle to the speech chip overlay thread.
pub struct Chip {
    hwnd: isize,
    tx: MsgSender<ChipMsg>,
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
            tx: MsgSender::new(tx),
            join: Some(join),
            thread_id,
        })
    }

    /// Show `text` in the chip. Non-blocking; auto-hides after a moment.
    ///
    /// Empty or whitespace-only text hides the chip.
    pub fn show_text(&self, text: &str) {
        if self.tx.send(ChipMsg::Show {
            text: text.to_string(),
            timing: ShowTiming::Auto,
        }) {
            self.wake();
        }
    }

    /// Show `text` with a configurable linger policy: `None` keeps the chip
    /// visible until replaced/hidden (sticky), `Some(d)` auto-hides after `d`.
    pub fn show_text_linger(&self, text: &str, linger: Option<Duration>) {
        let timing = match linger {
            None => ShowTiming::Sticky,
            Some(duration) => {
                ShowTiming::After(duration.as_millis().min(u32::MAX as u128) as u64)
            }
        };
        if self.tx.send(ChipMsg::Show {
            text: text.to_string(),
            timing,
        }) {
            self.wake();
        }
    }

    /// Hide the chip right away (fades out over ~120 ms).
    pub fn hide(&self) {
        if self.tx.send(ChipMsg::Hide) {
            self.wake();
        }
    }

    /// Set the vertical placement of the chip ([`ChipPosition::Bottom`] by
    /// default). Thread-safe; the UI thread repositions a visible chip.
    pub fn set_position(&self, position: ChipPosition) {
        if self.tx.send(ChipMsg::SetPosition(position)) {
            self.wake();
        }
    }

    /// Set the overlay style (position, scale, opacity, accent). Thread-safe;
    /// a visible chip or preview is relaid out and re-rendered immediately.
    pub fn set_style(&self, style: OverlayStyle) {
        if self
            .tx
            .send(ChipMsg::SetStyle(sanitize_overlay_style(style)))
        {
            self.wake();
        }
    }

    /// Show a sticky preview of `text`: no auto-hide timer and no fade-out.
    /// Empty or whitespace-only text hides the chip. `hide()` and `show_text()`
    /// leave preview mode.
    pub fn show_preview(&self, text: &str) {
        if self.tx.send(ChipMsg::ShowPreview(text.to_string())) {
            self.wake();
        }
    }

    /// Enable editor drag mode (removes click-through and lets the user drag
    /// the chip) or restore normal click-through behaviour with `None`.
    pub fn set_editor(&self, sender: Option<OverlayDragSender>) {
        if self.tx.send(ChipMsg::SetEditor(sender)) {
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
    crate::ensure_dpi_awareness();
    // SAFETY: called on the dedicated chip UI thread.
    let hwnd = match unsafe { create_window() } {
        Ok(hwnd) => hwnd,
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            return;
        }
    };

    let mut state = Box::new(UiState {
        rx,
        hwnd,
        canvas: None,
        text: String::new(),
        layout: None,
        mask: None,
        visible: false,
        alpha: 0.0,
        fading: Fade::None,
        fade_started: Instant::now(),
        style: default_chip_style(),
        preview: false,
        editor: None,
        drag: None,
    });
    // SAFETY: `state` is boxed and outlives the message loop; the pointer is
    // only read from window messages on this thread.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state) as *mut UiState as isize);
    }

    if ready_tx.send(Ok(hwnd as isize)).is_err() {
        // The spawner disappeared before receiving the handle; tear down.
        // SAFETY: `hwnd` was created on this thread and is no longer used.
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
            return Err(format!("nelze registrovat třídu overlay (chyba {err})"));
        }
    }

    let ex_style =
        WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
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
    crate::helpers::exclude_window_from_capture(hwnd);
    Ok(hwnd)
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
            if !state.is_null() && !(*state).preview {
                (*state).begin_fade_out();
            }
            0
        }
        WM_TIMER if wparam == TIMER_ANIM => {
            if !state.is_null() {
                (*state).tick_anim();
            }
            0
        }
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
        // Editor mode: the window accepts mouse input so the user can drag
        // the chip; otherwise it stays click-through even if the layered
        // style were ignored.
        WM_NCHITTEST => {
            if !state.is_null() && (*state).visible && (*state).editor.is_some() {
                HTCLIENT as LRESULT
            } else {
                HTTRANSPARENT as LRESULT
            }
        }
        WM_SETCURSOR => {
            if !state.is_null() && (*state).visible && (*state).editor.is_some() {
                // SAFETY: IDC_SIZEALL is a shared system cursor.
                SetCursor(LoadCursorW(null_mut(), IDC_SIZEALL));
                1
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_LBUTTONDOWN => {
            if !state.is_null() {
                (*state).on_mouse_down();
            }
            0
        }
        WM_MOUSEMOVE => {
            if !state.is_null() {
                (*state).on_mouse_move();
            }
            0
        }
        WM_LBUTTONUP => {
            if !state.is_null() {
                (*state).on_mouse_up();
            }
            0
        }
        WM_CAPTURECHANGED => {
            if !state.is_null() {
                (*state).on_capture_lost();
            }
            0
        }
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
                state.end_drag(true);
                KillTimer(state.hwnd, TIMER_ID);
                KillTimer(state.hwnd, TIMER_ANIM);
                DestroyWindow(state.hwnd);
                break;
            }
            ChipMsg::Hide => {
                state.preview = false;
                state.begin_fade_out();
            }
            ChipMsg::Show { text, timing } => {
                state.preview = false;
                if text.trim().is_empty() {
                    state.begin_fade_out();
                } else {
                    let hide_after = match timing {
                        ShowTiming::Auto => Some(chip_duration_ms(&text)),
                        ShowTiming::Sticky => None,
                        ShowTiming::After(ms) => Some(ms.min(u32::MAX as u64) as u32),
                    };
                    state.show_text_now(&text, false, hide_after);
                }
            }
            ChipMsg::ShowPreview(text) => {
                if text.trim().is_empty() {
                    state.preview = false;
                    state.begin_fade_out();
                } else {
                    state.show_text_now(&text, true, None);
                }
            }
            ChipMsg::SetPosition(position) => {
                let style = sanitize_overlay_style(chip_style_for_position(position));
                if state.style != style {
                    state.style = style;
                    if state.visible {
                        relayout(&mut *state);
                    }
                }
            }
            ChipMsg::SetStyle(style) => {
                let style = sanitize_overlay_style(style);
                if state.style != style {
                    state.style = style;
                    if state.visible {
                        relayout(&mut *state);
                    }
                }
            }
            ChipMsg::SetEditor(sender) => state.set_editor(sender),
        }
    }
}

// ---------------------------------------------------------------------------
// Layout & animation
// ---------------------------------------------------------------------------

/// Measure `text` and compute the visual layout for the monitor under the
/// cursor (work area + DPI scale) using the overlay `style` anchor, falling
/// back to the primary monitor. Effective scale = DPI scale * `style.scale`.
/// Returns the layout plus the cached text coverage mask.
// SAFETY: queries monitor metrics and rasterises a GDI text mask.
unsafe fn build_visual_styled(
    text: &str,
    style: OverlayStyle,
) -> (ChipVisual, Option<TextMask>) {
    let trimmed = text.trim();
    let style = sanitize_overlay_style(style);
    let (work, dpi_scale) = monitor_at_cursor_or_primary();
    let scale = effective_overlay_scale(dpi_scale, style.scale);
    let font_px = scale_px(TEXT_PX, scale);
    let (work_l, _, work_r, _) = work;
    let work_w = (work_r - work_l).max(1);
    let glow = scale_px(GLOW_MARGIN, scale);
    let inset_left = scale_px(ACCENT_LEFT + ACCENT_WIDTH + ACCENT_GAP, scale);
    let pad_right = scale_px(PAD_RIGHT, scale);
    let pad_v = scale_px(PAD_V, scale);
    let min_w = scale_px(MIN_CARD_WIDTH, scale);
    let max_w = (((work_w.max(1) as f32) * MAX_CARD_FRACTION).round() as i32).max(min_w);
    let text_area_w = (max_w - inset_left - pad_right).max(40);

    let (measured_w, measured_h) =
        measure_wrapped(trimmed, font_px, WEIGHT_SEMIBOLD, text_area_w, TextAlign::Left);
    let card_w = (measured_w.max(1) + inset_left + pad_right).clamp(min_w, max_w);
    let card_h = (measured_h.max(font_px) + 2 * pad_v)
        .max(2 * pad_v + scale_px(MIN_CARD_HEIGHT, scale));
    let window_w = card_w + 2 * glow;
    let window_h = card_h + 2 * glow;

    // The card is centred inside the window (symmetrical glow margins), so
    // anchoring the window centre to the normalised style anchor anchors the
    // card centre.
    let (window_x, window_y) = chip_window_pos_styled(work, window_w, window_h, style);

    let mask = render_wrapped_exact(
        trimmed,
        font_px,
        WEIGHT_SEMIBOLD,
        measured_w.max(1) + 2,
        measured_h.max(1) + 2,
        TextAlign::Left,
    );
    let mask_h = mask.as_ref().map(|m| m.height).unwrap_or(measured_h.max(1));
    let card_left = glow;
    let card_top = glow;
    let text_x = card_left + inset_left;
    let text_y = card_top + (card_h - mask_h) / 2;

    let visual = ChipVisual {
        window_x,
        window_y,
        window_width: window_w,
        window_height: window_h,
        card_left,
        card_top,
        card_width: card_w,
        card_height: card_h,
        text_x,
        text_y,
        glow,
        scale,
    };
    (visual, mask)
}

impl UiState {
    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn show_text_now(&mut self, text: &str, preview: bool, hide_after_ms: Option<u32>) {
        let (visual, mask) = build_visual_styled(text, self.style);
        let recreate = match self.canvas.as_ref() {
            Some(canvas) => {
                canvas.width() != visual.window_width || canvas.height() != visual.window_height
            }
            None => true,
        };
        if recreate {
            self.canvas = Canvas::new(visual.window_width, visual.window_height).ok();
        }
        if self.canvas.is_none() {
            return;
        }
        self.text = text.trim().to_string();
        self.layout = Some(visual);
        self.mask = mask;
        self.preview = preview;

        // Auto-hide timing is unchanged for normal shows; previews are sticky
        // and never arm the auto-hide timer.
        KillTimer(self.hwnd, TIMER_ID);
        if !preview {
            if let Some(ms) = hide_after_ms.filter(|ms| *ms > 0) {
                SetTimer(self.hwnd, TIMER_ID, ms, None);
            }
        }

        if !self.visible {
            self.visible = true;
            self.alpha = 0.0;
            self.fading = Fade::In { from: 0.0 };
            self.fade_started = Instant::now();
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
            self.start_anim_timer();
        } else {
            match self.fading {
                Fade::Out { .. } => {
                    self.fading = Fade::In { from: self.alpha };
                    self.fade_started = Instant::now();
                    self.start_anim_timer();
                }
                Fade::In { .. } => {}
                Fade::None => self.alpha = 1.0,
            }
            self.render_frame();
        }
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn start_anim_timer(&self) {
        SetTimer(self.hwnd, TIMER_ANIM, ANIM_INTERVAL_MS, None);
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn begin_fade_out(&mut self) {
        self.end_drag(true);
        KillTimer(self.hwnd, TIMER_ID);
        if !self.visible {
            return;
        }
        if matches!(self.fading, Fade::Out { .. }) {
            return;
        }
        if self.alpha <= 0.01 {
            self.finish_hide();
            return;
        }
        self.fading = Fade::Out { from: self.alpha };
        self.fade_started = Instant::now();
        self.start_anim_timer();
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn finish_hide(&mut self) {
        KillTimer(self.hwnd, TIMER_ID);
        KillTimer(self.hwnd, TIMER_ANIM);
        if self.visible {
            self.visible = false;
            ShowWindow(self.hwnd, SW_HIDE);
        }
        self.alpha = 0.0;
        self.fading = Fade::None;
        self.text.clear();
        self.mask = None;
        self.preview = false;
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn tick_anim(&mut self) {
        let elapsed = self.fade_started.elapsed().as_millis() as f32;
        match self.fading {
            Fade::None => {
                KillTimer(self.hwnd, TIMER_ANIM);
            }
            Fade::In { from } => {
                let t = (elapsed / FADE_IN_MS).clamp(0.0, 1.0);
                self.alpha = from + (1.0 - from) * ease_out_cubic(t);
                if t >= 1.0 {
                    self.alpha = 1.0;
                    self.fading = Fade::None;
                    KillTimer(self.hwnd, TIMER_ANIM);
                }
                if self.visible {
                    self.render_frame();
                }
            }
            Fade::Out { from } => {
                let t = (elapsed / FADE_OUT_MS).clamp(0.0, 1.0);
                self.alpha = from * (1.0 - ease_out_cubic(t));
                if t >= 1.0 {
                    self.finish_hide();
                    return;
                }
                if self.visible {
                    self.render_frame();
                }
            }
        }
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn set_editor(&mut self, sender: Option<OverlayDragSender>) {
        let enabled = sender.is_some();
        if !enabled && self.drag.is_some() {
            self.end_drag(true);
        }
        self.editor = sender;
        // Toggle click-through: editor mode removes WS_EX_TRANSPARENT so the
        // chip receives mouse input; normal mode restores it.
        let ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
        let flag = WS_EX_TRANSPARENT as isize;
        let new_ex = if enabled { ex & !flag } else { ex | flag };
        if new_ex != ex {
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, new_ex);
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

    fn send_drag_done(&self) {
        if let Some(tx) = self.editor.as_ref() {
            let _ = tx.send(OverlayDrag {
                target: OverlayTarget::Chip,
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
    unsafe fn on_mouse_down(&mut self) {
        if !self.visible || self.editor.is_none() || self.drag.is_some() {
            return;
        }
        let Some(cursor) = cursor_screen_pos() else {
            return;
        };
        let Some(layout) = self.layout.as_ref() else {
            return;
        };
        // Card centre == window centre (symmetrical glow margins).
        let centre = (
            layout.window_x as f32 + layout.window_width as f32 * 0.5,
            layout.window_y as f32 + layout.window_height as f32 * 0.5,
        );
        self.drag = Some(DragState {
            start_cursor: cursor,
            start_centre: centre,
        });
        SetCapture(self.hwnd);
    }

    // SAFETY: called from the UI thread for a live window.
    unsafe fn on_mouse_move(&mut self) {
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
                    target: OverlayTarget::Chip,
                    x: nx,
                    y: ny,
                    done: false,
                });
            }
        }
    }

    // SAFETY: called from the UI thread for a live window.
    unsafe fn on_mouse_up(&mut self) {
        self.end_drag(true);
    }

    // SAFETY: called from the UI thread for a live window.
    unsafe fn on_capture_lost(&mut self) {
        if self.drag.take().is_some() {
            self.send_drag_done();
        }
    }

    // SAFETY: `self.hwnd` is a live layered window owned by the current thread.
    unsafe fn render_frame(&mut self) {
        let (Some(canvas), Some(layout)) = (self.canvas.as_mut(), self.layout.as_ref()) else {
            return;
        };
        let s = layout.scale;
        canvas.clear();

        let l = layout.card_left as f32;
        let t = layout.card_top as f32;
        let r = l + layout.card_width as f32;
        let b = t + layout.card_height as f32;
        let radius = (scale_px(RADIUS, s) as f32)
            .min((b - t) * 0.5)
            .min((r - l) * 0.5);
        let accent = self.style.accent.unwrap_or(ACCENT_COLOR);

        // Soft drop shadow + subtle accent glow around the glass card.
        canvas.glow_rounded_rect(
            l,
            t,
            r,
            b,
            radius,
            layout.glow as f32 * 0.85,
            [0, 0, 0],
            0.38,
            2.0,
        );
        canvas.glow_rounded_rect(l, t, r, b, radius, 15.0 * s, accent, 0.10, 2.0);

        // Dark glass surface with a vertical gradient and hairline border.
        canvas.fill_rounded_rect_v(
            l,
            t,
            r,
            b,
            radius,
            SURFACE_TOP,
            SURFACE_BOTTOM,
            SURFACE_ALPHA,
        );
        canvas.stroke_rounded_rect(
            l + 0.8 * s,
            t + 0.8 * s,
            r - 0.8 * s,
            b - 0.8 * s,
            (radius - 0.8 * s).max(0.0),
            1.2 * s,
            [255, 255, 255],
            0.06,
        );
        canvas.stroke_rounded_rect(l, t, r, b, radius, 1.25 * s, BORDER_COLOR, 0.95);

        // Accent bar on the left with a soft glow.
        let bar_w = (ACCENT_WIDTH as f32 * s).max(2.0);
        let bar_h = ((b - t) * 0.56).clamp(22.0 * s, 54.0 * s);
        let bar_x = l + ACCENT_LEFT as f32 * s;
        let bar_y = t + ((b - t) - bar_h) * 0.5;
        canvas.glow_rounded_rect(
            bar_x,
            bar_y,
            bar_x + bar_w,
            bar_y + bar_h,
            bar_w * 0.5,
            7.0 * s,
            accent,
            0.42,
            2.0,
        );
        let (bar_top, bar_bottom) = accent_bar_gradient(accent);
        canvas.fill_rounded_rect_v(
            bar_x,
            bar_y,
            bar_x + bar_w,
            bar_y + bar_h,
            bar_w * 0.5,
            bar_top,
            bar_bottom,
            1.0,
        );

        // 30 px semibold white text.
        if let Some(mask) = self.mask.as_ref() {
            canvas.composite_mask(layout.text_x, layout.text_y, mask, TEXT_COLOR, 0.98);
        }

        let alpha = self.style.opacity * self.alpha;
        if alpha < 1.0 {
            canvas.scale_alpha(alpha);
        }
        present_layered(self.hwnd, canvas, layout.window_x, layout.window_y);
    }
}

// SAFETY: `state.hwnd` is a live window owned by the current thread.
unsafe fn relayout(state: &mut UiState) {
    if !state.visible || state.text.is_empty() {
        return;
    }
    let (visual, mask) = build_visual_styled(&state.text, state.style);
    let recreate = match state.canvas.as_ref() {
        Some(canvas) => {
            canvas.width() != visual.window_width || canvas.height() != visual.window_height
        }
        None => true,
    };
    if recreate {
        state.canvas = Canvas::new(visual.window_width, visual.window_height).ok();
    }
    state.layout = Some(visual);
    state.mask = mask;
    state.render_frame();
}
