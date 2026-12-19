//! Wire protocol between the Pilot brain (`pilot serve`) and its clients.
//!
//! The brain and the native client are separate processes connected over a
//! loopback WebSocket, like Freefall's brain/client split. Every message is a
//! JSON object tagged with `"type"`.

use serde::{Deserialize, Serialize};

/// Protocol version. Bump on any breaking change to the wire format.
pub const PROTOCOL_VERSION: u32 = 1;

/// How the client is allowed to act.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// Plan and show what would happen; post nothing.
    #[default]
    DryRun,
    /// Act inside one bound app; the pointer never moves.
    Background,
    /// Explain, point and draw; never act.
    Guide,
    /// Use the real mouse and keyboard.
    Drive,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::DryRun => "dry-run",
            Mode::Background => "background",
            Mode::Guide => "guide",
            Mode::Drive => "drive",
        }
    }

    pub fn parse(value: &str) -> Option<Mode> {
        match value {
            "dry-run" => Some(Mode::DryRun),
            "background" => Some(Mode::Background),
            "guide" => Some(Mode::Guide),
            "drive" => Some(Mode::Drive),
            _ => None,
        }
    }
}

/// Operating system the client runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Platform {
    Windows,
    Macos,
    Linux,
    Fake,
}

/// Autonomy settings sent by the client with `session_create`.
///
/// Mirrors the persisted settings in `pilot-settings` without coupling the
/// protocol crate to it. Unknown fields in older/newer payloads are ignored
/// and missing fields fall back to the cautious defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutonomySettings {
    /// Autonomy level 0..=4; default 2 (Cautious).
    pub level: u8,
    /// Explicit opt-in allowing typing into password fields (level >= 3).
    pub allow_passwords: bool,
    /// Explicit opt-in allowing payments (level == 4).
    pub allow_payments: bool,
    /// Explicit opt-in allowing command-line/terminal programs and scripts
    /// without confirmation (level == 4).
    #[serde(default)]
    pub allow_terminal: bool,
    /// Send without confirmation; enabled by the level (>= 3).
    pub allow_send_without_confirm: bool,
}

impl Default for AutonomySettings {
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

impl AutonomySettings {
    /// Return a copy with the level clamped to the valid 0..=4 range.
    pub fn clamped(&self) -> Self {
        Self {
            level: self.level.min(4),
            ..self.clone()
        }
    }

    /// Kebab-case name of the effective autonomy level.
    pub fn level_name(&self) -> &'static str {
        match self.clamped().level {
            0 => "prepare",
            1 => "confirm-everything",
            2 => "cautious",
            3 => "independent",
            _ => "full",
        }
    }

    /// Whether Pilot may perform any desktop-changing action at all.
    pub fn allow_actions(&self) -> bool {
        self.clamped().level >= 1
    }

    /// Whether every action has to be confirmed first.
    pub fn confirm_all(&self) -> bool {
        self.clamped().level == 1
    }

    /// Whether destructive actions need confirmation (everything below Full).
    pub fn confirm_destructive(&self) -> bool {
        self.clamped().level != 4
    }

    /// Whether sending (forms/messages) may proceed without confirmation:
    /// always at Full (4), at Independent (3) only with the explicit opt-in.
    pub fn can_send_without_confirm(&self) -> bool {
        let clamped = self.clamped();
        clamped.level == 4 || (clamped.level >= 3 && clamped.allow_send_without_confirm)
    }

    /// Whether typing passwords is allowed (level >= 3 and explicit opt-in).
    pub fn can_use_passwords(&self) -> bool {
        let clamped = self.clamped();
        clamped.level >= 3 && clamped.allow_passwords
    }

    /// Whether payments are allowed (level == 4 and explicit opt-in).
    pub fn can_pay(&self) -> bool {
        let clamped = self.clamped();
        clamped.level == 4 && clamped.allow_payments
    }

    /// Whether terminal/shell/script launches are allowed without confirmation
    /// (level == 4 and explicit opt-in).
    pub fn can_use_terminal(&self) -> bool {
        let clamped = self.clamped();
        clamped.level == 4 && clamped.allow_terminal
    }
}

/// Bounding rectangle of an accessibility element in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElementRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl ElementRect {
    pub fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// True when `(px, py)` lies inside a non-empty rectangle.
    pub fn contains(&self, px: i32, py: i32) -> bool {
        if self.width <= 0 || self.height <= 0 {
            return false;
        }
        let px = i64::from(px);
        let py = i64::from(py);
        let left = i64::from(self.x);
        let top = i64::from(self.y);
        px >= left
            && px < left + i64::from(self.width)
            && py >= top
            && py < top + i64::from(self.height)
    }
}

/// One accessibility element the client can act on by number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElementInfo {
    pub index: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub is_password: bool,
    /// Optional bounding rectangle on screen; lets the gate judge raw
    /// coordinate clicks that land on a risky control.
    #[serde(default)]
    pub rect: Option<ElementRect>,
}

impl ElementInfo {
    pub fn new(index: u32, name: impl Into<String>) -> Self {
        Self {
            index,
            name: name.into(),
            role: String::new(),
            is_password: false,
            rect: None,
        }
    }

    pub fn with_rect(mut self, rect: ElementRect) -> Self {
        self.rect = Some(rect);
        self
    }
}

/// Original monitor region (in monitor pixels) shown enlarged in a frame
/// produced by `inspect`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameCrop {
    /// Left edge of the inspected region in the monitor frame.
    pub x: u32,
    /// Top edge of the inspected region in the monitor frame.
    pub y: u32,
    /// Region width in original monitor pixels.
    pub width: u32,
    /// Region height in original monitor pixels.
    pub height: u32,
}

/// One screenshot attached to a task (vision input).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameImage {
    /// 1-based monitor index (1 = primary monitor).
    pub monitor: u32,
    /// Total number of monitors on the client.
    pub monitors: u32,
    /// Image width in pixels (the coordinates used in commands). For an
    /// inspected crop this is the enlarged output width, not the monitor width.
    pub width: u32,
    /// Image height in pixels (enlarged output height for an inspected crop).
    pub height: u32,
    /// Image MIME type, e.g. `image/jpeg`.
    pub mime: String,
    /// Base64-encoded image bytes (standard alphabet, padded).
    pub data_base64: String,
    /// Present when this frame is an enlarged `inspect` crop. The full monitor
    /// frame stays first in the list; command coordinates always refer to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<FrameCrop>,
}

/// One user-written note attached to an application (per-app memory).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppNoteEntry {
    pub app: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionCreate {
    pub protocol: u32,
    pub client: String,
    pub platform: Platform,
    #[serde(default)]
    pub mode: Mode,
    /// Bound app for Background mode (executable name, e.g. `notepad`).
    #[serde(default)]
    pub private_app: Option<String>,
    /// Spoken language hint (ISO 639-1), e.g. `cs`.
    #[serde(default)]
    pub language: Option<String>,
    /// Autonomy level and explicit opt-ins; `None` means cautious defaults.
    #[serde(default)]
    pub autonomy: Option<AutonomySettings>,
    /// Per-app notes known to the client (persistent memory hints).
    #[serde(default)]
    pub app_notes: Vec<AppNoteEntry>,
    /// Application currently in the foreground, when known.
    #[serde(default)]
    pub active_app: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionCreated {
    pub session: String,
    pub protocol: u32,
    pub brain: String,
    #[serde(default)]
    pub provider: Option<String>,
    /// Services that will see the screen, text or audio (for consent UI).
    #[serde(default)]
    pub hosted_services: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandLine {
    pub id: String,
    pub line: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeechKind {
    /// A `say "..."` line from the plan.
    Say,
    /// Final summary from `done "..."`.
    Done,
    /// Plain chat reply.
    Reply,
    /// Longer structured answer shown in the large rectangular answer panel.
    Answer,
    /// Status notice shown by the client.
    Info,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Running,
    WaitingConfirmation,
    Done,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    Low,
    Medium,
    High,
}

/// Client -> brain messages.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientToBrain {
    SessionCreate(SessionCreate),
    UserText {
        session: String,
        text: String,
        /// Per-task foreground app override; `None` clears the session value.
        #[serde(default)]
        active_app: Option<String>,
        /// Per-task per-app notes; replaces the session list.
        #[serde(default)]
        app_notes: Vec<AppNoteEntry>,
        /// Per-task autonomy override; `None` keeps the session default.
        #[serde(default)]
        autonomy: Option<AutonomySettings>,
    },
    ConfirmationReply {
        session: String,
        confirm_id: String,
        approved: bool,
    },
    /// Answer to a `question_request` (clicked option or dictated/typed text).
    QuestionReply {
        session: String,
        question_id: String,
        #[serde(default)]
        answer: String,
    },
    /// Result of one command line dispatched in `Commands`; lets the brain
    /// observe the outcome and plan a follow-up turn.
    CommandResult {
        session: String,
        task_id: String,
        cmd_id: String,
        ok: bool,
        #[serde(default)]
        outcome: String,
    },
    /// Fresh accessibility element table; replaces the previous one.
    Elements {
        session: String,
        elements: Vec<ElementInfo>,
        /// True when the focused control is a password field.
        #[serde(default)]
        secure_focus: bool,
    },
    /// Screenshot(s) for vision planning; replaces the previous frames.
    Frames {
        session: String,
        frames: Vec<FrameImage>,
    },
    /// Additional speech captured while a task is running. The brain attaches
    /// it to the active task so the planner can treat it either as extra
    /// information or as an instruction to interrupt and do something else.
    UserFollowUp {
        session: String,
        #[serde(default)]
        text: String,
    },
    /// Stop the running task (Esc twice, Stop button).
    Stop {
        session: String,
    },
}

/// Brain -> client messages.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BrainToClient {
    SessionCreated(SessionCreated),
    /// Coarse session state for the client indicator (idle, thinking, acting).
    State {
        session: String,
        state: String,
    },
    /// Text for the on-screen chip. There is no spoken reply.
    Speech {
        session: String,
        text: String,
        kind: SpeechKind,
    },
    /// Command lines to run (each already passed through the safety gate).
    Commands {
        session: String,
        task_id: String,
        commands: Vec<CommandLine>,
    },
    ConfirmationRequest {
        session: String,
        confirm_id: String,
        summary: String,
        risk: RiskLevel,
        expires_in_ms: u64,
    },
    /// Structured question for the user. The client shows the question and
    /// options (labelled A, B, C, …) as a clickable card and also accepts a
    /// dictated custom answer, then replies with `QuestionReply`.
    QuestionRequest {
        session: String,
        question_id: String,
        question: String,
        options: Vec<String>,
    },
    TaskUpdate {
        session: String,
        task_id: String,
        status: TaskStatus,
        #[serde(default)]
        summary: String,
    },
    Log {
        session: String,
        level: String,
        message: String,
    },
    Error {
        session: String,
        code: String,
        message: String,
    },
}

impl BrainToClient {
    /// Session id this message belongs to, when it carries one.
    pub fn session(&self) -> Option<&str> {
        match self {
            BrainToClient::SessionCreated(s) => Some(&s.session),
            BrainToClient::State { session, .. }
            | BrainToClient::Speech { session, .. }
            | BrainToClient::Commands { session, .. }
            | BrainToClient::ConfirmationRequest { session, .. }
            | BrainToClient::QuestionRequest { session, .. }
            | BrainToClient::TaskUpdate { session, .. }
            | BrainToClient::Log { session, .. }
            | BrainToClient::Error { session, .. } => Some(session),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_round_trips_through_text() {
        for mode in [Mode::DryRun, Mode::Background, Mode::Guide, Mode::Drive] {
            assert_eq!(Mode::parse(mode.as_str()), Some(mode));
        }
        assert_eq!(Mode::parse("nonsense"), None);
    }

    #[test]
    fn client_messages_use_snake_case_tags() {
        let msg = ClientToBrain::UserText {
            session: "s1".into(),
            text: "ahoj".into(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        };
        let json = serde_json::to_value(&msg).unwrap();
        assert_eq!(json["type"], "user_text");

        let parsed: ClientToBrain = serde_json::from_value(json).unwrap();
        match parsed {
            ClientToBrain::UserText {
                session,
                text,
                active_app,
                app_notes,
                autonomy,
            } => {
                assert_eq!(session, "s1");
                assert_eq!(text, "ahoj");
                assert!(active_app.is_none());
                assert!(app_notes.is_empty());
                assert!(autonomy.is_none());
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn user_text_per_task_context_round_trips_and_defaults() {
        let legacy = serde_json::json!({
            "type": "user_text",
            "session": "s1",
            "text": "ahoj"
        });
        let parsed: ClientToBrain = serde_json::from_value(legacy).unwrap();
        match parsed {
            ClientToBrain::UserText {
                session,
                text,
                active_app,
                app_notes,
                autonomy,
            } => {
                assert_eq!(session, "s1");
                assert_eq!(text, "ahoj");
                assert!(active_app.is_none());
                assert!(app_notes.is_empty());
                assert!(autonomy.is_none());
            }
            other => panic!("unexpected: {other:?}"),
        }

        let notes = vec![AppNoteEntry {
            app: "notepad".into(),
            note: "Neposílat e-maily".into(),
        }];
        let expected_autonomy = AutonomySettings {
            level: 4,
            ..AutonomySettings::default()
        };
        let msg = ClientToBrain::UserText {
            session: "s1".into(),
            text: "uloz to".into(),
            active_app: Some("notepad".into()),
            app_notes: notes.clone(),
            autonomy: Some(expected_autonomy.clone()),
        };
        let json = serde_json::to_value(&msg).unwrap();
        assert_eq!(json["type"], "user_text");
        assert_eq!(json["active_app"], "notepad");
        assert_eq!(json["app_notes"][0]["app"], "notepad");
        assert_eq!(json["app_notes"][0]["note"], "Neposílat e-maily");
        assert_eq!(json["autonomy"]["level"], 4);
        let parsed: ClientToBrain = serde_json::from_value(json).unwrap();
        match parsed {
            ClientToBrain::UserText {
                active_app,
                app_notes,
                autonomy,
                ..
            } => {
                assert_eq!(active_app.as_deref(), Some("notepad"));
                assert_eq!(app_notes, notes);
                assert_eq!(autonomy, Some(expected_autonomy));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn frames_round_trip_with_snake_case_fields() {
        let frame = FrameImage {
            monitor: 1,
            monitors: 2,
            width: 1920,
            height: 1080,
            mime: "image/jpeg".into(),
            data_base64: "AAAA".into(),
            crop: None,
        };
        let msg = ClientToBrain::Frames {
            session: "s1".into(),
            frames: vec![frame.clone()],
        };
        let json = serde_json::to_value(&msg).unwrap();
        assert_eq!(json["type"], "frames");
        assert_eq!(json["session"], "s1");
        assert_eq!(json["frames"][0]["monitor"], 1);
        assert_eq!(json["frames"][0]["monitors"], 2);
        assert_eq!(json["frames"][0]["width"], 1920);
        assert_eq!(json["frames"][0]["height"], 1080);
        assert_eq!(json["frames"][0]["mime"], "image/jpeg");
        assert_eq!(json["frames"][0]["data_base64"], "AAAA");
        assert!(
            json["frames"][0].get("crop").is_none(),
            "plain frames omit crop: {json}"
        );

        let parsed: ClientToBrain = serde_json::from_value(json).unwrap();
        match parsed {
            ClientToBrain::Frames { session, frames } => {
                assert_eq!(session, "s1");
                assert_eq!(frames, vec![frame]);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn crop_frames_round_trip_and_legacy_frames_default_to_none() {
        let frame = FrameImage {
            monitor: 1,
            monitors: 3,
            width: 1035,
            height: 180,
            mime: "image/jpeg".into(),
            data_base64: "BBBB".into(),
            crop: Some(FrameCrop {
                x: 380,
                y: 860,
                width: 345,
                height: 60,
            }),
        };
        let msg = ClientToBrain::Frames {
            session: "s1".into(),
            frames: vec![frame.clone()],
        };
        let json = serde_json::to_value(&msg).unwrap();
        assert_eq!(json["frames"][0]["crop"]["x"], 380);
        assert_eq!(json["frames"][0]["crop"]["y"], 860);
        assert_eq!(json["frames"][0]["crop"]["width"], 345);
        assert_eq!(json["frames"][0]["crop"]["height"], 60);
        let parsed: ClientToBrain = serde_json::from_value(json).unwrap();
        match parsed {
            ClientToBrain::Frames { frames, .. } => assert_eq!(frames, vec![frame]),
            other => panic!("unexpected: {other:?}"),
        }

        // Older clients don't send `crop`; it must default to None.
        let legacy = serde_json::json!({
            "type": "frames",
            "session": "s1",
            "frames": [{
                "monitor": 1,
                "monitors": 1,
                "width": 1920,
                "height": 1080,
                "mime": "image/jpeg",
                "data_base64": "AAAA"
            }]
        });
        let parsed: ClientToBrain = serde_json::from_value(legacy).unwrap();
        match parsed {
            ClientToBrain::Frames { frames, .. } => assert_eq!(frames[0].crop, None),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn session_create_defaults_are_optional() {
        let json = serde_json::json!({
            "type": "session_create",
            "protocol": 1,
            "client": "pilot-cli/0.1.0",
            "platform": "windows"
        });
        let parsed: ClientToBrain = serde_json::from_value(json).unwrap();
        match parsed {
            ClientToBrain::SessionCreate(create) => {
                assert_eq!(create.mode, Mode::DryRun);
                assert!(create.private_app.is_none());
                assert!(create.language.is_none());
                assert!(create.autonomy.is_none());
                assert!(create.app_notes.is_empty());
                assert!(create.active_app.is_none());
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn autonomy_settings_defaults_and_clamp() {
        let default = AutonomySettings::default();
        assert_eq!(default.level, 2);
        assert!(!default.allow_passwords);
        assert!(!default.allow_payments);
        assert!(!default.allow_send_without_confirm);
        assert_eq!(default.level_name(), "cautious");
        assert_eq!(default.clamped(), default);

        let high = AutonomySettings {
            level: 99,
            ..Default::default()
        };
        assert_eq!(high.clamped().level, 4);
        assert_eq!(high.level_name(), "full");

        let names = [
            (0u8, "prepare"),
            (1, "confirm-everything"),
            (2, "cautious"),
            (3, "independent"),
            (4, "full"),
        ];
        for (level, name) in names {
            let settings = AutonomySettings {
                level,
                ..Default::default()
            };
            assert_eq!(settings.level_name(), name);
        }

        // Missing fields in JSON fall back to cautious defaults.
        let partial: AutonomySettings = serde_json::from_str(r#"{"level":3}"#).unwrap();
        assert_eq!(partial.level, 3);
        assert!(!partial.allow_passwords);
        assert!(!partial.allow_payments);
        assert!(!partial.allow_send_without_confirm);
        let empty: AutonomySettings = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, AutonomySettings::default());
    }

    #[test]
    fn autonomy_settings_effective_permissions_match_levels() {
        // level -> allow_actions, confirm_all, confirm_destructive, send_without_confirm
        let expected = [
            (0u8, false, false, true, false),
            (1, true, true, true, false),
            (2, true, false, true, false),
            (3, true, false, true, false),
            (4, true, false, false, true),
        ];
        for (level, allow_actions, confirm_all, confirm_destructive, send) in expected {
            let settings = AutonomySettings {
                level,
                ..Default::default()
            };
            assert_eq!(settings.allow_actions(), allow_actions, "level {level}");
            assert_eq!(settings.confirm_all(), confirm_all, "level {level}");
            assert_eq!(
                settings.confirm_destructive(),
                confirm_destructive,
                "level {level}"
            );
            assert_eq!(
                settings.can_send_without_confirm(),
                send,
                "level {level}"
            );
            assert!(!settings.can_use_passwords(), "level {level}");
            assert!(!settings.can_pay(), "level {level}");
            let without_flag = AutonomySettings {
                level,
                ..Default::default()
            };
            assert_eq!(
                without_flag.can_send_without_confirm(),
                level == 4,
                "level {level} without explicit send opt-in"
            );
        }

        for level in 0..=4u8 {
            for flag in [false, true] {
                let passwords = AutonomySettings {
                    level,
                    allow_passwords: flag,
                    ..Default::default()
                };
                assert_eq!(passwords.can_use_passwords(), flag && level >= 3);
                let payments = AutonomySettings {
                    level,
                    allow_payments: flag,
                    ..Default::default()
                };
                assert_eq!(payments.can_pay(), flag && level == 4);
                let terminal = AutonomySettings {
                    level,
                    allow_terminal: flag,
                    ..Default::default()
                };
                assert_eq!(terminal.can_use_terminal(), flag && level == 4);
            }
        }

        // Out-of-range levels behave like Full.
        let clamped = AutonomySettings {
            level: 200,
            allow_passwords: true,
            allow_payments: true,
            allow_terminal: true,
            allow_send_without_confirm: true,
        };
        assert!(clamped.allow_actions());
        assert!(!clamped.confirm_all());
        assert!(!clamped.confirm_destructive());
        assert!(clamped.can_send_without_confirm());
        assert!(clamped.can_use_passwords());
        assert!(clamped.can_pay());
        assert!(clamped.can_use_terminal());
    }

    #[test]
    fn session_create_round_trips_with_autonomy() {
        let autonomy = AutonomySettings {
            level: 3,
            allow_passwords: true,
            allow_payments: false,
            allow_terminal: false,
            allow_send_without_confirm: true,
        };
        let notes = vec![AppNoteEntry {
            app: "Notepad".into(),
            note: "Používej Ctrl+S".into(),
        }];
        let msg = ClientToBrain::SessionCreate(SessionCreate {
            protocol: PROTOCOL_VERSION,
            client: "pilot/0.1.0".into(),
            platform: Platform::Windows,
            mode: Mode::Drive,
            private_app: None,
            language: Some("cs".into()),
            autonomy: Some(autonomy.clone()),
            app_notes: notes.clone(),
            active_app: Some("notepad".into()),
        });
        let json = serde_json::to_value(&msg).unwrap();
        assert_eq!(json["type"], "session_create");
        assert_eq!(json["autonomy"]["level"], 3);
        assert_eq!(json["autonomy"]["allow_passwords"], true);
        assert_eq!(json["app_notes"][0]["app"], "Notepad");
        assert_eq!(json["app_notes"][0]["note"], "Používej Ctrl+S");
        assert_eq!(json["active_app"], "notepad");
        let parsed: ClientToBrain = serde_json::from_value(json).unwrap();
        match parsed {
            ClientToBrain::SessionCreate(create) => {
                assert_eq!(create.autonomy, Some(autonomy));
                assert_eq!(create.mode, Mode::Drive);
                assert_eq!(create.app_notes, notes);
                assert_eq!(create.active_app.as_deref(), Some("notepad"));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn app_note_entry_round_trips() {
        let entry = AppNoteEntry {
            app: "calc".into(),
            note: "Prefer keyboard shortcuts".into(),
        };
        let json = serde_json::to_string(&entry).unwrap();
        let back: AppNoteEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(back, entry);
    }

    #[test]
    fn command_result_round_trips_and_defaults_outcome() {
        let msg = ClientToBrain::CommandResult {
            session: "s1".into(),
            task_id: "t1".into(),
            cmd_id: "c1".into(),
            ok: true,
            outcome: "[fake] click 10 20".into(),
        };
        let json = serde_json::to_value(&msg).unwrap();
        assert_eq!(json["type"], "command_result");
        assert_eq!(json["session"], "s1");
        assert_eq!(json["task_id"], "t1");
        assert_eq!(json["cmd_id"], "c1");
        assert_eq!(json["ok"], true);
        assert_eq!(json["outcome"], "[fake] click 10 20");
        let parsed: ClientToBrain = serde_json::from_value(json).unwrap();
        match parsed {
            ClientToBrain::CommandResult {
                session,
                task_id,
                cmd_id,
                ok,
                outcome,
            } => {
                assert_eq!(session, "s1");
                assert_eq!(task_id, "t1");
                assert_eq!(cmd_id, "c1");
                assert!(ok);
                assert_eq!(outcome, "[fake] click 10 20");
            }
            other => panic!("unexpected: {other:?}"),
        }

        // Older clients may omit `outcome`; it defaults to an empty string.
        let legacy = serde_json::json!({
            "type": "command_result",
            "session": "s1",
            "task_id": "t1",
            "cmd_id": "c1",
            "ok": false
        });
        let parsed: ClientToBrain = serde_json::from_value(legacy).unwrap();
        match parsed {
            ClientToBrain::CommandResult {
                ok, outcome, ..
            } => {
                assert!(!ok);
                assert!(outcome.is_empty());
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn elements_rect_and_secure_focus_default_and_round_trip() {
        // Older payloads without the new fields still parse.
        let legacy = serde_json::json!({
            "type": "elements",
            "session": "s1",
            "elements": [{"index": 1, "name": "Send"}]
        });
        let parsed: ClientToBrain = serde_json::from_value(legacy).unwrap();
        match parsed {
            ClientToBrain::Elements {
                session,
                elements,
                secure_focus,
            } => {
                assert_eq!(session, "s1");
                assert!(!secure_focus);
                assert_eq!(elements[0].rect, None);
            }
            other => panic!("unexpected: {other:?}"),
        }

        let element = ElementInfo::new(2, "Send").with_rect(ElementRect::new(10, 20, 100, 40));
        let msg = ClientToBrain::Elements {
            session: "s1".into(),
            elements: vec![element.clone()],
            secure_focus: true,
        };
        let json = serde_json::to_value(&msg).unwrap();
        assert_eq!(json["secure_focus"], true);
        assert_eq!(json["elements"][0]["rect"]["x"], 10);
        assert_eq!(json["elements"][0]["rect"]["width"], 100);
        let back: ClientToBrain = serde_json::from_value(json).unwrap();
        match back {
            ClientToBrain::Elements {
                elements,
                secure_focus,
                ..
            } => {
                assert!(secure_focus);
                assert_eq!(elements, vec![element]);
            }
            other => panic!("unexpected: {other:?}"),
        }

        let rect = ElementRect::new(10, 20, 100, 40);
        assert!(rect.contains(10, 20));
        assert!(rect.contains(109, 59));
        assert!(!rect.contains(110, 20));
        assert!(!rect.contains(10, 60));
        assert!(!ElementRect::new(10, 20, 0, 40).contains(10, 20));
        assert!(!ElementRect::new(10, 20, -5, 40).contains(10, 20));
    }

    #[test]
    fn user_followup_round_trips_and_defaults_empty_text() {
        let msg = ClientToBrain::UserFollowUp {
            session: "s1".into(),
            text: "počkej, otevři radši první e-mail".into(),
        };
        let json = serde_json::to_value(&msg).unwrap();
        assert_eq!(json["type"], "user_follow_up");
        assert_eq!(json["session"], "s1");
        assert_eq!(json["text"], "počkej, otevři radši první e-mail");
        let back: ClientToBrain = serde_json::from_value(json).unwrap();
        match back {
            ClientToBrain::UserFollowUp { session, text } => {
                assert_eq!(session, "s1");
                assert_eq!(text, "počkej, otevři radši první e-mail");
            }
            other => panic!("unexpected: {other:?}"),
        }
        let legacy = serde_json::json!({"type": "user_follow_up", "session": "s1"});
        let parsed: ClientToBrain = serde_json::from_value(legacy).unwrap();
        match parsed {
            ClientToBrain::UserFollowUp { text, .. } => assert!(text.is_empty()),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn brain_messages_round_trip() {
        let messages = vec![
            BrainToClient::SessionCreated(SessionCreated {
                session: "s1".into(),
                protocol: PROTOCOL_VERSION,
                brain: "pilot-brain/0.1.0".into(),
                provider: Some("fake:demo".into()),
                hosted_services: vec![],
            }),
            BrainToClient::Speech {
                session: "s1".into(),
                text: "Hotovo.".into(),
                kind: SpeechKind::Done,
            },
            BrainToClient::Commands {
                session: "s1".into(),
                task_id: "t1".into(),
                commands: vec![CommandLine {
                    id: "c1".into(),
                    line: "scroll 10 20 0 3".into(),
                }],
            },
            BrainToClient::ConfirmationRequest {
                session: "s1".into(),
                confirm_id: "q1".into(),
                summary: "Odeslat?".into(),
                risk: RiskLevel::High,
                expires_in_ms: 30_000,
            },
            BrainToClient::TaskUpdate {
                session: "s1".into(),
                task_id: "t1".into(),
                status: TaskStatus::Done,
                summary: "Hotovo".into(),
            },
        ];
        for msg in messages {
            let text = serde_json::to_string(&msg).unwrap();
            let back: BrainToClient = serde_json::from_str(&text).unwrap();
            assert_eq!(
                serde_json::to_value(&back).unwrap(),
                serde_json::to_value(&msg).unwrap()
            );
            assert_eq!(msg.session(), Some("s1"));
        }
    }
}
