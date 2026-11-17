//! FILE-01 — zug-indexer named-pipe protocol.
//!
//! The elevated `zug-indexer` service owns the MFT/USN data; the UI
//! talks to it over `\\.\pipe\zug-indexer` (length-prefixed JSON frames,
//! same framing as [`crate::protocol::write_frame`]). The transport
//! here is generic (`Read`/`Write`) so tests use in-memory cursors;
//! the Win32 pipe loop uses `CreateNamedPipeW` / `CreateFileW` behind
//! `skip_if_dry_run` ([`serve_one_client`] / [`pipe_client_query`]).

use serde::{Deserialize, Serialize};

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
pub fn answer_request(
    store: &crate::store::IndexStore,
    request: &IndexRequest,
) -> Result<IndexResponse, ProtocolError> {
    request.validate()?;
    let started = std::time::Instant::now();
    let limit = request.limit.clamp(1, MAX_LIMIT);
    let volume = request.volume.as_str();
    let parsed = crate::query::parse_query(&request.query);
    let entries = if let Some(ext) = &parsed.ext {
        store
            .query_by_extension(ext, limit)
            .map_err(|err| ProtocolError::Store(err.to_string()))?
    } else if request.query.trim().is_empty() {
        store
            .query_volume(volume, limit)
            .map_err(|err| ProtocolError::Store(err.to_string()))?
    } else {
        // Name-prefix query as the store's coarse prefilter, then the
        // full FILE-04 filter/score pass in memory.
        let first_token = parsed
            .tokens
            .first()
            .map(String::as_str)
            .unwrap_or(request.query.trim());
        let candidates = store
            .query_by_name_prefix(first_token, 500)
            .map_err(|err| ProtocolError::Store(err.to_string()))?;
        let now = crate::lab_now();
        let mut hits: Vec<crate::entry::FileEntry> = candidates
            .into_iter()
            .filter(|entry| parsed.matches(entry, now))
            .collect();
        hits.sort_by(|a, b| {
            parsed
                .score(b)
                .total_cmp(&parsed.score(a))
                .then_with(|| a.file_name().cmp(&b.file_name()))
        });
        hits.truncate(limit);
        hits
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
    let indexed_count = store
        .count()
        .map_err(|err| ProtocolError::Store(err.to_string()))?
        .max(0) as usize;
    Ok(IndexResponse {
        version: PROTOCOL_VERSION,
        hits,
        indexed_count,
        elapsed_ms: started.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
    })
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
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::os::windows::fs::OpenOptionsExt;
    // Explicit dwDesiredAccess instead of `.read(true).write(true)`: the
    // latter asks for `GENERIC_READ | GENERIC_WRITE`, whose `GENERIC_WRITE`
    // expansion requests `FILE_CREATE_PIPE_INSTANCE` (0x4) and is denied by
    // the hardened AU ACE (`ERROR_ACCESS_DENIED`, os error 5). See
    // [`PIPE_CLIENT_ACCESS_MASK`]. Share mode stays at the std default
    // (READ | WRITE | DELETE), which a pipe client accepts.
    let mut file = OpenOptions::new()
        .access_mode(PIPE_CLIENT_ACCESS_MASK)
        .open(pipe_name)
        .map_err(|err| ProtocolError::Io(format!("pipe open: {err}")))?;
    let json = encode_request(request).map_err(|err| ProtocolError::Json(err.to_string()))?;
    write_frame(&mut file, json.as_bytes())?;
    file.flush()
        .map_err(|err| ProtocolError::Io(err.to_string()))?;
    let frame = read_frame(&mut file)?;
    let text = String::from_utf8(frame).map_err(|err| ProtocolError::Json(err.to_string()))?;
    decode_response(&text)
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
