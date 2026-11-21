//! Settings → AI provider onboarding, model enablement, and Quick AI preferences.
//!
//! Supports easy, low-friction setup for:
//! OpenCode Go, OpenRouter, ChatGPT Subscription (Hermes/Codex OAuth PKCE),
//! Ollama (local auto-detect), Anthropic, Mistral, Command Code, and
//! OpenAI-Compatible custom endpoints.

use std::sync::{Arc, Mutex};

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
use zug_ui::Tokens;

use crate::gpui_color;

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
            guard.busy_provider = Some("openai-codex".to_owned());
            guard.status_message = Some(
                "Signing in with ChatGPT (checking local Hermes/Codex auth or opening browser)..."
                    .to_owned(),
            );
        }
        std::thread::spawn(move || {
            let outcome = oauth::run_chatgpt_oauth_login();
            match outcome {
                Ok(token) => {
                    let store = CredentialManagerStore::new();
                    let secret = SecretBuf::from_text(&token.access_token);
                    let save_res = store.set("openai-codex", &secret);
                    if let Err(err) = save_res {
                        state.finish_connect("openai-codex", Err(err.to_string()));
                        return;
                    }
                    let base_url = preset("openai-codex")
                        .map(|p| p.base_url.to_owned())
                        .unwrap_or_default();
                    let models = discover_models_live(
                        "openai-codex",
                        &base_url,
                        Some(&secret),
                        zug_ai::AdapterKind::OpenAi,
                    );
                    state.save_connected_provider("openai-codex", base_url, models);
                    state.finish_connect(
                        "openai-codex",
                        Ok("Connected ChatGPT Subscription — models ready.".to_owned()),
                    );
                }
                Err(err) => {
                    state.finish_connect("openai-codex", Err(err.to_string()));
                }
            }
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

    fn connect_api_key_from_clipboard(&self, provider_id: &str) {
        let provider_id = provider_id.to_owned();
        let clip_text = read_clipboard_text().unwrap_or_default();
        let trimmed = clip_text.trim().to_owned();
        if trimmed.is_empty() {
            self.set_status(
                "Copy your API key to the clipboard first, then click Paste & Connect.",
            );
            return;
        }
        if provider_id == "custom"
            && (trimmed.starts_with("http://") || trimmed.starts_with("https://"))
        {
            if let Ok(mut guard) = self.inner.lock() {
                guard.custom_base_url = trimmed.clone();
                guard.status_message = Some(format!(
                    "Custom Base URL set to {trimmed}. Now copy your API key and click Paste Key & Connect."
                ));
            }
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
                "Copy your OpenAI-compatible Base URL (https://...) first and click Paste URL, then paste your API key.",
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
        if let Ok(mut guard) = self.inner.lock() {
            guard.busy_provider = None;
            guard.status_message = Some(match result {
                Ok(msg) => msg,
                Err(err) => format!("Connection error: {err}"),
            });
        }
    }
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
pub fn render_ai_providers_section(ai_state: &AiSettingsState) -> impl IntoElement {
    let tokens = Tokens::get();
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

    let mut container = div().flex().flex_col().gap(px(10.0));

    // Quick AI chat persistence timeout selector
    let timeout_secs = registry.quick_ai_timeout_secs;
    let mut timeout_pills = div().flex().flex_row().items_center().gap(px(4.0));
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
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .bg(gpui_color(if active {
                tokens.color.accent_soft
            } else {
                tokens.color.kbd_bg
            }))
            .border(px(1.0))
            .border_color(gpui_color(if active {
                tokens.color.accent
            } else {
                tokens.color.kbd_border
            }))
            .text_size(px(11.5))
            .font_weight(FontWeight(if active { 600.0 } else { 500.0 }))
            .text_color(gpui_color(if active {
                tokens.color.text_primary
            } else {
                tokens.color.text_secondary
            }))
            .child(label)
            .on_click(move |_, window, _| {
                click_state.set_timeout_secs(secs);
                window.refresh();
            });
        timeout_pills = timeout_pills.child(pill);
    }

    container = container.child(
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(14.0))
            .py(px(10.0))
            .rounded(px(10.0))
            .bg(gpui_color(tokens.color.kbd_bg))
            .border(px(1.0))
            .border_color(gpui_color(tokens.color.divider))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight(500.0))
                            .text_color(gpui_color(tokens.color.text_primary))
                            .child("Keep Quick AI Chat Open"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(gpui_color(tokens.color.text_tertiary))
                            .child("Remember your conversation when reopening Zug"),
                    ),
            )
            .child(timeout_pills),
    );

    if let Some(msg) = status_msg {
        container = container.child(
            div()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .bg(gpui_color(tokens.color.tag_bg))
                .border(px(1.0))
                .border_color(gpui_color(tokens.color.accent))
                .text_size(px(12.0))
                .text_color(gpui_color(tokens.color.text_primary))
                .child(msg),
        );
    }

    // Provider cards
    for (provider, connected) in FEATURED_PROVIDERS.iter().zip(connected) {
        let is_expanded = expanded.as_deref() == Some(provider.id);
        let is_busy = busy.as_deref() == Some(provider.id);
        let reg_entry = registry.find_provider(provider.id);
        let enabled_count = reg_entry
            .map(|e| e.models.iter().filter(|m| m.enabled).count())
            .unwrap_or(0);
        let total_count = reg_entry.map(|e| e.models.len()).unwrap_or(0);

        let status_label = if is_busy {
            "Connecting...".to_owned()
        } else if connected {
            if total_count > 0 {
                format!("Connected · {enabled_count}/{total_count} models")
            } else {
                "Connected".to_owned()
            }
        } else {
            "Add".to_owned()
        };

        let toggle_state = ai_state.clone();
        let pid = provider.id;
        let header_row =
            div()
                .id(gpui::SharedString::from(format!("ai-prov-{}", provider.id)))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .px(px(14.0))
                .py(px(10.0))
                .hover(|s| s.bg(gpui_color(tokens.color.row_hover)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .size(px(28.0))
                        .rounded(px(7.0))
                        .bg(gpui_color(if connected {
                            tokens.color.accent_soft
                        } else {
                            tokens.color.kbd_bg
                        }))
                        .child(svg().path(provider.logo_path).size(px(16.0)).text_color(
                            gpui_color(if connected {
                                tokens.color.accent
                            } else {
                                tokens.color.text_primary
                            }),
                        )),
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
                                .text_size(px(13.0))
                                .font_weight(FontWeight(600.0))
                                .text_color(gpui_color(tokens.color.text_primary))
                                .truncate()
                                .child(provider.name),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(gpui_color(tokens.color.text_tertiary))
                                .truncate()
                                .child(provider.subtitle),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(gpui_color(if connected {
                            tokens.color.kbd_bg
                        } else {
                            tokens.color.accent_soft
                        }))
                        .text_size(px(11.5))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(if connected {
                            tokens.color.success
                        } else {
                            tokens.color.tag_text
                        }))
                        .child(status_label),
                )
                .on_click(move |_, window, _| {
                    toggle_state.toggle_expanded(pid);
                    window.refresh();
                });

        let mut card = div()
            .flex()
            .flex_col()
            .rounded(px(10.0))
            .bg(gpui_color(tokens.color.kbd_bg))
            .border(px(1.0))
            .border_color(gpui_color(if is_expanded {
                tokens.color.accent
            } else {
                tokens.color.divider
            }))
            .overflow_hidden()
            .child(header_row);

        if is_expanded {
            let mut details = div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .px(px(14.0))
                .pb(px(12.0))
                .pt(px(8.0))
                .border_t_1()
                .border_color(gpui_color(tokens.color.divider));

            // Action bar: Connect / Sign In / Disconnect
            let mut actions = div().flex().flex_row().items_center().gap(px(8.0));
            if provider.is_oauth {
                let st = ai_state.clone();
                actions = actions.child(action_button(
                    "ai-btn-oauth-chatgpt",
                    if connected {
                        "Re-authenticate ChatGPT"
                    } else {
                        "Sign in with ChatGPT"
                    },
                    true,
                    move |window| {
                        st.connect_oauth_chatgpt();
                        window.refresh();
                    },
                ));
            } else if provider.is_local {
                let st = ai_state.clone();
                actions = actions.child(action_button(
                    "ai-btn-ollama-detect",
                    "Detect Local Models",
                    true,
                    move |window| {
                        st.connect_local_ollama();
                        window.refresh();
                    },
                ));
            } else {
                if provider.needs_base_url {
                    let st_url = ai_state.clone();
                    let url_label = if custom_url.is_empty() {
                        "Paste Base URL"
                    } else {
                        "Update Base URL"
                    };
                    actions = actions.child(action_button(
                        "ai-btn-custom-url",
                        url_label,
                        false,
                        move |window| {
                            st_url.connect_api_key_from_clipboard("custom");
                            window.refresh();
                        },
                    ));
                }
                let st_key = ai_state.clone();
                let pid_str = provider.id.to_owned();
                actions = actions.child(action_button(
                    format!("ai-btn-paste-key-{}", provider.id),
                    if connected {
                        "Replace Key from Clipboard"
                    } else {
                        "Paste API Key & Connect"
                    },
                    true,
                    move |window| {
                        st_key.connect_api_key_from_clipboard(&pid_str);
                        window.refresh();
                    },
                ));
            }
            if connected {
                let st_disc = ai_state.clone();
                let pid_disc = provider.id.to_owned();
                actions = actions.child(action_button(
                    format!("ai-btn-disc-{}", provider.id),
                    "Disconnect",
                    false,
                    move |window| {
                        st_disc.disconnect_provider(&pid_disc);
                        window.refresh();
                    },
                ));
            }
            details = details.child(actions);

            if provider.needs_base_url && !custom_url.is_empty() {
                details = details.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(gpui_color(tokens.color.text_tertiary))
                        .child(format!("Endpoint: {custom_url}")),
                );
            }

            // Models list with Enable All / per-model toggles / Set Default
            if let Some(entry) = reg_entry {
                if !entry.models.is_empty() {
                    let st_all = ai_state.clone();
                    let pid_all = provider.id.to_owned();
                    let st_none = ai_state.clone();
                    let pid_none = provider.id.to_owned();
                    details = details.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .pt(px(4.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight(600.0))
                                    .text_color(gpui_color(tokens.color.text_secondary))
                                    .child(format!(
                                        "Available Models ({enabled_count}/{} enabled)",
                                        entry.models.len()
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(6.0))
                                    .child(action_button(
                                        format!("ai-en-all-{}", provider.id),
                                        "Enable All",
                                        false,
                                        move |window| {
                                            st_all.set_all_models_enabled(&pid_all, true);
                                            window.refresh();
                                        },
                                    ))
                                    .child(action_button(
                                        format!("ai-dis-all-{}", provider.id),
                                        "Disable All",
                                        false,
                                        move |window| {
                                            st_none.set_all_models_enabled(&pid_none, false);
                                            window.refresh();
                                        },
                                    )),
                            ),
                    );

                    let mut model_list = div().flex().flex_col().gap(px(4.0));
                    for (idx, model) in entry.models.iter().take(24).enumerate() {
                        let is_default = registry
                            .default_provider
                            .as_deref()
                            .is_some_and(|p| p.eq_ignore_ascii_case(provider.id))
                            && registry.default_model.as_deref() == Some(model.id.as_str());
                        let st_tog = ai_state.clone();
                        let pid_t = provider.id.to_owned();
                        let mid_t = model.id.clone();
                        let st_def = ai_state.clone();
                        let pid_d = provider.id.to_owned();
                        let mid_d = model.id.clone();

                        let row = div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(gpui_color(tokens.color.row_hover))
                            .child(
                                div()
                                    .id(gpui::SharedString::from(format!(
                                        "ai-mod-tog-{}-{idx}",
                                        provider.id
                                    )))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .flex_1()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .size(px(14.0))
                                            .rounded(px(4.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .bg(gpui_color(if model.enabled {
                                                tokens.color.accent
                                            } else {
                                                tokens.color.kbd_bg
                                            }))
                                            .border(px(1.0))
                                            .border_color(gpui_color(if model.enabled {
                                                tokens.color.accent
                                            } else {
                                                tokens.color.kbd_border
                                            }))
                                            .text_size(px(10.0))
                                            .text_color(gpui_color(tokens.color.text_primary))
                                            .child(if model.enabled { "\u{2713}" } else { "" }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(gpui_color(if model.enabled {
                                                tokens.color.text_primary
                                            } else {
                                                tokens.color.text_tertiary
                                            }))
                                            .truncate()
                                            .child(model.id.clone()),
                                    )
                                    .on_click(move |_, window, _| {
                                        st_tog.toggle_model(&pid_t, &mid_t);
                                        window.refresh();
                                    }),
                            )
                            .child(
                                div()
                                    .id(gpui::SharedString::from(format!(
                                        "ai-mod-def-{}-{idx}",
                                        provider.id
                                    )))
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .bg(gpui_color(if is_default {
                                        tokens.color.accent_soft
                                    } else {
                                        tokens.color.kbd_bg
                                    }))
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight(if is_default { 600.0 } else { 400.0 }))
                                    .text_color(gpui_color(if is_default {
                                        tokens.color.tag_text
                                    } else {
                                        tokens.color.text_tertiary
                                    }))
                                    .child(if is_default { "Default" } else { "Set Default" })
                                    .on_click(move |_, window, _| {
                                        st_def.set_default_model(&pid_d, &mid_d);
                                        window.refresh();
                                    }),
                            );
                        model_list = model_list.child(row);
                    }
                    details = details.child(model_list);
                }
            }

            card = card.child(details);
        }
        container = container.child(card);
    }

    container
}

fn action_button(
    id: impl Into<gpui::SharedString>,
    label: &str,
    primary: bool,
    on_press: impl Fn(&mut gpui::Window) + 'static,
) -> impl IntoElement {
    let tokens = Tokens::get();
    div()
        .id(id.into())
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(6.0))
        .bg(gpui_color(if primary {
            tokens.color.accent
        } else {
            tokens.color.kbd_bg
        }))
        .border(px(1.0))
        .border_color(gpui_color(if primary {
            tokens.color.accent
        } else {
            tokens.color.kbd_border
        }))
        .text_size(px(11.5))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(tokens.color.text_primary))
        .child(label.to_owned())
        .on_click(move |_, window, _| on_press(window))
}
