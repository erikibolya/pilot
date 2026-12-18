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
}

impl ElementInfo {
    pub fn new(index: u32, name: impl Into<String>) -> Self {
        Self {
            index,
            name: name.into(),
            role: String::new(),
            is_password: false,
        }
    }
}

/// One screenshot attached to a task (vision input).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameImage {
    /// 1-based monitor index (1 = primary monitor).
    pub monitor: u32,
    /// Total number of monitors on the client.
    pub monitors: u32,
    /// Image width in pixels (the coordinates used in commands).
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Image MIME type, e.g. `image/jpeg`.
    pub mime: String,
    /// Base64-encoded image bytes (standard alphabet, padded).
    pub data_base64: String,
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
    },
    ConfirmationReply {
        session: String,
        confirm_id: String,
        approved: bool,
    },
    /// Fresh accessibility element table; replaces the previous one.
    Elements {
        session: String,
        elements: Vec<ElementInfo>,
    },
    /// Screenshot(s) for vision planning; replaces the previous frames.
    Frames {
        session: String,
        frames: Vec<FrameImage>,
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
        };
        let json = serde_json::to_value(&msg).unwrap();
        assert_eq!(json["type"], "user_text");

        let parsed: ClientToBrain = serde_json::from_value(json).unwrap();
        match parsed {
            ClientToBrain::UserText { session, text } => {
                assert_eq!(session, "s1");
                assert_eq!(text, "ahoj");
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
            }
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
