//! Desktop views for Browser integration, Games Launcher, Screenshots OCR,
//! Quick Look, and Drag Out.
//!
//! Four live desktop surfaces plus one overlay, each a thin view layer over a
//! crate that already owns the behaviour:
//!
//! | View | Wraps | State | Renderer |
//! |---|---|---|---|
//! | Browser Integration | [`zug_win::browser`] | [`BrowserViewState`] | [`render_browser_view`] |
//! | Games Launcher | [`zug_win::games`] | [`GamesViewState`] | [`render_games_view`] |
//! | Screenshots OCR | [`zug_win::screenshots`] | [`ScreenshotsViewState`] | [`render_screenshots_view`] |
//! | File Quick Look | [`zug_index::preview`] | [`QuickLookState`] | [`render_quick_look_overlay`] |
//! | Drag Files Out | [`zug_index::drag`] | [`begin_file_drag`] | — (mouse gesture) |
//!
//! ## What lives here (and what does not)
//!
//! The state structs own only *view* state: the loaded rows, the query, the
//! active mode/platform tab and the selected index. Every row, filter and
//! side effect still comes from the wrapped crate: filtering goes through
//! [`zug_win::games::search`] / [`zug_win::screenshots::ScreenshotIndex::search`]
//! (so ranking stays in `zug-search`), and activation calls the crate's own
//! entry point ([`zug_win::games::launch_game`],
//! [`zug_index::actions::run_action`], [`zug_index::drag::begin_drag`]), which
//! are already `skip_if_dry_run`-gated in `zug-platform`. In lab every action
//! therefore records an intent in the dry-run log and touches nothing
//! (AGENTS.md §2.4).
//!
//! ## Keyboard and click actions
//!
//! [`handle_key`](BrowserViewState::handle_key) style methods take the raw
//! [`gpui::Keystroke`] and read the shared mappings in `desktop_shell`
//! ([`map_subview_key`](crate::desktop_shell::map_subview_key) first, then
//! [`map_key_down`](crate::desktop_shell::map_key_down)), so these views agree
//! with every other sub-view: `Esc` leaves, `Enter` activates, `↑`/`↓`/`Home`/
//! `End`/`PgUp`/`PgDn` move the selection, `←`/`→` cycle the mode/platform
//! tab, and printable keys edit the query.
//!
//! Clicks never call into the shell directly: they queue a stable action id
//! through [`desktop_shell::emit_ui_action`], which the view layer drains with
//! [`desktop_shell::take_ui_actions`]:
//!
//! * `desktop-subview-back` — leave the view (same as `Esc`),
//! * `desktop-subview-click:<idx>` — select + activate row `idx`,
//! * `desktop-browser-mode:<slug>` — set the browser mode tab,
//! * `desktop-games-platform:<slug>` — set the games platform tab,
//! * `desktop-screenshots-copy:<idx>` — copy screenshot OCR text,
//! * `desktop-screenshots-reveal:<idx>` — reveal the screenshot in Explorer,
//! * `desktop-quicklook-close` — close the Quick Look overlay,
//! * `desktop-quicklook-drag` — start the drag for the previewed file.
//!
//! ## Rendering contract
//!
//! Every colour comes from [`zug_ui::active_palette`] and every radius, size
//! and spacing from [`Tokens::get`] (AGENTS.md §8). The renderers follow the
//! `ui_subviews` chrome exactly — 56 px top bar (back chip, Archivo input,
//! mono match badge), a 40 px `rail` footer with mono keycaps, `accent_soft` +
//! `accent_border` selection — so a media view never looks like a different
//! app. The lab/standalone entry points ([`render_browser_view`] and friends)
//! attach no handlers and are pixel-identical to their `*_interactive`
//! variants, which only add click handlers when a desktop state is present.

use std::io;
use std::path::Path;
use std::sync::Arc;

use gpui::{
    div, px, AnyElement, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Stateful,
    StatefulInteractiveElement, Styled,
};
use zug_index::drag::{self, DragPayload};
use zug_index::entry::{EntryKind, FileEntry};
use zug_index::preview::{preview_for, PreviewKind, QuickLookPreview};
use zug_lab::LabAppState;
use zug_ui::{active_palette, Rgba, Tokens};
use zug_win::browser::{self, BrowserEntry};
use zug_win::games::{self, GameEntry, GameLauncher};
use zug_win::screenshots::{self, ScreenshotEntry, ScreenshotIndex};

use crate::icons::UiIcon;
use crate::{desktop_shell, glass, gpui_color, icons};

// ── Shared chrome (the same shapes `ui_subviews` paints) ──

/// 1 px at the active palette's grid (`[lint].grid`, 4 px).
fn hairline_px() -> f32 {
    glass::hairline_thickness()
}

/// 1 px horizontal rule in the active palette's `divider` colour.
fn hairline() -> impl IntoElement {
    crate::ui_root::divider()
}

/// 1 px vertical rule in the active palette's `divider` colour.
fn vertical_hairline(height_px: f32) -> impl IntoElement {
    crate::ui_root::v_divider(height_px)
}

/// A token colour at `opacity`, for quiet chrome that still clears the
/// 4.5:1 text floor on `rail`/`kbd_bg`.
fn softened(color: Rgba, opacity: f32) -> gpui::Hsla {
    let hsla: gpui::Hsla = gpui_color(color).into();
    hsla.opacity(opacity)
}

/// Embedded SVG tinted from the active palette.
fn palette_icon(icon: UiIcon, size_px: f32, color: Rgba) -> impl IntoElement {
    gpui::svg()
        .path(icons::ui_icon_path(icon))
        .size(px(size_px))
        .flex_shrink()
        .text_color(gpui_color(color))
}

/// Crisp JetBrains Mono keycap (`radii.control`, `kbd_bg`/`kbd_border`).
fn mono_keycap(label: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let palette = active_palette();
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .min_w(px(20.0))
        .h(px(20.0))
        .px(px(tokens.layout.spacing[0]))
        .rounded(px(tokens.radii.control))
        .bg(gpui_color(palette.kbd_bg))
        .border(px(hairline_px()))
        .border_color(gpui_color(palette.kbd_border))
        .font_family(tokens.type_.family_mono.clone())
        .text_size(px(11.0))
        .font_weight(FontWeight(500.0))
        .text_color(softened(palette.ink, 0.80))
        .child(label.to_owned())
}

/// `"1 match"` / `"12 matches"` — the badge never says `"1 matches"`.
fn match_badge_label(count: usize, noun: &str) -> String {
    if count == 1 {
        return format!("1 {noun}");
    }
    if let Some(stem) = noun.strip_suffix('y') {
        return format!("{count} {stem}ies");
    }
    let needs_es = noun.ends_with('s') || noun.ends_with("ch") || noun.ends_with('x');
    let plural = if needs_es {
        format!("{noun}es")
    } else {
        format!("{noun}s")
    };
    format!("{count} {plural}")
}

/// Mono match-count badge (`"12 matches"`), keycap styling.
fn match_badge(label: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let palette = active_palette();
    div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .h(px(tokens.layout.min_hit_target))
        .px(px(tokens.layout.spacing[1]))
        .rounded(px(tokens.radii.control))
        .bg(gpui_color(palette.kbd_bg))
        .border(px(hairline_px()))
        .border_color(gpui_color(palette.kbd_border))
        .font_family(tokens.type_.family_mono.clone())
        .text_size(px(tokens.type_.section_header.size))
        .font_weight(FontWeight(500.0))
        .text_color(softened(palette.ink, 0.80))
        .child(label.to_owned())
}

/// Thin accent caret in `accent_focus`.
fn caret() -> impl IntoElement {
    crate::ui_root::caret()
}

/// Queues one view action for the shell to drain.
fn queue_action(action: String) {
    desktop_shell::emit_ui_action(&action);
}

/// Whether a render attaches the desktop click handlers.
fn interactive(desktop_state: &Option<Arc<LabAppState>>) -> bool {
    desktop_state.is_some()
}

/// `← Back` chip: 5 px radius, `palette.surface`, 1 px border.
fn back_chip(enabled: bool) -> Stateful<Div> {
    let tokens = Tokens::get();
    let palette = active_palette();
    let chip = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(tokens.layout.spacing[0]))
        .h(px(tokens.layout.min_hit_target))
        .px(px(tokens.layout.spacing[1]))
        .rounded(px(tokens.radii.control))
        .bg(gpui_color(palette.surface))
        .border(px(hairline_px()))
        .border_color(gpui_color(palette.border))
        .id("desktop-subview-back")
        .child(palette_icon(UiIcon::ArrowLeft, 14.0, palette.muted))
        .child(
            div()
                .font_family(tokens.type_.family.clone())
                .text_size(px(tokens.type_.section_header.size))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(palette.muted))
                .child("Back"),
        );
    if !enabled {
        return chip;
    }
    chip.hover(|style| style.bg(gpui_color(palette.row_hover)))
        .on_click(|_, _, _| queue_action("desktop-subview-back".to_owned()))
}

/// ONE 56 px top bar: back chip, Archivo input with caret, mono badge.
fn top_bar(placeholder: &str, query: &str, badge_label: &str, enabled: bool) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let input = &tokens.type_.search_input;
    let (text, color) = if query.is_empty() {
        (placeholder.to_owned(), palette.muted)
    } else {
        (query.to_owned(), palette.ink)
    };
    let text_div = div()
        .font_family(tokens.type_.family.clone())
        .text_size(px(input.size))
        .font_weight(FontWeight(input.weight as f32))
        .text_color(gpui_color(color))
        .truncate()
        .child(text);
    let input_row = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden();
    // Caret leads the placeholder, trails a typed query (same as the root bar).
    let input_row = if query.is_empty() {
        input_row.child(caret()).child(text_div)
    } else {
        input_row.child(text_div).child(caret())
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.search_bar_height))
        .px(px(layout.spacing[3]))
        .child(back_chip(enabled))
        .child(input_row)
        .child(match_badge(badge_label))
}

/// 40 px footer on `palette.rail`: view/count left, primary action plus mono
/// keycaps right. The caller paints the 1 px divider above it.
fn footer(icon: UiIcon, left_text: String, primary_label: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let subtitle = &tokens.type_.row_subtitle;
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(layout.spacing[2]))
        .h(px(layout.footer_height))
        .px(px(layout.spacing[3]))
        .bg(gpui_color(palette.rail))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(layout.spacing[1]))
                .child(palette_icon(icon, 14.0, palette.muted))
                .child(
                    div()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(subtitle.size))
                        .font_weight(FontWeight(subtitle.weight as f32))
                        .text_color(softened(palette.ink, 0.72))
                        .truncate()
                        .child(left_text),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .gap(px(layout.spacing[1]))
                .child(
                    div()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(tokens.type_.type_tag.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(palette.ink))
                        .child(primary_label.to_owned()),
                )
                .child(mono_keycap("\u{21B5}"))
                .child(
                    div()
                        .px(px(layout.spacing[0]))
                        .child(vertical_hairline(14.0)),
                )
                .child(
                    div()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(tokens.type_.type_tag.size))
                        .font_weight(FontWeight(500.0))
                        .text_color(softened(palette.ink, 0.72))
                        .child("Back"),
                )
                .child(mono_keycap("Esc")),
        )
}

/// Empty state: Archivo headline plus quiet Archivo guidance.
fn empty_guidance(title: &str, body: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let palette = active_palette();
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(tokens.layout.spacing[1]))
        .text_center()
        .child(
            div()
                .font_family(tokens.type_.family.clone())
                .text_size(px(16.0))
                .font_weight(FontWeight(600.0))
                .text_color(gpui_color(palette.ink))
                .child(title.to_owned()),
        )
        .child(
            div()
                .font_family(tokens.type_.family.clone())
                .text_size(px(tokens.type_.row_subtitle.size))
                .font_weight(FontWeight(400.0))
                .text_color(gpui_color(palette.muted))
                .child(body.to_owned()),
        )
}

/// Centred empty state filling the body area.
fn empty_body(title: &str, body: &str) -> AnyElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    div()
        .flex()
        .flex_1()
        .min_h(px(0.0))
        .items_center()
        .justify_center()
        .px(px(layout.spacing[4]))
        .py(px(layout.spacing[2]))
        .child(empty_guidance(title, body))
        .into_any_element()
}

/// Selection + hover chrome shared by every list row.
fn row_chrome(mut row: Div, selected: bool) -> Div {
    let palette = active_palette();
    let tokens = Tokens::get();
    row = row.rounded(px(tokens.radii.card)).border(px(hairline_px()));
    if selected {
        row.bg(gpui_color(palette.accent_soft))
            .border_color(gpui_color(palette.accent_border))
    } else {
        // Invisible accent border keeps every row the same box size.
        let clear: gpui::Hsla = gpui_color(palette.accent_border).into();
        row.border_color(clear.opacity(0.0))
            .hover(|style| style.bg(gpui_color(palette.row_hover)))
    }
}

/// Attaches the shared row handler when the shell is interactive; the id
/// keeps the row hit-testable either way.
fn with_row_click(
    row: Div,
    id: (&'static str, usize),
    action: String,
    enabled: bool,
) -> Stateful<Div> {
    let row = row.id(id);
    if !enabled {
        return row;
    }
    row.on_click(move |_, _, _| queue_action(action.clone()))
}

/// Mono `tag_bg` chip (`PNG`, `Steam`, `Tab`).
fn tag_chip(label: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    div()
        .flex_shrink_0()
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[0]))
        .rounded(px(tokens.radii.control))
        .bg(gpui_color(palette.tag_bg))
        .font_family(tokens.type_.family_mono.clone())
        .text_size(px(11.0))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(palette.tag_text))
        .child(label.to_owned())
}

/// One mode/platform pill (`All`, `Tabs`, `Steam`).
fn mode_pill(
    label: &str,
    action: String,
    index: usize,
    active: bool,
    enabled: bool,
) -> Stateful<Div> {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let bg = if active {
        gpui_color(palette.accent_soft)
    } else {
        gpui_color(palette.tag_bg)
    };
    let border = if active {
        gpui_color(palette.accent_border)
    } else {
        gpui_color(palette.accent_soft)
    };
    let ink = if active {
        gpui_color(palette.ink)
    } else {
        gpui_color(palette.muted)
    };
    let pill = div()
        .flex_shrink_0()
        .h(px(tokens.layout.min_hit_target))
        .px(px(layout.spacing[2]))
        .flex()
        .items_center()
        .rounded(px(tokens.radii.control))
        .bg(bg)
        .border(px(hairline_px()))
        .border_color(border)
        .font_family(tokens.type_.family.clone())
        .text_size(px(tokens.type_.type_tag.size))
        .font_weight(FontWeight(500.0))
        .text_color(ink)
        .id(("media-mode-pill", index))
        .child(label.to_owned());
    if !enabled {
        return pill;
    }
    pill.on_click(move |_, _, _| queue_action(action.clone()))
}

/// A row of mode/platform pills the caller fills with [`mode_pill`]s.
fn mode_bar() -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[1]))
        .px(px(layout.spacing[2]))
        .py(px(layout.spacing[1]))
        .flex_shrink_0()
}

/// Clamps `selection` into `0..len` (and to `0` for an empty list).
fn clamped(selection: usize, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        selection.min(len - 1)
    }
}

/// Moves `index` by `delta`, clamped to the list (pure, so every view's
/// selection arithmetic is tested once).
fn move_index(index: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let max = (len - 1) as isize;
    (index.min(len - 1) as isize + delta).clamp(0, max) as usize
}

/// Lowercase query terms (whitespace split); an empty query has none.
fn query_terms(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(|term| term.to_ascii_lowercase())
        .collect()
}

/// Whether every term appears in `haystacks` (case-insensitive AND).
fn matches_terms(terms: &[String], haystacks: &[&str]) -> bool {
    terms.iter().all(|term| {
        haystacks
            .iter()
            .any(|haystack| haystack.to_ascii_lowercase().contains(term.as_str()))
    })
}

/// Appends typed text to a query.
fn push_query_text(query: &mut String, text: &str) {
    query.push_str(text);
}

/// Removes the last character of a query; whether anything was removed.
fn pop_query_char(query: &mut String) -> bool {
    query.pop().is_some()
}

// ── Browser Integration (wraps `zug_win::browser`) ──

/// Which browser source the view is showing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BrowserMode {
    /// Open tabs from the extension snapshot.
    #[default]
    Tabs,
    /// Bookmarks read from the Chromium `Bookmarks` JSON.
    Bookmarks,
    /// History read from a `History` SQLite snapshot.
    History,
}

impl BrowserMode {
    /// Every mode in tab order.
    pub const ALL: [Self; 3] = [Self::Tabs, Self::Bookmarks, Self::History];

    /// Pill label (`Tabs`, `Bookmarks`, `History`).
    pub fn label(self) -> &'static str {
        match self {
            Self::Tabs => "Tabs",
            Self::Bookmarks => "Bookmarks",
            Self::History => "History",
        }
    }

    /// Stable action/config slug (`tabs`, `bookmarks`, `history`).
    pub fn slug(self) -> &'static str {
        match self {
            Self::Tabs => "tabs",
            Self::Bookmarks => "bookmarks",
            Self::History => "history",
        }
    }

    /// Parses a slug back into a mode (`None` for anything else).
    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|mode| mode.slug() == slug.trim().to_ascii_lowercase())
    }

    /// The search-bar placeholder for this mode.
    pub fn placeholder(self) -> &'static str {
        match self {
            Self::Tabs => "Search browser tabs\u{2026}",
            Self::Bookmarks => "Search browser bookmarks\u{2026}",
            Self::History => "Search browser history\u{2026}",
        }
    }

    /// Row-noun for the match badge (`tab`, `bookmark`, `entry`).
    pub fn noun(self) -> &'static str {
        match self {
            Self::Tabs => "tab",
            Self::Bookmarks => "bookmark",
            Self::History => "entry",
        }
    }

    /// Footer verb: a tab is focused, a bookmark/history entry is opened.
    pub fn action_label(self) -> &'static str {
        match self {
            Self::Tabs => "Focus",
            Self::Bookmarks | Self::History => "Open",
        }
    }

    /// Chip on the right of a row (`Tab`, `Bookmark`, `History`).
    pub fn chip(self) -> &'static str {
        match self {
            Self::Tabs => "Tab",
            Self::Bookmarks => "Bookmark",
            Self::History => "History",
        }
    }

    /// Empty-state headline while nothing is loaded.
    pub fn empty_title(self) -> &'static str {
        match self {
            Self::Tabs => "No browser tabs",
            Self::Bookmarks => "No bookmarks yet",
            Self::History => "No browsing history",
        }
    }

    /// Empty-state guidance while nothing is loaded.
    pub fn empty_body(self) -> &'static str {
        match self {
            Self::Tabs => "Open a tab in Chrome or Edge with the Zug extension connected.",
            Self::Bookmarks => "Bookmarks appear here once the browser bridge has read them.",
            Self::History => "History appears here once the browser bridge has read it.",
        }
    }

    /// Next/previous mode, wrapping at both ends.
    fn cycled(self, delta: isize) -> Self {
        let index = Self::ALL
            .iter()
            .position(|mode| *mode == self)
            .unwrap_or_default() as isize;
        let len = Self::ALL.len() as isize;
        let next = (index + delta).rem_euclid(len);
        Self::ALL[next as usize]
    }
}

/// What activating the browser view asks the shell to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrowserAction {
    /// Leave the view (`Esc` / the back chip).
    Back,
    /// Open (or, for a tab, focus) this entry.
    Open {
        /// The entry to open.
        entry: BrowserEntry,
        /// `true` for tabs: the bridge focuses the existing tab instead of
        /// opening a second copy of the URL.
        focus: bool,
    },
}

impl BrowserAction {
    /// Performs the action (dry-run gated in lab).
    pub fn execute(&self) -> io::Result<()> {
        match self {
            Self::Back => Ok(()),
            Self::Open { entry, .. } => open_browser_entry(entry),
        }
    }
}

/// Live state for the Browser Integration view.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrowserViewState {
    /// Active mode tab.
    pub mode: BrowserMode,
    /// Open tabs from the extension snapshot.
    pub tabs: Vec<BrowserEntry>,
    /// Bookmarks from the Chromium `Bookmarks` JSON.
    pub bookmarks: Vec<BrowserEntry>,
    /// History rows (newest first).
    pub history: Vec<BrowserEntry>,
    /// Search query.
    pub query: String,
    /// Selected row in the *filtered* list.
    pub selection: usize,
}

impl BrowserViewState {
    /// An empty view on the `Tabs` mode.
    pub fn new() -> Self {
        Self::default()
    }

    /// A view with every source already loaded.
    pub fn with_entries(
        tabs: Vec<BrowserEntry>,
        bookmarks: Vec<BrowserEntry>,
        history: Vec<BrowserEntry>,
    ) -> Self {
        Self {
            mode: BrowserMode::Tabs,
            tabs,
            bookmarks,
            history,
            query: String::new(),
            selection: 0,
        }
    }

    /// The loaded rows for the active mode, unfiltered.
    pub fn entries(&self) -> &[BrowserEntry] {
        match self.mode {
            BrowserMode::Tabs => &self.tabs,
            BrowserMode::Bookmarks => &self.bookmarks,
            BrowserMode::History => &self.history,
        }
    }

    /// Replaces the tabs from an extension snapshot (`browser::read_message`
    /// yields these `{title, url}` rows).
    pub fn set_tabs(&mut self, tabs: Vec<BrowserEntry>) {
        self.tabs = tabs;
        self.clamp_selection();
    }

    /// Loads bookmarks through [`zug_win::browser::bookmarks`] (nested folders
    /// included) and returns how many rows are now loaded.
    pub fn load_bookmarks_json(&mut self, json: &str) -> Result<usize, String> {
        let entries = browser::bookmarks(json).map_err(|err| err.to_string())?;
        let count = entries.len();
        self.bookmarks = entries;
        self.clamp_selection();
        Ok(count)
    }

    /// Loads history through [`zug_win::browser::read_history`] (it copies the
    /// database and its WAL files into a private temp dir first) and returns
    /// how many rows are now loaded.
    pub fn load_history(&mut self, path: &Path, limit: u32) -> Result<usize, String> {
        let entries = browser::read_history(path, limit).map_err(|err| err.to_string())?;
        let count = entries.len();
        self.history = entries;
        self.clamp_selection();
        Ok(count)
    }

    /// The rows of the active mode that match the query, best order preserved.
    pub fn filtered(&self) -> Vec<BrowserEntry> {
        let terms = query_terms(&self.query);
        self.entries()
            .iter()
            .filter(|entry| terms.is_empty() || matches_terms(&terms, &[&entry.title, &entry.url]))
            .cloned()
            .collect()
    }

    /// The selected row of the filtered list.
    pub fn selected(&self) -> Option<BrowserEntry> {
        let rows = self.filtered();
        rows.get(clamped(self.selection, rows.len())).cloned()
    }

    /// Selected index clamped into the filtered list.
    pub fn selected_index(&self) -> usize {
        clamped(self.selection, self.filtered().len())
    }

    /// Switches the mode tab and resets the selection.
    pub fn set_mode(&mut self, mode: BrowserMode) {
        if self.mode != mode {
            self.mode = mode;
            self.selection = 0;
        }
    }

    /// Sets the query and resets the selection to the best hit.
    pub fn set_query(&mut self, query: &str) {
        if self.query != query {
            self.query = query.to_owned();
            self.selection = 0;
        }
    }

    /// Appends typed text to the query.
    pub fn push_text(&mut self, text: &str) {
        push_query_text(&mut self.query, text);
        self.selection = 0;
    }

    /// Removes the last query character (query editing always re-ranks).
    pub fn pop_char(&mut self) -> bool {
        let popped = pop_query_char(&mut self.query);
        if popped {
            self.selection = 0;
        }
        popped
    }

    /// Moves the selection by `delta`, clamped.
    pub fn move_selection(&mut self, delta: isize) {
        self.selection = move_index(self.selection, delta, self.filtered().len());
    }

    /// Jumps the selection to the first (`0`) or last (`usize::MAX`) row.
    pub fn select_edge(&mut self, edge: usize) {
        let len = self.filtered().len();
        self.selection = clamped(edge, len);
    }

    /// Cycles the mode tab (the `←`/`→` chords).
    pub fn cycle_mode(&mut self, delta: isize) {
        self.set_mode(self.mode.cycled(delta));
    }

    /// Keeps the selection inside the current filtered list.
    pub fn clamp_selection(&mut self) {
        self.selection = clamped(self.selection, self.filtered().len());
    }

    /// The action `Enter` would run for the current selection.
    pub fn activate(&self) -> Option<BrowserAction> {
        self.selected().map(|entry| BrowserAction::Open {
            entry,
            focus: self.mode == BrowserMode::Tabs,
        })
    }

    /// Reads one keystroke through the shared sub-view mappings.
    ///
    /// Returns the action the shell should run (`None` means the view
    /// consumed the key: the query, the mode tab or the selection changed).
    pub fn handle_key(&mut self, keystroke: &gpui::Keystroke) -> Option<BrowserAction> {
        if let Some(subview) = desktop_shell::map_subview_key(keystroke) {
            use desktop_shell::SubviewKeyAction as Key;
            match subview {
                Key::SecondaryActivate => return self.activate(),
                Key::Left => self.cycle_mode(-1),
                Key::Right => self.cycle_mode(1),
                Key::Home => self.select_edge(0),
                Key::End => self.select_edge(usize::MAX),
                Key::PageUp => self.move_selection(-(desktop_shell::SUBVIEW_PAGE_ROWS)),
                Key::PageDown => self.move_selection(desktop_shell::SUBVIEW_PAGE_ROWS),
                Key::SelectAll | Key::NewItem | Key::PreviousItem => {}
            }
            return None;
        }
        use crate::desktop_shell::DesktopKeyAction as Key;
        match desktop_shell::map_key_down(keystroke) {
            Key::Escape => Some(BrowserAction::Back),
            Key::Activate => self.activate(),
            Key::Up | Key::ShiftTab => {
                self.move_selection(-1);
                None
            }
            Key::Down => {
                self.move_selection(1);
                None
            }
            Key::Backspace => {
                self.pop_char();
                None
            }
            Key::Type(text) => {
                self.push_text(&text);
                None
            }
            Key::CloseLauncher
            | Key::QuickAi
            | Key::ToggleActions
            | Key::OpenSettings
            | Key::ToggleFavorite
            | Key::JumpTo(_)
            | Key::Ignore => None,
        }
    }
}

/// Opens (or focuses) a browser entry through `ShellExecuteW`.
///
/// Dry-run gated by [`zug_platform::run_system_command`]: lab records the
/// intent and never launches anything.
pub fn open_browser_entry(entry: &BrowserEntry) -> io::Result<()> {
    let url = entry.url.trim();
    if url.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "browser entry has no URL",
        ));
    }
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "browser entry URL must use http:// or https://",
        ));
    }
    zug_platform::run_system_command(url, "")
}

/// One browser row: source icon, Archivo title, mono URL, mode chip.
fn browser_row(
    entry: &BrowserEntry,
    mode: BrowserMode,
    selected: bool,
    index: usize,
    enabled: bool,
) -> Stateful<Div> {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let title_style = &tokens.type_.row_title;
    // A tab with no title (a fresh blank tab) still needs a label.
    let title = if entry.title.trim().is_empty() {
        entry.url.clone()
    } else {
        entry.title.clone()
    };
    let icon_color = if selected {
        palette.accent
    } else {
        palette.muted
    };
    let row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.row_height))
        .px(px(layout.spacing[2]))
        .child(palette_icon(UiIcon::Link, 16.0, icon_color))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .child(
                    div()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(title_style.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(palette.ink))
                        .child(title),
                )
                .child(
                    div()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family(tokens.type_.family_mono.clone())
                        .text_size(px(11.5))
                        .font_weight(FontWeight(400.0))
                        .text_color(softened(palette.ink, 0.72))
                        .child(entry.url.clone()),
                ),
        )
        .child(tag_chip(mode.chip()));
    with_row_click(
        row_chrome(row, selected),
        ("browser-row", index),
        format!("desktop-subview-click:{index}"),
        enabled,
    )
}

/// Browser Integration view (lab/standalone: no click handlers).
pub fn render_browser_view(state: &BrowserViewState) -> impl IntoElement {
    render_browser_view_interactive(state, None)
}

/// Browser Integration view with desktop click handlers.
pub fn render_browser_view_interactive(
    state: &BrowserViewState,
    desktop_state: Option<Arc<LabAppState>>,
) -> impl IntoElement {
    let enabled = interactive(&desktop_state);
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let mode = state.mode;
    let rows = state.filtered();
    let count = rows.len();
    let badge = match_badge_label(count, mode.noun());
    let top_bar = top_bar(mode.placeholder(), &state.query, &badge, enabled);

    let mut tabs = mode_bar();
    for (index, candidate) in BrowserMode::ALL.iter().enumerate() {
        tabs = tabs.child(mode_pill(
            candidate.label(),
            format!("desktop-browser-mode:{}", candidate.slug()),
            index,
            *candidate == mode,
            enabled,
        ));
    }

    let body: AnyElement = if rows.is_empty() {
        if state.query.is_empty() {
            empty_body(mode.empty_title(), mode.empty_body())
        } else {
            empty_body(
                "No matching browser rows",
                "Try a shorter word, or switch to another tab above.",
            )
        }
    } else {
        let selected = clamped(state.selection, count);
        let mut list = div()
            .id("browser-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .gap(px(2.0))
            .px(px(layout.spacing[1]))
            .py(px(layout.spacing[1]))
            .overflow_y_scroll();
        for (index, entry) in rows.iter().enumerate() {
            list = list.child(browser_row(entry, mode, index == selected, index, enabled));
        }
        list.into_any_element()
    };

    let left_text = format!("Browser \u{00B7} {} \u{00B7} {badge}", mode.label());
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(top_bar)
        .child(hairline())
        .child(tabs)
        .child(hairline())
        .child(body)
        .child(hairline())
        .child(footer(UiIcon::Link, left_text, mode.action_label()))
}

// ── Games Launcher (wraps `zug_win::games`) ──

/// What activating the games view asks the shell to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GamesAction {
    /// Leave the view (`Esc`).
    Back,
    /// Launch this game (dry-run gated in lab).
    Launch(Box<GameEntry>),
}

impl GamesAction {
    /// Performs the action (dry-run safe).
    pub fn execute(&self) -> io::Result<()> {
        match self {
            Self::Back => Ok(()),
            Self::Launch(game) => launch_game_entry(game),
        }
    }
}

/// Live state for the Games Launcher view.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GamesViewState {
    /// Every installed game, sorted by title (stable, launcher-independent).
    pub games: Vec<GameEntry>,
    /// Active platform tab (`None` = `All`).
    pub platform: Option<GameLauncher>,
    /// Search query.
    pub query: String,
    /// Selected row in the *filtered* list.
    pub selection: usize,
}

impl GamesViewState {
    /// An empty view on the `All` platform tab.
    pub fn new() -> Self {
        Self::default()
    }

    /// A view over `games`, sorted by title so the list never depends on
    /// discovery order.
    pub fn with_games(games: Vec<GameEntry>) -> Self {
        let mut state = Self::new();
        state.set_games(games);
        state
    }

    /// Replaces the catalog (sorted by lowercase title, then id).
    pub fn set_games(&mut self, mut games: Vec<GameEntry>) {
        games.sort_by(|left, right| {
            left.title
                .to_ascii_lowercase()
                .cmp(&right.title.to_ascii_lowercase())
                .then_with(|| left.id.cmp(&right.id))
        });
        self.games = games;
        if let Some(platform) = self.platform {
            if !self.games.iter().any(|game| game.launcher == platform) {
                self.platform = None;
            }
        }
        self.clamp_selection();
    }

    /// The platforms present in the catalog, alphabetically (pill order).
    pub fn platforms(&self) -> Vec<GameLauncher> {
        let mut platforms: Vec<GameLauncher> = Vec::new();
        for game in &self.games {
            if !platforms.contains(&game.launcher) {
                platforms.push(game.launcher);
            }
        }
        platforms.sort_by_key(|launcher| launcher.as_str());
        platforms
    }

    /// The platform pills in order: `All`, then every platform present.
    pub fn platform_tabs(&self) -> Vec<Option<GameLauncher>> {
        let mut tabs = vec![None];
        tabs.extend(self.platforms().into_iter().map(Some));
        tabs
    }

    /// The active platform pill index in [`Self::platform_tabs`].
    pub fn platform_index(&self) -> usize {
        let tabs = self.platform_tabs();
        tabs.iter()
            .position(|tab| *tab == self.platform)
            .unwrap_or_default()
    }

    /// The games of the active platform that match the query.
    ///
    /// A non-empty query ranks through [`zug_win::games::search`] (the
    /// WINT-03 export), so launcher keywords (`steam`, `epic`, `xbox`) and
    /// aliases (the deep link) match exactly like the root catalog.
    pub fn filtered(&self) -> Vec<GameEntry> {
        let restricted: Vec<GameEntry> = self
            .games
            .iter()
            .filter(|game| {
                self.platform
                    .is_none_or(|platform| game.launcher == platform)
            })
            .cloned()
            .collect();
        if self.query.trim().is_empty() {
            return restricted;
        }
        games::search(&self.query, &restricted)
            .into_iter()
            .filter_map(|scored| game_by_id(&restricted, &scored.item.id))
            .cloned()
            .collect()
    }

    /// The selected game of the filtered list.
    pub fn selected(&self) -> Option<GameEntry> {
        let rows = self.filtered();
        rows.get(clamped(self.selection, rows.len())).cloned()
    }

    /// Selected index clamped into the filtered list.
    pub fn selected_index(&self) -> usize {
        clamped(self.selection, self.filtered().len())
    }

    /// Switches the platform tab and resets the selection.
    pub fn set_platform(&mut self, platform: Option<GameLauncher>) {
        if self.platform != platform {
            self.platform = platform;
            self.selection = 0;
        }
    }

    /// Sets the query and resets the selection to the best hit.
    pub fn set_query(&mut self, query: &str) {
        if self.query != query {
            self.query = query.to_owned();
            self.selection = 0;
        }
    }

    /// Appends typed text to the query.
    pub fn push_text(&mut self, text: &str) {
        push_query_text(&mut self.query, text);
        self.selection = 0;
    }

    /// Removes the last query character.
    pub fn pop_char(&mut self) -> bool {
        let popped = pop_query_char(&mut self.query);
        if popped {
            self.selection = 0;
        }
        popped
    }

    /// Moves the selection by `delta`, clamped.
    pub fn move_selection(&mut self, delta: isize) {
        self.selection = move_index(self.selection, delta, self.filtered().len());
    }

    /// Jumps the selection to the first (`0`) or last (`usize::MAX`) row.
    pub fn select_edge(&mut self, edge: usize) {
        let len = self.filtered().len();
        self.selection = clamped(edge, len);
    }

    /// Cycles the platform tab (`←`/`→`) over `All` + every platform present.
    pub fn cycle_platform(&mut self, delta: isize) {
        let tabs = self.platform_tabs();
        if tabs.is_empty() {
            return;
        }
        let index = self.platform_index() as isize;
        let next = (index + delta).rem_euclid(tabs.len() as isize);
        self.set_platform(tabs[next as usize]);
    }

    /// Keeps the selection inside the current filtered list.
    pub fn clamp_selection(&mut self) {
        self.selection = clamped(self.selection, self.filtered().len());
    }

    /// The action `Enter` would run for the current selection.
    pub fn activate(&self) -> Option<GamesAction> {
        self.selected()
            .map(|game| GamesAction::Launch(Box::new(game)))
    }

    /// Reads one keystroke through the shared sub-view mappings.
    pub fn handle_key(&mut self, keystroke: &gpui::Keystroke) -> Option<GamesAction> {
        if let Some(subview) = desktop_shell::map_subview_key(keystroke) {
            use desktop_shell::SubviewKeyAction as Key;
            match subview {
                Key::SecondaryActivate => return self.activate(),
                Key::Left => self.cycle_platform(-1),
                Key::Right => self.cycle_platform(1),
                Key::Home => self.select_edge(0),
                Key::End => self.select_edge(usize::MAX),
                Key::PageUp => self.move_selection(-(desktop_shell::SUBVIEW_PAGE_ROWS)),
                Key::PageDown => self.move_selection(desktop_shell::SUBVIEW_PAGE_ROWS),
                Key::SelectAll | Key::NewItem | Key::PreviousItem => {}
            }
            return None;
        }
        use crate::desktop_shell::DesktopKeyAction as Key;
        match desktop_shell::map_key_down(keystroke) {
            Key::Escape => Some(GamesAction::Back),
            Key::Activate => self.activate(),
            Key::Up | Key::ShiftTab => {
                self.move_selection(-1);
                None
            }
            Key::Down => {
                self.move_selection(1);
                None
            }
            Key::Backspace => {
                self.pop_char();
                None
            }
            Key::Type(text) => {
                self.push_text(&text);
                None
            }
            Key::CloseLauncher
            | Key::QuickAi
            | Key::ToggleActions
            | Key::OpenSettings
            | Key::ToggleFavorite
            | Key::JumpTo(_)
            | Key::Ignore => None,
        }
    }
}

/// Looks a game up by its search-row id (`game:<entry id>`).
fn game_by_id<'a>(games: &'a [GameEntry], search_id: &str) -> Option<&'a GameEntry> {
    let id = search_id.strip_prefix("game:")?;
    games.iter().find(|game| game.id == id)
}

/// Launches a game through [`zug_win::games::launch_game`] (dry-run gated).
pub fn launch_game_entry(game: &GameEntry) -> io::Result<()> {
    games::launch_game(game)
}

/// One game row: gamepad glyph, Archivo title, mono install dir, platform
/// badge.
fn game_row(game: &GameEntry, selected: bool, index: usize, enabled: bool) -> Stateful<Div> {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let title_style = &tokens.type_.row_title;
    let icon_color = if selected {
        palette.accent
    } else {
        palette.muted
    };
    // The install dir is the useful "where is this" line; MSIX entries have
    // none, so fall back to the launcher-native app id.
    let subtitle = if game.install_dir.trim().is_empty() {
        format!("{} \u{00B7} {}", game.launcher.as_str(), game.app_id)
    } else {
        game.install_dir.clone()
    };
    let row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.row_height))
        .px(px(layout.spacing[2]))
        .child(palette_icon(UiIcon::Gamepad, 16.0, icon_color))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .child(
                    div()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(title_style.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(palette.ink))
                        .child(game.title.clone()),
                )
                .child(
                    div()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family(tokens.type_.family_mono.clone())
                        .text_size(px(11.5))
                        .font_weight(FontWeight(400.0))
                        .text_color(softened(palette.ink, 0.72))
                        .child(subtitle),
                ),
        )
        .child(tag_chip(game.launcher.as_str()));
    with_row_click(
        row_chrome(row, selected),
        ("games-row", index),
        format!("desktop-subview-click:{index}"),
        enabled,
    )
}

/// Games Launcher view (lab/standalone: no click handlers).
pub fn render_games_view(state: &GamesViewState) -> impl IntoElement {
    render_games_view_interactive(state, None)
}

/// Games Launcher view with desktop click handlers.
pub fn render_games_view_interactive(
    state: &GamesViewState,
    desktop_state: Option<Arc<LabAppState>>,
) -> impl IntoElement {
    let enabled = interactive(&desktop_state);
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let rows = state.filtered();
    let count = rows.len();
    let badge = match_badge_label(count, "game");
    let top_bar = top_bar("Search games\u{2026}", &state.query, &badge, enabled);

    let platform_tabs = state.platform_tabs();
    let active_platform = state.platform_index();
    let mut tabs = mode_bar();
    for (index, tab) in platform_tabs.iter().enumerate() {
        let (label, slug) = match tab {
            Some(platform) => (platform.as_str(), platform.slug()),
            None => ("All", "all"),
        };
        tabs = tabs.child(mode_pill(
            label,
            format!("desktop-games-platform:{slug}"),
            index,
            index == active_platform,
            enabled,
        ));
    }

    let body: AnyElement = if rows.is_empty() {
        if state.query.is_empty() {
            if state.games.is_empty() {
                empty_body(
                    "No games installed",
                    "Install a Steam, Epic, GOG or Xbox game, then reopen this view.",
                )
            } else {
                empty_body(
                    "No games on this platform",
                    "Switch back to All, or pick another launcher above.",
                )
            }
        } else {
            empty_body(
                "No matching games",
                "Try a shorter title, or the launcher name (steam, epic, gog, xbox).",
            )
        }
    } else {
        let selected = clamped(state.selection, count);
        let mut list = div()
            .id("games-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .gap(px(2.0))
            .px(px(layout.spacing[1]))
            .py(px(layout.spacing[1]))
            .overflow_y_scroll();
        for (index, game) in rows.iter().enumerate() {
            list = list.child(game_row(game, index == selected, index, enabled));
        }
        list.into_any_element()
    };

    let platform_label = match state.platform {
        Some(platform) => platform.as_str().to_owned(),
        None => "All platforms".to_owned(),
    };
    let left_text = format!("Games \u{00B7} {platform_label} \u{00B7} {badge}");
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(top_bar)
        .child(hairline())
        .child(tabs)
        .child(hairline())
        .child(body)
        .child(hairline())
        .child(footer(UiIcon::Gamepad, left_text, "Launch"))
}

// ── Screenshots OCR Search (wraps `zug_win::screenshots`) ──

/// What activating the screenshots view asks the shell to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScreenshotsAction {
    /// Leave the view (`Esc`).
    Back,
    /// Copy the extracted text (`Enter`).
    CopyText {
        /// File the text came from.
        name: String,
        /// The OCR text (already trimmed).
        text: String,
    },
    /// Reveal the screenshot in Explorer (`Ctrl+Enter`).
    Reveal {
        /// Full path of the screenshot.
        path: String,
    },
}

impl ScreenshotsAction {
    /// Performs the action (dry-run safe).
    pub fn execute(&self) -> Result<(), String> {
        match self {
            Self::Back => Ok(()),
            Self::CopyText { text, .. } => {
                if copy_extracted_text(text) {
                    Ok(())
                } else {
                    Err("nothing to copy".to_owned())
                }
            }
            Self::Reveal { path } => {
                reveal_path(path)?;
                Ok(())
            }
        }
    }
}

/// Live state for the Screenshots OCR Search view.
#[derive(Clone, Debug, Default)]
pub struct ScreenshotsViewState {
    /// Indexed screenshots plus their OCR text.
    pub index: ScreenshotIndex,
    /// User-profile root the paths are built from.
    pub profile: String,
    /// Search query (file name *and* OCR text).
    pub query: String,
    /// Selected row in the *filtered* list.
    pub selection: usize,
}

impl ScreenshotsViewState {
    /// A view over `index`, resolving paths from `profile`.
    pub fn new(index: ScreenshotIndex, profile: impl Into<String>) -> Self {
        Self {
            index,
            profile: profile.into(),
            query: String::new(),
            selection: 0,
        }
    }

    /// The crate's fixture index (`screenshot-2026-01-02.png` with OCR text
    /// `logout error stack overflow`, `snip-deploy-flow.png`).
    pub fn fixture() -> Self {
        Self::new(screenshots::fixture_index(), r"C:\Users\dev")
    }

    /// Replaces the index (a re-scan) and keeps the selection valid.
    pub fn set_index(&mut self, index: ScreenshotIndex) {
        self.index = index;
        self.clamp_selection();
    }

    /// Re-runs OCR over the whole index with `provider` (the crate seam:
    /// [`zug_win::screenshots::FakeOcr`] in tests, `WindowsMediaOcr` live).
    pub fn run_ocr(&mut self, provider: &dyn screenshots::OcrProvider) {
        self.index.run_ocr(provider);
    }

    /// The rows matching the query, ranked by `zug-search`.
    ///
    /// An empty query lists every entry (the ranker excludes file-tree rows
    /// for an empty query, which is correct for the root catalog but would
    /// hide the whole list here), so the view is never blank on open.
    pub fn filtered(&self) -> Vec<ScreenshotEntry> {
        if self.query.trim().is_empty() {
            return self.index.entries.clone();
        }
        self.index
            .search(&self.query, &self.profile)
            .into_iter()
            .filter_map(|scored| screenshot_by_id(&self.index.entries, &scored.item.id))
            .cloned()
            .collect()
    }

    /// The selected screenshot.
    pub fn selected(&self) -> Option<ScreenshotEntry> {
        let rows = self.filtered();
        rows.get(clamped(self.selection, rows.len())).cloned()
    }

    /// Selected index clamped into the filtered list.
    pub fn selected_index(&self) -> usize {
        clamped(self.selection, self.filtered().len())
    }

    /// The extracted text of the selected screenshot (`None` when OCR found
    /// nothing, so the caller can show an honest empty state).
    pub fn selected_text(&self) -> Option<String> {
        let text = self.selected()?.ocr_text.trim().to_owned();
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }

    /// Sets the query and resets the selection to the best hit.
    pub fn set_query(&mut self, query: &str) {
        if self.query != query {
            self.query = query.to_owned();
            self.selection = 0;
        }
    }

    /// Appends typed text to the query.
    pub fn push_text(&mut self, text: &str) {
        push_query_text(&mut self.query, text);
        self.selection = 0;
    }

    /// Removes the last query character.
    pub fn pop_char(&mut self) -> bool {
        let popped = pop_query_char(&mut self.query);
        if popped {
            self.selection = 0;
        }
        popped
    }

    /// Moves the selection by `delta`, clamped.
    pub fn move_selection(&mut self, delta: isize) {
        self.selection = move_index(self.selection, delta, self.filtered().len());
    }

    /// Jumps the selection to the first (`0`) or last (`usize::MAX`) row.
    pub fn select_edge(&mut self, edge: usize) {
        let len = self.filtered().len();
        self.selection = clamped(edge, len);
    }

    /// Keeps the selection inside the current filtered list.
    pub fn clamp_selection(&mut self) {
        self.selection = clamped(self.selection, self.filtered().len());
    }

    /// Full path of `entry` under the profile's `Pictures` folder.
    pub fn path_of(&self, entry: &ScreenshotEntry) -> String {
        screenshot_path(&self.profile, entry)
    }

    /// The action `Enter` would run: copy the extracted text.
    pub fn activate(&self) -> Option<ScreenshotsAction> {
        let entry = self.selected()?;
        let text = entry.ocr_text.trim().to_owned();
        if text.is_empty() {
            return Some(ScreenshotsAction::Reveal {
                path: self.path_of(&entry),
            });
        }
        Some(ScreenshotsAction::CopyText {
            name: entry.name,
            text,
        })
    }

    /// The action `Ctrl+Enter` would run: reveal the file in Explorer.
    pub fn secondary_activate(&self) -> Option<ScreenshotsAction> {
        let entry = self.selected()?;
        Some(ScreenshotsAction::Reveal {
            path: self.path_of(&entry),
        })
    }

    /// Reads one keystroke through the shared sub-view mappings.
    pub fn handle_key(&mut self, keystroke: &gpui::Keystroke) -> Option<ScreenshotsAction> {
        if let Some(subview) = desktop_shell::map_subview_key(keystroke) {
            use desktop_shell::SubviewKeyAction as Key;
            match subview {
                Key::SecondaryActivate => return self.secondary_activate(),
                Key::Left | Key::Right => {}
                Key::Home => self.select_edge(0),
                Key::End => self.select_edge(usize::MAX),
                Key::PageUp => self.move_selection(-(desktop_shell::SUBVIEW_PAGE_ROWS)),
                Key::PageDown => self.move_selection(desktop_shell::SUBVIEW_PAGE_ROWS),
                Key::SelectAll | Key::NewItem | Key::PreviousItem => {}
            }
            return None;
        }
        use crate::desktop_shell::DesktopKeyAction as Key;
        match desktop_shell::map_key_down(keystroke) {
            Key::Escape => Some(ScreenshotsAction::Back),
            Key::Activate => self.activate(),
            Key::Up | Key::ShiftTab => {
                self.move_selection(-1);
                None
            }
            Key::Down => {
                self.move_selection(1);
                None
            }
            Key::Backspace => {
                self.pop_char();
                None
            }
            Key::Type(text) => {
                self.push_text(&text);
                None
            }
            Key::CloseLauncher
            | Key::QuickAi
            | Key::ToggleActions
            | Key::OpenSettings
            | Key::ToggleFavorite
            | Key::JumpTo(_)
            | Key::Ignore => None,
        }
    }
}

/// Looks a screenshot up by its search-row id (`screenshot:<name>`).
fn screenshot_by_id<'a>(
    entries: &'a [ScreenshotEntry],
    search_id: &str,
) -> Option<&'a ScreenshotEntry> {
    let name = search_id.strip_prefix("screenshot:")?;
    entries.iter().find(|entry| entry.name == name)
}

/// `{profile}\Pictures\{folder}\{name}` (the same path
/// [`ScreenshotEntry::search_item`] reports).
pub fn screenshot_path(profile: &str, entry: &ScreenshotEntry) -> String {
    format!(
        "{}\\Pictures\\{}\\{}",
        profile.trim_end_matches(['\\', '/']),
        entry.folder,
        entry.name
    )
}

/// Copies extracted screenshot text to the clipboard (dry-run safe: lab
/// records the intent and touches no clipboard).
pub fn copy_extracted_text(text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return false;
    }
    if zug_platform::skip_if_dry_run(
        "SetClipboardText",
        format!("copy screenshot OCR text ({} chars)", text.chars().count()),
    ) {
        return true;
    }
    #[cfg(windows)]
    {
        clipboard_win::set_clipboard_string(text).is_ok()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Reveals `path` in Explorer through the FILE-08 `reveal-in-explorer` plan
/// (dry-run gated).
pub fn reveal_path(path: &str) -> Result<zug_index::FileActionPlan, String> {
    let entry = FileEntry::new(path, EntryKind::File, 0);
    zug_index::run_action(zug_index::ACTION_REVEAL, &entry)?
        .ok_or_else(|| "reveal is not available for this file".to_owned())
}

/// One screenshot row: file glyph, Archivo name, mono folder, extension chip.
fn screenshot_row(
    entry: &ScreenshotEntry,
    selected: bool,
    index: usize,
    enabled: bool,
) -> Stateful<Div> {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let title_style = &tokens.type_.row_title;
    let icon_color = if selected {
        palette.accent
    } else {
        palette.muted
    };
    let extension = entry
        .name
        .rsplit('.')
        .next()
        .filter(|ext| !ext.is_empty() && *ext != entry.name.as_str())
        .map(|ext| ext.to_ascii_uppercase())
        .unwrap_or_else(|| "IMG".to_owned());
    let subtitle = if entry.ocr_text.trim().is_empty() {
        format!("{} \u{00B7} no text recognized", entry.folder)
    } else {
        format!(
            "{} \u{00B7} {}",
            entry.folder,
            excerpt_of(&entry.ocr_text, SCREENSHOT_ROW_EXCERPT_CHARS)
        )
    };
    let row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.row_height))
        .px(px(layout.spacing[2]))
        .child(palette_icon(UiIcon::File, 16.0, icon_color))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .child(
                    div()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(title_style.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(palette.ink))
                        .child(entry.name.clone()),
                )
                .child(
                    div()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family(tokens.type_.family_mono.clone())
                        .text_size(px(11.5))
                        .font_weight(FontWeight(400.0))
                        .text_color(softened(palette.ink, 0.72))
                        .child(subtitle),
                ),
        )
        .child(tag_chip(&extension));
    with_row_click(
        row_chrome(row, selected),
        ("screenshots-row", index),
        format!("desktop-subview-click:{index}"),
        enabled,
    )
}

/// Characters of OCR text shown on one screenshot row.
const SCREENSHOT_ROW_EXCERPT_CHARS: usize = 64;

/// One-line excerpt of `text` at most `limit` characters (ellipsised).
fn excerpt_of(text: &str, limit: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= limit {
        return flat;
    }
    let mut out: String = flat.chars().take(limit.saturating_sub(1)).collect();
    out.push('\u{2026}');
    out
}

/// Right-hand screenshot preview: identity, extracted text and action hints.
fn screenshot_preview(
    entry: &ScreenshotEntry,
    profile: &str,
    enabled: bool,
    index: usize,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let header_style = &tokens.type_.section_header;
    let path = screenshot_path(profile, entry);
    let extension = entry
        .name
        .rsplit('.')
        .next()
        .map(|ext| ext.to_ascii_uppercase())
        .unwrap_or_else(|| "IMG".to_owned());
    let text = entry.ocr_text.trim();
    let (text_body, text_tag) = if text.is_empty() {
        (
            "No text recognized in this screenshot. Ctrl+Enter reveals the file.".to_owned(),
            "empty".to_owned(),
        )
    } else {
        (text.to_owned(), format!("{} chars", text.chars().count()))
    };
    let copy_action = format!("desktop-screenshots-copy:{index}");
    let reveal_action = format!("desktop-screenshots-reveal:{index}");
    let mut hint_row = div()
        .id("screenshot-actions")
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[1]))
        .px(px(layout.spacing[2]))
        .py(px(layout.spacing[1]))
        .child(mono_keycap("\u{21B5}"))
        .child(
            div()
                .font_family(tokens.type_.family.clone())
                .text_size(px(tokens.type_.type_tag.size))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(palette.ink))
                .child("Copy Text"),
        )
        .child(
            div()
                .px(px(layout.spacing[0]))
                .child(vertical_hairline(14.0)),
        )
        .child(mono_keycap("Ctrl+\u{21B5}"))
        .child(
            div()
                .font_family(tokens.type_.family.clone())
                .text_size(px(tokens.type_.type_tag.size))
                .font_weight(FontWeight(500.0))
                .text_color(softened(palette.ink, 0.72))
                .child("Reveal"),
        );
    if enabled {
        hint_row = hint_row
            .child(div().flex_1())
            .child(
                div()
                    .id("screenshot-copy-hit")
                    .px(px(layout.spacing[1]))
                    .rounded(px(tokens.radii.control))
                    .hover(|style| style.bg(gpui_color(palette.row_hover)))
                    .on_click(move |_, _, _| queue_action(copy_action.clone()))
                    .font_family(tokens.type_.family.clone())
                    .text_size(px(tokens.type_.type_tag.size))
                    .font_weight(FontWeight(500.0))
                    .text_color(gpui_color(palette.accent))
                    .child("Copy"),
            )
            .child(
                div()
                    .id("screenshot-reveal-hit")
                    .px(px(layout.spacing[1]))
                    .rounded(px(tokens.radii.control))
                    .hover(|style| style.bg(gpui_color(palette.row_hover)))
                    .on_click(move |_, _, _| queue_action(reveal_action.clone()))
                    .font_family(tokens.type_.family.clone())
                    .text_size(px(tokens.type_.type_tag.size))
                    .font_weight(FontWeight(500.0))
                    .text_color(gpui_color(palette.muted))
                    .child("Reveal"),
            );
    }
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .rounded(px(tokens.radii.card))
        .bg(gpui_color(palette.card))
        .border(px(hairline_px()))
        .border_color(gpui_color(palette.border))
        .overflow_hidden()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[2]))
                .px(px(layout.spacing[2]))
                .py(px(layout.spacing[1]))
                .child(palette_icon(UiIcon::Search, 16.0, palette.studio_slides))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(header_style.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(palette.muted))
                        .child("Preview"),
                )
                .child(tag_chip(&extension)),
        )
        .child(hairline())
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(layout.spacing[0]))
                .px(px(layout.spacing[2]))
                .py(px(layout.spacing[1]))
                .child(metadata_row("File Name", entry.name.clone(), false))
                .child(metadata_row("Folder", entry.folder.clone(), false))
                .child(metadata_row("Path", path, true)),
        )
        .child(hairline())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(layout.spacing[2]))
                .px(px(layout.spacing[2]))
                .py(px(layout.spacing[1]))
                .child(
                    div()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(header_style.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(palette.muted))
                        .child("Extracted text"),
                )
                .child(tag_chip(&text_tag)),
        )
        .child(
            div()
                .id("screenshot-preview-text")
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .px(px(layout.spacing[2]))
                .py(px(layout.spacing[1]))
                .overflow_y_scroll()
                .font_family(tokens.type_.family_mono.clone())
                .text_size(px(tokens.type_.row_subtitle.size))
                .font_weight(FontWeight(400.0))
                .text_color(gpui_color(palette.ink))
                .whitespace_normal()
                .child(text_body),
        )
        .child(hairline())
        .child(hint_row)
}

/// Quiet Archivo label left, value right (mono for paths and counts).
fn metadata_row(label: &str, value: String, mono: bool) -> impl IntoElement {
    let tokens = Tokens::get();
    let palette = active_palette();
    let label_style = &tokens.type_.section_header;
    let value_family = if mono {
        tokens.type_.family_mono.clone()
    } else {
        tokens.type_.family.clone()
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(tokens.layout.spacing[1]))
        .child(
            div()
                .flex_shrink_0()
                .font_family(tokens.type_.family.clone())
                .text_size(px(label_style.size))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(palette.muted))
                .child(label.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_right()
                .font_family(value_family)
                .text_size(px(tokens.type_.row_subtitle.size))
                .font_weight(FontWeight(400.0))
                .text_color(gpui_color(palette.ink))
                .truncate()
                .child(value),
        )
}

/// Screenshots OCR Search view (lab/standalone: no click handlers).
pub fn render_screenshots_view(state: &ScreenshotsViewState) -> impl IntoElement {
    render_screenshots_view_interactive(state, None)
}

/// Screenshots OCR Search view with desktop click handlers.
pub fn render_screenshots_view_interactive(
    state: &ScreenshotsViewState,
    desktop_state: Option<Arc<LabAppState>>,
) -> impl IntoElement {
    let enabled = interactive(&desktop_state);
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let rows = state.filtered();
    let count = rows.len();
    let badge = match_badge_label(count, "screenshot");
    let top_bar = top_bar(
        "Search screenshots (name or text)\u{2026}",
        &state.query,
        &badge,
        enabled,
    );

    let body: AnyElement = if rows.is_empty() {
        if state.index.entries.is_empty() {
            empty_body(
                "No screenshots indexed",
                "Take a screenshot with Win+Shift+S or the Snipping Tool to start.",
            )
        } else if state.query.is_empty() {
            empty_body(
                "No screenshots found",
                "The Pictures\\Screenshots and Snipping Tool folders are empty.",
            )
        } else {
            empty_body(
                "No screenshot matches",
                "Search runs over the file name and the text recognized inside it.",
            )
        }
    } else {
        let selected = clamped(state.selection, count);
        let mut list = div()
            .id("screenshots-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .gap(px(2.0))
            .px(px(layout.spacing[1]))
            .py(px(layout.spacing[1]))
            .overflow_y_scroll();
        for (index, entry) in rows.iter().enumerate() {
            list = list.child(screenshot_row(entry, index == selected, index, enabled));
        }
        let preview = rows
            .get(selected)
            .or_else(|| rows.first())
            .map(|entry| screenshot_preview(entry, &state.profile, enabled, selected));
        let mut split = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .w(px(layout.window_width * 0.42))
                    .min_h(px(0.0))
                    .child(list),
            );
        if let Some(preview) = preview {
            split = split
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(hairline_px()))
                        .h_full()
                        .bg(gpui_color(active_palette().divider)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .px(px(layout.spacing[1]))
                        .py(px(layout.spacing[1]))
                        .overflow_hidden()
                        .child(preview),
                );
        }
        split.into_any_element()
    };

    let left_text = format!("Screenshots \u{00B7} {badge} \u{00B7} OCR text");
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(top_bar)
        .child(hairline())
        .child(body)
        .child(hairline())
        .child(footer(UiIcon::Search, left_text, "Copy Text"))
}

// ── File Quick Look (wraps `zug_index::preview`) ──

/// Bytes of a file Quick Look reads for its header (dimensions, page count,
/// markdown/text excerpt).
pub const QUICK_LOOK_HEADER_BYTES: usize = 8 * 1024;

/// What a Quick Look keystroke asks the shell to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuickLookAction {
    /// Close the overlay (`Esc`).
    Close,
    /// Open the previewed file in its default app (`Enter`).
    OpenInApp {
        /// The previewed path.
        path: String,
    },
    /// Start the drag for the previewed file (`Ctrl+Enter`).
    BeginDrag {
        /// One-file drag payload.
        payload: DragPayload,
    },
}

/// Live state for the Quick Look overlay (FILE-07, `Ctrl+Y`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuickLookState {
    /// The resolved preview, or `None` while the overlay is closed.
    pub preview: Option<QuickLookPreview>,
    /// The file the preview belongs to.
    pub path: String,
}

impl QuickLookState {
    /// A closed overlay.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the overlay is showing.
    pub fn is_open(&self) -> bool {
        self.preview.is_some()
    }

    /// The preview, when open.
    pub fn preview(&self) -> Option<&QuickLookPreview> {
        self.preview.as_ref()
    }

    /// What kind of preview is showing.
    pub fn kind(&self) -> Option<PreviewKind> {
        self.preview.as_ref().map(|preview| preview.kind.clone())
    }

    /// Title (`File Name`) of the preview.
    pub fn title(&self) -> &str {
        self.preview
            .as_ref()
            .map(|preview| preview.title.as_str())
            .unwrap_or("")
    }

    /// Subtitle (`1920 × 1080 · 1.8 MB`) of the preview.
    pub fn subtitle(&self) -> &str {
        self.preview
            .as_ref()
            .map(|preview| preview.subtitle.as_str())
            .unwrap_or("")
    }

    /// Body text of the preview (excerpt / dimensions / handler hint).
    pub fn body(&self) -> &str {
        self.preview
            .as_ref()
            .map(|preview| preview.body.as_str())
            .unwrap_or("")
    }

    /// Opens `path` with its first [`QUICK_LOOK_HEADER_BYTES`] bytes; a file
    /// that cannot be read still previews by extension (the handler
    /// fallback), so a stale row never dead-ends.
    pub fn open_path(&mut self, path: &str) -> &QuickLookPreview {
        let header = read_header(path).unwrap_or_default();
        self.open_with_header(path, &header)
    }

    /// Opens `entry` (a File Search hit).
    pub fn open_entry(&mut self, entry: &FileEntry) -> &QuickLookPreview {
        let path = entry.path_string();
        self.open_path(&path)
    }

    /// Opens `path` with an already-read `header` (tests / cached reads).
    pub fn open_with_header(&mut self, path: &str, header: &[u8]) -> &QuickLookPreview {
        self.path = path.to_owned();
        self.preview = Some(preview_for(path, header));
        self.preview.as_ref().expect("preview was just assigned")
    }

    /// Closes the overlay and forgets the path.
    pub fn close(&mut self) {
        self.preview = None;
        self.path.clear();
    }

    /// Closes when open, opens when closed (`Ctrl+Y`).
    pub fn toggle_path(&mut self, path: &str) {
        if self.is_open() && self.path == path {
            self.close();
        } else {
            self.open_path(path);
        }
    }

    /// One-file drag payload for the previewed file.
    pub fn drag_payload(&self) -> Option<DragPayload> {
        if self.path.trim().is_empty() {
            return None;
        }
        Some(DragPayload::single(self.path.clone()))
    }

    /// Starts the drag for the previewed file (dry-run gated).
    pub fn begin_drag(&self) -> io::Result<DragPayload> {
        let payload = self
            .drag_payload()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "nothing to drag"))?;
        drag::begin_drag(&payload)?;
        Ok(payload)
    }

    /// Reads one keystroke: `Esc` closes, `Enter` opens, `Ctrl+Enter` drags.
    pub fn handle_key(&mut self, keystroke: &gpui::Keystroke) -> Option<QuickLookAction> {
        if !self.is_open() {
            return None;
        }
        if desktop_shell::is_secondary_activate(keystroke) {
            return self
                .drag_payload()
                .map(|payload| QuickLookAction::BeginDrag { payload });
        }
        use crate::desktop_shell::DesktopKeyAction as Key;
        match desktop_shell::map_key_down(keystroke) {
            Key::Escape => {
                self.close();
                Some(QuickLookAction::Close)
            }
            Key::Activate => Some(QuickLookAction::OpenInApp {
                path: self.path.clone(),
            }),
            _ => None,
        }
    }
}

/// The first [`QUICK_LOOK_HEADER_BYTES`] of `path`.
fn read_header(path: &str) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut header = Vec::new();
    file.take(QUICK_LOOK_HEADER_BYTES as u64)
        .read_to_end(&mut header)
        .ok()?;
    Some(header)
}

/// Builds the drag payload for `entries` (`None` for an empty selection).
pub fn drag_payload_for(entries: &[FileEntry]) -> Option<DragPayload> {
    if entries.is_empty() {
        return None;
    }
    Some(DragPayload::from_entries(entries))
}

/// Drag Files Out (FILE-09): builds the payload for `entries` and starts the
/// drag through [`zug_index::drag::begin_drag`].
///
/// Dry-run gated twice over: the payload is pure and `begin_drag` records
/// `CIDLData_CreateFromIDArray` + `SHDoDragDrop` in lab instead of hosting a
/// real `DoDragDrop` (AGENTS.md §2.4).
pub fn begin_file_drag(entries: &[FileEntry]) -> io::Result<DragPayload> {
    let payload = drag_payload_for(entries)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no files to drag"))?;
    drag::begin_drag(&payload)?;
    Ok(payload)
}

/// The kind chip shown in the Quick Look header (`IMAGE`, `MARKDOWN`, …).
fn preview_kind_label(kind: &PreviewKind) -> &'static str {
    match kind {
        PreviewKind::Image => "IMAGE",
        PreviewKind::SvgImage => "SVG",
        PreviewKind::Text => "TEXT",
        PreviewKind::Markdown => "MARKDOWN",
        PreviewKind::Pdf => "PDF",
        PreviewKind::Video => "VIDEO",
        PreviewKind::HandlerFallback => "PREVIEW",
    }
}

/// File Quick Look overlay (FILE-07): a centred card over a scrim, or an
/// empty element while closed.
///
/// The caller places it inside a `.relative()` container above the list, so
/// `Ctrl+Y` reveals the preview without unmounting File Search.
pub fn render_quick_look_overlay(state: &QuickLookState) -> AnyElement {
    render_quick_look_overlay_interactive(state, None)
}

/// [`render_quick_look_overlay`] with a click handler on the close chip.
pub fn render_quick_look_overlay_interactive(
    state: &QuickLookState,
    desktop_state: Option<Arc<LabAppState>>,
) -> AnyElement {
    let Some(preview) = state.preview() else {
        return div().into_any_element();
    };
    let enabled = interactive(&desktop_state);
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let title_style = &tokens.type_.row_title;
    let header_style = &tokens.type_.section_header;
    let body = if preview.body.trim().is_empty() {
        match preview.kind {
            PreviewKind::HandlerFallback => {
                "The system preview handler renders this file.".to_owned()
            }
            _ => "Nothing to preview.".to_owned(),
        }
    } else {
        preview.body.clone()
    };
    let kind_label = preview_kind_label(&preview.kind);

    let close_chip = {
        let chip = div()
            .id("quick-look-close")
            .flex()
            .flex_row()
            .items_center()
            .flex_shrink_0()
            .gap(px(layout.spacing[0]))
            .h(px(layout.min_hit_target))
            .px(px(layout.spacing[1]))
            .rounded(px(tokens.radii.control))
            .bg(gpui_color(palette.surface))
            .border(px(hairline_px()))
            .border_color(gpui_color(palette.border))
            .child(mono_keycap("Esc"))
            .child(
                div()
                    .font_family(tokens.type_.family.clone())
                    .text_size(px(header_style.size))
                    .font_weight(FontWeight(500.0))
                    .text_color(gpui_color(palette.muted))
                    .child("Close"),
            );
        if enabled {
            chip.hover(|style| style.bg(gpui_color(palette.row_hover)))
                .on_click(|_, _, _| queue_action("desktop-quicklook-close".to_owned()))
        } else {
            chip
        }
    };

    let mut footer_row = div()
        .id("quick-look-actions")
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[1]))
        .h(px(layout.footer_height))
        .px(px(layout.spacing[2]))
        .bg(gpui_color(palette.rail))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .font_family(tokens.type_.family.clone())
                .text_size(px(tokens.type_.row_subtitle.size))
                .font_weight(FontWeight(400.0))
                .text_color(softened(palette.ink, 0.72))
                .child(format!("Quick Look \u{00B7} {kind_label}")),
        )
        .child(mono_keycap("\u{21B5}"))
        .child(
            div()
                .font_family(tokens.type_.family.clone())
                .text_size(px(tokens.type_.type_tag.size))
                .font_weight(FontWeight(600.0))
                .text_color(gpui_color(palette.ink))
                .child("Open"),
        )
        .child(
            div()
                .px(px(layout.spacing[0]))
                .child(vertical_hairline(14.0)),
        )
        .child(mono_keycap("Ctrl+\u{21B5}"))
        .child(
            div()
                .font_family(tokens.type_.family.clone())
                .text_size(px(tokens.type_.type_tag.size))
                .font_weight(FontWeight(500.0))
                .text_color(softened(palette.ink, 0.72))
                .child("Drag"),
        );
    if enabled {
        footer_row = footer_row.child(div().w(px(layout.spacing[1]))).child(
            div()
                .id("quick-look-drag-hit")
                .px(px(layout.spacing[1]))
                .rounded(px(tokens.radii.control))
                .hover(|style| style.bg(gpui_color(palette.row_hover)))
                .on_click(|_, _, _| queue_action("desktop-quicklook-drag".to_owned()))
                .font_family(tokens.type_.family.clone())
                .text_size(px(tokens.type_.type_tag.size))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(palette.accent))
                .child("Start drag"),
        );
    }

    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
        .flex()
        .items_center()
        .justify_center()
        .px(px(layout.spacing[4]))
        .py(px(layout.spacing[4]))
        .bg(softened(palette.bg, 0.72))
        .child(
            div()
                .id("quick-look-card")
                .flex()
                .flex_col()
                .w_full()
                .max_w(px(520.0))
                .max_h(px(layout.window_height - layout.spacing[4] * 2.0))
                .rounded(px(tokens.radii.modal))
                .bg(gpui_color(palette.card))
                .border(px(hairline_px()))
                .border_color(gpui_color(palette.border))
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(layout.spacing[2]))
                        .px(px(layout.spacing[2]))
                        .py(px(layout.spacing[1]))
                        .child(palette_icon(UiIcon::File, 16.0, palette.studio_design))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .font_family(tokens.type_.family.clone())
                                        .text_size(px(title_style.size))
                                        .font_weight(FontWeight(600.0))
                                        .text_color(gpui_color(palette.ink))
                                        .child(preview.title.clone()),
                                )
                                .child(
                                    div()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .font_family(tokens.type_.family_mono.clone())
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight(400.0))
                                        .text_color(softened(palette.ink, 0.72))
                                        .child(preview.subtitle.clone()),
                                ),
                        )
                        .child(tag_chip(kind_label))
                        .child(close_chip),
                )
                .child(hairline())
                .child(
                    div()
                        .id("quick-look-body")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h(px(0.0))
                        .gap(px(layout.spacing[1]))
                        .px(px(layout.spacing[2]))
                        .py(px(layout.spacing[2]))
                        .overflow_y_scroll()
                        .child(
                            div()
                                .font_family(tokens.type_.family_mono.clone())
                                .text_size(px(tokens.type_.row_subtitle.size))
                                .font_weight(FontWeight(400.0))
                                .text_color(gpui_color(palette.ink))
                                .whitespace_normal()
                                .child(body),
                        )
                        .child(
                            div()
                                .font_family(tokens.type_.family_mono.clone())
                                .text_size(px(11.5))
                                .font_weight(FontWeight(400.0))
                                .text_color(softened(palette.ink, 0.72))
                                .whitespace_normal()
                                .child(state.path.clone()),
                        ),
                )
                .child(hairline())
                .child(footer_row),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Keystroke, Modifiers};
    use zug_win::screenshots::FakeOcr;

    // ── keystroke helpers (same shape as the `desktop_shell` tests) ──

    fn plain(key: &str) -> Keystroke {
        Keystroke {
            modifiers: Modifiers::none(),
            key: key.to_owned(),
            key_char: Some(key.to_owned()),
        }
    }

    fn ctrl(key: &str) -> Keystroke {
        Keystroke {
            modifiers: Modifiers {
                control: true,
                ..Default::default()
            },
            key: key.to_owned(),
            key_char: None,
        }
    }

    fn entry(title: &str, url: &str) -> BrowserEntry {
        BrowserEntry {
            title: title.to_owned(),
            url: url.to_owned(),
        }
    }

    fn tab_titles(rows: &[BrowserEntry]) -> Vec<String> {
        rows.iter().map(|row| row.title.clone()).collect()
    }

    fn game(id: &str, title: &str, launcher: GameLauncher) -> GameEntry {
        GameEntry::new(id, title, launcher, "", "", "0")
    }

    fn game_titles(rows: &[GameEntry]) -> Vec<String> {
        rows.iter().map(|row| row.title.clone()).collect()
    }

    /// Runs `body` with lab mode on (so every action is a dry run) and the
    /// dry-run log cleared, restoring both afterwards.
    fn with_lab<T>(body: impl FnOnce() -> T) -> T {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let out = body();
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior_flag);
        out
    }

    // ── shared helpers ──

    #[test]
    fn match_badge_labels_are_singular_for_one() {
        assert_eq!(match_badge_label(0, "game"), "0 games");
        assert_eq!(match_badge_label(1, "game"), "1 game");
        assert_eq!(match_badge_label(2, "screenshot"), "2 screenshots");
        assert_eq!(match_badge_label(1, "match"), "1 match");
        assert_eq!(match_badge_label(3, "entry"), "3 entries");
    }

    #[test]
    fn selection_arithmetic_is_clamped_at_both_ends() {
        assert_eq!(move_index(0, 0, 0), 0, "an empty list stays at 0");
        assert_eq!(move_index(0, -1, 3), 0);
        assert_eq!(move_index(0, 1, 3), 1);
        assert_eq!(move_index(2, 1, 3), 2);
        assert_eq!(move_index(9, -1, 3), 1, "a stale selection clamps first");
        assert_eq!(move_index(0, 8, 3), 2);
        assert_eq!(clamped(usize::MAX, 3), 2);
        assert_eq!(clamped(5, 0), 0);
        assert_eq!(clamped(0, 0), 0);
    }

    #[test]
    fn query_terms_are_case_insensitive_and_and_joined() {
        assert!(matches_terms(&query_terms("DOTA"), &["Dota 2"]));
        assert!(matches_terms(
            &query_terms("dota steam"),
            &["Dota 2", "Steam"]
        ));
        assert!(!matches_terms(
            &query_terms("dota xbox"),
            &["Dota 2", "Steam"]
        ));
        assert!(!matches_terms(&query_terms("nope"), &["Dota 2"]));
        assert_eq!(query_terms("  "), Vec::<String>::new());
        // A term may match the second haystack.
        assert!(matches_terms(&query_terms("epic"), &["Fortnite", "Epic"]));
    }

    // ── Browser Integration ──

    fn browser_state() -> BrowserViewState {
        BrowserViewState::with_entries(
            vec![
                entry("Raycast – Docs", "https://developers.raycast.com"),
                entry("Zug issues", "https://github.com/zug/issues"),
                entry("Blank tab", ""),
            ],
            vec![
                entry("Rust Book", "https://doc.rust-lang.org/book"),
                entry("GPUI", "https://gpui.rs"),
            ],
            vec![
                entry("HDR settings", "https://support.microsoft.com/hdr"),
                entry("Google Sheets", "https://docs.google.com/spreadsheets"),
            ],
        )
    }

    #[test]
    fn browser_modes_have_stable_labels_slugs_and_verbs() {
        assert_eq!(BrowserMode::ALL.len(), 3);
        assert_eq!(BrowserMode::default(), BrowserMode::Tabs);
        for mode in BrowserMode::ALL {
            assert_eq!(BrowserMode::from_slug(mode.slug()), Some(mode));
            assert_eq!(
                BrowserMode::from_slug(&mode.slug().to_uppercase()),
                Some(mode)
            );
            assert!(mode.placeholder().contains("Search browser"));
            assert!(!mode.empty_title().is_empty());
            assert!(!mode.empty_body().is_empty());
            assert!(!mode.chip().is_empty());
            assert!(!mode.noun().is_empty());
        }
        assert_eq!(BrowserMode::Tabs.action_label(), "Focus");
        assert_eq!(BrowserMode::Bookmarks.action_label(), "Open");
        assert_eq!(BrowserMode::History.action_label(), "Open");
        assert_eq!(BrowserMode::from_slug("nope"), None);
        // Cycling wraps in both directions.
        assert_eq!(BrowserMode::Tabs.cycled(-1), BrowserMode::History);
        assert_eq!(BrowserMode::History.cycled(1), BrowserMode::Tabs);
        assert_eq!(BrowserMode::Bookmarks.cycled(1), BrowserMode::History);
    }

    #[test]
    fn browser_mode_tabs_switch_the_list_and_reset_the_selection() {
        let mut state = browser_state();
        assert_eq!(state.filtered().len(), 3);
        state.selection = 2;
        state.set_mode(BrowserMode::Bookmarks);
        assert_eq!(tab_titles(&state.filtered()), ["Rust Book", "GPUI"]);
        assert_eq!(state.selection, 0, "a mode switch re-anchors the selection");
        state.set_mode(BrowserMode::History);
        assert_eq!(state.filtered().len(), 2);
        // `→` from History wraps to Tabs, `←` back to History.
        let _ = state.handle_key(&plain("right"));
        assert_eq!(state.mode, BrowserMode::Tabs);
        let _ = state.handle_key(&plain("left"));
        assert_eq!(state.mode, BrowserMode::History);
        // Clicking a pill queues the same state change.
        assert_eq!(
            BrowserMode::from_slug("bookmarks"),
            Some(BrowserMode::Bookmarks)
        );
        // Setting the same mode again keeps the selection.
        state.set_mode(BrowserMode::History);
        state.selection = 1;
        state.set_mode(BrowserMode::History);
        assert_eq!(state.selection, 1);
    }

    #[test]
    fn browser_filter_matches_title_and_url_with_and_semantics() {
        let mut state = browser_state();
        assert_eq!(state.filtered().len(), 3);
        state.set_query("zug");
        assert_eq!(tab_titles(&state.filtered()), ["Zug issues"]);
        // The URL is searched too.
        state.set_query("github");
        assert_eq!(tab_titles(&state.filtered()), ["Zug issues"]);
        state.set_mode(BrowserMode::Bookmarks);
        state.set_query("gpui");
        assert_eq!(tab_titles(&state.filtered()), ["GPUI"]);
        // Multiple terms must all match (title + url).
        state.set_mode(BrowserMode::History);
        state.set_query("sheets docs.google");
        assert_eq!(tab_titles(&state.filtered()), ["Google Sheets"]);
        state.set_query("sheets microsoft");
        assert!(state.filtered().is_empty());
        state.set_query("");
        assert_eq!(state.filtered().len(), 2);
    }

    #[test]
    fn browser_selection_moves_home_end_and_pages_within_the_filtered_rows() {
        let mut state = browser_state();
        state.set_query("https"); // every tab has a URL except the blank one
        assert_eq!(state.filtered().len(), 2);
        assert_eq!(state.selected_index(), 0);
        let _ = state.handle_key(&plain("down"));
        assert_eq!(state.selected_index(), 1);
        let _ = state.handle_key(&plain("down"));
        assert_eq!(state.selected_index(), 1, "clamped at the last row");
        let _ = state.handle_key(&plain("up"));
        assert_eq!(state.selected_index(), 0);
        let _ = state.handle_key(&plain("up"));
        assert_eq!(state.selected_index(), 0, "clamped at the first row");
        let _ = state.handle_key(&plain("end"));
        assert_eq!(state.selected_index(), 1);
        let _ = state.handle_key(&plain("home"));
        assert_eq!(state.selected_index(), 0);
        let _ = state.handle_key(&plain("pagedown"));
        assert_eq!(state.selected_index(), 1);
        let _ = state.handle_key(&ctrl("enter")); // secondary activation = activate
        assert_eq!(
            state.activate(),
            Some(BrowserAction::Open {
                entry: entry("Zug issues", "https://github.com/zug/issues"),
                focus: true,
            })
        );
    }

    #[test]
    fn browser_typing_and_backspace_edit_the_query() {
        let mut state = browser_state();
        state.push_text("z");
        state.push_text("u");
        assert_eq!(state.query, "zu");
        assert_eq!(tab_titles(&state.filtered()), ["Zug issues"]);
        assert!(state.pop_char());
        assert_eq!(state.query, "z");
        assert!(state.pop_char());
        assert!(!state.pop_char());
        assert_eq!(state.query, "");
        assert_eq!(state.filtered().len(), 3);
        // Typed characters land in the query through the shared mapping.
        let _ = state.handle_key(&plain("g"));
        assert_eq!(state.query, "g");
        assert_eq!(tab_titles(&state.filtered()), ["Zug issues"]);
        let _ = state.handle_key(&plain("backspace"));
        assert_eq!(state.query, "");
    }

    #[test]
    fn browser_enter_opens_and_escape_leaves() {
        let mut state = browser_state();
        let _ = state.handle_key(&plain("down"));
        assert_eq!(
            state.handle_key(&plain("enter")),
            Some(BrowserAction::Open {
                entry: entry("Zug issues", "https://github.com/zug/issues"),
                focus: true,
            })
        );
        state.set_mode(BrowserMode::Bookmarks);
        assert_eq!(
            state.handle_key(&plain("enter")),
            Some(BrowserAction::Open {
                entry: entry("Rust Book", "https://doc.rust-lang.org/book"),
                focus: false,
            })
        );
        assert_eq!(
            state.handle_key(&plain("escape")),
            Some(BrowserAction::Back)
        );
        // A blank tab still activates (its URL is the title fallback).
        state.set_mode(BrowserMode::Tabs);
        state.set_query("blank");
        assert!(state.activate().is_some());
    }

    #[test]
    fn browser_empty_state_has_no_activation() {
        let mut state = BrowserViewState::new();
        assert!(state.filtered().is_empty());
        assert_eq!(state.selected(), None);
        assert_eq!(state.activate(), None);
        assert_eq!(state.handle_key(&plain("down")), None);
        assert_eq!(state.selection, 0);
        state.selection = 7;
        state.clamp_selection();
        assert_eq!(state.selection, 0);
        assert_eq!(state.handle_key(&plain("enter")), None);
    }

    #[test]
    fn browser_open_and_bookmark_and_history_loaders_are_wired() {
        let mut state = BrowserViewState::new();
        let json = r#"{"roots":{"bar":{"children":[
            {"type":"folder","children":[{"type":"url","name":"Nested","url":"https://nested.example"}]},
            {"type":"url","name":"Example","url":"https://example.com"}]}}}"#;
        assert_eq!(state.load_bookmarks_json(json), Ok(2));
        assert_eq!(state.bookmarks.len(), 2);
        assert!(state
            .bookmarks
            .iter()
            .any(|row| row.title == "Nested" && row.url == "https://nested.example"));
        assert!(state.load_bookmarks_json("{not json}").is_err());
        assert_eq!(state.bookmarks.len(), 2, "a bad file keeps the old rows");
        // A missing history database is an error, never a panic.
        let missing = std::env::temp_dir().join("zug-media-browser-missing-history.sqlite");
        let _ = std::fs::remove_file(&missing);
        assert!(state.load_history(&missing, 10).is_err());
        state.set_tabs(vec![entry("Only tab", "https://example.com/only")]);
        assert_eq!(state.tabs.len(), 1);
    }

    #[test]
    fn browser_open_is_dry_run_safe() {
        with_lab(|| {
            let action = BrowserAction::Open {
                entry: entry("Zug issues", "https://github.com/zug/issues"),
                focus: true,
            };
            action.execute().expect("dry-run open");
            let entries = zug_platform::log().entries();
            assert!(
                entries.iter().any(|logged| logged.api == "ShellExecuteW"
                    && logged.detail.contains("github.com/zug/issues")),
                "{entries:?}"
            );
            // Blank URLs are rejected before any shell call.
            let blank = BrowserAction::Open {
                entry: entry("Blank", "   "),
                focus: false,
            };
            assert_eq!(
                blank.execute().unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            assert!(BrowserAction::Back.execute().is_ok());
            assert!(open_browser_entry(&entry("", "")).is_err());
        });
    }

    // ── Games Launcher ──

    fn games_state() -> GamesViewState {
        GamesViewState::with_games(games::fixture_games())
    }

    #[test]
    fn games_are_sorted_and_platform_filtered() {
        let state = games_state();
        assert_eq!(
            game_titles(&state.games),
            ["Cyberpunk 2077", "Dota 2", "Fortnite", "Starfield"]
        );
        assert_eq!(
            state.platforms(),
            [
                GameLauncher::Epic,
                GameLauncher::Gog,
                GameLauncher::Steam,
                GameLauncher::Xbox
            ],
            "pill order is alphabetical by display name"
        );
        assert_eq!(
            state.platform_tabs(),
            [
                None,
                Some(GameLauncher::Epic),
                Some(GameLauncher::Gog),
                Some(GameLauncher::Steam),
                Some(GameLauncher::Xbox)
            ]
        );
        assert_eq!(state.platform_index(), 0);
        assert_eq!(state.filtered().len(), 4);
    }

    #[test]
    fn games_filter_matches_title_launcher_and_deep_link() {
        let mut state = games_state();
        state.set_query("dota");
        assert_eq!(game_titles(&state.filtered()), ["Dota 2"]);
        state.set_query("epic");
        assert_eq!(game_titles(&state.filtered()), ["Fortnite"]);
        state.set_query("steam");
        assert_eq!(game_titles(&state.filtered()), ["Dota 2"]);
        state.set_query("xbox starfield");
        assert_eq!(game_titles(&state.filtered()), ["Starfield"]);
        // The launcher deep link is an alias on the search row.
        state.set_query("rungameid");
        assert_eq!(game_titles(&state.filtered()), ["Dota 2"]);
        state.set_query("nope-nothing");
        assert!(state.filtered().is_empty());
        state.set_query("");
        assert_eq!(state.filtered().len(), 4);
    }

    #[test]
    fn games_platform_tabs_cycle_with_wraparound() {
        let mut state = games_state();
        state.set_platform(Some(GameLauncher::Steam));
        assert_eq!(game_titles(&state.filtered()), ["Dota 2"]);
        assert_eq!(state.platform_index(), 3);
        state.selection = 0;
        // `→` walks Epic → Gog → Steam → Xbox → All → Epic…
        let _ = state.handle_key(&plain("right"));
        assert_eq!(state.platform, Some(GameLauncher::Xbox));
        let _ = state.handle_key(&plain("right"));
        assert_eq!(state.platform, None);
        let _ = state.handle_key(&plain("right"));
        assert_eq!(state.platform, Some(GameLauncher::Epic));
        let _ = state.handle_key(&plain("left"));
        assert_eq!(state.platform, None);
        // Switching platform re-anchors the selection.
        state.set_platform(Some(GameLauncher::Xbox));
        state.selection = 3;
        state.set_platform(Some(GameLauncher::Gog));
        assert_eq!(state.selection, 0);
        // A catalog without the active platform falls back to All.
        state.set_games(vec![game("steam:1", "Only Steam", GameLauncher::Steam)]);
        assert_eq!(state.platform, None);
        assert_eq!(game_titles(&state.filtered()), ["Only Steam"]);
    }

    #[test]
    fn games_selection_keys_and_activation() {
        let mut state = games_state();
        let _ = state.handle_key(&plain("down"));
        assert_eq!(state.selected().unwrap().title, "Dota 2");
        let _ = state.handle_key(&plain("down"));
        assert_eq!(state.selected().unwrap().title, "Fortnite");
        let _ = state.handle_key(&plain("up"));
        assert_eq!(state.selected().unwrap().title, "Dota 2");
        let _ = state.handle_key(&plain("end"));
        assert_eq!(state.selected().unwrap().title, "Starfield");
        let _ = state.handle_key(&plain("home"));
        assert_eq!(state.selected().unwrap().title, "Cyberpunk 2077");
        let _ = state.handle_key(&plain("pagedown"));
        assert_eq!(state.selected().unwrap().title, "Starfield", "clamped");
        let action = state.handle_key(&plain("enter")).expect("launch action");
        match action {
            GamesAction::Launch(game) => {
                assert_eq!(game.title, "Starfield");
                assert_eq!(game.launch_url(), "xbox://games/222025");
            }
            other => panic!("expected a launch action, got {other:?}"),
        }
        assert_eq!(state.handle_key(&plain("escape")), Some(GamesAction::Back));
    }

    #[test]
    fn games_empty_states_never_activate() {
        let mut state = GamesViewState::new();
        assert!(state.filtered().is_empty());
        assert_eq!(state.selected(), None);
        assert_eq!(state.activate(), None);
        assert!(state.platforms().is_empty());
        assert_eq!(state.platform_tabs(), [None]);
        // Cycling an empty catalog is a no-op, not a panic.
        state.cycle_platform(1);
        assert_eq!(state.platform, None);
        assert_eq!(state.handle_key(&plain("enter")), None);
    }

    #[test]
    fn games_launch_is_dry_run_safe() {
        with_lab(|| {
            let state = games_state();
            let dota = state
                .games
                .iter()
                .find(|game| game.title == "Dota 2")
                .expect("fixture has Dota 2");
            launch_game_entry(dota).expect("dry-run launch");
            let entries = zug_platform::log().entries();
            assert!(
                entries
                    .iter()
                    .any(|logged| logged.api == "ShellExecuteW"
                        && logged.detail.contains("dota2.exe")),
                "{entries:?}"
            );
            // A generic (exe-less) entry launches its launcher deep link.
            let starfield = game("xbox:222025", "Starfield", GameLauncher::Xbox);
            let deep_link = starfield.launch_file();
            assert!(deep_link.starts_with("xbox://games/"), "{deep_link}");
            launch_game_entry(&starfield).expect("dry-run deep link");
            assert!(zug_platform::log()
                .entries()
                .iter()
                .any(|logged| logged.detail.contains(&deep_link)));
        });
    }

    // ── Screenshots OCR Search ──

    #[test]
    fn screenshots_empty_query_lists_every_indexed_entry() {
        let state = ScreenshotsViewState::fixture();
        assert_eq!(state.index.entries.len(), 2);
        // The ranker drops file-tree rows for an empty query, so the view
        // must not go through it there.
        assert_eq!(state.filtered().len(), 2);
        assert_eq!(state.selected().unwrap().name, "screenshot-2026-01-02.png");
        assert_eq!(
            state.path_of(&state.selected().unwrap()),
            r"C:\Users\dev\Pictures\Screenshots\screenshot-2026-01-02.png"
        );
    }

    #[test]
    fn screenshots_search_matches_the_name_and_the_ocr_text() {
        let mut state = ScreenshotsViewState::fixture();
        state.set_query("overflow");
        let rows = state.filtered();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "screenshot-2026-01-02.png");
        state.set_query("deploy");
        assert_eq!(state.filtered()[0].name, "snip-deploy-flow.png");
        state.set_query("snip");
        assert_eq!(state.filtered()[0].name, "snip-deploy-flow.png");
        state.set_query("logout");
        assert_eq!(
            state.selected_text().unwrap(),
            "logout error stack overflow"
        );
        state.set_query("nope-nothing");
        assert!(state.filtered().is_empty());
    }

    #[test]
    fn screenshots_selection_and_actions_copy_text_and_reveal() {
        let mut state = ScreenshotsViewState::fixture();
        let _ = state.handle_key(&plain("down"));
        assert_eq!(state.selected().unwrap().name, "snip-deploy-flow.png");
        assert_eq!(state.selected_text().unwrap(), "deploy pipeline green");
        match state.handle_key(&plain("enter")) {
            Some(ScreenshotsAction::CopyText { name, text }) => {
                assert_eq!(name, "snip-deploy-flow.png");
                assert_eq!(text, "deploy pipeline green");
            }
            other => panic!("expected copy text, got {other:?}"),
        }
        match state.handle_key(&ctrl("enter")) {
            Some(ScreenshotsAction::Reveal { path }) => assert_eq!(
                path,
                r"C:\Users\dev\Pictures\Screenshots\snip-deploy-flow.png"
            ),
            other => panic!("expected reveal, got {other:?}"),
        }
        assert_eq!(
            state.handle_key(&plain("escape")),
            Some(ScreenshotsAction::Back)
        );
        let _ = state.handle_key(&plain("end"));
        assert_eq!(state.selected().unwrap().name, "snip-deploy-flow.png");
        let _ = state.handle_key(&plain("home"));
        assert_eq!(state.selected().unwrap().name, "screenshot-2026-01-02.png");
    }

    #[test]
    fn screenshots_without_ocr_text_fall_back_to_reveal() {
        let files = vec![
            screenshots::ScreenshotFile {
                name: "blank.png".to_owned(),
                folder: "Screenshots".to_owned(),
            },
            screenshots::ScreenshotFile {
                name: "notes.txt".to_owned(),
                folder: "Screenshots".to_owned(),
            },
        ];
        let index = ScreenshotIndex::from_listing(&files);
        let state = ScreenshotsViewState::new(index, r"C:\Users\dev");
        assert_eq!(
            state.index.entries.len(),
            1,
            "the .txt file is filtered out"
        );
        assert_eq!(state.selected_text(), None);
        match state.activate() {
            Some(ScreenshotsAction::Reveal { path }) => {
                assert_eq!(path, r"C:\Users\dev\Pictures\Screenshots\blank.png")
            }
            other => panic!("expected reveal, got {other:?}"),
        }
    }

    #[test]
    fn screenshots_ocr_rerun_updates_the_search() {
        let files = vec![screenshots::ScreenshotFile {
            name: "login-error.png".to_owned(),
            folder: "Screenshots".to_owned(),
        }];
        let mut state =
            ScreenshotsViewState::new(ScreenshotIndex::from_listing(&files), r"C:\Users\dev");
        state.set_query("expired");
        assert!(state.filtered().is_empty());
        state.run_ocr(&FakeOcr::with_texts(&[(
            "login-error.png",
            "session expired",
        )]));
        assert_eq!(state.filtered().len(), 1);
        assert_eq!(state.selected_text().unwrap(), "session expired");
        state.set_index(ScreenshotIndex::default());
        assert!(state.filtered().is_empty());
        assert_eq!(state.selected(), None);
    }

    #[test]
    fn screenshots_copy_and_reveal_are_dry_run_safe() {
        with_lab(|| {
            assert!(copy_extracted_text("  session expired  "));
            let entries = zug_platform::log().entries();
            assert!(
                entries
                    .iter()
                    .any(|logged| logged.api == "SetClipboardText"
                        && logged.detail.contains("15 chars")),
                "{entries:?}"
            );
            // Nothing to copy: no log entry, no clipboard write.
            assert!(!copy_extracted_text("   "));
            assert_eq!(zug_platform::log().entries().len(), 1);

            let state = ScreenshotsViewState::fixture();
            let action = state.secondary_activate().expect("reveal action");
            action.execute().expect("dry-run reveal");
            assert!(
                zug_platform::log()
                    .entries()
                    .iter()
                    .any(|logged| logged.api == "SHOpenFolderAndSelectItems"),
                "{:?}",
                zug_platform::log().entries()
            );
        });
    }

    #[test]
    fn screenshot_paths_and_row_excerpts_are_well_formed() {
        let entry = ScreenshotEntry {
            name: "a.png".to_owned(),
            folder: "Snipping Tool".to_owned(),
            ocr_text: String::new(),
        };
        assert_eq!(
            screenshot_path(r"C:\Users\dev\\", &entry),
            r"C:\Users\dev\Pictures\Snipping Tool\a.png"
        );
        assert_eq!(
            screenshot_path("", &entry),
            r"\Pictures\Snipping Tool\a.png"
        );
        assert_eq!(excerpt_of("  short   text  ", 32), "short text");
        let long = "word ".repeat(40);
        let excerpt = excerpt_of(&long, 20);
        assert_eq!(excerpt.chars().count(), 20);
        assert!(excerpt.ends_with('\u{2026}'));
        // Screen rows clip long OCR text to one line.
        const { assert!(SCREENSHOT_ROW_EXCERPT_CHARS >= 32) };
    }

    // ── File Quick Look ──

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        bytes.extend_from_slice(&(13u32).to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 2, 0, 0, 0]);
        bytes
    }

    #[test]
    fn quick_look_preview_kinds_are_wired_through_the_dispatcher() {
        let mut state = QuickLookState::new();
        assert!(!state.is_open());
        assert_eq!(state.kind(), None);
        assert_eq!(state.title(), "");
        assert_eq!(state.body(), "");

        let preview = state
            .open_with_header(r"C:\Pictures\sunset.png", &png_header(1920, 1080))
            .clone();
        assert!(state.is_open());
        assert_eq!(preview.kind, PreviewKind::Image);
        assert_eq!((preview.width, preview.height), (Some(1920), Some(1080)));
        assert!(preview.native);
        assert_eq!(state.title(), "sunset.png");
        assert!(state.subtitle().contains("1920 × 1080"));
        assert_eq!(state.body(), "Image 1920 × 1080");

        let svg = state
            .open_with_header(
                r"C:\Assets\logo.svg",
                br#"<svg width="100" height="50"></svg>"#,
            )
            .clone();
        assert_eq!(svg.kind, PreviewKind::SvgImage);
        assert_eq!((svg.width, svg.height), (Some(100), Some(50)));

        let text = state
            .open_with_header(r"C:\Docs\notes.txt", b"hello\nworld\n")
            .clone();
        assert_eq!(text.kind, PreviewKind::Text);
        assert!(text.body.contains("hello"));
        assert!(state.subtitle().contains("2 lines"));

        let markdown = state
            .open_with_header(r"C:\Docs\spec.md", b"# Hello\n\nSome *text*.\n")
            .clone();
        assert_eq!(markdown.kind, PreviewKind::Markdown);
        assert_eq!(markdown.subtitle, "Hello");
        assert!(markdown.html.contains("<h1>"));

        let pdf = state
            .open_with_header(
                r"C:\Docs\report.pdf",
                b"%PDF-1.7\n1 0 obj << /Type /Page >>\n2 0 obj << /Type /Page >>\n",
            )
            .clone();
        assert_eq!(pdf.kind, PreviewKind::Pdf);
        assert!(pdf.subtitle.contains("2 pages"));

        let fallback = state
            .open_with_header(r"C:\Data\dump.bin", b"\x00\x01")
            .clone();
        assert_eq!(fallback.kind, PreviewKind::HandlerFallback);
        assert!(!fallback.native);
        assert_eq!(preview_kind_label(&fallback.kind), "PREVIEW");
        assert_eq!(preview_kind_label(&PreviewKind::Markdown), "MARKDOWN");

        state.close();
        assert!(!state.is_open());
        assert_eq!(state.path, "");
    }

    #[test]
    fn quick_look_reads_a_real_file_and_toggles() {
        let root = std::env::temp_dir().join(format!(
            "zug-media-quicklook-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp dir");
        let path = root.join("notes.md");
        std::fs::write(&path, "# Groceries\n\nMilk, eggs.\n").expect("write");
        let path_str = zug_index::entry::path_to_string(&path);

        let mut state = QuickLookState::new();
        let preview = state.open_path(&path_str).clone();
        assert_eq!(preview.kind, PreviewKind::Markdown);
        assert_eq!(preview.subtitle, "Groceries");
        assert!(preview.body.contains("Milk, eggs."));
        // `Ctrl+Y` twice closes, a third press reopens.
        state.toggle_path(&path_str);
        assert!(!state.is_open());
        state.toggle_path(&path_str);
        assert!(state.is_open());
        // A File Search hit opens through the same path.
        let entry = FileEntry::new(&path, EntryKind::File, 24);
        let preview = state.open_entry(&entry).clone();
        assert_eq!(preview.kind, PreviewKind::Markdown);
        assert_eq!(state.path, path_str);
        // A missing file still previews (fallback), never panics.
        let missing = root.join("gone.bin");
        let preview = state
            .open_path(&zug_index::entry::path_to_string(&missing))
            .clone();
        assert_eq!(preview.kind, PreviewKind::HandlerFallback);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn quick_look_keys_close_open_and_drag() {
        let mut state = QuickLookState::new();
        assert_eq!(state.handle_key(&plain("escape")), None, "closed: no keys");
        state.open_with_header(r"C:\Docs\notes.txt", b"hello");
        match state.handle_key(&plain("enter")) {
            Some(QuickLookAction::OpenInApp { path }) => {
                assert_eq!(path, r"C:\Docs\notes.txt")
            }
            other => panic!("expected open-in-app, got {other:?}"),
        }
        match state.handle_key(&ctrl("enter")) {
            Some(QuickLookAction::BeginDrag { payload }) => {
                assert_eq!(payload.files, [r"C:\Docs\notes.txt".to_owned()]);
                assert!(!payload.has_folders);
                assert_eq!(payload.len(), 1);
            }
            other => panic!("expected a drag payload, got {other:?}"),
        }
        assert_eq!(
            state.handle_key(&plain("escape")),
            Some(QuickLookAction::Close)
        );
        assert!(!state.is_open(), "Esc closes the overlay itself");
        assert_eq!(state.drag_payload(), None);
    }

    #[test]
    fn quick_look_drag_is_dry_run_safe() {
        with_lab(|| {
            let mut state = QuickLookState::new();
            assert_eq!(
                state.begin_drag().unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            state.open_with_header(r"C:\Docs\notes.txt", b"hello");
            let payload = state.begin_drag().expect("dry-run drag");
            assert_eq!(payload.files, [r"C:\Docs\notes.txt".to_owned()]);
            let entries = zug_platform::log().entries();
            assert!(
                entries.iter().any(|logged| logged.api == "SHDoDragDrop"),
                "{entries:?}"
            );
            assert!(entries
                .iter()
                .any(|logged| logged.api == "CIDLData_CreateFromIDArray"));
        });
    }

    // ── Drag Files Out ──

    #[test]
    fn drag_payload_for_entries_marks_folders() {
        let entries = vec![
            FileEntry::new(r"C:\Users\dev\Documents\notes.md", EntryKind::File, 12),
            FileEntry::new(r"C:\Users\dev\Documents\Archive", EntryKind::Folder, 0),
        ];
        let payload = drag_payload_for(&entries).expect("two entries");
        assert_eq!(payload.len(), 2);
        assert!(payload.has_folders, "a folder drag allows MOVE");
        assert_eq!(
            payload.files,
            [
                r"C:\Users\dev\Documents\notes.md".to_owned(),
                r"C:\Users\dev\Documents\Archive".to_owned()
            ]
        );
        let single = drag_payload_for(&entries[..1]).expect("one entry");
        assert_eq!(single.len(), 1);
        assert!(!single.has_folders);
        assert!(drag_payload_for(&[]).is_none());
    }

    #[test]
    fn begin_file_drag_is_dry_run_safe_and_rejects_an_empty_selection() {
        with_lab(|| {
            let entries = vec![FileEntry::new(
                r"C:\Users\dev\Documents\notes.md",
                EntryKind::File,
                12,
            )];
            let payload = begin_file_drag(&entries).expect("dry-run drag");
            assert_eq!(
                payload.files,
                [r"C:\Users\dev\Documents\notes.md".to_owned()]
            );
            let logged = zug_platform::log().entries();
            assert_eq!(
                logged
                    .iter()
                    .filter(|entry| entry.api == "SHDoDragDrop")
                    .count(),
                1,
                "{logged:?}"
            );
            assert_eq!(
                begin_file_drag(&[]).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            // The empty attempt added nothing to the log.
            assert_eq!(zug_platform::log().entries().len(), logged.len());
        });
    }

    #[test]
    fn list_chrome_helpers_are_pure() {
        // The renderers only call these two; the pill slugs they queue are
        // the `BrowserMode` / `GameLauncher` slugs above.
        assert_eq!(BrowserMode::Tabs.slug(), "tabs");
        assert_eq!(GameLauncher::Steam.slug(), "steam");
        assert_eq!(GameLauncher::GeForceNow.slug(), "geforce_now");
    }
}

/// Headless GPUI smoke tests: every renderer lays out for real at the
/// 750×474 token size in both themes, so a panic in the wrapped preview, the
/// split body or the overlay card fails here even though lab never paints
/// these desktop-only views.
#[cfg(test)]
mod render_tests {
    use super::*;
    use gpui::{
        px, AppContext as _, Bounds, IntoElement, Render, TestAppContext, Window, WindowBounds,
        WindowOptions,
    };
    use zug_ui::{ThemeMode, ThemeTestGuard};

    struct BrowserSurface {
        state: BrowserViewState,
    }

    impl Render for BrowserSurface {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            render_browser_view(&self.state)
        }
    }

    struct GamesSurface {
        state: GamesViewState,
    }

    impl Render for GamesSurface {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            render_games_view(&self.state)
        }
    }

    struct ScreenshotsSurface {
        state: ScreenshotsViewState,
    }

    impl Render for ScreenshotsSurface {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            render_screenshots_view(&self.state)
        }
    }

    struct OverlaySurface {
        state: QuickLookState,
    }

    impl Render for OverlaySurface {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div()
                .relative()
                .size_full()
                .child(render_quick_look_overlay(&self.state))
        }
    }

    fn open_surface<T: Render + 'static>(cx: &mut TestAppContext, surface: T) -> (f32, f32) {
        let options = cx.update(|cx| WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                gpui::size(px(750.0), px(474.0)),
                cx,
            ))),
            ..crate::window_options(cx)
        });
        let handle = cx
            .update(|cx| cx.open_window(options, |_, cx| cx.new(|_| surface)))
            .expect("open the media view headlessly");
        let bounds = handle
            .update(cx, |_, window, _| window.bounds())
            .expect("read the opened window bounds");
        (f32::from(bounds.size.width), f32::from(bounds.size.height))
    }

    fn browser_state() -> BrowserViewState {
        BrowserViewState::with_entries(
            vec![BrowserEntry {
                title: "Raycast – Docs".to_owned(),
                url: "https://developers.raycast.com".to_owned(),
            }],
            vec![BrowserEntry {
                title: "Rust Book".to_owned(),
                url: "https://doc.rust-lang.org/book".to_owned(),
            }],
            vec![BrowserEntry {
                title: "HDR settings".to_owned(),
                url: "https://support.microsoft.com/hdr".to_owned(),
            }],
        )
    }

    #[test]
    fn browser_view_lays_out_populated_filtered_and_empty() {
        let mut cx = TestAppContext::single();
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let _guard = ThemeTestGuard::set(mode);
            let populated = BrowserSurface {
                state: browser_state(),
            };
            assert_eq!(open_surface(&mut cx, populated), (750.0, 474.0));

            let mut filtered = browser_state();
            filtered.set_query("rust");
            filtered.set_mode(BrowserMode::Bookmarks);
            let filtered = BrowserSurface { state: filtered };
            assert_eq!(open_surface(&mut cx, filtered), (750.0, 474.0));

            let empty = BrowserSurface {
                state: BrowserViewState::new(),
            };
            assert_eq!(open_surface(&mut cx, empty), (750.0, 474.0));
        }
    }

    #[test]
    fn games_view_lays_out_populated_filtered_and_empty() {
        let mut cx = TestAppContext::single();
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let _guard = ThemeTestGuard::set(mode);
            let populated = GamesSurface {
                state: GamesViewState::with_games(games::fixture_games()),
            };
            assert_eq!(open_surface(&mut cx, populated), (750.0, 474.0));

            let mut filtered = GamesViewState::with_games(games::fixture_games());
            filtered.set_platform(Some(GameLauncher::Steam));
            filtered.set_query("dota");
            let filtered = GamesSurface { state: filtered };
            assert_eq!(open_surface(&mut cx, filtered), (750.0, 474.0));

            let empty = GamesSurface {
                state: GamesViewState::new(),
            };
            assert_eq!(open_surface(&mut cx, empty), (750.0, 474.0));
        }
    }

    #[test]
    fn screenshots_view_lays_out_results_with_ocr_text_and_empty() {
        let mut cx = TestAppContext::single();
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let _guard = ThemeTestGuard::set(mode);
            let mut state = ScreenshotsViewState::fixture();
            state.set_query("overflow");
            let surface = ScreenshotsSurface { state };
            assert_eq!(open_surface(&mut cx, surface), (750.0, 474.0));

            let mut blank = ScreenshotsViewState::fixture();
            blank.set_query("deploy");
            blank.selection = 0;
            blank.index.entries[0].ocr_text.clear();
            let surface = ScreenshotsSurface { state: blank };
            assert_eq!(open_surface(&mut cx, surface), (750.0, 474.0));

            let empty = ScreenshotsSurface {
                state: ScreenshotsViewState::new(ScreenshotIndex::default(), r"C:\Users\dev"),
            };
            assert_eq!(open_surface(&mut cx, empty), (750.0, 474.0));
        }
    }

    #[test]
    fn quick_look_overlay_lays_out_open_and_closed() {
        let mut cx = TestAppContext::single();
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let _guard = ThemeTestGuard::set(mode);
            let mut state = QuickLookState::new();
            let closed = OverlaySurface {
                state: state.clone(),
            };
            assert_eq!(open_surface(&mut cx, closed), (750.0, 474.0));

            state.open_with_header(r"C:\Docs\notes.md", b"# Groceries\n\nMilk, eggs.\n");
            let open = OverlaySurface { state };
            assert_eq!(open_surface(&mut cx, open), (750.0, 474.0));
        }
    }

    #[test]
    fn drag_entry_points_do_not_render_but_stay_callable() {
        // The drag is a mouse gesture, not a view: guard against a future
        // refactor that makes `drag_payload_for` depend on GPUI state.
        let entries = vec![FileEntry::new(
            r"C:\Users\dev\Documents\notes.md",
            EntryKind::File,
            12,
        )];
        assert_eq!(
            drag_payload_for(&entries).map(|payload| payload.len()),
            Some(1)
        );
    }
}
