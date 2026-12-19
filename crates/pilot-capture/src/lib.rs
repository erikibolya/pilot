//! Pilot screen capture: one monitor at a time → JPEG for vision planning.
//!
//! On Windows this uses GDI (`GetDC(NULL)` + `BitBlt` + `GetDIBits`) to grab
//! the selected monitor at native pixel resolution and encodes it as JPEG.
//! Monitor helpers allow the client to follow the monitor that owns the
//! foreground window (or stay on the primary monitor and move opened windows
//! there). Other platforms compile the pure helpers but capture returns
//! [`CaptureError::Unsupported`] and [`capture_available`] is `false`.

/// One physical/virtual monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorInfo {
    /// 1-based monitor index; the primary monitor is always index 1.
    pub index: u32,
    /// Full monitor bounds in virtual-screen pixels.
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    /// Work area (excluding the taskbar) in virtual-screen pixels.
    pub work_left: i32,
    pub work_top: i32,
    pub work_width: i32,
    pub work_height: i32,
    /// True for the Windows primary monitor.
    pub is_primary: bool,
}

impl MonitorInfo {
    pub fn right(&self) -> i32 {
        self.left.saturating_add(self.width)
    }

    pub fn bottom(&self) -> i32 {
        self.top.saturating_add(self.height)
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right() && y >= self.top && y < self.bottom()
    }

    /// `(left, top, width, height)` in virtual-screen pixels.
    pub fn rect(&self) -> (i32, i32, i32, i32) {
        (self.left, self.top, self.width, self.height)
    }
}

/// One captured screen frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenCapture {
    /// 1-based monitor index (primary = 1).
    pub monitor: u32,
    /// Total number of monitors attached to the desktop.
    pub monitors: u32,
    /// Virtual-screen origin of the captured monitor (top-left pixel).
    pub origin_x: i32,
    pub origin_y: i32,
    /// True when the captured monitor is the primary monitor.
    pub is_primary: bool,
    /// Width of the captured image in pixels.
    pub width: u32,
    /// Height of the captured image in pixels.
    pub height: u32,
    /// JPEG bytes (`image/jpeg`).
    pub jpeg: Vec<u8>,
}

/// Errors from screen capture or JPEG encoding.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CaptureError {
    #[error("zachycení obrazovky není na této platformě dostupné")]
    Unsupported,
    #[error("neplatné rozměry snímku {0}×{1}")]
    InvalidSize(u32, u32),
    #[error("neplatná data snímku: {0}")]
    InvalidData(String),
    #[error("chyba rozhraní Windows: {0}")]
    Windows(String),
    #[error("nepodařilo se zakódovat snímek do JPEG: {0}")]
    Encode(String),
}

/// True when real screen capture is available on this platform.
pub fn capture_available() -> bool {
    cfg!(windows)
}

/// All monitors ordered with the primary monitor first (index 1), then by
/// position left-to-right/top-to-bottom. Empty on non-Windows platforms.
pub fn list_monitors() -> Vec<MonitorInfo> {
    #[cfg(windows)]
    {
        platform::list_monitors()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// The primary monitor when known.
pub fn primary_monitor() -> Option<MonitorInfo> {
    list_monitors().into_iter().find(|monitor| monitor.is_primary)
}

/// Monitor that contains the cursor (nearest/primary fallback).
pub fn cursor_monitor() -> Option<MonitorInfo> {
    #[cfg(windows)]
    {
        platform::cursor_monitor()
    }
    #[cfg(not(windows))]
    {
        primary_monitor()
    }
}

/// Monitor that owns the foreground window (falls back to the cursor monitor,
/// then the primary monitor).
pub fn foreground_monitor() -> Option<MonitorInfo> {
    #[cfg(windows)]
    {
        platform::foreground_monitor()
    }
    #[cfg(not(windows))]
    {
        cursor_monitor()
    }
}

/// Native OS handle of the current foreground window (0 when none).
pub fn foreground_window_handle() -> isize {
    #[cfg(windows)]
    {
        platform::foreground_window_handle()
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// Moves the foreground window to the primary monitor when it currently sits
/// on another monitor (Pilot's own windows are left alone). Returns `Ok(true)`
/// when a move happened and `Ok(false)` when it was already on the primary
/// monitor, belonged to Pilot, or no foreground window existed.
pub fn move_foreground_window_to_primary() -> Result<bool, String> {
    #[cfg(windows)]
    {
        platform::move_foreground_window_to_primary()
    }
    #[cfg(not(windows))]
    {
        Ok(false)
    }
}

/// Capture one monitor at native pixel resolution as a JPEG.
///
/// `quality` is the JPEG quality (1–100, clamped); 70 is a good balance for
/// vision models. On non-Windows platforms this returns
/// [`CaptureError::Unsupported`].
pub fn capture_monitor_jpeg(
    monitor: &MonitorInfo,
    quality: u8,
) -> Result<ScreenCapture, CaptureError> {
    #[cfg(windows)]
    {
        platform::capture_monitor_jpeg(monitor, quality)
    }
    #[cfg(not(windows))]
    {
        let _ = (monitor, quality);
        Err(CaptureError::Unsupported)
    }
}

/// Capture the primary monitor at native pixel resolution as a JPEG.
pub fn capture_primary_jpeg(quality: u8) -> Result<ScreenCapture, CaptureError> {
    #[cfg(windows)]
    {
        platform::capture_primary_jpeg(quality)
    }
    #[cfg(not(windows))]
    {
        let _ = quality;
        Err(CaptureError::Unsupported)
    }
}

/// Maximum number of `inspect` crops attached to one fresh UI update.
pub const MAX_INSPECT_CROPS: usize = 3;

/// Largest output size for an enlarged `inspect` crop.
const INSPECT_MAX_OUTPUT_WIDTH: u32 = 1400;
const INSPECT_MAX_OUTPUT_HEIGHT: u32 = 1000;
const INSPECT_MAX_ZOOM: u32 = 3;

/// Enlarged crop of a captured monitor produced by the `inspect` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenCrop {
    /// 1-based monitor index (same as the full frame).
    pub monitor: u32,
    /// Total number of monitors on the desktop.
    pub monitors: u32,
    /// Clamped region in original monitor pixels.
    pub region_x: u32,
    pub region_y: u32,
    pub region_width: u32,
    pub region_height: u32,
    /// Output image dimensions (`region_* * zoom`).
    pub width: u32,
    pub height: u32,
    pub zoom: u32,
    /// JPEG bytes of the enlarged crop.
    pub jpeg: Vec<u8>,
}

/// Cropped and enlarged RGB pixels (top-down, tightly packed RGB).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionRgb {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub zoom: u32,
    pub rgb: Vec<u8>,
}

fn inspect_zoom(width: u32, height: u32) -> u32 {
    let mut zoom = 1u32;
    while zoom < INSPECT_MAX_ZOOM {
        let next = zoom + 1;
        let fits_width = width
            .checked_mul(next)
            .map(|value| value <= INSPECT_MAX_OUTPUT_WIDTH)
            .unwrap_or(false);
        let fits_height = height
            .checked_mul(next)
            .map(|value| value <= INSPECT_MAX_OUTPUT_HEIGHT)
            .unwrap_or(false);
        if fits_width && fits_height {
            zoom = next;
        } else {
            break;
        }
    }
    zoom
}

/// Crop a region out of a packed RGB monitor frame and enlarge it with
/// nearest-neighbour scaling so small text becomes readable to vision models.
/// Parts outside the frame are clamped; a region completely outside the frame
/// is rejected.
pub fn crop_upscale_rgb(
    rgb: &[u8],
    src_width: u32,
    src_height: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> Result<RegionRgb, CaptureError> {
    if src_width == 0 || src_height == 0 {
        return Err(CaptureError::InvalidSize(src_width, src_height));
    }
    if width <= 0 || height <= 0 {
        return Err(CaptureError::InvalidSize(
            width.max(0) as u32,
            height.max(0) as u32,
        ));
    }
    let expected = (src_width as usize)
        .checked_mul(src_height as usize)
        .and_then(|pixels| pixels.checked_mul(3))
        .ok_or_else(|| CaptureError::InvalidData("příliš velký snímek".to_string()))?;
    if rgb.len() != expected {
        return Err(CaptureError::InvalidData(format!(
            "čekáno {expected} bajtů RGB, přišlo {}",
            rgb.len()
        )));
    }
    let src_w = src_width as i64;
    let src_h = src_height as i64;
    let left = (x as i64).clamp(0, src_w);
    let top = (y as i64).clamp(0, src_h);
    let right = (x as i64 + width as i64).clamp(0, src_w);
    let bottom = (y as i64 + height as i64).clamp(0, src_h);
    if right <= left || bottom <= top {
        return Err(CaptureError::InvalidData(format!(
            "výřez {x},{y} {width}x{height} je mimo snímek {src_width}x{src_height}"
        )));
    }
    let region_w = (right - left) as u32;
    let region_h = (bottom - top) as u32;
    let zoom = inspect_zoom(region_w, region_h);
    let out_w = region_w
        .checked_mul(zoom)
        .ok_or_else(|| CaptureError::InvalidData("příliš velký výřez".to_string()))?;
    let out_h = region_h
        .checked_mul(zoom)
        .ok_or_else(|| CaptureError::InvalidData("příliš velký výřez".to_string()))?;
    let mut out = Vec::with_capacity(out_w as usize * out_h as usize * 3);
    let src_stride = src_width as usize * 3;
    for oy in 0..out_h {
        let sy = top as u32 + oy / zoom;
        for ox in 0..out_w {
            let sx = left as u32 + ox / zoom;
            let offset = sy as usize * src_stride + sx as usize * 3;
            out.extend_from_slice(&rgb[offset..offset + 3]);
        }
    }
    Ok(RegionRgb {
        x: left as u32,
        y: top as u32,
        width: region_w,
        height: region_h,
        zoom,
        rgb: out,
    })
}

/// Capture one monitor and additionally produce enlarged crops for valid
/// `inspect` regions. Invalid or duplicate regions are skipped silently.
pub fn capture_monitor_jpeg_with_inspections(
    monitor: &MonitorInfo,
    quality: u8,
    inspect_regions: &[(i32, i32, i32, i32)],
) -> Result<(ScreenCapture, Vec<ScreenCrop>), CaptureError> {
    #[cfg(windows)]
    {
        platform::capture_monitor_inspected(monitor, quality, inspect_regions)
    }
    #[cfg(not(windows))]
    {
        let _ = (monitor, quality, inspect_regions);
        Err(CaptureError::Unsupported)
    }
}

/// Primary-monitor variant of [`capture_monitor_jpeg_with_inspections`].
pub fn capture_primary_jpeg_with_inspections(
    quality: u8,
    inspect_regions: &[(i32, i32, i32, i32)],
) -> Result<(ScreenCapture, Vec<ScreenCrop>), CaptureError> {
    #[cfg(windows)]
    {
        platform::capture_primary_inspected(quality, inspect_regions)
    }
    #[cfg(not(windows))]
    {
        let _ = (quality, inspect_regions);
        Err(CaptureError::Unsupported)
    }
}

/// Convert tightly packed, top-down 32-bit BGRA pixels to packed RGB.
pub fn bgra_to_rgb(bgra: &[u8], width: u32, height: u32) -> Result<Vec<u8>, CaptureError> {
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| CaptureError::InvalidData("příliš velký snímek".to_string()))?;
    let expected = pixels
        .checked_mul(4)
        .ok_or_else(|| CaptureError::InvalidData("příliš velký snímek".to_string()))?;
    if bgra.len() != expected {
        return Err(CaptureError::InvalidData(format!(
            "čekáno {expected} bajtů BGRA, přišlo {}",
            bgra.len()
        )));
    }
    let rgb_len = pixels
        .checked_mul(3)
        .ok_or_else(|| CaptureError::InvalidData("příliš velký snímek".to_string()))?;
    let mut rgb = Vec::with_capacity(rgb_len);
    for pixel in bgra.chunks_exact(4) {
        rgb.push(pixel[2]);
        rgb.push(pixel[1]);
        rgb.push(pixel[0]);
    }
    Ok(rgb)
}

/// Encode tightly packed RGB pixels as a JPEG with the given quality (1–100).
pub fn encode_jpeg_rgb(
    rgb: &[u8],
    width: u32,
    height: u32,
    quality: u8,
) -> Result<Vec<u8>, CaptureError> {
    if width == 0 || height == 0 {
        return Err(CaptureError::InvalidSize(width, height));
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(3))
        .ok_or_else(|| CaptureError::InvalidData("příliš velký snímek".to_string()))?;
    if rgb.len() != expected {
        return Err(CaptureError::InvalidData(format!(
            "čekáno {expected} bajtů RGB, přišlo {}",
            rgb.len()
        )));
    }
    let width = u16::try_from(width)
        .map_err(|_| CaptureError::InvalidData(format!("šířka {width} je příliš velká")))?;
    let height = u16::try_from(height)
        .map_err(|_| CaptureError::InvalidData(format!("výška {height} je příliš velká")))?;
    let mut out = Vec::new();
    let encoder = jpeg_encoder::Encoder::new(&mut out, quality.clamp(1, 100));
    encoder
        .encode(rgb, width, height, jpeg_encoder::ColorType::Rgb)
        .map_err(|error| CaptureError::Encode(error.to_string()))?;
    Ok(out)
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::sync::Once;

    use windows_sys::Win32::Foundation::{GetLastError, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, EnumDisplayMonitors,
        GetDC, GetDIBits, GetMonitorInfoW, ReleaseDC, SelectObject, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, HMONITOR,
        MONITORINFO, SRCCOPY,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowRect,
        GetWindowThreadProcessId, IsIconic, IsZoomed, SetProcessDPIAware, SetWindowPos, ShowWindow,
        SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOZORDER, SW_MAXIMIZE, SW_RESTORE,
    };

    /// `MONITORINFOF_PRIMARY` flag value from `MONITORINFO::dwFlags`.
    const MONITORINFOF_PRIMARY: u32 = 1;

    use super::{
        bgra_to_rgb, crop_upscale_rgb, encode_jpeg_rgb, CaptureError, MonitorInfo, ScreenCapture,
        ScreenCrop, MAX_INSPECT_CROPS,
    };

    fn ensure_awareness() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            // SAFETY: only affects process-wide DPI awareness; failure is harmless.
            unsafe {
                if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == 0 {
                    SetProcessDPIAware();
                }
            }
        });
    }

    struct ScreenDc(HDC);

    impl Drop for ScreenDc {
        fn drop(&mut self) {
            // SAFETY: the DC was obtained from GetDC(NULL); releasing it once is valid.
            unsafe {
                ReleaseDC(std::ptr::null_mut(), self.0);
            }
        }
    }

    struct MemoryDc(HDC);

    impl Drop for MemoryDc {
        fn drop(&mut self) {
            // SAFETY: the DC was created by CreateCompatibleDC and is deleted once.
            unsafe {
                DeleteDC(self.0);
            }
        }
    }

    struct Bitmap(HBITMAP);

    impl Drop for Bitmap {
        fn drop(&mut self) {
            // SAFETY: the bitmap was created by CreateCompatibleBitmap and is deleted once.
            unsafe {
                DeleteObject(self.0 as HGDIOBJ);
            }
        }
    }

    /// Restores the object that was selected into the memory DC before ours.
    struct SelectedObject {
        dc: HDC,
        previous: HGDIOBJ,
    }

    impl Drop for SelectedObject {
        fn drop(&mut self) {
            // SAFETY: `dc` is alive for the whole scope and `previous` came from SelectObject.
            unsafe {
                SelectObject(self.dc, self.previous);
            }
        }
    }

    fn win32_error(context: &str) -> CaptureError {
        let error = std::io::Error::last_os_error();
        CaptureError::Windows(format!("{context}: {error}"))
    }

    unsafe extern "system" fn enum_monitor_proc(
        monitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: isize,
    ) -> i32 {
        // SAFETY: `data` points to the Vec<HMONITOR> owned by list_monitors below.
        let monitors = &mut *(data as *mut Vec<HMONITOR>);
        monitors.push(monitor);
        1
    }

    pub(super) fn list_monitors() -> Vec<MonitorInfo> {
        ensure_awareness();
        let mut handles: Vec<HMONITOR> = Vec::new();
        // SAFETY: the callback only pushes into the live `handles` vector.
        let enumerated = unsafe {
            EnumDisplayMonitors(
                std::ptr::null_mut(),
                std::ptr::null(),
                Some(enum_monitor_proc),
                (&mut handles as *mut Vec<HMONITOR>) as isize,
            )
        };
        if enumerated == 0 {
            return Vec::new();
        }
        let mut monitors: Vec<MonitorInfo> = Vec::new();
        for handle in handles {
            // SAFETY: `handle` came from EnumDisplayMonitors and MONITORINFO is initialised.
            unsafe {
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(handle, &mut info) == 0 {
                    continue;
                }
                let rc = info.rcMonitor;
                let work = info.rcWork;
                if rc.right <= rc.left || rc.bottom <= rc.top {
                    continue;
                }
                monitors.push(MonitorInfo {
                    index: 0,
                    left: rc.left,
                    top: rc.top,
                    width: rc.right - rc.left,
                    height: rc.bottom - rc.top,
                    work_left: work.left,
                    work_top: work.top,
                    work_width: (work.right - work.left).max(1),
                    work_height: (work.bottom - work.top).max(1),
                    is_primary: (info.dwFlags & MONITORINFOF_PRIMARY) != 0,
                });
            }
        }
        // Primary first, then stable by position (left-to-right, top-to-bottom).
        monitors.sort_by_key(|monitor| (!monitor.is_primary, monitor.left, monitor.top));
        for (index, monitor) in monitors.iter_mut().enumerate() {
            monitor.index = index as u32 + 1;
        }
        monitors
    }

    fn rect_intersection_area(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> i64 {
        // Rectangles are (left, top, right, bottom).
        let w = (a.2.min(b.2) - a.0.max(b.0)).max(0) as i64;
        let h = (a.3.min(b.3) - a.1.max(b.1)).max(0) as i64;
        w * h
    }

    fn monitor_for_rect(
        monitors: &[MonitorInfo],
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    ) -> Option<MonitorInfo> {
        if monitors.is_empty() {
            return None;
        }
        let rect = (left, top, right, bottom);
        let mut best = monitors[0];
        let mut best_area: i64 = -1;
        for monitor in monitors {
            let area = rect_intersection_area(
                rect,
                (monitor.left, monitor.top, monitor.right(), monitor.bottom()),
            );
            if area > best_area {
                best_area = area;
                best = *monitor;
            }
        }
        if best_area > 0 {
            return Some(best);
        }
        let cx = left + (right - left) / 2;
        let cy = top + (bottom - top) / 2;
        let mut nearest = monitors[0];
        let mut best_dist = i64::MAX;
        for monitor in monitors {
            let nx = cx.clamp(monitor.left, monitor.right() - 1);
            let ny = cy.clamp(monitor.top, monitor.bottom() - 1);
            let dx = (cx - nx) as i64;
            let dy = (cy - ny) as i64;
            let dist = dx * dx + dy * dy;
            if dist < best_dist {
                best_dist = dist;
                nearest = *monitor;
            }
        }
        Some(nearest)
    }

    fn monitor_for_point(monitors: &[MonitorInfo], x: i32, y: i32) -> Option<MonitorInfo> {
        monitors
            .iter()
            .find(|monitor| monitor.contains(x, y))
            .copied()
            .or_else(|| monitor_for_rect(monitors, x, y, x + 1, y + 1))
    }

    fn primary_monitor_info() -> Option<MonitorInfo> {
        let monitors = list_monitors();
        monitors
            .iter()
            .find(|monitor| monitor.is_primary)
            .copied()
            .or_else(|| monitors.first().copied())
    }

    pub(super) fn cursor_monitor() -> Option<MonitorInfo> {
        ensure_awareness();
        let monitors = list_monitors();
        // SAFETY: GetCursorPos only fills a live POINT.
        let mut point = POINT::default();
        let ok = unsafe { GetCursorPos(&mut point) };
        if ok != 0 {
            if let Some(monitor) = monitor_for_point(&monitors, point.x, point.y) {
                return Some(monitor);
            }
        }
        monitors
            .iter()
            .find(|monitor| monitor.is_primary)
            .copied()
            .or_else(|| monitors.first().copied())
    }

    pub(super) fn foreground_window_handle() -> isize {
        // SAFETY: GetForegroundWindow has no preconditions.
        unsafe { GetForegroundWindow() as isize }
    }

    pub(super) fn foreground_monitor() -> Option<MonitorInfo> {
        ensure_awareness();
        let monitors = list_monitors();
        // SAFETY: GetForegroundWindow/GetWindowRect only read window state.
        unsafe {
            let hwnd = GetForegroundWindow();
            if !hwnd.is_null() {
                let mut rect = RECT::default();
                if GetWindowRect(hwnd, &mut rect) != 0
                    && rect.right > rect.left
                    && rect.bottom > rect.top
                {
                    if let Some(monitor) =
                        monitor_for_rect(&monitors, rect.left, rect.top, rect.right, rect.bottom)
                    {
                        return Some(monitor);
                    }
                }
            }
        }
        // Fallback: cursor monitor, then primary.
        let mut point = POINT::default();
        // SAFETY: GetCursorPos only fills a live POINT.
        if unsafe { GetCursorPos(&mut point) } != 0 {
            if let Some(monitor) = monitor_for_point(&monitors, point.x, point.y) {
                return Some(monitor);
            }
        }
        monitors
            .iter()
            .find(|monitor| monitor.is_primary)
            .copied()
            .or_else(|| monitors.first().copied())
    }

    fn capture_monitor_rgb(
        monitor: &MonitorInfo,
    ) -> Result<(u32, u32, Vec<u8>), CaptureError> {
        ensure_awareness();
        let width = monitor.width;
        let height = monitor.height;
        if width <= 0 || height <= 0 {
            return Err(CaptureError::InvalidSize(
                width.max(0) as u32,
                height.max(0) as u32,
            ));
        }
        let width_u32 = width as u32;
        let height_u32 = height as u32;
        // SAFETY: every GDI object below is wrapped in a guard that releases it
        // on all exit paths (including `?`). The bitmap is deselected before
        // GetDIBits, as required by its documentation.
        unsafe {
            let screen_dc = GetDC(std::ptr::null_mut());
            if screen_dc.is_null() {
                return Err(win32_error("GetDC(NULL) selhal"));
            }
            let screen_dc = ScreenDc(screen_dc);

            let mem_dc = CreateCompatibleDC(screen_dc.0);
            if mem_dc.is_null() {
                return Err(win32_error("CreateCompatibleDC selhal"));
            }
            let mem_dc = MemoryDc(mem_dc);

            let bitmap = CreateCompatibleBitmap(screen_dc.0, width, height);
            if bitmap.is_null() {
                return Err(win32_error("CreateCompatibleBitmap selhal"));
            }
            let bitmap = Bitmap(bitmap);

            let previous = SelectObject(mem_dc.0, bitmap.0 as HGDIOBJ);
            if previous.is_null() || previous as isize == -1 {
                return Err(win32_error("SelectObject selhal"));
            }
            let selected = SelectedObject {
                dc: mem_dc.0,
                previous,
            };

            let copied = BitBlt(
                mem_dc.0,
                0,
                0,
                width,
                height,
                screen_dc.0,
                monitor.left,
                monitor.top,
                SRCCOPY | CAPTUREBLT,
            );
            if copied == 0 {
                return Err(win32_error("BitBlt selhal"));
            }

            // Deselect the bitmap before GetDIBits (documented requirement).
            drop(selected);

            let mut info = BITMAPINFO::default();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };
            let mut pixels = vec![0u8; width_u32 as usize * height_u32 as usize * 4];
            let lines = GetDIBits(
                mem_dc.0,
                bitmap.0,
                0,
                height_u32,
                pixels.as_mut_ptr().cast::<c_void>(),
                &mut info,
                DIB_RGB_COLORS,
            );
            if lines == 0 {
                return Err(win32_error("GetDIBits selhal"));
            }

            let rgb = bgra_to_rgb(&pixels, width_u32, height_u32)?;
            Ok((width_u32, height_u32, rgb))
        }
    }

    pub(super) fn capture_monitor_inspected(
        monitor: &MonitorInfo,
        quality: u8,
        inspect_regions: &[(i32, i32, i32, i32)],
    ) -> Result<(ScreenCapture, Vec<ScreenCrop>), CaptureError> {
        let (width, height, rgb) = capture_monitor_rgb(monitor)?;
        let monitors = list_monitors().len().max(1) as u32;
        let jpeg = encode_jpeg_rgb(&rgb, width, height, quality)?;
        let mut crops = Vec::new();
        let mut seen: Vec<(i32, i32, i32, i32)> = Vec::new();
        for &region in inspect_regions.iter().take(MAX_INSPECT_CROPS) {
            if seen.contains(&region) {
                continue;
            }
            seen.push(region);
            let Ok(out) =
                crop_upscale_rgb(&rgb, width, height, region.0, region.1, region.2, region.3)
            else {
                continue;
            };
            let out_w = out.width.saturating_mul(out.zoom);
            let out_h = out.height.saturating_mul(out.zoom);
            let crop_jpeg = encode_jpeg_rgb(&out.rgb, out_w, out_h, quality.max(80))?;
            crops.push(ScreenCrop {
                monitor: monitor.index,
                monitors,
                region_x: out.x,
                region_y: out.y,
                region_width: out.width,
                region_height: out.height,
                width: out_w,
                height: out_h,
                zoom: out.zoom,
                jpeg: crop_jpeg,
            });
        }
        Ok((
            ScreenCapture {
                monitor: monitor.index,
                monitors,
                origin_x: monitor.left,
                origin_y: monitor.top,
                is_primary: monitor.is_primary,
                width,
                height,
                jpeg,
            },
            crops,
        ))
    }

    pub(super) fn capture_monitor_jpeg(
        monitor: &MonitorInfo,
        quality: u8,
    ) -> Result<ScreenCapture, CaptureError> {
        capture_monitor_inspected(monitor, quality, &[]).map(|(capture, _)| capture)
    }

    fn fallback_primary_monitor() -> MonitorInfo {
        // SAFETY: GetSystemMetrics only reads system parameters.
        let (width, height) = unsafe {
            let width = GetSystemMetrics(SM_CXSCREEN);
            let height = GetSystemMetrics(SM_CYSCREEN);
            (width, height)
        };
        MonitorInfo {
            index: 1,
            left: 0,
            top: 0,
            width,
            height,
            work_left: 0,
            work_top: 0,
            work_width: width.max(1),
            work_height: height.max(1),
            is_primary: true,
        }
    }

    pub(super) fn capture_primary_inspected(
        quality: u8,
        inspect_regions: &[(i32, i32, i32, i32)],
    ) -> Result<(ScreenCapture, Vec<ScreenCrop>), CaptureError> {
        let monitor = primary_monitor_info().unwrap_or_else(fallback_primary_monitor);
        capture_monitor_inspected(&monitor, quality, inspect_regions)
    }

    pub(super) fn capture_primary_jpeg(quality: u8) -> Result<ScreenCapture, CaptureError> {
        capture_primary_inspected(quality, &[]).map(|(capture, _)| capture)
    }

    pub(super) fn move_foreground_window_to_primary() -> Result<bool, String> {
        ensure_awareness();
        let monitors = list_monitors();
        let Some(primary) = monitors.iter().find(|monitor| monitor.is_primary).copied() else {
            return Ok(false);
        };
        // SAFETY: all handles/rects are live locals; Win32 calls are checked.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return Ok(false);
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == GetCurrentProcessId() {
                // Never move Pilot's own Settings window.
                return Ok(false);
            }
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect) == 0
                || rect.right <= rect.left
                || rect.bottom <= rect.top
            {
                return Ok(false);
            }
            let Some(current) =
                monitor_for_rect(&monitors, rect.left, rect.top, rect.right, rect.bottom)
            else {
                return Ok(false);
            };
            if current.index == primary.index {
                return Ok(false);
            }

            let was_zoomed = IsZoomed(hwnd) != 0;
            if IsIconic(hwnd) != 0 || was_zoomed {
                ShowWindow(hwnd, SW_RESTORE);
            }
            if was_zoomed {
                // Re-read the restored size so maximizing keeps a sane window size on the primary.
                let _ = GetWindowRect(hwnd, &mut rect);
            }
            let width = (rect.right - rect.left).clamp(320, primary.work_width.max(320));
            let height = (rect.bottom - rect.top).clamp(240, primary.work_height.max(240));
            let x = primary.work_left + (primary.work_width - width) / 2;
            let y = primary.work_top + (primary.work_height - height) / 2;
            let moved = SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                x,
                y,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            if moved == 0 {
                let code = GetLastError();
                return Err(format!(
                    "okno se nepodařilo přesunout na primární monitor (chyba Win32 {code})"
                ));
            }
            if was_zoomed {
                ShowWindow(hwnd, SW_MAXIMIZE);
            }
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_to_rgb_swaps_channels_and_drops_alpha() {
        // 2x1 image: red pixel then blue pixel (top-down BGRA).
        let bgra = [0, 0, 255, 255, 255, 0, 0, 128];
        let rgb = bgra_to_rgb(&bgra, 2, 1).unwrap();
        assert_eq!(rgb, vec![255, 0, 0, 0, 0, 255]);
    }

    #[test]
    fn bgra_to_rgb_handles_multi_row_images() {
        // 2x2: (red, green) / (blue, white)
        let bgra = [
            0, 0, 255, 255, 0, 255, 0, 255, // row 1
            255, 0, 0, 255, 255, 255, 255, 255, // row 2
        ];
        let rgb = bgra_to_rgb(&bgra, 2, 2).unwrap();
        assert_eq!(rgb, vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
    }

    #[test]
    fn bgra_to_rgb_rejects_wrong_length() {
        let error = bgra_to_rgb(&[0, 0, 0], 1, 1).unwrap_err();
        assert!(matches!(error, CaptureError::InvalidData(_)), "{error}");
    }

    #[test]
    fn encode_jpeg_rgb_produces_valid_jpeg_markers() {
        let width = 16u32;
        let height = 8u32;
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for y in 0..height {
            for x in 0..width {
                rgb.push((x * 16) as u8);
                rgb.push((y * 32) as u8);
                rgb.push(((x + y) * 8) as u8);
            }
        }
        let jpeg = encode_jpeg_rgb(&rgb, width, height, 70).unwrap();
        assert!(jpeg.len() > 100, "jpeg too small: {}", jpeg.len());
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8], "missing SOI marker");
        assert_eq!(&jpeg[jpeg.len() - 2..], &[0xFF, 0xD9], "missing EOI marker");
    }

    #[test]
    fn encode_jpeg_rgb_rejects_bad_input() {
        let error = encode_jpeg_rgb(&[0; 3], 0, 1, 70).unwrap_err();
        assert!(matches!(error, CaptureError::InvalidSize(0, 1)), "{error}");

        let error = encode_jpeg_rgb(&[0; 5], 2, 1, 70).unwrap_err();
        assert!(matches!(error, CaptureError::InvalidData(_)), "{error}");
    }

    #[test]
    fn crop_upscale_rgb_zooms_small_regions_and_maps_pixels() {
        // 4x4 source: each pixel encodes (x, y) in red/green, blue constant.
        let mut rgb = Vec::new();
        for y in 0..4u8 {
            for x in 0..4u8 {
                rgb.extend_from_slice(&[x, y, 99]);
            }
        }
        let region = crop_upscale_rgb(&rgb, 4, 4, 1, 1, 2, 2).unwrap();
        assert_eq!((region.x, region.y, region.width, region.height), (1, 1, 2, 2));
        assert_eq!(region.zoom, 3, "small crop is enlarged up to 3x");
        assert_eq!((region.rgb.len()), 6 * 6 * 3);
        // Top-left output pixel maps to source (1,1); 3x3 block maps to same source pixel.
        assert_eq!(&region.rgb[0..3], &[1, 1, 99]);
        let bottom_right = (5 * 6 + 5) * 3;
        assert_eq!(&region.rgb[bottom_right..bottom_right + 3], &[2, 2, 99]);
        let block = (2 * 6 + 2) * 3;
        assert_eq!(&region.rgb[block..block + 3], &[1, 1, 99]);
    }

    #[test]
    fn crop_upscale_rgb_clamps_edges_and_rejects_outside_regions() {
        let rgb = vec![7u8; 4 * 4 * 3];
        // Negative origin + overhanging size clamps to (0,0)-(2,2).
        let clamped = crop_upscale_rgb(&rgb, 4, 4, -1, -1, 3, 3).unwrap();
        assert_eq!((clamped.x, clamped.y, clamped.width, clamped.height), (0, 0, 2, 2));
        // Large regions are not enlarged beyond the output cap.
        let big = vec![7u8; 1600 * 1200 * 3];
        let large = crop_upscale_rgb(&big, 1600, 1200, 0, 0, 1500, 1000).unwrap();
        assert_eq!(large.width, 1500);
        assert_eq!(large.height, 1000);
        assert_eq!(large.zoom, 1);
        // Completely outside the frame.
        let error = crop_upscale_rgb(&rgb, 4, 4, 10, 10, 5, 5).unwrap_err();
        assert!(matches!(error, CaptureError::InvalidData(_)), "{error}");
        // Non-positive dimensions.
        let error = crop_upscale_rgb(&rgb, 4, 4, 0, 0, 0, 3).unwrap_err();
        assert!(matches!(error, CaptureError::InvalidSize(0, 3)), "{error}");
        // Wrong source buffer size.
        let error = crop_upscale_rgb(&[0; 3], 4, 4, 0, 0, 2, 2).unwrap_err();
        assert!(matches!(error, CaptureError::InvalidData(_)), "{error}");
    }

    #[test]
    fn crop_upscale_rgb_respects_output_caps() {
        let rgb = vec![1u8; 500 * 400 * 3];
        let region = crop_upscale_rgb(&rgb, 500, 400, 0, 0, 500, 400).unwrap();
        assert_eq!(region.zoom, 2, "2x fits 1400x1000, 3x would be 1500x1200");
        assert_eq!((region.width * region.zoom, region.height * region.zoom), (1000, 800));
        let strip = crop_upscale_rgb(&[2u8; 950 * 80 * 3], 950, 80, 0, 0, 950, 80).unwrap();
        assert_eq!(strip.zoom, 1, "wide strip would exceed max width when zoomed");
    }

    #[test]
    fn capture_available_matches_platform() {
        assert_eq!(capture_available(), cfg!(windows));
        #[cfg(not(windows))]
        {
            let error = capture_primary_jpeg(70).unwrap_err();
            assert_eq!(error, CaptureError::Unsupported);
        }
    }

    #[test]
    fn monitor_info_contains_and_rect_handle_negative_origins() {
        let left = MonitorInfo {
            index: 2,
            left: -1920,
            top: 0,
            width: 1920,
            height: 1080,
            work_left: -1920,
            work_top: 0,
            work_width: 1920,
            work_height: 1032,
            is_primary: false,
        };
        assert!(left.contains(-1920, 0));
        assert!(left.contains(-1, 1079));
        assert!(!left.contains(0, 0));
        assert_eq!(left.right(), 0);
        assert_eq!(left.bottom(), 1080);
        assert_eq!(left.rect(), (-1920, 0, 1920, 1080));
    }

    /// Manual live check (needs an interactive desktop):
    /// `cargo test -p pilot-capture -- --ignored capture_inspected_region_live`.
    #[test]
    #[ignore]
    fn capture_inspected_region_live() {
        if !capture_available() {
            return;
        }
        let monitors = list_monitors();
        assert!(!monitors.is_empty(), "no monitors enumerated");
        let monitor = monitors[0];
        let regions = [
            (100, 100, 345, 60),
            (100, 100, 345, 60),     // duplicate skipped
            (99999, 99999, 10, 10),  // outside frame skipped
        ];
        let (capture, crops) =
            capture_monitor_jpeg_with_inspections(&monitor, 70, &regions).unwrap();
        assert_eq!(capture.monitor, 1);
        assert!(capture.jpeg.len() > 1000);
        assert_eq!(crops.len(), 1, "one valid unique crop expected");
        let crop = &crops[0];
        assert_eq!(crop.monitor, 1);
        assert_eq!((crop.region_x, crop.region_y), (100, 100));
        assert_eq!((crop.region_width, crop.region_height), (345, 60));
        assert_eq!(crop.width, 345 * crop.zoom);
        assert_eq!(crop.height, 60 * crop.zoom);
        assert!(crop.zoom >= 1 && crop.zoom <= 3);
        assert!(crop.jpeg.len() > 500);
        assert_eq!(&crop.jpeg[..2], &[0xFF, 0xD8]);
        assert_eq!(&crop.jpeg[crop.jpeg.len() - 2..], &[0xFF, 0xD9]);
    }

    /// Manual live check (needs an interactive desktop):
    /// `cargo test -p pilot-capture -- --ignored capture_primary_monitor_live`.
    #[test]
    #[ignore]
    fn capture_primary_monitor_live() {
        if !capture_available() {
            return;
        }
        let monitors = list_monitors();
        assert!(!monitors.is_empty(), "no monitors enumerated");
        assert!(monitors[0].is_primary);
        assert_eq!(monitors[0].index, 1);
        assert!(monitors.iter().all(|m| m.width > 0 && m.height > 0));
        let capture = capture_primary_jpeg(70).expect("capture primary monitor");
        assert_eq!(capture.monitor, 1);
        assert!(capture.monitors >= 1);
        assert!(capture.is_primary);
        assert_eq!((capture.origin_x, capture.origin_y), (0, 0));
        assert!(capture.width > 0 && capture.height > 0);
        assert!(
            capture.jpeg.len() > 1000,
            "jpeg too small: {}",
            capture.jpeg.len()
        );
        assert_eq!(&capture.jpeg[..2], &[0xFF, 0xD8]);
        assert_eq!(&capture.jpeg[capture.jpeg.len() - 2..], &[0xFF, 0xD9]);

        // Capture every monitor (including negative-origin side monitors).
        for monitor in &monitors {
            let c = capture_monitor_jpeg(monitor, 60)
                .unwrap_or_else(|error| panic!("capture monitor {} failed: {error}", monitor.index));
            assert_eq!(c.monitor, monitor.index);
            assert_eq!(c.origin_x, monitor.left);
            assert_eq!(c.origin_y, monitor.top);
            assert_eq!(c.width as i32, monitor.width);
            assert_eq!(c.height as i32, monitor.height);
            assert!(c.jpeg.len() > 1000);
        }
    }
}
