//! Inline desktop sub-views: Clipboard History, File Search, and Quick AI (DESK-03/04B, UI-POLISH).

use std::sync::{Arc, Mutex};

use gpui::{div, px, FontWeight, IntoElement, ParentElement, Styled};
use zug_ui::Tokens;

use crate::ui_root::{caret, divider, kbd_chip, zug_glyph};
use crate::{desktop_exec, desktop_shell, glass, gpui_color};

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

/// Shared inline sub-view shell (DESK-04B): `<- Title` header,
/// search bar with placeholder, rows and an action footer. All
/// token colours/sizes. `rows` are `(title, subtitle, tag)`;
/// `empty_label` is what the list shows when there are no rows (a
/// pending background search says so instead of claiming no results).
fn subview_shell(
    title: &str,
    placeholder: &str,
    query: &str,
    rows: &[(String, String, String)],
    selection: usize,
    action_label: &str,
    empty_label: &str,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let title_style = &tokens.type_.row_title;
    let subtitle_style = &tokens.type_.row_subtitle;
    let tag_style = &tokens.type_.type_tag;
    let input = &tokens.type_.search_input;
    let (text, color) = if query.is_empty() {
        (placeholder.to_owned(), tokens.color.text_tertiary)
    } else {
        (query.to_owned(), tokens.color.text_primary)
    };
    let mut list = div()
        .flex()
        .flex_col()
        .flex_1()
        .gap(px(layout.spacing[0]))
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[1]))
        .overflow_hidden();
    if rows.is_empty() {
        list = list.child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(layout.row_height))
                .child(
                    div()
                        .text_size(px(subtitle_style.size))
                        .font_weight(FontWeight(subtitle_style.weight as f32))
                        .text_color(gpui_color(tokens.color.text_tertiary))
                        .child(empty_label.to_owned()),
                ),
        );
    }
    for (index, (row_title, row_subtitle, row_tag)) in rows.iter().enumerate() {
        let mut row_div = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout.spacing[1]))
            .h(px(layout.row_height))
            .px(px(layout.spacing[2]))
            .mx(px(layout.spacing[1]))
            .rounded(px(layout.row_radius))
            .child(
                div()
                    .flex_1()
                    .text_size(px(title_style.size))
                    .font_weight(FontWeight(title_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_primary))
                    .truncate()
                    .child(row_title.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(subtitle_style.size))
                    .font_weight(FontWeight(subtitle_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_tertiary))
                    .truncate()
                    .child(row_subtitle.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(tag_style.size))
                    .font_weight(FontWeight(tag_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_tertiary))
                    .child(row_tag.clone()),
            );
        if index == selection {
            row_div = row_div.bg(gpui_color(tokens.color.accent_soft));
        }
        list = list.child(row_div);
    }
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[2]))
                .h(px(layout.search_bar_height))
                .px(px(layout.spacing[3]))
                .child(
                    div()
                        .text_size(px(title_style.size))
                        .font_weight(FontWeight(title_style.weight as f32))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .child(format!("<- {title}")),
                ),
        )
        .child(divider())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[2]))
                .h(px(layout.search_bar_height))
                .px(px(layout.spacing[3]))
                .child(zug_glyph(layout.logo_size))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(input.size))
                        .font_weight(FontWeight(input.weight as f32))
                        .text_color(gpui_color(color))
                        .truncate()
                        .child(text),
                ),
        )
        .child(divider())
        .child(list)
        .child(divider())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[1]))
                .h(px(layout.footer_height))
                .px(px(layout.spacing[3]))
                .text_size(px(subtitle_style.size))
                .font_weight(FontWeight(subtitle_style.weight as f32))
                .text_color(gpui_color(tokens.color.text_secondary))
                .child(action_label.to_owned())
                .child(kbd_chip("Enter"))
                .child("|")
                .child("Back")
                .child(kbd_chip("Esc")),
        )
}

/// Clipboard History shell (DESK-04B, CLIP-04): `Search clipboard
/// history...`, preview + kind + source app per row. `Enter` pastes
/// the selected item, `Esc` returns to root search.
pub fn clipboard_shell(
    rows: Vec<desktop_shell::ClipboardRow>,
    query: &str,
    selection: usize,
) -> impl IntoElement {
    let display: Vec<(String, String, String)> = rows
        .into_iter()
        .map(|row| {
            let kind = row
                .subtitle
                .rsplit(" | ")
                .next()
                .unwrap_or("Text")
                .to_owned();
            (row.title, row.subtitle, kind)
        })
        .collect();
    subview_shell(
        "Clipboard History",
        "Search clipboard history...",
        query,
        &display,
        selection,
        "Paste",
        "No results",
    )
}

/// File Search shell (DESK-04B, FILE-01..10): `Search files (or
/// ext:rs, kind:doc)...`, file name + parent dir per row. `Enter`
/// opens the selected file, `Esc` returns to root search. `pending`
/// says whether the background search for this query is still running,
/// so an empty list reads `Searching...` instead of `No results`.
pub fn file_shell(
    hits: Vec<zug_index::entry::FileEntry>,
    query: &str,
    selection: usize,
    pending: bool,
) -> impl IntoElement {
    let display: Vec<(String, String, String)> = hits
        .into_iter()
        .map(|entry| {
            let tag = if entry.is_dir() { "Folder" } else { "File" }.to_owned();
            (entry.file_name(), entry.parent_dir(), tag)
        })
        .collect();
    let empty_label = if pending {
        "Searching..."
    } else {
        "No results"
    };
    subview_shell(
        "Search Files",
        "Search files (or ext:rs, kind:doc)...",
        query,
        &display,
        selection,
        "Open",
        empty_label,
    )
}

/// Crisp inline Quick AI shell (DESK-03): Tab-entered view.
///
/// Header "<- Quick AI" + model badge, prompt bar with caret, a
/// message/response card (or BYOK setup prompt), and the
/// "Ask AI [Enter] | Back [Esc]" footer. All token colours/sizes.
pub fn quick_ai_shell(shared: Arc<Mutex<desktop_shell::QuickAiState>>) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let (prompt, status, model_label) = {
        let guard = shared.lock().expect("quick ai lock poisoned");
        let status = if guard.status.is_empty() {
            "Add your AI key in Settings, then press Enter to ask.".to_owned()
        } else {
            guard.status.clone()
        };
        (guard.prompt.clone(), status, guard.model_label())
    };
    let (prompt_text, prompt_color) = if prompt.is_empty() {
        ("Ask AI...".to_owned(), tokens.color.text_tertiary)
    } else {
        (prompt.clone(), tokens.color.text_primary)
    };
    let input = &tokens.type_.search_input;
    let title_style = &tokens.type_.row_title;
    let subtitle_style = &tokens.type_.row_subtitle;
    let mut prompt_row = div()
        .flex()
        .flex_1()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[0]))
        .overflow_hidden()
        .child(
            div()
                .text_size(px(input.size))
                .font_weight(FontWeight(input.weight as f32))
                .text_color(gpui_color(prompt_color))
                .truncate()
                .child(prompt_text),
        );
    if !prompt.is_empty() {
        prompt_row = prompt_row.child(caret());
    }
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(layout.spacing[2]))
                .h(px(layout.search_bar_height))
                .px(px(layout.spacing[3]))
                .child(
                    div()
                        .text_size(px(title_style.size))
                        .font_weight(FontWeight(title_style.weight as f32))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .child("<- Quick AI"),
                )
                .child(
                    div()
                        .px(px(layout.spacing[1]))
                        .py(px(layout.spacing[0]))
                        .rounded(px(6.0))
                        .bg(gpui_color(tokens.color.kbd_bg))
                        .border(px(glass::hairline_thickness()))
                        .border_color(gpui_color(tokens.color.kbd_border))
                        .text_size(px(subtitle_style.size))
                        .font_weight(FontWeight(subtitle_style.weight as f32))
                        .text_color(gpui_color(tokens.color.text_secondary))
                        .child(model_label),
                ),
        )
        .child(divider())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[2]))
                .h(px(layout.search_bar_height))
                .px(px(layout.spacing[3]))
                .child(zug_glyph(layout.logo_size))
                .child(prompt_row),
        )
        .child(divider())
        .child(
            div()
                .flex()
                .flex_1()
                .flex_col()
                .gap(px(layout.spacing[1]))
                .px(px(layout.spacing[3]))
                .py(px(layout.spacing[2]))
                .overflow_hidden()
                .child(
                    div()
                        .px(px(layout.spacing[2]))
                        .py(px(layout.spacing[2]))
                        .rounded(px(layout.row_radius))
                        .bg(gpui_color(tokens.color.accent_soft))
                        .text_size(px(subtitle_style.size))
                        .font_weight(FontWeight(subtitle_style.weight as f32))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .child(status),
                ),
        )
        .child(divider())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[1]))
                .h(px(layout.footer_height))
                .px(px(layout.spacing[3]))
                .text_size(px(subtitle_style.size))
                .font_weight(FontWeight(subtitle_style.weight as f32))
                .text_color(gpui_color(tokens.color.text_secondary))
                .child("Ask AI")
                .child(kbd_chip("Enter"))
                .child("|")
                .child("Back")
                .child(kbd_chip("Esc")),
        )
}
