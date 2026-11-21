//! Model picker & defaults (AI-04): per-surface defaults, Auto tiers,
//! reasoning/temperature chips, and `/models` list parsing.
//!
//! [`AiDefaults`] is the TOML model (`defaults.toml` next to
//! `providers.toml`, or inline defaults in code):
//!
//! ```toml
//! # defaults.toml
//! quick_ai = { provider = "openai", model = "gpt-4o-mini" }
//! chat = { provider = "anthropic", model = "claude-sonnet-4" }
//!
//! [[favorites]]
//! provider = "openai"
//! model = "gpt-4o"
//!
//! [auto]
//! lightweight = { provider = "openai", model = "gpt-4o-mini" }
//! balanced = { provider = "openai", model = "gpt-4o" }
//! flagship = { provider = "anthropic", model = "claude-opus-4" }
//!
//! [commands]  # per AI-command overrides
//! summarize = { provider = "openai", model = "gpt-4o-mini" }
//! ```
//!
//! Resolution ([`resolve`]): surface override → Auto tier → first favorite.
//! The injectable [`ModelListTransport`] seam keeps `/models` fetching
//! offline-testable: tests feed canned provider JSON and assert on
//! [`ModelInfo`].

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{
    adapter::AdapterKind, presets::curated_models_for, secret::SecretBuf, transport::HttpTransport,
    AiError,
};

/// Which launcher surface wants a model.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Surface {
    /// Tab → Quick AI.
    QuickAi,
    /// Full chat view.
    Chat,
    /// A user AI command (id is the command slug).
    AiCommand(String),
}

impl Surface {
    /// Stable string for logs / TOML keys.
    pub fn as_str(&self) -> String {
        match self {
            Self::QuickAi => "quick_ai".to_owned(),
            Self::Chat => "chat".to_owned(),
            Self::AiCommand(id) => format!("command:{id}"),
        }
    }
}

/// Auto tier (Raycast "Auto model"): the picker maps a tier to a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AutoTier {
    /// Fast + cheap (mini / haiku / flash).
    Lightweight,
    /// Everyday default (full-size).
    Balanced,
    /// Best quality (opus / largest).
    Flagship,
}

impl AutoTier {
    /// Every tier in picker order.
    pub fn all() -> [Self; 3] {
        [Self::Lightweight, Self::Balanced, Self::Flagship]
    }

    /// Short label shown in the picker.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Lightweight => "Lightweight",
            Self::Balanced => "Balanced",
            Self::Flagship => "Flagship",
        }
    }

    /// TOML key inside `[auto]`.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Lightweight => "lightweight",
            Self::Balanced => "balanced",
            Self::Flagship => "flagship",
        }
    }
}

/// A chosen model: provider id + model id.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelRef {
    /// Provider id (`"openai"`, …).
    #[serde(default)]
    pub provider: String,
    /// Model id.
    #[serde(default)]
    pub model: String,
}

impl ModelRef {
    /// Constructs a model reference.
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
        }
    }

    /// Whether both halves are set.
    pub fn is_set(&self) -> bool {
        !self.provider.trim().is_empty() && !self.model.trim().is_empty()
    }
}

/// Auto-tier mapping (`[auto]` table).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AutoDefaults {
    /// Lightweight tier model.
    #[serde(default)]
    pub lightweight: Option<ModelRef>,
    /// Balanced tier model.
    #[serde(default)]
    pub balanced: Option<ModelRef>,
    /// Flagship tier model.
    #[serde(default)]
    pub flagship: Option<ModelRef>,
}

impl AutoDefaults {
    /// Model for `tier`, if mapped.
    pub fn get(&self, tier: AutoTier) -> Option<ModelRef> {
        match tier {
            AutoTier::Lightweight => self.lightweight.clone(),
            AutoTier::Balanced => self.balanced.clone(),
            AutoTier::Flagship => self.flagship.clone(),
        }
    }

    /// Whether `tier` is mapped.
    pub fn has(&self, tier: AutoTier) -> bool {
        self.get(tier).is_some_and(|reference| reference.is_set())
    }
}

/// Per-surface defaults + favorites + Auto mapping.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AiDefaults {
    /// Quick AI default.
    #[serde(default)]
    pub quick_ai: Option<ModelRef>,
    /// Chat default.
    #[serde(default)]
    pub chat: Option<ModelRef>,
    /// Per-command overrides (`[commands]`): command id → model.
    #[serde(default)]
    pub commands: BTreeMap<String, ModelRef>,
    /// Favorite models (first favorite is the final fallback).
    #[serde(default)]
    pub favorites: Vec<ModelRef>,
    /// Auto-tier mapping.
    #[serde(default)]
    pub auto: AutoDefaults,
    /// Default sampling temperature when the model supports it.
    #[serde(default)]
    pub default_temperature: Option<f32>,
    /// Default reasoning effort (`"low"` … `"max"`).
    #[serde(default)]
    pub default_reasoning_effort: Option<String>,
}

impl AiDefaults {
    /// Parses `defaults.toml` text. Empty input yields defaults.
    pub fn from_toml(text: &str) -> Result<Self, AiError> {
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        toml::from_str(text).map_err(AiError::from)
    }

    /// Resolves the model for `surface` (surface override → Auto-Balanced →
    /// first favorite), or `None` when nothing is configured.
    pub fn resolve(&self, surface: &Surface) -> Option<ModelRef> {
        let override_model = match surface {
            Surface::QuickAi => self.quick_ai.clone(),
            Surface::Chat => self.chat.clone(),
            Surface::AiCommand(id) => self.commands.get(id).cloned(),
        };
        if let Some(reference) = override_model {
            if reference.is_set() {
                return Some(reference);
            }
        }
        if let Some(reference) = self.auto.get(AutoTier::Balanced) {
            if reference.is_set() {
                return Some(reference);
            }
        }
        self.favorites.first().cloned()
    }

    /// Resolves an explicit Auto tier.
    pub fn resolve_auto(&self, tier: AutoTier) -> Option<ModelRef> {
        self.auto.get(tier).filter(|reference| reference.is_set())
    }

    /// Toggles `reference` in the favorites list. Returns whether it was
    /// added (`true`) or removed (`false`).
    pub fn toggle_favorite(&mut self, reference: ModelRef) -> bool {
        if let Some(index) = self.favorites.iter().position(|entry| entry == &reference) {
            self.favorites.remove(index);
            false
        } else {
            self.favorites.push(reference);
            true
        }
    }
}

// ---- picker chips -----------------------------------------------------------

/// Reasoning-effort chip values (Low → Max).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EffortChip {
    /// Lowest effort (fastest).
    Low,
    /// Mid-low.
    Medium,
    /// Mid-high (default for reasoning models).
    High,
    /// Maximum effort.
    Max,
}

impl EffortChip {
    /// Every chip left-to-right.
    pub fn all() -> [Self; 4] {
        [Self::Low, Self::Medium, Self::High, Self::Max]
    }

    /// Wire value sent to providers.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Max => "max",
        }
    }

    /// Human label for the picker.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::Max => "Max",
        }
    }
}

/// Temperature chip presets shown in the picker.
pub const TEMPERATURE_CHIPS: [f32; 3] = [0.0, 0.7, 1.0];

/// Clamps a temperature into the picker-legal range `[0.0, 2.0]` snapped to
/// `0.1` steps (providers reject extremes).
pub fn clamp_temperature(value: f32) -> f32 {
    let clamped = value.clamp(0.0, 2.0);
    (clamped * 10.0).round() / 10.0
}

// ---- /models listing --------------------------------------------------------

/// One model from a provider's `/models`-style endpoint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// Model id (Ollama `name` / Gemini `models/<id>` already normalized).
    pub id: String,
    /// Owning organization, when the provider reports one.
    pub owned_by: Option<String>,
    /// Context window, when reported.
    pub context_window: Option<u64>,
}

/// Which `/models` wire shape [`parse_models_body`] understands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelListKind {
    /// OpenAI-compatible `{data: [{id, …}]}` (OpenAI, OpenRouter, Groq, …).
    OpenAiCompat,
    /// Ollama `/api/tags` `{models: [{name, …}]}`.
    Ollama,
    /// Gemini `{models: [{name: "models/…"}]}`.
    Gemini,
}

impl ModelListKind {
    /// Maps an [`AdapterKind`] to its list wire shape.
    pub fn for_adapter(kind: AdapterKind) -> Self {
        match kind {
            AdapterKind::Ollama => Self::Ollama,
            AdapterKind::Gemini => Self::Gemini,
            _ => Self::OpenAiCompat,
        }
    }
}

/// Parses a `/models` (or `/api/tags`) response body.
///
/// Pure and offline: tests feed canned provider JSON. `context_window`
/// comes from `context_length` / `context_window` when present.
pub fn parse_models_body(kind: ModelListKind, body: &str) -> Result<Vec<ModelInfo>, AiError> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|err| AiError::parse(format!("models body: {err}")))?;
    match kind {
        ModelListKind::OpenAiCompat => parse_openai_models(&value),
        ModelListKind::Ollama => parse_ollama_models(&value),
        ModelListKind::Gemini => parse_gemini_models(&value),
    }
}

fn parse_openai_models(value: &serde_json::Value) -> Result<Vec<ModelInfo>, AiError> {
    let items = value
        .get("data")
        .and_then(|data| data.as_array())
        .ok_or_else(|| AiError::parse("openai models body missing data[]"))?;
    let mut models: Vec<ModelInfo> = Vec::with_capacity(items.len());
    for item in items {
        let Some(id) = item.get("id").and_then(|id| id.as_str()) else {
            continue;
        };
        let owned_by = item
            .get("owned_by")
            .and_then(|owned| owned.as_str())
            .map(str::to_owned);
        let context_window = item
            .get("context_length")
            .or_else(|| item.get("context_window"))
            .and_then(|length| length.as_u64());
        models.push(ModelInfo {
            id: id.to_owned(),
            owned_by,
            context_window,
        });
    }
    Ok(models)
}

fn parse_ollama_models(value: &serde_json::Value) -> Result<Vec<ModelInfo>, AiError> {
    let items = value
        .get("models")
        .and_then(|models| models.as_array())
        .ok_or_else(|| AiError::parse("ollama tags body missing models[]"))?;
    let mut models = Vec::with_capacity(items.len());
    for item in items {
        let Some(name) = item
            .get("name")
            .or_else(|| item.get("model"))
            .and_then(|name| name.as_str())
        else {
            continue;
        };
        models.push(ModelInfo {
            id: name.to_owned(),
            owned_by: None,
            context_window: None,
        });
    }
    Ok(models)
}

fn parse_gemini_models(value: &serde_json::Value) -> Result<Vec<ModelInfo>, AiError> {
    let items = value
        .get("models")
        .and_then(|models| models.as_array())
        .ok_or_else(|| AiError::parse("gemini models body missing models[]"))?;
    let mut models = Vec::with_capacity(items.len());
    for item in items {
        let Some(name) = item.get("name").and_then(|name| name.as_str()) else {
            continue;
        };
        let id = name.strip_prefix("models/").unwrap_or(name).to_owned();
        models.push(ModelInfo {
            id,
            owned_by: None,
            context_window: None,
        });
    }
    Ok(models)
}

/// Injectable seam for model listing (same shape as chat transport).
pub trait ModelListTransport: Send + Sync {
    /// `GET`s the provider's model-list URL and returns the body.
    fn list_models(
        &self,
        adapter: &dyn crate::adapter::LlmAdapter,
        base_url: &str,
        headers: &[(String, String)],
    ) -> Result<String, AiError>;
}

impl ModelListTransport for crate::transport::MockTransport {
    fn list_models(
        &self,
        adapter: &dyn crate::adapter::LlmAdapter,
        base_url: &str,
        headers: &[(String, String)],
    ) -> Result<String, AiError> {
        HttpTransport::get(self, &adapter.models_url(base_url), headers)
    }
}

impl ModelListTransport for crate::transport::ReqwestTransport {
    fn list_models(
        &self,
        adapter: &dyn crate::adapter::LlmAdapter,
        base_url: &str,
        headers: &[(String, String)],
    ) -> Result<String, AiError> {
        HttpTransport::get(self, &adapter.models_url(base_url), headers)
    }
}

/// Fetches and parses a provider's model list through `transport`.
pub fn fetch_models(
    transport: &dyn ModelListTransport,
    adapter: &dyn crate::adapter::LlmAdapter,
    base_url: &str,
    headers: &[(String, String)],
) -> Result<Vec<ModelInfo>, AiError> {
    let body = transport.list_models(adapter, base_url, headers)?;
    parse_models_body(ModelListKind::for_adapter(adapter.kind()), &body)
}

/// Best-effort model discovery with a short timeout.
///
/// Transport used by [`discover_models_live`]: same dry-run guard as
/// [`crate::transport::ReqwestTransport`], but a 3-second timeout so a
/// hung `/models` endpoint never blocks the picker.
#[derive(Debug, Default)]
struct ShortTimeoutTransport;

impl ModelListTransport for ShortTimeoutTransport {
    fn list_models(
        &self,
        adapter: &dyn crate::adapter::LlmAdapter,
        base_url: &str,
        headers: &[(String, String)],
    ) -> Result<String, AiError> {
        let url = adapter.models_url(base_url);
        if zug_platform::skip_if_dry_run(
            "HttpGet",
            format!("url={}", crate::adapter::request_label(&url)),
        ) {
            return Err(AiError::offline(format!(
                "live GET blocked in dry-run/lab for {}",
                crate::adapter::request_label(&url)
            )));
        }
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .map_err(|err| AiError::network(format!("client build failed: {err}")))?;
        let mut builder = client.get(&url);
        for (name, value) in headers {
            builder = builder.header(name, value);
        }
        let response = builder.send().map_err(|err| {
            AiError::network(format!(
                "GET {} failed: {err}",
                crate::adapter::request_label(&url)
            ))
        })?;
        let status = response.status();
        let text = response
            .text()
            .map_err(|err| AiError::network(format!("read response failed: {err}")))?;
        if !status.is_success() {
            return Err(AiError::network(format!(
                "GET {} returned {}",
                crate::adapter::request_label(&url),
                status.as_u16()
            )));
        }
        Ok(text)
    }
}

/// Discovers model ids for a provider, best-effort.
///
/// In dry-run/lab this is a pure function returning
/// [`curated_models_for`]. Outside dry-run it tries the provider's
/// `/models` endpoint (short timeout, auth header from the preset) and
/// returns the live ids sorted + deduped when the provider answers;
/// on any failure — or when the response lists nothing — it falls back
/// to the curated list. Never errors.
pub fn discover_models_live(
    provider_id: &str,
    base_url: &str,
    api_key: Option<&SecretBuf>,
    adapter_kind: AdapterKind,
) -> Vec<String> {
    let curated: Vec<String> = curated_models_for(provider_id)
        .into_iter()
        .map(str::to_owned)
        .collect();
    if zug_platform::dry_run_enabled() {
        return curated;
    }
    let base = if base_url.trim().is_empty() {
        crate::presets::preset(provider_id)
            .map(|preset| preset.base_url.to_owned())
            .unwrap_or_default()
    } else {
        base_url.to_owned()
    };
    if base.trim().is_empty() {
        return curated;
    }
    let auth = crate::presets::preset(provider_id)
        .map(|preset| preset.auth)
        .unwrap_or(crate::presets::AuthStyle::Bearer);
    let adapter = crate::adapter::adapter_for(provider_id, Some(adapter_kind), Some(auth));
    let mut headers: Vec<(String, String)> = Vec::new();
    crate::adapter::push_auth(&mut headers, auth, api_key);
    let transport = ShortTimeoutTransport;
    match fetch_models(&transport, &*adapter, &base, &headers) {
        Ok(models) if !models.is_empty() => models
            .into_iter()
            .map(|model| model.id)
            .filter(|id| !id.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
        _ => curated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(provider: &str, model: &str) -> ModelRef {
        ModelRef::new(provider, model)
    }

    #[test]
    fn surface_strings_are_stable() {
        assert_eq!(Surface::QuickAi.as_str(), "quick_ai");
        assert_eq!(Surface::Chat.as_str(), "chat");
        assert_eq!(
            Surface::AiCommand("summarize".to_owned()).as_str(),
            "command:summarize"
        );
    }

    #[test]
    fn auto_tier_labels_and_keys() {
        assert_eq!(AutoTier::Lightweight.label(), "Lightweight");
        assert_eq!(AutoTier::Balanced.label(), "Balanced");
        assert_eq!(AutoTier::Flagship.label(), "Flagship");
        assert_eq!(AutoTier::Lightweight.key(), "lightweight");
        assert_eq!(AutoTier::Flagship.key(), "flagship");
        assert_eq!(AutoTier::all().len(), 3);
    }

    #[test]
    fn defaults_from_toml_round_trip() {
        let text = r#"
quick_ai = { provider = "openai", model = "gpt-4o-mini" }
chat = { provider = "anthropic", model = "claude-sonnet-4" }

[[favorites]]
provider = "openai"
model = "gpt-4o"

[auto]
lightweight = { provider = "openai", model = "gpt-4o-mini" }
balanced = { provider = "openai", model = "gpt-4o" }
flagship = { provider = "anthropic", model = "claude-opus-4" }

[commands]
summarize = { provider = "openai", model = "gpt-4o-mini" }
"#;
        let defaults = AiDefaults::from_toml(text).unwrap();
        assert_eq!(defaults.quick_ai, Some(reference("openai", "gpt-4o-mini")));
        assert_eq!(
            defaults.chat,
            Some(reference("anthropic", "claude-sonnet-4"))
        );
        assert_eq!(defaults.favorites, vec![reference("openai", "gpt-4o")]);
        assert_eq!(
            defaults.resolve_auto(AutoTier::Flagship),
            Some(reference("anthropic", "claude-opus-4"))
        );
        assert_eq!(
            defaults.resolve(&Surface::AiCommand("summarize".to_owned())),
            Some(reference("openai", "gpt-4o-mini"))
        );
        assert!(AiDefaults::from_toml("").unwrap().favorites.is_empty());
        let rendered = toml::to_string(&defaults).unwrap();
        let reparsed = AiDefaults::from_toml(&rendered).unwrap();
        assert_eq!(reparsed, defaults, "defaults TOML round-trips");
    }

    #[test]
    fn resolve_falls_back_surface_auto_favorite() {
        let mut defaults = AiDefaults::default();
        assert_eq!(defaults.resolve(&Surface::QuickAi), None);
        defaults.favorites = vec![reference("openai", "fav")];
        assert_eq!(
            defaults.resolve(&Surface::QuickAi),
            Some(reference("openai", "fav"))
        );
        defaults.auto.balanced = Some(reference("openai", "balanced"));
        assert_eq!(
            defaults.resolve(&Surface::Chat),
            Some(reference("openai", "balanced"))
        );
        defaults.chat = Some(reference("anthropic", "chat-model"));
        assert_eq!(
            defaults.resolve(&Surface::Chat),
            Some(reference("anthropic", "chat-model"))
        );
        // Command override beats Auto for that command only.
        defaults
            .commands
            .insert("summarize".to_owned(), reference("openai", "cmd"));
        assert_eq!(
            defaults.resolve(&Surface::AiCommand("summarize".to_owned())),
            Some(reference("openai", "cmd"))
        );
        assert_eq!(
            defaults.resolve(&Surface::AiCommand("other".to_owned())),
            Some(reference("openai", "balanced"))
        );
    }

    #[test]
    fn favorite_toggle_adds_and_removes() {
        let mut defaults = AiDefaults::default();
        assert!(defaults.toggle_favorite(reference("openai", "a")));
        assert_eq!(defaults.favorites.len(), 1);
        assert!(!defaults.toggle_favorite(reference("openai", "a")));
        assert!(defaults.favorites.is_empty());
    }

    #[test]
    fn chips_clamp_and_label() {
        assert_eq!(clamp_temperature(-1.0), 0.0);
        assert_eq!(clamp_temperature(5.0), 2.0);
        assert_eq!(clamp_temperature(0.73), 0.7);
        assert_eq!(TEMPERATURE_CHIPS, [0.0, 0.7, 1.0]);
        assert_eq!(EffortChip::Low.as_str(), "low");
        assert_eq!(EffortChip::Max.label(), "Max");
        assert_eq!(EffortChip::all().len(), 4);
    }

    #[test]
    fn parses_openai_compatible_models_body() {
        let body = r#"{"data":[{"id":"gpt-4o","owned_by":"openai","context_length":128000},{"id":"gpt-4o-mini"}]}"#;
        let models = parse_models_body(ModelListKind::OpenAiCompat, body).unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "gpt-4o");
        assert_eq!(models[0].owned_by.as_deref(), Some("openai"));
        assert_eq!(models[0].context_window, Some(128_000));
        assert!(parse_models_body(ModelListKind::OpenAiCompat, "{}").is_err());
    }

    #[test]
    fn parses_ollama_tags_body() {
        let body = r#"{"models":[{"name":"llama3.1:latest"},{"model":"qwen3"}]}"#;
        let models = parse_models_body(ModelListKind::Ollama, body).unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "llama3.1:latest");
        assert_eq!(models[1].id, "qwen3");
    }

    #[test]
    fn parses_gemini_models_body_stripping_prefix() {
        let body =
            r#"{"models":[{"name":"models/gemini-1.5-flash"},{"name":"models/gemini-1.5-pro"}]}"#;
        let models = parse_models_body(ModelListKind::Gemini, body).unwrap();
        assert_eq!(models[0].id, "gemini-1.5-flash");
        assert_eq!(models[1].id, "gemini-1.5-pro");
    }

    #[test]
    fn fetch_models_via_mock_transport_offline() {
        let transport = crate::transport::MockTransport::queued(vec![
            r#"{"data":[{"id":"gpt-4o"}]}"#.to_owned(),
        ]);
        let models = fetch_models(
            &transport,
            &crate::adapter::OpenAiAdapter,
            "https://api.openai.com/v1",
            &[],
        )
        .unwrap();
        assert_eq!(models[0].id, "gpt-4o");
        assert_eq!(transport.request_count(), 1);
        assert!(transport.requests()[0].url.ends_with("/models"));

        let ollama_transport = crate::transport::MockTransport::queued(vec![
            r#"{"models":[{"name":"llama3.1"}]}"#.to_owned(),
        ]);
        let models = fetch_models(
            &ollama_transport,
            &crate::adapter::OllamaAdapter,
            "http://localhost:11434",
            &[],
        )
        .unwrap();
        assert_eq!(models[0].id, "llama3.1");
        assert!(ollama_transport.requests()[0].url.ends_with("/api/tags"));
    }

    #[test]
    fn discover_models_live_returns_curated_under_dry_run() {
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap();
        let prior = std::env::var_os("ZUG_DRY_RUN");
        std::env::set_var("ZUG_DRY_RUN", "1");
        // No network, no transport: dry-run short-circuits to curated.
        let discovered = discover_models_live(
            "openai-codex",
            "https://chatgpt.com/backend-api/codex",
            Some(&crate::secret::SecretBuf::from_text("key-never-sent")),
            AdapterKind::OpenAi,
        );
        assert!(!discovered.is_empty());
        assert_eq!(
            discovered,
            crate::presets::curated_models_for("openai-codex")
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        );
        assert!(
            discover_models_live("unknown-provider", "", None, AdapterKind::OpenAiCompatible)
                .is_empty()
        );
        match prior {
            Some(value) => std::env::set_var("ZUG_DRY_RUN", value),
            None => std::env::remove_var("ZUG_DRY_RUN"),
        }
    }
}
