//! BYOK AI subsystem (`zug-ai`).
//!
//! Three features in one crate:
//!
//! * **AI-02** — Credential Manager secret store ([`secret`]), provider
//!   presets ([`presets`]), native + SSE adapters ([`adapter`]), and the
//!   injectable HTTP seam ([`transport`]). Requests go device → provider,
//!   never proxied. Keys live in Windows Credential Manager under
//!   `ZugLauncher/ai/<provider>` (see [`secret::CREDENTIAL_TARGET_PREFIX`]),
//!   never in TOML/YAML or logs. Lab/test paths use the in-memory
//!   [`secret::MemorySecretStore`] and [`adapter::FakeAdapter`] over
//!   [`zug_lab::FakeAiProvider`], so tests/lab never touch live network.
//! * **AI-03** — `providers.toml` + Raycast `providers.yaml` parsing,
//!   per-model pricing for the cost meter, and debounced hot reload with
//!   last-known-good retention ([`config`]).
//! * **AI-04** — Model picker and defaults: per-surface defaults, Auto
//!   tiers, reasoning/temperature chips, and `/models` parsing through an
//!   injectable transport ([`picker`]).
//!
//! [`AiError`] messages never include API key material; auth headers are
//! redacted in `Debug` output; dry-run / applied log details carry only
//! target names, request labels, and blob lengths.

pub mod adapter;
pub mod config;
pub mod error;
pub mod picker;
pub mod presets;
pub mod secret;
pub mod transport;

pub use adapter::{
    adapter_for, join_deltas, request_label, sse_data_payloads, AdapterKind, AnthropicAdapter,
    BuiltRequest, ChatRequest, ChatResponse, CompatAdapter, FakeAdapter, GeminiAdapter, LlmAdapter,
    Message, OllamaAdapter, OpenAiAdapter, OpenAiResponsesAdapter, Role, StreamDelta, Usage,
};
pub use config::{
    load_registry, parse_providers_toml, parse_providers_yaml, ModelCapabilities, ModelEntry,
    ModelPricing, ProviderEntry, ProviderRegistry, ReasoningAbility, RegistryEvent,
    TemperatureAbility, PROVIDERS_TOML, PROVIDERS_YAML, WATCH_DEBOUNCE,
};
pub use error::AiError;
pub use picker::{
    clamp_temperature, fetch_models, parse_models_body, AiDefaults, AutoDefaults, AutoTier,
    EffortChip, ModelInfo, ModelListKind, ModelListTransport, ModelRef, Surface, TEMPERATURE_CHIPS,
};
pub use presets::{is_known_preset, preset, preset_ids, AuthStyle, ProviderPreset, PRESETS};
pub use secret::{
    credential_target, zeroize_bytes, CredentialManagerStore, MemorySecretStore, SecretBuf,
    SecretStore, CREDENTIAL_TARGET_PREFIX,
};

/// Test-only lock serializing environment-variable mutations (`ZUG_DRY_RUN`).
/// `zug_platform::dry_run_enabled()` reads the process env, so tests that
/// toggle it must take this lock (see `secret` dry-run coverage).
#[cfg(test)]
pub(crate) static TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
