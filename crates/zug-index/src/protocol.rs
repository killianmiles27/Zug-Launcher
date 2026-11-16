//! FILE-01 — zug-indexer named-pipe protocol.
//!
//! The elevated `zug-indexer` service owns the MFT/USN data; the UI
//! talks to it over `\\.\pipe\zug-indexer` (JSON, one object per
//! connection, message-mode — same transport as the lab pipe).
//! The transport here is generic (`Read`/`Write`) so tests use
//! in-memory cursors; the Win32 pipe loop lives in [`super::service`].

use serde::{Deserialize, Serialize};

/// Named pipe the indexer service listens on.
pub const PIPE_NAME: &str = r"\\.\pipe\zug-indexer";
/// Protocol version (bump only on breaking changes).
pub const PROTOCOL_VERSION: u32 = 1;
/// Maximum JSON frame size (1 MiB).
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;

/// Query from the UI to the indexer service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexRequest {
    /// Protocol version.
    pub version: u32,
    /// Query text (fuzzy + `ext:`/`kind:` filters, FILE-04).
    pub query: String,
    /// Maximum hits (UI shows the top N).
    pub limit: usize,
    /// Volume filter (`C:` / empty for all).
    pub volume: String,
}

impl IndexRequest {
    /// Builds a request for `query` (version stamped).
    pub fn new(query: impl Into<String>, limit: usize) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            query: query.into(),
            limit: limit.max(1),
            volume: String::new(),
        }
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

/// Decodes a request, rejecting version mismatches.
pub fn decode_request(text: &str) -> Result<IndexRequest, ProtocolError> {
    let request: IndexRequest =
        serde_json::from_str(text).map_err(|err| ProtocolError::Json(err.to_string()))?;
    check_version(request.version)?;
    Ok(request)
}

/// Encodes a response as JSON.
pub fn encode_response(response: &IndexResponse) -> Result<String, serde_json::Error> {
    serde_json::to_string(response)
}

/// Decodes a response, rejecting version mismatches.
pub fn decode_response(text: &str) -> Result<IndexResponse, ProtocolError> {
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
    /// Frame exceeds [`MAX_FRAME_BYTES`].
    TooLarge { got: usize },
    /// I/O failure on a framed stream.
    Io(String),
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json(message) => write!(f, "index protocol JSON: {message}"),
            Self::Version { got, want } => write!(f, "index protocol version {got}, want {want}"),
            Self::TooLarge { got } => write!(
                f,
                "index protocol frame {got} bytes exceeds {MAX_FRAME_BYTES}"
            ),
            Self::Io(message) => write!(f, "index protocol I/O: {message}"),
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

/// Answers one request by querying the in-memory store (the service's
/// non-IO core, tested without named pipes).
pub fn answer_request(store: &crate::store::IndexStore, request: &IndexRequest) -> IndexResponse {
    let started = std::time::Instant::now();
    let parsed = crate::query::parse_query(&request.query);
    let entries = if let Some(ext) = &parsed.ext {
        store
            .query_by_extension(ext, request.limit)
            .unwrap_or_default()
    } else if request.query.trim().is_empty() {
        store.query_volume("", request.limit).unwrap_or_default()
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
            .unwrap_or_default();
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
        hits.truncate(request.limit);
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
    let indexed_count = store.count().unwrap_or(0).max(0) as usize;
    IndexResponse {
        version: PROTOCOL_VERSION,
        hits,
        indexed_count,
        elapsed_ms: started.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
    }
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

        let response = answer_request(&store, &IndexRequest::new("ext:pdf invoice", 10));
        assert_eq!(response.indexed_count, 2);
        assert_eq!(response.hits.len(), 1);
        assert_eq!(response.hits[0].file_name, "invoice-2025-01.pdf");

        let empty = answer_request(&store, &IndexRequest::new("", 10));
        assert_eq!(empty.hits.len(), 2);
    }
}
