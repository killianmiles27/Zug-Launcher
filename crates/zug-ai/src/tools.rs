//! Tool calling (AI-10): web search, fetch/read page, and the extension
//! tool bridge — plus MCP tools via [`crate::mcp`].
//!
//! A [`Tool`] is a named, described, JSON-schema-shaped capability the
//! model can call. [`ToolRegistry`] holds every tool (built-ins + MCP +
//! extension tools) and dispatches calls, so the agent loop
//! ([`crate::agent`]) never cares where a tool came from.
//!
//! Offline by construction: the web tools talk through the injectable
//! [`HttpTransport`](crate::transport::HttpTransport) seam and the keys
//! come from a [`SecretStore`](crate::secret::SecretStore), so tests use
//! [`MockTransport`](crate::transport::MockTransport) + an in-memory
//! store and no live network is ever touched. [`html_to_markdown`] is
//! pure and offline.

use std::sync::Mutex;

use crate::{
    secret::{SecretBuf, SecretStore},
    transport::HttpTransport,
    AiError,
};

/// One tool the model may call.
pub trait Tool: Send + Sync {
    /// Stable name (`"web_search"`, `"fetch_page"`, `"mcp__fs__read"`).
    fn name(&self) -> &str;

    /// One-line description shown in the tool list.
    fn description(&self) -> &str;

    /// JSON Schema for the tool arguments (an `object` schema).
    fn input_schema(&self) -> serde_json::Value;

    /// Whether calling this tool has side effects (writes, sends, deletes)
    /// and therefore needs an approval gate in the agent loop.
    fn has_side_effects(&self) -> bool {
        false
    }

    /// Runs the tool with `args` (a JSON object) and returns its output.
    fn call(&self, args: &serde_json::Value) -> Result<ToolOutcome, AiError>;
}

/// The output of one [`Tool::call`]: model-facing text, and whether the
/// tool failed (the error text is still returned as `content` so the
/// model can retry instead of the loop dying).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolOutcome {
    /// Text the model sees as the tool result.
    pub content: String,
    /// Whether the tool reported an error.
    pub is_error: bool,
}

impl ToolOutcome {
    /// A successful result.
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
        }
    }

    /// A failure the model should see (and may retry).
    ///
    /// Error text goes to the model and into transcripts/logs, so it
    /// passes through the secret redactor — a tool/transport failure
    /// must not bounce a credential back into the conversation.
    /// Successful tool output (`ok`) is *not* scrubbed: fetched page
    /// text and search snippets are the product, not an error path.
    pub fn error(content: impl Into<String>) -> Self {
        Self {
            content: crate::error::redact_secrets(&content.into()),
            is_error: true,
        }
    }
}

/// One tool in the registry with everything the model needs.
#[derive(Clone, Debug)]
pub struct ToolDescriptor {
    /// Tool name.
    pub name: String,
    /// One-line description.
    pub description: String,
    /// JSON Schema for arguments.
    pub input_schema: serde_json::Value,
    /// Whether the tool has side effects.
    pub side_effects: bool,
}

/// The registry shared by built-in tools, MCP tools, and extensions.
#[derive(Default)]
pub struct ToolRegistry {
    tools: Mutex<Vec<(String, std::sync::Arc<dyn Tool>)>>,
}

impl ToolRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers `tool` (replacing any tool with the same name).
    pub fn register(&self, tool: std::sync::Arc<dyn Tool>) {
        let mut tools = self.tools.lock().expect("tool registry");
        tools.retain(|(name, _)| name != tool.name());
        tools.push((tool.name().to_owned(), tool));
    }

    /// Whether a tool named `name` is registered.
    pub fn has(&self, name: &str) -> bool {
        self.tools
            .lock()
            .expect("tool registry")
            .iter()
            .any(|(entry, _)| entry == name)
    }

    /// Descriptors for every registered tool, in registration order.
    pub fn descriptors(&self) -> Vec<ToolDescriptor> {
        self.tools
            .lock()
            .expect("tool registry")
            .iter()
            .map(|(_, tool)| ToolDescriptor {
                name: tool.name().to_owned(),
                description: tool.description().to_owned(),
                input_schema: tool.input_schema(),
                side_effects: tool.has_side_effects(),
            })
            .collect()
    }

    /// Number of registered tools.
    pub fn len(&self) -> usize {
        self.tools.lock().expect("tool registry").len()
    }

    /// Whether the registry is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Calls the tool named `name` (unknown names are an error, never a
    /// panic, so the model gets a chance to recover).
    pub fn call(&self, name: &str, args: &serde_json::Value) -> Result<ToolOutcome, AiError> {
        let tool = {
            let tools = self.tools.lock().expect("tool registry");
            tools
                .iter()
                .find(|(entry, _)| entry == name)
                .map(|(_, tool)| tool.clone())
        };
        let Some(tool) = tool else {
            return Ok(ToolOutcome::error(format!("unknown tool: {name}")));
        };
        tool.call(args)
    }
}

// ---- web search ----------------------------------------------------------

/// Web search providers Zug offers (your key, your bill).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchProvider {
    /// Tavily (`/search`, bearer).
    Tavily,
    /// Exa (`/search`, `x-api-key`).
    Exa,
    /// Brave (`/web/search`, `X-Subscription-Token`).
    Brave,
}

impl SearchProvider {
    /// Stable id (also the `SecretStore` provider key).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Tavily => "tavily",
            Self::Exa => "exa",
            Self::Brave => "brave",
        }
    }

    /// Parses [`Self::as_str`] output (case-insensitive).
    pub fn from_name(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "tavily" => Some(Self::Tavily),
            "exa" => Some(Self::Exa),
            "brave" => Some(Self::Brave),
            _ => None,
        }
    }

    /// The provider's search endpoint.
    pub fn endpoint(&self) -> &'static str {
        match self {
            Self::Tavily => "https://api.tavily.com/search",
            Self::Exa => "https://api.exa.ai/search",
            Self::Brave => "https://api.search.brave.com/res/v1/web/search",
        }
    }
}

/// One search result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchResult {
    /// Result title.
    pub title: String,
    /// Result URL.
    pub url: String,
    /// Short snippet.
    pub snippet: String,
}

/// `web_search` tool: Tavily / Exa / Brave through an injectable
/// transport and a [`SecretStore`]. The key is read from the store at
/// call time and never logged.
pub struct WebSearchTool {
    provider: SearchProvider,
    transport: std::sync::Arc<dyn HttpTransport>,
    secrets: std::sync::Arc<dyn SecretStore>,
    max_results: usize,
}

impl WebSearchTool {
    /// A search tool for `provider` reading its key from `secrets`.
    pub fn new(
        provider: SearchProvider,
        transport: std::sync::Arc<dyn HttpTransport>,
        secrets: std::sync::Arc<dyn SecretStore>,
    ) -> Self {
        Self {
            provider,
            transport,
            secrets,
            max_results: 8,
        }
    }

    /// Overrides the result cap (default 8).
    pub fn with_max_results(mut self, max_results: usize) -> Self {
        self.max_results = max_results.max(1);
        self
    }

    /// Builds the provider request body for `query`.
    pub fn request_body(&self, query: &str) -> serde_json::Value {
        match self.provider {
            SearchProvider::Tavily => serde_json::json!({
                "query": query, "max_results": self.max_results,
            }),
            SearchProvider::Exa => serde_json::json!({
                "query": query, "numResults": self.max_results,
            }),
            SearchProvider::Brave => serde_json::json!({
                "q": query, "count": self.max_results,
            }),
        }
    }

    /// Parses a provider response body into results.
    pub fn parse_results(&self, body: &serde_json::Value) -> Vec<SearchResult> {
        match self.provider {
            SearchProvider::Tavily => body
                .get("results")
                .and_then(|results| results.as_array())
                .map(|items| {
                    items
                        .iter()
                        .map(|item| SearchResult {
                            title: str_field(item, "title"),
                            url: str_field(item, "url"),
                            snippet: str_field(item, "content"),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            SearchProvider::Exa => body
                .get("results")
                .and_then(|results| results.as_array())
                .map(|items| {
                    items
                        .iter()
                        .map(|item| SearchResult {
                            title: str_field(item, "title"),
                            url: str_field(item, "url"),
                            snippet: str_field(item, "snippet"),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            SearchProvider::Brave => body
                .get("web")
                .and_then(|web| web.get("results"))
                .and_then(|results| results.as_array())
                .map(|items| {
                    items
                        .iter()
                        .map(|item| SearchResult {
                            title: str_field(item, "title"),
                            url: str_field(item, "url"),
                            snippet: str_field(item, "description"),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// The auth header for `key`, per provider.
    pub fn auth_header(&self, key: &SecretBuf) -> (String, String) {
        match self.provider {
            SearchProvider::Tavily => (
                "Authorization".to_owned(),
                format!("Bearer {}", key.as_str()),
            ),
            SearchProvider::Exa => ("x-api-key".to_owned(), key.as_str().to_owned()),
            SearchProvider::Brave => ("X-Subscription-Token".to_owned(), key.as_str().to_owned()),
        }
    }

    fn run(&self, query: &str) -> Result<Vec<SearchResult>, AiError> {
        let key = self.secrets.get(self.provider.as_str())?.ok_or_else(|| {
            AiError::not_found(format!(
                "no {} search key stored (settings → AI → search)",
                self.provider.as_str()
            ))
        })?;
        let request = crate::adapter::BuiltRequest {
            method: "POST",
            url: self.provider.endpoint().to_owned(),
            headers: vec![
                ("Content-Type".to_owned(), "application/json".to_owned()),
                self.auth_header(&key),
            ],
            body: self.request_body(query),
        };
        let raw = self.transport.post_json(&request)?;
        let value: serde_json::Value = serde_json::from_str(&raw)?;
        Ok(self.parse_results(&value))
    }
}

impl Tool for WebSearchTool {
    fn name(&self) -> &str {
        "web_search"
    }

    fn description(&self) -> &str {
        "Search the web and return the top results with titles, URLs and snippets."
    }

    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {"query": {"type": "string", "description": "Search query."}},
            "required": ["query"],
        })
    }

    fn call(&self, args: &serde_json::Value) -> Result<ToolOutcome, AiError> {
        let Some(query) = args.get("query").and_then(|q| q.as_str()) else {
            return Ok(ToolOutcome::error(
                "web_search needs a \"query\" string argument",
            ));
        };
        let results = match self.run(query) {
            Ok(results) => results,
            Err(err) => return Ok(ToolOutcome::error(err.to_string())),
        };
        if results.is_empty() {
            return Ok(ToolOutcome::ok("No results found."));
        }
        let mut out = String::new();
        for (index, result) in results.iter().enumerate() {
            out.push_str(&format!(
                "{}. {} — {}\n   {}\n",
                index + 1,
                result.title,
                result.url,
                result.snippet
            ));
        }
        Ok(ToolOutcome::ok(out.trim_end().to_owned()))
    }
}

fn str_field(item: &serde_json::Value, key: &str) -> String {
    item.get(key)
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_owned()
}

// ---- fetch / read page ----------------------------------------------------

/// `fetch_page` tool: fetches a URL and returns its readable content as
/// markdown ([`html_to_markdown`]).
pub struct FetchPageTool {
    transport: std::sync::Arc<dyn HttpTransport>,
    /// Cap on the returned markdown (default 20_000 chars).
    max_chars: usize,
}

impl FetchPageTool {
    /// A fetch tool over `transport`.
    pub fn new(transport: std::sync::Arc<dyn HttpTransport>) -> Self {
        Self {
            transport,
            max_chars: 20_000,
        }
    }

    /// Overrides the returned-text cap.
    pub fn with_max_chars(mut self, max_chars: usize) -> Self {
        self.max_chars = max_chars;
        self
    }
}

impl Tool for FetchPageTool {
    fn name(&self) -> &str {
        "fetch_page"
    }

    fn description(&self) -> &str {
        "Fetch a public web page and return its readable text as markdown."
    }

    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {"url": {"type": "string", "description": "Absolute http(s) URL."}},
            "required": ["url"],
        })
    }

    fn call(&self, args: &serde_json::Value) -> Result<ToolOutcome, AiError> {
        let Some(url) = args.get("url").and_then(|u| u.as_str()) else {
            return Ok(ToolOutcome::error(
                "fetch_page needs a \"url\" string argument",
            ));
        };
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Ok(ToolOutcome::error("fetch_page only fetches http(s) URLs"));
        }
        let html = match self.transport.get(url, &[]) {
            Ok(html) => html,
            Err(err) => return Ok(ToolOutcome::error(err.to_string())),
        };
        let mut markdown = html_to_markdown(&html);
        if markdown.chars().count() > self.max_chars {
            let truncated: String = markdown.chars().take(self.max_chars).collect();
            markdown = format!("{truncated}\n… [truncated]");
        }
        Ok(ToolOutcome::ok(markdown))
    }
}

/// Converts HTML to clean markdown: title + headings, paragraphs, links,
/// and lists survive; scripts, styles, and other markup tags are dropped.
/// The conversion is a small hand-rolled walker (no new dependency) and
/// is fully offline-testable.
pub fn html_to_markdown(html: &str) -> String {
    let title = tag_text(html, "title").unwrap_or_default();
    let mut blocks: Vec<String> = Vec::new();
    if !title.trim().is_empty() {
        blocks.push(format!("# {}", collapse_ws(&title)));
    }
    // Headings and paragraphs: scan every <h1..h6> / <p> / <li> in order.
    for (tag, text) in tagged_texts(html) {
        let text = collapse_ws(&text);
        if text.is_empty() {
            continue;
        }
        let block = match tag.as_str() {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = tag.as_bytes()[1] - b'0';
                format!("{} {}", "#".repeat(level as usize), text)
            }
            "li" => format!("- {text}"),
            _ => text,
        };
        blocks.push(block);
    }
    blocks.join("\n\n")
}

/// Returns the text of the first `<tag>…</tag>`, if any.
fn tag_text(html: &str, tag: &str) -> Option<String> {
    let (open, tag) = (format!("<{tag}>"), format!("</{tag}>"));
    let start = html.find(&open).map(|i| i + open.len())?;
    let end = html[start..].find(&tag).map(|i| start + i)?;
    Some(html[start..end].to_owned())
}

/// Every `<h1>`…`<h6>`, `<p>` and `<li>` text in document order (inner
/// tags stripped, scripts/styles skipped).
fn tagged_texts(html: &str) -> Vec<(String, String)> {
    let lowered = html.to_ascii_lowercase();
    let mut out: Vec<(String, String)> = Vec::new();
    let mut i = 0;
    while i < lowered.len() {
        // Find the next interesting tag.
        let mut next: Option<(usize, &str)> = None;
        for tag in ["<h1", "<h2", "<h3", "<h4", "<h5", "<h6", "<p", "<li"] {
            if let Some(pos) = lowered[i..].find(tag) {
                let at = i + pos;
                if next.is_none_or(|(best, _)| at < best) {
                    next = Some((at, tag));
                }
            }
        }
        let Some((at, short)) = next else { break };
        let name = &short[1..];
        // The tag must end with '>' (not `<pre`, `<picture`, …).
        let Some(open_end) = lowered[at..].find('>') else {
            break;
        };
        let after_open = at + open_end + 1;
        let open_tag = &lowered[at..after_open];
        if matches!(
            open_tag,
            "<pre" | "<picture" | "<path" | "<param" | "<progress"
        ) {
            i = after_open;
            continue;
        }
        let close = format!("</{name}>");
        let Some(close_rel) = lowered[after_open..].find(&close) else {
            break;
        };
        let raw = &html[after_open..after_open + close_rel];
        out.push((name.to_owned(), strip_tags(raw)));
        i = after_open + close_rel + close.len();
    }
    out
}

/// Strips inner markup, skipping `<script>` / `<style>` bodies entirely.
fn strip_tags(raw: &str) -> String {
    let lowered = raw.to_ascii_lowercase();
    let mut out = String::new();
    let mut i = 0;
    while i < raw.len() {
        if raw[i..].starts_with('<') {
            let close_tag = if lowered[i..].starts_with("<script") {
                Some("</script")
            } else if lowered[i..].starts_with("<style") {
                Some("</style")
            } else {
                None
            };
            if let Some(close_tag) = close_tag {
                // `end` is the offset of the `>` that closes the *opening*
                // tag, so the body starts at `i + end + 1`. Searching from
                // `i + end` (the old code) found that same `>` at offset 0
                // and skipped only `<script …>`, leaving the JS/CSS body in
                // the text handed to the model.
                if let Some(end) = lowered[i..].find('>') {
                    let body_start = i + end + 1;
                    let Some(close_rel) = lowered[body_start..].find(close_tag) else {
                        // Unterminated script/style: drop the remainder
                        // rather than inlining code as page text.
                        break;
                    };
                    let Some(close_end) = lowered[body_start + close_rel..].find('>') else {
                        break;
                    };
                    i = body_start + close_rel + close_end + 1;
                    continue;
                }
            }
            if let Some(end) = raw[i..].find('>') {
                i += end + 1;
                continue;
            }
            break;
        }
        out.push(raw[i..].chars().next().unwrap_or(' '));
        i += raw[i..].chars().next().map_or(1, char::len_utf8);
    }
    decode_entities(&out)
}

/// Decodes the common HTML entities (`&amp;`, `&lt;`, `&gt;`, `&quot;`,
/// `&#39;`, `&#x27;`, `&nbsp;`).
pub fn decode_entities(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&nbsp;", " ")
}

/// Collapses all whitespace runs to single spaces and trims.
pub fn collapse_ws(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---- extension bridge ------------------------------------------------------

/// The extension seam: a Zug extension (WASM / native) that exposes one
/// tool. Implementations live outside `zug-ai`; this is the contract
/// [`ExtensionToolBridge`] adapts into a [`Tool`].
pub trait ExtensionTool: Send + Sync {
    /// Tool name (must be namespaced by the extension, e.g. `myext__ping`).
    fn ext_name(&self) -> &str;

    /// Calls the extension with `args` and returns model-facing text.
    fn ext_call(&self, args: &serde_json::Value) -> Result<ToolOutcome, AiError>;
}

/// Adapts an [`ExtensionTool`] into the registry's [`Tool`] trait.
pub struct ExtensionToolBridge<T: ExtensionTool> {
    inner: T,
    description: String,
    input_schema: serde_json::Value,
    side_effects: bool,
}

impl<T: ExtensionTool> ExtensionToolBridge<T> {
    /// Wraps `inner` with its public description / schema / side-effect flag.
    pub fn new(
        inner: T,
        description: impl Into<String>,
        input_schema: serde_json::Value,
        side_effects: bool,
    ) -> Self {
        Self {
            inner,
            description: description.into(),
            input_schema,
            side_effects,
        }
    }
}

impl<T: ExtensionTool> Tool for ExtensionToolBridge<T> {
    fn name(&self) -> &str {
        self.inner.ext_name()
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn input_schema(&self) -> serde_json::Value {
        self.input_schema.clone()
    }

    fn has_side_effects(&self) -> bool {
        self.side_effects
    }

    fn call(&self, args: &serde_json::Value) -> Result<ToolOutcome, AiError> {
        self.inner.ext_call(args)
    }
}

// ---- fake (tests / lab) ----------------------------------------------------

/// Test double: records every call and answers from a queue (FIFO), so
/// the agent loop's approval/retry behaviour is provable offline.
pub struct FakeTool {
    name: String,
    description: String,
    side_effects: bool,
    calls: Mutex<Vec<serde_json::Value>>,
    answers: Mutex<Vec<ToolOutcome>>,
}

impl FakeTool {
    /// A tool answering with `answers` in order (default if empty).
    pub fn new(name: &str, side_effects: bool, answers: Vec<ToolOutcome>) -> Self {
        Self {
            name: name.to_owned(),
            description: format!("Fake tool {name}."),
            side_effects,
            calls: Mutex::new(Vec::new()),
            answers: Mutex::new(answers),
        }
    }

    /// Every argument object received, in order.
    pub fn calls(&self) -> Vec<serde_json::Value> {
        self.calls.lock().expect("fake tool calls").clone()
    }

    /// Number of calls so far.
    pub fn call_count(&self) -> usize {
        self.calls.lock().expect("fake tool calls").len()
    }
}

impl Tool for FakeTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object", "properties": {}})
    }

    fn has_side_effects(&self) -> bool {
        self.side_effects
    }

    fn call(&self, args: &serde_json::Value) -> Result<ToolOutcome, AiError> {
        self.calls
            .lock()
            .expect("fake tool calls")
            .push(args.clone());
        let mut answers = self.answers.lock().expect("fake tool answers");
        if answers.is_empty() {
            Ok(ToolOutcome::ok("ok"))
        } else {
            Ok(answers.remove(0))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::MemorySecretStore;
    use crate::transport::MockTransport;

    fn search_tool(
        provider: SearchProvider,
        body: &str,
    ) -> (
        WebSearchTool,
        std::sync::Arc<MockTransport>,
        MemorySecretStore,
    ) {
        let transport = std::sync::Arc::new(MockTransport::queued(vec![body.to_owned()]));
        let secrets = MemorySecretStore::new();
        secrets
            .set(provider.as_str(), &SecretBuf::from_text("test-key"))
            .unwrap();
        let tool = WebSearchTool::new(provider, transport.clone(), std::sync::Arc::new(secrets));
        (tool, transport, MemorySecretStore::new())
    }

    #[test]
    fn tool_error_redacts_secrets_but_ok_output_passes_through() {
        // Error text reaches the model/transcript: credentials echoed by
        // a failing transport must be scrubbed at this chokepoint.
        let failed = ToolOutcome::error("search failed: Bearer tool-secret-111");
        assert!(failed.is_error);
        assert!(
            !failed.content.contains("tool-secret-111"),
            "{}",
            failed.content
        );
        assert!(
            failed.content.contains("search failed"),
            "{}",
            failed.content
        );
        // Successful output is product text (fetched pages, snippets): a
        // page that merely mentions a key-shaped string is not scrubbed.
        let ok = ToolOutcome::ok("the docs mention sk-example in prose");
        assert_eq!(ok.content, "the docs mention sk-example in prose");
    }

    #[test]
    fn registry_lists_and_dispatches_and_reports_unknown() {
        let registry = ToolRegistry::new();
        assert!(registry.is_empty());
        registry.register(std::sync::Arc::new(FakeTool::new(
            "echo",
            false,
            vec![ToolOutcome::ok("hi")],
        )));
        assert!(registry.has("echo"));
        assert_eq!(registry.len(), 1);
        let descriptors = registry.descriptors();
        assert_eq!(descriptors[0].name, "echo");
        assert!(!descriptors[0].side_effects);
        let outcome = registry.call("echo", &serde_json::json!({})).unwrap();
        assert_eq!(outcome, ToolOutcome::ok("hi"));
        let unknown = registry.call("nope", &serde_json::json!({})).unwrap();
        assert!(unknown.is_error);
        assert!(unknown.content.contains("unknown tool"));
    }

    #[test]
    fn tavily_search_builds_request_and_parses_results() {
        let (tool, transport, _) = search_tool(
            SearchProvider::Tavily,
            r#"{"results":[{"title":"Docs","url":"https://example.com/a","content":"snip a"}]}"#,
        );
        let outcome = tool
            .call(&serde_json::json!({"query": "zug launcher"}))
            .unwrap();
        assert!(!outcome.is_error);
        assert!(outcome.content.contains("Docs"));
        let requests = transport.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].url, "https://api.tavily.com/search");
        assert_eq!(requests[0].body["query"], "zug launcher");
        assert_eq!(requests[0].body["max_results"], 8);
        assert_eq!(
            requests[0]
                .headers
                .iter()
                .find(|(name, _)| name == "Authorization")
                .map(|(_, value)| value.as_str()),
            Some("Bearer test-key")
        );
        assert!(!format!("{:?}", requests[0]).contains("test-key"));
    }

    #[test]
    fn exa_and_brave_parse_their_own_shapes() {
        let (exa, _, _) = search_tool(
            SearchProvider::Exa,
            r#"{"results":[{"title":"E","url":"https://e.example","snippet":"esnip"}]}"#,
        );
        let parsed = exa.parse_results(&serde_json::json!({"results": [{"title": "E", "url": "https://e.example", "snippet": "esnip"}]}));
        assert_eq!(parsed[0].snippet, "esnip");
        let (brave, _, _) = search_tool(
            SearchProvider::Brave,
            r#"{"web":{"results":[{"title":"B","url":"https://b.example","description":"bsnip"}]}}"#,
        );
        let parsed = brave.parse_results(&serde_json::json!({"web": {"results": [{"title": "B", "url": "https://b.example", "description": "bsnip"}]}}));
        assert_eq!(parsed[0].url, "https://b.example");
        assert_eq!(
            SearchProvider::from_name("TAVILY"),
            Some(SearchProvider::Tavily)
        );
        assert_eq!(SearchProvider::from_name("nope"), None);
    }

    #[test]
    fn search_reports_missing_key_and_bad_args_as_tool_errors() {
        let transport = std::sync::Arc::new(MockTransport::new());
        let tool = WebSearchTool::new(
            SearchProvider::Tavily,
            transport,
            std::sync::Arc::new(MemorySecretStore::new()),
        );
        let outcome = tool.call(&serde_json::json!({"query": "x"})).unwrap();
        assert!(outcome.is_error);
        assert!(outcome.content.contains("no tavily search key"));
        let bad = tool.call(&serde_json::json!({})).unwrap();
        assert!(bad.is_error);
        assert!(bad.content.contains("\"query\""));
    }

    #[test]
    fn html_to_markdown_keeps_text_and_drops_markup() {
        let html = "<html><head><title>My Page</title><style>.x{}</style></head><body>\
                    <script>evil()</script><h1>Heading &amp; more</h1><p>Hello   world.</p>\
                    <ul><li>One</li><li>Two</li></ul></body></html>";
        let markdown = html_to_markdown(html);
        assert!(markdown.contains("# My Page"), "{markdown}");
        assert!(markdown.contains("# Heading & more"), "{markdown}");
        assert!(markdown.contains("Hello world."), "{markdown}");
        assert!(markdown.contains("- One"), "{markdown}");
        assert!(!markdown.contains("evil"), "{markdown}");
        assert!(!markdown.contains("<"), "{markdown}");
    }

    #[test]
    fn script_and_style_bodies_inside_paragraphs_are_never_inlined() {
        // `tagged_texts` hands `<p>` inner HTML to `strip_tags`, so a script
        // nested in a paragraph used to leak its body into the markdown fed
        // to the model.
        let markdown = html_to_markdown(
            "<p>Before <script>alert('secret-token')</script> middle \
             <style>.x{color:red}</style> after</p>",
        );
        assert!(markdown.contains("Before"), "{markdown}");
        assert!(markdown.contains("after"), "{markdown}");
        assert!(
            !markdown.contains("alert"),
            "script body must be skipped: {markdown}"
        );
        assert!(
            !markdown.contains("color:red"),
            "style body must be skipped: {markdown}"
        );
        // Multi-attribute opening tags and an unterminated script both work.
        let attrs = html_to_markdown("<p>a<script type=\"text/javascript\">x()</script>b</p>");
        assert!(!attrs.contains("x()"), "{attrs}");
        let unterminated = html_to_markdown("<p>a<script>leak()</p>");
        assert!(!unterminated.contains("leak()"), "{unterminated}");
    }

    #[test]
    fn fetch_page_fetches_markdown_and_refuses_non_http() {
        let transport = std::sync::Arc::new(MockTransport::queued(vec![
            "<title>T</title><p>Body text.</p>".to_owned(),
        ]));
        let tool = FetchPageTool::new(transport);
        let outcome = tool
            .call(&serde_json::json!({"url": "https://example.com/page"}))
            .unwrap();
        assert!(!outcome.is_error);
        assert!(outcome.content.contains("Body text."));
        let file = tool
            .call(&serde_json::json!({"url": "file:///etc/passwd"}))
            .unwrap();
        assert!(file.is_error);
        assert!(file.content.contains("http(s)"));
    }

    #[test]
    fn extension_bridge_adapts_names_and_flags() {
        struct Ping;
        impl ExtensionTool for Ping {
            fn ext_name(&self) -> &str {
                "demo__ping"
            }
            fn ext_call(&self, _args: &serde_json::Value) -> Result<ToolOutcome, AiError> {
                Ok(ToolOutcome::ok("pong"))
            }
        }
        let bridge = ExtensionToolBridge::new(
            Ping,
            "Ping the demo extension.",
            serde_json::json!({"type": "object", "properties": {}}),
            true,
        );
        assert_eq!(bridge.name(), "demo__ping");
        assert!(bridge.has_side_effects());
        assert_eq!(bridge.call(&serde_json::json!({})).unwrap().content, "pong");
        let registry = ToolRegistry::new();
        registry.register(std::sync::Arc::new(bridge));
        assert!(registry.descriptors()[0].side_effects);
    }
}
