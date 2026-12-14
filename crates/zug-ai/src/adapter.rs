//! Native LLM adapters (AI-02): request builders, response parsers, and
//! SSE/stream parsers per wire format.
//!
//! Design notes (all paths offline-testable):
//!
//! * Adapters are pure value transformations: [`LlmAdapter::build_chat`]
//!   turns a [`ChatRequest`] into a [`BuiltRequest`], and
//!   [`LlmAdapter::parse_chat`] / the SSE parsers turn a response body into
//!   a [`ChatResponse`] / text deltas. No sockets, no clocks, so unit tests
//!   feed canned JSON / SSE text and assert on exact strings.
//! * The live HTTP hop lives in [`crate::transport`] behind the injectable
//!   [`crate::transport::HttpTransport`] seam: tests use
//!   [`crate::transport::MockTransport`], lab uses the fake adapter, and
//!   production uses `ReqwestTransport` (which refuses to send while
//!   dry-run/lab is on). Zero live network calls in tests/lab.
//! * Streaming is proven by parsing SSE text: each adapter converts a full
//!   SSE payload into concatenated text deltas. The blocking transport
//!   collects the event stream then parses it; an incremental async path
//!   can reuse the same per-event parsers without changing the wire logic.
//!
//! Wire formats:
//!
//! * OpenAI Chat Completions (`POST {base}/chat/completions`) plus the
//!   Responses API (`POST {base}/responses`) for OpenAI proper.
//! * Anthropic Messages (`POST {base}/messages`).
//! * Gemini `generateContent` / `streamGenerateContent?alt=sse`.
//! * Ollama native `/api/chat` (JSON lines) and `/api/tags` for models.
//! * Generic OpenAI-compatible (OpenRouter, Groq, Mistral, xAI, DeepSeek,
//!   Together, Fireworks, Azure, LM Studio, llama.cpp, vLLM) reuses the
//!   Chat Completions shape with the preset's auth header. Azure differs
//!   only in the `api-key` header (see [`crate::presets::AuthStyle`]).

use serde::{Deserialize, Serialize};

use crate::{presets::AuthStyle, secret::SecretBuf, AiError};
use zug_lab::FakeAiProvider;

/// Which wire format an adapter speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AdapterKind {
    /// OpenAI (Chat Completions + Responses).
    OpenAi,
    /// Anthropic Messages.
    Anthropic,
    /// Google Gemini.
    Gemini,
    /// OpenAI-compatible (OpenRouter/Groq/Mistral/xAI/DeepSeek/Together/
    /// Fireworks/LM Studio/llama.cpp/vLLM/custom).
    OpenAiCompatible,
    /// Azure OpenAI (OpenAI-compatible with `api-key` header).
    OpenAiCompatibleAzure,
    /// Ollama native.
    Ollama,
    /// In-memory fake ([`zug_lab::FakeAiProvider`]); lab only.
    Fake,
}

impl AdapterKind {
    /// Stable string for registry / model-picker dispatch.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::OpenAiCompatible => "openai-compatible",
            Self::OpenAiCompatibleAzure => "azure-openai",
            Self::Ollama => "ollama",
            Self::Fake => "fake",
        }
    }

    /// Parses [`Self::as_str`] output (case-insensitive).
    pub fn from_name(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "openai" => Some(Self::OpenAi),
            "anthropic" | "claude" => Some(Self::Anthropic),
            "gemini" | "google" | "google-gemini" => Some(Self::Gemini),
            "openai-compatible" | "compatible" | "custom" => Some(Self::OpenAiCompatible),
            "azure-openai" | "azure" => Some(Self::OpenAiCompatibleAzure),
            "ollama" => Some(Self::Ollama),
            "fake" => Some(Self::Fake),
            _ => None,
        }
    }
}

/// One chat role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
}

/// One image attached to a message (multimodal / vision).
///
/// `base64` is the raw image bytes encoded with standard base64
/// ([`encode_base64`]); adapters embed it as a data URL or inline part
/// so uploads never touch the network seam separately.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImagePart {
    /// MIME type (`"image/png"`, …).
    pub mime: String,
    /// Standard base64 (padded) of the image bytes.
    pub base64: String,
}

/// One chat message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    /// Who speaks.
    pub role: Role,
    /// Message text.
    pub content: String,
    /// Attached images (empty for text-only messages; skipped on the
    /// wire so text-only payloads keep their exact legacy shape).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImagePart>,
}

impl Message {
    /// Chat message factory.
    pub fn new(role: Role, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            images: Vec::new(),
        }
    }

    /// Shorthand for a user message.
    pub fn user(content: impl Into<String>) -> Self {
        Self::new(Role::User, content)
    }

    /// User message with attached images.
    pub fn user_with_images(content: impl Into<String>, images: Vec<ImagePart>) -> Self {
        Self {
            role: Role::User,
            content: content.into(),
            images,
        }
    }
}

/// Standard base64 (padded) encoding of `bytes`.
///
/// Pure and offline; vision adapters use it to build data URLs /
/// inline image payloads from raw screenshot bytes.
pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = ((u32::from(chunk[0])) << 16)
            | ((u32::from(*chunk.get(1).unwrap_or(&0))) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// One chat completion / message request.
///
/// `Debug` is log-safe (manual impl below): it summarises the prompt
/// (`messages` / `system`) by counts and byte lengths instead of
/// printing message text or attached image data verbatim.
#[derive(Clone, PartialEq)]
pub struct ChatRequest {
    /// Model id (or Azure deployment name).
    pub model: String,
    /// Conversation (system turns are handled per adapter).
    pub messages: Vec<Message>,
    /// Sampling temperature, if the caller pinned one.
    pub temperature: Option<f32>,
    /// Reasoning effort, e.g. `"low"` / `"medium"` / `"high"` (o-series,
    /// GPT-5 family, Claude thinking). Sent on OpenAI/Anthropic only.
    pub reasoning_effort: Option<String>,
    /// Whether the caller wants a streamed answer.
    pub stream: bool,
    /// System preamble (merged into the first system message by most
    /// adapters; Anthropic sends it as `system`).
    pub system: Option<String>,
    /// Session hint (ignored by all adapters today; reserved).
    pub conversation_id: Option<String>,
}

impl std::fmt::Debug for ChatRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let content_bytes: usize = self.messages.iter().map(|m| m.content.len()).sum();
        let image_count: usize = self.messages.iter().map(|m| m.images.len()).sum();
        let messages = format!(
            "••• ({} messages, {content_bytes} bytes, {image_count} images)",
            self.messages.len()
        );
        let system = self
            .system
            .as_ref()
            .map(|s| format!("••• ({} bytes)", s.len()));
        let conversation_id = self.conversation_id.as_ref().map(|_| "•••");
        f.debug_struct("ChatRequest")
            .field("model", &self.model)
            .field("messages", &messages)
            .field("temperature", &self.temperature)
            .field("reasoning_effort", &self.reasoning_effort)
            .field("stream", &self.stream)
            .field("system", &system)
            .field("conversation_id", &conversation_id)
            .finish()
    }
}

impl ChatRequest {
    /// Single-turn user request (the Quick AI shape).
    pub fn single(model: impl Into<String>, prompt: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            messages: vec![Message::user(prompt)],
            temperature: None,
            reasoning_effort: None,
            stream: false,
            system: None,
            conversation_id: None,
        }
    }
}

/// Token counts from a provider `usage` block.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    /// Prompt / input tokens.
    pub prompt_tokens: u64,
    /// Completion / output tokens.
    pub completion_tokens: u64,
}

impl Usage {
    /// Total tokens (if the provider only reports a total, the missing
    /// half stays `0`).
    pub fn total(&self) -> u64 {
        self.prompt_tokens + self.completion_tokens
    }
}

/// One completed chat response.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatResponse {
    /// Assistant text.
    pub text: String,
    /// Model that answered (echoed from the wire, else the request model).
    pub model: String,
    /// Token usage (zeroes when the provider omits it).
    pub usage: Usage,
}

/// One streamed text delta.
#[derive(Clone, Debug, PartialEq)]
pub struct StreamDelta {
    /// Incremental text (may be empty for a terminator).
    pub text: String,
    /// Whether this delta is the last one in the stream.
    pub done: bool,
}

/// A fully-built HTTP request. `Debug` is log-safe: auth headers, URL
/// credentials, and the body (which carries the user's prompt) are
/// redacted/summarised, so a `BuiltRequest` can be logged / asserted on
/// safely.
#[derive(Clone)]
pub struct BuiltRequest {
    /// HTTP method (`"POST"` for chat, `"GET"` for model lists).
    pub method: &'static str,
    /// Full URL (for Gemini `GET` model lists this includes query-free path).
    pub url: String,
    /// Headers in send order (auth included; redacted in `Debug`).
    pub headers: Vec<(String, String)>,
    /// JSON body (`Null` for `GET`).
    pub body: serde_json::Value,
}

/// Whether a header carries the API key. Delegates to the secretish-name
/// heuristic so provider-specific spellings (`X-Subscription-Token` for
/// Brave search, `Cookie`, …) are covered too, not just the chat auth
/// styles.
pub fn is_auth_header(name: &str) -> bool {
    crate::error::is_secretish_key_name(name)
}

impl std::fmt::Debug for BuiltRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let headers: Vec<(String, String)> = self
            .headers
            .iter()
            .map(|(name, value)| {
                if is_auth_header(name) {
                    (name.clone(), "•••".to_owned())
                } else {
                    (name.clone(), value.clone())
                }
            })
            .collect();
        // The URL goes through `request_label` (host + path only, no
        // query/fragment/userinfo) and the body is summarised by size:
        // the body carries the user's prompt, so neither may be printed.
        let body_len = serde_json::to_string(&self.body).map_or(0, |text| text.len());
        f.debug_struct("BuiltRequest")
            .field("method", &self.method)
            .field("url", &request_label(&self.url))
            .field("headers", &headers)
            .field("body", &format!("••• ({body_len} bytes)"))
            .finish()
    }
}

impl BuiltRequest {
    /// Reads a (possibly auth) header value for tests. Production code
    /// should only send the request — never log the value.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(entry, _)| entry.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The `Authorization` header value, if present.
    pub fn auth_header(&self) -> Option<&str> {
        self.header("Authorization")
    }
}

/// Strips trailing slashes so `{base}/chat/completions` never doubles a `/`.
pub fn join_url(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

/// Human-safe request label for dry-run / applied details: scheme + host +
/// path only (no query, no headers, no body, no URL userinfo) so no prompt
/// or key can leak. The label is additionally passed through the secret
/// redactor so a credential embedded in the path cannot slip through.
pub fn request_label(url: &str) -> String {
    // URLs in this crate are `scheme://host/path`; drop the query/fragment
    // first and then keep `host` + the path *below* it — the old version
    // concatenated the whole `host/path` rest onto the host, labelling every
    // request `api.openai.com/api.openai.com/v1/chat/completions`.
    let before_query = url.split(['?', '#']).next().unwrap_or(url);
    let rest = before_query
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(before_query);
    let authority = rest.split('/').next().unwrap_or("");
    let path = rest.strip_prefix(authority).unwrap_or("");
    // Strip URL userinfo (`user:pass@host`) from the authority.
    let host = authority.rsplit('@').next().unwrap_or(authority);
    crate::error::redact_secrets(&format!("{host}{path}"))
}

/// The wire adapter contract: pure build + parse, no I/O.
pub trait LlmAdapter: Send + Sync {
    /// Wire format implemented here.
    fn kind(&self) -> AdapterKind;

    /// Provider id used as the Credential Manager prefix/suffix key.
    fn provider_id(&self) -> &'static str;

    /// Builds a chat request against `base_url` with `api_key`
    /// (`None` for local / keyless presets).
    fn build_chat(
        &self,
        base_url: &str,
        request: &ChatRequest,
        api_key: Option<&SecretBuf>,
    ) -> BuiltRequest;

    /// Parses a non-streaming JSON response body.
    fn parse_chat(&self, body: &serde_json::Value) -> Result<ChatResponse, AiError>;

    /// Parses an SSE payload (raw text, possibly several `data:` lines)
    /// into text deltas. `[DONE]` terminators produce a single empty
    /// `done` delta; unparsable lines are skipped.
    fn parse_sse_text(&self, payload: &str) -> Vec<StreamDelta>;

    /// URL for the `/models`-style model list (AI-04).
    fn models_url(&self, base_url: &str) -> String;
}

/// Pushes the auth header for `style`, if a key is present. Local / keyless
/// presets send no auth header at all.
pub fn push_auth(headers: &mut Vec<(String, String)>, style: AuthStyle, key: Option<&SecretBuf>) {
    let Some(key) = key else { return };
    match style {
        AuthStyle::Bearer => headers.push((
            "Authorization".to_owned(),
            format!("Bearer {}", key.as_str()),
        )),
        AuthStyle::XApiKey => headers.push(("x-api-key".to_owned(), key.as_str().to_owned())),
        AuthStyle::GoogleKey => {
            headers.push(("x-goog-api-key".to_owned(), key.as_str().to_owned()))
        }
        AuthStyle::AzureKey => headers.push(("api-key".to_owned(), key.as_str().to_owned())),
        AuthStyle::None => {}
    }
}

/// Collects user-visible text from a chat-style `messages` list: system
/// turns are dropped (callers send `request.system` through the adapter's
/// native system field) and the rest pass through verbatim.
fn chat_messages(request: &ChatRequest) -> Vec<serde_json::Value> {
    request
        .messages
        .iter()
        .filter(|message| message.role != Role::System)
        .map(|message| {
            serde_json::json!({
                "role": match message.role {
                    Role::System => "system",
                    Role::User => "user",
                    Role::Assistant => "assistant",
                },
                "content": message.content,
            })
        })
        .collect()
}

/// Wire role string (`"user"` / `"assistant"`; system turns are filtered
/// out before this is called).
fn wire_role(role: Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
    }
}

/// OpenAI / compatible `content`: a plain string when the message has no
/// images (exact legacy shape), else a parts array with the text first
/// and one `image_url` data-URL part per image.
fn openai_content(message: &Message) -> serde_json::Value {
    if message.images.is_empty() {
        return serde_json::json!(message.content);
    }
    let mut parts = vec![serde_json::json!({"type": "text", "text": message.content})];
    for image in &message.images {
        parts.push(serde_json::json!({
            "type": "image_url",
            "image_url": {"url": format!("data:{};base64,{}", image.mime, image.base64)}
        }));
    }
    serde_json::Value::Array(parts)
}

/// Anthropic `content`: a plain string when the message has no images,
/// else image blocks (base64 source) first, then the text block.
fn anthropic_content(message: &Message) -> serde_json::Value {
    if message.images.is_empty() {
        return serde_json::json!(message.content);
    }
    let mut parts: Vec<serde_json::Value> = message
        .images
        .iter()
        .map(|image| {
            serde_json::json!({
                "type": "image",
                "source": {"type": "base64", "media_type": image.mime, "data": image.base64}
            })
        })
        .collect();
    parts.push(serde_json::json!({"type": "text", "text": message.content}));
    serde_json::Value::Array(parts)
}

/// OpenAI / compatible chat messages (multimodal-aware).
fn openai_messages(request: &ChatRequest) -> Vec<serde_json::Value> {
    request
        .messages
        .iter()
        .filter(|message| message.role != Role::System)
        .map(|message| {
            serde_json::json!({
                "role": wire_role(message.role),
                "content": openai_content(message),
            })
        })
        .collect()
}

/// Anthropic chat messages (multimodal-aware).
fn anthropic_messages(request: &ChatRequest) -> Vec<serde_json::Value> {
    request
        .messages
        .iter()
        .filter(|message| message.role != Role::System)
        .map(|message| {
            serde_json::json!({
                "role": wire_role(message.role),
                "content": anthropic_content(message),
            })
        })
        .collect()
}

/// Ollama `/api/chat` messages: plain string content, plus an `images`
/// array of base64 payloads when the message carries images.
fn ollama_messages(request: &ChatRequest) -> Vec<serde_json::Value> {
    request
        .messages
        .iter()
        .filter(|message| message.role != Role::System)
        .map(|message| {
            let mut entry = serde_json::json!({
                "role": wire_role(message.role),
                "content": message.content,
            });
            if !message.images.is_empty() {
                entry["images"] = serde_json::Value::Array(
                    message
                        .images
                        .iter()
                        .map(|image| serde_json::Value::String(image.base64.clone()))
                        .collect(),
                );
            }
            entry
        })
        .collect()
}

/// Reads `usage.prompt_tokens` / `completion_tokens` (OpenAI shape) if present.
fn openai_usage(body: &serde_json::Value) -> Usage {
    let prompt = body
        .get("usage")
        .and_then(|usage| usage.get("prompt_tokens"))
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let completion = body
        .get("usage")
        .and_then(|usage| usage.get("completion_tokens"))
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    Usage {
        prompt_tokens: prompt,
        completion_tokens: completion,
    }
}

/// Splits SSE text into `data:` payloads (skips `event:` / comments, joins
/// multi-line `data:` groups per the SSE spec).
pub fn sse_data_payloads(payload: &str) -> Vec<String> {
    let mut payloads = Vec::new();
    let mut current: Vec<String> = Vec::new();
    for line in payload.lines() {
        if line.is_empty() {
            if !current.is_empty() {
                let joined = current.join("\n");
                if !joined.trim().is_empty() {
                    payloads.push(joined);
                }
                current.clear();
            }
            continue;
        }
        if let Some(data) = line.strip_prefix("data:") {
            current.push(data.trim_start().to_owned());
        }
    }
    if !current.is_empty() {
        let joined = current.join("\n");
        if !joined.trim().is_empty() {
            payloads.push(joined);
        }
    }
    payloads
}

/// Parses one OpenAI Chat Completions SSE payload sequence into deltas.
pub fn parse_openai_chat_sse(payload: &str) -> Vec<StreamDelta> {
    let mut deltas = Vec::new();
    for data in sse_data_payloads(payload) {
        if data.trim() == "[DONE]" {
            deltas.push(StreamDelta {
                text: String::new(),
                done: true,
            });
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&data) else {
            continue;
        };
        let text = value
            .get("choices")
            .and_then(|choices| choices.get(0))
            .and_then(|choice| choice.get("delta"))
            .and_then(|delta| delta.get("content"))
            .and_then(|content| content.as_str())
            .unwrap_or("");
        let is_done = value
            .get("choices")
            .and_then(|choices| choices.get(0))
            .and_then(|choice| choice.get("finish_reason"))
            .is_some_and(|reason| !reason.is_null());
        deltas.push(StreamDelta {
            text: text.to_owned(),
            done: is_done,
        });
    }
    deltas
}

/// Parses one Anthropic SSE sequence [`parse_openai_chat_sse`] analog).
/// Handles `content_block_delta` (`delta.text`), `message_delta`, and
/// ignores `message_start` / `content_block_start` / `message_stop` /
/// `ping` bookkeeping events.
pub fn parse_anthropic_sse(payload: &str) -> Vec<StreamDelta> {
    let mut deltas = Vec::new();
    for data in sse_data_payloads(payload) {
        if data.trim() == "[DONE]" {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&data) else {
            continue;
        };
        let kind = value.get("type").and_then(|t| t.as_str()).unwrap_or("");
        if kind == "message_stop" {
            deltas.push(StreamDelta {
                text: String::new(),
                done: true,
            });
            continue;
        }
        if kind == "message_delta" || kind == "content_block_delta" {
            let text = value
                .get("delta")
                .and_then(|delta| delta.get("text"))
                .and_then(|text| text.as_str())
                .unwrap_or("");
            deltas.push(StreamDelta {
                text: text.to_owned(),
                done: false,
            });
        }
    }
    deltas
}

/// Parses one Gemini `streamGenerateContent?alt=sse` event sequence: each
/// `data:` JSON is a `GenerateContentResponse` whose
/// `candidates[0].content.parts[].text` concatenates.
pub fn parse_gemini_sse(payload: &str) -> Vec<StreamDelta> {
    let mut deltas = Vec::new();
    for data in sse_data_payloads(payload) {
        if data.trim() == "[DONE]" {
            deltas.push(StreamDelta {
                text: String::new(),
                done: true,
            });
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&data) else {
            continue;
        };
        let mut text = String::new();
        if let Some(parts) = value
            .get("candidates")
            .and_then(|candidates| candidates.get(0))
            .and_then(|candidate| candidate.get("content"))
            .and_then(|content| content.get("parts"))
            .and_then(|parts| parts.as_array())
        {
            for part in parts {
                if let Some(chunk) = part.get("text").and_then(|text| text.as_str()) {
                    text.push_str(chunk);
                }
            }
        }
        if !text.is_empty() {
            deltas.push(StreamDelta { text, done: false });
        }
    }
    deltas
}

/// Parses Ollama `/api/chat` newline-delimited JSON (each line one
/// `{message:{content}, done}` object) into deltas.
pub fn parse_ollama_ndjson(payload: &str) -> Vec<StreamDelta> {
    let mut deltas = Vec::new();
    for line in payload.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Tolerate a stray SSE `data:` prefix if a proxy re-framed it.
        let json = trimmed.strip_prefix("data:").unwrap_or(trimmed).trim();
        if json == "[DONE]" {
            deltas.push(StreamDelta {
                text: String::new(),
                done: true,
            });
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
            continue;
        };
        let text = value
            .get("message")
            .and_then(|message| message.get("content"))
            .and_then(|content| content.as_str())
            .unwrap_or("");
        let done = value
            .get("done")
            .and_then(|done| done.as_bool())
            .unwrap_or(false);
        deltas.push(StreamDelta {
            text: text.to_owned(),
            done,
        });
    }
    deltas
}

/// Concatenates streamed deltas into the full answer text.
pub fn join_deltas(deltas: &[StreamDelta]) -> String {
    deltas.iter().map(|delta| delta.text.as_str()).collect()
}

// ---- OpenAI (Chat Completions + Responses) -------------------------------

/// OpenAI proper: Chat Completions for the common path, Responses API
/// available via [`OpenAiResponsesAdapter`].
#[derive(Debug, Default, Clone, Copy)]
pub struct OpenAiAdapter;

impl LlmAdapter for OpenAiAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::OpenAi
    }

    fn provider_id(&self) -> &'static str {
        "openai"
    }

    fn build_chat(
        &self,
        base_url: &str,
        request: &ChatRequest,
        api_key: Option<&SecretBuf>,
    ) -> BuiltRequest {
        let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
        push_auth(&mut headers, AuthStyle::Bearer, api_key);
        let mut messages = Vec::new();
        if let Some(system) = request.system.as_deref() {
            messages.push(serde_json::json!({"role": "system", "content": system}));
        }
        messages.extend(openai_messages(request));
        let mut body = serde_json::json!({
            "model": request.model,
            "messages": messages,
            "stream": request.stream,
        });
        if let Some(temperature) = request.temperature {
            body["temperature"] = serde_json::json!(temperature);
        }
        if let Some(effort) = request.reasoning_effort.as_deref() {
            body["reasoning_effort"] = serde_json::json!(effort);
        }
        BuiltRequest {
            method: "POST",
            url: join_url(base_url, "chat/completions"),
            headers,
            body,
        }
    }

    fn parse_chat(&self, body: &serde_json::Value) -> Result<ChatResponse, AiError> {
        let text = body
            .get("choices")
            .and_then(|choices| choices.get(0))
            .and_then(|choice| choice.get("message"))
            .and_then(|message| message.get("content"))
            .and_then(|content| content.as_str())
            .unwrap_or("");
        let model = body
            .get("model")
            .and_then(|model| model.as_str())
            .unwrap_or("")
            .to_owned();
        Ok(ChatResponse {
            text: text.to_owned(),
            model,
            usage: openai_usage(body),
        })
    }

    fn parse_sse_text(&self, payload: &str) -> Vec<StreamDelta> {
        parse_openai_chat_sse(payload)
    }

    fn models_url(&self, base_url: &str) -> String {
        join_url(base_url, "models")
    }
}

/// OpenAI Responses API (`POST {base}/responses`): the `input` form of the
/// same model. Parsing accepts `output[0].content[0].text`,
/// `output_text`, and `output[0].text` so both shapes decode.
#[derive(Debug, Default, Clone, Copy)]
pub struct OpenAiResponsesAdapter;

impl LlmAdapter for OpenAiResponsesAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::OpenAi
    }

    fn provider_id(&self) -> &'static str {
        "openai"
    }

    fn build_chat(
        &self,
        base_url: &str,
        request: &ChatRequest,
        api_key: Option<&SecretBuf>,
    ) -> BuiltRequest {
        let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
        push_auth(&mut headers, AuthStyle::Bearer, api_key);
        let mut body = serde_json::json!({
            "model": request.model,
            "stream": request.stream,
        });
        if request.messages.len() == 1 && request.system.is_none() {
            body["input"] = serde_json::json!(request.messages[0].content);
        } else {
            let mut items: Vec<serde_json::Value> = Vec::new();
            if let Some(system) = request.system.as_deref() {
                items.push(serde_json::json!({"role": "system", "content": system}));
            }
            items.extend(chat_messages(request));
            body["input"] = serde_json::Value::Array(items);
        }
        if let Some(temperature) = request.temperature {
            body["temperature"] = serde_json::json!(temperature);
        }
        if let Some(effort) = request.reasoning_effort.as_deref() {
            body["reasoning_effort"] = serde_json::json!(effort);
        }
        BuiltRequest {
            method: "POST",
            url: join_url(base_url, "responses"),
            headers,
            body,
        }
    }

    fn parse_chat(&self, body: &serde_json::Value) -> Result<ChatResponse, AiError> {
        if let Some(text) = body.get("output_text").and_then(|text| text.as_str()) {
            let model = body
                .get("model")
                .and_then(|model| model.as_str())
                .unwrap_or("")
                .to_owned();
            return Ok(ChatResponse {
                text: text.to_owned(),
                model,
                usage: openai_usage(body),
            });
        }
        let text = body
            .get("output")
            .and_then(|output| output.get(0))
            .and_then(|item| item.get("content"))
            .and_then(|content| content.get(0))
            .and_then(|part| part.get("text"))
            .and_then(|text| text.as_str())
            .unwrap_or("");
        let model = body
            .get("model")
            .and_then(|model| model.as_str())
            .unwrap_or("")
            .to_owned();
        Ok(ChatResponse {
            text: text.to_owned(),
            model,
            usage: openai_usage(body),
        })
    }

    fn parse_sse_text(&self, payload: &str) -> Vec<StreamDelta> {
        // Responses SSE deltas: `response.output_text.delta` events carry
        // the text in `delta`. Reuse the generic JSON walk below.
        let mut deltas = Vec::new();
        for data in sse_data_payloads(payload) {
            if data.trim() == "[DONE]" {
                deltas.push(StreamDelta {
                    text: String::new(),
                    done: true,
                });
                continue;
            }
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&data) else {
                continue;
            };
            let text = value
                .get("delta")
                .and_then(|delta| delta.as_str())
                .unwrap_or("");
            if !text.is_empty() {
                deltas.push(StreamDelta {
                    text: text.to_owned(),
                    done: false,
                });
            }
        }
        deltas
    }

    fn models_url(&self, base_url: &str) -> String {
        join_url(base_url, "models")
    }
}

// ---- Anthropic Messages ---------------------------------------------------

/// Anthropic Messages API.
#[derive(Debug, Default, Clone, Copy)]
pub struct AnthropicAdapter;

impl LlmAdapter for AnthropicAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::Anthropic
    }

    fn provider_id(&self) -> &'static str {
        "anthropic"
    }

    fn build_chat(
        &self,
        base_url: &str,
        request: &ChatRequest,
        api_key: Option<&SecretBuf>,
    ) -> BuiltRequest {
        let mut headers = vec![
            ("Content-Type".to_owned(), "application/json".to_owned()),
            ("anthropic-version".to_owned(), "2023-06-01".to_owned()),
        ];
        push_auth(&mut headers, AuthStyle::XApiKey, api_key);
        let mut body = serde_json::json!({
            "model": request.model,
            "max_tokens": 1024,
            "messages": anthropic_messages(request),
            "stream": request.stream,
        });
        if let Some(system) = request.system.as_deref() {
            body["system"] = serde_json::json!(system);
        }
        if let Some(temperature) = request.temperature {
            body["temperature"] = serde_json::json!(temperature);
        }
        if let Some(effort) = request.reasoning_effort.as_deref() {
            body["thinking"] = serde_json::json!({"type": "enabled", "budget_tokens": 512});
            body["reasoning_effort"] = serde_json::json!(effort);
        }
        BuiltRequest {
            method: "POST",
            url: join_url(base_url, "messages"),
            headers,
            body,
        }
    }

    fn parse_chat(&self, body: &serde_json::Value) -> Result<ChatResponse, AiError> {
        let text = body
            .get("content")
            .and_then(|content| content.get(0))
            .and_then(|block| block.get("text"))
            .and_then(|text| text.as_str())
            .unwrap_or("");
        let prompt = body
            .get("usage")
            .and_then(|usage| usage.get("input_tokens"))
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        let completion = body
            .get("usage")
            .and_then(|usage| usage.get("output_tokens"))
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        Ok(ChatResponse {
            text: text.to_owned(),
            model: body
                .get("model")
                .and_then(|model| model.as_str())
                .unwrap_or("")
                .to_owned(),
            usage: Usage {
                prompt_tokens: prompt,
                completion_tokens: completion,
            },
        })
    }

    fn parse_sse_text(&self, payload: &str) -> Vec<StreamDelta> {
        parse_anthropic_sse(payload)
    }

    fn models_url(&self, base_url: &str) -> String {
        join_url(base_url, "models")
    }
}

// ---- Gemini ----------------------------------------------------------------

/// Google Gemini `generateContent` / `streamGenerateContent`.
#[derive(Debug, Default, Clone, Copy)]
pub struct GeminiAdapter;

impl GeminiAdapter {
    /// Action URL: `models/{model}:generateContent` or, when streaming,
    /// `models/{model}:streamGenerateContent?alt=sse`.
    pub fn action_url(base_url: &str, model: &str, stream: bool) -> String {
        let plain = format!("models/{model}:generateContent");
        let streaming = format!("models/{model}:streamGenerateContent?alt=sse");
        if stream {
            join_url(base_url, &streaming)
        } else {
            join_url(base_url, &plain)
        }
    }
}

impl LlmAdapter for GeminiAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::Gemini
    }

    fn provider_id(&self) -> &'static str {
        "gemini"
    }

    fn build_chat(
        &self,
        base_url: &str,
        request: &ChatRequest,
        api_key: Option<&SecretBuf>,
    ) -> BuiltRequest {
        let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
        push_auth(&mut headers, AuthStyle::GoogleKey, api_key);
        let contents: Vec<serde_json::Value> = request
            .messages
            .iter()
            .filter(|message| message.role != Role::System)
            .map(|message| {
                let mut parts = vec![serde_json::json!({"text": message.content})];
                for image in &message.images {
                    parts.push(serde_json::json!({
                        "inlineData": {"mimeType": image.mime, "data": image.base64}
                    }));
                }
                serde_json::json!({
                    "role": match message.role {
                        Role::User => "user",
                        Role::Assistant => "model",
                        Role::System => "user",
                    },
                    "parts": parts,
                })
            })
            .collect();
        let mut body = serde_json::json!({"contents": contents});
        if let Some(system) = request.system.as_deref() {
            body["systemInstruction"] = serde_json::json!({"parts": [{"text": system}]});
        }
        if let Some(temperature) = request.temperature {
            body["generationConfig"] = serde_json::json!({"temperature": temperature});
        }
        BuiltRequest {
            method: "POST",
            url: Self::action_url(base_url, &request.model, request.stream),
            headers,
            body,
        }
    }

    fn parse_chat(&self, body: &serde_json::Value) -> Result<ChatResponse, AiError> {
        let mut text = String::new();
        if let Some(parts) = body
            .get("candidates")
            .and_then(|candidates| candidates.get(0))
            .and_then(|candidate| candidate.get("content"))
            .and_then(|content| content.get("parts"))
            .and_then(|parts| parts.as_array())
        {
            for part in parts {
                if let Some(chunk) = part.get("text").and_then(|text| text.as_str()) {
                    text.push_str(chunk);
                }
            }
        }
        let prompt = body
            .get("usageMetadata")
            .and_then(|meta| meta.get("promptTokenCount"))
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        let completion = body
            .get("usageMetadata")
            .and_then(|meta| meta.get("candidatesTokenCount"))
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        Ok(ChatResponse {
            text,
            model: body
                .get("modelVersion")
                .and_then(|model| model.as_str())
                .unwrap_or("")
                .to_owned(),
            usage: Usage {
                prompt_tokens: prompt,
                completion_tokens: completion,
            },
        })
    }

    fn parse_sse_text(&self, payload: &str) -> Vec<StreamDelta> {
        parse_gemini_sse(payload)
    }

    fn models_url(&self, base_url: &str) -> String {
        join_url(base_url, "models")
    }
}

// ---- OpenAI-compatible (generic + Azure) ------------------------------------

/// Generic OpenAI-compatible adapter with a configurable auth style.
/// Azure differs only in the `api-key` header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompatAdapter {
    /// Provider id (`"openrouter"`, `"azure"`, …).
    pub provider_id: &'static str,
    /// Auth header style.
    pub auth: AuthStyle,
    /// Whether this is Azure (deployment URLs, `api-key` header).
    pub azure: bool,
}

impl CompatAdapter {
    /// Bearer-authed compatible preset (OpenRouter/Groq/Mistral/xAI/DeepSeek/
    /// Together/Fireworks/custom).
    pub fn bearer(provider_id: &'static str) -> Self {
        Self {
            provider_id,
            auth: AuthStyle::Bearer,
            azure: false,
        }
    }

    /// Azure OpenAI deployment adapter.
    pub fn azure(provider_id: &'static str) -> Self {
        Self {
            provider_id,
            auth: AuthStyle::AzureKey,
            azure: true,
        }
    }

    /// Keyless local adapter (LM Studio / llama.cpp / vLLM).
    pub fn local(provider_id: &'static str) -> Self {
        Self {
            provider_id,
            auth: AuthStyle::None,
            azure: false,
        }
    }
}

impl LlmAdapter for CompatAdapter {
    fn kind(&self) -> AdapterKind {
        if self.azure {
            AdapterKind::OpenAiCompatibleAzure
        } else {
            AdapterKind::OpenAiCompatible
        }
    }

    fn provider_id(&self) -> &'static str {
        self.provider_id
    }

    fn build_chat(
        &self,
        base_url: &str,
        request: &ChatRequest,
        api_key: Option<&SecretBuf>,
    ) -> BuiltRequest {
        let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
        push_auth(&mut headers, self.auth, api_key);
        if self.provider_id == "opencode-go" || base_url.contains("opencode.ai") {
            let session_id = request
                .conversation_id
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("zug-quick-ai-session");
            headers.push(("x-opencode-session".to_owned(), session_id.to_owned()));
            headers.push(("x-opencode-client".to_owned(), "zug-launcher".to_owned()));
        }
        let mut messages = Vec::new();
        if let Some(system) = request.system.as_deref() {
            messages.push(serde_json::json!({"role": "system", "content": system}));
        }
        messages.extend(openai_messages(request));
        let mut body = serde_json::json!({
            "model": request.model,
            "messages": messages,
            "stream": request.stream,
        });
        if let Some(temperature) = request.temperature {
            body["temperature"] = serde_json::json!(temperature);
        }
        if let Some(effort) = request.reasoning_effort.as_deref() {
            body["reasoning_effort"] = serde_json::json!(effort);
        }
        BuiltRequest {
            method: "POST",
            url: join_url(base_url, "chat/completions"),
            headers,
            body,
        }
    }

    fn parse_chat(&self, body: &serde_json::Value) -> Result<ChatResponse, AiError> {
        OpenAiAdapter.parse_chat(body)
    }

    fn parse_sse_text(&self, payload: &str) -> Vec<StreamDelta> {
        parse_openai_chat_sse(payload)
    }

    fn models_url(&self, base_url: &str) -> String {
        join_url(base_url, "models")
    }
}

// ---- Ollama ------------------------------------------------------------------

/// Ollama native adapter: `/api/chat` (NDJSON) and `/api/tags` (models).
#[derive(Debug, Default, Clone, Copy)]
pub struct OllamaAdapter;

impl LlmAdapter for OllamaAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::Ollama
    }

    fn provider_id(&self) -> &'static str {
        "ollama"
    }

    fn build_chat(
        &self,
        base_url: &str,
        request: &ChatRequest,
        _api_key: Option<&SecretBuf>,
    ) -> BuiltRequest {
        let headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
        let mut messages = Vec::new();
        if let Some(system) = request.system.as_deref() {
            messages.push(serde_json::json!({"role": "system", "content": system}));
        }
        messages.extend(ollama_messages(request));
        let mut body = serde_json::json!({
            "model": request.model,
            "messages": messages,
            "stream": request.stream,
        });
        if let Some(temperature) = request.temperature {
            body["options"] = serde_json::json!({"temperature": temperature});
        }
        BuiltRequest {
            method: "POST",
            url: join_url(base_url, "api/chat"),
            headers,
            body,
        }
    }

    fn parse_chat(&self, body: &serde_json::Value) -> Result<ChatResponse, AiError> {
        let text = body
            .get("message")
            .and_then(|message| message.get("content"))
            .and_then(|content| content.as_str())
            .unwrap_or("");
        let prompt = body
            .get("prompt_eval_count")
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        let completion = body
            .get("eval_count")
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        Ok(ChatResponse {
            text: text.to_owned(),
            model: body
                .get("model")
                .and_then(|model| model.as_str())
                .unwrap_or("")
                .to_owned(),
            usage: Usage {
                prompt_tokens: prompt,
                completion_tokens: completion,
            },
        })
    }

    fn parse_sse_text(&self, payload: &str) -> Vec<StreamDelta> {
        parse_ollama_ndjson(payload)
    }

    fn models_url(&self, base_url: &str) -> String {
        join_url(base_url, "api/tags")
    }
}

// ---- Fake (lab) ---------------------------------------------------------------

/// Lab-only adapter over [`zug_lab::FakeAiProvider`] — never touches the
/// network. Scenarios and tests stream canned markdown through this so
/// `ZUG_LAB` runs stay deterministic.
#[derive(Debug, Clone)]
pub struct FakeAdapter {
    inner: FakeAiProvider,
}

impl FakeAdapter {
    /// Adapter streaming the built-in canned answer.
    pub fn canned() -> Self {
        Self {
            inner: FakeAiProvider::canned(),
        }
    }

    /// Adapter streaming explicit chunks.
    pub fn new(chunks: Vec<String>) -> Self {
        Self {
            inner: FakeAiProvider::new(chunks),
        }
    }

    /// The underlying fixture provider.
    pub fn provider(&self) -> &FakeAiProvider {
        &self.inner
    }

    /// Answers `prompt` with the canned chunks (the prompt never changes
    /// the answer — lab runs must be byte-reproducible).
    pub fn respond_to(&self, prompt: &str) -> Vec<String> {
        self.inner.respond_to(prompt)
    }

    /// Full canned answer.
    pub fn joined(&self) -> String {
        self.inner.joined()
    }
}

impl LlmAdapter for FakeAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::Fake
    }

    fn provider_id(&self) -> &'static str {
        "fake"
    }

    fn build_chat(
        &self,
        _base_url: &str,
        request: &ChatRequest,
        _api_key: Option<&SecretBuf>,
    ) -> BuiltRequest {
        BuiltRequest {
            method: "POST",
            url: "fake://ai/chat".to_owned(),
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: serde_json::json!({
                "model": request.model,
                "prompt_len": request.messages.iter().map(|message| message.content.len()).sum::<usize>(),
            }),
        }
    }

    fn parse_chat(&self, _body: &serde_json::Value) -> Result<ChatResponse, AiError> {
        Ok(ChatResponse {
            text: self.joined(),
            model: "fake".to_owned(),
            usage: Usage::default(),
        })
    }

    fn parse_sse_text(&self, _payload: &str) -> Vec<StreamDelta> {
        self.inner
            .stream_chunks()
            .into_iter()
            .map(|chunk| StreamDelta {
                text: chunk.text,
                done: chunk.is_final,
            })
            .collect()
    }

    fn models_url(&self, _base_url: &str) -> String {
        "fake://ai/models".to_owned()
    }
}

// ---- adapter factory -----------------------------------------------------------

/// Picks the adapter for a provider id + (optional) registry kind.
///
/// Known native / preset ids map to their wire format; unknown ids fall
/// back to the generic OpenAI-compatible adapter so a custom
/// `base_url` keeps working without code changes.
pub fn adapter_for(
    provider_id: &str,
    kind: Option<AdapterKind>,
    auth: Option<AuthStyle>,
) -> Box<dyn LlmAdapter> {
    let needle = provider_id.trim().to_ascii_lowercase();
    if let Some(resolved) = kind {
        return match resolved {
            // `OpenAiAdapter` is literally for `"openai"`: a subscription /
            // proxy endpoint that only declares the OpenAI wire format
            // (e.g. `"openai-codex"`) gets a compat adapter so the
            // provider id — and not the wire kind — names the adapter.
            // The wire shape is identical (Chat Completions + Bearer).
            AdapterKind::OpenAi if needle != "openai" => {
                Box::new(CompatAdapter::bearer(leak_id(&needle)))
            }
            AdapterKind::OpenAi => Box::new(OpenAiAdapter),
            AdapterKind::Anthropic => Box::new(AnthropicAdapter),
            AdapterKind::Gemini => Box::new(GeminiAdapter),
            AdapterKind::OpenAiCompatibleAzure => Box::new(CompatAdapter::azure(leak_id(&needle))),
            AdapterKind::OpenAiCompatible => {
                let style = auth.unwrap_or(AuthStyle::Bearer);
                match style {
                    AuthStyle::None => Box::new(CompatAdapter::local(leak_id(&needle))),
                    AuthStyle::AzureKey => Box::new(CompatAdapter::azure(leak_id(&needle))),
                    _ => Box::new(CompatAdapter::bearer(leak_id(&needle))),
                }
            }
            AdapterKind::Ollama => Box::new(OllamaAdapter),
            AdapterKind::Fake => Box::new(FakeAdapter::canned()),
        };
    }
    match needle.as_str() {
        "openai" => Box::new(OpenAiAdapter),
        "anthropic" | "claude" => Box::new(AnthropicAdapter),
        "gemini" | "google" => Box::new(GeminiAdapter),
        "ollama" => Box::new(OllamaAdapter),
        "fake" => Box::new(FakeAdapter::canned()),
        "azure" => Box::new(CompatAdapter::azure("azure")),
        "lmstudio" | "llamacpp" | "vllm" => Box::new(match needle.as_str() {
            "lmstudio" => CompatAdapter::local("lmstudio"),
            "llamacpp" => CompatAdapter::local("llamacpp"),
            _ => CompatAdapter::local("vllm"),
        }),
        _ => Box::new(CompatAdapter::bearer(leak_id(&needle))),
    }
}

fn leak_id(id: &str) -> &'static str {
    // Registry ids are few; leaking here keeps the `&'static str` adapter
    // contract total without a thread-safety dance. The leak is one small
    // string per custom provider id, bounded by the provider list.
    Box::leak(id.to_owned().into_boxed_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presets::preset;

    fn key(value: &str) -> SecretBuf {
        SecretBuf::from_text(value)
    }

    #[test]
    fn openai_build_shapes_chat_body_and_auth() {
        let adapter = OpenAiAdapter;
        let req = ChatRequest::single("gpt-4o-mini", "hello");
        let built = adapter.build_chat("https://api.openai.com/v1", &req, Some(&key("sk-test")));
        assert_eq!(built.url, "https://api.openai.com/v1/chat/completions");
        assert_eq!(built.auth_header(), Some("Bearer sk-test"));
        assert_eq!(built.body["model"], "gpt-4o-mini");
        assert_eq!(built.body["messages"][0]["content"], "hello");
        assert_eq!(built.body["stream"], false);
        // Debug redacts the key.
        let debug = format!("{built:?}");
        assert!(!debug.contains("sk-test"));
        assert!(debug.contains("•••"));
    }

    #[test]
    fn chat_request_debug_summarises_prompt_system_and_images() {
        // Regression (P3-6): the derived Debug printed messages/system
        // (the user's prompt) verbatim if a ChatRequest was ever logged.
        let mut req = ChatRequest::single("gpt-4o-mini", "SECRET-PROMPT-TEXT");
        req.system = Some("SECRET-SYSTEM-TEXT".to_owned());
        req.conversation_id = Some("SECRET-CONVERSATION-ID".to_owned());
        req.reasoning_effort = Some("high".to_owned());
        req.temperature = Some(0.5);
        req.messages.push(Message::user_with_images(
            "SECRET-IMAGE-PROMPT",
            vec![ImagePart {
                mime: "image/png".to_owned(),
                base64: "SECRET-IMAGE-BASE64".to_owned(),
            }],
        ));
        let debug = format!("{req:?}");
        for secret in [
            "SECRET-PROMPT-TEXT",
            "SECRET-SYSTEM-TEXT",
            "SECRET-CONVERSATION-ID",
            "SECRET-IMAGE-PROMPT",
            "SECRET-IMAGE-BASE64",
        ] {
            assert!(!debug.contains(secret), "{debug}");
        }
        // Non-sensitive shape stays visible for debugging.
        assert!(debug.contains("gpt-4o-mini"), "{debug}");
        assert!(debug.contains("2 messages"), "{debug}");
        assert!(debug.contains("1 images"), "{debug}");
        assert!(debug.contains("high"), "{debug}");
        assert!(debug.contains("•••"), "{debug}");
    }

    #[test]
    fn anthropic_build_uses_x_api_key_and_system_field() {
        let adapter = AnthropicAdapter;
        let mut req = ChatRequest::single("claude-sonnet-4", "hi");
        req.system = Some("Be brief.".to_owned());
        let built = adapter.build_chat(
            "https://api.anthropic.com/v1",
            &req,
            Some(&key("sk-ant-test")),
        );
        assert_eq!(built.url, "https://api.anthropic.com/v1/messages");
        assert_eq!(built.header("x-api-key"), Some("sk-ant-test"));
        assert_eq!(
            built.header("anthropic-version"),
            Some("2023-06-01".to_owned().as_str())
        );
        assert_eq!(built.body["system"], "Be brief.");
        assert_eq!(built.body["max_tokens"], 1024);
        // System role must not leak into messages.
        assert_eq!(built.body["messages"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn gemini_build_uses_action_url_and_google_key() {
        let adapter = GeminiAdapter;
        let mut req = ChatRequest::single("gemini-1.5-flash", "hello");
        req.stream = true;
        let built = adapter.build_chat(
            "https://generativelanguage.googleapis.com/v1beta",
            &req,
            Some(&key("AIza-test")),
        );
        assert!(built
            .url
            .ends_with("/models/gemini-1.5-flash:streamGenerateContent?alt=sse"));
        assert_eq!(built.header("x-goog-api-key"), Some("AIza-test"));
        assert_eq!(built.body["contents"][0]["parts"][0]["text"], "hello");
        // Non-streaming drops the query.
        let plain = GeminiAdapter::action_url("https://x/v1beta", "m", false);
        assert_eq!(plain, "https://x/v1beta/models/m:generateContent");
    }

    #[test]
    fn ollama_build_hits_api_chat_without_auth() {
        let adapter = OllamaAdapter;
        let req = ChatRequest::single("llama3.1", "hi");
        let built = adapter.build_chat("http://localhost:11434", &req, None::<&SecretBuf>);
        assert_eq!(built.url, "http://localhost:11434/api/chat");
        assert!(built.header("Authorization").is_none());
        assert!(built.header("x-api-key").is_none());
        assert_eq!(
            adapter.models_url("http://localhost:11434"),
            "http://localhost:11434/api/tags"
        );
    }

    #[test]
    fn compat_variants_cover_azure_and_local() {
        let req = ChatRequest::single("m", "hi");
        let azure = CompatAdapter::azure("azure");
        let built = azure.build_chat(
            "https://res.openai.azure.com/openai/deployments/x",
            &req,
            Some(&key("az-key")),
        );
        assert_eq!(built.header("api-key"), Some("az-key"));
        let local = CompatAdapter::local("lmstudio");
        let built = local.build_chat("http://localhost:1234/v1", &req, None::<&SecretBuf>);
        assert!(built.header("Authorization").is_none());
        let bearer = CompatAdapter::bearer("openrouter");
        let built = bearer.build_chat("https://openrouter.ai/api/v1", &req, Some(&key("or-key")));
        assert_eq!(built.auth_header(), Some("Bearer or-key"));
    }

    #[test]
    fn responses_adapter_builds_input_shape() {
        let adapter = OpenAiResponsesAdapter;
        let req = ChatRequest::single("gpt-5", "hi");
        let built = adapter.build_chat("https://api.openai.com/v1", &req, Some(&key("sk-test")));
        assert_eq!(built.url, "https://api.openai.com/v1/responses");
        assert_eq!(built.body["input"], "hi");
        let multi = ChatRequest {
            system: Some("s".to_owned()),
            messages: vec![Message::user("a"), Message::user("b")],
            ..ChatRequest::single("gpt-5", "x")
        };
        let built = adapter.build_chat("https://api.openai.com/v1", &multi, None::<&SecretBuf>);
        assert!(built.body["input"].is_array());
    }

    #[test]
    fn parses_openai_chat_response_and_usage() {
        let adapter = OpenAiAdapter;
        let body = serde_json::json!({
            "model": "gpt-4o-mini",
            "choices": [{"message": {"content": "Hello back"}}],
            "usage": {"prompt_tokens": 3, "completion_tokens": 2}
        });
        let parsed = adapter.parse_chat(&body).unwrap();
        assert_eq!(parsed.text, "Hello back");
        assert_eq!(parsed.model, "gpt-4o-mini");
        assert_eq!(parsed.usage.prompt_tokens, 3);
        assert_eq!(parsed.usage.total(), 5);
    }

    #[test]
    fn parses_anthropic_gemini_ollama_responses_shapes() {
        let anthropic_body = serde_json::json!({
            "model": "claude-x",
            "content": [{"text": "A"}],
            "usage": {"input_tokens": 5, "output_tokens": 7}
        });
        let parsed = AnthropicAdapter.parse_chat(&anthropic_body).unwrap();
        assert_eq!(parsed.text, "A");
        assert_eq!(parsed.usage.total(), 12);

        let gemini_body = serde_json::json!({
            "modelVersion": "gemini-x",
            "candidates": [{"content": {"parts": [{"text": "G"}]}}],
            "usageMetadata": {"promptTokenCount": 2, "candidatesTokenCount": 4}
        });
        let parsed = GeminiAdapter.parse_chat(&gemini_body).unwrap();
        assert_eq!(parsed.text, "G");
        assert_eq!(parsed.usage.total(), 6);

        let ollama_body = serde_json::json!({
            "model": "llama3.1",
            "message": {"content": "O"},
            "prompt_eval_count": 9,
            "eval_count": 1
        });
        let parsed = OllamaAdapter.parse_chat(&ollama_body).unwrap();
        assert_eq!(parsed.text, "O");
        assert_eq!(parsed.usage.total(), 10);

        let responses_body = serde_json::json!({
            "model": "gpt-5",
            "output_text": "R",
            "usage": {"prompt_tokens": 1, "completion_tokens": 1}
        });
        let parsed = OpenAiResponsesAdapter.parse_chat(&responses_body).unwrap();
        assert_eq!(parsed.text, "R");
    }

    #[test]
    fn openai_sse_concatenates_deltas_and_stops_at_done() {
        let payload = "data: {\"choices\": [{\"delta\": {\"content\": \"Hel\"}}]}\n\n\
                       data: {\"choices\": [{\"delta\": {\"content\": \"lo\"}, \"finish_reason\": \"stop\"}]}\n\n\
                       data: [DONE]\n\n";
        let deltas = parse_openai_chat_sse(payload);
        assert_eq!(join_deltas(&deltas), "Hello");
        assert!(deltas.iter().any(|delta| delta.done));
        assert_eq!(deltas.first().unwrap().text, "Hel");
    }

    #[test]
    fn anthropic_sse_extracts_text_deltas_only() {
        let payload = "event: message_start\ndata: {\"type\": \"message_start\"}\n\n\
                       event: content_block_delta\ndata: {\"type\": \"content_block_delta\", \"delta\": {\"text\": \"Hi \"}}\n\n\
                       event: content_block_delta\ndata: {\"type\": \"content_block_delta\", \"delta\": {\"text\": \"there\"}}\n\n\
                       event: message_stop\ndata: {\"type\": \"message_stop\"}\n\n";
        let deltas = parse_anthropic_sse(payload);
        assert_eq!(join_deltas(&deltas), "Hi there");
        assert!(deltas.iter().any(|delta| delta.done));
    }

    #[test]
    fn gemini_sse_concatenates_parts() {
        let payload = "data: {\"candidates\": [{\"content\": {\"parts\": [{\"text\": \"A\"}]}}]}\n\n\
                       data: {\"candidates\": [{\"content\": {\"parts\": [{\"text\": \"B\"}]}}]}\n\n";
        let deltas = parse_gemini_sse(payload);
        assert_eq!(join_deltas(&deltas), "AB");
    }

    #[test]
    fn ollama_ndjson_parses_lines_in_order() {
        let payload = "{\"message\": {\"content\": \"one \"}, \"done\": false}\n\
                       {\"message\": {\"content\": \"two\"}, \"done\": true}\n";
        let deltas = parse_ollama_ndjson(payload);
        assert_eq!(join_deltas(&deltas), "one two");
        assert!(deltas.last().unwrap().done);
    }

    #[test]
    fn sse_splitter_joins_multiline_data_groups() {
        let payload = "data: {\"a\": 1}\ndata: {\"b\": 2}\n\ndata: {\"c\": 3}\n";
        let payloads = sse_data_payloads(payload);
        // Two lines in one event group join with a single newline; the
        // splitter itself is format-agnostic (parsers skip bad JSON).
        assert_eq!(payloads.len(), 2);
        assert_eq!(payloads[0], "{\"a\": 1}\n{\"b\": 2}");
    }

    #[test]
    fn fake_adapter_streams_canned_markdown_deterministically() {
        let adapter = FakeAdapter::canned();
        let first = adapter.respond_to("anything");
        let second = adapter.respond_to("other prompt");
        assert_eq!(first, second, "same input must stream same chunks");
        assert_eq!(adapter.joined(), first.concat());
        assert!(adapter.joined().contains("HDR"));
        let deltas = adapter.parse_sse_text("");
        assert_eq!(join_deltas(&deltas), adapter.joined());
        assert!(deltas.last().unwrap().done);
        assert_eq!(adapter.kind(), AdapterKind::Fake);
    }

    #[test]
    fn adapter_factory_maps_native_and_preset_ids() {
        assert_eq!(
            adapter_for("openai", None, None).kind(),
            AdapterKind::OpenAi
        );
        assert_eq!(
            adapter_for("ANTHROPIC", None, None).kind(),
            AdapterKind::Anthropic
        );
        assert_eq!(
            adapter_for("gemini", None, None).kind(),
            AdapterKind::Gemini
        );
        assert_eq!(
            adapter_for("ollama", None, None).kind(),
            AdapterKind::Ollama
        );
        assert_eq!(
            adapter_for("azure", None, None).kind(),
            AdapterKind::OpenAiCompatibleAzure
        );
        assert_eq!(
            adapter_for("custom", None, None).kind(),
            AdapterKind::OpenAiCompatible
        );
        assert_eq!(
            adapter_for("openai", Some(AdapterKind::Ollama), None).kind(),
            AdapterKind::Ollama
        );
    }

    #[test]
    fn presets_agree_with_adapters() {
        for entry in crate::presets::PRESETS {
            let adapter = adapter_for(entry.id, Some(entry.adapter_kind), Some(entry.auth));
            assert_eq!(adapter.provider_id().to_ascii_lowercase(), entry.id);
        }
        let _ = preset("openai");
    }

    #[test]
    fn request_label_hides_query_and_body() {
        let label = request_label("https://api.openai.com/v1/models?key=secret");
        assert!(!label.contains("secret"));
        // Exact shape: the host must appear exactly once.
        assert_eq!(label, "api.openai.com/v1/models");
        assert_eq!(
            request_label("https://api.openai.com/v1/chat/completions"),
            "api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            request_label("http://localhost:11434/api/chat"),
            "localhost:11434/api/chat"
        );
        assert_eq!(
            request_label("https://example.test?api_key=sk-live#frag"),
            "example.test"
        );
        // A label never carries a fragment either.
        assert!(!request_label("https://example.test/v1/chat#sk-live").contains("sk-live"));
        // URL userinfo (user:pass@host) is stripped with the query.
        let labelled = request_label("https://user:p4ssw0rd@api.example.com/v1/chat?key=x");
        assert_eq!(labelled, "api.example.com/v1/chat");
        assert!(!labelled.contains("p4ssw0rd"));
        assert!(!labelled.contains("user"));
    }

    #[test]
    fn auth_header_detection_covers_provider_spellings() {
        for name in [
            "Authorization",
            "x-api-key",
            "x-goog-api-key",
            "api-key",
            "X-Subscription-Token",
            "Cookie",
        ] {
            assert!(is_auth_header(name), "{name} must count as auth");
        }
        for name in ["Content-Type", "User-Agent", "Accept", "X-Api-Version"] {
            assert!(!is_auth_header(name), "{name} must not count as auth");
        }
    }

    #[test]
    fn built_request_debug_redacts_url_body_and_every_auth_header() {
        let built = BuiltRequest {
            method: "POST",
            url: "https://api.example.com/v1/chat?key=url-secret-111".to_owned(),
            headers: vec![
                (
                    "Authorization".to_owned(),
                    "Bearer header-secret-222".to_owned(),
                ),
                (
                    "X-Subscription-Token".to_owned(),
                    "brave-secret-333".to_owned(),
                ),
                ("Content-Type".to_owned(), "application/json".to_owned()),
            ],
            body: serde_json::json!({"messages": [{"content": "my private prompt"}]}),
        };
        let debug = format!("{built:?}");
        assert!(!debug.contains("url-secret-111"), "{debug}");
        assert!(!debug.contains("header-secret-222"), "{debug}");
        assert!(!debug.contains("brave-secret-333"), "{debug}");
        assert!(!debug.contains("my private prompt"), "{debug}");
        // The safe, useful parts survive.
        assert!(debug.contains("api.example.com/v1/chat"), "{debug}");
        assert!(debug.contains("application/json"), "{debug}");
    }

    fn image_request() -> ChatRequest {
        ChatRequest {
            messages: vec![Message::user_with_images(
                "what is in this image?",
                vec![ImagePart {
                    mime: "image/png".to_owned(),
                    base64: "iVBORw==".to_owned(),
                }],
            )],
            ..ChatRequest::single("m", "placeholder")
        }
    }

    #[test]
    fn encode_base64_matches_known_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foob"), "Zm9vYg==");
        assert_eq!(encode_base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(encode_base64(&[251, 255]), "+/8=");
    }

    #[test]
    fn openai_and_compat_embed_images_as_data_urls() {
        for adapter in [
            &OpenAiAdapter as &dyn LlmAdapter,
            &CompatAdapter::bearer("openrouter") as &dyn LlmAdapter,
        ] {
            let built = adapter.build_chat("https://example.com/v1", &image_request(), None);
            let content = &built.body["messages"][0]["content"];
            assert_eq!(content[0]["type"], "text");
            assert_eq!(content[0]["text"], "what is in this image?");
            assert_eq!(content[1]["type"], "image_url");
            assert_eq!(
                content[1]["image_url"]["url"],
                "data:image/png;base64,iVBORw=="
            );
        }
        // Text-only messages keep the plain-string shape.
        let built = OpenAiAdapter.build_chat(
            "https://example.com/v1",
            &ChatRequest::single("m", "hello"),
            None,
        );
        assert_eq!(built.body["messages"][0]["content"], "hello");
        assert!(built.body["messages"][0]["content"].is_string());
    }

    #[test]
    fn anthropic_embeds_images_as_base64_blocks_first() {
        let built = AnthropicAdapter.build_chat("https://example.com/v1", &image_request(), None);
        let content = &built.body["messages"][0]["content"];
        assert_eq!(content[0]["type"], "image");
        assert_eq!(content[0]["source"]["type"], "base64");
        assert_eq!(content[0]["source"]["media_type"], "image/png");
        assert_eq!(content[0]["source"]["data"], "iVBORw==");
        assert_eq!(content[1]["type"], "text");
        assert_eq!(content[1]["text"], "what is in this image?");
        let plain = AnthropicAdapter.build_chat(
            "https://example.com/v1",
            &ChatRequest::single("m", "hello"),
            None,
        );
        assert_eq!(plain.body["messages"][0]["content"], "hello");
    }

    #[test]
    fn gemini_appends_inline_data_parts() {
        let built = GeminiAdapter.build_chat("https://example.com/v1", &image_request(), None);
        let parts = &built.body["contents"][0]["parts"];
        assert_eq!(parts[0]["text"], "what is in this image?");
        assert_eq!(parts[1]["inlineData"]["mimeType"], "image/png");
        assert_eq!(parts[1]["inlineData"]["data"], "iVBORw==");
        let plain = GeminiAdapter.build_chat(
            "https://example.com/v1",
            &ChatRequest::single("m", "hello"),
            None,
        );
        assert_eq!(
            plain.body["contents"][0]["parts"].as_array().unwrap().len(),
            1
        );
        assert_eq!(plain.body["contents"][0]["parts"][0]["text"], "hello");
    }

    #[test]
    fn ollama_adds_images_array_only_with_images() {
        let built = OllamaAdapter.build_chat("http://localhost:11434", &image_request(), None);
        let message = &built.body["messages"][0];
        assert_eq!(message["content"], "what is in this image?");
        assert_eq!(message["images"], serde_json::json!(["iVBORw=="]));
        let plain = OllamaAdapter.build_chat(
            "http://localhost:11434",
            &ChatRequest::single("m", "hello"),
            None,
        );
        assert!(plain.body["messages"][0].get("images").is_none());
        assert_eq!(plain.body["messages"][0]["content"], "hello");
    }

    #[test]
    fn message_images_skip_serialization_when_empty() {
        let plain = serde_json::to_string(&Message::user("hi")).unwrap();
        assert_eq!(plain, r#"{"role":"user","content":"hi"}"#);
        let with_image = serde_json::to_string(&Message::user_with_images(
            "hi",
            vec![ImagePart {
                mime: "image/png".to_owned(),
                base64: "AA==".to_owned(),
            }],
        ))
        .unwrap();
        let roundtripped: Message = serde_json::from_str(&with_image).unwrap();
        assert_eq!(roundtripped.images.len(), 1);
        assert_eq!(roundtripped.images[0].mime, "image/png");
        // Legacy JSON without `images` still parses.
        let parsed: Message = serde_json::from_str(r#"{"role":"user","content":"hi"}"#).unwrap();
        assert!(parsed.images.is_empty());
    }
}
