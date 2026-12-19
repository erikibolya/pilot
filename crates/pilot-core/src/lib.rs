//! Core turn logic shared by the brain and its tests.
//!
//! The brain is a stream processor: a planner writes text one command per
//! line, [`TurnProcessor`] splits the stream into complete lines as they
//! arrive, parses each line with `pilot-lines`, runs it through the safety
//! gate and emits typed [`TurnEvent`]s. Nothing here touches the network or a
//! desktop, so it is all unit-testable.

pub mod instant;

use std::collections::VecDeque;
use std::pin::Pin;

use futures_util::Stream;
use pilot_gate::{evaluate_with_policy, GateContext, GateDecision, GatePolicy};
use pilot_lines::{parse_line, Command};
use pilot_protocol::{
    AppNoteEntry, AutonomySettings, ElementInfo, Mode, RiskLevel, SpeechKind,
};
use thiserror::Error;

// ---------------------------------------------------------------- stream assembler

/// Splits a token stream into complete plan lines.
#[derive(Debug, Default)]
pub struct StreamAssembler {
    buf: String,
}

impl StreamAssembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Append a chunk; returns every complete line it finished.
    pub fn push(&mut self, chunk: &str) -> Vec<String> {
        self.buf.push_str(chunk);
        let mut lines = Vec::new();
        while let Some(pos) = self.buf.find('\n') {
            let raw: String = self.buf.drain(..=pos).collect();
            if let Some(line) = clean_line(&raw) {
                lines.push(line);
            }
        }
        lines
    }

    /// The stream ended: flush whatever is left in the buffer.
    pub fn finish(&mut self) -> Vec<String> {
        if self.buf.trim().is_empty() {
            self.buf.clear();
            return Vec::new();
        }
        let raw = std::mem::take(&mut self.buf);
        clean_line(&raw).into_iter().collect()
    }
}

fn clean_line(raw: &str) -> Option<String> {
    let line = raw.trim();
    if line.is_empty() || line.starts_with("```") {
        return None;
    }
    Some(line.to_string())
}

// ---------------------------------------------------------------- planner

/// One durable structured knowledge/memory item learned across sessions (user
/// facts, computer details, app workflows). Stored in the local SQLite
/// knowledge database with full-text search.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct KnowledgeEntry {
    pub id: u32,
    /// Category slug such as `user`, `computer`, `apps/messenger`, `workflow`,
    /// `preferences` or `general`.
    #[serde(default)]
    pub category: String,
    /// Short human-readable title (optional).
    #[serde(default)]
    pub title: String,
    pub text: String,
    /// Free-form searchable tags.
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Category summary (name + number of knowledge entries).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct KnowledgeCategory {
    pub name: String,
    pub count: u32,
}

/// What the planner is asked to do.
#[derive(Debug, Clone)]
pub struct PlanRequest {
    pub instruction: String,
    pub mode: Mode,
    /// ISO 639-1 code; Pilot speaks Czech by default.
    pub language: String,
    /// Previous turns for light conversation memory.
    pub history: Vec<(String, String)>,
    /// Session autonomy settings (level and explicit opt-ins).
    pub autonomy: AutonomySettings,
    /// Observed results of commands executed in earlier turns of this task
    /// (multi-turn observe/replan loop).
    pub previous_outcomes: Vec<String>,
    /// Application currently in the foreground, when known.
    pub active_app: Option<String>,
    /// Per-app notes supplied by the client with the session.
    pub app_notes: Vec<AppNoteEntry>,
    /// Additional utterances the user spoke while this task was running.
    /// The planner decides whether each is extra information for the task or
    /// an instruction to interrupt it and do something else.
    pub user_followups: Vec<String>,
    /// Durable knowledge entries relevant to this task, retrieved from the
    /// local knowledge database.
    pub knowledge: Vec<KnowledgeEntry>,
    /// Total number of entries in the knowledge database.
    pub knowledge_total: usize,
    /// Category summary of the whole knowledge database.
    pub knowledge_categories: Vec<KnowledgeCategory>,
    /// Rendered list of existing scheduled/recurring automations.
    pub automations_summary: String,
}

#[derive(Debug, Clone, Error)]
#[error("{message}")]
pub struct PlannerError {
    pub code: String,
    pub message: String,
}

impl PlannerError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn missing_key() -> Self {
        Self::new(
            "missing_key",
            "Chybí klíč k modelu. Nastav ho v prostředí nebo spusť demo (fake:demo).",
        )
    }
}

pub type PlanStream = Pin<Box<dyn Stream<Item = Result<String, PlannerError>> + Send>>;

/// Anything that can turn an instruction into a stream of plan text.
pub trait Planner: Send + Sync {
    fn name(&self) -> String;
    fn plan(&self, request: PlanRequest) -> PlanStream;
}

// ---------------------------------------------------------------- decisions

/// Quick bounded questions for a fast decision model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecisionQuestion {
    /// Is this utterance addressed to Pilot, or background chatter?
    AddressedToAgent { utterance: String },
    /// Is the step finished according to the current screen state?
    StepDone { goal: String, observed: String },
    /// Is this planned action risky?
    RiskyAction { summary: String },
    /// Is the old plan stale because the screen changed?
    PlanStale { goal: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecisionAnswer {
    Yes,
    No,
    Unsure,
    Risk(RiskLevel),
}

pub trait Decider: Send + Sync {
    fn decide(&self, question: &DecisionQuestion) -> DecisionAnswer;
}

/// Offline heuristic decider: deterministic, no model, used when no decision
/// provider is configured.
#[derive(Debug, Default)]
pub struct HeuristicDecider;

impl Decider for HeuristicDecider {
    fn decide(&self, question: &DecisionQuestion) -> DecisionAnswer {
        match question {
            DecisionQuestion::AddressedToAgent { utterance } => {
                let text = utterance.trim().to_lowercase();
                if text.is_empty() {
                    return DecisionAnswer::No;
                }
                const FILLERS: &[&str] = &[
                    "hm", "hmm", "ehm", "eh", "díky", "děkuji", "dekuji", "ok", "dobře", "dobre",
                    "jo", "no", "aha", "jasně", "jasne",
                ];
                if FILLERS.contains(&text.as_str()) {
                    DecisionAnswer::No
                } else {
                    DecisionAnswer::Yes
                }
            }
            DecisionQuestion::StepDone { observed, .. } => {
                let lower = observed.to_lowercase();
                if lower.contains("hotovo") || lower.contains("done") {
                    DecisionAnswer::Yes
                } else {
                    DecisionAnswer::Unsure
                }
            }
            DecisionQuestion::RiskyAction { .. } | DecisionQuestion::PlanStale { .. } => {
                DecisionAnswer::Unsure
            }
        }
    }
}

// ---------------------------------------------------------------- tasks

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskItem {
    pub id: String,
    pub text: String,
    pub done: bool,
}

#[derive(Debug, Default)]
pub struct TaskStore {
    items: Vec<TaskItem>,
    active: Option<String>,
    notes: Vec<String>,
    next_id: u32,
}

impl TaskStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, text: impl Into<String>) -> TaskItem {
        self.next_id += 1;
        let item = TaskItem {
            id: self.next_id.to_string(),
            text: text.into(),
            done: false,
        };
        self.items.push(item.clone());
        if self.active.is_none() {
            self.active = Some(item.id.clone());
        }
        item
    }

    pub fn activate(&mut self, id: &str) -> Result<(), String> {
        if self.items.iter().any(|item| item.id == id) {
            self.active = Some(id.to_string());
            Ok(())
        } else {
            Err(format!("úkol {id} neexistuje"))
        }
    }

    pub fn complete(&mut self, id: &str) -> Result<(), String> {
        let Some(item) = self.items.iter_mut().find(|item| item.id == id) else {
            return Err(format!("úkol {id} neexistuje"));
        };
        item.done = true;
        if self.active.as_deref() == Some(id) {
            self.active = self
                .items
                .iter()
                .find(|item| !item.done)
                .map(|item| item.id.clone());
        }
        Ok(())
    }

    pub fn note(&mut self, text: impl Into<String>) {
        self.notes.push(text.into());
        if self.notes.len() > 50 {
            self.notes.remove(0);
        }
    }

    pub fn items(&self) -> &[TaskItem] {
        &self.items
    }

    pub fn active(&self) -> Option<&TaskItem> {
        let id = self.active.as_deref()?;
        self.items.iter().find(|item| item.id == id)
    }

    pub fn notes(&self) -> &[String] {
        &self.notes
    }
}

// ---------------------------------------------------------------- turn processor

#[derive(Debug, Clone, PartialEq)]
pub enum TurnEvent {
    /// Text for the on-screen chip (`say` line).
    Speech { text: String, kind: SpeechKind },
    /// A parsed command with the gate's verdict.
    Command {
        id: String,
        line: String,
        command: Command,
        decision: GateDecision,
    },
    /// A line that did not parse. The raw line is kept for diagnostics.
    ParseError { line: String, message: String },
    /// The planner wrote `done "..."`; the turn is finished.
    Done { summary: String },
}

/// State machine for a single planning turn.
pub struct TurnProcessor {
    mode: Mode,
    policy: GatePolicy,
    elements: Vec<ElementInfo>,
    secure_focus: bool,
    typed_in_turn: bool,
    assembler: StreamAssembler,
    next_cmd: u32,
    done: bool,
    pending: VecDeque<TurnEvent>,
}

impl TurnProcessor {
    pub fn new(mode: Mode, elements: Vec<ElementInfo>) -> Self {
        Self {
            mode,
            policy: GatePolicy::default(),
            elements,
            secure_focus: false,
            typed_in_turn: false,
            assembler: StreamAssembler::new(),
            next_cmd: 0,
            done: false,
            pending: VecDeque::new(),
        }
    }

    pub fn secure_focus(mut self, secure: bool) -> Self {
        self.secure_focus = secure;
        self
    }

    /// Apply session autonomy settings; `None` keeps the cautious default.
    pub fn with_autonomy(mut self, settings: Option<AutonomySettings>) -> Self {
        if let Some(settings) = settings {
            self.policy = GatePolicy::from_settings(&settings);
        }
        self
    }

    /// Apply a gate policy directly.
    pub fn with_policy(mut self, policy: GatePolicy) -> Self {
        self.policy = policy;
        self
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    /// Feed a chunk of streamed planner text; returns every event it completed.
    pub fn push_chunk(&mut self, chunk: &str) -> Vec<TurnEvent> {
        let lines = self.assembler.push(chunk);
        for line in lines {
            self.process_line(line);
        }
        self.drain()
    }

    /// End of planner stream; flushes an unterminated last line.
    pub fn finish(&mut self) -> Vec<TurnEvent> {
        let lines = self.assembler.finish();
        for line in lines {
            self.process_line(line);
        }
        self.drain()
    }

    fn drain(&mut self) -> Vec<TurnEvent> {
        self.pending.drain(..).collect()
    }

    fn process_line(&mut self, line: String) {
        if self.done {
            // Lines after `done` are ignored: the turn is already closed.
            return;
        }
        let command = match parse_line(&line) {
            Ok(command) => command,
            Err(error) => {
                self.pending.push_back(TurnEvent::ParseError {
                    line,
                    message: error.to_string(),
                });
                return;
            }
        };

        match &command {
            Command::Say { text } => {
                self.pending.push_back(TurnEvent::Speech {
                    text: text.clone(),
                    kind: SpeechKind::Say,
                });
            }
            Command::Answer { text } => {
                self.pending.push_back(TurnEvent::Speech {
                    text: text.clone(),
                    kind: SpeechKind::Answer,
                });
            }
            Command::Done { summary } => {
                self.done = true;
                self.pending.push_back(TurnEvent::Done {
                    summary: summary.clone(),
                });
            }
            _ => {
                let ctx = GateContext::new(self.mode)
                    .with_elements(&self.elements)
                    .secure_focus(self.secure_focus)
                    .typed_in_turn(self.typed_in_turn);
                let decision = evaluate_with_policy(&command, &ctx, &self.policy);
                if matches!(command, Command::Type { .. }) {
                    self.typed_in_turn = true;
                }
                self.next_cmd += 1;
                self.pending.push_back(TurnEvent::Command {
                    id: format!("c{}", self.next_cmd),
                    line: line.clone(),
                    command,
                    decision,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pilot_lines::Button;

    #[test]
    fn assembler_emits_lines_as_soon_as_they_complete() {
        let mut a = StreamAssembler::new();
        assert!(a.push("say \"Aho").is_empty());
        assert_eq!(a.push("j\"\nclick 10"), vec!["say \"Ahoj\""]);
        assert_eq!(
            a.push(" 20\n\n```\ndone \"Hotovo\"\nclick 1"),
            vec!["click 10 20", "done \"Hotovo\""]
        );
        assert_eq!(a.finish(), vec!["click 1"]);
    }

    #[test]
    fn assembler_handles_crlf_and_unterminated_last_line() {
        let mut a = StreamAssembler::new();
        assert_eq!(a.push("move 1 2\r\nmove 3"), vec!["move 1 2"]);
        assert_eq!(a.push(" 4"), Vec::<String>::new());
        assert_eq!(a.finish(), vec!["move 3 4"]);
    }

    #[test]
    fn processor_streams_commands_and_stops_after_done() {
        let mut p = TurnProcessor::new(Mode::DryRun, vec![]);
        let events = p.push_chunk("say \"Ahoj\"\nclick 10 20\n");
        assert_eq!(events.len(), 2);
        assert!(
            matches!(&events[0], TurnEvent::Speech { text, kind: SpeechKind::Say } if text == "Ahoj")
        );
        match &events[1] {
            TurnEvent::Command {
                id,
                decision,
                command,
                ..
            } => {
                assert_eq!(id, "c1");
                assert_eq!(
                    *command,
                    Command::Click {
                        x: 10,
                        y: 20,
                        button: Button::Left,
                        count: 1
                    }
                );
                assert!(matches!(decision, GateDecision::DryRun { .. }));
            }
            other => panic!("unexpected: {other:?}"),
        }
        let events = p.push_chunk("done \"Hotovo\"\nsay \"ignorováno\"\nclick 1 2\n");
        assert_eq!(
            events,
            vec![TurnEvent::Done {
                summary: "Hotovo".into()
            }]
        );
        assert!(p.is_done());
        assert!(p.push_chunk("move 1 1\n").is_empty());
    }

    #[test]
    fn processor_reports_parse_errors_and_keeps_going() {
        let mut p = TurnProcessor::new(Mode::DryRun, vec![]);
        let events = p.push_chunk("fly 1 2\nsay \"ok\"\n");
        assert_eq!(events.len(), 2);
        assert!(matches!(&events[0], TurnEvent::ParseError { line, .. } if line == "fly 1 2"));
        assert!(matches!(&events[1], TurnEvent::Speech { text, .. } if text == "ok"));
    }

    #[test]
    fn processor_passes_elements_and_gate_into_commands() {
        let elements = vec![ElementInfo::new(1, "Send")];
        let mut p = TurnProcessor::new(Mode::Background, elements);
        let events = p.push_chunk("press #1\n");
        match &events[0] {
            TurnEvent::Command { decision, .. } => {
                assert!(matches!(decision, GateDecision::Confirm { .. }))
            }
            other => panic!("unexpected: {other:?}"),
        }

        let mut guide = TurnProcessor::new(Mode::Guide, vec![]);
        let events = guide.push_chunk("click 1 2\npoint 5 5\n");
        match &events[0] {
            TurnEvent::Command {
                decision: GateDecision::Deny { code, .. },
                ..
            } => {
                assert_eq!(*code, "guide_never_acts")
            }
            other => panic!("unexpected: {other:?}"),
        }
        match &events[1] {
            TurnEvent::Command {
                decision: GateDecision::Allow,
                ..
            } => {}
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn processor_flushes_last_line_without_newline() {
        let mut p = TurnProcessor::new(Mode::DryRun, vec![]);
        assert!(p.push_chunk("say \"Konec\"").is_empty());
        assert_eq!(
            p.finish(),
            vec![TurnEvent::Speech {
                text: "Konec".into(),
                kind: SpeechKind::Say
            }]
        );
    }

    #[test]
    fn processor_applies_autonomy_policy_to_gate_decisions() {
        let elements = vec![ElementInfo::new(2, "Send")];

        let mut full = TurnProcessor::new(Mode::Background, elements.clone())
            .with_autonomy(Some(AutonomySettings {
                level: 4,
                ..AutonomySettings::default()
            }));
        let events = full.push_chunk("press #2\n");
        match &events[0] {
            TurnEvent::Command {
                decision: GateDecision::Allow,
                ..
            } => {}
            other => panic!("level 4 send: unexpected {other:?}"),
        }

        let mut cautious = TurnProcessor::new(Mode::Background, elements.clone())
            .with_autonomy(Some(AutonomySettings::default()));
        let events = cautious.push_chunk("press #2\n");
        match &events[0] {
            TurnEvent::Command {
                decision: GateDecision::Confirm { reason, .. },
                ..
            } => assert_eq!(*reason, "risky_element"),
            other => panic!("level 2 send: unexpected {other:?}"),
        }

        let mut confirm_everything = TurnProcessor::new(Mode::Background, elements)
            .with_autonomy(Some(AutonomySettings {
                level: 1,
                ..AutonomySettings::default()
            }));
        let events = confirm_everything.push_chunk("click 10 20\n");
        match &events[0] {
            TurnEvent::Command {
                decision:
                    GateDecision::Confirm {
                        reason,
                        risk,
                        summary,
                    },
                ..
            } => {
                assert_eq!(*reason, "confirm_all");
                assert_eq!(*risk, RiskLevel::Medium);
                assert!(summary.starts_with("Povolit akci? kliknout na 10, 20"), "{summary}");
            }
            other => panic!("level 1 click: unexpected {other:?}"),
        }

        let mut prepare = TurnProcessor::new(Mode::Drive, vec![])
            .with_autonomy(Some(AutonomySettings {
                level: 0,
                ..AutonomySettings::default()
            }));
        let events = prepare.push_chunk("click 10 20\nsay \"Plán\"\ndone \"\"\n");
        match &events[0] {
            TurnEvent::Command {
                decision: GateDecision::Deny { code, message },
                ..
            } => {
                assert_eq!(*code, "autonomy_prepare");
                assert!(message.contains("Prepare"), "{message}");
            }
            other => panic!("level 0 click: unexpected {other:?}"),
        }
        assert!(matches!(
            &events[1],
            TurnEvent::Speech { text, .. } if text == "Plán"
        ));
        assert!(matches!(&events[2], TurnEvent::Done { .. }));
    }

    #[test]
    fn processor_without_autonomy_keeps_cautious_default() {
        let elements = vec![ElementInfo::new(2, "Send"), ElementInfo::new(1, "Search")];
        let mut p = TurnProcessor::new(Mode::Background, elements);
        let events = p.push_chunk("press #1\npress #2\n");
        assert!(matches!(
            &events[0],
            TurnEvent::Command {
                decision: GateDecision::Allow,
                ..
            }
        ));
        assert!(matches!(
            &events[1],
            TurnEvent::Command {
                decision: GateDecision::Confirm { reason: "risky_element", .. },
                ..
            }
        ));
    }

    fn decision_of(events: &[TurnEvent], index: usize) -> &GateDecision {
        match &events[index] {
            TurnEvent::Command { decision, .. } => decision,
            other => panic!("expected command event, got {other:?}"),
        }
    }

    fn processor(level: u8) -> TurnProcessor {
        TurnProcessor::new(Mode::Drive, vec![]).with_autonomy(Some(AutonomySettings {
            level,
            allow_send_without_confirm: level >= 3,
            ..AutonomySettings::default()
        }))
    }

    #[test]
    fn enter_after_typed_text_asks_at_cautious_and_allows_at_independent() {
        let mut cautious = processor(2);
        let events = cautious.push_chunk("type \"ahoj\"\npress enter\n");
        assert_eq!(events.len(), 2);
        assert_eq!(decision_of(&events, 0), &GateDecision::Allow);
        match decision_of(&events, 1) {
            GateDecision::Confirm {
                reason, risk, summary
            } => {
                assert_eq!(*reason, "send_typed_text");
                assert_eq!(*risk, RiskLevel::High);
                assert!(summary.contains("Odeslat napsaný text"), "{summary}");
            }
            other => panic!("unexpected: {other:?}"),
        }

        let mut independent = processor(3);
        let events = independent.push_chunk("type \"ahoj\"\npress enter\n");
        assert_eq!(decision_of(&events, 1), &GateDecision::Allow);

        // Enter alone stays harmless at level 2.
        let mut alone = processor(2);
        let events = alone.push_chunk("press enter\n");
        assert_eq!(decision_of(&events, 0), &GateDecision::Allow);

        // Newline/tab typing itself is a send-class risk below level 3.
        let mut newline = processor(2);
        let events = newline.push_chunk("type \"a\\nb\"\n");
        match decision_of(&events, 0) {
            GateDecision::Confirm { reason, risk, .. } => {
                assert_eq!(*reason, "type_newline");
                assert_eq!(*risk, RiskLevel::High);
            }
            other => panic!("unexpected: {other:?}"),
        }
        let mut newline3 = processor(3);
        let events = newline3.push_chunk("type \"a\\nb\"\n");
        assert_eq!(decision_of(&events, 0), &GateDecision::Allow);
    }

    #[test]
    fn heuristic_decider_filters_fillers() {
        let d = HeuristicDecider;
        assert_eq!(
            d.decide(&DecisionQuestion::AddressedToAgent {
                utterance: "Pilote, otevři Notepad".into()
            }),
            DecisionAnswer::Yes
        );
        assert_eq!(
            d.decide(&DecisionQuestion::AddressedToAgent {
                utterance: "  ".into()
            }),
            DecisionAnswer::No
        );
        assert_eq!(
            d.decide(&DecisionQuestion::AddressedToAgent {
                utterance: "hm".into()
            }),
            DecisionAnswer::No
        );
        assert_eq!(
            d.decide(&DecisionQuestion::StepDone {
                goal: "x".into(),
                observed: "Hotovo".into()
            }),
            DecisionAnswer::Yes
        );
    }

    #[test]
    fn task_store_lifecycle() {
        let mut tasks = TaskStore::new();
        let a = tasks.add("první");
        let b = tasks.add("druhá");
        assert_eq!(a.id, "1");
        assert_eq!(b.id, "2");
        assert_eq!(tasks.active().unwrap().text, "první");
        tasks.activate("2").unwrap();
        assert_eq!(tasks.active().unwrap().text, "druhá");
        tasks.complete("2").unwrap();
        assert_eq!(tasks.active().unwrap().text, "první");
        assert!(tasks.activate("99").is_err());
        tasks.note("poznámka");
        assert_eq!(tasks.notes(), ["poznámka"]);
    }
}
