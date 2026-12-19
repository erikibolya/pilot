//! Shared software renderer for the layered-window overlays.
//!
//! Every overlay draws into a top-down 32-bit premultiplied BGRA DIB section
//! owned by a [`Canvas`] and presents it through `UpdateLayeredWindow`
//! (`ULW_ALPHA`). GDI is used only to rasterise Segoe UI text into a grayscale
//! coverage mask; shapes, gradients, glows and anti-aliased edges are blended
//! in software so the alpha channel stays valid.
//!
//! Only compiled on Windows; the pure geometry/state helpers live next to each
//! overlay and are tested on every platform.

#![allow(dead_code)]

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;
use std::sync::mpsc::Sender;
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{GetLastError, HWND, POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW, GetDC,
    GetStockObject, ReleaseDC, SelectObject, SetBkColor, SetBkMode, SetTextColor, AC_SRC_ALPHA,
    AC_SRC_OVER, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, BLENDFUNCTION, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_GUI_FONT, DIB_RGB_COLORS,
    DT_CALCRECT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_TOP,
    DT_WORDBREAK, FF_DONTCARE, FW_NORMAL, HBITMAP, HDC, HFONT, HGDIOBJ, OPAQUE, OUT_DEFAULT_PRECIS,
    VARIABLE_PITCH,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SystemParametersInfoW, UpdateLayeredWindow, SM_CXSCREEN, SM_CXVIRTUALSCREEN,
    SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SPI_GETWORKAREA,
    ULW_ALPHA,
};

use crate::helpers::{rgb, sanitize_scale, to_wide, to_wide_nul};

pub(crate) const FONT_FACE: &str = "Segoe UI";

/// Channel-guarded sender so overlay handles are `Sync` as well as `Send`.
pub(crate) struct MsgSender<M> {
    tx: Mutex<Sender<M>>,
}

impl<M> MsgSender<M> {
    pub fn new(tx: Sender<M>) -> Self {
        Self { tx: Mutex::new(tx) }
    }

    pub fn send(&self, msg: M) -> bool {
        match self.tx.lock() {
            Ok(tx) => tx.send(msg).is_ok(),
            Err(poisoned) => poisoned.into_inner().send(msg).is_ok(),
        }
    }
}

// ---------------------------------------------------------------------------
// Pure colour and geometry helpers
// ---------------------------------------------------------------------------

pub(crate) fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t).round() as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t).round() as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t).round() as u8,
    ]
}

pub(crate) fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    if (e1 - e0).abs() < 1e-6 {
        return if x < e0 { 0.0 } else { 1.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(crate) fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Signed distance to a rounded rectangle; negative inside.
pub(crate) fn rounded_rect_sdf(
    px: f32,
    py: f32,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    radius: f32,
) -> f32 {
    let cx = (left + right) * 0.5;
    let cy = (top + bottom) * 0.5;
    let hw = ((right - left) * 0.5).abs();
    let hh = ((bottom - top) * 0.5).abs();
    let r = radius.max(0.0).min(hw).min(hh);
    let qx = (px - cx).abs() - (hw - r);
    let qy = (py - cy).abs() - (hh - r);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    outside + inside - r
}

// ---------------------------------------------------------------------------
// Screen metrics
// ---------------------------------------------------------------------------

/// Scale factor of the screen DC relative to 96 DPI. `GetDeviceCaps` is
/// DPI-virtualised for DPI-unaware callers, matching `GetSystemMetrics`.
// SAFETY: uses only the screen DC, which is released before returning.
pub(crate) unsafe fn screen_scale() -> f32 {
    let screen_dc = GetDC(null_mut());
    if screen_dc.is_null() {
        return 1.0;
    }
    let dpi = windows_sys::Win32::Graphics::Gdi::GetDeviceCaps(
        screen_dc,
        windows_sys::Win32::Graphics::Gdi::LOGPIXELSX as i32,
    );
    ReleaseDC(null_mut(), screen_dc);
    let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
    sanitize_scale(scale)
}

/// Primary monitor work area `(left, top, right, bottom)`.
// SAFETY: `SystemParametersInfoW` writes into a live local `RECT`.
pub(crate) unsafe fn primary_work_area() -> (i32, i32, i32, i32) {
    let screen_w = GetSystemMetrics(SM_CXSCREEN).max(1);
    let screen_h = GetSystemMetrics(SM_CYSCREEN).max(1);
    let mut rc = RECT::default();
    let ok = SystemParametersInfoW(
        SPI_GETWORKAREA,
        0,
        (&mut rc as *mut RECT).cast::<c_void>(),
        0,
    );
    if ok != 0 && rc.right > rc.left && rc.bottom > rc.top {
        (rc.left, rc.top, rc.right, rc.bottom)
    } else {
        (0, 0, screen_w, screen_h)
    }
}

/// Virtual screen rectangle `(left, top, width, height)` covering all monitors.
// SAFETY: `GetSystemMetrics` only reads system parameters.
pub(crate) unsafe fn virtual_screen_rect() -> (i32, i32, i32, i32) {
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
    (vx, vy, vw.max(1), vh.max(1))
}

/// Size of the primary monitor `(width, height)`.
// SAFETY: `GetSystemMetrics` only reads system parameters.
pub(crate) unsafe fn primary_screen_size() -> (i32, i32) {
    (
        GetSystemMetrics(SM_CXSCREEN).max(1),
        GetSystemMetrics(SM_CYSCREEN).max(1),
    )
}

// ---------------------------------------------------------------------------
// Software canvas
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

/// A premultiplied BGRA software canvas backed by a GDI DIB section.
pub(crate) struct Canvas {
    width: i32,
    height: i32,
    mem_dc: HDC,
    bmp: HBITMAP,
    old_bmp: HGDIOBJ,
    bits: *mut u32,
    len: usize,
}

impl Canvas {
    // SAFETY: creates its own DC and DIB; every handle is checked and released
    // on error paths.
    pub unsafe fn new(width: i32, height: i32) -> Result<Self, String> {
        if width <= 0 || height <= 0 {
            return Err("neplatná velikost plátna overlaye".to_string());
        }
        let screen_dc = GetDC(null_mut());
        if screen_dc.is_null() {
            return Err(format!(
                "nelze získat plochu pro overlay (chyba Win32 {})",
                GetLastError()
            ));
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        ReleaseDC(null_mut(), screen_dc);
        if mem_dc.is_null() {
            return Err(format!(
                "nelze vytvořit plátno overlaye (chyba Win32 {})",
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
                "nelze vytvořit DIB plátno overlaye (chyba Win32 {err})"
            ));
        }
        let old_bmp = SelectObject(mem_dc, bmp);
        let len = width as usize * height as usize;
        let canvas = Canvas {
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

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    pub fn clear(&mut self) {
        // SAFETY: `bits` points to `len` writable pixels owned by the DIB.
        unsafe {
            std::ptr::write_bytes(self.bits, 0, self.len);
        }
    }

    /// Composite a straight-alpha source colour over a premultiplied pixel.
    pub fn blend(&mut self, lx: i32, ly: i32, color: [u8; 3], alpha: f32) {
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

    /// Write a premultiplied pixel directly (used for strips of a cleared
    /// canvas where pixels never overlap).
    pub fn set_px(&mut self, lx: i32, ly: i32, color: [u8; 3], alpha: f32) {
        if lx < 0 || ly < 0 || lx >= self.width || ly >= self.height || !alpha.is_finite() {
            return;
        }
        let ai = (alpha.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        if ai == 0 {
            return;
        }
        let r = (color[0] as u32 * ai + 127) / 255;
        let g = (color[1] as u32 * ai + 127) / 255;
        let b = (color[2] as u32 * ai + 127) / 255;
        let idx = ly as usize * self.width as usize + lx as usize;
        // SAFETY: bounds checked above and `idx < len`.
        unsafe {
            *self.bits.add(idx) = (ai << 24) | (r << 16) | (g << 8) | b;
        }
    }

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

    #[allow(clippy::too_many_arguments)]
    pub fn fill_rect(
        &mut self,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        color: [u8; 3],
        alpha: f32,
    ) {
        if right <= left || bottom <= top || alpha <= 0.0 {
            return;
        }
        let Some((x0, y0, x1, y1)) = self.clip_bounds(left, top, right, bottom) else {
            return;
        };
        for y in y0..y1 {
            let py = y as f32;
            let cy = ((py + 1.0).min(bottom) - py.max(top)).clamp(0.0, 1.0);
            if cy <= 0.0 {
                continue;
            }
            for x in x0..x1 {
                let px = x as f32;
                let cx = ((px + 1.0).min(right) - px.max(left)).clamp(0.0, 1.0);
                if cx > 0.0 {
                    self.blend(x, y, color, alpha * cx * cy);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn fill_rounded_rect(
        &mut self,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        radius: f32,
        color: [u8; 3],
        alpha: f32,
    ) {
        if right <= left || bottom <= top || alpha <= 0.0 {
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

    /// Rounded rectangle filled with a vertical gradient (`top_color` to
    /// `bottom_color`).
    #[allow(clippy::too_many_arguments)]
    pub fn fill_rounded_rect_v(
        &mut self,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        radius: f32,
        top_color: [u8; 3],
        bottom_color: [u8; 3],
        alpha: f32,
    ) {
        if right <= left || bottom <= top || alpha <= 0.0 {
            return;
        }
        let Some((x0, y0, x1, y1)) =
            self.clip_bounds(left - 1.0, top - 1.0, right + 1.0, bottom + 1.0)
        else {
            return;
        };
        let span = (bottom - top).max(1.0);
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let t = ((py - top) / span).clamp(0.0, 1.0);
            let color = mix(top_color, bottom_color, t);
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

    #[allow(clippy::too_many_arguments)]
    pub fn stroke_rounded_rect(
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
        if right <= left || bottom <= top || !(thickness > 0.0) || alpha <= 0.0 {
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

    /// Soft outer halo following a rounded rectangle shape.
    #[allow(clippy::too_many_arguments)]
    pub fn glow_rounded_rect(
        &mut self,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        radius: f32,
        spread: f32,
        color: [u8; 3],
        alpha: f32,
        power: f32,
    ) {
        if right <= left || bottom <= top || !(spread > 0.0) || alpha <= 0.0 {
            return;
        }
        let Some((x0, y0, x1, y1)) = self.clip_bounds(
            left - spread - 1.0,
            top - spread - 1.0,
            right + spread + 1.0,
            bottom + spread + 1.0,
        ) else {
            return;
        };
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let sdf = rounded_rect_sdf(px, py, left, top, right, bottom, radius);
                if sdf > -0.5 && sdf < spread {
                    let t = ((sdf + 0.5).max(0.0) / spread).clamp(0.0, 1.0);
                    let a = (1.0 - t).powf(power.max(0.1)) * alpha;
                    if a > 0.0 {
                        self.blend(x, y, color, a);
                    }
                }
            }
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: [u8; 3], alpha: f32) {
        if !(radius > 0.0) || alpha <= 0.0 {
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

    /// Filled circle with a radial colour gradient (bright centre to edge).
    #[allow(clippy::too_many_arguments)]
    pub fn fill_circle_gradient(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        center_color: [u8; 3],
        edge_color: [u8; 3],
        alpha: f32,
    ) {
        if !(radius > 0.0) || alpha <= 0.0 {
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
                    let t = (d / radius).clamp(0.0, 1.0);
                    self.blend(x, y, mix(center_color, edge_color, t), alpha * cov);
                }
            }
        }
    }

    /// Soft radial glow centred at `(cx, cy)` fading to zero at `radius`.
    pub fn radial_glow(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        color: [u8; 3],
        alpha: f32,
        power: f32,
    ) {
        if !(radius > 0.0) || alpha <= 0.0 {
            return;
        }
        let Some((x0, y0, x1, y1)) =
            self.clip_bounds(cx - radius, cy - radius, cx + radius, cy + radius)
        else {
            return;
        };
        for y in y0..y1 {
            let dy = y as f32 + 0.5 - cy;
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - cx;
                let d = (dx * dx + dy * dy).sqrt();
                let t = d / radius;
                if t < 1.0 {
                    let a = (1.0 - t).powf(power.max(0.1)) * alpha;
                    self.blend(x, y, color, a);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ring_circle(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        half_width: f32,
        color: [u8; 3],
        alpha: f32,
    ) {
        if !(radius >= 0.0) || !(half_width > 0.0) || alpha <= 0.0 {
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

    /// Anti-aliased circular arc starting at `start` radians and spanning
    /// `sweep` radians (clockwise on screen, since +y points down).
    #[allow(clippy::too_many_arguments)]
    pub fn arc(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        half_width: f32,
        start: f32,
        sweep: f32,
        color: [u8; 3],
        alpha: f32,
    ) {
        if !(radius >= 0.0) || !(half_width > 0.0) || !(sweep > 0.0) || alpha <= 0.0 {
            return;
        }
        let tau = std::f32::consts::TAU;
        if sweep >= tau - 0.01 {
            self.ring_circle(cx, cy, radius, half_width, color, alpha);
            return;
        }
        let outer = radius + half_width + 1.0;
        let Some((x0, y0, x1, y1)) =
            self.clip_bounds(cx - outer, cy - outer, cx + outer, cy + outer)
        else {
            return;
        };
        let mid = start + sweep * 0.5;
        let half_sweep = (sweep * 0.5).min(std::f32::consts::PI);
        for y in y0..y1 {
            let dy = y as f32 + 0.5 - cy;
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - cx;
                let d = (dx * dx + dy * dy).sqrt();
                let radial = (half_width - (d - radius).abs() + 0.5).clamp(0.0, 1.0);
                if radial <= 0.0 {
                    continue;
                }
                let mut delta = dy.atan2(dx) - mid;
                while delta > std::f32::consts::PI {
                    delta -= tau;
                }
                while delta < -std::f32::consts::PI {
                    delta += tau;
                }
                let angular = ((half_sweep - delta.abs()) * radius + 0.5).clamp(0.0, 1.0);
                if angular > 0.0 {
                    self.blend(x, y, color, alpha * radial * angular);
                }
            }
        }
    }

    /// Multiply every premultiplied channel by `factor` (0..=1), used for
    /// fade-in / fade-out animations.
    pub fn scale_alpha(&mut self, factor: f32) {
        let f = factor.clamp(0.0, 1.0);
        if f >= 1.0 {
            return;
        }
        if f <= 0.0 {
            self.clear();
            return;
        }
        // SAFETY: `bits` points to `len` pixels owned by the DIB.
        unsafe {
            for i in 0..self.len {
                let px = *self.bits.add(i);
                let a = (((px >> 24) & 0xFF) as f32 * f + 0.5) as u32;
                let r = (((px >> 16) & 0xFF) as f32 * f + 0.5) as u32;
                let g = (((px >> 8) & 0xFF) as f32 * f + 0.5) as u32;
                let b = ((px & 0xFF) as f32 * f + 0.5) as u32;
                *self.bits.add(i) = (a.min(255) << 24) | (r.min(255) << 16) | (g.min(255) << 8) | b.min(255);
            }
        }
    }

    pub fn composite_mask(&mut self, x: i32, y: i32, mask: &TextMask, color: [u8; 3], alpha: f32) {
        for my in 0..mask.height {
            for mx in 0..mask.width {
                let cov = mask.coverage[(my * mask.width + mx) as usize];
                if cov > 0 {
                    self.blend(x + mx, y + my, color, alpha * cov as f32 / 255.0);
                }
            }
        }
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

/// Present the software-rendered DIB through `UpdateLayeredWindow`.
///
/// `dst_x` / `dst_y` are screen coordinates of the canvas top-left corner;
/// the call also moves and resizes the layered window to match the canvas.
// SAFETY: `hwnd` must be a live layered window owned by the calling thread and
// `canvas` must outlive the call.
pub(crate) unsafe fn present_layered(hwnd: HWND, canvas: &Canvas, dst_x: i32, dst_y: i32) -> bool {
    let screen_dc = GetDC(null_mut());
    if screen_dc.is_null() {
        return false;
    }
    let pt_dst = POINT {
        x: dst_x,
        y: dst_y,
    };
    let size = SIZE {
        cx: canvas.width,
        cy: canvas.height,
    };
    let pt_src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let ok = UpdateLayeredWindow(
        hwnd,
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
// Text rasterisation via GDI coverage masks
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextAlign {
    Left,
    Center,
}

/// Grayscale coverage mask (0..=255) of anti-aliased white-on-black text.
#[derive(Debug, Clone)]
pub(crate) struct TextMask {
    pub width: i32,
    pub height: i32,
    pub coverage: Vec<u8>,
}

impl TextMask {
    /// Tight bounding box of pixels with visible coverage:
    /// `(min_x, min_y, max_x_exclusive, max_y_exclusive)`.
    pub fn tight_bounds(&self) -> Option<(i32, i32, i32, i32)> {
        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;
        for y in 0..self.height {
            for x in 0..self.width {
                if self.coverage[(y * self.width + x) as usize] > 8 {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x + 1);
                    max_y = max_y.max(y + 1);
                }
            }
        }
        if max_x > min_x && max_y > min_y {
            Some((min_x, min_y, max_x, max_y))
        } else {
            None
        }
    }
}

// SAFETY: creates and releases its own GDI font object.
unsafe fn create_font(font_px: i32, weight: u32) -> HFONT {
    let face = to_wide_nul(FONT_FACE);
    CreateFontW(
        -font_px.max(1),
        0,
        0,
        0,
        weight as i32,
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

// SAFETY: creates and releases its own DC/font objects.
unsafe fn measure_flags(
    wide: &[u16],
    font_px: i32,
    weight: u32,
    max_width: i32,
    flags: u32,
) -> (i32, i32) {
    if wide.is_empty() {
        return (0, 0);
    }
    let dc = CreateCompatibleDC(null_mut());
    if dc.is_null() {
        return (max_width.min(160), font_px);
    }
    let font = create_font(font_px, weight);
    let (font, created) = if font.is_null() {
        (GetStockObject(DEFAULT_GUI_FONT), false)
    } else {
        (font, true)
    };
    let old = SelectObject(dc, font);
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: max_width.max(8),
        bottom: 0,
    };
    DrawTextW(
        dc,
        wide.as_ptr(),
        wide.len() as i32,
        &mut rc,
        flags | DT_CALCRECT | DT_NOPREFIX,
    );
    SelectObject(dc, old);
    if created {
        DeleteObject(font);
    }
    DeleteDC(dc);
    let w = (rc.right - rc.left).max(0);
    let h = (rc.bottom - rc.top).max(0);
    if h <= 0 {
        (w, font_px)
    } else {
        (w, h)
    }
}

/// Measure text with `DT_WORDBREAK` (wrapping at `max_width`).
pub(crate) fn measure_wrapped(
    text: &str,
    font_px: i32,
    weight: u32,
    max_width: i32,
    align: TextAlign,
) -> (i32, i32) {
    let wide = to_wide(text);
    let align_flag = match align {
        TextAlign::Left => DT_LEFT,
        TextAlign::Center => DT_CENTER,
    };
    // SAFETY: temporary GDI objects only.
    unsafe {
        measure_flags(
            &wide,
            font_px,
            weight,
            max_width,
            align_flag | DT_WORDBREAK | DT_TOP,
        )
    }
}

/// Measure a single line (no wrapping).
pub(crate) fn measure_line(text: &str, font_px: i32, weight: u32) -> (i32, i32) {
    let wide = to_wide(text);
    // SAFETY: temporary GDI objects only.
    unsafe { measure_flags(&wide, font_px, weight, i32::MAX / 2, DT_SINGLELINE | DT_TOP) }
}

// SAFETY: temporary GDI objects only; `width`/`height` are positive.
unsafe fn rasterize_mask(
    wide: &[u16],
    font_px: i32,
    weight: u32,
    width: i32,
    height: i32,
    flags: u32,
) -> Option<TextMask> {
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
    let font = create_font(font_px, weight);
    let (font, created) = if font.is_null() {
        (GetStockObject(DEFAULT_GUI_FONT), false)
    } else {
        (font, true)
    };
    let old_font = SelectObject(dc, font);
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
        flags,
    );
    let len = width as usize * height as usize;
    let mut coverage = vec![0u8; len];
    let pixels = bits_ptr as *const u32;
    for (i, slot) in coverage.iter_mut().enumerate() {
        // SAFETY: `i < len` and the DIB holds `len` pixels.
        let px = *pixels.add(i);
        let b = (px & 0xFF) as u8;
        let g = ((px >> 8) & 0xFF) as u8;
        let r = ((px >> 16) & 0xFF) as u8;
        *slot = r.max(g).max(b);
    }
    SelectObject(dc, old_font);
    if created {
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

/// Rasterise a single line, truncated with an ellipsis when it exceeds
/// `max_width`. The mask is only as wide as the visible text (+2 px padding).
pub(crate) fn render_line(
    text: &str,
    font_px: i32,
    weight: u32,
    max_width: i32,
    align: TextAlign,
) -> Option<TextMask> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let wide = to_wide(text);
    let align_flag = match align {
        TextAlign::Left => DT_LEFT,
        TextAlign::Center => DT_CENTER,
    };
    // SAFETY: temporary GDI objects only.
    let (nat_w, nat_h) = unsafe {
        measure_flags(
            &wide,
            font_px,
            weight,
            i32::MAX / 2,
            align_flag | DT_SINGLELINE | DT_TOP,
        )
    };
    let clipped = nat_w > max_width;
    let width = nat_w.min(max_width).max(1) + 2;
    let height = nat_h.max(font_px).max(1) + 2;
    let mut flags = align_flag | DT_SINGLELINE | DT_TOP | DT_NOPREFIX;
    if clipped {
        flags |= DT_END_ELLIPSIS;
    }
    // SAFETY: temporary GDI objects only.
    unsafe { rasterize_mask(&wide, font_px, weight, width, height, flags) }
}

/// Rasterise wrapped text limited to `max_lines`; overflow is shortened with
/// an ellipsis. The mask is `max_width + 2` wide and `line_height * max_lines
/// + 2` high; text starts at the top-left (or top-centre with `Center`).
pub(crate) fn render_wrapped(
    text: &str,
    font_px: i32,
    weight: u32,
    max_width: i32,
    max_lines: i32,
    align: TextAlign,
) -> Option<TextMask> {
    let text = text.trim();
    if text.is_empty() || max_width < 4 || max_lines <= 0 {
        return None;
    }
    let align_flag = match align {
        TextAlign::Left => DT_LEFT,
        TextAlign::Center => DT_CENTER,
    };
    let line_h = {
        let (_, h) = measure_line("Ag", font_px, weight);
        h.max(font_px)
    };
    let max_height = line_h.saturating_mul(max_lines);
    let fits = |candidate: &str| -> bool {
        let (_, h) = measure_wrapped(candidate, font_px, weight, max_width, align);
        h <= max_height
    };
    let display = if fits(text) {
        text.to_string()
    } else {
        let chars: Vec<char> = text.chars().collect();
        let mut lo = 0usize;
        let mut hi = chars.len().saturating_sub(1);
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            let mut candidate: String = chars[..mid].iter().collect();
            let trimmed = candidate.trim_end().len();
            candidate.truncate(trimmed);
            candidate.push('…');
            if fits(&candidate) {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        let mut candidate: String = chars[..lo].iter().collect();
        let trimmed = candidate.trim_end().len();
        candidate.truncate(trimmed);
        candidate.push('…');
        candidate
    };
    let wide = to_wide(&display);
    let flags = align_flag | DT_WORDBREAK | DT_TOP | DT_NOPREFIX;
    // SAFETY: temporary GDI objects only.
    unsafe {
        rasterize_mask(
            &wide,
            font_px,
            weight,
            max_width + 2,
            max_height + 2,
            flags,
        )
    }
}

/// Rasterise already-measured wrapped text into an exact-size mask.
pub(crate) fn render_wrapped_exact(
    text: &str,
    font_px: i32,
    weight: u32,
    width: i32,
    height: i32,
    align: TextAlign,
) -> Option<TextMask> {
    let wide = to_wide(text.trim());
    let align_flag = match align {
        TextAlign::Left => DT_LEFT,
        TextAlign::Center => DT_CENTER,
    };
    // SAFETY: temporary GDI objects only.
    unsafe {
        rasterize_mask(
            &wide,
            font_px,
            weight,
            width.max(1),
            height.max(1),
            align_flag | DT_WORDBREAK | DT_TOP | DT_NOPREFIX,
        )
    }
}

/// Text weight constants (GDI `FW_*` values).
pub(crate) const WEIGHT_REGULAR: u32 = FW_NORMAL as u32;
pub(crate) const WEIGHT_MEDIUM: u32 = 500;
pub(crate) const WEIGHT_SEMIBOLD: u32 = 600;
