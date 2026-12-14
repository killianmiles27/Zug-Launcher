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
//! * **AI-01 / AI-05 / AI-06 / AI-08 / AI-09 / AI-12** — Quick AI session
//!   ([`quick_ai`]), AI Chat window store ([`chat_store`]), Markdown/Mermaid
//!   model ([`markdown`]), AI Commands ([`commands`]), Quick Fix
//!   ([`quick_fix`]) and the usage/cost meter ([`usage`]).
//!
//! * **AI-07** — `@` context mentions & attachments ([`context`]).
//! * **AI-10** — Tools: web search, fetch/read page, MCP client, and
//!   the extension tool bridge ([`tools`], [`mcp`]).
//! * **AI-11** — Agent mode: the multi-step tool-calling loop with an
//!   approval gate, retry, and the sandboxed code-runner abstraction
//!   ([`agent`]).
//!
//! [`AiError`] messages never include API key material (constructors,
//! `Display`, and `Debug` all pass through the secret redactor in
//! [`error`]); auth headers, URL credentials, and request bodies are
//! redacted in `Debug` output; dry-run / applied log details carry only
//! target names, request labels, blob lengths, and query/code lengths.

pub mod adapter;
pub mod agent;
pub mod chat_store;
pub mod commands;
pub mod config;
pub mod context;
pub mod error;
pub mod markdown;
pub mod mcp;
pub mod oauth;
pub mod picker;
pub mod presets;
pub mod quick_ai;
pub mod quick_fix;
pub mod screen_intent;
pub mod secret;
pub mod structured;
pub mod tools;
pub mod transport;
pub mod usage;
pub mod web_live;

pub use adapter::{
    adapter_for, join_deltas, request_label, sse_data_payloads, AdapterKind, AnthropicAdapter,
    BuiltRequest, ChatRequest, ChatResponse, CompatAdapter, FakeAdapter, GeminiAdapter, LlmAdapter,
    Message, OllamaAdapter, OpenAiAdapter, OpenAiResponsesAdapter, Role, StreamDelta, Usage,
};
pub use agent::{
    Agent, AgentAction, AgentPlanner, AgentResult, AgentStep, Approval, Approver, CodeOutput,
    CodeRunner, DryRunCodeRunner, FakeApprover, FakeCodeRunner, FakePlanner, JobObjectDescriptor,
    SandboxLimits, StepBudget,
};
pub use chat_store::{now_ms, ChatStore, Conversation, MessageRec, Project, SearchHit};
pub use commands::{
    builtin_by_id, builtin_commands, placeholders_in, render_command, render_template,
    resolve_model, AiCommand, OutputMode, RenderedCommand, TemplateContext, PLACEHOLDERS,
};
pub use config::{
    load_registry, parse_providers_toml, parse_providers_yaml, ModelCapabilities, ModelEntry,
    ModelPricing, ProviderEntry, ProviderRegistry, ReasoningAbility, RegistryEvent,
    TemperatureAbility, PROVIDERS_TOML, PROVIDERS_YAML, WATCH_DEBOUNCE,
};
pub use context::{
    expand_mentions, fixture_png, mention_menu, parse_mentions, png_info, truncate_text,
    Attachment, BitBltCapture, ContextBundle, ContextResolver, FakeContextResolver, Mention,
    MentionKind, ScreenCapture, WindowTextReader, MAX_ATTACHMENT_CHARS,
};
pub use error::AiError;
pub use markdown::{
    escape_xml, is_wide_table, parse_markdown, render_mermaid_svg, Block, MarkdownDoc,
    WIDE_TABLE_THRESHOLD,
};
pub use mcp::{
    decode_response, encode_request, flatten_text, mcp_tool_name, parse_sse_responses,
    FakeMcpTransport, HttpMcpTransport, JsonRpcRequest, JsonRpcResponse, McpClient, McpConfig,
    McpServerConfig, McpToolAdapter, McpToolDef, McpTransport, StdioMcpTransport,
};
pub use picker::{
    clamp_temperature, fetch_models, parse_models_body, AiDefaults, AutoDefaults, AutoTier,
    EffortChip, ModelInfo, ModelListKind, ModelListTransport, ModelRef, Surface, TEMPERATURE_CHIPS,
};
pub use presets::{is_known_preset, preset, preset_ids, AuthStyle, ProviderPreset, PRESETS};
pub use quick_ai::{QuickAiSession, Turn, DEFAULT_INACTIVITY_TIMEOUT};
pub use quick_fix::{
    apply_fix, build_prompt, cheapest_model, plan_quick_fix, QuickFixOutcome, QuickFixPlan,
    SelectionReplacer,
};
pub use secret::{
    credential_target, zeroize_bytes, CredentialManagerStore, MemorySecretStore, SecretBuf,
    SecretStore, CREDENTIAL_TARGET_PREFIX,
};
pub use tools::{
    collapse_ws, decode_entities, html_to_markdown, ExtensionTool, ExtensionToolBridge, FakeTool,
    FetchPageTool, SearchProvider, SearchResult, Tool, ToolDescriptor, ToolOutcome, ToolRegistry,
    WebSearchTool,
};
pub use usage::{
    budget_status_for_spend, month_bounds_ms, month_of, BudgetStatus, Totals, UsageRecord,
    UsageTracker, OVER_AT, WARN_AT,
};

/// Test-only lock serializing environment-variable mutations (`ZUG_DRY_RUN`).
/// `zug_platform::dry_run_enabled()` reads the process env, so tests that
/// toggle it must take this lock (see `secret` dry-run coverage).
#[cfg(test)]
pub(crate) static TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
