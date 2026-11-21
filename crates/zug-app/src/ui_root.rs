//! Root launcher shell, compact bar, search bar, result rows, and footer (SRCH-01, UI-POLISH).

use std::sync::Arc;

use gpui::{
    div, img, px, svg, Div, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Styled,
};
use zug_lab::state::{Row, StateSnapshot};
use zug_lab::LabAppState;
use zug_ui::Tokens;

use crate::{app_icons, glass, gpui_color, icons, search, ui_actions, ui_calc, window_mode};

/// The token root shell over the glass: search bar, divider, list,
/// divider, footer. Full-size relative column so it paints above the
/// absolute glass layers. When `Ctrl+K` opened the action panel
/// (`snapshot.actions_open`), the panel overlays the list.
///
/// `desktop_state` is `Some` only in `LauncherView::desktop` mode:
/// rows get their click handler from it (never in lab).
pub fn root_shell(
    snapshot: &StateSnapshot,
    toast_text: &str,
    desktop_state: Option<Arc<LabAppState>>,
) -> impl IntoElement {
    let selected_row = snapshot.rows.get(snapshot.selection);
    let mut shell = div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(search_bar(snapshot))
        .child(divider())
        .child(result_list(snapshot, desktop_state))
        .child(divider())
        .child(footer(toast_text, selected_row));
    if snapshot.actions_open {
        shell = shell.child(ui_actions::action_panel(snapshot));
    }
    shell
}

/// The compact bar ([`window_mode::WindowMode::Compact`] on an empty
/// query, CORE-22 `compact_mode`): the sleek 56 px bar plus the
/// favorites strip when compact carries one, as a rounded floating
/// card (`window_tint_compact`, hairline `glass_border`, outer shadow)
/// — not a giant 474 px empty box. The OS container stays 750×474;
/// the card paints at the top and typing switches back to the full
/// [`root_shell`].
pub fn compact_shell(snapshot: &StateSnapshot) -> impl IntoElement {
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
        .rounded(px(layout.window_radius))
        .bg(gpui_color(tokens.color.window_tint_compact))
        .border(px(glass::hairline_thickness()))
        .border_color(gpui_color(tokens.color.glass_border))
        .shadow(vec![glass::outer_shadow()])
        .overflow_hidden()
        .child(search_bar(snapshot))
        .child(divider());
    if let Some(strip) = strip {
        shell = shell.child(strip);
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
                .rounded(px(layout.row_radius))
                .hover(|s| s.bg(gpui_color(tokens.color.row_hover)))
                .child(
                    div()
                        .text_size(px(style.size))
                        .font_weight(FontWeight(style.weight as f32))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .truncate()
                        .child(favorite.title.clone()),
                )
                .child(kbd_chip(&format!("Ctrl+{digit}"))),
        );
    }
    Some(element)
}

/// Zugspitze glyph (DESK-03): the crisp embedded SVG, tinted accent.
///
/// The asset source (`assets::ZugAssets`) is registered in `main.rs`;
/// headless unit tests paint a sized empty element instead — still no
/// fallback letter box anywhere.
pub fn zug_glyph(size_px: f32) -> impl IntoElement {
    svg()
        .path(crate::assets::GLYPH_PATH)
        .size(px(size_px))
        .text_color(gpui_color(Tokens::get().color.accent))
}

/// Crisp cursor caret: 1.5×20 px `text_primary` bar (DESK-03,
/// UI-OVERHAUL). Flush against the last glyph (`sett|`, `zug|`),
/// never a fat neon-blue pillar.
pub fn caret() -> impl IntoElement {
    let tokens = Tokens::get();
    div()
        .w(px(glass::hairline_thickness() * 1.5))
        .h(px(tokens.layout.logo_size))
        .rounded(px(glass::hairline_thickness()))
        .bg(gpui_color(tokens.color.text_primary))
}

/// Crisp Raycast-style keycap badge (`kbd_bg`, whisper `kbd_border`, 5 px radius).
///
/// Softly filled frosted keycap: 21 px tall, 21 px min-width so single symbols
/// (`↵`, `K`) read as crisp square caps while wider labels (`Ctrl`, `Tab`, `Esc`)
/// expand naturally with tight horizontal padding.
pub fn kbd_chip(label: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let is_symbol = label == "\u{21B5}" || label.chars().count() == 1;
    let font_size = if label == "\u{21B5}" { 12.5 } else { 11.0 };
    let text_color: gpui::Hsla = gpui_color(tokens.color.text_primary).into();
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .min_w(px(21.0))
        .h(px(21.0))
        .px(px(if is_symbol { 4.0 } else { 6.0 }))
        .rounded(px(5.0))
        .bg(gpui_color(tokens.color.kbd_bg))
        .border(px(glass::hairline_thickness()))
        .border_color(gpui_color(tokens.color.kbd_border))
        .text_size(px(font_size))
        .font_weight(FontWeight(500.0))
        .text_color(text_color.opacity(0.84))
        .child(label.to_owned())
}

/// 56 px search bar: glyph, query with caret, Quick AI hint + Tab chip.
pub fn search_bar(snapshot: &StateSnapshot) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let input = &tokens.type_.search_input;
    let (text, color) = if snapshot.query.is_empty() {
        (tokens.type_.placeholder.clone(), tokens.color.text_tertiary)
    } else {
        (snapshot.query.clone(), tokens.color.text_primary)
    };
    let text_div = div()
        .text_size(px(input.size))
        .font_weight(FontWeight(input.weight as f32))
        .text_color(gpui_color(color))
        .truncate()
        .child(text);
    let mut input_row = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_1()
        .gap(px(0.0))
        .overflow_hidden();
    if snapshot.query.is_empty() {
        input_row = input_row.child(caret()).child(text_div);
    } else {
        input_row = input_row.child(text_div).child(caret());
    }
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
                .gap(px(layout.spacing[1]))
                .text_size(px(tokens.type_.type_tag.size))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(tokens.color.text_secondary))
                .child("Quick AI")
                .child(kbd_chip("Tab")),
        )
}

/// 1 px horizontal divider under the search bar and above the footer.
pub fn divider() -> impl IntoElement {
    div()
        .h(px(glass::hairline_thickness()))
        .bg(gpui_color(Tokens::get().color.divider))
}

/// 1 px vertical hairline of `height_px` (`glass::hairline_thickness`
/// wide, `tokens.color.divider` fill) — the upright counterpart of
/// [`divider`]. Shared by the launcher footer, the desktop sub-view
/// footers, and the Settings pane so every view paints the same
/// separator.
pub fn v_divider(height_px: f32) -> impl IntoElement {
    div()
        .w(px(glass::hairline_thickness()))
        .h(px(height_px))
        .bg(gpui_color(Tokens::get().color.divider))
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
/// `No settings match …`) — `row_subtitle` size/weight in
/// `text_tertiary`, truncated so long queries cannot overflow the
/// pane. Callers keep their own centering container and drop this
/// in as the text leaf, which is how the root list, the desktop
/// sub-views, and the Settings pane stay visually identical.
pub fn empty_state(message: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    div()
        .text_size(px(tokens.type_.row_subtitle.size))
        .font_weight(FontWeight(tokens.type_.row_subtitle.weight as f32))
        .text_color(gpui_color(tokens.color.text_tertiary))
        .truncate()
        .child(message.to_owned())
}

/// Sectioned result list: one header per group, 40 px rows.
pub fn result_list(
    snapshot: &StateSnapshot,
    desktop_state: Option<Arc<LabAppState>>,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let mut list = div()
        .flex()
        .flex_col()
        .flex_1()
        .gap(px(0.0))
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[0]))
        .overflow_hidden();
    if snapshot.rows.is_empty() {
        let title = snapshot
            .sections
            .first()
            .map(|section| section.title.clone())
            .unwrap_or_else(|| "Commands".to_owned());
        return list.child(section_header(&title)).child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(layout.row_height))
                .child(empty_state("No results")),
        );
    }
    let mut index = 0_usize;
    if snapshot.sections.len() <= 1 {
        let title = snapshot
            .sections
            .first()
            .map_or("Commands", |section| section.title.as_str());
        list = list.child(section_header(title));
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
    let mut current = None;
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

/// `section_header` type token as a header line, aligned on the exact
/// `x = 20` rail (`list px(8) + header px(12)`) with row icons below.
pub fn section_header(title: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let style = &tokens.type_.section_header;
    div()
        .px(px(tokens.layout.spacing[2]))
        .pt(px(tokens.layout.spacing[1]))
        .pb(px(tokens.layout.spacing[0]))
        .text_size(px(style.size))
        .font_weight(FontWeight(style.weight as f32))
        .text_color(gpui_color(tokens.color.text_tertiary))
        .child(title.to_owned())
}

/// Desktop-only click: selects the row in the shared state.
///
/// `None` in lab/standalone (handler never attached), so lab layout
/// dumps and ui-lint keep the rows non-interactive.
fn with_desktop_click(
    row_div: Div,
    desktop_state: &Option<Arc<LabAppState>>,
    index: usize,
) -> gpui::Stateful<Div> {
    if let Some(state) = desktop_state.as_ref() {
        let state = Arc::clone(state);
        row_div
            .id(("zug-row", index))
            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                let _ = state.select(index);
            })
    } else {
        row_div.id(("zug-row", index))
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
        )
    } else {
        with_desktop_click(result_row(row, selected, query), &desktop_state, index)
    }
}

/// One 40 px result row: single horizontal line (DESK-03, Raycast
/// parity) — icon, `Title` + inline `Subtitle`, unboxed type label.
///
/// Aligned on the `x = 20` rail (`list px(8) + row px(12)`) with the
/// section header above, while the selection pill spans `8..742`.
fn result_row(row: &Row, selected: bool, query: &str) -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let tag_style = &tokens.type_.type_tag;
    let mut row_div = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.row_height))
        .px(px(layout.spacing[2]))
        .rounded(px(layout.row_radius));
    if selected {
        // Calm Raycast-grade frosted selection pill: soft elevated translucent
        // highlight (`text_primary` at 11%), flat with NO outer border.
        let hl: gpui::Hsla = gpui_color(tokens.color.text_primary).into();
        row_div = row_div.bg(hl.opacity(0.11));
    } else {
        row_div = row_div.hover(|s| s.bg(gpui_color(tokens.color.row_hover)));
    }
    let tag_color = if selected {
        tokens.color.text_secondary
    } else {
        tokens.color.text_tertiary
    };
    let icon = if row.tag == "Application" {
        if let Some(image) = app_icons::get(&row.id).0 {
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(px(layout.row_icon))
                .rounded(px(6.0))
                .child(img(image).size(px(layout.row_icon)))
        } else {
            icons::row_icon_tile(row)
        }
    } else {
        icons::row_icon_tile(row)
    };
    row_div
        .child(icon)
        .child(result_middle(row, selected, query))
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(tag_style.size))
                .font_weight(FontWeight(tag_style.weight as f32))
                .text_color(gpui_color(tag_color))
                .child(row.tag.clone()),
        )
}

/// The result-row middle (DESK-03): `Title` + inline `Subtitle` on
/// ONE line, plus the alias badge when the whole query is an exact
/// alias of this row (SRCH-06).
fn result_middle(row: &Row, selected: bool, query: &str) -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let title_style = &tokens.type_.row_title;
    let subtitle_style = &tokens.type_.row_subtitle;
    let tag_style = &tokens.type_.type_tag;
    let title_weight = if selected { 600.0 } else { 500.0 };
    let mut line = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[1]))
        .flex_1()
        .overflow_hidden()
        .child(
            div()
                .text_size(px(title_style.size))
                .font_weight(FontWeight(title_weight))
                .text_color(gpui_color(tokens.color.text_primary))
                .truncate()
                .child(row.title.clone()),
        );
    let redundant_app = row.tag == "Application" && row.subtitle == "Application";
    if !redundant_app {
        let subtitle_color = if selected {
            tokens.color.text_secondary
        } else {
            tokens.color.text_tertiary
        };
        line = line.child(
            div()
                .text_size(px(subtitle_style.size))
                .font_weight(FontWeight(subtitle_style.weight as f32))
                .text_color(gpui_color(subtitle_color))
                .truncate()
                .child(row.subtitle.clone()),
        );
    }
    if let Some(alias) = search::alias_badge(&row.id, query) {
        line = line.child(
            div()
                .flex_shrink_0()
                .px(px(layout.spacing[0]))
                .rounded(px(layout.row_radius))
                .bg(gpui_color(tokens.color.tag_bg))
                .text_size(px(tag_style.size))
                .font_weight(FontWeight(tag_style.weight as f32))
                .text_color(gpui_color(tokens.color.accent))
                .child(alias),
        );
    }
    line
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

/// The 40 px footer: clean left, actions right (UI-OVERHAUL).
///
/// Left shows only the muted 16 px glyph when idle; `"Zug opened"`
/// and `"Ready"` are noise, never rendered. An actual action toast
/// (`"Launched: …"`, `"Actions open"`, `show_desktop_toast`) still
/// shows after the glyph. Right is crisp: primary label
/// (`text_primary`, weight 600, 12.5 px) + `[\u{21B5}]` + 1×12
/// divider + `Actions` (`text_secondary`) + `[Ctrl]` `[K]`.
pub fn footer(toast_text: &str, selected_row: Option<&Row>) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let style = &tokens.type_.row_subtitle;
    let tag = &tokens.type_.type_tag;
    let label = primary_action_label(selected_row);
    let is_noise = toast_text.is_empty()
        || matches!(
            toast_text,
            "Ready" | "Zug opened" | "Actions open" | "Actions closed"
        );
    let mut left = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[1]))
        .child(zug_glyph(16.0));
    if !is_noise {
        left = left.child(
            div()
                .text_size(px(style.size))
                .font_weight(FontWeight(style.weight as f32))
                .text_color(gpui_color(tokens.color.text_secondary))
                .truncate()
                .child(toast_text.to_owned()),
        );
    }
    let footer_bg: gpui::Hsla = gpui_color(tokens.glass.shadow_outer.color).into();
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(layout.spacing[2]))
        .h(px(layout.footer_height))
        .px(px(layout.spacing[3]))
        .bg(footer_bg.opacity(0.22))
        .child(left)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .gap(px(layout.spacing[1]))
                .child(
                    div()
                        .text_size(px(tag.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .child(label),
                )
                .child(kbd_chip("\u{21B5}"))
                .child(div().px(px(layout.spacing[0])).child(v_divider(14.0)))
                .child(
                    div()
                        .text_size(px(tag.size))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(tokens.color.text_secondary))
                        .child("Actions"),
                )
                .child(kbd_combo("Ctrl+K")),
        )
}
