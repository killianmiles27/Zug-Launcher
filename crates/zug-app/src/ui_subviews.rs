//! Inline desktop sub-views: Clipboard History, File Search, and Quick AI (DESK-03/04B, UI-POLISH).

use std::sync::{Arc, Mutex};

use gpui::{
    div, px, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled,
};
use zug_ui::Tokens;

use crate::icons::UiIcon;
use crate::ui_root::{caret, divider, empty_state, kbd_chip, v_divider};
use crate::{desktop_exec, desktop_shell, glass, gpui_color, icons};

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

/// Compact rounded back chip (`24×24`, `rounded(6.0)`, `kbd_bg`,
/// 1 px `kbd_border`, `ArrowLeft` at 14.0). Token colours via
/// `gpui_color`; the hairline is token-derived.
fn back_chip() -> impl IntoElement {
    let tokens = Tokens::get();
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(24.0))
        .rounded(px(6.0))
        .bg(gpui_color(tokens.color.kbd_bg))
        .border(px(glass::hairline_thickness()))
        .border_color(gpui_color(tokens.color.kbd_border))
        .child(icons::ui_icon(UiIcon::ArrowLeft, 14.0))
}

/// Right-aligned context badge pill (`kbd_bg` + 1 px `kbd_border`).
fn badge_pill(label: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let style = &tokens.type_.type_tag;
    div()
        .flex_shrink_0()
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[0]))
        .rounded(px(6.0))
        .bg(gpui_color(tokens.color.kbd_bg))
        .border(px(glass::hairline_thickness()))
        .border_color(gpui_color(tokens.color.kbd_border))
        .text_size(px(style.size))
        .font_weight(FontWeight(style.weight as f32))
        .text_color(gpui_color(tokens.color.text_secondary))
        .child(label.to_owned())
}

/// ONE clean 56 px Raycast-style top bar: back chip, leading icon
/// (optional), search input with caret, right badge pill.
fn subview_top_bar(
    placeholder: &str,
    query: &str,
    badge_label: &str,
    leading_icon: Option<UiIcon>,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let input = &tokens.type_.search_input;
    let (text, color) = if query.is_empty() {
        (placeholder.to_owned(), tokens.color.text_tertiary)
    } else {
        (query.to_owned(), tokens.color.text_primary)
    };
    let mut bar = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.search_bar_height))
        .px(px(layout.spacing[3]))
        .child(back_chip());
    if let Some(icon) = leading_icon {
        bar = bar.child(icons::ui_icon(icon, 16.0));
    }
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
    if query.is_empty() {
        input_row = input_row.child(caret()).child(text_div);
    } else {
        input_row = input_row.child(text_div).child(caret());
    }
    bar.child(input_row).child(badge_pill(badge_label))
}

/// 40 px footer with `justify_between`: left sub-view icon + title
/// & count, right primary action + `⏎` chip + 1 px×12 px divider
/// bar + `Back` + `Esc` chip.
fn subview_footer(icon: UiIcon, left_text: String, primary_label: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let subtitle = &tokens.type_.row_subtitle;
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
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[1]))
                .child(icons::ui_icon(icon, 16.0))
                .child(
                    div()
                        .text_size(px(subtitle.size))
                        .font_weight(FontWeight(subtitle.weight as f32))
                        .text_color(gpui_color(tokens.color.text_secondary))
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
                        .text_size(px(tokens.type_.type_tag.size))
                        .font_weight(FontWeight(600.0))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .child(primary_label.to_owned()),
                )
                .child(kbd_chip("\u{21B5}"))
                .child(div().px(px(layout.spacing[0])).child(v_divider(14.0)))
                .child(
                    div()
                        .text_size(px(tokens.type_.type_tag.size))
                        .font_weight(FontWeight(500.0))
                        .text_color(gpui_color(tokens.color.text_secondary))
                        .child("Back"),
                )
                .child(kbd_chip("Esc")),
        )
}

/// One `Information` metadata row (label left, value right).
fn metadata_row(label: &str, value: String) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let tag_style = &tokens.type_.type_tag;
    let subtitle = &tokens.type_.row_subtitle;
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(layout.spacing[1]))
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[0]))
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(tag_style.size))
                .font_weight(FontWeight(tag_style.weight as f32))
                .text_color(gpui_color(tokens.color.text_tertiary))
                .child(label.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .text_size(px(subtitle.size))
                .font_weight(FontWeight(subtitle.weight as f32))
                .text_color(gpui_color(tokens.color.text_secondary))
                .truncate()
                .child(value),
        )
}

/// Clipboard History shell (DESK-04B, CLIP-04): two-pane split.
/// `Search clipboard history...`, preview + kind + source app per
/// row. `Enter` pastes the selected item, `Esc` returns to root
/// search.
pub fn clipboard_shell(
    rows: Vec<desktop_shell::ClipboardRow>,
    query: &str,
    selection: usize,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let title_style = &tokens.type_.row_title;
    let subtitle_style = &tokens.type_.row_subtitle;
    let header_style = &tokens.type_.section_header;
    let count = rows.len();
    let clamped = if rows.is_empty() {
        0
    } else {
        selection.min(rows.len() - 1)
    };
    let top_bar = subview_top_bar("Search clipboard history...", query, "Clipboard", None);
    let left_text = format!("Clipboard History · {count} items");
    let footer = subview_footer(UiIcon::Clipboard, left_text, "Paste");
    let body = if rows.is_empty() {
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .px(px(layout.spacing[3]))
            .py(px(layout.spacing[2]))
            .child(empty_state("No results"))
    } else {
        let mut left_pane = div()
            .id("clipboard-left-pane")
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(px(layout.window_width * 0.45))
            .gap(px(0.0))
            .px(px(layout.spacing[1]))
            .py(px(layout.spacing[1]))
            .overflow_y_scroll();
        for (index, row) in rows.iter().enumerate() {
            let selected_row = index == clamped;
            let middle = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[1]))
                .flex_1()
                .overflow_hidden()
                .child(
                    div()
                        .text_size(px(title_style.size))
                        .font_weight(FontWeight(if selected_row { 600.0 } else { 500.0 }))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .truncate()
                        .child(row.title.clone()),
                )
                .child(
                    div()
                        .text_size(px(subtitle_style.size))
                        .font_weight(FontWeight(subtitle_style.weight as f32))
                        .text_color(gpui_color(tokens.color.text_tertiary))
                        .truncate()
                        .child(row.subtitle.clone()),
                );
            let mut row_div = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[2]))
                .h(px(layout.row_height))
                .px(px(layout.spacing[2]))
                .rounded(px(layout.row_radius))
                .child(icons::ui_icon(UiIcon::Clipboard, 16.0))
                .child(middle);
            if selected_row {
                let hl: gpui::Hsla = gpui_color(tokens.color.text_primary).into();
                row_div = row_div.bg(hl.opacity(0.10));
            } else {
                row_div = row_div.hover(|s| s.bg(gpui_color(tokens.color.row_hover)));
            }
            left_pane = left_pane.child(row_div);
        }
        let selected = &rows[clamped];
        let (source, kind) = match selected.subtitle.split_once(" | ") {
            Some((source, kind)) => (source.to_owned(), kind.to_owned()),
            None => (selected.subtitle.clone(), "Text".to_owned()),
        };
        let characters = selected.title.chars().count().to_string();
        let card = div()
            .flex()
            .flex_col()
            .gap(px(layout.spacing[1]))
            .px(px(layout.spacing[2]))
            .py(px(layout.spacing[2]))
            .rounded(px(layout.row_radius))
            .bg(gpui_color(tokens.color.kbd_bg))
            .border(px(glass::hairline_thickness()))
            .border_color(gpui_color(tokens.color.divider))
            .child(
                div()
                    .text_size(px(title_style.size))
                    .font_weight(FontWeight(title_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_primary))
                    .truncate()
                    .child(selected.title.clone()),
            )
            .child(
                div()
                    .text_size(px(subtitle_style.size))
                    .font_weight(FontWeight(subtitle_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_tertiary))
                    .truncate()
                    .child(selected.subtitle.clone()),
            );
        let info = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(layout.spacing[1]))
                    .py(px(layout.spacing[0]))
                    .text_size(px(header_style.size))
                    .font_weight(FontWeight(header_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_tertiary))
                    .child("Information"),
            )
            .child(divider())
            .child(metadata_row("Source", source))
            .child(divider())
            .child(metadata_row("Content Type", kind))
            .child(divider())
            .child(metadata_row("Characters", characters));
        let right_pane = div()
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(layout.spacing[1]))
            .px(px(layout.spacing[2]))
            .py(px(layout.spacing[1]))
            .overflow_hidden()
            .child(card)
            .child(info);
        div()
            .flex()
            .flex_row()
            .flex_1()
            .overflow_hidden()
            .child(left_pane)
            .child(
                div()
                    .w(px(glass::hairline_thickness()))
                    .h_full()
                    .flex_shrink_0()
                    .bg(gpui_color(tokens.color.divider)),
            )
            .child(right_pane)
    };
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(top_bar)
        .child(divider())
        .child(body)
        .child(divider())
        .child(footer)
}

/// File Search shell (DESK-04B, FILE-01..10): `Search files (or
/// ext:rs, kind:doc)...`, file name + parent dir per row. `Enter`
/// opens the selected file, `Esc` returns to root search. `pending`
/// says whether the background search for this query is still running,
/// so an empty list reads `Searching…` instead of `No results`.
pub fn file_shell(
    hits: Vec<zug_index::entry::FileEntry>,
    query: &str,
    selection: usize,
    pending: bool,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let title_style = &tokens.type_.row_title;
    let subtitle_style = &tokens.type_.row_subtitle;
    let tag_style = &tokens.type_.type_tag;
    let count = hits.len();
    let empty_label = if pending {
        "Searching…"
    } else {
        "No results"
    };
    let top_bar = subview_top_bar(
        "Search files (or ext:rs, kind:doc)...",
        query,
        "All Files",
        None,
    );
    let left_text = format!("Search Files · {count} items");
    let footer = subview_footer(UiIcon::Folder, left_text, "Open");
    let mut list = div()
        .id("file-search-list")
        .flex()
        .flex_col()
        .flex_1()
        .gap(px(0.0))
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[1]))
        .overflow_y_scroll();
    if hits.is_empty() {
        list = list.child(
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .child(empty_state(empty_label)),
        );
    }
    for (index, entry) in hits.iter().enumerate() {
        let icon = if entry.is_dir() {
            UiIcon::Folder
        } else {
            UiIcon::File
        };
        let kind_label = if entry.is_dir() { "Folder" } else { "File" };
        let selected_row = index == selection;
        let middle = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout.spacing[1]))
            .flex_1()
            .overflow_hidden()
            .child(
                div()
                    .text_size(px(title_style.size))
                    .font_weight(FontWeight(if selected_row { 600.0 } else { 500.0 }))
                    .text_color(gpui_color(tokens.color.text_primary))
                    .truncate()
                    .child(entry.file_name()),
            )
            .child(
                div()
                    .text_size(px(subtitle_style.size))
                    .font_weight(FontWeight(subtitle_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_tertiary))
                    .truncate()
                    .child(entry.parent_dir()),
            );
        let mut row_div = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout.spacing[2]))
            .h(px(layout.row_height))
            .px(px(layout.spacing[2]))
            .rounded(px(layout.row_radius))
            .child(icons::ui_icon(icon, 16.0))
            .child(middle)
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(tag_style.size))
                    .font_weight(FontWeight(tag_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_tertiary))
                    .child(kind_label),
            );
        if selected_row {
            let hl: gpui::Hsla = gpui_color(tokens.color.text_primary).into();
            row_div = row_div.bg(hl.opacity(0.10));
        } else {
            row_div = row_div.hover(|s| s.bg(gpui_color(tokens.color.row_hover)));
        }
        list = list.child(row_div);
    }
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(top_bar)
        .child(divider())
        .child(list)
        .child(divider())
        .child(footer)
}

/// Crisp inline Quick AI shell (DESK-03): Tab-entered view.
///
/// Unified 56 px top bar (back chip + Sparkles + prompt + model
/// pill), a rounded response card (`kbd_bg`, `glass_border`, `p16`)
/// with a `Zug AI` header, and the "Ask AI" / "Back" footer.
/// All token colours/sizes.
pub fn quick_ai_shell(shared: Arc<Mutex<desktop_shell::QuickAiState>>) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let (prompt, status, model_label, connected) = {
        let guard = shared.lock().expect("quick ai lock poisoned");
        let connected = guard.session.model().is_set();
        let status = if guard.status.is_empty() {
            if connected {
                "Type a question and press Enter to ask.".to_owned()
            } else {
                "No API key is connected yet. Open Settings (Ctrl+,) \u{2192} AI to add your own key (OpenAI, Anthropic, Gemini, or local Ollama).".to_owned()
            }
        } else {
            guard.status.clone()
        };
        (guard.prompt.clone(), status, guard.model_label(), connected)
    };
    let top_bar = subview_top_bar("Ask AI...", &prompt, &model_label, Some(UiIcon::Sparkles));
    let footer = subview_footer(UiIcon::Sparkles, "Quick AI".to_owned(), "Ask AI");
    let title_style = &tokens.type_.row_title;
    let subtitle_style = &tokens.type_.row_subtitle;
    let tag_style = &tokens.type_.type_tag;
    let mut header = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[1]))
        .child(icons::ui_icon(UiIcon::Sparkles, 14.0))
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(title_style.size))
                .font_weight(FontWeight(500.0))
                .text_color(gpui_color(tokens.color.text_primary))
                .child(if connected {
                    "Zug AI"
                } else {
                    "Connect an AI Provider"
                }),
        );
    if connected {
        header = header.child(
            div()
                .flex_1()
                .text_size(px(tag_style.size))
                .font_weight(FontWeight(tag_style.weight as f32))
                .text_color(gpui_color(tokens.color.text_tertiary))
                .truncate()
                .child(model_label),
        );
    }
    let card = div()
        .flex()
        .flex_col()
        .gap(px(layout.spacing[1]))
        .px(px(layout.spacing[3]))
        .py(px(layout.spacing[3]))
        .rounded(px(layout.row_radius))
        .bg(gpui_color(tokens.color.kbd_bg))
        .border(px(glass::hairline_thickness()))
        .border_color(gpui_color(tokens.color.divider))
        .child(header)
        .child(
            div()
                .text_size(px(subtitle_style.size))
                .font_weight(FontWeight(subtitle_style.weight as f32))
                .text_color(gpui_color(if connected {
                    tokens.color.text_primary
                } else {
                    tokens.color.text_secondary
                }))
                .child(status),
        );
    let body = div()
        .id("quick-ai-body")
        .flex()
        .flex_1()
        .flex_col()
        .gap(px(layout.spacing[1]))
        .px(px(layout.spacing[3]))
        .py(px(layout.spacing[2]))
        .overflow_y_scroll()
        .child(card);
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(top_bar)
        .child(divider())
        .child(body)
        .child(divider())
        .child(footer)
}
