//! `zug-config` — TOML config files with comment-preserving writes and live
//! reload (DATA-01).
//!
//! The four files managed here are `%APPDATA%\Zug\config.toml`,
//! `snippets.toml`, `quicklinks.toml` and `providers.toml`. Lab mode uses
//! `%LOCALAPPDATA%\ZugLab\<name>\config` instead
//! ([`ConfigPaths::lab_dir`]), and any caller may point the store at an
//! explicit directory (`ConfigStore::new`) — e.g. a synced folder for
//! DATA-02 — or via the `ZUG_CONFIG_DIR` environment variable.
//!
//! * Writes go through `toml_edit`, so programmatic saves (Settings UI)
//!   preserve the user's comments, formatting, and unknown keys.
//! * Saves are atomic (temp file + rename in the same directory).
//! * [`ConfigWatcher`] hot-reloads external edits in the background: on
//!   success the shared snapshot is swapped; on invalid TOML the last
//!   valid snapshot is retained and a [`ReloadEvent::Error`] surfaces the
//!   parse error.
//!
//! API keys never live in these files (Credential Manager, `keyring`).
//!
//! Related modules:
//!
//! * [`sync`] (DATA-02) — conflict-safe folder sync between the config dir
//!   and any synced folder.
//! * [`raycast_import`] (DATA-03) — Raycast snippets/quicklinks JSON and
//!   `providers.yaml` import; `.rayconfig` is reported, never imported.
//! * [`theme`] (DATA-04) — TOML design-token themes + the four built-ins.

pub mod error;
pub mod paths;
// DATA-03: Raycast snippets/quicklinks JSON + providers.yaml import.
pub mod raycast_import;
// CORE-22: Settings IA, searchable entries, live view-model.
pub mod settings;
pub mod store;
// DATA-02: conflict-safe folder sync.
pub mod sync;
// DATA-04: TOML themes + built-ins.
pub mod theme;
pub mod types;
pub mod watcher;

pub use error::ConfigError;
pub use paths::{atomic_write, ConfigFile, ConfigPaths, APP_NAME, CONFIG_DIR_ENV, LAB_ENV};
pub use raycast_import::{
    detect_rayconfig, import_providers_yaml, import_quicklinks_json, import_rayconfig,
    import_snippets_json, ImportError,
};
pub use store::{ConfigStore, ReloadListener};
// DATA-02: see `sync` module docs.
pub use sync::{
    backup_conflict, resolve_winner, sync_dirs, FileSyncOutcome, SyncCandidate, SyncReport,
    SYNC_MANIFEST_NAME,
};
// CORE-22: see `settings` module docs.
pub use settings::{
    entries_for_page, entry_by_id, pages_with_matches, search_entries, ConfigKey, FeaturePage,
    SettingEntry, SettingKind, SettingValue, SettingsModel, SettingsPage, SETTING_ENTRIES,
};
pub use types::{
    AppConfig, ConfigSnapshot, Provider, ProvidersFile, Quicklink, QuicklinksFile, Snippet,
    SnippetsFile,
};
// DATA-04: see `theme` module docs.
pub use theme::{Theme, ThemeChange, ThemeError, ThemePreview, ThemeValidation};
pub use watcher::{ConfigWatcher, ReloadEvent, RELOAD_DEBOUNCE};
