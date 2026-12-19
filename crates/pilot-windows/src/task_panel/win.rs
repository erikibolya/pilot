//! Windows implementation of the paused-task panel overlay.
//!
//! A dedicated UI thread owns one hidden, top-most, non-activating and fully
//! click-through layered popup (`WS_POPUP` + `WS_EX_LAYERED | WS_EX_TOPMOST |
//! WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT`). The dark-glass
//! card is drawn bottom-right above the taskbar, in the same visual language as
//! the Allow/Deny confirmation card, and names the task that was paused.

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
    CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW, MA_NOACTIVATE, MSG,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, WM_APP, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_PAINT, WM_SETTINGCHANGE, WM_TIMER,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use super::{
    task_panel_layout, TaskPanelLayout, TASK_PANEL_CARD_WIDTH, TASK_PANEL_FADE_IN_MS,
    TASK_PANEL_SHADOW_MARGIN,
};
use crate::display::monitor_at_cursor_or_primary;
use crate::helpers::{sanitize_scale, scale_px, to_wide_nul};
use crate::render::{
    ease_out_cubic, mix, present_layered, render_line, render_wrapped, Canvas, MsgSender,
    TextAlign, TextMask, WEIGHT_REGULAR, WEIGHT_SEMIBOLD,
};

const CLASS_NAME: &str = "PilotTaskPanelWnd";
/// Wake-up message posted by the public handle to the UI thread.
const WM_APP_WAKE: u32 = WM_APP + 14;
/// Fade-in timer id.
const TIMER_TICK: usize = 1;

const TEXT_PRIMARY: [u8; 3] = [246, 247, 250];
const TEXT_MUTED: [u8; 3] = [176, 184, 204];
const TEXT_DIM: [u8; 3] = [150, 158, 178];
const CARD_BORDER: [u8; 3] = [70, 78, 96];
const AMBER: [u8; 3] = [255, 176, 32];

enum PanelMsg {
    Show(String),
    Hide,
    Quit,
}

struct PanelText {
    caption: Option<TextMask>,
    caption_bounds: (i32, i32, i32, i32),
    badge: Option<TextMask>,
    badge_bounds: (i32, i32, i32, i32),
    summary: Option<TextMask>,
    hint: Option<TextMask>,
}

struct TaskPanelUi {
    rx: Receiver<PanelMsg>,
    hwnd: HWND,
    canvas: Option<Canvas>,
    layout: TaskPanelLayout,
    scale: f32,
    visible: bool,
    task: String,
    shown_at: Instant,
    text: Option<PanelText>,
}

/// A handle to the paused-task panel overlay thread.
pub struct TaskPanel {
    hwnd: isize,
    tx: MsgSender<PanelMsg>,
    join: Option<JoinHandle<()>>,
    thread_id: ThreadId,
}

impl TaskPanel {
    /// Start the panel UI thread and create the hidden layered window.
    pub fn spawn() -> Result<TaskPanel, String> {
        let (tx, rx) = mpsc::channel::<PanelMsg>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, String>>();
        let join = thread::Builder::new()
            .name("pilot-task-panel".to_string())
            .spawn(move || panel_thread(rx, ready_tx))
            .map_err(|e| format!("nelze spustit vlákno task panel: {e}"))?;
        let hwnd = match ready_rx.recv() {
            Ok(Ok(hwnd)) => hwnd,
            Ok(Err(err)) => {
                let _ = join.join();
                return Err(err);
            }
            Err(_) => {
                let _ = join.join();
                return Err("vlákno task panel se neočekávaně ukončilo".to_string());
            }
        };
        let thread_id = join.thread().id();
        Ok(TaskPanel {
            hwnd,
            tx: MsgSender::new(tx),
            join: Some(join),
            thread_id,
        })
    }

    /// Show the paused-task card naming `task`.
    pub fn show(&self, task: &str) {
        if self.tx.send(PanelMsg::Show(task.to_string())) {
            self.wake();
        }
    }

    /// Hide the paused-task card.
    pub fn hide(&self) {
        if self.tx.send(PanelMsg::Hide) {
            self.wake();
        }
    }

    fn wake(&self) {
        // SAFETY: `hwnd` is the panel window owned by the UI thread; it stays
        // valid until `Drop` sends `Quit` and joins the thread.
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_APP_WAKE, 0, 0);
        }
    }
}

impl Drop for TaskPanel {
    fn drop(&mut self) {
        let _ = self.tx.send(PanelMsg::Quit);
        if thread::current().id() != self.thread_id {
            self.wake();
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }
}

fn panel_thread(rx: Receiver<PanelMsg>, ready_tx: Sender<Result<isize, String>>) {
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
    let mut state = Box::new(TaskPanelUi {
        rx,
        hwnd,
        canvas: None,
        layout: task_panel_layout((0, 0, 1, 1), 1.0),
        scale: 1.0,
        visible: false,
        task: String::new(),
        shown_at: Instant::now(),
        text: None,
    });
    // SAFETY: `state` is boxed and outlives the message loop; the pointer is
    // only read from window messages on this thread.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state) as *mut TaskPanelUi as isize);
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
                "nelze registrovat třídu task panel (chyba {err})"
            ));
        }
    }
    // Display-only: WS_EX_TRANSPARENT keeps the whole panel click-through so
    // it never blocks apps underneath; WS_EX_NOACTIVATE keeps keyboard focus.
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
        return Err(format!("nelze vytvořit okno task panel (chyba {err})"));
    }
    crate::helpers::exclude_window_from_capture(hwnd);
    Ok(hwnd)
}

// SAFETY: `hwnd` is a valid window created on this thread; the state pointer is
// either null or the live `TaskPanelUi` box owned by `panel_thread`.
unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TaskPanelUi;
    match msg {
        WM_APP_WAKE => {
            if !state.is_null() {
                process_messages(&mut *state);
            }
            0
        }
        WM_TIMER if wparam == TIMER_TICK => {
            if !state.is_null() {
                let ui = &mut *state;
                ui.render_frame();
                if ui.shown_at.elapsed().as_millis() as u64 >= TASK_PANEL_FADE_IN_MS as u64 {
                    KillTimer(hwnd, TIMER_TICK);
                }
            }
            0
        }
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
                (*state).ensure_layout();
                (*state).text = None;
                (*state).render_frame();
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
unsafe fn process_messages(state: &mut TaskPanelUi) {
    let messages: Vec<PanelMsg> = state.rx.try_iter().collect();
    for msg in messages {
        match msg {
            PanelMsg::Quit => {
                KillTimer(state.hwnd, TIMER_TICK);
                DestroyWindow(state.hwnd);
                break;
            }
            PanelMsg::Hide => state.hide_now(),
            PanelMsg::Show(task) => state.show_now(&task),
        }
    }
}

impl TaskPanelUi {
    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn ensure_layout(&mut self) {
        let (work, dpi_scale) = monitor_at_cursor_or_primary();
        let layout = task_panel_layout(work, dpi_scale);
        let scale = sanitize_scale(dpi_scale);
        let recreate = match self.canvas.as_ref() {
            Some(canvas) => {
                canvas.width() != layout.window_width || canvas.height() != layout.window_height
            }
            None => true,
        };
        if (self.scale - scale).abs() > f32::EPSILON || recreate {
            self.scale = scale;
            self.text = None;
        }
        self.layout = layout;
        if recreate || self.canvas.is_none() {
            self.canvas = Canvas::new(layout.window_width, layout.window_height).ok();
        }
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn show_now(&mut self, task: &str) {
        self.ensure_layout();
        if self.canvas.is_none() {
            return;
        }
        let trimmed = task.trim();
        self.task = if trimmed.is_empty() {
            "Paused task".to_string()
        } else {
            trimmed.to_string()
        };
        self.text = None;
        self.shown_at = Instant::now();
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
        SetTimer(self.hwnd, TIMER_TICK, 33, None);
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn hide_now(&mut self) {
        KillTimer(self.hwnd, TIMER_TICK);
        if self.visible {
            self.visible = false;
            ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    fn ensure_text(&mut self) {
        if self.text.is_some() {
            return;
        }
        let s = self.scale;
        let pad_x = scale_px(18, s);
        let card_w = scale_px(TASK_PANEL_CARD_WIDTH, s);
        let max_text_w = card_w - 2 * pad_x;
        let caption = render_line(
            "PILOT · PAUSED",
            scale_px(11, s),
            WEIGHT_SEMIBOLD,
            scale_px(220, s),
            TextAlign::Left,
        );
        let caption_bounds = caption
            .as_ref()
            .and_then(|m| m.tight_bounds())
            .unwrap_or((0, 0, 0, 0));
        let badge = render_line(
            "LAST TASK",
            scale_px(10, s),
            WEIGHT_SEMIBOLD,
            scale_px(110, s),
            TextAlign::Left,
        );
        let badge_bounds = badge
            .as_ref()
            .and_then(|m| m.tight_bounds())
            .unwrap_or((0, 0, 0, 0));
        let summary = render_wrapped(
            &self.task,
            scale_px(15, s),
            WEIGHT_SEMIBOLD,
            max_text_w,
            3,
            TextAlign::Left,
        );
        let hint = render_line(
            "Play resumes · Stop turns Pilot off",
            scale_px(10, s),
            WEIGHT_REGULAR,
            max_text_w,
            TextAlign::Left,
        );
        self.text = Some(PanelText {
            caption,
            caption_bounds,
            badge,
            badge_bounds,
            summary,
            hint,
        });
    }

    // SAFETY: `self.hwnd` is a live layered window owned by the current thread.
    unsafe fn render_frame(&mut self) {
        if !self.visible {
            return;
        }
        self.ensure_text();
        let Some(canvas) = self.canvas.as_mut() else {
            return;
        };
        let Some(text) = self.text.as_ref() else {
            return;
        };
        canvas.clear();

        let s = self.scale;
        let layout = self.layout;
        let l = layout.card.left as f32;
        let t = layout.card.top as f32;
        let r = layout.card.right as f32;
        let b = layout.card.bottom as f32;
        let radius = 16.0 * s;
        let pad_x = scale_px(18, s) as f32;
        let shadow = scale_px(TASK_PANEL_SHADOW_MARGIN, s) as f32;

        // Drop shadow + amber glow + dark glass card (confirmation-card look).
        canvas.glow_rounded_rect(l, t, r, b, radius, shadow, [0, 0, 0], 0.46, 2.1);
        canvas.glow_rounded_rect(
            l + 2.0 * s,
            t + 2.0 * s,
            r - 2.0 * s,
            b - 2.0 * s,
            radius,
            10.0 * s,
            AMBER,
            0.20,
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
            mix(CARD_BORDER, AMBER, 0.34),
            0.92,
        );

        // Top row: caption with amber dot + "LAST TASK" badge on the right.
        let row_center = t + 24.0 * s;
        let dot_cx = l + pad_x + 4.0 * s;
        canvas.radial_glow(dot_cx, row_center, 9.0 * s, AMBER, 0.30, 2.0);
        canvas.fill_circle(dot_cx, row_center, 3.5 * s, AMBER, 1.0);
        if let Some(caption) = text.caption.as_ref() {
            let (x0, y0, _x1, y1) = text.caption_bounds;
            let ch = (y1 - y0).max(1) as f32;
            let tx = (l + pad_x + 14.0 * s).round() as i32;
            let ty = (row_center - ch * 0.5).round() as i32;
            canvas.composite_mask(tx - x0, ty - y0, caption, TEXT_DIM, 0.92);
        }
        if let Some(badge) = text.badge.as_ref() {
            let (x0, y0, x1, y1) = text.badge_bounds;
            let tw = (x1 - x0).max(1) as f32;
            let th = (y1 - y0).max(1) as f32;
            let badge_h = 22.0 * s;
            let pad_bh = 9.0 * s;
            let badge_w = pad_bh * 2.0 + tw;
            let badge_r = r - pad_x;
            let badge_l = badge_r - badge_w;
            let badge_t = row_center - badge_h * 0.5;
            let badge_b = badge_t + badge_h;
            canvas.fill_rounded_rect(badge_l, badge_t, badge_r, badge_b, badge_h * 0.5, AMBER, 0.14);
            canvas.stroke_rounded_rect(
                badge_l,
                badge_t,
                badge_r,
                badge_b,
                badge_h * 0.5,
                1.0 * s,
                AMBER,
                0.58,
            );
            let text_color = mix(AMBER, [255, 255, 255], 0.55);
            let tx = (badge_l + pad_bh).round() as i32;
            let ty = (row_center - th * 0.5).round() as i32;
            canvas.composite_mask(tx - x0, ty - y0, badge, text_color, 0.98);
        }

        // Task text (up to 3 wrapped lines).
        if let Some(summary) = text.summary.as_ref() {
            canvas.composite_mask(
                (l + pad_x).round() as i32,
                (t + 44.0 * s).round() as i32,
                summary,
                TEXT_PRIMARY,
                0.97,
            );
        }

        // Footer hint matching the pill's Play / Stop controls.
        if let Some(hint) = text.hint.as_ref() {
            canvas.composite_mask(
                (l + pad_x).round() as i32,
                (t + 112.0 * s).round() as i32,
                hint,
                TEXT_MUTED,
                0.86,
            );
        }

        // Fade-in + style opacity.
        let elapsed = self.shown_at.elapsed().as_millis() as u64;
        let fade = (elapsed as f32 / TASK_PANEL_FADE_IN_MS as f32).clamp(0.0, 1.0);
        let alpha = 0.97 * ease_out_cubic(fade);
        if alpha < 1.0 {
            canvas.scale_alpha(alpha);
        }

        present_layered(self.hwnd, canvas, layout.window_x, layout.window_y);
    }
}
