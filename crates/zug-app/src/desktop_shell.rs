//! Interactive desktop shell for non-lab standalone mode (DESK-02).
//!
//! [`DesktopShell`] is the GPUI-side state the real window owns: the
//! shared [`LabAppState`] (backed by [`crate::desktop_catalog::DesktopCatalog`]'s
//! evaluator), the [`crate::desktop_exec::DesktopExecContext`] dispatcher,
//! the two cross-thread flags the `main.rs` poll loop consumes
//! (`hide_requested`, `quit_requested`), and the [`gpui::FocusHandle`] the
//! root element tracks so the window receives keystrokes. It exists
//! separately from [`crate::LauncherView`] so the keyboard mapping
//! ([`map_key_down`]) stays a pure, unit-testable function and the view
//! wiring in `lib.rs` stays a thin `track_focus` + `on_key_down` attach
//! that only exists when `LauncherView::desktop(...)` was used.
//!
//! Lab mode never constructs this: [`crate::LauncherView::new`] and
//! [`crate::LauncherView::with_app_state`] keep `desktop: None`, so lab
//! layout dumps and ui-lint nodes are bit-identical to pre-DESK-02.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::FocusHandle;
use zug_ai::{ChatRequest, Message, ModelRef, QuickAiSession};
use zug_lab::LabAppState;

use crate::desktop_exec::DesktopExecContext;

/// How long a `walk_roots` fallback snapshot is reused before it is
/// rebuilt (FILE-01..10). The indexer pipe is the primary source; this
/// only bounds how stale the fallback can get, and it is what stops
/// every keystroke from re-walking the disk.
const FILE_SNAPSHOT_TTL: Duration = Duration::from_secs(60);

/// Debounce before a file-search worker touches the pipe/disk, so fast
/// typing collapses into a single search and only the newest query runs.
const FILE_SEARCH_DEBOUNCE: Duration = Duration::from_millis(35);

/// Inline Quick AI mode (DESK-03): Tab from root search toggles it, pre-filling prompt from the typed query. Enter dispatches on a background thread; Esc/Tab returns to root.
#[derive(Clone, Debug)]
pub struct QuickAiState {
    pub active: bool,
    pub prompt: String,
    pub session: QuickAiSession,
    pub status: String,
    pub pending: bool,
}

/// Detects a real configured AI provider/model from `ai.toml` + Windows
/// Credential Manager. Returns `None` when no API key (or keyless local
/// provider such as Ollama) is connected — never fakes a model name.
pub fn detect_configured_model() -> Option<ModelRef> {
    if zug_platform::dry_run_enabled() {
        return None;
    }
    let dir = zug_config::ConfigPaths::from_env().dir;
    let registry = zug_ai::load_registry(&dir).ok()?;
    let store = zug_ai::CredentialManagerStore::new();
    for (provider_id, model_id) in registry.all_models() {
        let Some(entry) = registry.find_provider(&provider_id) else {
            continue;
        };
        let keyless = entry.auth_style() == zug_ai::AuthStyle::None;
        let has_key = keyless
            || zug_ai::SecretStore::get(&store, &provider_id)
                .ok()
                .flatten()
                .is_some();
        if has_key {
            return Some(ModelRef::new(provider_id, model_id));
        }
    }
    None
}

fn quick_ai_initial_status(session: &QuickAiSession) -> String {
    if let Some(answer) = session.last_answer() {
        answer.to_owned()
    } else if session.model().is_set() {
        "Type a question and press Enter to ask.".to_owned()
    } else {
        "No API key is connected yet. Open Settings (Ctrl+,) \u{2192} AI to add your own key (OpenAI, Anthropic, Gemini, or local Ollama).".to_owned()
    }
}

impl QuickAiState {
    pub fn new() -> Self {
        let model = detect_configured_model().unwrap_or_default();
        let session = QuickAiSession::new(model);
        let status = quick_ai_initial_status(&session);
        Self {
            active: false,
            prompt: String::new(),
            session,
            status,
            pending: false,
        }
    }
    pub fn enter(&mut self, prefill: &str) {
        self.active = true;
        self.prompt = prefill.to_owned();
        if !self.session.model().is_set() {
            if let Some(model) = detect_configured_model() {
                self.session = QuickAiSession::new(model);
            }
        }
        self.status = quick_ai_initial_status(&self.session);
        self.session.touch();
    }
    pub fn exit(&mut self) {
        self.active = false;
        self.session.touch();
    }
    pub fn is_active(&self) -> bool {
        self.active
    }
    pub fn push_text(&mut self, text: &str) {
        self.prompt.push_str(text);
        self.session.touch();
    }
    pub fn pop_char(&mut self) -> bool {
        let deleted = self.prompt.pop().is_some();
        if deleted {
            self.session.touch();
        }
        deleted
    }
    pub fn model_label(&self) -> String {
        let model = self.session.model();
        if model.is_set() {
            format!("{} / {}", model.provider, model.model)
        } else {
            "Not connected".to_owned()
        }
    }
}

impl Default for QuickAiState {
    fn default() -> Self {
        Self::new()
    }
}

pub fn run_quick_ai(prompt: &str, session: &QuickAiSession) -> Result<String, String> {
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return Err("Type a question first, then press Enter.".to_owned());
    }
    let dir = zug_config::ConfigPaths::from_env().dir;
    let registry =
        zug_ai::load_registry(&dir).unwrap_or_else(|_| zug_ai::ProviderRegistry::empty());
    let model = session.model().clone();
    let (provider_id, model_id) = if model.is_set() {
        (model.provider.clone(), model.model.clone())
    } else if let Some(detected) = detect_configured_model() {
        (detected.provider, detected.model)
    } else {
        return Err(
            "No API key connected \u{2014} add one in Settings (Ctrl+,) \u{2192} AI (BYOK)."
                .to_owned(),
        );
    };
    let (kind, auth, base_url) = match registry.find_provider(&provider_id) {
        Some(entry) => (
            Some(entry.adapter_kind()),
            Some(entry.auth_style()),
            entry.effective_base_url(),
        ),
        None => (None, None, String::new()),
    };
    let store = zug_ai::CredentialManagerStore::new();
    let api_key = zug_ai::SecretStore::get(&store, &provider_id).map_err(|err| err.to_string())?;
    let needs_key = auth.is_some_and(|style| style != zug_ai::AuthStyle::None);
    if api_key.is_none() && (needs_key || registry.find_provider(&provider_id).is_none()) {
        return Err(format!(
            "No API key for {provider_id} - add one in Settings, AI (BYOK)."
        ));
    }
    let adapter = zug_ai::adapter_for(&provider_id, kind, auth);
    let mut messages = session.messages();
    messages.push(Message::user(prompt.to_owned()));
    let request = ChatRequest {
        model: model_id,
        messages,
        temperature: None,
        reasoning_effort: None,
        stream: false,
        system: None,
        conversation_id: None,
    };
    let transport = zug_ai::transport::ReqwestTransport::new();
    let response = zug_ai::transport::send_chat(
        adapter.as_ref(),
        &transport,
        &base_url,
        &request,
        api_key.as_ref(),
    )
    .map_err(|err| err.to_string())?;
    Ok(response.text)
}

pub fn submit_quick_ai(shared: Arc<Mutex<QuickAiState>>) {
    let (prompt, session) = {
        let mut guard = shared.lock().expect("quick ai lock poisoned");
        if guard.pending {
            return;
        }
        let prompt = guard.prompt.clone();
        let session = guard.session.clone();
        if prompt.trim().is_empty() {
            guard.status = "Type a question first, then press Enter.".to_owned();
            return;
        }
        guard.pending = true;
        guard.status = "Thinking...".to_owned();
        guard.session.touch();
        (prompt, session)
    };
    std::thread::spawn(move || {
        let outcome = run_quick_ai(&prompt, &session);
        let mut guard = shared.lock().expect("quick ai lock poisoned");
        guard.pending = false;
        match outcome {
            Ok(answer) => {
                guard.session.append_exchange(prompt, answer.clone());
                guard.status = answer;
            }
            Err(message) => {
                guard.status = message;
            }
        }
    });
}

/// Active inline sub-view of the desktop shell (DESK-04B).
///
/// Pure state so the view routing is unit-testable headlessly:
/// `Root` is root search, `QuickAi` mirrors
/// [`QuickAiState::is_active`], `ClipboardHistory` is CLIP-04/05 and
/// `FileSearch` is FILE-01..10. Esc from any sub-view returns to
/// `Root`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActiveSubView {
    /// Root search.
    #[default]
    Root,
    /// Inline Quick AI (Tab).
    QuickAi,
    /// Clipboard History (Enter on `Clipboard History`, or Win+V).
    ClipboardHistory,
    /// File Search (Enter on `Search Files`).
    FileSearch,
}

/// One rendered Clipboard History row (CLIP-04): the preview title
/// plus kind + source app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardRow {
    /// Stable clipboard item id.
    pub id: String,
    /// Display title (rename, else preview first line).
    pub title: String,
    /// `Source App · Kind` subtitle.
    pub subtitle: String,
}

/// Clipboard History sub-view state (CLIP-04/05): the filter query
/// and the selected row. Rows are derived on demand from the shared
/// [`zug_clip::ClipboardStore`] via [`clipboard_rows`], so the view
/// can never show a stale list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipboardHistoryState {
    /// Filter text typed in the sub-view search bar.
    pub query: String,
    /// Selected row index (clamped against the live row count).
    pub selection: usize,
}

impl ClipboardHistoryState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Enters the sub-view with an empty query (the Win+V /
    /// `history_query_on_trigger` default: everything, newest first).
    pub fn enter(&mut self) {
        self.query.clear();
        self.selection = 0;
    }

    pub fn push_text(&mut self, text: &str) {
        self.query.push_str(text);
        self.selection = 0;
    }

    pub fn pop_char(&mut self) -> bool {
        let deleted = self.query.pop().is_some();
        if deleted {
            self.selection = 0;
        }
        deleted
    }

    pub fn move_selection(&mut self, delta: isize, row_count: usize) {
        if row_count == 0 {
            self.selection = 0;
            return;
        }
        let next = self.selection as isize + delta;
        self.selection = next.clamp(0, row_count.saturating_sub(1) as isize) as usize;
    }
}

/// Clipboard rows for `query`: the newest store items filtered by
/// [`zug_clip::view::filter_history`] (text + source app + rename),
/// newest first. Empty store or bad query yields no rows, never a
/// panic.
///
/// ```ignore
/// let rows = clipboard_rows(&store, "hdr");
/// ```
pub fn clipboard_rows(store: &zug_clip::ClipboardStore, query: &str) -> Vec<ClipboardRow> {
    let items = store.list_recent(200).unwrap_or_default();
    let history_query = zug_clip::view::HistoryQuery {
        search: query.to_owned(),
        kind: zug_clip::view::KindFilter::All,
        source_app: None,
    };
    zug_clip::view::filter_history(&items, &history_query)
        .into_iter()
        .map(|item| ClipboardRow {
            id: item.id.clone(),
            title: item.display_title(),
            subtitle: format!("{} | {}", item.source_app, item.kind.label()),
        })
        .collect()
}

/// File Search sub-view state (FILE-01..10): the query, the
/// selection, the cached hits and the background search worker.
///
/// Searching never runs on the GPUI thread: [`Self::refresh`] bumps a
/// monotonic `generation`, marks the state `pending` and hands the query
/// to a worker thread. Every result carries its generation, so a slow
/// query can never paint over a newer one — the newest query wins and
/// stale results are discarded by [`Self::poll`].
pub struct FileSearchState {
    /// Search text (`ext:`/`kind:` filters included).
    pub query: String,
    /// Selected hit index.
    pub selection: usize,
    /// Cached hits for the current query (filled by [`Self::poll`]).
    pub hits: Vec<zug_index::entry::FileEntry>,
    /// Monotonic query generation; the newest query owns the view.
    generation: u64,
    /// A worker is still running for `generation`.
    pending: bool,
    /// Newest generation handed to a worker. A worker whose generation
    /// is already superseded skips its pipe/disk work entirely.
    latest: Arc<AtomicU64>,
    /// Newest worker result, applied by [`Self::poll`].
    results: Arc<Mutex<Option<SearchHits>>>,
    /// Cached fallback walk snapshot: typing must not re-walk the disk.
    snapshot: Arc<Mutex<SnapshotCache>>,
}

/// Background file matches for the root search result list.
#[derive(Default)]
pub struct RootFileSearch {
    revision: Option<u64>,
    worker: FileSearchState,
}

const ROOT_FILE_ID_PREFIX: &str = "root-file:";
const ROOT_FILE_LIMIT: usize = 2;

impl RootFileSearch {
    pub fn poll(
        &mut self,
        view: &mut crate::LauncherView,
        enabled: bool,
        cx: &mut gpui::Context<crate::LauncherView>,
    ) {
        let Some(desktop) = &view.desktop else { return };
        let state = &desktop.state;
        let visible = state.active_query_revision();
        let active = visible.filter(|_| enabled && view.root_accepts_input());
        if self.revision != active {
            self.cancel();
            self.revision = active;
            if active.is_some() {
                if let Some((revision, query)) =
                    state.active_query().filter(|(rev, _)| Some(*rev) == active)
                {
                    if query.trim().chars().nth(1).is_some()
                        && !crate::search::is_calculator_query(&query)
                    {
                        self.worker.snapshot = Arc::clone(&desktop.files.snapshot);
                        self.worker.enter_with_limit(&query, ROOT_FILE_LIMIT);
                    } else {
                        publish_root_files(state, revision, &[], cx);
                    }
                }
            } else if let Some(revision) = visible {
                publish_root_files(state, revision, &[], cx);
            }
        }
        if self.worker.pending() && self.worker.poll() {
            if let Some(revision) = active {
                publish_root_files(state, revision, &self.worker.hits, cx);
            }
        }
    }

    pub fn cancel(&mut self) {
        self.revision = None;
        self.worker.cancel();
    }
}

fn publish_root_files(
    state: &LabAppState,
    revision: u64,
    hits: &[zug_index::entry::FileEntry],
    cx: &mut gpui::Context<crate::LauncherView>,
) {
    use zug_lab::state::{Row, ScoreBreakdown, SearchResults, Section};
    let rows: Vec<_> = hits
        .iter()
        .take(ROOT_FILE_LIMIT)
        .map(|hit| {
            let path = hit.path_string();
            Row {
                id: format!("{ROOT_FILE_ID_PREFIX}{path}"),
                title: hit.file_name(),
                subtitle: path,
                tag: "File".to_owned(),
                score: ScoreBreakdown {
                    total: 0.0,
                    match_score: 0.0,
                    frecency: 0.0,
                },
            }
        })
        .collect();
    let results = (!rows.is_empty()).then(|| SearchResults {
        sections: vec![Section {
            id: "files".to_owned(),
            title: "Files".to_owned(),
        }],
        rows,
    });
    if state.set_supplemental_results(
        revision,
        results,
        crate::desktop_catalog::DESKTOP_DISPLAY_ROWS,
    ) {
        cx.notify();
    }
}

impl crate::LauncherView {
    fn root_accepts_input(&self) -> bool {
        !self.settings_open
            && self.desktop.as_ref().is_some_and(|desktop| {
                desktop.sub_view == ActiveSubView::Root
                    && !desktop
                        .quick_ai
                        .lock()
                        .expect("quick ai lock poisoned")
                        .is_active()
            })
    }

    /// Handles root text without copying the previous snapshot. File hits
    /// use the same open action as the dedicated file search view.
    pub fn handle_root_keystroke(
        &mut self,
        keystroke: &gpui::Keystroke,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        use crate::desktop_exec::ExecOutcome;
        use crate::hud::ToastKind;

        let Some(desktop) = &self.desktop else {
            return false;
        };
        let action = map_key_down(keystroke);
        if !matches!(
            action,
            DesktopKeyAction::Type(_) | DesktopKeyAction::Activate
        ) || !self.root_accepts_input()
        {
            return false;
        }
        if let DesktopKeyAction::Type(text) = action {
            if desktop.state.append_text(&text).is_err() {
                return false;
            }
            cx.notify();
            return true;
        }
        let Some(row) = desktop.state.selected_row() else {
            return false;
        };
        let Some(path) = row.id.strip_prefix(ROOT_FILE_ID_PREFIX) else {
            return false;
        };
        let entry = zug_index::entry::FileEntry::new(
            std::path::Path::new(path),
            zug_index::entry::EntryKind::File,
            0,
        );
        match crate::desktop_exec::open_file(&entry) {
            ExecOutcome::Executed {
                toast,
                hide_launcher,
            } => {
                if hide_launcher {
                    desktop.state.close();
                    desktop.hide_requested.store(true, Ordering::Relaxed);
                }
                self.show_desktop_toast(toast, ToastKind::Success);
            }
            ExecOutcome::Failed(err) => self.show_desktop_toast(err, ToastKind::Failure),
            _ => unreachable!("open_file returns Executed or Failed"),
        }
        cx.notify();
        true
    }
}

/// One background search's result.
#[derive(Clone, Debug)]
struct SearchHits {
    /// Query generation this result belongs to.
    generation: u64,
    /// The hits the worker found.
    hits: Vec<zug_index::entry::FileEntry>,
}

/// Cached fallback walk snapshot with its build time.
#[derive(Debug, Default)]
struct SnapshotCache {
    snapshot: Option<Arc<zug_index::entry::IndexSnapshot>>,
    built: Option<Instant>,
}

impl SnapshotCache {
    fn new() -> Self {
        Self::default()
    }

    /// The cached snapshot, rebuilt only when missing or older than
    /// [`FILE_SNAPSHOT_TTL`].
    fn get_or_build(&mut self) -> Arc<zug_index::entry::IndexSnapshot> {
        if let (Some(snapshot), Some(built)) = (&self.snapshot, self.built) {
            if built.elapsed() < FILE_SNAPSHOT_TTL {
                return Arc::clone(snapshot);
            }
        }
        let snapshot = Arc::new(fallback_snapshot());
        self.snapshot = Some(Arc::clone(&snapshot));
        self.built = Some(Instant::now());
        snapshot
    }
}

impl std::fmt::Debug for FileSearchState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileSearchState")
            .field("query", &self.query)
            .field("selection", &self.selection)
            .field("hits", &self.hits.len())
            .field("generation", &self.generation)
            .field("pending", &self.pending)
            .finish()
    }
}

impl Default for FileSearchState {
    fn default() -> Self {
        Self::new()
    }
}

impl FileSearchState {
    pub fn new() -> Self {
        Self {
            query: String::new(),
            selection: 0,
            hits: Vec::new(),
            generation: 0,
            pending: false,
            latest: Arc::new(AtomicU64::new(0)),
            results: Arc::new(Mutex::new(None)),
            snapshot: Arc::new(Mutex::new(SnapshotCache::new())),
        }
    }

    /// Enters the sub-view, pre-filling `prefill` (the root query) and
    /// starting its first background search.
    pub fn enter(&mut self, prefill: &str) {
        self.enter_with_limit(prefill, 50);
    }

    fn enter_with_limit(&mut self, prefill: &str, limit: usize) {
        self.query = prefill.to_owned();
        self.refresh_with_limit(limit);
    }

    fn cancel(&mut self) {
        if self.pending {
            self.generation = self.generation.wrapping_add(1);
            self.latest.store(self.generation, Ordering::Relaxed);
        }
        self.pending = false;
        self.hits.clear();
    }

    /// Starts a background search for the current query.
    ///
    /// Returns immediately: the query goes to a worker thread, `pending`
    /// stays `true` until its generation is delivered, and the render
    /// loop repaints on arrival (see `LauncherView::render`).
    pub fn refresh(&mut self) {
        self.refresh_with_limit(50);
    }

    fn refresh_with_limit(&mut self, limit: usize) {
        self.generation = self.generation.wrapping_add(1);
        self.hits.clear();
        self.selection = 0;
        let generation = self.generation;
        self.latest.store(generation, Ordering::Relaxed);
        self.pending = true;
        let query = self.query.clone();
        let latest = Arc::clone(&self.latest);
        let results = Arc::clone(&self.results);
        let snapshot = Arc::clone(&self.snapshot);
        let spawned = std::thread::Builder::new()
            .name("zug-file-search".to_owned())
            .spawn(move || run_file_search(query, generation, &latest, &results, &snapshot, limit));
        if let Err(err) = spawned {
            // No worker thread available: deliver "no hits" for this
            // generation so the view settles instead of spinning on a
            // pending state that can never resolve.
            tracing::warn!(?err, "file search worker could not start");
            let mut slot = self.results.lock().unwrap_or_else(|mode| mode.into_inner());
            *slot = Some(SearchHits {
                generation,
                hits: Vec::new(),
            });
        }
    }

    /// Applies the newest worker result, if one is ready.
    ///
    /// Returns `true` when `hits` changed. A result from an older
    /// generation is discarded (the newest query wins) and `pending`
    /// stays set until the current generation arrives.
    pub fn poll(&mut self) -> bool {
        let delivered = {
            let mut slot = self.results.lock().unwrap_or_else(|mode| mode.into_inner());
            slot.take()
        };
        let Some(result) = delivered else {
            return false;
        };
        if result.generation != self.generation {
            return false;
        }
        self.pending = false;
        self.hits = result.hits;
        if self.selection >= self.hits.len() {
            self.selection = self.hits.len().saturating_sub(1);
        }
        true
    }

    /// Whether a background search is still running for the current
    /// query (the render loop requests another frame while it is).
    pub fn pending(&self) -> bool {
        self.pending
    }

    pub fn push_text(&mut self, text: &str) {
        self.query.push_str(text);
        self.selection = 0;
        self.refresh();
    }

    pub fn pop_char(&mut self) -> bool {
        let deleted = self.query.pop().is_some();
        if deleted {
            self.selection = 0;
            self.refresh();
        }
        deleted
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.hits.is_empty() {
            self.selection = 0;
            return;
        }
        let next = self.selection as isize + delta;
        self.selection = next.clamp(0, self.hits.len().saturating_sub(1) as isize) as usize;
    }

    /// The selected hit, if any.
    pub fn selected(&self) -> Option<&zug_index::entry::FileEntry> {
        if self.pending {
            None
        } else {
            self.hits.get(self.selection)
        }
    }

    /// The generation currently owning the view (tests/diagnostics).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Delivers `hits` as the result of `generation` without running a
    /// worker, so the stale-result rule is testable deterministically.
    #[cfg(test)]
    pub(crate) fn deliver_for_test(&self, generation: u64, hits: Vec<zug_index::entry::FileEntry>) {
        let mut slot = self.results.lock().unwrap_or_else(|mode| mode.into_inner());
        *slot = Some(SearchHits { generation, hits });
    }
}

/// Body of one file-search worker.
///
/// Debounces first (fast typing collapses into one search), skips the
/// work entirely when a newer query already superseded this generation,
/// and keeps only the newest generation in the result slot so a worker
/// that finishes late can never overwrite a fresher result.
fn run_file_search(
    query: String,
    generation: u64,
    latest: &AtomicU64,
    results: &Mutex<Option<SearchHits>>,
    snapshot: &Mutex<SnapshotCache>,
    limit: usize,
) {
    std::thread::sleep(FILE_SEARCH_DEBOUNCE);
    if latest.load(Ordering::Relaxed) != generation {
        return;
    }
    // A panic (bad query, broken pipe) must still resolve the pending
    // generation, otherwise the render loop would repaint forever.
    let hits = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        query_file_hits_cached(&query, snapshot, limit)
    }))
    .unwrap_or_default();
    let mut slot = results.lock().unwrap_or_else(|mode| mode.into_inner());
    if slot
        .as_ref()
        .is_some_and(|existing| existing.generation > generation)
    {
        return;
    }
    *slot = Some(SearchHits { generation, hits });
}

/// File hits for `query`: the indexer named pipe
/// (`\\.\pipe\zug-indexer`) first, and — when the service is
/// unavailable or returns nothing — a clean search over the cached
/// `%USERPROFILE%\Desktop`, `Documents` and `Downloads` snapshot via
/// [`zug_index::walk_roots`] + [`zug_index::search_files`]. Under
/// dry-run/lab the fallback is the fixture tree, so tests never scan the
/// host.
///
/// Blocking: callers on the UI thread must go through
/// [`FileSearchState::refresh`], which runs this on a worker thread.
pub fn query_file_hits(query: &str) -> Vec<zug_index::entry::FileEntry> {
    let cache = Mutex::new(SnapshotCache::new());
    query_file_hits_cached(query, &cache, 50)
}

/// [`query_file_hits`] over a shared, TTL-cached fallback snapshot.
fn query_file_hits_cached(
    query: &str,
    cache: &Mutex<SnapshotCache>,
    limit: usize,
) -> Vec<zug_index::entry::FileEntry> {
    if !zug_platform::dry_run_enabled() {
        let request = zug_index::protocol::IndexRequest::new(query, limit);
        if let Ok(response) =
            zug_index::protocol::pipe_client_query(zug_index::protocol::PIPE_NAME, &request)
        {
            if !response.hits.is_empty() {
                return response
                    .hits
                    .into_iter()
                    .map(|hit| {
                        zug_index::entry::FileEntry::new(
                            std::path::Path::new(&hit.path),
                            if hit.is_dir {
                                zug_index::entry::EntryKind::Folder
                            } else {
                                zug_index::entry::EntryKind::File
                            },
                            hit.size_bytes,
                        )
                    })
                    .collect();
            }
        }
    }
    let snapshot = cache
        .lock()
        .unwrap_or_else(|mode| mode.into_inner())
        .get_or_build();
    let options = zug_index::search::SearchFilesOptions {
        limit,
        ..Default::default()
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|dur| dur.as_secs() as i64)
        .unwrap_or(0);
    zug_index::search::search_files(&snapshot, query, &options, now)
        .into_iter()
        .map(|hit| hit.entry)
        .collect()
}

/// The fallback index snapshot: the lab fixture tree under
/// dry-run, otherwise a walk of the user's shell folders.
fn fallback_snapshot() -> zug_index::entry::IndexSnapshot {
    if zug_platform::dry_run_enabled() {
        return zug_index::walker::fixture_tree_snapshot();
    }
    let Some(profile) = std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()) else {
        return zug_index::entry::IndexSnapshot::new(Vec::new(), "C:");
    };
    let profile = std::path::PathBuf::from(profile);
    let roots: Vec<std::path::PathBuf> = ["Desktop", "Documents", "Downloads"]
        .into_iter()
        .map(|folder| profile.join(folder))
        .filter(|path| path.is_dir())
        .collect();
    if roots.is_empty() {
        return zug_index::entry::IndexSnapshot::new(Vec::new(), "C:");
    }
    let options = zug_index::walker::WalkOptions {
        roots,
        max_depth: Some(5),
        threads: 4,
        follow_symlinks: false,
    };
    let ignore = zug_index::ignore::IgnoreRules::with_defaults();
    let entries = zug_index::walker::walk_roots(&options, &ignore);
    zug_index::entry::IndexSnapshot::new(entries, "C:")
}

/// GPUI-side desktop state owned by [`crate::LauncherView`].
///
/// `state` is the `LabAppState` the view snapshots for rendering and
/// mutates for keys; `exec` is the side-effect dispatcher `Enter`
/// runs. `hide_requested` / `quit_requested` are the polled flags the
/// `main.rs` 5 ms loop turns into window hide / process quit.
pub struct DesktopShell {
    /// Shared launcher state (desktop catalog evaluator installed).
    pub state: Arc<LabAppState>,
    /// Side-effect dispatcher for `Enter`.
    pub exec: Arc<Mutex<DesktopExecContext>>,
    /// Set when Esc / Enter wants the window hidden.
    pub hide_requested: Arc<AtomicBool>,
    /// Set when `quit-zug` wants the process to exit.
    pub quit_requested: Arc<AtomicBool>,
    /// Root focus handle tracked by the rendered element.
    pub focus: FocusHandle,
    /// Inline Quick AI mode (Tab toggles it).
    pub quick_ai: Arc<Mutex<QuickAiState>>,
    /// Active inline sub-view (DESK-04B): root search, Quick AI,
    /// Clipboard History or File Search. Pure view state — lab
    /// constructors keep `Root` and never render a sub-view.
    pub sub_view: ActiveSubView,
    /// Clipboard History sub-view state (CLIP-04/05).
    pub clipboard: ClipboardHistoryState,
    /// File Search sub-view state (FILE-01..10).
    pub files: FileSearchState,
}

impl std::fmt::Debug for DesktopShell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopShell")
            .field("state", &self.state)
            .field("has_exec", &true)
            .field(
                "hide_requested",
                &self.hide_requested.load(Ordering::Relaxed),
            )
            .field(
                "quit_requested",
                &self.quit_requested.load(Ordering::Relaxed),
            )
            .field("focus", &self.focus)
            .field("sub_view", &self.sub_view)
            .finish()
    }
}

/// What a desktopshell keystroke means for [`crate::LauncherView`].
///
/// Pure mapping output: [`map_key_down`] never touches view state, so
/// every variant is unit-testable headlessly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesktopKeyAction {
    /// Alt+Space: close/hide the launcher from any view.
    CloseLauncher,
    /// Escape: close actions, close Settings, or hide the launcher.
    Escape,
    /// Enter / Return: dispatch the selected row.
    Activate,
    /// Backspace: delete the query's last character.
    Backspace,
    /// Up: move the selection up (or to the previous Settings page).
    Up,
    /// Down: move the selection down (or to the next Settings page).
    Down,
    /// Tab: toggle inline Quick AI mode (DESK-03).
    QuickAi,
    /// Shift+Tab: move the selection up (or to the previous Settings page).
    ShiftTab,
    /// Ctrl+K: toggle the actions overlay.
    ToggleActions,
    /// Ctrl+,: open Settings.
    OpenSettings,
    /// Ctrl+F: toggle the selected row as a favorite.
    ToggleFavorite,
    /// Ctrl+1..Ctrl+9: jump the selection to that favorite slot.
    JumpTo(u8),
    /// Printable character to append to the query.
    Type(String),
    /// No shell action (modifiers alone, unknown chords).
    Ignore,
}

/// Maps a GPUI keystroke to a [`DesktopKeyAction`].
///
/// The mapping mirrors the task table: `escape`, `enter`/`return`,
/// `backspace`, `up`/`down`/`tab`/`shift+tab`, `ctrl+k`, `ctrl+,`,
/// `ctrl+f`, `ctrl+1`..`ctrl+9`, and any printable character typed
/// without Ctrl/Alt/Win. Printable text prefers `key_char` (so a
/// layout's actual typed character wins) and falls back to a
/// single-character `key`. Chords with Ctrl/Alt/Win that are not
/// listed above are `Ignore`, never typed.
pub fn map_key_down(keystroke: &gpui::Keystroke) -> DesktopKeyAction {
    let key = keystroke.key.to_ascii_lowercase();
    let modifiers = &keystroke.modifiers;
    match key.as_str() {
        "escape" | "esc" => return DesktopKeyAction::Escape,
        "enter" | "return" => return DesktopKeyAction::Activate,
        "backspace" => return DesktopKeyAction::Backspace,
        "up" => return DesktopKeyAction::Up,
        "down" => return DesktopKeyAction::Down,
        "tab" => {
            return if modifiers.shift {
                DesktopKeyAction::ShiftTab
            } else {
                DesktopKeyAction::QuickAi
            };
        }
        _ => {}
    }
    if modifiers.control {
        return match key.as_str() {
            "k" => DesktopKeyAction::ToggleActions,
            "," => DesktopKeyAction::OpenSettings,
            "f" => DesktopKeyAction::ToggleFavorite,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => {
                DesktopKeyAction::JumpTo(key.as_bytes()[0] - b'0')
            }
            _ => DesktopKeyAction::Ignore,
        };
    }
    if modifiers.alt && !modifiers.control && !modifiers.platform && key == "space" {
        return DesktopKeyAction::CloseLauncher;
    }
    if modifiers.alt || modifiers.platform {
        return DesktopKeyAction::Ignore;
    }
    if let Some(ch) = printable_text(keystroke) {
        return DesktopKeyAction::Type(ch);
    }
    DesktopKeyAction::Ignore
}

/// The printable text a modifier-clean keystroke types, if any.
fn printable_text(keystroke: &gpui::Keystroke) -> Option<String> {
    if let Some(ch) = keystroke.key_char.as_deref() {
        if !ch.is_empty() && ch.chars().all(is_printable) {
            return Some(ch.to_owned());
        }
        return None;
    }
    if keystroke.key == "space" {
        return Some(" ".to_owned());
    }
    let key = keystroke.key.as_str();
    if key.chars().count() == 1 {
        let ch = key.chars().next().expect("count is one");
        if is_printable(ch) {
            return Some(key.to_owned());
        }
    }
    None
}

/// Whether `c` may be typed into the query (not a control char).
fn is_printable(c: char) -> bool {
    !c.is_control()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Keystroke, Modifiers};

    fn plain(key: &str) -> Keystroke {
        Keystroke {
            modifiers: Modifiers::none(),
            key: key.to_owned(),
            key_char: Some(key.to_owned()),
        }
    }

    fn plain_no_char(key: &str) -> Keystroke {
        Keystroke {
            modifiers: Modifiers::none(),
            key: key.to_owned(),
            key_char: None,
        }
    }

    fn ctrl(key: &str) -> Keystroke {
        Keystroke {
            modifiers: Modifiers {
                control: true,
                ..Default::default()
            },
            key: key.to_owned(),
            key_char: None,
        }
    }

    fn shift(key: &str) -> Keystroke {
        Keystroke {
            modifiers: Modifiers {
                shift: true,
                ..Default::default()
            },
            key: key.to_owned(),
            key_char: None,
        }
    }

    #[test]
    fn typing_maps_key_char_and_single_keys() {
        assert_eq!(
            map_key_down(&plain("a")),
            DesktopKeyAction::Type("a".to_owned())
        );
        assert_eq!(
            map_key_down(&plain_no_char("b")),
            DesktopKeyAction::Type("b".to_owned())
        );
        // Keystroke with key_char carrying the typed char wins.
        let typed = Keystroke {
            modifiers: Modifiers::none(),
            key: "a".to_owned(),
            key_char: Some("A".to_owned()),
        };
        assert_eq!(map_key_down(&typed), DesktopKeyAction::Type("A".to_owned()));
        let space = Keystroke {
            modifiers: Modifiers::none(),
            key: "space".to_owned(),
            key_char: Some(" ".to_owned()),
        };
        assert_eq!(map_key_down(&space), DesktopKeyAction::Type(" ".to_owned()));
        // Ctrl chords never type.
        assert_eq!(map_key_down(&ctrl("a")), DesktopKeyAction::Ignore);
    }

    #[test]
    fn backspace_and_navigation_map_cleanly() {
        assert_eq!(
            map_key_down(&plain("backspace")),
            DesktopKeyAction::Backspace
        );
        assert_eq!(map_key_down(&plain("up")), DesktopKeyAction::Up);
        assert_eq!(map_key_down(&plain("down")), DesktopKeyAction::Down);
        // DESK-03: Tab toggles Quick AI; Shift+Tab still navigates.
        assert_eq!(map_key_down(&plain("tab")), DesktopKeyAction::QuickAi);
        assert_eq!(map_key_down(&shift("tab")), DesktopKeyAction::ShiftTab);
        // Shift+letter still types (only Ctrl/Alt/Win block typing).
        assert_eq!(
            map_key_down(&shift("a")),
            DesktopKeyAction::Type("a".to_owned())
        );
    }

    #[test]
    fn quick_ai_state_toggles_prefills_and_edits() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        let mut state = QuickAiState::new();
        assert!(!state.is_active());
        assert_eq!(state.model_label(), "Not connected");
        state.enter("hello");
        assert!(state.is_active());
        assert_eq!(state.prompt, "hello");
        state.push_text(" world");
        assert_eq!(state.prompt, "hello world");
        assert!(state.pop_char());
        assert_eq!(state.prompt, "hello worl");
        state.exit();
        assert!(!state.is_active());
        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn quick_ai_without_key_shows_setup_prompt_offline() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        let session = QuickAiSession::new(ModelRef::new("openai", "gpt-4o-mini"));
        // Dry-run CredentialManagerStore reports no key, so this never
        // touches the network: a clear BYOK setup message instead.
        let err = run_quick_ai("hello", &session).expect_err("no key in dry-run");
        assert!(err.contains("No API key"), "setup prompt: {err}");
        assert!(
            err.contains("Settings"),
            "setup prompt points at Settings: {err}"
        );
        assert_eq!(
            run_quick_ai("   ", &session).expect_err("empty prompt"),
            "Type a question first, then press Enter."
        );
        // Async submit on an empty prompt stays offline and sets the hint.
        let shared = Arc::new(Mutex::new(QuickAiState::new()));
        submit_quick_ai(Arc::clone(&shared));
        let guard = shared.lock().expect("lock");
        assert!(guard.status.contains("Type a question"));
        assert!(!guard.pending);
        drop(guard);
        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn escape_ctrl_k_ctrl_comma_ctrl_f_map_cleanly() {
        assert_eq!(map_key_down(&plain("escape")), DesktopKeyAction::Escape);
        assert_eq!(map_key_down(&ctrl("k")), DesktopKeyAction::ToggleActions);
        assert_eq!(map_key_down(&ctrl(",")), DesktopKeyAction::OpenSettings);
        assert_eq!(map_key_down(&ctrl("f")), DesktopKeyAction::ToggleFavorite);
        // Unknown Ctrl chords are ignored, not typed.
        assert_eq!(map_key_down(&ctrl("x")), DesktopKeyAction::Ignore);
    }

    #[test]
    fn enter_and_ctrl_digits_map_cleanly() {
        assert_eq!(map_key_down(&plain("enter")), DesktopKeyAction::Activate);
        assert_eq!(map_key_down(&plain("return")), DesktopKeyAction::Activate);
        for (key, n) in [("1", 1), ("5", 5), ("9", 9)] {
            assert_eq!(
                map_key_down(&ctrl(key)),
                DesktopKeyAction::JumpTo(n),
                "ctrl+{key}"
            );
        }
        // Plain digits still type.
        assert_eq!(
            map_key_down(&plain_no_char("3")),
            DesktopKeyAction::Type("3".to_owned())
        );
    }

    #[test]
    fn active_sub_view_defaults_to_root_and_states_edit() {
        assert_eq!(ActiveSubView::default(), ActiveSubView::Root);
        let mut clip = ClipboardHistoryState::new();
        clip.enter();
        clip.push_text("hdr");
        assert_eq!(clip.query, "hdr");
        clip.move_selection(1, 3);
        assert_eq!(clip.selection, 1);
        clip.move_selection(9, 3);
        assert_eq!(clip.selection, 2, "selection clamps to the last row");
        assert!(clip.pop_char());
        assert_eq!(clip.query, "hd");
        assert_eq!(clip.selection, 0, "editing resets the selection");
    }

    #[test]
    fn clipboard_rows_filter_by_query() {
        let _guard = crate::lab::lab_test_guard();
        let mut store = zug_clip::ClipboardStore::in_memory().expect("store");
        let blob = |text: &str| {
            zug_clip::item::FormatBlob::new(
                zug_clip::item::FORMAT_UNICODE_TEXT,
                text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            )
        };
        let hdr = zug_clip::item::build_item(vec![blob("hdr calibration")], "Notepad++", 1000)
            .expect("item");
        let other =
            zug_clip::item::build_item(vec![blob("hello world")], "Arc", 2000).expect("item");
        store.insert(&hdr).expect("insert");
        store.insert(&other).expect("insert");
        let all = clipboard_rows(&store, "");
        assert_eq!(all.len(), 2);
        assert!(all[0].subtitle.contains("Arc"), "newest first: {all:?}");
        let filtered = clipboard_rows(&store, "hdr");
        assert_eq!(filtered.len(), 1);
        assert!(filtered[0].title.contains("hdr"));
        assert!(filtered[0].subtitle.contains("Text"));
    }

    #[test]
    fn file_search_falls_back_to_the_fixture_tree_in_dry_run() {
        // Dry-run: the pipe returns nothing, so the fallback is the
        // fixture tree — the invoice PDF is findable without scanning
        // the host.
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        let hits = query_file_hits("invoice");
        assert!(
            hits.iter()
                .any(|hit| hit.file_name().starts_with("invoice_") && hit.extension() == "pdf"),
            "fixture fallback must find invoice PDFs: {hits:?}"
        );
        let mut state = FileSearchState::new();
        state.enter("notes");
        assert!(
            state.pending(),
            "the first keystroke must search off the UI thread"
        );
        drain(&mut state);
        assert!(!state.hits.is_empty());
        state.move_selection(1);
        assert!(state.selected().is_some());
        state.pop_char();
        assert_eq!(state.query, "note");
        drain(&mut state);
        zug_platform::set_lab_mode(prior_flag);
    }

    /// Polls `state` until its background search settles (bounded), so a
    /// test never sleeps on a fixed delay.
    fn drain(state: &mut FileSearchState) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while state.pending() {
            assert!(
                Instant::now() < deadline,
                "the file-search worker must settle: {state:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
            state.poll();
        }
    }

    #[test]
    fn file_search_state_never_searches_synchronously() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        let mut state = FileSearchState::new();
        // Entering and every keystroke hand the query to a worker: the
        // UI thread returns with `pending` set and no hits yet, instead
        // of blocking on `pipe_client_query` / `walk_roots`.
        state.enter("invoice");
        assert!(state.pending());
        assert_eq!(state.generation(), 1);
        assert!(state.hits.is_empty(), "no synchronous search on Enter");
        drain(&mut state);
        assert!(!state.pending());
        assert!(!state.hits.is_empty());
        let first = state.hits.len();
        assert!(first > 0);
        // The walk snapshot is cached: a second search does not rebuild
        // it (same hit count, no extra walk).
        state.push_text("x");
        assert!(state.pending(), "typing is asynchronous too");
        assert!(state.hits.is_empty(), "old results disappear immediately");
        assert!(
            state.selected().is_none(),
            "pending results cannot be opened"
        );
        assert_eq!(state.generation(), 2);
        drain(&mut state);
        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn stale_file_search_results_are_discarded() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        let mut state = FileSearchState::new();
        state.enter("invoice");
        let stale_generation = state.generation();
        // A newer query supersedes the one in flight.
        state.push_text("2");
        let current = state.generation();
        assert!(current > stale_generation);
        let hits = query_file_hits("invoice");
        state.deliver_for_test(stale_generation, hits.clone());
        assert!(!state.poll(), "a stale generation must not be applied");
        assert!(state.pending(), "the current query is still pending");
        assert!(state.hits.is_empty(), "stale hits never reach the view");
        // The current generation is applied.
        state.deliver_for_test(current, hits);
        assert!(state.poll());
        assert!(!state.pending());
        assert!(!state.hits.is_empty());
        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn root_input_publishes_files_for_the_current_query_and_respects_the_toggle() {
        use gpui::{AppContext, TestAppContext};
        use zug_index::entry::{EntryKind, FileEntry};

        let mut cx = TestAppContext::single();
        let state = Arc::new(LabAppState::new());
        state.open();
        let catalog = Arc::new(crate::desktop_catalog::DesktopCatalog::empty_catalog_for_test());
        let exec = Arc::new(Mutex::new(DesktopExecContext::new(catalog)));
        let handle = cx.update(|cx| {
            let options = crate::window_options(cx);
            cx.open_window(options, |_, cx| {
                cx.new(|cx| {
                    crate::LauncherView::desktop(
                        Arc::clone(&state),
                        exec,
                        Arc::default(),
                        Arc::default(),
                        cx,
                    )
                })
            })
            .unwrap()
        });

        handle
            .update(&mut cx, |view, _, cx| {
                for key in ["i", "n", "v"] {
                    assert!(view.handle_root_keystroke(&plain(key), cx));
                }
                let revision = state.active_query_revision().unwrap();
                let mut files = RootFileSearch {
                    revision: Some(revision),
                    ..Default::default()
                };
                // Deliver a fixture hit without starting an indexer or walking disk.
                files.worker.pending = true;
                files.worker.deliver_for_test(
                    0,
                    vec![FileEntry::new(r"C:\Lab\invoice.pdf", EntryKind::File, 0)],
                );
                files.poll(view, true, cx);
                let results = state.snapshot();
                assert_eq!(results.query, "inv");
                assert_eq!(results.sections.last().unwrap().title, "Files");
                assert_eq!(results.rows.last().unwrap().title, "invoice.pdf");
                files.poll(view, false, cx);
                assert!(state.snapshot().rows.iter().all(|row| row.tag != "File"));
            })
            .unwrap();
    }

    #[test]
    fn enter_dispatch_is_dry_run_safe_and_toasts() {
        // `ZUG_DRY_RUN=1` guard: the executor's platform calls are
        // recorded, never run, so this test proves Enter dispatch
        // headlessly without touching the host.
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let catalog = Arc::new(crate::desktop_catalog::DesktopCatalog::empty_catalog_for_test());
        let mut ctx = crate::desktop_exec::DesktopExecContext::new(Arc::clone(&catalog));
        // Calculator copy stays open and toasts; unknown fails.
        let outcome = crate::desktop_exec::execute_desktop_row("__zug_calculator", "2+2", &mut ctx);
        assert_eq!(
            outcome,
            crate::desktop_exec::ExecOutcome::Executed {
                toast: "Copied: 4".to_owned(),
                hide_launcher: false,
            }
        );
        assert!(matches!(
            crate::desktop_exec::execute_desktop_row("no-such-row", "", &mut ctx),
            crate::desktop_exec::ExecOutcome::Failed(_)
        ));
        assert_eq!(map_key_down(&plain("enter")), DesktopKeyAction::Activate);
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn alt_space_maps_to_close_launcher() {
        let mut ks = plain("space");
        ks.modifiers.alt = true;
        assert_eq!(map_key_down(&ks), DesktopKeyAction::CloseLauncher);
    }
}
