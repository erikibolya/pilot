//! Windows implementation of the structured question / multiple-choice card.

use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle, ThreadId};

use tokio::sync::oneshot;
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassExW, SetCursor,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, UnregisterClassW, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, HTCLIENT, HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW, IDC_HAND,
    MA_NOACTIVATE, MSG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, WM_APP,
    WM_CAPTURECHANGED, WM_DESTROY, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST, WM_PAINT, WM_SETCURSOR,
    WM_SETTINGCHANGE, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

use super::{choice_layout, resolve_choice_answer, ChoiceLayout};
use crate::display::monitor_at_cursor_or_primary;
use crate::helpers::{scale_px, to_wide_nul};
use crate::overlay::{
    default_confirm_style, effective_overlay_scale, mix_rgb, sanitize_overlay_style, OverlayStyle,
};
use crate::render::{
    present_layered, render_line, render_wrapped, Canvas, MsgSender, TextAlign, TextMask,
    WEIGHT_REGULAR, WEIGHT_SEMIBOLD,
};

const CLASS_NAME: &str = "PilotChoicePanelWnd";
const WM_APP_WAKE: u32 = WM_APP + 16;

const TEXT_PRIMARY: [u8; 3] = [246, 247, 250];
const TEXT_MUTED: [u8; 3] = [176, 184, 204];
const TEXT_DIM: [u8; 3] = [150, 158, 178];
const CARD_BORDER: [u8; 3] = [70, 78, 96];
const AMBER: [u8; 3] = [255, 176, 32];

enum ChoiceMsg {
    Ask {
        question: String,
        options: Vec<String>,
        reply: oneshot::Sender<String>,
    },
    AnswerText(String),
    CancelCurrent,
    SetStyle(OverlayStyle),
    Quit,
}

struct PendingChoice {
    reply: Option<oneshot::Sender<String>>,
    question: String,
    options: Vec<String>,
    hover: Option<usize>,
    pressed: Option<usize>,
}

struct ChoiceText {
    caption: Option<TextMask>,
    caption_bounds: (i32, i32, i32, i32),
    question: Option<TextMask>,
    hint: Option<TextMask>,
    letters: Vec<Option<TextMask>>,
    labels: Vec<Option<TextMask>>,
}

struct ChoiceUi {
    rx: Receiver<ChoiceMsg>,
    hwnd: HWND,
    canvas: Option<Canvas>,
    layout: ChoiceLayout,
    scale: f32,
    visible: bool,
    pending: Option<PendingChoice>,
    text: Option<ChoiceText>,
    style: OverlayStyle,
    active: Arc<AtomicBool>,
}

/// A handle to the structured question card window.
pub struct ChoicePanel {
    hwnd: isize,
    tx: MsgSender<ChoiceMsg>,
    active: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    thread_id: ThreadId,
}

impl ChoicePanel {
    pub fn spawn() -> Result<ChoicePanel, String> {
        let (tx, rx) = mpsc::channel::<ChoiceMsg>();
        let active = Arc::new(AtomicBool::new(false));
        let ui_active = active.clone();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, String>>();
        let join = thread::Builder::new()
            .name("pilot-choice-panel".to_string())
            .spawn(move || choice_thread(rx, ready_tx, ui_active))
            .map_err(|e| format!("nelze spustit vlákno choice panelu: {e}"))?;
        let hwnd = match ready_rx.recv() {
            Ok(Ok(hwnd)) => hwnd,
            Ok(Err(err)) => {
                let _ = join.join();
                return Err(err);
            }
            Err(_) => {
                let _ = join.join();
                return Err("vlákno choice panelu se neočekávaně ukončilo".to_string());
            }
        };
        let thread_id = join.thread().id();
        Ok(ChoicePanel {
            hwnd,
            tx: MsgSender::new(tx),
            active,
            join: Some(join),
            thread_id,
        })
    }

    /// Show the question card and return a receiver resolved with the chosen
    /// option text or a custom answer.
    pub fn ask(
        &self,
        question: &str,
        options: &[String],
    ) -> Result<oneshot::Receiver<String>, String> {
        if options.len() < 2 || options.len() > 6 {
            return Err("otázka potřebuje 2 až 6 možností".to_string());
        }
        let (reply, rx) = oneshot::channel();
        if !self.tx.send(ChoiceMsg::Ask {
            question: question.trim().to_string(),
            options: options.iter().map(|o| o.trim().to_string()).collect(),
            reply,
        }) {
            return Err("okno otázky není dostupné".to_string());
        }
        self.wake();
        Ok(rx)
    }

    /// Submit a dictated/typed answer; ignored when no question is pending.
    pub fn submit_answer(&self, text: &str) {
        if self.tx.send(ChoiceMsg::AnswerText(text.to_string())) {
            self.wake();
        }
    }

    /// Cancel/hide the pending question without resolving it.
    pub fn cancel_current(&self) {
        if self.tx.send(ChoiceMsg::CancelCurrent) {
            self.wake();
        }
    }

    /// True while a question is waiting for an answer.
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    pub fn set_style(&self, style: OverlayStyle) {
        if self
            .tx
            .send(ChoiceMsg::SetStyle(sanitize_overlay_style(style)))
        {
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

impl Drop for ChoicePanel {
    fn drop(&mut self) {
        let _ = self.tx.send(ChoiceMsg::Quit);
        if thread::current().id() != self.thread_id {
            self.wake();
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }
}

fn choice_thread(
    rx: Receiver<ChoiceMsg>,
    ready_tx: Sender<Result<isize, String>>,
    active: Arc<AtomicBool>,
) {
    crate::ensure_dpi_awareness();
    // SAFETY: called on the dedicated UI thread.
    let hwnd = match unsafe { create_window() } {
        Ok(hwnd) => hwnd,
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            return;
        }
    };
    let mut state = Box::new(ChoiceUi {
        rx,
        hwnd,
        canvas: None,
        layout: choice_layout((0, 0, 1, 1), 1.0, default_confirm_style(), 2),
        scale: 1.0,
        visible: false,
        pending: None,
        text: None,
        style: default_confirm_style(),
        active,
    });
    // SAFETY: boxed state outlives the message loop; pointer only read here.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state) as *mut ChoiceUi as isize);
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
                "nelze registrovat třídu choice panelu (chyba {err})"
            ));
        }
    }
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
        return Err(format!("nelze vytvořit okno choice panelu (chyba {err})"));
    }
    crate::helpers::exclude_window_from_capture(hwnd);
    Ok(hwnd)
}

fn mouse_pos(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam & 0xFFFF) as i16 as i32;
    let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

// SAFETY: window proc on this thread; state pointer null or live ChoiceUi.
unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ChoiceUi;
    match msg {
        WM_APP_WAKE => {
            if !state.is_null() {
                process_messages(&mut *state);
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
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_NCHITTEST => {
            if !state.is_null() && (*state).visible {
                let sx = (lparam & 0xFFFF) as i16 as i32;
                let sy = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let layout = &(*state).layout;
                if layout
                    .card
                    .contains(sx - layout.window_x, sy - layout.window_y)
                {
                    return HTCLIENT as LRESULT;
                }
            }
            HTTRANSPARENT as LRESULT
        }
        WM_SETCURSOR => {
            if !state.is_null()
                && (*state).visible
                && (*state)
                    .pending
                    .as_ref()
                    .map(|p| p.hover.is_some())
                    .unwrap_or(false)
            {
                // SAFETY: IDC_HAND is a shared system cursor.
                SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                return 1;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            if !state.is_null() {
                (*state).on_mouse_move(mouse_pos(lparam));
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
                let had = (*state)
                    .pending
                    .as_mut()
                    .and_then(|p| p.pressed.take())
                    .is_some();
                if had {
                    (*state).render_frame();
                }
            }
            0
        }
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

// SAFETY: live UI-thread state for state.hwnd.
unsafe fn process_messages(state: &mut ChoiceUi) {
    let messages: Vec<ChoiceMsg> = state.rx.try_iter().collect();
    for msg in messages {
        match msg {
            ChoiceMsg::Quit => {
                state.hide_now();
                DestroyWindow(state.hwnd);
                break;
            }
            ChoiceMsg::SetStyle(style) => {
                let style = sanitize_overlay_style(style);
                if state.style != style {
                    state.style = style;
                    state.ensure_layout();
                    state.text = None;
                    if state.visible {
                        state.render_frame();
                    }
                }
            }
            ChoiceMsg::CancelCurrent => state.hide_now(),
            ChoiceMsg::AnswerText(text) => {
                if let Some(pending) = state.pending.take() {
                    let answer = resolve_choice_answer(&pending.options, &text);
                    state.hide_now();
                    if let Some(reply) = pending.reply {
                        let _ = reply.send(answer);
                    }
                }
            }
            ChoiceMsg::Ask {
                question,
                options,
                reply,
            } => state.ask_now(question, options, reply),
        }
    }
}

impl ChoiceUi {
    fn ensure_layout(&mut self) {
        let (work, dpi_scale) = monitor_at_cursor_or_primary();
        let count = self
            .pending
            .as_ref()
            .map(|p| p.options.len())
            .unwrap_or(2);
        let layout = choice_layout(work, dpi_scale, self.style, count);
        let scale = effective_overlay_scale(dpi_scale, self.style.scale);
        self.scale = scale;
        let recreate = match self.canvas.as_ref() {
            Some(canvas) => {
                canvas.width() != layout.window_width || canvas.height() != layout.window_height
            }
            None => true,
        };
        if recreate {
            self.canvas = unsafe { Canvas::new(layout.window_width, layout.window_height) }.ok();
        }
        self.layout = layout;
    }

    fn ensure_text(&mut self) {
        if self.text.is_some() {
            return;
        }
        let Some(pending) = self.pending.as_ref() else {
            return;
        };
        let s = self.scale;
        let pad_x = scale_px(18, s);
        let card_w = self.layout.card.width();
        let max_text_w = (card_w - 2 * pad_x).max(scale_px(80, s));
        let caption = render_line(
            "PILOT · QUESTION",
            scale_px(11, s),
            WEIGHT_SEMIBOLD,
            scale_px(240, s),
            TextAlign::Left,
        );
        let caption_bounds = caption
            .as_ref()
            .and_then(|m| m.tight_bounds())
            .unwrap_or((0, 0, 0, 0));
        let question = render_wrapped(
            &pending.question,
            scale_px(15, s),
            WEIGHT_SEMIBOLD,
            max_text_w,
            2,
            TextAlign::Left,
        );
        let hint = render_line(
            "Click an option or say A / B / … or dictate a custom answer",
            scale_px(10, s),
            WEIGHT_REGULAR,
            max_text_w,
            TextAlign::Left,
        );
        let mut letters = Vec::with_capacity(pending.options.len());
        let mut labels = Vec::with_capacity(pending.options.len());
        let label_w = (self.layout.options.first().map(|r| r.width()).unwrap_or(card_w)
            - scale_px(54, s))
        .max(scale_px(60, s));
        for (index, option) in pending.options.iter().enumerate() {
            let letter = ((b'A' + index as u8) as char).to_string();
            letters.push(render_line(
                &letter,
                scale_px(13, s),
                WEIGHT_SEMIBOLD,
                scale_px(20, s),
                TextAlign::Center,
            ));
            labels.push(render_line(
                option,
                scale_px(13, s),
                WEIGHT_REGULAR,
                label_w,
                TextAlign::Left,
            ));
        }
        self.text = Some(ChoiceText {
            caption,
            caption_bounds,
            question,
            hint,
            letters,
            labels,
        });
    }

    // SAFETY: live window on current thread.
    unsafe fn ask_now(
        &mut self,
        question: String,
        options: Vec<String>,
        reply: oneshot::Sender<String>,
    ) {
        // Replace any previous pending question without resolving it.
        self.active.store(false, Ordering::SeqCst);
        self.pending = Some(PendingChoice {
            reply: Some(reply),
            question,
            options,
            hover: None,
            pressed: None,
        });
        self.ensure_layout();
        if self.canvas.is_none() {
            self.hide_now();
            return;
        }
        self.text = None;
        self.visible = true;
        self.active.store(true, Ordering::SeqCst);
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
    }

    // SAFETY: live window on current thread.
    unsafe fn hide_now(&mut self) {
        self.pending = None;
        self.text = None;
        self.visible = false;
        self.active.store(false, Ordering::SeqCst);
        ShowWindow(self.hwnd, SW_HIDE);
    }

    // SAFETY: live window on current thread.
    unsafe fn resolve(&mut self, index: usize) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let answer = pending
            .options
            .get(index)
            .cloned()
            .unwrap_or_default();
        self.hide_now();
        if let Some(reply) = pending.reply {
            let _ = reply.send(answer);
        }
    }

    fn hit_option(layout: &ChoiceLayout, x: i32, y: i32) -> Option<usize> {
        layout
            .options
            .iter()
            .position(|rect| rect.contains(x, y))
    }

    // SAFETY: live window on current thread.
    unsafe fn on_mouse_move(&mut self, (x, y): (i32, i32)) {
        if !self.visible {
            return;
        }
        let hit = Self::hit_option(&self.layout, x, y);
        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        if pending.hover != hit {
            pending.hover = hit;
            self.render_frame();
        }
    }

    // SAFETY: live window on current thread.
    unsafe fn on_mouse_down(&mut self, (x, y): (i32, i32)) {
        if !self.visible {
            return;
        }
        let hit = Self::hit_option(&self.layout, x, y);
        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        if let Some(index) = hit {
            pending.pressed = Some(index);
            pending.hover = Some(index);
            SetCapture(self.hwnd);
            self.render_frame();
        }
    }

    // SAFETY: live window on current thread.
    unsafe fn on_mouse_up(&mut self, (x, y): (i32, i32)) {
        let hit = Self::hit_option(&self.layout, x, y);
        let pressed = self.pending.as_mut().and_then(|p| p.pressed.take());
        if GetCapture() == self.hwnd {
            ReleaseCapture();
        }
        match (pressed, hit) {
            (Some(p), Some(r)) if p == r => self.resolve(p),
            _ => self.render_frame(),
        }
    }

    // SAFETY: live layered window on current thread.
    unsafe fn render_frame(&mut self) {
        self.ensure_text();
        let Some(canvas) = self.canvas.as_mut() else {
            return;
        };
        let (Some(text), Some(pending)) = (self.text.as_ref(), self.pending.as_ref()) else {
            return;
        };
        canvas.clear();
        let s = self.scale;
        let layout = self.layout.clone();
        let card = layout.card;
        let l = card.left as f32;
        let t = card.top as f32;
        let r = card.right as f32;
        let b = card.bottom as f32;
        let radius = 16.0 * s;
        let shadow = scale_px(super::CHOICE_SHADOW_MARGIN, s) as f32;
        let pad_x = scale_px(18, s) as f32;

        canvas.glow_rounded_rect(l, t, r, b, radius, shadow, [0, 0, 0], 0.44, 2.0);
        canvas.glow_rounded_rect(
            l + 2.0 * s,
            t + 2.0 * s,
            r - 2.0 * s,
            b - 2.0 * s,
            radius,
            10.0 * s,
            AMBER,
            0.18,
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
            mix_rgb(CARD_BORDER, AMBER, 0.30),
            0.92,
        );

        // Caption row.
        let row_center = t + 24.0 * s;
        let dot_cx = l + pad_x + 4.0 * s;
        canvas.radial_glow(dot_cx, row_center, 9.0 * s, AMBER, 0.28, 2.0);
        canvas.fill_circle(dot_cx, row_center, 3.5 * s, AMBER, 1.0);
        if let Some(caption) = text.caption.as_ref() {
            let (x0, y0, _x1, y1) = text.caption_bounds;
            let ch = (y1 - y0).max(1) as f32;
            let tx = (l + pad_x + 14.0 * s).round() as i32;
            let ty = (row_center - ch * 0.5).round() as i32;
            canvas.composite_mask(tx - x0, ty - y0, caption, TEXT_DIM, 0.92);
        }

        // Question text (up to 2 lines).
        if let Some(question) = text.question.as_ref() {
            canvas.composite_mask(
                (l + pad_x).round() as i32,
                (t + 38.0 * s).round() as i32,
                question,
                TEXT_PRIMARY,
                0.97,
            );
        }

        // Option rows.
        for (index, rect) in layout.options.iter().enumerate() {
            let hovered = pending.hover == Some(index);
            let pressed = pending.pressed == Some(index) && hovered;
            let rl = rect.left as f32;
            let rt = rect.top as f32;
            let rr = rect.right as f32;
            let rb = rect.bottom as f32;
            let row_radius = (rb - rt) * 0.28;
            let fill_alpha = if pressed {
                0.20
            } else if hovered {
                0.12
            } else {
                0.055
            };
            canvas.fill_rounded_rect(rl, rt, rr, rb, row_radius, [255, 255, 255], fill_alpha);
            canvas.stroke_rounded_rect(
                rl + 0.6 * s,
                rt + 0.6 * s,
                rr - 0.6 * s,
                rb - 0.6 * s,
                row_radius,
                1.1 * s,
                if hovered { AMBER } else { CARD_BORDER },
                if hovered { 0.72 } else { 0.72 },
            );
            let cy = (rt + rb) * 0.5;
            let badge_cx = rl + 24.0 * s;
            canvas.fill_circle(
                badge_cx,
                cy,
                13.0 * s,
                if hovered { AMBER } else { [255, 255, 255] },
                if hovered { 0.22 } else { 0.08 },
            );
            if let Some(letter) = text.letters.get(index).and_then(|m| m.as_ref()) {
                let lw = letter.tight_bounds().map(|b| b.2 - b.0).unwrap_or(letter.width);
                let lh = letter.tight_bounds().map(|b| b.3 - b.1).unwrap_or(letter.height);
                let lx = (badge_cx - lw as f32 * 0.5).round() as i32;
                let ly = (cy - lh as f32 * 0.5).round() as i32;
                let (x0, y0, _, _) = letter.tight_bounds().unwrap_or((0, 0, 0, 0));
                canvas.composite_mask(
                    lx - x0,
                    ly - y0,
                    letter,
                    if hovered { AMBER } else { TEXT_PRIMARY },
                    0.96,
                );
            }
            if let Some(label) = text.labels.get(index).and_then(|m| m.as_ref()) {
                let bounds = label.tight_bounds().unwrap_or((0, 0, label.width, label.height));
                let lh = (bounds.3 - bounds.1).max(1) as f32;
                let tx = (rl + 46.0 * s).round() as i32;
                let ty = (cy - lh * 0.5).round() as i32;
                canvas.composite_mask(tx - bounds.0, ty - bounds.1, label, TEXT_PRIMARY, 0.95);
            }
        }

        // Footer hint.
        if let Some(hint) = text.hint.as_ref() {
            canvas.composite_mask(
                (l + pad_x).round() as i32,
                (b - 25.0 * s).round() as i32,
                hint,
                TEXT_MUTED,
                0.86,
            );
        }

        let alpha = self.style.opacity;
        if alpha < 1.0 {
            canvas.scale_alpha(alpha);
        }
        present_layered(self.hwnd, canvas, layout.window_x, layout.window_y);
    }
}

