//! Typed config structs (deserialized from the four TOML files).

use serde::{Deserialize, Serialize};

fn default_hotkey() -> String {
    "Alt+Space".to_string()
}
fn default_theme() -> String {
    "system".to_string()
}
fn default_true() -> bool {
    true
}

/// `config.toml` — main settings (CORE-22 Settings UI is a view over this).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    /// Launcher hotkey, e.g. `"Alt+Space"`.
    #[serde(default = "default_hotkey")]
    pub hotkey: String,
    /// UI theme: `"system"`, `"dark"`, or `"light"`.
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Disable open/selection motion.
    #[serde(default)]
    pub reduce_motion: bool,
    /// Show the "Quick AI  Tab" hint in the search bar.
    #[serde(default = "default_true")]
    pub show_quick_ai_hint: bool,
    /// Start Zug at Windows logon.
    #[serde(default)]
    pub launch_at_login: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            hotkey: default_hotkey(),
            theme: default_theme(),
            reduce_motion: false,
            show_quick_ai_hint: true,
            launch_at_login: false,
        }
    }
}

/// One text-expansion snippet.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    /// Keyword the user types to trigger expansion.
    #[serde(default)]
    pub keyword: String,
    /// Replacement text.
    #[serde(default)]
    pub text: String,
    /// Optional human description (shown in search / Settings).
    #[serde(default)]
    pub description: String,
}

/// `snippets.toml` wrapper (one `[[snippets]]` table per entry).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnippetsFile {
    /// All snippets.
    #[serde(default)]
    pub snippets: Vec<Snippet>,
}

/// One URL/path quicklink template.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quicklink {
    /// Display name.
    #[serde(default)]
    pub name: String,
    /// URL or path template (may contain `{argument}` placeholders).
    #[serde(default)]
    pub url: String,
    /// Optional description.
    #[serde(default)]
    pub description: String,
}

/// `quicklinks.toml` wrapper (one `[[quicklinks]]` table per entry).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuicklinksFile {
    /// All quicklinks.
    #[serde(default)]
    pub quicklinks: Vec<Quicklink>,
}

/// One AI provider endpoint. API keys are NOT stored here (Credential
/// Manager via `keyring`, per `docs/spec/ai-byok.md`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provider {
    /// Provider name (also accepts `id` when reading, for YAML compat).
    #[serde(default, alias = "id")]
    pub name: String,
    /// OpenAI-compatible base URL.
    #[serde(default)]
    pub base_url: String,
    /// Model ids offered by this provider, if known.
    #[serde(default)]
    pub models: Vec<String>,
}

/// `providers.toml` wrapper (one `[[providers]]` table per entry).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvidersFile {
    /// All configured providers.
    #[serde(default)]
    pub providers: Vec<Provider>,
}

/// Fully-loaded view of all four files.
///
/// The watcher keeps one of these behind an `Arc<RwLock<..>>` and swaps the
/// whole snapshot on every successful reload, so readers never observe a
/// half-updated mix of files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigSnapshot {
    /// Main settings (`config.toml`).
    pub app: AppConfig,
    /// Snippets (`snippets.toml`).
    pub snippets: Vec<Snippet>,
    /// Quicklinks (`quicklinks.toml`).
    pub quicklinks: Vec<Quicklink>,
    /// Providers (`providers.toml`).
    pub providers: Vec<Provider>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_files_use_defaults() {
        let app: AppConfig = toml::from_str("").unwrap();
        assert_eq!(app, AppConfig::default());
        assert_eq!(app.hotkey, "Alt+Space");
        let snippets: SnippetsFile = toml::from_str("").unwrap();
        assert!(snippets.snippets.is_empty());
    }

    #[test]
    fn unknown_keys_are_ignored_on_read() {
        let app: AppConfig =
            toml::from_str("hotkey = \"Ctrl+Space\"\nunknown_future_key = 42\n").unwrap();
        assert_eq!(app.hotkey, "Ctrl+Space");
    }

    #[test]
    fn provider_accepts_id_alias() {
        let p: Provider =
            toml::from_str("id = \"openai\"\nbase_url = \"https://api.openai.com/v1\"\n").unwrap();
        assert_eq!(p.name, "openai");
    }
}
