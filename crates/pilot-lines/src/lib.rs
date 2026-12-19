//! Command grammar for Pilot plans.
//!
//! The planner writes **one command per line**. Each line is parsed here and
//! then passed through the safety gate. Coordinates are screenshot pixels.
//!
//! ```text
//! move X Y                click X Y [left|right|middle] [xN]    double X Y
//! drag X1 Y1 X2 Y2        scroll X Y DX DY                      type "text"
//! type #N "text"          press KEY[+KEY]                       press #N
//! focus #N                hold KEY | release KEY                 wait MS
//! hold mouse [button]     release mouse [button]
//! inspect X Y W H         say "short reply"                     done "summary"
//! task add "..." | task activate ID | task done ID | note "..."
//! remember "category" ["title"] "text" ["tag1, tag2"]      forget ID
//! automation add "task" every N seconds|minutes|hours | daily HH:MM | once "YYYY-MM-DD HH:MM"
//! automation pause ID | resume ID | remove ID
//! open "..."              point X Y ["label"] | point #N ["label"]
//! point "described target"   (pointer lane, phase 2)
//! circle X Y R            arrow X1 Y1 X2 Y2    highlight X Y W H    clear
//! ```

use std::fmt;

use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Button {
    Left,
    Right,
    Middle,
}

impl Button {
    pub fn parse(word: &str) -> Option<Button> {
        match word.to_ascii_lowercase().as_str() {
            "left" => Some(Button::Left),
            "right" => Some(Button::Right),
            "middle" => Some(Button::Middle),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Button::Left => "left",
            Button::Right => "right",
            Button::Middle => "middle",
        }
    }
}

/// Schedule of an automation created by the planner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutomationSchedule {
    /// Repeat every N seconds.
    Every { seconds: u32 },
    /// Every day at local `HH:MM`.
    Daily { time: String },
    /// Once at local `YYYY-MM-DD HH:MM`.
    Once { at: String },
}

/// Which on-screen overlay an `overlay` command controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayTargetName {
    All,
    Chip,
    Answer,
    Listening,
    Confirm,
}

impl OverlayTargetName {
    pub fn parse(word: &str) -> Option<Self> {
        match word.trim().to_ascii_lowercase().as_str() {
            "all" | "vse" | "vše" => Some(Self::All),
            "chip" => Some(Self::Chip),
            "answer" | "long" | "panel" | "odpoved" | "odpověď" => Some(Self::Answer),
            "listening" | "pill" | "poslouchani" | "poslouchání" => Some(Self::Listening),
            "confirm" | "confirmation" | "choice" | "question" => Some(Self::Confirm),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Chip => "chip",
            Self::Answer => "answer",
            Self::Listening => "listening",
            Self::Confirm => "confirm",
        }
    }
}

/// Live appearance change for one or more overlays.
#[derive(Debug, Clone, PartialEq)]
pub enum OverlayAction {
    /// Set the absolute scale multiplier (`0.6..=1.6` after sanitising).
    Scale(f32),
    /// Multiply the current scale by this factor.
    ScaleBy(f32),
    /// Set the normalised anchor centre (`x`, `y` in `0..=1`).
    Move(f32, f32),
    /// Shift the normalised anchor by `(dx, dy)`.
    Nudge(f32, f32),
    /// Set/clear the accent colour (`#rrggbb` or `default`).
    Color(String),
    /// Set the rendered opacity (`0.35..=1.0` after sanitising).
    Opacity(f32),
    Show,
    Hide,
    Reset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PointTarget {
    /// Guide marker on an accessibility element.
    Element(u32),
    /// Guide marker at screenshot pixels.
    Coords { x: i32, y: i32 },
    /// Optional pointer lane: "Click the Apply button".
    PointerLane(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Move {
        x: i32,
        y: i32,
    },
    Click {
        x: i32,
        y: i32,
        button: Button,
        count: u32,
    },
    DoubleClick {
        x: i32,
        y: i32,
    },
    Drag {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
    },
    Scroll {
        x: i32,
        y: i32,
        dx: i32,
        dy: i32,
    },
    Type {
        text: String,
        target: Option<u32>,
    },
    Press {
        keys: String,
    },
    PressElement {
        index: u32,
    },
    Focus {
        index: u32,
    },
    Hold {
        key: String,
    },
    Release {
        key: String,
    },
    HoldMouse {
        button: Button,
    },
    ReleaseMouse {
        button: Button,
    },
    Wait {
        ms: u64,
    },
    Inspect {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    },
    Open {
        target: String,
    },
    Say {
        text: String,
    },
    /// Longer structured answer for the large rectangular answer panel.
    Answer {
        text: String,
    },
    /// Ask the user a structured question with 2..=6 options (A, B, C, …);
    /// the user can click an option or dictate a custom answer.
    Ask {
        question: String,
        options: Vec<String>,
    },
    /// Change an overlay's position, size, colour, opacity or visibility live.
    Overlay {
        target: OverlayTargetName,
        action: OverlayAction,
    },
    /// Manage one-click app-integration MCP servers (install/remove/list).
    Mcp {
        action: String,
        id: Option<String>,
    },
    Done {
        summary: String,
    },
    TaskAdd {
        text: String,
    },
    TaskActivate {
        id: String,
    },
    TaskDone {
        id: String,
    },
    Note {
        text: String,
    },
    /// Save/update a structured durable knowledge item in the local knowledge
    /// database: category, optional title, text and comma-separated tags.
    Remember {
        category: String,
        title: String,
        text: String,
        tags: Vec<String>,
    },
    /// Remove a durable knowledge item by its numeric ID.
    Forget {
        id: u32,
    },
    /// Create a scheduled/recurring automation in Pilot.
    AutomationAdd {
        instruction: String,
        schedule: AutomationSchedule,
    },
    AutomationPause {
        id: u32,
    },
    AutomationResume {
        id: u32,
    },
    AutomationRemove {
        id: u32,
    },
    Point {
        target: PointTarget,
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
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    },
    Clear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    /// Changes the desktop (mouse, keyboard, focus, opening things).
    Act,
    /// Draws attention in Guide mode; never clicks or types.
    Ink,
    /// Text for the on-screen chip.
    Speech,
    /// Task list, notes, inspect, wait: no desktop side effects.
    Control,
}

impl Command {
    pub fn kind(&self) -> CommandKind {
        match self {
            Command::Move { .. }
            | Command::Click { .. }
            | Command::DoubleClick { .. }
            | Command::Drag { .. }
            | Command::Scroll { .. }
            | Command::Type { .. }
            | Command::Press { .. }
            | Command::PressElement { .. }
            | Command::Focus { .. }
            | Command::Hold { .. }
            | Command::Release { .. }
            | Command::HoldMouse { .. }
            | Command::ReleaseMouse { .. }
            | Command::Open { .. } => CommandKind::Act,
            Command::Point { .. }
            | Command::Circle { .. }
            | Command::Arrow { .. }
            | Command::Highlight { .. }
            | Command::Clear => CommandKind::Ink,
            Command::Say { .. } | Command::Answer { .. } | Command::Done { .. } => {
                CommandKind::Speech
            }
            Command::Wait { .. }
            | Command::Inspect { .. }
            | Command::Ask { .. }
            | Command::Overlay { .. }
            | Command::Mcp { .. }
            | Command::TaskAdd { .. }
            | Command::TaskActivate { .. }
            | Command::TaskDone { .. }
            | Command::Note { .. }
            | Command::Remember { .. }
            | Command::Forget { .. }
            | Command::AutomationAdd { .. }
            | Command::AutomationPause { .. }
            | Command::AutomationResume { .. }
            | Command::AutomationRemove { .. } => CommandKind::Control,
        }
    }

    pub fn is_acting(&self) -> bool {
        self.kind() == CommandKind::Act
    }

    pub fn is_ink(&self) -> bool {
        self.kind() == CommandKind::Ink
    }

    /// Accessibility element the command targets, if any.
    pub fn element_index(&self) -> Option<u32> {
        match self {
            Command::Type {
                target: Some(index),
                ..
            } => Some(*index),
            Command::PressElement { index } | Command::Focus { index } => Some(*index),
            Command::Point {
                target: PointTarget::Element(index),
                ..
            } => Some(*index),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LineError {
    #[error("prázdný příkaz")]
    Empty,
    #[error("neznámý příkaz: {0}")]
    UnknownCommand(String),
    #[error("chybí argument: {0}")]
    MissingArgument(&'static str),
    #[error("očekávám číslo: {0}")]
    ExpectedNumber(String),
    #[error("očekávám text v uvozovkách: {0}")]
    ExpectedString(&'static str),
    #[error("neuzavřený řetězec")]
    UnterminatedString,
    #[error("neočekávaný text na konci řádku: {0}")]
    UnexpectedTrailing(String),
    #[error("neplatná hodnota: {0}")]
    Invalid(String),
}

/// Parse one command line (no newlines).
pub fn parse_line(line: &str) -> Result<Command, LineError> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Err(LineError::Empty);
    }
    let (keyword, rest) = match trimmed.find(char::is_whitespace) {
        Some(index) => (&trimmed[..index], &trimmed[index..]),
        None => (trimmed, ""),
    };
    let mut p = Parser::new(rest);

    match keyword.to_ascii_lowercase().as_str() {
        "move" => {
            let x = p.int("x")?;
            let y = p.int("y")?;
            p.finish()?;
            Ok(Command::Move { x, y })
        }
        "click" => {
            let x = p.int("x")?;
            let y = p.int("y")?;
            let mut button = Button::Left;
            let mut count = 1u32;
            while !p.at_end() {
                let word = p.word("tlačítko nebo xN")?;
                if let Some(parsed) = Button::parse(word) {
                    button = parsed;
                } else if let Some(rest) = word.strip_prefix('x').or_else(|| word.strip_prefix('X'))
                {
                    let n: u32 = rest
                        .parse()
                        .map_err(|_| LineError::Invalid(format!("počet kliknutí {word:?}")))?;
                    if n == 0 || n > 20 {
                        return Err(LineError::Invalid(format!("počet kliknutí {n}")));
                    }
                    count = n;
                } else {
                    return Err(LineError::Invalid(format!("tlačítko {word:?}")));
                }
            }
            Ok(Command::Click {
                x,
                y,
                button,
                count,
            })
        }
        "double" => {
            let x = p.int("x")?;
            let y = p.int("y")?;
            p.finish()?;
            Ok(Command::DoubleClick { x, y })
        }
        "drag" => {
            let x1 = p.int("x1")?;
            let y1 = p.int("y1")?;
            let x2 = p.int("x2")?;
            let y2 = p.int("y2")?;
            p.finish()?;
            Ok(Command::Drag { x1, y1, x2, y2 })
        }
        "scroll" => {
            let x = p.int("x")?;
            let y = p.int("y")?;
            let dx = p.int("dx")?;
            let dy = p.int("dy")?;
            p.finish()?;
            if !(-120..=120).contains(&dx) || !(-120..=120).contains(&dy) {
                return Err(LineError::Invalid(format!(
                    "scroll dx/dy mimo rozsah -120..=120 (dx={dx}, dy={dy})"
                )));
            }
            Ok(Command::Scroll { x, y, dx, dy })
        }
        "type" => {
            let mut target = None;
            if p.peek() == Some('#') {
                let word = p.word("číslo prvku")?;
                target = Some(parse_element(word)?);
            }
            let text = p.quoted()?;
            p.finish()?;
            Ok(Command::Type { text, target })
        }
        "press" => {
            let word = p.word("klávesa nebo #N")?;
            p.finish()?;
            if word.starts_with('#') {
                Ok(Command::PressElement {
                    index: parse_element(word)?,
                })
            } else {
                Ok(Command::Press {
                    keys: word.to_string(),
                })
            }
        }
        "focus" => {
            let word = p.word("#N")?;
            p.finish()?;
            Ok(Command::Focus {
                index: parse_element(word)?,
            })
        }
        "hold" => {
            let first = p.word("klávesa nebo mouse")?;
            if first.eq_ignore_ascii_case("mouse") {
                let button = if p.at_end() {
                    Button::Left
                } else {
                    let word = p.word("tlačítko")?;
                    Button::parse(word)
                        .ok_or_else(|| LineError::Invalid(format!("tlačítko {word:?}")))?
                };
                p.finish()?;
                Ok(Command::HoldMouse { button })
            } else {
                p.finish()?;
                Ok(Command::Hold {
                    key: first.to_string(),
                })
            }
        }
        "release" => {
            let first = p.word("klávesa nebo mouse")?;
            if first.eq_ignore_ascii_case("mouse") {
                let button = if p.at_end() {
                    Button::Left
                } else {
                    let word = p.word("tlačítko")?;
                    Button::parse(word)
                        .ok_or_else(|| LineError::Invalid(format!("tlačítko {word:?}")))?
                };
                p.finish()?;
                Ok(Command::ReleaseMouse { button })
            } else {
                p.finish()?;
                Ok(Command::Release {
                    key: first.to_string(),
                })
            }
        }
        "wait" => {
            let word = p.word("milisekundy")?;
            p.finish()?;
            let ms: u64 = word
                .parse()
                .map_err(|_| LineError::ExpectedNumber(word.to_string()))?;
            if ms > 120_000 {
                return Err(LineError::Invalid("wait přes 120 s".into()));
            }
            Ok(Command::Wait { ms })
        }
        "inspect" => {
            let x = p.int("x")?;
            let y = p.int("y")?;
            let w = p.int("w")?;
            let h = p.int("h")?;
            p.finish()?;
            Ok(Command::Inspect { x, y, w, h })
        }
        "open" => {
            let target = p.quoted()?;
            p.finish()?;
            if target.trim().is_empty() {
                return Err(LineError::Invalid("open potřebuje název".into()));
            }
            Ok(Command::Open { target })
        }
        "say" => {
            let text = p.quoted()?;
            p.finish()?;
            Ok(Command::Say { text })
        }
        "answer" | "reply" => {
            let text = p.quoted()?;
            p.finish()?;
            if text.trim().is_empty() {
                return Err(LineError::Invalid("answer potřebuje text".into()));
            }
            Ok(Command::Answer { text })
        }
        "ask" => {
            let question = p.quoted()?;
            if question.trim().is_empty() {
                return Err(LineError::Invalid("ask potřebuje otázku".into()));
            }
            let mut options = Vec::new();
            while !p.at_end() {
                if options.len() == 6 {
                    return Err(LineError::Invalid(
                        "ask bere nejvýš 6 možností (A–F)".into(),
                    ));
                }
                let option = p.quoted()?;
                if option.trim().is_empty() {
                    return Err(LineError::Invalid("ask nemůže mít prázdnou možnost".into()));
                }
                options.push(option.trim().to_string());
            }
            p.finish()?;
            if options.len() < 2 {
                return Err(LineError::Invalid(
                    "ask potřebuje aspoň 2 možnosti (např. ask \"Otázka?\" \"Ano\" \"Ne\")".into(),
                ));
            }
            Ok(Command::Ask { question, options })
        }
        "overlay" => {
            let target_word = p.word("overlay cíl (all|chip|answer|listening|confirm)")?;
            let target = OverlayTargetName::parse(target_word)
                .ok_or_else(|| LineError::Invalid(format!("neznámý overlay cíl {target_word:?}")))?;
            let action_word = p
                .word("overlay akce (scale|scaleby|move|nudge|color|opacity|show|hide|reset)")?
                .to_ascii_lowercase();
            let action = match action_word.as_str() {
                "scale" => {
                    let factor = p.float("scale")?;
                    if !(0.05..=10.0).contains(&factor) {
                        return Err(LineError::Invalid("overlay scale mimo rozsah".into()));
                    }
                    OverlayAction::Scale(factor)
                }
                "scaleby" | "zoom" => {
                    let factor = p.float("scaleby")?;
                    if !(0.1..=10.0).contains(&factor) {
                        return Err(LineError::Invalid("overlay scaleby mimo rozsah".into()));
                    }
                    OverlayAction::ScaleBy(factor)
                }
                "move" => {
                    let x = p.float("x")?;
                    let y = p.float("y")?;
                    OverlayAction::Move(x, y)
                }
                "nudge" => {
                    let dx = p.float("dx")?;
                    let dy = p.float("dy")?;
                    OverlayAction::Nudge(dx, dy)
                }
                "color" | "colour" => {
                    let color = p.word("barva (#rrggbb|default)")?.to_string();
                    OverlayAction::Color(color)
                }
                "opacity" => {
                    let value = p.float("opacity")?;
                    if !(0.0..=1.0).contains(&value) {
                        return Err(LineError::Invalid("overlay opacity mimo 0..=1".into()));
                    }
                    OverlayAction::Opacity(value)
                }
                "show" => OverlayAction::Show,
                "hide" => OverlayAction::Hide,
                "reset" => OverlayAction::Reset,
                other => {
                    return Err(LineError::Invalid(format!("overlay akce {other:?}")));
                }
            };
            p.finish()?;
            Ok(Command::Overlay { target, action })
        }
        "mcp" => {
            let action = p.word("install|remove|list")?.to_ascii_lowercase();
            match action.as_str() {
                "list" => {
                    p.finish()?;
                    Ok(Command::Mcp {
                        action,
                        id: None,
                    })
                }
                "install" | "remove" => {
                    let raw = p.word("ID integrace")?;
                    p.finish()?;
                    let id = raw.trim().to_ascii_lowercase();
                    if id.is_empty()
                        || id.len() > 48
                        || !id
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                    {
                        return Err(LineError::Invalid(format!(
                            "neplatné ID MCP integrace {raw:?}"
                        )));
                    }
                    Ok(Command::Mcp {
                        action,
                        id: Some(id),
                    })
                }
                other => Err(LineError::Invalid(format!("mcp {other}"))),
            }
        }
        "done" => {
            let summary = p.quoted()?;
            p.finish()?;
            Ok(Command::Done { summary })
        }
        "note" => {
            let text = p.quoted()?;
            p.finish()?;
            Ok(Command::Note { text })
        }
        "remember" => {
            let mut args: Vec<String> = Vec::new();
            while !p.at_end() {
                if args.len() == 4 {
                    return Err(LineError::Invalid(
                        "remember bere nejvýš 4 řetězce (kategorie, titulek, text, tagy)".into(),
                    ));
                }
                args.push(p.quoted()?);
            }
            p.finish()?;
            if args.is_empty() {
                return Err(LineError::Invalid("remember potřebuje text".into()));
            }
            let (category, title, text, tags) = match args.len() {
                1 => (String::new(), String::new(), args[0].clone(), String::new()),
                2 => (args[0].clone(), String::new(), args[1].clone(), String::new()),
                3 => (args[0].clone(), args[1].clone(), args[2].clone(), String::new()),
                _ => (
                    args[0].clone(),
                    args[1].clone(),
                    args[2].clone(),
                    args[3].clone(),
                ),
            };
            if text.trim().is_empty() {
                return Err(LineError::Invalid("remember potřebuje text".into()));
            }
            let tags = tags
                .split(',')
                .map(str::trim)
                .filter(|tag| !tag.is_empty())
                .map(str::to_string)
                .collect();
            Ok(Command::Remember {
                category: category.trim().to_string(),
                title: title.trim().to_string(),
                text,
                tags,
            })
        }
        "forget" => {
            let word = p.word("ID")?;
            p.finish()?;
            let id: u32 = word
                .parse()
                .map_err(|_| LineError::ExpectedNumber(word.to_string()))?;
            if id == 0 {
                return Err(LineError::Invalid("ID znalosti musí být kladné".into()));
            }
            Ok(Command::Forget { id })
        }
        "automation" => {
            let action = p.word("add|pause|resume|remove")?.to_ascii_lowercase();
            match action.as_str() {
                "add" => {
                    let instruction = p.quoted()?;
                    if instruction.trim().is_empty() {
                        return Err(LineError::Invalid(
                            "automation add potřebuje zadání úkolu".into(),
                        ));
                    }
                    let kind = p.word("every|daily|once")?.to_ascii_lowercase();
                    let schedule = match kind.as_str() {
                        "every" => {
                            let amount = p.int("počet")?;
                            if amount <= 0 {
                                return Err(LineError::Invalid(
                                    "interval musí být kladný".into(),
                                ));
                            }
                            let unit = p.word("seconds|minutes|hours")?.to_ascii_lowercase();
                            let multiplier: u32 = match unit.as_str() {
                                "seconds" | "second" => 1,
                                "minutes" | "minute" => 60,
                                "hours" | "hour" => 3600,
                                other => {
                                    return Err(LineError::Invalid(format!(
                                        "neznámá jednotka intervalu: {other}"
                                    )))
                                }
                            };
                            let seconds = (amount as u32)
                                .checked_mul(multiplier)
                                .ok_or_else(|| LineError::Invalid("interval je příliš dlouhý".into()))?;
                            AutomationSchedule::Every { seconds }
                        }
                        "daily" => {
                            let time = p.word("HH:MM")?.to_string();
                            AutomationSchedule::Daily { time }
                        }
                        "once" => {
                            let at = p.quoted()?;
                            AutomationSchedule::Once { at }
                        }
                        other => {
                            return Err(LineError::Invalid(format!(
                                "neznámý typ plánu: {other}"
                            )))
                        }
                    };
                    p.finish()?;
                    Ok(Command::AutomationAdd {
                        instruction,
                        schedule,
                    })
                }
                "pause" | "resume" | "remove" => {
                    let word = p.word("ID")?;
                    p.finish()?;
                    let id: u32 = word
                        .parse()
                        .map_err(|_| LineError::ExpectedNumber(word.to_string()))?;
                    if id == 0 {
                        return Err(LineError::Invalid("ID automatizace musí být kladné".into()));
                    }
                    Ok(match action.as_str() {
                        "pause" => Command::AutomationPause { id },
                        "resume" => Command::AutomationResume { id },
                        _ => Command::AutomationRemove { id },
                    })
                }
                other => Err(LineError::Invalid(format!("automation {other}"))),
            }
        }
        "task" => {
            let action = p.word("add|activate|done")?;
            match action.to_ascii_lowercase().as_str() {
                "add" => {
                    let text = p.quoted()?;
                    p.finish()?;
                    if text.trim().is_empty() {
                        return Err(LineError::Invalid("task add potřebuje text".into()));
                    }
                    Ok(Command::TaskAdd { text })
                }
                "activate" => {
                    let id = p.word("ID")?.to_string();
                    p.finish()?;
                    Ok(Command::TaskActivate { id })
                }
                "done" => {
                    let id = p.word("ID")?.to_string();
                    p.finish()?;
                    Ok(Command::TaskDone { id })
                }
                other => Err(LineError::Invalid(format!("task {other}"))),
            }
        }
        "point" => {
            if p.at_end() {
                return Err(LineError::MissingArgument("cíl bodu"));
            }
            if p.peek() == Some('"') {
                let lane = p.quoted()?;
                p.finish()?;
                return Ok(Command::Point {
                    target: PointTarget::PointerLane(lane),
                    label: None,
                });
            }
            let target = if p.peek() == Some('#') {
                let word = p.word("#N")?;
                PointTarget::Element(parse_element(word)?)
            } else {
                let x = p.int("x")?;
                let y = p.int("y")?;
                PointTarget::Coords { x, y }
            };
            let label = if p.at_end() { None } else { Some(p.quoted()?) };
            p.finish()?;
            Ok(Command::Point { target, label })
        }
        "circle" => {
            let x = p.int("x")?;
            let y = p.int("y")?;
            let r = p.int("r")?;
            p.finish()?;
            if r <= 0 {
                return Err(LineError::Invalid("poloměr musí být kladný".into()));
            }
            Ok(Command::Circle { x, y, r })
        }
        "arrow" => {
            let x1 = p.int("x1")?;
            let y1 = p.int("y1")?;
            let x2 = p.int("x2")?;
            let y2 = p.int("y2")?;
            p.finish()?;
            Ok(Command::Arrow { x1, y1, x2, y2 })
        }
        "highlight" => {
            let x = p.int("x")?;
            let y = p.int("y")?;
            let w = p.int("w")?;
            let h = p.int("h")?;
            p.finish()?;
            Ok(Command::Highlight { x, y, w, h })
        }
        "clear" => {
            p.finish()?;
            Ok(Command::Clear)
        }
        other => Err(LineError::UnknownCommand(other.to_string())),
    }
}

/// Parse a whole plan script. Blank lines and markdown code fences are skipped.
pub fn parse_lines(text: &str) -> Result<Vec<Command>, LineError> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("```") {
            continue;
        }
        out.push(parse_line(trimmed)?);
    }
    Ok(out)
}

fn parse_element(word: &str) -> Result<u32, LineError> {
    let rest = word
        .strip_prefix('#')
        .ok_or_else(|| LineError::Invalid(format!("očekávám #N, dostal jsem {word:?}")))?;
    let index: u32 = rest
        .parse()
        .map_err(|_| LineError::ExpectedNumber(word.to_string()))?;
    if index == 0 {
        return Err(LineError::Invalid("prvky se číslují od 1".into()));
    }
    Ok(index)
}

struct Parser<'a> {
    s: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(s: &'a str) -> Self {
        Self { s, pos: 0 }
    }

    fn skip_ws(&mut self) {
        while let Some(byte) = self.s.as_bytes().get(self.pos) {
            if byte.is_ascii_whitespace() {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn at_end(&mut self) -> bool {
        self.skip_ws();
        self.pos >= self.s.len()
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_ws();
        self.s[self.pos..].chars().next()
    }

    fn word(&mut self, what: &'static str) -> Result<&'a str, LineError> {
        self.skip_ws();
        if self.pos >= self.s.len() {
            return Err(LineError::MissingArgument(what));
        }
        let start = self.pos;
        while let Some(byte) = self.s.as_bytes().get(self.pos) {
            if byte.is_ascii_whitespace() {
                break;
            }
            self.pos += 1;
        }
        Ok(&self.s[start..self.pos])
    }

    fn int(&mut self, what: &'static str) -> Result<i32, LineError> {
        let word = self.word(what)?;
        word.parse::<i32>()
            .map_err(|_| LineError::ExpectedNumber(word.to_string()))
    }

    fn float(&mut self, what: &'static str) -> Result<f32, LineError> {
        let word = self.word(what)?;
        let value = word
            .parse::<f32>()
            .map_err(|_| LineError::ExpectedNumber(word.to_string()))?;
        if !value.is_finite() {
            return Err(LineError::ExpectedNumber(word.to_string()));
        }
        Ok(value)
    }

    fn quoted(&mut self) -> Result<String, LineError> {
        self.skip_ws();
        if self.s.as_bytes().get(self.pos) != Some(&b'"') {
            return Err(LineError::ExpectedString("text v uvozovkách"));
        }
        self.pos += 1;
        let mut out = String::new();
        let mut chars = self.s[self.pos..].char_indices();
        while let Some((offset, ch)) = chars.next() {
            match ch {
                '"' => {
                    self.pos += offset + 1;
                    return Ok(out);
                }
                '\\' => {
                    let Some((_, escaped)) = chars.next() else {
                        return Err(LineError::UnterminatedString);
                    };
                    match escaped {
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        'r' => out.push('\r'),
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        other => {
                            out.push('\\');
                            out.push(other);
                        }
                    }
                }
                other => out.push(other),
            }
        }
        Err(LineError::UnterminatedString)
    }

    fn finish(&mut self) -> Result<(), LineError> {
        self.skip_ws();
        if self.pos < self.s.len() {
            return Err(LineError::UnexpectedTrailing(
                self.s[self.pos..].to_string(),
            ));
        }
        Ok(())
    }
}

impl fmt::Display for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Command::Move { x, y } => write!(f, "move {x} {y}"),
            Command::Click {
                x,
                y,
                button,
                count,
            } => {
                write!(f, "click {x} {y}")?;
                if *button != Button::Left {
                    write!(f, " {}", button.as_str())?;
                }
                if *count > 1 {
                    write!(f, " x{count}")?;
                }
                Ok(())
            }
            Command::DoubleClick { x, y } => write!(f, "double {x} {y}"),
            Command::Drag { x1, y1, x2, y2 } => write!(f, "drag {x1} {y1} {x2} {y2}"),
            Command::Scroll { x, y, dx, dy } => write!(f, "scroll {x} {y} {dx} {dy}"),
            Command::Type { text, target } => {
                write!(f, "type ")?;
                if let Some(index) = target {
                    write!(f, "#{index} ")?;
                }
                write!(f, "\"{}\"", escape(text))
            }
            Command::Press { keys } => write!(f, "press {keys}"),
            Command::PressElement { index } => write!(f, "press #{index}"),
            Command::Focus { index } => write!(f, "focus #{index}"),
            Command::Hold { key } => write!(f, "hold {key}"),
            Command::Release { key } => write!(f, "release {key}"),
            Command::HoldMouse { button } => write!(f, "hold mouse {}", button.as_str()),
            Command::ReleaseMouse { button } => write!(f, "release mouse {}", button.as_str()),
            Command::Wait { ms } => write!(f, "wait {ms}"),
            Command::Inspect { x, y, w, h } => write!(f, "inspect {x} {y} {w} {h}"),
            Command::Open { target } => write!(f, "open \"{}\"", escape(target)),
            Command::Say { text } => write!(f, "say \"{}\"", escape(text)),
            Command::Answer { text } => write!(f, "answer \"{}\"", escape(text)),
            Command::Ask { question, options } => {
                write!(f, "ask \"{}\"", escape(question))?;
                for option in options {
                    write!(f, " \"{}\"", escape(option))?;
                }
                Ok(())
            }
            Command::Overlay { target, action } => {
                write!(f, "overlay {}", target.as_str())?;
                match action {
                    OverlayAction::Scale(factor) => write!(f, " scale {factor}"),
                    OverlayAction::ScaleBy(factor) => write!(f, " scaleby {factor}"),
                    OverlayAction::Move(x, y) => write!(f, " move {x} {y}"),
                    OverlayAction::Nudge(dx, dy) => write!(f, " nudge {dx} {dy}"),
                    OverlayAction::Color(color) => write!(f, " color {color}"),
                    OverlayAction::Opacity(opacity) => write!(f, " opacity {opacity}"),
                    OverlayAction::Show => write!(f, " show"),
                    OverlayAction::Hide => write!(f, " hide"),
                    OverlayAction::Reset => write!(f, " reset"),
                }
            }
            Command::Mcp { action, id } => match id {
                Some(id) => write!(f, "mcp {action} {id}"),
                None => write!(f, "mcp {action}"),
            },
            Command::Done { summary } => write!(f, "done \"{}\"", escape(summary)),
            Command::TaskAdd { text } => write!(f, "task add \"{}\"", escape(text)),
            Command::TaskActivate { id } => write!(f, "task activate {id}"),
            Command::TaskDone { id } => write!(f, "task done {id}"),
            Command::Note { text } => write!(f, "note \"{}\"", escape(text)),
            Command::Remember {
                category,
                title,
                text,
                tags,
            } => {
                if category.is_empty() && title.is_empty() && tags.is_empty() {
                    write!(f, "remember \"{}\"", escape(text))
                } else if title.is_empty() && tags.is_empty() {
                    write!(f, "remember \"{}\" \"{}\"", escape(category), escape(text))
                } else if tags.is_empty() {
                    write!(
                        f,
                        "remember \"{}\" \"{}\" \"{}\"",
                        escape(category),
                        escape(title),
                        escape(text)
                    )
                } else {
                    write!(
                        f,
                        "remember \"{}\" \"{}\" \"{}\" \"{}\"",
                        escape(category),
                        escape(title),
                        escape(text),
                        escape(&tags.join(", "))
                    )
                }
            }
            Command::Forget { id } => write!(f, "forget {id}"),
            Command::AutomationAdd {
                instruction,
                schedule,
            } => {
                match schedule {
                    AutomationSchedule::Every { seconds } => write!(
                        f,
                        "automation add \"{}\" every {} seconds",
                        escape(instruction),
                        seconds
                    ),
                    AutomationSchedule::Daily { time } => write!(
                        f,
                        "automation add \"{}\" daily {}",
                        escape(instruction),
                        time
                    ),
                    AutomationSchedule::Once { at } => write!(
                        f,
                        "automation add \"{}\" once \"{}\"",
                        escape(instruction),
                        escape(at)
                    ),
                }
            }
            Command::AutomationPause { id } => write!(f, "automation pause {id}"),
            Command::AutomationResume { id } => write!(f, "automation resume {id}"),
            Command::AutomationRemove { id } => write!(f, "automation remove {id}"),
            Command::Point { target, label } => {
                match target {
                    PointTarget::PointerLane(text) => write!(f, "point \"{}\"", escape(text))?,
                    PointTarget::Element(index) => write!(f, "point #{index}")?,
                    PointTarget::Coords { x, y } => write!(f, "point {x} {y}")?,
                }
                if let Some(label) = label {
                    write!(f, " \"{}\"", escape(label))?;
                }
                Ok(())
            }
            Command::Circle { x, y, r } => write!(f, "circle {x} {y} {r}"),
            Command::Arrow { x1, y1, x2, y2 } => write!(f, "arrow {x1} {y1} {x2} {y2}"),
            Command::Highlight { x, y, w, h } => write!(f, "highlight {x} {y} {w} {h}"),
            Command::Clear => write!(f, "clear"),
        }
    }
}

fn escape(text: &str) -> String {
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

    fn line(s: &str) -> Command {
        parse_line(s).unwrap_or_else(|e| panic!("{s:?}: {e}"))
    }

    #[test]
    fn pointer_commands() {
        assert_eq!(line("move 10 20"), Command::Move { x: 10, y: 20 });
        assert_eq!(
            line("click 100 200"),
            Command::Click {
                x: 100,
                y: 200,
                button: Button::Left,
                count: 1
            }
        );
        assert_eq!(
            line("click 100 200 right x3"),
            Command::Click {
                x: 100,
                y: 200,
                button: Button::Right,
                count: 3
            }
        );
        assert_eq!(line("double 5 6"), Command::DoubleClick { x: 5, y: 6 });
        assert_eq!(
            line("drag 1 2 3 4"),
            Command::Drag {
                x1: 1,
                y1: 2,
                x2: 3,
                y2: 4
            }
        );
        assert_eq!(
            line("scroll 960 540 0 -5"),
            Command::Scroll {
                x: 960,
                y: 540,
                dx: 0,
                dy: -5
            }
        );
    }

    #[test]
    fn answer_ask_and_overlay_commands_parse_and_display() {
        assert_eq!(
            line("answer \"První věta.\\n\\nDruhý odstavec.\""),
            Command::Answer {
                text: "První věta.\n\nDruhý odstavec.".into()
            }
        );
        assert_eq!(
            line("ask \"Kam to mám uložit?\" \"Dokumenty\" \"Plocha\" \"Jinam\""),
            Command::Ask {
                question: "Kam to mám uložit?".into(),
                options: vec!["Dokumenty".into(), "Plocha".into(), "Jinam".into()]
            }
        );
        assert_eq!(
            line("overlay answer scale 1.2"),
            Command::Overlay {
                target: OverlayTargetName::Answer,
                action: OverlayAction::Scale(1.2)
            }
        );
        assert_eq!(
            line("overlay chip move 0.25 0.4"),
            Command::Overlay {
                target: OverlayTargetName::Chip,
                action: OverlayAction::Move(0.25, 0.4)
            }
        );
        assert_eq!(
            line("overlay answer color #ff8800"),
            Command::Overlay {
                target: OverlayTargetName::Answer,
                action: OverlayAction::Color("#ff8800".into())
            }
        );
        assert_eq!(
            line("overlay listening hide"),
            Command::Overlay {
                target: OverlayTargetName::Listening,
                action: OverlayAction::Hide
            }
        );
        assert_eq!(
            line("overlay all reset").to_string(),
            "overlay all reset"
        );
        assert_eq!(
            line("mcp install blender"),
            Command::Mcp {
                action: "install".into(),
                id: Some("blender".into())
            }
        );
        assert_eq!(
            line("mcp list").to_string(),
            "mcp list"
        );
        assert!(parse_line("mcp install Bad/Id").is_err());
        assert!(parse_line("mcp frobnicate").is_err());
        assert_eq!(
            line("ask \"Pokračovat?\" \"Ano\" \"Ne\"").to_string(),
            "ask \"Pokračovat?\" \"Ano\" \"Ne\""
        );
        // Validation: ask needs 2..=6 options.
        for bad in [
            "ask \"Otázka?\"",
            "ask \"Otázka?\" \"Jen jedna\"",
            "ask \"Otázka?\" \"A\" \"B\" \"C\" \"D\" \"E\" \"F\" \"G\"",
            "ask \"\" \"A\" \"B\"",
            "answer \"\"",
            "overlay unknown scale 2",
            "overlay answer scale nan",
            "overlay answer opacity 2",
            "overlay answer move 0.5",
            "overlay answer wobble",
        ] {
            assert!(parse_line(bad).is_err(), "{bad:?} should fail");
        }
        assert_eq!(
            Command::Overlay {
                target: OverlayTargetName::Answer,
                action: OverlayAction::Show
            }
            .kind(),
            CommandKind::Control
        );
        assert_eq!(
            Command::Answer { text: "x".into() }.kind(),
            CommandKind::Speech
        );
    }

    #[test]
    fn scroll_amount_is_bounded() {
        for ok in ["scroll 1 2 0 0", "scroll 1 2 120 -120", "scroll 1 2 -120 120"] {
            assert!(parse_line(ok).is_ok(), "{ok}");
        }
        for bad in [
            "scroll 1 2 121 0",
            "scroll 1 2 0 -121",
            "scroll 1 2 1000 0",
            "scroll 1 2 0 2147483647",
        ] {
            assert!(
                matches!(parse_line(bad), Err(LineError::Invalid(_))),
                "{bad} should be rejected"
            );
        }
    }

    #[test]
    fn typing_plain_and_into_element() {
        assert_eq!(
            line("type \"ahoj světe\""),
            Command::Type {
                text: "ahoj světe".into(),
                target: None
            }
        );
        assert_eq!(
            line("type #7 \"text\""),
            Command::Type {
                text: "text".into(),
                target: Some(7)
            }
        );
        assert_eq!(
            line("type \"řekl \\\"ahoj\\\" a šel\""),
            Command::Type {
                text: "řekl \"ahoj\" a šel".into(),
                target: None
            }
        );
    }

    #[test]
    fn keys_and_mouse() {
        assert_eq!(
            line("press ctrl+shift+t"),
            Command::Press {
                keys: "ctrl+shift+t".into()
            }
        );
        assert_eq!(line("press #12"), Command::PressElement { index: 12 });
        assert_eq!(line("focus #3"), Command::Focus { index: 3 });
        assert_eq!(
            line("hold control"),
            Command::Hold {
                key: "control".into()
            }
        );
        assert_eq!(
            line("release control"),
            Command::Release {
                key: "control".into()
            }
        );
        assert_eq!(
            line("hold mouse right"),
            Command::HoldMouse {
                button: Button::Right
            }
        );
        assert_eq!(
            line("release mouse"),
            Command::ReleaseMouse {
                button: Button::Left
            }
        );
        assert_eq!(line("wait 250"), Command::Wait { ms: 250 });
    }

    #[test]
    fn speech_tasks_and_open() {
        assert_eq!(
            line("say \"Hotovo.\""),
            Command::Say {
                text: "Hotovo.".into()
            }
        );
        assert_eq!(
            line("done \"Našel jsem to.\""),
            Command::Done {
                summary: "Našel jsem to.".into()
            }
        );
        assert_eq!(
            line("task add \"koupit mléko\""),
            Command::TaskAdd {
                text: "koupit mléko".into()
            }
        );
        assert_eq!(
            line("task activate 3"),
            Command::TaskActivate { id: "3".into() }
        );
        assert_eq!(line("task done 3"), Command::TaskDone { id: "3".into() });
        assert_eq!(
            line("note \"bez soli\""),
            Command::Note {
                text: "bez soli".into()
            }
        );
        assert_eq!(
            line("remember \"apps/messenger\" \"Existující tab\" \"Používej facebook.com/messages\" \"messenger, chat\""),
            Command::Remember {
                category: "apps/messenger".into(),
                title: "Existující tab".into(),
                text: "Používej facebook.com/messages".into(),
                tags: vec!["messenger".into(), "chat".into()]
            }
        );
        assert_eq!(
            line("remember \"Messenger\" \"Používej existující tab facebook.com/messages\""),
            Command::Remember {
                category: "Messenger".into(),
                title: String::new(),
                text: "Používej existující tab facebook.com/messages".into(),
                tags: Vec::new()
            }
        );
        assert_eq!(
            line("remember \"Uživatel se jmenuje Erik\""),
            Command::Remember {
                category: String::new(),
                title: String::new(),
                text: "Uživatel se jmenuje Erik".into(),
                tags: Vec::new()
            }
        );
        assert_eq!(line("forget 4"), Command::Forget { id: 4 });
        assert_eq!(
            line("remember \"Messenger\" \"Používej existující tab\"").to_string(),
            "remember \"Messenger\" \"Používej existující tab\""
        );
        assert!(parse_line("remember \"\"").is_err());
        assert!(parse_line("remember \"a\" \"b\" \"c\" \"d\" \"e\"").is_err());
        assert!(parse_line("forget 0").is_err());
        assert!(parse_line("forget abc").is_err());

        assert_eq!(
            line("automation add \"Zkontroluj zprávy\" every 5 minutes"),
            Command::AutomationAdd {
                instruction: "Zkontroluj zprávy".into(),
                schedule: AutomationSchedule::Every { seconds: 300 }
            }
        );
        assert_eq!(
            line("automation add \"Ranní kontrola\" daily 08:30"),
            Command::AutomationAdd {
                instruction: "Ranní kontrola".into(),
                schedule: AutomationSchedule::Daily { time: "08:30".into() }
            }
        );
        assert_eq!(
            line("automation add \"Připomeň schůzku\" once \"2026-12-19 09:00\""),
            Command::AutomationAdd {
                instruction: "Připomeň schůzku".into(),
                schedule: AutomationSchedule::Once { at: "2026-12-19 09:00".into() }
            }
        );
        assert_eq!(line("automation pause 3"), Command::AutomationPause { id: 3 });
        assert_eq!(line("automation resume 3"), Command::AutomationResume { id: 3 });
        assert_eq!(line("automation remove 3"), Command::AutomationRemove { id: 3 });
        assert!(parse_line("automation add \"x\" every 0 minutes").is_err());
        assert!(parse_line("automation add \"x\" every 5 weeks").is_err());
        assert!(parse_line("automation remove 0").is_err());
        assert!(parse_line("automation add \"\" every 5 minutes").is_err());
        assert_eq!(
            line("open \"notepad\""),
            Command::Open {
                target: "notepad".into()
            }
        );
    }

    #[test]
    fn guide_ink_and_point() {
        assert_eq!(
            line("point 100 200 \"Tady\""),
            Command::Point {
                target: PointTarget::Coords { x: 100, y: 200 },
                label: Some("Tady".into())
            }
        );
        assert_eq!(
            line("point #4"),
            Command::Point {
                target: PointTarget::Element(4),
                label: None
            }
        );
        assert_eq!(
            line("point \"Click the Apply button\""),
            Command::Point {
                target: PointTarget::PointerLane("Click the Apply button".into()),
                label: None
            }
        );
        assert_eq!(
            line("circle 10 20 30"),
            Command::Circle {
                x: 10,
                y: 20,
                r: 30
            }
        );
        assert_eq!(
            line("arrow 1 2 3 4"),
            Command::Arrow {
                x1: 1,
                y1: 2,
                x2: 3,
                y2: 4
            }
        );
        assert_eq!(
            line("highlight 1 2 30 40"),
            Command::Highlight {
                x: 1,
                y: 2,
                w: 30,
                h: 40
            }
        );
        assert_eq!(line("clear"), Command::Clear);
    }

    #[test]
    fn errors_are_clear() {
        assert!(matches!(
            parse_line("click 1"),
            Err(LineError::MissingArgument(_))
        ));
        assert!(matches!(
            parse_line("say hello"),
            Err(LineError::ExpectedString(_))
        ));
        assert!(matches!(
            parse_line("say \"unterminated"),
            Err(LineError::UnterminatedString)
        ));
        assert!(matches!(parse_line("press #0"), Err(LineError::Invalid(_))));
        assert!(matches!(
            parse_line("fly 1 2"),
            Err(LineError::UnknownCommand(_))
        ));
        assert!(matches!(
            parse_line("wait -5"),
            Err(LineError::ExpectedNumber(_))
        ));
        assert!(matches!(
            parse_line("move 1 2 3"),
            Err(LineError::UnexpectedTrailing(_))
        ));
    }

    #[test]
    fn display_round_trips_every_command() {
        let lines = [
            "move 10 20",
            "click 100 200 right x3",
            "double 5 6",
            "drag 1 2 3 4",
            "scroll 960 540 0 -5",
            "type \"ahoj \\\"světe\\\"\"",
            "type #7 \"text\"",
            "press ctrl+shift+t",
            "press #12",
            "focus #3",
            "hold control",
            "release control",
            "hold mouse right",
            "release mouse left",
            "wait 250",
            "inspect 0 0 100 100",
            "open \"notepad\"",
            "say \"Hotovo.\"",
            "done \"Našel jsem to.\"",
            "task add \"koupit mléko\"",
            "task activate 3",
            "task done 3",
            "note \"bez soli\"",
            "point 100 200 \"Tady\"",
            "point #4",
            "point \"Click the Apply button\"",
            "circle 10 20 30",
            "arrow 1 2 3 4",
            "highlight 1 2 30 40",
            "clear",
        ];
        for text in lines {
            let cmd = line(text);
            assert_eq!(cmd.to_string(), text, "round trip for {text}");
            assert_eq!(parse_line(&cmd.to_string()).unwrap(), cmd);
        }
    }

    #[test]
    fn script_parser_skips_blank_lines_and_fences() {
        let script = "```\nsay \"Ahoj\"\n\npress #2\n```\ndone \"Hotovo\"\n";
        let parsed = parse_lines(script).unwrap();
        assert_eq!(
            parsed,
            vec![
                Command::Say {
                    text: "Ahoj".into()
                },
                Command::PressElement { index: 2 },
                Command::Done {
                    summary: "Hotovo".into()
                },
            ]
        );
    }

    #[test]
    fn kinds_are_classified() {
        assert!(line("click 1 2").is_acting());
        assert!(!line("click 1 2").is_acting() || line("click 1 2").kind() == CommandKind::Act);
        assert!(line("circle 1 2 3").is_ink());
        assert_eq!(line("say \"x\"").kind(), CommandKind::Speech);
        assert_eq!(line("done \"x\"").kind(), CommandKind::Speech);
        assert_eq!(line("wait 10").kind(), CommandKind::Control);
        assert_eq!(line("type #9 \"x\"").element_index(), Some(9));
        assert_eq!(line("focus #3").element_index(), Some(3));
        assert_eq!(line("point #4").element_index(), Some(4));
        assert_eq!(line("move 1 2").element_index(), None);
    }
}
