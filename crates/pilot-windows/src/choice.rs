//! Structured question / multiple-choice card overlay.
//!
//! Shows a question with 2–6 options labelled A, B, C, … as clickable rows.
//! The user can click an option or dictate/type a custom answer; the chosen
//! answer is returned to the brain as `QuestionReply`.

/// Card width in logical pixels at 96 DPI.
pub const CHOICE_CARD_WIDTH: i32 = 460;
/// Shadow margin around the card inside the layered window.
pub const CHOICE_SHADOW_MARGIN: i32 = 14;

/// A rectangle in choice card window (canvas) pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChoiceRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[allow(dead_code)]
impl ChoiceRect {
    pub fn width(&self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(&self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

/// Layout of the question card in window-local pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceLayout {
    pub window_x: i32,
    pub window_y: i32,
    pub window_width: i32,
    pub window_height: i32,
    pub card: ChoiceRect,
    pub options: Vec<ChoiceRect>,
}

/// Pure: geometry of the choice card anchored by `style` inside `work`,
/// scaled for DPI and option count (2..=6).
#[allow(dead_code)]
pub fn choice_layout(
    work: (i32, i32, i32, i32),
    scale: f32,
    style: crate::overlay::OverlayStyle,
    option_count: usize,
) -> ChoiceLayout {
    use crate::helpers::{sanitize_scale, scale_px};
    use crate::overlay::sanitize_overlay_style;
    let style = sanitize_overlay_style(style);
    let s = crate::overlay::effective_overlay_scale(scale, style.scale);
    let _ = sanitize_scale(scale);
    let count = option_count.clamp(2, 6);
    let margin = scale_px(CHOICE_SHADOW_MARGIN, s);
    let (wl, wt, wr, wb) = work;
    let max_card_w = (wr - wl - 2 * margin - scale_px(24, s)).max(scale_px(240, s));
    let card_w = scale_px(CHOICE_CARD_WIDTH, s).min(max_card_w);
    let card_h = scale_px(136 + count as i32 * 46, s);
    let window_width = card_w + 2 * margin;
    let window_height = card_h + 2 * margin;
    let work_w = (wr - wl).max(1) as f32;
    let work_h = (wb - wt).max(1) as f32;
    let cx = wl as f32 + style.x * work_w;
    let cy = wt as f32 + style.y * work_h;
    let raw_x = (cx - window_width as f32 * 0.5).round() as i32;
    let raw_y = (cy - window_height as f32 * 0.5).round() as i32;
    let max_x = (wr - window_width).max(wl);
    let max_y = (wb - window_height).max(wt);
    let window_x = raw_x.clamp(wl, max_x);
    let window_y = raw_y.clamp(wt, max_y);
    let card = ChoiceRect {
        left: margin,
        top: margin,
        right: margin + card_w,
        bottom: margin + card_h,
    };
    let pad_x = scale_px(18, s);
    let row_h = scale_px(40, s);
    let gap = scale_px(8, s);
    let first_top = card.top + scale_px(92, s);
    let mut options = Vec::with_capacity(count);
    for i in 0..count {
        let top = first_top + i as i32 * (row_h + gap);
        options.push(ChoiceRect {
            left: card.left + pad_x,
            top,
            right: card.right - pad_x,
            bottom: top + row_h,
        });
    }
    ChoiceLayout {
        window_x,
        window_y,
        window_width,
        window_height,
        card,
        options,
    }
}

/// Pure: resolve a spoken/typed answer against the option list. Exact letters
/// (`A`, `á`, `bé`, `možnost B`, `option C`, …) and exact option text map to
/// the canonical option text; anything else is kept as a custom answer.
pub fn resolve_choice_answer(options: &[String], spoken: &str) -> String {
    let trimmed = spoken.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_lowercase();
    let stripped = lower
        .strip_prefix("možnost ")
        .or_else(|| lower.strip_prefix("moznost "))
        .or_else(|| lower.strip_prefix("varianta "))
        .or_else(|| lower.strip_prefix("option "))
        .or_else(|| lower.strip_prefix("answer "))
        .unwrap_or(lower.as_str())
        .trim();
    // Spoken Czech/English letter names.
    let letter_index = match stripped {
        "a" | "á" | "ej" | "ay" | "éy" => Some(0),
        "b" | "bé" | "be" | "bý" => Some(1),
        "c" | "cé" | "ce" | "sé" => Some(2),
        "d" | "dé" | "de" => Some(3),
        "e" | "é" | "eé" => Some(4),
        "f" | "ef" | "éf" => Some(5),
        _ => {
            let mut chars = stripped.chars();
            match (chars.next(), chars.next()) {
                (Some(ch), None) if ch.is_ascii_alphabetic() => {
                    let idx = (ch.to_ascii_uppercase() as u8).saturating_sub(b'A') as usize;
                    (idx < options.len()).then_some(idx)
                }
                _ => None,
            }
        }
    };
    if let Some(index) = letter_index {
        if let Some(option) = options.get(index) {
            return option.clone();
        }
    }
    if let Some(option) = options
        .iter()
        .find(|option| option.trim().eq_ignore_ascii_case(trimmed))
    {
        return option.clone();
    }
    trimmed.to_string()
}

#[cfg(all(windows, not(test)))]
mod win;
#[cfg(all(windows, not(test)))]
pub use win::ChoicePanel;

#[cfg(all(windows, test))]
mod test_double;
#[cfg(all(windows, test))]
pub use test_double::ChoicePanel;

#[cfg(not(windows))]
mod stub;
#[cfg(not(windows))]
pub use stub::ChoicePanel;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::default_confirm_style;

    #[test]
    fn choice_layout_stacks_options_and_clamps_bottom_right() {
        let style = default_confirm_style();
        let layout = choice_layout((0, 0, 1920, 1040), 1.0, style, 4);
        assert_eq!(layout.card.width(), 460);
        assert_eq!(layout.card.height(), 136 + 4 * 46);
        assert_eq!(layout.options.len(), 4);
        assert_eq!(layout.options[0].height(), 40);
        for pair in layout.options.windows(2) {
            assert_eq!(pair[1].top - pair[0].bottom, 8);
            assert_eq!(pair[0].left, pair[1].left);
            assert_eq!(pair[0].width(), pair[1].width());
        }
        assert!(layout.options.iter().all(|row| row.bottom <= layout.card.bottom));
        assert!(layout.window_x >= 0 && layout.window_x + layout.window_width <= 1920);
        assert!(layout.window_y >= 0 && layout.window_y + layout.window_height <= 1040);

        // Option count is clamped to 2..=6.
        assert_eq!(choice_layout((0, 0, 1920, 1040), 1.0, style, 1).options.len(), 2);
        assert_eq!(choice_layout((0, 0, 1920, 1040), 1.0, style, 9).options.len(), 6);

        // DPI scales everything consistently.
        let scaled = choice_layout((0, 0, 1920, 1040), 1.5, style, 4);
        assert_eq!(scaled.card.width(), 690);
        assert_eq!(scaled.options.len(), 4);
        assert_eq!(scaled.options[0].height(), 60);
    }

    #[test]
    fn spoken_letter_or_custom_text_resolves_to_answer() {
        let options = vec![
            "Dokumenty".to_string(),
            "Plocha".to_string(),
            "Stáhnout".to_string(),
        ];
        assert_eq!(resolve_choice_answer(&options, "A"), "Dokumenty");
        assert_eq!(resolve_choice_answer(&options, "bé"), "Plocha");
        assert_eq!(resolve_choice_answer(&options, "možnost C"), "Stáhnout");
        assert_eq!(resolve_choice_answer(&options, "plocha"), "Plocha");
        assert_eq!(
            resolve_choice_answer(&options, "do složky Projekty"),
            "do složky Projekty"
        );
        assert_eq!(resolve_choice_answer(&options, "   "), "");
        // Out-of-range letter stays a custom answer.
        assert_eq!(resolve_choice_answer(&options, "Z"), "Z");
    }
}
