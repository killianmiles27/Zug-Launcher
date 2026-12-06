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

use std::sync::Arc;

use gpui::{
    div, img, px, svg, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled,
};
use zug_lab::state::{Row, StateSnapshot};
use zug_lab::LabAppState;
use zug_ui::{active_palette, ResolvedPalette, Tokens};

use crate::{app_icons, glass, gpui_color, icons, search, ui_actions, ui_calc, window_mode};

/// The token root shell over the window surface: search bar, divider, list,
/// footer. Full-size relative column so it paints above the absolute glass
/// layers. When `Ctrl+K` opened the action panel
/// (`snapshot.actions_open`), the panel overlays the list.
///
/// `desktop_state` is `Some` only in `LauncherView::desktop` mode:
/// rows get their click handler from it (never in lab).
pub fn root_shell(
    snapshot: &StateSnapshot,
    toast_text: &str,
    desktop_state: Option<Arc<LabAppState>>,
) -> impl IntoElement {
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
        .child(result_list(snapshot, desktop_state))
        .child(footer(toast_text, selected_row, snapshot.actions_open));
    if snapshot.actions_open {
        shell = shell.child(ui_actions::action_panel(snapshot, ""));
    }
    shell
}

/// The compact bar ([`window_mode::WindowMode::Compact`] on an empty
/// query, CORE-22 `compact_mode`): the 56 px bar plus the favorites strip
/// when compact carries one, as a single rounded card
/// (`palette.compact_bg`, 1 px `palette.border`, `radii.modal`) — never a
/// giant 474 px tinted box. The OS container stays 750×474; the card paints
/// at the top and typing switches back to the full [`root_shell`].
pub fn compact_shell(snapshot: &StateSnapshot) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let strip = favorites_strip_element();
    let height = if strip.is_some() {
        layout.search_bar_height + glass::hairline_thickness() + layout.favorites_strip
    } else {
        layout.search_bar_height + glass::hairline_thickness()
    };
    let mut shell = div()
        .relative()
        .flex()
        .flex_col()
        .w_full()
        .h(px(height))
        .rounded(px(tokens.radii.modal))
        .bg(gpui_color(palette.compact_bg))
        .border(px(glass::hairline_thickness()))
        .border_color(gpui_color(palette.border))
        .overflow_hidden()
        .child(search_bar(snapshot));
    if let Some(strip) = strip {
        shell = shell.child(divider()).child(strip);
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
    if snapshot.rows.is_empty() {
        // Never invent a "Commands" header for an empty list.
        return list.child(empty_results(&snapshot.query));
    }
    let mut index = 0_usize;
    if snapshot.sections.len() <= 1 {
        let title = snapshot
            .sections
            .first()
            .map_or("", |section| section.title.as_str());
        if !title.is_empty() {
            list = list.child(section_header(title));
        }
        for row in &snapshot.rows {
            list = list.child(list_row(
                row,
                index,
                index == snapshot.selection,
                &snapshot.query,
                desktop_state.clone(),
            ));
            index += 1;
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
        }
        list = list.child(list_row(
            row,
            index,
            index == snapshot.selection,
            &snapshot.query,
            desktop_state.clone(),
        ));
        index += 1;
    }
    list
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
        row_div.on_click(move |_, _, _| {
            let _ = state.press_key("enter");
        })
    } else {
        row_div.on_click(move |_, _, _| {
            let _ = state.select(index);
        })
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
) -> gpui::Stateful<Div> {
    if row.tag == "Calculator" {
        with_desktop_click(
            ui_calc::calculator_card(row, selected, query),
            &desktop_state,
            index,
            selected,
        )
    } else {
        with_desktop_click(
            result_row(row, selected, query),
            &desktop_state,
            index,
            selected,
        )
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
fn result_row(row: &Row, selected: bool, query: &str) -> Div {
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
    if selected {
        // Soft translucent blue pill, no border: the highlight is the fill.
        row_div = row_div.bg(gpui_color(palette.accent_soft));
    } else {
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
        if let Some(image) = extracted {
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(px(layout.row_icon))
                .rounded(px(tokens.radii.control))
                .child(img(image).size(px(layout.row_icon)))
        } else {
            icons::row_icon_tile(row)
        }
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
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let style = &tokens.type_.row_subtitle;
    let enabled = selected_row.is_some();
    let label = primary_action_label(selected_row);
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
            .child(footer_label("Run", 600.0, palette.ink))
            .child(kbd_chip("Enter"))
            .child(div().px(px(layout.spacing[0])).child(v_divider(12.0)))
            .child(footer_label("Close", 500.0, palette.ink))
            .child(kbd_chip("Esc"))
    } else {
        right
            .child(footer_label(
                label,
                600.0,
                if enabled { palette.ink } else { palette.muted },
            ))
            .child(kbd_chip("Enter"))
            .child(div().px(px(layout.spacing[0])).child(v_divider(12.0)))
            .child(footer_label("Actions", 500.0, palette.ink))
            .child(kbd_combo("Ctrl+K"))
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

#[cfg(test)]
mod tests {
    use super::*;
    use zug_lab::state::ScoreBreakdown;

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
        let _ = result_row(&row, true, "");
        let _ = result_row(&row, false, "");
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
