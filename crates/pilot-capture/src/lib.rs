//! Pilot screen capture: primary monitor → JPEG for vision planning.
//!
//! On Windows this uses GDI (`GetDC(NULL)` + `BitBlt` + `GetDIBits`) to grab
//! the primary monitor at native pixel resolution and encodes it as JPEG.
//! Other platforms compile the pure helpers but [`capture_primary_jpeg`]
//! returns [`CaptureError::Unsupported`] and [`capture_available`] is `false`.

/// One captured screen frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenCapture {
    /// 1-based monitor index (this crate captures the primary monitor = 1).
    pub monitor: u32,
    /// Total number of monitors attached to the desktop.
    pub monitors: u32,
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

/// Capture the primary monitor at native pixel resolution as a JPEG.
///
/// `quality` is the JPEG quality (1–100, clamped); 70 is a good balance for
/// vision models. On non-Windows platforms this returns
/// [`CaptureError::Unsupported`].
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

    use windows_sys::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT,
        DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, SRCCOPY,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CMONITORS, SM_CXSCREEN, SM_CYSCREEN,
    };

    use super::{bgra_to_rgb, encode_jpeg_rgb, CaptureError, ScreenCapture};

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

    pub(super) fn capture_primary_jpeg(quality: u8) -> Result<ScreenCapture, CaptureError> {
        // SAFETY: GetSystemMetrics only reads system parameters.
        let (width, height, monitors) = unsafe {
            let width = GetSystemMetrics(SM_CXSCREEN);
            let height = GetSystemMetrics(SM_CYSCREEN);
            let monitors = GetSystemMetrics(SM_CMONITORS).max(1) as u32;
            (width, height, monitors)
        };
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
                0,
                0,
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
            let jpeg = encode_jpeg_rgb(&rgb, width_u32, height_u32, quality)?;

            Ok(ScreenCapture {
                monitor: 1,
                monitors,
                width: width_u32,
                height: height_u32,
                jpeg,
            })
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
    fn capture_available_matches_platform() {
        assert_eq!(capture_available(), cfg!(windows));
        #[cfg(not(windows))]
        {
            let error = capture_primary_jpeg(70).unwrap_err();
            assert_eq!(error, CaptureError::Unsupported);
        }
    }

    /// Manual live check (needs an interactive desktop):
    /// `cargo test -p pilot-capture -- --ignored capture_primary_monitor_live`.
    #[test]
    #[ignore]
    fn capture_primary_monitor_live() {
        if !capture_available() {
            return;
        }
        let capture = capture_primary_jpeg(70).expect("capture primary monitor");
        assert_eq!(capture.monitor, 1);
        assert!(capture.monitors >= 1);
        assert!(capture.width > 0 && capture.height > 0);
        assert!(
            capture.jpeg.len() > 1000,
            "jpeg too small: {}",
            capture.jpeg.len()
        );
        assert_eq!(&capture.jpeg[..2], &[0xFF, 0xD8]);
        assert_eq!(&capture.jpeg[capture.jpeg.len() - 2..], &[0xFF, 0xD9]);
    }
}
