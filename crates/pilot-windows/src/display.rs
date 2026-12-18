//! Monitor / DPI helpers shared by the Windows overlays.
//!
//! The OS queries are Windows-only; the pure scaling helpers are always
//! compiled and unit tested without touching a real desktop or creating any
//! window.

#![allow(dead_code)]

use std::sync::Once;

use crate::helpers::sanitize_scale;

/// Convert a monitor DPI value to a sanitised overlay scale factor
/// (`dpi / 96`, clamped to `0.5..=4.0`). A zero/missing DPI falls back to
/// `1.0`.
pub(crate) fn scale_from_dpi(dpi: u32) -> f32 {
    if dpi == 0 {
        1.0
    } else {
        sanitize_scale(dpi as f32 / 96.0)
    }
}

/// Opt the process into per-monitor DPI awareness (`PER_MONITOR_AWARE_V2`,
/// falling back to `SetProcessDPIAware` on older systems).
///
/// Idempotent and thread-safe: the first call wins and later calls are
/// no-ops. Overlay UI threads call this before creating their windows, and the
/// host runtime may also call it once at startup.
pub fn ensure_dpi_awareness() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        #[cfg(windows)]
        {
            // SAFETY: both functions only affect process-wide DPI awareness;
            // failure (e.g. awareness already set by a manifest) is harmless.
            unsafe {
                use windows_sys::Win32::UI::HiDpi::{
                    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                };
                use windows_sys::Win32::UI::WindowsAndMessaging::SetProcessDPIAware;
                if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == 0 {
                    SetProcessDPIAware();
                }
            }
        }
    });
}

/// Work area `(left, top, right, bottom)` and DPI scale of the monitor that
/// contains the cursor (the nearest monitor when the cursor sits between
/// monitors). Returns `None` when any of the monitor APIs fail so callers can
/// fall back to the primary monitor.
#[cfg(windows)]
pub(crate) fn monitor_work_area_at_cursor() -> Option<(i32, i32, i32, i32, f32)> {
    use std::mem::size_of;
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

    // SAFETY: all pointers reference live stack locals; the monitor handle is
    // only read by the following queries.
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt) == 0 {
            return None;
        }
        let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        if monitor.is_null() {
            return None;
        }
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        let rc = info.rcWork;
        if rc.right <= rc.left || rc.bottom <= rc.top {
            return None;
        }
        let scale = sanitize_scale(monitor_scale(monitor));
        Some((rc.left, rc.top, rc.right, rc.bottom, scale))
    }
}

/// Current cursor position in virtual-screen coordinates, or `None` when the
/// query fails.
#[cfg(windows)]
pub(crate) fn cursor_screen_pos() -> Option<(i32, i32)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    // SAFETY: `GetCursorPos` writes into a live stack local.
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt) == 0 {
            None
        } else {
            Some((pt.x, pt.y))
        }
    }
}

/// Non-Windows stub: there is no desktop monitor to query.
#[cfg(not(windows))]
pub(crate) fn monitor_work_area_at_cursor() -> Option<(i32, i32, i32, i32, f32)> {
    None
}

/// Work area and scale of the monitor under the cursor, falling back to the
/// primary monitor (with its scale) when the monitor APIs fail.
#[cfg(windows)]
pub(crate) fn monitor_at_cursor_or_primary() -> ((i32, i32, i32, i32), f32) {
    match monitor_work_area_at_cursor() {
        Some((left, top, right, bottom, scale)) => {
            ((left, top, right, bottom), sanitize_scale(scale))
        }
        // SAFETY: querying primary screen metrics only uses system queries.
        None => unsafe {
            (
                crate::render::primary_work_area(),
                sanitize_scale(crate::render::screen_scale()),
            )
        },
    }
}

/// DPI scale of `monitor`: `GetDpiForMonitor` first, then `GetDeviceCaps`
/// (`LOGPIXELSX`) on that monitor's display DC, then the primary screen scale.
// SAFETY: `monitor` must be a monitor handle returned by the monitor APIs.
#[cfg(windows)]
unsafe fn monitor_scale(monitor: windows_sys::Win32::Graphics::Gdi::HMONITOR) -> f32 {
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let mut dpi_x = 0u32;
    let mut dpi_y = 0u32;
    if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) == 0 && dpi_x > 0 {
        return scale_from_dpi(dpi_x);
    }
    if let Some(dpi) = monitor_dc_dpi(monitor) {
        return scale_from_dpi(dpi);
    }
    crate::render::screen_scale()
}

/// Fallback DPI query through a DC created for the monitor's display device.
// SAFETY: `monitor` must be a valid monitor handle; the DC is released here.
#[cfg(windows)]
unsafe fn monitor_dc_dpi(monitor: windows_sys::Win32::Graphics::Gdi::HMONITOR) -> Option<u32> {
    use std::mem::size_of;
    use std::ptr::null;
    use windows_sys::Win32::Graphics::Gdi::{
        CreateDCW, DeleteDC, GetDeviceCaps, GetMonitorInfoW, LOGPIXELSX, MONITORINFOEXW,
    };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(monitor, &mut info.monitorInfo) == 0 {
        return None;
    }
    let driver = crate::helpers::to_wide_nul("DISPLAY");
    let dc = CreateDCW(driver.as_ptr(), info.szDevice.as_ptr(), null(), null());
    if dc.is_null() {
        return None;
    }
    let dpi = GetDeviceCaps(dc, LOGPIXELSX as i32);
    DeleteDC(dc);
    if dpi > 0 {
        Some(dpi as u32)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_from_dpi_maps_common_dpi_values() {
        assert_eq!(scale_from_dpi(96), 1.0);
        assert!((scale_from_dpi(120) - 1.25).abs() < 1e-6);
        assert!((scale_from_dpi(144) - 1.5).abs() < 1e-6);
        assert!((scale_from_dpi(192) - 2.0).abs() < 1e-6);
        // Missing/degenerate DPI falls back to 100 %; extreme values clamp.
        assert_eq!(scale_from_dpi(0), 1.0);
        assert_eq!(scale_from_dpi(1), 0.5);
        assert_eq!(scale_from_dpi(10_000), 4.0);
    }

    #[test]
    fn ensure_dpi_awareness_is_idempotent() {
        ensure_dpi_awareness();
        ensure_dpi_awareness();
        ensure_dpi_awareness();
    }
}
