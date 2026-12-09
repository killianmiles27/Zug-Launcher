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
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::FocusHandle;
use zug_ai::structured::{parse_ui_blocks, UiBlock};
use zug_ai::{ChatRequest, Message, ModelRef, QuickAiSession};
use zug_lab::LabAppState;

use crate::desktop_exec::DesktopExecContext;
use crate::indexer_client::{IndexerClient, IndexerStatus};

/// How long a `walk_roots` fallback snapshot is reused before it is
/// rebuilt (FILE-01..10). The indexer pipe is the primary source; this
/// only bounds how stale the fallback can get, and it is what stops
/// every keystroke from re-walking the disk. Expiry is
/// stale-while-revalidate: the expired snapshot still answers the
/// keystroke that crossed the boundary, and one background thread
/// rebuilds behind it.
const FILE_SNAPSHOT_TTL: Duration = Duration::from_secs(60);

/// Debounce before a file-search worker touches the pipe/disk, so fast
/// typing collapses into a single search and only the newest query runs.
///
/// This is a *coalescing* delay inside the one long-lived
/// [`spawn_file_search_worker`] thread: a keystroke never spawns a thread
/// and never sleeps on the UI thread.
const FILE_SEARCH_DEBOUNCE: Duration = Duration::from_millis(35);

/// Web search grounding mode for Quick AI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WebSearchMode {
    /// Automatically search the web when the prompt asks for live/current info.
    #[default]
    Auto,
    /// Always ground the next prompt with a live web search.
    On,
    /// Never run web search.
    Off,
}

impl WebSearchMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Web: Auto",
            Self::On => "Web: On",
            Self::Off => "Web: Off",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::On,
            Self::On => Self::Off,
            Self::Off => Self::Auto,
        }
    }
}

/// One pending attachment queued for the next Quick AI turn.
#[derive(Clone, Debug)]
pub enum PendingAttachment {
    Image {
        label: String,
        mime: String,
        bytes: Vec<u8>,
    },
    File {
        label: String,
        path: String,
        text: String,
    },
}

impl PendingAttachment {
    pub fn label(&self) -> &str {
        match self {
            Self::Image { label, .. } | Self::File { label, .. } => label,
        }
    }
}

/// One completed Quick AI conversation turn (with optional web citations).
#[derive(Clone, Debug)]
pub struct QuickAiTurn {
    pub user: String,
    pub assistant: String,
    pub blocks: Vec<UiBlock>,
    pub model: ModelRef,
    pub citations: Vec<zug_ai::web_live::WebCitation>,
    pub had_image: bool,
}

#[derive(Debug, Default)]
pub struct QuickAiSignals {
    pub screen_capture_requested: AtomicBool,
    pub stream_updated: AtomicBool,
}

/// Inline Quick AI mode (DESK-03): Tab from root search toggles it, pre-filling
/// prompt from the typed query. Persists across close/reopen for a configurable
/// inactivity timeout (5 min default), supports attachments, auto screen capture,
/// live web grounding, model switching, and transcript export.
#[derive(Clone, Debug)]
pub struct QuickAiState {
    pub active: bool,
    pub prompt: String,
    pub session: QuickAiSession,
    pub turns: Arc<Vec<QuickAiTurn>>,
    pub attachments: Vec<PendingAttachment>,
    pub web_mode: WebSearchMode,
    pub model_picker_open: bool,
    available_models: Arc<[ModelRef]>,
    pub status: String,
    pub notice: Option<String>,
    pub pending: bool,
    /// Monotonic request counter. Incremented by [`QuickAiState::reset_chat`]
    /// (Ctrl+N); an in-flight stream compares it and drops its result when a
    /// newer chat superseded it, so an old answer can never land in the
    /// fresh conversation.
    pub request_id: u64,
    /// One-shot guard for an explicit screen capture: a request is made at
    /// most once per prompt, so a failed capture cannot loop.
    pub capture_attempted: bool,
    pub streaming_prompt: String,
    pub streaming_text: String,
    pub streaming_had_image: bool,
    pub scroll_to_bottom_seq: u64,
    pub last_activity: Instant,
    pub timeout_secs: u64,
    pub signals: Arc<QuickAiSignals>,
}

fn load_ai_registry() -> zug_ai::ProviderRegistry {
    if zug_platform::dry_run_enabled() {
        return zug_ai::ProviderRegistry::empty();
    }
    let dir = zug_config::ConfigPaths::from_env().dir;
    zug_ai::load_registry(&dir).unwrap_or_else(|_| zug_ai::ProviderRegistry::empty())
}

/// Detects the default (or first enabled + connected) AI provider/model from
/// `providers.toml` + Windows Credential Manager.
fn configured_model(registry: &zug_ai::ProviderRegistry) -> Option<ModelRef> {
    if zug_platform::dry_run_enabled() {
        return None;
    }
    let store = zug_ai::CredentialManagerStore::new();
    connected_default_model(registry, &store).or_else(|| connected_models(registry, &store).next())
}

fn provider_has_auth(
    store: &impl zug_ai::SecretStore,
    provider_id: &str,
    entry: Option<&zug_ai::ProviderEntry>,
) -> bool {
    entry.is_some_and(|entry| entry.auth_style() == zug_ai::AuthStyle::None)
        || store.get(provider_id).ok().flatten().is_some()
}

fn connected_default_model(
    registry: &zug_ai::ProviderRegistry,
    store: &impl zug_ai::SecretStore,
) -> Option<ModelRef> {
    let provider_id = registry.default_provider.as_deref()?;
    let model_id = registry.default_model.as_deref()?;
    provider_has_auth(store, provider_id, registry.find_provider(provider_id))
        .then(|| ModelRef::new(provider_id, model_id))
}

fn connected_models<'a>(
    registry: &'a zug_ai::ProviderRegistry,
    store: &'a impl zug_ai::SecretStore,
) -> impl Iterator<Item = ModelRef> + 'a {
    registry
        .providers
        .iter()
        .filter_map(move |entry| {
            let provider_id = entry.effective_id();
            (entry.models.iter().any(|model| model.enabled)
                && provider_has_auth(store, &provider_id, Some(entry)))
            .then_some((provider_id, &entry.models))
        })
        .flat_map(|(provider_id, models)| {
            models
                .iter()
                .filter(|model| model.enabled)
                .map(move |model| ModelRef::new(&provider_id, &model.id))
        })
}

fn quick_ai_initial_status(session: &QuickAiSession) -> String {
    if let Some(answer) = session.last_answer() {
        answer.to_owned()
    } else if session.model().is_set() {
        "Type a question and press Enter to ask.".to_owned()
    } else {
        "No AI provider connected yet. Open Settings (Ctrl+,) \u{2192} AI to add OpenCode Go, OpenRouter, ChatGPT Sub, Ollama, Anthropic, Mistral, Command Code, or any OpenAI-compatible key.".to_owned()
    }
}

impl QuickAiState {
    pub fn new() -> Self {
        // Quick AI is created with the hidden launcher. Load its providers
        // when the user actually enters the view.
        let session = QuickAiSession::new(ModelRef::default());
        let status = quick_ai_initial_status(&session);
        Self {
            active: false,
            prompt: String::new(),
            session,
            turns: Arc::default(),
            attachments: Vec::new(),
            web_mode: WebSearchMode::Auto,
            model_picker_open: false,
            available_models: Arc::default(),
            status,
            notice: None,
            pending: false,
            request_id: 0,
            capture_attempted: false,
            streaming_prompt: String::new(),
            streaming_text: String::new(),
            streaming_had_image: false,
            scroll_to_bottom_seq: 0,
            last_activity: Instant::now(),
            timeout_secs: zug_ai::ProviderRegistry::empty().quick_ai_timeout_secs,
            signals: Arc::default(),
        }
    }

    pub fn enter(&mut self, prefill: &str) {
        let registry = load_ai_registry();
        self.timeout_secs = registry.quick_ai_timeout_secs;
        // Enforce configurable inactivity timeout (default 5 min; 0 = never expire).
        if self.timeout_secs > 0
            && !self.turns.is_empty()
            && self.last_activity.elapsed() > Duration::from_secs(self.timeout_secs)
        {
            self.reset_chat();
        }
        self.active = true;
        self.model_picker_open = false;
        self.notice = None;
        if !prefill.is_empty() {
            self.prompt = prefill.to_owned();
        }
        self.refresh_models(&registry);
        if !self.session.model().is_set() {
            let store = zug_ai::CredentialManagerStore::new();
            if let Some(model) = connected_default_model(&registry, &store)
                .or_else(|| self.available_models.first().cloned())
            {
                self.session.set_model(model);
            }
        }
        self.status = quick_ai_initial_status(&self.session);
        self.last_activity = Instant::now();
        self.session.touch();
    }

    pub fn exit(&mut self) {
        self.active = false;
        self.model_picker_open = false;
        self.session.touch();
    }

    pub fn reset_chat(&mut self) {
        // Ctrl+N starts a new chat: bump the request id first so any
        // stream still in flight is stale and its callback/result is
        // dropped instead of being pasted into the fresh conversation.
        self.request_id = self.request_id.wrapping_add(1);
        self.turns = Arc::default();
        self.attachments.clear();
        self.prompt.clear();
        self.pending = false;
        self.streaming_prompt.clear();
        self.streaming_text.clear();
        self.streaming_had_image = false;
        self.capture_attempted = false;
        self.session.reset();
        self.notice = Some("Started a fresh chat.".to_owned());
        self.status = quick_ai_initial_status(&self.session);
        self.last_activity = Instant::now();
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn push_text(&mut self, text: &str) {
        self.prompt.push_str(text);
        self.notice = None;
        // A changed prompt is a new question: an explicit capture may be
        // requested again for it.
        self.capture_attempted = false;
        self.last_activity = Instant::now();
        self.session.touch();
    }

    pub fn pop_char(&mut self) -> bool {
        let deleted = self.prompt.pop().is_some();
        if deleted {
            self.capture_attempted = false;
            self.last_activity = Instant::now();
            self.session.touch();
        }
        deleted
    }

    /// Deletes the trailing word (`Ctrl+Backspace`).
    pub fn pop_word(&mut self) -> bool {
        let before = self.prompt.len();
        while self.prompt.ends_with(char::is_whitespace) {
            self.prompt.pop();
        }
        while !self.prompt.is_empty() && !self.prompt.ends_with(char::is_whitespace) {
            self.prompt.pop();
        }
        let changed = self.prompt.len() != before;
        if changed {
            self.capture_attempted = false;
            self.last_activity = Instant::now();
            self.session.touch();
        }
        changed
    }

    /// Clears the current prompt (`Ctrl+U` / `Ctrl+Shift+Backspace`).
    pub fn clear_prompt(&mut self) {
        if !self.prompt.is_empty() {
            self.prompt.clear();
            self.capture_attempted = false;
            self.last_activity = Instant::now();
            self.session.touch();
        }
    }

    pub fn cycle_web_mode(&mut self) {
        self.web_mode = self.web_mode.next();
    }

    pub fn select_model(&mut self, model: ModelRef) {
        self.session.set_model(model);
        self.last_activity = Instant::now();
    }

    pub fn toggle_model_picker(&mut self) {
        self.model_picker_open = !self.model_picker_open;
        if self.model_picker_open {
            self.refresh_models(&load_ai_registry());
        }
    }

    pub fn available_models(&self) -> Arc<[ModelRef]> {
        Arc::clone(&self.available_models)
    }

    fn refresh_models(&mut self, registry: &zug_ai::ProviderRegistry) {
        let store = zug_ai::CredentialManagerStore::new();
        self.available_models = connected_models(registry, &store).collect();
    }

    pub fn attach_screenshot_png(&mut self, bytes: Vec<u8>) {
        self.attachments.push(PendingAttachment::Image {
            label: "Screen capture".to_owned(),
            mime: "image/png".to_owned(),
            bytes,
        });
        self.notice = Some("Screen captured — ask anything about it.".to_owned());
        self.last_activity = Instant::now();
    }

    /// Asks the launcher loop for an explicit screen capture.
    ///
    /// Natural-language prompt text never reaches this: a desktop grab is
    /// only made when the user asks for one (the capture hotkey, a UI
    /// button, or a future explicit command), so privacy decisions stay
    /// with the user. The one-shot [`Self::capture_attempted`] guard means
    /// a failed capture cannot re-request in a loop; typing a new prompt
    /// re-arms it.
    ///
    /// Returns `true` when the request was latched (the caller hides the
    /// launcher, captures, then delivers the PNG and submits).
    pub fn request_screen_capture(&mut self) -> bool {
        if self.pending || self.capture_attempted || self.prompt.trim().is_empty() {
            return false;
        }
        self.capture_attempted = true;
        self.status = "Capturing screen...".to_owned();
        self.notice = None;
        self.signals
            .screen_capture_requested
            .store(true, Ordering::Relaxed);
        self.last_activity = Instant::now();
        true
    }

    /// Records a failed explicit capture.
    ///
    /// The one-shot guard stays latched (no retry loop), `pending` is
    /// cleared, and the prompt plus queued attachments are preserved so
    /// the user can press Enter to ask without an image.
    pub fn screen_capture_failed(&mut self) {
        self.capture_attempted = true;
        self.pending = false;
        // Nothing is left to capture for this prompt: clear any unserviced
        // signal so the launcher loop cannot grab the desktop instead.
        self.signals
            .screen_capture_requested
            .store(false, Ordering::Relaxed);
        self.streaming_prompt.clear();
        self.streaming_text.clear();
        self.streaming_had_image = false;
        self.status = "Screen capture failed — press Enter to ask without it.".to_owned();
        self.notice = Some("Screen capture failed. Prompt and attachments were kept.".to_owned());
        self.last_activity = Instant::now();
    }

    pub fn attach_file_path(&mut self, path: &std::path::Path) {
        let label = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_owned();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
            if let Ok(bytes) = std::fs::read(path) {
                let mime = match ext.as_str() {
                    "jpg" | "jpeg" => "image/jpeg",
                    "webp" => "image/webp",
                    _ => "image/png",
                };
                self.attachments.push(PendingAttachment::Image {
                    label,
                    mime: mime.to_owned(),
                    bytes,
                });
                self.notice = Some("Attached image.".to_owned());
                return;
            }
        }
        if let Ok(text) = std::fs::read_to_string(path) {
            let truncated = zug_ai::context::truncate_text(&text);
            self.attachments.push(PendingAttachment::File {
                label,
                path: path.display().to_string(),
                text: truncated,
            });
            self.notice = Some("Attached file.".to_owned());
        }
    }

    pub fn paste_from_clipboard(&mut self) {
        if zug_platform::dry_run_enabled() {
            return;
        }
        #[cfg(windows)]
        {
            // First check for raw clipboard bitmap (e.g. Win+Shift+S screenshot!).
            if let Ok(bmp_bytes) = clipboard_win::get_clipboard(clipboard_win::formats::Bitmap) {
                if let Ok(png) = zug_ai::context::image_bytes_to_downscaled_png(&bmp_bytes, 1280) {
                    self.attachments.push(PendingAttachment::Image {
                        label: "Clipboard image".to_owned(),
                        mime: "image/png".to_owned(),
                        bytes: png,
                    });
                    self.notice = Some("Attached image from clipboard.".to_owned());
                    self.last_activity = Instant::now();
                    return;
                }
            }
            if let Ok(text) = clipboard_win::get_clipboard_string() {
                let trimmed = text.trim().trim_matches('"');
                let candidate = std::path::Path::new(trimmed);
                if !trimmed.is_empty() && candidate.is_file() {
                    self.attach_file_path(candidate);
                } else {
                    self.push_text(&text);
                }
            }
        }
    }

    pub fn remove_attachment(&mut self, idx: usize) {
        if idx < self.attachments.len() {
            self.attachments.remove(idx);
        }
    }

    pub fn export_transcript_markdown(&self) -> String {
        let mut out = String::from("# Zug Quick AI Transcript\n\n");
        for turn in self.turns.iter() {
            out.push_str("## User\n\n");
            out.push_str(&turn.user);
            out.push_str("\n\n## Assistant (");
            out.push_str(&turn.model.provider);
            out.push('/');
            out.push_str(&turn.model.model);
            out.push_str(")\n\n");
            out.push_str(&turn.assistant);
            out.push_str("\n\n");
        }
        out
    }

    pub fn copy_text(&mut self, text: &str, ok_notice: &str) {
        if zug_platform::dry_run_enabled() {
            self.notice = Some(ok_notice.to_owned());
            return;
        }
        #[cfg(windows)]
        {
            if clipboard_win::set_clipboard_string(text).is_ok() {
                self.notice = Some(ok_notice.to_owned());
            } else {
                self.notice = Some("Clipboard unavailable.".to_owned());
            }
        }
    }

    pub fn copy_transcript(&mut self) {
        let md = self.export_transcript_markdown();
        self.copy_text(&md, "Copied full chat transcript to clipboard.");
    }

    pub fn save_transcript(&mut self) {
        if zug_platform::dry_run_enabled() {
            self.notice = Some("Saved transcript (dry-run).".to_owned());
            return;
        }
        let md = self.export_transcript_markdown();
        let home = std::env::var_os("USERPROFILE")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = home.join("Downloads");
        let _ = std::fs::create_dir_all(&dir);
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = dir.join(format!("zug-ai-chat-{ts}.md"));
        match std::fs::write(&path, md) {
            Ok(()) => {
                self.notice = Some(format!("Saved to Downloads\\zug-ai-chat-{ts}.md"));
            }
            Err(err) => {
                self.notice = Some(format!("Save failed: {err}"));
            }
        }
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

pub fn run_quick_ai(
    prompt: &str,
    session: &QuickAiSession,
    attachments: &[PendingAttachment],
    web_mode: WebSearchMode,
) -> Result<(String, Vec<zug_ai::web_live::WebCitation>), String> {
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
    } else if let Some(detected) = configured_model(&registry) {
        (detected.provider, detected.model)
    } else {
        return Err(
            "No AI provider connected \u{2014} add one in Settings (Ctrl+,) \u{2192} AI."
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
            "No API key for {provider_id} \u{2014} connect it in Settings (Ctrl+,) \u{2192} AI."
        ));
    }

    // Live web grounding (Auto / On)
    let do_search = match web_mode {
        WebSearchMode::On => true,
        WebSearchMode::Off => false,
        WebSearchMode::Auto => zug_ai::web_live::needs_web_search(prompt),
    };
    let citations = if do_search {
        zug_ai::web_live::search_web_live(prompt, 4)
    } else {
        Vec::new()
    };

    let mut system_parts = vec![
        "You are a helpful, concise desktop assistant. Answer naturally in clear, plain language. Use markdown (short lists, tables, or fenced code blocks) only when it genuinely helps answer the user's question."
            .to_owned(),
    ];
    if !citations.is_empty() {
        system_parts.push(zug_ai::web_live::format_web_grounding(prompt, &citations));
    }

    let mut user_text = String::new();
    let mut images = Vec::new();
    for att in attachments {
        match att {
            PendingAttachment::File { label, text, .. } => {
                user_text.push_str(&format!("[Attached file: {label}]\n{text}\n\n"));
            }
            PendingAttachment::Image { mime, bytes, .. } => {
                images.push(zug_ai::adapter::ImagePart {
                    mime: mime.clone(),
                    base64: zug_ai::adapter::encode_base64(bytes),
                });
            }
        }
    }
    user_text.push_str(prompt);

    let adapter = zug_ai::adapter_for(&provider_id, kind, auth);
    let mut messages = session.messages();
    messages.push(if images.is_empty() {
        Message::user(user_text)
    } else {
        Message::user_with_images(user_text, images)
    });
    let request = ChatRequest {
        model: model_id,
        messages,
        temperature: None,
        reasoning_effort: None,
        stream: false,
        system: Some(system_parts.join("\n\n")),
        conversation_id: Some(session.session_id().to_owned()),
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
    Ok((response.text, citations))
}

pub fn submit_quick_ai(shared: Arc<Mutex<QuickAiState>>) {
    let (prompt, session, attachments, web_mode, model, request_id) = {
        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        if guard.pending {
            return;
        }
        let prompt = guard.prompt.clone();
        if prompt.trim().is_empty() {
            guard.status = "Type a question first, then press Enter.".to_owned();
            return;
        }
        // Privacy: prompt text never triggers a desktop capture. Asking
        // "what's on my screen" is answered from what the user attached
        // (or from their words); the desktop is only grabbed when the
        // user explicitly requests it. Nothing here can set
        // `screen_capture_requested`, so a failed capture can never
        // bounce back into submit and re-request in a loop.
        let session = guard.session.clone();
        let attachments = std::mem::take(&mut guard.attachments);
        let web_mode = guard.web_mode;
        let model = guard.session.model().clone();
        let request_id = guard.request_id;
        guard.prompt.clear();
        guard.pending = true;
        guard.capture_attempted = false;
        guard.notice = None;
        guard.status = if matches!(web_mode, WebSearchMode::On)
            || (matches!(web_mode, WebSearchMode::Auto)
                && zug_ai::web_live::needs_web_search(&prompt))
        {
            "Searching web & thinking...".to_owned()
        } else {
            "Thinking...".to_owned()
        };
        guard.last_activity = Instant::now();
        guard.session.touch();
        (prompt, session, attachments, web_mode, model, request_id)
    };
    let had_image = attachments
        .iter()
        .any(|a| matches!(a, PendingAttachment::Image { .. }));
    {
        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.streaming_prompt = prompt.clone();
        guard.streaming_text.clear();
        guard.streaming_had_image = had_image;
        guard.scroll_to_bottom_seq = guard.scroll_to_bottom_seq.wrapping_add(1);
    }
    let stream_shared = Arc::clone(&shared);
    std::thread::spawn(move || {
        // Liveness guard: catch any panic in streaming or block parsing so
        // `pending` is always cleared and Quick AI can never wedge permanently.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let result =
                run_quick_ai_streaming(&prompt, &session, &attachments, web_mode, move |chunk| {
                    if !chunk.is_empty() {
                        let mut guard = stream_shared.lock().unwrap_or_else(|e| e.into_inner());
                        // Ctrl+N started a newer chat: drop stale deltas.
                        if guard.request_id != request_id {
                            return;
                        }
                        guard.streaming_text.push_str(chunk);
                        guard.scroll_to_bottom_seq = guard.scroll_to_bottom_seq.wrapping_add(1);
                        guard.signals.stream_updated.store(true, Ordering::Relaxed);
                    }
                });
            result.map(|(answer, citations)| {
                let blocks = parse_ui_blocks(&answer);
                (answer, citations, blocks)
            })
        }))
        .unwrap_or_else(|_| {
            Err("Quick AI encountered an unexpected error — press Enter to retry.".to_owned())
        });
        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        // A stream that was superseded by Ctrl+N must not clear the new
        // chat's pending flag or append its answer to the fresh turns.
        if guard.request_id != request_id {
            return;
        }
        guard.pending = false;
        guard.streaming_prompt.clear();
        guard.streaming_text.clear();
        guard.streaming_had_image = false;
        guard.last_activity = Instant::now();
        match outcome {
            Ok((answer, citations, blocks)) => {
                guard
                    .session
                    .append_exchange(prompt.clone(), answer.clone());
                Arc::make_mut(&mut guard.turns).push(QuickAiTurn {
                    user: prompt,
                    assistant: answer.clone(),
                    blocks,
                    model,
                    citations,
                    had_image,
                });
                guard.status = answer;
                guard.scroll_to_bottom_seq = guard.scroll_to_bottom_seq.wrapping_add(1);
            }
            Err(message) => {
                // Preserve the failed prompt/attachments if the user hasn't
                // started typing a replacement so "press Enter to retry" works.
                if guard.prompt.is_empty() {
                    guard.prompt = prompt;
                    if guard.attachments.is_empty() {
                        guard.attachments = attachments;
                    }
                }
                guard.status = message;
            }
        }
        guard.signals.stream_updated.store(true, Ordering::Relaxed);
    });
}

fn run_quick_ai_streaming<F>(
    prompt: &str,
    session: &QuickAiSession,
    attachments: &[PendingAttachment],
    web_mode: WebSearchMode,
    on_delta: F,
) -> Result<(String, Vec<zug_ai::web_live::WebCitation>), String>
where
    F: FnMut(&str),
{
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
    } else if let Some(detected) = configured_model(&registry) {
        (detected.provider, detected.model)
    } else {
        return Err(
            "No AI provider connected \u{2014} add one in Settings (Ctrl+,) \u{2192} AI."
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
            "No API key for {provider_id} \u{2014} connect it in Settings (Ctrl+,) \u{2192} AI."
        ));
    }

    let do_search = match web_mode {
        WebSearchMode::On => true,
        WebSearchMode::Off => false,
        WebSearchMode::Auto => zug_ai::web_live::needs_web_search(prompt),
    };
    let citations = if do_search {
        zug_ai::web_live::search_web_live(prompt, 4)
    } else {
        Vec::new()
    };

    let mut system_parts = vec![
        "You are a helpful, concise desktop assistant. Answer naturally in clear, plain language. Use markdown (short lists, tables, or fenced code blocks) only when it genuinely helps answer the user's question."
            .to_owned(),
    ];
    if !citations.is_empty() {
        system_parts.push(zug_ai::web_live::format_web_grounding(prompt, &citations));
    }

    let mut user_text = String::new();
    let mut images = Vec::new();
    for att in attachments {
        match att {
            PendingAttachment::File { label, text, .. } => {
                user_text.push_str(&format!("[Attached file: {label}]\n{text}\n\n"));
            }
            PendingAttachment::Image { mime, bytes, .. } => {
                images.push(zug_ai::adapter::ImagePart {
                    mime: mime.clone(),
                    base64: zug_ai::adapter::encode_base64(bytes),
                });
            }
        }
    }
    user_text.push_str(prompt);

    let adapter = zug_ai::adapter_for(&provider_id, kind, auth);
    let mut messages = session.messages();
    messages.push(if images.is_empty() {
        Message::user(user_text)
    } else {
        Message::user_with_images(user_text, images)
    });
    let request = ChatRequest {
        model: model_id,
        messages,
        temperature: None,
        reasoning_effort: None,
        stream: true,
        system: Some(system_parts.join("\n\n")),
        conversation_id: Some(session.session_id().to_owned()),
    };
    let response = zug_ai::transport::send_chat_stream(
        adapter.as_ref(),
        &base_url,
        &request,
        api_key.as_ref(),
        on_delta,
    )
    .map_err(|err| err.to_string())?;
    Ok((response.text, citations))
}

// ── UI action queue (clickable desktop chrome) ──────────────────────

/// Process-wide queue of UI action ids emitted by clickable desktop chrome
/// (the sub-view back chip, list rows, clipboard filter pills, window rows).
///
/// The click handlers live in the render helpers ([`crate::ui_subviews`]),
/// which only hold an `Arc<LabAppState>` and must not mutate the shell; the
/// view layer drains this queue (`take_ui_actions`) on its next pump/frame
/// and performs the matching state change. Lab and standalone renders never
/// attach a handler, so the queue stays empty outside the desktop shell.
static UI_ACTIONS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Most action ids kept while nobody drains: a burst of clicks can never
/// grow this without bound.
const UI_ACTION_QUEUE_CAP: usize = 32;

/// Queues one UI action id for the view layer.
///
/// Ids are stable strings, never indices into a moving list:
/// * `desktop-subview-back` — leave the active sub-view,
/// * `desktop-subview-click:<idx>` — select + activate sub-view row `idx`,
/// * `desktop-clip-filter:<kind>` — set the clipboard kind filter
///   (`all` / `text` / `images` / `files` / `links` / `emails` / `colors`),
/// * `desktop-window-action:<id>` — run a Switch Windows action
///   (`switch-focus`, `switch-minimize`, `switch-close`,
///   `switch-fullscreen`, `switch-minimize-to-tray`) on the selected window.
pub fn emit_ui_action(action: &str) {
    if action.is_empty() {
        return;
    }
    let mut queue = UI_ACTIONS.lock().unwrap_or_else(|mode| mode.into_inner());
    if queue.len() >= UI_ACTION_QUEUE_CAP {
        queue.remove(0);
    }
    queue.push(action.to_owned());
}

/// Takes every queued UI action id, oldest first.
pub fn take_ui_actions() -> Vec<String> {
    let mut queue = UI_ACTIONS.lock().unwrap_or_else(|mode| mode.into_inner());
    std::mem::take(&mut *queue)
}

/// Drops every queued UI action id (a fresh open starts clean).
pub fn clear_ui_actions() {
    let mut queue = UI_ACTIONS.lock().unwrap_or_else(|mode| mode.into_inner());
    queue.clear();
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
    /// Emoji & Symbols picker (WINT-09).
    EmojiPicker,
    /// Markdown Notes browser (WINT-13).
    Notes,
    /// Snippets browser (SNIP-03).
    Snippets,
    /// An extension command view (`ext:…` / `script:…`, EXT-01). The view
    /// state lives in [`DesktopShell::ext_view`].
    Extension,
    /// AI Chat (AI-02).
    AiChat,
    /// AI Commands / Quick Fix (AI-03).
    AiCommands,
    /// Translate Text.
    Translator,
    /// My Schedule / Calendar.
    Calendar,
    /// Focus Session (Pomodoro + blocklist).
    FocusSession,
    /// Dictation (speech to text).
    Dictation,
    /// Browser tabs, bookmarks and history.
    Browser,
    /// Games launcher.
    Games,
    /// Screenshots OCR search.
    Screenshots,
}

/// One rendered Emoji & Symbols row (WINT-09).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmojiRow {
    /// The glyph to copy (`🔥`, `→`, `∑`).
    pub glyph: String,
    /// Display name (`fire`, `rightwards arrow`).
    pub name: String,
    /// Category / shortcode subtitle.
    pub subtitle: String,
}

/// Emoji & Symbols sub-view state (WINT-09).
#[derive(Clone, Debug, Default)]
pub struct EmojiPickerState {
    pub query: String,
    pub selection: usize,
    pub picker: zug_win::emoji::EmojiPicker,
}

impl EmojiPickerState {
    pub fn new() -> Self {
        Self::default()
    }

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

    /// Ranked emoji & symbol rows (up to 40) with skin tone applied.
    pub fn rows(&self) -> Vec<EmojiRow> {
        zug_win::emoji::search_with_recents(&self.query, &self.picker)
            .into_iter()
            .take(40)
            .map(|item| {
                // `SearchItem.title` is `"<glyph> <name>"` or `<glyph>`.
                let mut parts = item.title.splitn(2, ' ');
                let raw_glyph = parts.next().unwrap_or("").to_owned();
                let name = parts.next().unwrap_or(&item.title).to_owned();
                let glyph = self.picker.apply_skin_tone(&raw_glyph);
                EmojiRow {
                    glyph,
                    name,
                    subtitle: item.subtitle,
                }
            })
            .collect()
    }

    pub fn record_pick(&mut self, glyph: &str) {
        self.picker.record_pick(glyph.to_owned());
    }
}

/// Markdown Notes sub-view state (WINT-13).
#[derive(Clone, Debug, Default)]
pub struct NotesViewState {
    pub query: String,
    pub selection: usize,
    pub notes: Vec<zug_win::notes::Note>,
}

impl NotesViewState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enter(&mut self) {
        self.query.clear();
        self.selection = 0;
        self.reload();
    }

    /// Loads `.md` notes from `%LOCALAPPDATA%\Zug\notes` (no-op in dry-run).
    ///
    /// On a fresh install the folder and a `Welcome.md` starter note are
    /// created first, so the Notes view is never dead: an empty notes
    /// directory gets one note explaining what the view does.
    pub fn reload(&mut self) {
        self.notes.clear();
        if zug_platform::dry_run_enabled() {
            return;
        }
        let Some(dir) = notes_dir() else {
            return;
        };
        seed_notes_dir(&dir);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return;
        };
        let mut loaded = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("md") {
                if let (Some(name), Ok(body)) = (
                    path.file_name().and_then(|n| n.to_str()),
                    std::fs::read_to_string(&path),
                ) {
                    loaded.push(zug_win::notes::analyze_markdown(name, &body));
                }
            }
        }
        loaded.sort_by_key(|a| a.title.to_lowercase());
        self.notes = loaded;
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

    pub fn filtered(&self) -> Vec<&zug_win::notes::Note> {
        let needle = self.query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return self.notes.iter().collect();
        }
        self.notes
            .iter()
            .filter(|note| {
                note.title.to_ascii_lowercase().contains(&needle)
                    || note.file_name.to_ascii_lowercase().contains(&needle)
                    || note.body.to_ascii_lowercase().contains(&needle)
            })
            .collect()
    }
}

fn notes_dir() -> Option<std::path::PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
    Some(std::path::PathBuf::from(local).join("Zug").join("notes"))
}

/// Body of the `Welcome.md` note seeded into an empty notes folder.
const WELCOME_NOTE: &str = "# Welcome to Zug Notes\n\n\
This file lives in `%LOCALAPPDATA%\\Zug\\notes`. Every `.md` file in that \
folder shows up in Zug's Notes browser, searchable by title and body.\n\n\
- Drop more `.md` files in the folder to add notes.\n\
- Press `Ctrl+N` in Zug to create a new note.\n\
- `Enter` copies the selected note to the clipboard.\n";

/// Creates `dir` when missing and writes a `Welcome.md` starter note when
/// the folder holds no markdown yet. Never panics: an unwritable folder
/// just leaves the view empty.
pub(crate) fn seed_notes_dir(dir: &std::path::Path) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let has_markdown = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .any(|entry| entry.path().extension().and_then(|ext| ext.to_str()) == Some("md"))
        })
        .unwrap_or(false);
    if has_markdown {
        return;
    }
    let _ = std::fs::write(dir.join("Welcome.md"), WELCOME_NOTE);
}

/// Snippets sub-view state (SNIP-03).
#[derive(Clone, Debug, Default)]
pub struct SnippetsViewState {
    pub query: String,
    pub selection: usize,
    pub snippets: Vec<zug_snip::Snippet>,
}

impl SnippetsViewState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enter(&mut self) {
        self.query.clear();
        self.selection = 0;
        self.reload();
    }

    /// Loads snippets from **both** stores (`SNIP-03`):
    /// `%LOCALAPPDATA%\Zug\snippets.db` first, then the hand-edited
    /// `%APPDATA%\Zug\snippets.toml` entries.
    ///
    /// The two sources used to be alternatives — a `snippets.toml` the
    /// user edited by hand was invisible in the browser whenever
    /// `snippets.db` existed. A keyword present in both is shown once, and
    /// the database row wins (it is the one the expansion hook uses).
    pub fn reload(&mut self) {
        self.snippets.clear();
        if zug_platform::dry_run_enabled() {
            return;
        }
        let stored = snippets_db_path()
            .and_then(|path| zug_snip::SnippetStore::open(&path).ok())
            .and_then(|store| store.list().ok())
            .unwrap_or_default();
        self.snippets = merge_snippets(stored, config_snippets());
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

    pub fn filtered(&self) -> Vec<zug_snip::Snippet> {
        if self.query.trim().is_empty() {
            return self.snippets.clone();
        }
        zug_snip::search_snippets(&self.query, &self.snippets)
            .into_iter()
            .map(|hit| hit.snippet)
            .collect()
    }
}

fn snippets_db_path() -> Option<std::path::PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
    Some(
        std::path::PathBuf::from(local)
            .join("Zug")
            .join("snippets.db"),
    )
}

/// Merges the two snippet sources: the database rows first (they are what
/// the expansion hook uses), then every `snippets.toml` entry whose keyword
/// and id are not already present.
fn merge_snippets(
    stored: Vec<zug_snip::Snippet>,
    configured: Vec<zug_snip::Snippet>,
) -> Vec<zug_snip::Snippet> {
    let mut merged = stored;
    for snippet in configured {
        let keyword = snippet.keyword.trim().to_ascii_lowercase();
        let duplicate = merged.iter().any(|existing| {
            let existing_keyword = existing.keyword.trim().to_ascii_lowercase();
            (!keyword.is_empty() && existing_keyword == keyword) || (existing.id == snippet.id)
        });
        if !duplicate {
            merged.push(snippet);
        }
    }
    merged
}

/// The hand-edited `%APPDATA%\Zug\snippets.toml` entries, as snippet
/// rows (SNIP-03).
fn config_snippets() -> Vec<zug_snip::Snippet> {
    zug_config::ConfigStore::from_env()
        .snapshot()
        .snippets
        .iter()
        .filter(|snippet| !snippet.keyword.trim().is_empty() || !snippet.text.trim().is_empty())
        .map(config_snippet)
        .collect()
}

/// One `snippets.toml` entry as a snippet row.
///
/// Stable ids (`toml:<keyword>`) keep the row addressable by the view and
/// let [`DesktopShell::delete_snippet`] refuse it (the file, not the
/// database, owns it), and `tags` records where it came from so the browser
/// can tell the two sources apart.
fn config_snippet(snippet: &zug_config::Snippet) -> zug_snip::Snippet {
    let keyword = snippet.keyword.trim().to_owned();
    let name = if snippet.description.trim().is_empty() {
        if keyword.is_empty() {
            "snippets.toml entry".to_owned()
        } else {
            keyword.clone()
        }
    } else {
        snippet.description.trim().to_owned()
    };
    let id = if keyword.is_empty() {
        "toml:untitled".to_owned()
    } else {
        format!("toml:{}", keyword.to_ascii_lowercase())
    };
    zug_snip::Snippet {
        id,
        name,
        keyword,
        body: snippet.text.clone(),
        folder: None,
        tags: vec!["snippets.toml".to_owned()],
        pinned: false,
        kind: zug_snip::SnippetKind::Plain,
        created_at_ms: 0,
        updated_at_ms: 0,
        use_count: 0,
    }
}

// ── Switch Windows (WIN-17) ─────────────────────────────────────────

/// One rendered Switch Windows row: a live top-level window, MRU first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowSwitcherRow {
    /// Window handle (`HWND as isize`); `0` never appears here.
    pub hwnd: isize,
    /// Window title (`GetWindowTextW`).
    pub title: String,
    /// Owning app display name (`Notepad++`).
    pub app: String,
    /// Monitor the window sits on (0 = primary).
    pub monitor_index: usize,
    /// Switching restores a minimized window first.
    pub is_minimized: bool,
    /// `Fullscreen` is a toggle back to the restored rect.
    pub is_maximized: bool,
}

impl WindowSwitcherRow {
    /// `App · Monitor 2 · Minimized` metadata line.
    pub fn subtitle(&self) -> String {
        let mut parts = vec![
            self.app.clone(),
            format!("Monitor {}", self.monitor_index + 1),
        ];
        if self.is_minimized {
            parts.push("Minimized".to_owned());
        } else if self.is_maximized {
            parts.push("Maximized".to_owned());
        }
        parts.join(" \u{00b7} ")
    }

    /// Whether the title or app contains `needle` (case-insensitive).
    pub fn matches(&self, needle: &str) -> bool {
        let needle = needle.trim().to_ascii_lowercase();
        needle.is_empty()
            || self.title.to_ascii_lowercase().contains(&needle)
            || self.app.to_ascii_lowercase().contains(&needle)
    }
}

/// Switch Windows sub-view state (WIN-17), backed by `zug_wm::switcher`.
///
/// [`Self::refresh`] enumerates the live top-level windows (`EnumWindows`
/// outside dry-run, the deterministic fixtures inside it), orders them
/// MRU-first (`zug_wm::switcher::mru_order`) and keeps that model, so
/// filtering and the per-window actions never re-enumerate per keystroke.
///
/// The state is owned by the caller (the view layer): `DesktopShell` stays
/// field-compatible with its existing constructor while still exposing
/// [`DesktopShell::refresh_window_switcher`] and
/// [`DesktopShell::window_switcher_rows`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowSwitcherState {
    /// Whether the sub-view is mounted.
    pub open: bool,
    /// Fuzzy filter over title + app (empty keeps MRU order).
    pub query: String,
    /// Selected row index (clamped against the live row count).
    pub selection: usize,
    /// The enumerated windows, MRU first.
    view: crate::desktop_exec::WindowSwitcherView,
}

impl WindowSwitcherState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mounts the sub-view: clears the query and enumerates live windows.
    pub fn enter(&mut self) {
        self.open = true;
        self.query.clear();
        self.selection = 0;
        self.refresh();
    }

    /// Leaves the sub-view (Esc / after switching).
    pub fn exit(&mut self) {
        self.open = false;
        self.query.clear();
        self.selection = 0;
    }

    /// Re-enumerates the windows and keeps the selection in range.
    pub fn refresh(&mut self) {
        self.view = crate::desktop_exec::WindowSwitcherView::prepare();
        let count = self.rows().len();
        self.selection = if count == 0 {
            0
        } else {
            self.selection.min(count - 1)
        };
    }

    /// The rows the view paints for the current query, MRU first.
    pub fn rows(&self) -> Vec<WindowSwitcherRow> {
        Self::rows_for(&self.view, &self.query)
    }

    /// Every listed window, MRU first (no filter).
    pub fn window_count(&self) -> usize {
        self.view.len()
    }

    /// Rows for `query` over a freshly enumerated model.
    ///
    /// This is the one call a renderer outside a held state needs; it
    /// enumerates once and filters, so a repaint never re-enumerates twice.
    pub fn rows_live(query: &str) -> Vec<WindowSwitcherRow> {
        let view = crate::desktop_exec::WindowSwitcherView::prepare();
        Self::rows_for(&view, query)
    }

    fn rows_for(
        view: &crate::desktop_exec::WindowSwitcherView,
        query: &str,
    ) -> Vec<WindowSwitcherRow> {
        view.search(query)
            .into_iter()
            .map(|hit| WindowSwitcherRow {
                hwnd: hit.window.hwnd,
                title: hit.window.title,
                app: hit.window.app,
                monitor_index: hit.window.monitor_index,
                is_minimized: hit.window.is_minimized,
                is_maximized: hit.window.is_maximized,
            })
            .collect()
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

    pub fn move_selection(&mut self, delta: isize) {
        let count = self.rows().len();
        if count == 0 {
            self.selection = 0;
            return;
        }
        let next = self.selection as isize + delta;
        self.selection = next.clamp(0, count.saturating_sub(1) as isize) as usize;
    }

    /// The first row / the last row (`Home` / `End`).
    pub fn select_edge(&mut self, last: bool) {
        let count = self.rows().len();
        self.selection = if last { count.saturating_sub(1) } else { 0 };
    }

    /// The selected window, if any.
    pub fn selected(&self) -> Option<WindowSwitcherRow> {
        if !self.open {
            return None;
        }
        let rows = self.rows();
        rows.get(self.selection).cloned()
    }

    /// Runs one switcher action on the selected window (dry-run aware).
    pub fn apply(
        &self,
        action: zug_wm::switcher::SwitcherAction,
    ) -> Result<zug_wm::ApplyOutcome, String> {
        let row = self
            .selected()
            .ok_or_else(|| "no window selected".to_owned())?;
        self.view
            .apply(action, row.hwnd)
            .map_err(|err| err.to_string())
    }
}

// ── Inline composers (Ctrl+N: new note / new snippet) ────────────────

/// What a [`DraftEditor`] creates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DraftKind {
    /// A markdown note in the Notes browser.
    #[default]
    Note,
    /// A text-expansion snippet in the Snippets browser.
    Snippet,
}

/// Inline “new note / new snippet” composer state (`Ctrl+N`).
///
/// Pure data so the composer is unit-testable; the view layer owns one and
/// paints it above the list. `Tab` cycles between the fields, `Enter`
/// commits through [`DesktopShell::commit_draft`], `Esc` cancels.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DraftEditor {
    /// Note or snippet.
    pub kind: DraftKind,
    /// Note title, or snippet name.
    pub title: String,
    /// Snippet expansion keyword (unused for notes).
    pub keyword: String,
    /// Note body / snippet body.
    pub body: String,
    /// Caret field: 0 title, 1 keyword (snippets only), 2 body.
    pub field: usize,
    /// Last commit error, painted under the composer.
    pub error: Option<String>,
}

impl DraftEditor {
    /// A new note composer (title + body).
    pub fn note() -> Self {
        Self {
            kind: DraftKind::Note,
            ..Self::default()
        }
    }

    /// A new snippet composer (name + keyword + body).
    pub fn snippet() -> Self {
        Self {
            kind: DraftKind::Snippet,
            ..Self::default()
        }
    }

    /// Number of editable fields (2 for notes, 3 for snippets).
    pub fn field_count(&self) -> usize {
        match self.kind {
            DraftKind::Note => 2,
            DraftKind::Snippet => 3,
        }
    }

    /// Composer header (`"New Note"` / `"New Snippet"`).
    pub fn label(&self) -> &'static str {
        match self.kind {
            DraftKind::Note => "New Note",
            DraftKind::Snippet => "New Snippet",
        }
    }

    /// Label of field `index` (the caret line prefix).
    pub fn field_label(&self, index: usize) -> &'static str {
        match (self.kind, index) {
            (DraftKind::Note, 0) => "Title",
            (DraftKind::Note, _) => "Body",
            (DraftKind::Snippet, 0) => "Name",
            (DraftKind::Snippet, 1) => "Keyword",
            (DraftKind::Snippet, _) => "Body",
        }
    }

    /// The value of field `index`.
    pub fn field_value(&self, index: usize) -> &str {
        match (self.kind, index) {
            (DraftKind::Snippet, 1) => &self.keyword,
            (_, 0) => &self.title,
            _ => &self.body,
        }
    }

    fn field_value_mut(&mut self, index: usize) -> &mut String {
        match (self.kind, index) {
            (DraftKind::Snippet, 1) => &mut self.keyword,
            (_, 0) => &mut self.title,
            _ => &mut self.body,
        }
    }

    /// Jumps the caret to the next field (wraps).
    pub fn focus_next(&mut self) {
        let count = self.field_count();
        self.field = (self.field + 1) % count;
    }

    /// Jumps the caret to the previous field (wraps).
    pub fn focus_previous(&mut self) {
        let count = self.field_count();
        self.field = (self.field + count - 1) % count;
    }

    /// Types into the focused field.
    pub fn push_text(&mut self, text: &str) {
        let field = self.field;
        self.field_value_mut(field).push_str(text);
        self.error = None;
    }

    /// Deletes the focused field's last character.
    pub fn pop_char(&mut self) -> bool {
        let field = self.field;
        let deleted = self.field_value_mut(field).pop().is_some();
        if deleted {
            self.error = None;
        }
        deleted
    }

    /// Whether the composer has enough to commit.
    pub fn is_valid(&self) -> bool {
        match self.kind {
            DraftKind::Note => !self.title.trim().is_empty() || !self.body.trim().is_empty(),
            DraftKind::Snippet => !self.title.trim().is_empty() && !self.body.trim().is_empty(),
        }
    }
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
    /// Capture time (Unix ms); 0 when the store did not report one.
    pub captured_at_ms: i64,
}

/// Clipboard History sub-view state (CLIP-04/05): the filter query,
/// the kind filter and the selected row. Rows are derived on demand from
/// the shared [`zug_clip::ClipboardStore`] via [`clipboard_rows`], so the
/// view can never show a stale list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipboardHistoryState {
    /// Filter text typed in the sub-view search bar.
    pub query: String,
    /// Selected row index (clamped against the live row count).
    pub selection: usize,
    /// Kind filter behind the `All` / `Text` / `Links` / `Images` pills.
    /// Stateful (never hard-coded to `All`) so a pill click keeps filtering
    /// while the user types.
    pub filter: zug_clip::view::KindFilter,
}

impl ClipboardHistoryState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Enters the sub-view with an empty query (the Win+V /
    /// `history_query_on_trigger` default: everything, newest first).
    /// The user's kind filter survives re-entry, like Raycast's.
    pub fn enter(&mut self) {
        self.query.clear();
        self.selection = 0;
    }

    /// Sets the kind filter from the filter pills (`all`, `text`,
    /// `links`, `images`, `files`, `emails`, `colors`, case-insensitive).
    ///
    /// Returns `false` (and keeps the current filter) for an unknown
    /// string, so a malformed click action can never blank the list.
    pub fn set_filter(&mut self, kind: &str) -> bool {
        match zug_clip::view::KindFilter::parse(kind) {
            Some(filter) => {
                self.filter = filter;
                self.selection = 0;
                true
            }
            None => false,
        }
    }

    /// Sets the kind filter directly.
    pub fn set_kind_filter(&mut self, filter: zug_clip::view::KindFilter) {
        self.filter = filter;
        self.selection = 0;
    }

    /// The active filter's label (`"All"`, `"Text"`, …).
    pub fn filter_label(&self) -> &'static str {
        self.filter.label()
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
    clipboard_rows_with_filter(store, query, zug_clip::view::KindFilter::All)
}

/// [`clipboard_rows`] narrowed by a stateful kind filter (CLIP-04).
///
/// The filter comes from [`ClipboardHistoryState::filter`], so a pill
/// click narrows the store query itself instead of post-filtering rows.
pub fn clipboard_rows_with_filter(
    store: &zug_clip::ClipboardStore,
    query: &str,
    filter: zug_clip::view::KindFilter,
) -> Vec<ClipboardRow> {
    let items = store.list_recent(200).unwrap_or_default();
    let history_query = zug_clip::view::HistoryQuery {
        search: query.to_owned(),
        kind: filter,
        source_app: None,
    };
    zug_clip::view::filter_history(&items, &history_query)
        .into_iter()
        .map(|item| ClipboardRow {
            id: item.id.clone(),
            title: item.display_title(),
            subtitle: format!("{} | {}", item.source_app, item.kind.label()),
            captured_at_ms: item.captured_at_ms,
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
    /// Queue of the single reusable search thread
    /// (see [`spawn_file_search_worker`]). `None` until the first search
    /// and after the thread stops, so a failed send self-heals instead of
    /// leaving the view pending forever.
    worker: Option<mpsc::Sender<FileSearchRequest>>,
    /// Live `zug-indexer` client (FILE-01): the named pipe answers first and
    /// the cached in-process snapshot is the fallback. Shared with
    /// [`RootFileSearch`] so the sub-view and the root rows see one cooldown.
    indexer: Arc<Mutex<IndexerClient>>,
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
                        // One indexer link for the root rows and the File
                        // Search sub-view: a dead pipe pays one cooldown,
                        // not one per surface.
                        self.worker.indexer = Arc::clone(&desktop.files.indexer);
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
                // The Action Panel owns the keys while it is open: typing
                // must never mutate the hidden root query behind it.
                desktop.sub_view == ActiveSubView::Root
                    && !desktop.state.snapshot().actions_open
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

/// One query handed to the shared file-search thread.
///
/// The snapshot travels with the request: [`FileSearchState::snapshot`] is
/// replaced when the root search shares its cache, and a request must use
/// the cache that was current when it was queued.
struct FileSearchRequest {
    query: String,
    generation: u64,
    limit: usize,
    snapshot: Arc<Mutex<SnapshotCache>>,
    /// The indexer link, captured when the query was queued so the worker
    /// uses the same client (and cooldown) as the state that queued it.
    indexer: Arc<Mutex<IndexerClient>>,
}

/// Starts the one long-lived file-search thread and hands back its queue.
///
/// One thread serves every keystroke (typing never spawns a thread): it
/// blocks on the channel, sleeps [`FILE_SEARCH_DEBOUNCE`] once per burst and
/// then keeps only the newest queued query, so a fast typist collapses into
/// a single search and superseded generations are dropped without touching
/// the indexer pipe or the disk. The thread exits when the returned sender
/// is dropped (a closed [`FileSearchState`]).
fn spawn_file_search_worker(
    latest: Arc<AtomicU64>,
    results: Arc<Mutex<Option<SearchHits>>>,
) -> Result<mpsc::Sender<FileSearchRequest>, std::io::Error> {
    let (sender, receiver) = mpsc::channel::<FileSearchRequest>();
    std::thread::Builder::new()
        .name("zug-file-search".to_owned())
        .spawn(move || {
            while let Ok(mut request) = receiver.recv() {
                // Debounce once per burst, then jump straight to the newest
                // query: everything queued behind it is already stale.
                std::thread::sleep(FILE_SEARCH_DEBOUNCE);
                while let Ok(newer) = receiver.try_recv() {
                    request = newer;
                }
                run_file_search(
                    &request.query,
                    request.generation,
                    &latest,
                    &results,
                    &request.snapshot,
                    &request.indexer,
                    request.limit,
                );
            }
        })?;
    Ok(sender)
}

/// Cached fallback walk snapshot with its build time.
///
/// The state sits behind an [`Arc`] so an expired snapshot can be refreshed
/// on a background thread while the current keystroke is answered from the
/// stale one (stale-while-revalidate). Re-walking `Desktop`/`Documents`/
/// `Downloads` inline made whichever search landed on the TTL boundary pay
/// for a full disk walk — the one stall the search worker exists to avoid.
#[derive(Debug, Default)]
struct SnapshotCache {
    state: Arc<SnapshotState>,
}

/// Snapshot + refresh bookkeeping shared with the background rebuild.
#[derive(Debug, Default)]
struct SnapshotState {
    /// The last snapshot and when it was built (`None` before the first walk).
    cached: Mutex<Option<CachedSnapshot>>,
    /// A rebuild is in flight: a second expiry coalesces into it instead of
    /// starting a walk of its own.
    refreshing: AtomicBool,
}

/// One snapshot with the moment it was built.
#[derive(Clone, Debug)]
struct CachedSnapshot {
    snapshot: Arc<zug_index::entry::IndexSnapshot>,
    built: Instant,
}

impl SnapshotCache {
    fn new() -> Self {
        Self::default()
    }

    /// The cached snapshot: walked inline only when there is none at all,
    /// otherwise served stale once it is older than [`FILE_SNAPSHOT_TTL`]
    /// while a background thread refreshes it.
    fn get_or_build(&self) -> Arc<zug_index::entry::IndexSnapshot> {
        self.get_or_build_with(fallback_snapshot)
    }

    /// [`Self::get_or_build`] with the walk injected, so tests can drive the
    /// TTL/refresh rules with an in-memory tree instead of a real disk walk.
    fn get_or_build_with(
        &self,
        build: fn() -> zug_index::entry::IndexSnapshot,
    ) -> Arc<zug_index::entry::IndexSnapshot> {
        let current = self.lock();
        if let Some(cached) = current.as_ref() {
            if cached.built.elapsed() < FILE_SNAPSHOT_TTL {
                return Arc::clone(&cached.snapshot);
            }
            // Expired: answer now, refresh behind the keystroke.
            let stale = Arc::clone(&cached.snapshot);
            drop(current);
            self.refresh_in_background(build);
            return stale;
        }
        drop(current);
        // First query: there is nothing to serve yet, so it pays for the walk.
        let snapshot = Arc::new(build());
        let mut current = self.lock();
        if let Some(existing) = current.as_ref() {
            // Another thread stored one while this walk ran: keep the newest.
            return Arc::clone(&existing.snapshot);
        }
        *current = Some(CachedSnapshot {
            snapshot: Arc::clone(&snapshot),
            built: Instant::now(),
        });
        snapshot
    }

    /// The cache slot. A poisoned lock (a panicking walk) must never take the
    /// launcher down: this is a cache, not state.
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<CachedSnapshot>> {
        self.state
            .cached
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Rebuilds an expired snapshot on a detached thread. A walk already in
    /// flight absorbs the request, and a failed spawn leaves the stale
    /// snapshot in place (the next expiry tries again) instead of blocking the
    /// keystroke thread that asked.
    fn refresh_in_background(&self, build: fn() -> zug_index::entry::IndexSnapshot) {
        if self
            .state
            .refreshing
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let state = Arc::clone(&self.state);
        let spawned = std::thread::Builder::new()
            .name("zug-snapshot-refresh".to_owned())
            .spawn(move || {
                // Clears `refreshing` when this closure ends, panic included.
                let _done = RefreshDone(Arc::clone(&state));
                let snapshot = Arc::new(build());
                let mut cached = state
                    .cached
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                *cached = Some(CachedSnapshot {
                    snapshot,
                    built: Instant::now(),
                });
            });
        if spawned.is_err() {
            self.state.refreshing.store(false, Ordering::Release);
        }
    }
}

/// Clears [`SnapshotState::refreshing`] when a rebuild finishes — including on
/// a panic, so one bad walk cannot stop every future refresh.
struct RefreshDone(Arc<SnapshotState>);

impl Drop for RefreshDone {
    fn drop(&mut self) {
        self.0.refreshing.store(false, Ordering::Release);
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
            .field("worker", &self.worker.is_some())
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
            worker: None,
            indexer: Arc::new(Mutex::new(IndexerClient::new())),
        }
    }

    /// The indexer link this state searches through (shared with
    /// [`RootFileSearch`]).
    pub fn indexer(&self) -> Arc<Mutex<IndexerClient>> {
        Arc::clone(&self.indexer)
    }

    /// Where the last file answer came from (`live-service` vs
    /// `in-process-fallback`) and how healthy the link is, for diagnostics.
    pub fn indexer_status(&self) -> IndexerStatus {
        self.indexer
            .lock()
            .unwrap_or_else(|mode| mode.into_inner())
            .status()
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
        self.dispatch(limit);
    }

    /// Hands the current query to the shared worker thread.
    ///
    /// The thread is started on first use and then reused for every
    /// keystroke; a send failure (the thread panicked or exited) resolves
    /// this generation empty so the view settles instead of spinning on a
    /// pending state that can never be delivered.
    fn dispatch(&mut self, limit: usize) {
        if self.worker.is_none() {
            match spawn_file_search_worker(Arc::clone(&self.latest), Arc::clone(&self.results)) {
                Ok(sender) => self.worker = Some(sender),
                Err(err) => {
                    tracing::warn!(?err, "file search worker could not start");
                    self.deliver_empty(self.generation);
                    return;
                }
            }
        }
        let request = FileSearchRequest {
            query: self.query.clone(),
            generation: self.generation,
            limit,
            snapshot: Arc::clone(&self.snapshot),
            indexer: Arc::clone(&self.indexer),
        };
        let sent = self
            .worker
            .as_ref()
            .is_some_and(|sender| sender.send(request).is_ok());
        if !sent {
            // The thread is gone: drop the dead queue so the next search
            // starts a fresh one, and settle this query now.
            self.worker = None;
            tracing::warn!("file search worker stopped; resolving this query empty");
            self.deliver_empty(self.generation);
        }
    }

    /// Delivers "no hits" for `generation` without a worker.
    fn deliver_empty(&self, generation: u64) {
        let mut slot = self.results.lock().unwrap_or_else(|mode| mode.into_inner());
        *slot = Some(SearchHits {
            generation,
            hits: Vec::new(),
        });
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

/// Body of one file-search request, run on the shared worker thread.
///
/// The thread has already debounced the burst (see
/// [`spawn_file_search_worker`]); this skips the work entirely when a newer
/// query superseded this generation and keeps only the newest generation in
/// the result slot, so a worker that finishes late can never overwrite a
/// fresher result.
fn run_file_search(
    query: &str,
    generation: u64,
    latest: &AtomicU64,
    results: &Mutex<Option<SearchHits>>,
    snapshot: &Mutex<SnapshotCache>,
    indexer: &Mutex<IndexerClient>,
    limit: usize,
) {
    if latest.load(Ordering::Relaxed) != generation {
        return;
    }
    // A panic (bad query, broken pipe) must still resolve the pending
    // generation, otherwise the render loop would repaint forever.
    let hits = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        query_file_hits_cached(query, snapshot, indexer, limit)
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
/// unavailable (an error or no pipe) — a clean search over the cached
/// `%USERPROFILE%\Desktop`, `Documents` and `Downloads` snapshot via
/// [`zug_index::walk_roots`] + [`zug_index::search_files`]. A successful
/// response with zero hits is returned as-is. Under dry-run/lab the
/// fallback is the fixture tree, so tests never scan the host.
///
/// Blocking: callers on the UI thread must go through
/// [`FileSearchState::refresh`], which runs this on a worker thread.
pub fn query_file_hits(query: &str) -> Vec<zug_index::entry::FileEntry> {
    let cache = Mutex::new(SnapshotCache::new());
    let indexer = Mutex::new(IndexerClient::new());
    query_file_hits_cached(query, &cache, &indexer, 50)
}

/// [`query_file_hits`] over a shared, TTL-cached fallback snapshot and the
/// [`IndexerClient`] the caller owns.
///
/// The client asks the live `zug-indexer` service first (FILE-01) and
/// returns `None` - without touching the pipe while its cooldown is armed -
/// when the in-process snapshot owns this query. A successful service
/// answer is authoritative even with zero hits (see [`prefer_index_hits`]).
fn query_file_hits_cached(
    query: &str,
    cache: &Mutex<SnapshotCache>,
    indexer: &Mutex<IndexerClient>,
    limit: usize,
) -> Vec<zug_index::entry::FileEntry> {
    prefer_index_hits(service_index_hits(indexer, query, limit), || {
        fallback_file_hits(query, cache, limit)
    })
}

/// One `zug-indexer` exchange, or `None` when the in-process snapshot owns
/// this query: a blank/oversize query, dry-run/lab, an armed cooldown, or a
/// failed exchange (which also arms the cooldown) - see
/// [`IndexerClient::query_service`].
///
/// The lock is held for the single blocking exchange. Callers are the one
/// search worker thread ([`spawn_file_search_worker`]), never the GPUI
/// thread.
fn service_index_hits(
    indexer: &Mutex<IndexerClient>,
    query: &str,
    limit: usize,
) -> Option<Vec<zug_index::entry::FileEntry>> {
    indexer
        .lock()
        .unwrap_or_else(|mode| mode.into_inner())
        .query_service(query, limit)
}

/// Picks the indexer's answer over the disk fallback.
///
/// A successful answer is authoritative even when it is empty: walking
/// the disk then would resurrect exactly the files the indexer just said
/// do not match. Only an unavailable service (`None`) falls back.
fn prefer_index_hits(
    index: Option<Vec<zug_index::entry::FileEntry>>,
    fallback: impl FnOnce() -> Vec<zug_index::entry::FileEntry>,
) -> Vec<zug_index::entry::FileEntry> {
    match index {
        Some(hits) => hits,
        None => fallback(),
    }
}

/// The cached shell-folder walk used when the indexer is unavailable.
fn fallback_file_hits(
    query: &str,
    cache: &Mutex<SnapshotCache>,
    limit: usize,
) -> Vec<zug_index::entry::FileEntry> {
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

/// The initial Screenshots view (WINT: screenshot OCR search).
///
/// Lab/dry-run starts from the crate's fixture index (two labelled
/// screenshots) so the view renders and QA can capture it; a live run starts
/// empty and scans when the view opens, so the launcher never walks the
/// Pictures folders at startup.
pub fn initial_screenshots_view() -> crate::views_media_browser::ScreenshotsViewState {
    if zug_platform::dry_run_enabled() {
        return crate::views_media_browser::ScreenshotsViewState::fixture();
    }
    let profile = std::env::var_os("USERPROFILE")
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default();
    crate::views_media_browser::ScreenshotsViewState::new(
        zug_win::screenshots::ScreenshotIndex::from_listing(&[]),
        profile,
    )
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
    /// UI-thread scroll handle for the Quick AI conversation body (Up/Down keys).
    pub quick_ai_scroll: gpui::ScrollHandle,
    /// Active inline sub-view (DESK-04B): root search, Quick AI,
    /// Clipboard History or File Search. Pure view state — lab
    /// constructors keep `Root` and never render a sub-view.
    pub sub_view: ActiveSubView,
    /// Clipboard History sub-view state (CLIP-04/05).
    pub clipboard: ClipboardHistoryState,
    /// File Search sub-view state (FILE-01..10).
    pub files: FileSearchState,
    /// Emoji & Symbols picker state (WINT-09).
    pub emoji: EmojiPickerState,
    /// Markdown Notes state (WINT-13).
    pub notes: NotesViewState,
    /// Snippets browser state (SNIP-03).
    pub snippets: SnippetsViewState,
    /// Installed extensions and Script Commands (EXT-01). Discovered once
    /// from `<config dir>/extensions` + `<config dir>/scripts`
    /// (`ExtensionsHost::from_env`, which honours the lab config dir), so
    /// every `ext:…` / `script:…` row can run from root search.
    pub ext_host: crate::ext_runtime::ExtensionsHost,
    /// The open extension view, when [`ActiveSubView::Extension`] shows one.
    pub ext_view: Option<crate::ext_runtime::ExtensionViewState>,
    /// AI Chat conversation state (AI-02).
    pub ai_chat: crate::views_ai_notes::AiChatViewState,
    /// AI Commands / Quick Fix state (AI-03).
    pub ai_commands: crate::views_ai_notes::AiCommandsViewState,
    /// The floating markdown note card, when one is open (WINT-13).
    pub floating_note: Option<crate::views_ai_notes::FloatingNoteState>,
    /// Translate Text state.
    pub translator: crate::views_win_tools::TranslatorViewState,
    /// My Schedule / Calendar state.
    pub calendar: crate::views_win_tools::CalendarViewState,
    /// Focus Session state (Pomodoro presets, run clock, blocklist).
    pub focus_session: crate::views_win_tools::FocusSessionViewState,
    /// Dictation state (push-to-talk, live buffer, transcript ring).
    pub dictation: crate::views_win_tools::DictationViewState,
    /// Browser tabs / bookmarks / history state.
    pub browser: crate::views_media_browser::BrowserViewState,
    /// Games launcher state (library, platform tabs).
    pub games: crate::views_media_browser::GamesViewState,
    /// Screenshots OCR search state.
    pub screenshots: crate::views_media_browser::ScreenshotsViewState,
    /// The Quick Look file preview overlay.
    pub quick_look: crate::views_media_browser::QuickLookState,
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

// ── Notes & snippets: create / delete (Ctrl+N, Delete) ──────────────

/// Unix milliseconds, from the one clock the desktop shell already uses.
fn now_ms() -> i64 {
    crate::desktop_catalog::now_unix_secs().saturating_mul(1000)
}

/// Lowercase, dash-separated file stem for a note title (`My Note!` →
/// `my-note`). Titles with no usable characters fall back to `note`.
fn note_slug(title: &str) -> String {
    let mut slug = String::new();
    let mut pending_dash = false;
    for ch in title.trim().chars() {
        if ch.is_alphanumeric() {
            if pending_dash && !slug.is_empty() {
                slug.push('-');
            }
            pending_dash = false;
            slug.extend(ch.to_lowercase());
        } else {
            pending_dash = true;
        }
    }
    let slug: String = slug.chars().take(64).collect();
    if slug.is_empty() {
        "note".to_owned()
    } else {
        slug
    }
}

/// The markdown a new note is written with: a `# Title` heading (when the
/// body does not already start with a heading) plus the body.
fn note_markdown(title: &str, body: &str) -> String {
    let title = title.trim();
    let body = body.trim_start();
    if title.is_empty() || body.trim_start().starts_with('#') {
        return body.to_owned();
    }
    if body.is_empty() {
        return format!("# {title}\n");
    }
    format!("# {title}\n\n{body}")
}

/// Writes `title` + `body` as a new markdown note in `dir`, creating the
/// folder when missing and picking a unique `<slug>[-n].md` file name.
///
/// Returns the path that was written. Never overwrites an existing note.
pub(crate) fn write_note(
    dir: &std::path::Path,
    title: &str,
    body: &str,
) -> Result<std::path::PathBuf, String> {
    if title.trim().is_empty() && body.trim().is_empty() {
        return Err("a note needs a title or a body".to_owned());
    }
    std::fs::create_dir_all(dir)
        .map_err(|err| format!("could not create {}: {err}", dir.display()))?;
    let stem = note_slug(title);
    let mut path = dir.join(format!("{stem}.md"));
    let mut suffix = 2u32;
    while path.exists() {
        path = dir.join(format!("{stem}-{suffix}.md"));
        suffix += 1;
    }
    std::fs::write(&path, note_markdown(title, body))
        .map_err(|err| format!("could not write {}: {err}", path.display()))?;
    Ok(path)
}

/// Deletes one `.md` note that lives directly inside `dir`.
pub(crate) fn remove_note(dir: &std::path::Path, path: &std::path::Path) -> Result<(), String> {
    if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
        return Err("only .md notes can be deleted".to_owned());
    }
    let inside = std::fs::canonicalize(path)
        .ok()
        .and_then(|full| full.parent().map(std::path::Path::to_path_buf))
        == std::fs::canonicalize(dir).ok();
    if !inside {
        return Err(format!(
            "{} is not a note in {}",
            path.display(),
            dir.display()
        ));
    }
    std::fs::remove_file(path).map_err(|err| format!("could not delete {}: {err}", path.display()))
}

/// Creates one snippet in `store` (the store assigns the id/timestamps).
fn insert_snippet(
    store: &zug_snip::SnippetStore,
    name: &str,
    keyword: &str,
    body: &str,
) -> Result<zug_snip::Snippet, String> {
    let input = zug_snip::NewSnippet::new(name.trim(), body)
        .with_keyword(keyword.trim().to_ascii_lowercase());
    store
        .create(&input, now_ms())
        .map_err(|err| err.to_string())
}

impl DesktopShell {
    /// Creates a new markdown note in `%LOCALAPPDATA%\Zug\notes` and
    /// reloads the Notes browser (`Ctrl+N` → [`DraftEditor::note`] →
    /// [`Self::commit_draft`]).
    ///
    /// Returns the written path. Dry-run/lab never writes to the host.
    pub fn create_note(&mut self, title: &str, body: &str) -> Result<std::path::PathBuf, String> {
        if zug_platform::dry_run_enabled() {
            return Err("notes are read-only in dry-run/lab".to_owned());
        }
        let dir = notes_dir().ok_or_else(|| "no LOCALAPPDATA for the notes folder".to_owned())?;
        let path = write_note(&dir, title, body)?;
        self.notes.reload();
        Ok(path)
    }

    /// Deletes one note file and reloads the Notes browser.
    pub fn delete_note(&mut self, path: &std::path::Path) -> Result<(), String> {
        if zug_platform::dry_run_enabled() {
            return Err("notes are read-only in dry-run/lab".to_owned());
        }
        let dir = notes_dir().ok_or_else(|| "no LOCALAPPDATA for the notes folder".to_owned())?;
        remove_note(&dir, path)?;
        self.notes.reload();
        Ok(())
    }

    /// Creates a snippet in `%LOCALAPPDATA%\Zug\snippets.db` and reloads
    /// the Snippets browser (`Ctrl+N` → [`DraftEditor::snippet`] →
    /// [`Self::commit_draft`]). Returns the new snippet id.
    pub fn create_snippet(
        &mut self,
        name: &str,
        keyword: &str,
        body: &str,
    ) -> Result<String, String> {
        if zug_platform::dry_run_enabled() {
            return Err("snippets are read-only in dry-run/lab".to_owned());
        }
        let path =
            snippets_db_path().ok_or_else(|| "no LOCALAPPDATA for snippets.db".to_owned())?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("could not create {}: {err}", parent.display()))?;
        }
        let store = zug_snip::SnippetStore::open(&path).map_err(|err| err.to_string())?;
        let snippet = insert_snippet(&store, name, keyword, body)?;
        self.snippets.reload();
        Ok(snippet.id)
    }

    /// Deletes a snippet from `snippets.db` and reloads the browser.
    ///
    /// `snippets.toml` entries (`toml:<keyword>` ids) are configuration, so
    /// they are refused here instead of half-deleted.
    pub fn delete_snippet(&mut self, id: &str) -> Result<(), String> {
        if zug_platform::dry_run_enabled() {
            return Err("snippets are read-only in dry-run/lab".to_owned());
        }
        if id.starts_with("toml:") {
            return Err(format!(
                "{} is a snippets.toml entry: edit %APPDATA%\\Zug\\snippets.toml to remove it",
                id.trim_start_matches("toml:")
            ));
        }
        let path =
            snippets_db_path().ok_or_else(|| "no LOCALAPPDATA for snippets.db".to_owned())?;
        let store = zug_snip::SnippetStore::open(&path).map_err(|err| err.to_string())?;
        store.delete(id).map_err(|err| err.to_string())?;
        self.snippets.reload();
        Ok(())
    }

    /// Commits an inline composer (Ctrl+N): writes the note, or creates the
    /// snippet, and returns the confirmation line for the footer toast.
    pub fn commit_draft(&mut self, draft: &DraftEditor) -> Result<String, String> {
        if !draft.is_valid() {
            return Err(match draft.kind {
                DraftKind::Note => "type a title or a body first".to_owned(),
                DraftKind::Snippet => "a snippet needs a name and a body".to_owned(),
            });
        }
        match draft.kind {
            DraftKind::Note => self
                .create_note(&draft.title, &draft.body)
                .map(|path| format!("Saved {}", path.display())),
            DraftKind::Snippet => self
                .create_snippet(&draft.title, &draft.keyword, &draft.body)
                .map(|id| format!("Saved snippet {id}")),
        }
    }

    /// A freshly enumerated Switch Windows model (WIN-17): live top-level
    /// windows, MRU first, with the fuzzy query and selection state.
    ///
    /// The shell owns no switcher field on purpose (its constructor is a
    /// struct literal in the view layer); the view holds the returned
    /// [`WindowSwitcherState`] and calls [`WindowSwitcherState::refresh`]
    /// when the sub-view opens and after each action.
    pub fn refresh_window_switcher(&self) -> WindowSwitcherState {
        let mut state = WindowSwitcherState::new();
        state.enter();
        state
    }

    /// The live Switch Windows rows for `query`, MRU first.
    ///
    /// Enumerates once per call; a caller that repaints per keystroke should
    /// hold a [`WindowSwitcherState`] instead and use its cached rows.
    pub fn window_switcher_rows(&self, query: &str) -> Vec<WindowSwitcherRow> {
        WindowSwitcherState::rows_live(query)
    }

    // ── New sub-view entry (EXT-01, AI-02/03, WINT tools & media) ──

    /// Returns to root search from any sub-view (`Esc`/back).
    ///
    /// Per-view state stays in place, so reopening a view resumes where it
    /// was left instead of reloading.
    pub fn back_to_root(&mut self) {
        self.sub_view = ActiveSubView::Root;
    }

    /// Enters one of the newer sub-views: the single entry point the
    /// executor routes [`crate::desktop_exec::ExecOutcome::OpenSubView`]
    /// through.
    ///
    /// Each arm uses its typed opener, so the clocks a view compares against
    /// are advanced to now when it opens.
    pub fn open_sub_view(&mut self, view: ActiveSubView) {
        match view {
            ActiveSubView::AiChat => self.open_ai_chat(),
            ActiveSubView::AiCommands => self.open_ai_commands(),
            ActiveSubView::Translator => self.open_translator(),
            ActiveSubView::Calendar => self.open_calendar(),
            ActiveSubView::FocusSession => self.open_focus_session(),
            ActiveSubView::Dictation => self.open_dictation(),
            ActiveSubView::Browser => self.open_browser(),
            ActiveSubView::Games => self.open_games(),
            ActiveSubView::Screenshots => self.open_screenshots(),
            other => {
                self.sub_view = other;
            }
        }
    }

    /// AI Chat (AI-02), conversation clock at now.
    pub fn open_ai_chat(&mut self) {
        self.ai_chat.set_now(now_ms());
        self.sub_view = ActiveSubView::AiChat;
    }

    /// AI Commands / Quick Fix on the selection (AI-03).
    pub fn open_ai_commands(&mut self) {
        self.sub_view = ActiveSubView::AiCommands;
    }

    /// Translate Text; the last translation stays on screen.
    pub fn open_translator(&mut self) {
        self.sub_view = ActiveSubView::Translator;
    }

    /// My Schedule / Calendar, panel clock at now.
    pub fn open_calendar(&mut self) {
        self.calendar.set_now(now_ms());
        self.sub_view = ActiveSubView::Calendar;
    }

    /// Focus Session: the preset picker (nothing starts until `Enter`).
    pub fn open_focus_session(&mut self) {
        self.sub_view = ActiveSubView::FocusSession;
    }

    /// Dictation, elapsed clock at now.
    pub fn open_dictation(&mut self) {
        self.dictation.set_now(u64::try_from(now_ms()).unwrap_or(0));
        self.sub_view = ActiveSubView::Dictation;
    }

    /// Browser tabs, bookmarks and history.
    pub fn open_browser(&mut self) {
        self.sub_view = ActiveSubView::Browser;
    }

    /// The games launcher (Steam / Epic / Xbox libraries).
    pub fn open_games(&mut self) {
        self.sub_view = ActiveSubView::Games;
    }

    /// Screenshots OCR search.
    pub fn open_screenshots(&mut self) {
        self.sub_view = ActiveSubView::Screenshots;
    }

    /// Runs one `ext:…` / `script:…` row through the live host (EXT-01).
    ///
    /// A view outcome opens [`ActiveSubView::Extension`] with the produced
    /// state and returns `None`; a toast outcome (silent/compact script,
    /// failure, or an id this catalog does not know) stays in root search
    /// and returns the footer message.
    pub fn open_extension(&mut self, id: &str, query: &str) -> Option<String> {
        match crate::ext_runtime::execute_extension_or_script(id, query, &self.ext_host) {
            Some(crate::ext_runtime::ExtensionCommandOutcome::OpenView(state)) => {
                self.open_extension_view(state);
                None
            }
            Some(crate::ext_runtime::ExtensionCommandOutcome::Toast(toast)) => {
                self.sub_view = ActiveSubView::Root;
                Some(toast)
            }
            None => Some(format!("unknown extension row: {id:?}")),
        }
    }

    /// Paints extension view `state` (the executor already ran the command).
    pub fn open_extension_view(&mut self, state: crate::ext_runtime::ExtensionViewState) {
        self.ext_view = Some(state);
        self.sub_view = ActiveSubView::Extension;
    }

    /// The open extension view, when [`ActiveSubView::Extension`] is showing.
    pub fn extension_view(&self) -> Option<&crate::ext_runtime::ExtensionViewState> {
        self.ext_view.as_ref()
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
///
/// AltGr (Windows reports it as Ctrl+Alt) is the exception: when the
/// chord carries printable `key_char` text it types that character
/// (`ł`, `€`, `@`), so international layouts keep working. Chords that
/// need a richer answer than this enum allows are detected by their own
/// helpers before this call: [`is_secondary_activate`] (`Ctrl+Enter`)
/// and [`is_clipboard_paste`] (`Ctrl+V`).
pub fn map_key_down(keystroke: &gpui::Keystroke) -> DesktopKeyAction {
    let key = keystroke.key.to_ascii_lowercase();
    let modifiers = &keystroke.modifiers;
    // Secondary activation (`Ctrl+Enter` / `Ctrl+Shift+Enter`) is decided
    // *before* the plain `enter` arm below, so the chord can never be
    // confused with a plain activation: the enum keeps reporting
    // `Activate` (its exhaustive matches in the view layer stay valid) and
    // the caller checks [`is_secondary_activate`] / [`map_subview_key`]
    // first. AltGr+Enter is a typed character and is not this chord.
    if is_secondary_activate(keystroke) {
        return DesktopKeyAction::Activate;
    }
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
    // AltGr: `Ctrl+Alt` plus printable `key_char` is a typed character,
    // never a Ctrl shortcut. Checked before the Ctrl table below. Only
    // the composed `key_char` counts here: a shortcut chord without one
    // (Ctrl+Alt+K with no typed text) must stay ignored rather than
    // typing the raw key name.
    if modifiers.control && modifiers.alt && !modifiers.platform {
        return match keystroke.key_char.as_deref() {
            Some(ch) if !ch.is_empty() && ch.chars().all(is_printable) => {
                DesktopKeyAction::Type(ch.to_owned())
            }
            _ => DesktopKeyAction::Ignore,
        };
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

/// `Enter`: secondary activation of the selected row (open without
/// hiding the launcher / run in a second window).
///
/// [`map_key_down`] keeps returning [`DesktopKeyAction::Activate`] for it
/// so the existing exhaustive matches in `lib.rs` stay valid; a view that
/// supports the secondary action tests this helper **before** dispatching
/// the plain `Activate` (or checks [`map_subview_key`], which reports
/// [`SubviewKeyAction::SecondaryActivate`] first for exactly that reason).
/// `Ctrl+Shift+Enter` is the same chord, and AltGr+Enter is a typed
/// character, not this.
pub fn is_secondary_activate(keystroke: &gpui::Keystroke) -> bool {
    let modifiers = &keystroke.modifiers;
    modifiers.control
        && !modifiers.alt
        && !modifiers.platform
        && matches!(
            keystroke.key.to_ascii_lowercase().as_str(),
            "enter" | "return"
        )
}

/// Sub-view navigation chords that [`map_key_down`] deliberately leaves as
/// [`DesktopKeyAction::Ignore`].
///
/// The 13-variant [`DesktopKeyAction`] is matched exhaustively by the view
/// layer, so adding variants to it would churn every match arm; the extra
/// chords live in this side enum instead and are read with
/// [`map_subview_key`] **before** [`map_key_down`]. Both functions agree on
/// every key they share: `Ctrl+Enter` is
/// [`Self::SecondaryActivate`] here and [`DesktopKeyAction::Activate`]
/// there, so a caller that checks this first can never fall into the plain
/// activation path by accident.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubviewKeyAction {
    /// `Ctrl+Enter` / `Ctrl+Shift+Enter`: open without hiding (or run a
    /// second window).
    SecondaryActivate,
    /// `Left`: previous sidebar page / previous clipboard filter pill.
    Left,
    /// `Right`: next sidebar page / next clipboard filter pill.
    Right,
    /// `Home`: first row.
    Home,
    /// `End`: last row.
    End,
    /// `PageUp`: move the selection up one page.
    PageUp,
    /// `PageDown`: move the selection down one page.
    PageDown,
    /// `Ctrl+A`: select all rows (copy every hit / the whole snippet list).
    SelectAll,
    /// `Ctrl+N`: start a new note / snippet (an inline composer).
    NewItem,
    /// `Ctrl+P`: previous query in the sub-view history.
    PreviousItem,
}

/// Rows one `PageUp` / `PageDown` moves: the visible list height over the
/// 40 px row rhythm (`layout.row_height`), i.e. 8 rows in a 750×474 window.
pub const SUBVIEW_PAGE_ROWS: isize = 8;

/// Maps the sub-view navigation chords (`Left`/`Right`/`Home`/`End`/
/// `PageUp`/`PageDown`, `Ctrl+A`/`Ctrl+N`/`Ctrl+P`) plus the secondary
/// activation chord (`Ctrl+Enter`, `Ctrl+Shift+Enter`).
///
/// `None` means "not a sub-view chord": fall through to [`map_key_down`].
/// Sub-views test this helper first, which is what puts
/// [`SubviewKeyAction::SecondaryActivate`] **before** the plain
/// [`DesktopKeyAction::Activate`] arm. AltGr (Windows reports it as
/// `Ctrl+Alt`) is never a chord here: it types its composed character.
///
/// ```ignore
/// let action = map_subview_key(&event.keystroke)
///     .map(SubviewKeyAction::into_desktop_action)
///     .unwrap_or_else(|| map_key_down(&event.keystroke));
/// ```
pub fn map_subview_key(keystroke: &gpui::Keystroke) -> Option<SubviewKeyAction> {
    if is_secondary_activate(keystroke) {
        return Some(SubviewKeyAction::SecondaryActivate);
    }
    let modifiers = &keystroke.modifiers;
    // AltGr composes a character (`ł`, `€`, `@`): never a chord.
    if modifiers.control && modifiers.alt && keystroke.key_char.is_some() {
        return None;
    }
    if modifiers.alt || modifiers.platform {
        return None;
    }
    let key = keystroke.key.to_ascii_lowercase();
    if modifiers.control {
        return match key.as_str() {
            "a" => Some(SubviewKeyAction::SelectAll),
            "n" => Some(SubviewKeyAction::NewItem),
            "p" => Some(SubviewKeyAction::PreviousItem),
            _ => None,
        };
    }
    if modifiers.shift {
        // Shift+Left/Right is a text selection in an input, not a chord.
        return None;
    }
    match key.as_str() {
        "left" => Some(SubviewKeyAction::Left),
        "right" => Some(SubviewKeyAction::Right),
        "home" => Some(SubviewKeyAction::Home),
        "end" => Some(SubviewKeyAction::End),
        "pageup" | "page_up" | "prior" => Some(SubviewKeyAction::PageUp),
        "pagedown" | "page_down" | "next" => Some(SubviewKeyAction::PageDown),
        _ => None,
    }
}

impl SubviewKeyAction {
    /// The selection delta for the list chords (`Home`/`PageUp` are not
    /// deltas on their own — see [`Self::selection_edge`]).
    pub fn selection_delta(self) -> isize {
        match self {
            Self::PageUp => -SUBVIEW_PAGE_ROWS,
            Self::PageDown => SUBVIEW_PAGE_ROWS,
            _ => 0,
        }
    }

    /// The absolute row index a chord jumps to, when it is absolute.
    pub fn selection_edge(self) -> Option<usize> {
        match self {
            Self::Home => Some(0),
            Self::End => Some(usize::MAX),
            _ => None,
        }
    }

    /// The plain [`DesktopKeyAction`] an unhandled chord degrades to, so a
    /// sub-view can reuse one match: `Left`/`Right` fall back to
    /// [`DesktopKeyAction::Ignore`] (no list equivalent), `Home`/`PageUp`
    /// map to `Up` and `End`/`PageDown` to `Down`.
    pub fn into_desktop_action(self) -> DesktopKeyAction {
        match self {
            Self::SecondaryActivate => DesktopKeyAction::Activate,
            Self::Left | Self::Right | Self::SelectAll | Self::NewItem | Self::PreviousItem => {
                DesktopKeyAction::Ignore
            }
            Self::Home | Self::PageUp => DesktopKeyAction::Up,
            Self::End | Self::PageDown => DesktopKeyAction::Down,
        }
    }
}

/// `Ctrl+V`: paste from the clipboard into the focused input.
///
/// [`map_key_down`] returns [`DesktopKeyAction::Ignore`] for it (Ctrl
/// chords are never typed), so the view asks this helper first when it
/// wants a real paste. AltGr+V (Ctrl+Alt+V) is a typed character and is
/// explicitly not a paste.
pub fn is_clipboard_paste(keystroke: &gpui::Keystroke) -> bool {
    let modifiers = &keystroke.modifiers;
    modifiers.control
        && !modifiers.alt
        && !modifiers.platform
        && keystroke.key.eq_ignore_ascii_case("v")
}

/// The clipboard's text, for `Ctrl+V` in root search (and Settings).
///
/// Returns `None` in dry-run/lab before touching Win32, so an automated lab
/// instance can never paste the developer's real clipboard into a query.
/// Non-text clipboards (a bitmap, a file list) also return `None` and leave
/// the query alone.
pub fn clipboard_paste_text() -> Option<String> {
    if zug_platform::dry_run_enabled() {
        return None;
    }
    #[cfg(windows)]
    {
        clipboard_win::get_clipboard_string()
            .ok()
            .filter(|text| !text.is_empty())
    }
    #[cfg(not(windows))]
    {
        None
    }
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

    #[test]
    fn notes_seed_creates_folder_and_welcome_note_once() {
        // WINT-13: a fresh install is never a dead Notes view.
        let root = std::env::temp_dir().join(format!(
            "zug-notes-seed-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let dir = root.join("Zug").join("notes");
        let _ = std::fs::remove_dir_all(&root);
        seed_notes_dir(&dir);
        assert!(dir.is_dir(), "the notes folder is created");
        let welcome = dir.join("Welcome.md");
        let body = std::fs::read_to_string(&welcome).expect("Welcome.md is written");
        assert!(body.contains("Zug Notes"), "{body}");
        assert!(
            zug_win::notes::analyze_markdown("Welcome.md", &body).title == "Welcome to Zug Notes"
        );
        // User content is never overwritten, and the seed stops at one note.
        std::fs::write(&welcome, "# Mine\n").expect("rewrite");
        seed_notes_dir(&dir);
        assert_eq!(
            std::fs::read_to_string(&welcome).expect("read"),
            "# Mine\n",
            "an existing note is left alone"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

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
        let err = run_quick_ai("hello", &session, &[], WebSearchMode::Off)
            .expect_err("no key in dry-run");
        assert!(err.contains("No API key"), "setup prompt: {err}");
        assert!(
            err.contains("Settings"),
            "setup prompt points at Settings: {err}"
        );
        assert_eq!(
            run_quick_ai("   ", &session, &[], WebSearchMode::Off).expect_err("empty prompt"),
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

    /// The fallback snapshot TTL is stale-while-revalidate: the keystroke that
    /// crosses the boundary is answered from the expired snapshot immediately,
    /// and one background walk replaces it for the next one — never a disk
    /// walk on the search worker's critical path after the first build.
    #[test]
    fn expired_fallback_snapshots_answer_stale_while_they_refresh() {
        use std::sync::atomic::AtomicUsize;

        fn fresh() -> zug_index::entry::IndexSnapshot {
            WALKS.fetch_add(1, Ordering::Relaxed);
            zug_index::entry::IndexSnapshot::new(Vec::new(), "fresh")
        }
        static WALKS: AtomicUsize = AtomicUsize::new(0);

        let cache = SnapshotCache::new();
        // Seed a snapshot that expired a second ago; no walk happens.
        let stale = Arc::new(zug_index::entry::IndexSnapshot::new(Vec::new(), "stale"));
        let built = Instant::now()
            .checked_sub(FILE_SNAPSHOT_TTL + Duration::from_secs(1))
            .expect("the machine has been up longer than the snapshot TTL");
        cache.lock().replace(CachedSnapshot {
            snapshot: Arc::clone(&stale),
            built,
        });

        let served = cache.get_or_build_with(fresh);
        assert!(
            Arc::ptr_eq(&served, &stale),
            "the expired snapshot answers the keystroke at once"
        );

        // The refresh lands behind the keystroke, before the next query.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let volume = cache
                .lock()
                .as_ref()
                .map(|cached| cached.snapshot.volume.clone());
            if volume.as_deref() == Some("fresh") {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the background refresh never landed"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            WALKS.load(Ordering::Relaxed),
            1,
            "exactly one walk, off the search thread"
        );
        // The refreshed snapshot is reused: no third walk.
        assert_eq!(cache.get_or_build_with(fresh).volume, "fresh");
        assert_eq!(WALKS.load(Ordering::Relaxed), 1);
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
                        false,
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

    fn altgr(key: &str, ch: &str) -> Keystroke {
        Keystroke {
            modifiers: Modifiers {
                control: true,
                alt: true,
                ..Default::default()
            },
            key: key.to_owned(),
            key_char: Some(ch.to_owned()),
        }
    }

    #[test]
    fn altgr_types_its_character_instead_of_running_a_ctrl_shortcut() {
        // Windows reports AltGr as Ctrl+Alt; the composed character must
        // win over the Ctrl shortcut table.
        assert_eq!(
            map_key_down(&altgr("l", "\u{0142}")),
            DesktopKeyAction::Type("\u{0142}".to_owned())
        );
        assert_eq!(
            map_key_down(&altgr("k", "\u{20ac}")),
            DesktopKeyAction::Type("\u{20ac}".to_owned()),
            "AltGr+K types, it does not open the Action Panel"
        );
        // Ctrl+Alt without printable text is still a shortcut-free chord.
        let chord = Keystroke {
            modifiers: Modifiers {
                control: true,
                alt: true,
                ..Default::default()
            },
            key: "k".to_owned(),
            key_char: None,
        };
        assert_eq!(map_key_down(&chord), DesktopKeyAction::Ignore);
        // Plain Ctrl+K still toggles the Action Panel.
        assert_eq!(map_key_down(&ctrl("k")), DesktopKeyAction::ToggleActions);
    }

    #[test]
    fn ctrl_enter_is_secondary_activate_and_ctrl_v_is_paste() {
        assert!(is_secondary_activate(&ctrl("enter")));
        assert!(is_secondary_activate(&ctrl("return")));
        assert!(!is_secondary_activate(&plain("enter")));
        assert!(is_clipboard_paste(&ctrl("v")));
        assert!(!is_clipboard_paste(&plain("v")));
        assert!(
            !is_clipboard_paste(&altgr("v", "v")),
            "AltGr+V types, it does not paste"
        );
        assert!(!is_secondary_activate(&altgr("enter", "e")));
        // `map_key_down` keeps its exhaustive-match contract: these chords
        // are handled by the helpers, never typed.
        assert_eq!(map_key_down(&ctrl("v")), DesktopKeyAction::Ignore);
        assert_eq!(map_key_down(&ctrl("enter")), DesktopKeyAction::Activate);
    }

    #[test]
    fn quick_ai_reset_invalidates_in_flight_streams() {
        let mut state = QuickAiState::new();
        state.pending = true;
        state.streaming_prompt = "old question".to_owned();
        state.streaming_text = "old delta".to_owned();
        let before = state.request_id;
        state.reset_chat();
        assert!(state.request_id > before, "Ctrl+N bumps the request id");
        assert!(!state.pending, "a fresh chat is never pending");
        assert!(state.streaming_text.is_empty());
        assert!(state.streaming_prompt.is_empty());
        assert!(state.turns.is_empty());
        // The counter is monotonic across resets.
        let after_first = state.request_id;
        state.reset_chat();
        assert!(state.request_id > after_first);
    }

    #[test]
    fn quick_ai_screen_capture_is_explicit_one_shot_and_failure_keeps_the_prompt() {
        let mut state = QuickAiState::new();
        state.prompt = "what's on my screen".to_owned();
        state.attachments.push(PendingAttachment::File {
            label: "notes.txt".to_owned(),
            path: "notes.txt".to_owned(),
            text: "hello".to_owned(),
        });
        assert!(state.request_screen_capture());
        assert!(state
            .signals
            .screen_capture_requested
            .load(Ordering::Relaxed));
        // A second request while the first is unresolved is refused, so a
        // failing capture cannot bounce back into an endless retry loop.
        assert!(!state.request_screen_capture());
        state.screen_capture_failed();
        assert_eq!(state.prompt, "what's on my screen", "prompt preserved");
        assert_eq!(state.attachments.len(), 1, "attachments preserved");
        assert!(!state.pending, "a failed capture never leaves it pending");
        assert!(
            !state.request_screen_capture(),
            "a failed capture does not re-request the same prompt"
        );
        // Editing the prompt re-arms exactly one explicit request.
        state.push_text("?");
        assert!(state.request_screen_capture());
    }

    #[test]
    fn submit_quick_ai_never_captures_the_desktop_from_prompt_text() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        let shared = Arc::new(Mutex::new(QuickAiState::new()));
        {
            let mut state = shared.lock().expect("quick ai lock poisoned");
            state.prompt = "what's on my screen right now".to_owned();
            state.web_mode = WebSearchMode::Off;
        }
        submit_quick_ai(Arc::clone(&shared));
        {
            let guard = shared.lock().expect("quick ai lock poisoned");
            assert!(
                !guard
                    .signals
                    .screen_capture_requested
                    .load(Ordering::Relaxed),
                "prompt text must never request a desktop capture"
            );
            assert!(guard.pending, "the prompt is submitted, not captured");
            assert!(!guard.status.contains("Capturing screen"));
        }
        // Without a connected provider the request settles offline; the
        // important part is that it went to the provider path at all.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let settled = !shared.lock().expect("quick ai lock poisoned").pending;
            if settled {
                break;
            }
            assert!(Instant::now() < deadline, "submit must settle");
            std::thread::sleep(Duration::from_millis(5));
        }
        let guard = shared.lock().expect("quick ai lock poisoned");
        assert!(
            guard.status.contains("Settings"),
            "provider setup status instead of a capture: {}",
            guard.status
        );
        assert!(guard.turns.is_empty());
        drop(guard);
        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn a_successful_empty_index_answer_never_falls_back_to_disk() {
        use zug_index::entry::{EntryKind, FileEntry};
        let entry = FileEntry::new(r"C:\Lab\invoice.pdf", EntryKind::File, 0);
        // A successful zero-hit answer is authoritative.
        let empty = prefer_index_hits(Some(Vec::new()), || panic!("must not walk the disk"));
        assert!(empty.is_empty());
        // Non-empty indexer answers pass through untouched.
        let hits = prefer_index_hits(Some(vec![entry.clone()]), || {
            panic!("must not walk the disk")
        });
        assert_eq!(hits.len(), 1);
        // Only an unavailable indexer falls back to the snapshot walk.
        let fallback = prefer_index_hits(None, || vec![entry]);
        assert_eq!(fallback.len(), 1);
    }

    #[test]
    fn root_typing_is_blocked_while_the_action_panel_is_open() {
        use gpui::{AppContext, TestAppContext};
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
                        false,
                        cx,
                    )
                })
            })
            .unwrap()
        });
        handle
            .update(&mut cx, |view, _, cx| {
                let before = state.snapshot().query;
                state.press_key("ctrl+k").expect("open the action panel");
                assert!(state.snapshot().actions_open);
                assert!(
                    !view.handle_root_keystroke(&plain("x"), cx),
                    "typing must not reach the root while the panel is open"
                );
                assert_eq!(state.snapshot().query, before);
            })
            .unwrap();
    }

    #[test]
    fn subview_keys_map_navigation_secondary_activation_and_new_item() {
        use SubviewKeyAction::*;
        assert_eq!(map_subview_key(&ctrl("enter")), Some(SecondaryActivate));
        assert_eq!(map_subview_key(&ctrl("return")), Some(SecondaryActivate));
        let mut ctrl_shift_enter = ctrl("enter");
        ctrl_shift_enter.modifiers.shift = true;
        assert_eq!(
            map_subview_key(&ctrl_shift_enter),
            Some(SecondaryActivate),
            "Ctrl+Shift+Enter is the same secondary activation"
        );
        assert_eq!(map_subview_key(&plain("left")), Some(Left));
        assert_eq!(map_subview_key(&plain("right")), Some(Right));
        assert_eq!(map_subview_key(&plain("home")), Some(Home));
        assert_eq!(map_subview_key(&plain("end")), Some(End));
        assert_eq!(map_subview_key(&plain("pageup")), Some(PageUp));
        assert_eq!(map_subview_key(&plain("pagedown")), Some(PageDown));
        assert_eq!(map_subview_key(&ctrl("a")), Some(SelectAll));
        assert_eq!(map_subview_key(&ctrl("n")), Some(NewItem));
        assert_eq!(map_subview_key(&ctrl("p")), Some(PreviousItem));
        // Everything else falls through to `map_key_down`, unchanged.
        assert_eq!(map_subview_key(&plain("a")), None);
        assert_eq!(map_subview_key(&plain("enter")), None);
        assert_eq!(map_subview_key(&plain("tab")), None);
        assert_eq!(map_subview_key(&ctrl("k")), None);
        assert_eq!(
            map_subview_key(&altgr("a", "\u{0105}")),
            None,
            "AltGr+A types, it is not select-all"
        );
        // Shift+Left is a text selection, not a chord.
        assert_eq!(map_subview_key(&shift("left")), None);
        // The frozen 13-variant contract still holds for the view layer.
        assert_eq!(map_key_down(&ctrl("enter")), DesktopKeyAction::Activate);
        assert_eq!(
            map_key_down(&plain_no_char("home")),
            DesktopKeyAction::Ignore
        );
        assert_eq!(map_key_down(&ctrl("n")), DesktopKeyAction::Ignore);
        // Page/edge chords resolve to real list movement.
        assert_eq!(Home.selection_edge(), Some(0));
        assert_eq!(End.selection_edge(), Some(usize::MAX));
        assert_eq!(PageUp.selection_delta(), -SUBVIEW_PAGE_ROWS);
        assert_eq!(PageDown.selection_delta(), SUBVIEW_PAGE_ROWS);
        assert_eq!(Home.into_desktop_action(), DesktopKeyAction::Up);
        assert_eq!(PageDown.into_desktop_action(), DesktopKeyAction::Down);
        assert_eq!(Left.into_desktop_action(), DesktopKeyAction::Ignore);
        assert_eq!(
            SecondaryActivate.into_desktop_action(),
            DesktopKeyAction::Activate
        );
    }

    #[test]
    fn clipboard_kind_filter_is_stateful_and_narrows_the_store_query() {
        let _guard = crate::lab::lab_test_guard();
        let mut store = zug_clip::ClipboardStore::in_memory().expect("store");
        let blob = |text: &str| {
            zug_clip::item::FormatBlob::new(
                zug_clip::item::FORMAT_UNICODE_TEXT,
                text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            )
        };
        let link = zug_clip::item::build_item(vec![blob("https://example.com/hdr")], "Arc", 1000)
            .expect("link item");
        let text =
            zug_clip::item::build_item(vec![blob("hdr calibration notes")], "Notepad++", 2000)
                .expect("text item");
        store.insert(&link).expect("insert");
        store.insert(&text).expect("insert");

        // The pills drive a real `KindFilter`, never a hard-coded `All`.
        let mut state = ClipboardHistoryState::new();
        assert_eq!(state.filter, zug_clip::view::KindFilter::All);
        assert!(state.set_filter("links"));
        assert_eq!(state.filter, zug_clip::view::KindFilter::Links);
        assert_eq!(state.filter_label(), "Links");
        assert!(!state.set_filter("nonsense"), "unknown kinds are refused");
        assert_eq!(state.filter, zug_clip::view::KindFilter::Links);
        state.set_kind_filter(zug_clip::view::KindFilter::All);

        assert_eq!(
            clipboard_rows_with_filter(&store, "", state.filter).len(),
            2
        );
        let links = clipboard_rows_with_filter(&store, "", zug_clip::view::KindFilter::Links);
        assert_eq!(links.len(), 1, "only the link survives the filter");
        assert!(links[0].subtitle.contains("Links"), "{links:?}");
        let texts = clipboard_rows_with_filter(&store, "", zug_clip::view::KindFilter::Text);
        assert_eq!(texts.len(), 1);
        assert!(texts[0].title.contains("hdr calibration"));
        // `clipboard_rows` keeps its `All` contract for existing callers.
        assert_eq!(clipboard_rows(&store, "hdr").len(), 2);
    }

    #[test]
    fn snippets_view_merges_snippets_db_and_snippets_toml() {
        let stored = zug_snip::Snippet {
            id: "email-signature".to_owned(),
            name: "Email signature".to_owned(),
            keyword: "sig".to_owned(),
            body: "From the database".to_owned(),
            folder: None,
            tags: Vec::new(),
            pinned: false,
            kind: zug_snip::SnippetKind::Plain,
            created_at_ms: 1,
            updated_at_ms: 1,
            use_count: 0,
        };
        let configured = config_snippet(&zug_config::Snippet {
            keyword: "addr".to_owned(),
            text: "221B Baker Street".to_owned(),
            description: "My address".to_owned(),
        });
        assert_eq!(configured.id, "toml:addr");
        assert_eq!(configured.name, "My address");
        assert_eq!(configured.body, "221B Baker Street");
        assert_eq!(configured.tags, vec!["snippets.toml".to_owned()]);

        // Both sources are visible: a hand-edited snippets.toml is no
        // longer hidden behind an existing snippets.db.
        let merged = merge_snippets(vec![stored.clone()], vec![configured.clone()]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].id, "email-signature");
        assert_eq!(merged[1].id, "toml:addr");

        // A keyword in both is shown once, and the database row wins.
        let shadow = config_snippet(&zug_config::Snippet {
            keyword: "SIG".to_owned(),
            text: "From snippets.toml".to_owned(),
            description: "Duplicate".to_owned(),
        });
        let merged = merge_snippets(vec![stored], vec![shadow, configured]);
        assert_eq!(merged.len(), 2, "the duplicate keyword is skipped");
        assert!(merged.iter().any(|snippet| snippet.id == "toml:addr"));
    }

    #[test]
    fn note_writer_and_remover_stay_inside_the_notes_folder() {
        let root = std::env::temp_dir().join(format!(
            "zug-notes-crud-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let dir = root.join("Zug").join("notes");
        let _ = std::fs::remove_dir_all(&root);

        let path = write_note(&dir, "My First Note!", "Some body").expect("note written");
        assert_eq!(
            path.file_name().and_then(|n| n.to_str()),
            Some("my-first-note.md")
        );
        let body = std::fs::read_to_string(&path).expect("read");
        assert_eq!(body, "# My First Note!\n\nSome body");
        assert_eq!(
            zug_win::notes::analyze_markdown("my-first-note.md", &body).title,
            "My First Note!"
        );

        // A second note with the same title never overwrites the first.
        let second = write_note(&dir, "My First Note!", "Another").expect("second note");
        assert_eq!(
            second.file_name().and_then(|n| n.to_str()),
            Some("my-first-note-2.md")
        );
        assert_eq!(std::fs::read_to_string(&path).expect("read"), body);

        // A body that already starts with a heading keeps it.
        let raw = write_note(&dir, "Ignored", "# Real Title\n\nBody").expect("raw note");
        assert_eq!(
            std::fs::read_to_string(&raw).expect("read"),
            "# Real Title\n\nBody"
        );
        assert!(
            write_note(&dir, "  ", "   ").is_err(),
            "empty notes are refused"
        );

        remove_note(&dir, &path).expect("delete");
        assert!(!path.exists());
        assert!(remove_note(&dir, &path).is_err(), "deleting twice fails");
        // Nothing outside the notes folder can be deleted, even when the
        // caller passes a real `.md` path.
        let outside = root.join("outside.md");
        std::fs::write(&outside, "# Outside\n").expect("write outside");
        assert!(remove_note(&dir, &outside).is_err());
        assert!(outside.exists(), "the outside file is untouched");
        assert!(remove_note(&dir, &dir.join("notes.txt")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn snippet_creation_writes_a_snippet_the_browser_can_list() {
        let store = zug_snip::SnippetStore::in_memory().expect("store");
        let created =
            insert_snippet(&store, "Address", "ADDR", "221B Baker Street").expect("created");
        assert_eq!(created.keyword, "addr", "keywords are lowercased");
        assert_eq!(created.name, "Address");
        assert_eq!(store.list().expect("list").len(), 1);
        // Duplicate keywords are the store's business, surfaced as an error.
        assert!(insert_snippet(&store, "Other", "addr", "x").is_err());
        assert!(insert_snippet(&store, "", "empty", "x").is_err());
        assert!(store.delete(&created.id).expect("delete"));
        assert!(store.list().expect("list").is_empty());
    }

    #[test]
    fn draft_editor_edits_only_the_focused_field() {
        let mut draft = DraftEditor::note();
        assert_eq!(draft.field_count(), 2);
        assert!(!draft.is_valid());
        draft.push_text("Groceries");
        assert_eq!(draft.title, "Groceries");
        assert!(draft.is_valid());
        draft.focus_next();
        draft.push_text("Milk");
        assert_eq!(draft.body, "Milk", "the body field owns typing now");
        assert_eq!(draft.title, "Groceries");
        assert!(draft.pop_char());
        assert_eq!(draft.body, "Mil");
        draft.focus_next();
        assert_eq!(draft.field, 0, "fields wrap around");
        draft.focus_previous();
        assert_eq!(draft.field, 1);

        let mut snippet = DraftEditor::snippet();
        assert_eq!(snippet.field_count(), 3);
        assert_eq!(snippet.label(), "New Snippet");
        assert_eq!(snippet.field_label(1), "Keyword");
        snippet.push_text("Signature");
        snippet.focus_next();
        snippet.push_text("sig");
        assert_eq!(snippet.keyword, "sig");
        assert_eq!(snippet.field_value(1), "sig");
        snippet.focus_next();
        snippet.push_text("Best regards");
        assert_eq!(snippet.body, "Best regards");
        assert!(snippet.is_valid());
        snippet.pop_char();
        snippet.error = Some("boom".to_owned());
        snippet.push_text("!");
        assert!(snippet.error.is_none(), "typing clears the error line");
        // Notes commit on a title alone; snippets need a body too.
        let mut name_only = DraftEditor::snippet();
        name_only.push_text("Name");
        assert!(!name_only.is_valid());
    }

    #[test]
    fn window_switcher_lists_live_mru_windows_and_filters_them() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);

        // Dry-run: the switcher model is the deterministic window fixtures.
        let mut state = WindowSwitcherState::new();
        assert!(!state.open);
        state.enter();
        assert!(state.open);
        assert!(
            state.window_count() > 1,
            "the fixtures list several windows"
        );
        let rows = state.rows();
        assert!(
            rows.len() > 1,
            "the fixtures list several windows: {rows:?}"
        );
        assert!(rows.iter().any(|row| row.app == "Arc"), "{rows:?}");
        assert!(rows[0].subtitle().contains("Monitor "));

        // Fuzzy filter over title + app; an empty query restores MRU order.
        state.push_text("code");
        let filtered = state.rows();
        assert!(!filtered.is_empty());
        assert!(
            filtered[0].app.to_ascii_lowercase().contains("code")
                || filtered[0].title.to_ascii_lowercase().contains("code"),
            "{filtered:?}"
        );
        assert!(state.selected().is_some());
        state.select_edge(true);
        assert_eq!(state.selection, filtered.len() - 1);
        state.select_edge(false);
        assert_eq!(state.selection, 0);
        state.move_selection(1);
        assert_eq!(state.selection, 1.min(filtered.len() - 1));
        state.move_selection(999);
        assert_eq!(state.selection, filtered.len() - 1, "selection clamps");
        while state.pop_char() {}
        assert_eq!(
            state.rows().len(),
            rows.len(),
            "an empty query restores every row"
        );

        // A real action runs through `zug_wm::switcher` (dry-run: recorded,
        // never executed).
        let outcome = state.apply(zug_wm::switcher::SwitcherAction::Minimize);
        assert!(outcome.is_ok(), "{outcome:?}");
        state.exit();
        assert!(!state.open);
        assert!(state.selected().is_none());

        // The shell-level helpers the view wiring calls.
        assert!(!WindowSwitcherState::rows_live("").is_empty());
        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn ui_action_queue_is_fifo_bounded_and_drainable() {
        clear_ui_actions();
        emit_ui_action("");
        assert!(take_ui_actions().is_empty(), "empty ids are dropped");
        emit_ui_action("desktop-subview-back");
        emit_ui_action("desktop-subview-click:2");
        emit_ui_action("desktop-clip-filter:links");
        assert_eq!(
            take_ui_actions(),
            vec![
                "desktop-subview-back".to_owned(),
                "desktop-subview-click:2".to_owned(),
                "desktop-clip-filter:links".to_owned(),
            ]
        );
        assert!(take_ui_actions().is_empty(), "draining empties the queue");
        for index in 0..(UI_ACTION_QUEUE_CAP + 5) {
            emit_ui_action(&format!("desktop-subview-click:{index}"));
        }
        let drained = take_ui_actions();
        assert_eq!(drained.len(), UI_ACTION_QUEUE_CAP, "the queue is bounded");
        let newest = format!("desktop-subview-click:{}", UI_ACTION_QUEUE_CAP + 4);
        assert_eq!(
            drained.last().map(String::as_str),
            Some(newest.as_str()),
            "the newest action survives"
        );
        clear_ui_actions();
    }

    #[test]
    fn file_search_reuses_one_worker_thread_across_keystrokes() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        let mut state = FileSearchState::new();
        assert!(
            state.worker.is_none(),
            "no thread is spawned before the first search"
        );
        state.enter("invoice");
        assert!(state.pending());
        assert!(state.worker.is_some(), "the shared worker started once");
        drain(&mut state);
        assert!(!state.hits.is_empty());
        // Every later keystroke goes to the same queue, never a new thread.
        state.push_text("2");
        assert!(state.pending());
        drain(&mut state);
        assert_eq!(state.query, "invoice2");
        state.refresh();
        drain(&mut state);
        zug_platform::set_lab_mode(prior_flag);
    }
}
