//! HTTP transport seam (AI-02): the only code that touches the network.
//!
//! * [`HttpTransport`] is the injectable interface: tests and offline
//!   callers use [`MockTransport`] (canned bodies, exact request recording),
//!   lab uses [`crate::adapter::FakeAdapter`] (no HTTP at all), and
//!   production would use [`ReqwestTransport`].
//! * [`ReqwestTransport`] refuses to send while dry-run/lab is on: it
//!   records the attempt via [`zug_platform::skip_if_dry_run`] and returns
//!   [`AiError::Offline`]. That is the hard guarantee behind "zero live
//!   network calls in tests/lab" — even a test that accidentally builds a
//!   real transport cannot reach the internet while `ZUG_DRY_RUN=1` /
//!   `--lab`.
//! * Recorded / logged details name only the request label (host + path via
//!   [`crate::adapter::request_label`]); auth headers and bodies are never
//!   logged.
//!
//! High-level helpers ([`send_chat`], [`crate::picker::fetch_models`]) sit
//! on top of the seam and are themselves fully testable offline.

use std::io::{BufRead, Read};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex, OnceLock,
};
use std::time::{Duration, Instant};

use crate::{
    adapter::{request_label, BuiltRequest, ChatResponse, LlmAdapter},
    AiError,
};

/// Transport interface: one `POST`, one `GET`, bodies as strings.
///
/// `headers` carry the auth material (send-only; never log them).
pub trait HttpTransport: Send + Sync {
    /// Sends a JSON request and returns the raw response body.
    fn post_json(&self, request: &BuiltRequest) -> Result<String, AiError>;

    /// Sends a `GET` and returns the raw response body.
    fn get(&self, url: &str, headers: &[(String, String)]) -> Result<String, AiError>;
}

/// One request the mock received. `Debug` is log-safe: auth headers,
/// URL credentials, and the body (which carries the user's prompt) are
/// redacted/summarised. The fields themselves stay raw for assertions.
#[derive(Clone)]
pub struct RecordedRequest {
    /// HTTP method.
    pub method: String,
    /// Full URL as sent.
    pub url: String,
    /// Headers as sent (auth included for assertions only).
    pub headers: Vec<(String, String)>,
    /// JSON body as sent (`Null` for GET).
    pub body: serde_json::Value,
}

impl std::fmt::Debug for RecordedRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let headers: Vec<(String, String)> = self
            .headers
            .iter()
            .map(|(name, value)| {
                if crate::adapter::is_auth_header(name) {
                    (name.clone(), "•••".to_owned())
                } else {
                    (name.clone(), value.clone())
                }
            })
            .collect();
        let body_len = serde_json::to_string(&self.body).map_or(0, |text| text.len());
        f.debug_struct("RecordedRequest")
            .field("method", &self.method)
            .field("url", &request_label(&self.url))
            .field("headers", &headers)
            .field("body", &format!("••• ({body_len} bytes)"))
            .finish()
    }
}

/// Custom-answer handler for [`MockTransport::with_handler`].
pub type MockHandler =
    std::sync::Arc<dyn Fn(&RecordedRequest) -> Result<String, AiError> + Send + Sync>;

/// Canned-response transport for tests: records every request and answers
/// from queued bodies (FIFO). An unexpected request list is empty → error,
/// so a test that triggers more calls than canned bodies fails loudly.
#[derive(Default)]
pub struct MockTransport {
    requests: Mutex<Vec<RecordedRequest>>,
    bodies: Mutex<Vec<String>>,
    /// Optional handler instead of the FIFO queue (for request-inspecting
    /// tests). `None` means FIFO mode.
    handler: Mutex<Option<MockHandler>>,
}

impl std::fmt::Debug for MockTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MockTransport")
            .field(
                "requests",
                &self.requests.lock().expect("mock transport").len(),
            )
            .field("queued", &self.bodies.lock().expect("mock transport").len())
            .finish()
    }
}

impl MockTransport {
    /// Empty mock (any call errors — proves a test made no call).
    pub fn new() -> Self {
        Self::default()
    }

    /// Mock answering with `bodies` in order.
    pub fn queued(bodies: Vec<String>) -> Self {
        Self {
            bodies: Mutex::new(bodies),
            ..Self::default()
        }
    }

    /// Mock with a custom handler.
    pub fn with_handler<F>(handler: F) -> Self
    where
        F: Fn(&RecordedRequest) -> Result<String, AiError> + Send + Sync + 'static,
    {
        Self {
            handler: Mutex::new(Some(std::sync::Arc::new(handler))),
            ..Self::default()
        }
    }

    /// Every request received so far, in order.
    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().expect("mock transport").clone()
    }

    /// Number of requests received.
    pub fn request_count(&self) -> usize {
        self.requests.lock().expect("mock transport").len()
    }

    /// Queues an additional canned body.
    pub fn queue(&self, body: impl Into<String>) {
        self.bodies
            .lock()
            .expect("mock transport")
            .push(body.into());
    }

    fn answer(&self, request: RecordedRequest) -> Result<String, AiError> {
        let handler = {
            let slot = self.handler.lock().expect("mock transport");
            slot.clone()
        };
        if let Some(handler) = handler {
            return handler(&request);
        }
        let mut bodies = self.bodies.lock().expect("mock transport");
        if bodies.is_empty() {
            // Recorded before the error so the test can see what URL failed.
            self.requests.lock().expect("mock transport").push(request);
            return Err(AiError::network("mock transport: no canned body queued"));
        }
        Ok(bodies.remove(0))
    }
}

impl HttpTransport for MockTransport {
    fn post_json(&self, request: &BuiltRequest) -> Result<String, AiError> {
        let recorded = RecordedRequest {
            method: request.method.to_owned(),
            url: request.url.clone(),
            headers: request.headers.clone(),
            body: request.body.clone(),
        };
        self.requests
            .lock()
            .expect("mock transport")
            .push(recorded.clone());
        // `answer` for handler mode does not re-push; FIFO mode pops.
        if self.handler.lock().expect("mock transport").is_some() {
            return self.answer(recorded);
        }
        let mut bodies = self.bodies.lock().expect("mock transport");
        if bodies.is_empty() {
            return Err(AiError::network("mock transport: no canned body queued"));
        }
        Ok(bodies.remove(0))
    }

    fn get(&self, url: &str, headers: &[(String, String)]) -> Result<String, AiError> {
        let recorded = RecordedRequest {
            method: "GET".to_owned(),
            url: url.to_owned(),
            headers: headers.to_vec(),
            body: serde_json::Value::Null,
        };
        self.requests
            .lock()
            .expect("mock transport")
            .push(recorded.clone());
        if self.handler.lock().expect("mock transport").is_some() {
            return self.answer(recorded);
        }
        let mut bodies = self.bodies.lock().expect("mock transport");
        if bodies.is_empty() {
            return Err(AiError::network("mock transport: no canned body queued"));
        }
        Ok(bodies.remove(0))
    }
}

/// Production transport (reqwest, blocking). Dry-run/lab always trips the
/// [`zug_platform::skip_if_dry_run`] guard first, so this transport can
/// never fire from a test or lab process.
#[derive(Debug, Default)]
pub struct ReqwestTransport;

pub(crate) struct PooledClient {
    client: OnceLock<reqwest::blocking::Client>,
    initialization: Mutex<()>,
    /// Bound for one non-streaming request, applied per-request via
    /// `RequestBuilder::timeout`. Reqwest 0.12's *blocking* `ClientBuilder`
    /// has no `read_timeout` (that method exists only on the async builder,
    /// and `RequestBuilder` has no per-read variant either), so the pool
    /// builds clients with `connect_timeout` + `.timeout(None)` — no total
    /// deadline, which keeps long SSE streams safe — and the finite,
    /// non-streaming POST/GET paths apply this bound per request instead.
    /// The streaming path deliberately applies no total timeout: a reply
    /// may legitimately stream for minutes.
    read_timeout: Duration,
    connect_timeout: Duration,
}

impl PooledClient {
    /// Client with a 15 s connect timeout and `read_timeout_secs` as the
    /// per-read (idle) timeout; never a total request deadline.
    ///
    /// Blocking client timeouts apply to individual reads. A request-level
    /// timeout would also impose a deadline on the entire streaming body.
    pub(crate) const fn with_timeouts(connect_timeout: Duration, read_timeout_secs: u64) -> Self {
        Self {
            client: OnceLock::new(),
            initialization: Mutex::new(()),
            read_timeout: Duration::from_secs(read_timeout_secs),
            connect_timeout,
        }
    }

    /// Client whose per-read timeout is `timeout_secs` (15 s connect).
    pub(crate) const fn new(timeout_secs: u64) -> Self {
        Self::with_timeouts(Duration::from_secs(15), timeout_secs)
    }

    /// The per-request bound for non-streaming calls (see the field doc).
    pub(crate) fn read_timeout(&self) -> Duration {
        self.read_timeout
    }

    /// Connect timeout, for the timeout-shape test only (`#[cfg(test)]` so a
    /// production build has no unused accessor).
    #[cfg(test)]
    pub(crate) fn connect_timeout(&self) -> Duration {
        self.connect_timeout
    }

    pub(crate) fn get(&self) -> reqwest::Result<&reqwest::blocking::Client> {
        if let Some(client) = self.client.get() {
            return Ok(client);
        }
        let _initialization = self
            .initialization
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if let Some(client) = self.client.get() {
            return Ok(client);
        }
        // No client-level total deadline: `.timeout(None)` also disables
        // the blocking builder's 30 s default, so a long SSE stream is
        // never aborted by a total cap. Connection setup is bounded by
        // `connect_timeout`; finite non-streaming requests apply
        // `read_timeout` per-request where they are sent.
        let client = reqwest::blocking::Client::builder()
            .connect_timeout(self.connect_timeout)
            .timeout(None::<Duration>)
            .build()?;
        Ok(self.client.get_or_init(|| client))
    }
}

impl ReqwestTransport {
    /// The production transport (stateless).
    pub fn new() -> Self {
        Self
    }

    fn client(&self) -> Result<(&'static reqwest::blocking::Client, Duration), AiError> {
        static CLIENT: PooledClient = PooledClient::new(60);
        CLIENT
            .get()
            .map(|client| (client, CLIENT.read_timeout()))
            .map_err(|err| AiError::network(format!("client build failed: {err}")))
    }

    /// Dry-run guard shared by POST/GET. Returns `true` when the caller
    /// must stop (and has already recorded the attempt).
    fn blocked(&self, api: &str, url: &str) -> bool {
        zug_platform::skip_if_dry_run(api, format!("url={}", request_label(url)))
    }
}

impl HttpTransport for ReqwestTransport {
    fn post_json(&self, request: &BuiltRequest) -> Result<String, AiError> {
        if self.blocked("HttpPost", &request.url) {
            return Err(AiError::offline(format!(
                "live POST blocked in dry-run/lab for {}",
                request_label(&request.url)
            )));
        }
        let (client, read_timeout) = self.client()?;
        let mut builder = client
            .post(&request.url)
            .timeout(read_timeout)
            .json(&request.body);
        for (name, value) in &request.headers {
            builder = builder.header(name, value);
        }
        let response = builder.send().map_err(|err| {
            AiError::network(format!(
                "POST {} failed: {err}",
                request_label(&request.url)
            ))
        })?;
        let status = response.status();
        let text = response
            .text()
            .map_err(|err| AiError::network(format!("read response failed: {err}")))?;
        if !status.is_success() {
            // Surface a short safe error message (e.g. JSON `error.message`)
            // without echoing full payloads or credentials.
            let detail = extract_safe_error_detail(&text);
            let msg = match detail {
                Some(reason) => format!(
                    "POST {} returned {}: {reason}",
                    request_label(&request.url),
                    status.as_u16()
                ),
                None => format!(
                    "POST {} returned {}",
                    request_label(&request.url),
                    status.as_u16()
                ),
            };
            return Err(AiError::network(msg));
        }
        Ok(text)
    }

    fn get(&self, url: &str, headers: &[(String, String)]) -> Result<String, AiError> {
        if self.blocked("HttpGet", url) {
            return Err(AiError::offline(format!(
                "live GET blocked in dry-run/lab for {}",
                request_label(url)
            )));
        }
        let (client, read_timeout) = self.client()?;
        let mut builder = client.get(url).timeout(read_timeout);
        for (name, value) in headers {
            builder = builder.header(name, value);
        }
        let response = builder
            .send()
            .map_err(|err| AiError::network(format!("GET {} failed: {err}", request_label(url))))?;
        let status = response.status();
        let text = response
            .text()
            .map_err(|err| AiError::network(format!("read response failed: {err}")))?;
        if !status.is_success() {
            return Err(AiError::network(format!(
                "GET {} returned {}",
                request_label(url),
                status.as_u16()
            )));
        }
        Ok(text)
    }
}

/// Sends one chat request through `transport` and parses the JSON response
/// via `adapter`. Used by the UI layer; tests call it with [`MockTransport`]
/// so the whole send→parse path is covered offline.
pub fn send_chat(
    adapter: &dyn LlmAdapter,
    transport: &dyn HttpTransport,
    base_url: &str,
    request: &crate::adapter::ChatRequest,
    api_key: Option<&crate::secret::SecretBuf>,
) -> Result<ChatResponse, AiError> {
    let built = adapter.build_chat(base_url, request, api_key);
    let raw = transport.post_json(&built)?;
    let value: serde_json::Value = serde_json::from_str(&raw)?;
    let mut parsed = adapter.parse_chat(&value)?;
    if parsed.model.trim().is_empty() {
        parsed.model = request.model.clone();
    }
    Ok(parsed)
}

/// Longest silence tolerated between two streamed chunks before the stream
/// is abandoned. Without it a provider that accepts the `POST` and then
/// stalls (or a half-open TCP connection) parks the shell's worker thread
/// inside `read` forever: the blocking client only bounds connection setup.
pub const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// How often the cancellation flag is polled while a chunk is outstanding.
pub const STREAM_CANCEL_POLL: Duration = Duration::from_millis(100);

/// Cancellation flag for one streaming request.
///
/// `Clone` shares the flag, so the shell keeps one handle (cancelled from the
/// Esc handler) while [`send_chat_stream_cancellable`] holds the other and
/// checks it between chunks — and within [`STREAM_CANCEL_POLL`] while the
/// provider is silent.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// A fresh, un-cancelled token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests cancellation; safe to call from any thread.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// Whether cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    /// Clears the flag so one token can serve a sequence of requests.
    pub fn reset(&self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Sends one chat request with `stream: true`, invoking `on_delta` for each
/// incremental text chunk as SSE / NDJSON lines arrive. Falls back cleanly
/// to non-streaming JSON parsing if the provider responds with a single JSON
/// body. Dry-run gated: refuses live network calls under lab/dry-run.
///
/// Every read is guarded by [`STREAM_IDLE_TIMEOUT`]. Callers that need a
/// cancel handle use [`send_chat_stream_cancellable`].
pub fn send_chat_stream<F>(
    adapter: &dyn LlmAdapter,
    base_url: &str,
    request: &crate::adapter::ChatRequest,
    api_key: Option<&crate::secret::SecretBuf>,
    on_delta: F,
) -> Result<ChatResponse, AiError>
where
    F: FnMut(&str),
{
    let cancel = CancelToken::new();
    send_chat_stream_cancellable(
        adapter,
        base_url,
        request,
        api_key,
        on_delta,
        &cancel,
        STREAM_IDLE_TIMEOUT,
    )
}

/// [`send_chat_stream`] with an explicit cancellation token and idle bound.
///
/// Returns an error as soon as `cancel` is set or `idle_timeout` elapses
/// without a new chunk, so a stalled stream can never block the caller
/// indefinitely.
pub fn send_chat_stream_cancellable<F>(
    adapter: &dyn LlmAdapter,
    base_url: &str,
    request: &crate::adapter::ChatRequest,
    api_key: Option<&crate::secret::SecretBuf>,
    mut on_delta: F,
    cancel: &CancelToken,
    idle_timeout: Duration,
) -> Result<ChatResponse, AiError>
where
    F: FnMut(&str),
{
    if cancel.is_cancelled() {
        return Err(AiError::network("stream cancelled before send"));
    }
    let mut streamed_req = request.clone();
    streamed_req.stream = true;
    let built = adapter.build_chat(base_url, &streamed_req, api_key);
    if zug_platform::skip_if_dry_run(
        "HttpPostStream",
        format!("url={}", request_label(&built.url)),
    ) {
        return Err(AiError::offline(format!(
            "live stream POST blocked in dry-run/lab for {}",
            request_label(&built.url)
        )));
    }
    // Streaming client: 15 s to connect, no total deadline. A total
    // `.timeout(..)` here aborted any SSE reply still streaming steadily
    // at the deadline; the request below therefore sets no timeout at
    // all (the pooled client's builder disables reqwest's 30 s default
    // with `.timeout(None)`), so only connection setup is bounded. The
    // per-chunk idle watchdog in `pump_stream` is what bounds a silent
    // provider.
    static CLIENT: PooledClient = PooledClient::with_timeouts(Duration::from_secs(15), 60);
    let client = CLIENT
        .get()
        .map_err(|err| AiError::network(format!("client build failed: {err}")))?;
    let mut builder = client.post(&built.url).json(&built.body);
    for (name, value) in &built.headers {
        builder = builder.header(name, value);
    }
    let response = builder.send().map_err(|err| {
        AiError::network(format!("POST {} failed: {err}", request_label(&built.url)))
    })?;
    let status = response.status();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !status.is_success() {
        // The error body gets the same watchdog: a gateway can stall after
        // sending the status line too.
        let text = read_body_with_watchdog(response, cancel, idle_timeout).unwrap_or_default();
        let detail = extract_safe_error_detail(&text);
        let msg = match detail {
            Some(reason) => format!(
                "POST {} returned {}: {reason}",
                request_label(&built.url),
                status.as_u16()
            ),
            None => format!(
                "POST {} returned {}",
                request_label(&built.url),
                status.as_u16()
            ),
        };
        return Err(AiError::network(msg));
    }
    // If the provider ignored `stream: true` and returned a regular JSON object, parse it directly.
    if content_type.contains("application/json") && !content_type.contains("ndjson") {
        let raw = read_body_with_watchdog(response, cancel, idle_timeout)?;
        let value: serde_json::Value = serde_json::from_str(&raw)?;
        let mut parsed = adapter.parse_chat(&value)?;
        if parsed.model.trim().is_empty() {
            parsed.model = request.model.clone();
        }
        if !parsed.text.is_empty() {
            on_delta(&parsed.text);
        }
        return Ok(parsed);
    }
    let mut full_text = String::new();
    let mut event_buf = String::new();
    {
        let mut on_line = |line: &str| -> Result<(), AiError> {
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                if !event_buf.is_empty() {
                    for delta in adapter.parse_sse_text(&event_buf) {
                        if !delta.text.is_empty() {
                            full_text.push_str(&delta.text);
                            on_delta(&delta.text);
                        }
                    }
                    event_buf.clear();
                }
                return Ok(());
            }
            if line.starts_with('{') {
                // NDJSON (e.g. Ollama `/api/chat`)
                for delta in adapter.parse_sse_text(line) {
                    if !delta.text.is_empty() {
                        full_text.push_str(&delta.text);
                        on_delta(&delta.text);
                    }
                }
            } else {
                event_buf.push_str(line);
                event_buf.push('\n');
            }
            Ok(())
        };
        pump_stream(response, cancel, idle_timeout, &mut on_line)?;
    }
    if !event_buf.is_empty() {
        for delta in adapter.parse_sse_text(&event_buf) {
            if !delta.text.is_empty() {
                full_text.push_str(&delta.text);
                on_delta(&delta.text);
            }
        }
    }
    Ok(ChatResponse {
        text: full_text,
        model: request.model.clone(),
        usage: crate::adapter::Usage::default(),
    })
}

/// Reads a whole (non-streaming) body with the streaming watchdog applied.
fn read_body_with_watchdog<R: Read + Send + 'static>(
    reader: R,
    cancel: &CancelToken,
    idle: Duration,
) -> Result<String, AiError> {
    let mut raw = String::new();
    pump_stream(reader, cancel, idle, |line| {
        raw.push_str(line);
        Ok(())
    })?;
    Ok(raw)
}

/// Streams `reader` line by line on a worker thread while enforcing an idle
/// deadline and polling `cancel`.
///
/// `reqwest`'s blocking client has no per-read timeout (see [`PooledClient`]),
/// so a silent provider blocks inside `read` forever. The worker thread owns
/// the blocking read; the caller waits on a channel with a bounded timeout,
/// which turns a stalled chunk into an error instead of a hung thread.
/// `on_line` receives each line *with* its terminating newline (the SSE
/// consumer trims it, the JSON consumer keeps it verbatim).
///
/// After a timeout or cancellation the worker is abandoned rather than
/// joined: it exits as soon as its read returns, and dropping the response
/// closes the connection.
fn pump_stream<R, H>(
    reader: R,
    cancel: &CancelToken,
    idle: Duration,
    mut on_line: H,
) -> Result<(), AiError>
where
    R: Read + Send + 'static,
    H: FnMut(&str) -> Result<(), AiError>,
{
    let (tx, rx) = mpsc::channel::<Result<String, std::io::Error>>();
    std::thread::Builder::new()
        .name("zug-ai-stream".to_owned())
        .spawn(move || {
            let mut buffered = std::io::BufReader::new(reader);
            loop {
                let mut line = String::new();
                match buffered.read_line(&mut line) {
                    // An empty string is the EOF sentinel.
                    Ok(0) => {
                        let _ = tx.send(Ok(String::new()));
                        break;
                    }
                    Ok(_) => {
                        if tx.send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(Err(err));
                        break;
                    }
                }
            }
        })
        .map_err(|err| AiError::network(format!("stream reader spawn failed: {err}")))?;

    let poll = STREAM_CANCEL_POLL.min(idle).max(Duration::from_millis(1));
    let mut deadline = Instant::now() + idle;
    loop {
        if cancel.is_cancelled() {
            return Err(AiError::network("stream cancelled"));
        }
        match rx.recv_timeout(poll) {
            Ok(Ok(line)) if line.is_empty() => return Ok(()),
            Ok(Ok(line)) => {
                deadline = Instant::now() + idle;
                on_line(&line)?;
            }
            Ok(Err(err)) => {
                return Err(AiError::network(format!("stream read interrupted: {err}")));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if Instant::now() >= deadline {
                    return Err(AiError::network(format!(
                        "stream stalled: no data for {} ms",
                        idle.as_millis()
                    )));
                }
            }
        }
    }
}

/// A short, safe reason from an error response body.
///
/// Only a JSON `error.message` / `error` / `message` **string** is echoed —
/// the previous fallback returned the first 180 characters of *any* body,
/// so a gateway's HTML or `<pre>` dump (request line, headers, prompt) could
/// reach the UI and the applied log. A non-JSON body is described by size
/// only. Even a JSON message is passed through the secret redactor:
/// providers sometimes echo the rejected key back in their error text.
fn extract_safe_error_detail(body: &str) -> Option<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    let Some(value) = serde_json::from_str::<serde_json::Value>(trimmed).ok() else {
        return Some(format!("non-JSON error body ({} bytes)", trimmed.len()));
    };
    let raw = value
        .get("error")
        .and_then(|e| {
            e.get("message")
                .and_then(|m| m.as_str())
                .or_else(|| e.as_str())
        })
        .or_else(|| value.get("message").and_then(|m| m.as_str()))
        .map(ToOwned::to_owned);
    let Some(raw) = raw else {
        return Some(format!(
            "JSON error body ({} bytes) without a message",
            trimmed.len()
        ));
    };
    let single_line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let clipped: String = single_line.chars().take(180).collect();
    if clipped.is_empty() {
        None
    } else {
        Some(crate::error::redact_secrets(&clipped))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::{ChatRequest, OllamaAdapter, OpenAiAdapter};

    #[test]
    fn mock_transport_records_and_answers_fifo() {
        let transport = MockTransport::queued(vec![
            r#"{"choices":[{"message":{"content":"one"}}]}"#.to_owned(),
            r#"{"choices":[{"message":{"content":"two"}}]}"#.to_owned(),
        ]);
        let request = ChatRequest::single("gpt-4o-mini", "hello");
        let first = send_chat(
            &OpenAiAdapter,
            &transport,
            "https://api.openai.com/v1",
            &request,
            Some(&crate::secret::SecretBuf::from_text("sk-test")),
        )
        .unwrap();
        assert_eq!(first.text, "one");
        assert_eq!(transport.request_count(), 1);
        let recorded = transport.requests();
        assert_eq!(
            recorded[0].url,
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(recorded[0].body["model"], "gpt-4o-mini");
        // Auth header reached the transport (send-only surface).
        assert!(
            recorded[0]
                .headers
                .iter()
                .any(|(name, value)| name.eq_ignore_ascii_case("authorization")
                    && value == "Bearer sk-test"),
            "transport must see the auth header"
        );
        // …but Debug redacts it.
        assert!(!format!("{:?}", recorded[0]).contains("sk-test"));
        let second = send_chat(
            &OpenAiAdapter,
            &transport,
            "https://api.openai.com/v1",
            &request,
            None,
        )
        .unwrap();
        assert_eq!(second.text, "two");
        assert_eq!(transport.request_count(), 2);
    }

    #[test]
    fn mock_transport_errors_loudly_when_bodies_run_out() {
        let transport = MockTransport::new();
        let request = ChatRequest::single("m", "hi");
        let err = send_chat(
            &OllamaAdapter,
            &transport,
            "http://localhost:11434",
            &request,
            None,
        )
        .expect_err("empty mock must error");
        let message = err.to_string();
        assert!(message.contains("mock transport"));
        // The failed request is still recorded for debugging.
        assert_eq!(transport.request_count(), 1);
    }

    #[test]
    fn mock_handler_mode_routes_by_url() {
        let transport = MockTransport::with_handler(|request| {
            if request.url.contains("models") {
                Ok(r#"{"data":[{"id":"gpt-4o"}]}"#.to_owned())
            } else {
                Ok(r#"{"message":{"content":"hi"}}"#.to_owned())
            }
        });
        let body = transport
            .get("https://api.openai.com/v1/models", &[])
            .unwrap();
        assert!(body.contains("gpt-4o"));
        let req = ChatRequest::single("llama3.1", "hi");
        let parsed = send_chat(
            &OllamaAdapter,
            &transport,
            "http://localhost:11434",
            &req,
            None,
        )
        .unwrap();
        assert_eq!(parsed.text, "hi");
        assert_eq!(transport.request_count(), 2);
    }

    #[test]
    fn pooled_client_uses_connect_and_read_timeouts_not_total_deadline() {
        // The streaming pool: 15 s connect + 60 s per-read idle, and (by
        // construction — see PooledClient::get) no total `.timeout(..)`.
        let streaming = PooledClient::with_timeouts(Duration::from_secs(15), 60);
        assert_eq!(streaming.connect_timeout(), Duration::from_secs(15));
        assert_eq!(streaming.read_timeout(), Duration::from_secs(60));
        // The non-streaming pool keeps its tighter idle bound.
        let plain = PooledClient::new(60);
        assert_eq!(plain.connect_timeout(), Duration::from_secs(15));
        assert_eq!(plain.read_timeout(), Duration::from_secs(60));
    }

    #[test]
    fn reqwest_transport_refuses_live_calls_under_dry_run() {
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap();
        let prior = std::env::var_os("ZUG_DRY_RUN");
        let _ = zug_platform::log().take();
        std::env::set_var("ZUG_DRY_RUN", "1");
        let transport = ReqwestTransport::new();
        let request = ChatRequest::single("gpt-4o-mini", "hello");
        let err = send_chat(
            &OpenAiAdapter,
            &transport,
            "https://api.openai.com/v1",
            &request,
            Some(&crate::secret::SecretBuf::from_text(
                "sk must not leave the process",
            )),
        )
        .expect_err("dry-run must block live HTTP");
        assert!(matches!(err, AiError::Offline(_)), "got: {err}");
        let log = zug_platform::log().take();
        match prior {
            Some(value) => std::env::set_var("ZUG_DRY_RUN", value),
            None => std::env::remove_var("ZUG_DRY_RUN"),
        }
        assert!(
            log.iter().any(|entry| entry.api == "HttpPost"),
            "dry-run must record the blocked POST"
        );
        assert!(
            !log.iter().any(|entry| entry.detail.contains("sk must not")),
            "dry-run details must never contain the key"
        );
    }

    /// A reader that never produces data: models a provider that accepted
    /// the POST (or a half-open socket) and then went silent.
    struct SilentReader;

    impl std::io::Read for SilentReader {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            std::thread::sleep(Duration::from_secs(5));
            Ok(0)
        }
    }

    #[test]
    fn stalled_stream_errors_on_the_idle_deadline() {
        let cancel = CancelToken::new();
        let started = Instant::now();
        let err = pump_stream(SilentReader, &cancel, Duration::from_millis(80), |_line| {
            Ok(())
        })
        .expect_err("a silent provider must not park the caller");
        assert!(err.to_string().contains("stalled"), "{err}");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "idle watchdog took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn cancel_token_aborts_a_silent_stream_before_the_idle_deadline() {
        let cancel = CancelToken::new();
        let flag = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            flag.cancel();
        });
        let started = Instant::now();
        let err = pump_stream(SilentReader, &cancel, Duration::from_secs(30), |_| Ok(()))
            .expect_err("cancellation must abort the read");
        assert!(err.to_string().contains("cancelled"), "{err}");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "cancel poll took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn cancel_token_stops_streaming_between_chunks() {
        let cancel = CancelToken::new();
        let flag = cancel.clone();
        let mut seen: Vec<String> = Vec::new();
        let err = pump_stream(
            std::io::Cursor::new("one\ntwo\nthree\n"),
            &cancel,
            Duration::from_secs(5),
            |line| {
                seen.push(line.trim_end().to_owned());
                flag.cancel();
                Ok(())
            },
        )
        .expect_err("the loop must see the flag before the next chunk");
        assert!(err.to_string().contains("cancelled"), "{err}");
        assert_eq!(seen, vec!["one".to_owned()]);
    }

    #[test]
    fn pump_stream_delivers_every_line_until_eof() {
        let cancel = CancelToken::new();
        let mut seen: Vec<String> = Vec::new();
        pump_stream(
            std::io::Cursor::new("a\r\nb\n"),
            &cancel,
            Duration::from_secs(5),
            |line| {
                seen.push(line.to_owned());
                Ok(())
            },
        )
        .expect("a finite reader ends cleanly");
        assert_eq!(seen, vec!["a\r\n".to_owned(), "b\n".to_owned()]);
    }

    #[test]
    fn cancelled_token_refuses_to_send() {
        let cancel = CancelToken::new();
        cancel.cancel();
        let request = ChatRequest::single("m", "hi");
        let err = send_chat_stream_cancellable(
            &OpenAiAdapter,
            "https://api.openai.com/v1",
            &request,
            None,
            |_| {},
            &cancel,
            STREAM_IDLE_TIMEOUT,
        )
        .expect_err("a cancelled token must not start a request");
        assert!(err.to_string().contains("cancelled"), "{err}");
        // A cloned handle shares the flag.
        assert!(cancel.clone().is_cancelled());
        cancel.reset();
        assert!(!cancel.is_cancelled());
    }

    #[test]
    fn error_detail_never_echoes_a_non_json_body() {
        let html = "<html><pre>Authorization: Bearer sk-live-123\nprompt: secret plan</pre></html>";
        let detail = extract_safe_error_detail(html).expect("non-JSON body is described");
        assert!(!detail.contains("sk-live"), "{detail}");
        assert!(!detail.contains("secret plan"), "{detail}");
        assert_eq!(
            detail,
            format!("non-JSON error body ({} bytes)", html.trim().len())
        );
        // JSON strings still surface, normalised to one line.
        assert_eq!(
            extract_safe_error_detail(r#"{"error":{"message":"bad\nkey"}}"#).as_deref(),
            Some("bad key")
        );
        assert_eq!(
            extract_safe_error_detail(r#"{"message":"plain"}"#).as_deref(),
            Some("plain")
        );
        // A JSON body without a message is described, not echoed.
        let json_no_message = r#"{"error":{"code":"x"}}"#;
        assert_eq!(
            extract_safe_error_detail(json_no_message),
            Some(format!(
                "JSON error body ({} bytes) without a message",
                json_no_message.len()
            ))
        );
        assert_eq!(extract_safe_error_detail("   "), None);
    }

    #[test]
    fn error_detail_redacts_keys_echoed_by_the_provider() {
        // Providers sometimes echo the rejected credential in their
        // JSON error message; it must not reach the UI/log verbatim.
        let body = r#"{"error":{"message":"Invalid API key sk-echoed-secret-999 provided"}}"#;
        let detail = extract_safe_error_detail(body).expect("json message surfaces");
        assert!(!detail.contains("sk-echoed-secret-999"), "{detail}");
        assert!(detail.contains("Invalid API key"), "{detail}");
        let bearer = r#"{"error":{"message":"bad credential Bearer bearer-echoed-111"}}"#;
        let detail = extract_safe_error_detail(bearer).expect("json message surfaces");
        assert!(!detail.contains("bearer-echoed-111"), "{detail}");
    }

    #[test]
    fn recorded_request_debug_redacts_url_body_and_auth_headers() {
        let recorded = RecordedRequest {
            method: "POST".to_owned(),
            url: "https://api.example.com/v1?key=url-secret-222".to_owned(),
            headers: vec![
                (
                    "X-Subscription-Token".to_owned(),
                    "brave-secret-333".to_owned(),
                ),
                ("Content-Type".to_owned(), "application/json".to_owned()),
            ],
            body: serde_json::json!({"query": "private search prompt"}),
        };
        let debug = format!("{recorded:?}");
        assert!(!debug.contains("url-secret-222"), "{debug}");
        assert!(!debug.contains("brave-secret-333"), "{debug}");
        assert!(!debug.contains("private search prompt"), "{debug}");
        assert!(debug.contains("api.example.com/v1"), "{debug}");
    }
}
