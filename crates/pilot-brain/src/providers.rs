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
use pilot_protocol::{ElementInfo, FrameImage};
use serde_json::{json, Value};

use crate::prompt::{build_prompt, build_prompt_with_frames, SYSTEM_PROMPT};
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
    /// OpenCode model, optionally with a reasoning-effort variant
    /// (`opencode:provider/model#low`, `#high`, `#max`, …).
    OpenCode {
        provider: String,
        model: String,
        variant: Option<String>,
    },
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
            ProviderSpec::OpenCode {
                provider,
                model,
                variant,
            } => match variant {
                Some(variant) => format!("opencode:{provider}/{model}#{variant}"),
                None => format!("opencode:{provider}/{model}"),
            },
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
        let Some((provider, model_and_variant)) = rest.split_once('/') else {
            return Err(BrainError::msg(format!(
                "Provider opencode potřebuje tvar opencode:<provider>/<model>[#variant], např. \
                 opencode:deepseek/deepseek-flash#low (dostal jsem `{trimmed}`)."
            )));
        };
        let provider = provider.trim();
        let (model, variant) = match model_and_variant.split_once('#') {
            Some((model, variant)) => {
                let variant = variant.trim();
                if variant.is_empty() || variant.contains('#') {
                    return Err(BrainError::msg(format!(
                        "Neplatný variant effortu v `{trimmed}`. Použij opencode:<provider>/<model>#<variant>, \
                         např. opencode:deepseek/deepseek-flash#low."
                    )));
                }
                (model.trim(), Some(variant.to_string()))
            }
            None => (model_and_variant.trim(), None),
        };
        if provider.is_empty()
            || provider.contains('#')
            || model.is_empty()
            || model.contains('#')
        {
            return Err(BrainError::msg(format!(
                "Provider opencode potřebuje neprázdné <provider> i <model>, např. \
                 opencode:deepseek/deepseek-flash#low (dostal jsem `{trimmed}`)."
            )));
        }
        return Ok(ProviderSpec::OpenCode {
            provider: provider.to_string(),
            model: model.to_string(),
            variant,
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
/// element table, task list and screenshot frames into the prompt.
pub trait PlanBackend: Send + Sync {
    fn name(&self) -> String;
    fn plan_turn(
        &self,
        request: PlanRequest,
        elements: Vec<ElementInfo>,
        tasks_summary: String,
        frames: Vec<FrameImage>,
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

    if tokens
        .iter()
        .any(|token| matches!(*token, "ahoj" | "hello" | "hi"))
    {
        return "say \"Ahoj! Jsem Pilot.\"\ndone \"\"\n".to_string();
    }
    if lower.contains("scroll") || lower.contains("roluj") {
        // Positive DY scrolls up, negative DY scrolls down (matches instant.rs).
        let dy = if tokens.contains(&"up") || lower.contains("nahoru") {
            3
        } else {
            -3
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
        _frames: Vec<FrameImage>,
    ) -> PlanStream {
        Planner::plan(self, request)
    }
}

// ---------------------------------------------------------------- opencode

/// Local OpenCode service. Text-only turns use `/api/experimental/generate/text`;
/// vision turns create a session, prompt it with screenshot files and poll the
/// session messages (the same flow as the Python `vision.Citac`).
pub struct OpenCodePlanner {
    spec: String,
    provider_id: String,
    model_id: String,
    variant: Option<String>,
    url: String,
    password_file: PathBuf,
    client: reqwest::Client,
    vision_timeout: Duration,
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
            variant: None,
            url: url.trim_end_matches('/').to_string(),
            password_file,
            client,
            vision_timeout: Duration::from_secs(90),
        }
    }

    /// Select a reasoning-effort variant (`low`, `high`, `max`, …) for every
    /// request, including vision sessions.
    pub fn with_variant(mut self, variant: Option<String>) -> Self {
        self.variant = variant.clone();
        self.spec = match variant {
            Some(variant) => format!(
                "opencode:{}/{}#{variant}",
                self.provider_id, self.model_id
            ),
            None => format!("opencode:{}/{}", self.provider_id, self.model_id),
        };
        self
    }

    /// Override how long vision turns wait for the model's reply (default 90 s).
    pub fn with_vision_timeout(mut self, timeout: Duration) -> Self {
        self.vision_timeout = timeout;
        self
    }

    fn generate(&self, prompt: String) -> PlanStream {
        let base = self.url.clone();
        let endpoint = format!("{base}/api/experimental/generate/text");
        let password_file = self.password_file.clone();
        let provider_id = self.provider_id.clone();
        let model_id = self.model_id.clone();
        let variant = self.variant.clone();
        let client = self.client.clone();

        let future = async move {
            let password = read_opencode_password(&password_file)?;
            let body = json!({
                "prompt": prompt,
                "model": opencode_model_json(&provider_id, &model_id, variant.as_deref()),
            });
            let response = client
                .post(&endpoint)
                .basic_auth("opencode", Some(password))
                .json(&body)
                .send()
                .await
                .map_err(|error| opencode_unreachable(&base, &error))?;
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

    fn generate_vision(&self, prompt: String, frames: Vec<FrameImage>) -> PlanStream {
        let base = self.url.clone();
        let password_file = self.password_file.clone();
        let provider_id = self.provider_id.clone();
        let model_id = self.model_id.clone();
        let variant = self.variant.clone();
        let client = self.client.clone();
        let poll_interval = Duration::from_millis(150);
        let timeout = self.vision_timeout;

        let future = async move {
            let password = read_opencode_password(&password_file)?;

            // Temp files are removed when this guard drops (success or error).
            struct TempFiles(Vec<PathBuf>);
            impl Drop for TempFiles {
                fn drop(&mut self) {
                    for path in &self.0 {
                        let _ = std::fs::remove_file(path);
                    }
                }
            }

            let mut temp_files = TempFiles(Vec::new());
            let mut files = Vec::with_capacity(frames.len());
            for (index, frame) in frames.iter().enumerate() {
                let file_number = index + 1;
                let ext = match frame.mime.trim().to_ascii_lowercase().as_str() {
                    "image/png" => "png",
                    "image/jpg" | "image/jpeg" | "" => "jpg",
                    other => {
                        return Err(PlannerError::new(
                            "bad_frame",
                            format!(
                                "Nepodporovaný typ snímku `{other}` (podporuji image/jpeg a image/png)."
                            ),
                        ))
                    }
                };
                let data = decode_frame_base64(&frame.data_base64)?;
                // Crops share the monitor number with the full frame, so give
                // them their own temp filename (never overwrite the full frame).
                let file_name =
                    vision_temp_filename(std::process::id(), frame, index, ext);
                let number = if frame.monitor == 0 {
                    file_number as u32
                } else {
                    frame.monitor
                };
                let path = std::env::temp_dir().join(file_name);
                std::fs::write(&path, &data).map_err(|error| {
                    PlannerError::new(
                        "vision_file",
                        format!(
                            "Nepodařilo se zapsat snímek obrazovky do {}: {error}",
                            path.display()
                        ),
                    )
                })?;
                let uri = file_uri(&path);
                temp_files.0.push(path);
                let name = if frame.crop.is_some() {
                    format!("vyrez-{file_number}.{ext}")
                } else {
                    format!("monitor-{number}.{ext}")
                };
                files.push(json!({
                    "uri": uri,
                    "source": { "type": "uri", "uri": uri },
                    "name": name,
                }));
            }

            // 1. Create a vision session.
            let session_url = format!("{base}/api/session");
            let create_body = json!({
                "title": "Pilot vision",
                "model": opencode_model_json(&provider_id, &model_id, variant.as_deref()),
            });
            let response = client
                .post(&session_url)
                .basic_auth("opencode", Some(&password))
                .json(&create_body)
                .send()
                .await
                .map_err(|error| opencode_unreachable(&base, &error))?;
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
                    format!(
                        "OpenCode vrátil neplatnou odpověď při vytváření vision session: {error}"
                    ),
                )
            })?;
            let session_id = payload
                .get("data")
                .and_then(|data| data.get("id"))
                .or_else(|| payload.get("id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .ok_or_else(|| {
                    PlannerError::new(
                        "model_error",
                        "OpenCode nevytvořil vision session (v odpovědi chybí id).",
                    )
                })?
                .to_string();

            // 2. Send the prompt together with the screenshot files.
            let prompt_url = format!("{base}/api/session/{session_id}/prompt");
            let prompt_body = json!({ "text": prompt, "files": files });
            let response = client
                .post(&prompt_url)
                .basic_auth("opencode", Some(&password))
                .json(&prompt_body)
                .send()
                .await
                .map_err(|error| opencode_unreachable(&base, &error))?;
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

            // 3. Poll session messages until the assistant produces text.
            let message_url = format!("{base}/api/session/{session_id}/message");
            let started = std::time::Instant::now();
            loop {
                tokio::time::sleep(poll_interval).await;
                let response = client
                    .get(&message_url)
                    .basic_auth("opencode", Some(&password))
                    .send()
                    .await
                    .map_err(|error| opencode_unreachable(&base, &error))?;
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
                        format!("OpenCode vrátil neplatnou odpověď se zprávami: {error}"),
                    )
                })?;
                match find_assistant_reply(&payload) {
                    Some(AssistantReply::Text(text)) => return Ok(text),
                    Some(AssistantReply::Error(message)) => {
                        return Err(PlannerError::new(
                            "model_error",
                            format!("Model vrátil chybu: {message}"),
                        ))
                    }
                    None => {}
                }
                if started.elapsed() >= timeout {
                    return Err(PlannerError::new("model_error", "model neodpověděl včas"));
                }
            }
        };

        Box::pin(stream::once(future))
    }
}

/// JSON model reference accepted by OpenCode (`generate/text` and session
/// create/prompt-switch). The optional `variant` picks the reasoning effort
/// (for example `none`, `low`, `high`, `max`).
fn opencode_model_json(provider_id: &str, model_id: &str, variant: Option<&str>) -> Value {
    let mut model = json!({ "providerID": provider_id, "id": model_id });
    if let Some(variant) = variant.map(str::trim).filter(|variant| !variant.is_empty()) {
        model["variant"] = Value::String(variant.to_string());
    }
    model
}

/// Extract the available reasoning-effort variant ids for one OpenCode model
/// from a `/api/model` payload.
pub fn parse_model_variants(payload: &Value, provider_id: &str, model_id: &str) -> Vec<String> {
    let items = payload
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| payload.as_array())
        .map(Vec::as_slice)
        .unwrap_or_default();
    let Some(model) = items.iter().find(|item| {
        let item_provider = item
            .get("providerID")
            .or_else(|| item.get("providerId"))
            .and_then(Value::as_str);
        let item_model = item
            .get("modelID")
            .or_else(|| item.get("id"))
            .and_then(Value::as_str);
        item_provider == Some(provider_id) && item_model == Some(model_id)
    }) else {
        return Vec::new();
    };
    let mut variants: Vec<String> = model
        .get("variants")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|variant| variant.get("id").and_then(Value::as_str))
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    variants.dedup();
    variants
}

/// Pick the fast and deep reasoning-effort variants available for a model:
/// fast prefers `none` (thinking disabled — much faster for simple turns),
/// then `low`; deep prefers `max` then `high`. Returns `(fast, deep)`; either
/// side is `None` when the model has no matching variant.
pub fn choose_effort_variants(variants: &[String]) -> (Option<String>, Option<String>) {
    let find = |preferred: &[&str]| {
        preferred.iter().find_map(|wanted| {
            variants
                .iter()
                .find(|variant| variant.eq_ignore_ascii_case(wanted))
                .cloned()
        })
    };
    let fast = find(&["none", "low", "minimal"]);
    let deep = find(&["max", "high"]);
    match (fast, deep) {
        (Some(fast), Some(deep)) if fast.eq_ignore_ascii_case(&deep) => (None, Some(deep)),
        other => other,
    }
}

/// Read the available variants for one model from the local OpenCode service.
/// Returns an empty list when the model is unknown or lists no variants.
pub async fn opencode_model_variants(
    opencode_url: &str,
    password_file: &Path,
    provider_id: &str,
    model_id: &str,
) -> Result<Vec<String>, PlannerError> {
    let password = read_opencode_password(password_file)?;
    let base = opencode_url.trim_end_matches('/');
    let url = format!("{base}/api/model");
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(20))
        .no_proxy()
        .build()
        .map_err(|error| PlannerError::new("opencode_unreachable", error.to_string()))?;
    let response = client
        .get(&url)
        .basic_auth("opencode", Some(password))
        .send()
        .await
        .map_err(|error| opencode_unreachable(base, &error))?;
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
            format!("OpenCode vrátil neplatný seznam modelů: {error}"),
        )
    })?;
    Ok(parse_model_variants(&payload, provider_id, model_id))
}

fn opencode_unreachable(base: &str, error: &reqwest::Error) -> PlannerError {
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
}

/// Turn a local path string into a `file://` URI (Windows `C:\…` → `file:///C:/…`).
fn file_uri_from_path_str(raw: &str) -> String {
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') {
        format!("file://{normalized}")
    } else {
        format!("file:///{normalized}")
    }
}

fn file_uri(path: &Path) -> String {
    file_uri_from_path_str(&path.to_string_lossy())
}

fn decode_frame_base64(data: &str) -> Result<Vec<u8>, PlannerError> {
    use base64::Engine as _;
    let compact: String = data.chars().filter(|ch| !ch.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(&compact)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&compact))
        .map_err(|error| {
            PlannerError::new(
                "bad_frame",
                format!("Snímek obrazovky není platná base64: {error}"),
            )
        })
}

enum AssistantReply {
    Text(String),
    Error(String),
}

/// Extract the first assistant reply with text (or an error) from an OpenCode
/// `/api/session/{id}/message` payload. The payload may be a list, `{"data": [...]}`,
/// or `{"data": {"messages": [...]}}`.
fn find_assistant_reply(payload: &Value) -> Option<AssistantReply> {
    let messages: Vec<&Value> = match payload {
        Value::Array(items) => items.iter().collect(),
        _ => match payload.get("data") {
            Some(Value::Array(items)) => items.iter().collect(),
            Some(Value::Object(data)) => data
                .get("messages")
                .and_then(Value::as_array)
                .map(|items| items.iter().collect())
                .unwrap_or_default(),
            _ => payload
                .get("messages")
                .and_then(Value::as_array)
                .map(|items| items.iter().collect())
                .unwrap_or_default(),
        },
    };
    for message in messages {
        if message.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        if let Some(error) = message.get("error").filter(|error| !error.is_null()) {
            let text = error
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| error.as_str())
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .unwrap_or("model selhal");
            return Some(AssistantReply::Error(text.to_string()));
        }
        // Wait until the assistant message is complete: OpenCode streams the
        // message in place (with `time` but no `time.completed` / `finish`).
        // Mock payloads without any timing/finish fields count as complete.
        let has_timing = message.get("time").is_some();
        let completed_by_time = message
            .pointer("/time/completed")
            .map(|value| !value.is_null())
            .unwrap_or(!has_timing);
        let completed_by_finish = message
            .get("finish")
            .map(|value| !value.is_null())
            .unwrap_or(false);
        if !(completed_by_time || completed_by_finish) {
            continue;
        }
        // Only the visible answer casts; OpenCode puts model reasoning in a
        // separate `reasoning` cast that must never reach the plan parser.
        let text = message
            .get("content")
            .and_then(Value::as_array)
            .map(|casts| {
                casts
                    .iter()
                    .filter(|cast| {
                        matches!(
                            cast.get("type").and_then(Value::as_str),
                            Some("text") | None
                        )
                    })
                    .filter_map(|cast| cast.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let text = text.trim();
        if !text.is_empty() {
            return Some(AssistantReply::Text(text.to_string()));
        }
    }
    None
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
        frames: Vec<FrameImage>,
    ) -> PlanStream {
        let prompt =
            build_prompt_with_frames(&request, &elements, &tasks_summary, request.mode, &frames);
        if frames.is_empty() {
            self.generate(prompt)
        } else {
            self.generate_vision(prompt, frames)
        }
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
        format!("Chybí klíč k modelu. Nastav proměnnou {env_name}, nebo spusť demo (fake:demo)."),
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
            let base =
                get("OLLAMA_BASE_URL").unwrap_or_else(|| "http://127.0.0.1:11434/v1".to_string());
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

/// Temp-file base name for one vision frame. Full frames keep the historical
/// `pilot-vision-<pid>-<monitor>.<ext>` name; inspected crops (which share the
/// monitor number with their full frame) get a unique `-crop-<n>` suffix so
/// they never overwrite the full frame's temp file.
fn vision_temp_filename(pid: u32, frame: &FrameImage, index: usize, ext: &str) -> String {
    let file_number = index + 1;
    let number = if frame.monitor == 0 {
        file_number as u32
    } else {
        frame.monitor
    };
    if frame.crop.is_some() {
        format!("pilot-vision-{pid}-{number}-crop-{file_number}.{ext}")
    } else {
        format!("pilot-vision-{pid}-{number}.{ext}")
    }
}

fn chat_request_body(model: &str, prompt: &str, frames: &[FrameImage]) -> Value {
    let user_content = if frames.is_empty() {
        json!(prompt)
    } else {
        let mut parts = Vec::with_capacity(frames.len() + 1);
        parts.push(json!({ "type": "text", "text": prompt }));
        for frame in frames {
            let mime = frame.mime.trim();
            let mime = if mime.is_empty() { "image/jpeg" } else { mime };
            parts.push(json!({
                "type": "image_url",
                "image_url": { "url": format!("data:{mime};base64,{}", frame.data_base64) },
            }));
        }
        Value::Array(parts)
    };
    json!({
        "model": model,
        "stream": true,
        "temperature": 0,
        "messages": [
            { "role": "system", "content": SYSTEM_PROMPT },
            { "role": "user", "content": user_content },
        ],
    })
}

async fn open_chat_stream(
    client: reqwest::Client,
    url: String,
    api_key: Option<String>,
    model: String,
    prompt: String,
    frames: Vec<FrameImage>,
    label: String,
) -> PlanStream {
    let body = chat_request_body(&model, &prompt, &frames);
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
            format!("Model {label} vrátil HTTP {}: {detail}", status.as_u16()),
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

    fn stream_chat(&self, prompt: String, frames: Vec<FrameImage>) -> PlanStream {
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
            frames,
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
        self.stream_chat(prompt, Vec::new())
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
        frames: Vec<FrameImage>,
    ) -> PlanStream {
        let prompt =
            build_prompt_with_frames(&request, &elements, &tasks_summary, request.mode, &frames);
        self.stream_chat(prompt, frames)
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
        ProviderSpec::OpenCode {
            provider,
            model,
            variant,
        } => Ok(Arc::new(
            OpenCodePlanner::new(
                opencode_url,
                opencode_password_file.to_path_buf(),
                &provider,
                &model,
            )
            .with_variant(variant),
        )),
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
    let (base, key) =
        resolve_compat(family, env).map_err(|error| BrainError::msg(error.message))?;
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
        ProviderSpec::OpenCode {
            provider,
            model,
            variant,
        } => {
            read_opencode_password(password_file)
                .map_err(|error| BrainError::msg(error.message))?;
            tcp_reachable(opencode_url).map_err(|error| {
                BrainError::msg(format!(
                    "{error} Zkontroluj, že běží desktopová aplikace OpenCode."
                ))
            })?;
            let variant_suffix = variant
                .map(|variant| format!("#{variant}"))
                .unwrap_or_default();
            Ok(format!(
                "opencode:{provider}/{model}{variant_suffix} (OpenCode na {opencode_url} je dostupné, přihlášení z {} je v pořádku)",
                password_file.display()
            ))
        }
        ProviderSpec::OpenAiCompatible { model } => {
            compat_preflight_text(CompatFamily::OpenAiCompatible, &model, env)
        }
        ProviderSpec::Ollama { model } => compat_preflight_text(CompatFamily::Ollama, &model, env),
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
            autonomy: pilot_protocol::AutonomySettings::default(),
            previous_outcomes: Vec::new(),
            active_app: None,
            app_notes: Vec::new(),
            user_followups: Vec::new(),
            knowledge: Vec::new(),
            knowledge_total: 0,
            knowledge_categories: Vec::new(),
            automations_summary: String::new(),
        }
    }

    #[test]
    fn vision_temp_file_names_keep_full_frame_and_crop_distinct() {
        let full = FrameImage {
            monitor: 1,
            monitors: 2,
            width: 1920,
            height: 1080,
            mime: "image/jpeg".into(),
            data_base64: "AAAA".into(),
            crop: None,
        };
        let crop = FrameImage {
            monitor: 1,
            monitors: 2,
            width: 1035,
            height: 180,
            mime: "image/jpeg".into(),
            data_base64: "BBBB".into(),
            crop: Some(pilot_protocol::FrameCrop {
                x: 380,
                y: 860,
                width: 345,
                height: 60,
            }),
        };
        let full_name = vision_temp_filename(42, &full, 0, "jpg");
        let crop_name = vision_temp_filename(42, &crop, 1, "jpg");
        assert_eq!(full_name, "pilot-vision-42-1.jpg");
        assert_eq!(crop_name, "pilot-vision-42-1-crop-2.jpg");
        assert_ne!(full_name, crop_name);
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
                model: "deepseek-flash".into(),
                variant: None
            }
        );
        assert_eq!(
            parse_provider_spec("opencode:deepseek/deepseek-flash#low")
                .unwrap()
                .canonical(),
            "opencode:deepseek/deepseek-flash#low"
        );
        assert_eq!(
            parse_provider_spec("opencode:deepseek/deepseek-flash#max").unwrap(),
            ProviderSpec::OpenCode {
                provider: "deepseek".into(),
                model: "deepseek-flash".into(),
                variant: Some("max".into())
            }
        );
        assert_eq!(
            parse_provider_spec("opencode:openrouter/anthropic/claude-3.5").unwrap(),
            ProviderSpec::OpenCode {
                provider: "openrouter".into(),
                model: "anthropic/claude-3.5".into(),
                variant: None
            }
        );
        // A `#variant` suffix works even when the model id itself has slashes.
        assert_eq!(
            parse_provider_spec("opencode:openrouter/anthropic/claude-3.5#high")
                .unwrap()
                .canonical(),
            "opencode:openrouter/anthropic/claude-3.5#high"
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
            parse_provider_spec("deepseek:deepseek-chat")
                .unwrap()
                .canonical(),
            "deepseek:deepseek-chat"
        );
        assert_eq!(
            parse_provider_spec("openai-compatible:local-model")
                .unwrap()
                .canonical(),
            "openai-compatible:local-model"
        );
        assert_eq!(
            parse_provider_spec("openai:gpt-5").unwrap().canonical(),
            "openai:gpt-5"
        );
    }

    #[test]
    fn opencode_model_json_includes_optional_variant() {
        assert_eq!(
            opencode_model_json("deepseek", "deepseek-flash", None),
            json!({ "providerID": "deepseek", "id": "deepseek-flash" })
        );
        assert_eq!(
            opencode_model_json("deepseek", "deepseek-flash", Some("max")),
            json!({
                "providerID": "deepseek",
                "id": "deepseek-flash",
                "variant": "max"
            })
        );
        assert_eq!(
            opencode_model_json("deepseek", "deepseek-flash", Some("  ")),
            json!({ "providerID": "deepseek", "id": "deepseek-flash" })
        );
        // The variant changes the canonical planner name (visible in traces).
        let planner = OpenCodePlanner::new(
            "http://127.0.0.1:1",
            PathBuf::from("missing.json"),
            "deepseek",
            "deepseek-flash",
        )
        .with_variant(Some("low".into()));
        assert_eq!(Planner::name(&planner), "opencode:deepseek/deepseek-flash#low");
    }

    #[test]
    fn model_variants_parse_from_opencode_model_list() {
        let payload = json!({
            "data": [
                { "providerID": "deepseek", "id": "other-model", "variants": [] },
                {
                    "providerID": "deepseek",
                    "id": "deepseek-flash",
                    "modelID": "deepseek-flash",
                    "variants": [
                        { "id": "none" },
                        { "id": "low" },
                        { "id": "high" },
                        { "id": "max" }
                    ]
                }
            ]
        });
        assert_eq!(
            parse_model_variants(&payload, "deepseek", "deepseek-flash"),
            vec!["none", "low", "high", "max"]
        );
        assert!(parse_model_variants(&payload, "deepseek", "missing").is_empty());
        assert!(parse_model_variants(&json!({}), "deepseek", "deepseek-flash").is_empty());

        // Fast prefers thinking-disabled `none` for speed; deep prefers `max`.
        assert_eq!(
            choose_effort_variants(&["none".into(), "low".into(), "high".into(), "max".into()]),
            (Some("none".into()), Some("max".into()))
        );
        // Without `none`, fall back to `low`; without `max`, fall back to `high`.
        assert_eq!(
            choose_effort_variants(&["low".into(), "high".into()]),
            (Some("low".into()), Some("high".into()))
        );
        assert_eq!(
            choose_effort_variants(&["none".into(), "high".into()]),
            (Some("none".into()), Some("high".into()))
        );
        // No variants -> no derived tiers.
        assert_eq!(choose_effort_variants(&[]), (None, None));
        assert_eq!(
            choose_effort_variants(&["high".into()]),
            (None, Some("high".into()))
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
            "opencode:provider/model#",
            "opencode:provider/model#low#max",
            "opencode:provider#x/model",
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
        assert!(fake_case("Ahoj")
            .await
            .contains("say \"Ahoj! Jsem Pilot.\""));
        assert!(fake_case("hello").await.contains("done \"\""));
        assert!(fake_case("scroll down")
            .await
            .contains("scroll 960 540 0 -3"));
        assert!(fake_case("roluj nahoru")
            .await
            .contains("scroll 960 540 0 3"));
        assert!(fake_case("klikni na tlačítko")
            .await
            .contains("click 640 360"));
        assert!(fake_case("click here").await.contains("done \"Kliknuto.\""));
        assert!(fake_case("napiš text")
            .await
            .contains("type \"Ahoj z Pilota\""));
        assert!(fake_case("type text").await.contains("done \"Napsáno.\""));
        let default = fake_case("kolik je hodin?").await;
        assert!(
            default.contains("say \"Rozumím: kolik je hodin?\""),
            "{default}"
        );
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
        assert!(
            text.contains("say \"Rozumím: řekni \\\"test\\\"\""),
            "{text}"
        );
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
            Vec::new(),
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
            vec![
                "say \"A".to_string(),
                "hoj\"".to_string(),
                "\ndone \"\"".to_string()
            ]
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
            Vec::new(),
            "openai:test-model".to_string(),
        )
        .await;
        let items = collect_plan(stream).await;
        assert_eq!(items.len(), 1);
        let error = items[0].as_ref().unwrap_err();
        assert_eq!(error.code, "model_error");
        assert!(error.message.contains("HTTP 401"), "{}", error.message);
        assert!(
            error.message.contains("invalid api key"),
            "{}",
            error.message
        );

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
        let planner =
            OpenCodePlanner::new("http://127.0.0.1:1", missing, "deepseek", "deepseek-flash");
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
            preflight_provider_with("fake:demo", "http://127.0.0.1:1", &missing, &empty).unwrap(),
            "fake:demo (offline demo)"
        );

        let auto_missing =
            preflight_provider_with("auto", "http://127.0.0.1:1", &missing, &empty).unwrap();
        assert!(auto_missing.contains("fake:demo"), "{auto_missing}");
        assert!(auto_missing.contains("OpenCode"), "{auto_missing}");

        let opencode_missing = preflight_provider_with(
            "opencode:deepseek/deepseek-flash",
            "http://127.0.0.1:1",
            &missing,
            &empty,
        )
        .unwrap_err();
        assert!(opencode_missing.to_string().contains("OpenCode"));

        let missing_base = preflight_provider_with(
            "openai-compatible:local",
            "http://127.0.0.1:1",
            &missing,
            &empty,
        )
        .unwrap_err();
        assert!(missing_base.to_string().contains("PILOT_OPENAI_BASE_URL"));

        let env = env_from(&[("PILOT_OPENAI_BASE_URL", "http://127.0.0.1:1234/v1")]);
        let ok = preflight_provider_with(
            "openai-compatible:local",
            "http://127.0.0.1:1",
            &missing,
            &env,
        )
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
        assert!(
            message.contains("opencode:deepseek/deepseek-flash"),
            "{message}"
        );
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

    // ------------------------------------------------------------ vision tests

    use std::sync::Mutex;

    use axum::extract::{Path as AxumPath, State};
    use axum::http::HeaderMap;
    use axum::Json;
    use base64::Engine as _;

    #[derive(Clone, Default)]
    struct OpenCodeMockState {
        session_bodies: Arc<Mutex<Vec<Value>>>,
        prompt_bodies: Arc<Mutex<Vec<Value>>>,
        auth_headers: Arc<Mutex<Vec<String>>>,
        files_seen: Arc<Mutex<Vec<(String, Vec<u8>)>>>,
        polls: Arc<Mutex<u32>>,
    }

    fn auth_header(headers: &HeaderMap) -> String {
        headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_string()
    }

    fn path_from_file_uri(uri: &str) -> Option<PathBuf> {
        let rest = uri.strip_prefix("file://")?;
        #[cfg(windows)]
        let rest = rest.strip_prefix('/').unwrap_or(rest);
        Some(PathBuf::from(rest))
    }

    async fn mock_opencode_create(
        State(state): State<OpenCodeMockState>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> Json<Value> {
        state
            .auth_headers
            .lock()
            .unwrap()
            .push(auth_header(&headers));
        state.session_bodies.lock().unwrap().push(body);
        Json(json!({ "data": { "id": "vision-s1" } }))
    }

    async fn mock_opencode_prompt(
        State(state): State<OpenCodeMockState>,
        AxumPath(id): AxumPath<String>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> Json<Value> {
        assert_eq!(id, "vision-s1");
        state
            .auth_headers
            .lock()
            .unwrap()
            .push(auth_header(&headers));
        let mut seen = Vec::new();
        if let Some(files) = body.get("files").and_then(Value::as_array) {
            for file in files {
                let uri = file.get("uri").and_then(Value::as_str).unwrap_or("");
                let data = path_from_file_uri(uri)
                    .and_then(|path| std::fs::read(path).ok())
                    .unwrap_or_default();
                seen.push((uri.to_string(), data));
            }
        }
        state.files_seen.lock().unwrap().extend(seen);
        state.prompt_bodies.lock().unwrap().push(body);
        Json(json!({ "ok": true }))
    }

    async fn mock_opencode_messages(
        State(state): State<OpenCodeMockState>,
        headers: HeaderMap,
    ) -> Json<Value> {
        state
            .auth_headers
            .lock()
            .unwrap()
            .push(auth_header(&headers));
        let count = {
            let mut polls = state.polls.lock().unwrap();
            *polls += 1;
            *polls
        };
        if count < 2 {
            Json(json!({
                "data": {
                    "messages": [
                        { "type": "user", "content": [{ "type": "text", "text": "co vidíš?" }] }
                    ]
                }
            }))
        } else {
            Json(json!({
                "data": [
                    { "type": "user", "content": [] },
                    {
                        "type": "assistant",
                        "content": [
                            { "type": "text", "text": "say \"Vidím\"\ndone \"Hotovo\"\n" }
                        ]
                    }
                ]
            }))
        }
    }

    #[test]
    fn file_uri_and_assistant_reply_helpers() {
        assert_eq!(
            file_uri_from_path_str(r"C:\Users\erik\AppData\Local\Temp\pilot-vision-1.jpg"),
            "file:///C:/Users/erik/AppData/Local/Temp/pilot-vision-1.jpg"
        );
        assert_eq!(
            file_uri_from_path_str("/tmp/pilot-vision-1.jpg"),
            "file:///tmp/pilot-vision-1.jpg"
        );

        let list_payload = json!([
            { "type": "user", "content": [{ "type": "text", "text": "ahoj" }] },
            {
                "type": "assistant",
                "content": [
                    { "type": "text", "text": "say \"A\"" },
                    { "type": "text", "text": "done \"B\"" }
                ]
            }
        ]);
        match find_assistant_reply(&list_payload) {
            Some(AssistantReply::Text(text)) => assert_eq!(text, "say \"A\" done \"B\""),
            _ => panic!("expected assistant text from top-level list"),
        }

        let wrapped = json!({
            "data": {
                "messages": [
                    { "type": "assistant", "content": [{ "type": "text", "text": "  Hotovo  " }] }
                ]
            }
        });
        match find_assistant_reply(&wrapped) {
            Some(AssistantReply::Text(text)) => assert_eq!(text, "Hotovo"),
            _ => panic!("expected assistant text from data.messages"),
        }

        let data_list = json!({
            "data": [
                { "type": "assistant", "content": [] },
                { "type": "assistant", "error": { "message": "rate limit" } }
            ]
        });
        match find_assistant_reply(&data_list) {
            Some(AssistantReply::Error(message)) => assert_eq!(message, "rate limit"),
            _ => panic!("expected assistant error from data list"),
        }

        let string_error = json!([
            { "type": "assistant", "error": "boom" }
        ]);
        match find_assistant_reply(&string_error) {
            Some(AssistantReply::Error(message)) => assert_eq!(message, "boom"),
            _ => panic!("expected assistant string error"),
        }

        let no_reply = json!({ "data": [{ "type": "assistant", "content": [] }] });
        assert!(find_assistant_reply(&no_reply).is_none());
        let user_only = json!([{ "type": "user", "content": [{ "type": "text", "text": "x" }] }]);
        assert!(find_assistant_reply(&user_only).is_none());

        // Live OpenCode 2.5.x streams the message in place: an assistant
        // message with `time` but no `time.completed` is not done yet.
        let streaming = json!({
            "data": [{
                "type": "assistant",
                "time": { "created": 1, "firstToken": 2, "streamed": 3 },
                "content": [{ "type": "text", "text": "say \"Vidím" }]
            }]
        });
        assert!(find_assistant_reply(&streaming).is_none());

        // Reasoning casts must never leak into the plan text.
        let completed_with_reasoning = json!({
            "data": [{
                "type": "assistant",
                "time": { "created": 1, "completed": 4 },
                "finish": "stop",
                "content": [
                    { "type": "reasoning", "text": "The user asks in Czech..." },
                    { "type": "text", "text": "say \"Vidím okno.\"\ndone \"Hotovo\"" }
                ]
            }]
        });
        match find_assistant_reply(&completed_with_reasoning) {
            Some(AssistantReply::Text(text)) => {
                assert_eq!(text, "say \"Vidím okno.\"\ndone \"Hotovo\"")
            }
            _ => panic!("expected completed assistant text without reasoning"),
        }
    }

    #[tokio::test]
    async fn opencode_vision_uses_session_files_api_and_polls_messages() {
        use axum::routing::{get, post};
        use axum::Router;

        let state = OpenCodeMockState::default();
        let app = Router::new()
            .route("/api/session", post(mock_opencode_create))
            .route("/api/session/{id}/prompt", post(mock_opencode_prompt))
            .route("/api/session/{id}/message", get(mock_opencode_messages))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind mock");
        let addr = listener.local_addr().expect("mock addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let password = TempPassword::new("opencode-vision");
        let planner = OpenCodePlanner::new(
            &format!("http://{addr}"),
            password.path().to_path_buf(),
            "deepseek",
            "deepseek-flash",
        );
        let raw = [0xFFu8, 0xD8, 0x42, 0x43, 0x44];
        let encoded = base64::engine::general_purpose::STANDARD.encode(raw);
        let frames = vec![FrameImage {
            monitor: 1,
            monitors: 1,
            width: 32,
            height: 16,
            mime: "image/jpeg".into(),
            data_base64: encoded,
            crop: None,
        }];

        let items = collect_plan(planner.plan_turn(
            plan_request("co vidíš?"),
            Vec::new(),
            String::new(),
            frames,
        ))
        .await;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].as_ref().unwrap(), "say \"Vidím\"\ndone \"Hotovo\"");

        // Session create body carries the selected model.
        {
            let session_bodies = state.session_bodies.lock().unwrap();
            assert_eq!(session_bodies.len(), 1);
            assert_eq!(session_bodies[0]["title"], "Pilot vision");
            assert_eq!(
                session_bodies[0]["model"],
                json!({ "providerID": "deepseek", "id": "deepseek-flash" })
            );
        }

        // Prompt body contains the vision prompt and the monitor-1.jpg file entry.
        let seen = state.files_seen.lock().unwrap().clone();
        {
            let prompt_bodies = state.prompt_bodies.lock().unwrap();
            assert_eq!(prompt_bodies.len(), 1);
            let prompt_body = &prompt_bodies[0];
            let text = prompt_body["text"].as_str().expect("prompt text");
            assert!(
                text.contains("Snímek obrazovky je přiložen: monitor 1 z 1, 32x16 px."),
                "{text}"
            );
            assert!(text.contains("co vidíš?"), "{text}");
            let files = prompt_body["files"].as_array().expect("files array");
            assert_eq!(files.len(), 1);
            assert_eq!(files[0]["name"], "monitor-1.jpg");
            let uri = files[0]["uri"].as_str().expect("uri");
            assert_eq!(files[0]["source"], json!({ "type": "uri", "uri": uri }));
            let expected_suffix = format!("/pilot-vision-{}-1.jpg", std::process::id());
            assert!(uri.starts_with("file:///"), "{uri}");
            assert!(uri.ends_with(&expected_suffix), "{uri}");
            assert!(!uri.contains('\\'), "{uri}");
        }

        // File existed with the decoded bytes at prompt time and was removed afterwards.
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].1, raw);
        let temp_path = path_from_file_uri(&seen[0].0).expect("temp path");
        assert!(
            !temp_path.exists(),
            "temp file must be removed: {}",
            temp_path.display()
        );

        // Polled twice: first no assistant text, then the answer.
        assert_eq!(*state.polls.lock().unwrap(), 2);

        // All requests used Basic auth opencode:<password>.
        let expected_auth = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("opencode:tajne-heslo")
        );
        let auth = state.auth_headers.lock().unwrap();
        assert_eq!(auth.len(), 4, "create + prompt + 2 polls: {auth:?}");
        assert!(
            auth.iter().all(|header| header == &expected_auth),
            "{auth:?}"
        );

        server.abort();
    }

    #[tokio::test]
    async fn opencode_vision_timeout_and_assistant_error_are_model_errors() {
        use axum::routing::{get, post};
        use axum::Router;

        async fn create() -> Json<Value> {
            Json(json!({ "id": "s1" }))
        }
        async fn prompt() -> Json<Value> {
            Json(json!({}))
        }
        async fn empty_messages() -> Json<Value> {
            Json(json!({ "data": [] }))
        }

        let app = Router::new()
            .route("/api/session", post(create))
            .route("/api/session/{id}/prompt", post(prompt))
            .route("/api/session/{id}/message", get(empty_messages));
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind mock");
        let addr = listener.local_addr().expect("mock addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let password = TempPassword::new("opencode-vision-timeout");
        let planner = OpenCodePlanner::new(
            &format!("http://{addr}"),
            password.path().to_path_buf(),
            "deepseek",
            "deepseek-flash",
        )
        .with_vision_timeout(Duration::from_millis(320));
        let frames = vec![FrameImage {
            monitor: 2,
            monitors: 2,
            width: 64,
            height: 48,
            mime: "image/jpeg".into(),
            data_base64: "QUJD".into(),
            crop: None,
        }];
        let items = collect_plan(planner.plan_turn(
            plan_request("co vidíš?"),
            Vec::new(),
            String::new(),
            frames,
        ))
        .await;
        assert_eq!(items.len(), 1);
        let error = items[0].as_ref().unwrap_err();
        assert_eq!(error.code, "model_error");
        assert!(
            error.message.contains("neodpověděl včas"),
            "{}",
            error.message
        );
        server.abort();

        async fn error_messages() -> Json<Value> {
            Json(json!({
                "data": [
                    {
                        "type": "assistant",
                        "error": { "message": "kvóta vyčerpána" },
                        "content": []
                    }
                ]
            }))
        }
        let app = Router::new()
            .route("/api/session", post(create))
            .route("/api/session/{id}/prompt", post(prompt))
            .route("/api/session/{id}/message", get(error_messages));
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind mock");
        let addr = listener.local_addr().expect("mock addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let planner = OpenCodePlanner::new(
            &format!("http://{addr}"),
            password.path().to_path_buf(),
            "deepseek",
            "deepseek-flash",
        );
        let frames = vec![FrameImage {
            monitor: 2,
            monitors: 2,
            width: 64,
            height: 48,
            mime: "image/jpeg".into(),
            data_base64: "QUJD".into(),
            crop: None,
        }];
        let items = collect_plan(planner.plan_turn(
            plan_request("co vidíš?"),
            Vec::new(),
            String::new(),
            frames,
        ))
        .await;
        assert_eq!(items.len(), 1);
        let error = items[0].as_ref().unwrap_err();
        assert_eq!(error.code, "model_error");
        assert!(
            error.message.contains("kvóta vyčerpána"),
            "{}",
            error.message
        );
        server.abort();
    }

    fn test_frame() -> FrameImage {
        FrameImage {
            monitor: 1,
            monitors: 2,
            width: 64,
            height: 48,
            mime: "image/jpeg".into(),
            data_base64: "QUJD".into(),
            crop: None,
        }
    }

    #[test]
    fn chat_request_body_uses_string_text_or_image_url_parts() {
        let text_body = chat_request_body("model-x", "ahoj", &[]);
        assert_eq!(text_body["model"], "model-x");
        assert_eq!(text_body["messages"][0]["role"], "system");
        assert_eq!(text_body["messages"][0]["content"], SYSTEM_PROMPT);
        assert_eq!(text_body["messages"][1]["role"], "user");
        assert_eq!(text_body["messages"][1]["content"], "ahoj");
        assert!(text_body["messages"][1]["content"].is_string());

        let vision_body = chat_request_body("model-x", "co vidíš?", &[test_frame()]);
        let content = vision_body["messages"][1]["content"]
            .as_array()
            .expect("vision user content array");
        assert_eq!(content.len(), 2);
        assert_eq!(content[0], json!({ "type": "text", "text": "co vidíš?" }));
        assert_eq!(
            content[1],
            json!({
                "type": "image_url",
                "image_url": { "url": "data:image/jpeg;base64,QUJD" }
            })
        );
    }

    #[tokio::test]
    async fn openai_compat_vision_request_contains_image_url_data_url() {
        use axum::extract::State;
        use axum::response::IntoResponse;
        use axum::routing::post;
        use axum::{Json, Router};

        #[derive(Clone, Default)]
        struct Capture(Arc<Mutex<Option<Value>>>);

        async fn chat(
            State(capture): State<Capture>,
            Json(body): Json<Value>,
        ) -> impl IntoResponse {
            *capture.0.lock().unwrap() = Some(body);
            let event = json!({ "choices": [{ "delta": { "content": "done \"\"" } }] }).to_string();
            let payload = format!("data: {event}\n\ndata: [DONE]\n\n");
            ([("content-type", "text/event-stream")], payload)
        }

        let capture = Capture::default();
        let app = Router::new()
            .route("/v1/chat/completions", post(chat))
            .with_state(capture.clone());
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
            "vision-model".to_string(),
            "co vidíš?".to_string(),
            vec![test_frame()],
            "openai-compatible:vision-model".to_string(),
        )
        .await;
        let items = collect_plan(stream).await;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].as_ref().unwrap(), "done \"\"");

        let body = capture.0.lock().unwrap().clone().expect("captured body");
        assert_eq!(body["model"], "vision-model");
        assert_eq!(body["stream"], true);
        assert_eq!(body["messages"][0]["content"], SYSTEM_PROMPT);
        assert_eq!(
            body["messages"][1]["content"][0],
            json!({ "type": "text", "text": "co vidíš?" })
        );
        assert_eq!(
            body["messages"][1]["content"][1],
            json!({
                "type": "image_url",
                "image_url": { "url": "data:image/jpeg;base64,QUJD" }
            })
        );

        server.abort();
    }
}
