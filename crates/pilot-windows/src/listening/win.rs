//! Windows implementation of the listening / voice assistant overlay.
//!
//! A dedicated UI thread owns one hidden, top-most, click-through,
//! non-activating layered popup (`WS_POPUP` + `WS_EX_LAYERED | WS_EX_TOPMOST |
//! WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`). Every animation
//! frame is rasterised in software into a premultiplied BGRA DIB and presented
//! with `UpdateLayeredWindow(ULW_ALPHA)`; a 33 ms `SetTimer` drives the
//! animations while the overlay is visible.

use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle, ThreadId};
use std::time::Instant;

use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, KillTimer, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, UnregisterClassW,
    CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW, MA_NOACTIVATE,
    MSG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, WM_APP, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_PAINT, WM_SETTINGCHANGE,
    WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use super::{
    frame_phase, listening_layout, staggered_phase, truncate_partial, waveform_bar,
    ListeningLayout, ListeningState, LISTENING_ACCENT_AMBER, LISTENING_ACCENT_INDIGO,
    LISTENING_BORDER, LISTENING_MUTED_TEXT, LISTENING_TEXT, LISTENING_TICK_MS,
};
use crate::helpers::{scale_px, to_wide_nul};
use crate::render::{
    ease_out_cubic, mix, present_layered, primary_work_area, render_line, render_wrapped,
    screen_scale, Canvas, MsgSender, TextAlign, TextMask, WEIGHT_REGULAR, WEIGHT_SEMIBOLD,
};

const CLASS_NAME: &str = "PilotListeningOverlayWnd";
/// Wake-up message posted by the public handle to the UI thread.
const WM_APP_WAKE: u32 = WM_APP + 11;
/// Animation timer id.
const TIMER_TICK: usize = 1;
/// Fade-in duration in milliseconds.
const FADE_IN_MS: u32 = 160;

const TAU: f32 = std::f32::consts::TAU;

enum ListeningMsg {
    Show(ListeningState),
    Partial(String),
    Hide,
    Quit,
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
    state: ListeningState,
    partial: String,
    shown_at: Instant,
    mode_at: Instant,
    title: Option<TextMask>,
    subtitle: Option<TextMask>,
    caption: Option<CachedCaption>,
    caption_dirty: bool,
}

/// A handle to the listening overlay thread.
pub struct ListeningOverlay {
    hwnd: isize,
    tx: MsgSender<ListeningMsg>,
    join: Option<JoinHandle<()>>,
    thread_id: ThreadId,
}

impl ListeningOverlay {
    /// Start the overlay UI thread and create the hidden layered window.
    pub fn spawn() -> Result<ListeningOverlay, String> {
        let (tx, rx) = mpsc::channel::<ListeningMsg>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, String>>();
        let join = thread::Builder::new()
            .name("pilot-listening".to_string())
            .spawn(move || listening_thread(rx, ready_tx))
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

fn listening_thread(rx: Receiver<ListeningMsg>, ready_tx: Sender<Result<isize, String>>) {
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
        layout: listening_layout((0, 0, 1, 1), 1.0),
        scale: 1.0,
        visible: false,
        state: ListeningState::Listening,
        partial: String::new(),
        shown_at: Instant::now(),
        mode_at: Instant::now(),
        title: None,
        subtitle: None,
        caption: None,
        caption_dirty: false,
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
    let ex_style =
        WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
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
    Ok(hwnd)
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
                (*state).render_frame();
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
        // Click-through even if the layered style were ignored.
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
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
                KillTimer(state.hwnd, TIMER_TICK);
                DestroyWindow(state.hwnd);
                break;
            }
            ListeningMsg::Hide => state.hide_now(),
            ListeningMsg::Partial(text) => state.set_partial_now(&text),
            ListeningMsg::Show(mode) => state.show_mode(mode),
        }
    }
}

impl ListeningUi {
    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn ensure_layout(&mut self) {
        let scale = screen_scale();
        let layout = listening_layout(primary_work_area(), scale);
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

    fn ensure_masks(&mut self) {
        if self.title.is_none() {
            self.title = render_line(
                self.state.label(),
                scale_px(20, self.scale),
                WEIGHT_SEMIBOLD,
                scale_px(250, self.scale),
                TextAlign::Left,
            );
        }
        if self.subtitle.is_none() {
            self.subtitle = render_line(
                self.state.subtitle(),
                scale_px(13, self.scale),
                WEIGHT_REGULAR,
                scale_px(250, self.scale),
                TextAlign::Left,
            );
        }
        if self.caption_dirty {
            self.caption = build_caption(&self.partial, self.scale);
            self.caption_dirty = false;
        }
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn show_mode(&mut self, mode: ListeningState) {
        self.ensure_layout();
        if self.canvas.is_none() {
            return;
        }
        self.state = mode;
        self.title = None;
        self.subtitle = None;
        self.mode_at = Instant::now();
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
        } else {
            self.render_frame();
        }
    }

    fn set_partial_now(&mut self, text: &str) {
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
        KillTimer(self.hwnd, TIMER_TICK);
        if self.visible {
            self.visible = false;
            ShowWindow(self.hwnd, SW_HIDE);
        }
        self.partial.clear();
        self.caption = None;
        self.caption_dirty = false;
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
        let accent = match self.state {
            ListeningState::Acting => LISTENING_ACCENT_AMBER,
            _ => LISTENING_ACCENT_INDIGO,
        };
        let breathe = 0.5 - 0.5 * (frame_phase(elapsed_ms, 1800) * TAU).cos();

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
            0.20 + 0.10 * breathe,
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
        match self.state {
            ListeningState::Listening => {
                let phase = frame_phase(elapsed_ms, 900);
                draw_listening_icon(canvas, ix, iy, s, phase);
                draw_listening_bars(canvas, r, iy, s, phase);
            }
            ListeningState::Transcribing => {
                let phase = frame_phase(elapsed_ms, 1200);
                draw_transcribing_icon(canvas, ix, iy, s, phase);
                draw_dots(canvas, r, iy, s, phase, true);
            }
            ListeningState::Thinking => {
                let phase = frame_phase(elapsed_ms, 1100);
                draw_thinking_icon(canvas, ix, iy, s, phase);
                draw_dots(canvas, r, iy, s, phase, false);
            }
            ListeningState::Acting => {
                let phase = frame_phase(elapsed_ms, 900);
                let fast = frame_phase(elapsed_ms, 700);
                draw_acting_icon(canvas, ix, iy, s, phase, fast);
                draw_acting_progress(canvas, r, iy, s, fast);
            }
        }

        // Title + subtitle block beside the icon.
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

        // Short fade-in so the overlay appears smoothly.
        let fade = (self.shown_at.elapsed().as_millis() as f32 / FADE_IN_MS as f32).clamp(0.0, 1.0);
        let eased = ease_out_cubic(fade);
        if eased < 1.0 {
            canvas.scale_alpha(eased);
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

fn draw_listening_icon(canvas: &mut Canvas, ix: f32, iy: f32, s: f32, phase: f32) {
    let pulse = 0.5 + 0.5 * (phase * TAU).sin();
    canvas.radial_glow(ix, iy, 42.0 * s, LISTENING_ACCENT_AMBER, 0.20 + 0.12 * pulse, 2.0);
    for k in 0..2 {
        let p = (phase + k as f32 * 0.5).rem_euclid(1.0);
        let radius = (17.0 + 15.0 * p) * s;
        let alpha = (1.0 - p) * 0.55;
        let color = mix(LISTENING_ACCENT_AMBER, LISTENING_ACCENT_INDIGO, p);
        canvas.ring_circle(ix, iy, radius, 1.4 * s, color, alpha);
    }
    let core = (16.5 + 1.5 * pulse) * s;
    canvas.ring_circle(ix, iy, core + 2.0 * s, 1.2 * s, LISTENING_ACCENT_INDIGO, 0.6);
    canvas.fill_circle_gradient(ix, iy, core, [255, 222, 150], [244, 146, 24], 1.0);
    canvas.fill_circle(ix - 5.0 * s, iy - 5.0 * s, 4.0 * s, [255, 255, 255], 0.32);
}

fn draw_listening_bars(canvas: &mut Canvas, pill_right: f32, cy: f32, s: f32, phase: f32) {
    let bar_count = 5usize;
    let bar_w = 5.5 * s;
    let gap = 6.5 * s;
    let total = bar_count as f32 * bar_w + (bar_count - 1) as f32 * gap;
    let start_x = pill_right - 36.0 * s - total;
    let max_h = 44.0 * s;
    let min_h = 8.0 * s;
    for i in 0..bar_count {
        let level = waveform_bar(i, bar_count, phase, 1.0);
        let shaped = level.powf(0.75);
        let bh = min_h + (max_h - min_h) * shaped;
        let x = start_x + i as f32 * (bar_w + gap);
        let color = mix(
            LISTENING_ACCENT_AMBER,
            LISTENING_ACCENT_INDIGO,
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

fn draw_transcribing_icon(canvas: &mut Canvas, ix: f32, iy: f32, s: f32, phase: f32) {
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
        let color = mix(LISTENING_ACCENT_INDIGO, LISTENING_ACCENT_AMBER, wave);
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

fn draw_thinking_icon(canvas: &mut Canvas, ix: f32, iy: f32, s: f32, phase: f32) {
    let pulse = 0.5 + 0.5 * (phase * TAU).sin();
    canvas.radial_glow(ix, iy, 36.0 * s, LISTENING_ACCENT_INDIGO, 0.16 + 0.08 * pulse, 2.0);
    let radius = 19.0 * s;
    canvas.ring_circle(ix, iy, radius, 2.6 * s, LISTENING_ACCENT_INDIGO, 0.18);
    let start = phase * TAU;
    canvas.arc(ix, iy, radius, 2.6 * s, start, 1.9, LISTENING_ACCENT_INDIGO, 0.95);
    canvas.arc(
        ix,
        iy,
        radius,
        2.6 * s,
        start + 1.9,
        0.8,
        LISTENING_ACCENT_AMBER,
        0.95,
    );
    canvas.arc(
        ix,
        iy,
        12.5 * s,
        1.2 * s,
        -start * 1.5,
        1.3,
        mix(LISTENING_ACCENT_INDIGO, LISTENING_ACCENT_AMBER, 0.5),
        0.55,
    );
    canvas.fill_circle(ix, iy, (3.2 + 0.8 * pulse) * s, LISTENING_TEXT, 0.9);
}

fn draw_dots(canvas: &mut Canvas, pill_right: f32, cy: f32, s: f32, phase: f32, bounce: bool) {
    let spacing = 12.0 * s;
    let start_x = pill_right - 36.0 * s - 2.0 * spacing;
    for i in 0..3 {
        let sp = staggered_phase(phase, i, 3);
        let wave = if bounce {
            0.5 - 0.5 * (sp * TAU).cos()
        } else {
            0.5 + 0.5 * (sp * TAU).sin()
        };
        let cx = start_x + i as f32 * spacing;
        let dy = if bounce { -5.0 * s * wave } else { 0.0 };
        let color = mix(LISTENING_ACCENT_INDIGO, LISTENING_ACCENT_AMBER, wave * 0.85);
        canvas.radial_glow(cx, cy + dy, 10.0 * s, color, 0.08 + 0.22 * wave, 2.0);
        let radius = if bounce {
            (3.0 + 0.9 * wave) * s
        } else {
            3.4 * s
        };
        canvas.fill_circle(cx, cy + dy, radius, color, 0.45 + 0.5 * wave);
    }
}

fn draw_acting_icon(canvas: &mut Canvas, ix: f32, iy: f32, s: f32, phase: f32, fast: f32) {
    let pulse = 0.5 + 0.5 * (phase * TAU).sin();
    canvas.radial_glow(ix, iy, 42.0 * s, LISTENING_ACCENT_AMBER, 0.22 + 0.12 * pulse, 2.0);
    for k in 0..2 {
        let p = (fast + k as f32 * 0.5).rem_euclid(1.0);
        let radius = (15.0 + 16.0 * p) * s;
        canvas.ring_circle(ix, iy, radius, 1.5 * s, LISTENING_ACCENT_AMBER, (1.0 - p) * 0.6);
    }
    let core = (14.5 + 1.5 * pulse) * s;
    canvas.fill_circle_gradient(ix, iy, core, [255, 224, 150], [245, 142, 20], 1.0);
    canvas.fill_circle(ix - 4.5 * s, iy - 4.5 * s, 3.5 * s, [255, 255, 255], 0.34);
}

fn draw_acting_progress(canvas: &mut Canvas, pill_right: f32, cy: f32, s: f32, fast: f32) {
    let track_w = 62.0 * s;
    let track_h = 4.5 * s;
    let track_x = pill_right - 36.0 * s - track_w;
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
    canvas.radial_glow(seg_x + seg_w * 0.5, cy, 22.0 * s, LISTENING_ACCENT_AMBER, 0.22, 2.0);
    canvas.fill_rounded_rect(
        seg_x,
        track_y,
        seg_x + seg_w,
        track_y + track_h,
        track_h * 0.5,
        LISTENING_ACCENT_AMBER,
        0.96,
    );
}
