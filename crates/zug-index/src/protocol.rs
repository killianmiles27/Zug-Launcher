//! FILE-01 — zug-indexer named-pipe protocol.
//!
//! The elevated `zug-indexer` service owns the MFT/USN data; the UI
//! talks to it over `\\.\pipe\zug-indexer` (length-prefixed JSON frames,
//! same framing as [`crate::protocol::write_frame`]). The transport
//! here is generic (`Read`/`Write`) so tests use in-memory cursors;
//! the Win32 pipe loop uses `CreateNamedPipeW` / `CreateFileW` behind
//! `skip_if_dry_run` ([`serve_one_client`] / [`pipe_client_query`]).

use serde::{Deserialize, Serialize};

#[cfg(windows)]
use std::time::Duration;

/// Named pipe the indexer service listens on.
pub const PIPE_NAME: &str = r"\\.\pipe\zug-indexer";
/// Protocol version (bump only on breaking changes).
pub const PROTOCOL_VERSION: u32 = 1;
/// Maximum JSON frame size (1 MiB).
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;
/// Maximum query text size (64 KiB).
pub const MAX_QUERY_BYTES: usize = 64 * 1024;
/// Maximum hits per request.
pub const MAX_LIMIT: usize = 500;
/// Maximum volume filter length (e.g. `C:`).
pub const MAX_VOLUME_LEN: usize = 32;
/// `ERROR_PIPE_CONNECTED` (client already connected on overlapped I/O).
pub const ERROR_PIPE_CONNECTED: u32 = 535;
/// `ERROR_PIPE_BUSY` (231): every server instance is serving another client.
pub const ERROR_PIPE_BUSY: u32 = 231;
/// `ERROR_FILE_NOT_FOUND` (2): the server is between instances (or absent).
pub const ERROR_FILE_NOT_FOUND: u32 = 2;

/// Coarse prefilter size: how many rows the store hands the in-memory
/// FILE-04 filter/score pass per page.
const PREFILTER_LIMIT: usize = 500;

/// Hard cap on how many prefilter rows one request may walk while paging for
/// `limit` post-filter matches.
///
/// Ten pages bound the keystroke latency on a huge volume (a filter such as
/// `kind:image` can match one row in a hundred) while still reaching hits far
/// past the single 500-row window that used to hide them.
const MAX_PREFILTER_SCAN: usize = PREFILTER_LIMIT * 10;

/// How long the client waits for a free pipe instance (`WaitNamedPipeW`)
/// before its single retry.
#[cfg(windows)]
const PIPE_BUSY_WAIT_MS: u32 = 50;

/// Deadline for one whole client exchange (write request, read response).
/// A stalled indexer therefore costs one abandoned pipe (the UI falls back
/// to the in-process snapshot), never a wedged Search Files.
#[cfg(windows)]
const PIPE_EXCHANGE_TIMEOUT: Duration = Duration::from_millis(250);

/// `CreateFileW` dwDesiredAccess the UI client asks for when it opens
/// `\\.\pipe\zug-indexer`.
///
/// It is the exact `0x0012_018B` mask the indexer's DACL grants
/// Authenticated Users (`D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x0012018b;;;AU)`,
/// see `pipe_security_descriptor` in `bin/zug-indexer.rs`):
///
/// - `FILE_READ_DATA` (0x0001) — receive the response frame.
/// - `FILE_WRITE_DATA` (0x0002) — send the request frame.
/// - `FILE_READ_EA` (0x0008) — part of the server's mask; no effect on a pipe.
/// - `FILE_READ_ATTRIBUTES` (0x0080).
/// - `FILE_WRITE_ATTRIBUTES` (0x0100).
/// - `READ_CONTROL` (0x0002_0000).
/// - `SYNCHRONIZE` (0x0010_0000).
///
/// `GENERIC_READ` / `GENERIC_WRITE` must NOT be used here: at access-check
/// time `GENERIC_WRITE` expands to `FILE_GENERIC_WRITE`, which includes
/// `FILE_APPEND_DATA` (0x0004) — on a named pipe that bit is
/// `FILE_CREATE_PIPE_INSTANCE`. The hardened AU ACE withholds it on purpose so
/// an unprivileged client cannot spawn rogue pipe instances, so a client that
/// asks for `GENERIC_READ | GENERIC_WRITE` is denied with
/// `ERROR_ACCESS_DENIED` (os error 5). Requesting this explicit mask keeps the
/// client inside the DACL's grant while still allowing a full duplex exchange.
pub const PIPE_CLIENT_ACCESS_MASK: u32 = 0x0012_018B;

/// Whether a `ConnectNamedPipe` failure code actually means a client is
/// already connected (`ERROR_PIPE_CONNECTED` on overlapped pipes).
pub fn is_connected_error(code: u32) -> bool {
    code == ERROR_PIPE_CONNECTED
}

/// Query from the UI to the indexer service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexRequest {
    /// Protocol version.
    pub version: u32,
    /// Query text (fuzzy + `ext:`/`kind:` filters, FILE-04).
    pub query: String,
    /// Maximum hits (UI shows the top N), clamped to [`MAX_LIMIT`].
    pub limit: usize,
    /// Volume filter (`C:` / empty for all).
    pub volume: String,
}

impl IndexRequest {
    /// Builds a request for `query` (version stamped, limit capped).
    pub fn new(query: impl Into<String>, limit: usize) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            query: query.into(),
            limit: limit.clamp(1, MAX_LIMIT),
            volume: String::new(),
        }
    }

    /// Validates caps (query/volume lengths). Limit is clamped, not
    /// rejected, so old clients with a huge limit still work.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.query.len() > MAX_QUERY_BYTES {
            return Err(ProtocolError::TooLarge {
                got: self.query.len(),
            });
        }
        if self.volume.len() > MAX_VOLUME_LEN {
            return Err(ProtocolError::TooLarge {
                got: self.volume.len(),
            });
        }
        Ok(())
    }
}

/// One hit returned by the indexer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexHit {
    /// Full path.
    pub path: String,
    /// File/folder name.
    pub file_name: String,
    /// Whether this is a folder.
    pub is_dir: bool,
    /// Size in bytes.
    pub size_bytes: u64,
    /// Last modified (unix seconds).
    pub modified_unix: i64,
}

/// Response from the indexer service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexResponse {
    /// Protocol version.
    pub version: u32,
    /// Hits, best first.
    pub hits: Vec<IndexHit>,
    /// Total indexed entries across volumes.
    pub indexed_count: usize,
    /// Query time in milliseconds.
    pub elapsed_ms: u64,
}

impl IndexResponse {
    /// Empty response (indexed_count only).
    pub fn empty(indexed_count: usize) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            hits: Vec::new(),
            indexed_count,
            elapsed_ms: 0,
        }
    }
}

/// Encodes a request as JSON (single line, no trailing newline).
pub fn encode_request(request: &IndexRequest) -> Result<String, serde_json::Error> {
    serde_json::to_string(request)
}

/// Decodes a request, rejecting version mismatches and oversize caps.
pub fn decode_request(text: &str) -> Result<IndexRequest, ProtocolError> {
    if text.len() > MAX_FRAME_BYTES {
        return Err(ProtocolError::TooLarge { got: text.len() });
    }
    let mut request: IndexRequest =
        serde_json::from_str(text).map_err(|err| ProtocolError::Json(err.to_string()))?;
    check_version(request.version)?;
    request.validate()?;
    request.limit = request.limit.clamp(1, MAX_LIMIT);
    Ok(request)
}

/// Encodes a response as JSON.
pub fn encode_response(response: &IndexResponse) -> Result<String, serde_json::Error> {
    serde_json::to_string(response)
}

/// Decodes a response, rejecting version mismatches.
pub fn decode_response(text: &str) -> Result<IndexResponse, ProtocolError> {
    if text.len() > MAX_FRAME_BYTES {
        return Err(ProtocolError::TooLarge { got: text.len() });
    }
    let response: IndexResponse =
        serde_json::from_str(text).map_err(|err| ProtocolError::Json(err.to_string()))?;
    check_version(response.version)?;
    Ok(response)
}

fn check_version(version: u32) -> Result<(), ProtocolError> {
    if version == PROTOCOL_VERSION {
        Ok(())
    } else {
        Err(ProtocolError::Version {
            got: version,
            want: PROTOCOL_VERSION,
        })
    }
}

/// Protocol errors (never panics on wire input).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProtocolError {
    /// JSON decode/encode failure.
    Json(String),
    /// Protocol version mismatch.
    Version { got: u32, want: u32 },
    /// Frame or field exceeds its cap.
    TooLarge { got: usize },
    /// I/O failure on a framed stream.
    Io(String),
    /// Store failure (SQLite).
    Store(String),
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json(message) => write!(f, "index protocol JSON: {message}"),
            Self::Version { got, want } => write!(f, "index protocol version {got}, want {want}"),
            Self::TooLarge { got } => {
                write!(f, "index protocol field {got} bytes exceeds its cap")
            }
            Self::Io(message) => write!(f, "index protocol I/O: {message}"),
            Self::Store(message) => write!(f, "index store: {message}"),
        }
    }
}

impl std::error::Error for ProtocolError {}

/// Writes one length-prefixed frame (`u32` LE length + JSON payload).
pub fn write_frame<W: std::io::Write>(writer: &mut W, payload: &[u8]) -> Result<(), ProtocolError> {
    if payload.len() > MAX_FRAME_BYTES {
        return Err(ProtocolError::TooLarge { got: payload.len() });
    }
    writer
        .write_all(&(payload.len() as u32).to_le_bytes())
        .map_err(|err| ProtocolError::Io(err.to_string()))?;
    writer
        .write_all(payload)
        .map_err(|err| ProtocolError::Io(err.to_string()))?;
    Ok(())
}

/// Reads one length-prefixed frame.
pub fn read_frame<R: std::io::Read>(reader: &mut R) -> Result<Vec<u8>, ProtocolError> {
    let mut header = [0u8; 4];
    reader
        .read_exact(&mut header)
        .map_err(|err| ProtocolError::Io(err.to_string()))?;
    let len = u32::from_le_bytes(header) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(ProtocolError::TooLarge { got: len });
    }
    let mut payload = vec![0u8; len];
    reader
        .read_exact(&mut payload)
        .map_err(|err| ProtocolError::Io(err.to_string()))?;
    Ok(payload)
}

/// Answers one request by querying the store (the service's non-IO
/// core, tested without named pipes). Store errors are propagated.
///
/// Every branch ranks one candidate window through [`FileQuery::matches`] +
/// [`FileQuery::score_matched`], so a structured filter never silently
/// drops the free-text part of the query (`ext:pdf invoice` used to answer
/// with every PDF on the volume).
///
/// The candidate window is paged with `OFFSET` until `limit` rows survive the
/// in-memory filters or the scan cap is reached: a single 500-row page in
/// alphabetical/volume order meant a volume with more than 500 PDFs, 500 files
/// starting with the typed letter, or 500 files before the first `kind:image`
/// match answered "no results" while `indexed_count` looked healthy. The
/// `volume` field now also filters the `ext:` and free-text branches instead
/// of only the empty/filters-only ones.
pub fn answer_request(
    store: &crate::store::IndexStore,
    request: &IndexRequest,
) -> Result<IndexResponse, ProtocolError> {
    request.validate()?;
    let started = std::time::Instant::now();
    let limit = request.limit.clamp(1, MAX_LIMIT);
    let volume = request.volume.as_str();
    let parsed = crate::query::parse_query(&request.query);
    let now = crate::lab_now();
    let entries = if let Some(ext) = &parsed.ext {
        // The extension narrows the candidate pages; the remaining tokens and
        // filters still decide which of those rows match.
        let candidates = collect_matches(&parsed, limit, now, |page, offset| {
            store.query_by_extension_page(ext, volume, page, offset)
        })?;
        rank_candidates(&parsed, candidates, limit, now)
    } else if request.query.trim().is_empty() {
        store
            .query_volume_page(volume, limit, 0)
            .map_err(store_error)?
    } else {
        // Name-prefix pages as the store's coarse prefilter (index answered),
        // then the full FILE-04 filter/score pass in memory.
        let first_token = parsed.tokens.first().map(String::as_str).unwrap_or("");
        let mut candidates = if first_token.is_empty() {
            // Filters only (`kind:image`, `in:~\Work modified:<7d`): no name
            // text to probe, so page the volume instead of querying for the
            // raw filter text (which matched nothing).
            collect_matches(&parsed, limit, now, |page, offset| {
                store.query_volume_page(volume, page, offset)
            })?
        } else {
            collect_matches(&parsed, limit, now, |page, offset| {
                store.query_by_name_prefix_page(first_token, volume, page, offset)
            })?
        };
        // Prefix hits miss `invoice.pdf` for the query `voice`. The substring
        // scan is a full table scan, so it only runs when the prefix pages came
        // back with fewer *matching* rows than requested (the old gate compared
        // raw candidate rows, so one page of 500 non-matching prefixes skipped
        // the supplement entirely).
        if !first_token.is_empty() && candidates.len() < limit {
            let seen: std::collections::HashSet<String> = candidates
                .iter()
                .map(|entry| entry.path_string().to_ascii_lowercase())
                .collect();
            let extra = collect_matches(&parsed, limit, now, |page, offset| {
                store.query_by_name_contains_page(first_token, volume, page, offset)
            })?;
            candidates.extend(
                extra
                    .into_iter()
                    .filter(|entry| !seen.contains(&entry.path_string().to_ascii_lowercase())),
            );
        }
        rank_candidates(&parsed, candidates, limit, now)
    };
    let hits = entries
        .iter()
        .map(|entry| IndexHit {
            path: entry.path_string(),
            file_name: entry.file_name(),
            is_dir: entry.is_dir(),
            size_bytes: entry.size_bytes,
            modified_unix: entry.modified_unix,
        })
        .collect::<Vec<_>>();
    Ok(IndexResponse {
        version: PROTOCOL_VERSION,
        hits,
        // Cached counter: a keystroke query must not run `SELECT COUNT(*)`.
        indexed_count: store.indexed_count(),
        elapsed_ms: started.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
    })
}

/// Pages one store query until `limit` rows survive [`FileQuery::matches`].
///
/// `page(limit, offset)` is the store's prefilter (extension/prefix/volume
/// page). A short page means the store is exhausted, and
/// [`MAX_PREFILTER_SCAN`] bounds a request that keeps finding non-matches.
fn collect_matches<F>(
    parsed: &crate::query::FileQuery,
    limit: usize,
    now_unix: i64,
    mut page: F,
) -> Result<Vec<crate::entry::FileEntry>, ProtocolError>
where
    F: FnMut(usize, usize) -> Result<Vec<crate::entry::FileEntry>, rusqlite::Error>,
{
    let mut matches: Vec<crate::entry::FileEntry> = Vec::with_capacity(limit.min(PREFILTER_LIMIT));
    let mut offset = 0usize;
    while matches.len() < limit && offset < MAX_PREFILTER_SCAN {
        let rows = page(PREFILTER_LIMIT, offset).map_err(store_error)?;
        let short_page = rows.len() < PREFILTER_LIMIT;
        offset += rows.len();
        matches.extend(
            rows.into_iter()
                .filter(|entry| parsed.matches(entry, now_unix)),
        );
        if short_page {
            break;
        }
    }
    Ok(matches)
}

/// Filters, scores and ranks one candidate page (best first, then name).
///
/// Scores are computed once, before sorting: `sort_by` used to call
/// `score` (which re-ran every filter) twice per comparison.
fn rank_candidates(
    parsed: &crate::query::FileQuery,
    candidates: Vec<crate::entry::FileEntry>,
    limit: usize,
    now_unix: i64,
) -> Vec<crate::entry::FileEntry> {
    let mut scored: Vec<(f64, crate::entry::FileEntry)> = candidates
        .into_iter()
        .filter(|entry| parsed.matches(entry, now_unix))
        .map(|entry| (parsed.score_matched(&entry), entry))
        .collect();
    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| a.1.file_name().cmp(&b.1.file_name()))
    });
    scored.truncate(limit);
    scored.into_iter().map(|(_, entry)| entry).collect()
}

fn store_error(err: rusqlite::Error) -> ProtocolError {
    ProtocolError::Store(err.to_string())
}

/// Handles one framed exchange over a generic stream (tested with
/// in-memory cursors; real pipes wrap [`serve_one_client`] /
/// [`pipe_client_query`] around it).
pub fn handle_stream<R: std::io::Read, W: std::io::Write>(
    reader: &mut R,
    writer: &mut W,
    store: &crate::store::IndexStore,
) -> Result<IndexResponse, ProtocolError> {
    let frame = read_frame(reader)?;
    let text = String::from_utf8(frame).map_err(|err| ProtocolError::Json(err.to_string()))?;
    let request = decode_request(&text)?;
    let response = answer_request(store, &request)?;
    let json = encode_response(&response).map_err(|err| ProtocolError::Json(err.to_string()))?;
    write_frame(writer, json.as_bytes())?;
    Ok(response)
}

/// Serves a single client connection on the named pipe (Win32).
/// Dry-run gated: lab/tests record the intents and return an empty
/// response without creating the pipe.
pub fn serve_one_client(
    pipe_name: &str,
    store: &crate::store::IndexStore,
) -> Result<IndexResponse, ProtocolError> {
    if zug_platform::skip_if_dry_run(
        "CreateNamedPipeW",
        format!("lpName={pipe_name:?} dwOpenMode=PIPE_ACCESS_DUPLEX dwPipeMode=PIPE_TYPE_BYTE|PIPE_READMODE_BYTE|PIPE_WAIT nMaxInstances=1"),
    ) {
        let _ = zug_platform::skip_if_dry_run(
            "ConnectNamedPipe",
            format!("lpName={pipe_name:?}"),
        );
        return Ok(IndexResponse::empty(0));
    }
    #[cfg(windows)]
    {
        serve_one_client_windows(pipe_name, store)
    }
    #[cfg(not(windows))]
    {
        Err(ProtocolError::Io("named pipes require Windows".to_owned()))
    }
}

/// Queries the indexer over the named pipe (Win32 client).
/// Dry-run gated like [`serve_one_client`].
pub fn pipe_client_query(
    pipe_name: &str,
    request: &IndexRequest,
) -> Result<IndexResponse, ProtocolError> {
    if zug_platform::skip_if_dry_run(
        "CreateFileW",
        format!("lpFileName={pipe_name:?} dwDesiredAccess=0x{PIPE_CLIENT_ACCESS_MASK:08X} dwShareMode=FILE_SHARE_READ|FILE_SHARE_WRITE|FILE_SHARE_DELETE dwCreationDisposition=OPEN_EXISTING"),
    ) {
        return Ok(IndexResponse::empty(0));
    }
    #[cfg(windows)]
    {
        pipe_client_query_windows(pipe_name, request)
    }
    #[cfg(not(windows))]
    {
        Err(ProtocolError::Io("named pipes require Windows".to_owned()))
    }
}

#[cfg(windows)]
fn serve_one_client_windows(
    pipe_name: &str,
    store: &crate::store::IndexStore,
) -> Result<IndexResponse, ProtocolError> {
    use std::os::windows::io::FromRawHandle;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    let name: Vec<u16> = pipe_name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: name is NUL-terminated and alive for the call.
    let server = unsafe {
        CreateNamedPipeW(
            windows::core::PCWSTR(name.as_ptr()),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
            PIPE_UNLIMITED_INSTANCES,
            0,
            0,
            0,
            None,
        )
    };
    if server.is_invalid() {
        let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
        return Err(ProtocolError::Io(format!("CreateNamedPipeW: win32 {code}")));
    }
    // SAFETY: `server` is a live pipe handle; blocks until a client connects.
    let client = unsafe { ConnectNamedPipe(server, None) };
    if client.is_err() {
        let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
        if !is_connected_error(code) {
            let _ = unsafe { CloseHandle(server) };
            return Err(ProtocolError::Io(format!("ConnectNamedPipe: win32 {code}")));
        }
    }
    // SAFETY: `server` is a live, connected pipe handle; File owns it
    // (closes via CloseHandle in Drop). A cloned handle handles writes.
    let mut file = unsafe { std::fs::File::from_raw_handle(server.0) };
    let mut writer = file
        .try_clone()
        .map_err(|err| ProtocolError::Io(format!("pipe dup: {err}")))?;
    let result = handle_stream(&mut file, &mut writer, store);
    // Flush before disconnect so the response is not truncated.
    let _ = unsafe { windows::Win32::Storage::FileSystem::FlushFileBuffers(server) };
    let _ = unsafe { DisconnectNamedPipe(server) };
    result
}

#[cfg(windows)]
fn pipe_client_query_windows(
    pipe_name: &str,
    request: &IndexRequest,
) -> Result<IndexResponse, ProtocolError> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::CreateEventW;
    let file = open_pipe_client(pipe_name)?;
    // SAFETY: an unnamed manual-reset event, created non-signaled; the handle
    // is owned by this function and closed below. Manual-reset matters: every
    // overlapped operation waits on it and re-arms it with `ResetEvent` first.
    let event = unsafe { CreateEventW(None, true, false, None) }
        .map_err(|err| ProtocolError::Io(format!("CreateEventW: {err}")))?;
    let deadline = std::time::Instant::now() + PIPE_EXCHANGE_TIMEOUT;
    let result = exchange_over_pipe(&file, event, request, deadline);
    // SAFETY: `event` was created above and nothing waits on it any more (the
    // exchange reaps every pending I/O before returning).
    let _ = unsafe { CloseHandle(event) };
    result
}

/// Opens the client end of the indexer pipe.
///
/// The explicit `dwDesiredAccess` mask
/// ([`PIPE_CLIENT_ACCESS_MASK`]) replaces
/// `.read(true).write(true)`: the latter asks for `GENERIC_READ |
/// GENERIC_WRITE`, whose `GENERIC_WRITE` expansion requests
/// `FILE_CREATE_PIPE_INSTANCE` (0x4) and is denied by the hardened AU ACE
/// (`ERROR_ACCESS_DENIED`, os error 5). Share mode stays at the std default
/// (READ | WRITE | DELETE), which a pipe client accepts. The handle is
/// overlapped so a stalled server can be abandoned after
/// [`PIPE_EXCHANGE_TIMEOUT`].
///
/// A busy server (`ERROR_PIPE_BUSY`) or one that is between instances
/// (`ERROR_FILE_NOT_FOUND`) gets one retry after `WaitNamedPipeW(50 ms)`:
/// a fast typist can reach the pipe while the previous query is still being
/// answered, and that must not cost a whole cooldown.
#[cfg(windows)]
fn open_pipe_client(pipe_name: &str) -> Result<std::fs::File, ProtocolError> {
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_FLAG_OVERLAPPED;
    let open = || {
        OpenOptions::new()
            .access_mode(PIPE_CLIENT_ACCESS_MASK)
            .custom_flags(FILE_FLAG_OVERLAPPED.0)
            .open(pipe_name)
    };
    match open() {
        Ok(file) => Ok(file),
        Err(error) if is_pipe_retryable(&error) => {
            wait_named_pipe(pipe_name, PIPE_BUSY_WAIT_MS);
            open().map_err(|err| ProtocolError::Io(format!("pipe open: {err}")))
        }
        Err(error) => Err(ProtocolError::Io(format!("pipe open: {error}"))),
    }
}

/// Whether a failed pipe open is worth one retry.
#[cfg(windows)]
fn is_pipe_retryable(error: &std::io::Error) -> bool {
    matches!(
        error.raw_os_error().map(|code| code as u32),
        Some(code) if code == ERROR_PIPE_BUSY || code == ERROR_FILE_NOT_FOUND
    )
}

/// `WaitNamedPipeW` for at most `milliseconds`: waits until an instance is
/// free (or the timeout elapses) without blocking a keystroke for longer.
#[cfg(windows)]
fn wait_named_pipe(pipe_name: &str, milliseconds: u32) {
    use windows::Win32::System::Pipes::WaitNamedPipeW;
    let name: Vec<u16> = pipe_name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: `name` is NUL-terminated and alive for the call; the wait is
    // bounded by `milliseconds`.
    let _ = unsafe { WaitNamedPipeW(windows::core::PCWSTR(name.as_ptr()), milliseconds) };
}

/// One framed request/response over the overlapped client handle, bounded by
/// `deadline`. Every pending I/O is cancelled **and reaped** before its buffer
/// goes out of scope.
#[cfg(windows)]
fn exchange_over_pipe(
    file: &std::fs::File,
    event: windows::Win32::Foundation::HANDLE,
    request: &IndexRequest,
    deadline: std::time::Instant,
) -> Result<IndexResponse, ProtocolError> {
    let json = encode_request(request).map_err(|err| ProtocolError::Json(err.to_string()))?;
    // Header + payload in one write: the server's `read_frame` reads exactly
    // those bytes off the byte-mode pipe.
    let mut frame = Vec::with_capacity(json.len() + 4);
    frame.extend_from_slice(&(json.len() as u32).to_le_bytes());
    frame.extend_from_slice(json.as_bytes());
    write_all_overlapped(file, event, &mut frame, deadline)?;
    let mut header = [0u8; 4];
    read_exact_overlapped(file, event, &mut header, deadline)?;
    let len = u32::from_le_bytes(header) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(ProtocolError::TooLarge { got: len });
    }
    let mut payload = vec![0u8; len];
    read_exact_overlapped(file, event, &mut payload, deadline)?;
    let text = String::from_utf8(payload).map_err(|err| ProtocolError::Json(err.to_string()))?;
    decode_response(&text)
}

/// Writes `buf` in full with overlapped `WriteFile` calls.
#[cfg(windows)]
fn write_all_overlapped(
    file: &std::fs::File,
    event: windows::Win32::Foundation::HANDLE,
    mut buf: &mut [u8],
    deadline: std::time::Instant,
) -> Result<(), ProtocolError> {
    while !buf.is_empty() {
        let count = overlapped_transfer(file, event, buf, true, deadline)?;
        if count == 0 {
            return Err(ProtocolError::Io(
                "pipe closed before the request was sent".to_owned(),
            ));
        }
        buf = &mut buf[count..];
    }
    Ok(())
}

/// Reads exactly `buf.len()` bytes (a byte-mode pipe may return a short read).
#[cfg(windows)]
fn read_exact_overlapped(
    file: &std::fs::File,
    event: windows::Win32::Foundation::HANDLE,
    buf: &mut [u8],
    deadline: std::time::Instant,
) -> Result<(), ProtocolError> {
    let mut filled = 0usize;
    while filled < buf.len() {
        let count = overlapped_transfer(file, event, &mut buf[filled..], false, deadline)?;
        if count == 0 {
            return Err(ProtocolError::Io(
                "pipe closed before the response frame arrived".to_owned(),
            ));
        }
        filled += count;
    }
    Ok(())
}

/// Runs one overlapped `ReadFile`/`WriteFile` and waits for it (or for the
/// `deadline`), yielding the transferred byte count.
#[cfg(windows)]
fn overlapped_transfer(
    file: &std::fs::File,
    event: windows::Win32::Foundation::HANDLE,
    buf: &mut [u8],
    write: bool,
    deadline: std::time::Instant,
) -> Result<usize, ProtocolError> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{
        ERROR_IO_PENDING, HANDLE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
    use windows::Win32::System::Threading::{ResetEvent, WaitForSingleObject};
    use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult};

    if buf.is_empty() {
        return Ok(0);
    }
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    if remaining.is_zero() {
        return Err(pipe_timeout_error());
    }
    let handle = HANDLE(file.as_raw_handle());
    // SAFETY: `event` is owned by the caller for the whole exchange and no
    // operation is pending on it here (each transfer reaps its own).
    unsafe { ResetEvent(event) }.map_err(|err| ProtocolError::Io(format!("ResetEvent: {err}")))?;
    let mut overlapped = windows::Win32::System::IO::OVERLAPPED {
        hEvent: event,
        ..Default::default()
    };
    let mut transferred = 0u32;
    // SAFETY: `buf` and `overlapped` outlive the operation: a pending I/O is
    // always waited for, or cancelled AND reaped (`GetOverlappedResult` with
    // `bWait`) before this returns, so the kernel never writes into memory
    // that has gone away.
    let started = unsafe {
        if write {
            WriteFile(
                handle,
                Some(buf),
                Some(&mut transferred),
                Some(&mut overlapped),
            )
        } else {
            ReadFile(
                handle,
                Some(buf),
                Some(&mut transferred),
                Some(&mut overlapped),
            )
        }
    };
    match started {
        Ok(()) => return Ok(transferred as usize),
        Err(error) if win32_code(&error) == ERROR_IO_PENDING.0 => {}
        Err(error) => return Err(ProtocolError::Io(format!("pipe I/O: {error}"))),
    }
    let wait_ms = u32::try_from(remaining.as_millis())
        .unwrap_or(u32::MAX)
        .max(1);
    match unsafe { WaitForSingleObject(event, wait_ms) } {
        WAIT_OBJECT_0 => {
            // SAFETY: `overlapped` is the operation just started; `bWait` is
            // not needed because the event already signalled.
            unsafe { GetOverlappedResult(handle, &overlapped, &mut transferred, false) }
                .map_err(|error| ProtocolError::Io(format!("pipe I/O: {error}")))?;
        }
        WAIT_TIMEOUT => {
            // Cancel and reap before the buffers die.
            unsafe {
                let _ = CancelIoEx(handle, Some(&overlapped));
                let _ = GetOverlappedResult(handle, &overlapped, &mut transferred, true);
            }
            return Err(pipe_timeout_error());
        }
        WAIT_FAILED => {
            unsafe {
                let _ = CancelIoEx(handle, Some(&overlapped));
                let _ = GetOverlappedResult(handle, &overlapped, &mut transferred, true);
            }
            return Err(ProtocolError::Io(format!(
                "pipe wait failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        _ => {
            unsafe {
                let _ = CancelIoEx(handle, Some(&overlapped));
                let _ = GetOverlappedResult(handle, &overlapped, &mut transferred, true);
            }
            return Err(pipe_timeout_error());
        }
    }
    Ok(transferred as usize)
}

#[cfg(windows)]
fn pipe_timeout_error() -> ProtocolError {
    ProtocolError::Io(format!(
        "pipe timeout after {} ms",
        PIPE_EXCHANGE_TIMEOUT.as_millis()
    ))
}

/// Win32 code carried by a failed `windows` call (`HRESULT_FROM_WIN32`
/// folds the original code into the low 16 bits).
#[cfg(windows)]
fn win32_code(error: &windows::core::Error) -> u32 {
    (error.code().0 as u32) & 0xFFFF
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::path::Path;

    #[test]
    fn request_response_round_trip() {
        let request = IndexRequest::new("invoice", 10);
        let text = encode_request(&request).expect("encode");
        let decoded = decode_request(&text).expect("decode");
        assert_eq!(decoded, request);
        assert_eq!(decoded.version, PROTOCOL_VERSION);

        let response = IndexResponse {
            version: PROTOCOL_VERSION,
            hits: vec![IndexHit {
                path: r"C:\Users\dev\Documents\invoice-2025-01.pdf".to_owned(),
                file_name: "invoice-2025-01.pdf".to_owned(),
                is_dir: false,
                size_bytes: 48_211,
                modified_unix: 1,
            }],
            indexed_count: 50_000,
            elapsed_ms: 3,
        };
        let text = encode_response(&response).expect("encode resp");
        assert_eq!(decode_response(&text).expect("decode resp"), response);
    }

    #[test]
    fn request_limits_are_capped() {
        // Construction caps the limit.
        assert_eq!(IndexRequest::new("a", 10_000).limit, MAX_LIMIT);
        assert_eq!(IndexRequest::new("a", 0).limit, 1);
        // Decoding clamps a liar limit too.
        let mut liar = IndexRequest::new("a", 10);
        liar.limit = 999_999;
        let text = encode_request(&liar).expect("encode");
        assert_eq!(decode_request(&text).expect("decode").limit, MAX_LIMIT);
        // Oversize query is rejected.
        let big = "x".repeat(MAX_QUERY_BYTES + 1);
        let mut oversize = IndexRequest::new(big, 10);
        oversize.limit = 10;
        let text = encode_request(&oversize).expect("encode");
        assert!(matches!(
            decode_request(&text),
            Err(ProtocolError::TooLarge { .. })
        ));
        // Oversize volume is rejected.
        let mut volume = IndexRequest::new("a", 10);
        volume.volume = "x".repeat(MAX_VOLUME_LEN + 1);
        let text = encode_request(&volume).expect("encode");
        assert!(decode_request(&text).is_err());
    }

    #[test]
    fn version_mismatch_and_bad_json_are_rejected() {
        let future = IndexRequest {
            version: PROTOCOL_VERSION + 1,
            query: "a".to_owned(),
            limit: 1,
            volume: String::new(),
        };
        let text = encode_request(&future).expect("encode");
        assert!(matches!(
            decode_request(&text),
            Err(ProtocolError::Version { .. })
        ));
        assert!(decode_request("not json").is_err());
    }

    #[test]
    fn framed_io_round_trip_and_size_cap() {
        let payload = b"{\"query\":\"hdr\"}";
        let mut buffer = Vec::new();
        write_frame(&mut buffer, payload).expect("frame");
        let mut cursor = Cursor::new(buffer);
        assert_eq!(read_frame(&mut cursor).expect("read"), payload);

        let huge = vec![0u8; MAX_FRAME_BYTES + 1];
        let mut sink = Vec::new();
        assert!(matches!(
            write_frame(&mut sink, &huge),
            Err(ProtocolError::TooLarge { .. })
        ));
        // A lying length header is rejected before allocation.
        let mut lying = Cursor::new((u32::MAX).to_le_bytes().to_vec());
        assert!(matches!(
            read_frame(&mut lying),
            Err(ProtocolError::TooLarge { .. })
        ));
    }

    #[test]
    fn handle_stream_round_trip_over_cursors() {
        use crate::entry::{EntryKind, FileEntry, IndexSnapshot};
        let mut store = crate::store::IndexStore::open_in_memory().expect("store");
        let mut notes = FileEntry::new(
            Path::new(r"C:\Users\dev\Documents\notes.md"),
            EntryKind::File,
            1,
        );
        notes.modified_unix = crate::lab_now();
        store
            .upsert_snapshot(&IndexSnapshot::new(vec![notes], "C:"))
            .expect("upsert");
        let request = IndexRequest::new("notes", 10);
        let json = encode_request(&request).expect("encode");
        let mut wire = Vec::new();
        write_frame(&mut wire, json.as_bytes()).expect("frame");
        let mut reader = Cursor::new(wire);
        let mut writer: Vec<u8> = Vec::new();
        let response = handle_stream(&mut reader, &mut writer, &store).expect("handle");
        assert_eq!(response.hits.len(), 1);
        // The written response frame decodes.
        let frame = read_frame(&mut Cursor::new(writer)).expect("response frame");
        let text = String::from_utf8(frame).expect("utf8");
        assert_eq!(decode_response(&text).expect("decode").hits.len(), 1);
    }

    #[test]
    fn answer_request_queries_the_store() {
        use crate::entry::{EntryKind, FileEntry, IndexSnapshot};
        let mut store = crate::store::IndexStore::open_in_memory().expect("store");
        let mut pdf = FileEntry::new(
            Path::new(r"C:\Users\dev\Documents\Invoices\invoice-2025-01.pdf"),
            EntryKind::File,
            1,
        );
        pdf.modified_unix = crate::lab_now();
        let mut notes = FileEntry::new(
            Path::new(r"C:\Users\dev\Documents\notes.md"),
            EntryKind::File,
            1,
        );
        notes.modified_unix = crate::lab_now();
        store
            .upsert_snapshot(&IndexSnapshot::new(vec![pdf, notes], "C:"))
            .expect("upsert");

        let response =
            answer_request(&store, &IndexRequest::new("ext:pdf invoice", 10)).expect("answer");
        assert_eq!(response.indexed_count, 2);
        assert_eq!(response.hits.len(), 1);
        assert_eq!(response.hits[0].file_name, "invoice-2025-01.pdf");

        let empty = answer_request(&store, &IndexRequest::new("", 10)).expect("answer");
        assert_eq!(empty.hits.len(), 2);
    }

    #[test]
    fn ext_filter_still_applies_the_remaining_tokens() {
        use crate::entry::{EntryKind, FileEntry, IndexSnapshot};
        let mut store = crate::store::IndexStore::open_in_memory().expect("store");
        let entries = vec![
            FileEntry::new(
                Path::new(r"C:\Docs\invoice-2025-01.pdf"),
                EntryKind::File,
                1,
            ),
            FileEntry::new(Path::new(r"C:\Docs\manual.pdf"), EntryKind::File, 1),
            FileEntry::new(Path::new(r"C:\Docs\notes.md"), EntryKind::File, 1),
        ];
        store
            .upsert_snapshot(&IndexSnapshot::new(entries, "C:"))
            .expect("upsert");
        // `ext:pdf invoice` must not answer with every PDF on the volume.
        let response =
            answer_request(&store, &IndexRequest::new("ext:pdf invoice", 10)).expect("answer");
        assert_eq!(response.hits.len(), 1);
        assert_eq!(response.hits[0].file_name, "invoice-2025-01.pdf");
        // A plain `ext:pdf` still returns all of them.
        let all = answer_request(&store, &IndexRequest::new("ext:pdf", 10)).expect("answer");
        assert_eq!(all.hits.len(), 2);
    }

    #[test]
    fn filter_only_queries_page_the_volume_instead_of_the_filter_text() {
        use crate::entry::{EntryKind, FileEntry, IndexSnapshot};
        let mut store = crate::store::IndexStore::open_in_memory().expect("store");
        let entries = vec![
            FileEntry::new(Path::new(r"C:\Pictures\sunset.png"), EntryKind::File, 1),
            FileEntry::new(Path::new(r"C:\Docs\notes.md"), EntryKind::File, 1),
        ];
        store
            .upsert_snapshot(&IndexSnapshot::new(entries, "C:"))
            .expect("upsert");
        // `kind:image` carries no name text: paging by the raw filter text
        // matched nothing before.
        let response =
            answer_request(&store, &IndexRequest::new("kind:image", 10)).expect("answer");
        assert_eq!(response.hits.len(), 1);
        assert_eq!(response.hits[0].file_name, "sunset.png");
    }

    #[test]
    fn prefix_misses_are_supplemented_by_substring_hits() {
        use crate::entry::{EntryKind, FileEntry, IndexSnapshot};
        let mut store = crate::store::IndexStore::open_in_memory().expect("store");
        let mut pdf = FileEntry::new(
            Path::new(r"C:\Users\dev\Documents\invoice-2025-01.pdf"),
            EntryKind::File,
            1,
        );
        pdf.modified_unix = crate::lab_now();
        store
            .upsert_snapshot(&IndexSnapshot::new(vec![pdf], "C:"))
            .expect("upsert");
        // `voice` is not a prefix of `invoice...` but is a substring.
        let response = answer_request(&store, &IndexRequest::new("voice", 10)).expect("answer");
        assert_eq!(response.hits.len(), 1);
        assert_eq!(response.hits[0].file_name, "invoice-2025-01.pdf");
        assert_eq!(response.indexed_count, 1);
        // No duplicate when the row is both a prefix and a substring hit.
        let both = answer_request(&store, &IndexRequest::new("invoice", 10)).expect("answer");
        assert_eq!(both.hits.len(), 1);
    }

    /// F18: `ext:` queries page past the first prefilter window.
    ///
    /// `ext:pdf needle` used to look at the alphabetically first 500 PDFs only,
    /// so a hit sorted last was never a candidate and the answer was "no
    /// results" even though the index held it.
    #[test]
    fn ext_queries_page_past_the_first_prefilter_window() {
        use crate::entry::{EntryKind, FileEntry, IndexSnapshot};
        let mut store = crate::store::IndexStore::open_in_memory().expect("store");
        let mut entries: Vec<FileEntry> = (1..=599)
            .map(|n| {
                FileEntry::new(
                    Path::new(&format!(r"C:\Docs\invoice-{n:04}.pdf")),
                    EntryKind::File,
                    1,
                )
            })
            .collect();
        // Sorts after every `invoice-*` name, i.e. past the 500-row window.
        entries.push(FileEntry::new(
            Path::new(r"C:\Docs\zzz-needle.pdf"),
            EntryKind::File,
            1,
        ));
        store
            .upsert_snapshot(&IndexSnapshot::new(entries, "C:"))
            .expect("upsert");
        let response =
            answer_request(&store, &IndexRequest::new("ext:pdf needle", 10)).expect("answer");
        assert_eq!(response.indexed_count, 600);
        assert_eq!(response.hits.len(), 1, "the last PDF must be a candidate");
        assert_eq!(response.hits[0].file_name, "zzz-needle.pdf");
    }

    /// F18: name-prefix queries page too (the prefix window used to stop at
    /// 500 rows, so a `report` hit sorted last could never be seen).
    #[test]
    fn prefix_queries_page_past_the_first_prefilter_window() {
        use crate::entry::{EntryKind, FileEntry, IndexSnapshot};
        let mut store = crate::store::IndexStore::open_in_memory().expect("store");
        let mut entries: Vec<FileEntry> = (1..=599)
            .map(|n| {
                FileEntry::new(
                    Path::new(&format!(r"C:\Docs\report-{n:04}.txt")),
                    EntryKind::File,
                    1,
                )
            })
            .collect();
        entries.push(FileEntry::new(
            Path::new(r"C:\Docs\report-zzz-needle.txt"),
            EntryKind::File,
            1,
        ));
        store
            .upsert_snapshot(&IndexSnapshot::new(entries, "C:"))
            .expect("upsert");
        let response =
            answer_request(&store, &IndexRequest::new("report needle", 10)).expect("answer");
        assert_eq!(response.hits.len(), 1, "hits: {:?}", response.hits);
        assert_eq!(response.hits[0].file_name, "report-zzz-needle.txt");
    }

    /// F18: a filter-only query pages the volume until it has matching rows, so
    /// `kind:image` finds an image that lives past the first 500 paths.
    #[test]
    fn filter_only_queries_page_until_they_have_matches() {
        use crate::entry::{EntryKind, FileEntry, IndexSnapshot};
        let mut store = crate::store::IndexStore::open_in_memory().expect("store");
        let mut entries: Vec<FileEntry> = (1..=600)
            .map(|n| {
                FileEntry::new(
                    Path::new(&format!(r"C:\Docs\note-{n:04}.md")),
                    EntryKind::File,
                    1,
                )
            })
            .collect();
        entries.push(FileEntry::new(
            Path::new(r"C:\Pictures\zzz-sunset.png"),
            EntryKind::File,
            1,
        ));
        store
            .upsert_snapshot(&IndexSnapshot::new(entries, "C:"))
            .expect("upsert");
        let response =
            answer_request(&store, &IndexRequest::new("kind:image", 10)).expect("answer");
        assert_eq!(response.hits.len(), 1);
        assert_eq!(response.hits[0].file_name, "zzz-sunset.png");
    }

    /// F18: the substring supplement is gated on post-filter *matches*.
    ///
    /// 600 `budget-*` rows filled the prefix page but none matched the second
    /// token, and the old gate (`candidates.len() < limit`) saw 500 >= 10 and
    /// skipped the substring scan — so `budget invoice` missed
    /// `invoice-budget.pdf` even though its name matched both tokens.
    #[test]
    fn contains_supplement_runs_when_prefix_rows_do_not_match() {
        use crate::entry::{EntryKind, FileEntry, IndexSnapshot};
        let mut store = crate::store::IndexStore::open_in_memory().expect("store");
        let mut entries: Vec<FileEntry> = (1..=600)
            .map(|n| {
                FileEntry::new(
                    Path::new(&format!(r"C:\Docs\budget-{n:04}.txt")),
                    EntryKind::File,
                    1,
                )
            })
            .collect();
        entries.push(FileEntry::new(
            Path::new(r"C:\Docs\invoice-budget.pdf"),
            EntryKind::File,
            1,
        ));
        store
            .upsert_snapshot(&IndexSnapshot::new(entries, "C:"))
            .expect("upsert");
        let response =
            answer_request(&store, &IndexRequest::new("budget invoice", 10)).expect("answer");
        assert_eq!(response.hits.len(), 1, "hits: {:?}", response.hits);
        assert_eq!(response.hits[0].file_name, "invoice-budget.pdf");
    }

    /// F32: the protocol `volume` field filters the `ext:` and free-text
    /// branches too (it used to be a silent no-op on them, so a `D:` request
    /// answered with `C:` rows).
    #[test]
    fn volume_filter_applies_to_every_branch() {
        use crate::entry::{EntryKind, FileEntry, IndexSnapshot};
        let mut store = crate::store::IndexStore::open_in_memory().expect("store");
        let entries = vec![
            FileEntry::new(Path::new(r"C:\Docs\a.pdf"), EntryKind::File, 1),
            FileEntry::new(Path::new(r"D:\Docs\a.pdf"), EntryKind::File, 1),
            FileEntry::new(Path::new(r"C:\Docs\notes.md"), EntryKind::File, 1),
            FileEntry::new(Path::new(r"D:\Docs\notes.md"), EntryKind::File, 1),
        ];
        store
            .upsert_snapshot(&IndexSnapshot::new(entries, "C:"))
            .expect("upsert");
        let d_request = || {
            let mut request = IndexRequest::new("ext:pdf", 10);
            request.volume = "D:".to_owned();
            request
        };
        let ext = answer_request(&store, &d_request()).expect("ext answer");
        assert_eq!(ext.hits.len(), 1);
        assert_eq!(ext.hits[0].path, r"D:\Docs\a.pdf");

        let mut text = IndexRequest::new("notes", 10);
        text.volume = "C:".to_owned();
        let text = answer_request(&store, &text).expect("text answer");
        assert_eq!(text.hits.len(), 1);
        assert_eq!(text.hits[0].path, r"C:\Docs\notes.md");

        let mut filters = IndexRequest::new("kind:file", 10);
        filters.volume = "D:".to_owned();
        let filters = answer_request(&store, &filters).expect("filter answer");
        assert_eq!(filters.hits.len(), 2);
        assert!(filters.hits.iter().all(|hit| hit.path.starts_with("D:")));
    }

    #[test]
    fn pipe_busy_is_the_win32_error_the_client_retries() {
        assert_eq!(ERROR_PIPE_BUSY, 231);
        assert_eq!(ERROR_FILE_NOT_FOUND, 2);
    }

    #[test]
    fn pipe_connected_error_is_detected() {
        assert_eq!(ERROR_PIPE_CONNECTED, 535);
        assert!(is_connected_error(535));
        assert!(!is_connected_error(5));
        assert!(!is_connected_error(38));
    }

    /// The client mask must stay inside the DACL's AU grant: no
    /// `FILE_APPEND_DATA` (= `FILE_CREATE_PIPE_INSTANCE` on a pipe), no
    /// `FILE_WRITE_EA`, no `DELETE`/`WRITE_DAC`/`WRITE_OWNER`, and no
    /// `GENERIC_*` alias (those re-request `FILE_APPEND_DATA` at access
    /// check time).
    #[test]
    fn pipe_client_access_mask_stays_inside_the_au_grant() {
        const FILE_READ_DATA: u32 = 0x0001;
        const FILE_WRITE_DATA: u32 = 0x0002;
        const FILE_APPEND_DATA: u32 = 0x0004;
        const FILE_READ_EA: u32 = 0x0008;
        const FILE_WRITE_EA: u32 = 0x0010;
        const FILE_READ_ATTRIBUTES: u32 = 0x0080;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
        const DELETE: u32 = 0x0001_0000;
        const READ_CONTROL: u32 = 0x0002_0000;
        const WRITE_DAC: u32 = 0x0004_0000;
        const WRITE_OWNER: u32 = 0x0008_0000;
        const SYNCHRONIZE: u32 = 0x0010_0000;
        const GENERIC_ALL: u32 = 0x1000_0000;
        const GENERIC_WRITE: u32 = 0x4000_0000;
        const GENERIC_READ: u32 = 0x8000_0000;

        // Exactly the mask the AU ACE grants (see
        // `pipe_security_descriptor` in `bin/zug-indexer.rs`).
        assert_eq!(PIPE_CLIENT_ACCESS_MASK, 0x0012_018B);
        assert_eq!(
            PIPE_CLIENT_ACCESS_MASK,
            FILE_READ_DATA
                | FILE_WRITE_DATA
                | FILE_READ_EA
                | FILE_READ_ATTRIBUTES
                | FILE_WRITE_ATTRIBUTES
                | READ_CONTROL
                | SYNCHRONIZE
        );
        // FILE_CREATE_PIPE_INSTANCE is FILE_APPEND_DATA on a pipe — the
        // bit the hardened DACL withholds so clients cannot spawn
        // instances of their own.
        assert_eq!(PIPE_CLIENT_ACCESS_MASK & FILE_APPEND_DATA, 0);
        for denied in [FILE_WRITE_EA, DELETE, WRITE_DAC, WRITE_OWNER] {
            assert_eq!(
                PIPE_CLIENT_ACCESS_MASK & denied,
                0,
                "mask must not ask for 0x{denied:08X}"
            );
        }
        for alias in [GENERIC_READ, GENERIC_WRITE, GENERIC_ALL] {
            assert_eq!(
                PIPE_CLIENT_ACCESS_MASK & alias,
                0,
                "a GENERIC_* bit would re-request FILE_APPEND_DATA"
            );
        }
    }

    #[test]
    fn pipe_endpoints_are_dry_run_gated_in_lab() {
        let _guard = crate::DRY_RUN_TEST_LOCK.lock().expect("lock");
        let prior = std::env::var_os("ZUG_DRY_RUN");
        unsafe { std::env::set_var("ZUG_DRY_RUN", "1") };
        zug_platform::log().clear();
        let store = crate::store::IndexStore::open_in_memory().expect("store");
        let response = serve_one_client(PIPE_NAME, &store).expect("serve dry-run");
        assert!(response.hits.is_empty());
        let response =
            pipe_client_query(PIPE_NAME, &IndexRequest::new("a", 10)).expect("client dry-run");
        assert!(response.hits.is_empty());
        let entries = zug_platform::log().entries();
        assert!(entries.iter().any(|e| e.api == "CreateNamedPipeW"));
        assert!(entries.iter().any(|e| e.api == "CreateFileW"));
        zug_platform::log().clear();
        match prior {
            Some(v) => unsafe { std::env::set_var("ZUG_DRY_RUN", v) },
            None => unsafe { std::env::remove_var("ZUG_DRY_RUN") },
        }
    }
}
