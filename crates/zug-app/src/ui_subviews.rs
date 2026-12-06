//! Inline desktop sub-views: Clipboard History and File Search (DESK-04B, CLIP-04, FILE-01..10).
//!
//! Both views paint strictly from [`active_palette`] (Birch Paper light /
//! Moonlit Pine dark) and `Tokens::get()` radii, type and spacing: a clean
//! 56 px top bar (back chip, Archivo search input, JetBrains Mono match
//! count), a scrollable list with `accent_soft` + `accent_border` selection,
//! a real wrapped preview (Clipboard) and a `rail` footer with 1 px divider
//! and mono keycaps.

use std::sync::{Arc, Mutex};

use gpui::{
    div, px, svg, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled,
};
use zug_ui::{active_palette, Rgba, Tokens};

use crate::icons::UiIcon;
use crate::{desktop_exec, desktop_shell, glass, gpui_color, icons};

// ── Shared chrome ──

fn hairline_px() -> f32 {
    glass::hairline_thickness()
}

/// 1 px horizontal rule in the active palette's `divider` colour.
fn hairline() -> impl IntoElement {
    div()
        .h(px(hairline_px()))
        .bg(gpui_color(active_palette().divider))
}

/// 1 px vertical rule in the active palette's `divider` colour.
fn vertical_hairline(height_px: f32) -> impl IntoElement {
    div()
        .w(px(hairline_px()))
        .h(px(height_px))
        .bg(gpui_color(active_palette().divider))
}

/// Embedded SVG tinted from the active palette (the shared
/// `icons::ui_icon` hard-codes the light `text_secondary`, which would
/// disappear on Moonlit Pine cards).
fn palette_icon(icon: UiIcon, size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path(icons::ui_icon_path(icon))
        .size(px(size_px))
        .flex_shrink()
        .text_color(gpui_color(color))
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
fn back_chip() -> impl IntoElement {
    let tokens = Tokens::get();
    let palette = active_palette();
    div()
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
        .child(palette_icon(UiIcon::ArrowLeft, 14.0, palette.muted))
        .child(
            div()
                .font_family(tokens.type_.family.clone())
                .text_size(px(tokens.type_.section_header.size))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(palette.muted))
                .child("Back"),
        )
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
    let tokens = Tokens::get();
    let palette = active_palette();
    div()
        .flex_shrink_0()
        .w(px(hairline_px() * 1.5))
        .h(px(tokens.layout.logo_size))
        .rounded(px(hairline_px()))
        .bg(gpui_color(palette.accent_focus))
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
fn subview_top_bar(placeholder: &str, query: &str, badge_label: &str) -> impl IntoElement {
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
        .child(back_chip())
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

/// One type-filter pill: `accent_soft` + `accent_border` when active.
fn filter_pill(label: &str, active: bool) -> impl IntoElement {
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
    div()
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
        .child(label.to_owned())
}

/// Clipboard top type-filter pills (`All`, `Text`, `Links`, `Images`).
fn clipboard_filter_bar(query: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let active = clipboard_filter_index(query);
    let mut bar = div()
        .id("clipboard-type-filters")
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[1]))
        .px(px(layout.spacing[2]))
        .py(px(layout.spacing[1]))
        .flex_shrink_0();
    for (index, (label, _)) in CLIPBOARD_FILTERS.iter().enumerate() {
        bar = bar.child(filter_pill(label, index == active));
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
    let store = {
        let guard = exec.lock().expect("desktop exec lock poisoned");
        guard.desktop_hooks.as_ref().and_then(|hooks| {
            hooks
                .lock()
                .expect("desktop hooks lock poisoned")
                .clipboard_store()
        })
    };
    let Some(store) = store else {
        return Vec::new();
    };
    let store_guard = store.lock().expect("clipboard store lock poisoned");
    desktop_shell::clipboard_rows(&store_guard, query)
}

/// One clipboard history row: icon, title, source · kind.
fn clipboard_list_row(row: &desktop_shell::ClipboardRow, selected: bool) -> impl IntoElement {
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
        .child(palette_icon(
            UiIcon::Clipboard,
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
    row_chrome(row_div, selected)
}

/// Clipboard History shell (DESK-04B, CLIP-04): history list beside a
/// real wrapped, scrollable preview card. `Enter` pastes the selected
/// item, `Esc` returns to root search.
pub fn clipboard_shell(
    rows: Vec<desktop_shell::ClipboardRow>,
    query: &str,
    selection: usize,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let header_style = &tokens.type_.section_header;
    let filter_bar = clipboard_filter_bar(query);
    let active_kind = CLIPBOARD_FILTERS[clipboard_filter_index(query)].1;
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
    );
    let left_text = format!("Clipboard History · {}", match_badge_label(count, "item"));
    let footer = subview_footer(UiIcon::Clipboard, left_text, "Paste");
    let body = if rows.is_empty() {
        let (title, guidance) = if query.is_empty() {
            (
                "Clipboard is empty",
                "Copy text in any app and it appears here. Enter pastes the selected item.",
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
        let mut left_pane = div()
            .id("clipboard-history-list")
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(px(layout.window_width * 0.42))
            .gap(px(2.0))
            .px(px(layout.spacing[1]))
            .py(px(layout.spacing[1]))
            .overflow_y_scroll();
        for (index, row) in rows.iter().enumerate() {
            left_pane = left_pane.child(clipboard_list_row(row, index == clamped));
        }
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

/// One file hit: category icon, Archivo name, mono parent path, kind chip.
fn file_list_row(entry: &zug_index::entry::FileEntry, selected: bool) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let title_style = &tokens.type_.row_title;
    let icon = if entry.is_dir() {
        UiIcon::Folder
    } else {
        UiIcon::File
    };
    let kind_label = if entry.is_dir() {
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
        .child(palette_icon(icon, 16.0, palette.studio_design))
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
    row_chrome(row_div, selected)
}

/// File Search shell (DESK-04B, FILE-01..10): `Search files (or
/// ext:rs, kind:doc)…`, file name + parent dir per row. `Enter` opens
/// the selected file, `Esc` returns to root search. `pending` says
/// whether the background search for this query is still running, so an
/// empty list reads `Searching…` instead of `No results`.
///
/// The body is a 42/58 split (matching Raycast 07-file-search-dark):
/// hits on the left, a preview/metadata card (File Name, Path, Kind,
/// Size) on the right.
pub fn file_shell(
    hits: Vec<zug_index::entry::FileEntry>,
    query: &str,
    selection: usize,
    pending: bool,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let count = hits.len();
    let badge = if pending && hits.is_empty() {
        "Searching\u{2026}".to_owned()
    } else {
        match_badge_label(count, "match")
    };
    let top_bar = subview_top_bar("Search files (or ext:rs, kind:doc)\u{2026}", query, &badge);
    let left_text = format!("Search Files · {}", match_badge_label(count, "item"));
    let footer = subview_footer(UiIcon::Folder, left_text, "Open");
    let mut list = div()
        .id("file-search-list")
        .flex()
        .flex_col()
        .flex_1()
        .gap(px(2.0))
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[1]))
        .overflow_y_scroll();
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
    }
    for (index, entry) in hits.iter().enumerate() {
        list = list.child(file_list_row(entry, index == selection));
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

/// Right-hand file preview card: File Name, Path, Kind, Size (Raycast
/// 07-file-search-dark).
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
        "—".to_owned()
    } else {
        zug_index::format_bytes(entry.size_bytes)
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
                .flex_1()
                .min_h(px(0.0))
                .flex()
                .flex_col()
                .gap(px(layout.spacing[1]))
                .px(px(layout.spacing[2]))
                .py(px(layout.spacing[1]))
                .overflow_y_scroll()
                .child(metadata_row("File Name", entry.file_name(), false))
                .child(metadata_row("Path", entry.parent_dir(), true))
                .child(metadata_row("Kind", kind, false))
                .child(metadata_row("Size", size, true)),
        )
}

/// Emoji & Symbols picker sub-view (WINT-09).
pub fn emoji_shell(
    rows: &[desktop_shell::EmojiRow],
    query: &str,
    selection: usize,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let count = rows.len();
    let badge = match_badge_label(count, "symbol");
    let top_bar = subview_top_bar("Search emoji & symbols\u{2026}", query, &badge);
    let left_text = format!("Emoji & Symbols · {}", match_badge_label(count, "item"));
    let footer = subview_footer(UiIcon::Sparkles, left_text, "Copy");

    let mut list = div()
        .id("emoji-picker-list")
        .flex()
        .flex_col()
        .flex_1()
        .gap(px(2.0))
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[1]))
        .overflow_y_scroll();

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
    }

    for (index, row) in rows.iter().enumerate() {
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
        list = list.child(
            div()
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
                ),
        );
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

/// Markdown Notes browser sub-view (WINT-13).
pub fn notes_shell(
    notes: &[&zug_win::notes::Note],
    query: &str,
    selection: usize,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let count = notes.len();
    let badge = match_badge_label(count, "note");
    let top_bar = subview_top_bar("Search markdown notes\u{2026}", query, &badge);
    let left_text = format!("Notes · {}", match_badge_label(count, "note"));
    let footer = subview_footer(UiIcon::Command, left_text, "Copy Note");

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
            list = list.child(
                div()
                    .id(("note-row", index))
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
            );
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

/// Snippets browser sub-view (SNIP-03).
pub fn snippets_shell(
    snippets: &[zug_snip::Snippet],
    query: &str,
    selection: usize,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let palette = active_palette();
    let count = snippets.len();
    let badge = match_badge_label(count, "snippet");
    let top_bar = subview_top_bar("Search snippets by name or keyword\u{2026}", query, &badge);
    let left_text = format!("Snippets · {}", match_badge_label(count, "snippet"));
    let footer = subview_footer(UiIcon::Command, left_text, "Copy Expanded");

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
            list = list.child(
                div()
                    .id(("snippet-row", index))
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
            );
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
}
