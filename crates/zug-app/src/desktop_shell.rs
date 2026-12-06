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
use zug_ai::structured::{parse_ui_blocks, UiBlock};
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
        let mut guard = shared.lock().expect("quick ai lock poisoned");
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
        let mut guard = shared.lock().expect("quick ai lock poisoned");
        guard.streaming_prompt = prompt.clone();
        guard.streaming_text.clear();
        guard.streaming_had_image = had_image;
        guard.scroll_to_bottom_seq = guard.scroll_to_bottom_seq.wrapping_add(1);
    }
    let stream_shared = Arc::clone(&shared);
    std::thread::spawn(move || {
        let outcome =
            run_quick_ai_streaming(&prompt, &session, &attachments, web_mode, move |chunk| {
                if !chunk.is_empty() {
                    let mut guard = stream_shared.lock().expect("quick ai lock poisoned");
                    // Ctrl+N started a newer chat: drop stale deltas.
                    if guard.request_id != request_id {
                        return;
                    }
                    guard.streaming_text.push_str(chunk);
                    guard.scroll_to_bottom_seq = guard.scroll_to_bottom_seq.wrapping_add(1);
                    guard.signals.stream_updated.store(true, Ordering::Relaxed);
                }
            });
        let outcome = outcome.map(|(answer, citations)| {
            let blocks = parse_ui_blocks(&answer);
            (answer, citations, blocks)
        });
        let mut guard = shared.lock().expect("quick ai lock poisoned");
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

    /// Loads snippets from `%LOCALAPPDATA%\Zug\snippets.db` (no-op in dry-run).
    pub fn reload(&mut self) {
        self.snippets.clear();
        if zug_platform::dry_run_enabled() {
            return;
        }
        let Some(path) = snippets_db_path() else {
            return;
        };
        if let Ok(store) = zug_snip::SnippetStore::open(&path) {
            self.snippets = store.list().unwrap_or_default();
        }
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
    query_file_hits_cached(query, &cache, 50)
}

/// [`query_file_hits`] over a shared, TTL-cached fallback snapshot.
fn query_file_hits_cached(
    query: &str,
    cache: &Mutex<SnapshotCache>,
    limit: usize,
) -> Vec<zug_index::entry::FileEntry> {
    prefer_index_hits(pipe_index_hits(query, limit), || {
        fallback_file_hits(query, cache, limit)
    })
}

/// The indexer's answer, or `None` when the service is unavailable.
///
/// Dry-run/lab never opens the pipe (that is a host side effect), so a
/// lab search goes straight to the fixture snapshot.
fn pipe_index_hits(query: &str, limit: usize) -> Option<Vec<zug_index::entry::FileEntry>> {
    if zug_platform::dry_run_enabled() {
        return None;
    }
    let request = zug_index::protocol::IndexRequest::new(query, limit);
    let response =
        zug_index::protocol::pipe_client_query(zug_index::protocol::PIPE_NAME, &request).ok()?;
    Some(
        response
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
            .collect(),
    )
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

/// `Ctrl+Enter`: secondary activation of the selected row (open without
/// hiding the launcher / run in a second window).
///
/// [`map_key_down`] keeps returning [`DesktopKeyAction::Activate`] for it
/// so the existing exhaustive matches in `lib.rs` stay valid; a view that
/// supports the secondary action tests this helper **before** dispatching
/// the plain `Activate`. AltGr+Enter is a typed character, not this.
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
}
