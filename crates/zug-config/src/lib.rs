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

pub mod error;
pub mod paths;
pub mod store;
pub mod types;
pub mod watcher;

pub use error::ConfigError;
pub use paths::{atomic_write, ConfigFile, ConfigPaths, APP_NAME, CONFIG_DIR_ENV, LAB_ENV};
pub use store::ConfigStore;
pub use types::{
    AppConfig, ConfigSnapshot, Provider, ProvidersFile, Quicklink, QuicklinksFile, Snippet,
    SnippetsFile,
};
pub use watcher::{ConfigWatcher, ReloadEvent, RELOAD_DEBOUNCE};
