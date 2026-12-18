//! Windows implementation of the control frame overlay.
//!
//! A dedicated UI thread owns one hidden, top-most, click-through,
//! non-activating layered popup spanning the entire virtual screen
//! (all monitors). The colored glow border and the bottom-centre label are
//! rasterised in software into a premultiplied BGRA DIB and presented with
//! `UpdateLayeredWindow(ULW_ALPHA)`. Only the border strips and the label are
//! drawn each frame, so full-screen animation stays cheap.

use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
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
    border_alpha, clamp_frame_opacity, edge_color, frame_intensity, frame_thickness_px, label_for,
    label_position, palette_for_style, ControlFrameState, FramePalette, FRAME_OPACITY_DEFAULT,
    FRAME_TICK_MS,
};
use crate::helpers::{scale_px, to_wide_nul};
use crate::overlay::{sanitize_control_frame_style, ControlFrameStyle};
use crate::render::{
    mix, present_layered, primary_screen_size, render_line, screen_scale, virtual_screen_rect,
    Canvas, MsgSender, TextAlign, TextMask, WEIGHT_MEDIUM,
};

const CLASS_NAME: &str = "PilotControlFrameWnd";
/// Wake-up message posted by the public handle to the UI thread.
const WM_APP_WAKE: u32 = WM_APP + 12;
/// Animation timer id.
const TIMER_TICK: usize = 1;
const TEXT_COLOR: [u8; 3] = [246, 247, 250];

enum FrameMsg {
    Show(ControlFrameState),
    Hide,
    Refresh,
    SetStyle(ControlFrameStyle),
    Quit,
}

struct LabelCache {
    mask: TextMask,
    bounds: (i32, i32, i32, i32),
}

struct FrameUi {
    rx: Receiver<FrameMsg>,
    hwnd: HWND,
    canvas: Option<Canvas>,
    virtual_rect: (i32, i32, i32, i32),
    primary_size: (i32, i32),
    scale: f32,
    visible: bool,
    state: ControlFrameState,
    mode_at: Instant,
    label: Option<LabelCache>,
    opacity: Arc<AtomicU32>,
    style: ControlFrameStyle,
}

/// A handle to the control frame overlay thread.
pub struct ControlFrame {
    hwnd: isize,
    tx: MsgSender<FrameMsg>,
    opacity: Arc<AtomicU32>,
    join: Option<JoinHandle<()>>,
    thread_id: ThreadId,
}

impl ControlFrame {
    /// Start the overlay UI thread and create the hidden full-screen layered
    /// window covering the virtual screen.
    pub fn spawn() -> Result<ControlFrame, String> {
        let (tx, rx) = mpsc::channel::<FrameMsg>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, String>>();
        let opacity = Arc::new(AtomicU32::new(FRAME_OPACITY_DEFAULT.to_bits()));
        let thread_opacity = Arc::clone(&opacity);
        let join = thread::Builder::new()
            .name("pilot-control-frame".to_string())
            .spawn(move || frame_thread(rx, ready_tx, thread_opacity))
            .map_err(|e| format!("nelze spustit vlákno control frame: {e}"))?;
        let hwnd = match ready_rx.recv() {
            Ok(Ok(hwnd)) => hwnd,
            Ok(Err(err)) => {
                let _ = join.join();
                return Err(err);
            }
            Err(_) => {
                let _ = join.join();
                return Err("vlákno control frame se neočekávaně ukončilo".to_string());
            }
        };
        let thread_id = join.thread().id();
        Ok(ControlFrame {
            hwnd,
            tx: MsgSender::new(tx),
            opacity,
            join: Some(join),
            thread_id,
        })
    }

    /// Show the glow frame around the virtual screen in `state`.
    pub fn show(&self, state: ControlFrameState) {
        if self.tx.send(FrameMsg::Show(state)) {
            self.wake();
        }
    }

    /// Hide the frame right away.
    pub fn hide(&self) {
        if self.tx.send(FrameMsg::Hide) {
            self.wake();
        }
    }

    /// Set the opacity multiplier of the rendered border and label, clamped
    /// to `0.2..=1.0` (`0.85` by default). Thread-safe; a visible frame is
    /// re-rendered immediately.
    pub fn set_opacity(&self, opacity: f32) {
        let opacity = clamp_frame_opacity(opacity);
        self.opacity.store(opacity.to_bits(), Ordering::Relaxed);
        if self.tx.send(FrameMsg::Refresh) {
            self.wake();
        }
    }

    /// Set the control-frame style (optional colour override and glow
    /// thickness multiplier, clamped to `0.5..=2.0`). Thread-safe; a visible
    /// frame is re-rendered immediately.
    pub fn set_style(&self, style: ControlFrameStyle) {
        let style = sanitize_control_frame_style(style);
        if self.tx.send(FrameMsg::SetStyle(style)) {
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

impl Drop for ControlFrame {
    fn drop(&mut self) {
        let _ = self.tx.send(FrameMsg::Quit);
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

fn frame_thread(
    rx: Receiver<FrameMsg>,
    ready_tx: Sender<Result<isize, String>>,
    opacity: Arc<AtomicU32>,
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
    let mut state = Box::new(FrameUi {
        rx,
        hwnd,
        canvas: None,
        virtual_rect: (0, 0, 1, 1),
        primary_size: (1, 1),
        scale: 1.0,
        visible: false,
        state: ControlFrameState::Guide,
        mode_at: Instant::now(),
        label: None,
        opacity,
        style: ControlFrameStyle::default(),
    });
    // SAFETY: `state` is boxed and outlives the message loop; the pointer is
    // only read from window messages on this thread.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state) as *mut FrameUi as isize);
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
                "nelze registrovat třídu control frame (chyba {err})"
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
        return Err(format!("nelze vytvořit okno control frame (chyba {err})"));
    }
    crate::helpers::exclude_window_from_capture(hwnd);
    Ok(hwnd)
}

// SAFETY: `hwnd` is a valid window created on this thread; the state pointer is
// either null or the live `FrameUi` box owned by `frame_thread`.
unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut FrameUi;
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
unsafe fn process_messages(state: &mut FrameUi) {
    let messages: Vec<FrameMsg> = state.rx.try_iter().collect();
    for msg in messages {
        match msg {
            FrameMsg::Quit => {
                KillTimer(state.hwnd, TIMER_TICK);
                DestroyWindow(state.hwnd);
                break;
            }
            FrameMsg::Hide => state.hide_now(),
            FrameMsg::Show(mode) => state.show_now(mode),
            FrameMsg::Refresh => {
                if state.visible && state.canvas.is_some() {
                    state.render_frame();
                }
            }
            FrameMsg::SetStyle(style) => state.set_style(style),
        }
    }
}

impl FrameUi {
    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn ensure_layout(&mut self) {
        let rect = virtual_screen_rect();
        let primary = primary_screen_size();
        let scale = screen_scale();
        let recreate = match self.canvas.as_ref() {
            Some(canvas) => canvas.width() != rect.2 || canvas.height() != rect.3,
            None => true,
        };
        if recreate {
            self.canvas = Canvas::new(rect.2, rect.3).ok();
        }
        if self.virtual_rect != rect || (self.scale - scale).abs() > f32::EPSILON {
            self.label = None;
        }
        self.virtual_rect = rect;
        self.primary_size = primary;
        self.scale = scale;
    }

    fn ensure_label(&mut self) {
        if self.label.is_some() {
            return;
        }
        let font_px = scale_px(14, self.scale);
        let max_width = (self.primary_size.0 - scale_px(80, self.scale)).max(120);
        if let Some(mask) = render_line(
            label_for(self.state),
            font_px,
            WEIGHT_MEDIUM,
            max_width,
            TextAlign::Left,
        ) {
            if let Some(bounds) = mask.tight_bounds() {
                self.label = Some(LabelCache { mask, bounds });
            }
        }
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn show_now(&mut self, state: ControlFrameState) {
        self.ensure_layout();
        if self.canvas.is_none() {
            return;
        }
        if self.state != state || !self.visible {
            self.state = state;
            self.label = None;
            self.mode_at = Instant::now();
        }
        if !self.visible {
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
            SetTimer(self.hwnd, TIMER_TICK, FRAME_TICK_MS, None);
        } else {
            self.render_frame();
        }
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn hide_now(&mut self) {
        KillTimer(self.hwnd, TIMER_TICK);
        if self.visible {
            self.visible = false;
            ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    // SAFETY: `self.hwnd` is a live window owned by the current thread.
    unsafe fn set_style(&mut self, style: ControlFrameStyle) {
        let style = sanitize_control_frame_style(style);
        if self.style != style {
            self.style = style;
            if self.visible && self.canvas.is_some() {
                self.render_frame();
            }
        }
    }

    // SAFETY: `self.hwnd` is a live layered window owned by the current thread.
    unsafe fn render_frame(&mut self) {
        self.ensure_label();
        let opacity =
            clamp_frame_opacity(f32::from_bits(self.opacity.load(Ordering::Relaxed)));
        let Some(canvas) = self.canvas.as_mut() else {
            return;
        };
        canvas.clear();
        let (vx, vy, vw, vh) = self.virtual_rect;
        let s = self.scale;
        let palette = palette_for_style(self.state, self.style);
        let elapsed = self.mode_at.elapsed().as_millis() as u64;
        let intensity = frame_intensity(self.state, elapsed);
        let thickness = frame_thickness_px(self.style, s)
            .min(vw / 2)
            .min(vh / 2)
            .max(1);
        draw_border(canvas, vw, vh, thickness, palette, intensity);

        if let Some(label) = self.label.as_ref() {
            let (bx0, by0, bx1, by1) = label.bounds;
            let text_w = (bx1 - bx0).max(1);
            let text_h = (by1 - by0).max(1);
            let pad_h = scale_px(14, s);
            let pad_v = scale_px(8, s);
            let dot_px = scale_px(7, s);
            let gap = scale_px(8, s);
            let pill_w = pad_h + dot_px + gap + text_w + pad_h;
            let pill_h = (text_h + 2 * pad_v).max(scale_px(30, s));
            let (pill_x, pill_y) =
                label_position(self.virtual_rect, self.primary_size, pill_w, pill_h, s);
            let pl = pill_x as f32;
            let pt = pill_y as f32;
            let pr = pl + pill_w as f32;
            let pb = pt + pill_h as f32;
            let radius = pill_h as f32 * 0.5;
            let accent = mix(palette.primary, [255, 255, 255], 0.12);

            canvas.glow_rounded_rect(pl, pt, pr, pb, radius, 12.0 * s, [0, 0, 0], 0.36, 2.0);
            canvas.fill_rounded_rect_v(
                pl,
                pt,
                pr,
                pb,
                radius,
                [24, 27, 36],
                [15, 17, 24],
                0.92,
            );
            canvas.stroke_rounded_rect(pl, pt, pr, pb, radius, 1.2 * s, accent, 0.62);
            let dot_cx = pl + pad_h as f32 + dot_px as f32 * 0.5;
            let dot_cy = pt + pill_h as f32 * 0.5;
            canvas.radial_glow(dot_cx, dot_cy, 10.0 * s, palette.primary, 0.34, 2.0);
            canvas.fill_circle(dot_cx, dot_cy, dot_px as f32 * 0.5, palette.primary, 1.0);
            let tx = (pl + pad_h as f32 + dot_px as f32 + gap as f32).round() as i32 - bx0;
            let ty = (pt + (pill_h as f32 - text_h as f32) * 0.5).round() as i32 - by0;
            canvas.composite_mask(tx, ty, &label.mask, TEXT_COLOR, 0.96);
        }

        // Scale the alpha of the rendered border and label together.
        if opacity < 1.0 {
            canvas.scale_alpha(opacity);
        }
        present_layered(self.hwnd, canvas, vx, vy);
    }
}

// SAFETY: pure drawing into the private software canvas.
unsafe fn relayout(state: &mut FrameUi) {
    state.ensure_layout();
    if state.visible && state.canvas.is_some() {
        state.render_frame();
    }
}

/// Draw the gradient glow border strips into the cleared canvas. Pixels in the
/// strips never overlap, so they are written directly.
fn draw_border(
    canvas: &mut Canvas,
    w: i32,
    h: i32,
    thickness: i32,
    palette: FramePalette,
    intensity: f32,
) {
    if w < 2 || h < 2 || thickness <= 0 || intensity <= 0.0 {
        return;
    }
    let t = thickness.min(w / 2).min(h / 2).max(1);
    let tf = t as f32;
    let profile: Vec<f32> = (0..t)
        .map(|d| border_alpha(d as f32, tf) * intensity)
        .collect();
    let colors_x: Vec<[u8; 3]> = (0..w)
        .map(|x| edge_color(palette, x as f32 / (w.max(2) - 1) as f32))
        .collect();
    let colors_y: Vec<[u8; 3]> = (0..h)
        .map(|y| edge_color(palette, y as f32 / (h.max(2) - 1) as f32))
        .collect();

    // Top and bottom strips.
    for d in 0..t {
        let a = profile[d as usize];
        if a <= 0.002 {
            continue;
        }
        let y_top = d;
        let y_bottom = h - 1 - d;
        for x in 0..w {
            let c = colors_x[x as usize];
            canvas.set_px(x, y_top, c, a);
            if y_bottom != y_top {
                canvas.set_px(x, y_bottom, c, a);
            }
        }
    }
    // Left and right strips between the top and bottom strips.
    for d in 0..t {
        let a = profile[d as usize];
        if a <= 0.002 {
            continue;
        }
        let x_left = d;
        let x_right = w - 1 - d;
        for y in t..(h - t) {
            let c = colors_y[y as usize];
            canvas.set_px(x_left, y, c, a);
            if x_right != x_left {
                canvas.set_px(x_right, y, c, a);
            }
        }
    }
}
