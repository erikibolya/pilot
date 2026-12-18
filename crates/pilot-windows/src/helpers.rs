//! Pure, platform-independent helpers used by the chip overlay and executor.
//!
//! Everything in this module is deterministic and side-effect free, so it can
//! be unit tested on every platform without creating windows or sending input.

// Only the Windows backend consumes these helpers; the non-Windows stub build
// keeps them compiled so the pure unit tests still run everywhere.
#![cfg_attr(not(windows), allow(dead_code))]

/// Chip font size in logical pixels at 96 DPI.
pub const CHIP_FONT_PX: i32 = 34;
/// Narrowest chip width in logical pixels.
pub const CHIP_MIN_WIDTH: i32 = 220;
/// Horizontal text padding inside the chip.
pub const CHIP_PAD_H: i32 = 28;
/// Vertical text padding inside the chip.
pub const CHIP_PAD_V: i32 = 20;
/// Corner radius of the rounded chip.
pub const CHIP_RADIUS: i32 = 24;
/// Gap between the chip and the bottom of the work area (above the taskbar).
pub const CHIP_BOTTOM_MARGIN: i32 = 96;
/// Maximum chip width as a fraction of the primary screen width.
pub const CHIP_MAX_WIDTH_FRACTION: f32 = 0.65;

/// Base chip display time in seconds.
pub const CHIP_BASE_SECS: f32 = 4.0;
/// Extra display time per character.
pub const CHIP_PER_CHAR_SECS: f32 = 0.06;
/// Lower clamp for the chip display time.
pub const CHIP_MIN_SECS: f32 = 3.0;
/// Upper clamp for the chip display time.
pub const CHIP_MAX_SECS: f32 = 12.0;

/// How long the chip should stay visible for `text`, in seconds.
///
/// 4 seconds plus 0.06 s per character (Unicode scalar values), clamped to
/// 3..=12 seconds.
pub fn chip_duration_secs(text: &str) -> f32 {
    let chars = text.chars().count() as f32;
    (CHIP_BASE_SECS + CHIP_PER_CHAR_SECS * chars).clamp(CHIP_MIN_SECS, CHIP_MAX_SECS)
}

/// [`chip_duration_secs`] rounded to whole milliseconds.
pub fn chip_duration_ms(text: &str) -> u32 {
    (chip_duration_secs(text) * 1000.0).round() as u32
}

/// Convert `text` to UTF-16 code units for Win32 `...W` APIs.
///
/// Interior NUL characters are dropped so the result is always safe to pass to
/// APIs that treat zero as a terminator. Non-BMP characters become surrogate
/// pairs and Czech diacritics map to single code units.
pub fn to_wide(text: &str) -> Vec<u16> {
    let mut out = Vec::with_capacity(text.len() + 1);
    for unit in text.encode_utf16() {
        if unit != 0 {
            out.push(unit);
        }
    }
    out
}

/// Like [`to_wide`], with a trailing NUL for APIs that require a terminated string.
pub fn to_wide_nul(text: &str) -> Vec<u16> {
    let mut out = to_wide(text);
    out.push(0);
    out
}

/// Build a Win32 `COLORREF` (`0x00BBGGRR`) from RGB components.
pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

/// Normalise a DPI scale factor to a sane range.
pub fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale.clamp(0.5, 4.0)
    } else {
        1.0
    }
}

/// Scale a logical pixel value at 96 DPI to device pixels (at least 1).
pub fn scale_px(logical: i32, scale: f32) -> i32 {
    let scale = sanitize_scale(scale);
    ((logical as f32) * scale).round().max(1.0) as i32
}

/// Maximum text width (device pixels) that fits inside the widest chip.
pub fn chip_text_max_width(screen_w: i32, scale: f32) -> i32 {
    let scale = sanitize_scale(scale);
    let pad_h = scale_px(CHIP_PAD_H, scale);
    let min_w = scale_px(CHIP_MIN_WIDTH, scale);
    let max_w = (((screen_w.max(1) as f32) * CHIP_MAX_WIDTH_FRACTION).round() as i32).max(min_w);
    (max_w - 2 * pad_h).max(40)
}

/// Final chip geometry in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChipLayout {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub radius: i32,
    pub pad_h: i32,
    pub pad_v: i32,
    pub font_px: i32,
}

/// Compute the chip rectangle from the measured wrapped text size and the
/// primary work area `(left, top, right, bottom)`.
///
/// The chip is horizontally centred on the work area and sits
/// [`CHIP_BOTTOM_MARGIN`] logical pixels above its bottom edge.
pub fn chip_layout(
    screen_w: i32,
    work: (i32, i32, i32, i32),
    measured_text_w: i32,
    measured_text_h: i32,
    scale: f32,
) -> ChipLayout {
    let scale = sanitize_scale(scale);
    let pad_h = scale_px(CHIP_PAD_H, scale);
    let pad_v = scale_px(CHIP_PAD_V, scale);
    let radius = scale_px(CHIP_RADIUS, scale);
    let font_px = scale_px(CHIP_FONT_PX, scale);
    let min_w = scale_px(CHIP_MIN_WIDTH, scale);
    let max_w = (((screen_w.max(1) as f32) * CHIP_MAX_WIDTH_FRACTION).round() as i32).max(min_w);
    let width = (measured_text_w.max(0) + 2 * pad_h).clamp(min_w, max_w);
    let height = (measured_text_h.max(0) + 2 * pad_v).max(2 * pad_v + 1);
    let (left, top, right, bottom) = work;
    let work_w = (right - left).max(1);
    let margin = scale_px(CHIP_BOTTOM_MARGIN, scale);
    let x = left + ((work_w - width) / 2).max(0);
    let y = (bottom - margin - height).max(top);
    ChipLayout {
        x,
        y,
        width,
        height,
        radius,
        pad_h,
        pad_v,
        font_px,
    }
}

/// Map a pixel coordinate on the virtual screen to the `0..=65535` absolute
/// range expected by `SendInput` with `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`.
pub fn normalize_abs(x: i32, y: i32, vx: i32, vy: i32, vw: i32, vh: i32) -> (i32, i32) {
    fn axis(pos: i32, origin: i32, extent: i32) -> i32 {
        if extent <= 1 {
            return 0;
        }
        let span = (extent - 1) as i64;
        let rel = (pos as i64 - origin as i64).clamp(0, span);
        ((rel * 65535 + span / 2) / span) as i32
    }
    (axis(x, vx, vw), axis(y, vy, vh))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chip_duration_grows_with_text_and_clamps() {
        assert_eq!(chip_duration_secs(""), 4.0);
        assert_eq!(chip_duration_ms(""), 4000);
        // 4 chars => 4.0 + 0.24 = 4.24 s
        assert_eq!(chip_duration_ms("Ahoj"), 4240);
        assert!((chip_duration_secs("Hotovo.") - 4.42).abs() < 1e-4);
        // Czech diacritics count as single characters.
        assert_eq!(chip_duration_secs("ěščřžýáíé"), chip_duration_secs("aaaaaaaaa"));
        // Long text is clamped to 12 seconds.
        let long = "x".repeat(500);
        assert_eq!(chip_duration_secs(&long), 12.0);
        assert_eq!(chip_duration_ms(&long), 12_000);
        // Just below the cap: 4.0 + 0.06 * 133 = 11.98 s.
        assert_eq!(chip_duration_ms(&"x".repeat(133)), 11_980);
        // Clamp boundaries stay within the documented range for any length.
        for len in 0..400 {
            let secs = chip_duration_secs(&"a".repeat(len));
            assert!((3.0..=12.0).contains(&secs), "len {len} => {secs}");
        }
    }

    #[test]
    fn utf16_conversion_handles_czech_and_non_bmp() {
        let text = "Příliš žluťoučký kůň úpěl ďábelské ódy";
        let wide = to_wide(text);
        assert_eq!(wide, text.encode_utf16().collect::<Vec<u16>>());
        assert_eq!(String::from_utf16(&wide).unwrap(), text);

        // Emoji outside the BMP become a surrogate pair.
        let wide = to_wide("a😀b");
        assert_eq!(wide, vec![0x0061, 0xD83D, 0xDE00, 0x0062]);

        // NUL bytes are stripped; the NUL-terminated variant appends exactly one.
        let wide = to_wide("a\0b");
        assert_eq!(wide, vec![0x0061, 0x0062]);
        let nul = to_wide_nul("čau");
        assert_eq!(nul, vec![0x010D, 0x0061, 0x0075, 0]);
    }

    #[test]
    fn colorref_layout_is_bbggrr() {
        assert_eq!(rgb(0x12, 0x34, 0x56), 0x0056_3412);
        assert_eq!(rgb(255, 255, 255), 0x00FF_FFFF);
        assert_eq!(rgb(0, 0, 0), 0);
    }

    #[test]
    fn chip_text_max_width_is_65_percent_of_screen() {
        // 1920 * 0.65 = 1248, minus 2 * 28 padding.
        assert_eq!(chip_text_max_width(1920, 1.0), 1248 - 56);
        // 1366 * 0.65 = 887.9 -> 888.
        assert_eq!(chip_text_max_width(1366, 1.0), 888 - 56);
        // At 150 % DPI the padding scales: 42 px each side.
        assert_eq!(chip_text_max_width(1920, 1.5), 1248 - 84);
        // Degenerate inputs never produce a non-positive width.
        assert!(chip_text_max_width(1, 0.0) > 0);
        assert!(chip_text_max_width(-50, f32::NAN) > 0);
    }

    #[test]
    fn chip_layout_centers_and_sits_above_taskbar() {
        // 1920x1080 screen, 40 px taskbar => work area 0,0,1920,1040.
        let layout = chip_layout(1920, (0, 0, 1920, 1040), 300, 44, 1.0);
        assert_eq!(layout.width, 300 + 56);
        assert_eq!(layout.height, 44 + 40);
        assert_eq!(layout.x, (1920 - 356) / 2);
        assert_eq!(layout.y, 1040 - 96 - 84);
        assert_eq!(layout.pad_h, 28);
        assert_eq!(layout.pad_v, 20);
        assert_eq!(layout.font_px, 34);
        assert_eq!(layout.radius, 24);

        // Short text still gets the minimum chip width.
        let small = chip_layout(1920, (0, 0, 1920, 1040), 40, 40, 1.0);
        assert_eq!(small.width, CHIP_MIN_WIDTH);
        assert_eq!(small.x, (1920 - CHIP_MIN_WIDTH) / 2);

        // Very wide text is capped to 65 % of the screen width.
        let wide = chip_layout(1920, (0, 0, 1920, 1040), 5000, 40, 1.0);
        assert_eq!(wide.width, 1248);

        // Tall multi-line text still stays inside the work area.
        let tall = chip_layout(1920, (0, 0, 1920, 1040), 800, 450, 1.0);
        assert_eq!(tall.height, 490);
        assert_eq!(tall.y, 1040 - 96 - 490);
        let huge = chip_layout(1920, (0, 0, 1920, 1040), 800, 2000, 1.0);
        assert_eq!(huge.y, 0);

        // Scaling grows every metric consistently.
        let scaled = chip_layout(1920, (0, 0, 1920, 1040), 300, 44, 1.5);
        assert_eq!(scaled.pad_h, 42);
        assert_eq!(scaled.pad_v, 30);
        assert_eq!(scaled.font_px, 51);
        assert_eq!(scaled.width, 300 + 84);
        assert_eq!(scaled.height, 44 + 60);
        // Odd width -> centered with at most 1 px difference.
        assert!((scaled.x * 2 + scaled.width - 1920).abs() <= 1);
    }

    #[test]
    fn absolute_coordinates_normalize_to_16_bit_range() {
        assert_eq!(normalize_abs(0, 0, 0, 0, 1920, 1080), (0, 0));
        assert_eq!(normalize_abs(1919, 1079, 0, 0, 1920, 1080), (65535, 65535));
        // Out-of-range coordinates clamp.
        assert_eq!(normalize_abs(-500, 5000, 0, 0, 1920, 1080), (0, 65535));
        // Near the middle of the screen the mapping is within rounding error
        // of the exact ratio.
        let (nx, ny) = normalize_abs(960, 540, 0, 0, 1920, 1080);
        let exact_x = (960.0_f64 * 65535.0 / 1919.0).round() as i32;
        let exact_y = (540.0_f64 * 65535.0 / 1079.0).round() as i32;
        assert!((nx - exact_x).abs() <= 1, "nx = {nx}, exact = {exact_x}");
        assert!((ny - exact_y).abs() <= 1, "ny = {ny}, exact = {exact_y}");
        // Monotonic.
        let (ax, _) = normalize_abs(100, 100, 0, 0, 1920, 1080);
        let (bx, _) = normalize_abs(1000, 100, 0, 0, 1920, 1080);
        assert!(ax < bx);
        // Multi-monitor setup with a monitor left of the primary one.
        assert_eq!(normalize_abs(-1920, 0, -1920, 0, 3840, 1080), (0, 0));
        assert_eq!(normalize_abs(1919, 0, -1920, 0, 3840, 1080), (65535, 0));
        // Degenerate extents do not divide by zero.
        assert_eq!(normalize_abs(10, 10, 0, 0, 1, 1), (0, 0));
        assert_eq!(normalize_abs(10, 10, 0, 0, 0, 0), (0, 0));
    }
}
