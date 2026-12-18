//! Instant commands: common requests handled locally without calling a model.
//!
//! Freefall calls these "instant commands": they run through the same safety
//! gate and modes as everything else, but skip the planner entirely (about a
//! millisecond instead of a model round trip). The matcher is intentionally
//! conservative: anything ambiguous returns `None` and goes to the model.

/// Try to turn a short spoken/typed request into plan lines without a model.
///
/// Returns `Some(lines)` when the whole request is a known instant command.
/// The lines are plain command grammar (no `say`/`done`): the caller runs them
/// through the usual turn processor and finishes the turn.
pub fn instant_commands(text: &str) -> Option<Vec<String>> {
    let raw = text.trim();
    if raw.is_empty() {
        return None;
    }
    let cleaned = raw
        .trim_end_matches(['.', '!', '?', '…'])
        .trim()
        .to_string();
    let lower = cleaned.to_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    if words.is_empty() {
        return None;
    }

    // --- scroll up / down [N] --------------------------------------------
    if let Some(rest) = strip_prefix_any(
        &lower,
        &["scroll ", "roluj ", "posuň ", "posun ", "scrolluj "],
    ) {
        let rest = rest.trim();
        let (direction, amount_text) = if let Some(after) = rest.strip_prefix("up") {
            (1, after)
        } else if let Some(after) = rest.strip_prefix("down") {
            (-1, after)
        } else if let Some(after) = rest.strip_prefix("nahoru") {
            (1, after)
        } else if let Some(after) = rest
            .strip_prefix("dolů")
            .or_else(|| rest.strip_prefix("dolu"))
        {
            (-1, after)
        } else {
            return None;
        };
        let amount_text = amount_text
            .trim()
            .trim_start_matches("by ")
            .trim_start_matches("o ")
            .trim();
        if amount_text.is_empty() {
            return Some(vec![format!("scroll 960 540 0 {}", 3 * direction)]);
        }
        if matches!(
            amount_text,
            "a bit" | "a little" | "trochu" | "kousek" | "malo" | "málo"
        ) {
            return Some(vec![format!("scroll 960 540 0 {}", 1 * direction)]);
        }
        let count: i32 = amount_text.split_whitespace().next()?.parse().ok()?;
        if !(1..=20).contains(&count) {
            return None;
        }
        return Some(vec![format!("scroll 960 540 0 {}", 3 * count * direction)]);
    }

    // --- tab switching ----------------------------------------------------
    if matches!(
        lower.as_str(),
        "next tab"
            | "další karta"
            | "další tab"
            | "další kartu"
            | "přepni další kartu"
            | "přepni na další kartu"
    ) {
        return Some(vec!["press ctrl+tab".to_string()]);
    }
    if matches!(
        lower.as_str(),
        "previous tab"
            | "prev tab"
            | "předchozí karta"
            | "předchozí tab"
            | "předchozí kartu"
            | "přepni předchozí kartu"
            | "přepni na předchozí kartu"
    ) {
        return Some(vec!["press ctrl+shift+tab".to_string()]);
    }

    // --- zoom -------------------------------------------------------------
    if matches!(
        lower.as_str(),
        "zoom in" | "přibliž" | "přiblížit" | "přiblížit stránku" | "zvětši"
    ) {
        return Some(vec!["press ctrl+=".to_string()]);
    }
    if matches!(lower.as_str(), "zoom out" | "oddal" | "oddálit" | "zmenši") {
        return Some(vec!["press ctrl+-".to_string()]);
    }

    // --- press <key combo> ------------------------------------------------
    for prefix in ["press ", "stiskni ", "zmáčkni ", "zmackni "] {
        if let Some(rest) = cleaned
            .strip_prefix(prefix)
            .or_else(|| lower.starts_with(prefix).then(|| &cleaned[prefix.len()..]))
        {
            let combo = rest.trim();
            if !combo.is_empty()
                && combo.split_whitespace().count() == 1
                && combo.chars().all(|c| {
                    c.is_alphanumeric()
                        || matches!(c, '+' | '-' | '=' | '_' | '[' | ']' | ',' | '.' | '/')
                })
            {
                return Some(vec![format!("press {}", combo.to_lowercase())]);
            }
        }
    }

    // --- click X Y / double click X Y / right click X Y --------------------
    if let Some((button, count, rest)) = parse_click_prefix(&lower) {
        let mut nums = rest.split_whitespace();
        let x: i32 = nums.next()?.parse().ok()?;
        let y: i32 = nums.next()?.parse().ok()?;
        if nums.next().is_some() {
            return None;
        }
        let _ = button;
        return match (count, button) {
            (1, "left") => Some(vec![format!("click {x} {y}")]),
            (2, "left") => Some(vec![format!("double {x} {y}")]),
            (1, "right") => Some(vec![format!("click {x} {y} right")]),
            (1, "middle") => Some(vec![format!("click {x} {y} middle")]),
            _ => None,
        };
    }

    // --- type <text> / napiš <text> ---------------------------------------
    for prefix in ["type ", "napiš ", "napis ", "napsat "] {
        let matched = lower
            .starts_with(prefix)
            .then(|| cleaned[prefix.len()..].trim())
            .filter(|rest| !rest.is_empty());
        if let Some(rest) = matched {
            let text = unquote(rest);
            if text.is_empty() {
                return None;
            }
            let lower_text = text.to_lowercase();
            let compound = [
                " odešli",
                " odešlu",
                " pošli",
                " and send",
                " a odeslat",
                " a odesli",
                " a zmáčkni",
                " a klikni",
                " then ",
            ];
            if compound.iter().any(|needle| lower_text.contains(needle)) {
                return None;
            }
            return Some(vec![format!("type \"{}\"", escape_quoted(&text))]);
        }
    }

    // --- open <app|folder|url> / otevři <...> ------------------------------
    for prefix in ["open ", "otevři ", "otevri "] {
        let matched = lower
            .starts_with(prefix)
            .then(|| cleaned[prefix.len()..].trim())
            .filter(|rest| !rest.is_empty());
        if let Some(rest) = matched {
            let target = unquote(rest);
            let target = target.strip_prefix("the ").unwrap_or(&target);
            if target.is_empty() {
                return None;
            }
            // Conservative: only plain names/URLs/folders, not compound requests.
            let lower_target = target.to_lowercase();
            let compound = [
                " and ", " then ", " pak ", " potom ", " a ", " send", " odešli", " smaž",
                " delete",
            ];
            if compound.iter().any(|needle| lower_target.contains(needle)) {
                return None;
            }
            return Some(vec![format!("open \"{}\"", escape_quoted(target))]);
        }
    }

    None
}

fn strip_prefix_any<'a>(lower: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes
        .iter()
        .find_map(|prefix| lower.strip_prefix(prefix))
}

fn parse_click_prefix(lower: &str) -> Option<(&'static str, u32, &str)> {
    const PATTERNS: &[(&str, &str, u32)] = &[
        ("double click ", "left", 2),
        ("dvojklik ", "left", 2),
        ("dvojklikni ", "left", 2),
        ("right click ", "right", 1),
        ("pravý klik ", "right", 1),
        ("pravy klik ", "right", 1),
        ("klikni pravým ", "right", 1),
        ("klikni ", "left", 1),
        ("click ", "left", 1),
    ];
    for (prefix, button, count) in PATTERNS {
        if let Some(rest) = lower.strip_prefix(prefix) {
            return Some((button, *count, rest.trim()));
        }
    }
    None
}

fn unquote(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

fn escape_quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_commands_in_czech_and_english() {
        assert_eq!(
            instant_commands("scroll down"),
            Some(vec!["scroll 960 540 0 -3".into()])
        );
        assert_eq!(
            instant_commands("scroll up 2"),
            Some(vec!["scroll 960 540 0 6".into()])
        );
        assert_eq!(
            instant_commands("scroll down a bit"),
            Some(vec!["scroll 960 540 0 -1".into()])
        );
        assert_eq!(
            instant_commands("roluj dolů 3"),
            Some(vec!["scroll 960 540 0 -9".into()])
        );
        assert_eq!(
            instant_commands("posuň nahoru"),
            Some(vec!["scroll 960 540 0 3".into()])
        );
        assert_eq!(instant_commands("scroll sideways"), None);
    }

    #[test]
    fn tabs_and_zoom() {
        assert_eq!(
            instant_commands("next tab"),
            Some(vec!["press ctrl+tab".into()])
        );
        assert_eq!(
            instant_commands("previous tab"),
            Some(vec!["press ctrl+shift+tab".into()])
        );
        assert_eq!(
            instant_commands("další karta"),
            Some(vec!["press ctrl+tab".into()])
        );
        assert_eq!(
            instant_commands("zoom in"),
            Some(vec!["press ctrl+=".into()])
        );
        assert_eq!(
            instant_commands("zoom out!"),
            Some(vec!["press ctrl+-".into()])
        );
    }

    #[test]
    fn presses_types_clicks_and_opens() {
        assert_eq!(
            instant_commands("press ctrl+t"),
            Some(vec!["press ctrl+t".into()])
        );
        assert_eq!(
            instant_commands("stiskni ctrl+shift+t"),
            Some(vec!["press ctrl+shift+t".into()])
        );
        assert_eq!(
            instant_commands("type hello"),
            Some(vec!["type \"hello\"".into()])
        );
        assert_eq!(
            instant_commands("napiš \"ahoj světe\""),
            Some(vec!["type \"ahoj světe\"".into()])
        );
        assert_eq!(
            instant_commands("type say \"hi\""),
            Some(vec!["type \"say \\\"hi\\\"\"".into()])
        );
        assert_eq!(
            instant_commands("click 100 200"),
            Some(vec!["click 100 200".into()])
        );
        assert_eq!(
            instant_commands("double click 10 20"),
            Some(vec!["double 10 20".into()])
        );
        assert_eq!(
            instant_commands("klikni pravým 5 6"),
            Some(vec!["click 5 6 right".into()])
        );
        assert_eq!(
            instant_commands("open notepad"),
            Some(vec!["open \"notepad\"".into()])
        );
        assert_eq!(
            instant_commands("otevři the Downloads folder"),
            Some(vec!["open \"Downloads folder\"".into()])
        );
    }

    #[test]
    fn complex_requests_go_to_the_model() {
        assert_eq!(instant_commands(""), None);
        assert_eq!(
            instant_commands("scroll down and then close the window"),
            None
        );
        assert_eq!(instant_commands("click the Send button"), None);
        assert_eq!(instant_commands("open the file and send it"), None);
        assert_eq!(instant_commands("napiš dlouhý e-mail a odešli ho"), None);
        assert_eq!(instant_commands("ahoj"), None);
    }

    #[test]
    fn instant_lines_parse_with_the_grammar() {
        for text in [
            "scroll down 2",
            "next tab",
            "zoom in",
            "press ctrl+t",
            "type ahoj",
            "click 10 20",
            "right click 10 20",
            "open notepad",
        ] {
            for line in instant_commands(text).unwrap() {
                pilot_lines::parse_line(&line).unwrap_or_else(|e| panic!("{text} -> {line}: {e}"));
            }
        }
    }
}
