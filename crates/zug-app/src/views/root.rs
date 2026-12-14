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
//!   (no width jitter when the selection moves). Rows stay quiet: a
//!   subtitle that only restates the title ([`visible_subtitle`]) and a
//!   right-aligned type tag whose words already appear in the title
//!   ([`visible_tag`]) are suppressed, useful context and every file
//!   path are retained, and the title/subtitle share the width that is
//!   actually left (`row_text_layout`), ellipsizing instead of clipping.
//! * **Empty state** — no section header is invented for an empty list.
//!   A calm Archivo line (`tokens.type_.family`, never the serif slot)
//!   says what failed and what to try instead, and the footer's
//!   primary/`Actions` affordances dim because there is nothing to open.
//! * **Footer** — `palette.rail` under a 1 px `palette.divider`. The left
//!   side carries the result count ([`footer_count_label`]) as subtle
//!   status text, or a real toast with its semantic dot when there is
//!   news; the search bar already carries the Saturn mark, so the footer
//!   never repeats it. Crisp JetBrains Mono keycaps (`Enter`, `Ctrl`,
//!   `K`) sit on the right, and the primary verb names the selected
//!   action ([`primary_action_label`]). Raw internal ids never leak
//!   into the toast ([`toast_tone`] humanises them).
//! * **Compact mode** — only the compact card paints
//!   (`palette.compact_bg`, `radii.modal`, 1 px `palette.border`); the
//!   expanded canvas behind it belongs to `glass::glass_root`, never here.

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

// The static `LAST_REVEALED_SELECTION` guard that used to live here is gone:
// the list now reveals the selection when the row is outside the viewport
// (see `reveal_selection`), so a stale ordinal can never swallow a reveal.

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
    let selected_row = snapshot.rows.get(snapshot.selection);
    let mut shell = div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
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
            &footer_count_label(snapshot),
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

/// A shared-state guard for a **render path**.
///
/// A panic anywhere while one of the shell's shared `Mutex`es was held poisons
/// it; `lock().expect(..)` then panics on *every* later frame, which leaves the
/// launcher permanently un-summmonable (F27). Recovering the guard paints the
/// last — possibly stale — snapshot instead, which is always better than a dead
/// window.
pub(crate) fn render_lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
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
    let rows = snapshot.rows.len();
    let plan = list_plan(snapshot);
    // Child (not row) index of every row: section headers are children too and
    // `ScrollHandle` indexes every painted child, so both the reveal and the
    // pill's band lookup need the header-aware index.
    let mut row_child = Vec::with_capacity(rows);
    for (child, item) in plan.iter().enumerate() {
        if matches!(item, ListItem::Row(_)) {
            row_child.push(child);
        }
    }
    // The pill follows the *painted* bands, not the bare grid: the list
    // interleaves ~26 px headers and one 96 px calculator card, so arithmetic
    // alone would anchor it in the wrong row while it crosses either.
    let pill = motion.selection_y.and_then(|y| {
        selection_pill_in_bands(y, rows, |row| {
            let child = *row_child.get(row)?;
            scroll
                .and_then(|scroll| scroll.bounds_for_item(child))
                .map(|band| (f32::from(band.top()), f32::from(band.size.height)))
        })
    });
    let fade_ms = motion.list_fade_ms;
    let mut index = 0_usize;
    for item in plan {
        match item {
            ListItem::Header(title) => list = list.child(section_header(title)),
            ListItem::Row(row) => {
                let selected = index == snapshot.selection;
                let is_calc = row.tag == "Calculator";
                reveal_selection(scroll, snapshot.selection, index, row_child[index]);
                list = list.child(list_row(
                    row,
                    index,
                    selected,
                    &snapshot.query,
                    desktop_state.clone(),
                    RowPaint::for_row(index, rows, selected, is_calc, pill, fade_ms),
                ));
                index += 1;
            }
        }
    }
    list
}

/// One painted child of the result list: a section header or a result row.
///
/// The plan is built once per frame so the header rules live in exactly one
/// place — the row→child mapping (which the reveal and the pill both need)
/// cannot drift from what is painted.
enum ListItem<'a> {
    Header(&'a str),
    Row(&'a Row),
}

/// Section headers and rows in paint order.
fn list_plan(snapshot: &StateSnapshot) -> Vec<ListItem<'_>> {
    let mut plan = Vec::with_capacity(snapshot.rows.len() + snapshot.sections.len());
    if snapshot.sections.len() <= 1 {
        let title = snapshot
            .sections
            .first()
            .map_or("", |section| section.title.as_str());
        if !title.is_empty() {
            plan.push(ListItem::Header(title));
        }
        plan.extend(snapshot.rows.iter().map(ListItem::Row));
        return plan;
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
            plan.push(ListItem::Header(title));
            current = Some(title);
        }
        plan.push(ListItem::Row(row));
    }
    plan
}

/// The sliding selection highlight, anchored to the row band that hosts it.
///
/// The animator's offset is a position on the [`animations::y_for_row`] grid:
/// one `[layout].row_height` step per row. The list itself is *not* that grid
/// (section headers and a 96 px calculator card sit between rows), so
/// [`selection_pill_in_bands`] resolves the grid position against the bands the
/// scroll handle actually painted, and [`selection_pill`] keeps the bare-grid
/// arithmetic for callers without geometry. Either way the pill is painted
/// *inside* the hosting row as its first child, never as a list-level overlay:
/// everything painted later (the row's own text, and the rows below it) stays
/// on top of it, which is what keeps a moving highlight from washing out a
/// line of text mid-slide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectionPill {
    /// Row index the pill is anchored in.
    pub row: usize,
    /// Top offset inside that row's band, in px.
    pub offset: f32,
    /// Height of the pill (the hosting row's own band height).
    pub height: f32,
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
    Some(SelectionPill {
        row,
        offset,
        height: row_height,
    })
}

/// [`selection_pill`] against the row bands the list actually painted.
///
/// `band_of(row)` returns that row's `(top, height)` in content-space px, which
/// the shell reads from [`ScrollHandle::bounds_for_item`] (headers included in
/// the child index). The grid position picks the hosting row and how far along
/// its travel we are; the travel itself runs from the hosting row's painted top
/// to the next row's painted top, so a section header between them is crossed
/// in the same time the bare grid would spend on it and the 96 px calculator
/// card is never assumed to be 40 px tall. A row whose geometry is missing (the
/// first frame after the list changed) falls back to [`selection_pill`].
pub fn selection_pill_in_bands(
    selection_y: f32,
    rows: usize,
    band_of: impl Fn(usize) -> Option<(f32, f32)>,
) -> Option<SelectionPill> {
    let grid = selection_pill(selection_y, rows)?;
    let Some((top, height)) = band_of(grid.row) else {
        return Some(grid);
    };
    if !top.is_finite() || !height.is_finite() || height <= 0.0 {
        return Some(grid);
    }
    if grid.row >= rows.saturating_sub(1) {
        // The last row has nowhere to slide to: it hosts the pill at its top.
        return Some(SelectionPill {
            row: grid.row,
            offset: 0.0,
            height,
        });
    }
    // How far along the *grid* between this row and the next the pill is
    // (`0.0..1.0`), then that fraction applies to the real distance instead.
    let row_height = Tokens::get().layout.row_height;
    let frac = if row_height > 0.0 {
        (selection_y - animations::y_for_row(grid.row)) / row_height
    } else {
        0.0
    }
    .clamp(0.0, 1.0);
    let span = band_of(grid.row + 1)
        .map(|(next_top, _)| next_top - top)
        .filter(|span| *span > 0.0)
        .unwrap_or(height);
    Some(SelectionPill {
        row: grid.row,
        offset: frac * span,
        height,
    })
}

/// Whether the selected child sits outside the scroll viewport.
///
/// Split out as a pure predicate so the reveal rule is unit-testable without a
/// window: all four arguments are content-space px (the scroll handle's child
/// bounds and its viewport shifted by the current offset).
fn band_out_of_view(
    band_top: f32,
    band_bottom: f32,
    viewport_top: f32,
    viewport_bottom: f32,
) -> bool {
    band_top < viewport_top || band_bottom > viewport_bottom
}

/// Scrolls `list` so the selected row is inside the viewport.
///
/// This replaced a process-wide "last revealed selection" ordinal (F9): keyed
/// on the selection *value*, it swallowed every later reveal of a selection it
/// had already seen once, so wheel-scrolling away and then typing a query left
/// the highlighted row off-screen. Asking the viewport instead is idempotent —
/// a visible selection is left alone (the wheel is never fought) and an
/// invisible one is always brought back.
fn reveal_selection(
    scroll: Option<&ScrollHandle>,
    selection: usize,
    row_index: usize,
    child_index: usize,
) {
    let Some(scroll) = scroll else {
        return;
    };
    if row_index != selection {
        return;
    }
    let offset = scroll.offset();
    let viewport = scroll.bounds();
    // `child_bounds` are content-space (offset-free), so shift the viewport by
    // the current scroll offset before comparing (the same space `top_item`
    // uses: `bounds.top() - offset.y`).
    let viewport_top = f32::from(viewport.top() - offset.y);
    let viewport_bottom = f32::from(viewport.bottom() - offset.y);
    let Some(band) = scroll.bounds_for_item(child_index) else {
        // Nothing painted yet (first frame of a new list): ask once, which for
        // an already visible row is a no-op (`scroll_to_item` splices).
        scroll.scroll_to_item(child_index);
        return;
    };
    if band_out_of_view(
        f32::from(band.top()),
        f32::from(band.bottom()),
        viewport_top,
        viewport_bottom,
    ) {
        scroll.scroll_to_item(child_index);
    }
}

/// The empty state's two lines: what missed, and the way forward.
///
fn empty_results_copy(query: &str) -> (String, String) {
    if query.trim().is_empty() {
        (
            "Nothing to show yet".to_owned(),
            "Type to search apps, files and commands.".to_owned(),
        )
    } else {
        let shown = fit_text(query.trim(), Tokens::get().layout.window_width / 2.0, 20.0);
        (
            format!("No results for \u{201C}{shown}\u{201D}"),
            "Try fewer words or check the spelling.".to_owned(),
        )
    }
}

/// Calm Archivo empty state: what missed, and the two ways forward.
fn empty_results(query: &str) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let (title, hint) = empty_results_copy(query);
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
                .child(hint),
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

pub use zug_lab::row_text::{
    footer_count_label, primary_action_label, row_file_path, tag_label, visible_subtitle,
    visible_tag,
};

/// Approximate advance width of one glyph in ems (Archivo, average).
///
/// GPUI clips a flexed text leaf inside a clipped container without drawing
/// its ellipsis (the text layout is measured against the pre-clip width), so
/// the shell fits text to a pixel ceiling itself. The estimate only has to be
/// monotonic and generous; it errs wide (0.62 em for capitals, 0.52 for
/// lowercase) so a fitted line never runs into the `Quick AI  Tab` chip.
const ELLIPSIS_EM: f32 = 0.6;

fn em_width(ch: char) -> f32 {
    if matches!(ch, 'W' | 'M' | 'w' | 'm' | '@') || !ch.is_ascii() {
        1.0
    } else if ch.is_ascii_uppercase() {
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
/// Kept as the pure predicate behind [`visible_tag`], which decides what
/// the row paints: a tag that adds the row's type stays right-aligned
/// like Raycast (`docs/reference/raycast-hq/01-root-search-dark.png`),
/// while a tag duplicating the title's own words goes quiet.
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
    /// sliding pill owns the highlight, so the two can never stack — except for
    /// the calculator card, which never hosts the pill and must keep its own
    /// fill for the whole travel (F26).
    fill: bool,
    /// Top of the sliding pill inside this row's band, when the pill is
    /// anchored here (see [`selection_pill_in_bands`]).
    pill: Option<f32>,
    /// Height of the pill when it is anchored here.
    pill_height: f32,
    /// Reveal opacity (`animations::row_alpha`); `None` paints opaque.
    alpha: Option<f32>,
}

impl RowPaint {
    /// The paint for `index` of `rows` from the list-wide pill and fade clock.
    fn for_row(
        index: usize,
        rows: usize,
        selected: bool,
        is_calc: bool,
        pill: Option<SelectionPill>,
        fade_ms: Option<u64>,
    ) -> Self {
        let hosted = pill.filter(|pill| !is_calc && pill.row == index);
        Self {
            // The card paints its own surface and never takes the pill, so it
            // keeps the selection wash while the pill is elsewhere: otherwise a
            // slide out of (or across) the card left the list with no highlight
            // at all for the whole travel.
            fill: selected && (pill.is_none() || is_calc),
            pill: hosted.map(|pill| pill.offset),
            pill_height: hosted.map_or(0.0, |pill| pill.height),
            alpha: fade_ms.map(|elapsed| animations::row_alpha(index, rows, elapsed, false, false)),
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
        // would dispatch twice. It also never hosts the sliding pill: the card
        // is 96 px tall and paints its own `palette.card` surface, so it keeps
        // the list's selection wash instead (`RowPaint::fill`), re-painting it
        // over that surface.
        let card = match desktop_state.as_ref() {
            Some(state) => ui_calc::calculator_card_clickable(row, selected, query, index, state),
            None => ui_calc::calculator_card(row, selected, query).id(("zug-row", index)),
        };
        // `accent_soft` is translucent and the card paints `palette.card`, so
        // the wash has to land on top of the card surface (last style wins).
        let card = if paint.fill {
            card.bg(gpui_color(active_palette().accent_soft))
        } else {
            card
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
/// The sliding highlight, painted inside the row band that hosts it.
///
/// Absolutely positioned against its own row (`relative`), spanning the row's
/// full width with the same `radii.card` pill as the settled fill, so the
/// highlight looks identical before, during and after a slide. `height` comes
/// from the hosting row's painted band, and `offset` may exceed it while the
/// pill crosses the gap (a section header) below the row: the row does not clip,
/// so the pill keeps travelling instead of snapping.
fn selection_pill_layer(offset: f32, height: f32) -> Div {
    let palette = active_palette();
    let tokens = Tokens::get();
    let height = if height > 0.0 {
        height
    } else {
        tokens.layout.row_height
    };
    div()
        .absolute()
        .top(px(offset))
        .left_0()
        .right_0()
        .h(px(height))
        .rounded(px(tokens.radii.card))
        .bg(gpui_color(palette.accent_soft))
}

/// Estimated advance width of `text` at `font_size`, on the same
/// generous per-glyph estimates [`fit_text`] uses.
fn estimated_text_width(text: &str, font_size: f32) -> f32 {
    if font_size <= 0.0 {
        0.0
    } else {
        text.chars().map(em_width).sum::<f32>() * font_size
    }
}

/// [`fit_text`] with a 0.75 em safety margin over `ceiling_px`, so a
/// string whose estimated width exactly fills the ceiling is not
/// clipped by [`fit_text`]'s own ellipsis reserve.
fn fit_with_margin(text: &str, ceiling_px: f32, font_size: f32) -> String {
    fit_text(text, ceiling_px + font_size * 0.75, font_size)
}

/// What one row paints in its text columns, already fitted to the width
/// the row really has: the title, the (quiet) subtitle, the (quiet) tag,
/// the alias badge, and the ceilings they were fitted to.
///
/// The tag and alias badge reserve only the width they actually need,
/// so the title/subtitle share everything that is left instead of the
/// old fixed half-window title cap. The title keeps priority up to a
/// long-title share of the line; the subtitle gets the remainder and
/// ellipsizes inside it ([`fit_with_margin`]) rather than being clipped
/// mid-word by the row.
#[derive(Clone, Debug, PartialEq)]
struct RowTextLayout {
    title: String,
    subtitle: Option<String>,
    tag: Option<String>,
    alias: Option<String>,
    /// Estimated width reserved for the tag (`0.0` when suppressed).
    tag_width_px: f32,
    /// Width available to title + subtitle + their gap.
    text_width_px: f32,
    title_ceiling_px: f32,
    /// `0.0` when there is no visible subtitle.
    subtitle_ceiling_px: f32,
}

fn row_text_layout(row: &Row, alias: Option<String>) -> RowTextLayout {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let title_style = &tokens.type_.row_title;
    let subtitle_style = &tokens.type_.row_subtitle;
    let tag_style = &tokens.type_.type_tag;
    let tag = visible_tag(row);
    let tag_width_px = tag
        .as_deref()
        .map_or(0.0, |tag| estimated_text_width(tag, tag_style.size));
    // The row's `spacing[2]` gap precedes a painted tag; a suppressed tag
    // reserves nothing at all.
    let tag_reserve = if tag.is_some() {
        tag_width_px + layout.spacing[2]
    } else {
        0.0
    };
    let alias_reserve = alias.as_deref().map_or(0.0, |alias| {
        estimated_text_width(alias, tag_style.size) + layout.spacing[1] * 2.0 + layout.spacing[1]
    });
    // List inset + row padding + icon slot + the icon→text gap come off
    // first; everything after that belongs to the text columns.
    let text_width_px = (layout.window_width
        - layout.spacing[1] * 2.0
        - layout.spacing[2] * 2.0
        - layout.row_icon
        - layout.spacing[2]
        - tag_reserve
        - alias_reserve)
        .max(0.0);
    let gap = layout.spacing[1];
    let subtitle_text = visible_subtitle(row);
    let (title_ceiling_px, subtitle_ceiling_px) = match subtitle_text {
        None => (text_width_px, 0.0),
        Some(subtitle) => {
            let title_natural = estimated_text_width(&row.title, title_style.size);
            let subtitle_natural = estimated_text_width(subtitle, subtitle_style.size);
            // A long title may take at most ~70% of the line when a
            // subtitle is present; the subtitle keeps at least the
            // smaller of its natural width and a 30% share. A short
            // title cedes everything after it to the subtitle.
            let min_subtitle_room = subtitle_natural
                .min((text_width_px * 0.30).max(layout.spacing[2] * 2.0))
                .min(text_width_px);
            let max_title = (text_width_px - gap - min_subtitle_room).max(0.0);
            let title_ceiling = title_natural.min(max_title);
            let fitted_title_width = estimated_text_width(
                &fit_with_margin(&row.title, title_ceiling, title_style.size),
                title_style.size,
            );
            let subtitle_ceiling = (text_width_px - fitted_title_width - gap).max(0.0);
            (title_ceiling, subtitle_ceiling)
        }
    };
    RowTextLayout {
        title: fit_with_margin(&row.title, title_ceiling_px, title_style.size),
        subtitle: subtitle_text
            .map(|subtitle| fit_with_margin(subtitle, subtitle_ceiling_px, subtitle_style.size)),
        tag,
        alias,
        tag_width_px,
        text_width_px,
        title_ceiling_px,
        subtitle_ceiling_px,
    }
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
        row_div = row_div
            .relative()
            .child(selection_pill_layer(offset, paint.pill_height));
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
    // `Applications`), right-aligned like Raycast — but quiet: a tag
    // whose words the title already says is suppressed
    // ([`visible_tag`]), and a kept tag takes only its own natural width
    // (`flex_shrink_0`, no `flex_1` claim on the rest of the row), so
    // the middle column keeps every pixel the tag does not need.
    let text_layout = row_text_layout(row, search::alias_badge(&row.id, query));
    let tag = text_layout.tag.clone();
    let mut row_div = row_div
        .child(icon)
        .child(result_middle(&text_layout, selected));
    if let Some(tag) = tag {
        row_div = row_div.child(
            div()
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
/// Paints the pre-fitted [`RowTextLayout`]: the title and subtitle are
/// already ellipsized to their ceilings, the subtitle flexes (`flex_1`
/// + `min_w(0)`) inside the width the title left it instead of pushing
///   past the tag, and a suppressed subtitle paints nothing — the title
///   simply gets the whole line. The title weight is the token's 600 in
///   **both** states: selection must not change the glyph widths (that
///   read as jitter when arrowing down the list).
fn result_middle(text: &RowTextLayout, selected: bool) -> Div {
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
                .flex_shrink_0()
                .min_w(px(0.0))
                .max_w(px(text.title_ceiling_px + title_style.size * 0.75))
                .text_size(px(title_style.size))
                .font_weight(FontWeight(title_weight))
                .text_color(gpui_color(palette.ink))
                .truncate()
                .child(text.title.clone()),
        );
    if let Some(subtitle) = &text.subtitle {
        line = line.child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .max_w(px(text.subtitle_ceiling_px + subtitle_style.size * 0.75))
                .text_size(px(subtitle_style.size))
                .font_weight(FontWeight(subtitle_style.weight as f32))
                .text_color(gpui_color(subtitle_colour))
                .truncate()
                .child(subtitle.clone()),
        );
    }
    if let Some(alias) = &text.alias {
        let alias = alias.clone();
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

/// The 40 px footer: `palette.rail` under a 1 px `palette.divider`, a
/// quiet status count or toast on the left, crisp keycaps on the right.
///
/// The search bar already carries the Saturn mark, so the left side
/// never repeats it. When there is no news (`"Ready"` and friends are
/// noise, never rendered) the left shows the subtle result count
/// ([`footer_count_label`], passed in by the shell that owns the
/// snapshot); a real toast replaces the count with a semantic dot
/// (green success, red error, accent info) and its humanised text.
/// Right is the primary label + `[Enter]` (readable mono text, not a
/// 6 px return glyph), a `1×12` hairline, then `Actions` + `[Ctrl]`
/// `[K]`. While the action panel is open (`actions_open`), the right
/// side reads `Run [Enter] | Close [Esc]` instead: Enter belongs to
/// the focused panel row and `Actions` must not advertise opening a
/// panel that is already open. With no rows, the whole right side
/// dims: there is nothing to open and nothing to act on.
///
/// This snapshot-free entry point paints no count (it has no row
/// total to count); the shell uses [`footer_interactive`] directly.
pub fn footer(
    toast_text: &str,
    selected_row: Option<&Row>,
    actions_open: bool,
) -> impl IntoElement {
    footer_interactive(toast_text, selected_row, actions_open, "", None)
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
    count_label: &str,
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
        .gap(px(layout.spacing[1]));
    if let Some((tone, message)) = toast_tone(toast_text) {
        // News wins over the count: a toast is transient and semantic,
        // the count is the idle filler when there is nothing to report.
        left = left.child(toast_dot(tone, &palette)).child(
            div()
                .max_w(px(320.0))
                .text_size(px(style.size))
                .font_weight(FontWeight(style.weight as f32))
                .text_color(gpui_color(palette.ink))
                .truncate()
                .child(message),
        );
    } else if !count_label.is_empty() {
        let count_style = &tokens.type_.type_tag;
        left = left.child(
            div()
                .max_w(px(320.0))
                .text_size(px(count_style.size))
                .font_weight(FontWeight(count_style.weight as f32))
                .text_color(gpui_color(palette.muted))
                .truncate()
                .child(count_label.to_owned()),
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
        // advertising the primary verb / `Actions` here would claim Enter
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

    fn named_row(id: &str, title: &str, subtitle: &str, tag: &str) -> Row {
        let mut row = test_row(id, tag);
        row.title = title.to_owned();
        row.subtitle = subtitle.to_owned();
        row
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
        const SOURCE: &str = include_str!("root.rs");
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
        let _ = footer_interactive("Ready", None, false, "1 command", None);
        // Desktop: clickable primary + Actions, and the panel-open pair.
        let _ = footer_interactive(
            "Launched: Toggle HDR",
            Some(&row),
            false,
            "1 command",
            Some(Arc::clone(&desktop)),
        );
        let _ = footer_interactive(
            "Actions open",
            Some(&row),
            true,
            "1 command",
            Some(Arc::clone(&desktop)),
        );
        // Nothing selected: no handler is attached even with a desktop state.
        let _ = footer_interactive(
            "Error: access denied",
            None,
            false,
            "0 results",
            Some(desktop),
        );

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
                offset: 0.0,
                height: row_height,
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
                offset: 0.0,
                height: row_height,
            })
        );
        // No list (sub-view, empty list), no pill; non-finite never panics.
        assert_eq!(selection_pill(animations::y_for_row(1), 0), None);
        assert_eq!(selection_pill(f32::NAN, 4), None);
        assert_eq!(selection_pill(f32::INFINITY, 4), None);
    }

    #[test]
    fn the_pill_crosses_section_headers_and_the_96_px_card_on_real_bands() {
        // Painted bands for a three-row list whose row 1 is the 96 px
        // calculator card, with a 26 px section header above and between:
        //
        //   26 header | 0..40 row 0 | 40..136 card | 136..162 header | 162..202 row 2
        let bands = [(26.0, 40.0), (66.0, 96.0), (188.0, 40.0)];
        let band_of = |row: usize| bands.get(row).copied();

        // Row 0 at its top: the pill starts at the row's painted top, not at
        // the assumed grid origin (which would be y = 0).
        let start = selection_pill_in_bands(animations::y_for_row(0), 3, band_of).expect("pill");
        assert_eq!(start.row, 0);
        assert!((start.offset - 0.0).abs() < 1e-3, "{}", start.offset);
        assert!((start.height - 40.0).abs() < 1e-3);

        // Halfway to the next row the pill is halfway down the *real* span
        // (row 0's top -> the card's top), not the assumed 40 px band.
        let mid = selection_pill_in_bands(
            animations::y_for_row(0) + Tokens::get().layout.row_height / 2.0,
            3,
            band_of,
        )
        .expect("pill");
        assert_eq!(mid.row, 0);
        assert!((mid.offset - 20.0).abs() < 1e-3, "{}", mid.offset);

        // Landing on the card: it hosts at its own top and reports its own
        // 96 px height (the shell skips the pill there and lets the card keep
        // its fill, but the geometry must not pretend it is 40 px).
        let card = selection_pill_in_bands(animations::y_for_row(1), 3, band_of).expect("pill");
        assert_eq!(card.row, 1);
        assert!((card.offset - 0.0).abs() < 1e-3);
        assert!((card.height - 96.0).abs() < 1e-3);

        // Crossing the header after the card: the travel uses the painted
        // distance (26 px gap + the row), so the last leg is not clamped to a
        // 40 px band.
        let crossing = selection_pill_in_bands(
            animations::y_for_row(1) + Tokens::get().layout.row_height,
            3,
            band_of,
        );
        // Row 2 is the last row: it hosts at offset 0.
        let crossing = crossing.expect("pill");
        assert_eq!(crossing.row, 2);
        assert!((crossing.offset - 0.0).abs() < 1e-3);

        // The last row never overflows its own band.
        let last = selection_pill_in_bands(animations::y_for_row(9), 3, band_of).expect("pill");
        assert_eq!(last.row, 2);
        assert!(last.offset.abs() < 1e-3, "{}", last.offset);

        // No geometry (first frame): the bare grid is the fallback.
        assert_eq!(
            selection_pill_in_bands(animations::y_for_row(1) + 5.0, 3, |_| None),
            selection_pill(animations::y_for_row(1) + 5.0, 3)
        );
        // A zero-height band is treated as missing geometry, never a divide
        // by zero or a NaN offset.
        let bad =
            selection_pill_in_bands(40.0, 3, |row| (row == 0).then_some((0.0, 0.0))).expect("pill");
        assert!(bad.offset.is_finite());
    }

    #[test]
    fn a_poisoned_render_lock_still_hands_back_its_state() {
        // F27: a panic while a shared lock was held used to leave the launcher
        // panicking on every later frame. `render_lock` recovers the guard, so
        // the shell keeps painting the last snapshot.
        let shared = std::sync::Arc::new(std::sync::Mutex::new(7_usize));
        let poisoner = std::sync::Arc::clone(&shared);
        let poisoned = std::thread::spawn(move || {
            let _guard = poisoner.lock().expect("fresh lock");
            panic!("poison the mutex");
        });
        assert!(poisoned.join().is_err(), "the helper thread panicked");
        assert!(shared.lock().is_err(), "the mutex is poisoned");
        let guard = render_lock(&shared);
        assert_eq!(*guard, 7, "the stale snapshot is still readable");
    }

    #[test]
    fn the_reveal_predicate_only_fires_for_a_row_outside_the_viewport() {
        // Inside the viewport: nothing to do (the wheel is never fought).
        assert!(!band_out_of_view(40.0, 80.0, 0.0, 240.0));
        assert!(!band_out_of_view(0.0, 40.0, 0.0, 240.0), "flush at the top");
        assert!(
            !band_out_of_view(200.0, 240.0, 0.0, 240.0),
            "flush at the bottom"
        );
        // Above or below the viewport: reveal.
        assert!(band_out_of_view(0.0, 40.0, 120.0, 360.0));
        assert!(band_out_of_view(400.0, 440.0, 0.0, 240.0));
        // A spring overshoot can never make a visible row look invisible.
        assert!(!band_out_of_view(120.0, 160.0, 100.0, 380.0));
    }

    #[test]
    fn rows_hand_the_highlight_to_the_pill_only_while_it_slides() {
        let settled = RowPaint::for_row(0, 4, true, false, None, None);
        assert!(settled.fill, "a settled selected row paints its own fill");
        assert_eq!(settled.pill, None);
        assert_eq!(settled.alpha, None);

        let pill = SelectionPill {
            row: 0,
            offset: 12.0,
            height: 40.0,
        };
        let sliding = RowPaint::for_row(0, 4, true, false, Some(pill), None);
        assert!(!sliding.fill, "the pill owns the highlight, not the row");
        assert_eq!(sliding.pill, Some(12.0));
        assert!((sliding.pill_height - 40.0).abs() < 1e-3);
        // The row below the pill keeps no fill and no pill.
        let other = RowPaint::for_row(1, 4, false, false, Some(pill), None);
        assert!(!other.fill);
        assert_eq!(other.pill, None);

        // The calculator card never hosts the pill (96 px, paints its own
        // surface), so it keeps the selection wash for the whole travel — that
        // was the F26 bug: sliding off the card left no highlight anywhere.
        let card = RowPaint::for_row(0, 4, true, true, Some(pill), None);
        assert!(
            card.fill && card.pill.is_none(),
            "the card keeps its fill while the pill rides elsewhere"
        );
        let unselected_card = RowPaint::for_row(0, 4, false, true, Some(pill), None);
        assert!(!unselected_card.fill);

        // The reveal stagger is per row (`row_alpha`), so row 0 leads.
        let fade = Some(u64::from(animations::list_fade_delay_ms()) + 20);
        let first = RowPaint::for_row(0, 4, false, false, None, fade)
            .alpha
            .expect("fade");
        let second = RowPaint::for_row(3, 4, false, false, None, fade)
            .alpha
            .expect("fade");
        assert!(
            first > second,
            "row 0 leads the stagger: {first} vs {second}"
        );
        // An unselected row still paints no selection fill on its own.
        let unselected = RowPaint::for_row(0, 4, false, false, None, None);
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
        // the echo; `visible_tag` decides what the row paints.
        assert!(redundant_tag(&tag_label("apps"), "Applications"));
    }

    #[test]
    fn redundant_tags_are_detected_and_title_echoes_stay_quiet() {
        // The predicate still answers "does this tag echo its section?".
        // Painting is stricter than the predicate: a tag whose own words
        // already appear in the row title is suppressed (`visible_tag`),
        // while a tag that adds the row's type stays.
        assert!(redundant_tag("Application", "Applications"));
        assert!(redundant_tag("Command", "Commands"));
        assert!(redundant_tag("Windows Settings", "Windows Settings"));
        assert!(redundant_tag(" favorites ", "Favorites"));
        assert!(!redundant_tag("Application", "Commands"));
        assert!(!redundant_tag("Calculator", "Commands"));
        assert!(!redundant_tag("", "Commands"));
        assert!(!redundant_tag("Command", ""));
        // A non-empty tag always has a label, and `Title` does not say
        // `Application`, so this row keeps its type tag.
        let row = test_row("glaze", "Application");
        assert_eq!(tag_label(&row.tag), "Application");
        assert_eq!(visible_tag(&row).as_deref(), Some("Application"));
        let _ = result_row(
            &row,
            true,
            "",
            RowPaint::for_row(0, 2, true, false, None, None),
        );
        let _ = result_row(
            &row,
            false,
            "",
            RowPaint::for_row(1, 2, false, false, None, None),
        );
    }

    #[test]
    fn quiet_rows_suppress_restating_subtitles_and_title_echo_tags() {
        // Subtitles that only restate the title go quiet (the catalog's
        // known phrases, plus the generic content-word rule).
        for row in [
            named_row(
                "search-files",
                "Search Files",
                "Find files by name",
                "files",
            ),
            named_row(
                "search-apps",
                "Search Applications",
                "Launch an app",
                "apps",
            ),
            named_row("toggle-hdr", "Toggle HDR", "Switch HDR on/off", "display"),
            named_row("open-settings", "Open Settings", "Zug settings", "settings"),
            named_row("arc", "Arc", "Application", "Application"),
            named_row("search-files", "Search Files", "Search files", "Command"),
            named_row("anything", "Anything", "", "Command"),
            named_row("anything", "Anything", "   ", "Command"),
        ] {
            assert_eq!(visible_subtitle(&row), None, "{}", row.title);
        }
        // Useful context survives: any word the title does not say keeps
        // the whole subtitle.
        for (row, expected) in [
            (
                named_row(
                    "clipboard-history",
                    "Clipboard History",
                    "Search copied items",
                    "clipboard",
                ),
                "Search copied items",
            ),
            (
                named_row(
                    "toggle-game-mode",
                    "Toggle Game Mode",
                    "Pause hotkeys in games",
                    "Command",
                ),
                "Pause hotkeys in games",
            ),
            (
                named_row("quick-ai", "Quick AI", "Ask AI about selection", "ai"),
                "Ask AI about selection",
            ),
            (
                named_row("arc", "Arc", "The Browser Company", "Application"),
                "The Browser Company",
            ),
            (
                named_row(
                    "quicklink:docs",
                    "Docs",
                    "https://example.com/docs",
                    "Command",
                ),
                "https://example.com/docs",
            ),
        ] {
            assert_eq!(visible_subtitle(&row), Some(expected), "{}", row.title);
        }
        // File paths are never dropped, whichever field carries them.
        let root_file = named_row(
            "root-file:C:\\Users\\dev\\notes.txt",
            "notes.txt",
            "C:\\Users\\dev\\notes.txt",
            "File",
        );
        assert_eq!(
            visible_subtitle(&root_file),
            Some("C:\\Users\\dev\\notes.txt")
        );
        let hit = named_row(
            "files:9",
            "invoice.pdf",
            "C:\\Users\\dev\\invoice.pdf",
            "File",
        );
        assert_eq!(visible_subtitle(&hit), Some("C:\\Users\\dev\\invoice.pdf"));
        // Tags duplicating title words are suppressed; tags that add the
        // row's type are kept.
        for row in [
            named_row("search-files", "Search Files", "", "files"),
            named_row("search-apps", "Search Applications", "", "apps"),
            named_row("open-settings", "Open Settings", "", "settings"),
            named_row("clipboard-history", "Clipboard History", "", "clipboard"),
            named_row("quick-ai", "Quick AI", "", "ai"),
        ] {
            assert_eq!(visible_tag(&row), None, "{}", row.title);
        }
        assert_eq!(
            visible_tag(&named_row("arc", "Arc", "", "Application")).as_deref(),
            Some("Application")
        );
        assert_eq!(
            visible_tag(&named_row("toggle-hdr", "Toggle HDR", "", "display")).as_deref(),
            Some("Display")
        );
        assert_eq!(
            visible_tag(&named_row("files:1", "notes.txt", "", "File")).as_deref(),
            Some("File")
        );
    }

    #[test]
    fn wide_file_names_and_paths_keep_room_for_the_tag() {
        for unit in ["WMwm", "\u{6587}\u{4ef6}"] {
            let name = unit.repeat(100);
            let path = format!("C:\\work\\{name}.txt");
            let row = named_row("hit", &name, &path, "File");
            let line = row_text_layout(&row, None);
            assert!(line.title.ends_with('\u{2026}'));
            assert!(line.subtitle.unwrap().ends_with('\u{2026}'));
            assert_eq!(line.tag.as_deref(), Some("File"));
            assert!(em_width(unit.chars().next().unwrap()) >= 1.0);
        }
    }

    #[test]
    fn row_text_gets_the_remaining_width_and_ellipsizes_long_subtitles() {
        let tokens = Tokens::get();
        let title_size = tokens.type_.row_title.size;
        let subtitle_size = tokens.type_.row_subtitle.size;
        // A short title cedes the rest of the line to the subtitle, which
        // ellipsizes inside its ceiling instead of clipping mid-word.
        let long_subtitle = "Streaming music and podcasts for focused work ".repeat(6);
        let row = named_row("arc", "Arc", long_subtitle.trim(), "Application");
        let layout = row_text_layout(&row, None);
        assert_eq!(layout.title, "Arc");
        assert_eq!(layout.tag.as_deref(), Some("Application"));
        assert!(layout.tag_width_px > 0.0, "kept tag reserves its width");
        let painted = layout.subtitle.expect("useful subtitle is kept");
        assert!(painted.ends_with('\u{2026}'), "{}", painted);
        assert!(
            estimated_text_width(&painted, subtitle_size)
                <= layout.subtitle_ceiling_px + subtitle_size,
            "subtitle fits its ceiling: {}",
            painted
        );
        let total = estimated_text_width(&layout.title, title_size)
            + tokens.layout.spacing[1]
            + estimated_text_width(&painted, subtitle_size);
        assert!(
            total <= layout.text_width_px + title_size + subtitle_size,
            "{total} within {}",
            layout.text_width_px
        );
        // A suppressed tag reserves nothing, so the text gets more room.
        let kept = row_text_layout(&named_row("arc", "Arc", "", "Application"), None);
        let suppressed = row_text_layout(
            &named_row("search-apps", "Search Applications", "", "Application"),
            None,
        );
        assert_eq!(suppressed.tag, None);
        assert_eq!(suppressed.tag_width_px, 0.0);
        assert!(
            suppressed.text_width_px > kept.text_width_px,
            "{} > {}",
            suppressed.text_width_px,
            kept.text_width_px
        );
        // With no subtitle the title may use the whole remaining width —
        // well past the old fixed half-window cap — and ellipsizes there.
        let long_title = "Toggle HDR ".repeat(30);
        let row = named_row("toggle-hdr", long_title.trim(), "", "display");
        let layout = row_text_layout(&row, None);
        assert_eq!(layout.subtitle, None);
        assert!(
            layout.title_ceiling_px > tokens.layout.window_width / 2.0,
            "ceiling {}",
            layout.title_ceiling_px
        );
        assert!(layout.title.ends_with('\u{2026}'), "{}", layout.title);
    }

    #[test]
    fn footer_count_counts_results_commands_and_items() {
        let rows = |n: usize| {
            (0..n)
                .map(|index| test_row(&format!("row-{index}"), "Command"))
                .collect::<Vec<_>>()
        };
        // Queries count results, singular included.
        let mut snapshot = test_snapshot(rows(1));
        snapshot.query = "hdr".to_owned();
        assert_eq!(footer_count_label(&snapshot), "1 result");
        snapshot.rows = rows(3);
        snapshot.query = "a".to_owned();
        assert_eq!(footer_count_label(&snapshot), "3 results");
        snapshot.rows.clear();
        assert_eq!(footer_count_label(&snapshot), "0 results");
        // Idle over a single Commands section counts commands.
        snapshot.query.clear();
        snapshot.rows = rows(6);
        assert_eq!(footer_count_label(&snapshot), "6 commands");
        snapshot.rows = rows(1);
        assert_eq!(footer_count_label(&snapshot), "1 command");
        // Idle over mixed sections counts items.
        snapshot.sections = vec![
            Section {
                id: "commands".to_owned(),
                title: "Commands".to_owned(),
            },
            Section {
                id: "applications".to_owned(),
                title: "Applications".to_owned(),
            },
        ];
        snapshot.rows = rows(4);
        assert_eq!(footer_count_label(&snapshot), "4 items");
        snapshot.rows = rows(1);
        assert_eq!(footer_count_label(&snapshot), "1 item");
    }

    #[test]
    fn empty_results_copy_offers_search_guidance() {
        let (title, hint) = empty_results_copy("");
        assert_eq!(title, "Nothing to show yet");
        assert!(hint.contains("Type to search"), "{hint}");

        let (title, hint) = empty_results_copy("hdr");
        assert_eq!(title, "No results for \u{201C}hdr\u{201D}");
        assert!(hint.contains("fewer words"), "{hint}");

        // A long query is ellipsized inside the quoted title.
        let (title, _) = empty_results_copy(&"query ".repeat(40));
        assert!(title.contains('\u{2026}'), "{title}");
        assert!(title.ends_with('\u{201D}'), "{title}");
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
            "Toggle HDR"
        );
        assert_eq!(
            primary_action_label(Some(&test_row("search-files", "Command"))),
            "Search Files"
        );
        assert_eq!(
            primary_action_label(Some(&test_row("open-settings", "Command"))),
            "Open Settings"
        );
        assert_eq!(
            primary_action_label(Some(&test_row("mystery-cmd", "Command"))),
            "Run Command"
        );
        assert_eq!(
            primary_action_label(Some(&test_row("files:1", "File"))),
            "Open"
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
