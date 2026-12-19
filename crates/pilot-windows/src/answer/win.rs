//! Windows implementation of the large rectangular answer panel.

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

use super::{answer_panel_layout, AnswerLayout, ANSWER_PANEL_FONT_PX, ANSWER_PANEL_MAX_LINES};
use crate::display::{cursor_screen_pos, monitor_at_cursor_or_primary};
use crate::helpers::{sanitize_scale, scale_px, to_wide_nul};
use crate::overlay::{
    accent_bar_gradient, default_answer_style, drag_style_position, effective_overlay_scale,
    sanitize_overlay_style, OverlayDrag, OverlayDragSender, OverlayStyle, OverlayTarget,
};
use crate::render::{
    ease_out_cubic, measure_wrapped, present_layered, render_wrapped, Canvas, MsgSender,
    TextAlign, TextMask, WEIGHT_REGULAR,
};

const CLASS_NAME: &str = "PilotAnswerPanelWnd";
const WM_APP_WAKE: u32 = WM_APP + 15;
const TIMER_HIDE: usize = 1;
const TIMER_ANIM: usize = 2;
const ANIM_INTERVAL_MS: u32 = 16;
const FADE_IN_MS: f32 = 160.0;
const FADE_OUT_MS: f32 = 140.0;

const SURFACE_TOP: [u8; 3] = [25, 28, 37];
const SURFACE_BOTTOM: [u8; 3] = [16, 18, 25];
const SURFACE_ALPHA: f32 = 240.0 / 255.0;
const BORDER_COLOR: [u8; 3] = [70, 78, 96];
const TEXT_COLOR: [u8; 3] = [240, 242, 248];
const ACCENT_COLOR: [u8; 3] = [255, 176, 32];

enum AnswerMsg {
    Show {
        text: String,
        linger_ms: Option<u64>,
    },
    ShowPreview(String),
    Hide,
    SetStyle(OverlayStyle),
    SetEditor(Option<OverlayDragSender>),
    Quit,
}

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

struct PanelVisual {
    layout: AnswerLayout,
    scale: f32,
    glow: i32,
}

struct UiState {
    rx: Receiver<AnswerMsg>,
    hwnd: HWND,
    canvas: Option<Canvas>,
    text: String,
    layout: Option<PanelVisual>,
    mask: Option<TextMask>,
    visible: bool,
    alpha: f32,
    fading: Fade,
    fade_started: Instant,
    style: OverlayStyle,
    preview: bool,
    linger_ms: Option<u64>,
    editor: Option<OverlayDragSender>,
    drag: Option<DragState>,
}

/// A handle to the large answer panel overlay thread.
pub struct AnswerPanel {
    hwnd: isize,
    tx: MsgSender<AnswerMsg>,
    join: Option<JoinHandle<()>>,
    thread_id: ThreadId,
}

impl AnswerPanel {
    pub fn spawn() -> Result<AnswerPanel, String> {
        let (tx, rx) = mpsc::channel::<AnswerMsg>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, String>>();
        let join = thread::Builder::new()
            .name("pilot-answer-panel".to_string())
            .spawn(move || panel_thread(rx, ready_tx))
            .map_err(|e| format!("nelze spustit vlákno answer panelu: {e}"))?;
        let hwnd = match ready_rx.recv() {
            Ok(Ok(hwnd)) => hwnd,
            Ok(Err(err)) => {
                let _ = join.join();
                return Err(err);
            }
            Err(_) => {
                let _ = join.join();
                return Err("vlákno answer panelu se neočekávaně ukončilo".to_string());
            }
        };
        let thread_id = join.thread().id();
        Ok(AnswerPanel {
            hwnd,
            tx: MsgSender::new(tx),
            join: Some(join),
            thread_id,
        })
    }

    /// Show a long answer. `linger` None keeps it visible until replaced or
    /// hidden; `Some(d)` auto-hides after `d`.
    pub fn show_text(&self, text: &str, linger: Option<Duration>) {
        let linger_ms = linger.map(|d| d.as_millis().min(u64::MAX as u128) as u64);
        if self.tx.send(AnswerMsg::Show {
            text: text.to_string(),
            linger_ms,
        }) {
            self.wake();
        }
    }

    pub fn show_preview(&self, text: &str) {
        if self.tx.send(AnswerMsg::ShowPreview(text.to_string())) {
            self.wake();
        }
    }

    pub fn hide(&self) {
        if self.tx.send(AnswerMsg::Hide) {
            self.wake();
        }
    }

    pub fn set_style(&self, style: OverlayStyle) {
        if self
            .tx
            .send(AnswerMsg::SetStyle(sanitize_overlay_style(style)))
        {
            self.wake();
        }
    }

    pub fn set_editor(&self, sender: Option<OverlayDragSender>) {
        if self.tx.send(AnswerMsg::SetEditor(sender)) {
            self.wake();
        }
    }

    fn wake(&self) {
        // SAFETY: valid until Drop sends Quit and joins the UI thread.
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_APP_WAKE, 0, 0);
        }
    }
}

impl Drop for AnswerPanel {
    fn drop(&mut self) {
        let _ = self.tx.send(AnswerMsg::Quit);
        if thread::current().id() != self.thread_id {
            self.wake();
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }
}

fn panel_thread(rx: Receiver<AnswerMsg>, ready_tx: Sender<Result<isize, String>>) {
    crate::ensure_dpi_awareness();
    // SAFETY: called on the dedicated UI thread.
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
        style: default_answer_style(),
        preview: false,
        linger_ms: None,
        editor: None,
        drag: None,
    });
    // SAFETY: boxed state outlives the message loop; pointer is only read on
    // this thread.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state) as *mut UiState as isize);
    }
    if ready_tx.send(Ok(hwnd as isize)).is_err() {
        // SAFETY: spawner disappeared before receiving the handle.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            DestroyWindow(hwnd);
        }
        return;
    }
    drop(ready_tx);

    let mut msg = MSG::default();
    // SAFETY: standard Win32 message loop on the window's owning thread.
    unsafe {
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
    drop(state);
}

// SAFETY: registers class and creates hidden layered popup on the calling thread.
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
                "nelze registrovat třídu answer panelu (chyba {err})"
            ));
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
        return Err(format!("nelze vytvořit okno answer panelu (chyba {err})"));
    }
    crate::helpers::exclude_window_from_capture(hwnd);
    Ok(hwnd)
}

// SAFETY: window proc on this thread; state pointer is null or live UiState.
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
        WM_TIMER if wparam == TIMER_HIDE => {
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
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_null() {
                EndPaint(hwnd, &ps);
            }
            0
        }
        WM_ERASEBKGND => 1,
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
                (*state).end_drag(true);
            }
            0
        }
        WM_CAPTURECHANGED => {
            if !state.is_null() && (*state).drag.take().is_some() {
                (*state).send_drag_done();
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

// SAFETY: live UI-thread state for state.hwnd.
unsafe fn process_messages(state: &mut UiState) {
    let messages: Vec<AnswerMsg> = state.rx.try_iter().collect();
    for msg in messages {
        match msg {
            AnswerMsg::Quit => {
                state.end_drag(true);
                KillTimer(state.hwnd, TIMER_HIDE);
                KillTimer(state.hwnd, TIMER_ANIM);
                DestroyWindow(state.hwnd);
                break;
            }
            AnswerMsg::Hide => {
                state.preview = false;
                state.linger_ms = None;
                state.begin_fade_out();
            }
            AnswerMsg::Show { text, linger_ms } => {
                state.preview = false;
                state.linger_ms = linger_ms;
                if text.trim().is_empty() {
                    state.begin_fade_out();
                } else {
                    state.show_text_now(&text, false);
                }
            }
            AnswerMsg::ShowPreview(text) => {
                state.linger_ms = None;
                if text.trim().is_empty() {
                    state.preview = false;
                    state.begin_fade_out();
                } else {
                    state.show_text_now(&text, true);
                }
            }
            AnswerMsg::SetStyle(style) => {
                let style = sanitize_overlay_style(style);
                if state.style != style {
                    state.style = style;
                    if state.visible {
                        relayout(state);
                    }
                }
            }
            AnswerMsg::SetEditor(sender) => state.set_editor(sender),
        }
    }
}

// SAFETY: queries monitor metrics and rasterises GDI text masks.
unsafe fn build_visual(text: &str, style: OverlayStyle) -> (PanelVisual, Option<TextMask>) {
    let trimmed = text.trim();
    let style = sanitize_overlay_style(style);
    let (work, dpi_scale) = monitor_at_cursor_or_primary();
    let scale = effective_overlay_scale(dpi_scale, style.scale);
    let s = sanitize_scale(scale);
    let glow = scale_px(24, scale);
    let pad_x = scale_px(28, scale);
    let accent = scale_px(46, scale);
    let (work_l, _, work_r, _) = work;
    let work_w = (work_r - work_l).max(1);
    let max_card_w = ((work_w as f32 * 0.78).round() as i32).max(scale_px(280, s));
    let base_card_w = scale_px(super::ANSWER_PANEL_WIDTH, s)
        .min(max_card_w)
        .max(scale_px(280, s));
    let usable_w = (base_card_w - accent - 2 * pad_x).max(40);
    let font_px = scale_px(ANSWER_PANEL_FONT_PX, s).max(10);
    let (measured_w, _measured_h) =
        measure_wrapped(trimmed, font_px, WEIGHT_REGULAR, usable_w, TextAlign::Left);
    let mask = render_wrapped(
        trimmed,
        font_px,
        WEIGHT_REGULAR,
        usable_w,
        ANSWER_PANEL_MAX_LINES,
        TextAlign::Left,
    );
    let mask_h = mask.as_ref().map(|m| m.height).unwrap_or(font_px);
    let text_w = measured_w.min(usable_w);
    let layout = answer_panel_layout(work, scale, style, text_w, mask_h.saturating_sub(2));
    let visual = PanelVisual {
        layout,
        scale,
        glow,
    };
    (visual, mask)
}

impl UiState {
    // SAFETY: live window on current thread.
    unsafe fn show_text_now(&mut self, text: &str, preview: bool) {
        let (visual, mask) = build_visual(text, self.style);
        let recreate = match self.canvas.as_ref() {
            Some(canvas) => {
                canvas.width() != visual.layout.window_width
                    || canvas.height() != visual.layout.window_height
            }
            None => true,
        };
        if recreate {
            self.canvas =
                Canvas::new(visual.layout.window_width, visual.layout.window_height).ok();
        }
        if self.canvas.is_none() {
            return;
        }
        self.text = text.trim().to_string();
        self.layout = Some(visual);
        self.mask = mask;
        self.preview = preview;

        KillTimer(self.hwnd, TIMER_HIDE);
        if !preview {
            if let Some(ms) = self.linger_ms.filter(|ms| *ms > 0) {
                SetTimer(self.hwnd, TIMER_HIDE, ms.min(u32::MAX as u64) as u32, None);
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
            SetTimer(self.hwnd, TIMER_ANIM, ANIM_INTERVAL_MS, None);
        } else {
            match self.fading {
                Fade::Out { .. } => {
                    self.fading = Fade::In { from: self.alpha };
                    self.fade_started = Instant::now();
                    SetTimer(self.hwnd, TIMER_ANIM, ANIM_INTERVAL_MS, None);
                }
                Fade::In { .. } => {}
                Fade::None => self.alpha = 1.0,
            }
            self.render_frame();
        }
    }

    // SAFETY: live window on current thread.
    unsafe fn begin_fade_out(&mut self) {
        self.end_drag(true);
        KillTimer(self.hwnd, TIMER_HIDE);
        if !self.visible || matches!(self.fading, Fade::Out { .. }) {
            return;
        }
        if self.alpha <= 0.01 {
            self.finish_hide();
            return;
        }
        self.fading = Fade::Out { from: self.alpha };
        self.fade_started = Instant::now();
        SetTimer(self.hwnd, TIMER_ANIM, ANIM_INTERVAL_MS, None);
    }

    // SAFETY: live window on current thread.
    unsafe fn finish_hide(&mut self) {
        KillTimer(self.hwnd, TIMER_HIDE);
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

    // SAFETY: live window on current thread.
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

    // SAFETY: live window on current thread.
    unsafe fn set_editor(&mut self, sender: Option<OverlayDragSender>) {
        let enabled = sender.is_some();
        if !enabled && self.drag.is_some() {
            self.end_drag(true);
        }
        self.editor = sender;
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
                target: OverlayTarget::Answer,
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
        let centre = (
            layout.layout.window_x as f32 + layout.layout.window_width as f32 * 0.5,
            layout.layout.window_y as f32 + layout.layout.window_height as f32 * 0.5,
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
                    target: OverlayTarget::Answer,
                    x: nx,
                    y: ny,
                    done: false,
                });
            }
        }
    }

    // SAFETY: live layered window on current thread.
    unsafe fn render_frame(&mut self) {
        let (Some(canvas), Some(visual)) = (self.canvas.as_mut(), self.layout.as_ref()) else {
            return;
        };
        canvas.clear();
        let s = visual.scale;
        let layout = visual.layout;
        let card = layout.card;
        let l = card.left as f32;
        let t = card.top as f32;
        let r = card.right as f32;
        let b = card.bottom as f32;
        let radius = (16.0 * s).min((b - t) * 0.5).min((r - l) * 0.5);
        let accent = self.style.accent.unwrap_or(ACCENT_COLOR);

        canvas.glow_rounded_rect(
            l,
            t,
            r,
            b,
            radius,
            visual.glow as f32 * 0.85,
            [0, 0, 0],
            0.42,
            2.0,
        );
        canvas.glow_rounded_rect(l, t, r, b, radius, 16.0 * s, accent, 0.10, 2.0);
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

        // Accent bar on the left, matching the quick chip language.
        let bar_w = scale_px(4, s).max(2) as f32;
        let bar_h = ((b - t) - 2.0 * scale_px(24, s) as f32).clamp(22.0 * s, 120.0 * s);
        let bar_x = l + scale_px(20, s) as f32;
        let bar_y = t + ((b - t) - bar_h) * 0.5;
        canvas.glow_rounded_rect(
            bar_x,
            bar_y,
            bar_x + bar_w,
            bar_y + bar_h,
            bar_w * 0.5,
            7.0 * s,
            accent,
            0.38,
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

        if let Some(mask) = self.mask.as_ref() {
            // Text starts at the top-left of the text area; long answers read
            // like a document/chat message rather than a centered toast.
            canvas.composite_mask(layout.text.left, layout.text.top, mask, TEXT_COLOR, 0.97);
        }

        let alpha = self.style.opacity * self.alpha;
        if alpha < 1.0 {
            canvas.scale_alpha(alpha);
        }
        present_layered(self.hwnd, canvas, layout.window_x, layout.window_y);
    }
}

// SAFETY: live window on current thread.
unsafe fn relayout(state: &mut UiState) {
    if !state.visible || state.text.is_empty() {
        return;
    }
    let (visual, mask) = build_visual(&state.text, state.style);
    let recreate = match state.canvas.as_ref() {
        Some(canvas) => {
            canvas.width() != visual.layout.window_width
                || canvas.height() != visual.layout.window_height
        }
        None => true,
    };
    if recreate {
        state.canvas = Canvas::new(visual.layout.window_width, visual.layout.window_height).ok();
    }
    state.layout = Some(visual);
    state.mask = mask;
    state.render_frame();
}
