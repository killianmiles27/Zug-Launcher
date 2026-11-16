//! Settings IA, searchable entry catalog, and live view-model (CORE-22).
//!
//! The Settings window is a view over `config.toml` ([`crate::types::AppConfig`]):
//! this module owns the information architecture (the eleven sidebar pages
//! from the Raycast parity spec, minus Account/Organizations), the flat
//! catalog of searchable setting entries, and [`SettingsModel`], which
//! tracks the selected page, the search query, and the live config.
//!
//! Every entry binds to one [`ConfigKey`] — an [`AppConfig`] field — so a
//! control in the UI and a line in `config.toml` are the same thing. The
//! model normalises values (see [`AppConfig::clamped`]), and the caller
//! persists through [`crate::ConfigStore::save_app`], which preserves the
//! file's comments and unknown keys via `toml_edit`.
//!
//! Root-search export lives in `zug-app` (`settings::settings_search_items`):
//! this crate stays storage-only and never depends on `zug-search`.

use std::sync::Arc;

use crate::store::ConfigStore;
use crate::types::AppConfig;

/// The eleven sidebar pages (Raycast IA minus Account/Organizations).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SettingsPage {
    /// Theme, motion, interface scale, compact mode.
    General,
    /// Hotkey, launch at login, window gap, search sensitivity.
    Launcher,
    /// Global chords: open, Quick AI, actions.
    Shortcuts,
    /// Keyboard set: hotkey, actions, navigation, motion.
    Keyboard,
    /// Cloud sync toggle + folder.
    CloudSync,
    /// Deeper toggles that also live on their home pages.
    Advanced,
    /// Version + config file location (no bindings).
    About,
    /// Quick AI hint + chord.
    Ai,
    /// Application behaviour (managed by the apps index; no bindings yet).
    Applications,
    /// Browser behaviour (no bindings yet).
    Browser,
    /// Extensions (no bindings yet).
    Extensions,
}

impl SettingsPage {
    /// Every page, in sidebar order.
    pub const ALL: [Self; 11] = [
        Self::General,
        Self::Launcher,
        Self::Shortcuts,
        Self::Keyboard,
        Self::CloudSync,
        Self::Advanced,
        Self::About,
        Self::Ai,
        Self::Applications,
        Self::Browser,
        Self::Extensions,
    ];

    /// Stable slug (`general`, `cloud-sync`, …), also the root-search id suffix.
    pub fn id(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Launcher => "launcher",
            Self::Shortcuts => "shortcuts",
            Self::Keyboard => "keyboard",
            Self::CloudSync => "cloud-sync",
            Self::Advanced => "advanced",
            Self::About => "about",
            Self::Ai => "ai",
            Self::Applications => "applications",
            Self::Browser => "browser",
            Self::Extensions => "extensions",
        }
    }

    /// Sidebar label.
    pub fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Launcher => "Launcher",
            Self::Shortcuts => "Shortcuts",
            Self::Keyboard => "Keyboard",
            Self::CloudSync => "Cloud Sync",
            Self::Advanced => "Advanced",
            Self::About => "About",
            Self::Ai => "AI",
            Self::Applications => "Applications",
            Self::Browser => "Browser",
            Self::Extensions => "Extensions",
        }
    }

    /// Slug → page. Unknown slugs yield `None` (the caller falls back).
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|page| page.id() == id)
    }

    /// How many catalog entries live on this page (sidebar badge).
    pub fn entry_count(self) -> usize {
        SETTING_ENTRIES
            .iter()
            .filter(|entry| entry.page == self)
            .count()
    }
}

/// One [`AppConfig`] field a setting entry binds to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConfigKey {
    /// `hotkey`
    Hotkey,
    /// `theme`
    Theme,
    /// `reduce_motion`
    ReduceMotion,
    /// `show_quick_ai_hint`
    ShowQuickAiHint,
    /// `launch_at_login`
    LaunchAtLogin,
    /// `window_gap_px`
    WindowGap,
    /// `search_sensitivity_pct`
    SearchSensitivity,
    /// `interface_scale_pct`
    InterfaceScale,
    /// `compact_mode`
    CompactMode,
    /// `cloud_sync_enabled`
    CloudSync,
    /// `sync_folder`
    SyncFolder,
    /// `quick_ai_hotkey`
    QuickAiHotkey,
    /// `actions_hotkey`
    ActionsHotkey,
    /// `keyboard_navigation`
    KeyboardNavigation,
}

/// The shape of a setting's value, driving its control and validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingKind {
    /// Free text (hotkeys, theme name, folder path).
    Text,
    /// On/off switch.
    Bool,
    /// Whole percent (`1..=100` or `50..=200` depending on the field).
    Percent,
    /// Pixels (`0..=64`).
    Pixels,
}

impl ConfigKey {
    /// The `config.toml` key (also stable in logs and the file).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hotkey => "hotkey",
            Self::Theme => "theme",
            Self::ReduceMotion => "reduce_motion",
            Self::ShowQuickAiHint => "show_quick_ai_hint",
            Self::LaunchAtLogin => "launch_at_login",
            Self::WindowGap => "window_gap_px",
            Self::SearchSensitivity => "search_sensitivity_pct",
            Self::InterfaceScale => "interface_scale_pct",
            Self::CompactMode => "compact_mode",
            Self::CloudSync => "cloud_sync_enabled",
            Self::SyncFolder => "sync_folder",
            Self::QuickAiHotkey => "quick_ai_hotkey",
            Self::ActionsHotkey => "actions_hotkey",
            Self::KeyboardNavigation => "keyboard_navigation",
        }
    }

    /// The value shape for this key.
    pub fn kind(self) -> SettingKind {
        match self {
            Self::Hotkey
            | Self::Theme
            | Self::SyncFolder
            | Self::QuickAiHotkey
            | Self::ActionsHotkey => SettingKind::Text,
            Self::ReduceMotion
            | Self::ShowQuickAiHint
            | Self::LaunchAtLogin
            | Self::CompactMode
            | Self::CloudSync
            | Self::KeyboardNavigation => SettingKind::Bool,
            Self::SearchSensitivity | Self::InterfaceScale => SettingKind::Percent,
            Self::WindowGap => SettingKind::Pixels,
        }
    }

    /// Reads this field from `cfg` as a display-ready value.
    pub fn read(self, cfg: &AppConfig) -> SettingValue {
        match self {
            Self::Hotkey => SettingValue::Text(cfg.hotkey.clone()),
            Self::Theme => SettingValue::Text(cfg.theme.clone()),
            Self::ReduceMotion => SettingValue::Bool(cfg.reduce_motion),
            Self::ShowQuickAiHint => SettingValue::Bool(cfg.show_quick_ai_hint),
            Self::LaunchAtLogin => SettingValue::Bool(cfg.launch_at_login),
            Self::WindowGap => SettingValue::Pixels(cfg.window_gap_px),
            Self::SearchSensitivity => SettingValue::Percent(cfg.search_sensitivity_pct),
            Self::InterfaceScale => SettingValue::Percent(cfg.interface_scale_pct),
            Self::CompactMode => SettingValue::Bool(cfg.compact_mode),
            Self::CloudSync => SettingValue::Bool(cfg.cloud_sync_enabled),
            Self::SyncFolder => SettingValue::Text(cfg.sync_folder.clone()),
            Self::QuickAiHotkey => SettingValue::Text(cfg.quick_ai_hotkey.clone()),
            Self::ActionsHotkey => SettingValue::Text(cfg.actions_hotkey.clone()),
            Self::KeyboardNavigation => SettingValue::Bool(cfg.keyboard_navigation),
        }
    }

    /// Writes `value` into `cfg` if the shapes agree; returns `false` when
    /// the value kind does not fit this key (the entry is then not applied).
    pub fn write(self, cfg: &mut AppConfig, value: &SettingValue) -> bool {
        match (self, value) {
            (Self::Hotkey, SettingValue::Text(text)) => cfg.hotkey = text.clone(),
            (Self::Theme, SettingValue::Text(text)) => cfg.theme = text.clone(),
            (Self::SyncFolder, SettingValue::Text(text)) => cfg.sync_folder = text.clone(),
            (Self::QuickAiHotkey, SettingValue::Text(text)) => cfg.quick_ai_hotkey = text.clone(),
            (Self::ActionsHotkey, SettingValue::Text(text)) => cfg.actions_hotkey = text.clone(),
            (Self::ReduceMotion, SettingValue::Bool(on)) => cfg.reduce_motion = *on,
            (Self::ShowQuickAiHint, SettingValue::Bool(on)) => cfg.show_quick_ai_hint = *on,
            (Self::LaunchAtLogin, SettingValue::Bool(on)) => cfg.launch_at_login = *on,
            (Self::CompactMode, SettingValue::Bool(on)) => cfg.compact_mode = *on,
            (Self::CloudSync, SettingValue::Bool(on)) => cfg.cloud_sync_enabled = *on,
            (Self::KeyboardNavigation, SettingValue::Bool(on)) => cfg.keyboard_navigation = *on,
            (Self::WindowGap, SettingValue::Pixels(px)) => cfg.window_gap_px = *px,
            (Self::SearchSensitivity, SettingValue::Percent(pct)) => {
                cfg.search_sensitivity_pct = *pct
            }
            (Self::InterfaceScale, SettingValue::Percent(pct)) => cfg.interface_scale_pct = *pct,
            _ => return false,
        }
        true
    }
}

/// A setting's value in its natural shape.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingValue {
    /// Free text.
    Text(String),
    /// On/off.
    Bool(bool),
    /// Whole percent.
    Percent(u32),
    /// Pixels.
    Pixels(u32),
}

impl SettingValue {
    /// Short pill text for the pane (`On`, `60%`, `8 px`, the raw text).
    ///
    /// Empty text reads as `Not set` so the control never renders blank.
    pub fn display(self) -> String {
        match self {
            Self::Text(text) if text.is_empty() => "Not set".to_string(),
            Self::Text(text) => text,
            Self::Bool(true) => "On".to_string(),
            Self::Bool(false) => "Off".to_string(),
            Self::Percent(pct) => format!("{pct}%"),
            Self::Pixels(px) => format!("{px} px"),
        }
    }
}

/// One searchable setting: a row in the pane and a root-search target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingEntry {
    /// Stable slug (`hotkey`, `window-gap`, …).
    pub id: &'static str,
    /// Sidebar page this entry lives on.
    pub page: SettingsPage,
    /// Row title.
    pub title: &'static str,
    /// One-line help under the title.
    pub description: &'static str,
    /// Extra match terms (synonyms, actions). At least one per entry, so
    /// every entry is findable from the Settings search field.
    pub keywords: &'static [&'static str],
    /// The `config.toml` field this entry edits.
    pub key: ConfigKey,
}

/// The full setting catalog, grouped by page in stable order.
///
/// Some keys appear on two pages (e.g. the hotkey on Launcher, Shortcuts
/// and Keyboard): pages are views, so the same binding can be listed where
/// users look for it, and every write lands in the same field.
pub const SETTING_ENTRIES: &[SettingEntry] = &[
    // General
    SettingEntry {
        id: "theme",
        page: SettingsPage::General,
        title: "Theme",
        description: "system, dark, or light interface theme",
        keywords: &["theme", "appearance", "dark mode", "light mode", "color"],
        key: ConfigKey::Theme,
    },
    SettingEntry {
        id: "reduce-motion",
        page: SettingsPage::General,
        title: "Reduce motion",
        description: "Disable window open and selection animation",
        keywords: &["motion", "animation", "reduce motion", "smooth"],
        key: ConfigKey::ReduceMotion,
    },
    SettingEntry {
        id: "quick-ai-hint",
        page: SettingsPage::General,
        title: "Quick AI hint",
        description: "Show the Quick AI tab hint in the search bar",
        keywords: &["quick ai", "hint", "tab", "search bar"],
        key: ConfigKey::ShowQuickAiHint,
    },
    SettingEntry {
        id: "interface-size",
        page: SettingsPage::General,
        title: "Interface size",
        description: "Interface scale in percent, 50 to 200",
        keywords: &["interface size", "scale", "zoom", "text size", "density"],
        key: ConfigKey::InterfaceScale,
    },
    SettingEntry {
        id: "compact-mode",
        page: SettingsPage::General,
        title: "Compact mode",
        description: "Bar-only compact window",
        keywords: &["compact mode", "compact", "bar only", "small"],
        key: ConfigKey::CompactMode,
    },
    // Launcher
    SettingEntry {
        id: "hotkey",
        page: SettingsPage::Launcher,
        title: "Open Zug hotkey",
        description: "Global hotkey that opens Zug (e.g. Alt+Space)",
        keywords: &[
            "hotkey",
            "keyboard shortcut",
            "open zug",
            "global hotkey",
            "shortcut",
        ],
        key: ConfigKey::Hotkey,
    },
    SettingEntry {
        id: "launch-at-login",
        page: SettingsPage::Launcher,
        title: "Open at login",
        description: "Start Zug automatically at Windows logon",
        keywords: &[
            "open at login",
            "launch at login",
            "startup",
            "boot",
            "autostart",
        ],
        key: ConfigKey::LaunchAtLogin,
    },
    SettingEntry {
        id: "window-gap",
        page: SettingsPage::Launcher,
        title: "Window gap",
        description: "Window inset in pixels, 0 to 64",
        keywords: &["gap", "window gap", "spacing", "inset", "padding", "margin"],
        key: ConfigKey::WindowGap,
    },
    SettingEntry {
        id: "search-sensitivity",
        page: SettingsPage::Launcher,
        title: "Search sensitivity",
        description: "Fuzzy match tolerance in percent, 1 to 100",
        keywords: &[
            "sensitivity",
            "search sensitivity",
            "fuzzy",
            "tolerance",
            "strict",
        ],
        key: ConfigKey::SearchSensitivity,
    },
    // Shortcuts
    SettingEntry {
        id: "shortcut-open",
        page: SettingsPage::Shortcuts,
        title: "Open Zug",
        description: "Global hotkey that opens Zug",
        keywords: &["open zug", "hotkey", "shortcut", "launch"],
        key: ConfigKey::Hotkey,
    },
    SettingEntry {
        id: "shortcut-quick-ai",
        page: SettingsPage::Shortcuts,
        title: "Open Quick AI",
        description: "Chord that sends the search to Quick AI",
        keywords: &["quick ai", "shortcut", "tab", "ask ai"],
        key: ConfigKey::QuickAiHotkey,
    },
    SettingEntry {
        id: "shortcut-actions",
        page: SettingsPage::Shortcuts,
        title: "Actions menu",
        description: "Chord that opens the actions menu (Ctrl K)",
        keywords: &["actions", "shortcut", "ctrl k", "menu"],
        key: ConfigKey::ActionsHotkey,
    },
    SettingEntry {
        id: "shortcut-hint",
        page: SettingsPage::Shortcuts,
        title: "Quick AI hint",
        description: "Show the Quick AI tab hint in the search bar",
        keywords: &["quick ai", "hint", "tab", "shortcut hint"],
        key: ConfigKey::ShowQuickAiHint,
    },
    // Keyboard
    SettingEntry {
        id: "keyboard-hotkey",
        page: SettingsPage::Keyboard,
        title: "Open Zug",
        description: "Global hotkey that opens Zug",
        keywords: &["hotkey", "keyboard", "shortcut", "open zug"],
        key: ConfigKey::Hotkey,
    },
    SettingEntry {
        id: "keyboard-actions",
        page: SettingsPage::Keyboard,
        title: "Actions menu",
        description: "Chord that opens the actions menu (Ctrl K)",
        keywords: &["actions", "keyboard", "ctrl k", "menu"],
        key: ConfigKey::ActionsHotkey,
    },
    SettingEntry {
        id: "keyboard-navigation",
        page: SettingsPage::Keyboard,
        title: "Keyboard navigation",
        description: "Navigate the result list with the keyboard",
        keywords: &[
            "keyboard navigation",
            "arrow keys",
            "navigation",
            "keyboard",
        ],
        key: ConfigKey::KeyboardNavigation,
    },
    SettingEntry {
        id: "keyboard-reduce-motion",
        page: SettingsPage::Keyboard,
        title: "Reduce motion",
        description: "Disable window open and selection animation",
        keywords: &["motion", "animation", "keyboard", "reduce motion"],
        key: ConfigKey::ReduceMotion,
    },
    // Cloud Sync (DATA-02 owns the sync itself; this page is the switch)
    SettingEntry {
        id: "cloud-sync",
        page: SettingsPage::CloudSync,
        title: "Cloud Sync",
        description: "Sync config files to a folder",
        keywords: &["cloud sync", "sync", "folder", "onedrive", "dropbox"],
        key: ConfigKey::CloudSync,
    },
    SettingEntry {
        id: "sync-folder",
        page: SettingsPage::CloudSync,
        title: "Sync folder",
        description: "Folder config files sync to (empty disables sync)",
        keywords: &["sync folder", "folder", "path", "location", "cloud"],
        key: ConfigKey::SyncFolder,
    },
    // Advanced
    SettingEntry {
        id: "advanced-gap",
        page: SettingsPage::Advanced,
        title: "Window gap",
        description: "Window inset in pixels, 0 to 64",
        keywords: &["gap", "advanced", "window gap", "inset"],
        key: ConfigKey::WindowGap,
    },
    SettingEntry {
        id: "advanced-sensitivity",
        page: SettingsPage::Advanced,
        title: "Search sensitivity",
        description: "Fuzzy match tolerance in percent, 1 to 100",
        keywords: &["sensitivity", "advanced", "fuzzy", "tolerance"],
        key: ConfigKey::SearchSensitivity,
    },
    SettingEntry {
        id: "advanced-compact",
        page: SettingsPage::Advanced,
        title: "Compact mode",
        description: "Bar-only compact window",
        keywords: &["compact mode", "advanced", "compact", "bar only"],
        key: ConfigKey::CompactMode,
    },
    SettingEntry {
        id: "advanced-interface-size",
        page: SettingsPage::Advanced,
        title: "Interface size",
        description: "Interface scale in percent, 50 to 200",
        keywords: &["interface size", "advanced", "scale", "zoom"],
        key: ConfigKey::InterfaceScale,
    },
    // AI
    SettingEntry {
        id: "ai-hint",
        page: SettingsPage::Ai,
        title: "Quick AI hint",
        description: "Show the Quick AI tab hint in the search bar",
        keywords: &["quick ai", "ai", "hint", "tab"],
        key: ConfigKey::ShowQuickAiHint,
    },
    SettingEntry {
        id: "ai-shortcut",
        page: SettingsPage::Ai,
        title: "Open Quick AI",
        description: "Chord that sends the search to Quick AI",
        keywords: &["quick ai", "ai", "shortcut", "tab", "ask ai"],
        key: ConfigKey::QuickAiHotkey,
    },
];

/// Entries on one page, in catalog order.
pub fn entries_for_page(page: SettingsPage) -> Vec<&'static SettingEntry> {
    SETTING_ENTRIES
        .iter()
        .filter(|entry| entry.page == page)
        .collect()
}

/// Entry by slug, or `None` for unknown ids.
pub fn entry_by_id(id: &str) -> Option<&'static SettingEntry> {
    SETTING_ENTRIES.iter().find(|entry| entry.id == id)
}

/// Case-insensitive subsequence match (every query char in order).
fn subsequence(query: &str, haystack: &str) -> bool {
    let mut chars = query.chars();
    let mut next = chars.next();
    if next.is_none() {
        return true;
    }
    for ch in haystack.chars() {
        if Some(ch) == next {
            next = chars.next();
            if next.is_none() {
                return true;
            }
        }
    }
    false
}

fn entry_matches(entry: &SettingEntry, query: &str) -> bool {
    let query = query.trim().to_ascii_lowercase();
    if query.is_empty() {
        return true;
    }
    let haystack = format!(
        "{} {} {} {}",
        entry.title.to_ascii_lowercase(),
        entry.keywords.join(" ").to_ascii_lowercase(),
        entry.page.title().to_ascii_lowercase(),
        entry.key.as_str()
    );
    subsequence(&query, &haystack)
}

/// Entries matching `query` across every page (empty query = all entries).
///
/// This is the Settings search field's result set: it spans pages, so a
/// hit on another page still shows up (grouped by page in the pane).
pub fn search_entries(query: &str) -> Vec<&'static SettingEntry> {
    SETTING_ENTRIES
        .iter()
        .filter(|entry| entry_matches(entry, query))
        .collect()
}

/// Pages with at least one entry matching `query`, in sidebar order.
///
/// Empty query returns the pages that hold entries (the four info-only
/// pages — About, Applications, Browser, Extensions — have no entries and
/// never appear here; the sidebar always renders them separately).
pub fn pages_with_matches(query: &str) -> Vec<SettingsPage> {
    SettingsPage::ALL
        .into_iter()
        .filter(|page| {
            entries_for_page(*page)
                .iter()
                .any(|entry| entry_matches(entry, query))
        })
        .collect()
}

/// Live view-model for the Settings window: selected page, search query,
/// and the current config. Pure data — the GPUI view in `zug-app` renders
/// it, and [`ConfigStore::save_app`] persists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsModel {
    /// Current config (always clamped on sync/apply).
    pub config: AppConfig,
    /// Selected sidebar page.
    pub page: SettingsPage,
    /// Settings search field text.
    pub query: String,
}

impl Default for SettingsModel {
    fn default() -> Self {
        Self {
            config: AppConfig::default(),
            page: SettingsPage::General,
            query: String::new(),
        }
    }
}

impl SettingsModel {
    /// Model over `config` on the General page with no query.
    pub fn new(config: AppConfig) -> Self {
        Self {
            config: config.clamped(),
            ..Self::default()
        }
    }

    /// Selects a sidebar page.
    pub fn select_page(&mut self, page: SettingsPage) {
        self.page = page;
    }

    /// Sets the search field text (does not change the page).
    pub fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
    }

    /// Rows the pane should show: the page's entries, or — when the query
    /// is non-empty — every matching entry across pages.
    pub fn visible_entries(&self) -> Vec<&'static SettingEntry> {
        if self.query.trim().is_empty() {
            entries_for_page(self.page)
        } else {
            search_entries(&self.query)
        }
    }

    /// Display text for one entry's current value.
    pub fn value_text(&self, entry: &SettingEntry) -> String {
        entry.key.read(&self.config).display()
    }

    /// Applies `value` to `entry`'s binding.
    ///
    /// Returns `false` (and changes nothing) when the value kind does not
    /// fit the entry's key. On success the config is clamped, so the
    /// caller can persist it directly with
    /// [`ConfigStore::save_app`].
    pub fn apply(&mut self, entry: &SettingEntry, value: SettingValue) -> bool {
        if entry.key.write(&mut self.config, &value) {
            self.config = self.config.clamped();
            true
        } else {
            false
        }
    }

    /// Shorthand for a boolean entry.
    pub fn apply_bool(&mut self, entry: &SettingEntry, on: bool) -> bool {
        self.apply(entry, SettingValue::Bool(on))
    }

    /// Shorthand for a text entry.
    pub fn apply_text(&mut self, entry: &SettingEntry, text: impl Into<String>) -> bool {
        self.apply(entry, SettingValue::Text(text.into()))
    }

    /// Shorthand for a percent entry (clamped to the field's range).
    pub fn apply_percent(&mut self, entry: &SettingEntry, pct: u32) -> bool {
        self.apply(entry, SettingValue::Percent(pct))
    }

    /// Shorthand for a pixel entry (clamped to `0..=64`).
    pub fn apply_pixels(&mut self, entry: &SettingEntry, px: u32) -> bool {
        self.apply(entry, SettingValue::Pixels(px))
    }

    /// Adopts a freshly reloaded config (the live-reload path): an
    /// external edit or another window's save updates this model.
    pub fn sync(&mut self, config: &AppConfig) {
        self.config = config.clamped();
    }

    /// Registers this model (behind a lock) for live reload callbacks from
    /// `store`: every successful reload syncs the model in place.
    pub fn attach_to_store(store: &ConfigStore, model: Arc<std::sync::RwLock<Self>>) {
        store.add_reload_listener(Arc::new(move |snapshot| {
            if let Ok(mut guard) = model.write() {
                guard.sync(&snapshot.app);
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ia_covers_the_raycast_pages_minus_account_and_orgs() {
        assert_eq!(SettingsPage::ALL.len(), 11);
        let ids: Vec<&str> = SettingsPage::ALL.iter().map(|page| page.id()).collect();
        assert_eq!(
            ids,
            [
                "general",
                "launcher",
                "shortcuts",
                "keyboard",
                "cloud-sync",
                "advanced",
                "about",
                "ai",
                "applications",
                "browser",
                "extensions"
            ]
        );
        assert!(SettingsPage::from_id("account").is_none());
        assert!(SettingsPage::from_id("organizations").is_none());
        assert_eq!(
            SettingsPage::from_id("cloud-sync"),
            Some(SettingsPage::CloudSync)
        );
        assert_eq!(SettingsPage::from_id("nope"), None);
    }

    #[test]
    fn every_entry_is_findable_by_its_first_keyword() {
        assert!(!SETTING_ENTRIES.is_empty());
        for entry in SETTING_ENTRIES {
            assert!(!entry.keywords.is_empty(), "{} has no keywords", entry.id);
            let hits = search_entries(entry.keywords[0]);
            assert!(
                hits.contains(&entry),
                "{} not found by keyword {:?}",
                entry.id,
                entry.keywords[0]
            );
            // Stable ids: no duplicates.
            assert_eq!(
                SETTING_ENTRIES.iter().filter(|e| e.id == entry.id).count(),
                1,
                "duplicate entry id {}",
                entry.id
            );
        }
    }

    #[test]
    fn spec_search_terms_find_their_entries() {
        for (term, id) in [
            ("hotkey", "hotkey"),
            ("gap", "window-gap"),
            ("sensitivity", "search-sensitivity"),
            ("compact mode", "compact-mode"),
            ("open at login", "launch-at-login"),
            ("interface size", "interface-size"),
        ] {
            let hits = search_entries(term);
            assert!(
                hits.iter().any(|entry| entry.id == id),
                "query {term:?} should find {id}, got {:?}",
                hits.iter().map(|entry| entry.id).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn empty_query_returns_everything_and_page_filter_stays_honest() {
        assert_eq!(search_entries("").len(), SETTING_ENTRIES.len());
        assert_eq!(search_entries("   ").len(), SETTING_ENTRIES.len());
        // Pages holding entries: General, Launcher, Shortcuts, Keyboard,
        // Cloud Sync, Advanced, AI.
        assert_eq!(pages_with_matches("").len(), 7);
        assert_eq!(entries_for_page(SettingsPage::General).len(), 5);
        assert_eq!(entries_for_page(SettingsPage::About).len(), 0);
        assert!(pages_with_matches("hotkey").contains(&SettingsPage::Launcher));
        assert!(search_entries("zzz-no-such-setting").is_empty());
    }

    #[test]
    fn model_shows_page_entries_until_a_query_spans_pages() {
        let mut model = SettingsModel::new(AppConfig::default());
        assert_eq!(model.page, SettingsPage::General);
        assert_eq!(model.visible_entries().len(), 5);
        model.set_query("hotkey");
        assert!(model
            .visible_entries()
            .iter()
            .any(|entry| entry.id == "hotkey"));
        model.set_query("");
        model.select_page(SettingsPage::CloudSync);
        assert_eq!(model.visible_entries().len(), 2);
    }

    #[test]
    fn apply_writes_the_bound_field_and_rejects_wrong_kinds() {
        let mut model = SettingsModel::new(AppConfig::default());
        let hotkey = entry_by_id("hotkey").unwrap();
        assert!(model.apply_text(hotkey, "Ctrl+Space"));
        assert_eq!(model.config.hotkey, "Ctrl+Space");
        assert_eq!(model.value_text(hotkey), "Ctrl+Space");
        assert!(
            !model.apply_bool(hotkey, true),
            "bool must not fit a text key"
        );
        assert_eq!(model.config.hotkey, "Ctrl+Space");

        let gap = entry_by_id("window-gap").unwrap();
        assert!(model.apply_pixels(gap, 16));
        assert_eq!(model.config.window_gap_px, 16);
        assert_eq!(model.value_text(gap), "16 px");

        let sensitivity = entry_by_id("search-sensitivity").unwrap();
        assert!(model.apply_percent(sensitivity, 250));
        assert_eq!(model.config.search_sensitivity_pct, 100);
        assert_eq!(model.value_text(sensitivity), "100%");

        let toggle = entry_by_id("launch-at-login").unwrap();
        assert!(model.apply_bool(toggle, true));
        assert_eq!(model.value_text(toggle), "On");
    }

    #[test]
    fn sync_adopts_external_edits_and_clamps_them() {
        let mut model = SettingsModel::new(AppConfig::default());
        model.sync(&AppConfig {
            hotkey: "Alt+Shift+Space".to_string(),
            window_gap_px: 500,
            ..AppConfig::default()
        });
        assert_eq!(model.config.hotkey, "Alt+Shift+Space");
        assert_eq!(model.config.window_gap_px, 64);
    }

    #[test]
    fn value_text_never_renders_blank_text() {
        let model = SettingsModel::new(AppConfig::default());
        let folder = entry_by_id("sync-folder").unwrap();
        assert_eq!(model.value_text(folder), "Not set");
    }

    #[test]
    fn attach_to_store_live_syncs_from_disk_edits() {
        // Temp dir via std only (no extra dev-dep).
        let dir = std::env::temp_dir().join(format!("zug-config-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Arc::new(ConfigStore::new(&dir));
        let model = Arc::new(std::sync::RwLock::new(SettingsModel::new(
            store.snapshot().app,
        )));
        SettingsModel::attach_to_store(&store, Arc::clone(&model));

        // External edit: write config.toml directly, then reload (the
        // watcher does exactly this after its debounce).
        std::fs::write(
            dir.join("config.toml"),
            "hotkey = \"Ctrl+Space\"\nwindow_gap_px = 24\n",
        )
        .unwrap();
        store.reload().unwrap();
        let guard = model.read().unwrap();
        assert_eq!(guard.config.hotkey, "Ctrl+Space");
        assert_eq!(guard.config.window_gap_px, 24);
        drop(guard);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
