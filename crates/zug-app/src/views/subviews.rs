//! Inline desktop sub-views: Clipboard History, File Search, Emoji & Symbols,
//! Notes, Snippets and Switch Windows (DESK-04B, CLIP-04, FILE-01..10,
//! WINT-09/13, SNIP-03, WIN-17).
//!
//! Every view paints strictly from [`active_palette`] (Zug Midnight Blue /
//! Zug Crisp Ice) and `Tokens::get()` radii, type and spacing: a clean
//! 56 px top bar (back chip, Archivo search input, JetBrains Mono match
//! count), a scrollable list with `accent_soft` + `accent_border` selection,
//! a real wrapped preview (Clipboard / Files) and a `rail` footer with 1 px
//! divider and mono keycaps.
//!
//! ## Interactive vs lab rendering
//!
//! `LauncherView::desktop` renders the `*_interactive` entry points with
//! `desktop_state: Some(..)`; lab/standalone renders call the plain
//! functions, which pass `None` and attach no handlers — so lab layout
//! dumps and ui-lint nodes stay non-interactive and bit-identical. A click
//! never reaches into the shell directly: it queues a stable action id
//! through [`desktop_shell::emit_ui_action`] and the view layer drains it
//! ([`desktop_shell::take_ui_actions`]):
//!
//! * `desktop-subview-back` — leave the sub-view,
//! * `desktop-subview-click:<idx>` — select + activate list row `idx`,
//! * `desktop-clip-filter:<kind>` — set the clipboard kind filter,
//! * `desktop-window-action:<id>` — run a Switch Windows action.

use std::sync::{Arc, Mutex};

use gpui::{
    div, img, px, svg, AnyElement, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Stateful, StatefulInteractiveElement, Styled,
};
use zug_lab::LabAppState;
use zug_ui::{active_palette, Rgba, Tokens};

use crate::icons::UiIcon;
use crate::{app_icons, desktop_exec, desktop_shell, glass, gpui_color, icons};

// ── Shared chrome ──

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

// ── Virtualized list plumbing (this module's long lists) ──

/// Gutter between two list rows: the hand-built loops painted a 2 px gap, and
/// the virtualized rows keep it as a bottom pad so the row pitch stays
/// `[layout].row_height + ROW_GAP` inside the virtual column.
const ROW_GAP: f32 = 2.0;

/// The list height the virtualizer falls back to before GPUI has measured the
/// real scroll container (first frame of a window, and every headless / lab
/// render): the token window minus the 56 px top bar, the 40 px footer and
/// their two 1 px rules.
fn list_viewport_height() -> f32 {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    (layout.window_height - layout.search_bar_height - layout.footer_height - 2.0 * hairline_px())
        .max(layout.row_height)
}

/// One virtualized row cell: the row plus the [`ROW_GAP`] gutter, so the pitch
/// the column lays out matches the pitch the window maths assumes.
fn virtual_row_cell(row: impl IntoElement) -> AnyElement {
    div()
        .flex_shrink_0()
        .pb(px(ROW_GAP))
        .child(row)
        .into_any_element()
}

/// Keeps the selection inside the viewport of a virtualized list.
///
/// A virtualized list cannot lean on `ScrollHandle::scroll_to_item`: the
/// child index of a row changes as the window moves, so the reveal goes
/// through [`crate::ui_virtual::reveal_offset`] and then the scroll offset
/// itself. An unmeasured handle (first frame, lab) is left alone, because
/// [`crate::ui_virtual::virtual_column`] then paints the selection-anchored
/// window anyway — which also keeps lab captures deterministic.
fn reveal_virtual_selection(
    scroll: &gpui::ScrollHandle,
    total_rows: usize,
    selection: usize,
    row_height: f32,
) {
    let measured = f32::from(scroll.bounds().size.height);
    if measured <= 0.0 {
        return;
    }
    let offset_y = -f32::from(scroll.offset().y);
    let wanted =
        crate::ui_virtual::reveal_offset(total_rows, selection, row_height, measured, offset_y);
    if (wanted - offset_y).abs() > 0.5 {
        scroll.set_offset(gpui::point(px(0.0), px(-wanted)));
    }
}

/// The Clipboard History list's scroll handle, process-wide like
/// `ui_root`'s root list: the surface is a singleton, and the handle has to
/// outlive one render for the virtual window to follow the real offset.
fn clipboard_list_scroll() -> gpui::ScrollHandle {
    thread_local! {
        static SCROLL: gpui::ScrollHandle = gpui::ScrollHandle::new();
    }
    SCROLL.with(gpui::ScrollHandle::clone)
}

/// File Search's scroll handle (see [`clipboard_list_scroll`]).
fn file_list_scroll() -> gpui::ScrollHandle {
    thread_local! {
        static SCROLL: gpui::ScrollHandle = gpui::ScrollHandle::new();
    }
    SCROLL.with(gpui::ScrollHandle::clone)
}

/// Emoji & Symbols' scroll handle (see [`clipboard_list_scroll`]).
fn emoji_list_scroll() -> gpui::ScrollHandle {
    thread_local! {
        static SCROLL: gpui::ScrollHandle = gpui::ScrollHandle::new();
    }
    SCROLL.with(gpui::ScrollHandle::clone)
}

/// Extension view's scroll handle (see [`clipboard_list_scroll`]).
fn extension_list_scroll() -> gpui::ScrollHandle {
    thread_local! {
        static SCROLL: gpui::ScrollHandle = gpui::ScrollHandle::new();
    }
    SCROLL.with(gpui::ScrollHandle::clone)
}

/// Embedded SVG tinted from the active palette (the shared
/// `icons::ui_icon` hard-codes the light `text_secondary`, which would
/// disappear on Moonlit Pine cards).
fn palette_icon(icon: UiIcon, size_px: f32, color: Rgba) -> impl IntoElement {
    palette_icon_path(icons::ui_icon_path(icon), size_px, color)
}

/// [`palette_icon`] for a raw asset path (`icons::clipboard_kind_icon`).
fn palette_icon_path(path: &'static str, size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path(path)
        .size(px(size_px))
        .flex_shrink()
        .text_color(gpui_color(color))
}

/// Whether a render attaches the desktop click handlers.
///
/// `false` in lab/standalone (`desktop_state: None`), which keeps every
/// layout dump and ui-lint node identical to the pre-interactive shell.
fn interactive(desktop_state: &Option<Arc<LabAppState>>) -> bool {
    desktop_state.is_some()
}

/// Queues one sub-view click action for the view layer.
fn queue_subview_click(action: String) {
    desktop_shell::emit_ui_action(&action);
}

/// Attaches the shared row handler (`desktop-subview-click:<index>`) when
/// the shell is interactive; the id keeps the row hit-testable either way.
fn with_row_click(
    row: Div,
    id: (&'static str, usize),
    index: usize,
    enabled: bool,
) -> Stateful<Div> {
    let row = row.id(id);
    if !enabled {
        return row;
    }
    let action = format!("desktop-subview-click:{index}");
    row.on_click(move |_, _, _| queue_subview_click(action.clone()))
}

/// A token colour at `opacity` — used to keep quiet chrome above the
/// 4.5:1 text floor where raw `muted` on `rail`/`kbd_bg` sits just below it
/// (the known DESIGN.md gap: 4.45:1 and 4.27:1 in Birch Paper).
fn softened(color: Rgba, opacity: f32) -> gpui::Hsla {
    let hsla: gpui::Hsla = gpui_color(color).into();
    hsla.opacity(opacity)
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

/// Clean `← Back` chip: 5 px radius, `palette.surface`, 1 px border.
///
/// Interactive in desktop mode: the click queues `desktop-subview-back`,
/// which is the same thing `Esc` does.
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
        .on_click(|_, _, _| queue_subview_click("desktop-subview-back".to_owned()))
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

/// `"1 match"` / `"12 matches"` — the badge never says `"1 matches"`.
fn match_badge_label(count: usize, noun: &str) -> String {
    if count == 1 {
        return format!("1 {noun}");
    }
    let needs_es = noun.ends_with('s') || noun.ends_with("ch") || noun.ends_with('x');
    let plural = if needs_es {
        format!("{noun}es")
    } else {
        format!("{noun}s")
    };
    format!("{count} {plural}")
}

/// ONE 56 px top bar: back chip, Archivo search input with caret, mono
/// match-count badge.
fn subview_top_bar(
    placeholder: &str,
    query: &str,
    badge_label: &str,
    enabled: bool,
) -> impl IntoElement {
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
        .gap(px(0.0))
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

/// 40 px footer on `palette.rail`: view/count on the left, primary action
/// plus mono keycaps on the right. The caller paints the 1 px divider.
fn subview_footer(icon: UiIcon, left_text: String, primary_label: &str) -> impl IntoElement {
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

/// Empty state: Archivo headline + Archivo guidance (crisp UI sans, no
/// editorial serif anywhere in the launcher chrome).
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

/// Clipboard history type filters, `(label, kind)` in pill order.
const CLIPBOARD_FILTERS: [(&str, &str); 4] = [
    ("All", "all"),
    ("Text", "text"),
    ("Links", "links"),
    ("Images", "images"),
];

/// Index of the active clipboard filter in [`CLIPBOARD_FILTERS`].
fn clipboard_filter_index(query: &str) -> usize {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return 0;
    }
    CLIPBOARD_FILTERS
        .iter()
        .position(|(_, kind)| *kind != "all" && needle == *kind)
        .unwrap_or(0)
}

/// Whether a clipboard row kind (`Text`, `Links`, …) survives `kind`.
/// `Images` also covers `Files` copies of pictures, and `Links` covers
/// email addresses so nothing disappears from a filtered list.
fn clipboard_filter_matches(row_kind: &str, kind: &str) -> bool {
    let row_kind = row_kind.trim().to_ascii_lowercase();
    match kind {
        "all" => true,
        "text" => row_kind != "images",
        "links" => row_kind == "links" || row_kind == "emails",
        "images" => row_kind == "images" || row_kind == "files",
        _ => true,
    }
}

/// Index of the active clipboard filter in [`CLIPBOARD_FILTERS`] from the
/// stateful kind filter (`"links"`); an empty kind falls back to the
/// query-derived index.
fn clipboard_filter_index_for(filter_kind: &str, query: &str) -> usize {
    let kind = filter_kind.trim().to_ascii_lowercase();
    if kind.is_empty() {
        return clipboard_filter_index(query);
    }
    CLIPBOARD_FILTERS
        .iter()
        .position(|(_, candidate)| *candidate == kind)
        .unwrap_or(0)
}

/// One type-filter pill: `accent_soft` + `accent_border` when active.
///
/// In desktop mode a click queues `desktop-clip-filter:<kind>`, so the
/// pills drive the stateful [`desktop_shell::ClipboardHistoryState::filter`]
/// instead of a value derived from the query text.
fn filter_pill(
    label: &str,
    kind: &'static str,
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
        .h(px(22.0))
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
        .id(("clipboard-filter-pill", index))
        .child(label.to_owned());
    if !enabled {
        return pill;
    }
    let action = format!("desktop-clip-filter:{kind}");
    pill.on_click(move |_, _, _| queue_subview_click(action.clone()))
}

/// Clipboard top type-filter pills (`All`, `Text`, `Links`, `Images`).
fn clipboard_filter_bar(active: usize, enabled: bool) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let mut bar = div()
        .id("clipboard-type-filters")
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[1]))
        .px(px(layout.spacing[2]))
        .py(px(layout.spacing[1]))
        .flex_shrink_0();
    for (index, (label, kind)) in CLIPBOARD_FILTERS.iter().enumerate() {
        bar = bar.child(filter_pill(label, kind, index, index == active, enabled));
    }
    bar
}

/// One metadata row: quiet Archivo label left, value right.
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

/// Secondary row text: `muted` normally, softened `ink` on a selected row
/// whose `accent_soft` fill drops `muted` below the 4.5:1 text floor.
fn row_meta_color(selected: bool) -> gpui::Hsla {
    let palette = active_palette();
    if selected {
        softened(palette.ink, 0.80)
    } else {
        gpui_color(palette.muted).into()
    }
}

/// Selection + hover chrome shared by every list row.
fn row_chrome(mut row: gpui::Div, selected: bool) -> gpui::Div {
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
            .hover(|s| s.bg(gpui_color(palette.row_hover)))
    }
}

/// `Source App | Kind` → (`source`, `kind`), with `Text` as the fallback kind.
fn clipboard_source_and_kind(subtitle: &str) -> (String, String) {
    let (source, kind) = match subtitle.split_once(" | ") {
        Some((source, kind)) => (source.trim(), kind.trim()),
        None => (subtitle.trim(), "Text"),
    };
    let source = if source.is_empty() { "Unknown" } else { source };
    let kind = if kind.is_empty() { "Text" } else { kind };
    (source.to_owned(), kind.to_owned())
}

/// Clipboard rows for the live store behind `exec` (empty when no
/// store is open — lab/standalone — so the sub-view renders an
/// empty list instead of panicking).
pub fn clipboard_rows_for(
    exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
    query: &str,
) -> Vec<desktop_shell::ClipboardRow> {
    clipboard_rows_for_filter(exec, query, zug_clip::view::KindFilter::All)
}

/// [`clipboard_rows_for`] narrowed by the stateful kind filter
/// ([`desktop_shell::ClipboardHistoryState::filter`]), so a filter pill
/// changes what the list — and the selection — actually contains.
pub fn clipboard_rows_for_filter(
    exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
    query: &str,
    filter: zug_clip::view::KindFilter,
) -> Vec<desktop_shell::ClipboardRow> {
    // Render path: a poisoned lock must degrade to the last snapshot, never
    // take the launcher down on every later frame (F27).
    let store = {
        let guard = crate::ui_root::render_lock(exec);
        guard
            .desktop_hooks
            .as_ref()
            .and_then(|hooks| crate::ui_root::render_lock(hooks).clipboard_store())
    };
    let Some(store) = store else {
        return Vec::new();
    };
    let store_guard = crate::ui_root::render_lock(&store);
    desktop_shell::clipboard_rows_with_filter(&store_guard, query, filter)
}

/// One clipboard history row: per-kind icon, title, source · kind.
fn clipboard_list_row(
    row: &desktop_shell::ClipboardRow,
    selected: bool,
    index: usize,
    enabled: bool,
) -> Stateful<Div> {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let title_style = &tokens.type_.row_title;
    let (source, kind) = clipboard_source_and_kind(&row.subtitle);
    let row_div = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.row_height))
        .px(px(layout.spacing[2]))
        .child(palette_icon_path(
            icons::clipboard_kind_icon(&kind),
            16.0,
            palette.studio_whiteboard,
        ))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(layout.spacing[1]))
                .overflow_hidden()
                .child(
                    div()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(title_style.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(palette.ink))
                        .truncate()
                        .child(row.title.clone()),
                )
                .child(
                    div()
                        .font_family(tokens.type_.family_mono.clone())
                        .text_size(px(11.5))
                        .font_weight(FontWeight(400.0))
                        .text_color(row_meta_color(selected))
                        .truncate()
                        .child(format!("{source} · {kind}")),
                ),
        );
    with_row_click(
        row_chrome(row_div, selected),
        ("clipboard-row", index),
        index,
        enabled,
    )
}

/// Clipboard History shell (DESK-04B, CLIP-04): history list beside a
/// real wrapped, scrollable preview card. `Enter` pastes the selected
/// item, `Esc` returns to root search.
///
/// Lab/standalone renders call this (no click handlers, filter derived from
/// the query); the desktop shell calls [`clipboard_shell_interactive`] with
/// the stateful kind filter and the handlers attached.
pub fn clipboard_shell(
    rows: Vec<desktop_shell::ClipboardRow>,
    query: &str,
    selection: usize,
) -> impl IntoElement {
    clipboard_shell_interactive(rows, query, selection, "", None)
}

/// [`clipboard_shell`] with the stateful kind filter (`filter_kind`: one of
/// `all` / `text` / `links` / `images`, empty = derive from the query) and
/// desktop click handlers on the back chip, the pills and every row.
pub fn clipboard_shell_interactive(
    rows: Vec<desktop_shell::ClipboardRow>,
    query: &str,
    selection: usize,
    filter_kind: &str,
    desktop_state: Option<Arc<LabAppState>>,
) -> impl IntoElement {
    let enabled = interactive(&desktop_state);
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let header_style = &tokens.type_.section_header;
    let active_filter = clipboard_filter_index_for(filter_kind, query);
    let filter_bar = clipboard_filter_bar(active_filter, enabled);
    let active_kind = CLIPBOARD_FILTERS[active_filter].1;
    let rows: Vec<desktop_shell::ClipboardRow> = rows
        .into_iter()
        .filter(|row| {
            clipboard_filter_matches(&clipboard_source_and_kind(&row.subtitle).1, active_kind)
        })
        .collect();
    let count = rows.len();
    let clamped = if rows.is_empty() {
        0
    } else {
        selection.min(rows.len() - 1)
    };
    let top_bar = subview_top_bar(
        "Search clipboard history\u{2026}",
        query,
        &match_badge_label(count, "match"),
        enabled,
    );
    let left_text = format!("Clipboard History · {}", match_badge_label(count, "item"));
    let footer = subview_footer(UiIcon::Clipboard, left_text, "Paste");
    let body = if rows.is_empty() {
        let (title, guidance) = if query.is_empty() {
            (
                "No clips to show",
                "Turn on Save clipboard history in Settings, restart Zug, then copy some text.",
            )
        } else {
            (
                "No matching clips",
                "Try a shorter phrase, or clear the search to see the whole history.",
            )
        };
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .px(px(layout.spacing[4]))
            .py(px(layout.spacing[2]))
            .child(empty_guidance(title, guidance))
    } else {
        // CLIP-04: history is unbounded, so the pane builds only the rows the
        // viewport shows (`ui_virtual::virtual_column`) at the same
        // `row_height + ROW_GAP` pitch, with the same tokens and selection fill.
        let scroll = clipboard_list_scroll();
        let pitch = layout.row_height + ROW_GAP;
        reveal_virtual_selection(&scroll, count, clamped, pitch);
        let mut left_pane = div()
            .id("clipboard-history-list")
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(px(layout.window_width * 0.42))
            .px(px(layout.spacing[1]))
            .py(px(layout.spacing[1]))
            .overflow_y_scroll()
            .track_scroll(&scroll);
        left_pane = left_pane.child(crate::ui_virtual::virtual_column(
            count,
            pitch,
            list_viewport_height(),
            clamped,
            crate::ui_virtual::DEFAULT_OVERSCAN,
            Some(&scroll),
            |index| {
                virtual_row_cell(clipboard_list_row(
                    &rows[index],
                    index == clamped,
                    index,
                    enabled,
                ))
            },
        ));
        let selected = &rows[clamped];
        let (source, kind) = clipboard_source_and_kind(&selected.subtitle);
        let characters = selected.title.chars().count().to_string();
        let copied = if selected.captured_at_ms <= 0 {
            "—".to_owned()
        } else {
            zug_index::format_relative_time(
                selected.captured_at_ms / 1000,
                crate::desktop_catalog::now_unix_secs(),
            )
        };
        // `palette.card` preview: 8 px radius, 1 px border, body wraps and
        // scrolls (no `.truncate()` anywhere in the pane).
        let preview = div()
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
                            .child("Preview"),
                    )
                    .child(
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
                            .child(kind.clone()),
                    ),
            )
            .child(hairline())
            .child(
                div()
                    .id("clipboard-preview-body")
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
                    .child(selected.title.clone()),
            )
            .child(hairline())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(layout.spacing[0]))
                    .px(px(layout.spacing[2]))
                    .py(px(layout.spacing[1]))
                    .child(
                        div()
                            .font_family(tokens.type_.family.clone())
                            .text_size(px(header_style.size))
                            .font_weight(FontWeight(500.0))
                            .text_color(gpui_color(palette.muted))
                            .child("Information"),
                    )
                    .child(metadata_row("Type", kind.clone(), false))
                    .child(metadata_row("Source", source, false))
                    .child(metadata_row("Characters", characters, true))
                    .child(metadata_row("Copied", copied, false)),
            );
        let right_pane = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .px(px(layout.spacing[1]))
            .py(px(layout.spacing[1]))
            .overflow_hidden()
            .child(preview);
        div()
            .flex()
            .flex_row()
            .flex_1()
            .overflow_hidden()
            .child(left_pane)
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(hairline_px()))
                    .h_full()
                    .bg(gpui_color(palette.divider)),
            )
            .child(right_pane)
    };
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(top_bar)
        .child(hairline())
        .child(filter_bar)
        .child(body)
        .child(hairline())
        .child(footer)
}

/// One file hit: real Windows file-type icon (SVG until it decodes),
/// Archivo name, mono parent path, kind chip.
fn file_list_row(
    entry: &zug_index::entry::FileEntry,
    selected: bool,
    index: usize,
    enabled: bool,
) -> Stateful<Div> {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let title_style = &tokens.type_.row_title;
    let is_dir = entry.is_dir();
    let fallback_icon = if is_dir { UiIcon::Folder } else { UiIcon::File };
    // A real shell icon when it has decoded; the crisp SVG is the honest
    // placeholder while the extraction is in flight (and always in lab,
    // where `file_icon` returns a deterministic placeholder).
    let icon = match app_icons::file_icon(&entry.path_string(), is_dir) {
        Some(image) => img(image).size(px(16.0)).flex_shrink().into_any_element(),
        None => palette_icon(fallback_icon, 16.0, palette.studio_design).into_any_element(),
    };
    let kind_label = if is_dir {
        "folder".to_owned()
    } else {
        let extension = entry.extension();
        if extension.is_empty() {
            "file".to_owned()
        } else {
            extension
        }
    };
    let row_div = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.row_height))
        .px(px(layout.spacing[2]))
        .child(icon)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(layout.spacing[1]))
                .overflow_hidden()
                .child(
                    div()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(title_style.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(palette.ink))
                        .truncate()
                        .child(entry.file_name()),
                )
                .child(
                    div()
                        .font_family(tokens.type_.family_mono.clone())
                        .text_size(px(11.5))
                        .font_weight(FontWeight(400.0))
                        .text_color(row_meta_color(selected))
                        .truncate()
                        .child(entry.parent_dir()),
                ),
        )
        .child(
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
                .child(kind_label),
        );
    with_row_click(
        row_chrome(row_div, selected),
        ("file-row", index),
        index,
        enabled,
    )
}

/// File Search shell (DESK-04B, FILE-01..10): `Search files (or
/// ext:rs, kind:doc)…`, file name + parent dir per row. `Enter` opens
/// the selected file, `Esc` returns to root search. `pending` says
/// whether the background search for this query is still running, so an
/// empty list reads `Searching…` instead of `No results`.
///
/// The body is a 42/58 split (matching Raycast 07-file-search-dark):
/// hits on the left, a preview card (real name, path, kind, size and —
/// for text/code/markdown — a live excerpt through
/// [`zug_index::preview`]) on the right.
///
/// Lab/standalone renders call this; the desktop shell calls
/// [`file_shell_interactive`] so rows take clicks and show real Windows
/// file-type icons.
pub fn file_shell(
    hits: Vec<zug_index::entry::FileEntry>,
    query: &str,
    selection: usize,
    pending: bool,
) -> impl IntoElement {
    file_shell_interactive(hits, query, selection, pending, None)
}

/// [`file_shell`] with desktop click handlers on the back chip and rows.
pub fn file_shell_interactive(
    hits: Vec<zug_index::entry::FileEntry>,
    query: &str,
    selection: usize,
    pending: bool,
    desktop_state: Option<Arc<LabAppState>>,
) -> impl IntoElement {
    let enabled = interactive(&desktop_state);
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let count = hits.len();
    let badge = if pending && hits.is_empty() {
        "Searching\u{2026}".to_owned()
    } else {
        match_badge_label(count, "match")
    };
    let top_bar = subview_top_bar(
        "Search files (or ext:rs, kind:doc)\u{2026}",
        query,
        &badge,
        enabled,
    );
    let left_text = format!("Search Files · {}", match_badge_label(count, "item"));
    let footer = subview_footer(UiIcon::Folder, left_text, "Open");
    // FILE-01..10: one query can match tens of thousands of files, so the list
    // builds only the rows the viewport shows (`ui_virtual::virtual_column`)
    // at the same `row_height + ROW_GAP` pitch the hand-built loop painted.
    let scroll = file_list_scroll();
    let pitch = layout.row_height + ROW_GAP;
    let mut list = div()
        .id("file-search-list")
        .flex()
        .flex_col()
        .flex_1()
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[1]))
        .overflow_y_scroll()
        .track_scroll(&scroll);
    if hits.is_empty() {
        let (title, guidance) = if pending {
            (
                "Searching\u{2026}",
                "The file index is working through your disk for this query.",
            )
        } else if query.is_empty() {
            (
                "Search your files",
                "Type a name, or narrow with ext:rs or kind:doc.",
            )
        } else {
            (
                "No matching files",
                "Try a shorter name, or a filter like ext:pdf or kind:folder.",
            )
        };
        list = list.child(
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .px(px(layout.spacing[4]))
                .py(px(layout.spacing[2]))
                .child(empty_guidance(title, guidance)),
        );
    } else {
        let clamped = selection.min(count - 1);
        reveal_virtual_selection(&scroll, count, clamped, pitch);
        list = list.child(crate::ui_virtual::virtual_column(
            count,
            pitch,
            list_viewport_height(),
            clamped,
            crate::ui_virtual::DEFAULT_OVERSCAN,
            Some(&scroll),
            |index| {
                virtual_row_cell(file_list_row(
                    &hits[index],
                    index == clamped,
                    index,
                    enabled,
                ))
            },
        ));
    }
    let preview = hits
        .get(selection)
        .or_else(|| hits.first())
        .map(file_preview);
    let mut body = div()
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
        body = body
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
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(top_bar)
        .child(hairline())
        .child(body)
        .child(hairline())
        .child(footer)
}

/// [`file_shell_interactive`] with the FILE-07 Quick Look overlay painted on
/// top when `Ctrl+Y` opened one.
///
/// The overlay is absolutely positioned over the whole shell, so the list, its
/// selection and its scroll offset stay mounted behind it instead of being torn
/// down and rebuilt every time the preview closes.
pub fn file_shell_with_quick_look(
    hits: Vec<zug_index::entry::FileEntry>,
    query: &str,
    selection: usize,
    pending: bool,
    quick_look: &crate::views_media_browser::QuickLookState,
    desktop_state: Option<Arc<LabAppState>>,
) -> impl IntoElement {
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(file_shell_interactive(
            hits,
            query,
            selection,
            pending,
            desktop_state,
        ))
        .child(crate::views_media_browser::render_quick_look_overlay(
            quick_look,
        ))
}

/// Right-hand file preview card: File Name, Path, Kind, Size, then a live
/// excerpt for text/code/markdown files (Raycast 07-file-search-dark,
/// FILE-07) through `zug_index::preview`.
fn file_preview(entry: &zug_index::entry::FileEntry) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let header_style = &tokens.type_.section_header;
    let icon = if entry.is_dir() {
        UiIcon::Folder
    } else {
        UiIcon::File
    };
    let kind = if entry.is_dir() {
        "Folder".to_owned()
    } else {
        let extension = entry.extension();
        if extension.is_empty() {
            "File".to_owned()
        } else {
            format!("{} file", extension.to_uppercase())
        }
    };
    let size = if entry.is_dir() {
        "\u{2014}".to_owned()
    } else {
        zug_index::format_bytes(entry.size_bytes)
    };
    let excerpt = file_text_excerpt(entry);
    let contents = match excerpt {
        Some(excerpt) => div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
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
                            .child("Contents"),
                    )
                    .child(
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
                            .child(excerpt.subtitle),
                    ),
            )
            .child(
                div()
                    .id("file-preview-text")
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
                    .child(excerpt.body),
            ),
        None => div()
            .flex()
            .flex_1()
            .min_h(px(0.0))
            .items_center()
            .justify_center()
            .px(px(layout.spacing[3]))
            .py(px(layout.spacing[2]))
            .child(
                div()
                    .font_family(tokens.type_.family.clone())
                    .text_size(px(tokens.type_.row_subtitle.size))
                    .font_weight(FontWeight(400.0))
                    .text_color(gpui_color(palette.muted))
                    .whitespace_normal()
                    .child("No text preview for this file. Enter opens it in its app."),
            ),
    };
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
                .child(palette_icon(icon, 16.0, palette.studio_design))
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
                ),
        )
        .child(hairline())
        .child(
            div()
                .id("file-preview-meta")
                .flex()
                .flex_col()
                .gap(px(layout.spacing[1]))
                .px(px(layout.spacing[2]))
                .py(px(layout.spacing[1]))
                .child(metadata_row("File Name", entry.file_name(), false))
                .child(metadata_row("Path", entry.parent_dir(), true))
                .child(metadata_row("Kind", kind, false))
                .child(metadata_row("Size", size, true)),
        )
        .child(hairline())
        .child(contents)
}

/// One cached text excerpt for a file (`FILE-07`).
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileTextExcerpt {
    /// `"41 lines · text"` from the preview dispatcher.
    subtitle: String,
    /// First 40 lines, already trimmed by [`zug_index::preview`].
    body: String,
}

/// Bytes read for a preview excerpt: enough for the first 40 lines of any
/// source file without touching the rest of a large file.
const PREVIEW_HEADER_BYTES: u64 = 8 * 1024;

/// Files whose excerpt is memoised (the preview pane repaints on every
/// keystroke, and a re-read per frame would be a disk read per frame).
const PREVIEW_CACHE_MAX: usize = 24;

/// Cache key for one excerpt: `path`, byte length and mtime (ms), so an
/// edited file misses the cache instead of painting a stale excerpt.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ExcerptKey {
    path: String,
    len: u64,
    modified_ms: u64,
}

/// The excerpt cache, oldest first.
static FILE_EXCERPTS: Mutex<Vec<(ExcerptKey, FileTextExcerpt)>> = Mutex::new(Vec::new());

/// The text/code/markdown excerpt for `entry`, cached by path + size +
/// mtime.
///
/// Returns `None` for folders, empty files, binary formats and anything
/// the dispatcher would hand to a system preview handler — those keep the
/// metadata-only card. Never panics: an unreadable file is just `None`.
fn file_text_excerpt(entry: &zug_index::entry::FileEntry) -> Option<FileTextExcerpt> {
    if entry.is_dir() {
        return None;
    }
    let path = entry.path_string();
    let metadata = std::fs::metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() == 0 {
        return None;
    }
    let key = ExcerptKey {
        path: path.clone(),
        len: metadata.len(),
        modified_ms: metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|elapsed| elapsed.as_millis() as u64)
            .unwrap_or(0),
    };
    let cached = FILE_EXCERPTS
        .lock()
        .unwrap_or_else(|mode| mode.into_inner())
        .iter()
        .find(|(cached_key, _)| *cached_key == key)
        .map(|(_, excerpt)| excerpt.clone());
    if let Some(excerpt) = cached {
        return Some(excerpt);
    }
    let header = read_preview_header(&path)?;
    let preview = zug_index::preview::preview_for(&path, &header);
    let body = match preview.kind {
        zug_index::preview::PreviewKind::Text | zug_index::preview::PreviewKind::Markdown => {
            preview.body
        }
        _ => return None,
    };
    if body.trim().is_empty() {
        return None;
    }
    let excerpt = FileTextExcerpt {
        subtitle: preview.subtitle,
        body,
    };
    let mut cache = FILE_EXCERPTS
        .lock()
        .unwrap_or_else(|mode| mode.into_inner());
    if cache.len() >= PREVIEW_CACHE_MAX {
        cache.remove(0);
    }
    cache.push((key, excerpt.clone()));
    drop(cache);
    Some(excerpt)
}

/// The first [`PREVIEW_HEADER_BYTES`] of `path`.
fn read_preview_header(path: &str) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut header = Vec::new();
    file.take(PREVIEW_HEADER_BYTES)
        .read_to_end(&mut header)
        .ok()?;
    Some(header)
}

/// One Emoji & Symbols row: the glyph, the Archivo name and the keyword tag
/// chip, with `accent_soft` + `accent_border` on the selected row.
fn emoji_list_row(
    row: &desktop_shell::EmojiRow,
    selected: bool,
    index: usize,
    enabled: bool,
) -> Stateful<Div> {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let bg = if selected {
        gpui_color(palette.accent_soft)
    } else {
        gpui::Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        }
    };
    let border = if selected {
        gpui_color(palette.accent_border)
    } else {
        gpui::Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        }
    };
    let row_div = div()
        .id(("emoji-row", index))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.row_height))
        .px(px(layout.spacing[2]))
        .rounded(px(tokens.radii.card))
        .bg(bg)
        .border(px(hairline_px()))
        .border_color(border)
        .child(
            div()
                .w(px(28.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(18.0))
                .child(row.glyph.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .font_family(tokens.type_.family.clone())
                .text_size(px(tokens.type_.row_title.size))
                .font_weight(FontWeight(600.0))
                .text_color(gpui_color(palette.ink))
                .child(row.name.clone()),
        )
        .child(
            div()
                .font_family(tokens.type_.family.clone())
                .text_size(px(tokens.type_.type_tag.size))
                .text_color(gpui_color(palette.muted))
                .child(row.subtitle.clone()),
        );
    if enabled {
        let action = format!("desktop-subview-click:{index}");
        row_div.on_click(move |_, _, _| queue_subview_click(action.clone()))
    } else {
        row_div
    }
}

/// Emoji & Symbols picker sub-view (WINT-09).
///
/// Lab/standalone renders call this; the desktop shell calls
/// [`emoji_shell_interactive`] so rows take clicks.
pub fn emoji_shell(
    rows: &[desktop_shell::EmojiRow],
    query: &str,
    selection: usize,
) -> impl IntoElement {
    emoji_shell_interactive(rows, query, selection, None)
}

/// [`emoji_shell`] with desktop click handlers.
pub fn emoji_shell_interactive(
    rows: &[desktop_shell::EmojiRow],
    query: &str,
    selection: usize,
    desktop_state: Option<Arc<LabAppState>>,
) -> impl IntoElement {
    let enabled = interactive(&desktop_state);
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let count = rows.len();
    let badge = match_badge_label(count, "symbol");
    let top_bar = subview_top_bar("Search emoji & symbols\u{2026}", query, &badge, enabled);
    let left_text = format!("Emoji & Symbols · {}", match_badge_label(count, "item"));
    let footer = subview_footer(UiIcon::Sparkles, left_text, "Copy");

    // WINT-09: the symbol table is ~1 400 rows, so the picker builds only
    // the rows the viewport shows (`ui_virtual::virtual_column`).
    let scroll = emoji_list_scroll();
    let pitch = layout.row_height + ROW_GAP;
    let clamped = if rows.is_empty() {
        0
    } else {
        selection.min(count - 1)
    };
    let mut list = div()
        .id("emoji-picker-list")
        .flex()
        .flex_col()
        .flex_1()
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[1]))
        .overflow_y_scroll()
        .track_scroll(&scroll);

    if rows.is_empty() {
        list = list.child(
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .px(px(layout.spacing[4]))
                .child(empty_guidance(
                    "No matching emoji or symbols",
                    "Try a short keyword like fire, arrow, check, or heart.",
                )),
        );
    } else {
        reveal_virtual_selection(&scroll, count, clamped, pitch);
        list = list.child(crate::ui_virtual::virtual_column(
            count,
            pitch,
            list_viewport_height(),
            clamped,
            crate::ui_virtual::DEFAULT_OVERSCAN,
            Some(&scroll),
            |index| {
                virtual_row_cell(emoji_list_row(
                    &rows[index],
                    index == clamped,
                    index,
                    enabled,
                ))
            },
        ));
    }

    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(top_bar)
        .child(hairline())
        .child(list)
        .child(hairline())
        .child(footer)
}

// -- Extension views (EXT-01, EXT-03) --

/// Row pitch of the extension list: `[layout].row_height` plus the row gutter.
fn extension_pitch() -> f32 {
    Tokens::get().layout.row_height + ROW_GAP
}

/// `List` / `SearchList` / `Detail` / `Form` / `Grid` (or `script`) as the
/// badge names it (`SEARCH LIST`, `DETAIL`, ...).
fn extension_kind_label(kind: &str) -> String {
    kind.replace('_', " ").to_ascii_uppercase()
}

/// The search placeholder the view itself asked for, or a title-based one.
fn extension_placeholder(state: &crate::ext_runtime::ExtensionViewState) -> String {
    use zug_ext::ui::ExtensionView;
    let placeholder = match state.view() {
        Some(ExtensionView::List(list)) => list.placeholder.clone(),
        Some(ExtensionView::SearchList(list)) => list.placeholder.clone(),
        _ => String::new(),
    };
    if placeholder.trim().is_empty() {
        format!("Search {}\u{2026}", state.title())
    } else {
        placeholder
    }
}

/// The footer's left-hand summary and the primary verb for the open view.
fn extension_footer_text(
    state: &crate::ext_runtime::ExtensionViewState,
    count: usize,
) -> (String, &'static str) {
    use zug_ext::ui::ExtensionView;
    let noun = match state.view() {
        Some(ExtensionView::Form(_)) => "field",
        Some(ExtensionView::Grid(_)) => "tile",
        Some(ExtensionView::Detail(_)) => "detail",
        _ => "row",
    };
    let mut left = format!(
        "{} \u{00B7} {}",
        state.title(),
        match_badge_label(count, noun)
    );
    if let Some(output) = state.output() {
        left.push_str(&format!(" \u{00B7} exit {}", output.exit_code));
    }
    let primary = match state.view() {
        Some(ExtensionView::Form(_)) => "Submit",
        Some(ExtensionView::Detail(_)) => "Copy",
        _ if state.output().is_some() => "Copy",
        _ => "Open",
    };
    (left, primary)
}

/// One right-aligned accessory chip (`↵`, `Copy`, an icon glyph).
fn extension_accessory(accessory: &zug_ext::ui::Accessory) -> impl IntoElement {
    use zug_ext::ui::AccessoryKind;
    let tokens = Tokens::get();
    let palette = active_palette();
    let color = if accessory.kind == AccessoryKind::Copy {
        palette.accent
    } else {
        palette.tag_text
    };
    let label = if accessory.label.trim().is_empty() {
        accessory.value.clone()
    } else {
        accessory.label.clone()
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .h(px(20.0))
        .px(px(tokens.layout.spacing[1]))
        .rounded(px(tokens.radii.control))
        .bg(gpui_color(palette.tag_bg))
        .font_family(tokens.type_.family_mono.clone())
        .text_size(px(11.0))
        .font_weight(FontWeight(500.0))
        .text_color(gpui_color(color))
        .child(label)
}

/// One row of a `List` / `SearchList` / form / table / Script Command output.
///
/// A `stderr` output row carries the host's `stderr` subtitle and paints in
/// `danger`, so a script that failed is visible instead of looking like
/// ordinary output.
fn extension_list_row(item: &zug_ext::ui::ListItem, selected: bool) -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let is_stderr = item.subtitle == "stderr";
    let ink = if is_stderr {
        palette.danger
    } else {
        palette.ink
    };
    let meta = if item.detail.trim().is_empty() {
        item.subtitle.clone()
    } else {
        item.detail.clone()
    };
    let meta_color = if is_stderr {
        gpui::Hsla::from(gpui_color(palette.danger))
    } else {
        row_meta_color(selected)
    };
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.row_height))
        .px(px(layout.spacing[2]))
        .child(palette_icon(
            UiIcon::Command,
            16.0,
            if selected {
                palette.accent
            } else {
                palette.muted
            },
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .child(
                    div()
                        .truncate()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(tokens.type_.row_title.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(ink))
                        .child(item.title.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .font_family(tokens.type_.family_mono.clone())
                        .text_size(px(11.5))
                        .font_weight(FontWeight(400.0))
                        .text_color(meta_color)
                        .child(meta),
                ),
        );
    for accessory in &item.accessories {
        row = row.child(extension_accessory(accessory));
    }
    row_chrome(row, selected)
}

/// Scrollable row body shared by `List`, `SearchList`, tables, charts, kanban
/// cards, action panels and Script Command output.
fn extension_rows_body(
    rows: &[&zug_ext::ui::ListItem],
    selection: usize,
    query: &str,
) -> AnyElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let scroll = extension_list_scroll();
    let pitch = extension_pitch();
    let list = div()
        .id("extension-view-list")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[1]))
        .overflow_y_scroll()
        .track_scroll(&scroll);
    if rows.is_empty() {
        let (title, body) = if query.trim().is_empty() {
            ("Nothing to show", "This view returned no rows.")
        } else {
            (
                "No matching rows",
                "Try a shorter search, or clear it to see every row.",
            )
        };
        return list
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .px(px(layout.spacing[4]))
                    .child(empty_guidance(title, body)),
            )
            .into_any_element();
    }
    reveal_virtual_selection(&scroll, rows.len(), selection, pitch);
    list.child(crate::ui_virtual::virtual_column(
        rows.len(),
        pitch,
        list_viewport_height(),
        selection,
        crate::ui_virtual::DEFAULT_OVERSCAN,
        Some(&scroll),
        |index| virtual_row_cell(extension_list_row(rows[index], index == selection)),
    ))
    .into_any_element()
}

/// `Detail`: the markdown body in a `palette.card` well, then the metadata
/// rows (`Status`, `Version`, ...). Bounded by the view's own metadata list,
/// so it paints every row.
fn extension_detail_body(
    detail: &zug_ext::ui::DetailView,
    rows: &[&zug_ext::ui::ListItem],
    selection: usize,
) -> AnyElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let title = if detail.title.trim().is_empty() {
        "Detail".to_owned()
    } else {
        detail.title.clone()
    };
    let body = if detail.markdown.trim().is_empty() {
        "No detail text.".to_owned()
    } else {
        detail.markdown.clone()
    };
    let mut pane = div()
        .id("extension-view-detail")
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
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap(px(layout.spacing[1]))
                .p(px(layout.spacing[2]))
                .rounded(px(tokens.radii.card))
                .bg(gpui_color(palette.card))
                .border(px(hairline_px()))
                .border_color(gpui_color(palette.border))
                .child(
                    div()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(tokens.type_.row_title.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(palette.ink))
                        .child(title),
                )
                .child(
                    div()
                        .whitespace_normal()
                        .font_family(tokens.type_.family_mono.clone())
                        .text_size(px(tokens.type_.row_subtitle.size))
                        .font_weight(FontWeight(400.0))
                        .text_color(gpui_color(palette.ink))
                        .child(body),
                ),
        );
    for (index, row) in rows.iter().enumerate() {
        pane = pane.child(
            div()
                .flex_shrink_0()
                .child(extension_list_row(row, index == selection)),
        );
    }
    pane.into_any_element()
}

/// `Form`: the field rows plus the submit verb the form declared.
fn extension_form_body(
    form: &zug_ext::ui::FormView,
    rows: &[&zug_ext::ui::ListItem],
    selection: usize,
) -> AnyElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let submit = if form.submit_title.trim().is_empty() {
        "Submit".to_owned()
    } else {
        form.submit_title.clone()
    };
    // The field rows scroll; the submit verb stays pinned under them.
    let body = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .child(extension_rows_body(rows, selection, ""))
        .child(hairline())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .gap(px(layout.spacing[1]))
                .h(px(layout.row_height))
                .px(px(layout.spacing[2]))
                .child(mono_keycap("\u{21B5}"))
                .child(
                    div()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(tokens.type_.type_tag.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(palette.accent))
                        .child(submit),
                ),
        );
    body.into_any_element()
}

/// `Grid`: tiles on the declared column count, virtualized by grid row so a
/// large image grid still builds only what the viewport shows.
fn extension_grid_body(grid: &zug_ext::ui::GridView, selection: usize) -> AnyElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let columns = usize::from(grid.columns.max(1));
    let grid_rows = grid.grid_rows();
    let scroll = extension_list_scroll();
    // A tile is taller than a list row (title + subtitle + token padding).
    let tile_height = layout.row_height * 1.6;
    let pitch = tile_height + ROW_GAP;
    let mut body = div()
        .id("extension-view-grid")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[1]))
        .overflow_y_scroll()
        .track_scroll(&scroll);
    if grid.items.is_empty() {
        return body
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .px(px(layout.spacing[4]))
                    .child(empty_guidance(
                        "Nothing to show",
                        "This grid returned no tiles.",
                    )),
            )
            .into_any_element();
    }
    let selected_row = selection / columns;
    reveal_virtual_selection(&scroll, grid_rows, selected_row, pitch);
    body = body.child(crate::ui_virtual::virtual_column(
        grid_rows,
        pitch,
        list_viewport_height(),
        selected_row,
        crate::ui_virtual::DEFAULT_OVERSCAN,
        Some(&scroll),
        |row_index| {
            let mut row = div().flex().flex_row().gap(px(ROW_GAP)).flex_shrink_0();
            for offset in 0..columns {
                let Some(item) = grid.items.get(row_index * columns + offset) else {
                    break;
                };
                let selected = row_index * columns + offset == selection;
                let tile = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.0))
                    .justify_center()
                    .gap(px(2.0))
                    .h(px(tile_height))
                    .px(px(layout.spacing[2]))
                    .child(
                        div()
                            .truncate()
                            .font_family(tokens.type_.family.clone())
                            .text_size(px(tokens.type_.row_title.size))
                            .font_weight(FontWeight(600.0))
                            .text_color(gpui_color(palette.ink))
                            .child(item.title.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_family(tokens.type_.family_mono.clone())
                            .text_size(px(11.5))
                            .text_color(row_meta_color(selected))
                            .child(item.subtitle.clone()),
                    );
                row = row.child(row_chrome(tile, selected));
            }
            div()
                .flex_shrink_0()
                .pb(px(ROW_GAP))
                .child(row)
                .into_any_element()
        },
    ));
    body.into_any_element()
}

/// Extension command view (EXT-01, EXT-03): the declarative `List` /
/// `SearchList` / `Grid` / `Detail` / `Form` an extension returned, or a Script
/// Command's cleaned output rows.
///
/// Pure: everything is read from `state`, so lab renders and unit tests paint
/// the same frame, and every colour/size comes from [`active_palette`] /
/// [`Tokens::get`]. Long row lists go through
/// [`crate::ui_virtual::virtual_column`], so a 10 000-row extension view builds
/// only the rows the window shows.
pub fn render_extension_view(state: &crate::ext_runtime::ExtensionViewState) -> impl IntoElement {
    use zug_ext::ui::ExtensionView;
    let kind = state.kind();
    let rows = state.rows();
    let count = rows.len();
    let selection = if count == 0 {
        0
    } else {
        state.selection().min(count - 1)
    };
    let placeholder = extension_placeholder(state);
    let badge = format!(
        "{} \u{00B7} {}",
        extension_kind_label(kind),
        match_badge_label(count, "row")
    );
    let top_bar = subview_top_bar(&placeholder, state.query(), &badge, false);
    let (left_text, primary) = extension_footer_text(state, count);
    let footer = subview_footer(UiIcon::Command, left_text, primary);
    let body: AnyElement = match state.view() {
        Some(ExtensionView::Grid(grid)) if state.query().trim().is_empty() => {
            extension_grid_body(grid, selection)
        }
        Some(ExtensionView::Detail(detail)) => extension_detail_body(detail, &rows, selection),
        Some(ExtensionView::Form(form)) => extension_form_body(form, &rows, selection),
        _ => extension_rows_body(&rows, selection, state.query()),
    };
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(top_bar)
        .child(hairline())
        .child(body)
        .child(hairline())
        .child(footer)
}

/// Markdown Notes browser sub-view (WINT-13).
///
/// Lab/standalone renders call this; the desktop shell calls
/// [`notes_shell_interactive`] so rows take clicks and an inline composer
/// (`Ctrl+N` → [`desktop_shell::DraftEditor::note`]) paints above the list.
pub fn notes_shell(
    notes: &[&zug_win::notes::Note],
    query: &str,
    selection: usize,
) -> impl IntoElement {
    notes_shell_interactive(notes, query, selection, None, None)
}

/// [`notes_shell`] with an optional inline note composer and desktop click
/// handlers.
pub fn notes_shell_interactive(
    notes: &[&zug_win::notes::Note],
    query: &str,
    selection: usize,
    draft: Option<&desktop_shell::DraftEditor>,
    desktop_state: Option<Arc<LabAppState>>,
) -> impl IntoElement {
    let enabled = interactive(&desktop_state);
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let count = notes.len();
    let badge = match_badge_label(count, "note");
    let top_bar = subview_top_bar("Search markdown notes\u{2026}", query, &badge, enabled);
    let left_text = format!("Notes · {}", match_badge_label(count, "note"));
    let footer = subview_footer(UiIcon::Command, left_text, "Copy Note");
    let composer = draft.map(draft_composer);

    let body = if notes.is_empty() {
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .px(px(layout.spacing[4]))
            .child(empty_guidance(
                if query.is_empty() {
                    "No notes yet"
                } else {
                    "No matching notes"
                },
                "Press Ctrl+N to create a new note.",
            ))
    } else {
        let mut list = div()
            .id("notes-list")
            .flex()
            .flex_col()
            .w(px(280.0))
            .gap(px(2.0))
            .px(px(layout.spacing[1]))
            .py(px(layout.spacing[1]))
            .overflow_y_scroll();

        for (index, note) in notes.iter().enumerate() {
            let selected = index == selection;
            let bg = if selected {
                gpui_color(palette.accent_soft)
            } else {
                gpui::Rgba {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }
            };
            let border = if selected {
                gpui_color(palette.accent_border)
            } else {
                gpui::Rgba {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }
            };
            let title = if note.title.is_empty() {
                note.file_name.clone()
            } else {
                note.title.clone()
            };
            list = list.child(with_row_click(
                div()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .h(px(layout.row_height))
                    .px(px(layout.spacing[2]))
                    .rounded(px(tokens.radii.card))
                    .bg(bg)
                    .border(px(hairline_px()))
                    .border_color(border)
                    .child(
                        div()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .font_family(tokens.type_.family.clone())
                            .text_size(px(tokens.type_.row_title.size))
                            .font_weight(FontWeight(600.0))
                            .text_color(gpui_color(palette.ink))
                            .child(title),
                    ),
                ("note-row", index),
                index,
                enabled,
            ));
        }

        let preview_note = notes.get(selection).or_else(|| notes.first());
        let preview_text = preview_note.map(|n| n.body.clone()).unwrap_or_default();
        let preview = div()
            .id("notes-preview")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .p(px(layout.spacing[3]))
            .overflow_y_scroll()
            .font_family(tokens.type_.family.clone())
            .text_size(px(13.0))
            .text_color(gpui_color(palette.ink))
            .child(preview_text);

        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .child(list)
            .child(vertical_hairline(376.0))
            .child(preview)
    };

    let mut shell = div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(top_bar)
        .child(hairline());
    if let Some(composer) = composer {
        shell = shell.child(composer);
    }
    shell.child(body).child(hairline()).child(footer)
}

/// Snippets browser sub-view (SNIP-03).
///
/// Lab/standalone renders call this; the desktop shell calls
/// [`snippets_shell_interactive`] so rows take clicks and an inline composer
/// (`Ctrl+N` → [`desktop_shell::DraftEditor::snippet`]) paints above the list.
pub fn snippets_shell(
    snippets: &[zug_snip::Snippet],
    query: &str,
    selection: usize,
) -> impl IntoElement {
    snippets_shell_interactive(snippets, query, selection, None, None)
}

/// [`snippets_shell`] with an optional inline snippet composer and desktop
/// click handlers.
pub fn snippets_shell_interactive(
    snippets: &[zug_snip::Snippet],
    query: &str,
    selection: usize,
    draft: Option<&desktop_shell::DraftEditor>,
    desktop_state: Option<Arc<LabAppState>>,
) -> impl IntoElement {
    let enabled = interactive(&desktop_state);
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let count = snippets.len();
    let badge = match_badge_label(count, "snippet");
    let top_bar = subview_top_bar(
        "Search snippets by name or keyword\u{2026}",
        query,
        &badge,
        enabled,
    );
    let left_text = format!("Snippets · {}", match_badge_label(count, "snippet"));
    let footer = subview_footer(UiIcon::Command, left_text, "Copy Expanded");
    let composer = draft.map(draft_composer);

    let body = if snippets.is_empty() {
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .px(px(layout.spacing[4]))
            .child(empty_guidance(
                if query.is_empty() {
                    "No snippets saved"
                } else {
                    "No matching snippets"
                },
                "Press Ctrl+N to create a new snippet.",
            ))
    } else {
        let mut list = div()
            .id("snippets-list")
            .flex()
            .flex_col()
            .w(px(280.0))
            .gap(px(2.0))
            .px(px(layout.spacing[1]))
            .py(px(layout.spacing[1]))
            .overflow_y_scroll();

        for (index, snippet) in snippets.iter().enumerate() {
            let selected = index == selection;
            let bg = if selected {
                gpui_color(palette.accent_soft)
            } else {
                gpui::Rgba {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }
            };
            let border = if selected {
                gpui_color(palette.accent_border)
            } else {
                gpui::Rgba {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }
            };
            list = list.child(with_row_click(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(layout.spacing[1]))
                    .h(px(layout.row_height))
                    .px(px(layout.spacing[2]))
                    .rounded(px(tokens.radii.card))
                    .bg(bg)
                    .border(px(hairline_px()))
                    .border_color(border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .font_family(tokens.type_.family.clone())
                            .text_size(px(tokens.type_.row_title.size))
                            .font_weight(FontWeight(600.0))
                            .text_color(gpui_color(palette.ink))
                            .child(snippet.name.clone()),
                    )
                    .child(
                        div()
                            .font_family(tokens.type_.family_mono.clone())
                            .text_size(px(11.0))
                            .text_color(gpui_color(palette.muted))
                            .child(snippet.keyword.clone()),
                    ),
                ("snippet-row", index),
                index,
                enabled,
            ));
        }

        let preview_body = snippets
            .get(selection)
            .or_else(|| snippets.first())
            .map(|s| s.body.clone())
            .unwrap_or_default();
        let preview = div()
            .id("snippets-preview")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .p(px(layout.spacing[3]))
            .overflow_y_scroll()
            .font_family(tokens.type_.family_mono.clone())
            .text_size(px(12.5))
            .text_color(gpui_color(palette.ink))
            .child(preview_body);

        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .child(list)
            .child(vertical_hairline(376.0))
            .child(preview)
    };

    let mut shell = div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(top_bar)
        .child(hairline());
    if let Some(composer) = composer {
        shell = shell.child(composer);
    }
    shell.child(body).child(hairline()).child(footer)
}

/// Inline “new note / new snippet” composer (`Ctrl+N`).
///
/// One card above the list: a header (`New Note` / `New Snippet`), one line
/// per field with the caret on the focused one, and the commit/cancel hint
/// (`Enter` saves, `Tab` next field, `Esc` cancels). The state lives in
/// [`desktop_shell::DraftEditor`]; this only paints it.
fn draft_composer(draft: &desktop_shell::DraftEditor) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let header_style = &tokens.type_.section_header;
    let subtitle = &tokens.type_.row_subtitle;
    let mut fields = div().flex().flex_col().gap(px(layout.spacing[0]));
    for index in 0..draft.field_count() {
        let focused = index == draft.field;
        let value = draft.field_value(index).to_owned();
        let line = if value.is_empty() {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[0]))
                .font_family(tokens.type_.family.clone())
                .text_size(px(subtitle.size))
                .text_color(gpui_color(palette.muted))
                .child(draft.field_label(index))
        } else {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[0]))
                .font_family(tokens.type_.family.clone())
                .text_size(px(subtitle.size))
                .text_color(gpui_color(palette.ink))
                .child(value)
        };
        let line = if focused { line.child(caret()) } else { line };
        fields = fields.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[1]))
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(64.0))
                        .font_family(tokens.type_.family_mono.clone())
                        .text_size(px(11.0))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(palette.muted))
                        .child(draft.field_label(index)),
                )
                .child(line),
        );
    }
    let mut card = div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap(px(layout.spacing[1]))
        .mx(px(layout.spacing[2]))
        .my(px(layout.spacing[1]))
        .px(px(layout.spacing[2]))
        .py(px(layout.spacing[1]))
        .rounded(px(tokens.radii.card))
        .bg(gpui_color(palette.card))
        .border(px(hairline_px()))
        .border_color(gpui_color(palette.accent_border))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(layout.spacing[2]))
                .child(
                    div()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(header_style.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(palette.ink))
                        .child(draft.label()),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_shrink_0()
                        .gap(px(layout.spacing[1]))
                        .child(mono_keycap("Tab"))
                        .child(mono_keycap("Enter"))
                        .child(mono_keycap("Esc")),
                ),
        )
        .child(fields);
    if let Some(error) = &draft.error {
        card = card.child(
            div()
                .font_family(tokens.type_.family.clone())
                .text_size(px(subtitle.size))
                .text_color(gpui_color(palette.danger))
                .child(error.clone()),
        );
    }
    card
}

/// Switch Windows sub-view (WIN-17): the live MRU window list.
///
/// Rows come from [`desktop_shell::WindowSwitcherState`] (backed by
/// `zug_wm::switcher`: visible, non-cloaked, non-tool windows, MRU first).
/// `Enter` switches to the selected window, `Ctrl+K` opens its actions,
/// `Esc` returns to root search.
pub fn window_switcher_view(
    rows: &[desktop_shell::WindowSwitcherRow],
    query: &str,
    selection: usize,
    desktop_state: Option<Arc<LabAppState>>,
) -> impl IntoElement {
    let enabled = interactive(&desktop_state);
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let title_style = &tokens.type_.row_title;
    let count = rows.len();
    let badge = match_badge_label(count, "window");
    let top_bar = subview_top_bar("Search windows\u{2026}", query, &badge, enabled);
    let left_text = format!(
        "Switch Windows · {} · Ctrl+K actions",
        match_badge_label(count, "window")
    );
    let footer = subview_footer(UiIcon::WindowSplit, left_text, "Switch");
    let clamped = if rows.is_empty() {
        0
    } else {
        selection.min(rows.len() - 1)
    };

    let body = if rows.is_empty() {
        let (title, guidance) = if query.is_empty() {
            (
                "No windows to switch to",
                "Open an app, then run Switch Windows again.",
            )
        } else {
            (
                "No matching windows",
                "Try a shorter app name or part of the window title.",
            )
        };
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .px(px(layout.spacing[4]))
            .py(px(layout.spacing[2]))
            .child(empty_guidance(title, guidance))
            .into_any_element()
    } else {
        let mut left_pane = div()
            .id("window-switcher-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .gap(px(2.0))
            .px(px(layout.spacing[1]))
            .py(px(layout.spacing[1]))
            .overflow_y_scroll();
        for (index, row) in rows.iter().enumerate() {
            let selected = index == clamped;
            let row_div = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[2]))
                .h(px(layout.row_height))
                .px(px(layout.spacing[2]))
                .child(palette_icon(
                    UiIcon::WindowSplit,
                    16.0,
                    if selected {
                        palette.accent
                    } else {
                        palette.muted
                    },
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .child(
                            div()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .font_family(tokens.type_.family.clone())
                                .text_size(px(title_style.size))
                                .font_weight(FontWeight(600.0))
                                .text_color(gpui_color(palette.ink))
                                .child(row.title.clone()),
                        )
                        .child(
                            div()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .font_family(tokens.type_.family_mono.clone())
                                .text_size(px(11.5))
                                .text_color(row_meta_color(selected))
                                .child(row.subtitle()),
                        ),
                );
            left_pane = left_pane.child(with_row_click(
                row_chrome(row_div, selected),
                ("window-row", index),
                index,
                enabled,
            ));
        }
        left_pane.into_any_element()
    };

    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(top_bar)
        .child(hairline())
        .child(body)
        .child(hairline())
        .child(footer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_subtitles_split_into_source_and_kind() {
        assert_eq!(
            clipboard_source_and_kind("Chrome | Text"),
            ("Chrome".to_owned(), "Text".to_owned())
        );
        assert_eq!(
            clipboard_source_and_kind("Explorer"),
            ("Explorer".to_owned(), "Text".to_owned())
        );
        assert_eq!(
            clipboard_source_and_kind(" | Link"),
            ("Unknown".to_owned(), "Link".to_owned())
        );
        assert_eq!(
            clipboard_source_and_kind("   "),
            ("Unknown".to_owned(), "Text".to_owned())
        );
    }

    #[test]
    fn match_badge_labels_are_singular_for_one() {
        assert_eq!(match_badge_label(0, "match"), "0 matches");
        assert_eq!(match_badge_label(1, "match"), "1 match");
        assert_eq!(match_badge_label(2, "match"), "2 matches");
        assert_eq!(match_badge_label(1, "item"), "1 item");
        assert_eq!(match_badge_label(3, "item"), "3 items");
    }

    #[test]
    fn the_stateful_clipboard_filter_wins_over_the_query_hint() {
        // No stateful filter: the pill still follows a typed kind word.
        assert_eq!(clipboard_filter_index_for("", ""), 0);
        assert_eq!(clipboard_filter_index_for("", "links"), 2);
        // A stateful filter is authoritative, even while typing.
        assert_eq!(clipboard_filter_index_for("links", ""), 2);
        assert_eq!(clipboard_filter_index_for("images", "links"), 3);
        assert_eq!(clipboard_filter_index_for("TEXT", ""), 1);
        // Unknown kinds fall back to `All` instead of panicking.
        assert_eq!(clipboard_filter_index_for("mystery", ""), 0);
        // The pill order is the shared constant.
        assert_eq!(CLIPBOARD_FILTERS[0].0, "All");
        assert_eq!(CLIPBOARD_FILTERS[3].1, "images");
    }

    #[test]
    fn file_text_excerpt_reads_real_source_files_and_skips_the_rest() {
        let root = std::env::temp_dir().join(format!(
            "zug-file-preview-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp dir");

        let source = root.join("main.rs");
        std::fs::write(&source, "fn main() {\n    println!(\"hi\");\n}\n").expect("write");
        let entry = zug_index::entry::FileEntry::new(&source, zug_index::entry::EntryKind::File, 0);
        let excerpt = file_text_excerpt(&entry).expect("a .rs file previews as text");
        assert!(excerpt.body.contains("fn main()"), "{}", excerpt.body);
        assert!(excerpt.subtitle.contains("text"), "{}", excerpt.subtitle);

        // Folders, empty files and binaries keep the metadata-only card.
        let folder =
            zug_index::entry::FileEntry::new(&root, zug_index::entry::EntryKind::Folder, 0);
        assert!(file_text_excerpt(&folder).is_none());
        let empty = root.join("empty.rs");
        std::fs::write(&empty, "").expect("write");
        assert!(file_text_excerpt(&zug_index::entry::FileEntry::new(
            &empty,
            zug_index::entry::EntryKind::File,
            0
        ))
        .is_none());
        let binary = root.join("image.png");
        std::fs::write(&binary, [0x89, b'P', b'N', b'G', 0, 0, 0]).expect("write");
        assert!(file_text_excerpt(&zug_index::entry::FileEntry::new(
            &binary,
            zug_index::entry::EntryKind::File,
            0
        ))
        .is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// Headless GPUI smoke tests: the views lay out for real at the 750×474
/// token size (both themes resolve through `active_palette`), so a panic in
/// the wrapped preview, the scroll containers or the mono paths fails here
/// even though lab mode never paints these desktop-only sub-views.
#[cfg(test)]
mod render_tests {
    use gpui::{
        px, AppContext as _, Bounds, IntoElement, Render, TestAppContext, Window, WindowBounds,
        WindowOptions,
    };
    use zug_index::entry::{EntryKind, FileEntry};
    use zug_ui::{ThemeMode, ThemeTestGuard};

    use super::*;

    struct ClipboardSurface {
        rows: Vec<desktop_shell::ClipboardRow>,
        query: String,
        selection: usize,
    }

    impl Render for ClipboardSurface {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            clipboard_shell(self.rows.clone(), &self.query, self.selection)
        }
    }

    struct FileSurface {
        hits: Vec<FileEntry>,
        query: String,
        selection: usize,
        pending: bool,
    }

    impl Render for FileSurface {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            file_shell(self.hits.clone(), &self.query, self.selection, self.pending)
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
            .expect("open the sub-view headlessly");
        let bounds = handle
            .update(cx, |_, window, _| window.bounds())
            .expect("read the opened window bounds");
        (f32::from(bounds.size.width), f32::from(bounds.size.height))
    }

    fn clipboard_rows() -> Vec<desktop_shell::ClipboardRow> {
        vec![
            desktop_shell::ClipboardRow {
                id: "clip-1".to_owned(),
                title: "fn main() {\n    println!(\"hello from a wrapped clipboard preview\");\n}"
                    .to_owned(),
                subtitle: "Code | Text".to_owned(),
                captured_at_ms: 0,
            },
            desktop_shell::ClipboardRow {
                id: "clip-2".to_owned(),
                title: "https://example.com/a/long/link/that/wraps/in/the/preview".to_owned(),
                subtitle: "Chrome | Link".to_owned(),
                captured_at_ms: 0,
            },
        ]
    }

    #[test]
    fn clipboard_shell_lays_out_in_both_themes() {
        let mut cx = TestAppContext::single();
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let _guard = ThemeTestGuard::set(mode);
            let surface = ClipboardSurface {
                rows: clipboard_rows(),
                query: "clip".to_owned(),
                selection: 1,
            };
            assert_eq!(open_surface(&mut cx, surface), (750.0, 474.0));
        }
    }

    #[test]
    fn clipboard_shell_lays_out_empty() {
        let mut cx = TestAppContext::single();
        let surface = ClipboardSurface {
            rows: Vec::new(),
            query: String::new(),
            selection: 0,
        };
        assert_eq!(open_surface(&mut cx, surface), (750.0, 474.0));
    }

    #[test]
    fn file_shell_lays_out_with_hits_and_while_pending() {
        let mut cx = TestAppContext::single();
        let hits = vec![
            FileEntry::new(r"C:\Users\dev\Documents\invoice.pdf", EntryKind::File, 1024),
            FileEntry::new(r"C:\Users\dev\Documents\Archive", EntryKind::Folder, 0),
        ];
        let surface = FileSurface {
            hits,
            query: "invoice".to_owned(),
            selection: 0,
            pending: false,
        };
        assert_eq!(open_surface(&mut cx, surface), (750.0, 474.0));
        let pending = FileSurface {
            hits: Vec::new(),
            query: "tax".to_owned(),
            selection: 0,
            pending: true,
        };
        assert_eq!(open_surface(&mut cx, pending), (750.0, 474.0));
    }

    struct NotesSurface {
        notes: Vec<zug_win::notes::Note>,
        query: String,
        selection: usize,
        draft: Option<desktop_shell::DraftEditor>,
    }

    impl Render for NotesSurface {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            let notes: Vec<&zug_win::notes::Note> = self.notes.iter().collect();
            notes_shell_interactive(
                &notes,
                &self.query,
                self.selection,
                self.draft.as_ref(),
                None,
            )
        }
    }

    struct SnippetsSurface {
        snippets: Vec<zug_snip::Snippet>,
        query: String,
        selection: usize,
        draft: Option<desktop_shell::DraftEditor>,
    }

    impl Render for SnippetsSurface {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            snippets_shell_interactive(
                &self.snippets,
                &self.query,
                self.selection,
                self.draft.as_ref(),
                None,
            )
        }
    }

    struct WindowSwitcherSurface {
        rows: Vec<desktop_shell::WindowSwitcherRow>,
        query: String,
        selection: usize,
    }

    impl Render for WindowSwitcherSurface {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            window_switcher_view(&self.rows, &self.query, self.selection, None)
        }
    }

    fn sample_note(title: &str, body: &str) -> zug_win::notes::Note {
        zug_win::notes::analyze_markdown(&format!("{title}.md"), &format!("# {title}\n\n{body}"))
    }

    fn sample_snippet(name: &str, keyword: &str, body: &str) -> zug_snip::Snippet {
        zug_snip::Snippet {
            id: format!("snippet-{keyword}"),
            name: name.to_owned(),
            keyword: keyword.to_owned(),
            body: body.to_owned(),
            folder: None,
            tags: Vec::new(),
            pinned: false,
            kind: zug_snip::SnippetKind::Plain,
            created_at_ms: 0,
            updated_at_ms: 0,
            use_count: 0,
        }
    }

    fn sample_window_row(title: &str, app: &str) -> desktop_shell::WindowSwitcherRow {
        desktop_shell::WindowSwitcherRow {
            hwnd: 0x1001,
            title: title.to_owned(),
            app: app.to_owned(),
            monitor_index: 0,
            is_minimized: false,
            is_maximized: false,
        }
    }

    #[test]
    fn notes_and_snippets_shells_lay_out_with_and_without_the_ctrl_n_composer() {
        let mut cx = TestAppContext::single();
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let _guard = ThemeTestGuard::set(mode);
            let notes = NotesSurface {
                notes: vec![
                    sample_note("Groceries", "Milk, eggs, bread"),
                    sample_note("Ideas", "A launcher that tests itself"),
                ],
                query: "gro".to_owned(),
                selection: 0,
                draft: None,
            };
            assert_eq!(open_surface(&mut cx, notes), (750.0, 474.0));
            let mut draft = desktop_shell::DraftEditor::note();
            draft.push_text("New idea");
            draft.focus_next();
            draft.push_text("Inline composer body");
            let notes_with_draft = NotesSurface {
                notes: vec![sample_note("Groceries", "Milk")],
                query: String::new(),
                selection: 0,
                draft: Some(draft),
            };
            assert_eq!(open_surface(&mut cx, notes_with_draft), (750.0, 474.0));
            // An empty browser still paints the composer (Ctrl+N on a
            // fresh install must not be a dead end).
            let empty_with_draft = NotesSurface {
                notes: Vec::new(),
                query: String::new(),
                selection: 0,
                draft: Some(desktop_shell::DraftEditor::note()),
            };
            assert_eq!(open_surface(&mut cx, empty_with_draft), (750.0, 474.0));

            let snippets = SnippetsSurface {
                snippets: vec![
                    sample_snippet("Signature", "sig", "Best regards,\nAda"),
                    sample_snippet("Address", "addr", "221B Baker Street"),
                ],
                query: "addr".to_owned(),
                selection: 1,
                draft: Some(desktop_shell::DraftEditor::snippet()),
            };
            assert_eq!(open_surface(&mut cx, snippets), (750.0, 474.0));
        }
    }

    #[test]
    fn window_switcher_view_lays_out_live_rows_and_empty() {
        let mut cx = TestAppContext::single();
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let _guard = ThemeTestGuard::set(mode);
            let rows = vec![
                sample_window_row("hdr-ui - Google Search", "Arc"),
                sample_window_row("main.rs - zug-app", "Visual Studio Code"),
                sample_window_row("Untitled - Notepad", "Notepad"),
            ];
            let surface = WindowSwitcherSurface {
                rows,
                query: String::new(),
                selection: 1,
            };
            assert_eq!(open_surface(&mut cx, surface), (750.0, 474.0));
            let filtered = WindowSwitcherSurface {
                rows: vec![sample_window_row("main.rs - zug-app", "Visual Studio Code")],
                query: "code".to_owned(),
                selection: 0,
            };
            assert_eq!(open_surface(&mut cx, filtered), (750.0, 474.0));
            let empty = WindowSwitcherSurface {
                rows: Vec::new(),
                query: "nothing".to_owned(),
                selection: 0,
            };
            assert_eq!(open_surface(&mut cx, empty), (750.0, 474.0));
        }
    }
}
