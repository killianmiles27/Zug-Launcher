//! Inline calculator card component (CALC-01..04, UI-POLISH).

use std::sync::{Mutex, OnceLock};

use gpui::{div, px, Div, FontWeight, ParentElement, Styled};
use zug_lab::state::Row;
use zug_ui::Tokens;

use crate::{glass, gpui_color};

fn cached_calc_card(row: &Row, query: &str) -> zug_calc::CalcCard {
    struct CalcCache {
        calc: zug_calc::Calculator,
        last: Option<(String, zug_calc::CalcCard)>,
    }
    static CACHE: OnceLock<Mutex<CalcCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| {
        Mutex::new(CalcCache {
            calc: zug_calc::Calculator::new(),
            last: None,
        })
    });
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cached_query, card)) = guard.last.as_ref() {
        if cached_query == query {
            return card.clone();
        }
    }
    let card = match guard.calc.evaluate(query) {
        Ok(result) => result.to_card(),
        Err(_) => zug_calc::CalcCard {
            query: query.to_owned(),
            result: row.subtitle.clone(),
            copy_text: String::new(),
            paste_text: String::new(),
            enter_hint: "Enter to copy".to_owned(),
            ctrl_enter_hint: "Ctrl+Enter to paste".to_owned(),
            tag: "Calculator".to_owned(),
        },
    };
    guard.last = Some((query.to_owned(), card.clone()));
    card
}

/// The live calculator card (CALC-01..04): Raycast's signature split
/// card — the expression on the left, a `→` badge in the centre, the
/// large answer with its `Calculator` pill on the right. Re-derived
/// from the query on mutation (cached across unchanged frames), so the
/// snapshot's routing row and this card can never disagree.
pub fn calculator_card(row: &Row, selected: bool, query: &str) -> Div {
    let calc_card = cached_calc_card(row, query);
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let input = &tokens.type_.search_input;
    let header = &tokens.type_.section_header;
    let mut card = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[3]))
        .h(px(96.0))
        .px(px(layout.spacing[3]))
        .rounded(px(layout.row_radius))
        .border(px(glass::hairline_thickness()));
    if selected {
        let hl: gpui::Hsla = gpui_color(tokens.color.text_primary).into();
        card = card
            .bg(hl.opacity(0.08))
            .border_color(gpui_color(tokens.color.divider));
    } else {
        card = card
            .bg(gpui_color(tokens.color.kbd_bg))
            .border_color(gpui_color(tokens.color.divider));
    }
    card.child(
        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .flex_1()
            .gap(px(layout.spacing[0]))
            .child(
                div()
                    .text_size(px(input.size))
                    .font_weight(FontWeight(500.0))
                    .text_color(gpui_color(tokens.color.text_primary))
                    .text_center()
                    .truncate()
                    .child(calc_card.query.clone()),
            )
            .child(
                div()
                    .text_size(px(header.size))
                    .font_weight(FontWeight(500.0))
                    .text_color(gpui_color(tokens.color.text_tertiary))
                    .text_center()
                    .child("Expression"),
            ),
    )
    .child(
        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .gap(px(layout.spacing[0]))
            .child(
                div()
                    .w(px(glass::hairline_thickness()))
                    .h(px(16.0))
                    .bg(gpui_color(tokens.color.divider)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(24.0))
                    .rounded_full()
                    .bg(gpui_color(tokens.color.kbd_bg))
                    .border(px(glass::hairline_thickness()))
                    .border_color(gpui_color(tokens.color.kbd_border))
                    .text_size(px(header.size))
                    .font_weight(FontWeight(500.0))
                    .text_color(gpui_color(tokens.color.text_secondary))
                    .text_center()
                    .child("\u{2192}"),
            )
            .child(
                div()
                    .w(px(glass::hairline_thickness()))
                    .h(px(16.0))
                    .bg(gpui_color(tokens.color.divider)),
            ),
    )
    .child(
        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .flex_1()
            .gap(px(layout.spacing[0]))
            .child(
                div()
                    .text_size(px(24.0))
                    .font_weight(FontWeight(600.0))
                    .text_color(gpui_color(tokens.color.text_primary))
                    .text_center()
                    .truncate()
                    .child(calc_card.result.clone()),
            )
            .child(
                div()
                    .text_size(px(header.size))
                    .font_weight(FontWeight(500.0))
                    .text_color(gpui_color(tokens.color.text_tertiary))
                    .text_center()
                    .child(calc_card.tag.clone()),
            ),
    )
}
