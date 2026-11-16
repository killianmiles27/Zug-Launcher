//! Raycast extension compatibility layer (EXT-02, tier 2).
//!
//! Lazily spawned Node runtime implementing the `@raycast/api` surface
//! (`List`/`Grid`/`Detail`/`Form`/`ActionPanel`/`Toast`/`LocalStorage`/
//! `Cache`/`Preferences`/`Clipboard`/`AI`) over newline-delimited
//! JSON-RPC 2.0 on stdio. The process exists only while a compat command
//! runs and is killed after 60 s idle ([`CompatSession::should_kill`]).
//!
//! # What lives where
//!
//! * **UI tree** — [`extension_view_from_raycast_json`] maps the
//!   React-like shim nodes (`List`, `Detail`, `Form`, `ActionPanel`,
//!   `Grid`, …) onto the existing Zug view model ([`ExtensionView`]);
//!   [`raycast_json_from_extension_view`] is the inverse (snapshot
//!   round-trip). Both directions are total and validated
//!   ([`ExtensionView::is_valid`]).
//! * **Host services** — [`CompatSession`] owns the Raycast API surface
//!   (`Clipboard`, `LocalStorage`, `Cache`, `Toast`, `showHUD`,
//!   `Environment`, `getPreferenceValues`, `LaunchCommand`,
//!   `getFrontmostApplication`, `OAuth`) backed by this crate's
//!   existing APIs: [`CapabilityManifest`] (capability gates),
//!   [`oauth`] (PKCE/`state`/token stores), and [`zug_platform`]
//!   dry-run gates for every OS-touching path (clipboard write,
//!   process spawn, frontmost lookup).
//! * **Transport** — [`CompatHost`] (host side, generic over
//!   `BufRead + Write` so it runs over real stdio pipes) plus
//!   [`PipeClient`] / [`memory_pipe_pair`] (in-memory pipe pair used by
//!   the lab and by tests). [`FakeNode`] is the synthetic shim peer
//!   tests drive through the pipes; it speaks the exact wire contract
//!   the embedded JS shim ([`RAYCAST_SHIM_JS`]) implements.
//!
//! # Test contract
//!
//! No test spawns Node.js or touches the OS clipboard/process table.
//! Tests use in-memory stdio pipe pairs, manually pumped
//! ([`CompatHost::pump_once`]) or on one `serve` thread, an injected
//! [`CompatLauncher`] closure instead of a real launch, and a
//! synthetic frontmost app. Real subprocess spawning requires explicit opt-in.
//!
//! Lab (`lab/scenarios/ext-02.toml`, same `srch-` pattern as EXT-01):
//! the compat runtime is not in the lab ranking loop, so the scenario
//! proves the lab-visible shell half (open/search/lint/perf) while the
//! `zug-ext` unit tests prove the RPC behaviour. See the Notes in
//! `docs/spec/features/EXT-02.md` for the evidence map.

use std::collections::{BTreeMap, VecDeque};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::manifest::CapabilityManifest;
use crate::oauth::{
    parse_callback_query, validate_state, DeterministicRandom, OAuthConfig, PendingAuthorization,
};
use crate::ui::{
    Accessory, AccessoryKind, ActionPanel, ChartKind, ChartView, DetailMetadata, DetailView,
    ExtensionView, FormField, FormFieldKind, FormView, GridItem, GridView, KanbanColumn,
    KanbanLite, ListItem, ListSection, ListView, MenuBarExtra, SearchListView, TableView, UiAction,
};

// ---------------------------------------------------------------------------
// Wire constants + shim source
// ---------------------------------------------------------------------------

/// JSON-RPC version spoken on stdio.
pub const JSONRPC_VERSION: &str = "2.0";
/// Compat protocol version reported by `initialize`.
pub const PROTOCOL_VERSION: &str = "zug-compat/1";
/// The API name the shim speaks for.
pub const SHIM_NAME: &str = "@raycast/api";
/// Idle seconds after which the host kills the Node process.
pub const IDLE_KILL_AFTER_SECS: u64 = 60;
/// Default RPC deadline for one request (ms).
pub const DEFAULT_TIMEOUT_MS: u64 = 5000;
/// Environment opt-in required before a real Node process may spawn.
pub const SPAWN_OPT_IN_ENV: &str = "ZUG_COMPAT_NODE";
/// In-memory pipe buffer ceiling (bytes).
pub const MAX_PIPE_BYTES: usize = 1024 * 1024;

/// The `@raycast/api` JS shim shipped with the compat runtime.
///
/// The Rust host never parses this file (it only speaks the wire
/// contract the file documents); the file is the client implementation
/// a real Node process would run: NDJSON JSON-RPC 2.0 over stdio,
/// React-like component factories returning plain tree nodes, and one
/// async function per Raycast API named in the session capabilities.
pub const RAYCAST_SHIM_JS: &str = r#"// @raycast/api shim for Zug (EXT-02, tier-2 compat).
// Plain Node, no npm deps. Speaks NDJSON JSON-RPC 2.0 over stdio; the
// Rust host (zug-ext raycast_compat::CompatHost) owns all state.
"use strict";
const { createInterface } = require("readline");
const rl = createInterface({ input: process.stdin, crlfDelay: Infinity });
let nextId = 1;
const pending = new Map();
const notifications = [];
rl.on("line", (line) => {
  let msg;
  try { msg = JSON.parse(line); } catch (_) { return; }
  if (msg.id != null && pending.has(msg.id)) {
    const p = pending.get(msg.id);
    pending.delete(msg.id);
    if (msg.error) p.reject(Object.assign(new Error(msg.error.message || "rpc error"), { code: msg.error.code }));
    else p.resolve(msg.result);
  } else if (msg.method) {
    notifications.push(msg);
  }
});
function call(method, params) {
  const id = nextId++;
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, method, params: params || {} }) + "\n");
  });
}
function notify(method, params) {
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", method, params: params || {} }) + "\n");
}
// React-like tree nodes: components are pure functions returning nodes.
function node(type, props, children) { return { type, props: props || {}, children: children || [] }; }
function List(props, children) { return node("List", props, children); }
List.Section = (props, children) => node("List.Section", props, children);
List.Item = (props, children) => node("List.Item", props, children);
function Grid(props, children) { return node("Grid", props, children); }
Grid.Item = (props, children) => node("Grid.Item", props, children);
function Detail(props, children) { return node("Detail", props, children); }
function Form(props, children) { return node("Form", props, children); }
Form.TextField = (props, children) => node("Form.TextField", props, children);
Form.PasswordField = (props, children) => node("Form.PasswordField", props, children);
Form.Checkbox = (props, children) => node("Form.Checkbox", props, children);
Form.Dropdown = (props, children) => node("Form.Dropdown", props, children);
function ActionPanel(props, children) { return node("ActionPanel", props, children); }
ActionPanel.Action = (props, children) => node("ActionPanel.Action", props, children);
async function setView(view) { return call("ui.setView", { view }); }
async function showHUD(message) { return call("hud.show", { message: String(message) }); }
const Clipboard = {
  copy: (text) => call("clipboard.write", { text: String(text) }),
  read: async () => (await call("clipboard.read", {})).text,
};
const LocalStorage = {
  getItem: async (key) => (await call("localStorage.get", { key: String(key) })).value,
  setItem: (key, value) => call("localStorage.set", { key: String(key), value: String(value) }),
  removeItem: (key) => call("localStorage.remove", { key: String(key) }),
  clear: () => call("localStorage.clear", {}),
};
const Cache = {
  get: async (key) => (await call("cache.get", { key: String(key) })).value,
  set: (key, value) => call("cache.set", { key: String(key), value: String(value) }),
  remove: (key) => call("cache.remove", { key: String(key) }),
  clear: () => call("cache.clear", {}),
};
const Toast = {
  show: (title, message, style) => call("toast.show", { title: String(title), message: message || "", style: style || "info" }),
  dismiss: (id) => call("toast.dismiss", { id }),
};
const Environment = { platform: "win32", isProduction: true };
async function getPreferenceValues() { return call("preferences.get", {}); }
async function getFrontmostApplication() { return call("app.frontmost", {}); }
async function launchCommand(command) { return call("command.launch", { command: String(command) }); }
const OAuth = { authorize: (options) => call("oauth.begin", options || {}) };
module.exports = {
  List, Grid, Detail, Form, ActionPanel, setView, showHUD, Clipboard,
  LocalStorage, Cache, Toast, Environment, getPreferenceValues,
  getFrontmostApplication, launchCommand, OAuth, __call: call, __notify: notify,
};
if (require.main === module) {
  const extension_id = process.env.ZUG_EXTENSION_ID || "compat";
  call("initialize", { extension_id }).then(() => {
    notify("extension.ready", {});
  }).catch((err) => { process.stderr.write(String(err && err.message || err) + "\n"); process.exit(1); });
}
"#;

/// Raycast API names reported in the `initialize` result.
pub const SHIM_CAPABILITIES: &[&str] = &[
    "List",
    "Grid",
    "Detail",
    "Form",
    "ActionPanel",
    "Clipboard",
    "LocalStorage",
    "Cache",
    "Toast",
    "showHUD",
    "Environment",
    "getPreferenceValues",
    "LaunchCommand",
    "getFrontmostApplication",
    "OAuth",
];

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Result alias for compat operations.
pub type CompatResult<T> = Result<T, CompatError>;

/// Why a compat operation failed. Messages never carry clipboard text,
/// storage values, OAuth secrets, or process details beyond the
/// caller-supplied method/command names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompatError {
    /// Malformed JSON line on the wire.
    Parse {
        /// What was received instead of a JSON object (truncated).
        message: String,
    },
    /// The peer violated the session protocol (for example it called a
    /// method before `initialize`).
    InvalidRequest {
        /// Protocol offence.
        message: String,
    },
    /// The method name is not part of the shim surface.
    MethodNotFound {
        /// The unknown method.
        method: String,
    },
    /// Parameters are missing or the wrong shape.
    InvalidParams {
        /// Which field failed and why.
        message: String,
    },
    /// Host-side failure while serving (I/O, launch, …).
    Internal {
        /// Failure detail (no secrets).
        message: String,
    },
    /// No response arrived within the deadline.
    Timeout {
        /// The method that timed out.
        method: String,
        /// Deadline in milliseconds.
        timeout_ms: u64,
    },
    /// stdio closed before a response completed (peer crashed or exited).
    Crashed {
        /// What was lost (method name, or `stdio` for EOF).
        reason: String,
    },
    /// The operation is deliberately unavailable (for example spawning
    /// Node in dry-run or without opt-in).
    NotAvailable {
        /// Why it is unavailable.
        message: String,
    },
}

impl CompatError {
    /// Shorthand for [`CompatError::InvalidParams`].
    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::InvalidParams {
            message: message.into(),
        }
    }

    /// Shorthand for [`CompatError::InvalidRequest`].
    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::InvalidRequest {
            message: message.into(),
        }
    }

    /// JSON-RPC 2.0 error code for this failure.
    pub fn rpc_code(&self) -> i64 {
        match self {
            Self::Parse { .. } => -32700,
            Self::InvalidRequest { .. } => -32600,
            Self::MethodNotFound { .. } => -32601,
            Self::InvalidParams { .. } => -32602,
            Self::Internal { .. } => -32603,
            Self::Timeout { .. } => -32000,
            Self::Crashed { .. } => -32001,
            Self::NotAvailable { .. } => -32002,
        }
    }
}

impl std::fmt::Display for CompatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse { message } => write!(f, "json-rpc parse error: {message}"),
            Self::InvalidRequest { message } => write!(f, "invalid request: {message}"),
            Self::MethodNotFound { method } => write!(f, "method not found: {method}"),
            Self::InvalidParams { message } => write!(f, "invalid params: {message}"),
            Self::Internal { message } => write!(f, "internal error: {message}"),
            Self::Timeout { method, timeout_ms } => {
                write!(f, "timed out after {timeout_ms} ms waiting for {method}")
            }
            Self::Crashed { reason } => write!(f, "stdio closed: {reason}"),
            Self::NotAvailable { message } => write!(f, "not available: {message}"),
        }
    }
}

impl std::error::Error for CompatError {}

// ---------------------------------------------------------------------------
// JSON-RPC messages (NDJSON)
// ---------------------------------------------------------------------------

/// An RPC request (`{jsonrpc, id, method, params}`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RpcRequest {
    /// Correlation id (monotonic per client).
    pub id: u64,
    /// Method name (`initialize`, `ui.setView`, …).
    pub method: String,
    /// Method parameters (object for every shim method).
    pub params: Value,
}

/// An RPC notification (no `id`, no response).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RpcNotification {
    /// Method name (`extension.ready`).
    pub method: String,
    /// Parameters (object for every shim notification).
    pub params: Value,
}

/// An RPC response (`{jsonrpc, id, result}` or `{jsonrpc, id, error}`).
/// `id` is `None` only for the parse-error reply (`id: null`) the host
/// must emit when the request line is not even JSON.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RpcResponse {
    /// Correlation id, or `None` for a parse-error reply.
    pub id: Option<u64>,
    /// `Ok(result)` or `Err(why)` (encoded as the JSON-RPC error body).
    pub result: Result<Value, CompatError>,
}

/// One parsed NDJSON line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransportMessage {
    /// A call expecting a reply.
    Request(RpcRequest),
    /// A reply to an earlier call.
    Response(RpcResponse),
    /// A fire-and-forget message.
    Notification(RpcNotification),
}

/// Encodes a request as one NDJSON line (no trailing newline).
pub fn encode_request(id: u64, method: &str, params: &Value) -> String {
    serde_json::to_string(&json!({
        "jsonrpc": JSONRPC_VERSION,
        "id": id,
        "method": method,
        "params": params,
    }))
    .expect("request encoding cannot fail")
}

/// Encodes a notification as one NDJSON line (no trailing newline).
pub fn encode_notification(method: &str, params: &Value) -> String {
    serde_json::to_string(&json!({
        "jsonrpc": JSONRPC_VERSION,
        "method": method,
        "params": params,
    }))
    .expect("notification encoding cannot fail")
}

/// Encodes a successful response as one NDJSON line (no trailing newline).
pub fn encode_success(id: u64, result: &Value) -> String {
    serde_json::to_string(&json!({
        "jsonrpc": JSONRPC_VERSION,
        "id": id,
        "result": result,
    }))
    .expect("response encoding cannot fail")
}

/// Encodes an error response. `id = None` produces `{"id": null, …}`
/// (the JSON-RPC parse-error shape).
pub fn encode_error(id: Option<u64>, err: &CompatError) -> String {
    let id = match id {
        Some(id) => json!(id),
        None => Value::Null,
    };
    let message = match err {
        CompatError::MethodNotFound { method } => format!("method not found: {method}"),
        other => other.to_string(),
    };
    serde_json::to_string(&json!({
        "jsonrpc": JSONRPC_VERSION,
        "id": id,
        "error": { "code": err.rpc_code(), "message": message },
    }))
    .expect("error encoding cannot fail")
}

fn parse_error_body(body: &Value) -> CompatError {
    let code = body.get("code").and_then(Value::as_i64).unwrap_or(-32603);
    let message = body
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("unknown rpc error")
        .to_owned();
    match code {
        -32700 => CompatError::Parse { message },
        -32600 => CompatError::InvalidRequest { message },
        -32602 => CompatError::InvalidParams { message },
        _ => CompatError::Internal { message },
    }
}

/// Parses one NDJSON line into a [`TransportMessage`].
pub fn decode_message(line: &str) -> CompatResult<TransportMessage> {
    let value: Value = serde_json::from_str(line).map_err(|err| CompatError::Parse {
        message: err.to_string(),
    })?;
    decode_value(&value)
}

fn decode_value(value: &Value) -> CompatResult<TransportMessage> {
    let obj = value.as_object().ok_or_else(|| CompatError::Parse {
        message: "message must be a JSON object".to_owned(),
    })?;
    if obj.get("jsonrpc").and_then(Value::as_str) != Some(JSONRPC_VERSION) {
        return Err(CompatError::InvalidRequest {
            message: format!("jsonrpc must be {JSONRPC_VERSION:?}"),
        });
    }
    let method = obj.get("method").and_then(Value::as_str);
    let params = obj.get("params").cloned().unwrap_or(Value::Null);
    match (method, obj.get("id")) {
        (Some(method), Some(_id)) => {
            let id = obj.get("id").and_then(Value::as_u64).ok_or_else(|| {
                CompatError::InvalidRequest {
                    message: "request id must be a non-negative integer".to_owned(),
                }
            })?;
            Ok(TransportMessage::Request(RpcRequest {
                id,
                method: method.to_owned(),
                params,
            }))
        }
        (Some(method), None) => Ok(TransportMessage::Notification(RpcNotification {
            method: method.to_owned(),
            params,
        })),
        (None, _) => {
            // Response: `result` or `error`.
            let id = match obj.get("id") {
                Some(Value::Null) | None => None,
                Some(other) => Some(other.as_u64().ok_or_else(|| CompatError::InvalidRequest {
                    message: "response id must be a non-negative integer or null".to_owned(),
                })?),
            };
            if let Some(body) = obj.get("error") {
                return Ok(TransportMessage::Response(RpcResponse {
                    id,
                    result: Err(parse_error_body(body)),
                }));
            }
            let result = obj.get("result").cloned().unwrap_or(Value::Null);
            Ok(TransportMessage::Response(RpcResponse {
                id,
                result: Ok(result),
            }))
        }
    }
}

// ---------------------------------------------------------------------------
// UI mapping: Raycast nodes <-> ExtensionView
// ---------------------------------------------------------------------------

/// Maps a Raycast UI JSON node onto the Zug view model.
///
/// Accepts both wire spellings: the canonical `{type, …}` form this
/// module emits ([`raycast_json_from_extension_view`]) and the
/// React-like `{component, props, children}` form the JS shim builds
/// (`List`/`List.Section`/`List.Item`, `Grid`/`Grid.Item`, …). The
/// node type is read from `type`, `component`, `kind`, or `name`
/// (case-insensitive) and parameters are read from the node or its
/// `props` object, so `{component: "List", props: {…}, children: […]}`
/// and `{type: "List", …}` map identically. Invalid shapes fail as
/// [`CompatError::InvalidParams`] (fail-closed); the resulting view is
/// checked with [`ExtensionView::is_valid`].
pub fn extension_view_from_raycast_json(value: &Value) -> CompatResult<ExtensionView> {
    let kind = node_kind(value).ok_or_else(|| {
        CompatError::invalid_params("ui node is missing a type (type/component/kind/name)")
    })?;
    let view = match normalize_kind(&kind).as_str() {
        "list" | "section" | "item" => ExtensionView::List(parse_list(value)?),
        "searchlist" => ExtensionView::SearchList(parse_search_list(value)?),
        "grid" => ExtensionView::Grid(parse_grid(value)?),
        "detail" => ExtensionView::Detail(parse_detail(value)?),
        "form" => ExtensionView::Form(parse_form(value)?),
        "actionpanel" => ExtensionView::ActionPanel(parse_action_panel(value)?),
        "menubarextra" | "tray" => ExtensionView::MenuBarExtra(parse_menu_bar_extra(value)?),
        "table" => ExtensionView::Table(parse_table(value)?),
        "chart" => ExtensionView::Chart(parse_chart(value)?),
        "kanban" | "kanbanlite" => ExtensionView::Kanban(parse_kanban(value)?),
        other => {
            return Err(CompatError::invalid_params(format!(
                "unsupported raycast view {other:?}"
            )))
        }
    };
    if !view.is_valid() {
        return Err(CompatError::invalid_params(format!(
            "raycast view {kind:?} built an invalid zug view"
        )));
    }
    Ok(view)
}

/// Inverse of [`extension_view_from_raycast_json`]: the canonical
/// `{type, …}` JSON form of a Zug view (used for `ui.snapshot`).
pub fn raycast_json_from_extension_view(view: &ExtensionView) -> Value {
    match view {
        ExtensionView::List(list) => list_to_json(&list.placeholder, &list.sections, None),
        ExtensionView::SearchList(list) => {
            list_to_json(&list.placeholder, &list.sections, Some(&list.footer_hint))
        }
        ExtensionView::Grid(grid) => json!({
            "type": "Grid",
            "title": grid.title,
            "columns": grid.columns,
            "items": grid.items.iter().map(|item| json!({
                "title": item.title,
                "subtitle": item.subtitle,
                "icon": item.icon,
                "keywords": item.keywords,
            })).collect::<Vec<_>>(),
        }),
        ExtensionView::Detail(detail) => json!({
            "type": "Detail",
            "title": detail.title,
            "markdown": detail.markdown,
            "metadata": detail.metadata.iter().map(|row| json!({
                "label": row.label,
                "value": row.value,
            })).collect::<Vec<_>>(),
        }),
        ExtensionView::Form(form) => json!({
            "type": "Form",
            "title": form.title,
            "submitTitle": form.submit_title,
            "fields": form.fields.iter().map(|field| json!({
                "id": field.id,
                "label": field.label,
                "kind": form_field_kind_name(field.kind),
                "placeholder": field.placeholder,
                "required": field.required,
                "options": field.options,
            })).collect::<Vec<_>>(),
        }),
        ExtensionView::ActionPanel(panel) => json!({
            "type": "ActionPanel",
            "title": panel.title,
            "actions": panel.actions.iter().map(|action| json!({
                "title": action.title,
                "shortcut": action.shortcut,
                "isDefault": action.is_default,
            })).collect::<Vec<_>>(),
        }),
        ExtensionView::MenuBarExtra(extra) => json!({
            "type": "MenuBarExtra",
            "title": extra.title,
            "tooltip": extra.tooltip,
            "items": extra.items,
            "defaultAction": extra.default_action,
        }),
        ExtensionView::Table(table) => json!({
            "type": "Table",
            "columns": table.columns,
            "rows": table.rows,
        }),
        ExtensionView::Chart(chart) => json!({
            "type": "Chart",
            "kind": if chart.kind == ChartKind::Bar { "bar" } else { "sparkline" },
            "title": chart.title,
            "data": chart.data,
        }),
        ExtensionView::Kanban(board) => json!({
            "type": "Kanban",
            "title": board.title,
            "columns": board.columns.iter().map(|column| json!({
                "name": column.name,
                "cards": column.cards,
            })).collect::<Vec<_>>(),
        }),
    }
}

fn list_to_json(placeholder: &str, sections: &[ListSection], footer: Option<&str>) -> Value {
    let type_name = if footer.is_some() {
        "SearchList"
    } else {
        "List"
    };
    let mut value = json!({
        "type": type_name,
        "placeholder": placeholder,
        "sections": sections.iter().map(|section| json!({
            "title": section.title,
            "items": section.items.iter().map(list_item_to_json).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    });
    if let Some(footer) = footer {
        value["footerHint"] = json!(footer);
    }
    value
}

fn list_item_to_json(item: &ListItem) -> Value {
    json!({
        "title": item.title,
        "subtitle": item.subtitle,
        "keywords": item.keywords,
        "accessories": item.accessories.iter().map(|acc| json!({
            "label": acc.label,
            "kind": match acc.kind {
                AccessoryKind::Text => "text",
                AccessoryKind::Copy => "copy",
                AccessoryKind::Paste => "paste",
                AccessoryKind::Icon => "icon",
            },
            "value": acc.value,
        })).collect::<Vec<_>>(),
        "detail": item.detail,
    })
}

fn form_field_kind_name(kind: FormFieldKind) -> &'static str {
    match kind {
        FormFieldKind::Text => "text",
        FormFieldKind::Password => "password",
        FormFieldKind::Checkbox => "checkbox",
        FormFieldKind::Dropdown => "dropdown",
    }
}

fn normalize_kind(kind: &str) -> String {
    kind.replace(['_', '-', ' '], "")
        .trim()
        .to_ascii_lowercase()
}

fn node_kind(value: &Value) -> Option<String> {
    obj_str(value, &["type", "component", "kind", "name"])
        .map(|kind| kind.trim().to_ascii_lowercase())
}

fn obj_str<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(Value::as_str))
}

fn node_str<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    obj_str(value, keys).or_else(|| value.get("props").and_then(|props| obj_str(props, keys)))
}

fn node_bool(value: &Value, keys: &[&str]) -> bool {
    let from = |v: &Value| -> Option<bool> {
        keys.iter()
            .find_map(|key| v.get(*key).and_then(Value::as_bool))
    };
    from(value)
        .or_else(|| value.get("props").and_then(from))
        .unwrap_or(false)
}

fn node_u64(value: &Value, keys: &[&str]) -> Option<u64> {
    let from = |v: &Value| -> Option<u64> {
        keys.iter().find_map(|key| match v.get(*key) {
            Some(Value::Number(n)) => n.as_u64().or_else(|| n.as_f64().map(|f| f as u64)),
            _ => None,
        })
    };
    from(value).or_else(|| value.get("props").and_then(from))
}

fn node_str_array(value: &Value, keys: &[&str]) -> Vec<String> {
    let from = |v: &Value| -> Vec<String> {
        for key in keys {
            if let Some(arr) = v.get(*key).and_then(Value::as_array) {
                return arr
                    .iter()
                    .filter_map(|item| match item {
                        Value::String(s) => Some(s.clone()),
                        other if other.is_object() => {
                            obj_str(other, &["title", "label", "text", "value"]).map(str::to_owned)
                        }
                        _ => None,
                    })
                    .collect();
            }
        }
        Vec::new()
    };
    let direct = from(value);
    if !direct.is_empty() {
        return direct;
    }
    value.get("props").map(from).unwrap_or_default()
}

fn child_nodes<'a>(value: &'a Value, keys: &[&str]) -> Vec<&'a Value> {
    let mut out = Vec::new();
    for key in keys {
        match value.get(*key) {
            Some(Value::Array(arr)) => out.extend(arr.iter()),
            Some(Value::Object(_)) => out.push(value.get(*key).expect("key present")),
            _ => {}
        }
    }
    // React-like form also nests values under `props` (accessories,
    // fields, actions, …). `children` normally lives at the top level,
    // but a props-level array is honoured when present.
    if let Some(props) = value.get("props") {
        for key in keys {
            match props.get(*key) {
                Some(Value::Array(arr)) => out.extend(arr.iter()),
                Some(Value::Object(_)) => out.push(props.get(*key).expect("key present")),
                _ => {}
            }
        }
    }
    out
}

fn part_tag(value: &Value) -> String {
    node_kind(value)
        .map(|kind| normalize_kind(&kind))
        .unwrap_or_default()
}

fn is_section(value: &Value) -> bool {
    if part_tag(value).contains("section") {
        return true;
    }
    // Untagged container shape (`{title, items: [...]}` or a `children`
    // list) is a section rather than a leaf item.
    value.get("items").and_then(Value::as_array).is_some()
        || value.get("children").and_then(Value::as_array).is_some()
}

fn parse_accessory(value: &Value) -> Accessory {
    if let Some(text) = value.as_str() {
        return Accessory::text(text);
    }
    let label = node_str(value, &["label", "text", "tooltip", "title"])
        .unwrap_or("")
        .to_owned();
    let raw_kind = node_str(value, &["kind", "type"]).unwrap_or("");
    let kind = match normalize_kind(raw_kind).as_str() {
        kind if kind.contains("copy") => AccessoryKind::Copy,
        kind if kind.contains("paste") => AccessoryKind::Paste,
        kind if kind.contains("icon") => AccessoryKind::Icon,
        _ => AccessoryKind::Text,
    };
    let value = node_str(value, &["value"]).unwrap_or("").to_owned();
    let value = if value.is_empty() {
        label.clone()
    } else {
        value
    };
    Accessory { label, kind, value }
}

fn parse_list_item(value: &Value) -> CompatResult<ListItem> {
    let title = node_str(value, &["title", "label", "name"])
        .ok_or_else(|| CompatError::invalid_params("list item is missing a title"))?;
    let detail = match value.get("detail") {
        Some(Value::String(s)) => s.clone(),
        Some(other) => obj_str(other, &["markdown", "text", "value", "body"])
            .unwrap_or("")
            .to_owned(),
        None => node_str(value, &["detailText", "detailMarkdown"])
            .unwrap_or("")
            .to_owned(),
    };
    Ok(ListItem {
        title: title.to_owned(),
        subtitle: node_str(value, &["subtitle", "subTitle"])
            .unwrap_or("")
            .to_owned(),
        accessories: child_nodes(value, &["accessories"])
            .iter()
            .map(|acc| parse_accessory(acc))
            .collect(),
        keywords: node_str_array(value, &["keywords", "searchKeywords", "keys"]),
        detail,
    })
}

fn parse_list_section(value: &Value) -> CompatResult<ListSection> {
    let title = node_str(value, &["title", "label", "name"])
        .unwrap_or("")
        .to_owned();
    let mut items = Vec::new();
    for child in child_nodes(value, &["items", "children"]) {
        if is_section(child) {
            return Err(CompatError::invalid_params(
                "list section cannot be nested inside a section",
            ));
        }
        items.push(parse_list_item(child)?);
    }
    Ok(ListSection { title, items })
}

fn parse_list(value: &Value) -> CompatResult<ListView> {
    let placeholder = node_str(
        value,
        &["searchBarPlaceholder", "placeholder", "searchPlaceholder"],
    )
    .unwrap_or("")
    .to_owned();
    let raw = child_nodes(value, &["sections", "children"]);
    let mut sections: Vec<ListSection> = Vec::new();
    let mut pending: Vec<ListItem> = Vec::new();
    for child in raw {
        if is_section(child) {
            if !pending.is_empty() {
                sections.push(ListSection {
                    title: String::new(),
                    items: std::mem::take(&mut pending),
                });
            }
            sections.push(parse_list_section(child)?);
        } else {
            pending.push(parse_list_item(child)?);
        }
    }
    if !pending.is_empty() {
        sections.push(ListSection {
            title: String::new(),
            items: pending,
        });
    }
    Ok(ListView {
        placeholder,
        sections,
    })
}

fn parse_search_list(value: &Value) -> CompatResult<SearchListView> {
    let list = parse_list(value)?;
    Ok(SearchListView {
        placeholder: list.placeholder,
        sections: list.sections,
        footer_hint: node_str(value, &["footerHint", "footerText", "footer"])
            .unwrap_or("")
            .to_owned(),
    })
}

fn parse_grid(value: &Value) -> CompatResult<GridView> {
    let Some(columns_u64) = node_u64(value, &["columns", "columnCount", "cols"]) else {
        return Ok(GridView {
            title: node_str(value, &["title", "label", "name"])
                .unwrap_or("")
                .to_owned(),
            columns: 3,
            items: parse_grid_items(value)?,
        });
    };
    if columns_u64 == 0 {
        return Err(CompatError::invalid_params(
            "grid columns must be at least 1",
        ));
    }
    let columns = columns_u64.min(12) as u8;
    Ok(GridView {
        title: node_str(value, &["title", "label", "name"])
            .unwrap_or("")
            .to_owned(),
        columns,
        items: parse_grid_items(value)?,
    })
}

fn parse_grid_items(value: &Value) -> CompatResult<Vec<GridItem>> {
    let mut items = Vec::new();
    for child in child_nodes(value, &["items", "children"]) {
        let title = node_str(child, &["title", "label", "name"])
            .ok_or_else(|| CompatError::invalid_params("grid item is missing a title"))?;
        items.push(GridItem {
            title: title.to_owned(),
            subtitle: node_str(child, &["subtitle", "subTitle"])
                .unwrap_or("")
                .to_owned(),
            icon: node_str(child, &["icon", "iconName", "image"])
                .unwrap_or("")
                .to_owned(),
            keywords: node_str_array(child, &["keywords", "searchKeywords", "keys"]),
        });
    }
    Ok(items)
}

fn parse_detail(value: &Value) -> CompatResult<DetailView> {
    Ok(DetailView {
        title: node_str(value, &["title", "label", "name"])
            .unwrap_or("")
            .to_owned(),
        markdown: node_str(value, &["markdown", "body", "content", "text"])
            .unwrap_or("")
            .to_owned(),
        metadata: parse_detail_metadata(value),
    })
}

fn parse_detail_metadata(value: &Value) -> Vec<DetailMetadata> {
    match value.get("metadata") {
        Some(Value::Array(rows)) => rows
            .iter()
            .map(|row| DetailMetadata {
                label: node_str(row, &["label", "title", "name"])
                    .unwrap_or("")
                    .to_owned(),
                value: node_str(row, &["value", "text", "detail"])
                    .unwrap_or("")
                    .to_owned(),
            })
            .collect(),
        Some(Value::Object(map)) => {
            let mut rows: BTreeMap<String, String> = BTreeMap::new();
            for (label, cell) in map {
                let cell = match cell {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                rows.insert(label.clone(), cell);
            }
            rows.into_iter()
                .map(|(label, value)| DetailMetadata { label, value })
                .collect()
        }
        _ => Vec::new(),
    }
}

fn parse_form_field(value: &Value, index: usize) -> CompatResult<FormField> {
    let id = node_str(value, &["id", "name", "key"]).ok_or_else(|| {
        CompatError::invalid_params(format!("form field #{index} is missing an id"))
    })?;
    let raw_kind =
        normalize_kind(node_str(value, &["kind", "type", "fieldType"]).unwrap_or("text"));
    let kind = if raw_kind.contains("password") {
        FormFieldKind::Password
    } else if raw_kind.contains("checkbox") {
        FormFieldKind::Checkbox
    } else if raw_kind.contains("dropdown") || raw_kind.contains("select") {
        FormFieldKind::Dropdown
    } else {
        FormFieldKind::Text
    };
    Ok(FormField {
        id: id.to_owned(),
        label: node_str(value, &["label", "title", "placeholder"])
            .unwrap_or(id)
            .to_owned(),
        kind,
        placeholder: node_str(value, &["placeholder"]).unwrap_or("").to_owned(),
        required: node_bool(value, &["required", "mandatory", "isRequired"]),
        options: node_str_array(value, &["options", "items", "choices"]),
    })
}

fn parse_form(value: &Value) -> CompatResult<FormView> {
    let mut fields = Vec::new();
    for (index, child) in child_nodes(value, &["fields", "children"])
        .iter()
        .enumerate()
    {
        fields.push(parse_form_field(child, index)?);
    }
    Ok(FormView {
        title: node_str(value, &["title", "label", "name"])
            .unwrap_or("")
            .to_owned(),
        fields,
        submit_title: node_str(value, &["submitTitle", "submitLabel", "submitButton"])
            .unwrap_or("")
            .to_owned(),
    })
}

fn parse_action_panel(value: &Value) -> CompatResult<ActionPanel> {
    let mut actions = Vec::new();
    for child in child_nodes(value, &["actions", "children"]) {
        let title = node_str(child, &["title", "label", "name"])
            .ok_or_else(|| CompatError::invalid_params("action panel action is missing a title"))?;
        actions.push(UiAction {
            title: title.to_owned(),
            shortcut: node_str(child, &["shortcut", "shortcutLabel", "shortcutLabels"])
                .unwrap_or("")
                .to_owned(),
            is_default: node_bool(child, &["isDefault", "default", "primary"]),
        });
    }
    Ok(ActionPanel {
        title: node_str(value, &["title", "label", "name"])
            .unwrap_or("Actions")
            .to_owned(),
        actions,
    })
}

fn parse_menu_bar_extra(value: &Value) -> CompatResult<MenuBarExtra> {
    Ok(MenuBarExtra {
        title: node_str(value, &["title", "label", "name"])
            .unwrap_or("")
            .to_owned(),
        tooltip: node_str(value, &["tooltip", "help"])
            .unwrap_or("")
            .to_owned(),
        items: node_str_array(value, &["items", "menuItems", "entries"]),
        default_action: node_str(value, &["defaultAction", "onClick", "default"])
            .unwrap_or("")
            .to_owned(),
    })
}

fn cell_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn parse_table(value: &Value) -> CompatResult<TableView> {
    let columns = node_str_array(value, &["columns", "headers"]);
    let rows = match value.get("rows") {
        Some(Value::Array(rows)) => rows
            .iter()
            .map(|row| match row {
                Value::Array(cells) => cells.iter().map(cell_string).collect::<Vec<_>>(),
                other => vec![cell_string(other)],
            })
            .collect(),
        _ => Vec::new(),
    };
    Ok(TableView { columns, rows })
}

fn parse_chart(value: &Value) -> CompatResult<ChartView> {
    let raw = node_str(value, &["kind", "chartType"]).unwrap_or("sparkline");
    let kind = if normalize_kind(raw).contains("bar") {
        ChartKind::Bar
    } else {
        ChartKind::Sparkline
    };
    let data = match value.get("data").or_else(|| value.get("values")) {
        Some(Value::Array(values)) => values
            .iter()
            .filter_map(Value::as_f64)
            .collect::<Vec<f64>>(),
        _ => Vec::new(),
    };
    Ok(ChartView {
        kind,
        title: node_str(value, &["title", "label", "name"])
            .unwrap_or("")
            .to_owned(),
        data,
    })
}

fn parse_kanban(value: &Value) -> CompatResult<KanbanLite> {
    let mut columns = Vec::new();
    for child in child_nodes(value, &["columns", "children"]) {
        columns.push(KanbanColumn {
            name: node_str(child, &["name", "title", "label"])
                .unwrap_or("")
                .to_owned(),
            cards: node_str_array(child, &["cards", "items"]),
        });
    }
    Ok(KanbanLite {
        title: node_str(value, &["title", "label", "name"])
            .unwrap_or("")
            .to_owned(),
        columns,
    })
}

// ---------------------------------------------------------------------------
// Host services
// ---------------------------------------------------------------------------

/// Which backing store a [`CompatStore`] is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StoreKind {
    /// `LocalStorage` default for [`CompatStore::default`].
    #[default]
    /// `LocalStorage` (string key/value, survives crashes with the session).
    LocalStorage,
    /// `Cache` (same shape in v1; no TTL yet).
    Cache,
}

/// String key/value store behind `localStorage.*` / `cache.*` RPC.
///
/// Raycast values are strings on the wire (the shim stringifies); the
/// store keeps them verbatim. Iteration is name-sorted (BTreeMap) so
/// `all` snapshots are deterministic.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompatStore {
    kind: StoreKind,
    entries: BTreeMap<String, String>,
}

impl CompatStore {
    /// A store of `kind`.
    pub fn new(kind: StoreKind) -> Self {
        Self {
            kind,
            entries: BTreeMap::new(),
        }
    }

    /// Which store this is.
    pub fn kind(&self) -> StoreKind {
        self.kind
    }

    /// The value for `key`, if present.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(String::as_str)
    }

    /// Sets `key` to `value` (overwrites).
    pub fn set(&mut self, key: &str, value: &str) {
        self.entries.insert(key.to_owned(), value.to_owned());
    }

    /// Removes `key`; returns whether one was present.
    pub fn remove(&mut self, key: &str) -> bool {
        self.entries.remove(key).is_some()
    }

    /// Removes every entry; returns how many there were.
    pub fn clear(&mut self) -> usize {
        let count = self.entries.len();
        self.entries.clear();
        count
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the store is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Every entry, sorted by key.
    pub fn all(&self) -> Vec<(String, String)> {
        self.entries
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    }
}

/// Memory-backed clipboard. `zug-platform` has no OS clipboard API, so
/// the memory buffer *is* the implementation; every write still flows
/// through [`zug_platform::skip_if_dry_run`] so the day a real
/// `SetClipboardData` lands, lab/tests never touch the OS clipboard.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompatClipboard {
    text: String,
}

impl CompatClipboard {
    /// Empty clipboard.
    pub fn new() -> Self {
        Self::default()
    }

    /// Current clipboard text (tests read this way too).
    pub fn read(&self) -> String {
        self.text.clone()
    }

    /// Byte length of the current text.
    pub fn len(&self) -> usize {
        self.text.len()
    }

    /// Whether the clipboard is empty.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Sets the clipboard. Records the intent through the dry-run gate
    /// first (AGENTS.md §2.4); the memory buffer is the store in lab,
    /// tests, and until the OS clipboard lands. The logged detail
    /// carries only the length (never the text).
    pub fn write(&mut self, text: &str) {
        let detail = format!("text_len={}", text.len());
        let _ = zug_platform::skip_if_dry_run("ClipboardWrite", detail);
        self.text = text.to_owned();
    }
}

/// Style of a toast ([`CompatToastManager`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToastStyle {
    /// Neutral acknowledgement.
    #[default]
    Info,
    /// Success.
    Success,
    /// Failure.
    Failure,
    /// In-progress spinner.
    Pending,
}

impl ToastStyle {
    /// Parses the wire spelling (`info`/`success`/`error`/`pending`, …).
    pub fn from_wire(text: &str) -> Self {
        let kind = normalize_kind(text);
        if kind.contains("success") {
            Self::Success
        } else if kind.contains("fail") || kind.contains("error") {
            Self::Failure
        } else if kind.contains("pending") || kind.contains("loading") {
            Self::Pending
        } else {
            Self::Info
        }
    }
}

/// One visible toast.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    /// Toast id (monotonic from 1).
    pub id: u64,
    /// Toast title.
    pub title: String,
    /// Toast body.
    pub message: String,
    /// Toast style.
    pub style: ToastStyle,
    /// Wall-clock ms when shown (host-supplied clock).
    pub shown_at_ms: u64,
}

/// `Toast` service: id-allocated toasts with explicit dismiss.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompatToastManager {
    next_id: u64,
    toasts: Vec<Toast>,
}

impl CompatToastManager {
    /// No toasts.
    pub fn new() -> Self {
        Self {
            next_id: 1,
            toasts: Vec::new(),
        }
    }

    /// Shows a toast and returns its id.
    pub fn show(
        &mut self,
        title: impl Into<String>,
        message: impl Into<String>,
        style: ToastStyle,
        now_ms: u64,
    ) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.toasts.push(Toast {
            id,
            title: title.into(),
            message: message.into(),
            style,
            shown_at_ms: now_ms,
        });
        id
    }

    /// Dismisses `id`; returns whether it was present.
    pub fn dismiss(&mut self, id: u64) -> bool {
        let before = self.toasts.len();
        self.toasts.retain(|toast| toast.id != id);
        self.toasts.len() != before
    }

    /// Visible toasts, oldest first.
    pub fn active(&self) -> &[Toast] {
        &self.toasts
    }
}

/// `showHUD`/`hideHUD` state: a single floating message while shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompatHud {
    message: Option<String>,
    updated_at_ms: Option<u64>,
}

impl CompatHud {
    /// Hidden HUD.
    pub fn new() -> Self {
        Self::default()
    }

    /// Shows `message`.
    pub fn show(&mut self, message: impl Into<String>, now_ms: u64) {
        self.message = Some(message.into());
        self.updated_at_ms = Some(now_ms);
    }

    /// Hides the HUD.
    pub fn hide(&mut self) {
        self.message = None;
    }

    /// Whether the HUD is visible.
    pub fn is_visible(&self) -> bool {
        self.message.is_some()
    }

    /// The shown message, if any.
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }
}

/// `getPreferenceValues` backing store (extension-declared JSON values).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompatPreferences {
    values: BTreeMap<String, Value>,
}

impl CompatPreferences {
    /// No preferences.
    pub fn new() -> Self {
        Self::default()
    }

    /// Merges `values` (later keys win).
    pub fn merge(&mut self, values: &Map<String, Value>) {
        for (key, value) in values {
            self.values.insert(key.clone(), value.clone());
        }
    }

    /// One preference, if present.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }

    /// Every preference as a JSON object.
    pub fn get_all(&self) -> Value {
        Value::Object(
            self.values
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        )
    }
}

/// `Environment` (`@raycast/api` `Environment` mirror).
///
/// `supportDirectory`/`assetsDirectory` are virtual per-extension
/// paths (`support/<id>`, `assets/<id>`): lab has no real extension
/// install dir, and the host rewrites them when the tier-2 runner
/// installs real extensions. `platform` is always `win32`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompatEnvironment {
    extension_id: String,
    support_directory: String,
    assets_directory: String,
    is_production: bool,
    platform: String,
}

impl CompatEnvironment {
    /// Virtual environment for `extension_id`.
    pub fn new(extension_id: impl Into<String>) -> Self {
        let extension_id = extension_id.into();
        Self {
            support_directory: format!("support/{extension_id}"),
            assets_directory: format!("assets/{extension_id}"),
            extension_id,
            is_production: true,
            platform: "win32".to_owned(),
        }
    }

    /// The owning extension id.
    pub fn extension_id(&self) -> &str {
        &self.extension_id
    }

    /// Whether this is a production session (always true in v1).
    pub fn is_production(&self) -> bool {
        self.is_production
    }

    /// The wire form (`extensionId`, `supportDirectory`, …).
    pub fn to_json(&self) -> Value {
        json!({
            "extensionId": self.extension_id,
            "supportDirectory": self.support_directory,
            "assetsDirectory": self.assets_directory,
            "isProduction": self.is_production,
            "platform": self.platform,
        })
    }
}

/// Derives an unpredictable per-process seed without FFI: `std`'s
/// `RandomState` is seeded from OS entropy for every hasher, so
/// hashing fixed data with two fresh builders yields an independent
/// stream. Aimed at compat-session OAuth nonces (the production token
/// exchange in `oauth.rs` keeps its own CSPRNG and vault flow).
fn process_random_seed() -> u64 {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut seed = 0u64;
    for round in 0..4u8 {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u8(0x5A);
        hasher.write_u8(round);
        hasher.write_usize(std::process::id() as usize);
        hasher.write_u64(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0),
        );
        seed ^= hasher.finish();
    }
    seed
}

/// The frontmost application (`getFrontmostApplication`).
///
/// Windows has no Raycast `bundleId`; `name` is the foreground window
/// title and `path` stays empty in v1 (the lab/test value is
/// synthetic). `bundle_id` is an opaque extension-facing token.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrontmostApp {
    /// Foreground window title (or synthetic app name in lab/tests).
    pub name: String,
    /// Opaque bundle token (`arc` in lab/tests).
    pub bundle_id: String,
    /// Executable path (empty where unknown).
    pub path: String,
}

impl FrontmostApp {
    /// The lab/test frontmost app (Arc).
    pub fn synthetic() -> Self {
        Self {
            name: "Arc".to_owned(),
            bundle_id: "arc".to_owned(),
            path: "C:\\Program Files\\Arc\\Arc.exe".to_owned(),
        }
    }

    /// Wire form (`name`, `bundleId`, `path`).
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "bundleId": self.bundle_id,
            "path": self.path,
        })
    }
}

/// Outcome of [`CompatLauncher::launch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaunchOutcome {
    /// Whether a launch was attempted (`false` in dry-run).
    pub launched: bool,
    /// Whether the dry-run gate skipped the OS call.
    pub dry_run: bool,
}

/// `LaunchCommand` backend: an injectable launch closure so tests
/// record instead of launching anything.
///
/// This module deliberately has **no production launch closure**: a
/// closure that really launches would call
/// [`zug_platform::run_system_command`] (already dry-run gated), and
/// that wiring — with the 60 s idle-kill policy — belongs in the
/// `zug-app` host (outside the owned paths), where it can be reviewed
/// as a real side effect. Until then the default launcher fails
/// closed ([`CompatError::NotAvailable`]) and every session in tests
/// or lab injects its own launcher ([`CompatLauncher::recording`]
/// or a test closure).
/// Launch backend type for [`CompatLauncher`].
pub type LaunchFn = dyn Fn(&str, &str) -> CompatResult<()> + Send + Sync;

#[derive(Clone)]
pub struct CompatLauncher {
    launch: Arc<LaunchFn>,
}

impl std::fmt::Debug for CompatLauncher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompatLauncher").finish_non_exhaustive()
    }
}

impl Default for CompatLauncher {
    fn default() -> Self {
        Self::unavailable()
    }
}

impl CompatLauncher {
    /// Fail-closed launcher (yields [`CompatError::NotAvailable`]).
    pub fn unavailable() -> Self {
        Self {
            launch: Arc::new(|command, _args| {
                Err(CompatError::NotAvailable {
                    message: format!(
                        "launch of {command:?} is unavailable until the zug-app host wires it"
                    ),
                })
            }),
        }
    }

    /// Custom launch backend (tests + the future host wiring).
    pub fn custom(launch: impl Fn(&str, &str) -> CompatResult<()> + Send + Sync + 'static) -> Self {
        Self {
            launch: Arc::new(launch),
        }
    }

    /// Test launcher: appends `(command, args)` to `log` and succeeds.
    pub fn recording(log: Arc<Mutex<Vec<(String, String)>>>) -> Self {
        Self {
            launch: Arc::new(move |file, args| {
                log.lock()
                    .expect("launch log mutex poisoned")
                    .push((file.to_owned(), args.to_owned()));
                Ok(())
            }),
        }
    }

    /// Launches `command` with `args`. Empty commands fail; in dry-run
    /// the gate short-circuits before the closure runs.
    pub fn launch(&self, command: &str, args: &str) -> CompatResult<LaunchOutcome> {
        if command.trim().is_empty() {
            return Err(CompatError::invalid_params("command must not be empty"));
        }
        let detail = format!("command={command:?} args={args:?}");
        if zug_platform::skip_if_dry_run("LaunchCommand", detail) {
            return Ok(LaunchOutcome {
                launched: false,
                dry_run: true,
            });
        }
        (self.launch)(command, args).map(|()| LaunchOutcome {
            launched: true,
            dry_run: false,
        })
    }
}

// ---------------------------------------------------------------------------
// Compat session (host state machine)
// ---------------------------------------------------------------------------

/// Handshake state of a compat session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandshakeState {
    /// Waiting for `initialize` (also the post-crash state).
    AwaitingInit,
    /// `initialize` completed; methods may be called.
    Ready,
    /// stdio closed with the peer gone; only `initialize` reopens.
    Crashed,
}

/// Host state for one compat (Node) process.
///
/// [`CompatSession::handle_request`] is the single dispatch entry for
/// every shim method; [`CompatHost`] adds transport (read line →
/// dispatch → write reply). The session knows nothing about stdio,
/// so the whole dispatch table is unit-testable in-process and the
/// transport tests only prove framing/recovery.
pub struct CompatSession {
    manifest: CapabilityManifest,
    state: HandshakeState,
    environment: CompatEnvironment,
    preferences: CompatPreferences,
    clipboard: CompatClipboard,
    local_store: CompatStore,
    cache: CompatStore,
    toasts: CompatToastManager,
    hud: CompatHud,
    frontmost: FrontmostApp,
    launcher: CompatLauncher,
    last_view: Option<ExtensionView>,
    pending_oauth: Option<PendingAuthorization>,
    oauth_rng: DeterministicRandom,
    last_activity_ms: Option<u64>,
    crashes: u32,
    request_count: u64,
}

impl std::fmt::Debug for CompatSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompatSession")
            .field("manifest", &self.manifest)
            .field("state", &self.state)
            .field("environment", &self.environment)
            .field("crashes", &self.crashes)
            .field("request_count", &self.request_count)
            .field(
                "last_view_kind",
                &self.last_view.as_ref().map(ExtensionView::kind),
            )
            .finish_non_exhaustive()
    }
}

impl CompatSession {
    /// Production session (process-seeded deterministic RNG,
    /// fail-closed launcher).
    pub fn new(manifest: CapabilityManifest) -> Self {
        Self::build(
            manifest,
            DeterministicRandom::new(process_random_seed()),
            CompatLauncher::unavailable(),
        )
    }

    /// Session with a deterministic OAuth RNG (tests / recorded runs).
    pub fn with_seed(manifest: CapabilityManifest, seed: u64) -> Self {
        Self::build(
            manifest,
            DeterministicRandom::new(seed),
            CompatLauncher::unavailable(),
        )
    }

    fn build(
        manifest: CapabilityManifest,
        oauth_rng: DeterministicRandom,
        launcher: CompatLauncher,
    ) -> Self {
        let environment = CompatEnvironment::new(manifest.id.clone());
        Self {
            manifest,
            state: HandshakeState::AwaitingInit,
            environment,
            preferences: CompatPreferences::new(),
            clipboard: CompatClipboard::new(),
            local_store: CompatStore::new(StoreKind::LocalStorage),
            cache: CompatStore::new(StoreKind::Cache),
            toasts: CompatToastManager::new(),
            hud: CompatHud::new(),
            frontmost: FrontmostApp::synthetic(),
            launcher,
            last_view: None,
            pending_oauth: None,
            oauth_rng,
            last_activity_ms: None,
            crashes: 0,
            request_count: 0,
        }
    }

    /// Replaces the launch backend (tests inject a recorder).
    pub fn set_launcher(&mut self, launcher: CompatLauncher) {
        self.launcher = launcher;
    }

    /// The capability manifest gating clipboard/shell checks.
    pub fn manifest(&self) -> &CapabilityManifest {
        &self.manifest
    }

    /// Current handshake state.
    pub fn state(&self) -> HandshakeState {
        self.state
    }

    /// How many stdio EOFs (crashes) this session has survived.
    pub fn crashes(&self) -> u32 {
        self.crashes
    }

    /// How many requests this session has dispatched.
    pub fn request_count(&self) -> u64 {
        self.request_count
    }

    /// The last UI view set via `ui.setView`, if any.
    pub fn last_view(&self) -> Option<&ExtensionView> {
        self.last_view.as_ref()
    }

    /// The clipboard service (tests read recorded writes here).
    pub fn clipboard(&self) -> &CompatClipboard {
        &self.clipboard
    }

    /// The `LocalStorage` store.
    pub fn local_store(&self) -> &CompatStore {
        &self.local_store
    }

    /// The `Cache` store.
    pub fn cache(&self) -> &CompatStore {
        &self.cache
    }

    /// Visible toasts.
    pub fn toasts(&self) -> &[Toast] {
        self.toasts.active()
    }

    /// The HUD state.
    pub fn hud(&self) -> &CompatHud {
        &self.hud
    }

    /// The frontmost app (synthetic until a platform refresh lands).
    pub fn frontmost(&self) -> &FrontmostApp {
        &self.frontmost
    }

    /// Replaces the frontmost app (lab seeding / tests).
    pub fn set_frontmost(&mut self, app: FrontmostApp) {
        self.frontmost = app;
    }

    /// Refreshes the frontmost app from the OS foreground window.
    ///
    /// In dry-run the gate short-circuits and nothing changes (lab and
    /// tests keep the synthetic app); outside dry-run the foreground
    /// window title becomes `name` on Windows. Returns whether the
    /// value changed.
    pub fn refresh_frontmost_from_platform(&mut self) -> bool {
        if zug_platform::skip_if_dry_run("GetForegroundWindow", "detail=frontmost") {
            return false;
        }
        #[cfg(windows)]
        {
            let Some(hwnd) = zug_platform::foreground_window() else {
                return false;
            };
            let Some(title) = zug_platform::window_title(hwnd) else {
                return false;
            };
            let title = title.trim().to_owned();
            if title.is_empty() || title == self.frontmost.name {
                return false;
            }
            self.frontmost.name = title;
            true
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    /// Milliseconds since the last dispatched request (`None` before
    /// the first one).
    pub fn idle_ms(&self, now_ms: u64) -> Option<u64> {
        self.last_activity_ms
            .map(|last| now_ms.saturating_sub(last))
    }

    /// Whether the Node process must be killed: 60 s after the last
    /// dispatched request (the tier-2 idle rule).
    pub fn should_kill(&self, now_ms: u64) -> bool {
        self.idle_ms(now_ms)
            .is_some_and(|idle| idle > IDLE_KILL_AFTER_SECS * 1000)
    }

    /// Records that stdio closed (peer crashed or exited) and resets
    /// the handshake + in-memory view. Storage, preferences, and the
    /// clipboard survive — they are the extension's persistent state,
    /// mirroring `supportDirectory` persistence in Raycast.
    pub fn handle_stdio_closed(&mut self) {
        self.state = HandshakeState::Crashed;
        self.crashes += 1;
        self.last_view = None;
        self.pending_oauth = None;
    }

    /// Dispatches one RPC request. `now_ms` is the host-supplied
    /// wall-clock ms (tests advance it explicitly for idle tests).
    pub fn handle_request(
        &mut self,
        method: &str,
        params: &Value,
        now_ms: u64,
    ) -> CompatResult<Value> {
        self.last_activity_ms = Some(now_ms);
        self.request_count += 1;
        if self.state != HandshakeState::Ready && method != "initialize" {
            return Err(CompatError::invalid_request(format!(
                "expected initialize before {method:?}"
            )));
        }
        match method {
            "initialize" => self.handle_initialize(params),
            "ping" => Ok(json!({ "pong": true, "session": "ready" })),
            "shutdown" => Ok(json!({ "shutdown": true })),
            "ui.setView" => self.handle_set_view(params),
            "ui.snapshot" => self.handle_snapshot(),
            "clipboard.read" => Ok(json!({ "text": self.clipboard.read() })),
            "clipboard.write" => self.handle_clipboard_write(params),
            "localStorage.get" => Ok(store_get_result(&self.local_store, params)?),
            "localStorage.set" => store_set(&mut self.local_store, params),
            "localStorage.remove" => Ok(store_remove_result(&mut self.local_store, params)?),
            "localStorage.clear" => Ok(json!({ "cleared": self.local_store.clear() })),
            "cache.get" => Ok(store_get_result(&self.cache, params)?),
            "cache.set" => store_set(&mut self.cache, params),
            "cache.remove" => Ok(store_remove_result(&mut self.cache, params)?),
            "cache.clear" => Ok(json!({ "cleared": self.cache.clear() })),
            "toast.show" => self.handle_toast_show(params, now_ms),
            "toast.dismiss" => self.handle_toast_dismiss(params),
            "hud.show" => self.handle_hud_show(params, now_ms),
            "hud.hide" => {
                self.hud.hide();
                Ok(json!({}))
            }
            "environment.get" => Ok(self.environment.to_json()),
            "preferences.get" => Ok(self.preferences.get_all()),
            "command.launch" => self.handle_launch(params),
            "app.frontmost" => Ok(self.frontmost.to_json()),
            "oauth.begin" => self.handle_oauth_begin(params),
            "oauth.callback" => self.handle_oauth_callback(params),
            other => Err(CompatError::MethodNotFound {
                method: other.to_owned(),
            }),
        }
    }

    /// Handles a notification (fire-and-forget; never errors the session).
    pub fn handle_notification(&mut self, method: &str, params: &Value, now_ms: u64) {
        let _ = params;
        let _ = method;
        self.last_activity_ms = Some(now_ms);
        // `extension.ready` is the only notification in v1; unknown
        // notifications are ignored (JSON-RPC semantic).
    }

    fn handle_initialize(&mut self, params: &Value) -> CompatResult<Value> {
        if self.state == HandshakeState::Ready {
            return Err(CompatError::invalid_request("already initialized"));
        }
        let extension_id = node_str(params, &["extension_id", "extensionId", "id"])
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| CompatError::invalid_params("initialize requires an extension id"))?;
        self.environment = CompatEnvironment::new(extension_id);
        if let Some(Value::Object(prefs)) = params.get("preferences") {
            self.preferences.merge(prefs);
        }
        self.state = HandshakeState::Ready;
        Ok(json!({
            "shim": SHIM_NAME,
            "version": PROTOCOL_VERSION,
            "extensionId": extension_id,
            "capabilities": SHIM_CAPABILITIES,
        }))
    }

    fn handle_set_view(&mut self, params: &Value) -> CompatResult<Value> {
        let node = params.get("view").unwrap_or(params);
        let view = extension_view_from_raycast_json(node)?;
        let json = raycast_json_from_extension_view(&view);
        self.last_view = Some(view.clone());
        Ok(json!({ "kind": view.kind(), "json": json }))
    }

    fn handle_snapshot(&self) -> CompatResult<Value> {
        let Some(view) = &self.last_view else {
            return Err(CompatError::invalid_params(
                "no view set (call ui.setView first)",
            ));
        };
        Ok(json!({ "view": raycast_json_from_extension_view(view) }))
    }

    fn handle_clipboard_write(&mut self, params: &Value) -> CompatResult<Value> {
        if !self.manifest.allows_clipboard() {
            return Err(CompatError::invalid_params(
                "clipboard not declared in capability manifest",
            ));
        }
        let text = node_str(params, &["text", "value"])
            .ok_or_else(|| CompatError::invalid_params("clipboard.write requires a text value"))?;
        self.clipboard.write(text);
        Ok(json!({}))
    }

    fn handle_toast_show(&mut self, params: &Value, now_ms: u64) -> CompatResult<Value> {
        let title = node_str(params, &["title", "label", "name"])
            .ok_or_else(|| CompatError::invalid_params("toast.show requires a title"))?;
        let message = node_str(params, &["message", "body", "text"])
            .unwrap_or("")
            .to_owned();
        let style = node_str(params, &["style", "kind"])
            .map(ToastStyle::from_wire)
            .unwrap_or(ToastStyle::Info);
        let id = self.toasts.show(title, message, style, now_ms);
        Ok(json!({ "id": id }))
    }

    fn handle_toast_dismiss(&mut self, params: &Value) -> CompatResult<Value> {
        let id = node_u64(params, &["id"])
            .ok_or_else(|| CompatError::invalid_params("toast.dismiss requires a numeric id"))?;
        Ok(json!({ "dismissed": self.toasts.dismiss(id) }))
    }

    fn handle_hud_show(&mut self, params: &Value, now_ms: u64) -> CompatResult<Value> {
        let message = node_str(params, &["message", "text", "title"])
            .filter(|m| !m.trim().is_empty())
            .ok_or_else(|| CompatError::invalid_params("hud.show requires a message"))?;
        self.hud.show(message, now_ms);
        Ok(json!({}))
    }

    fn handle_launch(&self, params: &Value) -> CompatResult<Value> {
        if !self.manifest.allows_shell() {
            return Err(CompatError::invalid_params(
                "shell not declared in capability manifest",
            ));
        }
        let command = node_str(params, &["command", "file", "target"])
            .ok_or_else(|| CompatError::invalid_params("command.launch requires a command"))?;
        let args = node_str(params, &["args", "arguments", "parameters"]).unwrap_or("");
        let outcome = self.launcher.launch(command, args)?;
        Ok(json!({ "launched": outcome.launched, "dry_run": outcome.dry_run }))
    }

    fn handle_oauth_begin(&mut self, params: &Value) -> CompatResult<Value> {
        let client_id = node_str(params, &["client_id", "clientId"])
            .ok_or_else(|| CompatError::invalid_params("oauth.begin requires a client_id"))?;
        let authorization_url = node_str(params, &["authorization_url", "authorizationUrl"])
            .ok_or_else(|| {
                CompatError::invalid_params("oauth.begin requires an authorization_url")
            })?;
        let token_url = node_str(params, &["token_url", "tokenUrl"])
            .ok_or_else(|| CompatError::invalid_params("oauth.begin requires a token_url"))?;
        let extension_id = node_str(params, &["extension_id", "extensionId", "id"])
            .unwrap_or_else(|| self.environment.extension_id())
            .to_owned();
        let scopes = node_str_array(params, &["scopes", "scope"]);
        let config = OAuthConfig::new(extension_id, client_id, authorization_url, token_url)
            .map_err(|err| CompatError::invalid_params(err.to_string()))?
            .with_scopes(scopes);
        let redirect_uri = node_str(params, &["redirect_uri", "redirectUri"])
            .unwrap_or("zug://oauth/callback")
            .to_owned();
        let pending = PendingAuthorization::begin(&mut self.oauth_rng, redirect_uri);
        let url = config.authorization_url(&pending);
        let challenge = pending.challenge.clone();
        let redirect_uri = pending.redirect_uri.clone();
        self.pending_oauth = Some(pending);
        Ok(json!({ "url": url, "challenge": challenge, "redirect_uri": redirect_uri }))
    }

    fn handle_oauth_callback(&mut self, params: &Value) -> CompatResult<Value> {
        let callback = node_str(params, &["callback", "url", "input"]).ok_or_else(|| {
            CompatError::invalid_params("oauth.callback requires a callback url or query")
        })?;
        let Some(pending) = self.pending_oauth.take() else {
            return Err(CompatError::invalid_request(
                "no pending oauth flow (call oauth.begin first)",
            ));
        };
        let parsed = parse_callback_query(callback);
        if let Some(error) = parsed.error.as_deref() {
            let description = parsed.error_description.as_deref().unwrap_or("");
            return Err(CompatError::invalid_params(format!(
                "oauth provider error {error:?}: {description}"
            )));
        }
        let state_ok = parsed
            .state
            .as_deref()
            .is_some_and(|state| validate_state(&pending.state, state));
        if !state_ok {
            return Err(CompatError::invalid_params("oauth state mismatch"));
        }
        let Some(code) = parsed.code else {
            return Err(CompatError::invalid_params(
                "oauth callback carried no code",
            ));
        };
        Ok(json!({ "ok": true, "code_len": code.len() }))
    }
}

fn store_set(store: &mut CompatStore, params: &Value) -> CompatResult<Value> {
    let key = store_key(params)?;
    let value = node_str(params, &["value"])
        .ok_or_else(|| CompatError::invalid_params("store set requires a string value"))?;
    store.set(key, value);
    Ok(json!({}))
}

fn store_key(params: &Value) -> CompatResult<&str> {
    node_str(params, &["key", "name", "id"])
        .filter(|key| !key.is_empty())
        .ok_or_else(|| CompatError::invalid_params("store operation requires a non-empty key"))
}

fn store_get_result(store: &CompatStore, params: &Value) -> CompatResult<Value> {
    let key = store_key(params)?;
    let value = store.get(key).map_or(Value::Null, |v| json!(v));
    Ok(json!({ "value": value }))
}

fn store_remove_result(store: &mut CompatStore, params: &Value) -> CompatResult<Value> {
    let key = store_key(params)?;
    Ok(json!({ "removed": store.remove(key) }))
}

// ---------------------------------------------------------------------------
// Transport: in-memory pipe pair (lab + tests)
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct PipeShared {
    inner: Mutex<PipeInner>,
    cvar: Condvar,
}

#[derive(Debug)]
struct PipeInner {
    buf: VecDeque<u8>,
    closed: bool,
}

/// One end of an in-memory byte pipe. Cloneable (handle sharing): a
/// `BufReader` clone plus a writer clone model one peer.
///
/// Reads block until bytes arrive or the peer closes (EOF). Line
/// readers are offered both blocking and deadline-bound forms; the
/// deadline form returns `Ok(None)` on timeout and `Err` on EOF.
#[derive(Clone, Debug)]
pub struct PipeEndpoint {
    rx: Arc<PipeShared>,
    tx: Arc<PipeShared>,
}

impl PipeEndpoint {
    /// Reads one line (blocking). `Ok(None)` means EOF (peer closed).
    pub fn read_line_blocking(&self) -> io::Result<Option<String>> {
        let mut guard = self.rx.inner.lock().expect("pipe mutex poisoned");
        loop {
            if let Some(line) = take_line(&mut guard.buf) {
                return Ok(Some(line));
            }
            if guard.closed && guard.buf.is_empty() {
                return Ok(None);
            }
            guard = self.rx.cvar.wait(guard).expect("pipe condvar poisoned");
        }
    }

    /// Reads one line within `timeout`. `Ok(None)` means the deadline
    /// passed with no line; an error means EOF (peer closed mid-wait).
    pub fn read_line_timeout(&self, timeout: Duration) -> io::Result<Option<String>> {
        let deadline = std::time::Instant::now() + timeout;
        let mut guard = self.rx.inner.lock().expect("pipe mutex poisoned");
        loop {
            if let Some(line) = take_line(&mut guard.buf) {
                return Ok(Some(line));
            }
            if guard.closed && guard.buf.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "peer closed the pipe",
                ));
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            let (next, _) = self
                .rx
                .cvar
                .wait_timeout(guard, deadline - now)
                .expect("pipe condvar poisoned");
            guard = next;
        }
    }
}

fn take_line(buf: &mut VecDeque<u8>) -> Option<String> {
    let newline = buf.iter().position(|byte| *byte == b'\n')?;
    let mut line: Vec<u8> = (0..newline)
        .map(|_| buf.pop_front().expect("line bound"))
        .collect();
    buf.pop_front();
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Some(String::from_utf8_lossy(&line).into_owned())
}

impl Read for PipeEndpoint {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let mut guard = self.rx.inner.lock().expect("pipe mutex poisoned");
        loop {
            if !guard.buf.is_empty() {
                let count = out.len().min(guard.buf.len());
                for slot in out.iter_mut().take(count) {
                    *slot = guard.buf.pop_front().expect("read bound");
                }
                return Ok(count);
            }
            if guard.closed {
                return Ok(0);
            }
            guard = self.rx.cvar.wait(guard).expect("pipe condvar poisoned");
        }
    }
}

impl Write for PipeEndpoint {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut guard = self.tx.inner.lock().expect("pipe mutex poisoned");
        if guard.closed {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "peer closed the pipe",
            ));
        }
        if guard.buf.len() + bytes.len() > MAX_PIPE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "pipe buffer full",
            ));
        }
        guard.buf.extend(bytes.iter().copied());
        self.tx.cvar.notify_all();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for PipeEndpoint {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.tx.inner.lock() {
            guard.closed = true;
        }
        self.tx.cvar.notify_all();
    }
}

/// Creates a connected pipe pair: `(client_end, host_end)`.
pub fn memory_pipe_pair() -> (PipeEndpoint, PipeEndpoint) {
    let a_to_b = Arc::new(PipeShared {
        inner: Mutex::new(PipeInner {
            buf: VecDeque::new(),
            closed: false,
        }),
        cvar: Condvar::new(),
    });
    let b_to_a = Arc::new(PipeShared {
        inner: Mutex::new(PipeInner {
            buf: VecDeque::new(),
            closed: false,
        }),
        cvar: Condvar::new(),
    });
    (
        PipeEndpoint {
            rx: Arc::clone(&b_to_a),
            tx: Arc::clone(&a_to_b),
        },
        PipeEndpoint {
            rx: Arc::clone(&a_to_b),
            tx: Arc::clone(&b_to_a),
        },
    )
}

// ---------------------------------------------------------------------------
// Host transport (real stdio or pipe)
// ---------------------------------------------------------------------------

/// Host side of the compat wire: reads NDJSON request lines, dispatches
/// into the [`CompatSession`], writes NDJSON reply lines.
///
/// Generic over the line source so the same host runs over real
/// `ChildStdout` (blocking [`BufRead`]) and over [`PipeEndpoint`]
/// clones. `now_ms` is the host-supplied clock (tests advance it).
#[derive(Debug)]
pub struct CompatHost<R, W> {
    reader: R,
    writer: W,
    session: CompatSession,
    now_ms: u64,
}

impl<R, W> CompatHost<R, W>
where
    R: BufRead,
    W: Write,
{
    /// Builds a host over `reader`/`writer` for `session` (clock at 0).
    pub fn new(reader: R, writer: W, session: CompatSession) -> Self {
        Self {
            reader,
            writer,
            session,
            now_ms: 0,
        }
    }

    /// Advances the host clock (idle-kill + toast timestamps).
    pub fn advance_clock(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
    }

    /// The session (observability for tests/lab).
    pub fn session(&self) -> &CompatSession {
        &self.session
    }

    /// The session, mutable (seeding for tests/lab).
    pub fn session_mut(&mut self) -> &mut CompatSession {
        &mut self.session
    }

    /// Recovers the session (after `serve` returns). Useful for
    /// crash-recovery tests that re-handshake the same session.
    pub fn into_session(self) -> CompatSession {
        self.session
    }

    /// Reads and dispatches exactly one wire message.
    ///
    /// Returns `Ok(true)` when a message was handled (including a
    /// malformed line, which is answered with a parse-error reply so
    /// the session survives garbage), `Ok(false)` on clean EOF (peer
    /// closed its writer), and `Err(Crashed)` on transport failure.
    pub fn pump_once(&mut self) -> CompatResult<bool> {
        let mut line = String::new();
        let read = self
            .reader
            .read_line(&mut line)
            .map_err(|err| CompatError::Crashed {
                reason: format!("read failed: {err}"),
            })?;
        if read == 0 {
            return Ok(false);
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.trim().is_empty() {
            return Ok(true);
        }
        match decode_message(line) {
            Err(err) => {
                self.write_line(&encode_error(None, &err))?;
                Ok(true)
            }
            Ok(TransportMessage::Request(request)) => {
                let reply =
                    self.session
                        .handle_request(&request.method, &request.params, self.now_ms);
                match reply {
                    Ok(result) => self.write_line(&encode_success(request.id, &result))?,
                    Err(err) => self.write_line(&encode_error(Some(request.id), &err))?,
                }
                Ok(true)
            }
            Ok(TransportMessage::Notification(notification)) => {
                self.session.handle_notification(
                    &notification.method,
                    &notification.params,
                    self.now_ms,
                );
                Ok(true)
            }
            Ok(TransportMessage::Response(_)) => Ok(true),
        }
    }

    /// Serves until EOF, records the crash, and hands `self` back with
    /// the handled-request count. EOF is the normal shutdown path
    /// (`shutdown` + stdio close); [`CompatSession::handle_stdio_closed`]
    /// is applied so a post-crash handshake reset is observable.
    pub fn serve(mut self) -> (u64, Self) {
        let mut handled = 0u64;
        loop {
            match self.pump_once() {
                Ok(false) => break,
                Ok(true) => handled += 1,
                Err(_) => break,
            }
        }
        self.session.handle_stdio_closed();
        (handled, self)
    }

    fn write_line(&mut self, line: &str) -> CompatResult<()> {
        self.writer
            .write_all(line.as_bytes())
            .and_then(|()| self.writer.write_all(b"\n"))
            .and_then(|()| self.writer.flush())
            .map_err(|err| CompatError::Crashed {
                reason: format!("write failed: {err}"),
            })
    }
}

// ---------------------------------------------------------------------------
// Client transport (pipe; lab + tests)
// ---------------------------------------------------------------------------

fn response_result(response: RpcResponse) -> CompatResult<Value> {
    response.result
}

/// Client side of the compat wire over an in-memory [`PipeEndpoint`].
///
/// [`PipeClient::call`] is the blocking round-trip; [`PipeClient::call_timeout`]
/// bounds each call by a deadline (late responses are queued as
/// orphans and skipped on later calls). Notifications are queued in
/// arrival order and never block calls.
#[derive(Debug)]
pub struct PipeClient {
    endpoint: PipeEndpoint,
    next_id: u64,
    notifications: Vec<RpcNotification>,
    orphans: Vec<RpcResponse>,
}

impl PipeClient {
    /// Builds a client on one end of [`memory_pipe_pair`].
    pub fn new(endpoint: PipeEndpoint) -> Self {
        Self {
            endpoint,
            next_id: 1,
            notifications: Vec::new(),
            orphans: Vec::new(),
        }
    }

    /// Queued notifications, oldest first.
    pub fn notifications(&self) -> &[RpcNotification] {
        &self.notifications
    }

    /// Orphaned responses (late or id-less replies that no call matched).
    pub fn orphans(&self) -> &[RpcResponse] {
        &self.orphans
    }

    /// Queues one request line on the wire; returns its id. The
    /// matching response is read by [`PipeClient::call`] or manually
    /// via [`PipeClient::read_next`].
    pub fn send_request(&mut self, method: &str, params: &Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let line = encode_request(id, method, params);
        self.endpoint
            .write_all(line.as_bytes())
            .and_then(|()| self.endpoint.write_all(b"\n"))
            .expect("pipe write cannot fail in tests");
        let _ = self.endpoint.flush();
        id
    }

    /// Writes a raw line (malformed-line tests).
    pub fn write_line_raw(&mut self, line: &str) {
        self.endpoint
            .write_all(line.as_bytes())
            .and_then(|()| self.endpoint.write_all(b"\n"))
            .expect("pipe write cannot fail in tests");
        let _ = self.endpoint.flush();
    }

    /// Reads the next wire message (blocking). EOF is
    /// [`CompatError::Crashed`].
    pub fn read_next(&mut self) -> CompatResult<TransportMessage> {
        let Some(line) =
            self.endpoint
                .read_line_blocking()
                .map_err(|err| CompatError::Crashed {
                    reason: format!("read failed: {err}"),
                })?
        else {
            return Err(CompatError::Crashed {
                reason: "stdio closed".to_owned(),
            });
        };
        decode_message(&line)
    }

    /// Blocking round-trip: sends `method`/`params` and waits for its
    /// reply (notifications queue; other-id replies become orphans).
    pub fn call(&mut self, method: &str, params: Value) -> CompatResult<Value> {
        let id = self.send_request(method, &params);
        loop {
            match self.read_next()? {
                TransportMessage::Response(response) if response.id == Some(id) => {
                    return response_result(response)
                }
                TransportMessage::Response(response) => self.orphans.push(response),
                TransportMessage::Notification(notification) => {
                    self.notifications.push(notification)
                }
                TransportMessage::Request(_) => {
                    return Err(CompatError::invalid_request(
                        "unexpected nested request from host",
                    ))
                }
            }
        }
    }

    /// Deadline-bounded round-trip. On timeout the request is *not*
    /// retried; its late reply becomes an orphan on a later call.
    pub fn call_timeout(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> CompatResult<Value> {
        let id = self.send_request(method, &params);
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            let line = self.endpoint.read_line_timeout(remaining);
            let line = match line {
                Ok(Some(line)) => line,
                Ok(None) => {
                    return Err(CompatError::Timeout {
                        method: method.to_owned(),
                        timeout_ms: timeout.as_millis() as u64,
                    })
                }
                Err(_) => {
                    return Err(CompatError::Crashed {
                        reason: format!("stdio closed while awaiting {method}"),
                    })
                }
            };
            match decode_message(&line)? {
                TransportMessage::Response(response) if response.id == Some(id) => {
                    return response_result(response)
                }
                TransportMessage::Response(response) => self.orphans.push(response),
                TransportMessage::Notification(notification) => {
                    self.notifications.push(notification)
                }
                TransportMessage::Request(_) => {
                    return Err(CompatError::invalid_request(
                        "unexpected nested request from host",
                    ))
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// FakeNode (synthetic shim peer for lab + tests)
// ---------------------------------------------------------------------------

/// The host type tests pair with a [`FakeNode`].
pub type PipeHost = CompatHost<std::io::BufReader<PipeEndpoint>, PipeEndpoint>;

/// Builds the standard pipe host over one endpoint.
pub fn pipe_host(endpoint: PipeEndpoint, session: CompatSession) -> PipeHost {
    let reader_end = endpoint.clone();
    CompatHost::new(std::io::BufReader::new(reader_end), endpoint, session)
}

/// The synthetic Node peer tests drive through the pipes.
///
/// `FakeNode` plays the *client* role (the real JS shim in
/// [`RAYCAST_SHIM_JS`] speaks the identical wire contract). Every
/// scripted call pumps the paired host once (`CompatHost::pump_once`)
/// between write and read, so single-threaded tests are fully
/// deterministic — no threads, no sleeps, no Node binary.
#[derive(Debug)]
pub struct FakeNode {
    client: PipeClient,
}

impl FakeNode {
    /// Builds a fake node on one end of a [`memory_pipe_pair`].
    pub fn new(endpoint: PipeEndpoint) -> Self {
        Self {
            client: PipeClient::new(endpoint),
        }
    }

    /// The underlying client (raw line tests).
    pub fn client(&mut self) -> &mut PipeClient {
        &mut self.client
    }

    /// One pumped round-trip against `host`.
    ///
    /// Sends the request, pumps the host exactly once (every shim
    /// method produces exactly one response and no notifications),
    /// then reads until the matching reply arrives.
    pub fn call(
        &mut self,
        host: &mut PipeHost,
        method: &str,
        params: Value,
    ) -> CompatResult<Value> {
        let id = self.client.send_request(method, &params);
        match host.pump_once() {
            Ok(true) => {}
            Ok(false) => {
                return Err(CompatError::Crashed {
                    reason: "host closed stdio".to_owned(),
                })
            }
            Err(err) => return Err(err),
        }
        loop {
            match self.client.read_next()? {
                TransportMessage::Response(response) if response.id == Some(id) => {
                    return response_result(response)
                }
                TransportMessage::Response(response) => self.client.orphans.push(response),
                TransportMessage::Notification(notification) => {
                    self.client.notifications.push(notification)
                }
                TransportMessage::Request(_) => {
                    return Err(CompatError::invalid_request(
                        "unexpected nested request from host",
                    ))
                }
            }
        }
    }

    /// Scripted `initialize` handshake.
    pub fn initialize(&mut self, host: &mut PipeHost, extension_id: &str) -> CompatResult<Value> {
        self.call(host, "initialize", json!({ "extension_id": extension_id }))
    }

    /// Scripted `ui.setView` with a caller-supplied Raycast node.
    pub fn set_view(&mut self, host: &mut PipeHost, view: Value) -> CompatResult<Value> {
        self.call(host, "ui.setView", json!({ "view": view }))
    }

    /// Scripted `ui.snapshot`.
    pub fn snapshot(&mut self, host: &mut PipeHost) -> CompatResult<Value> {
        self.call(host, "ui.snapshot", json!({}))
    }
}

// ---------------------------------------------------------------------------
// Real subprocess spawning (prod gate; never spawns here)
// ---------------------------------------------------------------------------

/// How to spawn the compat Node process (descriptive only; see
/// [`spawn_node_host`]).
#[derive(Clone, Debug)]
pub struct NodeSpawnConfig {
    /// Node program (`node` by default).
    pub node_program: String,
    /// Path to the shim script (defaults to `raycast-shim.js` next to the exe).
    pub shim_script: PathBuf,
}

impl Default for NodeSpawnConfig {
    fn default() -> Self {
        Self {
            node_program: "node".to_owned(),
            shim_script: PathBuf::from("raycast-shim.js"),
        }
    }
}

/// Owned Node process and its RPC session. Dropping it terminates and reaps the child.
pub struct NodeHost {
    child: std::process::Child,
    /// RPC session used by the host driving the pipes.
    pub session: CompatSession,
    last_activity: std::time::Instant,
}

impl std::fmt::Debug for NodeHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeHost")
            .field("child", &self.child)
            .finish_non_exhaustive()
    }
}

impl NodeHost {
    /// Access the child pipes to drive JSON-RPC.
    pub fn child_mut(&mut self) -> &mut std::process::Child {
        &mut self.child
    }
    /// Record activity after processing a request or response.
    pub fn touch(&mut self) {
        self.last_activity = std::time::Instant::now();
    }
    /// Kill and reap an idle child; the owner should call this periodically.
    pub fn reap_if_idle(&mut self) -> std::io::Result<bool> {
        if self.last_activity.elapsed() < std::time::Duration::from_secs(IDLE_KILL_AFTER_SECS) {
            return Ok(false);
        }
        if self.child.try_wait()?.is_none() {
            self.child.kill()?;
            self.child.wait()?;
        }
        Ok(true)
    }
}

impl Drop for NodeHost {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None) | Err(_)) {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

/// Spawn the opted-in shim with piped stdio; dry-run always fails closed.
pub fn spawn_node_host(config: &NodeSpawnConfig, session: CompatSession) -> CompatResult<NodeHost> {
    let detail = format!(
        "program={:?} script={:?}",
        config.node_program,
        config.shim_script.display()
    );
    if zug_platform::skip_if_dry_run("NodeSpawn", detail) {
        return Err(CompatError::NotAvailable {
            message: "node spawn skipped in dry-run".to_owned(),
        });
    }
    if std::env::var(SPAWN_OPT_IN_ENV).as_deref() != Ok("1") {
        return Err(CompatError::NotAvailable {
            message: format!("set {SPAWN_OPT_IN_ENV}=1 to spawn a real node compat process"),
        });
    }
    if !config.shim_script.is_file() {
        return Err(CompatError::NotAvailable {
            message: format!("shim script not found: {:?}", config.shim_script),
        });
    }
    let mut command = std::process::Command::new(&config.node_program);
    command
        .arg(&config.shim_script)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let child = command.spawn().map_err(|error| CompatError::NotAvailable {
        message: format!("node spawn failed: {error}"),
    })?;
    Ok(NodeHost {
        child,
        session,
        last_activity: std::time::Instant::now(),
    })
}

/// Whether `path` exists as a file.
pub fn shim_script_exists(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::manifest::CapabilityManifest;

    fn manifest_with(clipboard: bool, shell: bool) -> CapabilityManifest {
        CapabilityManifest {
            id: "compat-test".to_owned(),
            version: "1.0.0".to_owned(),
            clipboard,
            shell,
            ..CapabilityManifest::default()
        }
    }

    fn session() -> CompatSession {
        CompatSession::with_seed(manifest_with(true, true), 42)
    }

    fn pipe_pair() -> (FakeNode, PipeHost) {
        let (client_end, host_end) = memory_pipe_pair();
        (FakeNode::new(client_end), pipe_host(host_end, session()))
    }

    fn list_node() -> Value {
        json!({
            "component": "List",
            "props": { "searchBarPlaceholder": "Search things…" },
            "children": [
                {
                    "component": "List.Section",
                    "props": { "title": "Commands" },
                    "children": [
                        { "component": "List.Item", "props": {
                            "title": "Toggle HDR",
                            "subtitle": "Command",
                            "keywords": ["hdr"],
                            "accessories": [{ "label": "↵", "kind": "text" }],
                        } },
                        { "type": "List.Item", "title": "Arc", "subtitle": "Application",
                          "accessories": [{ "label": "Copy", "kind": "copy", "value": "arc" }] },
                    ],
                },
                { "type": "List.Item", "title": "Loose item" },
            ],
        })
    }

    // -- handshake -------------------------------------------------

    #[test]
    fn handshake_rejects_calls_before_initialize() {
        let mut sess = session();
        let err = sess
            .handle_request("ping", &json!({}), 0)
            .expect_err("ping before initialize must fail");
        assert!(
            matches!(err, CompatError::InvalidRequest { .. }),
            "got: {err}"
        );

        let value = sess
            .handle_request("initialize", &json!({ "extension_id": "walls" }), 0)
            .expect("initialize");
        assert_eq!(value["version"], json!(PROTOCOL_VERSION));
        assert_eq!(value["shim"], json!(SHIM_NAME));
        assert!(value["capabilities"].as_array().is_some_and(|caps| {
            caps.iter().any(|c| c == "Clipboard") && caps.iter().any(|c| c == "OAuth")
        }));

        let err = sess
            .handle_request("initialize", &json!({ "extension_id": "walls" }), 0)
            .expect_err("double initialize must fail");
        assert!(
            matches!(err, CompatError::InvalidRequest { .. }),
            "got: {err}"
        );

        let err = sess
            .handle_request("nope.method", &json!({}), 0)
            .expect_err("unknown method must fail");
        assert!(
            matches!(err, CompatError::MethodNotFound { .. }),
            "got: {err}"
        );
    }

    #[test]
    fn pipe_handshake_is_multi_step() {
        let (mut node, mut host) = pipe_pair();
        let value = node.initialize(&mut host, "walls").expect("handshake");
        assert_eq!(value["extensionId"], json!("walls"));
        let value = node.call(&mut host, "ping", json!({})).expect("ping");
        assert_eq!(value["pong"], json!(true));
    }

    #[test]
    fn idle_kill_uses_sixty_second_deadline() {
        let mut sess = session();
        sess.handle_request("initialize", &json!({ "extension_id": "x" }), 1_000)
            .expect("init");
        assert!(!sess.should_kill(1_000 + 59_000));
        assert!(sess.should_kill(1_000 + 61_000));
        assert_eq!(sess.idle_ms(1_000 + 5_000), Some(5_000));
    }

    // -- UI mapping ------------------------------------------------

    #[test]
    fn ui_list_maps_react_nodes_and_roundtrips() {
        let (mut node, mut host) = pipe_pair();
        node.initialize(&mut host, "walls").expect("init");
        let set = node.set_view(&mut host, list_node()).expect("setView");
        assert_eq!(set["kind"], json!("list"));
        let snap = node.snapshot(&mut host).expect("snapshot");
        assert_eq!(
            snap["view"], set["json"],
            "snapshot must equal setView echo"
        );
        assert_eq!(snap["view"]["placeholder"], json!("Search things…"));
        let sections = snap["view"]["sections"].as_array().expect("sections");
        assert_eq!(sections.len(), 2);
        let command_items = sections[0]["items"].as_array().expect("items");
        assert_eq!(command_items.len(), 2);
        assert_eq!(command_items[0]["title"], json!("Toggle HDR"));
        assert_eq!(command_items[0]["accessories"][0]["label"], json!("↵"));
        assert_eq!(command_items[1]["accessories"][0]["kind"], json!("copy"));
        assert_eq!(command_items[1]["accessories"][0]["value"], json!("arc"));
        assert_eq!(sections[1]["items"][0]["title"], json!("Loose item"));
        let view = host.session().last_view().expect("stored");
        assert_eq!(view.kind(), "list");
        if let ExtensionView::List(list) = view {
            assert_eq!(list.row_count(), 3);
            let first = list.rows().next().expect("row");
            assert_eq!(first.title, "Toggle HDR");
            assert_eq!(first.keywords, vec!["hdr".to_owned()]);
        } else {
            panic!("expected list view");
        }
    }

    #[test]
    fn ui_all_five_surfaces_map_to_zug_views() {
        let detail = json!({
            "type": "Detail", "title": "PR 42", "markdown": "# PR\n\nBody",
            "metadata": [{ "label": "Status", "value": "Open" }],
        });
        let detail = extension_view_from_raycast_json(&detail).expect("detail");
        match &detail {
            ExtensionView::Detail(d) => {
                assert_eq!(d.metadata[0].label, "Status");
            }
            other => panic!("expected detail, got {}", other.kind()),
        }

        let form = json!({
            "type": "Form", "title": "New Issue", "submitTitle": "Create",
            "fields": [
                { "id": "repo", "label": "Repository", "kind": "text", "required": true },
                { "id": "priority", "label": "Priority", "kind": "dropdown", "options": ["low", "high"] },
                { "id": "breaking", "label": "Breaking", "kind": "checkbox" },
                { "id": "secret", "label": "Secret", "kind": "password" },
            ],
        });
        let form = extension_view_from_raycast_json(&form).expect("form");
        match &form {
            ExtensionView::Form(f) => {
                assert_eq!(f.fields.len(), 4);
                assert_eq!(f.fields[1].kind, FormFieldKind::Dropdown);
                assert_eq!(f.fields[2].kind, FormFieldKind::Checkbox);
                assert_eq!(f.fields[3].kind, FormFieldKind::Password);
                assert_eq!(f.submit_title, "Create");
            }
            other => panic!("expected form, got {}", other.kind()),
        }

        let panel = json!({
            "component": "ActionPanel", "props": { "title": "Actions" },
            "children": [
                { "component": "ActionPanel.Action", "props": { "title": "Open", "shortcut": "Ctrl+O", "isDefault": true } },
                { "type": "Action", "title": "Copy" },
            ],
        });
        let panel = extension_view_from_raycast_json(&panel).expect("panel");
        match &panel {
            ExtensionView::ActionPanel(p) => {
                assert_eq!(p.actions.len(), 2);
                assert!(p.actions[0].is_default);
                assert_eq!(p.actions[0].shortcut, "Ctrl+O");
            }
            other => panic!("expected panel, got {}", other.kind()),
        }

        let grid = json!({
            "type": "Grid", "title": "Images", "columns": 3,
            "items": [{ "title": "a", "subtitle": "0", "icon": "pic", "keywords": ["x"] }],
        });
        let grid = extension_view_from_raycast_json(&grid).expect("grid");
        match &grid {
            ExtensionView::Grid(g) => {
                assert_eq!(g.columns, 3);
                assert_eq!(g.items[0].icon, "pic");
            }
            other => panic!("expected grid, got {}", other.kind()),
        }

        // Round-trip every mapped view through canonical json.
        for view in [detail, form, panel, grid] {
            let canonical = raycast_json_from_extension_view(&view);
            let back = extension_view_from_raycast_json(&canonical).expect("re-parse");
            assert_eq!(view, back);
        }
    }

    #[test]
    fn ui_invalid_shapes_are_rejected() {
        let json = json!({ "type": "Grid", "columns": 0, "items": [] });
        let err = extension_view_from_raycast_json(&json).expect_err("0 columns");
        assert!(
            matches!(err, CompatError::InvalidParams { .. }),
            "got: {err}"
        );

        let json = json!({ "type": "List", "sections": [{ "title": "S", "items": [{ "subtitle": "x" }] }] });
        assert!(extension_view_from_raycast_json(&json).is_err());

        let json = json!({ "type": "Nope", "title": "x" });
        assert!(extension_view_from_raycast_json(&json).is_err());

        let json = json!({ "props": {} });
        assert!(extension_view_from_raycast_json(&json).is_err());
    }

    #[test]
    fn ui_extended_views_roundtrip() {
        let views = vec![
            ExtensionView::SearchList(SearchListView {
                placeholder: "Search…".to_owned(),
                sections: vec![ListSection::new("Results").item(ListItem::new("One"))],
                footer_hint: "↵ Open".to_owned(),
            }),
            ExtensionView::MenuBarExtra(MenuBarExtra {
                title: "Zug".to_owned(),
                tooltip: "Zug".to_owned(),
                items: vec!["Quit".to_owned()],
                default_action: "quit".to_owned(),
            }),
            ExtensionView::Table(TableView {
                columns: vec!["Name".to_owned()],
                rows: vec![vec!["a.txt".to_owned()]],
            }),
            ExtensionView::Chart(ChartView {
                kind: ChartKind::Bar,
                title: "Load".to_owned(),
                data: vec![1.0, 2.0],
            }),
            ExtensionView::Kanban(KanbanLite {
                title: "Board".to_owned(),
                columns: vec![KanbanColumn {
                    name: "To Do".to_owned(),
                    cards: vec!["a".to_owned()],
                }],
            }),
        ];
        for view in views {
            let canonical = raycast_json_from_extension_view(&view);
            let back = extension_view_from_raycast_json(&canonical).expect("re-parse");
            assert_eq!(view, back);
        }
    }

    #[test]
    fn ui_snapshot_before_set_view_fails() {
        let (mut node, mut host) = pipe_pair();
        node.initialize(&mut host, "walls").expect("init");
        let err = node.snapshot(&mut host).expect_err("no view yet");
        assert!(err.to_string().contains("no view set"), "got: {err}");
    }

    // -- host services over RPC ------------------------------------

    #[test]
    fn toast_clipboard_storage_rpc_over_pipes() {
        let (mut node, mut host) = pipe_pair();
        node.initialize(&mut host, "walls").expect("init");

        let toast = node
            .call(
                &mut host,
                "toast.show",
                json!({ "title": "Done", "style": "success" }),
            )
            .expect("toast");
        assert_eq!(toast["id"], json!(1));
        assert_eq!(host.session().toasts().len(), 1);
        let dismissed = node
            .call(&mut host, "toast.dismiss", json!({ "id": 1 }))
            .expect("dismiss");
        assert_eq!(dismissed["dismissed"], json!(true));
        assert!(host.session().toasts().is_empty());

        node.call(&mut host, "clipboard.write", json!({ "text": "hello" }))
            .expect("clip write");
        let read = node
            .call(&mut host, "clipboard.read", json!({}))
            .expect("clip read");
        assert_eq!(read["text"], json!("hello"));
        assert_eq!(host.session().clipboard().read(), "hello");

        node.call(
            &mut host,
            "localStorage.set",
            json!({ "key": "k", "value": "v" }),
        )
        .expect("ls set");
        let got = node
            .call(&mut host, "localStorage.get", json!({ "key": "k" }))
            .expect("ls get");
        assert_eq!(got["value"], json!("v"));
        let missing = node
            .call(&mut host, "localStorage.get", json!({ "key": "absent" }))
            .expect("ls miss");
        assert_eq!(missing["value"], Value::Null);
        node.call(&mut host, "localStorage.remove", json!({ "key": "k" }))
            .expect("ls remove");
        assert!(host.session().local_store().is_empty());

        node.call(&mut host, "cache.set", json!({ "key": "c", "value": "1" }))
            .expect("cache set");
        let got = node
            .call(&mut host, "cache.get", json!({ "key": "c" }))
            .expect("cache get");
        assert_eq!(got["value"], json!("1"));
        assert_eq!(host.session().cache().len(), 1);
    }

    #[test]
    fn clipboard_is_denied_without_manifest_capability() {
        let (client_end, host_end) = memory_pipe_pair();
        let mut node = FakeNode::new(client_end);
        let mut host = pipe_host(
            host_end,
            CompatSession::with_seed(manifest_with(false, false), 7),
        );
        node.initialize(&mut host, "walls").expect("init");
        let err = node
            .call(&mut host, "clipboard.write", json!({ "text": "x" }))
            .expect_err("clipboard must be gated");
        assert!(err.to_string().contains("clipboard"), "got: {err}");
        let err = node
            .call(
                &mut host,
                "command.launch",
                json!({ "command": "calc.exe" }),
            )
            .expect_err("shell must be gated");
        assert!(err.to_string().contains("shell"), "got: {err}");
    }

    #[test]
    fn environment_and_preferences_roundtrip() {
        let (client_end, host_end) = memory_pipe_pair();
        let mut node = FakeNode::new(client_end);
        let mut host = pipe_host(host_end, session());
        let init = node
            .call(
                &mut host,
                "initialize",
                json!({
                    "extension_id": "walls",
                    "preferences": { "theme": "dark", "limit": 5 },
                }),
            )
            .expect("init");
        assert_eq!(init["extensionId"], json!("walls"));
        let env = node
            .call(&mut host, "environment.get", json!({}))
            .expect("env");
        assert_eq!(env["extensionId"], json!("walls"));
        assert_eq!(env["platform"], json!("win32"));
        assert_eq!(env["isProduction"], json!(true));
        let prefs = node
            .call(&mut host, "preferences.get", json!({}))
            .expect("prefs");
        assert_eq!(prefs["theme"], json!("dark"));
        assert_eq!(prefs["limit"], json!(5));
    }

    #[test]
    fn hud_and_frontmost_rpc() {
        let (client_end, host_end) = memory_pipe_pair();
        let mut node = FakeNode::new(client_end);
        let mut host = pipe_host(host_end, session());
        node.initialize(&mut host, "walls").expect("init");
        node.call(&mut host, "hud.show", json!({ "message": "Copied!" }))
            .expect("hud");
        assert!(host.session().hud().is_visible());
        node.call(&mut host, "hud.hide", json!({}))
            .expect("hud hide");
        assert!(!host.session().hud().is_visible());

        let app = node
            .call(&mut host, "app.frontmost", json!({}))
            .expect("frontmost");
        assert_eq!(app["name"], json!("Arc"));
        assert_eq!(app["bundleId"], json!("arc"));
        // Platform refresh must be safe in any dry-run state (never panics).
        let _ = host.session_mut().refresh_frontmost_from_platform();
    }

    #[test]
    fn launch_command_uses_injected_launcher() {
        let (client_end, host_end) = memory_pipe_pair();
        let mut node = FakeNode::new(client_end);
        let log: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let mut sess = CompatSession::with_seed(manifest_with(true, true), 3);
        sess.set_launcher(CompatLauncher::recording(Arc::clone(&log)));
        let mut host = pipe_host(host_end, sess);
        node.initialize(&mut host, "walls").expect("init");
        let outcome = node
            .call(
                &mut host,
                "command.launch",
                json!({ "command": "notepad.exe", "args": "" }),
            )
            .expect("launch");
        if zug_platform::dry_run_enabled() {
            assert_eq!(outcome["launched"], json!(false));
            assert!(
                log.lock().expect("log").is_empty(),
                "dry-run must not launch"
            );
        } else {
            assert_eq!(outcome["launched"], json!(true));
            assert_eq!(
                log.lock().expect("log").clone(),
                vec![("notepad.exe".to_owned(), String::new())]
            );
        }
        let err = node
            .call(&mut host, "command.launch", json!({ "command": "  " }))
            .expect_err("empty command");
        assert!(
            matches!(err, CompatError::InvalidParams { .. }),
            "got: {err}"
        );
    }

    // -- OAuth ------------------------------------------------------

    #[test]
    fn oauth_begin_callback_roundtrip() {
        let (client_end, host_end) = memory_pipe_pair();
        let mut node = FakeNode::new(client_end);
        let mut host = pipe_host(
            host_end,
            CompatSession::with_seed(manifest_with(true, true), 99),
        );
        node.initialize(&mut host, "walls").expect("init");
        let begin = node
            .call(
                &mut host,
                "oauth.begin",
                json!({
                    "client_id": "cid", "authorization_url": "https://api.example.com/auth",
                    "token_url": "https://api.example.com/token", "scopes": ["read"],
                    "redirect_uri": "http://127.0.0.1:4242/callback",
                }),
            )
            .expect("begin");
        let url = begin["url"].as_str().expect("url");
        assert!(url.contains("code_challenge_method=S256"), "got: {url}");
        assert!(url.contains("redirect_uri="), "got: {url}");
        assert!(!begin["challenge"].as_str().expect("c").is_empty());
        // Callback: reuse the state carried in the URL.
        let state = url
            .split("state=")
            .nth(1)
            .and_then(|rest| rest.split('&').next())
            .expect("state in url");
        let callback = format!("http://127.0.0.1:4242/callback?code=auth-code&state={state}");
        let done = node
            .call(&mut host, "oauth.callback", json!({ "callback": callback }))
            .expect("callback");
        assert_eq!(done["ok"], json!(true));
        assert_eq!(done["code_len"], json!(9));
        // Second callback without a pending flow fails closed.
        let err = node
            .call(&mut host, "oauth.callback", json!({ "callback": callback }))
            .expect_err("no pending flow");
        assert!(
            matches!(err, CompatError::InvalidRequest { .. }),
            "got: {err}"
        );
    }

    #[test]
    fn oauth_callback_rejects_bad_state_and_errors() {
        let mut sess = CompatSession::with_seed(manifest_with(true, true), 5);
        sess.handle_request("initialize", &json!({ "extension_id": "walls" }), 0)
            .expect("init");
        sess.handle_request(
            "oauth.begin",
            &json!({
                "client_id": "cid", "authorization_url": "https://a.example.com/auth",
                "token_url": "https://a.example.com/token",
            }),
            0,
        )
        .expect("begin");
        let err = sess
            .handle_request(
                "oauth.callback",
                &json!({ "callback": "?code=x&state=wrong-state" }),
                0,
            )
            .expect_err("bad state");
        assert!(err.to_string().contains("state"), "got: {err}");

        sess.handle_request(
            "oauth.begin",
            &json!({
                "client_id": "cid", "authorization_url": "https://a.example.com/auth",
                "token_url": "https://a.example.com/token",
            }),
            0,
        )
        .expect("begin again");
        let err = sess
            .handle_request(
                "oauth.callback",
                &json!({ "callback": "?error=access_denied&error_description=No" }),
                0,
            )
            .expect_err("provider error");
        assert!(err.to_string().contains("access_denied"), "got: {err}");
    }

    #[test]
    fn oauth_begin_is_reproducible_with_seed() {
        let params = json!({
            "client_id": "cid", "authorization_url": "https://a.example.com/auth",
            "token_url": "https://a.example.com/token",
        });
        let mut a = CompatSession::with_seed(manifest_with(true, true), 123);
        let mut b = CompatSession::with_seed(manifest_with(true, true), 123);
        for sess in [&mut a, &mut b] {
            sess.handle_request("initialize", &json!({ "extension_id": "walls" }), 0)
                .expect("init");
        }
        let url_a = a.handle_request("oauth.begin", &params, 0).expect("begin");
        let url_b = b.handle_request("oauth.begin", &params, 0).expect("begin");
        assert_eq!(url_a, url_b);
    }

    // -- framing, error, timeout, crash ----------------------------

    #[test]
    fn rpc_encode_decode_roundtrips() {
        let line = encode_request(7, "ping", &json!({ "a": 1 }));
        match decode_message(&line).expect("decode") {
            TransportMessage::Request(request) => {
                assert_eq!(request.id, 7);
                assert_eq!(request.method, "ping");
            }
            other => panic!("expected request, got {other:?}"),
        }
        let line = encode_success(7, &json!({ "ok": true }));
        match decode_message(&line).expect("decode") {
            TransportMessage::Response(response) => {
                assert_eq!(response.id, Some(7));
                assert_eq!(response.result.expect("ok"), json!({ "ok": true }));
            }
            other => panic!("expected response, got {other:?}"),
        }
        let line = encode_notification("extension.ready", &json!({}));
        assert!(matches!(
            decode_message(&line).expect("decode"),
            TransportMessage::Notification(_)
        ));
        let err = CompatError::MethodNotFound {
            method: "nope".to_owned(),
        };
        let line = encode_error(None, &err);
        assert!(line.contains("\"id\":null"), "got: {line}");
        match decode_message(&line).expect("decode") {
            TransportMessage::Response(response) => {
                assert_eq!(response.id, None);
                let back = response.result.expect_err("err");
                assert_eq!(back.rpc_code(), -32603);
                assert!(back.to_string().contains("nope"), "got: {back}");
            }
            other => panic!("expected response, got {other:?}"),
        }
        let err = decode_message("not json").expect_err("garbage");
        assert!(matches!(err, CompatError::Parse { .. }), "got: {err}");
    }

    #[test]
    fn malformed_line_is_answered_and_session_survives() {
        let (client_end, host_end) = memory_pipe_pair();
        let mut client = PipeClient::new(client_end);
        let mut host = pipe_host(host_end, session());
        client.write_line_raw("not json at all");
        assert!(host.pump_once().expect("pump"));
        match client.read_next().expect("parse-error reply") {
            TransportMessage::Response(response) => {
                assert_eq!(response.id, None);
                let err = response.result.expect_err("err");
                assert_eq!(err.rpc_code(), -32700);
            }
            other => panic!("expected response, got {other:?}"),
        }
        // The session is untouched: handshake + ping still work.
        let id = client.send_request("initialize", &json!({ "extension_id": "walls" }));
        assert!(host.pump_once().expect("pump"));
        match client.read_next().expect("init reply") {
            TransportMessage::Response(response) => {
                assert_eq!(response.id, Some(id));
                assert!(response.result.is_ok());
            }
            other => panic!("expected response, got {other:?}"),
        }
    }

    #[test]
    fn timeout_then_recovery_and_orphan_skip() {
        let (client_end, host_end) = memory_pipe_pair();
        let mut client = PipeClient::new(client_end);
        let mut host = pipe_host(host_end, session());
        let id1 = client.send_request("initialize", &json!({ "extension_id": "walls" }));
        assert!(host.pump_once().expect("pump"));
        let _ = client.read_next().expect("init reply");
        assert_eq!(id1, 1);

        // Ask for ping WITHOUT pumping: the reply exists only after pump.
        let err = client
            .call_timeout("ping", json!({}), Duration::from_millis(80))
            .expect_err("must time out");
        assert!(matches!(err, CompatError::Timeout { .. }), "got: {err}");

        // Late first reply + second reply: the second call must skip the orphan.
        assert!(host.pump_once().expect("pump late ping"));
        let id3 = client.send_request("ping", &json!({}));
        assert!(host.pump_once().expect("pump second ping"));
        let mut found: Option<CompatResult<Value>> = None;
        for _ in 0..4 {
            match client.read_next().expect("reply") {
                TransportMessage::Response(response) if response.id == Some(id3) => {
                    found = Some(response.result);
                    break;
                }
                TransportMessage::Response(response) => client.orphans.push(response),
                other => panic!("unexpected {other:?}"),
            }
        }
        assert!(found.expect("second reply").is_ok());
        assert_eq!(client.orphans().len(), 1, "late reply must be orphaned");
    }

    #[test]
    fn threaded_serve_roundtrip_and_shutdown() {
        let (client_end, host_end) = memory_pipe_pair();
        let mut client = PipeClient::new(client_end);
        let host = pipe_host(host_end, session());
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let (count, host) = host.serve();
            tx.send(count).expect("send count");
            host.into_session()
        });
        let init = client
            .call("initialize", json!({ "extension_id": "walls" }))
            .expect("init");
        assert_eq!(init["extensionId"], json!("walls"));
        let set = client
            .call("ui.setView", json!({ "view": list_node() }))
            .expect("set");
        assert_eq!(set["kind"], json!("list"));
        client.call("shutdown", json!({})).expect("shutdown");
        drop(client);
        let count = rx.recv_timeout(Duration::from_secs(5)).expect("serve ends");
        assert!(count >= 3, "handled {count}");
        let sess = handle.join().expect("thread");
        assert_eq!(sess.crashes(), 1);
    }

    #[test]
    fn crash_resets_handshake_but_keeps_storage() {
        let (client_end, host_end) = memory_pipe_pair();
        let mut client = PipeClient::new(client_end);
        let host = pipe_host(host_end, session());
        let handle = std::thread::spawn(move || host.serve().1.into_session());
        client
            .call("initialize", json!({ "extension_id": "walls" }))
            .expect("init");
        client
            .call("localStorage.set", json!({ "key": "k", "value": "v" }))
            .expect("store");
        client
            .call("ui.setView", json!({ "view": list_node() }))
            .expect("view");
        drop(client);
        let mut sess = handle.join().expect("serve joins");
        assert_eq!(sess.crashes(), 1);
        assert!(sess.last_view().is_none(), "crash clears the view");

        let err = sess
            .handle_request("ping", &json!({}), 0)
            .expect_err("crashed session must re-handshake");
        assert!(
            matches!(err, CompatError::InvalidRequest { .. }),
            "got: {err}"
        );

        sess.handle_request("initialize", &json!({ "extension_id": "walls" }), 0)
            .expect("re-init");
        let got = sess
            .handle_request("localStorage.get", &json!({ "key": "k" }), 0)
            .expect("storage survives");
        assert_eq!(got["value"], json!("v"));
    }

    // -- spawn gate + shim source ----------------------------------

    #[test]
    fn spawn_requires_opt_in_and_never_runs_in_tests() {
        if std::env::var_os(SPAWN_OPT_IN_ENV).is_some() {
            return;
        }
        let err =
            spawn_node_host(&NodeSpawnConfig::default(), session()).expect_err("must not spawn");
        assert!(
            matches!(err, CompatError::NotAvailable { .. }),
            "got: {err}"
        );
        // Even with opt-in shape, a missing script fails before spawning.
        let config = NodeSpawnConfig {
            node_program: "node".to_owned(),
            shim_script: PathBuf::from("definitely-missing-shim-xyz.js"),
        };
        assert!(!shim_script_exists(&config.shim_script));
    }

    #[test]
    fn shim_source_covers_the_api_surface() {
        for token in [
            "initialize",
            "ui.setView",
            "List",
            "Grid",
            "Detail",
            "Form",
            "ActionPanel",
            "Clipboard",
            "LocalStorage",
            "Cache",
            "Toast",
            "showHUD",
            "Environment",
            "getPreferenceValues",
            "getFrontmostApplication",
            "launchCommand",
            "OAuth",
        ] {
            assert!(RAYCAST_SHIM_JS.contains(token), "shim must mention {token}");
        }
        assert_eq!(SHIM_CAPABILITIES.len(), 15);
        assert_eq!(SHIM_CAPABILITIES[0], "List");
    }

    #[test]
    fn pipe_line_readers_handle_partial_writes() {
        let (mut a, b) = memory_pipe_pair();
        a.write_all(b"hel").expect("write");
        a.write_all(b"lo\nworld\n").expect("write");
        assert_eq!(
            b.read_line_blocking().expect("line").as_deref(),
            Some("hello")
        );
        assert_eq!(
            b.read_line_blocking().expect("line").as_deref(),
            Some("world")
        );
    }
}
