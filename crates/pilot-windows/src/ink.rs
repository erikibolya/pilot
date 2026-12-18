//! Guide ink overlay: pure geometry helpers plus the platform overlay handle.
//!
//! On Windows the overlay is a transparent, click-through, top-most layered
//! window owned by a dedicated UI thread. On other platforms it is a stub. In
//! unit-test builds a no-op overlay is selected so `cargo test` never creates
//! desktop windows; the pure geometry below is always compiled and tested.

#![allow(dead_code)]

/// Accent colour of guide ink (amber `#FFB020`).
pub const INK_ACCENT: [u8; 3] = [0xFF, 0xB0, 0x20];
/// Warm near-white used for marker centres and label text.
pub const INK_TEXT: [u8; 3] = [0xFF, 0xFB, 0xF0];
/// Dark outline/shadow colour that keeps ink readable on any background.
pub const INK_OUTLINE: [u8; 3] = [0x12, 0x12, 0x16];
/// Ink disappears automatically after this long without a new command.
pub const INK_AUTO_CLEAR_MS: u32 = 12_000;

/// A rectangle in screen pixels, half-open: `left..right`, `top..bottom`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InkRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl InkRect {
    /// Build a normalised rectangle from an origin and a possibly negative
    /// size. Zero sizes produce an empty rectangle.
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        let x2 = x.saturating_add(w);
        let y2 = y.saturating_add(h);
        Self {
            left: x.min(x2),
            top: y.min(y2),
            right: x.max(x2),
            bottom: y.max(y2),
        }
    }

    pub fn width(&self) -> i32 {
        (self.right as i64 - self.left as i64).clamp(0, i32::MAX as i64) as i32
    }

    pub fn height(&self) -> i32 {
        (self.bottom as i64 - self.top as i64).clamp(0, i32::MAX as i64) as i32
    }

    pub fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    /// Overlap with `other`, or `None` when they do not intersect.
    pub fn intersect(&self, other: InkRect) -> Option<InkRect> {
        let left = self.left.max(other.left);
        let top = self.top.max(other.top);
        let right = self.right.min(other.right);
        let bottom = self.bottom.min(other.bottom);
        if right > left && bottom > top {
            Some(InkRect {
                left,
                top,
                right,
                bottom,
            })
        } else {
            None
        }
    }
}

/// A point in continuous floating-point coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

/// One persistent ink shape on the overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InkItem {
    Point {
        x: i32,
        y: i32,
        label: Option<String>,
    },
    Circle {
        x: i32,
        y: i32,
        r: i32,
    },
    Arrow {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
    },
    Highlight {
        rect: InkRect,
    },
}

/// Bounding box that covers a circle outline of radius `r` around `(x, y)`.
/// A negative radius is treated as its absolute value.
pub fn circle_bounds(x: i32, y: i32, r: i32) -> InkRect {
    let r = (r as i64).abs().min(i32::MAX as i64) as i32;
    InkRect {
        left: x.saturating_sub(r),
        top: y.saturating_sub(r),
        right: x.saturating_add(r).saturating_add(1),
        bottom: y.saturating_add(r).saturating_add(1),
    }
}

/// Points of the arrowhead triangle for an arrow from `(x1, y1)` to
/// `(x2, y2)`: the tip, then the two base corners. A zero-length arrow points
/// right so the geometry stays finite.
pub fn arrow_head_points(
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    head_len: f32,
    half_width: f32,
) -> [Pt; 3] {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len = (dx * dx + dy * dy).sqrt();
    let (ux, uy) = if len.is_finite() && len > 1e-6 {
        (dx / len, dy / len)
    } else {
        (1.0, 0.0)
    };
    let head_len = if head_len.is_finite() {
        head_len.abs()
    } else {
        0.0
    };
    let half_width = if half_width.is_finite() {
        half_width.abs()
    } else {
        0.0
    };
    let bx = x2 - ux * head_len;
    let by = y2 - uy * head_len;
    // Perpendicular to the direction of travel.
    let px = -uy;
    let py = ux;
    [
        Pt { x: x2, y: y2 },
        Pt {
            x: bx + px * half_width,
            y: by + py * half_width,
        },
        Pt {
            x: bx - px * half_width,
            y: by - py * half_width,
        },
    ]
}

/// Distance from `(px, py)` to the closed line segment `(x1, y1)-(x2, y2)`.
pub fn distance_to_segment(px: f32, py: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let vx = x2 - x1;
    let vy = y2 - y1;
    let len_sq = vx * vx + vy * vy;
    let t = if len_sq > 1e-12 {
        (((px - x1) * vx + (py - y1) * vy) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let cx = x1 + vx * t;
    let cy = y1 + vy * t;
    let dx = px - cx;
    let dy = py - cy;
    (dx * dx + dy * dy).sqrt()
}

/// Compute the top-left corner of a label of size `label_w` x `label_h` next
/// to a marker anchored at `(anchor_x, anchor_y)`.
///
/// Preferred placement is to the right of the marker, vertically centred. Near
/// the right edge it flips to the left, near the top it drops below, and it is
/// always clamped inside `canvas` minus `margin` (unless the label is larger
/// than the canvas, in which case it starts at the top-left margin).
pub fn label_placement(
    anchor_x: i32,
    anchor_y: i32,
    label_w: i32,
    label_h: i32,
    canvas: InkRect,
    gap: i32,
    margin: i32,
) -> (i32, i32) {
    let margin = margin.max(0);
    let gap = gap.max(0);
    let label_w = label_w.max(0);
    let label_h = label_h.max(0);
    let min_x = canvas.left.saturating_add(margin);
    let min_y = canvas.top.saturating_add(margin);
    let max_x = canvas
        .right
        .saturating_sub(margin)
        .saturating_sub(label_w)
        .max(min_x);
    let max_y = canvas
        .bottom
        .saturating_sub(margin)
        .saturating_sub(label_h)
        .max(min_y);

    let mut x = anchor_x.saturating_add(gap);
    if x > max_x {
        x = anchor_x.saturating_sub(gap).saturating_sub(label_w);
    }
    let mut y = anchor_y.saturating_sub(label_h / 2);
    if y < min_y {
        y = anchor_y.saturating_add(gap);
    }
    (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
}

/// Signed distance from `(px, py)` to a rounded rectangle. Negative inside,
/// positive outside. `radius` is clamped to half the smaller side.
pub fn rounded_rect_sdf(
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

/// Clip `rect` to `canvas`; `None` when nothing remains visible.
pub fn clip_rect_to_canvas(rect: InkRect, canvas: InkRect) -> Option<InkRect> {
    rect.intersect(canvas)
}

#[cfg(all(windows, not(test)))]
mod win;
#[cfg(all(windows, not(test)))]
pub use win::InkOverlay;

// No-op double for unit tests: cargo test must never create desktop windows.
#[cfg(all(windows, test))]
mod test_double;
#[cfg(all(windows, test))]
pub use test_double::InkOverlay;

#[cfg(not(windows))]
mod stub;
#[cfg(not(windows))]
pub use stub::InkOverlay;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrowhead_points_follow_the_shaft_direction() {
        // Horizontal arrow pointing right.
        let [tip, a, b] = arrow_head_points(0.0, 0.0, 100.0, 0.0, 20.0, 8.0);
        assert_eq!(tip, Pt { x: 100.0, y: 0.0 });
        assert!(
            (a.x - 80.0).abs() < 1e-4 && (a.y - 8.0).abs() < 1e-4,
            "{a:?}"
        );
        assert!(
            (b.x - 80.0).abs() < 1e-4 && (b.y + 8.0).abs() < 1e-4,
            "{b:?}"
        );

        // Vertical arrow pointing down: base is above the tip.
        let [tip, a, b] = arrow_head_points(10.0, 10.0, 10.0, 110.0, 16.0, 6.0);
        assert_eq!(tip, Pt { x: 10.0, y: 110.0 });
        assert!((a.y - 94.0).abs() < 1e-4, "{a:?}");
        assert!((b.y - 94.0).abs() < 1e-4, "{b:?}");
        assert!(
            (a.x - 16.0).abs() < 1e-4 || (a.x - 4.0).abs() < 1e-4,
            "{a:?}"
        );
        assert!(
            (b.x - 16.0).abs() < 1e-4 || (b.x - 4.0).abs() < 1e-4,
            "{b:?}"
        );

        // Negative head length and width stay finite.
        let [tip, a, b] = arrow_head_points(0.0, 0.0, 30.0, 40.0, -10.0, -4.0);
        assert_eq!(tip, Pt { x: 30.0, y: 40.0 });
        assert!(a.x.is_finite() && a.y.is_finite());
        assert!(b.x.is_finite() && b.y.is_finite());

        // Zero-length arrow never produces NaN.
        let pts = arrow_head_points(5.0, 5.0, 5.0, 5.0, 10.0, 4.0);
        assert!(pts.iter().all(|p| p.x.is_finite() && p.y.is_finite()));
        assert_eq!(pts[0], Pt { x: 5.0, y: 5.0 });
        assert!((pts[1].x - (-5.0)).abs() < 1e-4, "{pts:?}");
    }

    #[test]
    fn circle_bounds_and_clipping_to_monitor() {
        let bounds = circle_bounds(100, 200, 30);
        assert_eq!(
            bounds,
            InkRect {
                left: 70,
                top: 170,
                right: 131,
                bottom: 231
            }
        );
        assert_eq!(bounds.width(), 61);
        assert_eq!(bounds.height(), 61);
        // Negative radius behaves like a positive one; zero still marks a pixel.
        assert_eq!(circle_bounds(100, 200, -30), bounds);
        let zero = circle_bounds(10, 10, 0);
        assert_eq!(
            zero,
            InkRect {
                left: 10,
                top: 10,
                right: 11,
                bottom: 11
            }
        );
        assert_eq!(zero.width(), 1);

        let monitor = InkRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        // Partially visible circle is clipped at the monitor edge.
        let clipped = clip_rect_to_canvas(circle_bounds(-10, 1080, 20), monitor).unwrap();
        assert_eq!(
            clipped,
            InkRect {
                left: 0,
                top: 1060,
                right: 11,
                bottom: 1080
            }
        );
        // Fully visible stays unchanged.
        assert_eq!(clip_rect_to_canvas(bounds, monitor), Some(bounds));
        // Completely outside is dropped.
        assert_eq!(
            clip_rect_to_canvas(circle_bounds(5000, 5000, 10), monitor),
            None
        );
        assert_eq!(
            clip_rect_to_canvas(circle_bounds(1915, 1078, 2), monitor),
            Some(InkRect {
                left: 1913,
                top: 1076,
                right: 1918,
                bottom: 1080
            })
        );
        // Monitor with a secondary screen to the left (negative origin).
        let virtual_screen = InkRect {
            left: -1920,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert_eq!(
            clip_rect_to_canvas(circle_bounds(-1930, 100, 20), virtual_screen)
                .unwrap()
                .left,
            -1920
        );
    }

    #[test]
    fn label_placement_prefers_right_and_flips_inward() {
        let canvas = InkRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        // Plenty of room: right of the marker, vertically centred.
        assert_eq!(
            label_placement(960, 540, 100, 30, canvas, 18, 8),
            (978, 525)
        );
        // Near the right edge: flip to the left of the marker.
        let (x, y) = label_placement(1900, 540, 100, 30, canvas, 18, 8);
        assert_eq!(x, 1900 - 18 - 100);
        assert_eq!(y, 525);
        // Near the top: drop below the marker and stay inside the margin.
        let (_, y) = label_placement(960, 10, 100, 30, canvas, 18, 8);
        assert_eq!(y, 28);
        // Near the bottom: clamp above the bottom margin.
        let (_, y) = label_placement(960, 1075, 100, 30, canvas, 18, 8);
        assert_eq!(y, 1080 - 8 - 30);
        // Near the left after a flip: clamp to the left margin.
        let (x, _) = label_placement(10, 500, 100, 30, canvas, 18, 8);
        assert_eq!(x, 28);
        // Label larger than the canvas: start at the top-left margin.
        let small = InkRect {
            left: 0,
            top: 0,
            right: 80,
            bottom: 20,
        };
        assert_eq!(label_placement(40, 10, 200, 50, small, 18, 8), (8, 8));
        // Negative canvas origin (monitor left of the primary one).
        let shifted = InkRect {
            left: -1920,
            top: -100,
            right: 0,
            bottom: 0,
        };
        let (x, y) = label_placement(-10, -10, 100, 30, shifted, 18, 8);
        assert!(x >= -1912 && x <= -108, "x = {x}");
        assert!(y >= -92 && y <= -38, "y = {y}");
    }

    #[test]
    fn line_and_rounded_rect_geometry() {
        // Distance to a segment is zero on it, radius away at the ends.
        let d = distance_to_segment(5.0, 3.0, 0.0, 0.0, 10.0, 0.0);
        assert!((d - 3.0).abs() < 1e-5);
        let d = distance_to_segment(13.0, 4.0, 0.0, 0.0, 10.0, 0.0);
        assert!((d - 5.0).abs() < 1e-5);
        // Degenerate segment behaves like a point.
        assert!((distance_to_segment(3.0, 4.0, 0.0, 0.0, 0.0, 0.0) - 5.0).abs() < 1e-5);

        // Rounded rectangle SDF: negative at centre, positive outside, rounded
        // corner is farther than a square corner.
        let sdf = rounded_rect_sdf(50.0, 50.0, 0.0, 0.0, 100.0, 100.0, 10.0);
        assert!((sdf + 50.0).abs() < 1e-4, "sdf = {sdf}");
        let sdf = rounded_rect_sdf(105.0, 50.0, 0.0, 0.0, 100.0, 100.0, 10.0);
        assert!((sdf - 5.0).abs() < 1e-4, "sdf = {sdf}");
        let corner = rounded_rect_sdf(1.0, 1.0, 0.0, 0.0, 100.0, 100.0, 10.0);
        assert!(
            corner > 0.0,
            "corner should be outside the rounding: {corner}"
        );
        let edge_inside = rounded_rect_sdf(50.0, 5.0, 0.0, 0.0, 100.0, 100.0, 10.0);
        assert!(edge_inside < 0.0);
    }

    #[test]
    fn half_open_rects_normalize_and_intersect() {
        let reversed = InkRect::new(50, 60, -20, -10);
        assert_eq!(
            reversed,
            InkRect {
                left: 30,
                top: 50,
                right: 50,
                bottom: 60
            }
        );
        assert!(reversed.contains(30, 50));
        assert!(reversed.contains(49, 59));
        assert!(!reversed.contains(50, 60));
        assert!(!reversed.contains(29, 50));
        assert!(InkRect::new(0, 0, 0, 10).is_empty());
        let overlapping = reversed.intersect(InkRect {
            left: 40,
            top: 40,
            right: 100,
            bottom: 100,
        });
        assert_eq!(
            overlapping,
            Some(InkRect {
                left: 40,
                top: 50,
                right: 50,
                bottom: 60
            })
        );
        assert_eq!(
            reversed.intersect(InkRect {
                left: 50,
                top: 50,
                right: 60,
                bottom: 60
            }),
            None
        );
    }
}
