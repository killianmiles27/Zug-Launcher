//! MCP (Model Context Protocol) client (AI-10): `mcp.json` servers over
//! stdio and HTTP/SSE, speaking JSON-RPC 2.0 `tools/list` / `tools/call`.
//!
//! [`McpConfig`] loads `mcp.json` (the Claude-Code-shaped file):
//!
//! ```json
//! {
//!   "mcpServers": {
//!     "filesystem": {
//!       "command": "npx",
//!       "args": ["-y", "@modelcontextprotocol/server-filesystem", "/home/me"],
//!       "env": {}
//!     },
//!     "remote": {
//!       "url": "https://mcp.example.com/sse",
//!       "headers": {"Authorization": "Bearer …"}
//!     }
//!   }
//! }
//! ```
//!
//! [`McpClient`] talks to one server over an injectable [`McpTransport`]:
//! tests use [`FakeMcpTransport`] (canned JSON-RPC answers, no process,
//! no sockets), the HTTP path wraps
//! [`HttpTransport`](crate::transport::HttpTransport), and the stdio
//! process path is dry-run gated — a lab run never spawns a server.
//! MCP tools surface as registry [`Tool`](crate::tools::Tool)s via
//! [`McpToolAdapter`] with the `mcp__<server>__<name>` prefix.

use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::{tools::Tool, tools::ToolOutcome, transport::HttpTransport, AiError};

/// One MCP server entry in `mcp.json`.
///
/// `Debug` is log-safe: auth/secret header values, secret-looking env
/// values, `--flag value` argument values, and URL credentials are
/// redacted (a derived Debug printed all of them verbatim).
#[derive(Clone, PartialEq, Eq)]
pub struct McpServerConfig {
    /// Server name (the key in `mcpServers`).
    pub name: String,
    /// Stdio: the executable to spawn (`None` for HTTP/SSE).
    pub command: Option<String>,
    /// Stdio: arguments for the command.
    pub args: Vec<String>,
    /// Stdio: extra environment variables.
    pub env: BTreeMap<String, String>,
    /// HTTP/SSE: the server URL (`None` for stdio).
    pub url: Option<String>,
    /// HTTP/SSE: extra headers (auth lives only here, never logged).
    pub headers: Vec<(String, String)>,
}

impl std::fmt::Debug for McpServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let env: BTreeMap<String, String> = self
            .env
            .iter()
            .map(|(key, value)| {
                let value = if crate::error::is_secretish_key_name(key) {
                    "•••".to_owned()
                } else {
                    crate::error::redact_secrets(value)
                };
                (key.clone(), value)
            })
            .collect();
        let headers: Vec<(String, String)> = self
            .headers
            .iter()
            .map(|(name, value)| {
                let value = if crate::adapter::is_auth_header(name) {
                    "•••".to_owned()
                } else {
                    crate::error::redact_secrets(value)
                };
                (name.clone(), value)
            })
            .collect();
        f.debug_struct("McpServerConfig")
            .field("name", &self.name)
            .field(
                "command",
                &self.command.as_deref().map(crate::error::redact_secrets),
            )
            .field("args", &redacted_mcp_args(&self.args))
            .field("env", &env)
            .field(
                "url",
                &self.url.as_deref().map(crate::error::redact_secrets),
            )
            .field("headers", &headers)
            .finish()
    }
}

/// Args with secret values scrubbed: inline `--flag=value` forms are
/// handled by [`crate::error::redact_secrets`]; a bare secretish long
/// flag (`--api-key`) redacts the following argument too.
fn redacted_mcp_args(args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut redact_next = false;
    for arg in args {
        if redact_next {
            out.push("•••".to_owned());
            redact_next = false;
            continue;
        }
        out.push(crate::error::redact_secrets(arg));
        if let Some(flag) = arg.strip_prefix("--") {
            if !flag.contains('=') && crate::error::is_secretish_key_name(flag) {
                redact_next = true;
            }
        }
    }
    out
}

/// The parsed `mcp.json` document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct McpConfig {
    /// Servers in file order.
    pub servers: Vec<McpServerConfig>,
}

impl McpConfig {
    /// Parses `mcp.json` text. `"mcpServers"` is the documented key; a
    /// bare map of name → entry is accepted too. Malformed entries are an
    /// error (a broken `mcp.json` must be loud, never silently dropped).
    pub fn parse(text: &str) -> Result<Self, AiError> {
        let value: serde_json::Value = serde_json::from_str(text)
            .map_err(|err| AiError::config(format!("mcp.json is not valid JSON: {err}")))?;
        let servers_obj = value
            .get("mcpServers")
            .unwrap_or(&value)
            .as_object()
            .ok_or_else(|| AiError::config("mcp.json: \"mcpServers\" must be an object"))?;
        let mut servers = Vec::new();
        for (name, entry) in servers_obj {
            let object = entry.as_object().ok_or_else(|| {
                AiError::config(format!("mcp.json: server {name:?} must be an object"))
            })?;
            let command = object
                .get("command")
                .and_then(|value| value.as_str())
                .map(str::to_owned);
            let url = object
                .get("url")
                .and_then(|value| value.as_str())
                .map(str::to_owned);
            if command.is_none() && url.is_none() {
                return Err(AiError::config(format!(
                    "mcp.json: server {name:?} needs either \"command\" (stdio) or \"url\" (HTTP/SSE)"
                )));
            }
            let args = object
                .get("args")
                .and_then(|value| value.as_array())
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let env = object
                .get("env")
                .and_then(|value| value.as_object())
                .map(|map| {
                    map.iter()
                        .filter_map(|(key, value)| {
                            value.as_str().map(|v| (key.clone(), v.to_owned()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let headers = object
                .get("headers")
                .and_then(|value| value.as_object())
                .map(|map| {
                    map.iter()
                        .map(|(key, value)| {
                            (key.clone(), value.as_str().unwrap_or_default().to_owned())
                        })
                        .collect()
                })
                .unwrap_or_default();
            servers.push(McpServerConfig {
                name: name.clone(),
                command,
                args,
                env,
                url,
                headers,
            });
        }
        Ok(Self { servers })
    }

    /// The server named `name`, if configured.
    pub fn server(&self, name: &str) -> Option<&McpServerConfig> {
        self.servers.iter().find(|server| server.name == name)
    }
}

// ---- transport seam -------------------------------------------------------

/// One JSON-RPC 2.0 request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonRpcRequest {
    /// Method (`"tools/list"`, `"tools/call"`, `"initialize"`, …).
    pub method: String,
    /// Call parameters (`Null` for parameter-less calls).
    pub params: serde_json::Value,
    /// Request id (monotonic per client, starting at 1).
    pub id: u64,
}

/// One JSON-RPC 2.0 response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonRpcResponse {
    /// Echoed request id, if the server sent one.
    pub id: Option<u64>,
    /// The `result` payload (when `error` is `None`).
    pub result: Option<serde_json::Value>,
    /// The `error` payload (`{"code":…, "message":…}` shape).
    pub error: Option<serde_json::Value>,
}

impl JsonRpcResponse {
    /// Builds a successful response for `id` with `result`.
    pub fn ok(id: u64, result: serde_json::Value) -> Self {
        Self {
            id: Some(id),
            result: Some(result),
            error: None,
        }
    }

    /// Builds an error response for `id`.
    pub fn err(id: u64, code: i64, message: impl Into<String>) -> Self {
        Self {
            id: Some(id),
            result: None,
            error: Some(serde_json::json!({"code": code, "message": message.into()})),
        }
    }
}

/// Encodes a request as one newline-delimited JSON object (the MCP stdio
/// framing: one JSON object per line).
pub fn encode_request(request: &JsonRpcRequest) -> String {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": request.id,
        "method": request.method,
        "params": request.params,
    })
    .to_string()
}

/// Decodes one JSON-RPC line into a response.
pub fn decode_response(line: &str) -> Result<JsonRpcResponse, AiError> {
    let value: serde_json::Value = serde_json::from_str(line.trim())
        .map_err(|err| AiError::parse(format!("MCP response is not valid JSON: {err}")))?;
    Ok(JsonRpcResponse {
        id: value.get("id").and_then(|id| id.as_u64()),
        result: value.get("result").cloned(),
        error: value.get("error").cloned(),
    })
}

/// The transport seam: one JSON-RPC round trip.
pub trait McpTransport: Send + Sync {
    /// Sends `request` and returns the server's response.
    fn rpc(&self, request: &JsonRpcRequest) -> Result<JsonRpcResponse, AiError>;
}

/// Canned-answer transport for tests and lab: records every request and
/// answers from queued responses (FIFO).
#[derive(Default)]
pub struct FakeMcpTransport {
    requests: Mutex<Vec<JsonRpcRequest>>,
    responses: Mutex<Vec<JsonRpcResponse>>,
}

impl std::fmt::Debug for FakeMcpTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeMcpTransport")
            .field("requests", &self.requests.lock().expect("fake mcp").len())
            .field("queued", &self.responses.lock().expect("fake mcp").len())
            .finish()
    }
}

impl FakeMcpTransport {
    /// A fake answering with `responses` in order.
    pub fn queued(responses: Vec<JsonRpcResponse>) -> Self {
        Self {
            responses: Mutex::new(responses),
            ..Self::default()
        }
    }

    /// Every request received so far.
    pub fn requests(&self) -> Vec<JsonRpcRequest> {
        self.requests.lock().expect("fake mcp").clone()
    }
}

impl McpTransport for FakeMcpTransport {
    fn rpc(&self, request: &JsonRpcRequest) -> Result<JsonRpcResponse, AiError> {
        self.requests
            .lock()
            .expect("fake mcp")
            .push(request.clone());
        let mut responses = self.responses.lock().expect("fake mcp");
        if responses.is_empty() {
            return Err(AiError::network(
                "fake MCP transport: no canned response queued",
            ));
        }
        Ok(responses.remove(0))
    }
}

/// HTTP/SSE transport: posts JSON-RPC over [`HttpTransport`] (so tests
/// can mock it with
/// [`MockTransport`](crate::transport::MockTransport) and lab never
/// touches the network).
pub struct HttpMcpTransport {
    url: String,
    headers: Vec<(String, String)>,
    inner: std::sync::Arc<dyn HttpTransport>,
}

impl HttpMcpTransport {
    /// An HTTP transport for `url` with `headers`.
    pub fn new(
        url: impl Into<String>,
        headers: Vec<(String, String)>,
        inner: std::sync::Arc<dyn HttpTransport>,
    ) -> Self {
        Self {
            url: url.into(),
            headers,
            inner,
        }
    }
}

impl McpTransport for HttpMcpTransport {
    fn rpc(&self, request: &JsonRpcRequest) -> Result<JsonRpcResponse, AiError> {
        let body: serde_json::Value = serde_json::from_str(&encode_request(request))
            .map_err(|err| AiError::parse(err.to_string()))?;
        let built = crate::adapter::BuiltRequest {
            method: "POST",
            url: self.url.clone(),
            headers: {
                let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
                headers.extend(self.headers.clone());
                headers
            },
            body,
        };
        let raw = self.inner.post_json(&built)?;
        decode_response(&raw)
    }
}

/// Stdio transport: spawns `command` and speaks newline-delimited
/// JSON-RPC over its stdin/stdout. The spawn is dry-run gated — under
/// lab / `ZUG_DRY_RUN=1` it records the intent (`SpawnMcpServer`, the
/// command + args only, never env values) and refuses to spawn, so a
/// lab run never starts a server process. Tests use
/// [`FakeMcpTransport`] instead of a real process.
pub struct StdioMcpTransport {
    config: McpServerConfig,
}

impl StdioMcpTransport {
    /// A stdio transport for a `command`-based server config.
    pub fn new(config: McpServerConfig) -> Self {
        Self { config }
    }

    /// Attempts the dry-run gate; returns `true` when the spawn must be
    /// skipped (and the intent has been recorded).
    pub fn dry_run_gate(&self) -> bool {
        let command = self.config.command.as_deref().unwrap_or("<none>");
        // Command + (scrubbed) args only, never env values — and the
        // whole detail passes the secret redactor so a `--token …`
        // arg cannot reach the dry-run log.
        let detail = crate::error::redact_secrets(&format!(
            "server={} command={command:?} args={:?}",
            self.config.name,
            redacted_mcp_args(&self.config.args)
        ));
        zug_platform::skip_if_dry_run("SpawnMcpServer", detail)
    }
}

impl McpTransport for StdioMcpTransport {
    fn rpc(&self, _request: &JsonRpcRequest) -> Result<JsonRpcResponse, AiError> {
        if self.dry_run_gate() {
            return Err(AiError::offline(format!(
                "MCP stdio server {:?} blocked in dry-run/lab",
                self.config.name
            )));
        }
        Err(AiError::unsupported(
            "stdio MCP process transport lands with the process runner (AI-11 sandbox)",
        ))
    }
}

// ---- client ---------------------------------------------------------------

/// One tool a server advertises (`tools/list` result entry).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpToolDef {
    /// Tool name (server-scoped, e.g. `"read_file"`).
    pub name: String,
    /// Description shown to the model.
    pub description: String,
    /// JSON Schema for arguments.
    pub input_schema: serde_json::Value,
}

/// A JSON-RPC 2.0 client for one MCP server.
pub struct McpClient<T: McpTransport> {
    server: String,
    transport: T,
    next_id: Mutex<u64>,
}

impl<T: McpTransport> McpClient<T> {
    /// A client for `server` over `transport`.
    pub fn new(server: impl Into<String>, transport: T) -> Self {
        Self {
            server: server.into(),
            transport,
            next_id: Mutex::new(1),
        }
    }

    fn round_trip(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, AiError> {
        let id = {
            let mut next = self.next_id.lock().expect("mcp client id");
            let id = *next;
            *next += 1;
            id
        };
        let response = self.transport.rpc(&JsonRpcRequest {
            method: method.to_owned(),
            params,
            id,
        })?;
        if let Some(error) = &response.error {
            // Surface only the server's message (clipped + redacted):
            // echoing the whole error payload could bounce request
            // parameters — including secrets — back into logs/UI.
            let detail = error
                .get("message")
                .and_then(|message| message.as_str())
                .map(|message| {
                    let one_line = message.split_whitespace().collect::<Vec<_>>().join(" ");
                    let clipped: String = one_line.chars().take(180).collect();
                    crate::error::redact_secrets(&clipped)
                })
                .or_else(|| error.get("code").map(|code| format!("code={code}")));
            return Err(match detail {
                Some(detail) => AiError::network(format!(
                    "MCP server {:?} returned a JSON-RPC error: {detail}",
                    self.server
                )),
                None => AiError::network(format!(
                    "MCP server {:?} returned a JSON-RPC error",
                    self.server
                )),
            });
        }
        response.result.ok_or_else(|| {
            AiError::parse(format!("MCP server {:?} returned no result", self.server))
        })
    }

    /// The `initialize` handshake (protocol version + client info).
    pub fn initialize(&self) -> Result<serde_json::Value, AiError> {
        self.round_trip(
            "initialize",
            serde_json::json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "zug-launcher", "version": env!("CARGO_PKG_VERSION")},
            }),
        )
    }

    /// Lists the server's tools (`tools/list`).
    pub fn list_tools(&self) -> Result<Vec<McpToolDef>, AiError> {
        let result = self.round_trip("tools/list", serde_json::json!({}))?;
        let mut tools = Vec::new();
        if let Some(items) = result.get("tools").and_then(|tools| tools.as_array()) {
            for item in items {
                tools.push(McpToolDef {
                    name: item
                        .get("name")
                        .and_then(|name| name.as_str())
                        .unwrap_or_default()
                        .to_owned(),
                    description: item
                        .get("description")
                        .and_then(|desc| desc.as_str())
                        .unwrap_or_default()
                        .to_owned(),
                    input_schema: item
                        .get("inputSchema")
                        .cloned()
                        .unwrap_or_else(|| serde_json::json!({"type": "object", "properties": {}})),
                });
            }
        }
        Ok(tools)
    }

    /// Calls one of the server's tools (`tools/call`). Server-reported
    /// tool errors come back as [`ToolOutcome::error`] (the model sees
    /// them and may retry), not as `Err`.
    pub fn call_tool(&self, name: &str, args: &serde_json::Value) -> Result<ToolOutcome, AiError> {
        let result = self.round_trip(
            "tools/call",
            serde_json::json!({"name": name, "arguments": args}),
        )?;
        let is_error = result
            .get("isError")
            .and_then(|flag| flag.as_bool())
            .unwrap_or(false);
        Ok(ToolOutcome {
            content: flatten_text(&result),
            is_error,
        })
    }
}

/// Flattens an MCP `tools/call` result (`content: [{type: "text", text}]`)
/// into the model-facing string.
pub fn flatten_text(result: &serde_json::Value) -> String {
    if let Some(text) = result.get("content").and_then(|content| content.as_str()) {
        return text.to_owned();
    }
    let Some(items) = result.get("content").and_then(|content| content.as_array()) else {
        return if let Some(text) = result.as_str() {
            text.to_owned()
        } else {
            String::new()
        };
    };
    let mut out = Vec::new();
    for item in items {
        if let Some(text) = item.get("text").and_then(|text| text.as_str()) {
            out.push(text.to_owned());
        }
    }
    out.join("\n")
}

// ---- registry bridge ------------------------------------------------------

/// Adapts one MCP tool into a registry [`Tool`]: the name is prefixed
/// `mcp__<server>__` so MCP tools never collide with built-ins.
pub struct McpToolAdapter<T: McpTransport> {
    client: std::sync::Arc<McpClient<T>>,
    definition: McpToolDef,
}

impl<T: McpTransport> McpToolAdapter<T> {
    /// Wraps `definition` from `client` (the caller bakes the prefixed
    /// registry name into `definition.name` via [`mcp_tool_name`]).
    pub fn new(client: std::sync::Arc<McpClient<T>>, definition: McpToolDef) -> Self {
        Self { client, definition }
    }
}

impl<T: McpTransport> Tool for McpToolAdapter<T> {
    fn name(&self) -> &str {
        &self.definition.name
    }

    fn description(&self) -> &str {
        &self.definition.description
    }

    fn input_schema(&self) -> serde_json::Value {
        self.definition.input_schema.clone()
    }

    fn call(&self, args: &serde_json::Value) -> Result<ToolOutcome, AiError> {
        self.client.call_tool(&self.definition.name, args)
    }
}

/// Prefixes an MCP tool name for the registry (`mcp__<server>__<tool>`).
pub fn mcp_tool_name(server: &str, tool: &str) -> String {
    format!("mcp__{server}__{tool}")
}

/// Parses SSE `data:` payloads of a stream into JSON-RPC responses
/// (HTTP/SSE servers fan out one event per response; the shared
/// [`sse_data_payloads`](crate::adapter::sse_data_payloads) splitter is
/// reused so the framing matches the LLM adapters).
pub fn parse_sse_responses(payload: &str) -> Vec<JsonRpcResponse> {
    crate::adapter::sse_data_payloads(payload)
        .iter()
        .filter_map(|line| decode_response(line).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::MockTransport;

    #[test]
    fn parses_mcp_json_with_stdio_and_http_servers() {
        let config = McpConfig::parse(
            r#"{"mcpServers": {
                "fs": {"command": "npx", "args": ["-y", "server"], "env": {"ROOT": "/home/me"}},
                "remote": {"url": "https://mcp.example.com/sse", "headers": {"X-Key": "k"}}
            }}"#,
        )
        .unwrap();
        assert_eq!(config.servers.len(), 2);
        let fs = config.server("fs").unwrap();
        assert_eq!(fs.command.as_deref(), Some("npx"));
        assert_eq!(fs.args, vec!["-y", "server"]);
        assert_eq!(fs.env.get("ROOT").map(String::as_str), Some("/home/me"));
        let remote = config.server("remote").unwrap();
        assert_eq!(remote.url.as_deref(), Some("https://mcp.example.com/sse"));
        assert_eq!(remote.headers, vec![("X-Key".to_owned(), "k".to_owned())]);
        assert!(McpConfig::parse(r#"{"mcpServers":{"bad":{}}}"#).is_err());
        assert!(McpConfig::parse("not json").is_err());
    }

    #[test]
    fn jsonrpc_framing_round_trips() {
        let request = JsonRpcRequest {
            method: "tools/list".to_owned(),
            params: serde_json::json!({}),
            id: 7,
        };
        let line = encode_request(&request);
        assert!(line.contains("\"jsonrpc\":\"2.0\""));
        assert!(line.contains("\"method\":\"tools/list\""));
        let response =
            decode_response(r#"{"jsonrpc":"2.0","id":7,"result":{"tools":[]}}"#).unwrap();
        assert_eq!(response.id, Some(7));
        assert_eq!(response.result, Some(serde_json::json!({"tools": []})));
        let error =
            decode_response(r#"{"jsonrpc":"2.0","id":7,"error":{"code":-32601,"message":"nope"}}"#)
                .unwrap();
        assert!(error.error.is_some());
        assert!(decode_response("not json").is_err());
    }

    #[test]
    fn client_lists_and_calls_tools_over_fake_transport() {
        let transport = FakeMcpTransport::queued(vec![
            JsonRpcResponse::ok(1, serde_json::json!({"protocolVersion": "2024-11-05"})),
            JsonRpcResponse::ok(
                2,
                serde_json::json!({"tools": [
                    {"name": "read_file", "description": "Read a file.", "inputSchema": {"type": "object", "properties": {}}}
                ]}),
            ),
            JsonRpcResponse::ok(
                3,
                serde_json::json!({
                    "content": [{"type": "text", "text": "hello-bytes"}],
                    "isError": false
                }),
            ),
            JsonRpcResponse::ok(
                4,
                serde_json::json!({
                    "content": [{"type": "text", "text": "missing"}],
                    "isError": true
                }),
            ),
        ]);
        let client = std::sync::Arc::new(McpClient::new("fs", transport));
        client.initialize().unwrap();
        let tools = client.list_tools().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "read_file");
        let outcome = client
            .call_tool("read_file", &serde_json::json!({"path": "a.txt"}))
            .unwrap();
        assert_eq!(outcome.content, "hello-bytes");
        assert!(!outcome.is_error);
        let failed = client
            .call_tool("read_file", &serde_json::json!({"path": "gone"}))
            .unwrap();
        assert!(failed.is_error);
        assert_eq!(failed.content, "missing");
        assert_eq!(mcp_tool_name("fs", "read_file"), "mcp__fs__read_file");
        let _ = client;
    }

    #[test]
    fn client_surfaces_jsonrpc_errors_as_err() {
        let client = McpClient::new(
            "fs",
            FakeMcpTransport::queued(vec![JsonRpcResponse::err(1, -32601, "method not found")]),
        );
        let err = client
            .list_tools()
            .expect_err("server error must fail the call");
        assert!(err.to_string().contains("method not found"), "{err}");
    }

    #[test]
    fn client_error_redacts_secrets_echoed_by_the_server() {
        // A server (or a gateway in front of it) may echo credentials;
        // only the scrubbed message may surface.
        let client = McpClient::new(
            "fs",
            FakeMcpTransport::queued(vec![JsonRpcResponse::err(
                1,
                -32000,
                "rejected key sk-server-echoed-secret for caller",
            )]),
        );
        let err = client
            .list_tools()
            .expect_err("server error must fail the call");
        let shown = err.to_string();
        assert!(!shown.contains("sk-server-echoed-secret"), "{shown}");
        assert!(shown.contains("rejected key"), "{shown}");
    }

    #[test]
    fn server_config_debug_redacts_headers_env_args_and_url() {
        let mut env = BTreeMap::new();
        env.insert("MY_API_KEY".to_owned(), "env-secret-111".to_owned());
        env.insert("NODE_ENV".to_owned(), "production".to_owned());
        let config = McpServerConfig {
            name: "remote".to_owned(),
            command: Some("npx".to_owned()),
            args: vec![
                "--api-key".to_owned(),
                "arg-secret-222".to_owned(),
                "-y".to_owned(),
            ],
            env,
            url: Some("https://mcp.example.com/sse?token=url-secret-333".to_owned()),
            headers: vec![(
                "Authorization".to_owned(),
                "Bearer hdr-secret-444".to_owned(),
            )],
        };
        let debug = format!("{config:?}");
        for needle in [
            "env-secret-111",
            "arg-secret-222",
            "url-secret-333",
            "hdr-secret-444",
        ] {
            assert!(!debug.contains(needle), "{debug}");
        }
        // Non-secret configuration stays visible for debugging.
        assert!(debug.contains("production"), "{debug}");
        assert!(debug.contains("mcp.example.com/sse"), "{debug}");
    }

    #[test]
    fn stdio_gate_log_redacts_secret_args() {
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap();
        let prior = std::env::var_os("ZUG_DRY_RUN");
        let _ = zug_platform::log().take();
        std::env::set_var("ZUG_DRY_RUN", "1");
        let config = McpServerConfig {
            name: "fs".to_owned(),
            command: Some("srv".to_owned()),
            args: vec!["--token".to_owned(), "gate-secret-555".to_owned()],
            env: Default::default(),
            url: None,
            headers: Vec::new(),
        };
        assert!(StdioMcpTransport::new(config).dry_run_gate());
        let log = zug_platform::log().take();
        match prior {
            Some(value) => std::env::set_var("ZUG_DRY_RUN", value),
            None => std::env::remove_var("ZUG_DRY_RUN"),
        }
        assert!(
            !log.iter()
                .any(|entry| entry.detail.contains("gate-secret-555")),
            "dry-run detail must not contain the token arg: {log:?}"
        );
    }

    #[test]
    fn http_transport_posts_jsonrpc_through_mock() {
        let transport = std::sync::Arc::new(MockTransport::queued(vec![
            r#"{"jsonrpc":"2.0","id":1,"result":{"tools":[]}}"#.to_owned(),
        ]));
        let http = HttpMcpTransport::new(
            "https://mcp.example.com/sse",
            vec![("X-Way".to_owned(), "zug".to_owned())],
            transport.clone(),
        );
        let client = McpClient::new("remote", http);
        let tools = client.list_tools().unwrap();
        assert!(tools.is_empty());
        let requests = transport.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].url, "https://mcp.example.com/sse");
        assert_eq!(requests[0].body["method"], "tools/list");
        assert_eq!(requests[0].body["jsonrpc"], "2.0");
    }

    #[test]
    fn stdio_transport_never_spawns_under_dry_run() {
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap();
        let prior = std::env::var_os("ZUG_DRY_RUN");
        let _ = zug_platform::log().take();
        std::env::set_var("ZUG_DRY_RUN", "1");
        let config = McpServerConfig {
            name: "fs".to_owned(),
            command: Some("npx".to_owned()),
            args: vec!["-y".to_owned()],
            env: Default::default(),
            url: None,
            headers: Vec::new(),
        };
        let transport = StdioMcpTransport::new(config);
        assert!(transport.dry_run_gate(), "dry-run must gate the spawn");
        let err = transport
            .rpc(&JsonRpcRequest {
                method: "tools/list".to_owned(),
                params: serde_json::json!({}),
                id: 1,
            })
            .expect_err("dry-run must refuse the command");
        assert!(matches!(err, AiError::Offline(_)), "got: {err}");
        let log = zug_platform::log().take();
        match prior {
            Some(value) => std::env::set_var("ZUG_DRY_RUN", value),
            None => std::env::remove_var("ZUG_DRY_RUN"),
        }
        assert!(
            log.iter().any(|entry| entry.api == "SpawnMcpServer"),
            "dry-run must record the spawn intent: {log:?}"
        );
    }

    #[test]
    fn sse_responses_parse_one_event_each() {
        let payload = "data: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n\n\
                       data: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}\n\n";
        let responses = parse_sse_responses(payload);
        assert_eq!(responses.len(), 2);
        assert_eq!(responses[1].id, Some(2));
    }
}
