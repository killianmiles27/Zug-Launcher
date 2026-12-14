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
fn default_gap_px() -> u32 {
    8
}
fn default_sensitivity_pct() -> u32 {
    60
}
fn default_scale_pct() -> u32 {
    100
}
fn default_quick_ai_hotkey() -> String {
    "Tab".to_string()
}
fn default_actions_hotkey() -> String {
    "Ctrl+K".to_string()
}
fn default_dark_theme() -> String {
    "Zug Dark".to_string()
}
fn default_light_theme() -> String {
    "Zug Light".to_string()
}
fn default_show_on_screen() -> String {
    "Screen containing mouse".to_string()
}
fn default_pop_to_root_secs() -> u32 {
    90
}
fn default_root_search_sensitivity() -> String {
    "High".to_string()
}
fn default_app_hotkey_action() -> String {
    "Toggle Visibility".to_string()
}
fn default_app_search_scopes() -> Vec<String> {
    vec![
        r"~\AppData\Roaming\Microsoft\Windows\Start Menu".to_string(),
        r"~\Desktop".to_string(),
        r"C:\ProgramData\Microsoft\Windows\Start Menu".to_string(),
    ]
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
    /// Window inset in px (CORE-22 "gap" setting), `0..=64`.
    #[serde(default = "default_gap_px")]
    pub window_gap_px: u32,
    /// Search sensitivity as a whole percent, `1..=100` (CORE-22).
    #[serde(default = "default_sensitivity_pct")]
    pub search_sensitivity_pct: u32,
    /// Interface scale as a whole percent, `50..=200` (CORE-22).
    #[serde(default = "default_scale_pct")]
    pub interface_scale_pct: u32,
    /// Compact (bar-only) window mode.
    #[serde(default)]
    pub compact_mode: bool,
    /// Sync config files to a folder (DATA-02 owns the sync itself).
    #[serde(default)]
    pub cloud_sync_enabled: bool,
    /// Folder config files sync to; empty disables sync.
    #[serde(default)]
    pub sync_folder: String,
    /// Quick AI chord shown in the search bar hint.
    #[serde(default = "default_quick_ai_hotkey")]
    pub quick_ai_hotkey: String,
    /// Actions menu chord.
    #[serde(default = "default_actions_hotkey")]
    pub actions_hotkey: String,
    /// Full keyboard navigation of the result list.
    #[serde(default = "default_true")]
    pub keyboard_navigation: bool,
    /// Show the Zug icon in the Windows system tray.
    #[serde(default = "default_true")]
    pub show_in_system_tray: bool,
    /// Automatically show the Windows taskbar while Zug is open.
    #[serde(default)]
    pub auto_show_taskbar: bool,
    /// Replace the Windows Start menu with Zug on the hotkey.
    #[serde(default)]
    pub replace_start_menu: bool,
    /// Follow the system dark/light appearance.
    #[serde(default = "default_true")]
    pub follow_system_appearance: bool,
    /// Dark theme name (`"Zug Dark"` by default).
    #[serde(default = "default_dark_theme")]
    pub dark_theme: String,
    /// Light theme name (`"Zug Light"` by default).
    #[serde(default = "default_light_theme")]
    pub light_theme: String,
    /// Which screen Zug opens on (`"Screen containing mouse"`,
    /// `"Primary screen"`, or `"Active window screen"`).
    #[serde(default = "default_show_on_screen")]
    pub show_on_screen: String,
    /// Seconds before the root search pops back to root (`0` = immediately,
    /// `u32::MAX` = never).
    #[serde(default = "default_pop_to_root_secs")]
    pub pop_to_root_secs: u32,
    /// Root-search sensitivity (`"High"`, `"Medium"`, or `"Low"`).
    #[serde(default = "default_root_search_sensitivity")]
    pub root_search_sensitivity: String,
    /// Include files in root search.
    #[serde(default = "default_true")]
    pub include_files_in_root: bool,
    /// Include file-content results in root search.
    #[serde(default)]
    pub include_file_content_in_root: bool,
    /// Fallback commands run when root search has no match.
    #[serde(default)]
    pub fallback_commands: Vec<String>,
    /// Automatically quit apps shortly after use.
    #[serde(default)]
    pub auto_quit_apps: bool,
    /// Behaviour when triggering an application hotkey (`"Toggle Visibility"`,
    /// `"Focus"`, or `"Open New Window"`).
    #[serde(default = "default_app_hotkey_action")]
    pub app_hotkey_action: String,
    /// Directories searched for applications.
    #[serde(default = "default_app_search_scopes")]
    pub app_search_scopes: Vec<String>,
    /// Save clipboard history (privacy opt-in). Off by default, including
    /// when the key is missing from an existing `config.toml`; changing
    /// it takes effect after a restart, when capture starts.
    #[serde(default)]
    pub clipboard_history_enabled: bool,
}

impl AppConfig {
    /// A copy with every bounded field clamped into its documented range.
    ///
    /// The Settings model normalises before saving and before display, so
    /// hand-edited TOML that drifts out of range cannot reach the UI.
    pub fn clamped(&self) -> Self {
        let mut cfg = self.clone();
        cfg.window_gap_px = cfg.window_gap_px.clamp(0, 64);
        cfg.search_sensitivity_pct = cfg.search_sensitivity_pct.clamp(1, 100);
        cfg.interface_scale_pct = cfg.interface_scale_pct.clamp(50, 200);
        cfg
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            hotkey: default_hotkey(),
            theme: default_theme(),
            reduce_motion: false,
            show_quick_ai_hint: true,
            launch_at_login: false,
            window_gap_px: default_gap_px(),
            search_sensitivity_pct: default_sensitivity_pct(),
            interface_scale_pct: default_scale_pct(),
            compact_mode: false,
            cloud_sync_enabled: false,
            sync_folder: String::new(),
            quick_ai_hotkey: default_quick_ai_hotkey(),
            actions_hotkey: default_actions_hotkey(),
            keyboard_navigation: true,
            show_in_system_tray: true,
            auto_show_taskbar: false,
            replace_start_menu: false,
            follow_system_appearance: true,
            dark_theme: default_dark_theme(),
            light_theme: default_light_theme(),
            show_on_screen: default_show_on_screen(),
            pop_to_root_secs: default_pop_to_root_secs(),
            root_search_sensitivity: default_root_search_sensitivity(),
            include_files_in_root: true,
            include_file_content_in_root: false,
            fallback_commands: Vec::new(),
            auto_quit_apps: false,
            app_hotkey_action: default_app_hotkey_action(),
            app_search_scopes: default_app_search_scopes(),
            clipboard_history_enabled: false,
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

    #[test]
    fn settings_fields_default_and_round_trip() {
        let app = AppConfig::default();
        assert_eq!(app.window_gap_px, 8);
        assert_eq!(app.search_sensitivity_pct, 60);
        assert_eq!(app.interface_scale_pct, 100);
        assert!(!app.compact_mode);
        assert!(!app.cloud_sync_enabled);
        assert_eq!(app.sync_folder, "");
        assert_eq!(app.quick_ai_hotkey, "Tab");
        assert_eq!(app.actions_hotkey, "Ctrl+K");
        assert!(app.keyboard_navigation);
        assert!(!app.clipboard_history_enabled);
        let rendered = toml::to_string(&app).unwrap();
        let back: AppConfig = toml::from_str(&rendered).unwrap();
        assert_eq!(back, app, "every CORE-22 field round-trips");
    }

    #[test]
    fn clipboard_history_defaults_off_when_key_is_missing() {
        // An existing config that predates the key stays private.
        let app: AppConfig = toml::from_str("hotkey = \"Ctrl+Space\"\n").unwrap();
        assert!(
            !app.clipboard_history_enabled,
            "missing key must default off"
        );
        assert!(!AppConfig::default().clipboard_history_enabled);
        // Opting in loads and round-trips as a top-level true.
        let on: AppConfig = toml::from_str("clipboard_history_enabled = true\n").unwrap();
        assert!(on.clipboard_history_enabled);
        let rendered = toml::to_string(&on).unwrap();
        assert!(
            rendered.contains("clipboard_history_enabled = true"),
            "{rendered}"
        );
        let back: AppConfig = toml::from_str(&rendered).unwrap();
        assert!(back.clipboard_history_enabled);
    }

    #[test]
    fn clamped_bounds_every_numeric_setting() {
        let app = AppConfig {
            window_gap_px: 999,
            search_sensitivity_pct: 0,
            interface_scale_pct: 900,
            ..AppConfig::default()
        };
        let clamped = app.clamped();
        assert_eq!(clamped.window_gap_px, 64);
        assert_eq!(clamped.search_sensitivity_pct, 1);
        assert_eq!(clamped.interface_scale_pct, 200);
        assert_eq!(app.window_gap_px, 999, "clamped() must not mutate");
    }
}
