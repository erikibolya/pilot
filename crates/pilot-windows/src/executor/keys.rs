//! Parsing of key names and key combinations for `press`, `hold` and `release`.
//!
//! Pure logic apart from `VkKeyScanW`, which only translates a character to a
//! virtual key for the active keyboard layout and never injects input.

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VkKeyScanW, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_HOME, VK_INSERT,
    VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT,
    VK_SPACE, VK_TAB, VK_UP,
};

/// Modifier keys supported in `press` combinations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    Ctrl,
    Shift,
    Alt,
    Win,
}

impl Modifier {
    /// Virtual key sent for the modifier (left-hand variant).
    pub fn vk(self) -> u16 {
        match self {
            Modifier::Ctrl => VK_LCONTROL,
            Modifier::Shift => VK_LSHIFT,
            Modifier::Alt => VK_LMENU,
            Modifier::Win => VK_LWIN,
        }
    }

    /// True when the modifier is an extended key (the Windows key is).
    pub fn extended(self) -> bool {
        matches!(self, Modifier::Win)
    }
}

/// A single non-modifier key to press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeySpec {
    pub vk: u16,
    pub extended: bool,
}

/// A parsed `press` combination, e.g. `ctrl+shift+t`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyCombo {
    pub modifiers: Vec<Modifier>,
    pub key: KeySpec,
}

/// Resolve a modifier name (case-insensitive, trimmed).
pub fn parse_modifier(name: &str) -> Option<Modifier> {
    match name.trim().to_ascii_lowercase().as_str() {
        "ctrl" | "control" | "ctl" => Some(Modifier::Ctrl),
        "shift" => Some(Modifier::Shift),
        "alt" | "option" | "opt" => Some(Modifier::Alt),
        "win" | "windows" | "super" | "meta" | "cmd" | "command" => Some(Modifier::Win),
        _ => None,
    }
}

/// Resolve a named key such as `enter`, `esc`, `pagedown` or `f1`..`f24`.
pub fn parse_named_key(name: &str) -> Option<KeySpec> {
    let lower = name.trim().to_ascii_lowercase();
    let simple = |vk: u16, extended: bool| Some(KeySpec { vk, extended });
    match lower.as_str() {
        "enter" | "return" => simple(VK_RETURN, false),
        "esc" | "escape" => simple(VK_ESCAPE, false),
        "tab" => simple(VK_TAB, false),
        "space" | "spacebar" => simple(VK_SPACE, false),
        "backspace" | "back" | "bksp" => simple(VK_BACK, false),
        "delete" | "del" => simple(VK_DELETE, true),
        "insert" | "ins" => simple(VK_INSERT, true),
        "home" => simple(VK_HOME, true),
        "end" => simple(VK_END, true),
        "pageup" | "pgup" | "page_up" => simple(VK_PRIOR, true),
        "pagedown" | "pgdn" | "pgdown" | "page_down" => simple(VK_NEXT, true),
        "up" | "arrowup" | "uparrow" => simple(VK_UP, true),
        "down" | "arrowdown" | "downarrow" => simple(VK_DOWN, true),
        "left" | "arrowleft" | "leftarrow" => simple(VK_LEFT, true),
        "right" | "arrowright" | "rightarrow" => simple(VK_RIGHT, true),
        _ => {
            let digits = lower.strip_prefix('f')?;
            if digits.is_empty() || digits.len() > 2 || !digits.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let number: u16 = digits.parse().ok()?;
            if (1..=24).contains(&number) {
                simple(VK_F1 + (number - 1), false)
            } else {
                None
            }
        }
    }
}

/// Translate a printable ASCII character to `(virtual key, shift state)` for
/// the active keyboard layout. Shift state bit 0 = Shift, bit 1 = Ctrl,
/// bit 2 = Alt (AltGr).
fn vk_from_char(ch: char) -> Option<(u16, u8)> {
    if !ch.is_ascii() || ch.is_ascii_control() {
        return None;
    }
    // SAFETY: VkKeyScanW is a pure lookup in the current keyboard layout.
    let raw = unsafe { VkKeyScanW(ch as u16) };
    if raw == -1 {
        return None;
    }
    let bits = raw as u16;
    let vk = bits & 0xFF;
    let state = (bits >> 8) as u8;
    if vk == 0 {
        None
    } else {
        Some((vk, state))
    }
}

/// Parse a single key for `hold`, `release` or `press` without modifiers.
///
/// Accepts modifier names (pressed on their own), named keys and single
/// printable ASCII characters. The implicit Shift state of a character is
/// ignored here; `press` handles that through [`parse_key_combo`].
pub fn parse_single_key(name: &str) -> Result<KeySpec, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("prázdný název klávesy".to_string());
    }
    if let Some(modifier) = parse_modifier(trimmed) {
        return Ok(KeySpec {
            vk: modifier.vk(),
            extended: modifier.extended(),
        });
    }
    if let Some(spec) = parse_named_key(trimmed) {
        return Ok(spec);
    }
    let mut chars = trimmed.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        if let Some((vk, _)) = vk_from_char(ch) {
            return Ok(KeySpec {
                vk,
                extended: false,
            });
        }
    }
    Err(format!("neznámá klávesa: {trimmed:?}"))
}

/// Split `ctrl+shift++` into `["ctrl", "shift", "+"]`.
fn split_tokens(combo: &str) -> Vec<String> {
    if combo == "+" {
        return vec!["+".to_string()];
    }
    if let Some(prefix) = combo.strip_suffix("++") {
        let mut parts: Vec<String> = prefix.split('+').map(|p| p.trim().to_string()).collect();
        parts.push("+".to_string());
        return parts;
    }
    combo.split('+').map(|p| p.trim().to_string()).collect()
}

/// Parse a `press` combination such as `ctrl+shift+t`, `enter`, `alt+f4` or
/// `ctrl++`. Returns a clear Czech error for empty, malformed or unknown keys.
pub fn parse_key_combo(combo: &str) -> Result<KeyCombo, String> {
    let trimmed = combo.trim();
    if trimmed.is_empty() {
        return Err("prázdná kombinace kláves".to_string());
    }
    let tokens = split_tokens(trimmed);
    if tokens.iter().any(|t| t.is_empty()) {
        return Err(format!("neplatná kombinace kláves: {combo:?}"));
    }
    let Some((last, prefix)) = tokens.split_last() else {
        return Err("prázdná kombinace kláves".to_string());
    };
    if let Some(modifier) = parse_modifier(last) {
        if prefix.is_empty() {
            // A lone modifier is a tap of that key, e.g. `press win` opens the
            // Windows Start menu (important for the Start-search workflow).
            return Ok(KeyCombo {
                modifiers: Vec::new(),
                key: KeySpec {
                    vk: modifier.vk(),
                    extended: modifier.extended(),
                },
            });
        }
        return Err(format!("v kombinaci {combo:?} chybí koncová klávesa"));
    }

    let mut modifiers: Vec<Modifier> = Vec::new();
    for token in prefix {
        let Some(modifier) = parse_modifier(token) else {
            return Err(format!("neznámý modifikátor: {token:?}"));
        };
        if !modifiers.contains(&modifier) {
            modifiers.push(modifier);
        }
    }

    let key = if let Some(spec) = parse_named_key(last) {
        spec
    } else if last.chars().count() == 1 {
        let ch = last.chars().next().unwrap_or('\0');
        let Some((vk, state)) = vk_from_char(ch) else {
            return Err(format!(
                "neznámá klávesa: {last:?} (pro znaky s diakritikou použij type \"...\")"
            ));
        };
        // VkKeyScanW reports whether the character needs Shift/Ctrl/Alt in the
        // active layout (e.g. "+" or uppercase letters on most layouts).
        for (bit, modifier) in [
            (0b001, Modifier::Shift),
            (0b010, Modifier::Ctrl),
            (0b100, Modifier::Alt),
        ] {
            if state & bit != 0 && !modifiers.contains(&modifier) {
                modifiers.push(modifier);
            }
        }
        KeySpec {
            vk,
            extended: false,
        }
    } else {
        return Err(format!("neznámá klávesa: {last:?}"));
    };

    Ok(KeyCombo { modifiers, key })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_F24;

    fn vk_of_char(ch: char) -> u16 {
        // SAFETY: pure layout lookup.
        let raw = unsafe { VkKeyScanW(ch as u16) };
        assert_ne!(raw, -1, "the active layout has no key for {ch:?}");
        (raw as u16) & 0xFF
    }

    #[test]
    fn named_keys_and_f_keys() {
        let enter = parse_key_combo("enter").unwrap();
        assert!(enter.modifiers.is_empty());
        assert_eq!(
            enter.key,
            KeySpec {
                vk: VK_RETURN,
                extended: false
            }
        );
        assert_eq!(parse_key_combo("RETURN").unwrap().key.vk, VK_RETURN);
        assert_eq!(parse_key_combo("esc").unwrap().key.vk, VK_ESCAPE);
        assert_eq!(parse_key_combo("escape").unwrap().key.vk, VK_ESCAPE);
        assert_eq!(parse_key_combo("tab").unwrap().key.vk, VK_TAB);
        assert_eq!(parse_key_combo("backspace").unwrap().key.vk, VK_BACK);
        assert_eq!(parse_key_combo("insert").unwrap().key.vk, VK_INSERT);
        assert_eq!(parse_key_combo("home").unwrap().key.vk, VK_HOME);
        assert_eq!(parse_key_combo("end").unwrap().key.vk, VK_END);
        let del = parse_key_combo("del").unwrap().key;
        assert_eq!(del.vk, VK_DELETE);
        assert!(del.extended);
        for (name, vk) in [
            ("pageup", VK_PRIOR),
            ("pagedown", VK_NEXT),
            ("up", VK_UP),
            ("down", VK_DOWN),
            ("left", VK_LEFT),
            ("right", VK_RIGHT),
        ] {
            let key = parse_key_combo(name).unwrap().key;
            assert_eq!(key.vk, vk, "{name}");
            assert!(key.extended, "{name} should be extended");
        }
        assert_eq!(parse_key_combo("f1").unwrap().key.vk, VK_F1);
        assert_eq!(parse_key_combo("f12").unwrap().key.vk, VK_F1 + 11);
        let f24 = parse_key_combo("f24").unwrap().key;
        assert_eq!(f24.vk, VK_F24);
        assert!(!f24.extended);
        for bad in ["f0", "f25", "fabc", "f100"] {
            assert!(parse_key_combo(bad).is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn combos_resolve_modifiers_in_order_and_dedupe() {
        let combo = parse_key_combo("ctrl+shift+t").unwrap();
        assert_eq!(combo.modifiers, vec![Modifier::Ctrl, Modifier::Shift]);
        assert_eq!(
            combo.key,
            KeySpec {
                vk: vk_of_char('t'),
                extended: false
            }
        );

        let combo = parse_key_combo("Control + Alt + Delete").unwrap();
        assert_eq!(combo.modifiers, vec![Modifier::Ctrl, Modifier::Alt]);
        assert_eq!(
            combo.key,
            KeySpec {
                vk: VK_DELETE,
                extended: true
            }
        );

        let combo = parse_key_combo("ctrl+control+a").unwrap();
        assert_eq!(combo.modifiers, vec![Modifier::Ctrl]);

        let combo = parse_key_combo("win+r").unwrap();
        assert_eq!(combo.modifiers, vec![Modifier::Win]);
        assert!(combo.modifiers[0].extended());
        assert_eq!(combo.modifiers[0].vk(), VK_LWIN);

        // A lone modifier taps that key (e.g. `press win` opens Start).
        let win = parse_key_combo("win").unwrap();
        assert!(win.modifiers.is_empty());
        assert_eq!(win.key.vk, VK_LWIN);
        assert!(win.key.extended);
        let ctrl_tap = parse_key_combo("ctrl").unwrap();
        assert!(ctrl_tap.modifiers.is_empty());
        assert_eq!(ctrl_tap.key.vk, VK_LCONTROL);
        assert!(!ctrl_tap.key.extended);

        let combo = parse_key_combo("super+meta+shift+space").unwrap();
        assert_eq!(combo.modifiers, vec![Modifier::Win, Modifier::Shift]);
        assert_eq!(combo.key.vk, VK_SPACE);
        assert!(!combo.key.extended);
    }

    #[test]
    fn single_ascii_chars_use_layout_and_auto_modifiers() {
        let combo = parse_key_combo("a").unwrap();
        assert_eq!(combo.key.vk, vk_of_char('a'));
        assert!(combo.modifiers.is_empty());

        // "+" works alone and as the final key after a trailing "++".
        let plus_alone = parse_key_combo("+").unwrap();
        assert_eq!(plus_alone.key.vk, vk_of_char('+'));
        let plus = parse_key_combo("ctrl++").unwrap();
        assert_eq!(plus.modifiers[0], Modifier::Ctrl);
        assert_eq!(plus.key.vk, vk_of_char('+'));

        // A character that needs Shift in the active layout gets Shift added
        // once, without duplicating an explicit Shift.
        // SAFETY: pure layout lookup.
        let raw = unsafe { VkKeyScanW('?' as u16) };
        if raw != -1 && ((raw as u16) >> 8) & 1 != 0 {
            let combo = parse_key_combo("ctrl+?").unwrap();
            assert_eq!(combo.modifiers, vec![Modifier::Ctrl, Modifier::Shift]);
            assert_eq!(combo.key.vk, (raw as u16) & 0xFF);
            let combo = parse_key_combo("shift+ctrl+?").unwrap();
            assert_eq!(combo.modifiers, vec![Modifier::Shift, Modifier::Ctrl]);
        }
    }

    #[test]
    fn bad_combinations_have_clear_errors() {
        for bad in [
            "",
            "   ",
            "ctrl+",
            "ctrl+shift+",
            "ctrl+a+",
            "ctrl++shift",
            "++",
        ] {
            let err = parse_key_combo(bad).unwrap_err();
            assert!(!err.is_empty(), "{bad:?}");
        }
        let err = parse_key_combo("ctrl+nonsense").unwrap_err();
        assert!(err.contains("neznámá klávesa"), "{err}");
        let err = parse_key_combo("nonsense+a").unwrap_err();
        assert!(err.contains("neznámý modifikátor"), "{err}");
        let err = parse_key_combo("ctrl+shift").unwrap_err();
        assert!(err.contains("chybí koncová klávesa"), "{err}");
        let err = parse_key_combo("č").unwrap_err();
        assert!(err.contains("neznámá klávesa"), "{err}");
        let err = parse_single_key("banana").unwrap_err();
        assert!(err.contains("neznámá klávesa"), "{err}");
        let err = parse_single_key("").unwrap_err();
        assert!(err.contains("prázdný"), "{err}");
    }

    #[test]
    fn single_keys_for_hold_and_release() {
        assert_eq!(
            parse_single_key("control").unwrap(),
            KeySpec {
                vk: VK_LCONTROL,
                extended: false
            }
        );
        assert_eq!(parse_single_key("shift").unwrap().vk, VK_LSHIFT);
        assert_eq!(parse_single_key("alt").unwrap().vk, VK_LMENU);
        assert_eq!(
            parse_single_key("win").unwrap(),
            KeySpec {
                vk: VK_LWIN,
                extended: true
            }
        );
        assert_eq!(parse_single_key("w").unwrap().vk, vk_of_char('w'));
        assert_eq!(parse_single_key("space").unwrap().vk, VK_SPACE);
    }
}
