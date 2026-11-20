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
use zug_ui::{Rgba, Tokens};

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

/// Browser-style history cursor over visited destinations.
#[derive(Clone, Debug)]
struct SettingsHistory {
    entries: Vec<SettingsDestination>,
    index: usize,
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
    autostart_mode: Arc<Mutex<crate::autostart::AutostartMode>>,
    history: Arc<Mutex<SettingsHistory>>,
    sidebar_scroll: ScrollHandle,
    pane_scroll: ScrollHandle,
}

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
        let mode = if zug_platform::autostart::highest_task_enabled().unwrap_or(false) {
            crate::autostart::AutostartMode::HighestPrivilegesTask
        } else if zug_platform::autostart::run_entry_enabled().unwrap_or(false) {
            crate::autostart::AutostartMode::CurrentUserRun
        } else {
            crate::autostart::AutostartMode::Disabled
        };
        Self {
            store,
            model,
            saved: Arc::new(Mutex::new(false)),
            error: Arc::new(Mutex::new(None)),
            autostart_mode: Arc::new(Mutex::new(mode)),
            history: Arc::new(Mutex::new(SettingsHistory {
                entries: vec![initial],
                index: 0,
            })),
            sidebar_scroll: ScrollHandle::new(),
            pane_scroll: ScrollHandle::new(),
        }
    }

    /// A snapshot of the view-model (what the components render).
    pub fn model_snapshot(&self) -> SettingsModel {
        self.model.read().expect("settings model lock").clone()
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
        self.pane_scroll.set_offset(point(px(0.0), px(0.0)));
        self.record_navigation(SettingsDestination::Page(page));
    }

    /// Selects a built-in feature page (info-only, recorded for
    /// `<` / `>` history).
    pub fn select_feature(&self, feature: FeaturePage) {
        self.model
            .write()
            .expect("settings model lock")
            .select_feature(feature);
        self.pane_scroll.set_offset(point(px(0.0), px(0.0)));
        self.record_navigation(SettingsDestination::Feature(feature));
    }

    /// Steps the sidebar selection by `delta` (`+1` Down, `-1` Up) across
    /// all core pages and built-in feature pages, and scrolls the sidebar
    /// viewport so the newly selected row is always visible.
    pub fn step_sidebar(&self, delta: isize) {
        let mut all: Vec<SettingsDestination> = SettingsPage::ALL
            .iter()
            .copied()
            .map(SettingsDestination::Page)
            .collect();
        all.extend(
            FeaturePage::ALL
                .iter()
                .copied()
                .map(SettingsDestination::Feature),
        );
        let model = self.model_snapshot();
        let current = match model.feature {
            Some(feature) => SettingsDestination::Feature(feature),
            None => SettingsDestination::Page(model.page),
        };
        let pos = all.iter().position(|d| *d == current).unwrap_or(0) as isize;
        let next_pos = (pos + delta).clamp(0, all.len().saturating_sub(1) as isize) as usize;
        match all[next_pos] {
            SettingsDestination::Page(page) => self.select_page(page),
            SettingsDestination::Feature(feature) => self.select_feature(feature),
        }
        // Account for the 2 section headers in the sidebar child list:
        // child 0 = "Settings" label, children 1..=7 = General..About,
        // child 8 = "Extensions" label, children 9.. = AI..Windows Settings.
        let child_index = if next_pos < 7 {
            next_pos + 1
        } else {
            next_pos + 2
        };
        self.sidebar_scroll.scroll_to_item(child_index);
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

    /// Current open-at-login selection for this settings session.
    pub fn autostart_mode(&self) -> crate::autostart::AutostartMode {
        *self.autostart_mode.lock().expect("autostart mode lock")
    }

    /// Apply the selected Windows registration; failed changes remain visible in the footer.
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
        match result {
            Ok(()) => {
                *self.autostart_mode.lock().expect("autostart mode lock") = mode;
                *self.error.lock().expect("settings error lock") = None;
                Ok(())
            }
            Err(message) => {
                *self.error.lock().expect("settings error lock") = Some(message.clone());
                Err(message)
            }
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
        let config = {
            let mut model = self.model.write().expect("settings model lock");
            if !model.apply(entry, value) {
                let message = format!("value does not fit setting {entry_id:?}");
                *self.saved.lock().expect("settings saved lock") = false;
                *self.error.lock().expect("settings error lock") = Some(message.clone());
                return Err(message);
            }
            model.config.clone()
        };
        match self.store.save_app(&config) {
            Ok(_) => {
                *self.saved.lock().expect("settings saved lock") = true;
                *self.error.lock().expect("settings error lock") = None;
                Ok(())
            }
            Err(err) => {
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

    /// Navy-black window tint from `[color]` (painted by
    /// [`crate::glass::glass_root`] behind the shell).
    pub fn background(&self) -> Rgba {
        Tokens::get().color.window_tint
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

/// 1 px hairline, derived from the token grid like the glass border.
fn hairline(tokens: &Tokens) -> f32 {
    tokens.layout.spacing[0] / tokens.lint.grid
}

/// The full Settings window: sidebar header + pane top bar, sidebar/
/// pane row, footer.
///
/// Raycast chrome (SETTINGS-PARITY): the left column carries the
/// `Settings` title plus the rounded search box, the right column a
/// top bar with `< >` history arrows and minimize/close controls.
/// The liquid-glass surface ([`crate::glass::glass_root`]) already
/// paints the window tint, rim, sheen, radius, and outer border;
/// this shell adds no second background or border of its own, so the
/// glass backdrop shines cleanly through the whole window.
/// Sidebar column width (`200 px`, clean multiple of 4 px grid).
const SIDEBAR_WIDTH: f32 = 200.0;

pub fn settings_shell(state: &SettingsState) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    div()
        .flex()
        .flex_col()
        .size_full()
        .rounded(px(layout.window_radius))
        .child(settings_top_bar(state))
        .child(crate::ui_root::divider())
        .child(
            div()
                .flex()
                .flex_row()
                .flex_1()
                .min_h(px(0.0))
                .overflow_hidden()
                .child(sidebar_column(state))
                .child(
                    div()
                        .w(px(hairline(tokens)))
                        .h_full()
                        .bg(gpui_color(tokens.color.divider)),
                )
                .child(pane_column(state)),
        )
        .child(crate::ui_root::divider())
        .child(settings_footer(state))
}

/// Unified 44 px top bar spanning the entire Settings window so the
/// horizontal divider aligns seamlessly across sidebar and content pane.
fn settings_top_bar(state: &SettingsState) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let model = state.model_snapshot();
    let can_back = state.history_can_back();
    let can_forward = state.history_can_forward();
    let back_state = state.clone();
    let back_arrow = div()
        .id("settings-history-back")
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .w(px(28.0))
        .h(px(28.0))
        .rounded(px(6.0))
        .text_size(px(15.0))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(if can_back {
            tokens.color.text_primary
        } else {
            tokens.color.text_tertiary
        }))
        .hover(|s| s.bg(gpui_color(tokens.color.row_hover)))
        .child("\u{2039}")
        .on_click(move |_, window, _| {
            let _ = back_state.history_back();
            window.refresh();
        });
    let forward_state = state.clone();
    let forward_arrow = div()
        .id("settings-history-forward")
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .w(px(28.0))
        .h(px(28.0))
        .rounded(px(6.0))
        .text_size(px(15.0))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(if can_forward {
            tokens.color.text_primary
        } else {
            tokens.color.text_tertiary
        }))
        .hover(|s| s.bg(gpui_color(tokens.color.row_hover)))
        .child("\u{203A}")
        .on_click(move |_, window, _| {
            let _ = forward_state.history_forward();
            window.refresh();
        });
    let page_label = if !model.query.trim().is_empty() {
        "Search Results"
    } else if let Some(feature) = model.feature {
        feature.title()
    } else {
        model.page.title()
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .h(px(44.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .w(px(SIDEBAR_WIDTH))
                .h_full()
                .gap(px(layout.spacing[1]))
                .px(px(layout.spacing[3]))
                .child(crate::ui_root::zug_glyph(16.0))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .child("Settings"),
                ),
        )
        .child(
            div()
                .w(px(hairline(tokens)))
                .h_full()
                .bg(gpui_color(tokens.color.divider)),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .flex_1()
                .h_full()
                .px(px(layout.spacing[3]))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .child(back_arrow)
                        .child(forward_arrow),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(tokens.color.text_secondary))
                        .child(page_label),
                ),
        )
}

/// Left column: compact search input over the keyboard-scrollable sidebar.
fn sidebar_column(state: &SettingsState) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .w(px(SIDEBAR_WIDTH))
        .h_full()
        .flex_shrink_0()
        .child(sidebar_search_box(state))
        .child(settings_sidebar(state))
}

/// Right column: scrolling content pane.
fn pane_column(state: &SettingsState) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .child(settings_pane(state))
}

/// Compact search input inside the sidebar (with magnifying glass icon).
fn sidebar_search_box(state: &SettingsState) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let model = state.model_snapshot();
    let empty = model.query.is_empty();
    let (text, color) = if empty {
        (
            "Search settings\u{2026}".to_string(),
            tokens.color.text_tertiary,
        )
    } else {
        (model.query.clone(), tokens.color.text_primary)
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
                .bg(gpui_color(tokens.color.text_primary)),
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
                .h(px(30.0))
                .px(px(layout.spacing[1]))
                .rounded(px(6.0))
                .border(px(hairline(tokens)))
                .border_color(gpui_color(tokens.color.divider))
                .bg(gpui_color(tokens.color.kbd_bg))
                .child(
                    svg()
                        .path("icons/search.svg")
                        .size(px(13.0))
                        .flex_shrink_0()
                        .text_color(gpui_color(tokens.color.text_tertiary)),
                )
                .child(query_row),
        )
}

/// Decorative 36x20 enable toggle in the ON position (accent track).
#[allow(dead_code)] // Retained for future per-feature toggle wiring.
fn enable_toggle_visual() -> impl IntoElement {
    let tokens = Tokens::get();
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_end()
        .flex_shrink_0()
        .w(px(36.0))
        .h(px(20.0))
        .px(px(2.0))
        .rounded(px(10.0))
        .bg(gpui_color(tokens.color.accent))
        .child(
            div()
                .flex_shrink_0()
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(8.0))
                .bg(gpui_color(tokens.color.text_primary)),
        )
}

/// The embedded SVG for a built-in feature page.
///
/// Local to this module (owned) so the feature sidebar does not need
/// to edit `icons.rs`: every path is an embedded asset the binary
/// already ships, so the tile never renders blank.
fn feature_icon_path(feature: FeaturePage) -> &'static str {
    match feature {
        FeaturePage::Calculator => "icons/calculator.svg",
        FeaturePage::ClipboardHistory => "icons/clipboard.svg",
        FeaturePage::Developer => "icons/system.svg",
        FeaturePage::Dictation => "icons/audio.svg",
        FeaturePage::Emoji => "icons/emoji.svg",
        FeaturePage::FileSearch => "icons/search.svg",
        FeaturePage::Focus => "icons/sparkles.svg",
        FeaturePage::Games => "icons/app-grid.svg",
        FeaturePage::Mcp => "icons/link.svg",
        FeaturePage::Navigation => "icons/arrow-left.svg",
        FeaturePage::Notes => "icons/file.svg",
        FeaturePage::Quicklinks => "icons/link.svg",
        FeaturePage::Run => "icons/command.svg",
        FeaturePage::Screenshots => "icons/display.svg",
        FeaturePage::ScriptCommands => "icons/command.svg",
        FeaturePage::Snippets => "icons/snippet.svg",
        FeaturePage::SystemActions => "icons/system.svg",
        FeaturePage::Translator => "icons/globe.svg",
        FeaturePage::WindowManagement => "icons/window-split.svg",
        FeaturePage::WindowsSettings => "icons/settings.svg",
    }
}

/// Calm, cohesive monochrome/accent sidebar icon tile (`20×20`, `5 px` radius).
fn sidebar_icon_tile(path: &'static str, selected: bool) -> gpui::Div {
    let tokens = Tokens::get();
    let (bg, fg): (gpui::Hsla, gpui::Hsla) = if selected {
        (
            gpui_color(tokens.color.accent).into(),
            gpui_color(tokens.color.accent).into(),
        )
    } else {
        (
            gpui_color(tokens.color.text_primary).into(),
            gpui_color(tokens.color.text_secondary).into(),
        )
    };
    let bg = if selected {
        bg.opacity(0.18)
    } else {
        bg.opacity(0.06)
    };
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(20.0))
        .rounded(px(5.0))
        .bg(bg)
        .child(svg().path(path).size(px(12.0)).text_color(fg))
}

fn sidebar_section_header(label: &'static str, first: bool) -> impl IntoElement {
    let tokens = Tokens::get();
    div()
        .px(px(10.0))
        .pt(px(if first { 4.0 } else { 12.0 }))
        .pb(px(4.0))
        .text_size(px(11.0))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(tokens.color.text_tertiary))
        .child(label)
}

/// The sidebar: cleanly grouped into `Settings` (core app settings) and
/// `Extensions` (built-in tools & features), tracked by `state.sidebar_scroll`
/// so Up/Down arrow navigation smoothly scrolls all the way to the bottom.
pub fn settings_sidebar(state: &SettingsState) -> impl IntoElement {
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
        .gap(px(2.0))
        .px(px(layout.spacing[1]))
        .pb(px(layout.spacing[2]))
        .overflow_y_scroll();
    sidebar = sidebar.child(sidebar_section_header("Settings", true));
    for page in SettingsPage::ALL {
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
            .gap(px(10.0))
            .h(px(32.0))
            .px(px(10.0))
            .rounded(px(6.0))
            .child(sidebar_icon_tile(
                crate::icons::settings_page_icon_path(page),
                selected,
            ))
            .child(
                div()
                    .flex_1()
                    .text_size(px(13.0))
                    .font_weight(FontWeight(if selected { 600.0 } else { 500.0 }))
                    .text_color(gpui_color(if selected {
                        tokens.color.text_primary
                    } else {
                        tokens.color.text_secondary
                    }))
                    .truncate()
                    .child(page.title().to_string()),
            );
        if selected {
            let hl: gpui::Hsla = gpui_color(tokens.color.text_primary).into();
            item = item.bg(hl.opacity(0.10));
        } else {
            item = item.hover(|style| style.bg(gpui_color(tokens.color.row_hover)));
        }
        if searching && count > 0 {
            item = item.child(
                div()
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(gpui_color(tokens.color.tag_bg))
                    .text_size(px(tag_style.size))
                    .font_weight(FontWeight(500.0))
                    .text_color(gpui_color(tokens.color.tag_text))
                    .child(count.to_string()),
            );
        }
        item = item.on_click(move |_, window, _| {
            click_state.select_page(click_page);
            window.refresh();
        });
        sidebar = sidebar.child(item);
        if page == SettingsPage::About {
            sidebar = sidebar.child(sidebar_section_header("Extensions", false));
        }
    }
    for feature in FeaturePage::ALL {
        let selected = model.feature == Some(feature);
        let click_feature = feature;
        let click_state = state.clone();
        let mut item = div()
            .id(gpui::SharedString::from(format!(
                "settings-feature-{}",
                feature.id()
            )))
            .flex()
            .flex_row()
            .items_center()
            .flex_shrink_0()
            .gap(px(10.0))
            .h(px(32.0))
            .px(px(10.0))
            .rounded(px(6.0))
            .child(sidebar_icon_tile(feature_icon_path(feature), selected))
            .child(
                div()
                    .flex_1()
                    .text_size(px(13.0))
                    .font_weight(FontWeight(if selected { 600.0 } else { 500.0 }))
                    .text_color(gpui_color(if selected {
                        tokens.color.text_primary
                    } else {
                        tokens.color.text_secondary
                    }))
                    .truncate()
                    .child(feature.title().to_string()),
            );
        if selected {
            let hl: gpui::Hsla = gpui_color(tokens.color.text_primary).into();
            item = item.bg(hl.opacity(0.10));
        } else {
            item = item.hover(|style| style.bg(gpui_color(tokens.color.row_hover)));
        }
        item = item.on_click(move |_, window, _| {
            click_state.select_feature(click_feature);
            window.refresh();
        });
        sidebar = sidebar.child(item);
    }
    sidebar
}

/// Small tertiary section header above a grouped card.
fn section_label(text: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    div()
        .px(px(layout.spacing[1]))
        .pt(px(layout.spacing[2]))
        .pb(px(layout.spacing[0]))
        .text_size(px(tokens.type_.section_header.size))
        .font_weight(FontWeight(tokens.type_.section_header.weight as f32))
        .text_color(gpui_color(tokens.color.text_tertiary))
        .child(text.to_string())
}

/// Feature hero header (Raycast Applications style): a centered icon
/// badge plus bold title and concise subtitle. The badge is derived
/// from the token grid (row icon + spacing) so it stays token-pure.
fn hero_header(icon_path: &'static str, title: &str, subtitle: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let badge = layout.row_icon + layout.spacing[4];
    div()
        .flex()
        .flex_col()
        .items_center()
        .flex_shrink_0()
        .gap(px(layout.spacing[1]))
        .py(px(layout.spacing[2]))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(badge))
                .rounded(px(layout.row_radius))
                .bg(gpui_color(tokens.color.accent_soft))
                .border(px(hairline(tokens)))
                .border_color(gpui_color(tokens.color.divider))
                .child(
                    svg()
                        .path(icon_path)
                        .size(px(layout.spacing[4]))
                        .text_color(gpui_color(tokens.color.accent)),
                ),
        )
        .child(
            div()
                .text_size(px(tokens.type_.search_input.size))
                .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                .text_color(gpui_color(tokens.color.text_primary))
                .child(title.to_string()),
        )
        .child(
            div()
                .text_size(px(tokens.type_.row_subtitle.size))
                .font_weight(FontWeight(tokens.type_.row_subtitle.weight as f32))
                .text_color(gpui_color(tokens.color.text_secondary))
                .child(subtitle.to_string()),
        )
}

/// One rounded grouped card container (rows appended via [`card_push`]).
fn grouped_card() -> gpui::Div {
    let tokens = Tokens::get();
    let surface: gpui::Hsla = gpui_color(tokens.color.text_primary).into();
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .rounded(px(10.0))
        .border(px(hairline(tokens)))
        .border_color(gpui_color(tokens.color.divider))
        .bg(surface.opacity(0.035))
        .overflow_hidden()
}

/// The pane: a scrolling column of hero (feature/Applications
/// pages), grouped cards with section headers, or the generic
/// page-header + card for the remaining core pages. Searching shows
/// the grouped cross-page card instead.
pub fn settings_pane(state: &SettingsState) -> impl IntoElement {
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
        .px(px(20.0))
        .py(px(16.0))
        .overflow_y_scroll();
    if searching {
        pane = pane
            .child(
                div()
                    .text_size(px(tokens.type_.search_input.size))
                    .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                    .text_color(gpui_color(tokens.color.text_primary))
                    .child("Search results"),
            )
            .child(crate::ui_root::divider());
        if visible.is_empty() {
            return pane.child(div().flex().items_center().justify_center().flex_1().child(
                crate::ui_root::empty_state(&format!("No settings match {:?}", model.query)),
            ));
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
                        .px(px(layout.spacing[2]))
                        .py(px(layout.spacing[0]))
                        .text_size(px(tokens.type_.section_header.size))
                        .font_weight(FontWeight(tokens.type_.section_header.weight as f32))
                        .text_color(gpui_color(tokens.color.text_tertiary))
                        .child(entry.page.title().to_string()),
                );
                current_page = Some(entry.page);
            }
            card = card_push(card, &mut first, setting_row(entry, &model, state, index));
        }
        return pane.child(card);
    }
    if let Some(feature) = model.feature {
        pane = pane.child(hero_header(
            feature_icon_path(feature),
            feature.title(),
            feature.subtitle(),
        ));
        let mut card = grouped_card();
        let mut first = true;
        card = card_push(
            card,
            &mut first,
            info_kv_row("Status", "Enabled", tokens.color.success),
        );
        card = card_push(
            card,
            &mut first,
            info_kv_row(
                "How to use",
                "Search by name from Root Search (Alt+Space)",
                tokens.color.text_secondary,
            ),
        );
        return pane.child(card);
    }
    match model.page {
        SettingsPage::General => general_pane(state, &model, pane),
        SettingsPage::Launcher => launcher_pane(state, &model, pane),
        SettingsPage::Applications => applications_pane(state, &model, pane),
        SettingsPage::Ai => ai_pane(state, &model, pane),
        SettingsPage::About => about_pane(pane),
        page => {
            let mut pane = pane
                .child(
                    div()
                        .text_size(px(tokens.type_.search_input.size))
                        .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .child(page.title().to_string()),
                )
                .child(crate::ui_root::divider());
            if let Some(info) = page_info(page) {
                pane = pane.child(pane_note(info));
            }
            if visible.is_empty() {
                return pane.child(div().flex().items_center().justify_center().flex_1().child(
                    crate::ui_root::empty_state("No editable settings on this page"),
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

/// General page (Raycast `uploaded_media_11`): Card 1 with Open at
/// Login, tray, taskbar, and the Zug hotkey row; an `Appearance`
/// section with follow-appearance, dark/light themes, and the
/// segmented interface-size control; then any remaining General
/// entries in a trailing card so nothing searchable is hidden.
fn general_pane(
    state: &SettingsState,
    model: &SettingsModel,
    pane: gpui::Stateful<gpui::Div>,
) -> gpui::Stateful<gpui::Div> {
    let mut next = 0_usize;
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
    card = card_push(card, &mut first, hotkey_row(model));
    if let Some(entry) = entry_by_id("replace-start-menu") {
        next += 1;
        card = card_push(card, &mut first, setting_row(entry, model, state, next));
    }
    let mut pane = pane.child(card);
    pane = pane.child(section_label("Appearance"));
    let mut appearance = grouped_card();
    let mut first = true;
    if let Some(entry) = entry_by_id("follow-system-appearance") {
        next += 1;
        appearance = card_push(
            appearance,
            &mut first,
            setting_row(entry, model, state, next),
        );
    }
    if let Some(entry) = entry_by_id("dark-theme") {
        next += 1;
        appearance = card_push(
            appearance,
            &mut first,
            setting_row(entry, model, state, next),
        );
    }
    if let Some(entry) = entry_by_id("light-theme") {
        next += 1;
        appearance = card_push(
            appearance,
            &mut first,
            setting_row(entry, model, state, next),
        );
    }
    appearance = card_push(appearance, &mut first, interface_size_row(state, model));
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

/// Launcher page (Raycast `uploaded_media_12`): Card 1 with screen,
/// pop-to-root, sensitivity, and search-history reset; a
/// `Customize Search` section; a `Fallback Commands` section; then
/// any remaining Launcher entries.
fn launcher_pane(
    state: &SettingsState,
    model: &SettingsModel,
    pane: gpui::Stateful<gpui::Div>,
) -> gpui::Stateful<gpui::Div> {
    let mut next = 0_usize;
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
    card = card_push(card, &mut first, search_history_row());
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
                .h(px(
                    Tokens::get().layout.row_height + Tokens::get().layout.spacing[1]
                ))
                .px(px(Tokens::get().layout.spacing[2]))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(Tokens::get().type_.row_title.size))
                        .font_weight(FontWeight(Tokens::get().type_.row_title.weight as f32))
                        .text_color(gpui_color(Tokens::get().color.text_primary))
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

/// Applications page (Raycast `uploaded_media_3`): hero header, Auto
/// Quit + Hotkey Action card, then the Search Scopes card listing
/// each configured directory with a folder glyph and a `+` button.
fn applications_pane(
    state: &SettingsState,
    model: &SettingsModel,
    pane: gpui::Stateful<gpui::Div>,
) -> gpui::Stateful<gpui::Div> {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let mut pane = pane.child(hero_header(
        crate::icons::settings_page_icon_path(SettingsPage::Applications),
        "Applications",
        "Quickly launch your installed applications.",
    ));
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
        .px(px(layout.spacing[2]))
        .py(px(layout.spacing[1]))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .child(
                    div()
                        .text_size(px(tokens.type_.row_title.size))
                        .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .child("Search Scopes"),
                )
                .child(
                    div()
                        .text_size(px(tokens.type_.row_subtitle.size))
                        .font_weight(FontWeight(tokens.type_.row_subtitle.weight as f32))
                        .text_color(gpui_color(tokens.color.text_secondary))
                        .child("Pick additional directories to be included when searching for Applications"),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .w(px(28.0))
                .h(px(28.0))
                .rounded(px(layout.row_radius))
                .bg(gpui_color(tokens.color.kbd_bg))
                .border(px(hairline(tokens)))
                .border_color(gpui_color(tokens.color.kbd_border))
                .text_size(px(tokens.type_.row_title.size))
                .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                .text_color(gpui_color(tokens.color.text_primary))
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
                .h(px(layout.row_height + layout.spacing[1]))
                .px(px(layout.spacing[2]))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .size(px(layout.row_icon))
                        .rounded(px(6.0))
                        .bg(gpui_color(tokens.color.kbd_bg))
                        .child(
                            svg()
                                .path("icons/folder.svg")
                                .size(px(14.0))
                                .text_color(gpui_color(tokens.color.text_secondary)),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(px(tokens.type_.row_title.size))
                        .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .truncate()
                        .child(path),
                ),
        );
    }
    pane.child(scopes)
}

/// Clean key-value row for info/status cards (AI providers, About, Features).
fn info_kv_row(label: &str, value: &str, value_color: Rgba) -> impl IntoElement {
    let tokens = Tokens::get();
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .px(px(14.0))
        .py(px(10.0))
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(13.0))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(tokens.color.text_primary))
                .child(label.to_owned()),
        )
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight(400.0))
                .text_color(gpui_color(value_color))
                .truncate()
                .child(value.to_owned()),
        )
}

/// AI (BYOK) page: Quick AI controls plus live provider connection status.
fn ai_pane(
    state: &SettingsState,
    model: &SettingsModel,
    pane: gpui::Stateful<gpui::Div>,
) -> gpui::Stateful<gpui::Div> {
    let tokens = Tokens::get();
    let mut pane = pane.child(hero_header(
        crate::icons::settings_page_icon_path(SettingsPage::Ai),
        "AI (Bring Your Own Key)",
        "Connect your own API keys or local Ollama models for Quick AI.",
    ));
    let mut card = grouped_card();
    let mut first = true;
    for (index, entry) in entries_for_page(SettingsPage::Ai).into_iter().enumerate() {
        card = card_push(card, &mut first, setting_row(entry, model, state, index));
    }
    pane = pane.child(card);
    pane = pane.child(section_label("Providers"));
    let detected = crate::desktop_shell::detect_configured_model();
    let mut providers = grouped_card();
    let mut first = true;
    for (id, name) in [
        ("openai", "OpenAI"),
        ("anthropic", "Anthropic"),
        ("google", "Google Gemini"),
        ("ollama", "Ollama (Local)"),
    ] {
        let connected = detected
            .as_ref()
            .is_some_and(|m| m.provider.eq_ignore_ascii_case(id));
        let (status, color) = if connected {
            ("Connected", tokens.color.success)
        } else {
            ("Not configured", tokens.color.text_tertiary)
        };
        providers = card_push(providers, &mut first, info_kv_row(name, status, color));
    }
    pane.child(providers).child(pane_note(
        "Configure providers in ai.toml and store API keys in Windows Credential Manager.",
    ))
}

/// About page: Zug hero + clean grouped Diagnostics card.
fn about_pane(pane: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    let tokens = Tokens::get();
    let hero = div()
        .flex()
        .flex_col()
        .items_center()
        .flex_shrink_0()
        .gap(px(6.0))
        .py(px(12.0))
        .child(crate::ui_root::zug_glyph(36.0))
        .child(
            div()
                .text_size(px(16.0))
                .font_weight(FontWeight(600.0))
                .text_color(gpui_color(tokens.color.text_primary))
                .child("Zug Launcher"),
        )
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight(400.0))
                .text_color(gpui_color(tokens.color.text_tertiary))
                .child(format!(
                    "Version {} \u{00B7} Native Windows 11 launcher",
                    env!("CARGO_PKG_VERSION")
                )),
        );
    let mut diag = grouped_card();
    let mut first = true;
    for line in crate::diagnostics::about_lines() {
        let (k, v) = line
            .split_once(':')
            .map(|(a, b)| (a.trim(), b.trim()))
            .unwrap_or(("Info", line.as_str()));
        diag = card_push(
            diag,
            &mut first,
            info_kv_row(k, v, tokens.color.text_secondary),
        );
    }
    pane.child(hero)
        .child(section_label("Diagnostics"))
        .child(diag)
}

/// Zug hotkey row (General Card 1): clean `[Alt] [Space]` display.
fn hotkey_row(model: &SettingsModel) -> impl IntoElement {
    let tokens = Tokens::get();
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .px(px(14.0))
        .py(px(10.0))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(2.0))
                .overflow_hidden()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .truncate()
                        .child("Zug Hotkey"),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight(400.0))
                        .text_color(gpui_color(tokens.color.text_tertiary))
                        .truncate()
                        .child("Global shortcut to open and close Zug"),
                ),
        )
        .child(crate::ui_root::kbd_combo(&model.config.hotkey))
}

/// Interface-size row (Appearance): `Aa` segmented control for
/// small / medium / large. The presets map to 80 / 100 / 130 percent
/// of `interface_scale_pct`, so the saved percent and the segmented
/// control are the same binding.
fn interface_size_row(state: &SettingsState, model: &SettingsModel) -> impl IntoElement {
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
            .h(px(32.0))
            .rounded(px(layout.row_radius))
            .text_size(px(size))
            .text_color(gpui_color(tokens.color.text_primary))
            .child("Aa");
        if selected {
            option = option.bg(gpui_color(tokens.color.accent_soft));
        }
        let _ = label;
        option = option.on_click(move |_, window, _| {
            let _ = click_state.apply("interface-size", SettingValue::Percent(value));
            window.refresh();
        });
        segmented = segmented.child(option);
    }
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.row_height + layout.spacing[1]))
        .px(px(layout.spacing[2]))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .child(
                    div()
                        .text_size(px(tokens.type_.row_title.size))
                        .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .truncate()
                        .child("Interface Size"),
                )
                .child(
                    div()
                        .text_size(px(tokens.type_.row_subtitle.size))
                        .font_weight(FontWeight(tokens.type_.row_subtitle.weight as f32))
                        .text_color(gpui_color(tokens.color.text_secondary))
                        .truncate()
                        .child("Adjust the size of the Zug interface"),
                ),
        )
        .child(segmented)
}

/// Search-history row (Launcher Card 1): a `Reset` pill on the right.
fn search_history_row() -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.row_height + layout.spacing[1]))
        .px(px(layout.spacing[2]))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .child(
                    div()
                        .text_size(px(tokens.type_.row_title.size))
                        .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .truncate()
                        .child("Search History"),
                )
                .child(
                    div()
                        .text_size(px(tokens.type_.row_subtitle.size))
                        .font_weight(FontWeight(tokens.type_.row_subtitle.weight as f32))
                        .text_color(gpui_color(tokens.color.text_secondary))
                        .truncate()
                        .child("Clear recent searches restored when pressing the up arrow in Root Search."),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .px(px(10.0))
                .py(px(layout.spacing[0]))
                .rounded(px(6.0))
                .border(px(hairline(tokens)))
                .border_color(gpui_color(tokens.color.kbd_border))
                .bg(gpui_color(tokens.color.kbd_bg))
                .text_size(px(tokens.type_.type_tag.size))
                .font_weight(FontWeight(tokens.type_.type_tag.weight as f32))
                .text_color(gpui_color(tokens.color.text_primary))
                .child("Reset"),
        )
}

/// `+ Add Fallback Command` card row (Launcher Fallback Commands).
fn fallback_add_row() -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.row_height + layout.spacing[1]))
        .px(px(layout.spacing[2]))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(px(layout.row_icon))
                .rounded(px(6.0))
                .bg(gpui_color(tokens.color.kbd_bg))
                .child(
                    svg()
                        .path("icons/command.svg")
                        .size(px(14.0))
                        .text_color(gpui_color(tokens.color.text_secondary)),
                ),
        )
        .child(
            div()
                .flex_1()
                .text_size(px(tokens.type_.row_title.size))
                .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                .text_color(gpui_color(tokens.color.text_primary))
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

/// Cycles through the three supported login registration modes.
///
/// The mode is a Raycast-style choice pill on the right; the row
/// title carries the human-readable label, not the TOML key.
fn autostart_row(state: &SettingsState) -> impl IntoElement {
    use crate::autostart::AutostartMode;
    let tokens = Tokens::get();
    let mode = state.autostart_mode();
    let (label, next) = match mode {
        AutostartMode::Disabled => ("Disabled", AutostartMode::CurrentUserRun),
        AutostartMode::CurrentUserRun => ("Current user", AutostartMode::HighestPrivilegesTask),
        AutostartMode::HighestPrivilegesTask => ("Highest privileges", AutostartMode::Disabled),
    };
    let state = state.clone();
    div()
        .id("autostart-mode")
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .px(px(14.0))
        .py(px(10.0))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(2.0))
                .overflow_hidden()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .truncate()
                        .child("Open at Login"),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight(400.0))
                        .text_color(gpui_color(tokens.color.text_tertiary))
                        .truncate()
                        .child("Start Zug automatically when you sign in to Windows"),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .h(px(28.0))
                .gap(px(4.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .border(px(hairline(tokens)))
                .border_color(gpui_color(tokens.color.kbd_border))
                .bg(gpui_color(tokens.color.kbd_bg))
                .hover(|s| s.bg(gpui_color(tokens.color.row_hover)))
                .child(
                    div()
                        .text_size(px(tokens.type_.type_tag.size))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(gpui_color(tokens.color.text_tertiary))
                        .child("\u{25BE}"),
                ),
        )
        .on_click(move |_, window, _| {
            let _ = state.set_autostart_mode(next);
            window.refresh();
        })
}

/// One-line help for pages without control bindings.
fn page_info(page: SettingsPage) -> Option<&'static str> {
    match page {
        SettingsPage::About => {
            Some("Zug settings · stored in config.toml · changes apply without restart")
        }
        SettingsPage::Applications => Some("Applications are managed by the Zug apps index"),
        SettingsPage::Browser => Some("Browser behaviour is managed by the system"),
        SettingsPage::Extensions => Some("Extensions are managed by the extensions catalog"),
        _ => None,
    }
}

fn pane_note(text: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    div()
        .text_size(px(tokens.type_.row_subtitle.size))
        .font_weight(FontWeight(tokens.type_.row_subtitle.weight as f32))
        .text_color(gpui_color(tokens.color.text_tertiary))
        .child(text.to_string())
}

/// The CORE-24 diagnostics panel for the About page: hotkey conflicts,
/// hook health, index stats, memory footprint, log-tail state and the
/// `'Copy Debug Report'` byte count. One line per fact, token-pure
/// styles; the secret-safe report text comes from
/// [`crate::diagnostics`] (redacted by construction).
#[allow(dead_code)] // Superseded by grouped Diagnostics card in about_pane.
fn diagnostics_panel() -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let mut panel = div()
        .flex()
        .flex_col()
        .gap(px(layout.spacing[0]))
        .py(px(layout.spacing[1]));
    panel = panel.child(
        div()
            .px(px(layout.spacing[0]))
            .py(px(layout.spacing[0]))
            .text_size(px(tokens.type_.section_header.size))
            .font_weight(FontWeight(tokens.type_.section_header.weight as f32))
            .text_color(gpui_color(tokens.color.text_tertiary))
            .child("Diagnostics"),
    );
    for line in crate::diagnostics::about_lines() {
        panel = panel.child(
            div()
                .text_size(px(tokens.type_.row_subtitle.size))
                .font_weight(FontWeight(tokens.type_.row_subtitle.weight as f32))
                .text_color(gpui_color(tokens.color.text_secondary))
                .truncate()
                .child(line),
        );
    }
    panel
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
        "dark-theme" => Some(cycle_text(&["Zug Dark", "Zug Night", "Obsidian"])),
        "light-theme" => Some(cycle_text(&["Zug Light", "Glacier Light"])),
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

/// One setting row: title + help on the left, the bound control on
/// the right — a toggle switch for boolean values, a pill for the
/// rest. The raw TOML snake_case key never renders; the row reads as
/// the human-readable title plus its help line.
fn setting_row(
    entry: &zug_config::SettingEntry,
    model: &SettingsModel,
    state: &SettingsState,
    index: usize,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let tag_style = &tokens.type_.type_tag;
    let left = div()
        .flex()
        .flex_col()
        .flex_1()
        .gap(px(2.0))
        .overflow_hidden()
        .child(
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(tokens.color.text_primary))
                .truncate()
                .child(entry.title.to_string()),
        )
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight(400.0))
                .text_color(gpui_color(tokens.color.text_tertiary))
                .truncate()
                .child(entry.description.to_string()),
        );
    let row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .px(px(14.0))
        .py(px(10.0))
        .child(left);
    let row = if entry.key.kind() == SettingKind::Bool {
        let on = matches!(model.value_text(entry).as_str(), "On");
        row.child(bool_toggle(entry, on, state, index))
    } else {
        let current = model.value_text(entry);
        let next_value = next_choice_value(entry.id, &current);
        let mut pill = div()
            .id(("setting-choice", index))
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .h(px(28.0))
            .gap(px(layout.spacing[0]))
            .px(px(10.0))
            .rounded(px(6.0))
            .border(px(hairline(tokens)))
            .border_color(gpui_color(tokens.color.kbd_border))
            .bg(gpui_color(tokens.color.kbd_bg))
            .hover(|s| s.bg(gpui_color(tokens.color.row_hover)))
            .child(
                div()
                    .text_size(px(tag_style.size))
                    .font_weight(FontWeight(500.0))
                    .text_color(gpui_color(tokens.color.text_primary))
                    .truncate()
                    .child(current),
            );
        if let Some(next_val) = next_value {
            let entry_id = entry.id;
            let click_state = state.clone();
            pill = pill
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(tokens.color.text_tertiary))
                        .child("\u{25BE}"),
                )
                .on_click(move |_, window, _| {
                    let _ = click_state.apply(entry_id, next_val.clone());
                    window.refresh();
                });
        }
        row.child(pill)
    };
    row
}

/// A real 36x20 toggle switch: an accent track with the knob pushed
/// to the right while on, a bordered `kbd_bg` track with the knob at
/// rest while off. Clicking applies the flipped value through the
/// same [`SettingsState::apply`] path the headless tests drive.
fn bool_toggle(
    entry: &zug_config::SettingEntry,
    on: bool,
    state: &SettingsState,
    index: usize,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let entry_id = entry.id;
    let next = !on;
    let state = state.clone();
    let track = div()
        .id(("setting-toggle", index))
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .w(px(36.0))
        .h(px(20.0))
        .px(px(2.0))
        .rounded(px(10.0))
        .child(
            div()
                .flex_shrink_0()
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(8.0))
                .bg(gpui_color(tokens.color.text_primary)),
        );
    let track = if on {
        track.justify_end().bg(gpui_color(tokens.color.accent))
    } else {
        track
            .justify_start()
            .bg(gpui_color(tokens.color.kbd_bg))
            .border(px(hairline(tokens)))
            .border_color(gpui_color(tokens.color.kbd_border))
    };
    track.on_click(move |_, window, _| {
        let _ = state.apply(entry_id, SettingValue::Bool(next));
        window.refresh();
    })
}

/// Footer: a green status dot plus the save outcome and a `config.toml`
/// badge on the left, `Close` with an Esc hint chip on the right.
fn settings_footer(state: &SettingsState) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let style = &tokens.type_.row_subtitle;
    let (status, color) = if let Some(err) = state.last_error() {
        (err, tokens.color.danger)
    } else if state.last_saved() {
        ("Changes saved".to_string(), tokens.color.success)
    } else {
        (
            "Changes save automatically".to_string(),
            tokens.color.text_tertiary,
        )
    };
    let dot_color = if state.last_error().is_some() {
        tokens.color.danger
    } else {
        tokens.color.success
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(layout.spacing[2]))
        .h(px(layout.footer_height))
        .px(px(layout.spacing[3]))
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
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded(px(3.0))
                        .bg(gpui_color(dot_color)),
                )
                .child(
                    div()
                        .text_size(px(style.size))
                        .font_weight(FontWeight(style.weight as f32))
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
                .font_weight(FontWeight(style.weight as f32))
                .text_color(gpui_color(tokens.color.text_secondary))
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
        let mut cx = TestAppContext::single();
        let (store, dir) = temp_store("window");
        let options = cx.update(|cx| settings_window_options(cx));
        let view = SettingsView::new(store);
        assert_eq!(view.background(), Tokens::get().color.window_tint);
        assert_eq!(gpui_color(view.background()), gpui::rgba(0x060A_16B8));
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
    fn sidebar_step_reaches_every_core_and_feature_page() {
        let (state, dir) = state_in("step-sidebar");
        let total = SettingsPage::ALL.len() + FeaturePage::ALL.len();
        for _ in 0..total {
            state.step_sidebar(1);
        }
        assert_eq!(
            state.model_snapshot().feature,
            FeaturePage::ALL.last().copied(),
            "Arrow Down must reach the very last feature page"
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
    fn history_top_bar_renders_with_clickable_arrows() {
        let (state, dir) = state_in("history-topbar");
        state.select_page(SettingsPage::Launcher);
        let _ = settings_top_bar(&state);
        assert!(state.history_back());
        let _ = settings_top_bar(&state);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
