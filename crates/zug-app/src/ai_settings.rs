//! Settings → AI provider onboarding, model enablement, and Quick AI preferences.
//!
//! Supports easy, low-friction setup for:
//! OpenCode Go, OpenRouter, ChatGPT Subscription (Hermes/Codex OAuth PKCE),
//! Ollama (local auto-detect), Anthropic, Mistral, Command Code, and
//! OpenAI-Compatible custom endpoints.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

use gpui::{
    div, px, svg, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled,
};
use zug_ai::{
    config::{save_providers_toml, ModelEntry, ProviderEntry, ProviderRegistry},
    oauth,
    picker::discover_models_live,
    presets::{curated_models_for, preset, AuthStyle},
    CredentialManagerStore, SecretBuf, SecretStore,
};
use zug_ui::{active_palette, Tokens};

use crate::gpui_color;

/// Set whenever an async connect finishes, so the main loop can repaint the
/// Settings window (or any other AI surface) without polling.
static DIRTY: AtomicBool = AtomicBool::new(false);

/// True once after the last async connect finished, then cleared.
///
/// Long AI work (OAuth, model discovery, clipboard key storage) runs on a
/// worker thread; the UI thread polls this between frames and calls
/// `window.refresh()` when it returns `true`.
pub fn take_dirty() -> bool {
    DIRTY.swap(false, Ordering::AcqRel)
}

/// Flags an async completion for the UI thread.
fn mark_dirty() {
    DIRTY.store(true, Ordering::Release);
}

/// Metadata for one featured AI provider shown in Settings → AI and the
/// Quick AI model picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FeaturedProvider {
    pub id: &'static str,
    pub name: &'static str,
    pub subtitle: &'static str,
    pub logo_path: &'static str,
    pub is_oauth: bool,
    pub is_local: bool,
    pub needs_base_url: bool,
}

/// The 8 featured providers in display order.
pub const FEATURED_PROVIDERS: &[FeaturedProvider] = &[
    FeaturedProvider {
        id: "opencode-go",
        name: "OpenCode Go",
        subtitle: "Fast OpenCode Go models via API key",
        logo_path: "icons/provider-opencode-go.svg",
        is_oauth: false,
        is_local: false,
        needs_base_url: false,
    },
    FeaturedProvider {
        id: "openrouter",
        name: "OpenRouter",
        subtitle: "200+ models through one API key",
        logo_path: "icons/provider-openrouter.svg",
        is_oauth: false,
        is_local: false,
        needs_base_url: false,
    },
    FeaturedProvider {
        id: "openai-codex",
        name: "ChatGPT Subscription",
        subtitle: "Sign in with your ChatGPT Plus/Pro account (OAuth)",
        logo_path: "icons/provider-openai-codex.svg",
        is_oauth: true,
        is_local: false,
        needs_base_url: false,
    },
    FeaturedProvider {
        id: "ollama",
        name: "Ollama (Local)",
        subtitle: "Local models on localhost:11434 — no key needed",
        logo_path: "icons/provider-ollama.svg",
        is_oauth: false,
        is_local: true,
        needs_base_url: false,
    },
    FeaturedProvider {
        id: "anthropic",
        name: "Anthropic",
        subtitle: "Claude models via Anthropic API key",
        logo_path: "icons/provider-anthropic.svg",
        is_oauth: false,
        is_local: false,
        needs_base_url: false,
    },
    FeaturedProvider {
        id: "mistral",
        name: "Mistral",
        subtitle: "Mistral & Codestral models via API key",
        logo_path: "icons/provider-mistral.svg",
        is_oauth: false,
        is_local: false,
        needs_base_url: false,
    },
    FeaturedProvider {
        id: "command-code",
        name: "Command Code",
        subtitle: "Command Code API endpoint",
        logo_path: "icons/provider-command-code.svg",
        is_oauth: false,
        is_local: false,
        needs_base_url: false,
    },
    FeaturedProvider {
        id: "custom",
        name: "OpenAI-Compatible",
        subtitle: "Any custom OpenAI-compatible Base URL + API key",
        logo_path: "icons/provider-custom.svg",
        is_oauth: false,
        is_local: false,
        needs_base_url: true,
    },
];

/// Returns the embedded SVG logo asset path for `provider_id`.
pub fn provider_logo_path(provider_id: &str) -> &'static str {
    FEATURED_PROVIDERS
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(provider_id.trim()))
        .map(|p| p.logo_path)
        .unwrap_or("icons/provider-custom.svg")
}

/// Display name for `provider_id`.
pub fn provider_display_name(provider_id: &str) -> String {
    FEATURED_PROVIDERS
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(provider_id.trim()))
        .map(|p| p.name.to_owned())
        .or_else(|| preset(provider_id).map(|p| p.name.to_owned()))
        .unwrap_or_else(|| provider_id.to_owned())
}

/// Interactive state for the Settings → AI pane.
#[derive(Clone, Debug)]
pub struct AiSettingsState {
    inner: Arc<Mutex<AiSettingsInner>>,
}

#[derive(Debug)]
struct AiSettingsInner {
    expanded_provider: Option<String>,
    status_message: Option<String>,
    busy_provider: Option<String>,
    custom_base_url: String,
    registry: Arc<ProviderRegistry>,
    connected: [bool; FEATURED_PROVIDERS.len()],
}

impl Default for AiSettingsState {
    fn default() -> Self {
        Self::new()
    }
}

impl AiSettingsState {
    pub fn new() -> Self {
        let registry = load_current_registry();
        let connected = connected_providers(&registry);
        let custom_base_url = registry
            .find_provider("custom")
            .map(|p| p.base_url.clone())
            .unwrap_or_default();
        Self {
            inner: Arc::new(Mutex::new(AiSettingsInner {
                expanded_provider: None,
                status_message: None,
                busy_provider: None,
                custom_base_url,
                registry: Arc::new(registry),
                connected,
            })),
        }
    }

    pub fn reload(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            let registry = load_current_registry();
            guard.connected = connected_providers(&registry);
            guard.registry = Arc::new(registry);
        }
    }

    fn toggle_expanded(&self, id: &str) {
        if let Ok(mut guard) = self.inner.lock() {
            if guard.expanded_provider.as_deref() == Some(id) {
                guard.expanded_provider = None;
            } else {
                guard.expanded_provider = Some(id.to_owned());
            }
        }
    }

    fn set_status(&self, msg: impl Into<String>) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.status_message = Some(msg.into());
        }
    }

    fn set_timeout_secs(&self, secs: u64) {
        if let Ok(mut guard) = self.inner.lock() {
            Arc::make_mut(&mut guard.registry).quick_ai_timeout_secs = secs;
            let dir = zug_config::ConfigPaths::from_env().dir;
            match save_providers_toml(&dir, &guard.registry) {
                Ok(()) => {
                    guard.status_message = Some(format!(
                        "Quick AI chat persistence updated ({}).",
                        timeout_label(secs)
                    ));
                }
                Err(err) => {
                    guard.status_message = Some(format!("Save failed: {err}"));
                }
            }
        }
    }

    fn set_default_model(&self, provider_id: &str, model_id: &str) {
        if let Ok(mut guard) = self.inner.lock() {
            let registry = Arc::make_mut(&mut guard.registry);
            registry.default_provider = Some(provider_id.to_owned());
            registry.default_model = Some(model_id.to_owned());
            let dir = zug_config::ConfigPaths::from_env().dir;
            match save_providers_toml(&dir, &guard.registry) {
                Ok(()) => {
                    guard.status_message = Some(format!(
                        "Default model set to {} / {}",
                        provider_display_name(provider_id),
                        model_id
                    ));
                }
                Err(err) => {
                    guard.status_message = Some(format!("Save failed: {err}"));
                }
            }
        }
    }

    fn toggle_model(&self, provider_id: &str, model_id: &str) {
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(entry) = Arc::make_mut(&mut guard.registry)
                .providers
                .iter_mut()
                .find(|p| p.effective_id().eq_ignore_ascii_case(provider_id))
            {
                if let Some(model) = entry.models.iter_mut().find(|m| m.id == model_id) {
                    model.enabled = !model.enabled;
                }
            }
            let dir = zug_config::ConfigPaths::from_env().dir;
            let _ = save_providers_toml(&dir, &guard.registry);
        }
    }

    fn set_all_models_enabled(&self, provider_id: &str, enabled: bool) {
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(entry) = Arc::make_mut(&mut guard.registry)
                .providers
                .iter_mut()
                .find(|p| p.effective_id().eq_ignore_ascii_case(provider_id))
            {
                for model in &mut entry.models {
                    model.enabled = enabled;
                }
            }
            let dir = zug_config::ConfigPaths::from_env().dir;
            let _ = save_providers_toml(&dir, &guard.registry);
            guard.status_message = Some(format!(
                "{} all models for {}",
                if enabled { "Enabled" } else { "Disabled" },
                provider_display_name(provider_id)
            ));
        }
    }

    fn connect_oauth_chatgpt(&self) {
        let state = self.clone();
        if let Ok(mut guard) = self.inner.lock() {
            if guard.busy_provider.is_some() {
                return;
            }
            guard.busy_provider = Some(CHATGPT_PROVIDER_ID.to_owned());
            guard.status_message = Some(
                "Signing in with ChatGPT (checking local Hermes/Codex auth or opening browser)..."
                    .to_owned(),
            );
        }
        std::thread::spawn(move || {
            let store = CredentialManagerStore::new();
            // A stored but expired access token is rotated silently from the
            // refresh token; only a missing/unrefreshable one runs the
            // browser PKCE flow again (the old behaviour, which lost the
            // refresh token and forced a manual reconnect).
            let refreshed = if stored_chatgpt_token_is_expired(&store) {
                match refresh_chatgpt_oauth_token(&store) {
                    Ok(secret) => secret,
                    Err(err) => {
                        state.set_status(format!(
                            "ChatGPT refresh failed ({err}) — signing in again..."
                        ));
                        None
                    }
                }
            } else {
                None
            };
            let secret = match refreshed {
                Some(secret) => secret,
                None => {
                    let token = match oauth::run_chatgpt_oauth_login() {
                        Ok(token) => token,
                        Err(err) => {
                            state.finish_connect(CHATGPT_PROVIDER_ID, Err(err.to_string()));
                            return;
                        }
                    };
                    match persist_chatgpt_oauth_token(&store, &token) {
                        Ok(secret) => secret,
                        Err(err) => {
                            state.finish_connect(CHATGPT_PROVIDER_ID, Err(err));
                            return;
                        }
                    }
                }
            };
            let base_url = preset(CHATGPT_PROVIDER_ID)
                .map(|p| p.base_url.to_owned())
                .unwrap_or_default();
            let models = discover_models_live(
                CHATGPT_PROVIDER_ID,
                &base_url,
                Some(&secret),
                zug_ai::AdapterKind::OpenAi,
            );
            state.save_connected_provider(CHATGPT_PROVIDER_ID, base_url, models);
            state.finish_connect(
                CHATGPT_PROVIDER_ID,
                Ok("Connected ChatGPT Subscription — models ready.".to_owned()),
            );
        });
    }

    fn connect_local_ollama(&self) {
        let state = self.clone();
        if let Ok(mut guard) = self.inner.lock() {
            if guard.busy_provider.is_some() {
                return;
            }
            guard.busy_provider = Some("ollama".to_owned());
            guard.status_message =
                Some("Detecting local Ollama models on localhost:11434...".to_owned());
        }
        std::thread::spawn(move || {
            let base_url = preset("ollama")
                .map(|p| p.base_url.to_owned())
                .unwrap_or_else(|| "http://localhost:11434".to_owned());
            let models =
                discover_models_live("ollama", &base_url, None, zug_ai::AdapterKind::Ollama);
            let count = models.len();
            state.save_connected_provider("ollama", base_url, models);
            state.finish_connect(
                "ollama",
                Ok(format!("Connected Ollama ({count} model(s) available).")),
            );
        });
    }

    /// Saves the endpoint copied to the clipboard as the custom Base URL.
    ///
    /// Only `http(s)` text is accepted, and nothing else is touched: a
    /// non-URL clipboard never overwrites the saved API key or the saved
    /// endpoint.
    fn paste_base_url_from_clipboard(&self) {
        let text = read_clipboard_text().unwrap_or_default();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            self.set_status(
                "Copy your Base URL (https://…) to the clipboard first, then click Paste Base URL.",
            );
            return;
        }
        if !is_http_url(trimmed) {
            self.set_status(
                "That clipboard text is not an http(s) Base URL, so nothing changed. Your saved key is untouched.",
            );
            return;
        }
        if let Ok(mut guard) = self.inner.lock() {
            guard.custom_base_url = trimmed.to_owned();
            guard.status_message = Some(format!(
                "Custom Base URL set to {trimmed}. Now copy your API key and click Paste API Key & Connect."
            ));
        }
        mark_dirty();
    }

    fn connect_api_key_from_clipboard(&self, provider_id: &str) {
        let provider_id = provider_id.to_owned();
        let clip_text = read_clipboard_text().unwrap_or_default();
        let trimmed = clip_text.trim().to_owned();
        if trimmed.is_empty() {
            self.set_status(
                "Copy your API key to the clipboard first, then click Paste API Key & Connect.",
            );
            return;
        }
        // A URL is an endpoint, not a key: never store it in the credential
        // store and never let it replace the saved endpoint either.
        if is_http_url(&trimmed) {
            self.set_status(
                "That looks like a Base URL, not an API key. Use Paste Base URL first, then copy the key.",
            );
            return;
        }
        let custom_url = self
            .inner
            .lock()
            .ok()
            .map(|g| g.custom_base_url.clone())
            .unwrap_or_default();
        if provider_id == "custom" && custom_url.trim().is_empty() {
            self.set_status(
                "Copy your OpenAI-compatible Base URL (https://...) first and click Paste Base URL, then paste your API key.",
            );
            return;
        }
        let state = self.clone();
        if let Ok(mut guard) = self.inner.lock() {
            guard.busy_provider = Some(provider_id.clone());
            guard.status_message = Some(format!(
                "Saving key & fetching models for {}...",
                provider_display_name(&provider_id)
            ));
        }
        std::thread::spawn(move || {
            let store = CredentialManagerStore::new();
            let secret = SecretBuf::from_text(&trimmed);
            if let Err(err) = store.set(&provider_id, &secret) {
                state.finish_connect(&provider_id, Err(err.to_string()));
                return;
            }
            let base_url = if provider_id == "custom" {
                custom_url
            } else {
                preset(&provider_id)
                    .map(|p| p.base_url.to_owned())
                    .unwrap_or_default()
            };
            let adapter_kind = preset(&provider_id)
                .map(|p| p.adapter_kind)
                .unwrap_or(zug_ai::AdapterKind::OpenAiCompatible);
            let models = discover_models_live(&provider_id, &base_url, Some(&secret), adapter_kind);
            let count = models.len();
            state.save_connected_provider(&provider_id, base_url, models);
            state.finish_connect(
                &provider_id,
                Ok(format!(
                    "Connected {} ({count} model(s) loaded).",
                    provider_display_name(&provider_id)
                )),
            );
        });
    }

    fn disconnect_provider(&self, provider_id: &str) {
        let store = CredentialManagerStore::new();
        let _ = store.delete(provider_id);
        if provider_id.eq_ignore_ascii_case(CHATGPT_PROVIDER_ID) {
            // The refresh token is a second credential: dropping only the
            // access token would leave the session recoverable after
            // "Disconnect".
            let _ = store.delete(oauth::CHATGPT_REFRESH_CREDENTIAL_ID);
        }
        if let Ok(mut guard) = self.inner.lock() {
            let registry = Arc::make_mut(&mut guard.registry);
            registry
                .providers
                .retain(|p| !p.effective_id().eq_ignore_ascii_case(provider_id));
            if registry
                .default_provider
                .as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case(provider_id))
            {
                registry.default_provider = None;
                registry.default_model = None;
            }
            let dir = zug_config::ConfigPaths::from_env().dir;
            let _ = save_providers_toml(&dir, registry);
            guard.connected = connected_providers(&guard.registry);
            guard.status_message = Some(format!(
                "Disconnected {}.",
                provider_display_name(provider_id)
            ));
        }
    }

    fn save_connected_provider(&self, provider_id: &str, base_url: String, models: Vec<String>) {
        if let Ok(mut guard) = self.inner.lock() {
            let entries: Vec<ModelEntry> = if models.is_empty() {
                curated_models_for(provider_id)
                    .into_iter()
                    .map(ModelEntry::bare)
                    .collect()
            } else {
                models.into_iter().map(ModelEntry::bare).collect()
            };
            let kind = preset(provider_id)
                .map(|p| p.adapter_kind.as_str().to_owned())
                .unwrap_or_else(|| "openai-compatible".to_owned());
            let first_model = entries.first().map(|m| m.id.clone());
            let registry = Arc::make_mut(&mut guard.registry);
            if let Some(existing) = registry
                .providers
                .iter_mut()
                .find(|p| p.effective_id().eq_ignore_ascii_case(provider_id))
            {
                existing.base_url = base_url;
                existing.models = entries;
            } else {
                registry.providers.push(ProviderEntry {
                    id: provider_id.to_owned(),
                    name: provider_display_name(provider_id),
                    base_url,
                    kind,
                    models: entries,
                });
            }
            if registry.default_provider.is_none() {
                if let Some(m) = first_model {
                    registry.default_provider = Some(provider_id.to_owned());
                    registry.default_model = Some(m);
                }
            }
            let dir = zug_config::ConfigPaths::from_env().dir;
            let _ = save_providers_toml(&dir, registry);
            guard.expanded_provider = Some(provider_id.to_owned());
            guard.connected = connected_providers(&guard.registry);
        }
    }

    fn finish_connect(&self, _provider_id: &str, result: Result<String, String>) {
        mark_dirty();
        if let Ok(mut guard) = self.inner.lock() {
            guard.busy_provider = None;
            guard.status_message = Some(match result {
                Ok(msg) => msg,
                Err(err) => format!("Connection error: {err}"),
            });
        }
    }
}

/// ChatGPT provider id, also the access token's Credential Manager key.
const CHATGPT_PROVIDER_ID: &str = "openai-codex";

/// Persists an OAuth token pair and returns the access token.
///
/// The refresh token is written to its own Credential Manager target
/// ([`oauth::CHATGPT_REFRESH_CREDENTIAL_ID`]) rather than beside the access
/// token: the pair has different lifetimes, and a rotation of the access
/// token must never be able to drop the credential that recovers the
/// session when it expires.
fn persist_chatgpt_oauth_token(
    store: &dyn SecretStore,
    token: &oauth::OAuthToken,
) -> Result<SecretBuf, String> {
    let access = SecretBuf::from_text(&token.access_token);
    store
        .set(CHATGPT_PROVIDER_ID, &access)
        .map_err(|err| err.to_string())?;
    if let Some(refresh) = token.refresh_token.as_deref() {
        // Best effort: the access token alone still works until it expires,
        // so a vault write failure must not undo a successful sign-in.
        let _ = store.set(
            oauth::CHATGPT_REFRESH_CREDENTIAL_ID,
            &SecretBuf::from_text(refresh),
        );
    }
    Ok(access)
}

/// Whether the stored ChatGPT access token is past its JWT `exp` (or gone).
///
/// Opaque tokens carry no readable expiry and report "not expired", which
/// keeps the previous connect behaviour for them.
fn stored_chatgpt_token_is_expired(store: &dyn SecretStore) -> bool {
    match store.get(CHATGPT_PROVIDER_ID) {
        Ok(Some(secret)) => {
            oauth::access_token_is_expired(secret.as_str(), oauth::REFRESH_LEEWAY_SECS)
        }
        _ => false,
    }
}

/// Rotates the expired ChatGPT access token with the stored refresh token.
///
/// `Ok(None)` means there was nothing stored to refresh (first connect); an
/// `Err` means the refresh itself failed and the interactive flow should
/// run instead.
fn refresh_chatgpt_oauth_token(store: &dyn SecretStore) -> Result<Option<SecretBuf>, String> {
    let Some(refresh) = store
        .get(oauth::CHATGPT_REFRESH_CREDENTIAL_ID)
        .map_err(|err| err.to_string())?
    else {
        return Ok(None);
    };
    let token = oauth::refresh_chatgpt_token(refresh.as_str()).map_err(|err| err.to_string())?;
    persist_chatgpt_oauth_token(store, &token).map(Some)
}

fn load_current_registry() -> ProviderRegistry {
    if zug_platform::dry_run_enabled() {
        return ProviderRegistry::empty();
    }
    let dir = zug_config::ConfigPaths::from_env().dir;
    zug_ai::load_registry(&dir).unwrap_or_else(|_| ProviderRegistry::empty())
}

fn connected_providers(registry: &ProviderRegistry) -> [bool; FEATURED_PROVIDERS.len()] {
    if zug_platform::dry_run_enabled() {
        return [false; FEATURED_PROVIDERS.len()];
    }
    let store = CredentialManagerStore::new();
    std::array::from_fn(|idx| {
        let provider_id = FEATURED_PROVIDERS[idx].id;
        if preset(provider_id).is_some_and(|p| p.auth == AuthStyle::None) {
            registry.find_provider(provider_id).is_some()
        } else {
            store.get(provider_id).ok().flatten().is_some()
        }
    })
}

fn read_clipboard_text() -> Option<String> {
    if zug_platform::dry_run_enabled() {
        return None;
    }
    #[cfg(windows)]
    {
        clipboard_win::get_clipboard_string().ok()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// `http://` or `https://` followed by a non-empty host.
fn is_http_url(text: &str) -> bool {
    let trimmed = text.trim();
    ["http://", "https://"].iter().any(|scheme| {
        trimmed
            .get(..scheme.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
            && trimmed
                .get(scheme.len()..)
                .is_some_and(|host| !host.trim_matches('/').is_empty())
    })
}

pub fn timeout_label(secs: u64) -> &'static str {
    match secs {
        0 => "Never",
        1..=120 => "2 min",
        121..=300 => "5 min",
        301..=900 => "15 min",
        _ => "30 min",
    }
}

/// Renders the rich Settings → AI provider cards, model enablement toggles,
/// default model indicator, and Quick AI session persistence controls.
///
/// Every colour comes from [`active_palette`], so the pane follows the
/// Birch Paper / Moonlit Pine switch like the rest of Settings.
pub fn render_ai_providers_section(ai_state: &AiSettingsState) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let (expanded, status_msg, busy, custom_url, registry, connected) = {
        let guard = ai_state.inner.lock().expect("ai settings lock");
        (
            guard.expanded_provider.clone(),
            guard.status_message.clone(),
            guard.busy_provider.clone(),
            guard.custom_base_url.clone(),
            Arc::clone(&guard.registry),
            guard.connected,
        )
    };

    let mut container = div().flex().flex_col().gap(px(layout.spacing[2]));
    container = container.child(persistence_card(ai_state, registry.quick_ai_timeout_secs));
    if let Some(msg) = status_msg {
        container = container.child(status_banner(&msg));
    }
    for (provider, connected) in FEATURED_PROVIDERS.iter().zip(connected) {
        container = container.child(provider_card(
            ai_state,
            provider,
            connected,
            expanded.as_deref() == Some(provider.id),
            busy.as_deref() == Some(provider.id),
            &registry,
            &custom_url,
        ));
    }
    container
}

/// `Keep Quick AI Chat Open` card: a 5 px pill per persistence window.
fn persistence_card(ai_state: &AiSettingsState, timeout_secs: u64) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let mut pills = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[1]));
    for (secs, label) in [
        (120_u64, "2m"),
        (300, "5m"),
        (900, "15m"),
        (1800, "30m"),
        (0, "Never"),
    ] {
        let active = timeout_secs == secs;
        let click_state = ai_state.clone();
        let pill = div()
            .id(gpui::SharedString::from(format!("ai-timeout-{secs}")))
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .h(px(24.0))
            .px(px(layout.spacing[2]))
            .rounded(px(tokens.radii.control))
            .bg(gpui_color(if active {
                palette.accent_soft
            } else {
                palette.surface
            }))
            .border(px(1.0))
            .border_color(gpui_color(if active {
                palette.accent_border
            } else {
                palette.border
            }))
            .text_size(px(tokens.type_.type_tag.size))
            .font_weight(FontWeight(if active { 600.0 } else { 500.0 }))
            .text_color(gpui_color(if active {
                palette.accent
            } else {
                palette.ink
            }))
            .child(label)
            .on_click(move |_, window, _| {
                click_state.set_timeout_secs(secs);
                window.refresh();
            });
        pills = pills.child(pill);
    }
    div()
        .flex()
        .flex_col()
        .gap(px(layout.spacing[2]))
        .p(px(layout.spacing[3]))
        .rounded(px(tokens.radii.card))
        .border(px(1.0))
        .border_color(gpui_color(palette.border))
        .bg(gpui_color(palette.card))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(tokens.type_.row_title.size))
                        .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                        .text_color(gpui_color(palette.ink))
                        .child("Keep Quick AI Chat Open"),
                )
                .child(
                    div()
                        .text_size(px(tokens.type_.row_subtitle.size))
                        .text_color(gpui_color(palette.muted))
                        .child("Remember your conversation when reopening Zug"),
                ),
        )
        .child(pills)
}

/// Connection status line for the pane (success text or an error).
fn status_banner(message: &str) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    div()
        .px(px(tokens.layout.spacing[3]))
        .py(px(tokens.layout.spacing[2]))
        .rounded(px(tokens.radii.card))
        .border(px(1.0))
        .border_color(gpui_color(palette.accent_border))
        .bg(gpui_color(palette.accent_soft))
        .text_size(px(tokens.type_.row_subtitle.size))
        .text_color(gpui_color(palette.ink))
        .child(message.to_owned())
}

/// One provider card: clickable header plus the expanded detail body.
fn provider_card(
    ai_state: &AiSettingsState,
    provider: &FeaturedProvider,
    connected: bool,
    is_expanded: bool,
    is_busy: bool,
    registry: &ProviderRegistry,
    custom_url: &str,
) -> gpui::Div {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let reg_entry = registry.find_provider(provider.id);
    let enabled_count = reg_entry
        .map(|entry| entry.models.iter().filter(|model| model.enabled).count())
        .unwrap_or(0);
    let total_count = reg_entry.map(|entry| entry.models.len()).unwrap_or(0);
    let status_label = if is_busy {
        "Connecting…".to_owned()
    } else if connected {
        if total_count > 0 {
            format!("Connected \u{00B7} {enabled_count}/{total_count} models")
        } else {
            "Connected".to_owned()
        }
    } else {
        "Add".to_owned()
    };

    let toggle_state = ai_state.clone();
    let provider_id = provider.id;
    let header_row = div()
        .id(gpui::SharedString::from(format!("ai-prov-{}", provider.id)))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .px(px(layout.spacing[3]))
        .py(px(layout.spacing[2]))
        .hover(|style| style.bg(gpui_color(palette.row_hover)))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(px(28.0))
                .rounded(px(tokens.radii.control))
                .bg(gpui_color(if connected {
                    palette.accent_soft
                } else {
                    palette.surface
                }))
                .child(
                    svg()
                        .path(provider.logo_path)
                        .size(px(16.0))
                        .text_color(gpui_color(if connected {
                            palette.accent
                        } else {
                            palette.ink
                        })),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(1.0))
                .overflow_hidden()
                .child(
                    div()
                        .text_size(px(tokens.type_.row_title.size))
                        .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                        .text_color(gpui_color(palette.ink))
                        .truncate()
                        .child(provider.name),
                )
                .child(
                    div()
                        .text_size(px(tokens.type_.row_subtitle.size))
                        .text_color(gpui_color(palette.muted))
                        .truncate()
                        .child(provider.subtitle),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .px(px(layout.spacing[2]))
                .py(px(2.0))
                .rounded(px(tokens.radii.pill))
                .bg(gpui_color(if connected {
                    palette.surface
                } else {
                    palette.accent_soft
                }))
                .text_size(px(tokens.type_.type_tag.size))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(if connected {
                    palette.success
                } else {
                    palette.accent
                }))
                .child(status_label),
        )
        .on_click(move |_, window, _| {
            toggle_state.toggle_expanded(provider_id);
            window.refresh();
        });

    let mut card = div()
        .flex()
        .flex_col()
        .rounded(px(tokens.radii.card))
        .border(px(1.0))
        .border_color(gpui_color(if is_expanded {
            palette.accent_border
        } else {
            palette.border
        }))
        .bg(gpui_color(palette.card))
        .overflow_hidden()
        .child(header_row);

    if !is_expanded {
        return card;
    }

    let mut details = div()
        .flex()
        .flex_col()
        .gap(px(layout.spacing[2]))
        .px(px(layout.spacing[3]))
        .pt(px(layout.spacing[2]))
        .pb(px(layout.spacing[3]))
        .border_t_1()
        .border_color(gpui_color(palette.divider));

    // Action bar: Connect / Sign In / Disconnect.
    let mut actions = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[1]));
    if provider.is_oauth {
        let state = ai_state.clone();
        actions = actions.child(action_button(
            "ai-btn-oauth-chatgpt",
            if connected {
                "Re-authenticate ChatGPT"
            } else {
                "Sign in with ChatGPT"
            },
            true,
            move |window| {
                state.connect_oauth_chatgpt();
                window.refresh();
            },
        ));
    } else if provider.is_local {
        let state = ai_state.clone();
        actions = actions.child(action_button(
            "ai-btn-ollama-detect",
            "Detect Local Models",
            true,
            move |window| {
                state.connect_local_ollama();
                window.refresh();
            },
        ));
    } else {
        if provider.needs_base_url {
            let state = ai_state.clone();
            actions = actions.child(action_button(
                "ai-btn-custom-url",
                if custom_url.is_empty() {
                    "Paste Base URL"
                } else {
                    "Update Base URL"
                },
                false,
                move |window| {
                    state.paste_base_url_from_clipboard();
                    window.refresh();
                },
            ));
        }
        let state = ai_state.clone();
        let provider_id = provider.id.to_owned();
        actions = actions.child(action_button(
            format!("ai-btn-paste-key-{}", provider.id),
            if connected {
                "Replace Key from Clipboard"
            } else {
                "Paste API Key & Connect"
            },
            true,
            move |window| {
                state.connect_api_key_from_clipboard(&provider_id);
                window.refresh();
            },
        ));
    }
    if connected {
        let state = ai_state.clone();
        let provider_id = provider.id.to_owned();
        actions = actions.child(action_button(
            format!("ai-btn-disc-{}", provider.id),
            "Disconnect",
            false,
            move |window| {
                state.disconnect_provider(&provider_id);
                window.refresh();
            },
        ));
    }
    details = details.child(actions);

    if provider.needs_base_url && !custom_url.is_empty() {
        details = details.child(
            div()
                .font_family(tokens.type_.family_mono.clone())
                .text_size(px(tokens.type_.type_tag.size))
                .text_color(gpui_color(palette.muted))
                .truncate()
                .child(format!("Endpoint: {custom_url}")),
        );
    }

    if let Some(entry) = reg_entry {
        if !entry.models.is_empty() {
            let state_all = ai_state.clone();
            let id_all = provider.id.to_owned();
            let state_none = ai_state.clone();
            let id_none = provider.id.to_owned();
            details = details.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_family(tokens.type_.family_mono.clone())
                            .text_size(px(tokens.type_.type_tag.size))
                            .text_color(gpui_color(palette.muted))
                            .child(format!(
                                "Available models ({}/{} enabled)",
                                enabled_count,
                                entry.models.len()
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(layout.spacing[1]))
                            .child(action_button(
                                format!("ai-en-all-{}", provider.id),
                                "Enable All",
                                false,
                                move |window| {
                                    state_all.set_all_models_enabled(&id_all, true);
                                    window.refresh();
                                },
                            ))
                            .child(action_button(
                                format!("ai-dis-all-{}", provider.id),
                                "Disable All",
                                false,
                                move |window| {
                                    state_none.set_all_models_enabled(&id_none, false);
                                    window.refresh();
                                },
                            )),
                    ),
            );

            let mut model_list = div().flex().flex_col().gap(px(2.0));
            for (idx, model) in entry.models.iter().take(24).enumerate() {
                let is_default = registry
                    .default_provider
                    .as_deref()
                    .is_some_and(|active| active.eq_ignore_ascii_case(provider.id))
                    && registry.default_model.as_deref() == Some(model.id.as_str());
                let state_toggle = ai_state.clone();
                let id_toggle = provider.id.to_owned();
                let model_toggle = model.id.clone();
                let state_default = ai_state.clone();
                let id_default = provider.id.to_owned();
                let model_default = model.id.clone();

                let row = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(layout.spacing[2]))
                    .min_h(px(28.0))
                    .px(px(6.0))
                    .rounded(px(tokens.radii.control))
                    .hover(|style| style.bg(gpui_color(palette.row_hover)))
                    .child(
                        div()
                            .id(gpui::SharedString::from(format!(
                                "ai-mod-tog-{}-{idx}",
                                provider.id
                            )))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(layout.spacing[1]))
                            .flex_1()
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .size(px(16.0))
                                    .rounded(px(tokens.radii.control))
                                    .bg(gpui_color(if model.enabled {
                                        palette.accent_btn
                                    } else {
                                        palette.surface
                                    }))
                                    .border(px(1.0))
                                    .border_color(gpui_color(if model.enabled {
                                        palette.accent_btn
                                    } else {
                                        palette.border
                                    }))
                                    .text_size(px(10.0))
                                    .text_color(gpui_color(palette.accent_btn_ink()))
                                    .child(if model.enabled { "\u{2713}" } else { "" }),
                            )
                            .child(
                                div()
                                    .font_family(tokens.type_.family_mono.clone())
                                    .text_size(px(tokens.type_.type_tag.size))
                                    .text_color(gpui_color(if model.enabled {
                                        palette.ink
                                    } else {
                                        palette.muted
                                    }))
                                    .truncate()
                                    .child(model.id.clone()),
                            )
                            .on_click(move |_, window, _| {
                                state_toggle.toggle_model(&id_toggle, &model_toggle);
                                window.refresh();
                            }),
                    )
                    .child(
                        div()
                            .id(gpui::SharedString::from(format!(
                                "ai-mod-def-{}-{idx}",
                                provider.id
                            )))
                            .flex_shrink_0()
                            .px(px(layout.spacing[1]))
                            .py(px(2.0))
                            .rounded(px(tokens.radii.control))
                            .bg(gpui_color(if is_default {
                                palette.accent_soft
                            } else {
                                palette.surface
                            }))
                            .text_size(px(tokens.type_.type_tag.size))
                            .font_weight(FontWeight(if is_default { 600.0 } else { 400.0 }))
                            .text_color(gpui_color(if is_default {
                                palette.accent
                            } else {
                                palette.muted
                            }))
                            .child(if is_default { "Default" } else { "Set Default" })
                            .on_click(move |_, window, _| {
                                state_default.set_default_model(&id_default, &model_default);
                                window.refresh();
                            }),
                    );
                model_list = model_list.child(row);
            }
            details = details.child(model_list);
        }
    }

    card = card.child(details);
    card
}

/// 24 px high action button: solid `accent_btn` for the primary action,
/// hairline `surface` otherwise.
fn action_button(
    id: impl Into<gpui::SharedString>,
    label: &str,
    primary: bool,
    on_press: impl Fn(&mut gpui::Window) + 'static,
) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    div()
        .id(id.into())
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .h(px(24.0))
        .px(px(tokens.layout.spacing[2]))
        .rounded(px(tokens.radii.control))
        .border(px(1.0))
        .border_color(gpui_color(if primary {
            palette.accent_btn
        } else {
            palette.border
        }))
        .bg(gpui_color(if primary {
            palette.accent_btn
        } else {
            palette.surface
        }))
        .text_size(px(tokens.type_.type_tag.size))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(if primary {
            palette.accent_btn_ink()
        } else {
            palette.ink
        }))
        .child(label.to_owned())
        .on_click(move |_, window, _| on_press(window))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `DIRTY` is process-wide, so the flag tests must not interleave.
    static DIRTY_MUTEX: Mutex<()> = Mutex::new(());

    #[test]
    fn oauth_pair_is_persisted_under_two_credential_targets() {
        let store = zug_ai::MemorySecretStore::new();
        let token = oauth::OAuthToken {
            access_token: "access-token".to_owned(),
            refresh_token: Some("refresh-token".to_owned()),
            account_id: None,
        };
        let access = persist_chatgpt_oauth_token(&store, &token).expect("persisted");
        assert_eq!(access.as_str(), "access-token");
        assert_eq!(
            store
                .get(CHATGPT_PROVIDER_ID)
                .unwrap()
                .map(|secret| secret.as_str().to_owned()),
            Some("access-token".to_owned())
        );
        // The refresh token lives under its own target, not beside the
        // access token.
        assert_ne!(oauth::CHATGPT_REFRESH_CREDENTIAL_ID, CHATGPT_PROVIDER_ID);
        assert_eq!(
            store
                .get(oauth::CHATGPT_REFRESH_CREDENTIAL_ID)
                .unwrap()
                .map(|secret| secret.as_str().to_owned()),
            Some("refresh-token".to_owned())
        );
    }

    #[test]
    fn rotating_the_access_token_keeps_the_stored_refresh_token() {
        let store = zug_ai::MemorySecretStore::new();
        let first = oauth::OAuthToken {
            access_token: "access-1".to_owned(),
            refresh_token: Some("refresh-1".to_owned()),
            account_id: None,
        };
        persist_chatgpt_oauth_token(&store, &first).unwrap();
        // A provider reply that omits the (unchanged) refresh token must not
        // delete the stored one.
        let rotated = oauth::OAuthToken {
            access_token: "access-2".to_owned(),
            refresh_token: None,
            account_id: None,
        };
        persist_chatgpt_oauth_token(&store, &rotated).unwrap();
        assert_eq!(
            store
                .get(CHATGPT_PROVIDER_ID)
                .unwrap()
                .map(|secret| secret.as_str().to_owned()),
            Some("access-2".to_owned())
        );
        assert_eq!(
            store
                .get(oauth::CHATGPT_REFRESH_CREDENTIAL_ID)
                .unwrap()
                .map(|secret| secret.as_str().to_owned()),
            Some("refresh-1".to_owned())
        );
    }

    #[test]
    fn expired_stored_jwt_recommends_a_refresh() {
        let store = zug_ai::MemorySecretStore::new();
        let expired = format!(
            "header.{}.signature",
            oauth::base64url_no_pad(br#"{"exp":1700000000}"#)
        );
        store
            .set(CHATGPT_PROVIDER_ID, &SecretBuf::from_text(&expired))
            .unwrap();
        assert!(stored_chatgpt_token_is_expired(&store));
        // Opaque keys cannot be dated, so they keep the old behaviour.
        store
            .set(CHATGPT_PROVIDER_ID, &SecretBuf::from_text("opaque-key"))
            .unwrap();
        assert!(!stored_chatgpt_token_is_expired(&store));
        assert!(!stored_chatgpt_token_is_expired(
            &zug_ai::MemorySecretStore::new()
        ));
    }

    #[test]
    fn api_key_and_base_url_text_are_told_apart() {
        for url in [
            "https://api.example.com/v1",
            "  http://localhost:11434  ",
            "HTTPS://EXAMPLE.COM",
        ] {
            assert!(is_http_url(url), "{url:?} is a URL");
        }
        for key in [
            "sk-1234567890abcdef",
            "https://",
            "ftp://example.com",
            "not a url at all",
            "",
        ] {
            assert!(!is_http_url(key), "{key:?} is not an http(s) URL");
        }
    }

    #[test]
    fn finish_connect_flags_the_ui_dirty_once() {
        let _guard = DIRTY_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        let state = AiSettingsState::new();
        let _ = take_dirty(); // clear whatever an earlier test left
        state.finish_connect("custom", Ok("connected".to_owned()));
        assert!(take_dirty(), "a finished connect must request a repaint");
        assert!(!take_dirty(), "the flag is consumed by the first reader");
    }

    #[test]
    fn a_failed_connect_also_flags_dirty() {
        let _guard = DIRTY_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        let state = AiSettingsState::new();
        let _ = take_dirty();
        state.finish_connect("custom", Err("boom".to_owned()));
        assert!(take_dirty(), "errors need a repaint too");
    }
}
