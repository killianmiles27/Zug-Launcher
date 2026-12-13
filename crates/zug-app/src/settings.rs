//! Settings window: a token-pure GPUI view over the live TOML model (CORE-22).
//!
//! The Settings UI is just a view ([`zug_config::settings`]): every control
//! binds to a [`zug_config::ConfigKey`] on [`zug_config::AppConfig`], and
//! [`SettingsState::apply`] persists through
//! [`zug_config::ConfigStore::save_app`] — a `toml_edit` update that keeps
//! the user's comments and unknown keys, atomically written, then reloaded
//! so the model, the file, and every other window agree.
//!
//! Three components render the window, all colours/sizes from
//! [`Tokens::get()`] (no hard-coded style values):
//!
//! * [`settings_shell`] — search header, sidebar/pane row, footer.
//! * [`settings_sidebar`] — the eleven pages, with match badges while searching.
//! * [`settings_pane`] — page header, the setting entries (or info-only
//!   pages like About), and the save status in the footer.
//!
//! [`settings_search_items`] exports the same IA to root search
//! ([`zug_search::SearchItem`], `Command` kind — matching Raycast's
//! "About — Raycast Settings / Command" rows), so `hotkey`/`gap`/… from
//! the launcher land on these pages directly. Wiring those items into the
//! root catalog is root-search's call; this module only produces them.
//!
//! Lab isolation: [`SettingsState::new`] wraps a caller-supplied
//! [`ConfigStore`]; lab points it at `%LOCALAPPDATA%\ZugLab\<name>\config`
//! via [`zug_config::ConfigPaths::from_env`] and unit tests at a tempdir.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use gpui::{
    div, point, px, svg, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, ScrollHandle, StatefulInteractiveElement, Styled, Window,
};
use zug_config::{
    entries_for_page, entry_by_id, ConfigStore, FeaturePage, SettingKind, SettingValue,
    SettingsModel, SettingsPage, SETTING_ENTRIES,
};
use zug_search::{ItemKind, SearchItem};
use zug_ui::{active_palette, set_active_theme, Rgba, ThemeMode, Tokens};

use crate::ext_runtime::{ExtensionsHost, InstalledExtensionSummary, FOLDER_TAG};
use crate::gpui_color;

/// One Settings navigation destination for the `<` / `>` history
/// stack: either a core sidebar page or a built-in feature page.
///
/// The underlying [`SettingsModel`] carries both `page` and
/// `feature`, but the pane renders the feature hero whenever
/// `feature` is `Some`, so replaying a `Feature` through
/// [`SettingsModel::select_feature`] restores exactly what the
/// user saw when they first visited it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsDestination {
    Page(SettingsPage),
    Feature(FeaturePage),
}

impl SettingsDestination {
    fn apply_to(self, model: &mut SettingsModel) {
        match self {
            Self::Page(page) => model.select_page(page),
            Self::Feature(feature) => model.select_feature(feature),
        }
    }
}

/// Cap on the back/forward history so the stack stays "small"
/// per the Settings parity spec — old entries are dropped first.
const SETTINGS_HISTORY_MAX: usize = 50;

/// Theme labels written to `config.toml` (`light_theme` / `dark_theme`).
/// These are the names the design system uses for the two Zug palettes:
/// `Zug Midnight Blue` (dark, default) and `Zug Crisp Ice` (light).
const LIGHT_THEME_LABEL: &str = "Zug Crisp Ice";
const DARK_THEME_LABEL: &str = "Zug Midnight Blue";

/// Browser-style history cursor over visited destinations.
#[derive(Clone, Debug)]
struct SettingsHistory {
    entries: Vec<SettingsDestination>,
    index: usize,
}

/// Live inventory of what Zug discovered under `<config dir>/extensions` and
/// `<config dir>/scripts`, the numbers the Extensions page prints.
///
/// It is a plain snapshot of one [`ExtensionsHost`] discovery pass: the same
/// catalog root search ranks, so the page can never advertise an extension
/// that search would not find (and never hides one it would).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ExtensionsSummary {
    /// Installed extensions, id order.
    extensions: Vec<InstalledExtensionSummary>,
    /// Discovered Script Commands.
    script_commands: usize,
    /// Folders that were skipped (bad manifest, unreadable module, …).
    warnings: usize,
}

impl ExtensionsSummary {
    /// Snapshots a host that already scanned both folders (no I/O here).
    fn from_host(host: &ExtensionsHost) -> Self {
        Self {
            extensions: host.installed_extensions(),
            script_commands: host.catalog().scripts().len(),
            warnings: host.warnings().len(),
        }
    }

    /// How many extensions are installed.
    fn extension_count(&self) -> usize {
        self.extensions.len()
    }

    /// Every row the page counts: extension commands plus Script Commands.
    fn command_count(&self) -> usize {
        self.extensions
            .iter()
            .map(InstalledExtensionSummary::command_count)
            .sum::<usize>()
            + self.script_commands
    }

    /// Whether both folders are empty.
    fn is_empty(&self) -> bool {
        self.extensions.is_empty() && self.script_commands == 0
    }

    /// The one-line inventory (`2 extensions \u{00B7} 6 commands`), or just the
    /// Script Commands when no extension is installed.
    fn headline(&self) -> String {
        if self.is_empty() {
            return "No extensions or Script Commands installed".to_owned();
        }
        if self.extensions.is_empty() {
            return count_label(self.script_commands, "Script Command", "Script Commands");
        }
        format!(
            "{} \u{00B7} {}",
            count_label(self.extension_count(), "extension", "extensions"),
            count_label(self.command_count(), "command", "commands")
        )
    }

    /// The muted line under the installed card: the inventory plus where it
    /// was read from, so `None installed` never looks like a broken page.
    fn note(&self) -> String {
        if self.is_empty() {
            "Zug reads the extensions and scripts folders in your config \
             directory when this page opens."
                .to_owned()
        } else {
            format!(
                "{} \u{2014} read from the extensions and scripts folders in \
                 your config directory.",
                self.headline()
            )
        }
    }
}

/// `"1 extension"` / `"3 extensions"` for the counts the page prints.
fn count_label(count: usize, singular: &str, plural: &str) -> String {
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{count} {plural}")
    }
}

/// Live state behind the Settings window: the store, the view-model, and
/// the last-save outcome the footer reports.
///
/// Interactive controls call [`Self::apply`]; tests drive the same method,
/// so headless coverage exercises the exact persistence path.
#[derive(Clone, Debug)]
pub struct SettingsState {
    store: Arc<ConfigStore>,
    model: Arc<RwLock<SettingsModel>>,
    saved: Arc<Mutex<bool>>,
    error: Arc<Mutex<Option<String>>>,
    notice: Arc<Mutex<Option<String>>>,
    autostart_mode: Arc<Mutex<crate::autostart::AutostartMode>>,
    /// Why the last Open at Login change did not stick, for the row subtitle.
    /// Kept apart from [`Self::error`] so an autostart refusal stays visible
    /// next to its toggle while unrelated saves keep using the footer.
    autostart_error: Arc<Mutex<Option<String>>>,
    history: Arc<Mutex<SettingsHistory>>,
    sidebar_scroll: ScrollHandle,
    pane_scroll: ScrollHandle,
    ai: crate::ai_settings::AiSettingsState,
    /// Cached Extensions page inventory. `None` until the page is first
    /// rendered, so opening Settings never scans the extension folders; the
    /// cache is refreshed whenever the page is selected again.
    extensions: Arc<Mutex<Option<ExtensionsSummary>>>,
    /// Set by the header `×` (and the footer `Esc` hint). The window's
    /// root view reads it and latches `settings_open` off, using the same
    /// escape path the keyboard already takes.
    close_requested: Arc<Mutex<bool>>,
    /// Keyboard focus over the pane's visible rows: `Tab` / `Shift+Tab` move
    /// it and `Enter` activates it ([`SettingsState::activate_focused`]).
    /// `None` until the user actually moves it, so a page opens with no
    /// misleading highlight. Always clamped against the current page (or
    /// search result) list, so a page switch can never leave it out of range.
    focused: Arc<Mutex<Option<usize>>>,
}

/// Pages that carry real, actionable controls in the Settings sidebar.
/// Info-only stub tabs (Browser, Extensions, and the 20 empty FeaturePage
/// placeholders like Script Commands / Games / Dictation) are omitted from
/// the sidebar so Settings stays crisp and uncluttered.
const VISIBLE_SETTINGS_PAGES: &[SettingsPage] = &[
    SettingsPage::General,
    SettingsPage::Launcher,
    SettingsPage::Ai,
    SettingsPage::Shortcuts,
    SettingsPage::Keyboard,
    SettingsPage::Applications,
    SettingsPage::CloudSync,
    SettingsPage::Advanced,
    SettingsPage::About,
];

impl SettingsState {
    /// State over `store`'s current snapshot, registered for live reload:
    /// any later external edit or programmatic save syncs the model.
    pub fn new(store: Arc<ConfigStore>) -> Self {
        let model_inner = SettingsModel::new(store.snapshot().app);
        let initial = if let Some(feature) = model_inner.feature {
            SettingsDestination::Feature(feature)
        } else {
            SettingsDestination::Page(model_inner.page)
        };
        let model = Arc::new(RwLock::new(model_inner));
        SettingsModel::attach_to_store(&store, Arc::clone(&model));
        let mode = probe_autostart_mode().unwrap_or(crate::autostart::AutostartMode::Disabled);
        Self {
            store,
            model,
            saved: Arc::new(Mutex::new(false)),
            error: Arc::new(Mutex::new(None)),
            notice: Arc::new(Mutex::new(None)),
            autostart_mode: Arc::new(Mutex::new(mode)),
            autostart_error: Arc::new(Mutex::new(None)),
            history: Arc::new(Mutex::new(SettingsHistory {
                entries: vec![initial],
                index: 0,
            })),
            sidebar_scroll: ScrollHandle::new(),
            pane_scroll: ScrollHandle::new(),
            ai: crate::ai_settings::AiSettingsState::new(),
            extensions: Arc::new(Mutex::new(None)),
            close_requested: Arc::new(Mutex::new(false)),
            focused: Arc::new(Mutex::new(None)),
        }
    }

    /// Asks the window to close (the `×` in the header). The request is
    /// latched, never dropped, so a click on a frame where the root view
    /// is mid-render still closes on the next loop.
    pub fn request_close(&self) {
        *self.close_requested.lock().expect("settings close lock") = true;
    }

    /// Whether a close is pending (used by tests and the root render loop).
    pub fn close_requested(&self) -> bool {
        *self.close_requested.lock().expect("settings close lock")
    }

    /// A snapshot of the view-model (what the components render).
    pub fn model_snapshot(&self) -> SettingsModel {
        self.model.read().expect("settings model lock").clone()
    }

    pub(crate) fn reload_ai(&self) {
        self.ai.reload();
    }

    /// The Extensions page inventory, discovered once and cached.
    ///
    /// [`ExtensionsHost::from_env`] is read-only and follows the lab config
    /// dir, so a lab run with no extension folders shows the calm empty state
    /// instead of the user's real installs.
    pub(crate) fn extensions_summary(&self) -> ExtensionsSummary {
        let mut cached = self.extensions.lock().expect("settings extensions lock");
        cached
            .get_or_insert_with(|| ExtensionsSummary::from_host(&ExtensionsHost::from_env()))
            .clone()
    }

    /// Re-reads both folders, so an extension dropped in while Settings is
    /// open appears the next time the page is selected (no restart).
    pub(crate) fn refresh_extensions(&self) {
        let summary = ExtensionsSummary::from_host(&ExtensionsHost::from_env());
        *self.extensions.lock().expect("settings extensions lock") = Some(summary);
    }

    /// The `config.toml` this window edits.
    pub fn config_path(&self) -> PathBuf {
        self.store.file_path(zug_config::ConfigFile::Config)
    }

    /// Selects a sidebar page (recorded for `<` / `>` history).
    pub fn select_page(&self, page: SettingsPage) {
        self.model
            .write()
            .expect("settings model lock")
            .select_page(page);
        self.record_navigation(SettingsDestination::Page(page));
        self.after_navigation();
    }

    /// Selects a built-in feature page (info-only, recorded for
    /// `<` / `>` history).
    pub fn select_feature(&self, feature: FeaturePage) {
        self.model
            .write()
            .expect("settings model lock")
            .select_feature(feature);
        self.record_navigation(SettingsDestination::Feature(feature));
        self.after_navigation();
    }

    /// The one post-navigation reset every way of changing page shares (F29).
    ///
    /// `select_page`/`select_feature` used to do this and `<` / `>` history did
    /// not, so stepping back left the previous page's scroll offset, a focus
    /// index that belonged to another list, and possibly stale extension
    /// counts. Scrolling to the top and dropping focus cannot be wrong on a
    /// fresh page, and the Extensions folder can change while Settings is open.
    fn after_navigation(&self) {
        self.pane_scroll.set_offset(point(px(0.0), px(0.0)));
        self.reset_focus();
        if self.model_snapshot().page == SettingsPage::Extensions {
            // The folder can change while Settings is open; re-read it on
            // every visit so the counts are never stale.
            self.refresh_extensions();
        }
    }

    /// Clears keyboard focus (every page / search change does this, so a new
    /// list never opens with a stale highlight).
    fn reset_focus(&self) {
        if let Ok(mut focused) = self.focused.lock() {
            *focused = None;
        }
    }

    /// The row the pane paints its focus wash on: `None` until `Tab`,
    /// `Shift+Tab`, `Enter` or a click has actually moved the focus.
    pub fn focused_row(&self) -> Option<usize> {
        let count = self.visible_entries().len();
        if count == 0 {
            return None;
        }
        // One lock, one read: `focus_index` must not be called here, or the
        // mutex would be re-entered (std's mutex is not reentrant).
        let index = (*self.focused.lock().expect("settings focus lock"))?;
        Some(index.min(count - 1))
    }

    /// Id of the entry the keyboard focus is on (F7).
    ///
    /// Rows that are not rendered by [`setting_row`] (the appearance picker,
    /// the interface-size stepper, the hotkey recorder) compare their own
    /// [`SettingEntry::id`] against this, so `Tab` always paints *some* row and
    /// that row is the one `Enter` will act on.
    pub fn focused_entry_id(&self) -> Option<&'static str> {
        let index = self.focused_row()?;
        self.visible_entries().get(index).map(|entry| entry.id)
    }

    /// Index of the keyboard-focused row among [`Self::visible_entries`]
    /// (`0` when nothing is focused yet).
    ///
    /// Clamped on read, so a page switch, a shrinking search result set or
    /// a reload can never point the focus past the last row.
    pub fn focus_index(&self) -> usize {
        let count = self.visible_entries().len();
        if count == 0 {
            return 0;
        }
        let index = self
            .focused
            .lock()
            .expect("settings focus lock")
            .unwrap_or(0);
        index.min(count - 1)
    }

    /// Moves keyboard focus by `delta` rows through the visible list,
    /// clamped to the list (Tab never wraps past the last row).
    pub fn step_focus(&self, delta: isize) -> usize {
        let count = self.visible_entries().len();
        let current = *self.focused.lock().expect("settings focus lock");
        let next = match current {
            // The first Tab lands on the first row; later ones walk the list.
            None => 0,
            Some(index) => (index as isize + delta)
                .clamp(0, count.saturating_sub(1) as isize)
                .max(0) as usize,
        };
        *self.focused.lock().expect("settings focus lock") = Some(next);
        next
    }

    /// Puts keyboard focus on `index` (clamped against the visible list),
    /// the click path for a row body.
    pub fn set_focus_index(&self, index: usize) -> usize {
        let count = self.visible_entries().len();
        let clamped = if count == 0 { 0 } else { index.min(count - 1) };
        *self.focused.lock().expect("settings focus lock") = Some(clamped);
        clamped
    }

    /// Activates the keyboard-focused row exactly like a click on its
    /// control: booleans flip, choice pills cycle, percentages / pixels /
    /// seconds step, and a search hit jumps to its page. Returns the short
    /// status line the footer shows (`None` when there is no row).
    pub fn activate_focused(&self) -> Option<String> {
        let entries = self.visible_entries();
        let index = self.focus_index();
        // Enter is a focus statement too: it makes the row it acted on the
        // one the focus wash is on.
        let _ = self.set_focus_index(index);
        let entry = entries.get(index).copied()?;
        let model = self.model_snapshot();
        if !model.query.trim().is_empty() {
            // A search hit is a link: Enter lands on the page that owns it,
            // with the search cleared so the row is visible.
            self.set_query(String::new());
            self.select_page(entry.page);
            return Some(format!("Opened {}", entry.page.title()));
        }
        // One stepping rule for `Enter` and for a click on the row's pill (F8):
        // whatever `next_step_value` says is exactly what the pill does.
        let Some(value) = next_step_value(entry, &model) else {
            // A free-text value needs a typed value: say so instead of
            // pretending Enter edited something.
            let message = format!("{} is edited from its row", entry.title);
            self.set_notice(message.clone());
            return Some(message);
        };
        match self.apply(entry.id, value) {
            Ok(()) => {
                let message = format!(
                    "{}: {}",
                    entry.title,
                    self.model_snapshot().value_text(entry)
                );
                self.set_notice(message.clone());
                Some(message)
            }
            Err(err) => Some(err),
        }
    }

    /// Resets `entry_id` to the value a fresh `config.toml` carries.
    pub fn reset_entry(&self, entry_id: &str) -> Result<(), String> {
        let Some(entry) = entry_by_id(entry_id) else {
            return Err(format!("unknown setting {entry_id:?}"));
        };
        let default = entry.key.read(&zug_config::AppConfig::default());
        let label = default.clone().display();
        self.apply(entry_id, default)?;
        self.set_notice(format!("{} reset to {label}", entry.title));
        Ok(())
    }

    /// One Cloud Sync pass ([`crate::desktop_exec::trigger_cloud_sync`]),
    /// with the engine's own toast mirrored into the footer notice so the
    /// button always reports what actually happened (including "Cloud Sync
    /// is off" and "Set a sync folder first").
    pub fn sync_now(&self) -> Result<(), String> {
        let outcome = crate::desktop_exec::trigger_cloud_sync();
        let failed = matches!(&outcome, crate::desktop_exec::ExecOutcome::Failed(_));
        let message = match outcome {
            crate::desktop_exec::ExecOutcome::Executed { toast, .. }
            | crate::desktop_exec::ExecOutcome::NeedsConfirm { toast } => toast,
            crate::desktop_exec::ExecOutcome::Failed(err) => err,
            _ => "Cloud Sync finished".to_owned(),
        };
        self.set_notice(message.clone());
        if failed {
            Err(message)
        } else {
            Ok(())
        }
    }

    /// Steps the sidebar selection by `delta` (`+1` Down, `-1` Up) across
    /// the visible functional Settings pages, scrolling the sidebar viewport
    /// so the newly selected row is always visible.
    pub fn step_sidebar(&self, delta: isize) {
        let all = VISIBLE_SETTINGS_PAGES;
        let model = self.model_snapshot();
        let pos = all.iter().position(|p| *p == model.page).unwrap_or(0) as isize;
        let next_pos = (pos + delta).clamp(0, all.len().saturating_sub(1) as isize) as usize;
        self.select_page(all[next_pos]);
        // Child 0 is the "Settings" section header; pages start at child 1.
        self.sidebar_scroll.scroll_to_item(next_pos + 1);
    }

    /// Whether `<` can go back (the history cursor is not at the
    /// oldest entry).
    pub fn history_can_back(&self) -> bool {
        self.history.lock().expect("settings history lock").index > 0
    }

    /// Whether `>` can go forward (the history cursor is not at the
    /// newest entry).
    pub fn history_can_forward(&self) -> bool {
        let history = self.history.lock().expect("settings history lock");
        history.index + 1 < history.entries.len()
    }

    /// Goes back one destination, restoring it in the model
    /// without recording a new entry. Returns `false` (and changes
    /// nothing) when there is nowhere to go back to.
    pub fn history_back(&self) -> bool {
        let destination = {
            let mut history = self.history.lock().expect("settings history lock");
            if history.index == 0 {
                return false;
            }
            history.index -= 1;
            history.entries[history.index]
        };
        destination.apply_to(&mut self.model.write().expect("settings model lock"));
        // `<` / `>` land on a page exactly like a click does: same scroll
        // reset, same focus reset, same Extensions refresh (F29).
        self.after_navigation();
        true
    }

    /// Goes forward one destination, restoring it in the model
    /// without recording a new entry. Returns `false` (and changes
    /// nothing) when there is nowhere to go forward to.
    pub fn history_forward(&self) -> bool {
        let destination = {
            let mut history = self.history.lock().expect("settings history lock");
            if history.index + 1 >= history.entries.len() {
                return false;
            }
            history.index += 1;
            history.entries[history.index]
        };
        destination.apply_to(&mut self.model.write().expect("settings model lock"));
        self.after_navigation();
        true
    }

    /// Records a fresh navigation, truncating any forward entries
    /// left behind by `<`. Re-selecting the current destination is
    /// a no-op so forward history survives re-clicks, and the stack
    /// is capped at [`SETTINGS_HISTORY_MAX`] (oldest dropped).
    fn record_navigation(&self, destination: SettingsDestination) {
        let mut history = self.history.lock().expect("settings history lock");
        if history.entries.get(history.index) == Some(&destination) {
            return;
        }
        let keep = history.index + 1;
        history.entries.truncate(keep);
        history.entries.push(destination);
        history.index = history.entries.len() - 1;
        while history.entries.len() > SETTINGS_HISTORY_MAX {
            history.entries.remove(0);
            history.index -= 1;
        }
    }

    /// Sets the search field text.
    pub fn set_query(&self, query: impl Into<String>) {
        self.model
            .write()
            .expect("settings model lock")
            .set_query(query);
        // A new result set starts on its first row.
        self.reset_focus();
    }

    /// Rows the pane shows right now.
    pub fn visible_entries(&self) -> Vec<&'static zug_config::SettingEntry> {
        self.model
            .read()
            .expect("settings model lock")
            .visible_entries()
    }

    /// Whether the last apply persisted successfully.
    pub fn last_saved(&self) -> bool {
        *self.saved.lock().expect("settings saved lock")
    }

    /// The last persistence error, if the last apply failed.
    pub fn last_error(&self) -> Option<String> {
        self.error.lock().expect("settings error lock").clone()
    }

    /// A transient confirmation (theme switch, history reset) for the footer.
    pub fn notice(&self) -> Option<String> {
        self.notice.lock().expect("settings notice lock").clone()
    }

    fn set_notice(&self, message: impl Into<String>) {
        *self.notice.lock().expect("settings notice lock") = Some(message.into());
        *self.error.lock().expect("settings error lock") = None;
    }

    /// The look the window is painted in right now (Zug Midnight Blue dark
    /// / Zug Crisp Ice light).
    pub fn appearance(&self) -> ThemeMode {
        zug_ui::active_theme()
    }

    /// Picks the look: switches the process-wide theme immediately (every
    /// view repaints from [`zug_ui::active_palette`]) and persists the choice
    /// in `config.toml` so the next launch opens in the same palette.
    ///
    /// The `theme` key is what every launch and every config reload reads
    /// ([`crate::theme_for_startup`]). Writing only the `dark_theme` /
    /// `light_theme` label entries left `theme = "system"` in the file, so the
    /// next reload re-resolved the system preference and snapped a Crisp Ice
    /// choice back to Midnight Blue. Both are written now — the `theme` value
    /// for the behaviour, the label for the record — and a failed write keeps
    /// the live switch but reports the unsaved choice in the footer instead of
    /// pretending it persisted.
    pub fn set_appearance(&self, mode: ThemeMode) {
        set_active_theme(mode);
        let (label_entry, label) = match mode {
            ThemeMode::Light => ("light-theme", LIGHT_THEME_LABEL),
            ThemeMode::Dark => ("dark-theme", DARK_THEME_LABEL),
        };
        let persisted = self
            .apply("theme", SettingValue::Text(mode.as_str().to_owned()))
            .and_then(|()| self.apply(label_entry, SettingValue::Text(label.to_owned())));
        match persisted {
            Ok(()) => self.set_notice(format!("Appearance: {label}")),
            Err(err) => {
                // `apply` keeps the failure for the footer; say which choice it
                // belongs to, because the palette has already switched.
                *self.error.lock().expect("settings error lock") =
                    Some(format!("Appearance: {label} — {err}"));
            }
        }
    }

    /// Clears the learned search-history ring (Launcher → Search History).
    ///
    /// In lab/dry-run nothing touches disk: the reset is recorded as a dry
    /// run instead, which keeps the user's real history untouched.
    pub fn reset_search_history(&self) -> Result<(), String> {
        // Never touch the real history ring from a unit test, and never in
        // lab/dry-run: the reset is recorded as a dry run instead.
        if cfg!(test) || zug_platform::dry_run_enabled() {
            self.set_notice("Search history cleared (dry run)");
            return Ok(());
        }
        let path = crate::desktop_catalog::desktop_store_path()
            .ok_or_else(|| "Search history is unavailable on this machine".to_string())?;
        match zug_search::Store::open_on_disk(&path).and_then(|store| store.clear_history()) {
            Ok(()) => {
                self.set_notice("Search history cleared");
                Ok(())
            }
            Err(err) => {
                let message = format!("Could not clear search history: {err}");
                *self.error.lock().expect("settings error lock") = Some(message.clone());
                Err(message)
            }
        }
    }

    /// Current open-at-login selection for this settings session.
    pub fn autostart_mode(&self) -> crate::autostart::AutostartMode {
        *self.autostart_mode.lock().expect("autostart mode lock")
    }

    /// Why the last open-at-login change did not stick, if it did not.
    pub fn autostart_error(&self) -> Option<String> {
        self.autostart_error
            .lock()
            .expect("autostart error lock")
            .clone()
    }

    /// Apply the selected Windows registration and report what Windows
    /// actually ended up doing.
    ///
    /// The write is followed by a read-back ([`probe_autostart_mode`]): a
    /// registry policy block, a task-scheduler refusal or a half-applied
    /// switch leaves the *real* state in the model — so the toggle snaps back
    /// to the truth — and puts the reason in the footer and the row subtitle
    /// instead of `set_mode`'s success being taken on faith.
    ///
    /// Dry-run/lab keeps the requested mode: the write and the read-back are
    /// recorded intents and the OS state is untouched by design
    /// (AGENTS.md §2.4), so probing it would report a failure that never
    /// happened.
    pub fn set_autostart_mode(&self, mode: crate::autostart::AutostartMode) -> Result<(), String> {
        let result = std::env::current_exe()
            .map_err(|e| e.to_string())
            .and_then(|path| {
                let path = path
                    .to_str()
                    .ok_or_else(|| "Executable path is not Unicode".to_string())?;
                crate::autostart::AutostartController::new(path)
                    .set_mode(mode)
                    .map_err(|e| e.to_string())
            });
        if let Err(message) = result {
            *self.error.lock().expect("settings error lock") = Some(message.clone());
            *self.autostart_error.lock().expect("autostart error lock") = Some(message.clone());
            return Err(message);
        }
        // Always read the state back. In dry-run the probe is only a recorded
        // intent (the OS was never written), so its answer is not authoritative
        // there — but running it keeps lab evidence of the re-probe the real
        // path relies on.
        let probed = probe_autostart_mode();
        if zug_platform::dry_run_enabled() {
            // Nothing reached the OS: keep the requested mode and say so.
            *self.autostart_mode.lock().expect("autostart mode lock") = mode;
            *self.autostart_error.lock().expect("autostart error lock") = None;
            *self.error.lock().expect("settings error lock") = None;
            self.set_notice(format!("Open at login: {}", autostart_label(mode)));
            return Ok(());
        }
        let actual = match probed {
            Ok(actual) => actual,
            Err(message) => {
                *self.error.lock().expect("settings error lock") = Some(message.clone());
                *self.autostart_error.lock().expect("autostart error lock") = Some(message.clone());
                return Err(message);
            }
        };
        *self.autostart_mode.lock().expect("autostart mode lock") = actual;
        if actual == mode {
            *self.autostart_error.lock().expect("autostart error lock") = None;
            *self.error.lock().expect("settings error lock") = None;
            self.set_notice(format!("Open at login: {}", autostart_label(mode)));
            Ok(())
        } else {
            let message = format!(
                "Windows did not apply Open at login = {} (it reads {}).",
                autostart_label(mode),
                autostart_label(actual)
            );
            *self.error.lock().expect("settings error lock") = Some(message.clone());
            *self.autostart_error.lock().expect("autostart error lock") = Some(message.clone());
            Err(message)
        }
    }

    /// Applies `value` to the entry `entry_id` and persists it.
    ///
    /// The model applies + clamps, then the store saves through
    /// `toml_edit` (comments/unknown keys preserved) and reloads — which
    /// syncs this model again via the reload listener. Errors are kept
    /// for the footer and returned.
    pub fn apply(&self, entry_id: &str, value: SettingValue) -> Result<(), String> {
        let Some(entry) = entry_by_id(entry_id) else {
            let message = format!("unknown setting {entry_id:?}");
            *self.saved.lock().expect("settings saved lock") = false;
            *self.error.lock().expect("settings error lock") = Some(message.clone());
            return Err(message);
        };
        let (config, previous) = {
            let mut model = self.model.write().expect("settings model lock");
            // Snapshot the model so a failed save can put it back (F29): the row
            // must never show a value that is not in `config.toml`, and the next
            // save of another key must not silently persist this failed one.
            let previous = model.config.clone();
            if !model.apply(entry, value) {
                let message = format!("value does not fit setting {entry_id:?}");
                *self.saved.lock().expect("settings saved lock") = false;
                *self.error.lock().expect("settings error lock") = Some(message.clone());
                return Err(message);
            }
            (model.config.clone(), previous)
        };
        match self.store.save_app(&config) {
            Ok(_) => {
                *self.saved.lock().expect("settings saved lock") = true;
                *self.error.lock().expect("settings error lock") = None;
                Ok(())
            }
            Err(err) => {
                // Roll the in-memory model back to the file's value, so the row,
                // the model and the TOML agree after a failed write.
                self.model.write().expect("settings model lock").config = previous;
                let message = err.to_string();
                *self.saved.lock().expect("settings saved lock") = false;
                *self.error.lock().expect("settings error lock") = Some(message.clone());
                Err(message)
            }
        }
    }
}

/// The Settings window root view.
#[derive(Debug)]
pub struct SettingsView {
    state: SettingsState,
}

impl SettingsView {
    /// Window over `store` (lab: the isolated lab config dir).
    pub fn new(store: Arc<ConfigStore>) -> Self {
        Self {
            state: SettingsState::new(store),
        }
    }

    /// The state behind the view (for tests driving the model).
    pub fn state(&self) -> &SettingsState {
        &self.state
    }

    /// Window canvas from the active palette (painted by
    /// [`crate::glass::glass_root`] behind the shell).
    pub fn background(&self) -> Rgba {
        active_palette().bg
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        settings_shell(&self.state)
    }
}

/// Exports the Settings IA to root search: one `Command` per page plus one
/// per entry, in stable order, so `hotkey`/`gap`/… open the right pane.
///
/// Ids are `settings:<page>` and `settings:<page>/<entry>`; keywords fold
/// in entry keywords + page title + `settings`, matching the catalog's
/// lowercase convention. Frecency priors (0.55 pages; Launcher entries
/// 0.60, Advanced aliases 0.40, the rest 0.50) sit inside the `0..=1`
/// item contract.
pub fn settings_search_items() -> Vec<SearchItem> {
    let mut items = Vec::with_capacity(SettingsPage::ALL.len() + SETTING_ENTRIES.len());
    for page in SettingsPage::ALL {
        let mut keywords = vec![
            page.title().to_ascii_lowercase(),
            "settings".to_string(),
            "zug".to_string(),
        ];
        // The About page hosts the CORE-24 diagnostics panel
        // (conflicts, hook health, index stats, memory, log tail,
        // 'Copy Debug Report'): let users find it by what it shows,
        // like any other Settings surface in Raycast.
        if page == SettingsPage::About {
            keywords.extend(
                ["diagnostics", "debug", "report", "copy debug report"]
                    .iter()
                    .map(|word| (*word).to_string()),
            );
        }
        for entry in entries_for_page(page) {
            keywords.extend(entry.keywords.iter().map(|word| (*word).to_string()));
        }
        items.push(
            SearchItem::new(
                format!("settings:{}", page.id()),
                format!("Zug Settings: {}", page.title()),
                ItemKind::Command,
            )
            .subtitle("Zug settings")
            .keywords(keywords)
            .frecency(0.55),
        );
        for entry in entries_for_page(page) {
            let mut entry_keywords: Vec<String> = entry
                .keywords
                .iter()
                .map(|word| (*word).to_string())
                .collect();
            entry_keywords.push(page.title().to_ascii_lowercase());
            entry_keywords.push("settings".to_string());
            // Canonical pages outrank aliasing pages (Advanced repeats
            // Launcher/General bindings): the same "gap" query must land
            // on `settings:launcher/window-gap`, not its Advanced alias.
            let frecency = match page {
                SettingsPage::Launcher => 0.60,
                SettingsPage::Advanced => 0.40,
                _ => 0.50,
            };
            items.push(
                SearchItem::new(
                    format!("settings:{}/{}", page.id(), entry.id),
                    entry.title,
                    ItemKind::Command,
                )
                .subtitle(format!("{} settings", page.title()))
                .keywords(entry_keywords)
                .frecency(frecency),
            );
        }
    }
    items
}

/// 1 px hairline, derived from the token grid like the composer rim.
fn hairline(tokens: &Tokens) -> f32 {
    tokens.layout.spacing[0] / tokens.lint.grid
}

/// The UI face (Archivo) every row and control uses.
fn ui_font(tokens: &Tokens) -> String {
    tokens.type_.family.clone()
}

/// Page H1 face: the crisp UI sans ([`Tokens::type_.family`], Archivo).
/// Raycast sets its Settings titles in the UI face at a heavy weight, never
/// in an editorial serif, so the header reads as launcher chrome.
fn heading_font(tokens: &Tokens) -> String {
    ui_font(tokens)
}

/// The mono face (JetBrains Mono) keycaps, paths and diagnostics use.
fn mono_font(tokens: &Tokens) -> String {
    tokens.type_.family_mono.clone()
}

/// Horizontal padding shared by every settings row, so every right-edge
/// control (toggles, pills, Reset, dropdowns) lands on one column.
///
/// `[layout].spacing[2]` (12 px) read at render time — the token file is the
/// only place a size is defined (F30).
fn row_padding() -> f32 {
    Tokens::get().layout.spacing[2]
}

/// The full Settings window: a rail (sidebar) beside the content pane, then
/// the footer.
///
/// Raycast chrome (SETTINGS-PARITY): the left rail carries the `Settings`
/// wordmark, the search well and the page list; the right pane carries the
/// `< >` history buttons, the page H1 and the settings cards. Surfaces are
/// solid and separated by 1 px hairlines ([`active_palette`]), never by blur.
pub fn settings_shell(state: &SettingsState) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    div()
        .flex()
        .flex_col()
        .size_full()
        .rounded(px(layout.window_radius))
        .font_family(ui_font(tokens))
        .bg(gpui_color(palette.bg))
        .child(
            div()
                .flex()
                .flex_row()
                .flex_1()
                .min_h(px(0.0))
                .overflow_hidden()
                .child(sidebar_column(state))
                .child(pane_column(state)),
        )
        .child(
            div()
                .h(px(hairline(tokens)))
                .w_full()
                .bg(gpui_color(palette.divider)),
        )
        .child(settings_footer(state))
}

/// One 24x24 history button: a real hit target with a visible button shape,
/// dimmed when that direction has nowhere to go.
fn history_button(
    id: &'static str,
    glyph: &'static str,
    enabled: bool,
    state: SettingsState,
    forward: bool,
) -> impl IntoElement {
    let palette = active_palette();
    let mut button = div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(24.0))
        .rounded(px(Tokens::get().radii.control))
        .border(px(hairline(Tokens::get())))
        .border_color(gpui_color(if enabled {
            palette.border
        } else {
            palette.divider
        }))
        .text_size(px(15.0))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(if enabled {
            palette.ink
        } else {
            palette.muted
        }))
        .child(glyph);
    button = if enabled {
        button.bg(gpui_color(palette.card)).hover(move |style| {
            style
                .bg(gpui_color(palette.surface))
                .border_color(gpui_color(palette.accent_border))
        })
    } else {
        button.bg(gpui_color(palette.rail))
    };
    if enabled {
        button = button.on_click(move |_, window, _| {
            if forward {
                let _ = state.history_forward();
            } else {
                let _ = state.history_back();
            }
            window.refresh();
        });
    }
    button
}

/// The `×` that closes Settings. 24 px hit target with a visible button
/// shape, matching [`history_button`] so the header row reads as one strip.
fn close_button(state: &SettingsState) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let click_state = state.clone();
    div()
        .id("settings-close")
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(24.0))
        .rounded(px(tokens.radii.control))
        .border(px(hairline(tokens)))
        .border_color(gpui_color(palette.border))
        .bg(gpui_color(palette.card))
        .text_size(px(15.0))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(palette.ink))
        .hover(|style| {
            style
                .bg(gpui_color(palette.surface))
                .border_color(gpui_color(palette.accent_border))
        })
        .child("\u{00D7}")
        .on_click(move |_, window, _| {
            click_state.request_close();
            window.refresh();
        })
}

/// Navigation row above the page title: back/forward on the left, the
/// `×` close on the right. The page name is printed once, as the H1 in
/// [`settings_pane`], never twice.
fn settings_top_bar(state: &SettingsState) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let can_back = state.history_can_back();
    let can_forward = state.history_can_forward();
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .flex_shrink_0()
        .h(px(40.0))
        .px(px(Tokens::SETTINGS_PANE_PADDING_X))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[1]))
                .child(history_button(
                    "settings-history-back",
                    "\u{2190}",
                    can_back,
                    state.clone(),
                    false,
                ))
                .child(history_button(
                    "settings-history-forward",
                    "\u{2192}",
                    can_forward,
                    state.clone(),
                    true,
                )),
        )
        .child(close_button(state))
}

/// Left rail: wordmark, search well and the keyboard-scrollable page list.
fn sidebar_column(state: &SettingsState) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    div()
        .flex()
        .flex_col()
        .w(px(Tokens::SETTINGS_RAIL_WIDTH))
        .h_full()
        .flex_shrink_0()
        .bg(gpui_color(palette.rail))
        .border_r_1()
        .border_color(gpui_color(palette.divider))
        .child(sidebar_header())
        .child(sidebar_search_box(state))
        .child(settings_sidebar(state))
        .child(div().h(px(hairline(tokens))))
}

/// Rail header: the Saturn mark plus the `Settings` wordmark.
fn sidebar_header() -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(layout.spacing[2]))
        .h(px(44.0))
        .px(px(layout.spacing[3]))
        .child(crate::ui_root::zug_glyph(16.0))
        .child(
            div()
                .text_size(px(13.5))
                .font_weight(FontWeight(600.0))
                .text_color(gpui_color(palette.ink))
                .child("Settings"),
        )
}

/// Right column: history row over the scrolling content pane.
///
/// The pane is wrapped so a soft `palette.bg` fade sits over its bottom
/// edge: content that continues below the fold reads as scrollable instead
/// of sliced. The last 8 px of the gap are solid `palette.bg`, so a heading
/// or row that lands there is fully masked instead of ghosting through the
/// fade (Zug Midnight Blue's dark bg made text survive a transparent fade).
fn pane_column(state: &SettingsState) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .child(settings_top_bar(state))
        .child(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.0))
                .child(settings_pane(state))
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(px(tokens.layout.spacing[4]))
                        .flex()
                        .flex_col()
                        .child(div().flex_1().bg(gpui::linear_gradient(
                            0.0,
                            gpui::linear_color_stop(
                                gpui::Hsla::from(gpui_color(palette.bg)).opacity(0.0),
                                0.0,
                            ),
                            gpui::linear_color_stop(gpui_color(palette.bg), 1.0),
                        )))
                        .child(
                            div()
                                .h(px(tokens.layout.spacing[1]))
                                .bg(gpui_color(palette.bg)),
                        ),
                ),
        )
}

/// Search well inside the rail: 5 px radius, 1 px hairline, real placeholder.
fn sidebar_search_box(state: &SettingsState) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let model = state.model_snapshot();
    let empty = model.query.is_empty();
    let (text, color) = if empty {
        ("Search settings\u{2026}".to_string(), palette.muted)
    } else {
        (model.query.clone(), palette.ink)
    };
    let mut query_row = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_1()
        .overflow_hidden()
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight(400.0))
                .text_color(gpui_color(color))
                .truncate()
                .child(text),
        );
    if !empty {
        query_row = query_row.child(
            div()
                .w(px(1.5))
                .h(px(14.0))
                .ml(px(1.0))
                .bg(gpui_color(palette.accent)),
        );
    }
    div()
        .flex_shrink_0()
        .px(px(layout.spacing[2]))
        .pt(px(layout.spacing[2]))
        .pb(px(layout.spacing[1]))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[1]))
                .h(px(32.0))
                .px(px(layout.spacing[2]))
                .rounded(px(tokens.radii.control))
                .border(px(hairline(tokens)))
                .border_color(gpui_color(palette.border))
                .bg(gpui_color(palette.card))
                .child(
                    svg()
                        .path("icons/search.svg")
                        .size(px(13.0))
                        .flex_shrink_0()
                        .text_color(gpui_color(palette.muted)),
                )
                .child(query_row),
        )
}

/// The embedded SVG for a nav page. Local to this module (owned) so the rail
/// does not need to edit `icons.rs`: every path is an embedded asset, and no
/// two pages share a glyph (Shortcuts and Advanced used to both be a zap).
fn page_icon_path(page: SettingsPage) -> &'static str {
    match page {
        SettingsPage::General => "icons/settings.svg",
        SettingsPage::Launcher => "icons/search.svg",
        SettingsPage::Ai => "icons/sparkles.svg",
        SettingsPage::Shortcuts => "icons/command.svg",
        SettingsPage::Keyboard => "icons/keyboard.svg",
        SettingsPage::Applications => "icons/app-grid.svg",
        SettingsPage::CloudSync => "icons/cloud.svg",
        SettingsPage::Advanced => "icons/shield.svg",
        SettingsPage::About => "icons/info.svg",
        SettingsPage::Browser => "icons/globe.svg",
        SettingsPage::Extensions => "icons/puzzle.svg",
    }
}

/// One 16 px nav glyph: accent when its page is selected, muted otherwise.
fn sidebar_icon(path: &'static str, selected: bool) -> gpui::Div {
    let palette = active_palette();
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(16.0))
        .child(
            svg()
                .path(path)
                .size(px(16.0))
                .text_color(gpui_color(if selected {
                    palette.accent
                } else {
                    palette.muted
                })),
        )
}

fn sidebar_section_header(label: &'static str, first: bool) -> impl IntoElement {
    let palette = active_palette();
    let layout = &Tokens::get().layout;
    div()
        .px(px(layout.spacing[1]))
        .pt(px(if first { 4.0 } else { 12.0 }))
        .pb(px(4.0))
        .text_size(px(11.0))
        .font_weight(FontWeight(600.0))
        .text_color(gpui_color(palette.muted))
        .child(label)
}

/// The rail list: one row per functional Settings page, tracked by
/// `state.sidebar_scroll` so Up/Down navigation scrolls to the bottom.
pub fn settings_sidebar(state: &SettingsState) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let model = state.model_snapshot();
    let tag_style = &tokens.type_.type_tag;
    let searching = !model.query.trim().is_empty();
    let hits = if searching {
        zug_config::search_entries(&model.query)
    } else {
        Vec::new()
    };
    let mut sidebar = div()
        .id("settings-sidebar")
        .track_scroll(&state.sidebar_scroll)
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .gap(px(Tokens::get().layout.spacing[0]))
        .px(px(layout.spacing[1]))
        .pb(px(layout.spacing[2]))
        .overflow_y_scroll();
    sidebar = sidebar.child(sidebar_section_header("Settings", true));
    for &page in VISIBLE_SETTINGS_PAGES {
        let selected = model.feature.is_none() && page == model.page;
        let count = hits.iter().filter(|entry| entry.page == page).count();
        let click_page = page;
        let click_state = state.clone();
        let mut item = div()
            .id(gpui::SharedString::from(format!(
                "settings-page-{}",
                page.id()
            )))
            .flex()
            .flex_row()
            .items_center()
            .flex_shrink_0()
            .gap(px(8.0))
            .h(px(32.0))
            .px(px(8.0))
            .rounded(px(tokens.radii.control))
            .border(px(hairline(tokens)))
            .border_color(gpui_color(if selected {
                palette.accent_border
            } else {
                palette.rail
            }))
            .child(sidebar_icon(page_icon_path(page), selected))
            .child(
                div()
                    .flex_1()
                    .text_size(px(13.0))
                    .font_weight(FontWeight(if selected { 600.0 } else { 400.0 }))
                    .text_color(gpui_color(if selected {
                        palette.accent
                    } else {
                        palette.ink
                    }))
                    .truncate()
                    .child(page.title().to_string()),
            );
        if selected {
            item = item.bg(gpui_color(palette.accent_soft));
        } else {
            item = item.hover(|style| style.bg(gpui_color(palette.surface)));
        }
        if searching && count > 0 {
            item = item.child(
                div()
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(px(tokens.radii.pill))
                    .bg(gpui_color(palette.tag_bg))
                    .text_size(px(tag_style.size))
                    .font_weight(FontWeight(500.0))
                    .text_color(gpui_color(palette.tag_text))
                    .child(count.to_string()),
            );
        }
        item = item.on_click(move |_, window, _| {
            click_state.select_page(click_page);
            window.refresh();
        });
        sidebar = sidebar.child(item);
    }
    sidebar
}

/// Small mono section header above a grouped card.
fn section_label(text: &str) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    div()
        .px(px(layout.spacing[1]))
        .pt(px(layout.spacing[2]))
        .pb(px(layout.spacing[0]))
        .font_family(mono_font(tokens))
        .text_size(px(tokens.type_.section_header.size))
        .font_weight(FontWeight(600.0))
        .text_color(gpui_color(palette.muted))
        .child(text.to_string())
}

/// Crisp sans page title: the same 22 px / 700 H1 on every Settings page
/// (`Tokens::SETTINGS_HEADING_SIZE`).
fn page_heading(title: &str) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    div().flex().flex_col().flex_shrink_0().child(
        div()
            .font_family(heading_font(tokens))
            .text_size(px(Tokens::SETTINGS_HEADING_SIZE))
            .font_weight(FontWeight(700.0))
            .text_color(gpui_color(palette.ink))
            .child(title.to_string()),
    )
}

/// The page header block: H1 plus an optional lead line. Every page starts
/// with it (followed by a 1 px rule), so card tops line up across siblings.
fn page_header(title: &str, lead: Option<&str>) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let mut block = div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap(px(layout.spacing[0]))
        .child(page_heading(title));
    if let Some(lead) = lead {
        block = block.child(
            div()
                .max_w(px(Tokens::SETTINGS_LEAD_MAX_WIDTH))
                .text_size(px(tokens.type_.row_subtitle.size))
                .font_weight(FontWeight(400.0))
                .text_color(gpui_color(palette.muted))
                .child(lead.to_string()),
        );
    }
    block
}

/// One crisp grouped card: `palette.card`, 8 px radius, 1 px border.
fn grouped_card() -> gpui::Div {
    let palette = active_palette();
    let tokens = Tokens::get();
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .rounded(px(tokens.radii.card))
        .border(px(hairline(tokens)))
        .border_color(gpui_color(palette.border))
        .bg(gpui_color(palette.card))
        .overflow_hidden()
}

/// Neutral card for a page that has no editable rows: a glyph, a sans
/// title and body copy, plus a real way out of the dead end.
fn notice_card(
    icon_path: &'static str,
    title: &str,
    body: &str,
    action: (&'static str, SettingsState, SettingsPage),
) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let (label, state, page) = action;
    let mut card = grouped_card()
        .p(px(layout.spacing[4]))
        .gap(px(layout.spacing[2]))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(px(32.0))
                .rounded(px(tokens.radii.control))
                .bg(gpui_color(palette.surface))
                .border(px(hairline(tokens)))
                .border_color(gpui_color(palette.border))
                .child(
                    svg()
                        .path(icon_path)
                        .size(px(16.0))
                        .text_color(gpui_color(palette.accent)),
                ),
        )
        .child(
            div()
                .font_family(heading_font(tokens))
                .text_size(px(17.0))
                .font_weight(FontWeight(600.0))
                .text_color(gpui_color(palette.ink))
                .child(title.to_string()),
        )
        .child(
            div()
                .text_size(px(tokens.type_.row_subtitle.size))
                .text_color(gpui_color(palette.muted))
                .child(body.to_string()),
        );
    card = card.child(
        div().flex().flex_row().justify_start().child(
            div()
                .id("settings-notice-back")
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .h(px(28.0))
                .px(px(layout.spacing[3]))
                .rounded(px(tokens.radii.control))
                .border(px(hairline(tokens)))
                .border_color(gpui_color(palette.border))
                .bg(gpui_color(palette.surface))
                .text_size(px(tokens.type_.row_subtitle.size))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(palette.ink))
                .hover(|style| style.bg(gpui_color(palette.row_hover)))
                .child(label)
                .on_click(move |_, window, _| {
                    state.select_page(page);
                    window.refresh();
                }),
        ),
    );
    card
}

/// One built-in command pack on the Extensions page: the embedded glyph,
/// the pack name and the honest one-line description of what it does.
struct BuiltinPack {
    icon: &'static str,
    name: &'static str,
    detail: &'static str,
}

/// The built-in packs that ship inside `zug.exe`. Every row here is real:
/// these are the source families the launcher already searches and runs, so
/// the page states what is active instead of pointing at a settings surface
/// that does not exist.
const BUILTIN_PACKS: &[BuiltinPack] = &[
    BuiltinPack {
        icon: "icons/app-grid.svg",
        name: "Applications",
        detail: "Launch every installed app, with frecency-ranked results",
    },
    BuiltinPack {
        icon: "icons/window-split.svg",
        name: "Window Management",
        detail: "Move, resize, snap and center the focused window",
    },
    BuiltinPack {
        icon: "icons/clipboard.svg",
        name: "Clipboard History",
        detail: "Search recent clips and paste them back",
    },
    BuiltinPack {
        icon: "icons/snippet.svg",
        name: "Snippets",
        detail: "Expand saved text with keywords and placeholders",
    },
    BuiltinPack {
        icon: "icons/emoji.svg",
        name: "Emoji & Symbols",
        detail: "Find and copy emoji, arrows and symbols",
    },
    BuiltinPack {
        icon: "icons/file.svg",
        name: "File Search",
        detail: "Search file names across your indexed drives",
    },
    BuiltinPack {
        icon: "icons/calculator.svg",
        name: "Calculator",
        detail: "Evaluate expressions and convert units inline",
    },
    BuiltinPack {
        icon: "icons/sparkles.svg",
        name: "Quick AI",
        detail: "Ask your own AI providers from the launcher",
    },
];

/// One built-in pack row: the embedded glyph, the pack name and the honest
/// one-line description of what it does.
fn builtin_pack_row(pack: &BuiltinPack) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .min_h(px(44.0))
        .px(px(row_padding()))
        .py(px(layout.spacing[1]))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(px(layout.row_icon))
                .rounded(px(tokens.radii.control))
                .bg(gpui_color(palette.surface))
                .child(
                    svg()
                        .path(pack.icon)
                        .size(px(14.0))
                        .text_color(gpui_color(palette.accent)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(Tokens::get().layout.spacing[0]))
                .overflow_hidden()
                .child(
                    div()
                        .text_size(px(tokens.type_.row_title.size))
                        .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                        .text_color(gpui_color(palette.ink))
                        .truncate()
                        .child(pack.name),
                )
                .child(
                    div()
                        .text_size(px(tokens.type_.row_subtitle.size))
                        .text_color(gpui_color(palette.muted))
                        .truncate()
                        .child(pack.detail),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .h(px(20.0))
                .px(px(layout.spacing[1]))
                .rounded(px(tokens.radii.control))
                .bg(gpui_color(palette.accent_soft))
                .border(px(hairline(tokens)))
                .border_color(gpui_color(palette.accent_border))
                .text_size(px(tokens.type_.type_tag.size))
                .font_weight(FontWeight(600.0))
                .text_color(gpui_color(palette.accent))
                .child("Built in"),
        )
}

/// One discovered extension: glyph, id, version + install tag, and how many
/// commands it contributes to root search.
fn extension_row(extension: &InstalledExtensionSummary) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let source = if extension.tag == FOLDER_TAG {
        "local folder".to_owned()
    } else if extension.tag == extension.version {
        "verified install".to_owned()
    } else {
        extension.tag.clone()
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .min_h(px(44.0))
        .px(px(row_padding()))
        .py(px(layout.spacing[1]))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(px(layout.row_icon))
                .rounded(px(tokens.radii.control))
                .bg(gpui_color(palette.surface))
                .child(
                    svg()
                        .path(page_icon_path(SettingsPage::Extensions))
                        .size(px(14.0))
                        .text_color(gpui_color(palette.accent)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(Tokens::get().layout.spacing[0]))
                .overflow_hidden()
                .child(
                    div()
                        .text_size(px(tokens.type_.row_title.size))
                        .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                        .text_color(gpui_color(palette.ink))
                        .truncate()
                        .child(extension.id.clone()),
                )
                .child(
                    div()
                        .text_size(px(tokens.type_.row_subtitle.size))
                        .text_color(gpui_color(palette.muted))
                        .truncate()
                        .child(format!("v{} \u{00B7} {source}", extension.version)),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .h(px(20.0))
                .px(px(layout.spacing[1]))
                .rounded(px(tokens.radii.control))
                .bg(gpui_color(palette.tag_bg))
                .text_size(px(tokens.type_.type_tag.size))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(palette.tag_text))
                .child(count_label(
                    extension.command_count(),
                    "command",
                    "commands",
                )),
        )
}

/// `Extensions` page: what is actually installed, then what ships inside Zug.
///
/// The installed card is read from [`ExtensionsSummary`] — the same discovery
/// root search ranks — so it lists real folders and Script Commands, or the
/// calm empty state when both folders are absent. The built-in packs below are
/// compiled into the binary and always active.
fn extensions_pane(
    pane: gpui::Stateful<gpui::Div>,
    summary: &ExtensionsSummary,
) -> gpui::Stateful<gpui::Div> {
    let palette = active_palette();
    let tokens = Tokens::get();
    let mut installed = grouped_card();
    let mut first = true;
    if summary.extensions.is_empty() {
        installed = card_push(
            installed,
            &mut first,
            info_kv_row("Extensions", "None installed", palette.muted),
        );
    } else {
        for extension in &summary.extensions {
            installed = card_push(installed, &mut first, extension_row(extension));
        }
    }
    let scripts = if summary.script_commands == 0 {
        "None installed".to_owned()
    } else {
        count_label(summary.script_commands, "script", "scripts")
    };
    installed = card_push(
        installed,
        &mut first,
        info_kv_row(
            "Script Commands",
            &scripts,
            if summary.script_commands == 0 {
                palette.muted
            } else {
                palette.ink
            },
        ),
    );
    if summary.warnings > 0 {
        installed = card_push(
            installed,
            &mut first,
            info_kv_row(
                "Skipped",
                &count_label(
                    summary.warnings,
                    "folder with a problem",
                    "folders with problems",
                ),
                palette.warning,
            ),
        );
    }
    let pane = pane
        .child(section_label(&format!(
            "Installed \u{00B7} {}",
            count_label(summary.extension_count(), "extension", "extensions")
        )))
        .child(installed)
        .child(
            div()
                .px(px(row_padding()))
                .text_size(px(tokens.type_.row_subtitle.size))
                .text_color(gpui_color(palette.muted))
                .child(summary.note()),
        );
    let mut packs = grouped_card();
    let mut first = true;
    for pack in BUILTIN_PACKS {
        packs = card_push(packs, &mut first, builtin_pack_row(pack));
    }
    pane.child(section_label(&format!(
        "Built in \u{00B7} {}",
        count_label(BUILTIN_PACKS.len(), "pack", "packs")
    )))
    .child(packs)
    .child(
        div()
            .px(px(row_padding()))
            .text_size(px(tokens.type_.row_subtitle.size))
            .text_color(gpui_color(palette.muted))
            .child(format!(
                "All {} packs ship inside Zug \u{2014} no installs, no background add-ons.",
                BUILTIN_PACKS.len()
            )),
    )
}

fn page_lead(page: SettingsPage) -> &'static str {
    match page {
        SettingsPage::General => "Startup, the global hotkey, and how Zug looks.",
        SettingsPage::Launcher => {
            "How Zug responds to your hotkey and which sources it searches."
        }
        SettingsPage::Ai => {
            "Sign in with ChatGPT, connect local Ollama, or paste an API key \u{2014} then pick which models to enable."
        }
        SettingsPage::Applications => "Quickly launch your installed applications.",
        SettingsPage::About => "Version, environment and diagnostics for this build.",
        SettingsPage::Shortcuts => "Global shortcuts and the chords Zug listens for.",
        SettingsPage::Keyboard => "Key bindings inside the Zug window.",
        SettingsPage::CloudSync => "Keep your Zug settings in step across machines.",
        SettingsPage::Advanced => "Low-level window and search knobs for power users.",
        SettingsPage::Browser => "How Zug hands links to your browser.",
        SettingsPage::Extensions => {
            "The packs that ship inside Zug, plus any extensions you have installed."
        }
    }
}

/// The pane: one scrolling column that always starts with the page H1.
///
/// The bottom inset (`Tokens::SETTINGS_PANE_BOTTOM_INSET`) is what keeps the footer from
/// slicing the last card, row or section heading.
pub fn settings_pane(state: &SettingsState) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let model = state.model_snapshot();
    let visible = model.visible_entries();
    let searching = !model.query.trim().is_empty();
    let mut pane = div()
        .id("settings-pane")
        .track_scroll(&state.pane_scroll)
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .gap(px(layout.spacing[2]))
        .px(px(Tokens::SETTINGS_PANE_PADDING_X))
        .pt(px(layout.spacing[0]))
        .pb(px(Tokens::SETTINGS_PANE_BOTTOM_INSET))
        .overflow_y_scroll();
    if searching {
        let lead = format!("\u{201C}{}\u{201D}", model.query.trim());
        pane = pane
            .child(page_header("Search Results", Some(lead.as_str())))
            .child(crate::ui_root::divider());
        if visible.is_empty() {
            return pane.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .py(px(24.0))
                    .child(crate::ui_root::empty_state(&format!(
                        "No settings match {:?}",
                        model.query
                    ))),
            );
        }
        let mut card = grouped_card();
        let mut first = true;
        let mut current_page: Option<SettingsPage> = None;
        for (index, entry) in visible.iter().enumerate() {
            if current_page != Some(entry.page) {
                card = card_push(
                    card,
                    &mut first,
                    div()
                        .px(px(row_padding()))
                        .pt(px(layout.spacing[1]))
                        .pb(px(layout.spacing[0]))
                        .font_family(mono_font(tokens))
                        .text_size(px(tokens.type_.section_header.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(palette.muted))
                        .child(entry.page.title().to_string()),
                );
                current_page = Some(entry.page);
            }
            card = card_push(card, &mut first, setting_row(entry, &model, state, index));
        }
        return pane.child(card);
    }
    if let Some(feature) = model.feature {
        pane = pane
            .child(page_header(feature.title(), Some(feature.subtitle())))
            .child(crate::ui_root::divider());
        let mut card = grouped_card();
        let mut first = true;
        card = card_push(
            card,
            &mut first,
            info_kv_row("Status", "Enabled", palette.success),
        );
        card = card_push(
            card,
            &mut first,
            info_kv_row(
                "How to use",
                "Search by name from Root Search (Alt+Space)",
                palette.muted,
            ),
        );
        return pane.child(card);
    }
    match model.page {
        SettingsPage::General => general_pane(state, &model, pane),
        SettingsPage::Launcher => launcher_pane(state, &model, pane),
        SettingsPage::Applications => applications_pane(state, &model, pane),
        SettingsPage::CloudSync => cloud_sync_pane(state, &model, pane),
        SettingsPage::Ai => ai_pane(state, &model, pane),
        SettingsPage::Extensions => {
            let pane = pane
                .child(page_header(
                    SettingsPage::Extensions.title(),
                    Some(page_lead(SettingsPage::Extensions)),
                ))
                .child(crate::ui_root::divider());
            extensions_pane(pane, &state.extensions_summary())
        }
        SettingsPage::About => about_pane(state, pane),
        page => {
            let pane = pane
                .child(page_header(page.title(), Some(page_lead(page))))
                .child(crate::ui_root::divider());
            if !VISIBLE_SETTINGS_PAGES.contains(&page) {
                // Browser stays deep-linkable from search but has no rail row;
                // never leave the user on a blank page with nothing to do.
                return pane.child(notice_card(
                    page_icon_path(page),
                    "Opens in your default browser",
                    page_info(page).unwrap_or("This page has no settings of its own yet."),
                    ("Back to General", state.clone(), SettingsPage::General),
                ));
            }
            if visible.is_empty() {
                return pane.child(notice_card(
                    page_icon_path(page),
                    "Nothing to change here yet",
                    "This page has no editable settings yet. Search from the rail or pick another page.",
                    ("Back to General", state.clone(), SettingsPage::General),
                ));
            }
            let mut card = grouped_card();
            let mut first = true;
            for (index, entry) in visible.iter().enumerate() {
                card = card_push(card, &mut first, setting_row(entry, &model, state, index));
            }
            pane.child(card)
        }
    }
}

/// Standard two-line row: title + description left, one control right.
///
/// Every row uses this, so descriptions never wrap into the control and
/// every right edge (toggles, pills, dropdowns, Reset) lands on one column.
fn row_shell(title: &str, description: &str, control: impl IntoElement) -> impl IntoElement {
    row_shell_focused(title, description, control, false)
}

/// [`row_shell`] with the keyboard-focus wash the pane paints on the row
/// `Tab` / `Up` / `Down` moved onto (the same soft accent pill a selected
/// launcher row uses, so the two surfaces read as one design).
fn row_shell_focused(
    title: &str,
    description: &str,
    control: impl IntoElement,
    focused: bool,
) -> gpui::Div {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .min_h(px(48.0))
        .px(px(row_padding()))
        .py(px(layout.spacing[0]));
    if focused {
        row = row.bg(gpui_color(palette.accent_soft));
    }
    row.child(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(Tokens::get().layout.spacing[0]))
            .overflow_hidden()
            .child(
                div()
                    .text_size(px(tokens.type_.row_title.size))
                    .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                    .text_color(gpui_color(palette.ink))
                    .truncate()
                    .child(title.to_string()),
            )
            .child(
                div()
                    .text_size(px(tokens.type_.row_subtitle.size))
                    .font_weight(FontWeight(400.0))
                    .text_color(gpui_color(palette.muted))
                    .truncate()
                    .child(description.to_string()),
            ),
    )
    .child(control)
}

/// Appearance picker: Zug Crisp Ice (light) / Zug Midnight Blue (dark).
/// Clicking a side switches the process-wide theme immediately — every view
/// repaints from [`active_palette`] — and persists the choice in
/// `config.toml`.
fn appearance_row(state: &SettingsState, focused: bool) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let current = state.appearance();
    let mut picker = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(layout.spacing[0]))
        .p(px(Tokens::SETTINGS_TOGGLE_INSET))
        .rounded(px(tokens.radii.control))
        .border(px(hairline(tokens)))
        .border_color(gpui_color(palette.border))
        .bg(gpui_color(palette.surface));
    for (mode, label, id) in [
        (ThemeMode::Light, LIGHT_THEME_LABEL, "appearance-crisp-ice"),
        (
            ThemeMode::Dark,
            DARK_THEME_LABEL,
            "appearance-midnight-blue",
        ),
    ] {
        let selected = current == mode;
        let click_state = state.clone();
        let mut option = div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .h(px(24.0))
            .px(px(layout.spacing[2]))
            .rounded(px(tokens.radii.control))
            .text_size(px(tokens.type_.type_tag.size))
            .font_weight(FontWeight(if selected { 600.0 } else { 400.0 }))
            .text_color(gpui_color(if selected {
                palette.accent
            } else {
                palette.muted
            }))
            .child(label);
        option = if selected {
            option
                .bg(gpui_color(palette.accent_soft))
                .border(px(hairline(tokens)))
                .border_color(gpui_color(palette.accent_border))
        } else {
            option
                .bg(gpui_color(palette.card))
                .border(px(hairline(tokens)))
                .border_color(gpui_color(palette.border))
                .hover(|style| style.bg(gpui_color(palette.row_hover)))
        };
        option = option.on_click(move |_, window, _| {
            click_state.set_appearance(mode);
            window.refresh();
        });
        picker = picker.child(option);
    }
    row_shell_focused(
        "Appearance",
        "Zug Crisp Ice for daylight, Zug Midnight Blue after dark",
        picker,
        focused,
    )
}

/// General page: startup, hotkey and shell rows, then the `Appearance`
/// section (live palette picker + interface size).
fn general_pane(
    state: &SettingsState,
    model: &SettingsModel,
    pane: gpui::Stateful<gpui::Div>,
) -> gpui::Stateful<gpui::Div> {
    let mut next = 0_usize;
    // The rows this pane renders by hand (hotkey, appearance, interface size)
    // still own a `visible_entries()` slot, so they paint the focus wash from
    // the focused entry id instead of a hand-counted index (F7).
    let focused_entry = state.focused_entry_id();
    let mut pane = pane
        .child(page_header(
            "General",
            Some(page_lead(SettingsPage::General)),
        ))
        .child(crate::ui_root::divider());
    let mut card = grouped_card();
    let mut first = true;
    card = card_push(card, &mut first, autostart_row(state));
    if let Some(entry) = entry_by_id("show-in-system-tray") {
        next += 1;
        card = card_push(card, &mut first, setting_row(entry, model, state, next));
    }
    if let Some(entry) = entry_by_id("auto-show-taskbar") {
        next += 1;
        card = card_push(card, &mut first, setting_row(entry, model, state, next));
    }
    card = card_push(
        card,
        &mut first,
        hotkey_row(model, focused_entry == Some("hotkey")),
    );
    if let Some(entry) = entry_by_id("replace-start-menu") {
        next += 1;
        card = card_push(card, &mut first, setting_row(entry, model, state, next));
    }
    pane = pane.child(card);
    pane = pane.child(section_label("Appearance"));
    let mut appearance = grouped_card();
    let mut first = true;
    let appearance_focused = matches!(focused_entry, Some("theme" | "dark-theme" | "light-theme"));
    appearance = card_push(
        appearance,
        &mut first,
        appearance_row(state, appearance_focused),
    );
    if let Some(entry) = entry_by_id("follow-system-appearance") {
        next += 1;
        appearance = card_push(
            appearance,
            &mut first,
            setting_row(entry, model, state, next),
        );
    }
    appearance = card_push(
        appearance,
        &mut first,
        interface_size_row(state, model, focused_entry == Some("interface-size")),
    );
    pane = pane.child(appearance);
    let shown = [
        "show-in-system-tray",
        "auto-show-taskbar",
        "replace-start-menu",
        "hotkey",
        "follow-system-appearance",
        "dark-theme",
        "light-theme",
        "interface-size",
    ];
    let remaining: Vec<_> = entries_for_page(SettingsPage::General)
        .into_iter()
        .filter(|entry| !shown.contains(&entry.id))
        .collect();
    if !remaining.is_empty() {
        let mut rest = grouped_card();
        let mut first = true;
        for entry in remaining {
            next += 1;
            rest = card_push(rest, &mut first, setting_row(entry, model, state, next));
        }
        pane = pane.child(rest);
    }
    pane
}

/// Launcher page: core Launcher rows, `Customize Search`, then fallbacks.
fn launcher_pane(
    state: &SettingsState,
    model: &SettingsModel,
    pane: gpui::Stateful<gpui::Div>,
) -> gpui::Stateful<gpui::Div> {
    let mut next = 0_usize;
    let pane = pane
        .child(page_header(
            "Launcher",
            Some(page_lead(SettingsPage::Launcher)),
        ))
        .child(crate::ui_root::divider());
    let mut card = grouped_card();
    let mut first = true;
    if let Some(entry) = entry_by_id("show-on-screen") {
        next += 1;
        card = card_push(card, &mut first, setting_row(entry, model, state, next));
    }
    if let Some(entry) = entry_by_id("pop-to-root") {
        next += 1;
        card = card_push(card, &mut first, setting_row(entry, model, state, next));
    }
    if let Some(entry) = entry_by_id("root-search-sensitivity") {
        next += 1;
        card = card_push(card, &mut first, setting_row(entry, model, state, next));
    }
    card = card_push(card, &mut first, search_history_row(state));
    let mut pane = pane.child(card);
    pane = pane.child(section_label("Customize Search"));
    let mut customize = grouped_card();
    let mut first = true;
    if let Some(entry) = entry_by_id("include-files-in-root") {
        next += 1;
        customize = card_push(
            customize,
            &mut first,
            setting_row(entry, model, state, next),
        );
    }
    if let Some(entry) = entry_by_id("include-file-content-in-root") {
        next += 1;
        customize = card_push(
            customize,
            &mut first,
            setting_row(entry, model, state, next),
        );
    }
    pane = pane.child(customize);
    pane = pane.child(section_label("Fallback Commands"));
    let palette = active_palette();
    let tokens = Tokens::get();
    let mut fallback = grouped_card();
    let mut first = true;
    for command in &model.config.fallback_commands {
        let title = command.clone();
        fallback = card_push(
            fallback,
            &mut first,
            div()
                .flex()
                .flex_row()
                .items_center()
                .h(px(tokens.layout.row_height))
                .px(px(row_padding()))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(tokens.type_.row_title.size))
                        .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                        .text_color(gpui_color(palette.ink))
                        .truncate()
                        .child(title),
                ),
        );
    }
    fallback = card_push(fallback, &mut first, fallback_add_row());
    pane = pane.child(fallback);
    let shown = [
        "show-on-screen",
        "pop-to-root",
        "root-search-sensitivity",
        "include-files-in-root",
        "include-file-content-in-root",
        "fallback-commands",
    ];
    let remaining: Vec<_> = entries_for_page(SettingsPage::Launcher)
        .into_iter()
        .filter(|entry| !shown.contains(&entry.id))
        .collect();
    if !remaining.is_empty() {
        let mut rest = grouped_card();
        let mut first = true;
        for entry in remaining {
            next += 1;
            rest = card_push(rest, &mut first, setting_row(entry, model, state, next));
        }
        pane = pane.child(rest);
    }
    pane
}

/// Applications page: Auto Quit + Hotkey Action, then Search Scopes.
fn applications_pane(
    state: &SettingsState,
    model: &SettingsModel,
    pane: gpui::Stateful<gpui::Div>,
) -> gpui::Stateful<gpui::Div> {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let mut pane = pane
        .child(page_header(
            "Applications",
            Some(page_lead(SettingsPage::Applications)),
        ))
        .child(crate::ui_root::divider());
    let mut next = 0_usize;
    let mut card = grouped_card();
    let mut first = true;
    if let Some(entry) = entry_by_id("auto-quit") {
        next += 1;
        card = card_push(card, &mut first, setting_row(entry, model, state, next));
    }
    if let Some(entry) = entry_by_id("app-hotkey-action") {
        next += 1;
        card = card_push(card, &mut first, setting_row(entry, model, state, next));
    }
    pane = pane.child(card);
    let mut scopes = grouped_card();
    let mut first = true;
    let header = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(layout.spacing[2]))
        .px(px(row_padding()))
        .py(px(layout.spacing[1]))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(Tokens::get().layout.spacing[0]))
                .child(
                    div()
                        .text_size(px(tokens.type_.row_title.size))
                        .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                        .text_color(gpui_color(palette.ink))
                        .child("Search Scopes"),
                )
                .child(
                    div()
                        .text_size(px(tokens.type_.row_subtitle.size))
                        .text_color(gpui_color(palette.muted))
                        .child("Pick additional directories to include when searching for Applications"),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(px(24.0))
                .rounded(px(tokens.radii.control))
                .border(px(hairline(tokens)))
                .border_color(gpui_color(palette.border))
                .bg(gpui_color(palette.surface))
                .text_size(px(tokens.type_.row_subtitle.size))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(palette.ink))
                .child("+"),
        );
    scopes = card_push(scopes, &mut first, header);
    for scope in &model.config.app_search_scopes {
        let path = scope.clone();
        scopes = card_push(
            scopes,
            &mut first,
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[2]))
                .min_h(px(44.0))
                .px(px(row_padding()))
                .py(px(layout.spacing[1]))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .size(px(layout.row_icon))
                        .rounded(px(tokens.radii.control))
                        .bg(gpui_color(palette.surface))
                        .child(
                            svg()
                                .path("icons/folder.svg")
                                .size(px(14.0))
                                .text_color(gpui_color(palette.muted)),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .font_family(mono_font(tokens))
                        .text_size(px(tokens.type_.row_subtitle.size))
                        .text_color(gpui_color(palette.ink))
                        .truncate()
                        .child(path),
                ),
        );
    }
    pane.child(scopes)
}

/// Clean key-value row for info/status cards (AI providers, About).
fn info_kv_row(label: &str, value: &str, value_color: Rgba) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(layout.spacing[2]))
        .min_h(px(30.0))
        .px(px(row_padding()))
        .py(px(Tokens::get().layout.spacing[0]))
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(tokens.type_.row_subtitle.size))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(palette.ink))
                .child(label.to_owned()),
        )
        .child(
            div()
                .text_size(px(tokens.type_.row_subtitle.size))
                .font_weight(FontWeight(400.0))
                .text_color(gpui_color(value_color))
                .truncate()
                .child(value.to_owned()),
        )
}

/// AI (BYOK) page: Quick AI controls plus live provider connection status.
/**
 * Cloud Sync page (DATA-02): the honest status of the sync engine, a real
 * `Sync now` button wired to [`crate::desktop_exec::trigger_cloud_sync`],
 * and the two settings that drive it.
 *
 * The old copy promised a sync that no control ever started. This page
 * states exactly what a pass does (`sync_dirs` copies the config files into
 * the folder, conflicts are backed up, credentials never leave Windows
 * Credential Manager) and reports the engine's own toast in the footer, so
 * "off" and "no folder" are visible instead of a dead end.
 */
fn cloud_sync_pane(
    state: &SettingsState,
    model: &SettingsModel,
    pane: gpui::Stateful<gpui::Div>,
) -> gpui::Stateful<gpui::Div> {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let on = model.config.cloud_sync_enabled;
    let folder = model.config.sync_folder.trim().to_owned();
    let config_dir = state
        .config_path()
        .parent()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "Not available".to_owned());
    let mut pane = pane
        .child(page_header(
            SettingsPage::CloudSync.title(),
            Some(page_lead(SettingsPage::CloudSync)),
        ))
        .child(crate::ui_root::divider());

    let click_state = state.clone();
    let sync_button = div()
        .id("settings-sync-now")
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .h(px(24.0))
        .px(px(layout.spacing[2]))
        .rounded(px(tokens.radii.control))
        .border(px(hairline(tokens)))
        .border_color(gpui_color(if on {
            palette.accent_border
        } else {
            palette.border
        }))
        .bg(gpui_color(if on {
            palette.accent_soft
        } else {
            palette.surface
        }))
        .text_size(px(tokens.type_.type_tag.size))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(if on { palette.accent } else { palette.muted }))
        .hover(|style| style.bg(gpui_color(palette.row_hover)))
        .child("Sync now")
        .on_click(move |_, window, _| {
            let _ = click_state.sync_now();
            window.refresh();
        });

    let mut card = grouped_card();
    let mut first = true;
    card = card_push(
        card,
        &mut first,
        row_shell(
            "Sync now",
            "Copy the config files into the sync folder right now",
            sync_button,
        ),
    );
    card = card_push(
        card,
        &mut first,
        info_kv_row(
            "Status",
            if on {
                if folder.is_empty() {
                    "On, but no sync folder is set"
                } else {
                    "Ready"
                }
            } else {
                "Off"
            },
            if on { palette.success } else { palette.muted },
        ),
    );
    card = card_push(
        card,
        &mut first,
        info_kv_row(
            "Folder",
            if folder.is_empty() {
                "Not set"
            } else {
                folder.as_str()
            },
            if folder.is_empty() {
                palette.muted
            } else {
                palette.ink
            },
        ),
    );
    card = card_push(
        card,
        &mut first,
        info_kv_row("Local config", &config_dir, palette.muted),
    );
    pane = pane.child(card);
    pane = pane
        .child(
            div()
                .px(px(row_padding()))
                .text_size(px(tokens.type_.row_subtitle.size))
                .text_color(gpui_color(palette.muted))
                .child(
                    "A pass copies the config files into the folder; files already \
                     there are backed up before they are replaced. API keys live in \
                     Windows Credential Manager and are never synced."
                        .to_owned(),
                ),
        )
        .child(section_label("Sync settings"));
    let mut settings_card = grouped_card();
    let mut first = true;
    for (index, entry) in entries_for_page(SettingsPage::CloudSync)
        .into_iter()
        .enumerate()
    {
        settings_card = card_push(
            settings_card,
            &mut first,
            setting_row(entry, model, state, index),
        );
    }
    pane.child(settings_card)
}

fn ai_pane(
    state: &SettingsState,
    model: &SettingsModel,
    pane: gpui::Stateful<gpui::Div>,
) -> gpui::Stateful<gpui::Div> {
    let mut pane = pane
        .child(page_header(
            "AI (Bring Your Own Key)",
            Some(page_lead(SettingsPage::Ai)),
        ))
        .child(crate::ui_root::divider());
    let mut card = grouped_card();
    let mut first = true;
    for (index, entry) in entries_for_page(SettingsPage::Ai).into_iter().enumerate() {
        card = card_push(card, &mut first, setting_row(entry, model, state, index));
    }
    pane = pane.child(card);
    pane = pane.child(section_label("Quick AI & Providers"));
    pane.child(crate::ai_settings::render_ai_providers_section(&state.ai))
}

/// About page: the build identity sits in the H1 lead, then the readable
/// Diagnostics card.
fn about_pane(
    _state: &SettingsState,
    pane: gpui::Stateful<gpui::Div>,
) -> gpui::Stateful<gpui::Div> {
    let lead = format!(
        "Zug Launcher v{} \u{00B7} native Windows 11 launcher",
        env!("CARGO_PKG_VERSION")
    );
    let pane = pane
        .child(page_header("About", Some(lead.as_str())))
        .child(crate::ui_root::divider());
    let mut diag = grouped_card();
    diag = diag.child(
        div()
            .px(px(row_padding()))
            .pt(px(Tokens::get().layout.spacing[2]))
            .pb(px(Tokens::get().layout.spacing[1]))
            .font_family(mono_font(Tokens::get()))
            .text_size(px(Tokens::get().type_.section_header.size))
            .font_weight(FontWeight(600.0))
            .text_color(gpui_color(active_palette().muted))
            .child("Diagnostics"),
    );
    let mut first = false;
    for (label, value, color) in diagnostics_rows() {
        diag = card_push(diag, &mut first, info_kv_row(label, &value, color));
    }
    pane.child(diag)
}

/// `1024`-based byte count rendered for humans (`96.6 MB`, `512 KB`).
fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let value = bytes as f64;
    if value >= GB {
        format!("{:.1} GB", value / GB)
    } else if value >= MB {
        format!("{:.1} MB", value / MB)
    } else if value >= KB {
        format!("{:.0} KB", value / KB)
    } else {
        format!("{bytes} bytes")
    }
}

/// Diagnostics for About, in plain English.
///
/// Built from the diagnostics primitives instead of the raw
/// `about_lines()` strings, so the page never shows `SuppressedInLab`,
/// `false allowed` or a nine-digit byte count.
fn diagnostics_rows() -> Vec<(&'static str, String, Rgba)> {
    let palette = active_palette();
    let health = crate::diagnostics::hook_health();
    let stats = crate::diagnostics::index_stats();
    let mut rows = Vec::new();

    let state_label = |allowed: bool| -> String {
        if health.lab_mode {
            "Paused in lab".to_owned()
        } else if allowed {
            "Active".to_owned()
        } else {
            "Blocked".to_owned()
        }
    };
    let hotkeys = state_label(health.hotkeys_allowed);
    let hooks = state_label(health.keyboard_hooks_allowed);
    let (input_state, input_color) = if hotkeys == hooks {
        (
            hotkeys,
            if health.lab_mode {
                palette.muted
            } else {
                palette.success
            },
        )
    } else {
        (
            format!("Hotkey {hotkeys} \u{00B7} hooks {hooks}"),
            palette.muted,
        )
    };
    rows.push(("Hotkey & hooks", input_state, input_color));

    let start_menu = if health.start_menu_hook.contains("SuppressedInLab") {
        "Disabled in lab".to_owned()
    } else {
        health.start_menu_hook.clone()
    };
    rows.push(("Start Menu hook", start_menu, palette.muted));

    let environment = match (health.lab_mode, health.dry_run) {
        (true, _) => "Lab mode \u{00B7} all side effects are dry runs",
        (false, true) => "Dry run \u{00B7} side effects are logged only",
        (false, false) => "Live",
    };
    rows.push(("Environment", environment.to_owned(), palette.muted));

    rows.push((
        "Catalog",
        format!(
            "{} items \u{00B7} {} favourites \u{00B7} {} rows shown",
            stats.catalog_items, stats.favorites, stats.display_rows
        ),
        palette.muted,
    ));

    let memory = match crate::diagnostics::process_memory_bytes() {
        Some(memory) => format!(
            "{} working set \u{00B7} {} private",
            format_bytes(memory.working_set_bytes),
            format_bytes(memory.private_bytes)
        ),
        None => "Unavailable".to_owned(),
    };
    rows.push(("Memory", memory, palette.muted));

    rows.push((
        "Log tail",
        format!(
            "{} of {} lines kept",
            crate::diagnostics::diagnostic_tail(usize::MAX).len(),
            crate::diagnostics::LOG_TAIL_CAPACITY
        ),
        palette.muted,
    ));
    rows.push((
        "Debug report",
        format!(
            "{} when copied",
            format_bytes(crate::diagnostics::copy_debug_report().len() as u64)
        ),
        palette.muted,
    ));
    rows
}

/// Zug hotkey row (General): a clean `[Alt] [Space]` keycap display.
///
/// `focused` comes from [`SettingsState::focused_entry_id`] (F7): this row is
/// not rendered by [`setting_row`], but `Tab` can still land on its entry, so it
/// has to paint the focus wash for `Enter` and the highlight to agree.
fn hotkey_row(model: &SettingsModel, focused: bool) -> impl IntoElement {
    row_shell_focused(
        "Zug Hotkey",
        "Global shortcut to open and close Zug",
        crate::ui_root::kbd_combo(&model.config.hotkey),
        focused,
    )
}

/// Interface-size row (Appearance): `Aa` segmented control for
/// small / medium / large. The presets map to 80 / 100 / 130 percent
/// of `interface_scale_pct`, so the saved percent and the segmented
/// control are the same binding.
fn interface_size_row(
    state: &SettingsState,
    model: &SettingsModel,
    focused: bool,
) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let pct = model.config.interface_scale_pct;
    let presets = [(80_u32, "Small"), (100, "Medium"), (130, "Large")];
    let mut segmented = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(layout.spacing[0]));
    for (value, label) in presets {
        let selected = match value {
            80 => pct < 90,
            100 => (90..=115).contains(&pct),
            _ => pct > 115,
        };
        let click_state = state.clone();
        let size = match value {
            80 => 11.0,
            100 => 14.0,
            _ => 17.0,
        };
        let mut option = div()
            .id(("interface-scale", value))
            .flex()
            .items_center()
            .justify_center()
            .w(px(32.0))
            .h(px(24.0))
            .rounded(px(tokens.radii.control))
            .border(px(hairline(tokens)))
            .border_color(gpui_color(if selected {
                palette.accent_border
            } else {
                palette.border
            }))
            .text_size(px(size))
            .text_color(gpui_color(if selected {
                palette.accent
            } else {
                palette.ink
            }))
            .child("Aa")
            .on_click(move |_, window, _| {
                let _ = click_state.apply("interface-size", SettingValue::Percent(value));
                window.refresh();
            });
        option = if selected {
            option.bg(gpui_color(palette.accent_soft))
        } else {
            option.bg(gpui_color(palette.surface))
        };
        let _ = label;
        segmented = segmented.child(option);
    }
    row_shell_focused(
        "Interface Size",
        "Adjust the size of the Zug interface",
        segmented,
        focused,
    )
}

/// Search-history row (Launcher): a `Reset` button on the shared control edge.
fn search_history_row(state: &SettingsState) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let click_state = state.clone();
    let button = div()
        .id("search-history-reset")
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .h(px(24.0))
        .px(px(tokens.layout.spacing[2]))
        .rounded(px(tokens.radii.control))
        .border(px(hairline(tokens)))
        .border_color(gpui_color(palette.border))
        .bg(gpui_color(palette.surface))
        .text_size(px(tokens.type_.type_tag.size))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(palette.ink))
        .hover(|style| style.bg(gpui_color(palette.row_hover)))
        .child("Reset")
        .on_click(move |_, window, _| {
            let _ = click_state.reset_search_history();
            window.refresh();
        });
    row_shell(
        "Search History",
        "Clear the recent searches restored with the up arrow in Root Search",
        button,
    )
}

/// `+ Add Fallback Command` card row (Launcher Fallback Commands).
fn fallback_add_row() -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.row_height))
        .px(px(row_padding()))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(px(layout.row_icon))
                .rounded(px(tokens.radii.control))
                .bg(gpui_color(palette.surface))
                .child(
                    svg()
                        .path("icons/command.svg")
                        .size(px(14.0))
                        .text_color(gpui_color(palette.muted)),
                ),
        )
        .child(
            div()
                .flex_1()
                .text_size(px(tokens.type_.row_title.size))
                .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                .text_color(gpui_color(palette.muted))
                .truncate()
                .child("+ Add Fallback Command"),
        )
}

/// Appends `row` to the grouped card, inserting a 1 px divider
/// ([`crate::ui_root::divider`]) before every row but the first.
fn card_push(card: gpui::Div, first: &mut bool, row: impl IntoElement) -> gpui::Div {
    let card = if *first {
        *first = false;
        card
    } else {
        card.child(crate::ui_root::divider())
    };
    card.child(row)
}

/// The Windows registration that is actually in effect right now.
///
/// [`crate::autostart::AutostartController::set_mode`] only reports whether its
/// registry / task-scheduler calls returned. Reading the state back through
/// the same two queries [`SettingsState::new`] starts with is what makes a
/// refused or half-applied switch visible: the scheduled task wins over the
/// per-user Run entry, exactly like the initial probe. Errors carry the read
/// that failed so the footer can say which half is unknown.
fn probe_autostart_mode() -> Result<crate::autostart::AutostartMode, String> {
    use crate::autostart::AutostartMode;
    let highest = zug_platform::autostart::highest_task_enabled()
        .map_err(|err| format!("Could not read the Zug scheduled task: {err}"))?;
    if highest {
        return Ok(AutostartMode::HighestPrivilegesTask);
    }
    let run = zug_platform::autostart::run_entry_enabled()
        .map_err(|err| format!("Could not read the Zug startup entry: {err}"))?;
    Ok(if run {
        AutostartMode::CurrentUserRun
    } else {
        AutostartMode::Disabled
    })
}

/// How a mode reads in a footer notice or an error message.
fn autostart_label(mode: crate::autostart::AutostartMode) -> &'static str {
    use crate::autostart::AutostartMode;
    match mode {
        AutostartMode::Disabled => "off",
        AutostartMode::CurrentUserRun => "on (current user)",
        AutostartMode::HighestPrivilegesTask => "on (highest privileges)",
    }
}

/// Cycles the Windows registration for `Open at Login`.
///
/// The mode is a real toggle (the same switch every other boolean uses):
/// on registers the current-user Run entry, off removes it. A
/// highest-privileges task stays reachable through the footer when it is
/// already installed, but the switch never silently escalates.
///
/// The mode lives in the row subtitle, not in the TOML key name. After a
/// click the subtitle shows the *probed* Windows state, and a failed change
/// replaces it with the reason, so the control can never claim a registration
/// the OS refused.
fn autostart_row(state: &SettingsState) -> impl IntoElement {
    use crate::autostart::AutostartMode;
    let palette = active_palette();
    let mode = state.autostart_mode();
    let enabled = mode != AutostartMode::Disabled;
    let next = if enabled {
        AutostartMode::Disabled
    } else {
        AutostartMode::CurrentUserRun
    };
    let detail = match state.autostart_error() {
        Some(err) => err,
        None => match mode {
            AutostartMode::Disabled => {
                "Start Zug automatically when you sign in to Windows".to_owned()
            }
            AutostartMode::CurrentUserRun => {
                "On \u{00B7} starts with Windows for this user".to_owned()
            }
            AutostartMode::HighestPrivilegesTask => {
                "On \u{00B7} scheduled task with highest privileges".to_owned()
            }
        },
    };
    let click_state = state.clone();
    let toggle = toggle_control("autostart-toggle", enabled, move |window| {
        // `set_autostart_mode` re-probes the real Windows state and records the
        // reason on failure, so the refresh below paints the truth (the switch
        // snaps back) and the subtitle/footer carry the message.
        click_state.set_autostart_mode(next).unwrap_or_else(|err| {
            eprintln!("zug: open at login: {err}");
        });
        window.refresh();
    });
    let _ = palette;
    row_shell("Open at Login", &detail, toggle)
}

/// One-line help for pages that belong to another surface.
fn page_info(page: SettingsPage) -> Option<&'static str> {
    match page {
        SettingsPage::Browser => Some(
            "Browser behaviour is managed by the system. Zug only opens links in your default browser.",
        ),
        SettingsPage::Extensions => Some(
            "Built-in packs are compiled into Zug; installed extensions and Script Commands are read from your config folder.",
        ),
        _ => None,
    }
}

/// The next value a click on `entry` — or `Enter` while the row is focused —
/// produces.
///
/// This is the *one* stepping rule (F8): booleans flip, percent / pixel /
/// second rows walk their ladder, and a text/list row steps only when it has a
/// known choice cycle ([`next_choice_value`]). `None` means the row has no
/// click action at all (a free-text value), so its pill renders as a value
/// display instead of a dead button. [`SettingsState::activate_focused`] and
/// [`setting_row`] both call it, which is what keeps `Enter` and the mouse from
/// disagreeing about what a row does.
fn next_step_value(
    entry: &zug_config::SettingEntry,
    model: &SettingsModel,
) -> Option<SettingValue> {
    let current = model.value_text(entry);
    Some(match entry.key.kind() {
        SettingKind::Bool => SettingValue::Bool(current != "On"),
        SettingKind::Percent => {
            let pct = match entry.key.read(&model.config) {
                SettingValue::Percent(pct) => pct,
                _ => 100,
            };
            SettingValue::Percent(if pct >= 130 {
                50
            } else {
                pct.saturating_add(10)
            })
        }
        SettingKind::Pixels => {
            let gap = match entry.key.read(&model.config) {
                SettingValue::Pixels(gap) => gap,
                _ => 0,
            };
            SettingValue::Pixels(if gap >= 64 { 0 } else { gap.saturating_add(4) })
        }
        SettingKind::Seconds => {
            let secs = match entry.key.read(&model.config) {
                SettingValue::Seconds(secs) => secs,
                _ => 0,
            };
            SettingValue::Seconds(match secs {
                0 => 60,
                60 => 300,
                300 => u32::MAX,
                _ => 0,
            })
        }
        SettingKind::Text | SettingKind::List => next_choice_value(entry.id, &current)?,
    })
}

/// Next choice value when clicking a cycleable Settings dropdown pill.
fn next_choice_value(entry_id: &str, current: &str) -> Option<SettingValue> {
    let cycle_text = |choices: &[&str]| {
        let pos = choices
            .iter()
            .position(|c| c.eq_ignore_ascii_case(current))
            .unwrap_or(0);
        SettingValue::Text(choices[(pos + 1) % choices.len()].to_owned())
    };
    match entry_id {
        // The Appearance picker in General owns these two; the row pills stay
        // honest when a deep link opens them from search.
        "dark-theme" => Some(cycle_text(&[DARK_THEME_LABEL])),
        "light-theme" => Some(cycle_text(&[LIGHT_THEME_LABEL])),
        "show-on-screen" => Some(cycle_text(&["Cursor", "Primary", "Active"])),
        "root-search-sensitivity" => Some(cycle_text(&["Low", "Medium", "High"])),
        "app-hotkey-action" => Some(cycle_text(&["Toggle Visibility", "Focus Window"])),
        "pop-to-root" => {
            let next_secs = match current {
                "Immediately" => 60,
                "After 60 seconds" => 300,
                "After 300 seconds" => u32::MAX,
                _ => 0,
            };
            Some(SettingValue::Seconds(next_secs))
        }
        _ => None,
    }
}

/// One setting row: title + help on the left, the bound control on the
/// right — a pill toggle for boolean values, a bordered dropdown for the
/// rest. The raw TOML snake_case key never renders; the row reads as the
/// human-readable title plus its help line.
///
/// `index` only names the row's element ids. The **keyboard focus** the row
/// paints is derived from the entry's position in
/// [`SettingsState::visible_entries`] — the same list
/// [`SettingsState::activate_focused`] indexes (F7). The panes build their rows
/// from hand-counted offsets and skip custom rows, so trusting the passed index
/// made the washed row and the row `Enter` acted on different settings.
fn setting_row(
    entry: &zug_config::SettingEntry,
    model: &SettingsModel,
    state: &SettingsState,
    index: usize,
) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let focus_index = state
        .visible_entries()
        .iter()
        .position(|candidate| candidate.id == entry.id);
    let focused = focus_index.is_some_and(|index| state.focused_row() == Some(index));
    let control: gpui::AnyElement = if entry.key.kind() == SettingKind::Bool {
        let on = matches!(model.value_text(entry).as_str(), "On");
        bool_toggle(entry, on, state, index).into_any_element()
    } else {
        let current = model.value_text(entry);
        // The exact value `Enter` would apply. `None` = a free-text value: the
        // pill reads as a value display (no rim, no hover, no caret) instead of
        // a button that does nothing (F8).
        let next_value = next_step_value(entry, model);
        let mut pill = div()
            .id(("setting-choice", index))
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .h(px(24.0))
            .gap(px(tokens.layout.spacing[0]))
            .px(px(tokens.layout.spacing[2]))
            .rounded(px(tokens.radii.control))
            .bg(gpui_color(palette.surface))
            .child(
                div()
                    .text_size(px(tokens.type_.type_tag.size))
                    .font_weight(FontWeight(500.0))
                    .text_color(gpui_color(palette.ink))
                    .truncate()
                    .child(current),
            );
        if next_value.is_some() {
            pill = pill
                .border(px(hairline(tokens)))
                .border_color(gpui_color(palette.border))
                .hover(|style| style.bg(gpui_color(palette.row_hover)))
                .child(
                    div()
                        .flex_shrink_0()
                        // The caret is a glyph: `section_header` size (the
                        // smallest type token) keeps it off a literal.
                        .text_size(px(tokens.type_.section_header.size))
                        .text_color(gpui_color(palette.muted))
                        .child("\u{25BE}"),
                );
        }
        if let Some(next_val) = next_value {
            let entry_id = entry.id;
            let click_state = state.clone();
            pill = pill.on_click(move |_, window, _| {
                let _ = click_state.apply(entry_id, next_val.clone());
                window.refresh();
            });
        }
        pill.into_any_element()
    };
    // Keyboard focus (Tab / Up / Down) reads as the same soft accent pill a
    // selected launcher row uses; clicking the row body focuses it too, so
    // the mouse and the keyboard share one highlight.
    let focus_state = state.clone();
    row_shell_focused(entry.title, entry.description, control, focused)
        .id(("setting-row", index))
        .on_click(move |_, window, _| {
            if let Some(focus_index) = focus_index {
                focus_state.set_focus_index(focus_index);
            }
            window.refresh();
        })
}

/// A 36x20 pill switch in a 40x24 hit target.
///
/// On: solid `palette.accent_btn` track with the knob at the right. Off:
/// `palette.surface` track with a hairline and the knob at rest. Every
/// boolean in Settings renders through this one control.
fn toggle_control(
    id: impl Into<gpui::ElementId>,
    on: bool,
    on_click: impl Fn(&mut gpui::Window) + 'static,
) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let track = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .w(px(36.0))
        .h(px(20.0))
        .p(px(Tokens::SETTINGS_TOGGLE_INSET))
        .rounded(px(tokens.radii.pill))
        .child(
            div()
                .flex_shrink_0()
                .size(px(16.0))
                .rounded(px(tokens.radii.pill))
                .bg(gpui_color(if on {
                    palette.accent_ink
                } else {
                    palette.muted
                })),
        );
    let track = if on {
        track.justify_end().bg(gpui_color(palette.accent_btn))
    } else {
        track
            .justify_start()
            .bg(gpui_color(palette.surface))
            .border(px(hairline(tokens)))
            .border_color(gpui_color(palette.border))
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_end()
        .flex_shrink_0()
        .w(px(40.0))
        .h(px(24.0))
        .child(track)
        .on_click(move |_, window, _| on_click(window))
}

/// A real boolean switch bound to `entry`: clicking flips the saved value
/// through the same [`SettingsState::apply`] path the headless tests drive.
fn bool_toggle(
    entry: &zug_config::SettingEntry,
    on: bool,
    state: &SettingsState,
    index: usize,
) -> impl IntoElement {
    let entry_id = entry.id;
    let next = !on;
    let state = state.clone();
    toggle_control(("setting-toggle", index), on, move |window| {
        let _ = state.apply(entry_id, SettingValue::Bool(next));
        window.refresh();
    })
}

/// Footer: status dot plus the save outcome (or the last notice) on the
/// left, `Close` with an Esc hint on the right.
fn settings_footer(state: &SettingsState) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let style = &tokens.type_.row_subtitle;
    let (status, color, dot) = if let Some(err) = state.last_error() {
        (err, palette.danger, palette.danger)
    } else if let Some(notice) = state.notice() {
        (notice, palette.ink, palette.success)
    } else if state.last_saved() {
        ("Changes saved".to_string(), palette.ink, palette.success)
    } else {
        (
            "Changes save automatically".to_string(),
            palette.ink,
            palette.muted,
        )
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .flex_shrink_0()
        .gap(px(layout.spacing[2]))
        .h(px(layout.footer_height))
        .px(px(layout.spacing[3]))
        .bg(gpui_color(palette.rail))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[1]))
                .flex_1()
                .overflow_hidden()
                .child(
                    div()
                        .flex_shrink_0()
                        .size(px(6.0))
                        .rounded(px(tokens.radii.pill))
                        .bg(gpui_color(dot)),
                )
                .child(
                    div()
                        .text_size(px(style.size))
                        .font_weight(FontWeight(400.0))
                        .text_color(gpui_color(color))
                        .truncate()
                        .child(status),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .gap(px(layout.spacing[1]))
                .text_size(px(style.size))
                .text_color(gpui_color(palette.ink))
                .child("Close")
                .child(crate::ui_root::kbd_chip("Esc")),
        )
}

/// The app window options (single home for the token geometry, used to
/// open the Settings window exactly as big as the launcher).
pub fn settings_window_options(cx: &App) -> gpui::WindowOptions {
    crate::window_options(cx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    use zug_config::{ConfigFile, ConfigStore};
    use zug_search::rank;

    /// A store in a unique temp dir (std only, no extra dev-dep).
    fn temp_store(tag: &str) -> (Arc<ConfigStore>, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("zug-settings-view-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp config dir");
        (Arc::new(ConfigStore::new(&dir)), dir)
    }

    fn state_in(tag: &str) -> (SettingsState, PathBuf) {
        let (store, dir) = temp_store(tag);
        (SettingsState::new(store), dir)
    }

    #[test]
    fn settings_window_opens_headless_at_750_by_474() {
        let _theme = zug_ui::ThemeTestGuard::set(ThemeMode::Light);
        let mut cx = TestAppContext::single();
        let (store, dir) = temp_store("window");
        let options = cx.update(|cx| settings_window_options(cx));
        let view = SettingsView::new(store);
        assert_eq!(view.background(), active_palette().bg);
        assert_eq!(gpui_color(view.background()), gpui::rgba(0xF4F7_FCFF));
        let handle = cx
            .update(|cx| cx.open_window(options, |_, cx| cx.new(move |_| view)))
            .expect("open the Settings window headlessly");
        let bounds = handle
            .update(&mut cx, |_, window, _| window.bounds())
            .expect("read the Settings window bounds");
        assert_eq!(bounds.size.width, px(750.0));
        assert_eq!(bounds.size.height, px(474.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn appearance_picker_switches_the_live_palette_and_persists() {
        let _theme = zug_ui::ThemeTestGuard::set(ThemeMode::Light);
        let (state, dir) = state_in("appearance");

        // Zug Crisp Ice is the light look; the process starts on it here.
        assert_eq!(state.appearance(), ThemeMode::Light);

        // Clicking Zug Midnight Blue switches the process-wide theme immediately.
        state.set_appearance(ThemeMode::Dark);
        assert_eq!(zug_ui::active_theme(), ThemeMode::Dark);
        assert_eq!(state.appearance(), ThemeMode::Dark);
        assert_eq!(
            active_palette(),
            Tokens::get().palette(ThemeMode::Dark),
            "every view repaints from the active palette"
        );
        assert!(
            state
                .notice()
                .unwrap_or_default()
                .contains(DARK_THEME_LABEL),
            "footer confirms the switch: {:?}",
            state.notice()
        );
        // The whole window keeps rendering in the dark palette.
        state.select_page(SettingsPage::About);
        let _ = settings_shell(&state);
        state.select_page(SettingsPage::General);

        // The choice survives a restart (it is written to config.toml).
        let reopened = ConfigStore::new(&dir);
        assert_eq!(reopened.snapshot().app.dark_theme, DARK_THEME_LABEL);
        assert_eq!(
            reopened.snapshot().app.theme,
            "dark",
            "the picker persists the theme string every launch reads"
        );

        state.set_appearance(ThemeMode::Light);
        assert_eq!(zug_ui::active_theme(), ThemeMode::Light);
        let reopened = ConfigStore::new(&dir);
        assert_eq!(reopened.snapshot().app.light_theme, LIGHT_THEME_LABEL);
        assert_eq!(reopened.snapshot().app.theme, "light");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn appearance_choice_survives_a_config_reload_without_snapping_back() {
        // The bug this pins: clicking Zug Crisp Ice wrote only the
        // `light_theme` label, left `theme = "system"` in config.toml, and the
        // next config reload re-resolved the system preference — snapping the
        // window back to Midnight Blue. `theme` now carries the choice.
        let _theme = zug_ui::ThemeTestGuard::set(ThemeMode::Dark);
        let (state, dir) = state_in("appearance-reload");

        state.set_appearance(ThemeMode::Light);
        assert_eq!(zug_ui::active_theme(), ThemeMode::Light);

        // Exactly what a restart / live reload parses back off disk.
        let reopened = ConfigStore::new(&dir);
        let saved = reopened.snapshot().app;
        assert_eq!(saved.theme, "light", "theme = light is persisted");
        assert_eq!(saved.light_theme, LIGHT_THEME_LABEL);

        // The reload path (`main.rs` re-applies `config.theme`), twice, for
        // good measure: the light choice never flips back to dark.
        assert_eq!(
            crate::apply_startup_theme(None, &saved.theme),
            ThemeMode::Light
        );
        assert_eq!(
            crate::apply_startup_theme(None, &reopened.snapshot().app.theme),
            ThemeMode::Light
        );
        assert_eq!(zug_ui::active_theme(), ThemeMode::Light);

        // And the other direction persists just as firmly.
        state.set_appearance(ThemeMode::Dark);
        let reopened = ConfigStore::new(&dir);
        assert_eq!(reopened.snapshot().app.theme, "dark");
        assert_eq!(
            crate::apply_startup_theme(None, &reopened.snapshot().app.theme),
            ThemeMode::Dark
        );
        assert_eq!(state.last_error(), None, "both picks saved cleanly");
        assert!(state.last_saved());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Lab mode for the whole test (the autostart writes are recorded as
    /// dry-run intents, never touching HKCU), restored on drop — also when an
    /// assertion panics.
    struct LabModeGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
        prior: bool,
    }

    impl LabModeGuard {
        fn new() -> Self {
            let lock = crate::lab::lab_test_guard();
            let prior = zug_platform::lab_mode();
            zug_platform::set_lab_mode(true);
            Self { _lock: lock, prior }
        }
    }

    impl Drop for LabModeGuard {
        fn drop(&mut self) {
            zug_platform::set_lab_mode(self.prior);
        }
    }

    #[test]
    fn autostart_toggle_keeps_the_probed_state_in_lab_and_reports_it() {
        // Dry run: `set_mode` and the read-back are recorded intents, so the
        // requested mode is kept (the OS was never asked to change) and no
        // false "Windows did not apply …" error lands in the footer.
        let _lab = LabModeGuard::new();
        let (state, dir) = state_in("autostart-toggle");
        // Everything `SettingsState::new` probed while building the state.
        let before = zug_platform::log().entries().len();

        state
            .set_autostart_mode(crate::autostart::AutostartMode::CurrentUserRun)
            .expect("the dry-run write is recorded, not refused");
        assert_eq!(
            state.autostart_mode(),
            crate::autostart::AutostartMode::CurrentUserRun
        );
        assert_eq!(state.autostart_error(), None);
        assert_eq!(state.last_error(), None);
        assert!(
            state.notice().unwrap_or_default().contains("Open at login"),
            "footer confirms the change: {:?}",
            state.notice()
        );
        // The registration write AND the read-back that follows it are both
        // recorded intents, so lab evidence shows the re-probe the setter now
        // always performs. Read api names are left to `zug_platform` (the
        // autostart slice owns them); the write api is the stable Win32 one.
        let appended: Vec<String> = zug_platform::log()
            .entries()
            .into_iter()
            .skip(before)
            .map(|effect| effect.api)
            .collect();
        let write_at = appended
            .iter()
            .position(|api| api == "RegSetValueExW")
            .unwrap_or_else(|| panic!("the registration write is recorded: {appended:?}"));
        assert!(
            appended.len() > write_at + 1,
            "the setter probes the real state after writing: {appended:?}"
        );

        state
            .set_autostart_mode(crate::autostart::AutostartMode::Disabled)
            .expect("the dry-run delete is recorded, not refused");
        assert_eq!(
            state.autostart_mode(),
            crate::autostart::AutostartMode::Disabled
        );
        assert_eq!(state.autostart_error(), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_history_reset_is_wired_and_safe_in_tests() {
        let (state, dir) = state_in("history-reset");
        state.reset_search_history().expect("reset succeeds");
        assert!(state
            .notice()
            .unwrap_or_default()
            .contains("Search history"));
        assert!(state.last_error().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn state_search_filters_across_pages_and_selects_pages() {
        let (state, dir) = state_in("search");
        assert_eq!(state.visible_entries().len(), 11, "General page by default");
        state.set_query("hotkey");
        let hits = state.visible_entries();
        assert!(hits.iter().any(|entry| entry.id == "hotkey"));
        assert!(hits.iter().all(|entry| entry.page != SettingsPage::About));
        state.set_query("");
        state.select_page(SettingsPage::CloudSync);
        assert_eq!(state.visible_entries().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_persists_through_toml_and_preserves_comments() {
        let (state, dir) = state_in("round-trip");
        let config_path = dir.join("config.toml");
        std::fs::write(
            &config_path,
            "# Keep this header comment\n# Zug Launcher - main settings.\nhotkey = \"Alt+Space\"\nunknown_future_key = 42\n",
        )
        .expect("seed commented config");
        state.config_path(); // path accessor must not panic
        state.store.reload().expect("reload the seeded file");

        state
            .apply("hotkey", SettingValue::Text("Ctrl+Space".to_string()))
            .expect("apply hotkey");
        assert!(state.last_saved());
        assert!(state.last_error().is_none());

        let rendered = std::fs::read_to_string(&config_path).unwrap();
        assert!(
            rendered.contains("# Keep this header comment"),
            "{rendered}"
        );
        assert!(rendered.contains("unknown_future_key"), "{rendered}");
        assert!(rendered.contains("hotkey = \"Ctrl+Space\""), "{rendered}");
        assert!(rendered.contains("window_gap_px"), "{rendered}");

        // A fresh store reads the same values back (the file is truth).
        let reopened = ConfigStore::new(&dir);
        assert_eq!(reopened.snapshot().app.hotkey, "Ctrl+Space");
        assert_eq!(reopened.file_path(ConfigFile::Config), config_path);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_rejects_unknown_entries_and_wrong_value_kinds() {
        let (state, dir) = state_in("reject");
        assert!(state.apply("nope", SettingValue::Bool(true)).is_err());
        assert!(state.apply("hotkey", SettingValue::Bool(true)).is_err());
        assert!(!state.last_saved());
        assert!(state.last_error().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn external_edits_live_reload_into_the_model() {
        let (state, dir) = state_in("live");
        std::fs::write(
            dir.join("config.toml"),
            "hotkey = \"Alt+Shift+Space\"\ncompact_mode = true\n",
        )
        .expect("external edit");
        state.store.reload().expect("watcher-style reload");
        assert_eq!(state.model_snapshot().config.hotkey, "Alt+Shift+Space");
        assert!(state.model_snapshot().config.compact_mode);
        assert_eq!(
            state.model_snapshot().config.window_gap_px,
            8,
            "defaults survive"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tab_and_enter_activate_the_focused_settings_row() {
        let (state, dir) = state_in("focus-enter");
        state.select_page(SettingsPage::General);
        assert!(
            state.focused_row().is_none(),
            "a fresh page shows no focus wash"
        );
        // Tab moves the focus onto the first row, and the pane paints it.
        assert_eq!(state.step_focus(1), 0);
        assert_eq!(state.focused_row(), Some(0));
        assert_eq!(state.step_focus(-1), 0, "Up clamps at the first row");
        // Enter flips the focused boolean row through the same `apply` path a
        // click uses (the Reduce motion switch on General).
        let entries = state.visible_entries();
        let index = entries
            .iter()
            .position(|entry| entry.id == "reduce-motion")
            .expect("the Reduce motion row is on General");
        state.set_focus_index(index);
        let entry = entries[index];
        let before = state.model_snapshot().value_text(entry);
        let message = state.activate_focused().expect("Enter activated a row");
        let after = state.model_snapshot().value_text(entry);
        assert_ne!(before, after, "{message}");
        // A page switch clears the highlight, and focus clamps to the list.
        state.select_page(SettingsPage::Advanced);
        assert!(state.focused_row().is_none());
        let count = state.visible_entries().len();
        assert_eq!(
            state.step_focus(0),
            0,
            "the first Tab of a new page starts at 0"
        );
        assert_eq!(state.step_focus(999), count.saturating_sub(1));
        assert_eq!(state.focused_row(), Some(count.saturating_sub(1)));
        // Entering a search result lands on its page (never a dead end).
        state.set_query("gap");
        assert_eq!(state.activate_focused().as_deref(), Some("Opened General"));
        assert_eq!(state.model_snapshot().page, SettingsPage::General);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_items_cover_every_page_and_entry() {
        let items = settings_search_items();
        assert_eq!(items.len(), SettingsPage::ALL.len() + SETTING_ENTRIES.len());
        for page in SettingsPage::ALL {
            let id = format!("settings:{}", page.id());
            assert!(
                items.iter().any(|item| item.id == id),
                "missing page item {id}"
            );
        }
        assert!(items
            .iter()
            .any(|item| item.id == "settings:launcher/hotkey"));
        assert!(items
            .iter()
            .any(|item| item.id == "settings:launcher/window-gap"));
        assert!(items.iter().all(|item| item.kind == ItemKind::Command));

        // The spec's root-search terms rank the right Zug rows first.
        for (query, want) in [
            ("hotkey", "settings:launcher/hotkey"),
            ("gap", "settings:launcher/window-gap"),
        ] {
            let ranked = rank(query, &items);
            assert!(
                ranked.first().is_some_and(|top| top.item.id == want),
                "query {query:?} should rank {want} first, got {:?}",
                ranked.first().map(|top| &top.item.id)
            );
        }
    }

    #[test]
    fn sidebar_badges_count_matches_while_searching() {
        // Subsequence matching is permissive (fuzzy), so the assertion is
        // membership, not an exact count: "gap" definitely hits the two
        // gap entries on Launcher and Advanced.
        let pages = zug_config::pages_with_matches("gap");
        assert!(pages.contains(&SettingsPage::Launcher));
        assert!(pages.contains(&SettingsPage::Advanced));
        assert!(!pages.contains(&SettingsPage::About));
        let hits = zug_config::search_entries("gap");
        assert!(hits.iter().any(|entry| entry.id == "window-gap"));
        assert!(hits.iter().any(|entry| entry.id == "advanced-gap"));
    }

    #[test]
    fn about_page_renders_the_diagnostics_panel() {
        let (state, dir) = state_in("about-diagnostics");
        state.select_page(SettingsPage::About);
        // The pane renders without panicking on the About page, and the
        // diagnostics lines carry every fact the CORE-24 panel shows.
        let _ = settings_pane(&state);
        let _ = settings_shell(&state);
        let lines = crate::diagnostics::about_lines();
        for want in [
            "Hotkeys:",
            "Catalog:",
            "Memory:",
            "Log tail:",
            "Copy Debug Report:",
        ] {
            assert!(
                lines.iter().any(|line| line.contains(want)),
                "missing {want}: {lines:?}"
            );
        }
        // The About page has no settings entries, so the diagnostics
        // panel is the whole pane content besides the page info note.
        assert!(state.visible_entries().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn components_render_without_panicking() {
        // The component constructors touch only the token ledger; building
        // them must stay panic-free for every page and for empty results.
        let (state, dir) = state_in("render");
        for page in SettingsPage::ALL {
            state.select_page(page);
            let _ = settings_sidebar(&state);
            let _ = settings_pane(&state);
            let _ = settings_shell(&state);
        }
        state.set_query("zzz-no-such-setting");
        let _ = settings_shell(&state);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_back_and_forward_track_pages() {
        let (state, dir) = state_in("history-pages");
        // Fresh state sits on General with nowhere to go.
        assert_eq!(state.model_snapshot().page, SettingsPage::General);
        assert!(!state.history_can_back());
        assert!(!state.history_can_forward());
        assert!(!state.history_back());
        assert!(!state.history_forward());

        state.select_page(SettingsPage::Launcher);
        state.select_page(SettingsPage::About);
        assert!(state.history_can_back());
        assert!(!state.history_can_forward());

        assert!(state.history_back());
        assert_eq!(state.model_snapshot().page, SettingsPage::Launcher);
        assert!(state.history_can_back());
        assert!(state.history_can_forward());

        assert!(state.history_back());
        assert_eq!(state.model_snapshot().page, SettingsPage::General);
        assert!(!state.history_can_back());
        assert!(state.history_can_forward());

        assert!(state.history_forward());
        assert_eq!(state.model_snapshot().page, SettingsPage::Launcher);
        assert!(state.history_forward());
        assert_eq!(state.model_snapshot().page, SettingsPage::About);
        assert!(state.history_can_back());
        assert!(!state.history_can_forward());
        assert!(!state.history_forward());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_covers_feature_pages_and_truncates_forward_on_new_nav() {
        let (state, dir) = state_in("history-feature");
        state.select_page(SettingsPage::Launcher);
        state.select_feature(FeaturePage::Calculator);
        assert_eq!(
            state.model_snapshot().feature,
            Some(FeaturePage::Calculator)
        );

        assert!(state.history_back());
        assert_eq!(state.model_snapshot().page, SettingsPage::Launcher);
        assert_eq!(state.model_snapshot().feature, None);

        assert!(state.history_forward());
        assert_eq!(
            state.model_snapshot().feature,
            Some(FeaturePage::Calculator)
        );

        // Back, then a fresh navigation, drops the forward entry.
        assert!(state.history_back());
        state.select_page(SettingsPage::Ai);
        assert_eq!(state.model_snapshot().page, SettingsPage::Ai);
        assert!(!state.history_can_forward());
        assert!(!state.history_forward());
        assert!(state.history_back());
        assert_eq!(state.model_snapshot().page, SettingsPage::Launcher);
        assert!(state.history_forward());
        assert_eq!(state.model_snapshot().page, SettingsPage::Ai);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_reselecting_current_destination_is_a_no_op() {
        let (state, dir) = state_in("history-dedup");
        state.select_page(SettingsPage::Launcher);
        state.select_page(SettingsPage::About);
        assert!(state.history_back());
        assert_eq!(state.model_snapshot().page, SettingsPage::Launcher);
        // Re-clicking the page we are on must not truncate forward:
        // `>` still reaches About.
        state.select_page(SettingsPage::Launcher);
        assert!(state.history_can_forward());
        assert!(state.history_forward());
        assert_eq!(state.model_snapshot().page, SettingsPage::About);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidebar_step_reaches_every_visible_settings_page() {
        let (state, dir) = state_in("step-sidebar");
        let total = VISIBLE_SETTINGS_PAGES.len();
        for _ in 0..total {
            state.step_sidebar(1);
        }
        assert_eq!(state.model_snapshot().feature, None);
        assert_eq!(
            state.model_snapshot().page,
            *VISIBLE_SETTINGS_PAGES.last().unwrap(),
            "Arrow Down must reach the last visible settings page"
        );
        for _ in 0..total {
            state.step_sidebar(-1);
        }
        assert_eq!(state.model_snapshot().feature, None);
        assert_eq!(state.model_snapshot().page, SettingsPage::General);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_stack_is_capped_and_stays_navigable() {
        let (state, dir) = state_in("history-cap");
        for index in 0..(SETTINGS_HISTORY_MAX * 2) {
            let page = SettingsPage::ALL[index % SettingsPage::ALL.len()];
            state.select_page(page);
        }
        // The stack never grows past the cap, and back/forward still work.
        let length = state
            .history
            .lock()
            .expect("settings history lock")
            .entries
            .len();
        assert!(length <= SETTINGS_HISTORY_MAX, "history len {length}");
        assert!(state.history_can_back());
        assert!(state.history_back());
        assert!(state.history_can_forward());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extensions_summary_counts_installed_extensions_and_scripts() {
        // The summary is the Extensions page's only data source: it must
        // count exactly what a discovery pass found, and stay empty (not
        // panic) when both folders are missing.
        let (_, dir) = temp_store("extensions-summary");
        let extension = dir.join("extensions/gh-prs");
        std::fs::create_dir_all(extension.join("commands")).expect("commands dir");
        std::fs::write(
            extension.join("manifest.toml"),
            "id = \"gh-prs\"\nversion = \"1.2.0\"\n",
        )
        .expect("manifest");
        for module in ["open-issues.wat", "review-prs.wat"] {
            std::fs::write(extension.join("commands").join(module), "(module)\n").expect("module");
        }
        let scripts = dir.join("scripts");
        std::fs::create_dir_all(&scripts).expect("scripts dir");
        std::fs::write(
            scripts.join("toggle-dark-mode.ps1"),
            "// @raycast.title Toggle Dark Mode\n\
             // @raycast.mode silent\n\
             Write-Output done\n",
        )
        .expect("script");

        let host = ExtensionsHost::discover(dir.join("extensions"), &scripts);
        let summary = ExtensionsSummary::from_host(&host);
        assert_eq!(summary.extension_count(), 1);
        assert_eq!(
            summary.command_count(),
            3,
            "two extension commands + one script"
        );
        assert!(!summary.is_empty());
        assert_eq!(summary.warnings, 0, "a clean folder pair has no warnings");
        assert_eq!(summary.headline(), "1 extension \u{00B7} 3 commands");
        assert_eq!(summary.extensions[0].id, "gh-prs");
        assert_eq!(summary.extensions[0].version, "1.2.0");
        assert_eq!(summary.extensions[0].command_count(), 2);
        assert_eq!(summary.extensions[0].tag, FOLDER_TAG);
        assert_eq!(summary.script_commands, 1);

        // A missing folder pair is the calm empty state, never an error.
        let empty = ExtensionsSummary::from_host(&ExtensionsHost::discover(
            dir.join("no-extensions"),
            dir.join("no-scripts"),
        ));
        assert!(empty.is_empty());
        assert_eq!(empty.extension_count(), 0);
        assert_eq!(empty.command_count(), 0);
        assert_eq!(
            empty.headline(),
            "No extensions or Script Commands installed"
        );
        assert!(empty.note().contains("config directory"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_top_bar_renders_with_clickable_arrows() {
        let (state, dir) = state_in("history-topbar");
        state.select_page(SettingsPage::Launcher);
        let _ = settings_top_bar(&state);
        assert!(state.history_back());
        let _ = settings_top_bar(&state);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
