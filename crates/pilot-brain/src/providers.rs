//! Planner providers and provider-spec handling.
//!
//! Every provider implements [`pilot_core::Planner`] and the richer
//! [`PlanBackend`] interface which also carries the accessibility element table
//! and task list into the prompt.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::{self, StreamExt};
use pilot_core::{PlanRequest, PlanStream, Planner, PlannerError};
use pilot_protocol::ElementInfo;
use serde_json::{json, Value};

use crate::prompt::{build_prompt, SYSTEM_PROMPT};
use crate::BrainError;

/// Default model used by `auto` / OpenCode when `PILOT_OPENCODE_MODEL` is unset.
pub const DEFAULT_OPENCODE_MODEL: &str = "deepseek/deepseek-flash";

/// Services that will see screen/text with a given provider (for the consent UI).
pub fn hosted_services(spec: &str) -> Vec<String> {
    let Ok(parsed) = parse_provider_spec(spec) else {
        return Vec::new();
    };
    match parsed {
        ProviderSpec::Auto | ProviderSpec::FakeDemo => Vec::new(),
        ProviderSpec::OpenCode { .. } => vec!["OpenCode (lokální služba)".to_string()],
        ProviderSpec::OpenAiCompatible { model } => {
            let base = env_nonempty("PILOT_OPENAI_BASE_URL");
            match base {
                Some(base) => vec![format!(
                    "OpenAI-compatible API ({}) – {model}",
                    host_of(&base)
                )],
                None => vec![format!("OpenAI-compatible API – {model}")],
            }
        }
        ProviderSpec::Ollama { model } => {
            let base = env_nonempty("OLLAMA_BASE_URL")
                .unwrap_or_else(|| "http://127.0.0.1:11434/v1".to_string());
            vec![format!("Ollama ({}) – {model}", host_of(&base))]
        }
        ProviderSpec::OpenRouter { model } => {
            vec![format!("OpenRouter (openrouter.ai) – {model}")]
        }
        ProviderSpec::DeepSeek { model } => {
            vec![format!("DeepSeek (api.deepseek.com) – {model}")]
        }
        ProviderSpec::OpenAi { model } => {
            vec![format!("OpenAI (api.openai.com) – {model}")]
        }
    }
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn host_of(url: &str) -> String {
    match reqwest::Url::parse(url) {
        Ok(parsed) => match (parsed.host_str(), parsed.port()) {
            (Some(host), Some(port)) => format!("{host}:{port}"),
            (Some(host), None) => host.to_string(),
            _ => url.to_string(),
        },
        Err(_) => url.to_string(),
    }
}

// ---------------------------------------------------------------- provider specs

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderSpec {
    Auto,
    FakeDemo,
    OpenCode { provider: String, model: String },
    OpenAiCompatible { model: String },
    Ollama { model: String },
    OpenRouter { model: String },
    DeepSeek { model: String },
    OpenAi { model: String },
}

impl ProviderSpec {
    /// Canonical textual form, e.g. `opencode:deepseek/deepseek-flash`.
    pub fn canonical(&self) -> String {
        match self {
            ProviderSpec::Auto => "auto".to_string(),
            ProviderSpec::FakeDemo => "fake:demo".to_string(),
            ProviderSpec::OpenCode { provider, model } => {
                format!("opencode:{provider}/{model}")
            }
            ProviderSpec::OpenAiCompatible { model } => {
                format!("openai-compatible:{model}")
            }
            ProviderSpec::Ollama { model } => format!("ollama:{model}"),
            ProviderSpec::OpenRouter { model } => format!("openrouter:{model}"),
            ProviderSpec::DeepSeek { model } => format!("deepseek:{model}"),
            ProviderSpec::OpenAi { model } => format!("openai:{model}"),
        }
    }
}

fn unknown_provider(spec: &str) -> BrainError {
    BrainError::msg(format!(
        "Neznámý provider `{spec}`. Použij auto, fake:demo, opencode:<provider>/<model>, \
         openai-compatible:<model>, ollama:<model>, openrouter:<model>, deepseek:<model> \
         nebo openai:<model>."
    ))
}

/// Parse and validate a provider spec string.
pub fn parse_provider_spec(spec: &str) -> Result<ProviderSpec, BrainError> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(BrainError::msg(
            "Nebyl zadaný žádný provider. Použij auto nebo fake:demo.",
        ));
    }
    if trimmed == "auto" {
        return Ok(ProviderSpec::Auto);
    }
    if trimmed == "fake:demo" {
        return Ok(ProviderSpec::FakeDemo);
    }
    if let Some(rest) = trimmed.strip_prefix("opencode:") {
        let rest = rest.trim();
        let Some((provider, model)) = rest.split_once('/') else {
            return Err(BrainError::msg(format!(
                "Provider opencode potřebuje tvar opencode:<provider>/<model>, např. \
                 opencode:deepseek/deepseek-flash (dostal jsem `{trimmed}`)."
            )));
        };
        let provider = provider.trim();
        let model = model.trim();
        if provider.is_empty() || model.is_empty() {
            return Err(BrainError::msg(format!(
                "Provider opencode potřebuje neprázdné <provider> i <model>, např. \
                 opencode:deepseek/deepseek-flash (dostal jsem `{trimmed}`)."
            )));
        }
        return Ok(ProviderSpec::OpenCode {
            provider: provider.to_string(),
            model: model.to_string(),
        });
    }

    let Some((prefix, rest)) = trimmed.split_once(':') else {
        return Err(unknown_provider(trimmed));
    };
    let model = rest.trim();
    let spec = match prefix {
        "openai-compatible" => ProviderSpec::OpenAiCompatible {
            model: model.to_string(),
        },
        "ollama" => ProviderSpec::Ollama {
            model: model.to_string(),
        },
        "openrouter" => ProviderSpec::OpenRouter {
            model: model.to_string(),
        },
        "deepseek" => ProviderSpec::DeepSeek {
            model: model.to_string(),
        },
        "openai" => ProviderSpec::OpenAi {
            model: model.to_string(),
        },
        _ => return Err(unknown_provider(trimmed)),
    };
    if model.is_empty() {
        return Err(BrainError::msg(format!(
            "Provider `{prefix}` potřebuje název modelu, např. {prefix}:<model>."
        )));
    }
    Ok(spec)
}

// ---------------------------------------------------------------- OpenCode auth helpers

/// Read the OpenCode service password from the JSON file (`{"password": "..."}`).
pub fn read_opencode_password(path: &Path) -> Result<String, PlannerError> {
    let text = std::fs::read_to_string(path).map_err(|error| {
        PlannerError::new(
            "opencode_auth",
            format!(
                "Nenacházím přihlášení k OpenCode ({} – service.json nejde přečíst: {error}). \
                 Běží desktopová aplikace OpenCode?",
                path.display()
            ),
        )
    })?;
    let value: Value = serde_json::from_str(&text).map_err(|error| {
        PlannerError::new(
            "opencode_auth",
            format!(
                "Přihlašovací soubor OpenCode service.json ({}) není platný JSON: {error}.",
                path.display()
            ),
        )
    })?;
    let password = value
        .get("password")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|password| !password.is_empty())
        .ok_or_else(|| {
            PlannerError::new(
                "opencode_auth",
                format!(
                    "V přihlašovacím souboru OpenCode service.json ({}) chybí pole \"password\".",
                    path.display()
                ),
            )
        })?;
    Ok(password.to_string())
}

fn auto_model_from(env: &dyn Fn(&str) -> Option<String>) -> String {
    if let Some(candidate) = env("PILOT_OPENCODE_MODEL")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        if let Some((provider, model)) = candidate.split_once('/') {
            let provider = provider.trim();
            let model = model.trim();
            if !provider.is_empty() && !model.is_empty() {
                return format!("{provider}/{model}");
            }
        }
    }
    DEFAULT_OPENCODE_MODEL.to_string()
}

/// Model picked by `auto` when OpenCode is reachable.
pub fn default_auto_model() -> String {
    let env = |name: &str| std::env::var(name).ok();
    auto_model_from(&env)
}

/// Probe the local OpenCode service: password file readable and `/api/info`
/// answering with Basic auth within 1.5 s.
pub async fn probe_opencode(opencode_url: &str, password_file: &Path) -> Result<String, String> {
    let password = read_opencode_password(password_file).map_err(|error| error.message)?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(1500))
        .connect_timeout(Duration::from_millis(1500))
        .no_proxy()
        .build()
        .map_err(|error| format!("nepodařilo se připravit HTTP klienta: {error}"))?;
    let url = format!("{}/api/info", opencode_url.trim_end_matches('/'));
    let response = client
        .get(&url)
        .basic_auth("opencode", Some(password))
        .send()
        .await
        .map_err(|error| format!("OpenCode na {opencode_url} neodpovídá: {error}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "OpenCode na {opencode_url} odmítl přihlášení (HTTP {}).",
            response.status().as_u16()
        ));
    }
    Ok(format!("OpenCode na {opencode_url} běží"))
}

/// Resolve `auto` against the local OpenCode service; every other spec is
/// validated and returned in canonical form. `auto` never fails: when OpenCode
/// is unreachable it falls back to `fake:demo`.
pub async fn resolve_provider(
    spec: &str,
    opencode_url: &str,
    password_file: &Path,
) -> Result<String, BrainError> {
    let parsed = parse_provider_spec(spec)?;
    match parsed {
        ProviderSpec::Auto => match probe_opencode(opencode_url, password_file).await {
            Ok(_) => Ok(format!("opencode:{}", default_auto_model())),
            Err(reason) => {
                tracing::info!(%reason, "OpenCode není dostupné, auto přechází na fake:demo");
                Ok("fake:demo".to_string())
            }
        },
        other => Ok(other.canonical()),
    }
}

// ---------------------------------------------------------------- backend trait

/// Richer planner interface used by the server: it can pass the accessibility
/// element table and task list into the prompt.
pub trait PlanBackend: Send + Sync {
    fn name(&self) -> String;
    fn plan_turn(
        &self,
        request: PlanRequest,
        elements: Vec<ElementInfo>,
        tasks_summary: String,
    ) -> PlanStream;
}

fn one_item_stream(item: Result<String, PlannerError>) -> PlanStream {
    Box::pin(stream::once(async move { item }))
}

fn error_stream(error: PlannerError) -> PlanStream {
    one_item_stream(Err(error))
}

// ---------------------------------------------------------------- fake:demo

/// Offline deterministic planner used for demos and tests.
#[derive(Debug, Default, Clone)]
pub struct FakePlanner;

fn escape_quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' | '\r' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

/// The deterministic script for `fake:demo`.
pub fn fake_plan(instruction: &str) -> String {
    let trimmed = instruction.trim();
    if let Some(rest) = trimmed.strip_prefix("plan:") {
        let rest = rest.trim_start();
        if !rest.contains('\n') && rest.contains("\\n") {
            return rest.replace("\\n", "\n");
        }
        return rest.to_string();
    }
    let lower = trimmed.to_lowercase();
    let tokens: Vec<&str> = lower
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect();

    if tokens.iter().any(|token| matches!(*token, "ahoj" | "hello" | "hi")) {
        return "say \"Ahoj! Jsem Pilot.\"\ndone \"\"\n".to_string();
    }
    if lower.contains("scroll") || lower.contains("roluj") {
        let dy = if tokens.contains(&"up") || lower.contains("nahoru") {
            -3
        } else {
            3
        };
        return format!("scroll 960 540 0 {dy}\ndone \"Posunuto.\"\n");
    }
    if lower.contains("klikni") || lower.contains("kliknout") || lower.contains("click") {
        return "click 640 360\ndone \"Kliknuto.\"\n".to_string();
    }
    if lower.contains("napiš")
        || lower.contains("napis")
        || lower.contains("napsat")
        || tokens.contains(&"type")
    {
        return "type \"Ahoj z Pilota\"\ndone \"Napsáno.\"\n".to_string();
    }
    format!(
        "say \"Rozumím: {}\"\ndone \"Hotovo (demo).\"\n",
        escape_quoted(trimmed)
    )
}

impl Planner for FakePlanner {
    fn name(&self) -> String {
        "fake:demo".to_string()
    }

    fn plan(&self, request: PlanRequest) -> PlanStream {
        one_item_stream(Ok(fake_plan(&request.instruction)))
    }
}

impl PlanBackend for FakePlanner {
    fn name(&self) -> String {
        Planner::name(self)
    }

    fn plan_turn(
        &self,
        request: PlanRequest,
        _elements: Vec<ElementInfo>,
        _tasks_summary: String,
    ) -> PlanStream {
        Planner::plan(self, request)
    }
}

// ---------------------------------------------------------------- opencode

/// Local OpenCode service (`/api/experimental/generate/text`).
pub struct OpenCodePlanner {
    spec: String,
    provider_id: String,
    model_id: String,
    url: String,
    password_file: PathBuf,
    client: reqwest::Client,
}

impl OpenCodePlanner {
    pub fn new(url: &str, password_file: PathBuf, provider_id: &str, model_id: &str) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(120))
            .no_proxy()
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            spec: format!("opencode:{provider_id}/{model_id}"),
            provider_id: provider_id.to_string(),
            model_id: model_id.to_string(),
            url: url.trim_end_matches('/').to_string(),
            password_file,
            client,
        }
    }

    fn generate(&self, prompt: String) -> PlanStream {
        let base = self.url.clone();
        let endpoint = format!("{base}/api/experimental/generate/text");
        let password_file = self.password_file.clone();
        let provider_id = self.provider_id.clone();
        let model_id = self.model_id.clone();
        let client = self.client.clone();

        let future = async move {
            let password = read_opencode_password(&password_file)?;
            let body = json!({
                "prompt": prompt,
                "model": { "providerID": provider_id, "id": model_id },
            });
            let response = client
                .post(&endpoint)
                .basic_auth("opencode", Some(password))
                .json(&body)
                .send()
                .await
                .map_err(|error| {
                    let reason = if error.is_timeout() {
                        "vypršel časový limit".to_string()
                    } else {
                        error.to_string()
                    };
                    PlannerError::new(
                        "opencode_unreachable",
                        format!(
                            "OpenCode na {base} neodpovídá ({reason}). Spusť desktopovou aplikaci \
                             OpenCode a nech ji otevřenou."
                        ),
                    )
                })?;
            let status = response.status();
            let text = response.text().await.map_err(|error| {
                PlannerError::new(
                    "opencode_unreachable",
                    format!("OpenCode na {base} přerušil spojení: {error}"),
                )
            })?;
            if !status.is_success() {
                return Err(opencode_http_error(status.as_u16(), &text));
            }
            let payload: Value = serde_json::from_str(&text).map_err(|error| {
                PlannerError::new(
                    "model_error",
                    format!("OpenCode vrátil neplatnou odpověď: {error}"),
                )
            })?;
            let generated = payload
                .pointer("/data/text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_string();
            Ok(generated)
        };

        Box::pin(stream::once(future))
    }
}

fn opencode_http_error(status: u16, body: &str) -> PlannerError {
    let mut details: Vec<String> = Vec::new();
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        if let Some(tag) = value
            .get("_tag")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
        {
            details.push(tag.to_string());
        }
        if let Some(provider) = value
            .get("providerID")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|provider| !provider.is_empty())
        {
            details.push(format!("provider {provider}"));
        }
        if let Some(reason) = value
            .get("reason")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
        {
            details.push(reason.to_string());
        }
        if let Some(message) = value
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|message| !message.is_empty())
        {
            details.push(message.to_string());
        }
    }
    if details.is_empty() {
        let snippet = truncate_chars(body.trim(), 200);
        if snippet.is_empty() {
            details.push("bez podrobností".to_string());
        } else {
            details.push(snippet);
        }
    }
    PlannerError::new(
        "model_error",
        format!(
            "OpenCode/model vrátil HTTP {status}: {}",
            details.join(" – ")
        ),
    )
}

impl Planner for OpenCodePlanner {
    fn name(&self) -> String {
        self.spec.clone()
    }

    fn plan(&self, request: PlanRequest) -> PlanStream {
        let prompt = build_prompt(&request, &[], "", request.mode);
        self.generate(prompt)
    }
}

impl PlanBackend for OpenCodePlanner {
    fn name(&self) -> String {
        self.spec.clone()
    }

    fn plan_turn(
        &self,
        request: PlanRequest,
        elements: Vec<ElementInfo>,
        tasks_summary: String,
    ) -> PlanStream {
        let prompt = build_prompt(&request, &elements, &tasks_summary, request.mode);
        self.generate(prompt)
    }
}

// ---------------------------------------------------------------- OpenAI-compatible

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompatFamily {
    OpenAiCompatible,
    Ollama,
    OpenRouter,
    DeepSeek,
    OpenAi,
}

impl CompatFamily {
    pub fn prefix(self) -> &'static str {
        match self {
            CompatFamily::OpenAiCompatible => "openai-compatible",
            CompatFamily::Ollama => "ollama",
            CompatFamily::OpenRouter => "openrouter",
            CompatFamily::DeepSeek => "deepseek",
            CompatFamily::OpenAi => "openai",
        }
    }
}

fn missing_key(env_name: &str) -> PlannerError {
    PlannerError::new(
        "missing_key",
        format!(
            "Chybí klíč k modelu. Nastav proměnnou {env_name}, nebo spusť demo (fake:demo)."
        ),
    )
}

fn resolve_compat(
    family: CompatFamily,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<(String, Option<String>), PlannerError> {
    let get = |name: &str| {
        env(name)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    match family {
        CompatFamily::OpenAiCompatible => {
            let base = get("PILOT_OPENAI_BASE_URL").ok_or_else(|| {
                PlannerError::new(
                    "missing_config",
                    "Chybí adresa OpenAI-compatible API. Nastav proměnnou \
                     PILOT_OPENAI_BASE_URL (např. http://127.0.0.1:1234/v1).",
                )
            })?;
            let key = get("PILOT_OPENAI_API_KEY");
            Ok((base.trim_end_matches('/').to_string(), key))
        }
        CompatFamily::Ollama => {
            let base = get("OLLAMA_BASE_URL")
                .unwrap_or_else(|| "http://127.0.0.1:11434/v1".to_string());
            Ok((base.trim_end_matches('/').to_string(), None))
        }
        CompatFamily::OpenRouter => {
            let key = get("OPENROUTER_API_KEY").ok_or_else(|| missing_key("OPENROUTER_API_KEY"))?;
            Ok(("https://openrouter.ai/api/v1".to_string(), Some(key)))
        }
        CompatFamily::DeepSeek => {
            let key = get("DEEPSEEK_API_KEY").ok_or_else(|| missing_key("DEEPSEEK_API_KEY"))?;
            Ok(("https://api.deepseek.com/v1".to_string(), Some(key)))
        }
        CompatFamily::OpenAi => {
            let key = get("OPENAI_API_KEY").ok_or_else(|| missing_key("OPENAI_API_KEY"))?;
            Ok(("https://api.openai.com/v1".to_string(), Some(key)))
        }
    }
}

fn truncate_chars(text: &str, limit: usize) -> String {
    let mut out: String = text.chars().take(limit).collect();
    if text.chars().count() > limit {
        out.push('…');
    }
    out
}

enum SseLine {
    Ignore,
    Done,
    Chunk(String),
    Error(PlannerError),
}

fn parse_sse_line(line: &str) -> SseLine {
    let line = line.trim_end_matches(|ch| ch == '\r' || ch == '\n');
    let Some(rest) = line.strip_prefix("data:") else {
        return SseLine::Ignore;
    };
    let payload = rest.trim();
    if payload.is_empty() {
        return SseLine::Ignore;
    }
    if payload == "[DONE]" {
        return SseLine::Done;
    }
    let Ok(value) = serde_json::from_str::<Value>(payload) else {
        return SseLine::Ignore;
    };
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| error.as_str())
            .unwrap_or("neznámá chyba modelu");
        return SseLine::Error(PlannerError::new(
            "model_error",
            format!("Model vrátil chybu: {message}"),
        ));
    }
    if let Some(content) = value
        .pointer("/choices/0/delta/content")
        .and_then(Value::as_str)
    {
        if !content.is_empty() {
            return SseLine::Chunk(content.to_string());
        }
    }
    SseLine::Ignore
}

struct SseState {
    response: reqwest::Response,
    buffer: Vec<u8>,
    done: bool,
}

fn sse_stream(response: reqwest::Response) -> PlanStream {
    let state = SseState {
        response,
        buffer: Vec::new(),
        done: false,
    };
    Box::pin(stream::unfold(state, |mut state| async move {
        if state.done {
            return None;
        }
        loop {
            while let Some(position) = state.buffer.iter().position(|byte| *byte == b'\n') {
                let raw: Vec<u8> = state.buffer.drain(..=position).collect();
                let line = String::from_utf8_lossy(&raw);
                match parse_sse_line(&line) {
                    SseLine::Ignore => continue,
                    SseLine::Done => return None,
                    SseLine::Chunk(text) => return Some((Ok(text), state)),
                    SseLine::Error(error) => {
                        state.done = true;
                        return Some((Err(error), state));
                    }
                }
            }
            match state.response.chunk().await {
                Ok(Some(chunk)) => {
                    state.buffer.extend_from_slice(chunk.as_ref());
                }
                Ok(None) => {
                    if !state.buffer.is_empty() {
                        let raw = std::mem::take(&mut state.buffer);
                        let line = String::from_utf8_lossy(&raw);
                        match parse_sse_line(&line) {
                            SseLine::Chunk(text) => {
                                state.done = true;
                                return Some((Ok(text), state));
                            }
                            SseLine::Error(error) => {
                                state.done = true;
                                return Some((Err(error), state));
                            }
                            _ => {}
                        }
                    }
                    return None;
                }
                Err(error) => {
                    state.done = true;
                    return Some((
                        Err(PlannerError::new(
                            "model_error",
                            format!("Přerušilo se spojení s modelem: {error}"),
                        )),
                        state,
                    ));
                }
            }
        }
    }))
}

async fn open_chat_stream(
    client: reqwest::Client,
    url: String,
    api_key: Option<String>,
    model: String,
    prompt: String,
    label: String,
) -> PlanStream {
    let body = json!({
        "model": model,
        "stream": true,
        "temperature": 0,
        "messages": [
            { "role": "system", "content": SYSTEM_PROMPT },
            { "role": "user", "content": prompt },
        ],
    });
    let mut request = client.post(&url).json(&body);
    if let Some(key) = api_key.as_deref() {
        request = request.bearer_auth(key);
    }
    let response = match request.send().await {
        Ok(response) => response,
        Err(error) => {
            return error_stream(PlannerError::new(
                "model_error",
                format!("Nepodařilo se spojit s modelem {label} ({url}): {error}"),
            ));
        }
    };
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        let snippet = truncate_chars(body.trim(), 300);
        let detail = if snippet.is_empty() {
            "bez podrobností".to_string()
        } else {
            snippet
        };
        return error_stream(PlannerError::new(
            "model_error",
            format!(
                "Model {label} vrátil HTTP {}: {detail}",
                status.as_u16()
            ),
        ));
    }
    sse_stream(response)
}

/// Streaming client for OpenAI-compatible chat-completions APIs.
pub struct OpenAiCompatPlanner {
    spec: String,
    family: CompatFamily,
    model: String,
    client: reqwest::Client,
}

impl OpenAiCompatPlanner {
    pub fn new(family: CompatFamily, model: &str) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(180))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            spec: format!("{}:{model}", family.prefix()),
            family,
            model: model.to_string(),
            client,
        }
    }

    fn stream_chat(&self, prompt: String) -> PlanStream {
        let lookup = |name: &str| std::env::var(name).ok();
        let (base, api_key) = match resolve_compat(self.family, &lookup) {
            Ok(resolved) => resolved,
            Err(error) => return error_stream(error),
        };
        let url = format!("{base}/chat/completions");
        let inner = open_chat_stream(
            self.client.clone(),
            url,
            api_key,
            self.model.clone(),
            prompt,
            self.spec.clone(),
        );
        Box::pin(stream::once(inner).flatten())
    }
}

impl Planner for OpenAiCompatPlanner {
    fn name(&self) -> String {
        self.spec.clone()
    }

    fn plan(&self, request: PlanRequest) -> PlanStream {
        let prompt = build_prompt(&request, &[], "", request.mode);
        self.stream_chat(prompt)
    }
}

impl PlanBackend for OpenAiCompatPlanner {
    fn name(&self) -> String {
        self.spec.clone()
    }

    fn plan_turn(
        &self,
        request: PlanRequest,
        elements: Vec<ElementInfo>,
        tasks_summary: String,
    ) -> PlanStream {
        let prompt = build_prompt(&request, &elements, &tasks_summary, request.mode);
        self.stream_chat(prompt)
    }
}

/// Build the runtime backend for an already-resolved provider spec
/// (`auto` must be resolved via [`resolve_provider`] first).
pub fn create_backend(
    spec: &str,
    opencode_url: &str,
    opencode_password_file: &Path,
) -> Result<Arc<dyn PlanBackend>, BrainError> {
    match parse_provider_spec(spec)? {
        ProviderSpec::FakeDemo => Ok(Arc::new(FakePlanner)),
        ProviderSpec::OpenCode { provider, model } => Ok(Arc::new(OpenCodePlanner::new(
            opencode_url,
            opencode_password_file.to_path_buf(),
            &provider,
            &model,
        ))),
        ProviderSpec::OpenAiCompatible { model } => Ok(Arc::new(OpenAiCompatPlanner::new(
            CompatFamily::OpenAiCompatible,
            &model,
        ))),
        ProviderSpec::Ollama { model } => Ok(Arc::new(OpenAiCompatPlanner::new(
            CompatFamily::Ollama,
            &model,
        ))),
        ProviderSpec::OpenRouter { model } => Ok(Arc::new(OpenAiCompatPlanner::new(
            CompatFamily::OpenRouter,
            &model,
        ))),
        ProviderSpec::DeepSeek { model } => Ok(Arc::new(OpenAiCompatPlanner::new(
            CompatFamily::DeepSeek,
            &model,
        ))),
        ProviderSpec::OpenAi { model } => Ok(Arc::new(OpenAiCompatPlanner::new(
            CompatFamily::OpenAi,
            &model,
        ))),
        ProviderSpec::Auto => Err(BrainError::msg(
            "Provider auto se musí nejdřív přeložit přes resolve_provider.",
        )),
    }
}

// ---------------------------------------------------------------- preflight

fn tcp_reachable(url: &str) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|error| format!("Neplatná adresa OpenCode `{url}`: {error}."))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| format!("Adresa OpenCode `{url}` nemá hostitele."))?;
    let port = parsed.port_or_known_default().unwrap_or(80);
    let addr = format!("{host}:{port}");
    let addrs = std::net::ToSocketAddrs::to_socket_addrs(&addr)
        .map_err(|error| format!("Adresa OpenCode {addr} nejde přeložit: {error}."))?;
    let mut tried = false;
    let mut last_error: Option<String> = None;
    for socket_addr in addrs {
        tried = true;
        match std::net::TcpStream::connect_timeout(&socket_addr, Duration::from_secs(1)) {
            Ok(_) => return Ok(()),
            Err(error) => last_error = Some(error.to_string()),
        }
    }
    if !tried {
        return Err(format!("Adresa OpenCode {addr} nejde přeložit."));
    }
    Err(format!(
        "OpenCode na {url} neběží (spojení se nezdařilo: {}).",
        last_error.unwrap_or_else(|| "neznámá chyba".to_string())
    ))
}

fn compat_preflight_text(
    family: CompatFamily,
    model: &str,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<String, BrainError> {
    let (base, key) = resolve_compat(family, env).map_err(|error| BrainError::msg(error.message))?;
    let key_note = match family {
        CompatFamily::Ollama => "klíč není potřeba".to_string(),
        CompatFamily::OpenAiCompatible => match key {
            Some(_) => "klíč je nastavený".to_string(),
            None => "bez klíče (PILOT_OPENAI_API_KEY je volitelný)".to_string(),
        },
        _ => "klíč je nastavený".to_string(),
    };
    Ok(format!(
        "{}:{model} (API {base}, {key_note})",
        family.prefix()
    ))
}

/// Testable preflight with explicit OpenCode coordinates and env lookup.
pub fn preflight_provider_with(
    spec: &str,
    opencode_url: &str,
    password_file: &Path,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<String, BrainError> {
    let parsed = parse_provider_spec(spec)?;
    match parsed {
        ProviderSpec::Auto => {
            let model = auto_model_from(env);
            let password = read_opencode_password(password_file);
            match password {
                Err(error) => Ok(format!(
                    "auto: {} OpenCode není připravené, vybere se fake:demo (offline demo).",
                    error.message
                )),
                Ok(_) => match tcp_reachable(opencode_url) {
                    Ok(()) => Ok(format!(
                        "auto: OpenCode na {opencode_url} je dostupné, vybere se opencode:{model}."
                    )),
                    Err(reason) => Ok(format!(
                        "auto: {reason} Vybere se fake:demo (offline demo)."
                    )),
                },
            }
        }
        ProviderSpec::FakeDemo => Ok("fake:demo (offline demo)".to_string()),
        ProviderSpec::OpenCode { provider, model } => {
            read_opencode_password(password_file).map_err(|error| BrainError::msg(error.message))?;
            tcp_reachable(opencode_url).map_err(|error| {
                BrainError::msg(format!(
                    "{error} Zkontroluj, že běží desktopová aplikace OpenCode."
                ))
            })?;
            Ok(format!(
                "opencode:{provider}/{model} (OpenCode na {opencode_url} je dostupné, přihlášení z {} je v pořádku)",
                password_file.display()
            ))
        }
        ProviderSpec::OpenAiCompatible { model } => {
            compat_preflight_text(CompatFamily::OpenAiCompatible, &model, env)
        }
        ProviderSpec::Ollama { model } => {
            compat_preflight_text(CompatFamily::Ollama, &model, env)
        }
        ProviderSpec::OpenRouter { model } => {
            compat_preflight_text(CompatFamily::OpenRouter, &model, env)
        }
        ProviderSpec::DeepSeek { model } => {
            compat_preflight_text(CompatFamily::DeepSeek, &model, env)
        }
        ProviderSpec::OpenAi { model } => compat_preflight_text(CompatFamily::OpenAi, &model, env),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env_from(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        move |name: &str| map.get(name).cloned()
    }

    async fn collect_plan(stream: PlanStream) -> Vec<Result<String, PlannerError>> {
        let mut stream = stream;
        let mut items = Vec::new();
        while let Some(item) = stream.next().await {
            items.push(item);
        }
        items
    }

    fn plan_request(instruction: &str) -> PlanRequest {
        PlanRequest {
            instruction: instruction.to_string(),
            mode: pilot_protocol::Mode::DryRun,
            language: "cs".to_string(),
            history: Vec::new(),
        }
    }

    #[test]
    fn provider_specs_parse_and_canonicalize() {
        assert_eq!(parse_provider_spec("auto").unwrap(), ProviderSpec::Auto);
        assert_eq!(
            parse_provider_spec("fake:demo").unwrap(),
            ProviderSpec::FakeDemo
        );
        assert_eq!(
            parse_provider_spec("opencode:deepseek/deepseek-flash").unwrap(),
            ProviderSpec::OpenCode {
                provider: "deepseek".into(),
                model: "deepseek-flash".into()
            }
        );
        assert_eq!(
            parse_provider_spec("opencode:openrouter/anthropic/claude-3.5").unwrap(),
            ProviderSpec::OpenCode {
                provider: "openrouter".into(),
                model: "anthropic/claude-3.5".into()
            }
        );
        assert_eq!(
            parse_provider_spec("ollama:qwen3:8b").unwrap(),
            ProviderSpec::Ollama {
                model: "qwen3:8b".into()
            }
        );
        assert_eq!(
            parse_provider_spec("openrouter:meta/llama-3").unwrap(),
            ProviderSpec::OpenRouter {
                model: "meta/llama-3".into()
            }
        );
        assert_eq!(
            parse_provider_spec("deepseek:deepseek-chat").unwrap().canonical(),
            "deepseek:deepseek-chat"
        );
        assert_eq!(
            parse_provider_spec("openai-compatible:local-model").unwrap().canonical(),
            "openai-compatible:local-model"
        );
        assert_eq!(
            parse_provider_spec("openai:gpt-5").unwrap().canonical(),
            "openai:gpt-5"
        );
    }

    #[test]
    fn provider_specs_reject_bad_input() {
        for bad in [
            "",
            "   ",
            "nonsense",
            "fake:other",
            "opencode:deepseek",
            "opencode:/model",
            "opencode:provider/",
            "ollama:",
            "openai:",
            "unknown:model",
        ] {
            assert!(parse_provider_spec(bad).is_err(), "{bad:?} should fail");
        }
    }

    async fn fake_case(instruction: &str) -> String {
        let items = collect_plan(FakePlanner.plan(plan_request(instruction))).await;
        assert_eq!(items.len(), 1, "fake planner must yield one chunk");
        items[0].as_ref().unwrap().clone()
    }

    #[tokio::test]
    async fn fake_demo_script_matches_expected_commands() {
        let planner = FakePlanner;
        assert_eq!(Planner::name(&planner), "fake:demo");

        assert_eq!(
            fake_case("plan: say \"Ahoj\"\nclick 10 20\ndone \"Hotovo\"").await,
            "say \"Ahoj\"\nclick 10 20\ndone \"Hotovo\""
        );
        assert!(fake_case("Ahoj").await.contains("say \"Ahoj! Jsem Pilot.\""));
        assert!(fake_case("hello").await.contains("done \"\""));
        assert!(fake_case("scroll down").await.contains("scroll 960 540 0 3"));
        assert!(fake_case("roluj nahoru").await.contains("scroll 960 540 0 -3"));
        assert!(fake_case("klikni na tlačítko").await.contains("click 640 360"));
        assert!(fake_case("click here").await.contains("done \"Kliknuto.\""));
        assert!(fake_case("napiš text").await.contains("type \"Ahoj z Pilota\""));
        assert!(fake_case("type text").await.contains("done \"Napsáno.\""));
        let default = fake_case("kolik je hodin?").await;
        assert!(default.contains("say \"Rozumím: kolik je hodin?\""), "{default}");
        assert!(default.contains("done \"Hotovo (demo).\""));
    }

    #[tokio::test]
    async fn fake_demo_accepts_literal_backslash_n_in_plan_script() {
        let text = fake_case("plan: say \"Ahoj\"\\nclick 10 20\\ndone \"Hotovo\"").await;
        assert_eq!(text, "say \"Ahoj\"\nclick 10 20\ndone \"Hotovo\"");

        // Real newlines keep working, and literal `\n` inside them is left alone.
        let text = fake_case("plan: say \"Ahoj\"\nclick 10 20\ndone \"Hotovo\"").await;
        assert_eq!(text, "say \"Ahoj\"\nclick 10 20\ndone \"Hotovo\"");
        let text = fake_case("plan: say \"A\\nB\"\ndone \"\"").await;
        assert_eq!(text, "say \"A\\nB\"\ndone \"\"");
    }

    #[tokio::test]
    async fn fake_demo_escapes_quotes_in_default_instruction() {
        let items = collect_plan(FakePlanner.plan(plan_request("řekni \"test\""))).await;
        let text = items[0].as_ref().unwrap();
        assert!(text.contains("say \"Rozumím: řekni \\\"test\\\"\""), "{text}");
        assert!(pilot_lines::parse_lines(text).is_ok());
    }

    #[test]
    fn compat_env_resolution_and_errors() {
        let empty = env_from(&[]);

        let missing_base = resolve_compat(CompatFamily::OpenAiCompatible, &empty).unwrap_err();
        assert_eq!(missing_base.code, "missing_config");
        assert!(missing_base.message.contains("PILOT_OPENAI_BASE_URL"));

        let env = env_from(&[("PILOT_OPENAI_BASE_URL", "http://127.0.0.1:1234/v1/")]);
        let (base, key) = resolve_compat(CompatFamily::OpenAiCompatible, &env).unwrap();
        assert_eq!(base, "http://127.0.0.1:1234/v1");
        assert!(key.is_none());

        let env = env_from(&[
            ("PILOT_OPENAI_BASE_URL", "http://localhost:8080/v1"),
            ("PILOT_OPENAI_API_KEY", "secret"),
        ]);
        let (_, key) = resolve_compat(CompatFamily::OpenAiCompatible, &env).unwrap();
        assert_eq!(key.as_deref(), Some("secret"));

        let (base, key) = resolve_compat(CompatFamily::Ollama, &empty).unwrap();
        assert_eq!(base, "http://127.0.0.1:11434/v1");
        assert!(key.is_none());

        let env = env_from(&[("OLLAMA_BASE_URL", "http://192.168.1.5:11434/v1/")]);
        let (base, _) = resolve_compat(CompatFamily::Ollama, &env).unwrap();
        assert_eq!(base, "http://192.168.1.5:11434/v1");

        for (family, env_name) in [
            (CompatFamily::OpenRouter, "OPENROUTER_API_KEY"),
            (CompatFamily::DeepSeek, "DEEPSEEK_API_KEY"),
            (CompatFamily::OpenAi, "OPENAI_API_KEY"),
        ] {
            let error = resolve_compat(family, &empty).unwrap_err();
            assert_eq!(error.code, "missing_key");
            assert!(error.message.contains(env_name), "{}", error.message);

            let env = env_from(&[(env_name, "k")]);
            let (_, key) = resolve_compat(family, &env).unwrap();
            assert_eq!(key.as_deref(), Some("k"));
        }
    }

    #[test]
    fn sse_lines_parse_deltas_done_and_errors() {
        let chunk_line = format!(
            "data: {}",
            json!({"choices": [{"delta": {"content": "Ahoj"}}]})
        );
        match parse_sse_line(&chunk_line) {
            SseLine::Chunk(text) => assert_eq!(text, "Ahoj"),
            _ => panic!("expected chunk"),
        }
        match parse_sse_line("data: [DONE]") {
            SseLine::Done => {}
            _ => panic!("expected done"),
        }
        match parse_sse_line(": keep-alive") {
            SseLine::Ignore => {}
            _ => panic!("expected ignore for SSE comment"),
        }
        match parse_sse_line("data: {\"choices\":[{\"delta\":{}}]}") {
            SseLine::Ignore => {}
            _ => panic!("expected ignore for empty delta"),
        }
        match parse_sse_line("data: {\"error\":{\"message\":\"příliš mnoho požadavků\"}}") {
            SseLine::Error(error) => {
                assert_eq!(error.code, "model_error");
                assert!(error.message.contains("příliš mnoho požadavků"));
            }
            _ => panic!("expected error line"),
        }
        // CRLF line endings are tolerated.
        match parse_sse_line(&format!("{chunk_line}\r")) {
            SseLine::Chunk(text) => assert_eq!(text, "Ahoj"),
            _ => panic!("expected chunk with CRLF"),
        }
    }

    #[tokio::test]
    async fn openai_compat_sse_stream_yields_delta_chunks() {
        use axum::routing::post;
        use axum::Router;

        let app = Router::new().route(
            "/v1/chat/completions",
            post(|| async {
                let event1 = json!({"choices": [{"delta": {"content": "say \"A"}}]}).to_string();
                let event2 = json!({"choices": [{"delta": {"content": "hoj\""}}]}).to_string();
                let event3 =
                    json!({"choices": [{"delta": {"content": "\ndone \"\""}}]}).to_string();
                let body = format!(
                    ": keep-alive\n\ndata: {event1}\n\ndata: {event2}\n\ndata: {event3}\n\ndata: [DONE]\n\n"
                );
                ([("content-type", "text/event-stream")], body)
            }),
        );
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind mock");
        let addr = listener.local_addr().expect("mock addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let stream = open_chat_stream(
            reqwest::Client::new(),
            format!("http://{addr}/v1/chat/completions"),
            Some("test-key".to_string()),
            "test-model".to_string(),
            "prompt".to_string(),
            "openai-compatible:test-model".to_string(),
        )
        .await;
        let items = collect_plan(stream).await;
        let chunks: Vec<String> = items
            .into_iter()
            .map(|item| item.expect("sse chunk"))
            .collect();
        assert_eq!(
            chunks,
            vec!["say \"A".to_string(), "hoj\"".to_string(), "\ndone \"\"".to_string()]
        );

        server.abort();
    }

    #[tokio::test]
    async fn openai_compat_http_error_becomes_model_error() {
        use axum::http::StatusCode;
        use axum::routing::post;
        use axum::Router;

        let app = Router::new().route(
            "/v1/chat/completions",
            post(|| async { (StatusCode::UNAUTHORIZED, "invalid api key") }),
        );
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind mock");
        let addr = listener.local_addr().expect("mock addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let stream = open_chat_stream(
            reqwest::Client::new(),
            format!("http://{addr}/v1/chat/completions"),
            Some("bad-key".to_string()),
            "test-model".to_string(),
            "prompt".to_string(),
            "openai:test-model".to_string(),
        )
        .await;
        let items = collect_plan(stream).await;
        assert_eq!(items.len(), 1);
        let error = items[0].as_ref().unwrap_err();
        assert_eq!(error.code, "model_error");
        assert!(error.message.contains("HTTP 401"), "{}", error.message);
        assert!(error.message.contains("invalid api key"), "{}", error.message);

        server.abort();
    }

    #[test]
    fn opencode_http_errors_include_status_and_body_fields() {
        let body = r#"{"_tag":"ProviderRequestError","providerID":"deepseek","reason":"rate_limit","message":"Příliš mnoho požadavků"}"#;
        let error = opencode_http_error(429, body);
        assert_eq!(error.code, "model_error");
        assert!(error.message.contains("HTTP 429"), "{}", error.message);
        assert!(error.message.contains("ProviderRequestError"));
        assert!(error.message.contains("rate_limit"));
        assert!(error.message.contains("Příliš mnoho požadavků"));

        let error = opencode_http_error(500, "plain failure body");
        assert_eq!(error.code, "model_error");
        assert!(error.message.contains("HTTP 500"));
        assert!(error.message.contains("plain failure body"));
    }

    #[tokio::test]
    async fn opencode_planner_missing_password_file_is_opencode_auth() {
        let missing = std::env::temp_dir().join(format!(
            "pilot-brain-test-no-opencode-{}.json",
            std::process::id()
        ));
        let planner = OpenCodePlanner::new(
            "http://127.0.0.1:1",
            missing,
            "deepseek",
            "deepseek-flash",
        );
        assert_eq!(Planner::name(&planner), "opencode:deepseek/deepseek-flash");
        let items = collect_plan(planner.plan(plan_request("ahoj"))).await;
        assert_eq!(items.len(), 1);
        let error = items[0].as_ref().unwrap_err();
        assert_eq!(error.code, "opencode_auth");
        assert!(error.message.contains("OpenCode"), "{}", error.message);
        assert!(error.message.contains("service.json"), "{}", error.message);
    }

    #[test]
    fn preflight_messages_cover_all_providers() {
        let missing = std::env::temp_dir().join(format!(
            "pilot-brain-test-preflight-missing-{}.json",
            std::process::id()
        ));
        let empty = env_from(&[]);

        assert_eq!(
            preflight_provider_with("fake:demo", "http://127.0.0.1:1", &missing, &empty)
                .unwrap(),
            "fake:demo (offline demo)"
        );

        let auto_missing =
            preflight_provider_with("auto", "http://127.0.0.1:1", &missing, &empty).unwrap();
        assert!(auto_missing.contains("fake:demo"), "{auto_missing}");
        assert!(auto_missing.contains("OpenCode"), "{auto_missing}");

        let opencode_missing =
            preflight_provider_with("opencode:deepseek/deepseek-flash", "http://127.0.0.1:1", &missing, &empty)
                .unwrap_err();
        assert!(opencode_missing.to_string().contains("OpenCode"));

        let missing_base =
            preflight_provider_with("openai-compatible:local", "http://127.0.0.1:1", &missing, &empty)
                .unwrap_err();
        assert!(missing_base.to_string().contains("PILOT_OPENAI_BASE_URL"));

        let env = env_from(&[("PILOT_OPENAI_BASE_URL", "http://127.0.0.1:1234/v1")]);
        let ok = preflight_provider_with("openai-compatible:local", "http://127.0.0.1:1", &missing, &env)
            .unwrap();
        assert!(ok.contains("openai-compatible:local"), "{ok}");
        assert!(ok.contains("127.0.0.1:1234"), "{ok}");

        let ok = preflight_provider_with("ollama:qwen3", "http://127.0.0.1:1", &missing, &empty)
            .unwrap();
        assert!(ok.contains("ollama:qwen3"), "{ok}");
        assert!(ok.contains("127.0.0.1:11434"), "{ok}");

        for (spec, env_name) in [
            ("openrouter:meta/llama", "OPENROUTER_API_KEY"),
            ("deepseek:deepseek-chat", "DEEPSEEK_API_KEY"),
            ("openai:gpt-5", "OPENAI_API_KEY"),
        ] {
            let error =
                preflight_provider_with(spec, "http://127.0.0.1:1", &missing, &empty).unwrap_err();
            assert!(error.to_string().contains(env_name), "{spec}: {error}");

            let env = env_from(&[(env_name, "test-key")]);
            let ok = preflight_provider_with(spec, "http://127.0.0.1:1", &missing, &env).unwrap();
            assert!(ok.contains(spec), "{ok}");
        }

        assert!(preflight_provider_with("bogus", "http://127.0.0.1:1", &missing, &empty).is_err());
    }

    #[test]
    fn compat_preflight_with_missing_openrouter_key() {
        // The public preflight delegates to this path; avoid relying on the
        // process environment by exercising the pure helper.
        let empty = env_from(&[]);
        let error = compat_preflight_text(CompatFamily::OpenRouter, "x", &empty).unwrap_err();
        assert!(error.to_string().contains("OPENROUTER_API_KEY"));
    }

    struct TempPassword(PathBuf);

    impl TempPassword {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "pilot-brain-test-{tag}-{}.json",
                std::process::id()
            ));
            std::fs::write(&path, r#"{"password":"tajne-heslo"}"#).expect("write temp password");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempPassword {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[tokio::test]
    async fn preflight_auto_reports_opencode_when_port_is_open() {
        let password = TempPassword::new("preflight-auto");
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind listener");
        let port = listener.local_addr().expect("local addr").port();
        let url = format!("http://127.0.0.1:{port}");

        let empty = env_from(&[]);
        let message = preflight_provider_with("auto", &url, password.path(), &empty).unwrap();
        assert!(message.contains("opencode:deepseek/deepseek-flash"), "{message}");
        assert!(message.contains(&url), "{message}");

        let env = env_from(&[("PILOT_OPENCODE_MODEL", "acme/model-x")]);
        let message = preflight_provider_with("auto", &url, password.path(), &env).unwrap();
        assert!(message.contains("opencode:acme/model-x"), "{message}");

        let message =
            preflight_provider_with("opencode:acme/model-x", &url, password.path(), &empty)
                .unwrap();
        assert!(message.contains("opencode:acme/model-x"), "{message}");

        drop(listener);
    }

    #[tokio::test]
    async fn opencode_planner_reports_unreachable_when_service_is_down() {
        let password = TempPassword::new("opencode-unreachable");
        let planner = OpenCodePlanner::new(
            "http://127.0.0.1:1",
            password.path().to_path_buf(),
            "deepseek",
            "deepseek-flash",
        );
        let items = collect_plan(planner.plan(plan_request("ahoj"))).await;
        assert_eq!(items.len(), 1);
        let error = items[0].as_ref().unwrap_err();
        assert_eq!(error.code, "opencode_unreachable");
        assert!(error.message.contains("OpenCode"), "{}", error.message);
    }

    #[test]
    fn read_opencode_password_rejects_bad_files() {
        let missing = std::env::temp_dir().join(format!(
            "pilot-brain-test-no-such-file-{}.json",
            std::process::id()
        ));
        let error = read_opencode_password(&missing).unwrap_err();
        assert_eq!(error.code, "opencode_auth");
        assert!(error.message.contains("service.json"), "{}", error.message);

        let bad = TempPassword::new("bad-json");
        std::fs::write(bad.path(), "not json").expect("write bad json");
        let error = read_opencode_password(bad.path()).unwrap_err();
        assert_eq!(error.code, "opencode_auth");
    }
}
