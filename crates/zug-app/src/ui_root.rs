//! Root launcher shell, compact bar, search bar, result rows, and footer
//! (SRCH-01, UI-POLISH, Birch Paper / Moonlit Pine redesign).
//!
//! Every colour comes from [`zug_ui::active_palette`] and every size, radius
//! and font from [`Tokens::get`] at render time:
//!
//! * **Search bar** — Saturn mark in `palette.accent`, Archivo 17 px / 500
//!   query ink with an `palette.accent_focus` caret, a truncating input that
//!   can never collide with the `Quick AI  Tab` chip (which dims while the
//!   query is non-empty).
//! * **Result list** — scrollable, 40 px rows on `radii.card`; the selected
//!   row is a borderless soft `palette.accent_soft` pill (Raycast parity,
//!   `docs/reference/raycast-hq/01-root-search-dark.png`), hover is the
//!   separate `palette.row_hover` wash, and the title weight is constant
//!   (no width jitter when the selection moves). Every row keeps its
//!   right-aligned type tag (`Application`, `Command`, `Files`) exactly
//!   like Raycast — it is the row's type column, not a section echo.
//! * **Empty state** — no section header is invented for an empty list.
//!   A calm Archivo line (`tokens.type_.family`, never the serif slot)
//!   says what failed and what to try instead, and the footer's
//!   `Open`/`Actions` affordances dim because there is nothing to open.
//! * **Footer** — `palette.rail` under a 1 px `palette.divider`, Saturn mark
//!   plus the toast with a semantic dot on the left, crisp JetBrains Mono
//!   keycaps (`Enter`, `Ctrl`, `K`) on the right. Raw internal ids never
//!   leak into the toast ([`toast_tone`] humanises them).
//! * **Compact mode** — only the compact card paints
//!   (`palette.compact_bg`, `radii.modal`, 1 px `palette.border`); the
//!   expanded canvas behind it belongs to `glass::glass_root`, never here.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use gpui::{
    div, img, px, svg, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderImage, ScrollHandle, StatefulInteractiveElement, Styled,
};
use zug_lab::state::{Row, StateSnapshot};
use zug_lab::LabAppState;
use zug_ui::{active_palette, ResolvedPalette, Tokens};

use crate::{
    animations, app_icons, glass, gpui_color, icons, search, ui_actions, ui_calc, window_mode,
    DesktopActionExt,
};

/// Row index the result list last scrolled to, so the selection is revealed
/// exactly once per move instead of fighting the user's wheel on every frame.
static LAST_REVEALED_SELECTION: AtomicUsize = AtomicUsize::new(usize::MAX);

/// Optical edge of a real extracted app/file icon (`[layout].row_icon` is
/// 20 px; real shell icons read a hair larger, like Raycast's).
const REAL_ICON_PX: f32 = 22.0;

/// The token root shell over the window surface: search bar, divider, list,
/// footer. Full-size relative column so it paints above the absolute glass
/// layers. When `Ctrl+K` opened the action panel
/// (`snapshot.actions_open`), the panel overlays the list.
///
/// `desktop_state` is `Some` only in `LauncherView::desktop` mode:
/// rows get their click handler from it (never in lab).
///
/// The list tracks a process-lifetime scroll handle (see
/// [`root_scroll_handle`]) so arrowing past the visible rows reveals the
/// selection; [`root_shell_scrolled`] is the variant a view that owns its
/// own handle should call.
pub fn root_shell(
    snapshot: &StateSnapshot,
    toast_text: &str,
    desktop_state: Option<Arc<LabAppState>>,
) -> impl IntoElement {
    root_shell_scrolled(snapshot, toast_text, desktop_state, &root_scroll_handle())
}

/// [`root_shell`] with an explicit scroll handle.
///
/// The three-argument [`root_shell`] keeps working for every existing
/// caller; a view that wants to own the handle (and, say, drive its own
/// reveal) passes its own instead.
pub fn root_shell_scrolled(
    snapshot: &StateSnapshot,
    toast_text: &str,
    desktop_state: Option<Arc<LabAppState>>,
    scroll: &ScrollHandle,
) -> Div {
    root_shell_motion(
        snapshot,
        toast_text,
        desktop_state,
        scroll,
        &animations::MotionFrame::settled(),
    )
}

/// [`root_shell_scrolled`] painted from one live [`animations::MotionFrame`].
///
/// This is the desktop shell's entry point: the sliding selection pill
/// (`frame.selection_y`) and the compact → expanded row fade
/// (`frame.list_fade_ms`) are the only two things it can add, and both are
/// `None` on [`animations::MotionFrame::settled`] — which is exactly what lab
/// and reduced motion pass through [`root_shell_scrolled`], so a lab capture
/// and `ui-lint` never see an animated frame.
pub fn root_shell_motion(
    snapshot: &StateSnapshot,
    toast_text: &str,
    desktop_state: Option<Arc<LabAppState>>,
    scroll: &ScrollHandle,
    motion: &animations::MotionFrame,
) -> Div {
    let palette = active_palette();
    let selected_row = snapshot.rows.get(snapshot.selection);
    let mut shell = div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .bg(gpui_color(palette.bg))
        .child(search_bar(snapshot))
        .child(divider())
        .child(result_list_motion(
            snapshot,
            desktop_state.clone(),
            Some(scroll),
            motion,
        ))
        .child(footer_interactive(
            toast_text,
            selected_row,
            snapshot.actions_open,
            desktop_state.clone(),
        ));
    if snapshot.actions_open {
        shell = shell.child(ui_actions::action_panel_interactive(
            snapshot,
            ui_actions::current_selected_index(),
            "",
            desktop_state.as_ref(),
        ));
    }
    shell
}

/// The scroll handle [`root_shell`] tracks.
///
/// GPUI renders on one thread, so a thread-local keeps the handle (and its
/// offset) alive across frames without a new field on `LauncherView`, which
/// is what lets the selection-follow work for callers of the plain
/// three-argument [`root_shell`].
fn root_scroll_handle() -> ScrollHandle {
    thread_local! {
        static ROOT_SCROLL: ScrollHandle = ScrollHandle::new();
    }
    ROOT_SCROLL.with(ScrollHandle::clone)
}

/// Emits one desktop shell command (`desktop-activate`,
/// `desktop-toggle-actions`, `desktop-panel-exec:<idx>`) from a click and
/// asks for the frame that consumes it.
///
/// The vocabulary is `lib.rs`'s `DesktopActionExt::trigger_action` →
/// `request_desktop_action`, whose queue the render pump drains into the real
/// `desktop_exec` dispatch. The old row click on the selected row called
/// `press_key("enter")`, which only pushed a lab `Launched:` toast while doing
/// nothing on Windows. `window.refresh()` guarantees the queue is drained
/// even if GPUI would not repaint on its own.
pub(crate) fn click_desktop_action(
    window: &mut gpui::Window,
    state: &Arc<LabAppState>,
    action: &str,
) {
    state.trigger_action(action);
    window.refresh();
}

/// The compact bar ([`window_mode::WindowMode::Compact`] on an empty
/// query, CORE-22 `compact_mode`): the 56 px bar plus the favorites strip
/// when compact carries one, as a single rounded card
/// (`palette.compact_bg`, 1 px `palette.border`, `radii.modal`) — never a
/// giant 474 px tinted box. The OS container stays 750×474; the card paints
/// at the top and typing switches back to the full [`root_shell`].
pub fn compact_shell(snapshot: &StateSnapshot) -> impl IntoElement {
    compact_shell_with_favorites(snapshot, true)
}

/// [`compact_shell`] with the `Show Favorites in Compact Mode` setting made
/// explicit (`window_mode::shows_favorites_strip`), so a caller that knows
/// the setting never has to guess.
///
/// The card is always exactly `[layout].compact_height` tall — the height
/// the OS window is clipped to in compact mode (`visible_clip_height`). The
/// favorites strip only paints when it actually fits inside that clip: it
/// does not today (56 px bar + 1 px hairline + 44 px strip > 64 px), and the
/// old code grew the card past the clip anyway, so the strip painted into a
/// 7 px sliver nobody could see. Raising `[layout].compact_height` in the
/// token file makes the strip appear with no change here.
pub fn compact_shell_with_favorites(
    snapshot: &StateSnapshot,
    show_favorites: bool,
) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let bar_height = layout.search_bar_height + glass::hairline_thickness();
    let fits_strip = window_mode::compact_height() >= bar_height + layout.favorites_strip;
    let strip = (show_favorites && fits_strip)
        .then(favorites_strip_element)
        .flatten();
    let mut shell = div()
        .relative()
        .flex()
        .flex_col()
        .w_full()
        .h(px(window_mode::compact_height()))
        .rounded(px(tokens.radii.modal))
        .bg(gpui_color(palette.compact_bg))
        .border(px(glass::hairline_thickness()))
        .border_color(gpui_color(palette.border))
        .overflow_hidden()
        .child(search_bar(snapshot));
    if let Some(strip) = strip {
        shell = shell.child(divider()).child(strip);
    } else {
        // No strip: the 56 px bar centers in the 64 px card (4 px top and
        // bottom), which is the compact-bar rhythm `compact_height` names.
        shell = shell.justify_center();
    }
    shell
}

/// The 44 px favorites strip for the compact bar (SRCH-04 §5.2):
/// pinned rows in `FavoriteManager` order with `Ctrl+1..9` chips.
/// `None` when nothing is pinned — an empty strip is never painted.
pub fn favorites_strip_element() -> Option<impl IntoElement> {
    let ids = search::favorite_ids();
    if ids.is_empty() {
        return None;
    }
    let strip = window_mode::FavoritesStrip::new(
        ids.iter()
            .map(|id| {
                let title = search::catalog_item_by_id(id)
                    .map(|item| item.title)
                    .unwrap_or_else(|| id.clone());
                window_mode::Favorite::new(id.clone(), title)
            })
            .collect(),
    );
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let style = &tokens.type_.row_subtitle;
    let mut element = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(window_mode::favorites_strip_height(true)))
        .px(px(layout.spacing[3]));
    for (index, favorite) in strip.favorites().iter().enumerate() {
        let digit = window_mode::shortcut_digit(index).unwrap_or(0);
        element = element.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .gap(px(layout.spacing[0]))
                .px(px(layout.spacing[1]))
                .py(px(layout.spacing[0]))
                .rounded(px(tokens.radii.card))
                .hover(|s| s.bg(gpui_color(palette.row_hover)))
                .child(
                    div()
                        .text_size(px(style.size))
                        .font_weight(FontWeight(style.weight as f32))
                        .text_color(gpui_color(palette.ink))
                        .truncate()
                        .child(favorite.title.clone()),
                )
                .child(kbd_chip(&format!("Ctrl+{digit}"))),
        );
    }
    Some(element)
}

/// Saturn emblem (DESK-03): the crisp embedded SVG, tinted `palette.accent`.
///
/// The asset source (`assets::ZugAssets`) is registered in `main.rs`;
/// headless unit tests paint a sized empty element instead — still no
/// fallback letter box anywhere.
pub fn zug_glyph(size_px: f32) -> impl IntoElement {
    svg()
        .path(crate::assets::GLYPH_PATH)
        .size(px(size_px))
        .text_color(gpui_color(active_palette().accent))
}

/// Crisp cursor caret: 1.5×20 px `palette.accent_focus` bar (DESK-03,
/// UI-OVERHAUL). Flush against the last glyph (`sett|`, `zug|`), never a
/// fat neon pillar and never the old `text_primary` smudge.
pub fn caret() -> impl IntoElement {
    let palette = active_palette();
    div()
        .flex_shrink_0()
        .w(px(glass::hairline_thickness() * 1.5))
        .h(px(Tokens::get().layout.logo_size))
        .rounded(px(glass::hairline_thickness()))
        .bg(gpui_color(palette.accent_focus))
}

/// Crisp mechanical keycap (`palette.kbd_bg`, 1 px `palette.kbd_border`,
/// `radii.control` 5 px, JetBrains Mono 11.5 px / 500).
///
/// 20 px tall, 20 px min-width so single symbols (`K`) read as square caps
/// while labels (`Enter`, `Ctrl`, `Tab`) expand naturally with tight
/// horizontal padding.
pub fn kbd_chip(label: &str) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let is_symbol = label.chars().count() == 1;
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .min_w(px(20.0))
        .h(px(20.0))
        .px(px(if is_symbol { 4.0 } else { 6.0 }))
        .rounded(px(tokens.radii.control))
        .bg(gpui_color(palette.kbd_bg))
        .border(px(glass::hairline_thickness()))
        .border_color(gpui_color(palette.kbd_border))
        .font_family(tokens.type_.family_mono.clone())
        .text_size(px(tokens.type_.section_header.size))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(palette.ink))
        .child(label.to_owned())
}

/// 56 px search bar: Saturn mark, query with caret, Quick AI hint + `Tab`.
pub fn search_bar(snapshot: &StateSnapshot) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let input = &tokens.type_.search_input;
    let (text, color) = if snapshot.query.is_empty() {
        (tokens.type_.placeholder.clone(), palette.muted)
    } else {
        (snapshot.query.clone(), palette.ink)
    };
    // The `Quick AI  Tab` hint gets a fixed, token-derived slot so the query
    // has a known ceiling: a long query ellipsizes inside that ceiling instead
    // of running under the hint (or being clipped without an ellipsis).
    let hint_width = layout.logo_size * 5.0 + layout.spacing[1];
    let text_ceiling = layout.window_width
        - layout.spacing[3] * 2.0
        - layout.logo_size
        - layout.spacing[2] * 2.0
        - hint_width
        - glass::hairline_thickness() * 3.0;
    let text = if snapshot.query.is_empty() {
        text
    } else {
        // GPUI clips a flexed text leaf inside a clipped row without drawing
        // its ellipsis, so the query is fitted to the ceiling here: the
        // visible line always ends in `…` instead of a mid-word cut.
        fit_text(&text, text_ceiling, input.size)
    };
    let text_div = div()
        .max_w(px(text_ceiling))
        .text_size(px(input.size))
        .font_weight(FontWeight(input.weight as f32))
        .text_color(gpui_color(color))
        .truncate()
        .child(text);
    // `min_w(0)` + `overflow_hidden` is what keeps a long query from
    // pushing through the `Quick AI  Tab` chip on the right.
    let mut input_row = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_1()
        .min_w(px(0.0))
        .gap(px(0.0))
        .overflow_hidden();
    if snapshot.query.is_empty() {
        input_row = input_row.child(caret()).child(text_div);
    } else {
        input_row = input_row.child(text_div).child(caret());
    }
    // The hint is quieter while the query is in use: the keycap steps back
    // (opacity) and the label loses its 500 weight. Text keeps `palette.muted`
    // so the 4.8:1 contrast floor is never broken by a fade.
    let hint_dimmed = !snapshot.query.is_empty();
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.search_bar_height))
        .px(px(layout.spacing[3]))
        .child(zug_glyph(layout.logo_size))
        .child(input_row)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .w(px(hint_width))
                .justify_end()
                .gap(px(layout.spacing[1]))
                .text_size(px(tokens.type_.type_tag.size))
                .font_weight(FontWeight(if hint_dimmed { 400.0 } else { 500.0 }))
                .text_color(gpui_color(palette.muted))
                .child("Quick AI")
                .child(
                    div()
                        .opacity(if hint_dimmed { 0.7 } else { 1.0 })
                        .child(kbd_chip("Tab")),
                ),
        )
}

/// 1 px horizontal divider under the search bar and above the footer.
pub fn divider() -> impl IntoElement {
    div()
        .flex_shrink_0()
        .h(px(glass::hairline_thickness()))
        .bg(gpui_color(active_palette().divider))
}

/// 1 px vertical hairline of `height_px` (`glass::hairline_thickness`
/// wide, `palette.divider` fill) — the upright counterpart of
/// [`divider`]. Shared by the launcher footer, the desktop sub-view
/// footers, and the Settings pane so every view paints the same
/// separator.
pub fn v_divider(height_px: f32) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .w(px(glass::hairline_thickness()))
        .h(px(height_px))
        .bg(gpui_color(active_palette().divider))
}

/// A `+`-separated shortcut (`"Ctrl+Shift+K"`) rendered as crisp
/// individual [`kbd_chip`]s with the token `spacing[0]` gap — the
/// same split the action panel already uses, exported so the
/// footer and the Settings hotkey row cannot drift apart. A
/// single key (`"Esc"`) renders one chip; blank parts are skipped.
pub fn kbd_combo(shortcut: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let mut combo = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(tokens.layout.spacing[0]));
    for part in shortcut.split('+') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        combo = combo.child(kbd_chip(part));
    }
    combo
}

/// Muted empty placeholder line (`"No results"`, `"Searching…"`,
/// `No settings match …`) — `row_subtitle` size/weight in `palette.muted`,
/// truncated so long queries cannot overflow the pane. Callers keep their
/// own centering container and drop this in as the text leaf, which is how
/// the desktop sub-views and the Settings pane stay visually identical.
pub fn empty_state(message: &str) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    div()
        .text_size(px(tokens.type_.row_subtitle.size))
        .font_weight(FontWeight(tokens.type_.row_subtitle.weight as f32))
        .text_color(gpui_color(palette.muted))
        .truncate()
        .child(message.to_owned())
}

/// Sectioned result list: one header per group, 40 px rows, scrollable.
pub fn result_list(
    snapshot: &StateSnapshot,
    desktop_state: Option<Arc<LabAppState>>,
) -> impl IntoElement {
    result_list_scrolled(snapshot, desktop_state, None)
}

/// [`result_list`] with an optional scroll handle.
///
/// With a handle, the list follows the selection: moving the highlight past
/// the visible rows scrolls it into view (once per move, so wheel scrolling
/// is never fought). `None` keeps the plain scrollable list lab/standalone
/// paint today.
pub fn result_list_scrolled(
    snapshot: &StateSnapshot,
    desktop_state: Option<Arc<LabAppState>>,
    scroll: Option<&ScrollHandle>,
) -> impl IntoElement {
    result_list_motion(
        snapshot,
        desktop_state,
        scroll,
        &animations::MotionFrame::settled(),
    )
}

/// [`result_list_scrolled`] with the live-motion frame the shell is painting.
///
/// The list is the only surface that slides, so both motion outputs land here:
///
/// * `motion.selection_y` — the [`animations::SelectionAnimator`] offset in
///   row-band pixels. While it is `Some` the highlight is one shared pill
///   riding a fractional offset inside the row band that hosts it
///   ([`selection_pill`]) and no row paints its own `accent_soft` fill, so the
///   highlight can never double up. `None` (settled) puts the fill back on the
///   selected row, pixel-identically to the pre-animation shell.
/// * `motion.list_fade_ms` — the compact → expanded reveal clock: every row
///   fades in on its own [`animations::row_alpha`] stagger.
///
/// Both are `None` on a settled frame, so lab (`FakeClock`) and reduced motion
/// keep the exact tree they always had.
pub fn result_list_motion(
    snapshot: &StateSnapshot,
    desktop_state: Option<Arc<LabAppState>>,
    scroll: Option<&ScrollHandle>,
    motion: &animations::MotionFrame,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let mut list = div()
        .id("zug-result-list")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .gap(px(0.0))
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[0]))
        .overflow_y_scroll();
    if let Some(scroll) = scroll {
        list = list.track_scroll(scroll);
    }
    if snapshot.rows.is_empty() {
        // Never invent a "Commands" header for an empty list.
        return list.child(empty_results(&snapshot.query));
    }
    let pill = motion
        .selection_y
        .and_then(|y| selection_pill(y, snapshot.rows.len()));
    let fade_ms = motion.list_fade_ms;
    let mut index = 0_usize;
    // Child (not row) index: section headers are children too, and
    // `ScrollHandle::scroll_to_item` counts every painted child.
    let mut child = 0_usize;
    if snapshot.sections.len() <= 1 {
        let title = snapshot
            .sections
            .first()
            .map_or("", |section| section.title.as_str());
        if !title.is_empty() {
            list = list.child(section_header(title));
            child += 1;
        }
        for row in &snapshot.rows {
            reveal_selection(scroll, snapshot.selection, index, child);
            list = list.child(list_row(
                row,
                index,
                index == snapshot.selection,
                &snapshot.query,
                desktop_state.clone(),
                RowPaint::for_row(index, index == snapshot.selection, pill, fade_ms),
            ));
            index += 1;
            child += 1;
        }
        return list;
    }
    let favorite_ids = if snapshot
        .sections
        .iter()
        .any(|section| section.id == "favorites")
    {
        search::favorite_ids()
    } else {
        Vec::new()
    };
    let mut current: Option<&str> = None;
    for row in &snapshot.rows {
        let title = if favorite_ids.contains(&row.id) {
            "Favorites"
        } else {
            search::section_for_tag(&row.tag).1
        };
        if current != Some(title) {
            list = list.child(section_header(title));
            current = Some(title);
            child += 1;
        }
        reveal_selection(scroll, snapshot.selection, index, child);
        list = list.child(list_row(
            row,
            index,
            index == snapshot.selection,
            &snapshot.query,
            desktop_state.clone(),
            RowPaint::for_row(index, index == snapshot.selection, pill, fade_ms),
        ));
        index += 1;
        child += 1;
    }
    list
}

/// The sliding selection highlight, anchored to the row band that hosts it.
///
/// Rows are laid out on an exact [`animations::y_for_row`] grid (one
/// `[layout].row_height` band per row, no gaps), so the animator's offset in
/// row-band pixels maps straight onto a row index and a top offset inside it.
/// The pill is then painted *inside* that row as its first child, never as a
/// list-level overlay: everything painted later (the row's own text, and the
/// rows below it) stays on top of it, which is what keeps a moving highlight
/// from washing out a line of text mid-slide — and it needs no section-header
/// geometry at all.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectionPill {
    /// Row index the pill is anchored in.
    pub row: usize,
    /// Top offset inside that row's band (`0.0..=row_height`).
    pub offset: f32,
}

/// Maps an [`animations::SelectionAnimator`] offset (row-band pixels) onto the
/// row band that hosts it. `None` for an empty list or a non-finite offset.
///
/// The row index is clamped into the list and the offset into one row band, so
/// a spring overshoot at either end can never paint a pill outside the rows
/// (at most it rides one band past the last one, which is the overshoot itself).
pub fn selection_pill(selection_y: f32, rows: usize) -> Option<SelectionPill> {
    if rows == 0 || !selection_y.is_finite() {
        return None;
    }
    let row_height = Tokens::get().layout.row_height;
    if row_height <= 0.0 {
        return None;
    }
    let last = (rows - 1) as f32;
    // The band the pill is in, clamped into the list: a spring that overshoots
    // past the last row still anchors to it (its offset carries the overshoot).
    let row = (selection_y / row_height).floor().clamp(0.0, last) as usize;
    let offset = (selection_y - animations::y_for_row(row)).clamp(0.0, row_height);
    Some(SelectionPill { row, offset })
}

/// Scrolls `list` to the selected row, once per selection change.
///
/// `scroll_to_item` asks GPUI to reveal that child on prepaint; doing it on
/// every frame would snap the list back while the user is wheel-scrolling,
/// so the last revealed index is remembered process-wide (the list is a
/// singleton) and only a real selection move re-triggers it.
fn reveal_selection(
    scroll: Option<&ScrollHandle>,
    selection: usize,
    row_index: usize,
    child_index: usize,
) {
    let Some(scroll) = scroll else {
        return;
    };
    if row_index != selection || LAST_REVEALED_SELECTION.load(Ordering::Relaxed) == selection {
        return;
    }
    LAST_REVEALED_SELECTION.store(selection, Ordering::Relaxed);
    scroll.scroll_to_item(child_index);
}

/// Calm Archivo empty state: what missed, and the two ways forward.
fn empty_results(query: &str) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let title = if query.trim().is_empty() {
        "Nothing to show yet".to_owned()
    } else {
        let shown = fit_text(query.trim(), tokens.layout.window_width / 2.0, 20.0);
        format!("No results for \u{201C}{shown}\u{201D}")
    };
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .flex_1()
        .gap(px(tokens.layout.spacing[1]))
        .px(px(tokens.layout.spacing[4]))
        .child(
            div()
                .max_w_full()
                .truncate()
                .font_family(tokens.type_.family.clone())
                .text_size(px(20.0))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(palette.ink))
                .child(title),
        )
        .child(
            div()
                .max_w_full()
                .truncate()
                .font_family(tokens.type_.family.clone())
                .text_size(px(tokens.type_.row_subtitle.size))
                .font_weight(FontWeight(400.0))
                .text_color(gpui_color(palette.muted))
                .child("Try a shorter term, or press Tab to ask Quick AI"),
        )
}

/// `section_header` type token as a header line, aligned on the exact
/// `x = 20` rail (`list px(8) + header px(12)`) with row icons below.
pub fn section_header(title: &str) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let style = &tokens.type_.section_header;
    div()
        .flex_shrink_0()
        .px(px(tokens.layout.spacing[2]))
        .pt(px(tokens.layout.spacing[1]))
        .pb(px(tokens.layout.spacing[0]))
        .text_size(px(style.size))
        .font_weight(FontWeight(style.weight as f32))
        .text_color(gpui_color(palette.muted))
        .truncate()
        .child(title.to_owned())
}

/// The human label for a row's internal kind tag.
///
/// Search rows carry lower-case kind ids (`files`, `apps`, `ai`); the type
/// column is user-facing, so it shows `Files`, `Applications`, `Quick AI` —
/// never a raw slug.
pub fn tag_label(tag: &str) -> String {
    let friendly = match tag {
        "files" | "file" => "Files",
        "apps" | "application" => "Applications",
        "ai" => "Quick AI",
        "display" => "Display",
        "audio" => "Audio",
        "clipboard" => "Clipboard",
        "settings" => "Settings",
        "folder" => "Folders",
        "emoji" => "Emoji",
        "browser" => "Browser",
        "extension" => "Extensions",
        "developer" => "Developer",
        "keyboard" => "Keyboard",
        _ => "",
    };
    if !friendly.is_empty() {
        return friendly.to_owned();
    }
    let mut chars = tag.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Approximate advance width of one glyph in ems (Archivo, average).
///
/// GPUI clips a flexed text leaf inside a clipped container without drawing
/// its ellipsis (the text layout is measured against the pre-clip width), so
/// the shell fits text to a pixel ceiling itself. The estimate only has to be
/// monotonic and generous; it errs wide (0.62 em for capitals, 0.52 for
/// lowercase) so a fitted line never runs into the `Quick AI  Tab` chip.
const ELLIPSIS_EM: f32 = 0.6;

fn em_width(ch: char) -> f32 {
    if ch.is_ascii_uppercase() {
        0.62
    } else if ch.is_ascii_lowercase() {
        0.52
    } else if ch.is_ascii_digit() {
        0.56
    } else if ch == ' ' {
        0.26
    } else if ch.is_ascii_punctuation() {
        0.34
    } else {
        0.6
    }
}

/// Fits `text` into `ceiling_px` at `font_size`, ending in `…` when clipped.
///
/// Pure and deterministic (no text shaping), so a long query always renders
/// the same clean truncation in lab and on the desktop.
pub fn fit_text(text: &str, ceiling_px: f32, font_size: f32) -> String {
    if text.is_empty() || font_size <= 0.0 || ceiling_px <= 0.0 {
        return text.to_owned();
    }
    // Reserve the ellipsis itself, so the fitted line (ellipsis included)
    // stays inside the ceiling and the token `truncate()` never has to clip
    // the ellipsis back off.
    let budget = ceiling_px / font_size - ELLIPSIS_EM;
    let mut used = 0.0_f32;
    let mut clipped = String::new();
    for ch in text.chars() {
        let advance = em_width(ch);
        if used + advance > budget {
            return clipped.trim_end().to_owned() + "\u{2026}";
        }
        used += advance;
        clipped.push(ch);
    }
    text.to_owned()
}

/// Whether `tag` merely repeats `section`: equal after trimming/case, or the
/// singular of a plural section (`Command` under `Commands`,
/// `Application` under `Applications`, `Windows Settings` under
/// `Windows Settings`).
///
/// Kept as the pure predicate the shell used to strip tags with. The root
/// list no longer strips anything: Raycast paints a right-aligned type tag
/// on every row (`docs/reference/raycast-hq/01-root-search-dark.png`), and
/// that type column is exactly what the redundant-tag rule removed.
pub fn redundant_tag(tag: &str, section: &str) -> bool {
    let tag = tag.trim().to_lowercase();
    let section = section.trim().to_lowercase();
    if tag.is_empty() || section.is_empty() {
        return false;
    }
    if tag == section {
        return true;
    }
    section
        .strip_suffix('s')
        .is_some_and(|singular| singular == tag)
}

/// Desktop-only click: an unselected row selects itself, and clicking the
/// already-selected row runs its primary action.
///
/// The selected click emits `desktop-activate` (the real `desktop_exec`
/// path in `lib.rs`); it used to call `press_key("enter")`, which only
/// pushed a lab `Launched: <title>` toast while doing nothing on Windows.
///
/// `None` in lab/standalone (handler never attached), so lab layout
/// dumps and ui-lint keep the rows non-interactive.
fn with_desktop_click(
    row_div: Div,
    desktop_state: &Option<Arc<LabAppState>>,
    index: usize,
    selected: bool,
) -> gpui::Stateful<Div> {
    let Some(state) = desktop_state.as_ref() else {
        return row_div.id(("zug-row", index));
    };
    let state = Arc::clone(state);
    let row_div = row_div.id(("zug-row", index));
    if selected {
        row_div.on_click(move |_, window, _| {
            click_desktop_action(window, &state, "desktop-activate");
        })
    } else {
        row_div.on_click(move |_, window, _| {
            let _ = state.select(index);
            window.refresh();
        })
    }
}

/// Filesystem path behind a `File`/`Folder` row, when the row carries one.
///
/// Root File rows keep the full path in their `root-file:<path>` id and in
/// the subtitle (`desktop_shell::publish_root_files`); File Search rows keep
/// it in the subtitle. A subtitle without a path separator is a label
/// (`Documents`), not a path, and any other row kind never asks for a file
/// icon at all.
pub fn row_file_path(row: &Row) -> Option<&str> {
    if let Some(path) = row
        .id
        .strip_prefix("root-file:")
        .filter(|path| !path.trim().is_empty())
    {
        return Some(path);
    }
    if !is_file_tag(&row.tag) {
        return None;
    }
    let path = row.subtitle.trim();
    (path.contains('\\') || path.contains('/')).then_some(path)
}

/// Whether `tag` names a filesystem row (`File`, `Folder`, or the lower-case
/// search-kind slugs).
fn is_file_tag(tag: &str) -> bool {
    matches!(tag, "File" | "files" | "Folder" | "folders")
}

/// Real Windows file-type icon for a `File`/`Folder` row (cached per
/// extension by [`app_icons::file_icon`]), or `None` while the extraction
/// is in flight so the caller keeps the vector tile.
fn file_row_icon(row: &Row) -> Option<Div> {
    let path = row_file_path(row)?;
    let is_dir = row.tag.eq_ignore_ascii_case("folder") || row.tag == "folders";
    app_icons::file_icon(path, is_dir).map(real_icon_slot)
}

/// A real extracted icon in its rounded clip.
///
/// The slot stays at `[layout].row_icon` (20 px) so the title column never
/// moves between an app row and a command row; the icon itself paints at
/// [`REAL_ICON_PX`] inside a `[radii].control` (5 px) clip — a square shell
/// bitmap reads as a hard square without it, and a real icon reads a hair
/// larger than the vector tiles, like Raycast's. The 1 px bleed each side
/// lands in the row's 8 px padding, so nothing clips.
fn real_icon_slot(image: Arc<RenderImage>) -> Div {
    let tokens = Tokens::get();
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(tokens.layout.row_icon))
        .child(
            div()
                .flex_shrink_0()
                .size(px(REAL_ICON_PX))
                .rounded(px(tokens.radii.control))
                .overflow_hidden()
                .child(img(image).size(px(REAL_ICON_PX))),
        )
}

/// How one result row paints its selection and its reveal fade this frame.
///
/// [`Self::for_row`] with a settled pill (`None`) and no fade clock is the
/// pre-animation row: `fill` equals `selected` and `alpha` is `None`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct RowPaint {
    /// The row paints its own `accent_soft` selection fill. Off while the
    /// sliding pill owns the highlight, so the two can never stack.
    fill: bool,
    /// Top of the sliding pill inside this row's band, when the pill is
    /// anchored here (see [`selection_pill`]).
    pill: Option<f32>,
    /// Reveal opacity (`animations::row_alpha`); `None` paints opaque.
    alpha: Option<f32>,
}

impl RowPaint {
    /// The paint for `index` from the list-wide pill and fade clock.
    fn for_row(
        index: usize,
        selected: bool,
        pill: Option<SelectionPill>,
        fade_ms: Option<u64>,
    ) -> Self {
        Self {
            fill: selected && pill.is_none(),
            pill: pill
                .filter(|pill| pill.row == index)
                .map(|pill| pill.offset),
            alpha: fade_ms.map(|elapsed| animations::row_alpha(index, elapsed, false, false)),
        }
    }
}

/// One list row: the live calculator card for `Calculator` rows
/// (CALC-01..04), a regular row otherwise.
fn list_row(
    row: &Row,
    index: usize,
    selected: bool,
    query: &str,
    desktop_state: Option<Arc<LabAppState>>,
    paint: RowPaint,
) -> gpui::Stateful<Div> {
    if row.tag == "Calculator" {
        // The card owns its own click in desktop mode (select, then copy the
        // answer through `desktop-activate`); a second row-level handler
        // would dispatch twice. The card also paints its own selection, so it
        // never takes the sliding pill — it only shares the reveal fade.
        let card = match desktop_state.as_ref() {
            Some(state) => ui_calc::calculator_card_clickable(row, selected, query, index, state),
            None => ui_calc::calculator_card(row, selected, query).id(("zug-row", index)),
        };
        return match paint.alpha {
            Some(alpha) => card.opacity(alpha),
            None => card,
        };
    }
    let row_div = result_row(row, selected, query, paint);
    let row_div = match paint.alpha {
        Some(alpha) => row_div.opacity(alpha),
        None => row_div,
    };
    with_desktop_click(row_div, &desktop_state, index, selected)
}

/// The sliding highlight, painted inside the row band that hosts it.
///
/// Absolutely positioned against its own row (`relative`), spanning the row's
/// full width with the same `radii.card` pill as the settled fill, so the
/// highlight looks identical before, during and after a slide.
fn selection_pill_layer(offset: f32) -> Div {
    let palette = active_palette();
    let tokens = Tokens::get();
    div()
        .absolute()
        .top(px(offset))
        .left_0()
        .right_0()
        .h(px(tokens.layout.row_height))
        .rounded(px(tokens.radii.card))
        .bg(gpui_color(palette.accent_soft))
}

/// One 40 px result row: single horizontal line (DESK-03, Raycast
/// parity) — icon, `Title` + inline `Subtitle`, right-aligned type tag.
///
/// Selection is a clean borderless `radii.card` pill: `palette.accent_soft`
/// fill only, no 1 px neon rim (Raycast draws a soft translucent highlight,
/// never an outline). Hover is the separate `palette.row_hover` wash, so the
/// two states can never be confused, and both boxes stay exactly the same
/// size because neither adds a border.
///
/// While the highlight is sliding (CORE-09), [`RowPaint::pill`] puts that same
/// pill inside this row at a fractional offset and [`RowPaint::fill`] drops the
/// row's own fill, so exactly one highlight is ever painted.
fn result_row(row: &Row, selected: bool, query: &str, paint: RowPaint) -> Div {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let tag_style = &tokens.type_.type_tag;
    let mut row_div = div()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.row_height))
        .px(px(layout.spacing[2]))
        .rounded(px(tokens.radii.card));
    if let Some(offset) = paint.pill {
        // First child, so the row's icon and text always paint above it.
        row_div = row_div.relative().child(selection_pill_layer(offset));
    }
    if paint.fill {
        // Soft translucent blue pill, no border: the highlight is the fill.
        row_div = row_div.bg(gpui_color(palette.accent_soft));
    } else if !selected {
        row_div = row_div.hover(|s| s.bg(gpui_color(palette.row_hover)));
    }
    let icon = if row.tag == "Application" {
        // Lab answers every app-icon request with the same synthetic
        // placeholder, so in dry-run the monogram tile is the honest
        // fallback: six apps read as six tiles, not one "V" wall.
        let extracted = if zug_platform::dry_run_enabled() {
            None
        } else {
            app_icons::get(&row.id).0
        };
        // Real icons paint at 22 px inside a 5 px rounded clip (a square
        // shell bitmap would otherwise read as a hard square); the vector
        // tiles stay at the 20 px `[layout].row_icon` slot.
        extracted.map_or_else(|| icons::row_icon_tile(row), real_icon_slot)
    } else if let Some(file_icon) = file_row_icon(row) {
        // File rows get the real Windows file-type glyph (cached per
        // extension) instead of a generic page: a `.pdf` reads as a PDF.
        file_icon
    } else {
        icons::row_icon_tile(row)
    };
    // The type column is user-facing (`files` → `Files`, `apps` →
    // `Applications`). Every row keeps it, right-aligned, like Raycast: the
    // tag is the row's type, not an echo of the section header.
    let tag = tag_label(&row.tag);
    let mut row_div = row_div
        .child(icon)
        .child(result_middle(row, selected, query));
    if !tag.is_empty() {
        // `flex_1` + `justify_end` pins the tag to the row's right edge, so
        // the type column is a true column across every section.
        row_div = row_div.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_end()
                .flex_1()
                .min_w(px(0.0))
                .flex_shrink_0()
                .text_size(px(tag_style.size))
                .font_weight(FontWeight(tag_style.weight as f32))
                .text_color(gpui_color(if selected {
                    palette.ink
                } else {
                    palette.muted
                }))
                .truncate()
                .child(tag),
        );
    }
    row_div
}

/// The result-row middle (DESK-03): `Title` + inline `Subtitle` on
/// ONE line, plus the alias badge when the whole query is an exact
/// alias of this row (SRCH-06).
///
/// The title weight is the token's 600 in **both** states: selection must
/// not change the glyph widths (that read as jitter when arrowing down the
/// list).
fn result_middle(row: &Row, selected: bool, query: &str) -> Div {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let title_style = &tokens.type_.row_title;
    let subtitle_style = &tokens.type_.row_subtitle;
    let tag_style = &tokens.type_.type_tag;
    let title_weight = title_style.weight as f32;
    // On the `accent_soft` selection fill the muted ink drops under 4.5:1
    // (≈4.25:1), so the selected row's subtitle uses the primary ink; the
    // unselected row keeps the muted subtitle.
    let subtitle_colour = if selected { palette.ink } else { palette.muted };
    let mut line = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[1]))
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .child(
            div()
                .min_w(px(0.0))
                .max_w(px(layout.window_width / 2.0))
                .text_size(px(title_style.size))
                .font_weight(FontWeight(title_weight))
                .text_color(gpui_color(palette.ink))
                .truncate()
                .child(row.title.clone()),
        );
    let redundant_app = row.tag == "Application" && row.subtitle == "Application";
    if !redundant_app {
        line = line.child(
            div()
                .flex_shrink_0()
                .text_size(px(subtitle_style.size))
                .font_weight(FontWeight(subtitle_style.weight as f32))
                .text_color(gpui_color(subtitle_colour))
                .truncate()
                .child(row.subtitle.clone()),
        );
    }
    if let Some(alias) = search::alias_badge(&row.id, query) {
        line = line.child(
            div()
                .flex_shrink_0()
                .px(px(layout.spacing[1]))
                .rounded(px(tokens.radii.control))
                .bg(gpui_color(palette.tag_bg))
                .text_size(px(tag_style.size))
                .font_weight(FontWeight(tag_style.weight as f32))
                .text_color(gpui_color(palette.accent))
                .child(alias),
        );
    }
    line
}

/// The semantic tone of a footer toast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastTone {
    /// Neutral acknowledgement.
    Info,
    /// Something completed.
    Success,
    /// Something failed.
    Error,
}

impl ToastTone {
    /// The dot colour for this tone.
    pub fn color(self, palette: &ResolvedPalette) -> zug_ui::Rgba {
        match self {
            Self::Info => palette.accent,
            Self::Success => palette.success,
            Self::Error => palette.danger,
        }
    }
}

/// Text the footer hides: initial state and panel bookkeeping, not news.
fn is_toast_noise(text: &str) -> bool {
    matches!(
        text,
        "" | "Ready" | "Zug opened" | "Idle" | "Actions open" | "Actions closed"
    )
}

/// Turns a raw toast into `(tone, human text)`, or `None` when it is noise.
///
/// Internal ids never reach the footer: `Action no-such-action-id invoked`
/// becomes `Action complete`. Error text keeps its message but gets the
/// `Error` tone (red dot), success verbs get the green dot, everything else
/// is informational.
pub fn toast_tone(text: &str) -> Option<(ToastTone, String)> {
    let trimmed = text.trim();
    if is_toast_noise(trimmed) {
        return None;
    }
    let human = humanize_toast(trimmed);
    let lower = human.to_ascii_lowercase();
    let tone = if lower.starts_with("error")
        || lower.contains("failed")
        || lower.contains("could not")
        || lower.contains("can't")
    {
        ToastTone::Error
    } else if [
        "launched",
        "copied",
        "pinned",
        "unpinned",
        "added",
        "saved",
        "created",
        "action complete",
        "done",
        "toggled",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
    {
        ToastTone::Success
    } else {
        ToastTone::Info
    };
    Some((tone, human))
}

/// Replaces internal dispatch ids with a human phrase.
///
/// Lab and desktop both dispatch through `Action <id> invoked`; the id is a
/// debug detail, so the footer shows the outcome instead of the slug.
fn humanize_toast(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("action ") && lower.ends_with(" invoked") {
        return "Action complete".to_owned();
    }
    text.to_owned()
}

/// Primary action label for the footer, from the selected row.
///
/// Pure so the label table is unit-testable headlessly.
pub fn primary_action_label(row: Option<&Row>) -> &'static str {
    match row {
        Some(row) if row.tag == "Calculator" => "Copy Answer",
        Some(row) if row.id.starts_with("settings:") || row.tag == "Windows Settings" => {
            "Open Settings"
        }
        Some(row) if row.id == "quick-ai" => "Ask AI",
        Some(row) if row.tag == "Application" => "Open Application",
        Some(row) if row.id.starts_with("quicklink:") => "Open Quicklink",
        Some(row) if row.id.starts_with("window-") => "Move Window",
        Some(_) => "Open Command",
        None => "Open",
    }
}

/// One 20 px semantic dot (`radii.pill`) for a footer toast.
fn toast_dot(tone: ToastTone, palette: &ResolvedPalette) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .size(px(6.0))
        .rounded(px(Tokens::get().radii.pill))
        .bg(gpui_color(tone.color(palette)))
}

/// One footer hint label: the `type_tag` size, a fixed weight and a caller
/// colour. Primary and secondary hints share it so they can never drift in
/// size or baseline.
fn footer_label(text: &'static str, weight: f32, color: zug_ui::Rgba) -> impl IntoElement {
    div()
        .text_size(px(Tokens::get().type_.type_tag.size))
        .font_weight(FontWeight(weight))
        .text_color(gpui_color(color))
        .child(text)
}

/// The 40 px footer: `palette.rail` under a 1 px `palette.divider`, Saturn
/// mark + toast on the left, crisp keycaps on the right.
///
/// Left is the mark alone when there is no news (`"Ready"` and friends are
/// noise, never rendered); a real toast gets a semantic dot (green success,
/// red error, accent info) and its humanised text. Right is the primary
/// label + `[Enter]` (readable mono text, not a 6 px return glyph), a
/// `1×12` hairline, then `Actions` + `[Ctrl]` `[K]`. While the action panel
/// is open (`actions_open`), the right side reads `Run [Enter] | Close [Esc]`
/// instead: Enter belongs to the focused panel row and `Actions` must not
/// advertise opening a panel that is already open. With no rows, the whole
/// right side dims: there is nothing to open and nothing to act on.
pub fn footer(
    toast_text: &str,
    selected_row: Option<&Row>,
    actions_open: bool,
) -> impl IntoElement {
    footer_interactive(toast_text, selected_row, actions_open, None)
}

/// [`footer`] with the desktop state, so the primary hint and the `Actions
/// Ctrl K` hint are real buttons: clicking the left group emits
/// `desktop-activate` and the right group `desktop-toggle-actions` (while
/// the panel is open, `Run` emits `desktop-panel-exec:<idx>` and `Close`
/// toggles it shut). Lab/standalone pass `None` and keep the plain, inert
/// hints the layout dumps expect.
fn footer_interactive(
    toast_text: &str,
    selected_row: Option<&Row>,
    actions_open: bool,
    desktop_state: Option<Arc<LabAppState>>,
) -> Div {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let style = &tokens.type_.row_subtitle;
    let enabled = selected_row.is_some();
    let label = primary_action_label(selected_row);
    // With nothing selected there is nothing to open or act on, so the
    // whole right side stays inert as well as dimmed.
    let click_state = if enabled {
        desktop_state.as_ref()
    } else {
        None
    };
    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(layout.spacing[1]))
        .child(zug_glyph(16.0));
    if let Some((tone, message)) = toast_tone(toast_text) {
        left = left.child(toast_dot(tone, &palette)).child(
            div()
                .max_w(px(320.0))
                .text_size(px(style.size))
                .font_weight(FontWeight(style.weight as f32))
                .text_color(gpui_color(palette.ink))
                .truncate()
                .child(message),
        );
    }
    let mut right = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(layout.spacing[1]));
    right = if actions_open {
        // The panel owns Enter (`Run`) and Esc (`Close`) while it is open;
        // advertising `Open Command` / `Actions` here would claim Enter
        // twice and offer to open a panel that is already open.
        right
            .child(footer_group(
                "zug-footer-run",
                format!(
                    "desktop-panel-exec:{}",
                    ui_actions::current_selected_index()
                ),
                click_state,
                footer_hint("Run", 600.0, palette.ink, kbd_chip("Enter")),
            ))
            .child(div().px(px(layout.spacing[0])).child(v_divider(12.0)))
            .child(footer_group(
                "zug-footer-close",
                "desktop-toggle-actions",
                click_state,
                footer_hint("Close", 500.0, palette.ink, kbd_chip("Esc")),
            ))
    } else {
        right
            .child(footer_group(
                "zug-footer-open",
                "desktop-activate",
                click_state,
                footer_hint(
                    label,
                    600.0,
                    if enabled { palette.ink } else { palette.muted },
                    kbd_chip("Enter"),
                ),
            ))
            .child(div().px(px(layout.spacing[0])).child(v_divider(12.0)))
            .child(footer_group(
                "zug-footer-actions",
                "desktop-toggle-actions",
                click_state,
                footer_hint("Actions", 500.0, palette.ink, kbd_combo("Ctrl+K")),
            ))
    };
    if !enabled {
        right = right.opacity(0.45);
    }
    div()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(layout.spacing[2]))
        .h(px(layout.footer_height))
        .px(px(layout.spacing[3]))
        .bg(gpui_color(palette.rail))
        .border_t(px(glass::hairline_thickness()))
        .border_color(gpui_color(palette.divider))
        .child(left)
        .child(right)
}

/// One footer hint group: the label plus its keycap(s), on the footer's
/// `spacing[1]` rhythm. The group's own padding is zero, so a hover wash
/// hugs the label without shifting the keycap column off the footer's
/// `spacing[3]` gutter.
fn footer_hint(
    label: &'static str,
    weight: f32,
    color: zug_ui::Rgba,
    keys: impl IntoElement,
) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Tokens::get().layout.spacing[1]))
        .child(footer_label(label, weight, color))
        .child(keys)
}

/// A footer hint group made clickable when the desktop state is present:
/// clicking it queues `action` through [`click_desktop_action`]. Lab and
/// standalone callers keep the same visuals with no handler.
fn footer_group(
    id: &'static str,
    action: impl Into<String>,
    desktop_state: Option<&Arc<LabAppState>>,
    content: Div,
) -> gpui::Stateful<Div> {
    let tokens = Tokens::get();
    let palette = active_palette();
    let action = action.into();
    let group = div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(tokens.layout.spacing[1]))
        .rounded(px(tokens.radii.control))
        .child(content);
    match desktop_state {
        Some(state) => {
            let state = Arc::clone(state);
            group
                .on_click(move |_, window, _| click_desktop_action(window, &state, &action))
                .hover(|s| s.bg(gpui_color(palette.row_hover)))
        }
        None => group,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zug_lab::state::{ScoreBreakdown, Section};

    fn test_row(id: &str, tag: &str) -> Row {
        Row {
            id: id.to_owned(),
            title: "Title".to_owned(),
            subtitle: "Sub".to_owned(),
            tag: tag.to_owned(),
            score: ScoreBreakdown {
                total: 0.5,
                match_score: 0.5,
                frecency: 0.5,
            },
        }
    }

    fn test_snapshot(rows: Vec<Row>) -> StateSnapshot {
        StateSnapshot {
            visible: true,
            query: String::new(),
            selection: 0,
            view: "root".to_owned(),
            actions_open: false,
            sections: vec![Section {
                id: "commands".to_owned(),
                title: "Commands".to_owned(),
            }],
            rows,
            toasts: Vec::new(),
            events: Vec::new(),
            idle: true,
        }
    }

    #[test]
    fn file_rows_resolve_the_real_windows_icon_path() {
        // Root file rows carry the path in the id *and* the subtitle.
        let mut root = test_row("root-file:C:\\Users\\dev\\notes.txt", "File");
        root.subtitle = "C:\\Users\\dev\\notes.txt".to_owned();
        assert_eq!(row_file_path(&root), Some("C:\\Users\\dev\\notes.txt"));
        // File Search rows only keep it in the subtitle.
        let mut hit = test_row("files:1", "File");
        hit.subtitle = "C:\\Users\\dev\\invoice.pdf".to_owned();
        assert_eq!(row_file_path(&hit), Some("C:\\Users\\dev\\invoice.pdf"));
        // A bare label is not a path, and nothing else asks for a file icon.
        let mut label = test_row("files:2", "Folder");
        label.subtitle = "Documents".to_owned();
        assert_eq!(row_file_path(&label), None);
        assert_eq!(row_file_path(&test_row("toggle-hdr", "Command")), None);
        // An empty id suffix still falls back to a real path.
        let mut blank_id = test_row("root-file:   ", "File");
        blank_id.subtitle = "D:\\shots\\a.png".to_owned();
        assert_eq!(row_file_path(&blank_id), Some("D:\\shots\\a.png"));
    }

    #[test]
    fn root_row_clicks_queue_desktop_intents_instead_of_faking_enter() {
        // Source scan: the selected-row click used to fake Enter through the
        // lab state, which only popped a lab `Launched:` toast. Clicks now
        // queue the `desktop-*` vocabulary lib.rs drains into the real
        // `desktop_exec` path. Needles are assembled so this test's own text
        // never satisfies them.
        const SOURCE: &str = include_str!("ui_root.rs");
        let fake_enter = concat!("state", ".press_key(");
        assert!(
            !SOURCE.contains(fake_enter),
            "row clicks must queue desktop intents, never fake a lab Enter"
        );
        assert!(
            SOURCE.contains(concat!("click_desktop", "_action")),
            "the desktop intent helper must stay wired"
        );
        assert!(
            SOURCE.contains(concat!("desktop", "-activate")),
            "the selected-row click must queue desktop-activate"
        );
    }

    #[test]
    fn footer_groups_and_compact_shells_build_in_every_mode() {
        let desktop = Arc::new(LabAppState::new());
        let row = test_row("toggle-hdr", "Command");
        // Lab/standalone: inert groups.
        let _ = footer_interactive("Ready", None, false, None);
        // Desktop: clickable primary + Actions, and the panel-open pair.
        let _ = footer_interactive(
            "Launched: Toggle HDR",
            Some(&row),
            false,
            Some(Arc::clone(&desktop)),
        );
        let _ = footer_interactive("Actions open", Some(&row), true, Some(Arc::clone(&desktop)));
        // Nothing selected: no handler is attached even with a desktop state.
        let _ = footer_interactive("Error: access denied", None, false, Some(desktop));

        let snapshot = test_snapshot(vec![test_row("toggle-hdr", "Command")]);
        let _ = root_shell(&snapshot, "Ready", None);
        let _ = root_shell_scrolled(&snapshot, "Ready", None, &ScrollHandle::new());
        let _ = result_list(&snapshot, None);
        let _ = result_list_scrolled(&snapshot, None, Some(&ScrollHandle::new()));
        // Favorites off: the strip is never even requested.
        let _ = compact_shell_with_favorites(&snapshot, false);
        let _ = compact_shell(&snapshot);
    }

    #[test]
    fn the_shell_takes_a_live_motion_frame_and_a_settled_one_is_the_lab_frame() {
        let snapshot = test_snapshot(vec![
            test_row("toggle-hdr", "Command"),
            test_row("search-files", "Command"),
        ]);
        // Settled: no pill, no fade — the lab/standalone shell exactly.
        let settled = animations::MotionFrame::settled();
        let _ = root_shell_motion(&snapshot, "Ready", None, &ScrollHandle::new(), &settled);
        let _ = result_list_motion(&snapshot, None, Some(&ScrollHandle::new()), &settled);

        // A mid-slide, mid-reveal frame builds too (desktop only; the fade is
        // half-way through row 0's stagger and the pill sits between rows).
        let animated = animations::MotionFrame {
            selection_y: Some(animations::y_for_row(0) + 17.5),
            list_fade_ms: Some(u64::from(animations::list_fade_delay_ms()) + 8),
            ..animations::MotionFrame::settled()
        };
        let _ = root_shell_motion(&snapshot, "Ready", None, &ScrollHandle::new(), &animated);
        let _ = result_list_motion(&snapshot, None, Some(&ScrollHandle::new()), &animated);
    }

    #[test]
    fn the_selection_pill_rides_the_row_band_that_hosts_it() {
        let row_height = Tokens::get().layout.row_height;
        // Exactly on a row: the pill is the row's own fill, offset 0.
        assert_eq!(
            selection_pill(animations::y_for_row(2), 6),
            Some(SelectionPill {
                row: 2,
                offset: 0.0
            })
        );
        // Mid-slide: still anchored in row 2, 17.5 px down its band.
        let pill = selection_pill(animations::y_for_row(2) + 17.5, 6).expect("pill");
        assert_eq!(pill.row, 2);
        assert!((pill.offset - 17.5).abs() < 1e-3, "{}", pill.offset);
        // A spring overshoot past the last row clamps into it.
        let overshoot = selection_pill(animations::y_for_row(9), 3).expect("pill");
        assert_eq!(overshoot.row, 2);
        assert!((overshoot.offset - row_height).abs() < 1e-3);
        // Negative overshoot above row 0 clamps to its top.
        assert_eq!(
            selection_pill(-4.0, 3),
            Some(SelectionPill {
                row: 0,
                offset: 0.0
            })
        );
        // No list (sub-view, empty list), no pill; non-finite never panics.
        assert_eq!(selection_pill(animations::y_for_row(1), 0), None);
        assert_eq!(selection_pill(f32::NAN, 4), None);
        assert_eq!(selection_pill(f32::INFINITY, 4), None);
    }

    #[test]
    fn rows_hand_the_highlight_to_the_pill_only_while_it_slides() {
        let settled = RowPaint::for_row(0, true, None, None);
        assert!(settled.fill, "a settled selected row paints its own fill");
        assert_eq!(settled.pill, None);
        assert_eq!(settled.alpha, None);

        let pill = SelectionPill {
            row: 0,
            offset: 12.0,
        };
        let sliding = RowPaint::for_row(0, true, Some(pill), None);
        assert!(!sliding.fill, "the pill owns the highlight, not the row");
        assert_eq!(sliding.pill, Some(12.0));
        // The row below the pill keeps no fill and no pill.
        let other = RowPaint::for_row(1, false, Some(pill), None);
        assert!(!other.fill);
        assert_eq!(other.pill, None);

        // The reveal stagger is per row (`row_alpha`), so row 0 leads.
        let fade = Some(u64::from(animations::list_fade_delay_ms()) + 20);
        let first = RowPaint::for_row(0, false, None, fade).alpha.expect("fade");
        let second = RowPaint::for_row(1, false, None, fade).alpha.expect("fade");
        assert!(
            first > second,
            "row 0 leads the stagger: {first} vs {second}"
        );
        // An unselected row still paints no selection fill on its own.
        let unselected = RowPaint::for_row(0, false, None, None);
        assert!(!unselected.fill);
    }

    #[test]
    fn long_text_is_fitted_with_an_ellipsis() {
        assert_eq!(fit_text("hdr", 560.0, 17.0), "hdr");
        let long = fit_text(
            "the quick brown fox jumps over the lazy dog while searching for a very long command title",
            560.0,
            17.0,
        );
        assert!(long.ends_with('\u{2026}'), "{long}");
        assert!(long.chars().count() < 75, "{long}");
        assert!(long.starts_with("the quick brown fox"));
        // Multibyte text is clipped on a char boundary, never mid-codepoint.
        let unicode = fit_text(
            "héllo wörld ünïcode résonance çava très longtemps",
            60.0,
            20.0,
        );
        assert!(unicode.ends_with('\u{2026}'));
        // Empty stays empty; a zero ceiling never panics.
        assert_eq!(fit_text("", 100.0, 17.0), "");
        assert_eq!(fit_text("abc", 0.0, 17.0), "abc");
    }

    #[test]
    fn internal_kind_tags_are_shown_as_human_labels() {
        assert_eq!(tag_label("files"), "Files");
        assert_eq!(tag_label("apps"), "Applications");
        assert_eq!(tag_label("ai"), "Quick AI");
        assert_eq!(tag_label("clipboard"), "Clipboard");
        assert_eq!(tag_label("Application"), "Application");
        assert_eq!(tag_label("Windows Settings"), "Windows Settings");
        // A lower-case kind slug is title-cased, never leaked verbatim.
        assert_eq!(tag_label("whatever"), "Whatever");
        // `apps` displays as `Applications` — the predicate still reports
        // the echo even though the list now keeps the tag on every row.
        assert!(redundant_tag(&tag_label("apps"), "Applications"));
    }

    #[test]
    fn redundant_tags_are_detected_but_never_stripped_from_the_list() {
        // The predicate still answers "does this tag echo its section?",
        // but the root list paints the tag on every row (Raycast parity:
        // `Application` / `Command` are the right-aligned type column).
        assert!(redundant_tag("Application", "Applications"));
        assert!(redundant_tag("Command", "Commands"));
        assert!(redundant_tag("Windows Settings", "Windows Settings"));
        assert!(redundant_tag(" favorites ", "Favorites"));
        assert!(!redundant_tag("Application", "Commands"));
        assert!(!redundant_tag("Calculator", "Commands"));
        assert!(!redundant_tag("", "Commands"));
        assert!(!redundant_tag("Command", ""));
        // Every row keeps a type tag, so `tag_label` must never return an
        // empty string for a row that has a tag at all.
        let row = test_row("glaze", "Application");
        assert_eq!(tag_label(&row.tag), "Application");
        let _ = result_row(&row, true, "", RowPaint::for_row(0, true, None, None));
        let _ = result_row(&row, false, "", RowPaint::for_row(0, false, None, None));
    }

    #[test]
    fn footer_toast_hides_noise_and_humanises_ids() {
        assert_eq!(toast_tone(""), None);
        assert_eq!(toast_tone("Ready"), None);
        assert_eq!(toast_tone("Zug opened"), None);
        assert_eq!(toast_tone("Actions open"), None);
        assert_eq!(toast_tone("Actions closed"), None);

        let (tone, message) = toast_tone("Action no-such-action-id invoked").expect("toast");
        assert_eq!(tone, ToastTone::Success);
        assert_eq!(message, "Action complete");
        assert!(!message.contains("no-such-action-id"));

        let (tone, message) = toast_tone("Launched: Toggle HDR").expect("toast");
        assert_eq!(tone, ToastTone::Success);
        assert_eq!(message, "Launched: Toggle HDR");

        let (tone, message) = toast_tone("Error: access denied").expect("toast");
        assert_eq!(tone, ToastTone::Error);
        assert_eq!(message, "Error: access denied");

        let (tone, message) = toast_tone("Copied to clipboard").expect("toast");
        assert_eq!(tone, ToastTone::Success);
        assert!(message.contains("Copied"));
    }

    #[test]
    fn toast_dots_use_semantic_palette_colours_never_raw_ink() {
        let palette = active_palette();
        assert_eq!(ToastTone::Success.color(&palette), palette.success);
        assert_eq!(ToastTone::Error.color(&palette), palette.danger);
        assert_eq!(ToastTone::Info.color(&palette), palette.accent);
    }

    #[test]
    fn primary_labels_stay_stable() {
        assert_eq!(primary_action_label(None), "Open");
        assert_eq!(
            primary_action_label(Some(&test_row("__zug_calculator", "Calculator"))),
            "Copy Answer"
        );
        assert_eq!(
            primary_action_label(Some(&test_row("settings:general", "Windows Settings"))),
            "Open Settings"
        );
        assert_eq!(
            primary_action_label(Some(&test_row("quick-ai", "Command"))),
            "Ask AI"
        );
        assert_eq!(
            primary_action_label(Some(&test_row("arc", "Application"))),
            "Open Application"
        );
        assert_eq!(
            primary_action_label(Some(&test_row("quicklink:docs", "Command"))),
            "Open Quicklink"
        );
        assert_eq!(
            primary_action_label(Some(&test_row("window-left-half", "Command"))),
            "Move Window"
        );
        assert_eq!(
            primary_action_label(Some(&test_row("toggle-hdr", "Command"))),
            "Open Command"
        );
    }

    #[test]
    fn empty_footer_dims_the_primary_affordances() {
        // Pure construction smoke for both states; the disabled opacity is
        // the only branch and it must not panic headlessly.
        let _ = footer("Ready", None, false);
        let _ = footer(
            "Launched: Toggle HDR",
            Some(&test_row("toggle-hdr", "Command")),
            false,
        );
        let _ = footer("Action no-such-action-id invoked", None, false);
        let _ = footer(
            "Actions open",
            Some(&test_row("toggle-hdr", "Command")),
            true,
        );
    }

    #[test]
    fn keycaps_and_surfaces_build() {
        let _ = kbd_chip("Enter");
        let _ = kbd_chip("K");
        let _ = kbd_combo("Ctrl+K");
        let _ = divider();
        let _ = v_divider(12.0);
        let _ = zug_glyph(16.0);
        let _ = caret();
        let _ = empty_state("No results");
        let _ = section_header("Commands");
    }
}
