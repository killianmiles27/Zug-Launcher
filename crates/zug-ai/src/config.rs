//! Provider configuration files (AI-03): Raycast `providers.yaml`
//! compatibility plus Zug `providers.toml`, hot reload with last-known-good.
//!
//! [`ProviderRegistry`] merges up to two files in one directory
//! (`providers.toml` next to an optional `providers.yaml`, both in the
//! config dir or a lab dir):
//!
//! * `providers.toml` (Zug, native): per-model pricing for the cost meter
//!   plus `kind = "openai" | "anthropic" | "gemini" | "ollama" |
//!   "openai-compatible"` per provider. Model entries may be bare strings
//!   or tables.
//! * `providers.yaml` (Raycast, read as-is): `id` / `name` / `base_url` /
//!   `models` with the `temperature` / `vision` / `system_message` /
//!   `tools` / `reasoning_effort` abilities. Same table-or-string model
//!   entries. A file is either a bare YAML list or a
//!   `providers: [...]` mapping (both accepted).
//!
//! Merge rule: YAML entries first (file order), then TOML entries overwrite
//! by case-insensitive effective id (`id` falls back to `name`); new TOML
//! ids append. So a user-edited `providers.toml` always wins over a synced
//! `providers.yaml` for the same provider.
//!
//! [`ProviderWatcher`] hot-reloads the directory with `notify` (debounced):
//! a valid edit swaps the snapshot, an invalid edit keeps the last-known-good
//! registry and surfaces [`RegistryEvent::Error`].

use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, RwLock};
use std::time::{Duration, Instant};

use notify::Watcher as _;

use serde::{Deserialize, Serialize};

use crate::{adapter::AdapterKind, presets::AuthStyle, AiError};

/// `providers.toml` file name in a config directory.
pub const PROVIDERS_TOML: &str = "providers.toml";
/// Raycast compatibility file name in the same directory.
pub const PROVIDERS_YAML: &str = "providers.yaml";
/// Watcher debounce after the last filesystem event.
pub const WATCH_DEBOUNCE: Duration = Duration::from_millis(200);
const WATCH_POLL: Duration = Duration::from_millis(25);

/// What a model supports / prefers, from Raycast abilities.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelCapabilities {
    /// Temperature ability: unset = provider default; `true` = supports
    /// sampling; a value = default temperature the model recommends.
    pub temperature: Option<TemperatureAbility>,
    /// Whether the model accepts images.
    pub vision: bool,
    /// Whether the model accepts a system message.
    pub system_message: bool,
    /// Whether the model supports tool / function calling.
    pub tools: bool,
    /// Reasoning-effort ability (`true`, a level, or the supported levels).
    pub reasoning_effort: Option<ReasoningAbility>,
}

impl ModelCapabilities {
    /// Whether the model accepts a temperature.
    pub fn supports_temperature(&self) -> bool {
        matches!(
            self.temperature,
            Some(TemperatureAbility::Bool(true)) | Some(TemperatureAbility::Value(_))
        )
    }

    /// The model's recommended default temperature, if any.
    pub fn default_temperature(&self) -> Option<f32> {
        match self.temperature {
            Some(TemperatureAbility::Value(value)) => Some(value),
            _ => None,
        }
    }

    /// Whether the model supports reasoning effort.
    pub fn supports_reasoning(&self) -> bool {
        !matches!(
            self.reasoning_effort,
            None | Some(ReasoningAbility::Bool(false))
        )
    }
}

/// Temperature ability: a support flag or a default value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TemperatureAbility {
    /// `temperature = true|false` (supports / does not support).
    Bool(bool),
    /// `temperature = 0.7` (supported + recommended default).
    Value(f32),
}

/// Reasoning-effort ability.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ReasoningAbility {
    /// `reasoning_effort = true|false`.
    Bool(bool),
    /// `reasoning_effort = "high"`.
    Level(String),
    /// `reasoning_effort = ["low", "medium", "high"]`.
    Levels(Vec<String>),
}

/// Per-model price for the cost meter (USD per million tokens).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelPricing {
    /// Input price per 1M tokens.
    #[serde(default)]
    pub input_per_mtok: Option<f64>,
    /// Output price per 1M tokens.
    #[serde(default)]
    pub output_per_mtok: Option<f64>,
    /// Billing currency (default `"USD"`).
    #[serde(default = "default_currency")]
    pub currency: String,
}

fn default_currency() -> String {
    "USD".to_owned()
}

impl Default for ModelPricing {
    /// Unpriced model (USD billing).
    fn default() -> Self {
        Self {
            input_per_mtok: None,
            output_per_mtok: None,
            currency: default_currency(),
        }
    }
}

impl ModelPricing {
    /// USD estimate for `prompt` input tokens + `completion` output tokens,
    /// or `None` when either half is unpriced.
    pub fn estimate_usd(&self, prompt_tokens: u64, completion_tokens: u64) -> Option<f64> {
        if self.currency != "USD" || self.input_per_mtok.is_none() || self.output_per_mtok.is_none()
        {
            return None;
        }
        Some(
            self.input_per_mtok.unwrap() * (prompt_tokens as f64 / 1_000_000.0)
                + self.output_per_mtok.unwrap() * (completion_tokens as f64 / 1_000_000.0),
        )
    }

    /// Whether both halves are priced.
    pub fn is_priced(&self) -> bool {
        self.input_per_mtok.is_some() && self.output_per_mtok.is_some()
    }
}

/// One model offered by a provider. Deserializes from a bare string
/// (`"gpt-4o"`) or a table with `id` plus abilities / pricing.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelEntry {
    /// Model id (or Azure deployment name).
    pub id: String,
    /// What the model supports.
    pub capabilities: ModelCapabilities,
    /// Cost-meter pricing.
    pub pricing: ModelPricing,
}

impl ModelEntry {
    /// A model with default abilities and no pricing.
    pub fn bare(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            capabilities: ModelCapabilities::default(),
            pricing: ModelPricing::default(),
        }
    }
}

impl<'de> Deserialize<'de> for ModelEntry {
    /// Accepts `"gpt-4o"` or a table with `id` plus abilities / pricing.
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Form {
            Bare(String),
            Table(TableForm),
        }

        #[derive(Deserialize)]
        struct TableForm {
            id: String,
            #[serde(default)]
            temperature: Option<TemperatureAbility>,
            #[serde(default)]
            vision: bool,
            #[serde(default, alias = "systemMessage")]
            system_message: bool,
            #[serde(default, alias = "tool_calling")]
            tools: bool,
            #[serde(default, alias = "reasoning")]
            reasoning_effort: Option<ReasoningAbility>,
            #[serde(default)]
            input_per_mtok: Option<f64>,
            #[serde(default)]
            output_per_mtok: Option<f64>,
            #[serde(default)]
            currency: Option<String>,
        }

        match Form::deserialize(deserializer)? {
            Form::Bare(id) => Ok(Self::bare(id)),
            Form::Table(table) => Ok(Self {
                id: table.id,
                capabilities: ModelCapabilities {
                    temperature: table.temperature,
                    vision: table.vision,
                    system_message: table.system_message,
                    tools: table.tools,
                    reasoning_effort: table.reasoning_effort,
                },
                pricing: ModelPricing {
                    input_per_mtok: table.input_per_mtok,
                    output_per_mtok: table.output_per_mtok,
                    currency: table.currency.unwrap_or_else(default_currency),
                },
            }),
        }
    }
}

impl Serialize for ModelEntry {
    /// Serializes as a bare string when no abilities/pricing are set,
    /// otherwise as a table with `id`.
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeMap;
        let capabilities = &self.capabilities;
        let pricing = &self.pricing;
        let has_extras = capabilities.temperature.is_some()
            || capabilities.vision
            || capabilities.system_message
            || capabilities.tools
            || capabilities.reasoning_effort.is_some()
            || pricing.input_per_mtok.is_some()
            || pricing.output_per_mtok.is_some()
            || pricing.currency != "USD";
        if !has_extras {
            return serializer.serialize_str(&self.id);
        }
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry("id", &self.id)?;
        if let Some(temperature) = &capabilities.temperature {
            map.serialize_entry("temperature", temperature)?;
        }
        if capabilities.vision {
            map.serialize_entry("vision", &true)?;
        }
        if capabilities.system_message {
            map.serialize_entry("system_message", &true)?;
        }
        if capabilities.tools {
            map.serialize_entry("tools", &true)?;
        }
        if let Some(effort) = &capabilities.reasoning_effort {
            map.serialize_entry("reasoning_effort", effort)?;
        }
        if let Some(input) = pricing.input_per_mtok {
            map.serialize_entry("input_per_mtok", &input)?;
        }
        if let Some(output) = pricing.output_per_mtok {
            map.serialize_entry("output_per_mtok", &output)?;
        }
        if pricing.currency != "USD" {
            map.serialize_entry("currency", &pricing.currency)?;
        }
        map.end()
    }
}

/// One provider endpoint. `id` falls back to `name` for Raycast files
/// that name the provider only once.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProviderEntry {
    /// Provider id (`"openai"`, `"anthropic"`, custom slug).
    #[serde(default)]
    pub id: String,
    /// Display name.
    #[serde(default)]
    pub name: String,
    /// Base URL. Empty means "use the preset default".
    #[serde(default)]
    pub base_url: String,
    /// Wire format hint: `"openai"`, `"anthropic"`, `"gemini"`, `"ollama"`,
    /// `"openai-compatible"`, `"azure-openai"` (default: inferred from id).
    #[serde(default)]
    pub kind: String,
    /// Models offered (names only or full ability/pricing tables).
    #[serde(default)]
    pub models: Vec<ModelEntry>,
}

impl ProviderEntry {
    /// Identity used for merging / credential lookup (case-insensitive).
    pub fn effective_id(&self) -> String {
        if !self.id.trim().is_empty() {
            self.id.trim().to_owned()
        } else {
            self.name.trim().to_owned()
        }
    }

    /// Display name (falls back to id).
    pub fn display_name(&self) -> String {
        if !self.name.trim().is_empty() {
            self.name.trim().to_owned()
        } else {
            self.effective_id()
        }
    }

    /// Resolved wire format: explicit `kind`, else preset lookup, else
    /// OpenAI-compatible.
    pub fn adapter_kind(&self) -> AdapterKind {
        if let Some(kind) = AdapterKind::from_name(&self.kind) {
            return kind;
        }
        if let Some(preset) = crate::presets::preset(&self.effective_id()) {
            return preset.adapter_kind;
        }
        AdapterKind::OpenAiCompatible
    }

    /// Resolved auth style: preset lookup, else Bearer.
    pub fn auth_style(&self) -> AuthStyle {
        if let Some(preset) = crate::presets::preset(&self.effective_id()) {
            return preset.auth;
        }
        AuthStyle::Bearer
    }

    /// Effective base URL: configured, else preset default.
    pub fn effective_base_url(&self) -> String {
        if !self.base_url.trim().is_empty() {
            return self.base_url.trim().to_owned();
        }
        crate::presets::preset(&self.effective_id())
            .map(|preset| preset.base_url.to_owned())
            .unwrap_or_default()
    }
}

/// TOML wrapper.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
struct ProvidersTomlFile {
    #[serde(default)]
    providers: Vec<ProviderEntry>,
}

/// YAML wrapper for the `providers: [...]` mapping form.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
struct ProvidersYamlFile {
    #[serde(default)]
    providers: Vec<ProviderEntry>,
}

/// Parses Raycast `providers.yaml` text: a bare list (`- id: …`) or a
/// `providers: [...]` mapping. Empty input yields no providers.
pub fn parse_providers_yaml(text: &str) -> Result<Vec<ProviderEntry>, AiError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let value: serde_yaml::Value = serde_yaml::from_str(trimmed)?;
    if value.is_null() {
        return Ok(Vec::new());
    }
    if value.is_sequence() {
        return serde_yaml::from_str(trimmed).map_err(AiError::from);
    }
    serde_yaml::from_str::<ProvidersYamlFile>(trimmed)
        .map(|file| file.providers)
        .map_err(AiError::from)
}

/// Parses Zug `providers.toml` text. Empty input yields no providers.
pub fn parse_providers_toml(text: &str) -> Result<Vec<ProviderEntry>, AiError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    toml::from_str::<ProvidersTomlFile>(trimmed)
        .map(|file| file.providers)
        .map_err(AiError::from)
}

/// The merged provider registry: effective entries in stable order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProviderRegistry {
    /// Merged providers (see merge rule in the module docs).
    pub providers: Vec<ProviderEntry>,
}

impl ProviderRegistry {
    /// Empty registry.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Builds a registry from ordered entries (later ids overwrite earlier
    /// case-insensitive duplicates).
    pub fn from_entries(entries: Vec<ProviderEntry>) -> Self {
        Self {
            providers: merge_entries(Vec::new(), entries),
        }
    }

    /// Finds a provider by effective id (case-insensitive).
    pub fn find_provider(&self, provider_id: &str) -> Option<&ProviderEntry> {
        let needle = provider_id.trim().to_ascii_lowercase();
        self.providers
            .iter()
            .find(|entry| entry.effective_id().to_ascii_lowercase() == needle)
    }

    /// Finds a model within a provider (ids are case-sensitive on the wire;
    /// this lookup is exact).
    pub fn find_model(&self, provider_id: &str, model_id: &str) -> Option<&ModelEntry> {
        let provider = self.find_provider(provider_id)?;
        provider.models.iter().find(|model| model.id == model_id)
    }

    /// Every `(provider_id, model_id)` the registry knows.
    pub fn all_models(&self) -> Vec<(String, String)> {
        self.providers
            .iter()
            .flat_map(|entry| {
                entry
                    .models
                    .iter()
                    .map(move |model| (entry.effective_id(), model.id.clone()))
            })
            .collect()
    }

    /// USD cost estimate for one completed response (see
    /// [`ModelPricing::estimate_usd`]).
    pub fn estimate_cost_usd(
        &self,
        provider_id: &str,
        model_id: &str,
        prompt_tokens: u64,
        completion_tokens: u64,
    ) -> Option<f64> {
        let model = self.find_model(provider_id, model_id)?;
        model.pricing.estimate_usd(prompt_tokens, completion_tokens)
    }
}

/// Merges `overlay` over `base`: a case-insensitive id match replaces the
/// entry in place; new ids append in overlay order.
fn merge_entries(base: Vec<ProviderEntry>, overlay: Vec<ProviderEntry>) -> Vec<ProviderEntry> {
    let mut out = base;
    for entry in overlay {
        let id = entry.effective_id().to_ascii_lowercase();
        if let Some(existing) = out
            .iter_mut()
            .find(|existing| existing.effective_id().to_ascii_lowercase() == id)
        {
            *existing = entry;
        } else {
            out.push(entry);
        }
    }
    out
}

/// Loads and merges `providers.toml` + `providers.yaml` from `dir`.
///
/// Missing files are not errors (they contribute nothing); a file that
/// exists but does not parse is an error so the watcher can keep the
/// last-known-good registry. `providers.toml` wins on duplicate ids.
pub fn load_registry(dir: impl AsRef<Path>) -> Result<ProviderRegistry, AiError> {
    let dir = dir.as_ref();
    let toml_path = dir.join(PROVIDERS_TOML);
    let yaml_path = dir.join(PROVIDERS_YAML);
    let mut toml_entries = Vec::new();
    let mut yaml_entries = Vec::new();
    if toml_path.exists() {
        let text = std::fs::read_to_string(&toml_path).map_err(|err| {
            AiError::config(format!("cannot read {}: {err}", toml_path.display()))
        })?;
        toml_entries = parse_providers_toml(&text)
            .map_err(|err| AiError::config(format!("{}: {err}", toml_path.display())))?;
    }
    if yaml_path.exists() {
        let text = std::fs::read_to_string(&yaml_path).map_err(|err| {
            AiError::config(format!("cannot read {}: {err}", yaml_path.display()))
        })?;
        yaml_entries = parse_providers_yaml(&text)
            .map_err(|err| AiError::config(format!("{}: {err}", yaml_path.display())))?;
    }
    Ok(ProviderRegistry {
        providers: merge_entries(yaml_entries, toml_entries),
    })
}

// ---- hot reload (last-known-good) -------------------------------------------

/// One watcher outcome.
#[derive(Clone, Debug, PartialEq)]
pub enum RegistryEvent {
    /// A file changed and the merged registry loaded cleanly.
    Updated(ProviderRegistry),
    /// A file changed but did not parse; the previous registry is retained.
    Error {
        /// Human-readable message (file + parser error).
        message: String,
    },
}

/// Watches a directory's `providers.toml` / `providers.yaml` and hot-reloads
/// the merged registry, debounced by [`WATCH_DEBOUNCE`].
///
/// Dropping the watcher unregisters the `notify` watch; the background
/// thread then exits on its next poll (~25 ms).
#[derive(Debug)]
pub struct ProviderWatcher {
    snapshot: Arc<RwLock<ProviderRegistry>>,
    rx: mpsc::Receiver<RegistryEvent>,
    _watcher: notify::RecommendedWatcher,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
}

impl ProviderWatcher {
    /// Starts watching `dir` seeded with `initial` (the last-known-good
    /// registry). Creates the directory if needed.
    pub fn start(dir: impl AsRef<Path>, initial: ProviderRegistry) -> Result<Self, AiError> {
        let dir = dir.as_ref().to_owned();
        std::fs::create_dir_all(&dir)
            .map_err(|err| AiError::config(format!("cannot create {}: {err}", dir.display())))?;

        let (notify_tx, notify_rx) = mpsc::channel::<()>();
        let watcher = notify::RecommendedWatcher::new(
            move |_: Result<notify::Event, notify::Error>| {
                let _ = notify_tx.send(());
            },
            notify::Config::default(),
        )
        .map_err(|err| AiError::config(format!("watch failed: {err}")))?;
        let mut watcher = watcher;
        watcher
            .watch(&dir, notify::RecursiveMode::NonRecursive)
            .map_err(|err| AiError::config(format!("watch {} failed: {err}", dir.display())))?;

        let snapshot = Arc::new(RwLock::new(initial));
        let (tx, rx) = mpsc::channel::<RegistryEvent>();
        let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread_snapshot = Arc::clone(&snapshot);
        let thread_shutdown = Arc::clone(&shutdown);
        std::thread::Builder::new()
            .name("zug-provider-watcher".to_owned())
            .spawn(move || {
                run_loop(dir, thread_snapshot, notify_rx, tx, thread_shutdown);
            })
            .map_err(|err| AiError::config(format!("spawn watcher thread: {err}")))?;

        Ok(Self {
            snapshot,
            rx,
            _watcher: watcher,
            shutdown,
        })
    }

    /// Current last-known-good registry (cheap clone).
    pub fn snapshot(&self) -> ProviderRegistry {
        self.snapshot
            .read()
            .expect("provider snapshot lock")
            .clone()
    }

    /// Blocking receive with timeout.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<RegistryEvent, mpsc::RecvTimeoutError> {
        self.rx.recv_timeout(timeout)
    }

    /// Non-blocking receive.
    pub fn try_recv(&self) -> Result<RegistryEvent, mpsc::TryRecvError> {
        self.rx.try_recv()
    }
}

impl Drop for ProviderWatcher {
    fn drop(&mut self) {
        // The thread exits on its next poll (~25 ms) after this flag is
        // set. We do not join here so dropping never blocks the caller for
        // long; the detached thread then exits promptly on its own.
        self.shutdown
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

fn run_loop(
    dir: PathBuf,
    snapshot: Arc<RwLock<ProviderRegistry>>,
    notify_rx: mpsc::Receiver<()>,
    tx: mpsc::Sender<RegistryEvent>,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
) {
    let mut deadline: Option<Instant> = None;
    loop {
        if shutdown.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        match notify_rx.recv_timeout(WATCH_POLL) {
            Ok(()) => deadline = Some(Instant::now() + WATCH_DEBOUNCE),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        if let Some(due) = deadline {
            if Instant::now() >= due {
                deadline = None;
                match load_registry(&dir) {
                    Ok(registry) => {
                        *snapshot.write().expect("provider snapshot lock") = registry.clone();
                        if tx.send(RegistryEvent::Updated(registry)).is_err() {
                            return;
                        }
                    }
                    Err(err) => {
                        // Last-known-good retention: snapshot untouched.
                        if tx
                            .send(RegistryEvent::Error {
                                message: err.to_string(),
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        use std::time::{SystemTime, UNIX_EPOCH};
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let candidate = std::env::temp_dir()
            .join("zug-ai")
            .join(name)
            .join(format!("{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&candidate).unwrap();
        candidate
    }

    const TOML_SAMPLE: &str = r#"[[providers]]
id = "openai"
name = "OpenAI"
base_url = "https://api.openai.com/v1"
kind = "openai"
models = ["gpt-4o-mini"]

[[providers]]
id = "custom"
base_url = "https://my-proxy.example/v1"
kind = "openai-compatible"
[[providers.models]]
id = "claude-sonnet-4"
vision = true
input_per_mtok = 3.0
output_per_mtok = 15.0
"#;

    const YAML_SAMPLE: &str = r#"- id: anthropic
  name: Anthropic
  base_url: https://api.anthropic.com/v1
  models:
    - id: claude-sonnet-4
      vision: true
      tools: true
      reasoning_effort: [low, medium, high]
    - claude-opus-x
"#;

    #[test]
    fn parses_zug_providers_toml_with_strings_and_tables() {
        let entries = parse_providers_toml(TOML_SAMPLE).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].effective_id(), "openai");
        assert_eq!(entries[0].models[0].id, "gpt-4o-mini");
        assert_eq!(entries[0].adapter_kind(), AdapterKind::OpenAi);
        let custom = &entries[1];
        assert_eq!(custom.adapter_kind(), AdapterKind::OpenAiCompatible);
        let model = &custom.models[0];
        assert_eq!(model.id, "claude-sonnet-4");
        assert!(model.capabilities.vision);
        assert_eq!(model.pricing.input_per_mtok, Some(3.0));
    }

    #[test]
    fn parses_raycast_providers_yaml_bare_list_and_mapping() {
        let entries = parse_providers_yaml(YAML_SAMPLE).unwrap();
        assert_eq!(entries.len(), 1);
        let provider = &entries[0];
        assert_eq!(provider.effective_id(), "anthropic");
        assert_eq!(provider.display_name(), "Anthropic");
        assert_eq!(provider.adapter_kind(), AdapterKind::Anthropic);
        assert_eq!(provider.models.len(), 2);
        let first = &provider.models[0].capabilities;
        assert!(first.vision);
        assert!(first.tools);
        assert!(first.supports_reasoning());

        let mapped = parse_providers_yaml(
            "providers:\n  - id: ollama\n    base_url: http://localhost:11434\n    models: [llama3.1]\n",
        )
        .unwrap();
        assert_eq!(mapped.len(), 1);
        assert_eq!(mapped[0].models[0].id, "llama3.1");
        assert_eq!(mapped[0].adapter_kind(), AdapterKind::Ollama);
    }

    #[test]
    fn model_entries_round_trip_through_json() {
        // Proves both shapes coexist: string entries stay strings, table
        // entries keep abilities through serialize, then re-parse.
        let entry = ModelEntry {
            id: "x".to_owned(),
            capabilities: ModelCapabilities {
                temperature: Some(TemperatureAbility::Value(0.7)),
                vision: true,
                ..ModelCapabilities::default()
            },
            ..ModelEntry::bare("x")
        };
        let text = serde_json::to_string(&entry).unwrap();
        let parsed: ModelEntry = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed.id, "x");
        assert!(parsed.capabilities.vision);
        assert_eq!(parsed.capabilities.default_temperature(), Some(0.7));
        let bare = serde_json::to_string(&ModelEntry::bare("plain")).unwrap();
        assert_eq!(bare, "\"plain\"");
    }

    #[test]
    fn effective_id_falls_back_to_name() {
        let entry: ProviderEntry =
            toml::from_str("name = \"My Proxy\"\nbase_url = \"https://x/v1\"\n").unwrap();
        assert_eq!(entry.effective_id(), "My Proxy");
        assert_eq!(entry.display_name(), "My Proxy");
    }

    #[test]
    fn registry_lookup_and_cost_estimate() {
        let registry = ProviderRegistry::from_entries(vec![ProviderEntry {
            id: "custom".to_owned(),
            name: "Custom".to_owned(),
            base_url: "https://x/v1".to_owned(),
            kind: "openai-compatible".to_owned(),
            models: vec![ModelEntry {
                id: "m1".to_owned(),
                capabilities: ModelCapabilities::default(),
                pricing: ModelPricing {
                    input_per_mtok: Some(2.0),
                    output_per_mtok: Some(8.0),
                    currency: "USD".to_owned(),
                },
            }],
        }]);
        assert!(registry.find_provider("CUSTOM").is_some());
        assert!(registry.find_provider("missing").is_none());
        // 1M input + 0.5M output: 2.0*1 + 8.0*0.5 = 6.0.
        let cost = registry
            .estimate_cost_usd("custom", "m1", 1_000_000, 500_000)
            .unwrap();
        assert!((cost - 6.0).abs() < 1e-9, "cost: {cost}");
        assert!(registry
            .estimate_cost_usd("custom", "other", 1, 1)
            .is_none());
        assert_eq!(
            registry.all_models(),
            vec![("custom".to_owned(), "m1".to_owned())]
        );
    }

    #[test]
    fn load_registry_merges_yaml_then_toml_with_toml_winning() {
        let dir = temp_dir("merge");
        std::fs::write(
            dir.join(PROVIDERS_YAML),
            "- id: openai\n  base_url: https://yaml.example/v1\n  models: [yaml-model]\n- id: shared\n  base_url: https://yaml.example/v1\n  models: [a]\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(PROVIDERS_TOML),
            "[[providers]]\nid = \"openai\"\nbase_url = \"https://toml.example/v1\"\nmodels = [\"toml-model\"]\n[[providers]]\nid = \"shared\"\nbase_url = \"https://toml.example/v1\"\nmodels = [\"b\"]\n",
        )
        .unwrap();
        let registry = load_registry(&dir).unwrap();
        assert_eq!(registry.providers.len(), 2);
        let openai = registry.find_provider("openai").unwrap();
        assert_eq!(openai.base_url, "https://toml.example/v1");
        assert_eq!(openai.models[0].id, "toml-model");
        assert_eq!(registry.find_provider("shared").unwrap().models[0].id, "b");
    }

    #[test]
    fn load_registry_missing_files_yield_empty_invalid_yields_error() {
        let dir = temp_dir("empty");
        assert!(load_registry(&dir).unwrap().providers.is_empty());
        std::fs::write(dir.join(PROVIDERS_TOML), "[[providers]\nbroken").unwrap();
        assert!(load_registry(&dir).is_err(), "invalid TOML must error");
    }

    #[test]
    fn empty_text_parses_to_empty_registries() {
        assert!(parse_providers_toml("").unwrap().is_empty());
        assert!(parse_providers_yaml("").unwrap().is_empty());
        assert!(parse_providers_yaml("   \n").unwrap().is_empty());
    }

    #[test]
    fn capabilities_helpers_cover_temperature_forms() {
        let mut caps = ModelCapabilities::default();
        assert!(!caps.supports_temperature());
        caps.temperature = Some(TemperatureAbility::Bool(true));
        assert!(caps.supports_temperature());
        assert_eq!(caps.default_temperature(), None);
        caps.temperature = Some(TemperatureAbility::Value(0.7));
        assert!(caps.supports_temperature());
        assert_eq!(caps.default_temperature(), Some(0.7));
    }

    #[test]
    fn watcher_keeps_last_known_good_on_invalid_edit() {
        let dir = temp_dir("watcher");
        std::fs::write(dir.join(PROVIDERS_TOML), TOML_SAMPLE).unwrap();
        let initial = load_registry(&dir).unwrap();
        let watcher = ProviderWatcher::start(&dir, initial.clone()).unwrap();
        assert_eq!(watcher.snapshot(), initial, "seeded from initial");

        // Invalid edit, then a valid one; drain events until each lands.
        std::fs::write(dir.join(PROVIDERS_TOML), "[[providers]\nbroken = =").unwrap();
        let mut saw_error = false;
        let mut saw_updated = false;
        let deadline = Instant::now() + Duration::from_secs(6);
        // Write the fix after the error lands so the two reloads stay
        // ordered; then confirm the final snapshot carries the fix.
        loop {
            if Instant::now() >= deadline {
                break;
            }
            match watcher.recv_timeout(Duration::from_millis(500)) {
                Ok(RegistryEvent::Error { .. }) => {
                    saw_error = true;
                    assert_eq!(watcher.snapshot(), initial, "last-known-good retained");
                    std::fs::write(
                        dir.join(PROVIDERS_TOML),
                        "[[providers]]\nid = \"openai\"\nbase_url = \"https://api.openai.com/v1\"\nmodels = [\"gpt-4o\"]\n",
                    )
                    .unwrap();
                }
                Ok(RegistryEvent::Updated(registry)) => {
                    saw_updated = registry.providers.len() == 1
                        && registry.providers[0].models[0].id == "gpt-4o";
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if saw_error && saw_updated {
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(saw_error, "invalid edit must surface Error");
        assert!(saw_updated, "fixing the file must surface Updated");
        assert_eq!(
            watcher.snapshot().providers[0].models[0].id,
            "gpt-4o",
            "snapshot follows the fix"
        );
    }
}
