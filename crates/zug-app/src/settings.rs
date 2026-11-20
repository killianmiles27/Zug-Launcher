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
    div, px, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window,
};
use zug_config::{
    entries_for_page, entry_by_id, ConfigStore, SettingKind, SettingValue, SettingsModel,
    SettingsPage, SETTING_ENTRIES,
};
use zug_search::{ItemKind, SearchItem};
use zug_ui::{Rgba, Tokens};

use crate::gpui_color;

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
}

impl SettingsState {
    /// State over `store`'s current snapshot, registered for live reload:
    /// any later external edit or programmatic save syncs the model.
    pub fn new(store: Arc<ConfigStore>) -> Self {
        let model = Arc::new(RwLock::new(SettingsModel::new(store.snapshot().app)));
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

    /// Selects a sidebar page.
    pub fn select_page(&self, page: SettingsPage) {
        self.model
            .write()
            .expect("settings model lock")
            .select_page(page);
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

/// The full Settings window: search header, sidebar + pane, footer.
///
/// The liquid-glass surface ([`crate::glass::glass_root`]) already paints
/// the window tint, rim, sheen, radius, and outer border; this shell adds
/// no second background or border of its own, so the glass backdrop shines
/// cleanly through the whole window.
pub fn settings_shell(state: &SettingsState) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    div()
        .flex()
        .flex_col()
        .size_full()
        .rounded(px(layout.window_radius))
        .child(settings_search_header(state))
        .child(divider_bar(&tokens))
        .child(
            div()
                .flex()
                .flex_row()
                .flex_1()
                .overflow_hidden()
                .child(settings_sidebar(state))
                .child(
                    div()
                        .w(px(hairline(tokens)))
                        .h_full()
                        .bg(gpui_color(tokens.color.divider)),
                )
                .child(settings_pane(state)),
        )
        .child(divider_bar(&tokens))
        .child(settings_footer(state))
}

/// One 1 px horizontal divider used between the Settings window regions.
fn divider_bar(tokens: &Tokens) -> impl IntoElement {
    div()
        .h(px(hairline(tokens)))
        .bg(gpui_color(tokens.color.divider))
}

/// Search header: the Zug glyph, a rounded search box, and the page
/// count plus an Esc hint chip on the right.
fn settings_search_header(state: &SettingsState) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let input = &tokens.type_.search_input;
    let model = state.model_snapshot();
    let (text, color) = if model.query.is_empty() {
        ("Search settings…".to_string(), tokens.color.text_tertiary)
    } else {
        (model.query.clone(), tokens.color.text_primary)
    };
    let tag_style = &tokens.type_.type_tag;
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.search_bar_height))
        .px(px(layout.spacing[3]))
        .child(crate::ui_root::zug_glyph(layout.logo_size))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_1()
                .h(px(32.0))
                .px(px(layout.spacing[2]))
                .rounded(px(layout.row_radius))
                .border(px(hairline(&tokens)))
                .border_color(gpui_color(tokens.color.kbd_border))
                .bg(gpui_color(tokens.color.kbd_bg))
                .child(
                    div()
                        .text_size(px(input.size))
                        .font_weight(FontWeight(input.weight as f32))
                        .text_color(gpui_color(color))
                        .truncate()
                        .child(text),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(tag_style.size))
                .font_weight(FontWeight(tag_style.weight as f32))
                .text_color(gpui_color(tokens.color.text_tertiary))
                .child(format!("{} pages", SettingsPage::ALL.len())),
        )
        .child(crate::ui_root::kbd_chip("Esc"))
}

/// The sidebar: all eleven pages with a glyph beside every title; the
/// selected page uses `accent_soft`, unselected rows hover with
/// `row_hover`, and while searching every page with matches wears a
/// count badge. A 1 px divider separates the core pages
/// (`General`..`About`) from the feature group (`AI`..`Extensions`).
/// Rows run 30 px tall with a 2 px gap so all eleven pages fit inside
/// the 474 px window without clipping.
pub fn settings_sidebar(state: &SettingsState) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let model = state.model_snapshot();
    let title_style = &tokens.type_.row_title;
    let tag_style = &tokens.type_.type_tag;
    let searching = !model.query.trim().is_empty();
    let hits = if searching {
        zug_config::search_entries(&model.query)
    } else {
        Vec::new()
    };
    let mut sidebar = div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .w(px(layout.spacing[4] * 8.0))
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[1]))
        .overflow_hidden();
    for page in SettingsPage::ALL {
        let selected = page == model.page;
        let count = hits.iter().filter(|entry| entry.page == page).count();
        let mut item = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout.spacing[1]))
            .h(px(30.0))
            .px(px(layout.spacing[2]))
            .rounded(px(layout.row_radius))
            .child(crate::icons::settings_page_icon(page, selected))
            .child(
                div()
                    .flex_1()
                    .text_size(px(title_style.size))
                    .font_weight(FontWeight(title_style.weight as f32))
                    .text_color(gpui_color(if selected {
                        tokens.color.text_primary
                    } else {
                        tokens.color.text_secondary
                    }))
                    .truncate()
                    .child(page.title().to_string()),
            );
        if selected {
            item = item.bg(gpui_color(tokens.color.accent_soft));
        } else {
            item = item.hover(|style| style.bg(gpui_color(tokens.color.row_hover)));
        }
        if searching && count > 0 {
            item = item.child(
                div()
                    .px(px(layout.spacing[1]))
                    .py(px(layout.spacing[0]))
                    .rounded(px(layout.row_radius))
                    .bg(gpui_color(tokens.color.tag_bg))
                    .text_size(px(tag_style.size))
                    .font_weight(FontWeight(tag_style.weight as f32))
                    .text_color(gpui_color(tokens.color.tag_text))
                    .child(count.to_string()),
            );
        }
        sidebar = sidebar.child(item);
        if page == SettingsPage::About {
            sidebar = sidebar.child(
                div()
                    .h(px(hairline(&tokens)))
                    .bg(gpui_color(tokens.color.divider)),
            );
        }
    }
    sidebar
}

/// The pane: page header, info line (info-only pages), then the
/// visible entries with their bound values inside a grouped card.
pub fn settings_pane(state: &SettingsState) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let model = state.model_snapshot();
    let visible = model.visible_entries();
    let searching = !model.query.trim().is_empty();
    let mut pane = div()
        .flex()
        .flex_col()
        .flex_1()
        .px(px(layout.spacing[3]))
        .py(px(layout.spacing[2]))
        .overflow_hidden()
        .child(
            div()
                .text_size(px(tokens.type_.search_input.size))
                .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                .text_color(gpui_color(tokens.color.text_primary))
                .child(if searching {
                    "Search results".to_string()
                } else {
                    model.page.title().to_string()
                }),
        )
        .child(
            div()
                .h(px(hairline(&tokens)))
                .bg(gpui_color(tokens.color.divider))
                .my(px(layout.spacing[1])), 
        );
    if !searching {
        if let Some(info) = page_info(model.page) {
            pane = pane.child(pane_note(info));
        }
        if model.page == SettingsPage::About {
            pane = pane.child(diagnostics_panel());
        }
    }
    if visible.is_empty() {
        let message = if searching {
            format!("No settings match {:?}", model.query)
        } else {
            "No editable settings on this page".to_string()
        };
        return pane.child(
            div().flex().items_center().justify_center().flex_1().child(
                div()
                    .text_size(px(tokens.type_.row_subtitle.size))
                    .font_weight(FontWeight(tokens.type_.row_subtitle.weight as f32))
                    .text_color(gpui_color(tokens.color.text_secondary))
                    .child(message),
            ),
        );
    }
    // The grouped card: one rounded container with 1 px divider lines
    // between rows, like the Raycast Settings groups.
    let mut card = div()
        .flex()
        .flex_col()
        .rounded(px(layout.row_radius))
        .border(px(hairline(&tokens)))
        .border_color(gpui_color(tokens.color.divider))
        .bg(gpui_color(tokens.color.kbd_bg))
        .overflow_hidden();
    let mut index = 0_usize;
    let mut first = true;
    if !searching && model.page == SettingsPage::General {
        card = card_push(card, &mut first, autostart_row(state));
    }
    let mut current_page: Option<SettingsPage> = None;
    for entry in &visible {
        if searching && current_page != Some(entry.page) {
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
        index += 1;
    }
    pane.child(card)
}

/// Appends `row` to the grouped card, inserting a 1 px divider before
/// every row but the first.
fn card_push(
    card: gpui::Div,
    first: &mut bool,
    row: impl IntoElement,
) -> gpui::Div {
    let tokens = Tokens::get();
    let card = if *first {
        *first = false;
        card
    } else {
        card.child(
            div()
                .h(px(hairline(&tokens)))
                .bg(gpui_color(tokens.color.divider)),
        )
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
        .gap(px(tokens.layout.spacing[2]))
        .h(px(tokens.layout.row_height + tokens.layout.spacing[1]))
        .px(px(tokens.layout.spacing[2]))
        .child(
            div()
                .flex_1()
                .text_size(px(tokens.type_.row_title.size))
                .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                .text_color(gpui_color(tokens.color.text_primary))
                .truncate()
                .child("Open at Login"),
        )
        .child(
            div()
                .flex_shrink_0()
                .px(px(10.0))
                .py(px(tokens.layout.spacing[0]))
                .rounded(px(6.0))
                .border(px(hairline(&tokens)))
                .border_color(gpui_color(tokens.color.kbd_border))
                .bg(gpui_color(tokens.color.kbd_bg))
                .text_size(px(tokens.type_.type_tag.size))
                .font_weight(FontWeight(tokens.type_.type_tag.weight as f32))
                .text_color(gpui_color(tokens.color.text_primary))
                .child(label),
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
        .child(
            div()
                .text_size(px(tokens.type_.row_title.size))
                .font_weight(FontWeight(tokens.type_.row_title.weight as f32))
                .text_color(gpui_color(tokens.color.text_primary))
                .truncate()
                .child(entry.title.to_string()),
        )
        .child(
            div()
                .text_size(px(tokens.type_.row_subtitle.size))
                .font_weight(FontWeight(tokens.type_.row_subtitle.weight as f32))
                .text_color(gpui_color(tokens.color.text_secondary))
                .truncate()
                .child(entry.description.to_string()),
        );
    let row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.row_height + layout.spacing[1]))
        .px(px(layout.spacing[2]))
        .child(left);
    let row = if entry.key.kind() == SettingKind::Bool {
        let on = matches!(model.value_text(entry).as_str(), "On");
        row.child(bool_toggle(entry, on, state, index))
    } else {
        row.child(
            div()
                .flex_shrink_0()
                .px(px(10.0))
                .py(px(layout.spacing[0]))
                .rounded(px(6.0))
                .border(px(hairline(&tokens)))
                .border_color(gpui_color(tokens.color.kbd_border))
                .bg(gpui_color(tokens.color.kbd_bg))
                .text_size(px(tag_style.size))
                .font_weight(FontWeight(tag_style.weight as f32))
                .text_color(gpui_color(tokens.color.text_primary))
                .child(model.value_text(entry)),
        )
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
        track
            .justify_end()
            .bg(gpui_color(tokens.color.accent))
    } else {
        track
            .justify_start()
            .bg(gpui_color(tokens.color.kbd_bg))
            .border(px(hairline(&tokens)))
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
        ("Saved to config.toml".to_string(), tokens.color.success)
    } else {
        ("Live reload".to_string(), tokens.color.text_secondary)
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
                )
                .child(crate::ui_root::kbd_chip("config.toml")),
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
        assert_eq!(state.visible_entries().len(), 5, "General page by default");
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
}
