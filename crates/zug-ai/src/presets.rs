//! Provider presets (AI-02): known base URLs and auth styles.
//!
//! The generic OpenAI-compatible adapters only need a base URL, so a preset
//! is just `{ id, name, base_url, auth }`. Local presets use `None` auth
//! (no key). Azure OpenAI is the odd one out: it uses an `api-key` header
//! against a deployment URL the user supplies, so its `base_url` is empty
//! and must come from `providers.toml` / `providers.yaml`.
//!
//! See `docs/spec/ai-byok.md` for the provider table this mirrors.

use crate::adapter::AdapterKind;

/// How a request carries the API key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AuthStyle {
    /// `Authorization: Bearer <key>`.
    Bearer,
    /// `x-api-key: <key>` (Anthropic).
    XApiKey,
    /// `x-goog-api-key: <key>` (Gemini).
    GoogleKey,
    /// `api-key: <key>` (Azure OpenAI deployment URLs).
    AzureKey,
    /// No key (local servers).
    None,
}

/// One known provider endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderPreset {
    /// Stable preset id, e.g. `"openai"`, `"openrouter"`.
    pub id: &'static str,
    /// Display name, e.g. `"OpenAI"`.
    pub name: &'static str,
    /// Default base URL (empty for Azure: must be user-supplied).
    pub base_url: &'static str,
    /// How the key travels.
    pub auth: AuthStyle,
    /// Which wire format adapter handles it.
    pub adapter_kind: AdapterKind,
}

impl ProviderPreset {
    /// Whether this preset is a local server (no key, loopback URL).
    pub fn is_local(&self) -> bool {
        self.auth == AuthStyle::None
    }
}

/// All built-in presets. Ids match `providers.toml` / `providers.yaml`
/// provider ids and the Credential Manager target suffix.
pub const PRESETS: &[ProviderPreset] = &[
    ProviderPreset {
        id: "openai",
        name: "OpenAI",
        base_url: "https://api.openai.com/v1",
        auth: AuthStyle::Bearer,
        adapter_kind: AdapterKind::OpenAi,
    },
    ProviderPreset {
        id: "anthropic",
        name: "Anthropic",
        base_url: "https://api.anthropic.com/v1",
        auth: AuthStyle::XApiKey,
        adapter_kind: AdapterKind::Anthropic,
    },
    ProviderPreset {
        id: "gemini",
        name: "Google Gemini",
        base_url: "https://generativelanguage.googleapis.com/v1beta",
        auth: AuthStyle::GoogleKey,
        adapter_kind: AdapterKind::Gemini,
    },
    ProviderPreset {
        id: "openrouter",
        name: "OpenRouter",
        base_url: "https://openrouter.ai/api/v1",
        auth: AuthStyle::Bearer,
        adapter_kind: AdapterKind::OpenAiCompatible,
    },
    ProviderPreset {
        id: "groq",
        name: "Groq",
        base_url: "https://api.groq.com/openai/v1",
        auth: AuthStyle::Bearer,
        adapter_kind: AdapterKind::OpenAiCompatible,
    },
    ProviderPreset {
        id: "mistral",
        name: "Mistral",
        base_url: "https://api.mistral.ai/v1",
        auth: AuthStyle::Bearer,
        adapter_kind: AdapterKind::OpenAiCompatible,
    },
    ProviderPreset {
        id: "xai",
        name: "xAI",
        base_url: "https://api.x.ai/v1",
        auth: AuthStyle::Bearer,
        adapter_kind: AdapterKind::OpenAiCompatible,
    },
    ProviderPreset {
        id: "deepseek",
        name: "DeepSeek",
        base_url: "https://api.deepseek.com/v1",
        auth: AuthStyle::Bearer,
        adapter_kind: AdapterKind::OpenAiCompatible,
    },
    ProviderPreset {
        id: "together",
        name: "Together",
        base_url: "https://api.together.xyz/v1",
        auth: AuthStyle::Bearer,
        adapter_kind: AdapterKind::OpenAiCompatible,
    },
    ProviderPreset {
        id: "fireworks",
        name: "Fireworks",
        base_url: "https://api.fireworks.ai/inference/v1",
        auth: AuthStyle::Bearer,
        adapter_kind: AdapterKind::OpenAiCompatible,
    },
    ProviderPreset {
        id: "azure",
        name: "Azure OpenAI",
        base_url: "",
        auth: AuthStyle::AzureKey,
        adapter_kind: AdapterKind::OpenAiCompatibleAzure,
    },
    ProviderPreset {
        id: "ollama",
        name: "Ollama (local)",
        base_url: "http://localhost:11434",
        auth: AuthStyle::None,
        adapter_kind: AdapterKind::Ollama,
    },
    ProviderPreset {
        id: "lmstudio",
        name: "LM Studio (local)",
        base_url: "http://localhost:1234/v1",
        auth: AuthStyle::None,
        adapter_kind: AdapterKind::OpenAiCompatible,
    },
    ProviderPreset {
        id: "llamacpp",
        name: "llama.cpp (local)",
        base_url: "http://localhost:8080/v1",
        auth: AuthStyle::None,
        adapter_kind: AdapterKind::OpenAiCompatible,
    },
    ProviderPreset {
        id: "vllm",
        name: "vLLM (local)",
        base_url: "http://localhost:8000/v1",
        auth: AuthStyle::None,
        adapter_kind: AdapterKind::OpenAiCompatible,
    },
];

/// Looks up a preset by id (case-insensitive, trims whitespace).
pub fn preset(id: &str) -> Option<&'static ProviderPreset> {
    let needle = id.trim().to_ascii_lowercase();
    PRESETS.iter().find(|entry| entry.id == needle)
}

/// Every preset id, for Settings / validation.
pub fn preset_ids() -> Vec<&'static str> {
    PRESETS.iter().map(|entry| entry.id).collect()
}

/// Whether `id` names a built-in preset (case-insensitive).
pub fn is_known_preset(id: &str) -> bool {
    preset(id).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_spec_provider_has_a_preset() {
        for id in [
            "openai",
            "anthropic",
            "gemini",
            "openrouter",
            "groq",
            "mistral",
            "xai",
            "deepseek",
            "together",
            "fireworks",
            "azure",
            "ollama",
            "lmstudio",
            "llamacpp",
            "vllm",
        ] {
            assert!(preset(id).is_some(), "missing preset {id}");
        }
    }

    #[test]
    fn preset_lookup_is_case_insensitive() {
        assert_eq!(
            preset(" OpenAI ").unwrap().base_url,
            "https://api.openai.com/v1"
        );
        assert_eq!(preset("ANTHROPIC").unwrap().auth, AuthStyle::XApiKey);
        assert!(preset("ollama").unwrap().is_local());
        assert!(preset("ollama").unwrap().is_local());
        assert!(preset("azure").unwrap().base_url.is_empty());
        assert!(preset("unknown").is_none());
    }

    #[test]
    fn native_kinds_are_distinct() {
        assert_eq!(preset("openai").unwrap().adapter_kind, AdapterKind::OpenAi);
        assert_eq!(
            preset("anthropic").unwrap().adapter_kind,
            AdapterKind::Anthropic
        );
        assert_eq!(preset("gemini").unwrap().adapter_kind, AdapterKind::Gemini);
        assert_eq!(preset("ollama").unwrap().adapter_kind, AdapterKind::Ollama);
        assert_eq!(
            preset("azure").unwrap().adapter_kind,
            AdapterKind::OpenAiCompatibleAzure
        );
        assert_eq!(
            preset("openrouter").unwrap().adapter_kind,
            AdapterKind::OpenAiCompatible
        );
    }
}
