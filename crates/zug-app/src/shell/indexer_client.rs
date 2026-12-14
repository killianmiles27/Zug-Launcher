//! FILE-01 — live `zug-indexer` client with automatic in-process fallback.
//!
//! The elevated `zug-indexer` service owns the NTFS MFT/USN data and answers
//! queries over `\\.\pipe\zug-indexer` (`zug_index::protocol`). The launcher
//! cannot assume that service is installed, running, or fast, so this module
//! is the seam between the two answer sources:
//!
//! * [`IndexerSource::LiveService`] — the pipe answered; its rows are
//!   authoritative (also when they are empty: walking the disk then would
//!   resurrect exactly the files the indexer said do not match).
//! * [`IndexerSource::InProcessFallback`] — [`IndexerClient::query_service`]
//!   returned `None`, so `FileSearchState` / `RootFileSearch` search the
//!   cached in-process [`IndexSnapshot`](zug_index::entry::IndexSnapshot).
//!
//! Two properties matter more than the pipe itself:
//!
//! 1. **A keystroke never stalls on a dead pipe.** Every failed exchange
//!    arms a cooldown ([`DEFAULT_COOLDOWN`], doubling per consecutive failure
//!    up to [`MAX_COOLDOWN`]); while it is armed the client answers `None`
//!    immediately, without touching the transport at all. A missing service
//!    therefore costs one cheap failed open per cooldown, not one per
//!    keystroke.
//! 2. **Lab and tests never open the real pipe.** [`DryRunPolicy`] decides
//!    per query; the production policy follows
//!    [`zug_platform::dry_run_enabled`] (so lab mode — always dry-run — and
//!    `ZUG_DRY_RUN=1` fall back to the fixture snapshot), and tests pin a
//!    value so they never read process-wide state.
//!
//! Empty queries are answered from the in-process snapshot on purpose: the
//! Search Files empty state is "recently used" (FILE-02), which the service
//! cannot provide (it only knows volume order), so a round trip would be
//! work for a worse result.
//!
//! Blocking: [`IndexerClient::query_service`] performs one synchronous pipe
//! exchange and must run on the search worker thread — never on the GPUI
//! thread (see `desktop_shell::FileSearchState::refresh`).

use std::path::Path;
use std::time::{Duration, Instant};

use zug_index::entry::{EntryKind, FileEntry};
use zug_index::protocol::{
    pipe_client_query, IndexHit, IndexRequest, IndexResponse, ProtocolError, PIPE_NAME,
};

/// Cooldown before an unavailable service is tried again.
///
/// Fifteen seconds is short enough to notice a service that just started and
/// long enough that a launcher opened on top of a missing service never pays
/// a pipe open per keystroke.
pub const DEFAULT_COOLDOWN: Duration = Duration::from_secs(15);
/// Ceiling for the per-failure exponential backoff.
pub const MAX_COOLDOWN: Duration = Duration::from_secs(60);

/// Where the last Search Files answer came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum IndexerSource {
    /// The live `zug-indexer` service answered over the named pipe.
    LiveService,
    /// The service was unavailable (or forbidden), so the in-process
    /// snapshot answered. `FileSearchState` starts here: nothing has proven
    /// the service alive yet.
    #[default]
    InProcessFallback,
}

impl IndexerSource {
    /// Stable label for logs and diagnostics (`indexer.source`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LiveService => "live-service",
            Self::InProcessFallback => "in-process-fallback",
        }
    }
}

impl std::fmt::Display for IndexerSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Health of the indexer link, as the launcher can observe it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndexerStatus {
    /// Which source answered the last query.
    pub source: IndexerSource,
    /// Wall time of the last pipe exchange (`0` before the first attempt).
    pub last_latency_ms: u64,
    /// Rows the last query produced (`0` for a failed or skipped exchange).
    pub last_hit_count: usize,
    /// Whether the last attempt reached the service.
    pub service_available: bool,
}

impl IndexerStatus {
    /// Whether the live service owns the current results.
    pub fn is_live(self) -> bool {
        self.service_available && self.source == IndexerSource::LiveService
    }
}

/// One request/response exchange with the indexer.
///
/// The trait is the test seam: production uses [`NamedPipeTransport`], tests
/// inject a scripted double so live conversion, cooldown and recovery are
/// deterministic and never open a pipe. `&mut self` lets a double count calls
/// without interior mutability; `Send` keeps [`IndexerClient`] movable onto
/// the search worker thread.
pub trait PipeTransport: Send {
    /// Answers `request`, or reports why the service is unavailable.
    ///
    /// Any `Err` means "fall back to the in-process snapshot": the client
    /// arms its cooldown instead of retrying.
    fn query(&mut self, request: &IndexRequest) -> Result<IndexResponse, ProtocolError>;
}

/// Monotonic time source, injectable so cooldown tests never sleep.
pub trait MonotonicClock: Send {
    /// Current monotonic instant.
    fn now(&self) -> Instant;
}

/// The real clock ([`Instant::now`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl MonotonicClock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// Production transport: one framed exchange on `\\.\pipe\zug-indexer`.
///
/// `zug_index::protocol::pipe_client_query` owns the Win32 side (including
/// the client DACL mask and the dry-run gate), so this wrapper adds nothing
/// but the pipe name.
#[derive(Clone, Debug)]
pub struct NamedPipeTransport {
    pipe_name: String,
}

impl NamedPipeTransport {
    /// Transport for the protocol's own pipe.
    pub fn new() -> Self {
        Self::with_pipe_name(PIPE_NAME)
    }

    /// Transport for an explicitly named pipe (a lab or test instance).
    pub fn with_pipe_name(pipe_name: impl Into<String>) -> Self {
        Self {
            pipe_name: pipe_name.into(),
        }
    }

    /// Pipe this transport talks to.
    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }
}

impl Default for NamedPipeTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl PipeTransport for NamedPipeTransport {
    fn query(&mut self, request: &IndexRequest) -> Result<IndexResponse, ProtocolError> {
        pipe_client_query(&self.pipe_name, request)
    }
}

/// How [`IndexerClient`] decides whether it may touch the real pipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DryRunPolicy {
    /// Follow [`zug_platform::dry_run_enabled`] on every query: `ZUG_DRY_RUN=1`
    /// and lab mode (always dry-run) fall back without opening the pipe.
    Platform,
    /// Pinned value. Tests use this so no process-wide flag can flip the
    /// result of a running test.
    Fixed(bool),
}

impl DryRunPolicy {
    /// Whether the pipe must be skipped for this query.
    pub fn is_dry_run(self) -> bool {
        match self {
            Self::Platform => zug_platform::dry_run_enabled(),
            Self::Fixed(value) => value,
        }
    }
}

/// Live indexer client with cooldown-bounded retries.
///
/// Owned by the search worker (`FileSearchState`), not by GPUI: every query
/// may block on a pipe open.
pub struct IndexerClient {
    transport: Box<dyn PipeTransport>,
    clock: Box<dyn MonotonicClock>,
    dry_run: DryRunPolicy,
    /// Base cooldown; doubles per consecutive failure up to [`MAX_COOLDOWN`].
    cooldown: Duration,
    /// When the service may be retried (`None` = available / not tried).
    retry_at: Option<Instant>,
    /// Consecutive failed exchanges since the last success.
    failures: u32,
    status: IndexerStatus,
}

impl IndexerClient {
    /// Production client: real pipe transport, system clock, the platform
    /// dry-run switch and the default backoff.
    pub fn new() -> Self {
        Self::with_parts(
            Box::new(NamedPipeTransport::default()),
            Box::new(SystemClock),
            DryRunPolicy::Platform,
            DEFAULT_COOLDOWN,
        )
    }

    /// Explicit seam for tests and embedders: every moving part supplied.
    pub fn with_parts(
        transport: Box<dyn PipeTransport>,
        clock: Box<dyn MonotonicClock>,
        dry_run: DryRunPolicy,
        cooldown: Duration,
    ) -> Self {
        Self {
            transport,
            clock,
            dry_run,
            cooldown,
            retry_at: None,
            failures: 0,
            status: IndexerStatus::default(),
        }
    }

    /// Health of the link, as of the last query.
    pub fn status(&self) -> IndexerStatus {
        self.status
    }

    /// Whether queries currently go to the in-process snapshot.
    pub fn uses_fallback(&self) -> bool {
        !self.status.is_live()
    }

    /// Whether the cooldown is armed (the service will not be retried yet).
    pub fn service_in_cooldown(&self) -> bool {
        self.retry_at
            .is_some_and(|retry_at| self.clock.now() < retry_at)
    }

    /// Time left on the cooldown, or `None` when the service may be tried.
    pub fn cooldown_remaining(&self) -> Option<Duration> {
        let retry_at = self.retry_at?;
        Some(retry_at.saturating_duration_since(self.clock.now()))
    }

    /// Queries the live service and converts its hits.
    ///
    /// Returns `None` — cleanly, without touching the transport whenever that
    /// can be avoided — when the caller must search the in-process snapshot:
    ///
    /// * a blank query (the empty state is "recently used", FILE-02),
    /// * a query longer than [`zug_index::protocol::MAX_QUERY_BYTES`],
    /// * dry-run / lab mode ([`DryRunPolicy`]),
    /// * the cooldown from a previous failure is still armed,
    /// * the exchange failed (service gone, pipe busy, timeout, protocol
    ///   mismatch) — which also arms the cooldown.
    ///
    /// A successful exchange is authoritative even with zero hits.
    ///
    /// Blocking: one pipe exchange. Call it from the search worker thread.
    pub fn query_service(&mut self, query: &str, limit: usize) -> Option<Vec<FileEntry>> {
        if query.trim().is_empty() || query.len() > zug_index::protocol::MAX_QUERY_BYTES {
            self.skip_to_fallback();
            return None;
        }
        if self.dry_run.is_dry_run() {
            self.skip_to_fallback();
            return None;
        }
        if self.service_in_cooldown() {
            return None;
        }
        let request = IndexRequest::new(query, limit);
        let started = self.clock.now();
        let answer = self.transport.query(&request);
        let latency_ms = millis(self.clock.now().saturating_duration_since(started));
        match answer {
            Ok(response) => {
                let hits = response
                    .hits
                    .iter()
                    .filter(|hit| !hit.path.trim().is_empty())
                    .map(hit_to_file_entry)
                    .collect::<Vec<_>>();
                self.failures = 0;
                self.retry_at = None;
                self.status = IndexerStatus {
                    source: IndexerSource::LiveService,
                    last_latency_ms: latency_ms,
                    last_hit_count: hits.len(),
                    service_available: true,
                };
                Some(hits)
            }
            Err(err) => {
                self.failures = self.failures.saturating_add(1);
                let cooldown = self.backoff(self.failures);
                self.retry_at = Some(self.clock.now() + cooldown);
                self.mark_unavailable();
                self.status.last_latency_ms = latency_ms;
                // Never log the query itself: it is whatever the user
                // typed into Search Files, which belongs to them. Its
                // length is enough to correlate retry behaviour.
                tracing::debug!(
                    error = %err,
                    query_chars = query.len(),
                    cooldown_ms = millis(cooldown),
                    "zug-indexer unavailable; searching the in-process snapshot"
                );
                None
            }
        }
    }

    /// Reports "the in-process snapshot owns this query" for a **policy**
    /// skip (blank query, oversize query, dry-run/lab) without pretending the
    /// service died: `service_available` keeps whatever the last real pipe
    /// exchange reported, so a cleared search box, a pasted 2 KB query or a
    /// lab keystroke never makes a healthy indexer look dead in diagnostics.
    /// No cooldown is armed either — nothing failed.
    fn skip_to_fallback(&mut self) {
        self.status.source = IndexerSource::InProcessFallback;
        self.status.last_hit_count = 0;
    }

    /// Reports a **failed exchange**: only a real pipe attempt (gone, busy,
    /// timeout, protocol mismatch) may clear `service_available`, and it arms
    /// the cooldown.
    fn mark_unavailable(&mut self) {
        self.status.source = IndexerSource::InProcessFallback;
        self.status.service_available = false;
        self.status.last_hit_count = 0;
    }

    /// Cooldown after `failures` consecutive failures: the base duration
    /// doubled per failure, capped at [`MAX_COOLDOWN`] (never below the
    /// configured base).
    fn backoff(&self, failures: u32) -> Duration {
        let shift = failures.saturating_sub(1).min(16);
        self.cooldown
            .saturating_mul(1u32 << shift)
            .min(MAX_COOLDOWN.max(self.cooldown))
    }
}

impl Default for IndexerClient {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for IndexerClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IndexerClient")
            .field("status", &self.status)
            .field("dry_run", &self.dry_run)
            .field("cooldown", &self.cooldown)
            .field("retry_at", &self.retry_at)
            .field("failures", &self.failures)
            .finish_non_exhaustive()
    }
}

/// Projects one service hit onto the launcher's [`FileEntry`] model.
///
/// The service sends a full path, kind, size and mtime; the entry's volume is
/// derived from the path (and the display name follows the path, so a hit can
/// never disagree with the row it opens). FRNs stay `0`: the protocol does not
/// carry them, and `FileEntry::new` already treats them as unknown.
pub fn hit_to_file_entry(hit: &IndexHit) -> FileEntry {
    let kind = if hit.is_dir {
        EntryKind::Folder
    } else {
        EntryKind::File
    };
    let mut entry = FileEntry::new(Path::new(&hit.path), kind, hit.size_bytes);
    entry.modified_unix = hit.modified_unix;
    entry
}

/// `duration` in whole milliseconds, saturating instead of wrapping.
fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use zug_index::protocol::PROTOCOL_VERSION;

    /// A scripted transport: pops one answer per call and repeats the last one
    /// forever, counting calls and keeping the last request.
    struct FakeTransport {
        answers: VecDeque<Result<IndexResponse, ProtocolError>>,
        calls: Arc<AtomicU64>,
        last_request: Arc<Mutex<Option<IndexRequest>>>,
        /// Fake-clock offset advanced on every call, so latency is testable.
        clock_offset_ms: Option<Arc<AtomicU64>>,
        advance_ms: u64,
    }

    impl FakeTransport {
        fn new(
            answers: Vec<Result<IndexResponse, ProtocolError>>,
            clock_offset_ms: Option<Arc<AtomicU64>>,
            advance_ms: u64,
        ) -> Self {
            Self {
                answers: answers.into(),
                calls: Arc::new(AtomicU64::new(0)),
                last_request: Arc::new(Mutex::new(None)),
                clock_offset_ms,
                advance_ms,
            }
        }
    }

    impl PipeTransport for FakeTransport {
        fn query(&mut self, request: &IndexRequest) -> Result<IndexResponse, ProtocolError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            *self.last_request.lock().expect("request lock") = Some(request.clone());
            if let Some(offset) = &self.clock_offset_ms {
                offset.fetch_add(self.advance_ms, Ordering::Relaxed);
            }
            let answer = self
                .answers
                .pop_front()
                .unwrap_or_else(|| Err(ProtocolError::Io("script exhausted".to_owned())));
            // Repeat the last scripted answer for the calls that follow.
            if self.answers.is_empty() {
                self.answers.push_back(answer.clone());
            }
            answer
        }
    }

    /// A monotonic clock driven by an `AtomicU64` offset in milliseconds.
    struct FakeClock {
        base: Instant,
        offset_ms: Arc<AtomicU64>,
    }

    impl MonotonicClock for FakeClock {
        fn now(&self) -> Instant {
            self.base + Duration::from_millis(self.offset_ms.load(Ordering::Relaxed))
        }
    }

    struct Fixture {
        client: IndexerClient,
        calls: Arc<AtomicU64>,
        offset_ms: Arc<AtomicU64>,
        last_request: Arc<Mutex<Option<IndexRequest>>>,
    }

    const LIVE_MS: u64 = 7;

    impl Fixture {
        fn new(answers: Vec<Result<IndexResponse, ProtocolError>>, dry_run: bool) -> Self {
            let offset_ms = Arc::new(AtomicU64::new(0));
            let transport = FakeTransport::new(answers, Some(Arc::clone(&offset_ms)), LIVE_MS);
            let calls = Arc::clone(&transport.calls);
            let last_request = Arc::clone(&transport.last_request);
            let clock = FakeClock {
                base: Instant::now(),
                offset_ms: Arc::clone(&offset_ms),
            };
            Self {
                client: IndexerClient::with_parts(
                    Box::new(transport),
                    Box::new(clock),
                    DryRunPolicy::Fixed(dry_run),
                    DEFAULT_COOLDOWN,
                ),
                calls,
                offset_ms,
                last_request,
            }
        }

        fn calls(&self) -> u64 {
            self.calls.load(Ordering::Relaxed)
        }

        /// Moves the fake clock forward (the transport also moves it per call).
        fn advance(&self, duration: Duration) {
            self.offset_ms
                .fetch_add(millis(duration), Ordering::Relaxed);
        }

        fn last_request(&self) -> IndexRequest {
            self.last_request
                .lock()
                .expect("request lock")
                .clone()
                .expect("a request reached the transport")
        }
    }

    fn response(hits: Vec<IndexHit>) -> IndexResponse {
        IndexResponse {
            version: PROTOCOL_VERSION,
            hits,
            indexed_count: 812_345,
            elapsed_ms: 3,
        }
    }

    fn pdf_hit() -> IndexHit {
        IndexHit {
            path: r"C:\Users\dev\Documents\Invoices\invoice-2025-01.pdf".to_owned(),
            file_name: "invoice-2025-01.pdf".to_owned(),
            is_dir: false,
            size_bytes: 48_211,
            modified_unix: 1_735_689_600,
        }
    }

    fn folder_hit() -> IndexHit {
        IndexHit {
            path: r"C:\Users\dev\Documents\Invoices".to_owned(),
            file_name: "Invoices".to_owned(),
            is_dir: true,
            size_bytes: 0,
            modified_unix: 1_735_689_600,
        }
    }

    fn io_error() -> ProtocolError {
        // What a missing `\\.\pipe\zug-indexer` produces (os error 2).
        ProtocolError::Io(
            "pipe open: The system cannot find the file specified. (os error 2)".to_owned(),
        )
    }

    #[test]
    fn status_defaults_to_the_in_process_snapshot() {
        let status = IndexerStatus::default();
        assert_eq!(status.source, IndexerSource::InProcessFallback);
        assert_eq!(status.last_latency_ms, 0);
        assert_eq!(status.last_hit_count, 0);
        assert!(!status.service_available);
        assert!(!status.is_live());
        assert_eq!(IndexerSource::LiveService.as_str(), "live-service");
        assert_eq!(
            IndexerSource::InProcessFallback.to_string(),
            "in-process-fallback"
        );
    }

    #[test]
    fn hit_to_file_entry_maps_kind_size_mtime_and_volume() {
        let file = hit_to_file_entry(&pdf_hit());
        assert_eq!(
            file.path_string(),
            r"C:\Users\dev\Documents\Invoices\invoice-2025-01.pdf"
        );
        assert_eq!(file.file_name(), "invoice-2025-01.pdf");
        assert_eq!(file.kind, EntryKind::File);
        assert!(!file.is_dir());
        assert_eq!(file.size_bytes, 48_211);
        assert_eq!(file.modified_unix, 1_735_689_600);
        assert_eq!(file.volume, "C:");
        assert_eq!(file.parent_dir(), r"C:\Users\dev\Documents\Invoices");

        let folder = hit_to_file_entry(&folder_hit());
        assert_eq!(folder.kind, EntryKind::Folder);
        assert!(folder.is_dir());
        assert_eq!(folder.size_bytes, 0);
        // A folder carries no extension and is not treated as a build output.
        assert_eq!(folder.extension(), "");
    }

    #[test]
    fn live_response_is_converted_and_reported_in_the_status() {
        let mut fixture = Fixture::new(vec![Ok(response(vec![pdf_hit(), folder_hit()]))], false);
        let hits = fixture
            .client
            .query_service("invoice", 10)
            .expect("the live service answered");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].file_name(), "invoice-2025-01.pdf");
        assert_eq!(hits[1].kind, EntryKind::Folder);
        assert_eq!(fixture.calls(), 1);

        // The request went out exactly as the protocol expects.
        let request = fixture.last_request();
        assert_eq!(request.query, "invoice");
        assert_eq!(request.limit, 10);
        assert_eq!(request.version, PROTOCOL_VERSION);
        assert!(request.validate().is_ok());

        let status = fixture.client.status();
        assert_eq!(status.source, IndexerSource::LiveService);
        assert!(status.service_available);
        assert!(status.is_live());
        assert_eq!(status.last_hit_count, 2);
        assert_eq!(status.last_latency_ms, LIVE_MS);
        assert!(!fixture.client.uses_fallback());
        assert!(!fixture.client.service_in_cooldown());
        assert_eq!(fixture.client.cooldown_remaining(), None);
    }

    #[test]
    fn an_empty_live_answer_is_authoritative_and_not_a_failure() {
        let mut fixture = Fixture::new(vec![Ok(response(Vec::new()))], false);
        let hits = fixture
            .client
            .query_service("no-such-file", 10)
            .expect("an empty live answer is still the live source");
        assert!(hits.is_empty());
        assert!(fixture.client.status().is_live());
        assert_eq!(fixture.client.status().last_hit_count, 0);
        assert_eq!(fixture.client.cooldown_remaining(), None);
    }

    #[test]
    fn failure_arms_a_cooldown_so_keystrokes_never_retry_a_dead_pipe() {
        let mut fixture = Fixture::new(vec![Err(io_error())], false);
        assert!(fixture.client.query_service("invoice", 10).is_none());
        assert_eq!(fixture.calls(), 1, "one failed open arms the cooldown");

        let status = fixture.client.status();
        assert_eq!(status.source, IndexerSource::InProcessFallback);
        assert!(!status.service_available);
        assert!(!status.is_live());
        assert_eq!(status.last_hit_count, 0);
        assert_eq!(status.last_latency_ms, LIVE_MS);
        assert!(fixture.client.service_in_cooldown());
        assert_eq!(fixture.client.cooldown_remaining(), Some(DEFAULT_COOLDOWN));

        // Eight more keystrokes inside the cooldown never reach the pipe.
        for _ in 0..8 {
            assert!(fixture.client.query_service("invoice", 10).is_none());
        }
        assert_eq!(fixture.calls(), 1, "no retry while the cooldown is armed");

        // One millisecond before the boundary still waits.
        fixture.advance(DEFAULT_COOLDOWN - Duration::from_millis(1));
        assert!(fixture.client.query_service("invoice", 10).is_none());
        assert_eq!(fixture.calls(), 1);
        assert!(fixture
            .client
            .cooldown_remaining()
            .is_some_and(|left| left <= Duration::from_millis(1)));
    }

    #[test]
    fn recovery_after_the_cooldown_returns_live_hits() {
        let mut fixture = Fixture::new(vec![Err(io_error()), Ok(response(vec![pdf_hit()]))], false);
        assert!(fixture.client.query_service("invoice", 10).is_none());
        assert_eq!(fixture.calls(), 1);

        // Exactly at the boundary the service is retried.
        fixture.advance(DEFAULT_COOLDOWN);
        assert!(!fixture.client.service_in_cooldown());
        assert_eq!(fixture.client.cooldown_remaining(), Some(Duration::ZERO));

        let hits = fixture
            .client
            .query_service("invoice", 10)
            .expect("the service recovered");
        assert_eq!(hits.len(), 1);
        assert_eq!(fixture.calls(), 2);
        let status = fixture.client.status();
        assert_eq!(status.source, IndexerSource::LiveService);
        assert!(status.service_available);
        assert_eq!(status.last_hit_count, 1);
        assert_eq!(fixture.client.cooldown_remaining(), None);
    }

    #[test]
    fn backoff_doubles_per_failure_and_is_capped() {
        let mut fixture = Fixture::new(vec![Err(io_error())], false);
        for (attempt, expected) in [
            (1u32, DEFAULT_COOLDOWN),
            (2, DEFAULT_COOLDOWN * 2),
            (3, MAX_COOLDOWN),
            (4, MAX_COOLDOWN),
        ] {
            assert!(fixture.client.query_service("invoice", 10).is_none());
            assert_eq!(fixture.calls(), u64::from(attempt));
            assert_eq!(
                fixture.client.cooldown_remaining(),
                Some(expected),
                "cooldown after failure {attempt}"
            );
            fixture.advance(expected);
        }
    }

    #[test]
    fn a_success_after_failures_resets_the_backoff() {
        let mut fixture = Fixture::new(
            vec![
                Err(io_error()),
                Err(io_error()),
                Ok(response(Vec::new())),
                Err(io_error()),
            ],
            false,
        );
        assert!(fixture.client.query_service("invoice", 10).is_none());
        fixture.advance(DEFAULT_COOLDOWN);
        assert!(fixture.client.query_service("invoice", 10).is_none());
        assert_eq!(
            fixture.client.cooldown_remaining(),
            Some(DEFAULT_COOLDOWN * 2)
        );

        // Recovery clears both the cooldown and the failure streak.
        fixture.advance(DEFAULT_COOLDOWN * 2);
        assert!(fixture.client.query_service("invoice", 10).is_some());
        assert_eq!(fixture.calls(), 3);
        assert_eq!(fixture.client.cooldown_remaining(), None);
        assert!(fixture.client.status().is_live());

        // The next failure starts from the base cooldown again, not 4×.
        assert!(fixture.client.query_service("invoice", 10).is_none());
        assert_eq!(fixture.calls(), 4);
        assert_eq!(fixture.client.cooldown_remaining(), Some(DEFAULT_COOLDOWN));
    }

    #[test]
    fn dry_run_never_touches_the_pipe() {
        let mut fixture = Fixture::new(vec![Ok(response(vec![pdf_hit()]))], true);
        assert!(fixture.client.query_service("invoice", 10).is_none());
        assert_eq!(fixture.calls(), 0, "lab/dry-run must not open the pipe");
        for _ in 0..5 {
            assert!(fixture.client.query_service("another-query", 10).is_none());
        }
        assert_eq!(fixture.calls(), 0);
        let status = fixture.client.status();
        assert_eq!(status.source, IndexerSource::InProcessFallback);
        assert!(!status.service_available);
        assert!(!status.is_live());
        // Dry-run is policy, not a failure: no cooldown is armed.
        assert!(!fixture.client.service_in_cooldown());
        assert_eq!(fixture.client.cooldown_remaining(), None);
        // The pinned policy is the only thing that decides, per query.
        assert!(DryRunPolicy::Fixed(true).is_dry_run());
        assert!(!DryRunPolicy::Fixed(false).is_dry_run());
    }

    #[test]
    fn empty_queries_use_the_in_process_snapshot() {
        let mut fixture = Fixture::new(vec![Ok(response(vec![pdf_hit()]))], false);
        for query in ["", "   ", "\t\n"] {
            assert!(fixture.client.query_service(query, 10).is_none());
        }
        assert_eq!(fixture.calls(), 0, "the empty state is recently used");
        assert!(!fixture.client.status().is_live());
        assert_eq!(fixture.client.cooldown_remaining(), None);
    }

    #[test]
    fn oversize_queries_fall_back_without_arming_a_cooldown() {
        let mut fixture = Fixture::new(vec![Ok(response(vec![pdf_hit()]))], false);
        let huge = "x".repeat(zug_index::protocol::MAX_QUERY_BYTES + 1);
        assert!(fixture.client.query_service(&huge, 10).is_none());
        assert_eq!(fixture.calls(), 0, "the protocol would reject the query");
        assert_eq!(fixture.client.cooldown_remaining(), None);
    }

    /// A skipped query is policy, not evidence: the *last known* service
    /// status survives a cleared search box, an oversize paste and a dry-run
    /// keystroke, so the footer and diagnostics never claim a live indexer
    /// died because the user pressed Ctrl+U.
    #[test]
    fn skipped_queries_keep_the_last_known_service_status() {
        let mut fixture = Fixture::new(vec![Ok(response(vec![pdf_hit()]))], false);
        assert!(fixture.client.query_service("invoice", 10).is_some());
        assert!(
            fixture.client.status().service_available,
            "the pipe answered"
        );

        for query in ["", "   ", "\t\n"] {
            assert!(fixture.client.query_service(query, 10).is_none());
            let status = fixture.client.status();
            assert!(
                status.service_available,
                "blank query {query:?} must not clear availability"
            );
            assert_eq!(status.source, IndexerSource::InProcessFallback);
            assert_eq!(status.last_hit_count, 0);
        }
        let huge = "x".repeat(zug_index::protocol::MAX_QUERY_BYTES + 1);
        assert!(fixture.client.query_service(&huge, 10).is_none());
        assert!(
            fixture.client.status().service_available,
            "an oversize query must not clear availability"
        );

        // The live answer is still authoritative once the query is real again.
        assert!(fixture.client.query_service("invoice", 10).is_some());
        assert_eq!(fixture.calls(), 2, "only real queries reach the pipe");
    }

    /// Availability is sticky in the other direction too: once the pipe
    /// answers, a failed exchange (with its cooldown) does clear it.
    #[test]
    fn a_failed_exchange_still_clears_availability() {
        let mut fixture = Fixture::new(vec![Ok(response(vec![pdf_hit()])), Err(io_error())], false);
        assert!(fixture.client.query_service("invoice", 10).is_some());
        assert!(fixture.client.status().service_available);
        assert!(fixture.client.query_service("invo", 10).is_none());
        let status = fixture.client.status();
        assert!(!status.service_available, "the pipe failed");
        assert_eq!(status.source, IndexerSource::InProcessFallback);
        assert_eq!(fixture.client.cooldown_remaining(), Some(DEFAULT_COOLDOWN));
    }

    #[test]
    fn hits_without_a_path_are_dropped() {
        let empty = IndexHit {
            path: "   ".to_owned(),
            file_name: "ghost.txt".to_owned(),
            is_dir: false,
            size_bytes: 1,
            modified_unix: 0,
        };
        let mut fixture = Fixture::new(vec![Ok(response(vec![empty, pdf_hit()]))], false);
        let hits = fixture.client.query_service("invoice", 10).expect("live");
        assert_eq!(hits.len(), 1, "an unopenable row is not a result");
        assert_eq!(hits[0].file_name(), "invoice-2025-01.pdf");
        assert_eq!(fixture.client.status().last_hit_count, 1);
    }

    #[test]
    fn named_pipe_transport_targets_the_protocol_pipe() {
        assert_eq!(NamedPipeTransport::new().pipe_name(), PIPE_NAME);
        assert_eq!(NamedPipeTransport::default().pipe_name(), PIPE_NAME);
        let custom = NamedPipeTransport::with_pipe_name(r"\\.\pipe\zug-indexer-lab");
        assert_eq!(custom.pipe_name(), r"\\.\pipe\zug-indexer-lab");
        // Production construction never panics and starts on the fallback.
        let client = IndexerClient::new();
        assert_eq!(client.status(), IndexerStatus::default());
        assert!(client.uses_fallback());
    }

    #[test]
    fn the_client_is_send_so_the_search_worker_can_own_it() {
        fn assert_send<T: Send>() {}
        assert_send::<IndexerClient>();
        assert_send::<NamedPipeTransport>();
        assert_send::<SystemClock>();
        // A moved client keeps working (FileSearchState hands it to a thread).
        let Fixture { client, calls, .. } =
            Fixture::new(vec![Ok(response(vec![pdf_hit()]))], false);
        let mut client = client;
        let handle = std::thread::spawn(move || client.query_service("invoice", 10));
        assert_eq!(
            handle.join().expect("worker thread").map(|hits| hits.len()),
            Some(1)
        );
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }
}
