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
//!
//! With a [`GatePolicy`] derived from the user's autonomy settings the gate
//! additionally enforces the autonomy level: prepare denies all acting
//! commands, confirm-everything escalates every allowed action, independent
//! lets sending through, and full drops destructive confirmations unless an
//! explicit opt-in switch is still required (payments, passwords).

use pilot_lines::{Button, Command, CommandKind, PointTarget};
use pilot_protocol::{AutonomySettings, ElementInfo, Mode, RiskLevel};

/// Autonomy policy used by the safety gate.
///
/// Mirrors the effective permissions from `pilot-settings` without depending
/// on it; levels are clamped to 0..=4 when evaluated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatePolicy {
    /// Autonomy level 0..=4; default 2 (Cautious).
    pub level: u8,
    /// Explicit opt-in allowing work with password fields (level >= 3).
    pub allow_passwords: bool,
    /// Explicit opt-in allowing payments (level == 4).
    pub allow_payments: bool,
    /// Explicit opt-in allowing terminal/shell/script launches (level == 4).
    pub allow_terminal: bool,
    /// Reserved explicit send flag (the level already enables sending at >= 3).
    pub allow_send_without_confirm: bool,
}

impl Default for GatePolicy {
    fn default() -> Self {
        Self {
            level: 2,
            allow_passwords: false,
            allow_payments: false,
            allow_terminal: false,
            allow_send_without_confirm: false,
        }
    }
}

impl GatePolicy {
    /// Build a gate policy from protocol autonomy settings.
    pub fn from_settings(settings: &AutonomySettings) -> Self {
        let clamped = settings.clamped();
        Self {
            level: clamped.level,
            allow_passwords: clamped.allow_passwords,
            allow_payments: clamped.allow_payments,
            allow_terminal: clamped.allow_terminal,
            allow_send_without_confirm: clamped.allow_send_without_confirm,
        }
    }

    fn effective_level(&self) -> u8 {
        self.level.min(4)
    }

    /// Whether Pilot may perform any desktop-changing action at all.
    pub fn allow_actions(&self) -> bool {
        self.effective_level() >= 1
    }

    /// Whether every acting command must be confirmed first.
    pub fn confirm_all(&self) -> bool {
        self.effective_level() == 1
    }

    /// Whether destructive actions still need confirmation (true below Full).
    pub fn confirm_destructive(&self) -> bool {
        self.effective_level() != 4
    }

    /// Whether sending may proceed without confirmation: always at Full (4),
    /// at Independent (3) only with the explicit opt-in, matching
    /// `pilot-settings::AutonomyPolicy`.
    pub fn can_send_without_confirm(&self) -> bool {
        let level = self.effective_level();
        level == 4 || (level >= 3 && self.allow_send_without_confirm)
    }

    /// Whether password fields may be used (level >= 3 and explicit opt-in).
    pub fn can_use_passwords(&self) -> bool {
        self.effective_level() >= 3 && self.allow_passwords
    }

    /// Whether payments are allowed (level == 4 and explicit opt-in).
    pub fn can_pay(&self) -> bool {
        self.effective_level() == 4 && self.allow_payments
    }

    /// Whether terminal/shell/script launches are allowed without confirmation
    /// (level == 4 and explicit opt-in).
    pub fn can_use_terminal(&self) -> bool {
        self.effective_level() == 4 && self.allow_terminal
    }
}

impl From<&AutonomySettings> for GatePolicy {
    fn from(settings: &AutonomySettings) -> Self {
        Self::from_settings(settings)
    }
}

impl From<AutonomySettings> for GatePolicy {
    fn from(settings: AutonomySettings) -> Self {
        Self::from_settings(&settings)
    }
}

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
    /// True when the current turn already typed text before this command.
    pub typed_in_turn: bool,
}

impl<'a> GateContext<'a> {
    pub fn new(mode: Mode) -> Self {
        Self {
            mode,
            elements: &[],
            secure_focus: false,
            typed_in_turn: false,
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

    pub fn typed_in_turn(mut self, typed: bool) -> Self {
        self.typed_in_turn = typed;
        self
    }

    fn element(&self, index: u32) -> Option<&'a ElementInfo> {
        self.elements.iter().find(|element| element.index == index)
    }
}

/// Evaluate one command with the default (Cautious) policy. Pure function: no
/// I/O, no clock.
pub fn evaluate(command: &Command, ctx: &GateContext<'_>) -> GateDecision {
    evaluate_with_policy(command, ctx, &GatePolicy::default())
}

/// Evaluate one command against an autonomy policy. Pure function: no I/O, no
/// clock.
pub fn evaluate_with_policy(
    command: &Command,
    ctx: &GateContext<'_>,
    policy: &GatePolicy,
) -> GateDecision {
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

    // Level 0 (Prepare): the planner may describe a plan, but nothing acts.
    if command.is_acting() && !policy.allow_actions() {
        return GateDecision::Deny {
            code: "autonomy_prepare",
            message: "Autonomie je na stupni Prepare – Pilot jen připravuje plán a nic neprovádí."
                .to_string(),
        };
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
                if policy.can_use_passwords() {
                    return GateDecision::Allow;
                }
                return GateDecision::Deny {
                    code: "secure_field",
                    message: "Do pole s heslem Pilot nezasahuje.".to_string(),
                };
            }
            if let Some(confirm) = risky_action_confirm(element, policy) {
                return confirm;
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
        if policy.can_use_passwords() {
            return GateDecision::Allow;
        }
        return GateDecision::Confirm {
            summary: "Píšu do pole s heslem. Opravdu to chceš?".to_string(),
            risk: RiskLevel::High,
            reason: "credentials",
        };
    }

    let decision = match command {
        Command::Type { text, .. } => {
            if ctx.mode == Mode::Drive && text.chars().count() > 1000 {
                GateDecision::Deny {
                    code: "type_too_long",
                    message: "V Drive režimu lze napsat nejvýš 1000 znaků na řádek.".to_string(),
                }
            } else if text.chars().any(|c| matches!(c, '\n' | '\r' | '\t'))
                && !policy.can_send_without_confirm()
            {
                GateDecision::Confirm {
                    summary: "Napsat text s odřádkováním/Enterem? Může to odeslat zprávu."
                        .to_string(),
                    risk: RiskLevel::High,
                    reason: "type_newline",
                }
            } else {
                GateDecision::Allow
            }
        }
        Command::Press { keys } => evaluate_keys(keys, policy, ctx.typed_in_turn),
        Command::Open { target } => evaluate_open(target, policy),
        Command::Click { x, y, .. } | Command::DoubleClick { x, y } => {
            evaluate_coordinate_click(*x, *y, ctx, policy)
        }
        _ => GateDecision::Allow,
    };

    // Level 1 (Confirm everything): every acting command that would otherwise
    // run must be confirmed, even when it is not inherently risky.
    if matches!(decision, GateDecision::Allow) && policy.confirm_all() && command.is_acting() {
        return GateDecision::Confirm {
            summary: format!("Povolit akci? {}", describe(command, ctx)),
            risk: RiskLevel::Medium,
            reason: "confirm_all",
        };
    }
    decision
}

fn risky_confirm(element: &ElementInfo) -> GateDecision {
    GateDecision::Confirm {
        summary: format!(
            "Opravdu „{}“? Tahle akce může být nevratná.",
            display_name(element)
        ),
        risk: RiskLevel::High,
        reason: "risky_element",
    }
}

/// Label-risk confirmation for an element, ignoring the password rule (which
/// is enforced separately). Shared by element presses and raw clicks that land
/// on an element's bounding rectangle.
fn risky_action_confirm(element: &ElementInfo, policy: &GatePolicy) -> Option<GateDecision> {
    let payment = is_payment_label(&element.name);
    let send = is_send_label(&element.name);
    let destructive =
        is_destructive_label(&element.name) || (is_risky_label(&element.name) && !payment && !send);
    if payment && !policy.can_pay() {
        return Some(GateDecision::Confirm {
            summary: format!(
                "Zaplatit / objednat „{}“? Platby nejsou povolené bez potvrzení.",
                display_name(element)
            ),
            risk: RiskLevel::High,
            reason: "payment",
        });
    }
    if send && !policy.can_send_without_confirm() {
        return Some(risky_confirm(element));
    }
    if destructive && policy.confirm_destructive() {
        return Some(risky_confirm(element));
    }
    None
}

fn evaluate_coordinate_click(
    x: i32,
    y: i32,
    ctx: &GateContext<'_>,
    policy: &GatePolicy,
) -> GateDecision {
    for element in ctx.elements {
        if element.is_password {
            continue;
        }
        let Some(rect) = element.rect else {
            continue;
        };
        if rect.contains(x, y) {
            if let Some(confirm) = risky_action_confirm(element, policy) {
                return confirm;
            }
        }
    }
    GateDecision::Allow
}

fn evaluate_keys(keys: &str, policy: &GatePolicy, typed_in_turn: bool) -> GateDecision {
    let combo = normalize_combo(keys);
    let risky = |summary: &str, risk: RiskLevel, reason: &'static str| {
        if policy.confirm_destructive() {
            GateDecision::Confirm {
                summary: summary.to_string(),
                risk,
                reason,
            }
        } else {
            GateDecision::Allow
        }
    };
    let system_confirm = |summary: &str, risk: RiskLevel, reason: &'static str| {
        GateDecision::Confirm {
            summary: summary.to_string(),
            risk,
            reason,
        }
    };
    match combo.as_str() {
        "alt+f4" => risky(
            "Zavřít okno nebo aplikaci?",
            RiskLevel::High,
            "close_window",
        ),
        "ctrl+w" | "ctrl+f4" => risky(
            "Zavřít kartu nebo dokument?",
            RiskLevel::Medium,
            "close_tab",
        ),
        "ctrl+shift+w" => risky("Zavřít celé okno?", RiskLevel::Medium, "close_window"),
        "shift+delete" | "ctrl+shift+delete" => risky(
            "Smazat bez koše? Tohle se nedá vrátit.",
            RiskLevel::High,
            "delete",
        ),
        // System-level dangerous shortcuts always ask, even at Full autonomy.
        "win+l" => system_confirm("Uzamknout počítač?", RiskLevel::Medium, "lock"),
        "win+r" => system_confirm("Otevřít dialog Spustit?", RiskLevel::High, "run_dialog"),
        "ctrl+alt+delete" => system_confirm(
            "Otevřít zabezpečenou obrazovku?",
            RiskLevel::Medium,
            "secure_screen",
        ),
        _ if typed_in_turn && (combo == "enter" || combo.ends_with("+enter")) => {
            if policy.can_send_without_confirm() {
                GateDecision::Allow
            } else {
                GateDecision::Confirm {
                    summary: "Odeslat napsaný text klávesou Enter?".to_string(),
                    risk: RiskLevel::High,
                    reason: "send_typed_text",
                }
            }
        }
        _ => GateDecision::Allow,
    }
}

const DANGEROUS_OPEN_NAMES: &[&str] = &[
    "cmd",
    "cmd.exe",
    "powershell",
    "powershell.exe",
    "pwsh",
    "pwsh.exe",
    "wsl",
    "bash",
    "regedit",
    "explorer",
    "mshta",
    "rundll32",
    "cscript",
    "wscript",
    "taskmgr",
    "control",
    "terminal",
];

const EXECUTABLE_EXTENSIONS: &[&str] = &[
    ".exe", ".bat", ".cmd", ".ps1", ".vbs", ".js", ".jse", ".msi", ".scr", ".com", ".lnk",
    ".reg", ".hta", ".jar", ".py", ".sh",
];

fn is_drive_path(target: &str) -> bool {
    let bytes = target.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn open_executable_confirm(target: &str) -> GateDecision {
    GateDecision::Confirm {
        summary: format!(
            "Otevřít „{}“? Může spustit program nebo skript.",
            truncate(target, 60)
        ),
        risk: RiskLevel::High,
        reason: "open_executable",
    }
}

fn executable_open_or_allow(target: &str, policy: &GatePolicy) -> GateDecision {
    if policy.can_use_terminal() {
        GateDecision::Allow
    } else {
        open_executable_confirm(target)
    }
}

fn evaluate_open(target: &str, policy: &GatePolicy) -> GateDecision {
    let trimmed = target.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return GateDecision::Allow;
    }
    if lower.starts_with("mailto:") {
        if policy.can_send_without_confirm() {
            return GateDecision::Allow;
        }
        return GateDecision::Confirm {
            summary: format!("Otevřít koncept e-mailu „{}“?", truncate(trimmed, 60)),
            risk: RiskLevel::Medium,
            reason: "open_mail_draft",
        };
    }
    if is_drive_path(trimmed) {
        return executable_open_or_allow(trimmed, policy);
    }
    if trimmed.contains(':') {
        return GateDecision::Confirm {
            summary: format!(
                "Otevřít „{}“? Odkaz používá neznámé schéma a může spustit program.",
                truncate(trimmed, 60)
            ),
            risk: RiskLevel::High,
            reason: "open_scheme",
        };
    }
    if trimmed.contains('/') || trimmed.contains('\\') {
        return executable_open_or_allow(trimmed, policy);
    }
    let bare = lower.trim_end_matches('.');
    if DANGEROUS_OPEN_NAMES.contains(&bare)
        || EXECUTABLE_EXTENSIONS.iter().any(|ext| bare.ends_with(ext))
    {
        return executable_open_or_allow(trimmed, policy);
    }
    GateDecision::Allow
}

fn canonical_key_token(part: &str) -> String {
    let lower = part.to_ascii_lowercase();
    match lower.as_str() {
        "control" | "ctl" => "ctrl".to_string(),
        "option" | "opt" => "alt".to_string(),
        "cmd" | "command" | "super" | "windows" | "meta" => "win".to_string(),
        "return" => "enter".to_string(),
        "escape" => "esc".to_string(),
        "spacebar" => "space".to_string(),
        "del" => "delete".to_string(),
        "ins" => "insert".to_string(),
        "pgup" | "page_up" => "pageup".to_string(),
        "pgdn" | "pgdown" | "page_down" => "pagedown".to_string(),
        "back" | "bksp" => "backspace".to_string(),
        "arrowup" | "uparrow" => "up".to_string(),
        "arrowdown" | "downarrow" => "down".to_string(),
        "arrowleft" | "leftarrow" => "left".to_string(),
        "arrowright" | "rightarrow" => "right".to_string(),
        _ => lower,
    }
}

fn normalize_combo(keys: &str) -> String {
    let mut parts: Vec<String> = keys
        .split('+')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(canonical_key_token)
        .collect();
    // Modifiers first, key last, so "shift+ctrl+delete" == "ctrl+shift+delete".
    parts.sort_by_key(|part| match part.as_str() {
        "ctrl" => 0,
        "shift" => 1,
        "alt" => 2,
        "win" => 3,
        _ => 4,
    });
    parts.dedup();
    parts.join("+")
}

/// Payment-sounding words in Czech and English.
const PAYMENT_TOKENS: &[&str] = &[
    "pay",
    "payment",
    "payments",
    "paid",
    "buy",
    "purchase",
    "checkout",
    "order",
    "orders",
    "donate",
    "donation",
    "subscription",
    "subscribe",
    "paypal",
    "billing",
];

const PAYMENT_PREFIXES: &[&str] = &[
    "paym",
    "paypal",
    "zaplat",
    "platb",
    "platit",
    "placen",
    "koup",
    "objedn",
    "předplat",
    "predplat",
    "přispě",
    "prispe",
    "checkout",
    "purchase",
    "donat",
    "subscri",
    "billing",
];

/// Sending/sharing-sounding words in Czech and English.
const SEND_TOKENS: &[&str] = &[
    "send",
    "sends",
    "submit",
    "publish",
    "share",
    "sharing",
    "tweet",
];

const SEND_PREFIXES: &[&str] = &[
    "odesl",
    "odešl",
    "poslat",
    "posli",
    "pošli",
    "posíl",
    "zverejn",
    "zveřejn",
    "sdíl",
    "sdil",
    "nasdíl",
    "nasdil",
    "submit",
    "publish",
    "share",
];

/// Destructive/irreversible-sounding words in Czech and English.
const DESTRUCTIVE_TOKENS: &[&str] = &[
    "delete",
    "remove",
    "erase",
    "destroy",
    "wipe",
    "uninstall",
    "overwrite",
    "call",
    "format",
    "restart",
    "shutdown",
    "quit",
    "close",
    "exit",
    "reset",
    "lock",
    "logout",
    "kill",
];

const DESTRUCTIVE_PREFIXES: &[&str] = &[
    "smaz",
    "smaž",
    "odstran",
    "vymaz",
    "vymaž",
    "odinstal",
    "přepis",
    "prepis",
    "přepiš",
    "přeps",
    "preps",
    "zavol",
    "vypin",
    "vypín",
    "vypn",
    "restart",
    "ukonč",
    "ukonc",
    "zavř",
    "zavr",
    "overwrit",
    "uninstall",
    "delete",
    "remove",
    "erase",
    "destroy",
    "shutdown",
    "format",
    "reset",
    "logout",
];

fn label_matches(label: &str, tokens: &[&str], prefixes: &[&str]) -> bool {
    let lower = label.to_lowercase();
    for token in lower.split(|c: char| !c.is_alphanumeric()) {
        if token.is_empty() {
            continue;
        }
        if tokens.contains(&token) {
            return true;
        }
        if prefixes.iter().any(|prefix| token.starts_with(prefix)) {
            return true;
        }
    }
    false
}

/// Does this accessibility name look like a payment or checkout action?
pub fn is_payment_label(label: &str) -> bool {
    label_matches(label, PAYMENT_TOKENS, PAYMENT_PREFIXES)
}

/// Does this accessibility name look like a send/submit/publish/share action?
pub fn is_send_label(label: &str) -> bool {
    label_matches(label, SEND_TOKENS, SEND_PREFIXES)
}

/// Does this accessibility name look like a destructive/irreversible action?
pub fn is_destructive_label(label: &str) -> bool {
    label_matches(label, DESTRUCTIVE_TOKENS, DESTRUCTIVE_PREFIXES)
}

/// Does this accessibility name look like an action that cannot be undone?
pub fn is_risky_label(label: &str) -> bool {
    is_payment_label(label) || is_send_label(label) || is_destructive_label(label)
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
        Command::Answer { text } => {
            format!("zobrazit delší odpověď „{}“", truncate(text, 60))
        }
        Command::Ask { question, options } => format!(
            "zeptat se „{}“ ({} možností)",
            truncate(question, 60),
            options.len()
        ),
        Command::Overlay { target, action } => {
            format!("upravit overlay {} ({action:?})", target.as_str())
        }
        Command::Mcp { action, id } => match id {
            Some(id) => format!("MCP integrace {action}: {id}"),
            None => format!("MCP integrace: {action}"),
        },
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
        Command::Remember {
            category,
            title,
            text,
            ..
        } => {
            let label = if !title.is_empty() {
                format!("{} / {}", truncate(category, 24), truncate(title, 30))
            } else {
                truncate(category, 40)
            };
            if label.trim().is_empty() {
                format!("zapamatovat „{}“", truncate(text, 60))
            } else {
                format!("zapamatovat [{}] „{}“", label, truncate(text, 60))
            }
        }
        Command::Forget { id } => format!("zapomenout znalost #{id}"),
        Command::AutomationAdd { instruction, .. } => {
            format!("naplánovat automatizaci „{}“", truncate(instruction, 60))
        }
        Command::AutomationPause { id } => format!("pozastavit automatizaci #{id}"),
        Command::AutomationResume { id } => format!("obnovit automatizaci #{id}"),
        Command::AutomationRemove { id } => format!("smazat automatizaci #{id}"),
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
                rect: None,
            },
            ElementInfo {
                index: 4,
                name: "Smazat vše".into(),
                role: "Button".into(),
                is_password: false,
                rect: None,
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

    fn level_policy(level: u8) -> GatePolicy {
        GatePolicy {
            level,
            allow_send_without_confirm: level >= 3,
            ..GatePolicy::default()
        }
    }

    fn policy_eval(line: &str, mode: Mode, policy: &GatePolicy) -> GateDecision {
        let mut table = elements();
        table.push(ElementInfo::new(5, "Zaplatit objednávku"));
        table.push(ElementInfo::new(6, "Odeslat zprávu"));
        table.push(ElementInfo::new(7, "Pay now"));
        table.push(ElementInfo::new(8, "Zavřít okno"));
        table.push(ElementInfo::new(9, "Search"));
        let ctx = GateContext::new(mode).with_elements(&table);
        evaluate_with_policy(&cmd(line), &ctx, policy)
    }

    #[test]
    fn gate_policy_from_settings_matches_protocol_defaults() {
        let default = GatePolicy::from_settings(&AutonomySettings::default());
        assert_eq!(default, GatePolicy::default());
        assert_eq!(default.level, 2);
        assert!(default.allow_actions());
        assert!(!default.confirm_all());
        assert!(default.confirm_destructive());
        assert!(!default.can_send_without_confirm());
        assert!(!default.can_use_passwords());
        assert!(!default.can_pay());

        let settings = AutonomySettings {
            level: 3,
            allow_passwords: true,
            allow_payments: true,
            allow_terminal: true,
            allow_send_without_confirm: true,
        };
        let from_ref = GatePolicy::from(&settings);
        let from_owned: GatePolicy = settings.clone().into();
        assert_eq!(from_ref, GatePolicy::from_settings(&settings));
        assert_eq!(from_owned, from_ref);
        assert!(from_ref.allow_actions());
        assert!(from_ref.can_send_without_confirm());
        let no_send = GatePolicy::from_settings(&AutonomySettings {
            level: 3,
            allow_send_without_confirm: false,
            ..Default::default()
        });
        assert!(!no_send.can_send_without_confirm());
        assert!(from_ref.can_use_passwords());
        assert!(!from_ref.can_pay(), "payments need level 4");

        let clamped = GatePolicy::from_settings(&AutonomySettings {
            level: 200,
            allow_passwords: true,
            allow_payments: true,
            allow_terminal: true,
            allow_send_without_confirm: true,
        });
        assert_eq!(clamped.level, 4);
        assert!(!clamped.confirm_destructive());
        assert!(clamped.can_pay());
        assert!(clamped.can_use_passwords());
        assert!(clamped.can_use_terminal());
        assert!(!default.can_use_terminal());
        assert!(!from_ref.can_use_terminal(), "terminal needs level 4");
    }

    #[test]
    fn terminal_opt_in_allows_shell_and_script_launches_only_at_full_autonomy() {
        for level in 0..=4u8 {
            for opt_in in [false, true] {
                let settings = AutonomySettings {
                    level,
                    allow_terminal: opt_in,
                    ..Default::default()
                };
                let policy = GatePolicy::from_settings(&settings);
                let expected = opt_in && level == 4;
                assert_eq!(policy.can_use_terminal(), expected, "level {level} opt_in {opt_in}");
                for target in ["cmd.exe", "powershell", "C:\\Tools\\script.ps1", "wsl"] {
                    let decision = policy_eval(&format!("open \"{target}\""), Mode::Drive, &policy);
                    if expected {
                        assert_eq!(
                            decision,
                            GateDecision::Allow,
                            "target {target} level {level} opt_in {opt_in}"
                        );
                    } else if level == 0 {
                        assert!(
                            matches!(decision, GateDecision::Deny { .. }),
                            "target {target} must be denied at Prepare (level 0)"
                        );
                    } else {
                        assert!(
                            matches!(decision, GateDecision::Confirm { .. }),
                            "target {target} must confirm at level {level} opt_in {opt_in}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn autonomy_levels_gate_click_send_delete_and_payment() {
        for level in 0..=4u8 {
            let policy = level_policy(level);

            let click = policy_eval("click 10 20", Mode::Drive, &policy);
            match level {
                0 => match click {
                    GateDecision::Deny { code, .. } => assert_eq!(code, "autonomy_prepare"),
                    other => panic!("level 0 click: {other:?}"),
                },
                1 => match click {
                    GateDecision::Confirm {
                        reason,
                        risk,
                        summary,
                    } => {
                        assert_eq!(reason, "confirm_all");
                        assert_eq!(risk, RiskLevel::Medium);
                        assert!(summary.starts_with("Povolit akci? kliknout na 10, 20"), "{summary}");
                    }
                    other => panic!("level 1 click: {other:?}"),
                },
                _ => assert_eq!(click, GateDecision::Allow, "level {level} click"),
            }

            let send = policy_eval("press #2", Mode::Background, &policy);
            match level {
                0 => match send {
                    GateDecision::Deny { code, .. } => assert_eq!(code, "autonomy_prepare"),
                    other => panic!("level 0 send: {other:?}"),
                },
                1 | 2 => match send {
                    GateDecision::Confirm { reason, risk, .. } => {
                        assert_eq!(reason, "risky_element", "level {level} send");
                        assert_eq!(risk, RiskLevel::High);
                    }
                    other => panic!("level {level} send: {other:?}"),
                },
                _ => assert_eq!(send, GateDecision::Allow, "level {level} send"),
            }

            let delete = policy_eval("press #4", Mode::Background, &policy);
            match level {
                0 => match delete {
                    GateDecision::Deny { code, .. } => assert_eq!(code, "autonomy_prepare"),
                    other => panic!("level 0 delete: {other:?}"),
                },
                1..=3 => match delete {
                    GateDecision::Confirm { reason, risk, .. } => {
                        assert_eq!(reason, "risky_element", "level {level} delete");
                        assert_eq!(risk, RiskLevel::High);
                    }
                    other => panic!("level {level} delete: {other:?}"),
                },
                _ => assert_eq!(delete, GateDecision::Allow, "level 4 delete"),
            }

            // Payments stay confirmed at every level unless Full + opt-in.
            let payment = policy_eval("press #5", Mode::Background, &policy);
            if level == 0 {
                match payment {
                    GateDecision::Deny { code, .. } => assert_eq!(code, "autonomy_prepare"),
                    other => panic!("level 0 payment: {other:?}"),
                }
            } else {
                match payment {
                    GateDecision::Confirm {
                        reason,
                        risk,
                        summary,
                    } => {
                        assert_eq!(reason, "payment", "level {level}");
                        assert_eq!(risk, RiskLevel::High);
                        assert!(summary.contains("Zaplatit / objednat"), "{summary}");
                        assert!(summary.contains("Platby nejsou povolené"), "{summary}");
                    }
                    other => panic!("level {level} payment: {other:?}"),
                }
            }
        }

        let full_pay = GatePolicy {
            level: 4,
            allow_payments: true,
            ..GatePolicy::default()
        };
        assert_eq!(
            policy_eval("press #5", Mode::Background, &full_pay),
            GateDecision::Allow
        );
        assert_eq!(
            policy_eval("press #7", Mode::Background, &full_pay),
            GateDecision::Allow
        );
        // The opt-in alone never lowers the level requirement.
        let independent_pay = GatePolicy {
            level: 3,
            allow_payments: true,
            ..GatePolicy::default()
        };
        match policy_eval("press #5", Mode::Background, &independent_pay) {
            GateDecision::Confirm { reason, .. } => assert_eq!(reason, "payment"),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn autonomy_levels_handle_czech_send_payment_and_destructive_labels() {
        let level2 = level_policy(2);
        let level3 = level_policy(3);
        let level4 = level_policy(4);

        for index in [6u32, 8] {
            let line = format!("press #{index}");
            match policy_eval(&line, Mode::Background, &level2) {
                GateDecision::Confirm { risk, .. } => assert_eq!(risk, RiskLevel::High),
                other => panic!("level 2 {line}: {other:?}"),
            }
        }
        match policy_eval("press #6", Mode::Background, &level3) {
            GateDecision::Allow => {}
            other => panic!("level 3 send: {other:?}"),
        }
        match policy_eval("press #8", Mode::Background, &level3) {
            GateDecision::Confirm { .. } => {}
            other => panic!("level 3 delete: {other:?}"),
        }
        assert_eq!(
            policy_eval("press #8", Mode::Background, &level4),
            GateDecision::Allow
        );
    }

    #[test]
    fn password_elements_require_independent_level_and_opt_in() {
        for level in 0..=4u8 {
            for allow_passwords in [false, true] {
                let policy = GatePolicy {
                    level,
                    allow_passwords,
                    ..GatePolicy::default()
                };
                for line in ["press #3", "type #3 \"tajne\"", "focus #3"] {
                    let decision = policy_eval(line, Mode::Background, &policy);
                    if level == 0 {
                        match decision {
                            GateDecision::Deny { code, .. } => {
                                assert_eq!(code, "autonomy_prepare", "{line}")
                            }
                            other => panic!("{line}: {other:?}"),
                        }
                    } else if level >= 3 && allow_passwords {
                        assert_eq!(decision, GateDecision::Allow, "{line}");
                    } else {
                        match decision {
                            GateDecision::Deny { code, .. } => {
                                assert_eq!(code, "secure_field", "{line}")
                            }
                            other => panic!("{line}: {other:?}"),
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn secure_focus_typing_requires_opt_in_from_level_three() {
        let table = elements();
        let ctx = GateContext::new(Mode::Background)
            .with_elements(&table)
            .secure_focus(true);
        for level in 0..=4u8 {
            for allow_passwords in [false, true] {
                let policy = GatePolicy {
                    level,
                    allow_passwords,
                    ..GatePolicy::default()
                };
                let allowed = level >= 3 && allow_passwords;
                for line in ["type \"tajne\"", "press enter", "press #1", "focus #1"] {
                    let decision = evaluate_with_policy(&cmd(line), &ctx, &policy);
                    if level == 0 {
                        match decision {
                            GateDecision::Deny { code, .. } => {
                                assert_eq!(code, "autonomy_prepare", "{line}")
                            }
                            other => panic!("level 0 {line}: {other:?}"),
                        }
                    } else if allowed {
                        assert_eq!(decision, GateDecision::Allow, "level {level} {line}");
                    } else {
                        match decision {
                            GateDecision::Confirm { reason, risk, .. } => {
                                assert_eq!(reason, "credentials", "level {level} {line}");
                                assert_eq!(risk, RiskLevel::High);
                            }
                            other => panic!("level {level} {line}: {other:?}"),
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn confirm_everything_escalates_every_acting_command() {
        let policy = level_policy(1);
        for line in [
            "click 10 20",
            "move 1 2",
            "double 3 4",
            "drag 1 2 3 4",
            "scroll 1 2 0 3",
            "type \"ahoj\"",
            "press enter",
            "press #1",
            "focus #1",
            "hold shift",
            "release shift",
            "open \"notepad\"",
        ] {
            match policy_eval(line, Mode::Drive, &policy) {
                GateDecision::Confirm {
                    reason,
                    risk,
                    summary,
                } => {
                    assert_eq!(reason, "confirm_all", "{line}");
                    assert_eq!(risk, RiskLevel::Medium, "{line}");
                    assert!(summary.starts_with("Povolit akci? "), "{line}: {summary}");
                }
                other => panic!("{line}: unexpected {other:?}"),
            }
        }
        // Non-acting commands are not escalated at level 1.
        for line in [
            "wait 10",
            "inspect 0 0 100 100",
            "point 1 2 \"Tady\"",
            "circle 10 20 30",
            "say \"Ahoj\"",
        ] {
            assert_eq!(policy_eval(line, Mode::Drive, &policy), GateDecision::Allow, "{line}");
        }
    }

    #[test]
    fn dry_run_and_guide_mode_rules_win_over_every_autonomy_level() {
        for level in 0..=4u8 {
            let policy = level_policy(level);
            match policy_eval("click 10 20", Mode::DryRun, &policy) {
                GateDecision::DryRun { would } => assert_eq!(would, "kliknout na 10, 20"),
                other => panic!("level {level} dry-run: {other:?}"),
            }
            match policy_eval("click 10 20", Mode::Guide, &policy) {
                GateDecision::Deny { code, .. } => assert_eq!(code, "guide_never_acts"),
                other => panic!("level {level} guide: {other:?}"),
            }
            assert_eq!(
                policy_eval("point 1 2 \"Tady\"", Mode::Guide, &policy),
                GateDecision::Allow,
                "level {level} guide ink"
            );
            assert_eq!(
                policy_eval("say \"Ahoj\"", Mode::Guide, &policy),
                GateDecision::Allow,
                "level {level} guide speech"
            );
        }
    }

    #[test]
    fn risky_keys_follow_destructive_policy_and_confirm_all_handles_the_rest() {
        let level1 = level_policy(1);
        let level2 = level_policy(2);
        let level3 = level_policy(3);
        let level4 = level_policy(4);
        for (line, reason) in [
            ("press alt+f4", "close_window"),
            ("press ctrl+w", "close_tab"),
            ("press shift+delete", "delete"),
            ("press ctrl+shift+w", "close_window"),
        ] {
            for policy in [&level1, &level2, &level3] {
                match policy_eval(line, Mode::Drive, policy) {
                    GateDecision::Confirm { reason: got, .. } => {
                        assert_eq!(got, reason, "{line} at level {}", policy.level)
                    }
                    other => panic!("{line} at level {}: {other:?}", policy.level),
                }
            }
            assert_eq!(
                policy_eval(line, Mode::Drive, &level4),
                GateDecision::Allow,
                "{line} at level 4"
            );
        }
        // System-level dangerous combos always ask, even at Full autonomy.
        for (line, reason) in [
            ("press win+l", "lock"),
            ("press win+r", "run_dialog"),
            ("press ctrl+alt+delete", "secure_screen"),
            ("press windows+r", "run_dialog"),
            ("press cmd+l", "lock"),
            ("press control+alt+del", "secure_screen"),
        ] {
            for policy in [&level1, &level2, &level3, &level4] {
                match policy_eval(line, Mode::Drive, policy) {
                    GateDecision::Confirm { reason: got, .. } => {
                        assert_eq!(got, reason, "{line} at level {}", policy.level)
                    }
                    other => panic!("{line} at level {}: {other:?}", policy.level),
                }
            }
        }
        match policy_eval("press enter", Mode::Drive, &level1) {
            GateDecision::Confirm { reason, .. } => assert_eq!(reason, "confirm_all"),
            other => panic!("unexpected: {other:?}"),
        }
        assert_eq!(
            policy_eval("press enter", Mode::Drive, &level2),
            GateDecision::Allow
        );
    }

    #[test]
    fn mail_draft_open_follows_send_policy() {
        let line = "open \"mailto:hello@example.com\"";
        match policy_eval(line, Mode::Drive, &level_policy(1)) {
            GateDecision::Confirm { reason, risk, .. } => {
                assert_eq!(reason, "open_mail_draft");
                assert_eq!(risk, RiskLevel::Medium);
            }
            other => panic!("level 1: {other:?}"),
        }
        match policy_eval(line, Mode::Drive, &level_policy(2)) {
            GateDecision::Confirm { reason, .. } => assert_eq!(reason, "open_mail_draft"),
            other => panic!("level 2: {other:?}"),
        }
        assert_eq!(
            policy_eval(line, Mode::Drive, &level_policy(3)),
            GateDecision::Allow
        );
        assert_eq!(
            policy_eval(line, Mode::Drive, &level_policy(4)),
            GateDecision::Allow
        );
        match policy_eval("open \"notepad\"", Mode::Drive, &level_policy(1)) {
            GateDecision::Confirm { reason, .. } => assert_eq!(reason, "confirm_all"),
            other => panic!("level 1 open: {other:?}"),
        }
        assert_eq!(
            policy_eval("open \"notepad\"", Mode::Drive, &level_policy(2)),
            GateDecision::Allow
        );
    }

    #[test]
    fn label_classifiers_cover_czech_and_english_without_false_positives() {
        for label in [
            "Zaplatit objednávku",
            "Zaplatit",
            "Platba kartou",
            "Koupit",
            "Objednat",
            "Předplatit",
            "Přispět",
            "Pay now",
            "Payment",
            "Checkout",
            "Buy",
            "Order",
            "Subscribe",
            "Subscription",
            "Donate",
        ] {
            assert!(is_payment_label(label), "payment: {label}");
        }
        for label in ["Search", "Payload", "Uložit", "Poslední soubor", ""] {
            assert!(!is_payment_label(label), "not payment: {label}");
        }

        for label in [
            "Send",
            "Odeslat zprávu",
            "Odešli",
            "Poslat",
            "Pošli",
            "Submit",
            "Publish",
            "Zveřejnit",
            "Share",
            "Sdílet",
        ] {
            assert!(is_send_label(label), "send: {label}");
        }
        for label in ["Search", "Poslední soubor", "Callback URL", "Uložit", ""] {
            assert!(!is_send_label(label), "not send: {label}");
        }

        for label in [
            "Smazat vše",
            "Odstranit",
            "Vymazat",
            "Delete file",
            "Remove",
            "Zavřít okno",
            "Zavolat",
            "Restart",
            "Vypnout",
            "Shutdown",
            "Uninstall",
            "Přepsat",
            "Call",
        ] {
            assert!(is_destructive_label(label), "destructive: {label}");
        }
        for label in ["Search", "Callback", "Callback URL", "Poslední soubor", "Uložit", ""] {
            assert!(!is_destructive_label(label), "not destructive: {label}");
        }
        assert!(!is_risky_label("Payload"));
    }

    #[test]
    fn key_aliases_canonicalise_to_the_same_rules() {
        for (line, reason) in [
            ("press control+w", "close_tab"),
            ("press ctl+w", "close_tab"),
            ("press shift+del", "delete"),
            ("press del+shift", "delete"),
            ("press option+f4", "close_window"),
            ("press opt+f4", "close_window"),
            ("press windows+r", "run_dialog"),
            ("press win+r", "run_dialog"),
            ("press cmd+l", "lock"),
            ("press command+l", "lock"),
            ("press super+l", "lock"),
            ("press control+alt+del", "secure_screen"),
            ("press alt+ctrl+delete", "secure_screen"),
        ] {
            match eval(line, Mode::Drive) {
                GateDecision::Confirm { reason: got, .. } => assert_eq!(got, reason, "{line}"),
                other => panic!("{line}: unexpected {other:?}"),
            }
        }
        assert_eq!(normalize_combo("control+shift+DEL"), "ctrl+shift+delete");
        assert_eq!(normalize_combo("option+f4"), "alt+f4");
        assert_eq!(normalize_combo("command+return"), "win+enter");
        assert_eq!(normalize_combo("escape"), "esc");
        assert_eq!(normalize_combo("spacebar"), "space");
        assert_eq!(normalize_combo("pgup"), "pageup");
        assert_eq!(normalize_combo("pgdn"), "pagedown");
        assert_eq!(normalize_combo("ins"), "insert");
        assert_eq!(normalize_combo("ctrl+control+w"), "ctrl+w");
        // Aliases with a safe target remain allowed.
        assert_eq!(eval("press control+t", Mode::Drive), GateDecision::Allow);
        assert_eq!(eval("press option+tab", Mode::Drive), GateDecision::Allow);
    }

    #[test]
    fn typed_newlines_are_send_class() {
        for line in [
            "type \"a\\nb\"",
            "type \"a\\rb\"",
            "type \"a\\tb\"",
            "type #1 \"a\\nb\"",
        ] {
            match policy_eval(line, Mode::Drive, &level_policy(2)) {
                GateDecision::Confirm {
                    reason, risk, summary, ..
                } => {
                    assert_eq!(reason, "type_newline", "{line}");
                    assert_eq!(risk, RiskLevel::High);
                    assert!(summary.contains("odřádkováním"), "{summary}");
                }
                other => panic!("level 2 {line}: {other:?}"),
            }
            assert_eq!(
                policy_eval(line, Mode::Drive, &level_policy(3)),
                GateDecision::Allow,
                "level 3 {line}"
            );
            assert_eq!(
                policy_eval(line, Mode::Drive, &level_policy(4)),
                GateDecision::Allow,
                "level 4 {line}"
            );
            match policy_eval(line, Mode::Drive, &level_policy(0)) {
                GateDecision::Deny { code, .. } => assert_eq!(code, "autonomy_prepare"),
                other => panic!("level 0 {line}: {other:?}"),
            }
        }
        assert_eq!(
            policy_eval("type \"ahoj\"", Mode::Drive, &level_policy(2)),
            GateDecision::Allow
        );
    }

    #[test]
    fn enter_after_typing_in_turn_is_send_class() {
        let table = elements();
        let ctx_level = |level: u8| {
            let policy = level_policy(level);
            let typed = GateContext::new(Mode::Drive)
                .with_elements(&table)
                .typed_in_turn(true);
            evaluate_with_policy(&cmd("press enter"), &typed, &policy)
        };
        for key in ["enter", "return", "ctrl+enter", "shift+return"] {
            let typed = GateContext::new(Mode::Drive)
                .with_elements(&table)
                .typed_in_turn(true);
            match evaluate_with_policy(&cmd(&format!("press {key}")), &typed, &level_policy(2))
            {
                GateDecision::Confirm {
                    reason, risk, summary
                } => {
                    assert_eq!(reason, "send_typed_text", "{key}");
                    assert_eq!(risk, RiskLevel::High);
                    assert!(summary.contains("Odeslat napsaný text"), "{summary}");
                }
                other => panic!("level 2 {key}: {other:?}"),
            }
            let typed = GateContext::new(Mode::Drive).typed_in_turn(true);
            assert_eq!(
                evaluate_with_policy(&cmd(&format!("press {key}")), &typed, &level_policy(3)),
                GateDecision::Allow,
                "level 3 {key}"
            );
        }
        // Without typing earlier in the turn Enter stays harmless at level 2.
        let plain = GateContext::new(Mode::Drive).with_elements(&table);
        assert_eq!(
            evaluate_with_policy(&cmd("press enter"), &plain, &level_policy(2)),
            GateDecision::Allow
        );
        assert!(matches!(
            ctx_level(2),
            GateDecision::Confirm { reason: "send_typed_text", .. }
        ));
    }

    #[test]
    fn open_hardening_distinguishes_safe_targets_from_executables() {
        let level4 = level_policy(4);
        for target in [
            "notepad",
            "Downloads",
            "calculator",
            "https://example.com",
            "http://example.com/path",
        ] {
            assert_eq!(
                policy_eval(&format!("open \"{target}\""), Mode::Drive, &level4),
                GateDecision::Allow,
                "{target}"
            );
        }
        for target in [
            "cmd",
            "cmd.exe",
            "powershell",
            "powershell.exe",
            "pwsh",
            "wsl",
            "bash",
            "regedit",
            "explorer",
            "mshta",
            "rundll32",
            "cscript",
            "wscript",
            "taskmgr",
            "control",
            "terminal",
            "C:\\Windows\\System32\\cmd.exe",
            "C:\\Users\\erik\\script.bat",
            "\\\\server\\share\\tool.exe",
            "./script.bat",
            "folder/tool.py",
            "setup.msi",
            "notes.txt.lnk",
            "script.ps1",
            "helper.vbs",
            "app.js",
            "evil.hta",
            "lib.jar",
            "run.sh",
            "regfile.reg",
            "thing.scr",
            "old.com",
        ] {
            for policy in [&level_policy(2), &level4] {
                match policy_eval(&format!("open \"{target}\""), Mode::Drive, policy) {
                    GateDecision::Confirm {
                        reason, risk, summary, ..
                    } => {
                        assert_eq!(reason, "open_executable", "{target}");
                        assert_eq!(risk, RiskLevel::High);
                        assert!(summary.contains("Otevřít"), "{summary}");
                        assert!(summary.contains("Může spustit program nebo skript"), "{summary}");
                    }
                    other => panic!("{target} at level {}: {other:?}", policy.level),
                }
            }
        }
        for target in [
            "ms-settings:display",
            "file:foo",
            "file:///C:/Windows/System32/cmd.exe",
            "shell:startup",
            "custom:thing",
        ] {
            for policy in [&level_policy(2), &level4] {
                match policy_eval(&format!("open \"{target}\""), Mode::Drive, policy) {
                    GateDecision::Confirm {
                        reason, risk, summary, ..
                    } => {
                        assert_eq!(reason, "open_scheme", "{target}");
                        assert_eq!(risk, RiskLevel::High);
                        assert!(summary.contains("neznámé schéma"), "{summary}");
                    }
                    other => panic!("{target} at level {}: {other:?}", policy.level),
                }
            }
        }
        // Mail draft stays policy-aware send-class.
        match policy_eval("open \"mailto:a@b.cz\"", Mode::Drive, &level_policy(2)) {
            GateDecision::Confirm { reason, risk, .. } => {
                assert_eq!(reason, "open_mail_draft");
                assert_eq!(risk, RiskLevel::Medium);
            }
            other => panic!("mailto level 2: {other:?}"),
        }
        assert_eq!(
            policy_eval("open \"mailto:a@b.cz\"", Mode::Drive, &level_policy(3)),
            GateDecision::Allow
        );
    }

    #[test]
    fn coordinate_clicks_on_risky_elements_use_label_risk_floor() {
        use pilot_protocol::ElementRect;
        let table = vec![
            ElementInfo {
                index: 1,
                name: "Send".into(),
                role: "Button".into(),
                is_password: false,
                rect: Some(ElementRect::new(100, 100, 80, 30)),
            },
            ElementInfo {
                index: 2,
                name: "Zaplatit objednávku".into(),
                role: "Button".into(),
                is_password: false,
                rect: Some(ElementRect::new(200, 100, 80, 30)),
            },
            ElementInfo {
                index: 3,
                name: "Smazat vše".into(),
                role: "Button".into(),
                is_password: false,
                rect: Some(ElementRect::new(300, 100, 80, 30)),
            },
            ElementInfo {
                index: 4,
                name: "Password".into(),
                role: "Edit".into(),
                is_password: true,
                rect: Some(ElementRect::new(400, 100, 80, 30)),
            },
            ElementInfo {
                index: 5,
                name: "Search".into(),
                role: "Button".into(),
                is_password: false,
                rect: Some(ElementRect::new(500, 100, 80, 30)),
            },
        ];
        let eval_at = |line: &str, level: u8| {
            let ctx = GateContext::new(Mode::Drive).with_elements(&table);
            evaluate_with_policy(&cmd(line), &ctx, &level_policy(level))
        };
        // Inside Send: level 2 confirms, level 3 allows.
        match eval_at("click 120 110", 2) {
            GateDecision::Confirm {
                reason, risk, summary, ..
            } => {
                assert_eq!(reason, "risky_element");
                assert_eq!(risk, RiskLevel::High);
                assert!(summary.contains("Send"), "{summary}");
            }
            other => panic!("level 2 send click: {other:?}"),
        }
        assert_eq!(eval_at("click 120 110", 3), GateDecision::Allow);
        match eval_at("double 120 110", 2) {
            GateDecision::Confirm { reason, risk, .. } => {
                assert_eq!(reason, "risky_element");
                assert_eq!(risk, RiskLevel::High);
            }
            other => panic!("double click send: {other:?}"),
        }
        // Payment confirms unless Full + opt-in.
        match eval_at("click 220 110", 4) {
            GateDecision::Confirm { reason, risk, .. } => {
                assert_eq!(reason, "payment");
                assert_eq!(risk, RiskLevel::High);
            }
            other => panic!("level 4 payment click: {other:?}"),
        }
        let full_pay = GatePolicy {
            level: 4,
            allow_payments: true,
            ..GatePolicy::default()
        };
        let ctx = GateContext::new(Mode::Drive).with_elements(&table);
        assert_eq!(
            evaluate_with_policy(&cmd("click 220 110"), &ctx, &full_pay),
            GateDecision::Allow
        );
        // Destructive confirms below Full, allows at Full.
        match eval_at("click 320 110", 3) {
            GateDecision::Confirm { reason, .. } => assert_eq!(reason, "risky_element"),
            other => panic!("level 3 delete click: {other:?}"),
        }
        assert_eq!(eval_at("click 320 110", 4), GateDecision::Allow);
        // Password element rects are ignored, ordinary elements and empty space allow.
        assert_eq!(eval_at("click 420 110", 2), GateDecision::Allow);
        assert_eq!(eval_at("click 520 110", 2), GateDecision::Allow);
        assert_eq!(eval_at("click 50 50", 2), GateDecision::Allow);
        // Clicking at/after the right edge does not match; the top-left corner does.
        assert_eq!(eval_at("click 180 110", 2), GateDecision::Allow);
        match eval_at("click 100 100", 2) {
            GateDecision::Confirm { reason, .. } => assert_eq!(reason, "risky_element"),
            other => panic!("corner click: {other:?}"),
        }
    }
}
