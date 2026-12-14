//! [`ConfigStore`] — loads, saves, and edits the four config files.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use toml_edit::{DocumentMut, Item as EditItem, Value as EditValue};

use crate::paths::{atomic_write, templates, ConfigFile, ConfigPaths};
use crate::types::{AppConfig, ConfigSnapshot, Provider, Quicklink, Snippet};
use crate::ConfigError;

/// A live-reload callback: invoked with the fresh snapshot on every
/// successful [`ConfigStore::reload`] (watcher or programmatic save).
///
/// Listeners must not call back into the store while the store lock is
/// held — reload invokes them after the snapshot swap, so reading the
/// store (`snapshot()`) from a listener is safe.
pub type ReloadListener = Arc<dyn Fn(&ConfigSnapshot) + Send + Sync>;

/// Owns one config directory and a shared snapshot of its contents.
///
/// Reads are cheap clones of the snapshot; writes go through
/// `toml_edit` so existing user comments and formatting survive a
/// programmatic save (e.g. from the Settings UI). All saves are atomic
/// (temp file + rename) and trigger a reload of the shared snapshot.
pub struct ConfigStore {
    paths: ConfigPaths,
    snapshot: RwLock<ConfigSnapshot>,
    listeners: RwLock<Vec<ReloadListener>>,
}

impl std::fmt::Debug for ConfigStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfigStore")
            .field("paths", &self.paths)
            .field(
                "listeners",
                &self.listeners.read().map(|l| l.len()).unwrap_or(usize::MAX),
            )
            .finish()
    }
}

impl ConfigStore {
    /// Store for an explicit directory (lab mode, tests, synced folders).
    ///
    /// Loads once so [`Self::snapshot`] is usable immediately; a missing
    /// directory or file yields defaults, not an error. Parse errors are
    /// surfaced by the first explicit [`Self::reload`].
    pub fn new(dir: impl AsRef<Path>) -> Self {
        let paths = ConfigPaths::new(dir);
        let snapshot = Self::load_snapshot(&paths).unwrap_or_default();
        Self {
            paths,
            snapshot: RwLock::new(snapshot),
            listeners: RwLock::new(Vec::new()),
        }
    }

    /// Store for the environment-chosen directory ([`ConfigPaths::from_env`]).
    pub fn from_env() -> Self {
        let paths = ConfigPaths::from_env();
        let snapshot = Self::load_snapshot(&paths).unwrap_or_default();
        Self {
            paths,
            snapshot: RwLock::new(snapshot),
            listeners: RwLock::new(Vec::new()),
        }
    }

    /// Directory holding the config files.
    pub fn dir(&self) -> &Path {
        &self.paths.dir
    }

    /// Paths for all four files.
    pub fn paths(&self) -> &ConfigPaths {
        &self.paths
    }

    /// Absolute path of one config file.
    pub fn file_path(&self, file: ConfigFile) -> PathBuf {
        self.paths.file(file)
    }

    /// Current snapshot (cheap clone). Always the last valid config.
    pub fn snapshot(&self) -> ConfigSnapshot {
        self.snapshot.read().expect("config snapshot lock").clone()
    }

    /// Registers a callback invoked with every freshly reloaded snapshot.
    ///
    /// The Settings model uses this for live reload: an external edit
    /// (watcher) or a programmatic save updates the UI without polling.
    pub fn add_reload_listener(&self, listener: ReloadListener) {
        self.listeners
            .write()
            .expect("config listeners lock")
            .push(listener);
    }

    /// Loads all four files from disk; absent files decode as defaults.
    ///
    /// On success the shared snapshot is replaced; on failure (parse error
    /// or I/O) the previous snapshot is kept and the error is returned.
    pub fn reload(&self) -> Result<ConfigSnapshot, ConfigError> {
        let snap = Self::load_snapshot(&self.paths)?;
        *self.snapshot.write().expect("config snapshot lock") = snap.clone();
        // Invoke after the swap (no store lock held): listeners may read
        // the store without deadlocking.
        for listener in self.listeners.read().expect("config listeners lock").iter() {
            listener(&snap);
        }
        Ok(snap)
    }

    fn load_snapshot(paths: &ConfigPaths) -> Result<ConfigSnapshot, ConfigError> {
        let app = read_typed::<AppConfig>(&paths.file(ConfigFile::Config), ConfigFile::Config)?;
        let snippets = read_typed::<crate::types::SnippetsFile>(
            &paths.file(ConfigFile::Snippets),
            ConfigFile::Snippets,
        )?
        .snippets;
        let quicklinks = read_typed::<crate::types::QuicklinksFile>(
            &paths.file(ConfigFile::Quicklinks),
            ConfigFile::Quicklinks,
        )?
        .quicklinks;
        let providers = read_typed::<crate::types::ProvidersFile>(
            &paths.file(ConfigFile::Providers),
            ConfigFile::Providers,
        )?
        .providers;
        Ok(ConfigSnapshot {
            app,
            snippets,
            quicklinks,
            providers,
        })
    }

    /// Creates any missing files with commented starter templates.
    ///
    /// Existing files are never overwritten, so this is safe to call on
    /// every startup. Missing parent directories are created.
    pub fn ensure_defaults(&self) -> Result<(), ConfigError> {
        self.paths.ensure_dir()?;
        for file in ConfigFile::all() {
            let path = self.paths.file(file);
            if !path.exists() {
                atomic_write(&path, templates::for_file(file))?;
            }
        }
        Ok(())
    }

    /// Reads a file's raw TOML document for editing/inspection.
    ///
    /// A missing file yields an empty document (so callers can build one
    /// from scratch). An unparsable file yields [`ConfigError::Parse`].
    pub fn read_document(&self, file: ConfigFile) -> Result<DocumentMut, ConfigError> {
        read_document(&self.paths.file(file), file)
    }

    /// Mutates a file's TOML document in place, preserving comments and
    /// unknown keys, then saves atomically and reloads the snapshot.
    ///
    /// This is the Settings-UI path: `|doc| doc["hotkey"] = value("Ctrl+Space")`.
    pub fn update_document(
        &self,
        file: ConfigFile,
        mutate: impl FnOnce(&mut DocumentMut),
    ) -> Result<ConfigSnapshot, ConfigError> {
        let mut doc = read_document(&self.paths.file(file), file)?;
        mutate(&mut doc);
        let rendered = doc.to_string();
        atomic_write(&self.paths.file(file), &rendered)?;
        self.reload()
    }

    /// Saves main settings, preserving comments and unknown keys.
    ///
    /// Only the known `AppConfig` keys are written; anything else in the
    /// file (future settings, user comments) is left untouched.
    pub fn save_app(&self, cfg: &AppConfig) -> Result<ConfigSnapshot, ConfigError> {
        self.update_document(ConfigFile::Config, |doc| {
            doc["hotkey"] = EditValue::from(cfg.hotkey.as_str()).into();
            doc["theme"] = EditValue::from(cfg.theme.as_str()).into();
            doc["reduce_motion"] = EditValue::from(cfg.reduce_motion).into();
            doc["show_quick_ai_hint"] = EditValue::from(cfg.show_quick_ai_hint).into();
            doc["launch_at_login"] = EditValue::from(cfg.launch_at_login).into();
            doc["window_gap_px"] = EditValue::from(i64::from(cfg.window_gap_px)).into();
            doc["search_sensitivity_pct"] =
                EditValue::from(i64::from(cfg.search_sensitivity_pct)).into();
            doc["interface_scale_pct"] = EditValue::from(i64::from(cfg.interface_scale_pct)).into();
            doc["compact_mode"] = EditValue::from(cfg.compact_mode).into();
            doc["cloud_sync_enabled"] = EditValue::from(cfg.cloud_sync_enabled).into();
            doc["sync_folder"] = EditValue::from(cfg.sync_folder.as_str()).into();
            doc["quick_ai_hotkey"] = EditValue::from(cfg.quick_ai_hotkey.as_str()).into();
            doc["actions_hotkey"] = EditValue::from(cfg.actions_hotkey.as_str()).into();
            doc["keyboard_navigation"] = EditValue::from(cfg.keyboard_navigation).into();
            doc["show_in_system_tray"] = EditValue::from(cfg.show_in_system_tray).into();
            doc["auto_show_taskbar"] = EditValue::from(cfg.auto_show_taskbar).into();
            doc["replace_start_menu"] = EditValue::from(cfg.replace_start_menu).into();
            doc["follow_system_appearance"] = EditValue::from(cfg.follow_system_appearance).into();
            doc["dark_theme"] = EditValue::from(cfg.dark_theme.as_str()).into();
            doc["light_theme"] = EditValue::from(cfg.light_theme.as_str()).into();
            doc["show_on_screen"] = EditValue::from(cfg.show_on_screen.as_str()).into();
            doc["pop_to_root_secs"] = EditValue::from(i64::from(cfg.pop_to_root_secs)).into();
            doc["root_search_sensitivity"] =
                EditValue::from(cfg.root_search_sensitivity.as_str()).into();
            doc["include_files_in_root"] = EditValue::from(cfg.include_files_in_root).into();
            doc["include_file_content_in_root"] =
                EditValue::from(cfg.include_file_content_in_root).into();
            let mut fallback = toml_edit::Array::new();
            for value in &cfg.fallback_commands {
                fallback.push(EditValue::from(value.as_str()));
            }
            doc["fallback_commands"] = EditValue::Array(fallback).into();
            doc["auto_quit_apps"] = EditValue::from(cfg.auto_quit_apps).into();
            doc["app_hotkey_action"] = EditValue::from(cfg.app_hotkey_action.as_str()).into();
            let mut scopes = toml_edit::Array::new();
            for value in &cfg.app_search_scopes {
                scopes.push(EditValue::from(value.as_str()));
            }
            doc["app_search_scopes"] = EditValue::Array(scopes).into();
            doc["clipboard_history_enabled"] =
                EditValue::from(cfg.clipboard_history_enabled).into();
        })
    }

    /// Saves snippets, preserving top-level comments and unknown keys.
    pub fn save_snippets(&self, snippets: &[Snippet]) -> Result<ConfigSnapshot, ConfigError> {
        let mut table_arr = toml_edit::ArrayOfTables::new();
        for s in snippets {
            let mut entry = toml_edit::Table::new();
            entry["keyword"] = EditValue::from(s.keyword.as_str()).into();
            entry["text"] = EditValue::from(s.text.as_str()).into();
            entry["description"] = EditValue::from(s.description.as_str()).into();
            table_arr.push(entry);
        }
        self.update_document(ConfigFile::Snippets, move |doc| {
            replace_array_of_tables(doc, "snippets", table_arr);
        })
    }

    /// Saves quicklinks, preserving top-level comments and unknown keys.
    pub fn save_quicklinks(&self, quicklinks: &[Quicklink]) -> Result<ConfigSnapshot, ConfigError> {
        let mut table_arr = toml_edit::ArrayOfTables::new();
        for q in quicklinks {
            let mut entry = toml_edit::Table::new();
            entry["name"] = EditValue::from(q.name.as_str()).into();
            entry["url"] = EditValue::from(q.url.as_str()).into();
            entry["description"] = EditValue::from(q.description.as_str()).into();
            table_arr.push(entry);
        }
        self.update_document(ConfigFile::Quicklinks, move |doc| {
            replace_array_of_tables(doc, "quicklinks", table_arr);
        })
    }

    /// Saves providers (endpoints only; never API keys).
    pub fn save_providers(&self, providers: &[Provider]) -> Result<ConfigSnapshot, ConfigError> {
        let mut table_arr = toml_edit::ArrayOfTables::new();
        for p in providers {
            let mut entry = toml_edit::Table::new();
            entry["name"] = EditValue::from(p.name.as_str()).into();
            entry["base_url"] = EditValue::from(p.base_url.as_str()).into();
            let mut models = toml_edit::Array::new();
            for m in &p.models {
                models.push(EditValue::from(m.as_str()));
            }
            entry["models"] = EditValue::Array(models).into();
            table_arr.push(entry);
        }
        self.update_document(ConfigFile::Providers, move |doc| {
            replace_array_of_tables(doc, "providers", table_arr);
        })
    }
}

/// Replaces an array-of-tables item while carrying over the header decor
/// (the comment above the first `[[key]]`) from the old first table.
///
/// `toml_edit` stores that comment as the first table's decor prefix;
/// assigning a fresh `ArrayOfTables` would otherwise discard it.
/// (An empty new array has no table to carry the comment; the header is
/// dropped with the section it headed.)
fn replace_array_of_tables(
    doc: &mut DocumentMut,
    key: &str,
    mut new_arr: toml_edit::ArrayOfTables,
) {
    let old_decor = doc
        .get(key)
        .and_then(|item| item.as_array_of_tables())
        .and_then(|arr| arr.iter().next())
        .map(|t| t.decor().clone());
    if let Some(decor) = old_decor {
        if let Some(first) = new_arr.iter_mut().next() {
            *first.decor_mut() = decor;
        }
    }
    doc[key] = EditItem::ArrayOfTables(new_arr);
}

/// Reads and decodes one file; absent file decodes as `T::default()`.
fn read_typed<T>(path: &Path, file: ConfigFile) -> Result<T, ConfigError>
where
    T: serde::de::DeserializeOwned + Default,
{
    if !path.exists() {
        return Ok(T::default());
    }
    let text = fs::read_to_string(path).map_err(|e| ConfigError::io(path.to_owned(), e))?;
    if text.trim().is_empty() {
        return Ok(T::default());
    }
    toml::from_str(&text).map_err(|e| ConfigError::parse(file.filename(), e.to_string()))
}

/// Reads a file as a `toml_edit` document; absent file yields empty doc.
fn read_document(path: &Path, file: ConfigFile) -> Result<DocumentMut, ConfigError> {
    if !path.exists() {
        return Ok(DocumentMut::new());
    }
    let text = fs::read_to_string(path).map_err(|e| ConfigError::io(path.to_owned(), e))?;
    text.parse::<DocumentMut>()
        .map_err(|e| ConfigError::parse(file.filename(), e.to_string()))
}
