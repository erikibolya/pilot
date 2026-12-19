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

    // --- live overlay control: shrink/enlarge/move/recolor/hide/show ------
    if let Some(lines) = parse_overlay_instant(&lower) {
        return Some(lines);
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

// ---------------------------------------------------------------- overlay control

fn overlay_target_word(word: &str) -> Option<&'static str> {
    match word {
        "to" | "tuhle" | "tohle" | "ho" | "it" | "this" | "that" | "odpověď" | "odpoved"
        | "odpovědi" | "odpovedi" | "answer" | "panel" | "panelu" | "text" => Some("answer"),
        "chip" | "bublinu" | "bublina" | "bubliny" => Some("chip"),
        "vše" | "vse" | "všechno" | "vsechno" | "all" => Some("all"),
        "poslouchání" | "poslouchani" | "pill" | "listening" => Some("listening"),
        "potvrzení" | "potvrzeni" | "confirm" => Some("confirm"),
        _ => None,
    }
}

fn overlay_color_word(word: &str) -> Option<&'static str> {
    match word.trim_matches(|c: char| !c.is_alphanumeric() && c != '#') {
        "červenou" | "červená" | "cervenou" | "cervena" | "red" => Some("#ff5640"),
        "modrou" | "modrá" | "modra" | "blue" => Some("#3b82f6"),
        "zelenou" | "zelená" | "zelena" | "green" => Some("#48c78e"),
        "žlutou" | "žlutá" | "zlutou" | "zluta" | "yellow" => Some("#ffd166"),
        "fialovou" | "fialová" | "fialova" | "purple" | "violet" => Some("#9a76ff"),
        "oranžovou" | "oranžová" | "oranzovou" | "oranzova" | "orange" => Some("#ffb020"),
        "bílou" | "bílá" | "bilou" | "bila" | "white" => Some("#ffffff"),
        "tyrkysovou" | "tyrkysová" | "cyan" | "turquoise" => Some("#22d3ee"),
        "růžovou" | "ružovou" | "ruzovou" | "pink" => Some("#ff6bb5"),
        other
            if other.starts_with('#')
                && other.len() == 7
                && other[1..].chars().all(|c| c.is_ascii_hexdigit()) =>
        {
            // Return via a leak-free path below; handled separately.
            let _ = other;
            None
        }
        _ => None,
    }
}

/// Instant overlay commands: "zmenši to", "zvětši to", "posuň to doleva",
/// "dej to doprostřed", "změň barvu na modrou", "skryj to", "ukaž to",
/// "resetuj to" and English equivalents.
fn parse_overlay_instant(lower: &str) -> Option<Vec<String>> {
    let words: Vec<&str> = lower.split_whitespace().collect();
    let first = *words.first()?;
    let rest = &words[1..];
    let target_from = |words: &[&str]| -> &'static str {
        words
            .iter()
            .find_map(|word| overlay_target_word(word))
            .unwrap_or("answer")
    };
    // Shrink / enlarge (exact "zmenši"/"zvětši" stay zoom shortcuts).
    let scale_factor = match first {
        "zmenši" | "zmensi" | "shrink" | "smaller" | "menší" | "mensi" => 0.85_f32,
        "zvětši" | "zvetsi" | "enlarge" | "bigger" | "větší" | "vetsi" => 1.15_f32,
        _ => 0.0,
    };
    if scale_factor > 0.0 && !rest.is_empty() {
        let modifiers = ["to", "trochu", "trošku", "trosku", "o", "kousek", "a", "bit", "a", "little"];
        if rest
            .iter()
            .all(|word| overlay_target_word(word).is_some() || modifiers.contains(word))
        {
            return Some(vec![format!(
                "overlay {} scaleby {}",
                target_from(rest),
                scale_factor
            )]);
        }
    }
    // Move / nudge: "posuň to doleva", "posuň odpověď nahoru".
    if matches!(first, "posuň" | "posun" | "přesuň" | "presun" | "move" | "shift")
        && rest.iter().any(|word| overlay_target_word(word).is_some())
    {
        let target = target_from(rest);
        let mut direction: Option<(f32, f32)> = None;
        let mut amount = 0.05_f32;
        for word in rest {
            match *word {
                "doleva" | "vlevo" | "left" => direction = Some((-1.0, 0.0)),
                "doprava" | "vpravo" | "right" => direction = Some((1.0, 0.0)),
                "nahoru" | "up" => direction = Some((0.0, -1.0)),
                "dolů" | "dolu" | "down" => direction = Some((0.0, 1.0)),
                "doprostřed" | "doprostrěd" | "center" | "centre" | "střed" | "stred" => {
                    return Some(vec![format!(
                        "overlay {} move 0.5 0.5",
                        target
                    )]);
                }
                "trochu" | "trošku" | "trosku" | "kousek" | "little" => amount = 0.025,
                "hodně" | "hodne" | "víc" | "vic" | "much" | "lot" => amount = 0.1,
                _ => {}
            }
        }
        if let Some((dx, dy)) = direction {
            return Some(vec![format!(
                "overlay {} nudge {} {}",
                target,
                dx * amount,
                dy * amount
            )]);
        }
    }
    if matches!(first, "dej" | "umísti" | "umisti" | "centruj" | "center" | "put") {
        if rest.iter().any(|word| {
            matches!(
                *word,
                "doprostřed" | "doprostrěd" | "center" | "centre" | "střed" | "stred"
            )
        }) {
            return Some(vec![format!("overlay {} move 0.5 0.5", target_from(rest))]);
        }
    }
    // Colour: "změň barvu na modrou", "barva odpovědi červená".
    if lower.contains("barvu") || lower.contains("barva") || lower.contains("color") || lower.contains("colour") {
        let target = target_from(rest);
        let mut color: Option<String> = None;
        for word in rest {
            if let Some(named) = overlay_color_word(word) {
                color = Some(named.to_string());
                break;
            }
            let cleaned = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '#');
            if cleaned.starts_with('#')
                && cleaned.len() == 7
                && cleaned[1..].chars().all(|c| c.is_ascii_hexdigit())
            {
                color = Some(cleaned.to_ascii_lowercase());
                break;
            }
        }
        if let Some(color) = color {
            return Some(vec![format!("overlay {} color {}", target, color)]);
        }
    }
    // Hide / show / reset.
    if matches!(first, "skryj" | "schovej" | "hide") {
        if rest.iter().any(|word| overlay_target_word(word).is_some())
            || matches!(lower, "skryj" | "hide")
        {
            return Some(vec![format!("overlay {} hide", target_from(rest))]);
        }
    }
    if matches!(first, "ukaž" | "ukaz" | "show" | "zobraz") {
        if rest.iter().any(|word| overlay_target_word(word).is_some())
            || matches!(lower, "ukaž" | "show")
        {
            return Some(vec![format!("overlay {} show", target_from(rest))]);
        }
    }
    if matches!(first, "resetuj" | "reset") {
        if rest.is_empty() || rest.iter().any(|word| overlay_target_word(word).is_some()) {
            return Some(vec![format!("overlay {} reset", target_from(rest))]);
        }
    }
    None
}

// ---------------------------------------------------------------- early STT prefixes

const EARLY_OPEN_TARGETS: &[&str] = &[
    "chrome",
    "google chrome",
    "firefox",
    "edge",
    "microsoft edge",
    "notepad",
    "poznámkový blok",
    "poznamkovy blok",
    "explorer",
    "průzkumník",
    "pruzkumnik",
    "calculator",
    "kalkulačka",
    "kalkulacka",
    "calc",
    "code",
    "vscode",
    "visual studio code",
    "spotify",
    "word",
    "excel",
    "powerpoint",
    "outlook",
    "teams",
    "discord",
    "telegram",
    "slack",
    "settings",
    "nastavení",
    "nastaveni",
    "cmd",
    "powershell",
    "terminal",
    "paint",
    "malování",
    "malovani",
    "photoshop",
    "gimp",
    "blender",
    "obs",
    "obs studio",
    "figma",
    "viber",
    "whatsapp",
];

fn is_early_open_target(target: &str) -> bool {
    let target = target.trim();
    if EARLY_OPEN_TARGETS.contains(&target) {
        return true;
    }
    // Domain or URL (e.g. "seznam.cz", "https://...").
    if target.starts_with("http://") || target.starts_with("https://") {
        return true;
    }
    target.contains('.')
        && target.len() >= 4
        && !target.contains(' ')
        && target
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '/' | ':'))
}

/// Match an instant command from a *partial* live transcript so Pilot can act
/// before the user finishes the sentence. Conservative: only leading `open`
/// commands with a known app/URL (possibly followed by more instructions) and
/// complete overlay-control phrases are emitted early.
pub fn early_instant_commands(partial: &str) -> Option<Vec<String>> {
    let raw = partial.trim().trim_end_matches([',', ';', '.', '!', '?']);
    if raw.is_empty() {
        return None;
    }
    let lower = raw.to_lowercase();
    // Complete overlay control phrase (e.g. "zmenši to").
    if let Some(lines) = instant_commands(raw) {
        if lines.len() == 1 && lines[0].starts_with("overlay ") {
            return Some(lines);
        }
    }
    // Leading "otevři chrome ..." / "open <known app or url> ..." prefix.
    for prefix in ["otevři ", "otevri ", "open "] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let mut rest = rest.trim_start();
            rest = rest.strip_prefix("the ").unwrap_or(rest);
            rest = rest.strip_prefix("můj ").unwrap_or(rest);
            rest = rest.strip_prefix("moje ").unwrap_or(rest);
            let delimiters: &[&str] = &[
                " a ", " a", " pak ", " potom ", " and ", ",", " v ", " na ", " do ",
                " with ", " to ",
            ];
            let end = delimiters
                .iter()
                .filter_map(|delimiter| rest.find(delimiter))
                .min()
                .unwrap_or(rest.len());
            let candidate = rest[..end].trim();
            if is_early_open_target(candidate) {
                return Some(vec![format!("open \"{}\"", escape_quoted(candidate))]);
            }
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
    fn overlay_control_instant_commands_change_style_live() {
        assert_eq!(
            instant_commands("zmenši to"),
            Some(vec!["overlay answer scaleby 0.85".into()])
        );
        assert_eq!(
            instant_commands("zvětši odpověď"),
            Some(vec!["overlay answer scaleby 1.15".into()])
        );
        assert_eq!(
            instant_commands("zmenši chip"),
            Some(vec!["overlay chip scaleby 0.85".into()])
        );
        assert_eq!(
            instant_commands("posuň to doleva"),
            Some(vec!["overlay answer nudge -0.05 0".into()])
        );
        assert_eq!(
            instant_commands("posuň to trochu nahoru"),
            Some(vec!["overlay answer nudge 0 -0.025".into()])
        );
        assert_eq!(
            instant_commands("dej to doprostřed"),
            Some(vec!["overlay answer move 0.5 0.5".into()])
        );
        assert_eq!(
            instant_commands("změň barvu na modrou"),
            Some(vec!["overlay answer color #3b82f6".into()])
        );
        assert_eq!(
            instant_commands("změň barvu odpovědi na #ff8800"),
            Some(vec!["overlay answer color #ff8800".into()])
        );
        assert_eq!(
            instant_commands("skryj to"),
            Some(vec!["overlay answer hide".into()])
        );
        assert_eq!(
            instant_commands("ukaž odpověď"),
            Some(vec!["overlay answer show".into()])
        );
        assert_eq!(
            instant_commands("resetuj to"),
            Some(vec!["overlay answer reset".into()])
        );
        // Existing scroll/zoom shortcuts still win for the plain phrases.
        assert_eq!(
            instant_commands("posuň nahoru"),
            Some(vec!["scroll 960 540 0 3".into()])
        );
        assert_eq!(
            instant_commands("zmenši"),
            Some(vec!["press ctrl+-".into()])
        );
        // Every generated overlay line parses with the real grammar.
        for phrase in ["zmenši to", "posuň to doleva", "změň barvu na zelenou", "skryj to"] {
            for line in instant_commands(phrase).unwrap() {
                pilot_lines::parse_line(&line).unwrap_or_else(|e| panic!("{phrase} -> {line}: {e}"));
            }
        }
    }

    #[test]
    fn early_instant_commands_fire_from_partial_open_phrases() {
        assert_eq!(
            early_instant_commands("otevři chrome"),
            Some(vec!["open \"chrome\"".into()])
        );
        assert_eq!(
            early_instant_commands("Otevři Chrome a otevři v něm messenger"),
            Some(vec!["open \"chrome\"".into()])
        );
        assert_eq!(
            early_instant_commands("Otevři Chrome a"),
            Some(vec!["open \"chrome\"".into()])
        );
        assert_eq!(
            early_instant_commands("open notepad and type hello"),
            Some(vec!["open \"notepad\"".into()])
        );
        assert_eq!(
            early_instant_commands("otevři seznam.cz a najdi zboží"),
            Some(vec!["open \"seznam.cz\"".into()])
        );
        // Incomplete target or unsafe/complex phrases wait for the final text.
        assert_eq!(early_instant_commands("otevři chrom"), None);
        assert_eq!(early_instant_commands("otevři"), None);
        assert_eq!(early_instant_commands("zavři to"), None);
        assert_eq!(
            early_instant_commands("zmenši to"),
            Some(vec!["overlay answer scaleby 0.85".into()])
        );
        assert_eq!(early_instant_commands("ahoj"), None);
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
