//! End-to-end tests over a real loopback WebSocket: embedded brain + client.

use std::time::Duration;

use pilot_brain::{start_brain, BrainConfig};
use pilot_client::{
    run_text, ApproveConfirmer, ClientConfig, Confirmer, DenyConfirmer, FakeExecutor, Presenter,
};
use pilot_protocol::{ElementInfo, Mode, Platform, SpeechKind, TaskStatus};

#[derive(Debug, Default)]
struct RecordingPresenter {
    speeches: Vec<(String, SpeechKind)>,
    logs: Vec<(String, String)>,
    states: Vec<String>,
}

impl Presenter for RecordingPresenter {
    fn speech(&mut self, text: &str, kind: SpeechKind) {
        self.speeches.push((text.to_string(), kind));
    }

    fn log(&mut self, level: &str, message: &str) {
        self.logs.push((level.to_string(), message.to_string()));
    }

    fn state(&mut self, state: &str) {
        self.states.push(state.to_string());
    }
}

impl RecordingPresenter {
    fn all_logs(&self) -> String {
        self.logs
            .iter()
            .map(|(level, message)| format!("[{level}] {message}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn speech_texts(&self) -> Vec<&str> {
        self.speeches
            .iter()
            .map(|(text, _)| text.as_str())
            .collect()
    }
}

fn brain_config() -> BrainConfig {
    BrainConfig {
        port: 0,
        provider: "fake:demo".to_string(),
        language: "cs".to_string(),
        confirm_timeout: Duration::from_secs(5),
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dry_run_plan_streams_speech_and_never_executes() {
    let mut handle = start_brain(brain_config()).await.unwrap();
    let mut cfg = ClientConfig::new(handle.url(), Platform::Fake, Mode::DryRun);
    cfg.language = Some("cs".into());
    let mut executor = FakeExecutor::new(Mode::DryRun);
    let mut presenter = RecordingPresenter::default();

    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        run_text(
            &cfg,
            "plan: say \"Ahoj\"\nclick 10 20\ndone \"Hotovo\"",
            &mut executor,
            &mut presenter,
            &DenyConfirmer,
        ),
    )
    .await
    .expect("test timed out")
    .expect("run_text failed");

    assert_eq!(outcome.status, TaskStatus::Done);
    assert_eq!(outcome.summary, "Hotovo");
    assert_eq!(presenter.speech_texts(), vec!["Ahoj", "Hotovo"]);
    assert!(executor.executed.is_empty(), "dry-run must not execute");
    assert!(
        presenter.all_logs().contains("click 10 20"),
        "logs: {}",
        presenter.all_logs()
    );
    handle.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn drive_fake_executes_planned_commands() {
    let mut handle = start_brain(brain_config()).await.unwrap();
    let cfg = ClientConfig::new(handle.url(), Platform::Fake, Mode::Drive);
    let mut executor = FakeExecutor::new(Mode::Drive);
    let mut presenter = RecordingPresenter::default();

    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        run_text(
            &cfg,
            "plan: click 10 20\nscroll 5 6 0 3\ndone \"Kliknuto\"",
            &mut executor,
            &mut presenter,
            &DenyConfirmer,
        ),
    )
    .await
    .expect("test timed out")
    .expect("run_text failed");

    assert_eq!(outcome.status, TaskStatus::Done);
    assert_eq!(executor.executed, vec!["click 10 20", "scroll 5 6 0 3"]);
    assert!(presenter.all_logs().contains("[fake] click 10 20"));
    handle.shutdown();
}

async fn run_confirmation(confirmer: &dyn Confirmer, executed: &[&str]) {
    let mut handle = start_brain(brain_config()).await.unwrap();
    let cfg = ClientConfig::new(handle.url(), Platform::Fake, Mode::Background);
    let mut executor =
        FakeExecutor::new(Mode::Background).with_elements(vec![ElementInfo::new(2, "Send")]);
    let mut presenter = RecordingPresenter::default();

    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        run_text(
            &cfg,
            "plan: press #2\ndone \"\"",
            &mut executor,
            &mut presenter,
            confirmer,
        ),
    )
    .await
    .expect("test timed out")
    .expect("run_text failed");

    assert_eq!(outcome.status, TaskStatus::Done);
    assert_eq!(executor.executed, executed);
    if executed.is_empty() {
        assert!(
            presenter.all_logs().contains("Zamítnuto"),
            "logs: {}",
            presenter.all_logs()
        );
    } else {
        assert!(
            presenter.all_logs().contains("Potvrzeno"),
            "logs: {}",
            presenter.all_logs()
        );
    }
    handle.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn risky_element_is_not_executed_when_confirmation_is_denied() {
    run_confirmation(&DenyConfirmer, &[]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn risky_element_runs_after_confirmation_approval() {
    run_confirmation(&ApproveConfirmer, &["press #2"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fake_planner_default_answers_czech_greeting() {
    let mut handle = start_brain(brain_config()).await.unwrap();
    let cfg = ClientConfig::new(handle.url(), Platform::Fake, Mode::DryRun);
    let mut executor = FakeExecutor::new(Mode::DryRun);
    let mut presenter = RecordingPresenter::default();

    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        run_text(&cfg, "ahoj", &mut executor, &mut presenter, &DenyConfirmer),
    )
    .await
    .expect("test timed out")
    .expect("run_text failed");

    assert_eq!(outcome.status, TaskStatus::Done);
    assert!(presenter
        .speech_texts()
        .iter()
        .any(|text| text.contains("Ahoj")));
    handle.shutdown();
}
