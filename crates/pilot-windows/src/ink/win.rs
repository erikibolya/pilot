//! Windows guide-ink overlay.
//!
//! A dedicated UI thread owns a transparent, top-most, click-through,
//! non-activating layered popup (`WS_POPUP` + `WS_EX_LAYERED |
//! WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW |
//! WS_EX_NOACTIVATE`) that spans the whole virtual screen. Ink is rasterised
//! in software into a 32-bit premultiplied BGRA DIB section (top-down) and
//! presented with `UpdateLayeredWindow(ULW_ALPHA)`; GDI is used only to
//! rasterise anti-aliased label text into a grayscale coverage mask.
//!
//! Why software rasterisation: GDI drawing calls do not maintain the alpha
//! channel of a 32-bit DIB, so a shapes-on-DIB approach would come out
//! transparent under `UpdateLayeredWindow`. Drawing into our own pixel buffer
//! gives per-pixel alpha, anti-aliased edges and translucent highlight fills
//! without GDI+ or Direct2D.

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle, ThreadId};

use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW, GetDC,
    GetTextExtentPoint32W, ReleaseDC, SelectObject, SetBkColor, SetBkMode, SetTextColor,
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    BLENDFUNCTION, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_LEFT, DT_NOPREFIX,
    DT_SINGLELINE, DT_TOP, FF_DONTCARE, FW_BOLD, HBITMAP, HDC, HFONT, HGDIOBJ, OPAQUE,
    OUT_DEFAULT_PRECIS, VARIABLE_PITCH,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetSystemMetrics, GetWindowLongPtrW, KillTimer, LoadCursorW, PostMessageW, PostQuitMessage,
    RegisterClassExW, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    UnregisterClassW, UpdateLayeredWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HTTRANSPARENT,
    HWND_TOPMOST, IDC_ARROW, MA_NOACTIVATE, MSG, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_APP, WM_DESTROY, WM_DISPLAYCHANGE,
    WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use super::{
    arrow_head_points, distance_to_segment, label_placement, rounded_rect_sdf, InkItem, InkRect,
    INK_ACCENT, INK_AUTO_CLEAR_MS, INK_OUTLINE, INK_TEXT,
};
use crate::helpers::{rgb, to_wide, to_wide_nul};

const CLASS_NAME: &str = "PilotInkOverlayWnd";
const FONT_FACE: &str = "Segoe UI";
/// Wake-up message posted by `InkOverlay::draw` / `clear` / `Drop`.
const WM_APP_WAKE: u32 = WM_APP + 2;
/// Auto-clear timer id.
const TIMER_ID: usize = 1;

const LABEL_FONT_PX: i32 = 20;
const LABEL_PAD_H: i32 = 12;
const LABEL_PAD_V: i32 = 6;
const LABEL_GAP: i32 = 18;
const LABEL_MARGIN: i32 = 8;
/// Labels longer than this are shortened before measuring/rendering.
const LABEL_MAX_CHARS: usize = 80;

enum InkMsg {
    Draw(InkItem),
    Clear,
    Quit,
}

struct InkState {
    rx: Receiver<InkMsg>,
    hwnd: HWND,
    canvas: Option<Canvas>,
    items: Vec<InkItem>,
    visible: bool,
}

/// A handle to the guide-ink overlay thread.
pub struct InkOverlay {
    hwnd: isize,
    tx: Sender<InkMsg>,
    join: Option<JoinHandle<()>>,
    thread_id: ThreadId,
}

impl InkOverlay {
    /// Start the overlay thread and create the hidden layered window.
    pub fn spawn() -> Result<InkOverlay, String> {
        let (tx, rx) = mpsc::channel::<InkMsg>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, String>>();
        let join = thread::Builder::new()
            .name("pilot-ink".to_string())
            .spawn(move || ink_thread(rx, ready_tx))
            .map_err(|e| format!("nelze spustit vlákno ink overlay: {e}"))?;
        let hwnd = match ready_rx.recv() {
            Ok(Ok(hwnd)) => hwnd,
            Ok(Err(err)) => {
                let _ = join.join();
                return Err(err);
            }
            Err(_) => {
                let _ = join.join();
                return Err("vlákno ink overlay se neočekávaně ukončilo".to_string());
            }
        };
        let thread_id = join.thread().id();
        Ok(InkOverlay {
            hwnd,
            tx,
            join: Some(join),
            thread_id,
        })
    }

    /// Draw one ink item; it persists until `clear` or the auto-clear timer.
    pub fn draw(&self, item: InkItem) {
        if self.tx.send(InkMsg::Draw(item)).is_ok() {
            self.wake();
        }
    }

    /// Remove all ink right away.
    pub fn clear(&self) {
        if self.tx.send(InkMsg::Clear).is_ok() {
            self.wake();
        }
    }

    fn wake(&self) {
        // SAFETY: `hwnd` belongs to the ink thread and lives until `Drop`
        // sends `Quit` and joins the thread; failures are harmless.
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_APP_WAKE, 0, 0);
        }
    }
}

impl Drop for InkOverlay {
    fn drop(&mut self) {
        let _ = self.tx.send(InkMsg::Quit);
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

fn ink_thread(rx: Receiver<InkMsg>, ready_tx: Sender<Result<isize, String>>) {
    crate::ensure_dpi_awareness();
    // SAFETY: called on the dedicated ink UI thread; all Win32 calls below run
    // on the same thread that owns the window.
    let hwnd = match unsafe { create_window() } {
        Ok(hwnd) => hwnd,
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            return;
        }
    };
    let canvas = match unsafe { Canvas::new(virtual_screen()) } {
        Ok(canvas) => canvas,
        Err(err) => {
            // SAFETY: `hwnd` was created on this thread and is no longer used.
            unsafe {
                DestroyWindow(hwnd);
            }
            let _ = ready_tx.send(Err(err));
            return;
        }
    };
    let mut state = Box::new(InkState {
        rx,
        hwnd,
        canvas: Some(canvas),
        items: Vec::new(),
        visible: false,
    });
    // SAFETY: `state` is boxed and outlives the message loop; the pointer is
    // only read from window messages on this thread.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state) as *mut InkState as isize);
    }
    if ready_tx.send(Ok(hwnd as isize)).is_err() {
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            DestroyWindow(hwnd);
        }
        return;
    }
    drop(ready_tx);
    let mut msg = MSG::default();
    // SAFETY: standard message loop on the thread that owns `hwnd`.
    unsafe {
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
    drop(state);
}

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
            return Err(format!("nelze registrovat třídu ink overlay (chyba {err})"));
        }
    }
    let screen = virtual_screen();
    let ex_style =
        WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    let hwnd = CreateWindowExW(
        ex_style,
        class.as_ptr(),
        class.as_ptr(),
        WS_POPUP,
        screen.left,
        screen.top,
        screen.width(),
        screen.height(),
        null_mut(),
        null_mut(),
        hinstance,
        null(),
    );
    if hwnd.is_null() {
        let err = GetLastError();
        UnregisterClassW(class.as_ptr(), hinstance);
        return Err(format!("nelze vytvořit okno ink overlay (chyba {err})"));
    }
    crate::helpers::exclude_window_from_capture(hwnd);
    Ok(hwnd)
}

fn virtual_screen() -> InkRect {
    // SAFETY: GetSystemMetrics only reads system parameters.
    unsafe {
        let mut vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let mut vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let mut vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let mut vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if vw <= 0 || vh <= 0 {
            vx = 0;
            vy = 0;
            vw = GetSystemMetrics(SM_CXSCREEN).max(1);
            vh = GetSystemMetrics(SM_CYSCREEN).max(1);
        }
        InkRect {
            left: vx,
            top: vy,
            right: vx.saturating_add(vw.max(1)),
            bottom: vy.saturating_add(vh.max(1)),
        }
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut InkState;
    match msg {
        WM_APP_WAKE => {
            if !state.is_null() {
                process_messages(&mut *state);
            }
            0
        }
        WM_TIMER if wparam == TIMER_ID => {
            if !state.is_null() {
                clear_now(&mut *state);
            }
            0
        }
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => 1,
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

unsafe fn process_messages(state: &mut InkState) {
    let messages: Vec<InkMsg> = state.rx.try_iter().collect();
    for msg in messages {
        match msg {
            InkMsg::Quit => {
                DestroyWindow(state.hwnd);
                break;
            }
            InkMsg::Clear => clear_now(state),
            InkMsg::Draw(item) => {
                state.items.push(item);
                if let Some(canvas) = state.canvas.as_mut() {
                    canvas.render_items(&state.items);
                }
                if present(state) {
                    SetWindowPos(
                        state.hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                    );
                    if !state.visible {
                        state.visible = true;
                        ShowWindow(state.hwnd, SW_SHOWNOACTIVATE);
                    }
                    SetTimer(state.hwnd, TIMER_ID, INK_AUTO_CLEAR_MS, None);
                }
            }
        }
    }
}

unsafe fn clear_now(state: &mut InkState) {
    KillTimer(state.hwnd, TIMER_ID);
    state.items.clear();
    if state.visible {
        state.visible = false;
        ShowWindow(state.hwnd, SW_HIDE);
    }
}

unsafe fn relayout(state: &mut InkState) {
    let rect = virtual_screen();
    if state.canvas.as_ref().map(|canvas| canvas.rect) == Some(rect) {
        return;
    }
    if let Ok(canvas) = Canvas::new(rect) {
        state.canvas = Some(canvas);
        if let Some(canvas) = state.canvas.as_mut() {
            canvas.render_items(&state.items);
        }
        if state.visible && !state.items.is_empty() && present(state) {
            SetWindowPos(
                state.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
    }
}

/// Present the software-rendered DIB through `UpdateLayeredWindow`.
unsafe fn present(state: &InkState) -> bool {
    let Some(canvas) = state.canvas.as_ref() else {
        return false;
    };
    let screen_dc = GetDC(null_mut());
    if screen_dc.is_null() {
        return false;
    }
    let pt_dst = POINT {
        x: canvas.rect.left,
        y: canvas.rect.top,
    };
    let size = SIZE {
        cx: canvas.rect.width(),
        cy: canvas.rect.height(),
    };
    let pt_src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let ok = UpdateLayeredWindow(
        state.hwnd,
        screen_dc,
        &pt_dst,
        &size,
        canvas.mem_dc,
        &pt_src,
        0,
        &blend,
        ULW_ALPHA,
    );
    ReleaseDC(null_mut(), screen_dc);
    ok != 0
}

// ---------------------------------------------------------------------------
// Software canvas (premultiplied BGRA DIB)
// ---------------------------------------------------------------------------

fn bitmap_info(width: i32, height: i32) -> BITMAPINFO {
    // SAFETY: BITMAPINFO is a plain C struct; zero is a valid initial state.
    let mut bmi: BITMAPINFO = unsafe { zeroed() };
    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = width;
    // Negative height requests a top-down DIB (row 0 is the top row).
    bmi.bmiHeader.biHeight = -height;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    bmi
}

struct Canvas {
    rect: InkRect,
    width: i32,
    height: i32,
    mem_dc: HDC,
    bmp: HBITMAP,
    old_bmp: HGDIOBJ,
    bits: *mut u32,
    len: usize,
}

impl Canvas {
    unsafe fn new(rect: InkRect) -> Result<Self, String> {
        let width = rect.width();
        let height = rect.height();
        if width <= 0 || height <= 0 {
            return Err("neplatná velikost plátna pro ink overlay".to_string());
        }
        let screen_dc = GetDC(null_mut());
        if screen_dc.is_null() {
            return Err(format!(
                "nelze získat plochu pro ink overlay (chyba Win32 {})",
                GetLastError()
            ));
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        ReleaseDC(null_mut(), screen_dc);
        if mem_dc.is_null() {
            return Err(format!(
                "nelze vytvořit plátno ink overlay (chyba Win32 {})",
                GetLastError()
            ));
        }
        let bmi = bitmap_info(width, height);
        let mut bits_ptr: *mut c_void = null_mut();
        let bmp = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, null_mut(), 0);
        if bmp.is_null() || bits_ptr.is_null() {
            let err = GetLastError();
            if !bmp.is_null() {
                DeleteObject(bmp);
            }
            DeleteDC(mem_dc);
            return Err(format!(
                "nelze vytvořit DIB plátno ink overlay (chyba Win32 {err})"
            ));
        }
        let old_bmp = SelectObject(mem_dc, bmp);
        let len = width as usize * height as usize;
        let canvas = Canvas {
            rect,
            width,
            height,
            mem_dc,
            bmp,
            old_bmp,
            bits: bits_ptr as *mut u32,
            len,
        };
        std::ptr::write_bytes(canvas.bits, 0, canvas.len);
        Ok(canvas)
    }

    fn clear(&mut self) {
        // SAFETY: `bits` points to `len` writable pixels owned by the DIB.
        unsafe {
            std::ptr::write_bytes(self.bits, 0, self.len);
        }
    }

    /// Composite a straight-alpha source colour over a premultiplied pixel.
    fn blend(&mut self, lx: i32, ly: i32, color: [u8; 3], alpha: f32) {
        if lx < 0 || ly < 0 || lx >= self.width || ly >= self.height || !alpha.is_finite() {
            return;
        }
        let a = alpha.clamp(0.0, 1.0);
        if a <= 0.0 {
            return;
        }
        let ai = (a * 255.0 + 0.5) as u32;
        if ai == 0 {
            return;
        }
        let idx = ly as usize * self.width as usize + lx as usize;
        // SAFETY: bounds checked above and `idx < len`.
        unsafe {
            let dst = *self.bits.add(idx);
            let da = (dst >> 24) & 0xFF;
            let dr = (dst >> 16) & 0xFF;
            let dg = (dst >> 8) & 0xFF;
            let db = dst & 0xFF;
            let inv = 255 - ai;
            let sr = (color[0] as u32 * ai + 127) / 255;
            let sg = (color[1] as u32 * ai + 127) / 255;
            let sb = (color[2] as u32 * ai + 127) / 255;
            let or = (sr + (dr * inv + 127) / 255).min(255);
            let og = (sg + (dg * inv + 127) / 255).min(255);
            let ob = (sb + (db * inv + 127) / 255).min(255);
            let oa = (ai + (da * inv + 127) / 255).min(255);
            *self.bits.add(idx) = (oa << 24) | (or << 16) | (og << 8) | ob;
        }
    }

    fn to_local_center(&self, x: i32, y: i32) -> (f32, f32) {
        (
            (x as i64 - self.rect.left as i64) as f32 + 0.5,
            (y as i64 - self.rect.top as i64) as f32 + 0.5,
        )
    }

    /// Integer pixel-index loop bounds clipped to the canvas.
    fn clip_bounds(
        &self,
        min_x: f32,
        min_y: f32,
        max_x: f32,
        max_y: f32,
    ) -> Option<(i32, i32, i32, i32)> {
        if !min_x.is_finite() || !min_y.is_finite() || !max_x.is_finite() || !max_y.is_finite() {
            return None;
        }
        let w = self.width as f32;
        let h = self.height as f32;
        let x0 = min_x.floor().clamp(0.0, w) as i32;
        let y0 = min_y.floor().clamp(0.0, h) as i32;
        let x1 = max_x.ceil().clamp(0.0, w) as i32;
        let y1 = max_y.ceil().clamp(0.0, h) as i32;
        if x1 > x0 && y1 > y0 {
            Some((x0, y0, x1, y1))
        } else {
            None
        }
    }

    fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: [u8; 3], alpha: f32) {
        if !(radius > 0.0) {
            return;
        }
        let Some((x0, y0, x1, y1)) = self.clip_bounds(
            cx - radius - 1.0,
            cy - radius - 1.0,
            cx + radius + 1.0,
            cy + radius + 1.0,
        ) else {
            return;
        };
        for y in y0..y1 {
            let dy = y as f32 + 0.5 - cy;
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - cx;
                let d = (dx * dx + dy * dy).sqrt();
                let cov = (radius - d + 0.5).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, color, alpha * cov);
                }
            }
        }
    }

    fn ring_circle(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        half_width: f32,
        color: [u8; 3],
        alpha: f32,
    ) {
        if !(radius >= 0.0) || !(half_width > 0.0) {
            return;
        }
        let outer = radius + half_width + 1.0;
        let Some((x0, y0, x1, y1)) =
            self.clip_bounds(cx - outer, cy - outer, cx + outer, cy + outer)
        else {
            return;
        };
        for y in y0..y1 {
            let dy = y as f32 + 0.5 - cy;
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - cx;
                let d = (dx * dx + dy * dy).sqrt();
                let edge = (d - radius).abs();
                let cov = (half_width - edge + 0.5).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, color, alpha * cov);
                }
            }
        }
    }

    fn line_segment(
        &mut self,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        half_width: f32,
        color: [u8; 3],
        alpha: f32,
    ) {
        if !(half_width > 0.0) {
            return;
        }
        let pad = half_width + 1.0;
        let Some((x0, y0, x1i, y1i)) = self.clip_bounds(
            x1.min(x2) - pad,
            y1.min(y2) - pad,
            x1.max(x2) + pad,
            y1.max(y2) + pad,
        ) else {
            return;
        };
        for y in y0..y1i {
            let py = y as f32 + 0.5;
            for x in x0..x1i {
                let px = x as f32 + 0.5;
                let d = distance_to_segment(px, py, x1, y1, x2, y2);
                let cov = (half_width - d + 0.5).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, color, alpha * cov);
                }
            }
        }
    }

    fn fill_triangle(&mut self, pts: [super::Pt; 3], color: [u8; 3], alpha: f32) {
        let min_x = pts[0].x.min(pts[1].x).min(pts[2].x) - 1.0;
        let max_x = pts[0].x.max(pts[1].x).max(pts[2].x) + 1.0;
        let min_y = pts[0].y.min(pts[1].y).min(pts[2].y) - 1.0;
        let max_y = pts[0].y.max(pts[1].y).max(pts[2].y) + 1.0;
        let Some((x0, y0, x1, y1)) = self.clip_bounds(min_x, min_y, max_x, max_y) else {
            return;
        };
        for y in y0..y1 {
            for x in x0..x1 {
                let mut hits = 0u32;
                for sy in 0..4 {
                    let py = y as f32 + (sy as f32 + 0.5) / 4.0;
                    for sx in 0..4 {
                        let px = x as f32 + (sx as f32 + 0.5) / 4.0;
                        if point_in_triangle(px, py, pts[0], pts[1], pts[2]) {
                            hits += 1;
                        }
                    }
                }
                if hits > 0 {
                    self.blend(x, y, color, alpha * hits as f32 / 16.0);
                }
            }
        }
    }

    fn fill_rounded_rect(
        &mut self,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        radius: f32,
        color: [u8; 3],
        alpha: f32,
    ) {
        if right <= left || bottom <= top {
            return;
        }
        let Some((x0, y0, x1, y1)) =
            self.clip_bounds(left - 1.0, top - 1.0, right + 1.0, bottom + 1.0)
        else {
            return;
        };
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let sdf = rounded_rect_sdf(px, py, left, top, right, bottom, radius);
                let cov = (0.5 - sdf).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, color, alpha * cov);
                }
            }
        }
    }

    /// Stroke a rounded rectangle with a band just inside its boundary.
    #[allow(clippy::too_many_arguments)]
    fn stroke_rounded_rect(
        &mut self,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        radius: f32,
        thickness: f32,
        color: [u8; 3],
        alpha: f32,
    ) {
        if right <= left || bottom <= top || !(thickness > 0.0) {
            return;
        }
        let Some((x0, y0, x1, y1)) =
            self.clip_bounds(left - 1.0, top - 1.0, right + 1.0, bottom + 1.0)
        else {
            return;
        };
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let sdf = rounded_rect_sdf(px, py, left, top, right, bottom, radius);
                let band = sdf.max(-sdf - thickness);
                let cov = (0.5 - band).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, color, alpha * cov);
                }
            }
        }
    }

    fn composite_mask(&mut self, x: i32, y: i32, mask: &TextMask, color: [u8; 3], alpha: f32) {
        for my in 0..mask.height {
            for mx in 0..mask.width {
                let cov = mask.coverage[(my * mask.width + mx) as usize];
                if cov > 0 {
                    self.blend(x + mx, y + my, color, alpha * cov as f32 / 255.0);
                }
            }
        }
    }

    fn render_items(&mut self, items: &[InkItem]) {
        self.clear();
        for item in items {
            match item {
                InkItem::Point { x, y, label } => self.draw_point(*x, *y, label.as_deref()),
                InkItem::Circle { x, y, r } => self.draw_circle(*x, *y, *r),
                InkItem::Arrow { x1, y1, x2, y2 } => self.draw_arrow(*x1, *y1, *x2, *y2),
                InkItem::Highlight { rect } => self.draw_highlight(*rect),
            }
        }
    }

    fn draw_point(&mut self, x: i32, y: i32, label: Option<&str>) {
        let (cx, cy) = self.to_local_center(x, y);
        let ticks = [
            (cx, cy - 32.0, cx, cy - 17.0),
            (cx, cy + 17.0, cx, cy + 32.0),
            (cx - 32.0, cy, cx - 17.0, cy),
            (cx + 17.0, cy, cx + 32.0, cy),
        ];
        for (x1, y1, x2, y2) in ticks {
            self.line_segment(x1, y1, x2, y2, 5.0, INK_OUTLINE, 0.85);
        }
        for (x1, y1, x2, y2) in ticks {
            self.line_segment(x1, y1, x2, y2, 2.25, INK_ACCENT, 0.98);
        }
        self.fill_circle(cx, cy, 15.0, INK_OUTLINE, 0.92);
        self.fill_circle(cx, cy, 11.0, INK_ACCENT, 1.0);
        self.fill_circle(cx, cy, 4.0, INK_TEXT, 1.0);
        if let Some(text) = label {
            if !text.trim().is_empty() {
                self.draw_label(x, y, text);
            }
        }
    }

    fn draw_label(&mut self, x: i32, y: i32, text: &str) {
        let metrics = measure_label(text);
        let (lx, ly) = label_placement(
            x,
            y,
            metrics.width,
            metrics.height,
            self.rect,
            LABEL_GAP,
            LABEL_MARGIN,
        );
        let left = (lx as i64 - self.rect.left as i64) as f32;
        let top = (ly as i64 - self.rect.top as i64) as f32;
        let right = left + metrics.width as f32;
        let bottom = top + metrics.height as f32;
        let radius = (metrics.height as f32 * 0.5).min(16.0);
        self.fill_rounded_rect(left, top, right, bottom, radius, INK_OUTLINE, 0.88);
        self.stroke_rounded_rect(left, top, right, bottom, radius, 2.25, INK_ACCENT, 0.98);
        let wide = to_wide(&metrics.text);
        // SAFETY: pure GDI mask rasterisation into a private DIB; handles are
        // released before returning.
        if let Some(mask) = unsafe { render_text_mask(&wide, metrics.mask_w, metrics.mask_h) } {
            let tx = lx
                .saturating_sub(self.rect.left)
                .saturating_add(LABEL_PAD_H);
            let ty = ly.saturating_sub(self.rect.top).saturating_add(LABEL_PAD_V);
            self.composite_mask(tx, ty, &mask, INK_TEXT, 1.0);
        }
    }

    fn draw_circle(&mut self, x: i32, y: i32, r: i32) {
        let (cx, cy) = self.to_local_center(x, y);
        let radius = (r as i64).abs().clamp(1, 1_000_000) as f32;
        self.ring_circle(cx, cy, radius, 7.0, INK_OUTLINE, 0.85);
        self.ring_circle(cx, cy, radius, 3.25, INK_ACCENT, 0.98);
    }

    fn draw_arrow(&mut self, x1: i32, y1: i32, x2: i32, y2: i32) {
        let (ax, ay) = self.to_local_center(x1, y1);
        let (bx, by) = self.to_local_center(x2, y2);
        let dx = bx - ax;
        let dy = by - ay;
        let len = (dx * dx + dy * dy).sqrt();
        if len < 0.5 {
            self.fill_circle(ax, ay, 15.0, INK_OUTLINE, 0.9);
            self.fill_circle(ax, ay, 10.0, INK_ACCENT, 1.0);
            return;
        }
        self.line_segment(ax, ay, bx, by, 7.5, INK_OUTLINE, 0.85);
        self.line_segment(ax, ay, bx, by, 3.5, INK_ACCENT, 1.0);
        let head_len = (len * 0.20).clamp(16.0, 44.0);
        let half_width = (head_len * 0.5).clamp(7.0, 22.0);
        let outline = arrow_head_points(ax, ay, bx, by, head_len + 5.0, half_width + 4.0);
        self.fill_triangle(outline, INK_OUTLINE, 0.9);
        let head = arrow_head_points(ax, ay, bx, by, head_len, half_width);
        self.fill_triangle(head, INK_ACCENT, 1.0);
    }

    fn draw_highlight(&mut self, rect: InkRect) {
        if rect.is_empty() {
            return;
        }
        let left = (rect.left as i64 - self.rect.left as i64) as f32;
        let top = (rect.top as i64 - self.rect.top as i64) as f32;
        let right = (rect.right as i64 - self.rect.left as i64) as f32;
        let bottom = (rect.bottom as i64 - self.rect.top as i64) as f32;
        let radius = 12.0_f32
            .min((right - left) * 0.5)
            .min((bottom - top) * 0.5)
            .max(0.0);
        self.fill_rounded_rect(left, top, right, bottom, radius, INK_ACCENT, 0.22);
        self.stroke_rounded_rect(left, top, right, bottom, radius, 8.0, INK_OUTLINE, 0.65);
        self.stroke_rounded_rect(left, top, right, bottom, radius, 3.5, INK_ACCENT, 0.98);
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: releases the GDI objects owned by this canvas in the right
        // order (bitmap deselected before deletion).
        unsafe {
            if !self.mem_dc.is_null() {
                if !self.old_bmp.is_null() {
                    SelectObject(self.mem_dc, self.old_bmp);
                }
                if !self.bmp.is_null() {
                    DeleteObject(self.bmp);
                }
                DeleteDC(self.mem_dc);
            }
        }
    }
}

fn point_in_triangle(px: f32, py: f32, a: super::Pt, b: super::Pt, c: super::Pt) -> bool {
    let cross = |ax: f32, ay: f32, bx: f32, by: f32| ax * by - ay * bx;
    let d1 = cross(b.x - a.x, b.y - a.y, px - a.x, py - a.y);
    let d2 = cross(c.x - b.x, c.y - b.y, px - b.x, py - b.y);
    let d3 = cross(a.x - c.x, a.y - c.y, px - c.x, py - c.y);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}

// ---------------------------------------------------------------------------
// Label text via GDI coverage mask
// ---------------------------------------------------------------------------

struct TextMask {
    width: i32,
    height: i32,
    coverage: Vec<u8>,
}

struct LabelMetrics {
    text: String,
    mask_w: i32,
    mask_h: i32,
    width: i32,
    height: i32,
}

fn display_label(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= LABEL_MAX_CHARS {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(LABEL_MAX_CHARS - 1).collect();
        out.push('…');
        out
    }
}

fn measure_label(text: &str) -> LabelMetrics {
    let display = display_label(text);
    let wide = to_wide(&display);
    let fallback_w = ((display.chars().count() as i32) * (LABEL_FONT_PX * 3 / 5)).max(8);
    let fallback_h = LABEL_FONT_PX;
    let (text_w, text_h) = if wide.is_empty() {
        (fallback_w, fallback_h)
    } else {
        // SAFETY: creates and releases its own temporary GDI objects.
        unsafe { measure_wide_text(&wide, fallback_w, fallback_h) }
    };
    // Two extra pixels keep anti-aliased glyph edges and descenders intact.
    let mask_w = text_w.max(1) + 2;
    let mask_h = text_h.max(LABEL_FONT_PX) + 2;
    LabelMetrics {
        text: display,
        mask_w,
        mask_h,
        width: mask_w + 2 * LABEL_PAD_H,
        height: mask_h + 2 * LABEL_PAD_V,
    }
}

unsafe fn create_ui_font() -> HFONT {
    let face = to_wide_nul(FONT_FACE);
    CreateFontW(
        -LABEL_FONT_PX,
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
        ANTIALIASED_QUALITY as u32,
        (VARIABLE_PITCH | FF_DONTCARE) as u32,
        face.as_ptr(),
    )
}

unsafe fn measure_wide_text(wide: &[u16], fallback_w: i32, fallback_h: i32) -> (i32, i32) {
    let dc = CreateCompatibleDC(null_mut());
    if dc.is_null() {
        return (fallback_w, fallback_h);
    }
    let font = create_ui_font();
    let old_font = if !font.is_null() {
        SelectObject(dc, font)
    } else {
        null_mut()
    };
    let mut size = SIZE { cx: 0, cy: 0 };
    let ok = GetTextExtentPoint32W(dc, wide.as_ptr(), wide.len() as i32, &mut size);
    if !old_font.is_null() {
        SelectObject(dc, old_font);
    }
    if !font.is_null() {
        DeleteObject(font);
    }
    DeleteDC(dc);
    if ok != 0 && size.cx > 0 && size.cy > 0 {
        (size.cx, size.cy)
    } else {
        (fallback_w, fallback_h)
    }
}

/// Rasterise `wide` as white text on a black 32-bit DIB, then read the
/// grayscale intensity as an alpha coverage mask. GDI does not write alpha
/// into a DIB, so luminance is the coverage.
unsafe fn render_text_mask(wide: &[u16], width: i32, height: i32) -> Option<TextMask> {
    if wide.is_empty() || width <= 0 || height <= 0 {
        return None;
    }
    let dc = CreateCompatibleDC(null_mut());
    if dc.is_null() {
        return None;
    }
    let bmi = bitmap_info(width, height);
    let mut bits_ptr: *mut c_void = null_mut();
    let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, null_mut(), 0);
    if bmp.is_null() || bits_ptr.is_null() {
        if !bmp.is_null() {
            DeleteObject(bmp);
        }
        DeleteDC(dc);
        return None;
    }
    let old_bmp = SelectObject(dc, bmp);
    let font = create_ui_font();
    let old_font = if !font.is_null() {
        SelectObject(dc, font)
    } else {
        null_mut()
    };
    SetBkMode(dc, OPAQUE as i32);
    SetBkColor(dc, 0);
    SetTextColor(dc, rgb(255, 255, 255));
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    DrawTextW(
        dc,
        wide.as_ptr(),
        wide.len() as i32,
        &mut rc,
        DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
    );
    let len = width as usize * height as usize;
    let mut coverage = vec![0u8; len];
    let pixels = bits_ptr as *const u32;
    for (i, slot) in coverage.iter_mut().enumerate() {
        let px = *pixels.add(i);
        let b = (px & 0xFF) as u8;
        let g = ((px >> 8) & 0xFF) as u8;
        let r = ((px >> 16) & 0xFF) as u8;
        *slot = r.max(g).max(b);
    }
    if !old_font.is_null() {
        SelectObject(dc, old_font);
    }
    if !font.is_null() {
        DeleteObject(font);
    }
    SelectObject(dc, old_bmp);
    DeleteObject(bmp);
    DeleteDC(dc);
    Some(TextMask {
        width,
        height,
        coverage,
    })
}
