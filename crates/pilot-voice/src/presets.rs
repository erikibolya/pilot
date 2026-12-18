//! Known OpenAI-compatible cloud HTTP STT endpoints (presets for UI / setup wizard).
//!
//! DeepSeek ASR is intentionally not offered as a preset: it supports neither Czech nor
//! streaming, so it is unsuitable for Pilot voice input.

/// One OpenAI-compatible `/audio/transcriptions` preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloudHttpPreset {
    /// Short stable identifier (lowercase, kebab-case), e.g. `groq`.
    pub name: &'static str,
    /// Base URL including the API version (pass as `SttConfig::base_url`).
    pub base_url: &'static str,
    /// Suggested model name for this provider.
    pub default_model: &'static str,
    /// Whether the provider/model handles Czech speech well.
    pub supports_czech: bool,
    /// Short Czech note about caveats (streaming, API key, local server, …).
    pub note: &'static str,
}

/// Note recorded for DeepSeek ASR: it does not support Czech or streaming.
pub const DEEPSEEK_ASR_NOTE: &str =
    "DeepSeek ASR nepodporuje češtinu ani streaming – pro hlasový vstup Pilota ho nepoužívej.";

/// Known cloud HTTP STT presets (all Czech-capable OpenAI-compatible endpoints).
pub fn cloud_http_presets() -> &'static [CloudHttpPreset] {
    static PRESETS: &[CloudHttpPreset] = &[
        CloudHttpPreset {
            name: "groq",
            base_url: "https://api.groq.com/openai/v1",
            default_model: "whisper-large-v3-turbo",
            supports_czech: true,
            note: "Velmi rychlé přepisy (Whisper large-v3 turbo), výborná čeština; vyžaduje API klíč Groq.",
        },
        CloudHttpPreset {
            name: "openai",
            base_url: "https://api.openai.com/v1",
            default_model: "gpt-4o-mini-transcribe",
            supports_czech: true,
            note: "OpenAI přepis přes /audio/transcriptions; podporuje češtinu, ale jen dávkově (žádné průběžné partials).",
        },
        CloudHttpPreset {
            name: "deepinfra",
            base_url: "https://api.deepinfra.com/v1/openai",
            default_model: "openai/whisper-large-v3-turbo",
            supports_czech: true,
            note: "OpenAI-kompatibilní endpoint DeepInfra s Whisper large-v3 turbo; podporuje češtinu, vyžaduje API klíč DeepInfra.",
        },
        CloudHttpPreset {
            name: "whisper-cpp",
            base_url: "http://127.0.0.1:8178/v1",
            default_model: "whisper-1",
            supports_czech: true,
            note: "Lokální whisper.cpp server v režimu OpenAI API (port 8178); čeština závisí na zvoleném modelu.",
        },
    ];
    PRESETS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_cover_expected_providers() {
        let presets = cloud_http_presets();
        assert_eq!(presets.len(), 4);

        let names: Vec<&str> = presets.iter().map(|preset| preset.name).collect();
        for expected in ["groq", "openai", "deepinfra", "whisper-cpp"] {
            assert!(names.contains(&expected), "missing preset {expected}");
        }
    }

    #[test]
    fn presets_have_expected_urls_and_models() {
        let find = |name: &str| {
            cloud_http_presets()
                .iter()
                .find(|preset| preset.name == name)
                .unwrap_or_else(|| panic!("missing preset {name}"))
        };

        let groq = find("groq");
        assert_eq!(groq.base_url, "https://api.groq.com/openai/v1");
        assert_eq!(groq.default_model, "whisper-large-v3-turbo");
        assert!(groq.supports_czech);

        let openai = find("openai");
        assert_eq!(openai.base_url, "https://api.openai.com/v1");
        assert_eq!(openai.default_model, "gpt-4o-mini-transcribe");
        assert!(openai.supports_czech);

        let deepinfra = find("deepinfra");
        assert_eq!(deepinfra.base_url, "https://api.deepinfra.com/v1/openai");
        assert_eq!(deepinfra.default_model, "openai/whisper-large-v3-turbo");
        assert!(deepinfra.supports_czech);

        let local = find("whisper-cpp");
        assert_eq!(local.base_url, "http://127.0.0.1:8178/v1");
        assert_eq!(local.default_model, "whisper-1");
        assert!(local.supports_czech);
    }

    #[test]
    fn presets_are_valid_stt_config_inputs_and_notes_explain_czech() {
        for preset in cloud_http_presets() {
            let cfg = crate::SttConfig {
                base_url: preset.base_url.to_string(),
                api_key: None,
                model: preset.default_model.to_string(),
                language: Some("cs".to_string()),
                timeout: std::time::Duration::from_secs(30),
            };
            assert!(!cfg.base_url.is_empty());
            assert!(!cfg.model.is_empty());
            assert!(
                preset.note.to_lowercase().contains("češt"),
                "note for {} should mention Czech: {}",
                preset.name,
                preset.note
            );
            assert!(!preset.note.is_empty());
        }
        assert!(DEEPSEEK_ASR_NOTE.contains("DeepSeek"));
        assert!(DEEPSEEK_ASR_NOTE.contains("češtinu"));
    }
}
