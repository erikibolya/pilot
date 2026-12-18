//! The safety gate.
//!
//! Every command line the planner writes goes through here before the client
//! may execute it. The gate knows the client mode, the accessibility element
//! table of the current turn and a few irreversibility rules:
//!
//! * Dry-run never posts anything: acting lines become `DryRun { would }`.
//! * Guide never acts at all: acting lines are denied, ink and speech are fine.
//! * Commands that name an element must name one that is in the table; a
//!   missing element is denied (the model cannot invent targets).
//! * Password fields are never acted on by element; typing/keys while a password
//!   field has focus asks first.
//! * Buttons/elements whose label sounds irreversible (send, delete, pay, quit,
//!   close, …) ask for confirmation.
//! * Key combinations that close things, delete permanently, lock the PC or
//!   open the Run dialog ask first.
//! * Opening a `mailto:` draft asks first.

use pilot_lines::{Button, Command, CommandKind, PointTarget};
use pilot_protocol::{ElementInfo, Mode, RiskLevel};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateDecision {
    /// Execute the command as planned.
    Allow,
    /// Dry-run: do not execute, show this description instead.
    DryRun { would: String },
    /// Ask the user before executing.
    Confirm {
        summary: String,
        risk: RiskLevel,
        reason: &'static str,
    },
    /// Refuse; the client must not execute anything.
    Deny { code: &'static str, message: String },
}

#[derive(Debug, Clone)]
pub struct GateContext<'a> {
    pub mode: Mode,
    pub elements: &'a [ElementInfo],
    /// True when the focused control is a password field.
    pub secure_focus: bool,
}

impl<'a> GateContext<'a> {
    pub fn new(mode: Mode) -> Self {
        Self {
            mode,
            elements: &[],
            secure_focus: false,
        }
    }

    pub fn with_elements(mut self, elements: &'a [ElementInfo]) -> Self {
        self.elements = elements;
        self
    }

    pub fn secure_focus(mut self, secure: bool) -> Self {
        self.secure_focus = secure;
        self
    }

    fn element(&self, index: u32) -> Option<&'a ElementInfo> {
        self.elements.iter().find(|element| element.index == index)
    }
}

/// Evaluate one command. Pure function: no I/O, no clock.
pub fn evaluate(command: &Command, ctx: &GateContext<'_>) -> GateDecision {
    match ctx.mode {
        Mode::DryRun if command.is_acting() || command.is_ink() => {
            return GateDecision::DryRun {
                would: describe(command, ctx),
            };
        }
        Mode::Guide if command.is_acting() => {
            return GateDecision::Deny {
                code: "guide_never_acts",
                message: "V režimu Guide Pilot nikdy nekliká ani nepíše, jen ukazuje.".to_string(),
            };
        }
        _ => {}
    }

    // Element-based commands must reference an element from this turn's table.
    if let Some(index) = command.element_index() {
        let Some(element) = ctx.element(index) else {
            return GateDecision::Deny {
                code: "no_element",
                message: format!("Prvek #{index} není v aktuálním seznamu."),
            };
        };
        if command.is_acting() {
            if element.is_password {
                return GateDecision::Deny {
                    code: "secure_field",
                    message: "Do pole s heslem Pilot nezasahuje.".to_string(),
                };
            }
            if is_risky_label(&element.name) {
                return GateDecision::Confirm {
                    summary: format!(
                        "Opravdu „{}“? Tahle akce může být nevratná.",
                        display_name(element)
                    ),
                    risk: RiskLevel::High,
                    reason: "risky_element",
                };
            }
        }
        // Ink on an element is always safe; continue to generic checks.
    }

    // Raw typing or key presses while a password field has focus.
    if ctx.secure_focus
        && matches!(
            command,
            Command::Type { .. }
                | Command::Press { .. }
                | Command::PressElement { .. }
                | Command::Focus { .. }
        )
    {
        return GateDecision::Confirm {
            summary: "Píšu do pole s heslem. Opravdu to chceš?".to_string(),
            risk: RiskLevel::High,
            reason: "credentials",
        };
    }

    match command {
        Command::Type { text, .. } => {
            if ctx.mode == Mode::Drive && text.chars().count() > 1000 {
                return GateDecision::Deny {
                    code: "type_too_long",
                    message: "V Drive režimu lze napsat nejvýš 1000 znaků na řádek.".to_string(),
                };
            }
            GateDecision::Allow
        }
        Command::Press { keys } => evaluate_keys(keys),
        Command::Open { target } => evaluate_open(target),
        _ => GateDecision::Allow,
    }
}

fn evaluate_keys(keys: &str) -> GateDecision {
    let combo = normalize_combo(keys);
    let confirm = |summary: &str, risk: RiskLevel, reason: &'static str| GateDecision::Confirm {
        summary: summary.to_string(),
        risk,
        reason,
    };
    match combo.as_str() {
        "alt+f4" => confirm(
            "Zavřít okno nebo aplikaci?",
            RiskLevel::High,
            "close_window",
        ),
        "ctrl+w" | "ctrl+f4" => confirm(
            "Zavřít kartu nebo dokument?",
            RiskLevel::Medium,
            "close_tab",
        ),
        "ctrl+shift+w" => confirm("Zavřít celé okno?", RiskLevel::Medium, "close_window"),
        "shift+delete" | "ctrl+shift+delete" => confirm(
            "Smazat bez koše? Tohle se nedá vrátit.",
            RiskLevel::High,
            "delete",
        ),
        "win+l" | "super+l" | "meta+l" => confirm("Uzamknout počítač?", RiskLevel::Medium, "lock"),
        "win+r" | "super+r" | "meta+r" => {
            confirm("Otevřít dialog Spustit?", RiskLevel::High, "run_dialog")
        }
        "ctrl+alt+delete" | "alt+ctrl+delete" => confirm(
            "Otevřít zabezpečenou obrazovku?",
            RiskLevel::Medium,
            "secure_screen",
        ),
        _ => GateDecision::Allow,
    }
}

fn evaluate_open(target: &str) -> GateDecision {
    let lower = target.trim().to_ascii_lowercase();
    if lower.starts_with("mailto:") {
        return GateDecision::Confirm {
            summary: format!("Otevřít koncept e-mailu „{}“?", truncate(target, 60)),
            risk: RiskLevel::Medium,
            reason: "open_mail_draft",
        };
    }
    GateDecision::Allow
}

fn normalize_combo(keys: &str) -> String {
    let mut parts: Vec<String> = keys
        .split('+')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| part.to_ascii_lowercase())
        .collect();
    // Modifiers first, key last, so "shift+ctrl+delete" == "ctrl+shift+delete".
    parts.sort_by_key(|part| match part.as_str() {
        "ctrl" | "control" => 0,
        "shift" => 1,
        "alt" => 2,
        "win" | "super" | "meta" => 3,
        _ => 4,
    });
    parts.join("+")
}

/// Irreversible-sounding words in Czech and English (stems include common
/// inflections: smazat/smaž, odeslat/odešli, zaplatit/zaplať, …).
const RISK_TOKENS: &[&str] = &[
    "delete",
    "remove",
    "send",
    "pay",
    "payment",
    "buy",
    "purchase",
    "checkout",
    "order",
    "uninstall",
    "overwrite",
    "publish",
    "call",
    "format",
    "restart",
    "shutdown",
    "quit",
    "close",
    "exit",
    "reset",
];

const RISK_PREFIXES: &[&str] = &[
    "smaz",
    "smaž",
    "odstran",
    "vymaz",
    "vymaž",
    "odesl",
    "odešl",
    "posli",
    "pošli",
    "poslat",
    "zaplat",
    "koup",
    "objedn",
    "odinstal",
    "přepis",
    "prepis",
    "přepiš",
    "zverejn",
    "zveřejn",
    "zavol",
    "vypin",
    "vypn",
    "restart",
    "ukonč",
    "ukonc",
    "zavř",
    "zavr",
    "overwrit",
    "publish",
    "uninstall",
    "checkout",
    "payment",
    "delete",
    "remove",
    "send",
];

/// Does this accessibility name look like an action that cannot be undone?
pub fn is_risky_label(label: &str) -> bool {
    let lower = label.to_lowercase();
    for token in lower.split(|c: char| !c.is_alphanumeric()) {
        if token.is_empty() {
            continue;
        }
        if RISK_TOKENS.contains(&token) {
            return true;
        }
        if RISK_PREFIXES.iter().any(|prefix| token.starts_with(prefix)) {
            return true;
        }
    }
    false
}

fn display_name(element: &ElementInfo) -> String {
    let name = element.name.trim();
    if name.is_empty() {
        format!("#{}", element.index)
    } else {
        truncate(name, 48)
    }
}

fn truncate(text: &str, limit: usize) -> String {
    let mut out: String = text.chars().take(limit).collect();
    if text.chars().count() > limit {
        out.push('…');
    }
    out
}

/// Czech one-line description of what a command would do (for dry-run and
/// confirmation summaries).
pub fn describe(command: &Command, ctx: &GateContext<'_>) -> String {
    let element = |index: u32| -> String {
        match ctx.element(index) {
            Some(element) => format!("#{} „{}“", index, display_name(element)),
            None => format!("#{index}"),
        }
    };
    match command {
        Command::Move { x, y } => format!("posunout myš na {x}, {y}"),
        Command::Click {
            x,
            y,
            button,
            count,
        } => {
            let button = match button {
                Button::Left => "",
                Button::Right => "pravým",
                Button::Middle => "prostředním",
            };
            if *count > 1 {
                format!("kliknout {count}× {button} na {x}, {y}")
            } else if button.is_empty() {
                format!("kliknout na {x}, {y}")
            } else {
                format!("kliknout {button} na {x}, {y}")
            }
        }
        Command::DoubleClick { x, y } => format!("dvojkliknout na {x}, {y}"),
        Command::Drag { x1, y1, x2, y2 } => format!("táhnout z {x1}, {y1} na {x2}, {y2}"),
        Command::Scroll { x, y, dx, dy } => format!("rolovat na {x}, {y} o {dx}, {dy}"),
        Command::Type { text, target } => match target {
            Some(index) => format!("napsat „{}“ do {}", truncate(text, 60), element(*index)),
            None => format!("napsat „{}“", truncate(text, 60)),
        },
        Command::Press { keys } => format!("stisknout {keys}"),
        Command::PressElement { index } => format!("stisknout {}", element(*index)),
        Command::Focus { index } => format!("zaměřit {}", element(*index)),
        Command::Hold { key } => format!("držet {key}"),
        Command::Release { key } => format!("pustit {key}"),
        Command::HoldMouse { button } => format!("držet tlačítko myši {}", button.as_str()),
        Command::ReleaseMouse { button } => format!("pustit tlačítko myši {}", button.as_str()),
        Command::Wait { ms } => format!("počkat {ms} ms"),
        Command::Inspect { x, y, w, h } => format!("prohlédnout oblast {x}, {y} {w}×{h}"),
        Command::Open { target } => format!("otevřít „{}“", truncate(target, 60)),
        Command::Say { text } => format!("říct „{}“", truncate(text, 60)),
        Command::Done { summary } => {
            if summary.is_empty() {
                "oznámit hotovo".to_string()
            } else {
                format!("oznámit hotovo: „{}“", truncate(summary, 60))
            }
        }
        Command::TaskAdd { text } => format!("přidat úkol „{}“", truncate(text, 60)),
        Command::TaskActivate { id } => format!("aktivovat úkol {id}"),
        Command::TaskDone { id } => format!("označit úkol {id} jako hotový"),
        Command::Note { text } => format!("poznámka „{}“", truncate(text, 60)),
        Command::Point { target, label } => {
            let where_ = match target {
                PointTarget::Element(index) => format!("na prvek {}", element(*index)),
                PointTarget::Coords { x, y } => format!("na {x}, {y}"),
                PointTarget::PointerLane(text) => format!("na „{}“", truncate(text, 50)),
            };
            match label {
                Some(label) => format!("ukázat {where_} s popiskem „{}“", truncate(label, 40)),
                None => format!("ukázat {where_}"),
            }
        }
        Command::Circle { x, y, r } => format!("zakroužkovat {x}, {y} (r={r})"),
        Command::Arrow { x1, y1, x2, y2 } => format!("nakreslit šipku {x1}, {y1} → {x2}, {y2}"),
        Command::Highlight { x, y, w, h } => {
            format!("zvýraznit oblast {x}, {y} {w}×{h}")
        }
        Command::Clear => "smazat kresbu".to_string(),
    }
}

/// Convenience for callers that only need the kind gate: acting commands are
/// the only ones the client will ever post to the desktop.
pub fn is_postable(command: &Command) -> bool {
    command.kind() == CommandKind::Act
}

#[cfg(test)]
mod tests {
    use super::*;
    use pilot_lines::parse_line;

    fn cmd(line: &str) -> Command {
        parse_line(line).unwrap()
    }

    fn elements() -> Vec<ElementInfo> {
        vec![
            ElementInfo::new(1, "Search"),
            ElementInfo::new(2, "Send"),
            ElementInfo {
                index: 3,
                name: "Password".into(),
                role: "Edit".into(),
                is_password: true,
            },
            ElementInfo {
                index: 4,
                name: "Smazat vše".into(),
                role: "Button".into(),
                is_password: false,
            },
        ]
    }

    fn eval(line: &str, mode: Mode) -> GateDecision {
        let elements = elements();
        let ctx = GateContext::new(mode).with_elements(&elements);
        evaluate(&cmd(line), &ctx)
    }

    #[test]
    fn dry_run_never_posts_but_describes() {
        match eval("click 10 20", Mode::DryRun) {
            GateDecision::DryRun { would } => assert_eq!(would, "kliknout na 10, 20"),
            other => panic!("unexpected: {other:?}"),
        }
        match eval("say \"Ahoj\"", Mode::DryRun) {
            GateDecision::Allow => {}
            other => panic!("unexpected: {other:?}"),
        }
        match eval("done \"Hotovo\"", Mode::DryRun) {
            GateDecision::Allow => {}
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn guide_never_acts_but_may_draw_and_say() {
        for line in [
            "click 10 20",
            "move 1 2",
            "type \"x\"",
            "press ctrl+t",
            "press #1",
            "focus #1",
            "open \"notepad\"",
            "scroll 1 2 0 3",
        ] {
            match eval(line, Mode::Guide) {
                GateDecision::Deny { code, .. } => assert_eq!(code, "guide_never_acts", "{line}"),
                other => panic!("{line}: unexpected {other:?}"),
            }
        }
        for line in [
            "point 10 20 \"Tady\"",
            "circle 10 20 30",
            "arrow 1 2 3 4",
            "highlight 1 2 3 4",
            "clear",
            "say \"Tady to je\"",
            "done \"\"",
            "wait 100",
        ] {
            assert_eq!(eval(line, Mode::Guide), GateDecision::Allow, "{line}");
        }
    }

    #[test]
    fn element_commands_must_reference_the_current_table() {
        match eval("press #9", Mode::Background) {
            GateDecision::Deny { code, .. } => assert_eq!(code, "no_element"),
            other => panic!("unexpected: {other:?}"),
        }
        assert_eq!(eval("press #1", Mode::Background), GateDecision::Allow);
        assert_eq!(eval("focus #1", Mode::Background), GateDecision::Allow);
        assert_eq!(
            eval("type #1 \"ahoj\"", Mode::Background),
            GateDecision::Allow
        );
    }

    #[test]
    fn password_fields_are_never_acted_on_by_element() {
        for line in ["press #3", "type #3 \"tajne\"", "focus #3"] {
            match eval(line, Mode::Background) {
                GateDecision::Deny { code, .. } => assert_eq!(code, "secure_field", "{line}"),
                other => panic!("{line}: unexpected {other:?}"),
            }
        }
        let elements = elements();
        let ctx = GateContext::new(Mode::Background)
            .with_elements(&elements)
            .secure_focus(true);
        match evaluate(&cmd("type \"tajne\""), &ctx) {
            GateDecision::Confirm { reason, risk, .. } => {
                assert_eq!(reason, "credentials");
                assert_eq!(risk, RiskLevel::High);
            }
            other => panic!("unexpected: {other:?}"),
        }
        match evaluate(&cmd("press enter"), &ctx) {
            GateDecision::Confirm { reason, .. } => assert_eq!(reason, "credentials"),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn risky_button_labels_ask_for_confirmation() {
        for line in ["press #2", "press #4"] {
            match eval(line, Mode::Background) {
                GateDecision::Confirm {
                    reason,
                    risk,
                    summary,
                } => {
                    assert_eq!(reason, "risky_element", "{line}");
                    assert_eq!(risk, RiskLevel::High);
                    assert!(summary.contains("Opravdu"), "{summary}");
                }
                other => panic!("{line}: unexpected {other:?}"),
            }
        }
        // Ordinary buttons do not nag.
        assert_eq!(eval("press #1", Mode::Background), GateDecision::Allow);
    }

    #[test]
    fn risky_key_combinations_ask_for_confirmation() {
        for (line, reason) in [
            ("press alt+f4", "close_window"),
            ("press ctrl+w", "close_tab"),
            ("press shift+delete", "delete"),
            ("press ctrl+shift+delete", "delete"),
            ("press win+l", "lock"),
            ("press win+r", "run_dialog"),
        ] {
            match eval(line, Mode::Drive) {
                GateDecision::Confirm { reason: got, .. } => assert_eq!(got, reason, "{line}"),
                other => panic!("{line}: unexpected {other:?}"),
            }
        }
        // Modifier order does not matter.
        match eval("press delete+shift", Mode::Drive) {
            GateDecision::Confirm { reason, .. } => assert_eq!(reason, "delete"),
            other => panic!("unexpected: {other:?}"),
        }
        assert_eq!(eval("press ctrl+t", Mode::Drive), GateDecision::Allow);
        assert_eq!(eval("press enter", Mode::Drive), GateDecision::Allow);
    }

    #[test]
    fn long_typing_is_refused_only_in_drive() {
        let long = format!("type \"{}\"", "a".repeat(1001));
        match eval(&long, Mode::Drive) {
            GateDecision::Deny { code, .. } => assert_eq!(code, "type_too_long"),
            other => panic!("unexpected: {other:?}"),
        }
        assert_eq!(eval(&long, Mode::Background), GateDecision::Allow);
        let max = format!("type \"{}\"", "a".repeat(1000));
        assert_eq!(eval(&max, Mode::Drive), GateDecision::Allow);
    }

    #[test]
    fn mail_draft_open_asks() {
        match eval("open \"mailto:hello@example.com\"", Mode::Drive) {
            GateDecision::Confirm { reason, .. } => assert_eq!(reason, "open_mail_draft"),
            other => panic!("unexpected: {other:?}"),
        }
        assert_eq!(eval("open \"notepad\"", Mode::Drive), GateDecision::Allow);
        assert_eq!(
            eval("open \"https://example.com\"", Mode::Drive),
            GateDecision::Allow
        );
    }

    #[test]
    fn risky_label_tokenization_avoids_silly_false_positives() {
        assert!(is_risky_label("Send"));
        assert!(is_risky_label("Odeslat zprávu"));
        assert!(is_risky_label("Smazat vše"));
        assert!(is_risky_label("Delete file"));
        assert!(is_risky_label("Zaplatit objednávku"));
        assert!(is_risky_label("Zavřít okno"));
        assert!(!is_risky_label("Search"));
        assert!(!is_risky_label("Poslední soubor")); // must not match "poslat"
        assert!(!is_risky_label("Callback URL")); // must not match "call" by prefix
        assert!(!is_risky_label("Uložit"));
        assert!(!is_risky_label(""));
    }

    #[test]
    fn descriptions_are_human_readable_czech() {
        let elements = elements();
        let ctx = GateContext::new(Mode::DryRun).with_elements(&elements);
        assert_eq!(describe(&cmd("press #2"), &ctx), "stisknout #2 „Send“");
        assert_eq!(
            describe(&cmd("type #1 \"ahoj\""), &ctx),
            "napsat „ahoj“ do #1 „Search“"
        );
        assert_eq!(
            describe(&cmd("click 5 6 right x2"), &ctx),
            "kliknout 2× pravým na 5, 6"
        );
        assert_eq!(describe(&cmd("say \"Ahoj\""), &ctx), "říct „Ahoj“");
    }
}
